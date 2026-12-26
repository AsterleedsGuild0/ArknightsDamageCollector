#[cfg(not(all(windows, target_arch = "x86_64")))]
compile_error!("This collector targets Windows x86-64. The JSONL format is platform-independent.");

mod battle;
pub mod camera_link;
mod protocol;
mod record;
mod sampling;
mod uac;
mod windows;
mod worker;

use protocol::{Event, Phase};
use record::{Publication, Recorder, RoundHistory};
use sampling::{CameraConfig, Sampler, Schedule};
use std::{
    env,
    ffi::OsString,
    io::{self, IsTerminal, Write},
    ops::ControlFlow,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr::null,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{AttachFailure, Game, Target};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, SetLastError},
    System::Threading::CreateMutexW,
};
use worker::Message;

const DISCOVERY_INTERVAL: Duration = Duration::from_millis(500);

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
        uac_policy: UacPolicy,
        sample_hz: u32,
        record_captures: bool,
    },
    Worker(Vec<OsString>),
}

enum UacPolicy {
    Terminal,
    Allow,
    Deny,
}

impl UacPolicy {
    fn allows(&self, is_terminal: impl FnOnce() -> bool) -> bool {
        match self {
            Self::Terminal => is_terminal(),
            Self::Allow => true,
            Self::Deny => false,
        }
    }
}

fn interactive_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()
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
    let mut uac_policy = None;
    let mut sample_hz = None;
    let mut record_captures = false;
    while let Some(arg) = args.next() {
        if arg == "--allow-uac" || arg == "--no-uac" {
            if uac_policy.is_some() {
                return Err(invalid_argument("use only one of --allow-uac and --no-uac"));
            }
            uac_policy = Some(if arg == "--allow-uac" {
                UacPolicy::Allow
            } else {
                UacPolicy::Deny
            });
        } else if arg == "--sample-hz" && sample_hz.is_none() {
            let hz = args
                .next()
                .and_then(|value| value.to_str()?.parse::<u32>().ok())
                .filter(|hz| (1..=protocol::MAX_HZ).contains(hz))
                .ok_or_else(|| invalid_argument("--sample-hz requires an integer from 1 to 100"))?;
            sample_hz = Some(hz);
        } else if arg == "--record-captures" && !record_captures {
            record_captures = true;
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
    Ok(Invocation::Collect {
        output,
        uac_policy: uac_policy.unwrap_or(UacPolicy::Terminal),
        sample_hz: sample_hz.unwrap_or(protocol::DEFAULT_SAMPLE_HZ),
        record_captures,
    })
}

fn invalid_argument(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn run() -> io::Result<()> {
    match parse_args(env::args_os().skip(1))? {
        Invocation::Help => {
            println!(
                "Usage: arknights-damage-collector [--output-dir <directory>] [--sample-hz <1-100>] [--allow-uac | --no-uac]\n\n\
                 Records validated {} damage frames locally in batches. Ctrl+C flushes and stops.\n\
                 --sample-hz: target battle samples per second (default 20).\n\
                 Default output: %LOCALAPPDATA%\\ArknightsDamageCollector\\captures\n\
                 UAC may be requested once for a read-only worker if Windows denies the verified game's read handle.\n\
                 By default, this is allowed only when stdin, stdout and stderr are all terminals.\n\
                 --allow-uac: allow the request even without a terminal.\n\
                 --no-uac: never request UAC.",
                record::LAYOUT
            );
            Ok(())
        }
        Invocation::Worker(args) => {
            let (game_pid, pipe) =
                uac::Writer::connect(&args).map_err(|error| stage("worker_connect", error))?;
            pipe.serve(game_pid)
        }
        Invocation::Collect {
            output,
            uac_policy,
            sample_hz,
            record_captures,
        } => {
            let output = match output {
                Some(output) => output,
                None => PathBuf::from(env::var_os("LOCALAPPDATA").ok_or_else(|| {
                    io::Error::other("LOCALAPPDATA is unavailable; pass --output-dir")
                })?)
                .join("ArknightsDamageCollector")
                .join("captures"),
            };
            collect(
                output,
                uac_policy.allows(interactive_terminal),
                sample_hz,
                record_captures,
            )
        }
    }
}

fn stage(name: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{name}: {error}"))
}

fn collect(
    output: PathBuf,
    allow_uac: bool,
    sample_hz: u32,
    record_captures: bool,
) -> io::Result<()> {
    if uac::below_medium_integrity().map_err(|error| stage("check_integrity", error))? {
        // The overlay translates this message by its text (`overlay/win32/src/text.rs`).
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "check_integrity: this process runs below medium integrity, so capture did not start; its program file may carry a Low integrity label inherited from its folder, or whatever started it may run restricted",
        ));
    }
    let _instance = single_instance().map_err(|error| stage("single_instance", error))?;
    let stopped = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stopped);
    let thread = thread::current();
    ctrlc::set_handler(move || {
        signal.store(true, Ordering::Release);
        thread.unpark();
    })
    .map_err(io::Error::other)?;

    let overlay = env::var_os(protocol::OVERLAY_ENV).is_some_and(|value| value == "1");
    let mut recorder = Recorder::new(output).map_err(|error| stage("prepare_capture", error))?;
    let schedule = Schedule {
        hz: sample_hz,
        recording: !overlay || record_captures,
    };
    let result = poll(&stopped, &mut recorder, overlay, allow_uac, schedule);
    // A lost control pipe or a worker failure must not discard the previous live rows.
    recorder
        .flush()
        .map_err(|error| stage("write_capture", error))?;
    result
}

fn poll(
    stopped: &AtomicBool,
    recorder: &mut Recorder,
    overlay: bool,
    allow_uac: bool,
    mut schedule: Schedule,
) -> io::Result<()> {
    let camera = if overlay {
        let token = env::var(camera_link::ENV).map_err(io::Error::other)?;
        Some(camera_link::decode(&token).map_err(|e| stage("camera_link", e))?)
    } else {
        None
    };
    let mut monitor = Monitor::new(allow_uac, camera);
    let mut reporter = Reporter {
        overlay,
        last_notice: None,
    };
    let input = io::stdin();
    let mut stopping = false;
    loop {
        let started = Instant::now();
        stopping |= stopped.load(Ordering::Acquire);
        if overlay && !stopping {
            let mut commands = [0; 64];
            let n = uac::read_available(&input, &mut commands, 1)
                .map_err(|error| stage("overlay_control", error))?;
            stopping = controls(&commands[..n], &mut schedule)?.is_break();
        }
        // Once attached the producer owns discovery. Drain its ordered observations
        // before retiring the stream, even when Stop arrives during a long write.
        let target = match &monitor.active {
            Some(Attached {
                pid,
                source: Source::Local(_) | Source::Elevated(_),
                ..
            }) => Target::Game(*pid),
            _ if stopping => break,
            _ => windows::discover().map_err(|error| stage("discover_process", error))?,
        };
        monitor.step(
            target,
            recorder,
            &mut reporter,
            if stopping { Schedule::STOP } else { schedule },
        )?;
        // Rejection or detachment can retire a stream without a final worker message.
        if monitor.active.is_none() {
            recorder
                .flush()
                .map_err(|error| stage("write_capture", error))?;
        }
        if stopping && monitor.active.is_none() {
            break;
        }
        let interval = match monitor.active.as_ref().map(|s| &s.source) {
            Some(Source::Local(_)) => sampling::CONTROL_POLL,
            Some(Source::Elevated(_)) if stopping => Duration::from_millis(5),
            Some(_) => protocol::interval(schedule.hz).min(sampling::CONTROL_POLL),
            None => DISCOVERY_INTERVAL,
        };
        thread::park_timeout(interval.saturating_sub(started.elapsed()));
    }
    Ok(())
}

fn controls(commands: &[u8], schedule: &mut Schedule) -> io::Result<ControlFlow<()>> {
    for &command in commands {
        match command {
            protocol::STOP => return Ok(ControlFlow::Break(())),
            protocol::RECORD_OFF | protocol::RECORD_ON => {
                schedule.recording = command == protocol::RECORD_ON
            }
            rate if (1..=protocol::MAX_HZ).contains(&u32::from(rate)) => schedule.hz = rate.into(),
            _ => return Err(invalid_argument("invalid overlay control command")),
        }
    }
    Ok(ControlFlow::Continue(()))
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
enum Notice {
    NoGame,
    Ambiguous,
    Locked,
    ElevatedConnecting,
}

impl Notice {
    /// Keep the overlay's translations of these non-lifecycle notices in sync.
    fn message(self) -> &'static str {
        match self {
            Self::NoGame => "Waiting for the official Windows client.",
            Self::Ambiguous => "Multiple game clients detected; not selecting one.",
            Self::Locked => "Client or data layout unsupported; waiting for a different process.",
            Self::ElevatedConnecting => "Waiting for the authorized read-only worker.",
        }
    }
}

struct Reporter {
    overlay: bool,
    last_notice: Option<Notice>,
}

impl Reporter {
    fn notice(&mut self, notice: Notice) {
        if self.last_notice != Some(notice) {
            eprintln!("{}", notice.message());
            self.last_notice = Some(notice);
        }
    }

    fn event(&mut self, event: Event) -> io::Result<()> {
        self.last_notice = None;
        write_event(io::stderr().lock(), self.overlay, event)
    }
}

fn write_event(mut out: impl Write, overlay: bool, event: Event) -> io::Result<()> {
    if overlay {
        writeln!(
            out,
            "{}{}",
            protocol::EVENT_PREFIX,
            serde_json::to_string(&event)?
        )
    } else {
        let quality = if event.estimated {
            " Totals are estimated."
        } else {
            ""
        };
        writeln!(out, "{}{quality}", event.message())
    }
}

enum Source {
    Attaching,
    Local(Sampler),
    Elevated(uac::Session),
}

struct Attached {
    pid: u32,
    source: Source,
    stream: Stream,
}

struct Stream {
    id: u64,
    sequence: u64,
    last: Option<(u64, Phase, bool)>,
    history: RoundHistory,
}

impl Stream {
    fn new(id: u64) -> Self {
        Self {
            id,
            sequence: 0,
            last: None,
            history: RoundHistory::default(),
        }
    }

    /// The connecting notice retires the last stream on the pipe. An earlier attach
    /// attempt may already have announced this one with a Loading event.
    fn connect_worker(&mut self, last_id: &mut u64) {
        if self.sequence != 0 {
            *last_id += 1;
            *self = Self::new(*last_id);
        }
    }

    /// Consume messages as they arrive: never collapse a pipe batch into its final phase.
    fn dispatch(
        &mut self,
        messages: impl IntoIterator<Item = io::Result<Message>>,
        mut emit: impl FnMut(Event) -> io::Result<()>,
        mut append: impl FnMut(Publication<'_>) -> io::Result<()>,
    ) -> io::Result<ControlFlow<()>> {
        for message in messages {
            let message = message?;
            let stopped = matches!(message, Message::Stopped);
            let (phase, frame) = match message {
                Message::Recording(enabled) => {
                    append(Publication::Recording(enabled))
                        .map_err(|error| stage("write_capture", error))?;
                    continue;
                }
                Message::Waiting | Message::Stopped => (Phase::Loading, None),
                Message::InvalidFrame => (Phase::Rechecking, None),
                Message::State(phase) => (phase, None),
                Message::Frame(frame) => {
                    let phase = if frame.ended {
                        Phase::Settling
                    } else if frame.operators.is_empty() {
                        Phase::Starting
                    } else {
                        Phase::Capturing
                    };
                    (phase, Some(frame))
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
            let (round_marker, estimated) = frame
                .as_ref()
                .map_or((0, false), |f| (f.round_marker, f.estimated));
            let key = (round_marker, phase, estimated);
            if frame
                .as_ref()
                .is_none_or(|frame| !frame.ended && frame.operators.is_empty())
            {
                self.history.resume();
            }
            let observation = frame.and_then(|f| self.history.observe(f));
            // Sampling faster than the game can yield an identical live tick. It is
            // not a missing observation and must not reset the consumer's rate window.
            if phase == Phase::Capturing && observation.is_none() && self.last == Some(key) {
                continue;
            }
            self.sequence += 1;
            if self.last != Some(key) {
                emit(Event {
                    stream_id: self.id,
                    sequence: self.sequence,
                    round_marker,
                    phase,
                    estimated,
                })?;
                self.last = Some(key);
                // A new local group can start empty. Flush in FIFO order even if a
                // later message in this batch resumes capture before the next poll.
                if observation.is_none()
                    && (matches!(
                        phase,
                        Phase::Loading | Phase::Preparing | Phase::Restarting | Phase::Settling
                    ) || (phase == Phase::Starting && round_marker != 0))
                {
                    append(Publication::Flush).map_err(|error| stage("write_capture", error))?;
                }
            }
            if let Some(observation) = observation {
                append(Publication::Snapshot(self.id, self.sequence, observation))
                    .map_err(|error| stage("write_capture", error))?;
            }
            if stopped {
                return Ok(ControlFlow::Break(()));
            }
        }
        Ok(ControlFlow::Continue(()))
    }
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
    camera: Option<[u8; 16]>,
}

impl Monitor {
    fn new(allow_uac: bool, camera: Option<[u8; 16]>) -> Self {
        Self {
            active: None,
            rejected: None,
            stream_id: 0,
            consent: Consent(allow_uac),
            camera,
        }
    }

    fn step(
        &mut self,
        target: Target,
        recorder: &mut Recorder,
        reporter: &mut Reporter,
        schedule: Schedule,
    ) -> io::Result<()> {
        let pid = match target {
            Target::Idle => {
                self.active = None;
                self.rejected = None;
                reporter.notice(Notice::NoGame);
                return Ok(());
            }
            Target::MultipleGames => {
                self.active = None;
                reporter.notice(Notice::Ambiguous);
                return Ok(());
            }
            Target::Game(pid) => pid,
        };
        if self.rejected == Some(pid) {
            reporter.notice(Notice::Locked);
            return Ok(());
        }
        self.rejected = None;
        if self
            .active
            .as_ref()
            .is_none_or(|session| session.pid != pid)
        {
            self.stream_id += 1;
            self.active = Some(Attached {
                pid,
                source: Source::Attaching,
                stream: Stream::new(self.stream_id),
            });
        }
        let session = self.active.as_mut().expect("allocated or reused above");
        if matches!(session.source, Source::Attaching) {
            session.source = match Game::attach(pid) {
                Ok(Some(game)) => {
                    let camera = self.camera.map(|token| CameraConfig {
                        token,
                        stream_id: session.stream.id,
                    });
                    Source::Local(
                        Sampler::start(pid, game, schedule, camera)
                            .map_err(|e| stage("start_sampler", e))?,
                    )
                }
                Ok(None) => Source::Attaching,
                Err(failure) => {
                    if failure.error.kind() == io::ErrorKind::Unsupported {
                        self.reject(pid, stage(failure.stage, failure.error), reporter);
                        return Ok(());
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
                    session.stream.connect_worker(&mut self.stream_id);
                    let camera = self.camera.map(|token| CameraConfig {
                        token,
                        stream_id: session.stream.id,
                    });
                    let worker = uac::Session::launch(pid, camera).map_err(|error| {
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
                    reporter.notice(Notice::ElevatedConnecting);
                    Source::Elevated(worker)
                }
            };
        }
        let mut stdout = reporter.overlay.then(io::stdout);
        let mut append = |item: Publication<'_>| {
            recorder.apply(item, stdout.as_mut().map(|out| out as &mut dyn Write))
        };
        let mut emit = |event| reporter.event(event);
        let result = match &mut session.source {
            Source::Attaching => session
                .stream
                .dispatch([Ok(Message::Waiting)], emit, append)?,
            Source::Local(sampler) => {
                sampler.configure(schedule);
                let mut outcome = ControlFlow::Continue(());
                for _ in 0..sampling::BATCH {
                    let message = match sampler.next() {
                        Ok(Some(message)) => message,
                        Ok(None) => break,
                        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                            self.reject(pid, stage("sample_frame", error), reporter);
                            return Ok(());
                        }
                        Err(error) => return Err(stage("sample_frame", error)),
                    };
                    outcome = session
                        .stream
                        .dispatch([Ok(message)], &mut emit, &mut append)?;
                    if outcome.is_break() {
                        break;
                    }
                }
                outcome
            }
            Source::Elevated(pipe) => {
                let messages = std::iter::from_fn(|| {
                    pipe.next(schedule)
                        .map_err(|error| stage("uac_channel", error))
                        .transpose()
                })
                .take(sampling::BATCH);
                session.stream.dispatch(messages, emit, append)?
            }
        };
        if result.is_break() {
            self.active = None;
        }
        Ok(())
    }

    fn reject(&mut self, pid: u32, error: io::Error, reporter: &mut Reporter) {
        eprintln!("{error}");
        self.active = None;
        self.rejected = Some(pid);
        reporter.notice(Notice::Locked);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn local_frame(marker: u64, empty: bool, ended: bool, estimated: bool) -> Message {
        let mut operators = std::collections::BTreeMap::new();
        if !empty {
            operators.insert(
                "char_test".into(),
                record::OperatorDamage {
                    physical: 50.0,
                    arts: 0.0,
                    true_damage: 0.0,
                    elemental: 0.0,
                    healing: 0.0,
                },
            );
        }
        Message::Frame(record::Frame {
            round_marker: marker,
            frame: 10,
            game_seconds: 1.0,
            ended,
            estimated,
            local_seat: Some(1),
            operators,
            instances: Vec::new(),
            board: None,
        })
    }

    fn only_flush(item: Publication<'_>) -> io::Result<()> {
        assert!(matches!(item, Publication::Flush));
        Ok(())
    }

    #[test]
    fn a_worker_after_an_attach_retry_never_reuses_the_retired_loading_stream() -> io::Result<()> {
        let mut last_id = 1;
        let mut stream = Stream::new(last_id);
        let mut events = Vec::new();
        let mut emit = |event: Event| {
            events.push((event.stream_id, event.sequence, event.phase));
            Ok(())
        };
        let _ = stream.dispatch([Ok(Message::Waiting)], &mut emit, only_flush)?;
        stream.connect_worker(&mut last_id);
        let mut rows = Vec::new();
        let _ = stream.dispatch(
            [
                Ok(Message::Waiting),
                Ok(local_frame(1, false, false, false)),
            ],
            emit,
            |item| {
                let Publication::Snapshot(id, seq, _) = item else {
                    return only_flush(item);
                };
                rows.push((id, seq));
                Ok(())
            },
        )?;
        assert_eq!(
            events,
            [
                (1, 1, Phase::Loading),
                (2, 1, Phase::Loading),
                (2, 2, Phase::Capturing)
            ]
        );
        assert_eq!(rows, [(last_id, 2)]);
        Ok(())
    }

    #[test]
    fn pipe_batch_preserves_each_transition_and_sequences_its_snapshot() -> io::Result<()> {
        use Phase::{Capturing, Loading, Rechecking, Settling, Spectating, Starting};
        let messages = [
            Message::Waiting,
            Message::State(Starting),
            local_frame(1, true, false, false),
            local_frame(1, false, false, false),
            local_frame(1, false, false, false), // identical live tick, not a gap
            local_frame(2, false, false, false), // same phase, new round
            local_frame(2, false, false, true),  // same phase and marker, changed quality
            Message::State(Spectating),
            Message::InvalidFrame,
            local_frame(2, false, false, true),
            local_frame(2, false, false, false),
            local_frame(2, true, true, false), // ended takes precedence over empty
            Message::Stopped,
            Message::State(Starting), // belongs to no active stream after Stopped
        ];
        let mut events = Vec::new();
        let mut rows = Vec::new();
        let result = Stream::new(15).dispatch(
            messages.into_iter().map(Ok),
            |e| {
                assert_eq!(e.stream_id, 15);
                events.push((e.sequence, e.round_marker, e.phase, e.estimated));
                Ok(())
            },
            |item| {
                let Publication::Snapshot(stream, seq, obs) = item else {
                    return only_flush(item);
                };
                assert_eq!(stream, 15);
                rows.push((
                    seq,
                    obs.frame.round_marker,
                    obs.frame.estimated,
                    obs.frame.ended,
                ));
                Ok(())
            },
        )?;
        assert!(result.is_break());
        assert_eq!(
            events,
            [
                (1, 0, Loading, false),
                (2, 0, Starting, false),
                (3, 1, Starting, false),
                (4, 1, Capturing, false),
                (5, 2, Capturing, false),
                (6, 2, Capturing, true),
                (7, 0, Spectating, false),
                (8, 0, Rechecking, false),
                (9, 2, Capturing, true),
                (10, 2, Capturing, false),
                (11, 2, Settling, false),
                (12, 0, Loading, false),
            ]
        );
        assert_eq!(rows[0].0 + 1, rows[1].0);
        for &(seq, marker, phase, estimated) in &events {
            if matches!(phase, Capturing | Settling) {
                assert!(rows.contains(&(seq, marker, estimated, phase == Settling)));
            }
        }
        Ok(())
    }

    #[test]
    fn settlement_quality_changes_reach_both_transports_even_when_totals_match() -> io::Result<()> {
        let messages = [
            local_frame(1, false, false, false),
            local_frame(1, false, true, false),
            Message::InvalidFrame,
            local_frame(1, false, true, true),
            local_frame(1, false, true, true),
        ];
        let mut events = Vec::new();
        let mut rows = Vec::new();
        let result = Stream::new(1).dispatch(
            messages.into_iter().map(Ok),
            |event| {
                if event.phase == Phase::Settling {
                    events.push((event.sequence, event.estimated));
                }
                Ok(())
            },
            |item| {
                let Publication::Snapshot(_, sequence, obs) = item else {
                    unreachable!()
                };
                if obs.frame.ended {
                    rows.push((sequence, obs.frame.estimated));
                }
                Ok(())
            },
        )?;
        assert!(result.is_continue());
        assert_eq!(events, [(2, false), (4, true)]);
        assert_eq!(rows, events);
        Ok(())
    }

    #[test]
    fn fatal_worker_error_does_not_discard_earlier_transitions() {
        let mut phases = Vec::new();
        let result = Stream::new(1).dispatch(
            [
                Ok(Message::State(Phase::Paused)),
                Ok(Message::State(Phase::Restarting)),
                Ok(Message::Failure {
                    stage: "sample_frame".into(),
                    os_error: Some(5),
                    detail: "access denied".into(),
                }),
            ],
            |e| {
                phases.push(e.phase);
                Ok(())
            },
            only_flush,
        );
        assert_eq!(phases, [Phase::Paused, Phase::Restarting]);
        assert_eq!(
            result.unwrap_err().to_string(),
            "worker/sample_frame: access denied [Win32 5]"
        );
    }

    #[test]
    fn event_output_is_one_protocol_line_or_qualified_english() -> io::Result<()> {
        let event = Event {
            stream_id: 5,
            sequence: 13,
            round_marker: 2,
            phase: Phase::Capturing,
            estimated: true,
        };
        let mut line = Vec::new();
        write_event(&mut line, true, event)?;
        assert_eq!(
            line,
            format!("adc-state {}\n", serde_json::to_string(&event)?).as_bytes()
        );
        line.clear();
        write_event(&mut line, false, event)?;
        assert_eq!(
            line,
            format!("{} Totals are estimated.\n", event.message()).as_bytes()
        );
        Ok(())
    }

    #[test]
    fn a_spectator_settlement_does_not_announce_a_local_finish() -> io::Result<()> {
        let mut line = Vec::new();
        let _ = Stream::new(1).dispatch(
            [Ok(Message::State(Phase::Settling))],
            |event| write_event(&mut line, false, event),
            only_flush,
        )?;
        assert_eq!(line, b"Waiting for settlement.\n");
        Ok(())
    }

    fn parse(args: &[&str]) -> io::Result<Invocation> {
        parse_args(args.iter().map(OsString::from))
    }

    #[test]
    fn sampling_rates_are_bounded_and_live_controls_preserve_shutdown_order() {
        let Invocation::Collect { sample_hz, .. } = parse(&[]).unwrap() else {
            unreachable!()
        };
        assert_eq!(protocol::interval(sample_hz), Duration::from_millis(50));
        for (rate, millis) in [("1", 1000), ("25", 40), ("100", 10)] {
            let Invocation::Collect { sample_hz, .. } = parse(&["--sample-hz", rate]).unwrap()
            else {
                unreachable!()
            };
            assert_eq!(protocol::interval(sample_hz), Duration::from_millis(millis));
        }
        for rate in ["0", "101", "2.5", "-1", ""] {
            assert!(parse(&["--sample-hz", rate]).is_err());
        }
        assert!(parse(&["--sample-hz", "25", "--sample-hz", "50"]).is_err());
        let mut schedule = Schedule {
            hz: 50,
            recording: false,
        };
        assert!(
            controls(
                &[
                    1,
                    protocol::RECORD_ON,
                    100,
                    protocol::RECORD_OFF,
                    protocol::STOP,
                    42
                ],
                &mut schedule,
            )
            .unwrap()
            .is_break()
        );
        assert_eq!(
            schedule,
            Schedule {
                hz: 100,
                recording: false
            }
        );
        assert!(controls(&[101], &mut schedule).is_err());
    }

    #[test]
    fn uac_defaults_to_terminal_only_and_explicit_options_override_it() {
        for (args, non_interactive, interactive) in [
            (&[][..], false, true),
            (&["--allow-uac"][..], true, true),
            (&["--no-uac"][..], false, false),
        ] {
            let Invocation::Collect { uac_policy, .. } = parse(args).unwrap() else {
                panic!("expected collection for {args:?}");
            };
            for (is_terminal, allowed) in [(false, non_interactive), (true, interactive)] {
                assert_eq!(uac_policy.allows(|| is_terminal), allowed, "{args:?}");
            }
        }
    }

    #[test]
    fn uac_options_cannot_be_combined_repeated_or_consumed_as_paths() {
        assert!(matches!(
            parse(&["--output-dir", "captures", "--allow-uac"]).unwrap(),
            Invocation::Collect { output: Some(path), uac_policy: UacPolicy::Allow, .. } if path == PathBuf::from("captures")
        ));
        assert!(matches!(
            parse(&["--no-uac", "--output-dir", "captures"]).unwrap(),
            Invocation::Collect { output: Some(path), uac_policy: UacPolicy::Deny, .. } if path == PathBuf::from("captures")
        ));
        for flag in ["--allow-uac", "--no-uac"] {
            assert!(parse(&["--output-dir", flag]).is_err());
            assert!(parse(&[flag, flag]).is_err());
            assert!(parse(&["--help", flag]).is_err());
        }
        for args in [["--allow-uac", "--no-uac"], ["--no-uac", "--allow-uac"]] {
            let Err(error) = parse(&args) else {
                panic!("accepted conflicting UAC options: {args:?}");
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(
                error.to_string(),
                "use only one of --allow-uac and --no-uac"
            );
        }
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
