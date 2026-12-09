#[cfg(not(all(windows, target_arch = "x86_64")))]
compile_error!("This collector targets Windows x86-64. The JSONL format is platform-independent.");

mod battle;
mod record;
mod uac;
mod windows;
mod worker;

use battle::Decoder;
use record::{Recorder, RoundHistory};
use std::{
    env,
    ffi::OsString,
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr::null,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use windows::{AttachFailure, Game, Target};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, SetLastError},
    System::Threading::CreateMutexW,
};
use worker::Message;

const POLL_INTERVAL: Duration = Duration::from_millis(500);

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

enum Invocation {
    Help,
    Collect {
        output: Option<PathBuf>,
        allow_uac: bool,
    },
    Worker(Vec<OsString>),
}

fn parse_args(args: impl IntoIterator<Item = OsString>) -> io::Result<Invocation> {
    let mut args = args.into_iter().peekable();
    if args.peek().is_some_and(|arg| arg == uac::WORKER_FLAG) {
        args.next();
        return Ok(Invocation::Worker(args.collect()));
    }
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        args.next();
        if args.next().is_none() {
            return Ok(Invocation::Help);
        }
        return Err(invalid_argument("--help does not take other options"));
    }
    let mut output = None;
    let mut allow_uac = false;
    while let Some(arg) = args.next() {
        if arg == "--allow-uac" && !allow_uac {
            allow_uac = true;
        } else if arg == "--output-dir" && output.is_none() {
            let value = args
                .next()
                .filter(|value| !value.is_empty() && !value.to_string_lossy().starts_with("--"))
                .ok_or_else(|| invalid_argument("--output-dir requires a directory"))?;
            output = Some(PathBuf::from(value));
        } else {
            return Err(invalid_argument("unknown or repeated option; see --help"));
        }
    }
    Ok(Invocation::Collect { output, allow_uac })
}

fn invalid_argument(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn run() -> io::Result<()> {
    match parse_args(env::args_os().skip(1))? {
        Invocation::Help => {
            println!(
                "Usage: arknights-damage-collector [--output-dir <directory>] [--allow-uac]\n\n\
                 Records validated {} damage frames locally. Ctrl+C stops.\n\
                 Default output: %LOCALAPPDATA%\\ArknightsDamageCollector\\captures\n\
                 --allow-uac: ask once for an elevated read-only worker if Windows denies the game read handle.",
                record::LAYOUT
            );
            Ok(())
        }
        Invocation::Worker(args) => {
            let (game_pid, mut pipe) =
                uac::Writer::connect(&args).map_err(|error| stage("worker_connect", error))?;
            worker::serve(game_pid, |message| pipe.send(message))
        }
        Invocation::Collect { output, allow_uac } => {
            let output = match output {
                Some(output) => output,
                None => PathBuf::from(env::var_os("LOCALAPPDATA").ok_or_else(|| {
                    io::Error::other("LOCALAPPDATA is unavailable; pass --output-dir")
                })?)
                .join("ArknightsDamageCollector")
                .join("captures"),
            };
            collect(output, allow_uac)
        }
    }
}

fn stage(name: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{name}: {error}"))
}

fn collect(output: PathBuf, allow_uac: bool) -> io::Result<()> {
    let _instance = single_instance().map_err(|error| stage("single_instance", error))?;
    let stopped = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stopped);
    let thread = thread::current();
    ctrlc::set_handler(move || {
        signal.store(true, Ordering::Release);
        thread.unpark();
    })
    .map_err(io::Error::other)?;

    let mut recorder = Recorder::new(output).map_err(|error| stage("prepare_capture", error))?;
    let mut monitor = Monitor::new(allow_uac);
    let mut last = None;
    while !stopped.load(Ordering::Acquire) {
        let target = windows::discover().map_err(|error| stage("discover_process", error))?;
        let status = monitor.step(target, &mut recorder)?;
        if last != Some(status) {
            eprintln!("{}", status.message());
            last = Some(status);
        }
        thread::park_timeout(POLL_INTERVAL);
    }
    Ok(())
}

fn single_instance() -> io::Result<OwnedHandle> {
    let name: Vec<u16> = "Local\\ArknightsDamageCollector"
        .encode_utf16()
        .chain([0])
        .collect();
    // An open named handle is the instance token; no wait/ownership is required.
    unsafe { SetLastError(0) };
    let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    let error = unsafe { GetLastError() };
    if handle.is_null() {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    // SAFETY: CreateMutexW returned a non-null owned handle, closed by OwnedHandle.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    if error == ERROR_ALREADY_EXISTS {
        // The overlay translates this message by its text (`overlay/win32/src/text.rs`).
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "another collector is already running",
        ));
    }
    Ok(handle)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Status {
    NoGame,
    Ambiguous,
    Locked,
    Loading,
    ElevatedConnecting,
    Rechecking,
    Capturing,
}

impl Status {
    /// The overlay translates these lines by their text (`overlay/win32/src/text.rs`); change
    /// both together.
    fn message(self) -> &'static str {
        match self {
            Self::NoGame => "Waiting for the official Windows client.",
            Self::Ambiguous => "Multiple game clients detected; not selecting one.",
            Self::Locked => "Client or data layout unsupported; waiting for a different process.",
            Self::Loading => "Waiting for a battle with operator counters.",
            Self::ElevatedConnecting => "Waiting for the authorized read-only worker.",
            Self::Rechecking => "No validated frame at this tick; nothing was written.",
            Self::Capturing => "Capturing validated damage frames.",
        }
    }
}

enum Source {
    Local(Game, Decoder),
    Elevated(uac::Session),
}

struct Attached {
    pid: u32,
    stream_id: u64,
    source: Source,
    history: RoundHistory,
    status: Status,
}

struct Consent(bool);

impl Consent {
    fn may_launch(
        &mut self,
        failure: &AttachFailure,
        is_elevated: impl FnOnce() -> io::Result<bool>,
    ) -> io::Result<bool> {
        if !self.0 || !failure.should_request_uac() || is_elevated()? {
            return Ok(false);
        }
        self.0 = false;
        Ok(true)
    }
}

struct Monitor {
    active: Option<Attached>,
    rejected: Option<u32>,
    stream_id: u64,
    consent: Consent,
}

impl Monitor {
    fn new(allow_uac: bool) -> Self {
        Self {
            active: None,
            rejected: None,
            stream_id: 0,
            consent: Consent(allow_uac),
        }
    }

    fn step(&mut self, target: Target, recorder: &mut Recorder) -> io::Result<Status> {
        let pid = match target {
            Target::Idle => {
                self.active = None;
                self.rejected = None;
                return Ok(Status::NoGame);
            }
            Target::MultipleGames => {
                self.active = None;
                return Ok(Status::Ambiguous);
            }
            Target::Game(pid) => pid,
        };
        if self.rejected == Some(pid) {
            return Ok(Status::Locked);
        }
        self.rejected = None;
        if self
            .active
            .as_ref()
            .is_none_or(|session| session.pid != pid)
        {
            self.active = None;
            let (source, status) = match Game::attach(pid) {
                Ok(Some(game)) => (Source::Local(game, Decoder::default()), Status::Loading),
                Ok(None) => return Ok(Status::Loading),
                Err(failure) => {
                    if failure.error.kind() == io::ErrorKind::Unsupported {
                        return Ok(self.reject(pid, stage(failure.stage, failure.error)));
                    }
                    if !self
                        .consent
                        .may_launch(&failure, uac::is_elevated)
                        .map_err(|error| stage("query_token", error))?
                    {
                        return Err(stage(failure.stage, failure.error));
                    }
                    eprintln!(
                        "{}; asking Windows for consent to start the read-only worker once.",
                        stage(failure.stage, failure.error)
                    );
                    let session = uac::Session::launch(pid).map_err(|error| {
                        if error.raw_os_error() == Some(1223) {
                            // The overlay rewords this message by its text
                            // (`overlay/win32/src/text.rs`).
                            io::Error::new(
                                io::ErrorKind::Interrupted,
                                "uac_launch: consent cancelled (os error 1223)",
                            )
                        } else {
                            stage("uac_launch", error)
                        }
                    })?;
                    (Source::Elevated(session), Status::ElevatedConnecting)
                }
            };
            self.stream_id += 1;
            self.active = Some(Attached {
                pid,
                stream_id: self.stream_id,
                source,
                history: RoundHistory::default(),
                status,
            });
        }
        let session = self.active.as_mut().expect("allocated or reused above");
        let batch = if matches!(session.source, Source::Elevated(_)) {
            8
        } else {
            1
        };
        for _ in 0..batch {
            let message = match &mut session.source {
                Source::Local(game, decoder) => match worker::sample(game, decoder) {
                    Ok(message) => Some(message),
                    Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                        return Ok(self.reject(pid, stage("sample_frame", error)));
                    }
                    Err(error) => return Err(stage("sample_frame", error)),
                },
                Source::Elevated(pipe) => {
                    pipe.next().map_err(|error| stage("uac_channel", error))?
                }
            };
            let Some(message) = message else { break };
            session.status = match message {
                Message::Waiting => Status::Loading,
                Message::InvalidFrame => Status::Rechecking,
                Message::Frame(frame) => {
                    let empty = frame.operators.is_empty();
                    if let Some(observation) = session.history.observe(frame) {
                        recorder
                            .append(session.stream_id, observation)
                            .map_err(|error| stage("write_capture", error))?;
                        Status::Capturing
                    } else if empty {
                        Status::Loading
                    } else {
                        Status::Capturing
                    }
                }
                Message::Stopped => {
                    self.active = None;
                    return Ok(Status::Loading);
                }
                Message::Failure {
                    stage,
                    os_error,
                    detail,
                } => {
                    let suffix = os_error
                        .map(|code| format!(" [Win32 {code}]"))
                        .unwrap_or_default();
                    return Err(io::Error::other(format!(
                        "worker/{stage}: {detail}{suffix}"
                    )));
                }
            };
        }
        Ok(session.status)
    }

    fn reject(&mut self, pid: u32, error: io::Error) -> Status {
        eprintln!("{error}");
        self.active = None;
        self.rejected = Some(pid);
        Status::Locked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> io::Result<Invocation> {
        parse_args(args.iter().map(OsString::from))
    }

    #[test]
    fn elevation_is_explicit_and_cannot_be_mistaken_for_an_output_path() {
        assert!(matches!(
            parse(&[]).unwrap(),
            Invocation::Collect {
                allow_uac: false,
                ..
            }
        ));
        assert!(matches!(
            parse(&["--output-dir", "captures", "--allow-uac"]).unwrap(),
            Invocation::Collect { output: Some(path), allow_uac: true } if path == PathBuf::from("captures")
        ));
        assert!(parse(&["--output-dir", "--allow-uac"]).is_err());
        assert!(parse(&["--allow-uac", "--allow-uac"]).is_err());
        assert!(parse(&["--help", "--allow-uac"]).is_err());
    }

    #[test]
    fn prompts_only_once_on_a_standard_token_after_verified_read_handle_denial() {
        let denied = AttachFailure {
            stage: "open_read_handle",
            error: io::Error::from_raw_os_error(5),
        };
        let signature_denied = AttachFailure {
            stage: "verify_publisher",
            error: io::Error::from_raw_os_error(5),
        };
        let not_called = || panic!("must not query elevation for this choice");
        assert!(!Consent(false).may_launch(&denied, not_called).unwrap());
        let mut consent = Consent(true);
        assert!(!consent.may_launch(&signature_denied, not_called).unwrap());
        assert!(!consent.may_launch(&denied, || Ok(true)).unwrap());
        assert!(consent.may_launch(&denied, || Ok(false)).unwrap());
        assert!(!consent.may_launch(&denied, not_called).unwrap());
    }
}
