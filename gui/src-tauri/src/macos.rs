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
    reader: Option<JoinHandle<()>>,
    feed: Feed,
    generation: u64,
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
        let mut command = Command::new(bridge);
        command
            .arg("--resources")
            .arg(bridge.parent().expect("bridge has a parent"));
        if let Some(path) = settings.output_dir() {
            command.arg("--output-dir").arg(path);
        }
        if let Some(path) = operators {
            command.arg("--operators").arg(path);
        }
        if let Some(language) = settings.language.code() {
            command.arg("--lang").arg(language);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(Error::start)?;
        let generation = feed.begin();
        let last_line = Arc::new(Mutex::new(None));
        if let Some(stderr) = child.stderr.take() {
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
            });
        }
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
                reader: Some(reader),
                feed: feed.clone(),
                generation,
            },
            input,
        ))
    }

    pub fn exit_status(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        if let Some(status) = status {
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

    fn end(&mut self) -> Result<(), Error> {
        // The owner drops Input first. EOF asks the bridge to stop only its own reader/windows.
        let until = Instant::now() + Duration::from_secs(5);
        while self.child.try_wait().map_err(Error::stop)?.is_none() {
            if Instant::now() >= until {
                self.child.kill().map_err(Error::stop)?;
                self.child.wait().map_err(Error::stop)?;
                self.feed.stop(
                    self.generation,
                    Some("The native bridge did not stop in time.".into()),
                );
                return Err(Error::StopTimedOut);
            }
            thread::sleep(Duration::from_millis(25));
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        self.feed.stop(self.generation, None);
        Ok(())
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
