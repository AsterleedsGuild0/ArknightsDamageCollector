//! macOS UI bridge lifecycle. Does not prepare, sign, patch, or read the game client.
use crate::{
    error::Error,
    live::{self, Feed, Input},
    settings::{LayoutReport, Settings},
};
use std::{
    io,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn validate_collector(_overlay: &Path, _settings: &Settings) -> Result<(), Error> {
    Ok(())
}

pub fn has_enhanced_collector(_overlay: &Path, _custom_path: Option<&Path>) -> bool {
    false
}

pub fn overlay_path() -> Result<PathBuf, Error> {
    let executable = std::env::current_exe().map_err(Error::start)?;
    if let Some(macos_dir) = executable.parent() {
        if macos_dir.file_name().and_then(|name| name.to_str()) == Some("MacOS") {
            let bridge = macos_dir.join("NativeBridge");
            if bridge.is_file() {
                return Ok(bridge);
            }
        }
        if let Some(contents) = macos_dir.parent() {
            let legacy = contents.join("Resources/MacOSRuntime/NativeBridge");
            if legacy.is_file() {
                return Ok(legacy);
            }
        }
    }
    #[cfg(debug_assertions)]
    {
        let bridge = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../macos/build/tauri/MacOS/NativeBridge");
        if bridge.is_file() {
            return Ok(bridge);
        }
        let legacy = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../macos/build/tauri/MacOSRuntime/NativeBridge");
        if legacy.is_file() {
            return Ok(legacy);
        }
    }
    Err(Error::OverlayMissing {
        path: "Contents/MacOS/NativeBridge".into(),
    })
}

fn runtime_paths(bridge: &Path) -> (PathBuf, PathBuf) {
    let parent = bridge.parent().expect("bridge has a parent");
    if parent.file_name().and_then(|name| name.to_str()) == Some("MacOS")
        && let Some(contents) = parent.parent()
    {
        let bundled = contents.join("Resources/MacOSRuntime");
        let resources = if bundled.is_dir() {
            bundled
        } else {
            let dev = contents.join("MacOSRuntime");
            if dev.is_dir() {
                dev
            } else {
                contents.join("Resources")
            }
        };
        return (resources, parent.join("DamageCollector"));
    }
    let collector = {
        let sibling = parent.join("DamageCollector");
        if sibling.is_file() {
            sibling
        } else {
            parent.join("Payload/DamageCollector")
        }
    };
    (parent.to_path_buf(), collector)
}

pub fn resources_dir() -> Option<PathBuf> {
    overlay_path().ok().map(|bridge| runtime_paths(&bridge).0)
}

pub struct Overlay {
    child: Child,
    pub editing: bool,
    readers: live::Readers,
    id: u64,
    collector: PathBuf,
    program: String,
    args: Vec<String>,
    feed: Feed,
    generation: u64,
    stop_attempted: bool,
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
        let (resources, collector) = runtime_paths(bridge);
        let mut command = Command::new(bridge);
        command.arg("--resources").arg(&resources);
        if collector != resources.join("Payload/DamageCollector") {
            command.arg("--collector").arg(&collector);
        }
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
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(Error::start)?;
        let generation = feed.begin(id);
        let readers = live::Readers::start(&mut child, feed.clone(), generation, on_layout);
        let input = Input::take(&mut child);
        Ok((
            Self {
                child,
                editing: false,
                readers,
                id,
                collector,
                program,
                args,
                feed: feed.clone(),
                generation,
                stop_attempted: false,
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
        if !self.readers.ready_to_report() {
            return Ok(None);
        }
        self.report_exit(status);
        Ok(Some(status))
    }

    fn report_exit(&self, status: ExitStatus) {
        match status.code() {
            Some(78) => self.feed.fail(self.generation, "invalidDefaults", None),
            Some(75) => self.feed.fail(self.generation, "appBusy", None),
            Some(74) => self.feed.fail(self.generation, "appLockAccess", None),
            _ => self
                .feed
                .exited(self.generation, status.success(), self.last_message()),
        }
    }

    pub fn last_message(&self) -> Option<String> {
        self.readers.last_message()
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn collector(&self) -> &Path {
        &self.collector
    }

    pub fn collector_kind(&self) -> &'static str {
        "readonly"
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    fn end_with_timeout(&mut self, timeout: Duration) -> Result<ExitStatus, Error> {
        self.stop_attempted = true;
        let mut forced = false;
        // The owner drops Input first. EOF asks the bridge to stop only its own reader/windows.
        let until = Instant::now() + timeout;
        let status = loop {
            if let Some(status) = self.child.try_wait().map_err(Error::stop)? {
                break status;
            }
            if Instant::now() >= until {
                self.child.kill().map_err(Error::stop)?;
                forced = true;
                break self.child.wait().map_err(Error::stop)?;
            }
            thread::sleep(Duration::from_millis(25));
        };
        if !self.readers.drain() {
            return Err(Error::StopTimedOut);
        }
        if forced {
            self.feed.stop(self.generation, None);
            return Err(Error::StopTimedOut);
        }
        Ok(status)
    }

    pub fn finish_failed_start(&mut self) -> Result<(), Error> {
        let status = self.end_with_timeout(Duration::from_secs(5))?;
        self.report_exit(status);
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), Error> {
        self.end_with_timeout(Duration::from_secs(5))?;
        self.feed.stop(self.generation, None);
        Ok(())
    }

    pub fn stop_with_input(&mut self, input: Option<Input>) -> Result<(), Error> {
        drop(input);
        self.stop()
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        if !self.stop_attempted {
            let _ = self.stop();
        }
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
        let (mut overlay, input) =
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
    fn app_bundle_layout_keeps_helpers_in_macos_and_static_data_in_resources() {
        let root = std::env::temp_dir().join(format!("adc-macos-bundle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let macos = root.join("Contents/MacOS");
        let runtime = root.join("Contents/Resources/MacOSRuntime");
        fs::create_dir_all(&macos).unwrap();
        fs::create_dir_all(&runtime).unwrap();
        let bridge = macos.join("NativeBridge");
        fs::write(&bridge, "#!/bin/sh\ncat >/dev/null\n").unwrap();
        let mut perms = fs::metadata(&bridge).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&bridge, perms).unwrap();
        let collector = macos.join("DamageCollector");
        fs::write(&collector, "").unwrap();

        let (resolved_resources, resolved_collector) = runtime_paths(&bridge);
        assert_eq!(resolved_resources, runtime);
        assert_eq!(resolved_collector, collector);

        let feed = Feed::default();
        let (mut overlay, input) =
            Overlay::start(9, &bridge, &Settings::default(), None, &feed, |_| {}).unwrap();
        assert_eq!(overlay.collector(), collector);
        assert_eq!(
            overlay.args(),
            &[
                "--resources",
                runtime.to_str().unwrap(),
                "--collector",
                collector.to_str().unwrap(),
            ]
        );
        drop(input);
        overlay.stop().unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    // Both fixtures run a single unconditional exit. Process startup on a busy
    // builder is unrelated to the interval between exit and diagnostic delivery.
    fn reported_exit(overlay: &mut Overlay) -> ExitStatus {
        overlay.child.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(status) = overlay.exit_status().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "exit was not reported");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn bridge_startup_failures_reach_the_localized_live_page_without_stderr() {
        for (code, key) in [
            (1, "silentExit"),
            (74, "appLockAccess"),
            (75, "appBusy"),
            (78, "invalidDefaults"),
        ] {
            let path = script(key, &format!("exit {code}"));
            let feed = Feed::default();
            let (mut overlay, input) =
                Overlay::start(1, &path, &Settings::default(), None, &feed, |_| {}).unwrap();
            drop(input);
            assert_eq!(reported_exit(&mut overlay).code(), Some(code));
            assert_eq!(feed.diagnostic().as_deref(), Some(key));
            assert!(overlay.last_message().is_none());
            overlay.stop().unwrap();
            fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn an_exit_before_the_first_settings_write_keeps_the_diagnostic_and_report() {
        for (code, key) in [
            (74, "appLockAccess"),
            (75, "appBusy"),
            (78, "invalidDefaults"),
        ] {
            let path = script(&format!("early-{key}"), &format!("exit {code}"));
            let session = crate::Session::default();
            let settings = Settings::default();
            let (mut overlay, mut input) =
                Overlay::start(7, &path, &settings, None, &session.live, |_| {}).unwrap();
            overlay.child.wait().unwrap();
            let error = input.update(7, &settings.overlay).unwrap_err();
            drop(input);
            assert!(session.initial_write_failed(overlay, error).is_err());
            assert_eq!(session.live.diagnostic().as_deref(), Some(key));
            let mut owned = crate::lock(&session.overlay).take().unwrap();
            assert_eq!(owned.id(), 7);
            assert_eq!(owned.exit_status().unwrap().unwrap().code(), Some(code));
            assert_eq!(session.live.diagnostic().as_deref(), Some(key));
            session.finish(owned, None).unwrap();
            fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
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
        let status = reported_exit(&mut overlay);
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
    fn repeated_stop_keeps_ownership_until_the_last_pipe_closes() {
        let path = script(
            "retry-cleanup",
            r#"(for i in $(seq 1 400); do [ ! -e "$0.end" ] || break; sleep 0.02; done) >/dev/null &
exit 1"#,
        );
        let (overlay, input) = Overlay::start(
            5,
            &path,
            &Settings::default(),
            None,
            &Feed::default(),
            |_| {},
        )
        .unwrap();
        drop(input);
        let session = crate::Session::default();
        let first = session.finish(overlay, None);
        let pending = crate::lock(&session.overlay).take().unwrap();
        let second = session.finish(pending, None);
        fs::write(path.with_extension("sh.end"), "").unwrap();
        assert!(matches!(first, Err(Error::StopTimedOut)));
        assert!(matches!(second, Err(Error::StopTimedOut)));
        let mut owned = crate::lock(&session.overlay).take().unwrap();
        let _ = owned.exit_status().unwrap();
        session.finish(owned, None).unwrap();
        assert!(crate::lock(&session.overlay).is_none());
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
