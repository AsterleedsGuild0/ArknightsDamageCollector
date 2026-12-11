//! macOS UI bridge lifecycle. Does not prepare, sign, patch, or read the game client.
use crate::{
    error::Error,
    live::{self, Feed},
    settings::{LayoutReport, OverlayConfig, Settings},
};
use std::{
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// How long Stop waits for the bridge's last `layout` line once the child has exited.
const LAYOUT_DRAIN: Duration = Duration::from_secs(2);
/// Brief drain when polling detects an unexpected exit, so stderr diagnostics are captured.
const EXIT_DRAIN: Duration = Duration::from_millis(200);

fn drain(handle: &mut Option<JoinHandle<()>>, timeout: Duration) {
    let Some(worker) = handle.as_ref() else {
        return;
    };
    let deadline = Instant::now() + timeout;
    while !worker.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    if worker.is_finished()
        && let Some(worker) = handle.take()
    {
        let _ = worker.join();
    }
}

pub fn overlay_path() -> Result<PathBuf, Error> {
    let executable = std::env::current_exe().map_err(Error::start)?;
    let contents = executable.parent().and_then(Path::parent);
    if let Some(contents) = contents {
        let bridge = contents.join("Resources/MacOSRuntime/NativeBridge");
        if bridge.is_file() {
            return Ok(bridge);
        }
    }
    #[cfg(debug_assertions)]
    {
        let bridge = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../macos/build/tauri/MacOSRuntime/NativeBridge");
        if bridge.is_file() {
            return Ok(bridge);
        }
    }
    Err(Error::OverlayMissing {
        path: "Contents/Resources/MacOSRuntime/NativeBridge".into(),
    })
}

pub struct Overlay {
    child: Child,
    pub editing: bool,
    last_line: Arc<Mutex<Option<String>>>,
    id: u64,
    collector: PathBuf,
    program: String,
    args: Vec<String>,
    reader: Option<JoinHandle<()>>,
    stderr_reader: Option<JoinHandle<()>>,
    feed: Feed,
    generation: u64,
    ended: bool,
}

/// Kept under the lifecycle lock; status polling never holds a potentially blocked pipe.
pub struct Input(BufWriter<ChildStdin>);

impl Input {
    pub fn send(&mut self, command: &str) -> io::Result<()> {
        writeln!(self.0, "{command}")?;
        self.0.flush()
    }

    pub fn language(&mut self, code: &str) -> io::Result<()> {
        self.send(&format!("lang {code}"))
    }

    pub fn update(&mut self, revision: u64, config: &OverlayConfig) -> io::Result<()> {
        #[derive(serde::Serialize)]
        struct Update<'a> {
            revision: u64,
            config: &'a OverlayConfig,
        }
        self.0.write_all(b"update ")?;
        serde_json::to_writer(&mut self.0, &Update { revision, config })?;
        self.0.write_all(b"\n")?;
        self.0.flush()
    }

    pub fn edit(&mut self, on: bool) -> io::Result<()> {
        self.send(if on { "edit on" } else { "edit off" })
    }
}

impl Overlay {
    pub fn start(
        id: u64,
        bridge: &Path,
        settings: &Settings,
        operators: Option<&Path>,
        feed: &Feed,
        on_layout: impl Fn(LayoutReport) + Send + 'static,
    ) -> Result<(Self, Input), Error> {
        if !bridge.is_file() {
            return Err(Error::OverlayMissing {
                path: bridge.display().to_string(),
            });
        }
        let resources = bridge.parent().expect("bridge has a parent");
        let mut command = Command::new(bridge);
        command.arg("--resources").arg(resources);
        if let Some(path) = settings.output_dir() {
            command.arg("--output-dir").arg(path);
        }
        if let Some(path) = operators {
            command.arg("--operators").arg(path);
        }
        if let Some(language) = settings.language.code() {
            command.arg("--lang").arg(language);
        }
        let program = command.get_program().to_string_lossy().into_owned();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let collector = resources.join("Payload/DamageCollector");
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(Error::start)?;
        let generation = feed.begin();
        let last_line = Arc::new(Mutex::new(None));
        let stderr_reader = child.stderr.take().map(|stderr| {
            let last_line = Arc::clone(&last_line);
            thread::spawn(move || {
                // Only a bounded diagnostic is retained, never collector output or credentials.
                let mut reader = BufReader::new(stderr);
                loop {
                    let mut line = String::new();
                    match reader.by_ref().take(4096).read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if !line.trim().is_empty() {
                                *last_line.lock().unwrap_or_else(PoisonError::into_inner) =
                                    Some(line.trim().to_owned());
                            }
                        }
                    }
                }
            })
        });
        let stdout = child.stdout.take().expect("stdout is piped");
        let live_feed = feed.clone();
        let errors = Arc::clone(&last_line);
        let reader = thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match live::read(&mut reader) {
                    Ok(Some(live::Message::Snapshot(snapshot))) => {
                        live_feed.publish(generation, *snapshot)
                    }
                    Ok(Some(live::Message::Layout(layout))) => on_layout(layout),
                    Ok(None) => break,
                    Err(error) => {
                        let message = error.to_string();
                        *errors.lock().unwrap_or_else(PoisonError::into_inner) =
                            Some(message.clone());
                        live_feed.stop(generation, Some(message));
                        break;
                    }
                }
            }
        });
        let input = Input(BufWriter::new(child.stdin.take().expect("stdin is piped")));
        Ok((
            Self {
                child,
                editing: false,
                last_line,
                id,
                collector,
                program,
                args,
                reader: Some(reader),
                stderr_reader,
                feed: feed.clone(),
                generation,
                ended: false,
            },
            input,
        ))
    }

    pub fn exit_status(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        if let Some(status) = status {
            drain(&mut self.stderr_reader, EXIT_DRAIN);
            drain(&mut self.reader, EXIT_DRAIN);
            let failure = (!status.success()).then(|| {
                self.last_message()
                    .unwrap_or_else(|| format!("Native bridge exited: {status}"))
            });
            self.feed.stop(self.generation, failure);
        }
        Ok(status)
    }

    pub fn last_message(&self) -> Option<String> {
        self.last_line
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn collector(&self) -> &Path {
        &self.collector
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    fn end_with_timeout(&mut self, timeout: Duration) -> Result<(), Error> {
        if self.ended {
            return Ok(());
        }
        self.ended = true;
        // The owner drops Input first. EOF asks the bridge to stop only its own reader/windows.
        let until = Instant::now() + timeout;
        while self.child.try_wait().map_err(Error::stop)?.is_none() {
            if Instant::now() >= until {
                self.child.kill().map_err(Error::stop)?;
                self.child.wait().map_err(Error::stop)?;
                drain(&mut self.stderr_reader, EXIT_DRAIN);
                drain(&mut self.reader, EXIT_DRAIN);
                self.feed.stop(
                    self.generation,
                    Some("The native bridge did not stop in time.".into()),
                );
                return Err(Error::StopTimedOut);
            }
            thread::sleep(Duration::from_millis(25));
        }
        drain(&mut self.reader, LAYOUT_DRAIN);
        drain(&mut self.stderr_reader, EXIT_DRAIN);
        self.feed.stop(self.generation, None);
        Ok(())
    }

    fn end(&mut self) -> Result<(), Error> {
        self.end_with_timeout(Duration::from_secs(5))
    }

    pub fn stop(mut self) -> Result<(), Error> {
        self.end()
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    fn script(name: &str, body: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("adc-macos-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bridge.sh");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o700);
        fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[test]
    fn clean_stop_drains_final_layout_message() {
        let path = script(
            "drain-layout",
            r#"cat >/dev/null
printf 'layout {"revision":1,"layout":{"meter":{"x":0.42}}}\n'"#,
        );
        let feed = Feed::default();
        let layouts = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&layouts);
        let (overlay, input) =
            Overlay::start(1, &path, &Settings::default(), None, &feed, move |report| {
                sink.lock().unwrap().push(report);
            })
            .unwrap();
        assert_eq!(overlay.id(), 1);
        assert_eq!(overlay.program(), path.to_string_lossy());
        assert_eq!(
            overlay.collector(),
            path.parent().unwrap().join("Payload/DamageCollector")
        );
        assert_eq!(overlay.args().len(), 2);
        drop(input);
        overlay.stop().unwrap();
        assert_eq!(layouts.lock().unwrap().len(), 1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn unexpected_exit_captures_stderr_before_reporting() {
        let path = script(
            "stderr-exit",
            r#"printf 'Bridge diagnostic failure\n' >&2
exit 1"#,
        );
        let feed = Feed::default();
        let (mut overlay, _input) =
            Overlay::start(2, &path, &Settings::default(), None, &feed, |_| {}).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let status = loop {
            if let Some(status) = overlay.exit_status().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "bridge did not exit");
            thread::sleep(Duration::from_millis(10));
        };
        assert!(!status.success());
        assert_eq!(
            overlay.last_message().as_deref(),
            Some("Bridge diagnostic failure")
        );
        overlay.stop().unwrap();
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn timeout_kills_hung_bridge_and_drop_is_idempotent() {
        let path = script("timeout", "sleep 30");
        let feed = Feed::default();
        let (mut overlay, input) =
            Overlay::start(3, &path, &Settings::default(), None, &feed, |_| {}).unwrap();
        drop(input);
        let result = overlay.end_with_timeout(Duration::from_millis(100));
        assert!(matches!(result, Err(Error::StopTimedOut)));
        drop(overlay);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
