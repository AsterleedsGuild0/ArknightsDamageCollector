//! Starts and stops `arknights-damage-overlay.exe`, which in turn runs the collector. On Windows
//! the overlay runs directly; elsewhere it joins the running game's Wine/Proton session.
use crate::{
    error::Error,
    live::{self, Feed, Input},
    settings::{CollectorMode, LayoutReport, Settings},
};
use adc_core::protocol::{COLLECTOR_EXE, ENHANCED_COLLECTOR_EXE};
use std::{
    io,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};
#[cfg(windows)]
const STOP_GRACE: Duration = Duration::from_secs(2);
#[cfg(unix)]
const STOP_GRACE: Duration = Duration::from_secs(3);

pub const OVERLAY_EXE: &str = "arknights-damage-overlay.exe";
#[cfg(unix)]
pub const NATIVE_ENHANCED_COLLECTOR: &str = "arknights-instance-collector";

/// The overlay is expected next to this program, together with the collector it starts.
/// Pre-validates that `settings`'s collector mode/path resolves to an existing executable.
pub fn validate_collector(overlay: &Path, settings: &Settings) -> Result<(), Error> {
    resolve_collector_plan(overlay, settings).map(drop)
}

/// Whether an enhanced/external collector binary exists either at `custom_path` (when non-empty)
/// or next to `overlay` (`arknights-instance-collector` on Unix or `arknights-instance-collector.exe`).
pub fn has_enhanced_collector(overlay: &Path, custom_path: Option<&Path>) -> bool {
    if let Some(custom) = custom_path {
        return custom.is_file();
    }
    #[cfg(unix)]
    if overlay.with_file_name(NATIVE_ENHANCED_COLLECTOR).is_file() {
        return true;
    }
    overlay.with_file_name(ENHANCED_COLLECTOR_EXE).is_file()
}

pub fn overlay_path() -> Result<PathBuf, Error> {
    let path = std::env::current_exe()
        .map_err(Error::start)?
        .with_file_name(OVERLAY_EXE);
    if path.is_file() {
        Ok(path)
    } else {
        Err(Error::OverlayMissing {
            path: path.display().to_string(),
        })
    }
}

pub struct Overlay {
    child: Child,
    /// Last edit command accepted by this process's pipe; never carried into the next run.
    pub editing: bool,
    readers: live::Readers,
    /// Which of this GUI's overlays this is.
    id: u64,
    /// The collector the overlay runs: the configured external one, else the one next to it.
    collector: PathBuf,
    /// The program the overlay was started with and its arguments: under Wine, the runner's
    /// `wine`, with the overlay's Windows path as the first argument.
    program: String,
    args: Vec<String>,
    feed: Feed,
    generation: u64,
    /// Kill-on-close job holding the overlay and the collector it starts. Stop ends the job; if
    /// this program dies first, Windows ends it when the handle closes.
    #[cfg(windows)]
    job: std::os::windows::io::OwnedHandle,
    /// Native Linux ELF collector bridged into Wine `overlay.exe --external-feed` + `ADC3` file.
    #[cfg(unix)]
    native_bridge: Option<native_bridge::NativeBridge>,
}

impl Overlay {
    /// `id` numbers this start; `operators` is the name table to pass with `--operators`, as a
    /// local path.
    pub fn start(
        id: u64,
        overlay: &Path,
        settings: &Settings,
        operators: Option<&Path>,
        feed: &Feed,
        on_layout: impl Fn(LayoutReport) + Send + 'static,
    ) -> Result<(Self, Input), Error> {
        let resolved = resolve_collector_plan(overlay, settings)?;
        // Nothing ends Wine processes when their GUI dies. Release those single-instance locks
        // before starting; leave processes started elsewhere alone.
        #[cfg(unix)]
        {
            let me = std::process::id();
            end(&|gui| gui == me || !proton::is_running(gui), None)?;
        }
        #[cfg(windows)]
        {
            let command = command(
                overlay,
                settings,
                resolved.wine_collector.as_deref(),
                operators,
            )?;
            Self::spawn(id, resolved.reported, command, feed, on_layout)
        }
        #[cfg(unix)]
        {
            if let Some(native_exe) = resolved.native_collector {
                // Resolve the running Wine/Proton session BEFORE creating `/tmp/adc-cam-*.bin`
                // so a failed Start (e.g. game not running) never leaks temp files.
                let mut command = command(
                    overlay,
                    settings,
                    resolved.wine_collector.as_deref(),
                    operators,
                )?;
                let camera_hz = settings
                    .overlay
                    .get("cameraHz")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u32)
                    .unwrap_or(adc_core::protocol::DEFAULT_CAMERA_HZ);
                let camera_file = native_bridge::create_camera_file(id, camera_hz)
                    .map_err(Error::start)?;
                command
                    .arg("--external-feed")
                    .arg("--camera-file")
                    .arg(proton::windows_path(&camera_file));
                Self::spawn_with_native(
                    id,
                    resolved.reported,
                    command,
                    native_exe,
                    camera_file,
                    settings,
                    feed,
                    on_layout,
                )
            } else {
                let command = command(
                    overlay,
                    settings,
                    resolved.wine_collector.as_deref(),
                    operators,
                )?;
                Self::spawn(id, resolved.reported, command, feed, on_layout)
            }
        }
    }

    fn spawn(
        id: u64,
        collector: PathBuf,
        mut command: Command,
        feed: &Feed,
        on_layout: impl Fn(LayoutReport) + Send + 'static,
    ) -> Result<(Self, Input), Error> {
        let program = command.get_program().to_string_lossy().into_owned();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        let job = job::kill_on_close().map_err(Error::start)?;
        #[cfg(windows)]
        let mut child = job::spawn(&job, &mut command).map_err(Error::start)?;
        #[cfg(unix)]
        let mut child = command.spawn().map_err(Error::start)?;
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
                #[cfg(windows)]
                job,
                #[cfg(unix)]
                native_bridge: None,
            },
            input,
        ))
    }

    #[cfg(unix)]
    #[allow(clippy::too_many_arguments)]
    fn spawn_with_native(
        id: u64,
        collector: PathBuf,
        mut command: Command,
        native_exe: PathBuf,
        camera_file: PathBuf,
        settings: &Settings,
        feed: &Feed,
        on_layout: impl Fn(LayoutReport) + Send + 'static,
    ) -> Result<(Self, Input), Error> {
        let program = command.get_program().to_string_lossy().into_owned();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_file(&camera_file);
                return Err(Error::start(error));
            }
        };
        let input = Input::take(&mut child);
        let bridge = match native_bridge::NativeBridge::spawn(
            &native_exe,
            camera_file,
            settings,
            input.bridge(),
        ) {
            Ok(bridge) => bridge,
            Err(error) => {
                drop(input);
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::start(error));
            }
        };
        let control = bridge.control_sender();
        let generation = feed.begin(id);
        let readers = live::Readers::start_with_control(
            &mut child,
            feed.clone(),
            generation,
            on_layout,
            move |byte| control.send(byte),
        );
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
                native_bridge: Some(bridge),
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
        self.feed
            .exited(self.generation, status.success(), self.last_message());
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
        #[cfg(unix)]
        if self.native_bridge.is_some() {
            return "nativeHook";
        }
        let name = self
            .collector
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        if name.eq_ignore_ascii_case(COLLECTOR_EXE) {
            "readonly"
        } else if name.eq_ignore_ascii_case(ENHANCED_COLLECTOR_EXE) {
            if cfg!(unix) { "wineHook" } else { "hook" }
        } else {
            "custom"
        }
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// Release both instance locks even on failure. Only an exit observed before enforcing
    /// cleanup can tell us whether the collector finished its final archive write.
    fn end_with_timeout(
        &mut self,
        #[cfg_attr(not(unix), allow(unused_mut))] mut input: Option<Input>,
        grace: Duration,
    ) -> Result<ExitStatus, Error> {
        // Ask any native Linux ELF collector to uninstall detours and flush gracefully while
        // the overlay's stdin pipe is STILL open, so final `feed-entry`/`feed-state` lines and
        // the true `feed-exit` status reach the overlay before EOF.
        #[cfg(unix)]
        if let Some(mut bridge) = self.native_bridge.take() {
            if let Some(pipe) = input.as_mut() {
                let _ = pipe.send("stop");
            }
            bridge.stop();
        }
        // Close stdin after any native bridge has flushed its final exit code.
        drop(input);
        let deadline = Instant::now() + grace;
        let status = loop {
            let status = self.child.try_wait().map_err(Error::stop)?;
            if status.is_some() || Instant::now() >= deadline {
                break status;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        #[cfg(windows)]
        job::end(&self.job)?;
        #[cfg(unix)]
        {
            let me = std::process::id();
            end(
                &|gui| gui == me,
                status.is_none().then_some(&mut self.child),
            )?;
        }
        self.child.wait().map_err(Error::stop)?;
        // The final layout and stderr diagnostic may still be in the pipes after exit. An
        // inherited descriptor left open by a descendant must not hold up Stop indefinitely.
        if !self.readers.drain() {
            return Err(Error::StopTimedOut);
        }
        status.ok_or_else(|| {
            self.feed.fail(self.generation, "stopForced", None);
            Error::StopForced
        })
    }

    /// A previous run's exit is diagnostic information, not a failure of the new start.
    pub fn cleanup(&mut self, input: Option<Input>) -> Result<(), Error> {
        let status = self.end_with_timeout(input, STOP_GRACE)?;
        self.report_exit(status);
        Ok(())
    }

    pub fn stop(&mut self, input: Option<Input>) -> Result<(), Error> {
        let status = self.end_with_timeout(input, STOP_GRACE)?;
        if status.success() {
            self.feed.stop(self.generation, None);
            return Ok(());
        }
        let detail = self.last_message().unwrap_or_else(|| status.to_string());
        self.feed
            .fail(self.generation, "stopFailed", Some(detail.clone()));
        Err(Error::StopFailed { detail })
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ResolvedCollector {
    reported: PathBuf,
    wine_collector: Option<PathBuf>,
    #[cfg(unix)]
    native_collector: Option<PathBuf>,
}

#[cfg(unix)]
fn is_windows_exe(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}

fn resolve_collector_plan(
    overlay: &Path,
    settings: &Settings,
) -> Result<ResolvedCollector, Error> {
    let builtin = overlay.with_file_name(COLLECTOR_EXE);
    let sibling_enhanced = overlay.with_file_name(ENHANCED_COLLECTOR_EXE);
    #[cfg(unix)]
    let sibling_native = overlay.with_file_name(NATIVE_ENHANCED_COLLECTOR);

    match settings.collector_mode {
        CollectorMode::Readonly => Ok(ResolvedCollector {
            reported: builtin,
            wine_collector: None,
            #[cfg(unix)]
            native_collector: None,
        }),
        CollectorMode::Auto => match settings.collector_path() {
            Some(custom) if custom.is_file() => {
                #[cfg(unix)]
                if !is_windows_exe(&custom) {
                    return Ok(ResolvedCollector {
                        reported: custom.clone(),
                        wine_collector: sibling_enhanced
                            .is_file()
                            .then_some(sibling_enhanced),
                        native_collector: Some(custom),
                    });
                }
                Ok(ResolvedCollector {
                    reported: custom.clone(),
                    wine_collector: Some(custom),
                    #[cfg(unix)]
                    native_collector: None,
                })
            }
            Some(custom) => Err(Error::CollectorMissing {
                path: custom.display().to_string(),
            }),
            #[cfg(unix)]
            None if sibling_native.is_file() => Ok(ResolvedCollector {
                reported: sibling_native.clone(),
                wine_collector: sibling_enhanced.is_file().then_some(sibling_enhanced),
                native_collector: Some(sibling_native),
            }),
            None if sibling_enhanced.is_file() => Ok(ResolvedCollector {
                reported: sibling_enhanced.clone(),
                wine_collector: Some(sibling_enhanced),
                #[cfg(unix)]
                native_collector: None,
            }),
            None => Ok(ResolvedCollector {
                reported: builtin,
                wine_collector: None,
                #[cfg(unix)]
                native_collector: None,
            }),
        },
        CollectorMode::Enhanced => match settings.collector_path() {
            Some(custom) if custom.is_file() => {
                #[cfg(unix)]
                if !is_windows_exe(&custom) {
                    return Ok(ResolvedCollector {
                        reported: custom.clone(),
                        wine_collector: None,
                        native_collector: Some(custom),
                    });
                }
                Ok(ResolvedCollector {
                    reported: custom.clone(),
                    wine_collector: Some(custom),
                    #[cfg(unix)]
                    native_collector: None,
                })
            }
            Some(custom) => Err(Error::CollectorMissing {
                path: custom.display().to_string(),
            }),
            #[cfg(unix)]
            None if sibling_native.is_file() => Ok(ResolvedCollector {
                reported: sibling_native.clone(),
                wine_collector: sibling_enhanced.is_file().then_some(sibling_enhanced),
                native_collector: Some(sibling_native),
            }),
            None if sibling_enhanced.is_file() => Ok(ResolvedCollector {
                reported: sibling_enhanced.clone(),
                wine_collector: Some(sibling_enhanced),
                #[cfg(unix)]
                native_collector: None,
            }),
            None => Err(Error::CollectorMissing {
                path: sibling_enhanced.display().to_string(),
            }),
        },
    }
}

#[cfg(test)]
fn resolve_collector(
    overlay: &Path,
    settings: &Settings,
) -> Result<(PathBuf, Option<PathBuf>), Error> {
    let resolved = resolve_collector_plan(overlay, settings)?;
    #[cfg(unix)]
    let extra = resolved.native_collector.or(resolved.wine_collector);
    #[cfg(windows)]
    let extra = resolved.wine_collector;
    Ok((resolved.reported, extra))
}

#[cfg(windows)]
fn command(
    overlay: &Path,
    settings: &Settings,
    collector: Option<&Path>,
    operators: Option<&Path>,
) -> Result<Command, Error> {
    let mut command = Command::new(overlay);
    command
        .args(settings.overlay_args(
            collector.map(Into::into),
            settings.output_dir().map(Into::into),
            operators.map(Into::into),
        ))
        .args(["--live", "--initial-update"]);
    Ok(command)
}

#[cfg(windows)]
mod job {
    use crate::error::Error;
    use std::{
        io,
        os::windows::{
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
            process::CommandExt,
        },
        process::{Child, Command},
        ptr::{null, null_mut},
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation,
                QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
            },
            Threading::{
                CREATE_SUSPENDED, OpenProcess, OpenThread, PROCESS_SYNCHRONIZE, ResumeThread,
                THREAD_SUSPEND_RESUME, WaitForSingleObject,
            },
        },
    };

    /// How long Stop waits for the job's processes to exit once it ends them.
    const EXIT_WAIT: Duration = Duration::from_secs(5);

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

    /// Starts `command` suspended and lets it run only once it is in `job`, so it never runs, or
    /// starts the collector, outside the job.
    pub fn spawn(job: &OwnedHandle, command: &mut Command) -> io::Result<Child> {
        let mut child = command.creation_flags(CREATE_SUSPENDED).spawn()?;
        // SAFETY: Both handles are open for the duration of the call.
        let joined =
            if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0
            {
                Err(io::Error::last_os_error())
            } else {
                resume(child.id())
            };
        if let Err(error) = joined {
            let _ = child.kill();
            return Err(error);
        }
        Ok(child)
    }

    /// Resumes the only thread of a process started suspended; `Child` keeps no thread handle.
    fn resume(process: u32) -> io::Result<()> {
        // SAFETY: Snapshots every thread; the handle is owned right below.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: A valid handle that nothing else owns.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        // SAFETY: `entry` is a valid out pointer with its size set.
        let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == process {
                // SAFETY: Opens a thread by ID; the handle is owned right below.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: A valid handle that nothing else owns.
                let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
                // SAFETY: The handle is open with THREAD_SUSPEND_RESUME.
                if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                return Ok(());
            }
            // SAFETY: As for Thread32First.
            more = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) } != 0;
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the overlay's thread was not found",
        ))
    }

    /// Ends every process in the job, also one that joins meanwhile, and returns once none is
    /// left running and each has closed its handles, which frees the collector's single-instance
    /// lock.
    pub fn end(job: &OwnedHandle) -> Result<(), Error> {
        let deadline = Instant::now() + EXIT_WAIT;
        loop {
            // Open them before ending them: a process handle is signalled only after its handles
            // are closed.
            let running: Vec<_> = members(job)
                .map_err(Error::stop)?
                .into_iter()
                .filter(|member| !signalled(member, Duration::ZERO))
                .collect();
            if running.is_empty() {
                return Ok(());
            }
            // SAFETY: The job handle is open.
            if unsafe { TerminateJobObject(job.as_raw_handle(), 1) } == 0 {
                return Err(Error::stop(io::Error::last_os_error()));
            }
            for member in &running {
                if !signalled(member, deadline.saturating_duration_since(Instant::now())) {
                    return Err(Error::StopTimedOut);
                }
            }
        }
    }

    /// Whether the process exits within `timeout`, which is at most `EXIT_WAIT`.
    fn signalled(process: &OwnedHandle, timeout: Duration) -> bool {
        // SAFETY: The handle is open with SYNCHRONIZE access.
        let waited =
            unsafe { WaitForSingleObject(process.as_raw_handle(), timeout.as_millis() as u32) };
        waited == WAIT_OBJECT_0
    }

    /// The job's processes, including those of jobs nested in it such as the overlay's own.
    fn members(job: &OwnedHandle) -> io::Result<Vec<OwnedHandle>> {
        // Two `u32` counts, then the IDs: room for far more than the overlay and the collector.
        let mut list = [0usize; 64];
        // SAFETY: The buffer is aligned for the structure, its size is given, and it outlives the
        // call.
        let queried = unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                list.as_mut_ptr().cast(),
                size_of_val(&list) as u32,
                null_mut(),
            )
        };
        if queried == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: The call filled in the structure at the start of the buffer.
        let count = unsafe {
            (*list.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>()).NumberOfProcessIdsInList
        } as usize;
        Ok(list[1..=count]
            .iter()
            .filter_map(|&id| {
                // SAFETY: Opens a process by ID; null means it has exited meanwhile.
                let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, id as u32) };
                // SAFETY: A valid handle that nothing else owns.
                (!process.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(process) })
            })
            .collect())
    }
}

#[cfg(unix)]
fn command(
    overlay: &Path,
    settings: &Settings,
    collector: Option<&Path>,
    operators: Option<&Path>,
) -> Result<Command, Error> {
    let session = proton::Session::find()?;
    let collector = collector.map(|path| proton::windows_path(path).into());
    let output = settings
        .output_dir()
        .map(|dir| proton::windows_path(&dir).into());
    let operators = operators.map(|path| proton::windows_path(path).into());
    let mut command = session.command();
    command
        .arg(proton::windows_path(overlay))
        .args(settings.overlay_args(collector, output, operators))
        .args(["--live", "--initial-update"])
        .env(proton::STARTER_VAR, std::process::id().to_string());
    Ok(command)
}

/// Ends the overlays and collectors started by a GUI that `accept` takes, given its process ID,
/// and `child` (Wine wrapper / overlay) when given. Sends `SIGTERM` first so native hook
/// collectors can cleanly uninstall detours before escalating to `SIGKILL`.
#[cfg(unix)]
fn end(accept: &dyn Fn(u32) -> bool, mut child: Option<&mut Child>) -> Result<(), Error> {
    use std::{thread::sleep, time::Duration};
    for (signal, polls) in [(libc::SIGTERM, 25usize), (libc::SIGKILL, 50usize)] {
        if let Some(child) = child.as_deref_mut()
            && child.try_wait().map_err(Error::stop)?.is_none()
        {
            let pid = child.id() as libc::pid_t;
            // SAFETY: Signals our own spawned child process.
            let _ = unsafe { libc::kill(pid, signal) };
        }
        for pid in proton::started_by(accept).map_err(Error::stop)? {
            // SAFETY: Signals an overlay or collector started by a GUI that `accept` takes.
            if unsafe { libc::kill(pid, signal) } != 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(Error::stop(error));
                }
            }
        }
        for _ in 0..polls {
            let child_gone = match child.as_deref_mut() {
                Some(child) => child.try_wait().map_err(Error::stop)?.is_some(),
                None => true,
            };
            if child_gone && proton::started_by(accept).map_err(Error::stop)?.is_empty() {
                return Ok(());
            }
            sleep(Duration::from_millis(100));
        }
    }
    Err(Error::StopTimedOut)
}

#[cfg(unix)]
mod native_bridge {
    use crate::{live::InputBridge, settings::Settings};
    use std::{
        fs::{self, OpenOptions},
        io::{self, BufRead, BufReader, Write},
        os::unix::fs::OpenOptionsExt,
        path::{Path, PathBuf},
        process::{Child, ChildStdin, Command, Stdio},
        sync::{
            Arc, Condvar, Mutex, PoisonError,
            atomic::{AtomicU32, AtomicU64},
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    };

    pub const CAMERA_FILE_ENV: &str = "ARKNIGHTS_DAMAGE_CAMERA_FILE";
    const CAMERA_SIGNATURE: u32 = u32::from_le_bytes(*b"ADC3");

    #[repr(C)]
    struct CameraFilePage {
        signature: AtomicU32,
        hz: AtomicU32,
        epoch: AtomicU64,
        sequence: AtomicU64,
        sampled_epoch: AtomicU64,
        stamp_ms: AtomicU64,
        stream_id: AtomicU64,
        round_marker: AtomicU64,
        board: AtomicU64,
        state: AtomicU32,
        pose: [AtomicU32; 8],
    }

    pub fn create_camera_file(overlay_id: u64, hz: u32) -> io::Result<PathBuf> {
        use std::io::Read;
        // Must live under `/tmp` (not `XDG_RUNTIME_DIR`): Steam Proton's pressure-vessel
        // container uses a private tmpfs for `/run/user/$UID` while sharing `/tmp` with the host.
        // Use O_CREAT | O_EXCL (`create_new`) with a random token suffix in world-writable `/tmp`.
        let mut buf = vec![0u8; size_of::<CameraFilePage>()];
        let clamped_hz = if (1..=adc_core::protocol::MAX_HZ).contains(&hz) {
            hz
        } else {
            adc_core::protocol::DEFAULT_CAMERA_HZ
        };
        buf[0..4].copy_from_slice(&CAMERA_SIGNATURE.to_le_bytes());
        buf[4..8].copy_from_slice(&clamped_hz.to_le_bytes());

        for attempt in 0..8u32 {
            let mut nonce = [0u8; 8];
            if let Ok(mut rng) = fs::File::open("/dev/urandom") {
                let _ = rng.read_exact(&mut nonce);
            } else {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos() as u64;
                nonce = nanos.wrapping_add(u64::from(attempt)).to_le_bytes();
            }
            let suffix = u64::from_le_bytes(nonce);
            let path = std::env::temp_dir().join(format!(
                "adc-cam-{}-{overlay_id}-{suffix:016x}.bin",
                std::process::id()
            ));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(mut file) => {
                    if let Err(err) = file.write_all(&buf).and_then(|()| file.flush()) {
                        let _ = fs::remove_file(&path);
                        return Err(err);
                    }
                    return Ok(path);
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate unique camera file in /tmp",
        ))
    }

    #[derive(Clone)]
    pub struct ControlSender(Arc<Mutex<Option<ChildStdin>>>);

    impl ControlSender {
        pub fn send(&self, byte: u8) {
            let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(stdin) = guard.as_mut() {
                if stdin.write_all(&[byte]).is_ok() {
                    let _ = stdin.flush();
                }
                if byte == adc_core::protocol::STOP {
                    *guard = None;
                }
            }
        }
    }

    pub struct NativeBridge {
        pid: u32,
        stdin: Arc<Mutex<Option<ChildStdin>>>,
        waiter: Option<JoinHandle<()>>,
        camera_file: PathBuf,
    }

    impl NativeBridge {
        pub fn spawn(
            exe: &Path,
            camera_file: PathBuf,
            settings: &Settings,
            overlay_input: InputBridge,
        ) -> io::Result<Self> {
            let sample_hz = settings
                .overlay
                .get("sampleHz")
                .and_then(|v| v.as_u64())
                .map(|v| (v as u32).clamp(1, adc_core::protocol::MAX_HZ))
                .unwrap_or(adc_core::protocol::DEFAULT_SAMPLE_HZ);
            let record_captures = settings
                .overlay
                .get("recordCaptures")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut cmd = Command::new(exe);
            cmd.env(adc_core::protocol::OVERLAY_ENV, "1")
                .env(super::proton::STARTER_VAR, std::process::id().to_string())
                .env(CAMERA_FILE_ENV, &camera_file)
                .arg("--sample-hz")
                .arg(sample_hz.to_string())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            if let Some(dir) = settings.output_dir() {
                cmd.arg("--output-dir").arg(dir);
            }
            if record_captures {
                cmd.arg("--record-captures");
            }
            let mut child: Child = match cmd.spawn() {
                Ok(child) => child,
                Err(error) => {
                    let _ = fs::remove_file(&camera_file);
                    return Err(error);
                }
            };
            let pid = child.id();
            let stdin = Arc::new(Mutex::new(child.stdin.take()));
            let stdout = child.stdout.take().expect("native collector stdout is piped");
            let stderr = child.stderr.take().expect("native collector stderr is piped");

            // Steady-state ticks emit only `stdout` JSONL (`adc-state` is deduplicated on phase
            // transitions matching `adc-core/src/stream.rs`). `out_thread` forwards immediately
            // without waiting; `err_thread` only waits briefly on phase transitions out of
            // `Phase::Capturing` so the preceding JSONL row reaches `overlay.exe` first.
            #[derive(Default)]
            struct StreamOrder {
                stream_id: u64,
                entry_seq: u64,
                in_capturing: bool,
                closed: bool,
            }
            let order = Arc::new((Mutex::new(StreamOrder::default()), Condvar::new()));

            fn json_u64_field(line: &str, key: &str) -> Option<u64> {
                let start = line.find(key)? + key.len();
                let digits = line[start..].trim_start();
                let end = digits
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(digits.len());
                digits[..end].parse().ok()
            }

            let cleanup_on_err = |child: &mut Child, cam: &Path| {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(cam);
            };

            let out_input = overlay_input.clone();
            let out_order = Arc::clone(&order);
            let out_thread = match thread::Builder::new()
                .name("native-collector-stdout".into())
                .spawn(move || {
                    let mut reader = BufReader::new(stdout);
                    let mut line = String::new();
                    let mut ready = false;
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                let trimmed = line.trim_end_matches(['\r', '\n']);
                                if trimmed.is_empty() {
                                    continue;
                                }
                                if !ready {
                                    out_input.wait_ready();
                                    ready = true;
                                }
                                let sid = json_u64_field(trimmed, "\"stream_id\":");
                                let seq = json_u64_field(trimmed, "\"sequence\":");
                                if out_input.send_line(&format!("feed-entry {trimmed}")).is_err() {
                                    break;
                                }
                                if let Some(seq) = seq {
                                    let (lock, cvar) = &*out_order;
                                    let mut guard =
                                        lock.lock().unwrap_or_else(PoisonError::into_inner);
                                    if let Some(sid) = sid
                                        && sid != guard.stream_id
                                    {
                                        guard.stream_id = sid;
                                        guard.entry_seq = seq;
                                    } else {
                                        guard.entry_seq = guard.entry_seq.max(seq);
                                    }
                                    cvar.notify_all();
                                }
                            }
                        }
                    }
                    let (lock, cvar) = &*out_order;
                    lock.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .closed = true;
                    cvar.notify_all();
                }) {
                Ok(t) => t,
                Err(error) => {
                    cleanup_on_err(&mut child, &camera_file);
                    return Err(error);
                }
            };

            let err_input = overlay_input.clone();
            let err_order = Arc::clone(&order);
            let err_thread = match thread::Builder::new()
                .name("native-collector-stderr".into())
                .spawn(move || {
                    let mut reader = BufReader::new(stderr);
                    let mut line = String::new();
                    let mut ready = false;
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                let trimmed = line.trim_end_matches(['\r', '\n']);
                                if trimmed.is_empty() {
                                    continue;
                                }
                                if !ready {
                                    err_input.wait_ready();
                                    ready = true;
                                }
                                let event = trimmed
                                    .strip_prefix(adc_core::protocol::EVENT_PREFIX)
                                    .and_then(|json| {
                                        serde_json::from_str::<adc_core::protocol::Event>(json).ok()
                                    });
                                if let Some(ev) = event
                                    && ev.sequence > 1
                                {
                                    let (lock, cvar) = &*err_order;
                                    let deadline = Instant::now() + Duration::from_millis(40);
                                    let mut guard =
                                        lock.lock().unwrap_or_else(PoisonError::into_inner);
                                    while !guard.closed
                                        && guard.in_capturing
                                        && guard.stream_id == ev.stream_id
                                        && guard.entry_seq < ev.sequence - 1
                                    {
                                        let left =
                                            deadline.saturating_duration_since(Instant::now());
                                        if left.is_zero() {
                                            break;
                                        }
                                        let (next, res) = cvar
                                            .wait_timeout(guard, left)
                                            .unwrap_or_else(PoisonError::into_inner);
                                        guard = next;
                                        if res.timed_out() {
                                            break;
                                        }
                                    }
                                }
                                if err_input.send_line(&format!("feed-state {trimmed}")).is_err() {
                                    break;
                                }
                                if let Some(ev) = event {
                                    let (lock, cvar) = &*err_order;
                                    let mut guard =
                                        lock.lock().unwrap_or_else(PoisonError::into_inner);
                                    if ev.stream_id != guard.stream_id {
                                        guard.stream_id = ev.stream_id;
                                        guard.entry_seq = 0;
                                    }
                                    guard.in_capturing =
                                        ev.phase == adc_core::protocol::Phase::Capturing;
                                    cvar.notify_all();
                                }
                            }
                        }
                    }
                    let (lock, cvar) = &*err_order;
                    lock.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .closed = true;
                    cvar.notify_all();
                }) {
                Ok(t) => t,
                Err(error) => {
                    cleanup_on_err(&mut child, &camera_file);
                    let _ = out_thread.join();
                    return Err(error);
                }
            };

            let waiter = match thread::Builder::new()
                .name("native-collector-wait".into())
                .spawn(move || {
                    let status = child.wait().ok();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    overlay_input.wait_ready();
                    let code = status.and_then(|s| s.code());
                    let code_str = code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "none".to_owned());
                    let cmd = if adc_core::protocol::is_fallback_exit_code(code) {
                        format!("feed-fallback {code_str}")
                    } else {
                        format!("feed-exit {code_str}")
                    };
                    let _ = overlay_input.send_line(&cmd);
                }) {
                Ok(t) => t,
                Err(error) => {
                    // `child` moved into the closure above only on success; unreachable here if
                    // `spawn` fails, except Rust moves `child` into the FnOnce before returning
                    // Err — clean up via PID + camera_file.
                    let _ = unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
                    let _ = fs::remove_file(&camera_file);
                    return Err(error);
                }
            };

            Ok(Self {
                pid,
                stdin,
                waiter: Some(waiter),
                camera_file,
            })
        }

        pub fn control_sender(&self) -> ControlSender {
            ControlSender(Arc::clone(&self.stdin))
        }

        pub fn stop(&mut self) {
            self.control_sender().send(adc_core::protocol::STOP);
            let _ = self
                .stdin
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(waiter) = self.waiter.take() {
                let deadline = Instant::now() + Duration::from_millis(600);
                while !waiter.is_finished() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                if !waiter.is_finished() {
                    // SAFETY: Signals our own spawned native collector child.
                    let _ = unsafe { libc::kill(self.pid as libc::pid_t, libc::SIGTERM) };
                    // Stay comfortably below the overlay's 1500ms `STOP_GRACE` so a forced kill
                    // still delivers `feed-exit none` before the overlay times out.
                    let term_deadline = Instant::now() + Duration::from_millis(600);
                    while !waiter.is_finished() && Instant::now() < term_deadline {
                        thread::sleep(Duration::from_millis(10));
                    }
                    if !waiter.is_finished() {
                        let _ = unsafe { libc::kill(self.pid as libc::pid_t, libc::SIGKILL) };
                    }
                }
                let _ = waiter.join();
            }
            let _ = fs::remove_file(&self.camera_file);
        }
    }

    impl Drop for NativeBridge {
        fn drop(&mut self) {
            self.stop();
        }
    }
}

#[cfg(unix)]
mod proton {
    use crate::error::Error;
    use std::{
        fs, io,
        os::unix::fs::MetadataExt,
        path::{Path, PathBuf},
        process::Command,
    };

    const GAME_COMM: &str = "Arknights.exe";
    /// Set to this GUI's process ID on what it starts. Wine starts every process with the Unix
    /// environment of the one starting it, so the collector that the overlay starts has it too.
    pub const STARTER_VAR: &str = "ARKNIGHTS_DAMAGE_GUI";
    /// Variables that belong to one Wine process rather than the session.
    const PER_PROCESS: [&str; 4] = [
        "WINESERVERSOCKET",
        "WINEPRELOADRESERVE",
        "WINELOADERNOEXEC",
        "WINEDEBUG",
    ];

    /// The running game's Wine/Proton session: same runner, prefix and sync mode, so programs
    /// started through it share the game's wineserver. Supports Steam Proton as well as generic
    /// Wine runners (Lutris, Bottles, Heroic, GE-Wine, system Wine).
    #[derive(Debug, PartialEq)]
    pub struct Session {
        wine: PathBuf,
        vars: Vec<(String, String)>,
    }

    fn wine_from_exe(exe: &Path) -> Option<PathBuf> {
        let dir = exe.parent()?;
        [
            dir.join("wine"),
            dir.join("wine64"),
            dir.join("../bin/wine"),
            dir.join("../bin/wine64"),
        ]
        .into_iter()
        .find(|candidate| candidate.is_file())
    }

    impl Session {
        pub fn find() -> Result<Self, Error> {
            let mut games = Vec::new();
            for (_, path) in processes().map_err(Error::start)? {
                // Another user's process of that name is not this user's game: its environment
                // cannot be read, and it must not keep the overlay from starting.
                if own(&path)
                    && fs::read_to_string(path.join("comm"))
                        .is_ok_and(|comm| comm.trim() == GAME_COMM)
                {
                    games.push(path);
                }
            }
            match games.as_slice() {
                [] => Err(Error::GameNotRunning),
                [game] => {
                    let environ = fs::read(game.join("environ")).map_err(Error::start)?;
                    let exe = fs::read_link(game.join("exe")).ok();
                    Self::from_environ_and_exe(&environ, exe.as_deref(), true)
                        .map_err(|variable| Error::GameEnvironment { variable })
                }
                _ => Err(Error::MultipleGames),
            }
        }

        /// Fails with the name of a missing variable.
        #[cfg(test)]
        pub fn from_environ(environ: &[u8]) -> Result<Self, &'static str> {
            Self::from_environ_and_exe(environ, None, false)
        }

        /// Resolves the Wine executable from `STEAM_COMPAT_TOOL_PATHS`, `WINELOADER`/`WINE`,
        /// `/proc/<pid>/exe`'s runner directory, or system `/usr/bin/wine` (when `allow_system`).
        pub fn from_environ_and_exe(
            environ: &[u8],
            exe: Option<&Path>,
            allow_system: bool,
        ) -> Result<Self, &'static str> {
            let mut proton_runner = None;
            let mut wine_loader = None;
            let mut wine_env = None;
            let mut vars = Vec::new();
            for entry in environ.split(|&b| b == 0).filter(|entry| !entry.is_empty()) {
                let entry = String::from_utf8_lossy(entry);
                let Some((name, value)) = entry.split_once('=') else {
                    continue;
                };
                if name == "STEAM_COMPAT_TOOL_PATHS" {
                    proton_runner = value
                        .split(':')
                        .next()
                        .filter(|path| !path.is_empty())
                        .map(|p| PathBuf::from(p).join("files/bin/wine"));
                } else if name == "WINELOADER" && !value.is_empty() {
                    wine_loader = Some(PathBuf::from(value));
                } else if name == "WINE" && !value.is_empty() {
                    wine_env = Some(PathBuf::from(value));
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
                return Err("WINEPREFIX");
            }
            let usable = |p: PathBuf| (!allow_system || p.is_file()).then_some(p);
            let wine = proton_runner
                .and_then(usable)
                .or_else(|| wine_loader.and_then(usable))
                .or_else(|| wine_env.and_then(usable))
                .or_else(|| exe.and_then(wine_from_exe))
                .or_else(|| {
                    allow_system
                        .then(|| PathBuf::from("/usr/bin/wine"))
                        .filter(|p| p.is_file())
                })
                .ok_or("STEAM_COMPAT_TOOL_PATHS")?;
            Ok(Self { wine, vars })
        }

        pub fn command(&self) -> Command {
            let mut command = Command::new(&self.wine);
            command
                .env_clear()
                .envs(self.vars.iter().map(|(name, value)| (name, value)))
                .env("PATH", "/usr/bin:/bin")
                .env("WINEDEBUG", "-all");
            command
        }
    }

    /// Whether the process at `path` in `/proc` runs as this user.
    fn own(path: &Path) -> bool {
        // SAFETY: geteuid has no preconditions and cannot fail.
        fs::metadata(path).is_ok_and(|process| process.uid() == unsafe { libc::geteuid() })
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

    /// Overlays and collectors that a GUI accepted by `accept`, given its process ID, started.
    /// Shared Wine processes this GUI happened to start, such as `wineserver`, are not among them.
    pub fn started_by(accept: &dyn Fn(u32) -> bool) -> io::Result<Vec<libc::pid_t>> {
        Ok(processes()?
            .into_iter()
            .filter(|(_, path)| {
                // A process that exits meanwhile, or belongs to another user, has no readable
                // command line or environment; it is not ours to end.
                fs::read(path.join("environ")).is_ok_and(|environ| {
                    starter(&environ).is_some_and(accept)
                        && (has_env(&environ, super::native_bridge::CAMERA_FILE_ENV)
                            || fs::read(path.join("cmdline")).is_ok_and(|cmdline| {
                                [
                                    super::OVERLAY_EXE,
                                    super::COLLECTOR_EXE,
                                    super::ENHANCED_COLLECTOR_EXE,
                                    super::NATIVE_ENHANCED_COLLECTOR,
                                ]
                                .into_iter()
                                .any(|program| runs_program(&cmdline, program))
                                    || runs_as_collector(&cmdline)
                            }))
                })
            })
            .map(|(pid, _)| pid)
            .collect())
    }

    /// Whether one of the arguments is `program` in any folder, as a GUI started from another
    /// folder runs it from there. A new Wine process first carries its parent's arguments, then
    /// the loader's with the program second, and only then its own with the program first; Stop
    /// must find it at every stage.
    fn runs_program(cmdline: &[u8], program: &str) -> bool {
        cmdline.split(|&b| b == 0).any(|arg| {
            arg.rsplit(|&b| b == b'\\' || b == b'/')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(program.as_bytes()))
        })
    }

    /// Whether the process has the options the overlay gives every collector. An external one
    /// can have any file name, and the settings may name another one by the next Start.
    fn runs_as_collector(cmdline: &[u8]) -> bool {
        let has = |option: &[u8]| cmdline.split(|&b| b == 0).any(|arg| arg == option);
        has(b"--output-dir") && has(b"--sample-hz")
    }

    fn has_env(environ: &[u8], key: &str) -> bool {
        environ
            .split(|&b| b == 0)
            .filter_map(|entry| std::str::from_utf8(entry).ok()?.split_once('='))
            .any(|(name, value)| name == key && !value.is_empty())
    }

    /// The GUI process ID in a process's environment.
    fn starter(environ: &[u8]) -> Option<u32> {
        environ
            .split(|&b| b == 0)
            .filter_map(|entry| std::str::from_utf8(entry).ok()?.split_once('='))
            .find(|(name, _)| *name == STARTER_VAR)
            .and_then(|(_, value)| value.parse().ok())
    }

    pub fn is_running(pid: u32) -> bool {
        Path::new(&format!("/proc/{pid}")).exists()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn session_keeps_shared_wine_state_and_the_first_runner() {
            let environ = b"HOME=/home/u\0WINEPREFIX=/p/pfx/\0WINEFSYNC=1\0WINESERVERSOCKET=30\0\
                WINEDEBUG=+all\0PATH=/x\0STEAM_COMPAT_TOOL_PATHS=/r/proton:/r/runtime\0";
            let session = Session::from_environ(environ).unwrap();
            assert_eq!(session.wine, PathBuf::from("/r/proton/files/bin/wine"));
            let names: Vec<&str> = session.vars.iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!(names, ["HOME", "WINEPREFIX", "WINEFSYNC"]);
        }

        #[test]
        fn session_accepts_generic_wine_loader_without_steam_compat() {
            let environ = b"WINEPREFIX=/p/pfx\0WINELOADER=/opt/lutris/wine/bin/wine\0";
            let session = Session::from_environ(environ).unwrap();
            assert_eq!(session.wine, PathBuf::from("/opt/lutris/wine/bin/wine"));
        }

        #[test]
        fn session_requires_a_prefix_and_a_runner() {
            assert!(Session::from_environ(b"STEAM_COMPAT_TOOL_PATHS=/r\0").is_err());
            assert!(Session::from_environ(b"WINEPREFIX=/p\0").is_err());
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn this_process_is_its_users_own_and_a_missing_one_is_not() {
            assert!(own(Path::new("/proc/self")));
            assert!(!own(Path::new("/proc/0")));
        }

        #[test]
        fn unix_paths_map_to_drive_z() {
            assert_eq!(
                windows_path(Path::new("/tmp/adc/x.exe")),
                r"Z:\tmp\adc\x.exe"
            );
        }

        #[test]
        fn reads_the_gui_that_started_a_process() {
            assert_eq!(
                starter(b"HOME=/h\0ARKNIGHTS_DAMAGE_GUI=4242\0WINEFSYNC=1\0"),
                Some(4242)
            );
            assert_eq!(starter(b"ARKNIGHTS_DAMAGE_GUI_X=1\0HOME=/h\0"), None);
            assert_eq!(starter(b"ARKNIGHTS_DAMAGE_GUI=\0"), None);
            assert_eq!(starter(b""), None);
        }

        #[test]
        fn finds_an_external_collector_whatever_its_file_name() {
            assert!(runs_as_collector(
                b"Z:\\opt\\mine.exe\0--output-dir\0Z:\\tmp\0--sample-hz\x0020\0--allow-uac\0"
            ));
            assert!(runs_as_collector(
                b"/r/files/lib/wine/x86_64-unix/wine64\0Z:\\opt\\mine.exe\0--output-dir\0Z:\\tmp\0--sample-hz\x0020\0"
            ));
            assert!(!runs_as_collector(b"x.exe\0--output-dir\0Z:\\tmp\0"));
            assert!(!runs_as_collector(b"C:\\windows\\system32\\services.exe\0"));
        }

        #[test]
        fn finds_wine_processes_by_their_program_at_every_start_stage() {
            let overlay = "arknights-damage-overlay.exe";
            // Rewritten, then in the loader, then a fork of `start.exe` that has not run it yet.
            assert!(runs_program(
                b"z:\\TMP\\dist\\Arknights-Damage-Overlay.exe\0--scale\x001.5\0",
                overlay
            ));
            assert!(runs_program(
                b"/r/files/lib/wine/x86_64-unix/wine64\0Z:\\tmp\\dist\\arknights-damage-overlay.exe\0",
                overlay
            ));
            assert!(runs_program(
                b"start.exe\0/exec\0Z:\\tmp\\dist\\arknights-damage-overlay.exe\0",
                overlay
            ));
            // A copy unpacked to another folder.
            assert!(runs_program(
                b"Z:\\home\\u\\old version\\arknights-damage-overlay.exe\0",
                overlay
            ));
            assert!(!runs_program(
                b"C:\\windows\\system32\\services.exe\0",
                overlay
            ));
            assert!(!runs_program(
                b"x.exe\0Z:\\tmp\\dist\\arknights-damage-overlay.exe.log\0",
                overlay
            ));
            assert!(!runs_program(b"", overlay));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::sync::mpsc::{self, Receiver};
    use tauri::ipc::{Channel, InvokeResponseBody};

    const WRITE_ERROR: &str =
        "Collector exited (1): write_capture: cannot create directory (os error 183)";

    // Use real stdin/stdout/stderr and the production launcher/pipe readers, without starting
    // the game or locating a Wine session. The last diagnostic is produced only after EOF.
    fn bridge(
        feed: &Feed,
        id: u64,
        wait_for_eof: bool,
        code: u8,
        detail: &str,
    ) -> (Overlay, Input) {
        #[cfg(unix)]
        let mut command = {
            let mut command = Command::new("sh");
            command.env("ADC_WAIT", if wait_for_eof { "1" } else { "0" });
            command.args(["-c", r#"printf '%s\n' "$ADC_FRAME"; if [ "$ADC_WAIT" = 1 ]; then read -r eof; fi; printf '%s\n' "$ADC_DETAIL" >&2; exit "$ADC_CODE""#]);
            command
        };
        #[cfg(windows)]
        let mut command = {
            use std::os::windows::process::CommandExt;
            let mut command = Command::new("cmd.exe");
            command
                .args(["/d", "/q", "/c"])
                .raw_arg("echo %ADC_FRAME%&");
            // A false cmd.exe IF can skip the rest of the command line, including EXIT.
            if wait_for_eof {
                command.raw_arg("set /p eof=&");
            }
            command.raw_arg("1>&2 echo %ADC_DETAIL%&exit /b %ADC_CODE%");
            command
        };
        command
            .env("ADC_FRAME", r#"live {"phase":"live","revision":1,"total":1020,"groupState":"active","round":1,"rows":[]}"#)
            .env("ADC_CODE", code.to_string())
            .env("ADC_DETAIL", detail);
        Overlay::spawn(id, PathBuf::from(COLLECTOR_EXE), command, feed, |_| {}).unwrap()
    }

    fn subscribe(feed: &Feed) -> Receiver<Value> {
        let (tx, rx) = mpsc::channel();
        feed.subscribe(Channel::new(move |body| {
            let InvokeResponseBody::Json(text) = body else {
                panic!("expected a snapshot")
            };
            tx.send(serde_json::from_str(&text).unwrap()).unwrap();
            Ok(())
        }));
        rx
    }

    fn await_live(events: &Receiver<Value>) {
        loop {
            let frame = events.recv_timeout(Duration::from_secs(5)).unwrap();
            if frame["phase"] == "live" {
                assert_eq!(frame["total"], 1020.);
                return;
            }
            assert!(frame["phase"] == "starting" || frame["phase"] == "stopped");
        }
    }

    #[test]
    fn failed_stop_preserves_final_stderr_and_a_clean_restart_clears_the_warning() {
        let session = crate::Session::default();
        let events = subscribe(&session.live);
        for (id, code, detail) in [(1, 1, WRITE_ERROR), (2, 0, "a nonfatal notice")] {
            let (overlay, input) = bridge(&session.live, id, true, code, detail);
            await_live(&events);
            let result = session.finish(overlay, Some(input));
            let final_frame = events.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(final_frame["overlayId"], id);
            assert_eq!(final_frame["total"], 1020.);
            assert_eq!(final_frame["groupState"], "lastObserved");
            if code == 0 {
                result.unwrap();
                assert_eq!(final_frame["phase"], "stopped");
                assert!(final_frame["detail"].is_null() && final_frame["diagnostic"].is_null());
            } else {
                assert!(
                    matches!(result, Err(Error::StopFailed { detail }) if detail == WRITE_ERROR)
                );
                assert_eq!(final_frame["phase"], "error");
                assert_eq!(final_frame["diagnostic"], "stopFailed");
                assert_eq!(final_frame["detail"], WRITE_ERROR);
            }
            assert!(crate::lock(&session.overlay).is_none());
        }
    }

    #[test]
    fn cleanup_of_a_spontaneous_failure_does_not_reject_the_next_start() {
        let session = crate::Session::default();
        let events = subscribe(&session.live);
        let (mut overlay, input) = bridge(&session.live, 1, false, 7, "upstream error");
        await_live(&events);
        assert_eq!(overlay.child.wait().unwrap().code(), Some(7));
        session.cleanup(overlay, Some(input)).unwrap();
        let final_frame = events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(final_frame["phase"], "error");
        assert!(final_frame["diagnostic"].is_null());
        assert_eq!(final_frame["detail"], "upstream error");

        let (next, input) = bridge(&session.live, 2, true, 0, "clean exit");
        await_live(&events);
        session.finish(next, Some(input)).unwrap();
        let stopped = events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(stopped["overlayId"], 2);
        assert_eq!(stopped["phase"], "stopped");
        assert!(stopped["detail"].is_null() && stopped["diagnostic"].is_null());
    }

    #[test]
    fn forced_cleanup_is_not_a_final_write_diagnostic() {
        let feed = Feed::default();
        let events = subscribe(&feed);
        // Hold stdin open so the child cannot finish during the zero-length grace period.
        let (mut overlay, _input) = bridge(&feed, 1, true, 0, "not written before EOF");
        await_live(&events);
        assert!(matches!(
            overlay.end_with_timeout(None, Duration::ZERO),
            Err(Error::StopForced)
        ));
        assert!(!overlay.is_running().unwrap());
        let final_frame = events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(final_frame["phase"], "error");
        assert_eq!(final_frame["diagnostic"], "stopForced");
        assert!(final_frame["detail"].is_null());
    }

    #[test]
    fn resolve_collector_uses_sibling_default_or_validates_custom_file() {
        let dir = std::env::temp_dir().join(format!("adc-launcher-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let overlay = dir.join(OVERLAY_EXE);
        let default = resolve_collector(&overlay, &Settings::default()).unwrap();
        assert_eq!(default, (dir.join(COLLECTOR_EXE), None));

        let auto_defaults = Settings {
            collector_mode: CollectorMode::Auto,
            ..Settings::default()
        };

        let missing = dir.join("missing-collector.exe");
        let missing_settings = Settings {
            collector_mode: CollectorMode::Auto,
            collector_path: missing.to_string_lossy().into_owned(),
            ..Settings::default()
        };
        assert!(matches!(
            resolve_collector(&overlay, &missing_settings),
            Err(Error::CollectorMissing { .. })
        ));

        let custom = dir.join("external-collector.exe");
        std::fs::write(&custom, b"stub").unwrap();
        let custom_settings = Settings {
            collector_mode: CollectorMode::Auto,
            collector_path: custom.to_string_lossy().into_owned(),
            ..Settings::default()
        };
        assert_eq!(
            resolve_collector(&overlay, &custom_settings).unwrap(),
            (custom.clone(), Some(custom.clone()))
        );

        // Readonly mode (including default / legacy configs without collectorMode) ignores both
        // custom paths and sibling enhanced binaries so upgrading never silently runs a sidecar.
        let sibling = dir.join(ENHANCED_COLLECTOR_EXE);
        std::fs::write(&sibling, b"enhanced").unwrap();
        assert_eq!(
            resolve_collector(&overlay, &Settings::default()).unwrap(),
            (dir.join(COLLECTOR_EXE), None)
        );
        let readonly_settings = Settings {
            collector_mode: CollectorMode::Readonly,
            collector_path: custom.to_string_lossy().into_owned(),
            ..Settings::default()
        };
        assert_eq!(
            resolve_collector(&overlay, &readonly_settings).unwrap(),
            (dir.join(COLLECTOR_EXE), None)
        );

        // Auto mode discovers a sibling enhanced collector when collector_path is empty.
        assert_eq!(
            resolve_collector(&overlay, &auto_defaults).unwrap(),
            (sibling.clone(), Some(sibling.clone()))
        );

        // Enhanced mode requires the sibling enhanced collector when collector_path is empty.
        std::fs::remove_file(&sibling).unwrap();
        let enhanced_only = Settings {
            collector_mode: CollectorMode::Enhanced,
            ..Settings::default()
        };
        assert!(matches!(
            resolve_collector(&overlay, &enhanced_only),
            Err(Error::CollectorMissing { .. })
        ));

        #[cfg(unix)]
        {
            // Native Linux ELF takes Tier 1 priority in Auto mode; sibling .exe remains Tier 2 fallback.
            let native = dir.join(NATIVE_ENHANCED_COLLECTOR);
            std::fs::write(&native, b"elf").unwrap();
            std::fs::write(&sibling, b"pe").unwrap();
            // Default (Readonly) still ignores both sibling binaries.
            assert_eq!(
                resolve_collector(&overlay, &Settings::default()).unwrap(),
                (dir.join(COLLECTOR_EXE), None)
            );
            let plan = resolve_collector_plan(&overlay, &auto_defaults).unwrap();
            assert_eq!(plan.reported, native);
            assert_eq!(plan.native_collector.as_deref(), Some(native.as_path()));
            assert_eq!(plan.wine_collector.as_deref(), Some(sibling.as_path()));

            let enhanced_plan = resolve_collector_plan(&overlay, &enhanced_only).unwrap();
            assert_eq!(
                enhanced_plan.native_collector.as_deref(),
                Some(native.as_path())
            );
            assert_eq!(
                enhanced_plan.wine_collector.as_deref(),
                Some(sibling.as_path())
            );

            // Custom native binary (non-.exe) uses native bridge without forcing Wine fallback.
            let custom_elf = dir.join("my-linux-collector");
            std::fs::write(&custom_elf, b"elf").unwrap();
            let custom_elf_settings = Settings {
                collector_mode: CollectorMode::Enhanced,
                collector_path: custom_elf.to_string_lossy().into_owned(),
                ..Settings::default()
            };
            let custom_plan = resolve_collector_plan(&overlay, &custom_elf_settings).unwrap();
            assert_eq!(
                custom_plan.native_collector.as_deref(),
                Some(custom_elf.as_path())
            );
            assert_eq!(custom_plan.wine_collector, None);

            // ADC3 shared camera file initializes signature & hz with 0600 permissions.
            let cam_path = native_bridge::create_camera_file(999, 60).unwrap();
            let raw = std::fs::read(&cam_path).unwrap();
            assert_eq!(&raw[0..4], b"ADC3");
            assert_eq!(u32::from_le_bytes(raw[4..8].try_into().unwrap()), 60);
            let _ = std::fs::remove_file(&cam_path);
        }

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn native_stop_keeps_overlay_stdin_open_for_final_entry_and_nonzero_exit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "adc-native-stop-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake_collector = dir.join("fake-native-collector");
        std::fs::write(
            &fake_collector,
            "#!/bin/sh\n\
             # Wait for STOP byte (or stdin EOF), emit a final snapshot, then fail with code 1.\n\
             IFS= read -r _ || true\n\
             printf '{\"schema_version\":5,\"final\":true}\\n'\n\
             exit 1\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&fake_collector).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_collector, perms).unwrap();

        // Spawn `cat` as a mock overlay receiving stdin lines and echoing them to stdout.
        let mut mock_overlay = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = Input::take(&mut mock_overlay);
        let cam_path = native_bridge::create_camera_file(777, 60).unwrap();
        let mut bridge = native_bridge::NativeBridge::spawn(
            &fake_collector,
            cam_path,
            &Settings::default(),
            input.bridge(),
        )
        .unwrap();
        // Complete the initial update so `InputBridge::wait_ready()` unblocks.
        input.update(1, &serde_json::Map::new()).unwrap();
        // Mirror `Overlay::end_with_timeout`: send `stop`, stop bridge while `input` is open,
        // then drop `input` to close stdin.
        input.send("stop").unwrap();
        bridge.stop();
        drop(input);

        let output = mock_overlay.wait_with_output().unwrap();
        let lines: Vec<&str> = std::str::from_utf8(&output.stdout)
            .unwrap()
            .lines()
            .collect();
        assert!(lines.contains(&"stop"), "missing stop command: {lines:?}");
        assert!(
            lines.contains(&"feed-entry {\"schema_version\":5,\"final\":true}"),
            "missing final flushed entry before EOF: {lines:?}"
        );
        assert!(
            lines.contains(&"feed-exit 1"),
            "missing real non-zero feed-exit before EOF: {lines:?}"
        );
        let stop_idx = lines.iter().position(|&l| l == "stop").unwrap();
        let entry_idx = lines
            .iter()
            .position(|&l| l == "feed-entry {\"schema_version\":5,\"final\":true}")
            .unwrap();
        let exit_idx = lines.iter().position(|&l| l == "feed-exit 1").unwrap();
        assert!(stop_idx < exit_idx && entry_idx < exit_idx, "unexpected order: {lines:?}");

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
