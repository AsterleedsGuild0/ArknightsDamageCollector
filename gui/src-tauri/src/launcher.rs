//! Starts and stops `arknights-damage-overlay.exe`, which in turn runs the collector. On Windows
//! the overlay runs directly; elsewhere it joins the running game's Wine/Proton session.
use crate::settings::Settings;
use std::{
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, PoisonError},
    thread,
};
#[cfg(unix)]
const COLLECTOR_EXE: &str = "arknights-damage-collector.exe";

pub const OVERLAY_EXE: &str = "arknights-damage-overlay.exe";

/// The overlay is expected next to this program, together with the collector it starts.
pub fn overlay_path() -> io::Result<PathBuf> {
    let path = std::env::current_exe()?.with_file_name(OVERLAY_EXE);
    if path.is_file() {
        Ok(path)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} was not found", path.display()),
        ))
    }
}

pub struct Overlay {
    child: Child,
    last_line: Arc<Mutex<Option<String>>>,
    /// Kill-on-close job holding the overlay: if this program dies without stopping it, Windows
    /// ends the overlay, which ends the collector through its own job.
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
    /// Wine command lines of the overlay and the collector it starts.
    #[cfg(unix)]
    programs: [String; 2],
}

impl Overlay {
    pub fn start(overlay: &Path, settings: &Settings) -> io::Result<Self> {
        let mut command = command(overlay, settings)?;
        #[cfg(unix)]
        let programs = programs(overlay);
        // Nothing ends the overlay under Wine when a previous GUI died without stopping it; it
        // would also hold the overlay's single-instance lock. Replace it.
        #[cfg(unix)]
        end(&programs, None)?;
        #[cfg(windows)]
        let job = job::kill_on_close()?;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        #[cfg(windows)]
        if let Err(error) = job::assign(&job, &child) {
            let _ = child.kill();
            return Err(error);
        }
        let last_line = Arc::new(Mutex::new(None));
        if let Some(stderr) = child.stderr.take() {
            // The overlay writes why it exits to stderr; keep the latest line until the pipe closes.
            let last_line = Arc::clone(&last_line);
            thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let line = line.trim();
                    if !line.is_empty() {
                        *last_line.lock().unwrap_or_else(PoisonError::into_inner) =
                            Some(line.to_owned());
                    }
                }
            });
        }
        Ok(Self {
            child,
            last_line,
            #[cfg(windows)]
            _job: job,
            #[cfg(unix)]
            programs,
        })
    }

    /// `Some` once the overlay has exited on its own.
    pub fn exit_status(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    /// The overlay's latest stderr line, which states why it exited.
    pub fn last_message(&self) -> Option<String> {
        self.last_line
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Ends the overlay; it ends the collector through its kill-on-close job.
    pub fn stop(mut self) -> io::Result<()> {
        if self.child.try_wait()?.is_some() {
            return Ok(());
        }
        #[cfg(windows)]
        {
            self.child.kill()?;
            self.child.wait().map(drop)
        }
        #[cfg(unix)]
        end(&self.programs, Some(&mut self.child))
    }
}

#[cfg(windows)]
fn command(overlay: &Path, settings: &Settings) -> io::Result<Command> {
    let mut command = Command::new(overlay);
    command.args(settings.overlay_args(settings.output_dir().map(Into::into)));
    Ok(command)
}

#[cfg(windows)]
mod job {
    use std::{
        io,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::Child,
        ptr::null,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// A job whose processes end when its last handle closes, including when this program dies.
    pub fn kill_on_close() -> io::Result<OwnedHandle> {
        // SAFETY: Null attributes and name create an anonymous job owned by the returned handle.
        let job = unsafe { CreateJobObjectW(null(), null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateJobObjectW returned a valid handle that nothing else owns.
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: The structure matches the information class and outlives the call.
        let set = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if set == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    pub fn assign(job: &OwnedHandle, child: &Child) -> io::Result<()> {
        // SAFETY: Both handles are open for the duration of the call.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(unix)]
fn command(overlay: &Path, settings: &Settings) -> io::Result<Command> {
    use std::os::unix::process::CommandExt;
    let session = proton::Session::find()?;
    let output = settings
        .output_dir()
        .map(|dir| proton::windows_path(&dir).into());
    let mut command = session.command();
    command
        .arg(proton::windows_path(overlay))
        .args(settings.overlay_args(output))
        .process_group(0);
    Ok(command)
}

#[cfg(unix)]
fn programs(overlay: &Path) -> [String; 2] {
    [
        proton::windows_path(overlay),
        proton::windows_path(&overlay.with_file_name(COLLECTOR_EXE)),
    ]
}

/// Ends the overlay and the collector, plus `child` (Wine's `start.exe`) and its process group
/// when given. The overlay shares that group, but Wine starts the collector in a session of its
/// own; the overlay's kill-on-close job ends it. The overlay is also signalled by its Wine command
/// line, which covers one left from an earlier session. Returns once all of them are gone.
#[cfg(unix)]
fn end(programs: &[String; 2], mut child: Option<&mut Child>) -> io::Result<()> {
    use std::{thread::sleep, time::Duration};
    let group = child.as_ref().map(|child| -(child.id() as libc::pid_t));
    for (signal, targets) in [
        (libc::SIGTERM, &programs[..1]),
        (libc::SIGKILL, &programs[..]),
    ] {
        for pid in proton::pids_running(targets)?.into_iter().chain(group) {
            // SAFETY: Signals the child's own process group or a process running our programs.
            if unsafe { libc::kill(pid, signal) } != 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(error);
                }
            }
        }
        for _ in 0..50 {
            let child_gone = match child.as_deref_mut() {
                Some(child) => child.try_wait()?.is_some(),
                None => true,
            };
            if child_gone && proton::pids_running(programs)?.is_empty() {
                return Ok(());
            }
            sleep(Duration::from_millis(100));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "the overlay or the collector did not exit",
    ))
}

#[cfg(unix)]
mod proton {
    use std::{
        fs, io,
        path::{Path, PathBuf},
        process::Command,
    };

    const GAME_COMM: &str = "Arknights.exe";
    /// Variables that belong to one Wine process rather than the session.
    const PER_PROCESS: [&str; 4] = [
        "WINESERVERSOCKET",
        "WINEPRELOADRESERVE",
        "WINELOADERNOEXEC",
        "WINEDEBUG",
    ];

    /// The running game's Wine session: same runner, prefix and sync mode, so programs started
    /// through it share the game's wineserver.
    #[derive(Debug, PartialEq)]
    pub struct Session {
        runner: PathBuf,
        vars: Vec<(String, String)>,
    }

    impl Session {
        pub fn find() -> io::Result<Self> {
            let mut games = Vec::new();
            for (_, path) in processes()? {
                if fs::read_to_string(path.join("comm")).is_ok_and(|comm| comm.trim() == GAME_COMM)
                {
                    games.push(path);
                }
            }
            match games.as_slice() {
                [] => Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "Arknights.exe is not running",
                )),
                [game] => Self::from_environ(&fs::read(game.join("environ"))?)
                    .map_err(|message| io::Error::new(io::ErrorKind::InvalidData, message)),
                _ => Err(io::Error::other("Multiple game clients are running")),
            }
        }

        pub fn from_environ(environ: &[u8]) -> Result<Self, String> {
            let mut runner = None;
            let mut vars = Vec::new();
            for entry in environ.split(|&b| b == 0).filter(|entry| !entry.is_empty()) {
                let entry = String::from_utf8_lossy(entry);
                let Some((name, value)) = entry.split_once('=') else {
                    continue;
                };
                if name == "STEAM_COMPAT_TOOL_PATHS" {
                    runner = value
                        .split(':')
                        .next()
                        .filter(|path| !path.is_empty())
                        .map(PathBuf::from);
                }
                let shared = name.starts_with("WINE")
                    || matches!(
                        name,
                        "DISPLAY"
                            | "WAYLAND_DISPLAY"
                            | "XDG_RUNTIME_DIR"
                            | "HOME"
                            | "LANG"
                            | "LC_ALL"
                    );
                if shared && !PER_PROCESS.contains(&name) {
                    vars.push((name.to_owned(), value.to_owned()));
                }
            }
            if !vars.iter().any(|(name, _)| name == "WINEPREFIX") {
                return Err("The game process has no WINEPREFIX".into());
            }
            let runner = runner.ok_or("The game process has no STEAM_COMPAT_TOOL_PATHS")?;
            Ok(Self { runner, vars })
        }

        pub fn command(&self) -> Command {
            let mut command = Command::new(self.runner.join("files/bin/wine"));
            command
                .env_clear()
                .envs(self.vars.iter().map(|(name, value)| (name, value)))
                .env("PATH", "/usr/bin:/bin")
                .env("WINEDEBUG", "-all");
            command
        }
    }

    /// Wine maps the Unix root to drive Z:.
    pub fn windows_path(path: &Path) -> String {
        format!(r"Z:{}", path.to_string_lossy().replace('/', r"\"))
    }

    fn processes() -> io::Result<Vec<(libc::pid_t, PathBuf)>> {
        let mut found = Vec::new();
        for entry in fs::read_dir("/proc")? {
            let path = entry?.path();
            if let Some(pid) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.parse().ok())
            {
                found.push((pid, path));
            }
        }
        Ok(found)
    }

    /// Processes whose Wine command line starts with one of `programs` (Windows paths).
    pub fn pids_running(programs: &[String]) -> io::Result<Vec<libc::pid_t>> {
        Ok(processes()?
            .into_iter()
            .filter(|(_, path)| {
                // A process that exits meanwhile has no command line; it no longer matters.
                fs::read(path.join("cmdline"))
                    .is_ok_and(|cmdline| programs.iter().any(|p| runs_program(&cmdline, p)))
            })
            .map(|(pid, _)| pid)
            .collect())
    }

    /// Wine sets a process's first argument to the Windows path it was started with.
    fn runs_program(cmdline: &[u8], program: &str) -> bool {
        cmdline
            .split(|&b| b == 0)
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case(program.as_bytes()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn session_keeps_shared_wine_state_and_the_first_runner() {
            let environ = b"HOME=/home/u\0WINEPREFIX=/p/pfx/\0WINEFSYNC=1\0WINESERVERSOCKET=30\0\
                WINEDEBUG=+all\0PATH=/x\0STEAM_COMPAT_TOOL_PATHS=/r/proton:/r/runtime\0";
            let session = Session::from_environ(environ).unwrap();
            assert_eq!(session.runner, PathBuf::from("/r/proton"));
            let names: Vec<&str> = session.vars.iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!(names, ["HOME", "WINEPREFIX", "WINEFSYNC"]);
        }

        #[test]
        fn session_requires_a_prefix_and_a_runner() {
            assert!(Session::from_environ(b"STEAM_COMPAT_TOOL_PATHS=/r\0").is_err());
            assert!(Session::from_environ(b"WINEPREFIX=/p\0").is_err());
        }

        #[test]
        fn unix_paths_map_to_drive_z() {
            assert_eq!(
                windows_path(Path::new("/tmp/adc/x.exe")),
                r"Z:\tmp\adc\x.exe"
            );
        }

        #[test]
        fn finds_wine_processes_by_their_program_path() {
            let overlay = r"Z:\tmp\dist\arknights-damage-overlay.exe";
            assert!(runs_program(
                b"z:\\TMP\\dist\\arknights-damage-overlay.exe\0--scale\x001.5\0",
                overlay
            ));
            assert!(!runs_program(
                b"start.exe\0/exec\0Z:\\tmp\\dist\\arknights-damage-overlay.exe\0",
                overlay
            ));
            assert!(!runs_program(b"", overlay));
        }
    }
}
