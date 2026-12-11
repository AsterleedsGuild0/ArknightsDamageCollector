//! macOS UI bridge lifecycle. Does not prepare, sign, patch, or read the game client.
use crate::{
    error::Error,
    live::{self, Feed},
    settings::{LayoutReport, OverlayConfig, Settings},
};
use std::{
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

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
    readers: Option<live::Readers>,
    id: u64,
    collector: PathBuf,
    program: String,
    args: Vec<String>,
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
        let readers = live::Readers::start(&mut child, feed.clone(), generation, on_layout);
        let input = Input(BufWriter::new(child.stdin.take().expect("stdin is piped")));
        Ok((
            Self {
                child,
                editing: false,
                readers: Some(readers),
                id,
                collector,
                program,
                args,
                feed: feed.clone(),
                generation,
                ended: false,
            },
            input,
        ))
    }

    pub fn is_running(&mut self) -> io::Result<bool> {
        Ok(self.child.try_wait()?.is_none())
    }

    pub fn exit_status(&mut self) -> io::Result<Option<ExitStatus>> {
        let Some(status) = self.child.try_wait()? else {
            return Ok(None);
        };
        if !self
            .readers
            .as_mut()
            .expect("readers exist until Stop")
            .ready_to_report()
        {
            return Ok(None);
        }
        let failure =
            (!status.success()).then(|| self.last_message().unwrap_or_else(|| status.to_string()));
        self.feed.stop(self.generation, failure);
        Ok(Some(status))
    }

    pub fn last_message(&self) -> Option<String> {
        self.readers.as_ref().and_then(live::Readers::last_message)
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
                if let Some(readers) = self.readers.take() {
                    readers.drain();
                }
                self.feed.stop(self.generation, None);
                return Err(Error::StopTimedOut);
            }
            thread::sleep(Duration::from_millis(25));
        }
        let released = self.readers.take().is_none_or(live::Readers::drain);
        self.feed.stop(self.generation, None);
        if !released {
            return Err(Error::StopTimedOut);
        }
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
    use std::sync::{Arc, Mutex};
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
    fn status_never_waits_but_stop_waits_for_the_owned_reader() {
        let path = script(
            "orphan",
            r#"(sleep 0.5; echo released > "$0.done") >/dev/null &
exit 1"#,
        );
        let (mut overlay, input) = Overlay::start(
            4,
            &path,
            &Settings::default(),
            None,
            &Feed::default(),
            |_| {},
        )
        .unwrap();
        drop(input);
        overlay.child.wait().unwrap();
        let start = Instant::now();
        assert!(!overlay.is_running().unwrap());
        assert!(overlay.exit_status().unwrap().is_none());
        assert!(start.elapsed() < Duration::from_millis(100));
        overlay.stop().unwrap();
        assert!(path.with_extension("sh.done").exists());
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
