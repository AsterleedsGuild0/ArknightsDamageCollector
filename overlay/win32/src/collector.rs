//! The child belongs to the overlay's kill-on-close job from creation. Snapshots arrive on its
//! stdout, independently of optional disk recording or the rate at which widgets are painted.
use crate::{
    camera_link,
    capture::{Board, Entry, Input},
    config::Config,
    protocol::OVERLAY_ENV,
    status::Output,
};
use std::{
    borrow::Cow,
    collections::VecDeque,
    io::{self, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, ChildStderr, Command, ExitStatus, Stdio},
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    thread,
    time::Instant,
};
use windows_sys::Win32::System::{
    JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    },
    Pipes::PeekNamedPipe,
    Threading::{CREATE_NO_WINDOW, GetCurrentProcess},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollectorExit {
    code: Option<i32>,
    success: bool,
}

impl CollectorExit {
    fn from_status(status: ExitStatus) -> Self {
        Self {
            code: status.code(),
            success: status.success(),
        }
    }

    fn from_code(code: Option<i32>) -> Self {
        Self {
            code,
            success: code == Some(0),
        }
    }

    pub fn code(&self) -> Option<i32> {
        self.code
    }

    pub fn success(&self) -> bool {
        self.success
    }
}

enum ExternalItem {
    Entry(io::Result<Entry>),
    State(String),
}

enum Backend {
    Child {
        child: Child,
        stderr: Option<ChildStderr>,
        entries: Receiver<io::Result<Entry>>,
        drained: bool,
        exit: Option<ExitStatus>,
    },
    External {
        parser: Input,
        events: VecDeque<ExternalItem>,
        exit: Option<CollectorExit>,
        finished_output: bool,
    },
}

pub struct Collector {
    backend: Backend,
    output: Output,
}

impl Collector {
    pub fn spawn(
        exe: &Path,
        output: &Path,
        config: &Config,
        camera_token: [u8; 16],
        allow_uac: bool,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let job = kill_on_close_job()?;
        // SAFETY: The job is owned above; the current-process pseudo handle needs no closing.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), GetCurrentProcess()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // This process is a member too, so closing the job would end it along with the collector,
        // before the rest of shutdown (such as removing the tray icon) runs. Keep the handle until
        // Windows closes it at exit, which then ends the collector.
        let _ = job.into_raw_handle();
        let mut command = Command::new(exe);
        command
            .env(OVERLAY_ENV, "1")
            .env(camera_link::ENV, camera_link::encode(camera_token))
            .arg("--output-dir")
            .arg(output)
            .arg("--sample-hz")
            .arg(config.sample_hz.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW);
        if allow_uac {
            command.arg("--allow-uac");
        }
        if config.record_captures {
            command.arg("--record-captures");
        }
        let mut child = command.spawn()?;
        let stderr = child.stderr.take();
        let stdout = child.stdout.take().expect("collector stdout is piped");
        let (sender, entries) = mpsc::sync_channel(64);
        thread::Builder::new()
            .name("collector-snapshots".into())
            .spawn(move || read_entries(stdout, sender, wake))?;
        Ok(Self {
            backend: Backend::Child {
                child,
                stderr,
                entries,
                drained: false,
                exit: None,
            },
            output: Output::default(),
        })
    }

    /// Collector fed by an external host process (e.g. native Linux ELF hook collector) over
    /// `feed-*` stdin commands and `control <byte>` stdout lines (`--external-feed`).
    pub fn external() -> Self {
        Self {
            backend: Backend::External {
                parser: Input::default(),
                events: VecDeque::new(),
                exit: None,
                finished_output: false,
            },
            output: Output::default(),
        }
    }

    pub fn is_external(&self) -> bool {
        matches!(self.backend, Backend::External { .. })
    }

    pub fn has_pending_external_events(&self) -> bool {
        matches!(&self.backend, Backend::External { events, .. } if !events.is_empty())
    }

    pub fn push_external_entry(&mut self, line: &str) {
        let Backend::External {
            parser, events, ..
        } = &mut self.backend
        else {
            return;
        };
        let mut raw = Vec::with_capacity(line.len() + 1);
        raw.extend_from_slice(line.as_bytes());
        raw.push(b'\n');
        if let Err(error) = parser.feed(&raw, |entry| events.push_back(ExternalItem::Entry(Ok(entry)))) {
            events.push_back(ExternalItem::Entry(Err(error)));
        }
    }

    pub fn push_external_state(&mut self, line: String) {
        if let Backend::External { events, .. } = &mut self.backend {
            events.push_back(ExternalItem::State(line));
        }
    }

    pub fn mark_external_exit(&mut self, code: Option<i32>) {
        if let Backend::External { exit, .. } = &mut self.backend
            && exit.is_none()
        {
            *exit = Some(CollectorExit::from_code(code));
        }
    }

    /// One unbuffered binary byte, not an ASCII number or a line.
    pub fn control(&mut self, byte: u8) -> io::Result<()> {
        match &mut self.backend {
            Backend::Child { child, .. } => child
                .stdin
                .as_mut()
                .expect("collector stdin is piped")
                .write_all(&[byte]),
            Backend::External { .. } => {
                let mut stdout = io::stdout().lock();
                writeln!(stdout, "control {byte}")?;
                stdout.flush()
            }
        }
    }

    pub fn next_entry(&mut self) -> Option<io::Result<Entry>> {
        match &mut self.backend {
            Backend::Child {
                entries, drained, ..
            } => {
                if *drained {
                    return None;
                }
                match entries.try_recv() {
                    Ok(entry) => Some(entry),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        *drained = true;
                        None
                    }
                }
            }
            Backend::External { events, .. } => {
                if matches!(events.front(), Some(ExternalItem::Entry(_))) {
                    match events.pop_front() {
                        Some(ExternalItem::Entry(item)) => Some(item),
                        _ => None,
                    }
                } else {
                    None
                }
            }
        }
    }

    pub fn input_drained(&self) -> bool {
        match &self.backend {
            Backend::Child { drained, .. } => *drained,
            Backend::External { events, exit, .. } => exit.is_some() && events.is_empty(),
        }
    }

    /// A child can exit while its final settlement is still buffered in our reader.
    pub fn finished(&self) -> Option<CollectorExit> {
        match &self.backend {
            Backend::Child { exit, drained, .. } => {
                exit.filter(|_| *drained).map(CollectorExit::from_status)
            }
            Backend::External { events, exit, .. } => exit.filter(|_| events.is_empty()),
        }
    }

    pub fn has_state(&self) -> bool {
        self.output.has_state()
    }

    pub fn notice(&self, board: &Board) -> Option<&str> {
        self.output.notice(board)
    }

    pub fn status(&self, board: &Board) -> Cow<'_, str> {
        self.output.message(board)
    }

    /// Apply lifecycle events even when no more counter rows arrive. Finish stderr before
    /// reporting an exit so that a final diagnostic doesn't get replaced by a broken pipe.
    pub fn poll(&mut self, board: &mut Board, now: Instant) -> bool {
        match &mut self.backend {
            Backend::Child {
                child,
                stderr,
                exit,
                ..
            } => {
                if exit.is_none() {
                    *exit = child.try_wait().ok().flatten();
                }
                let was_open = stderr.is_some();
                let mut changed = false;
                while Self::read_available_child(stderr, &mut self.output, board, now) {
                    changed = true;
                }
                if exit.is_some() && stderr.take().is_some() {
                    self.output.finish(board, now);
                }
                changed || was_open != stderr.is_some()
            }
            Backend::External {
                events,
                exit,
                finished_output,
                ..
            } => {
                let mut changed = false;
                // Drain ONLY leading `State` items up to the next `Entry` so a newer `adc-state`
                // never overtakes an unread snapshot and clears `Board::placement`.
                while matches!(events.front(), Some(ExternalItem::State(_))) {
                    if let Some(ExternalItem::State(line)) = events.pop_front() {
                        self.output.push_line(&line, board, now);
                        changed = true;
                    }
                }
                if exit.is_some() && events.is_empty() && !*finished_output {
                    *finished_output = true;
                    self.output.finish(board, now);
                    changed = true;
                }
                changed
            }
        }
    }

    fn read_available_child(
        stderr_slot: &mut Option<ChildStderr>,
        output: &mut Output,
        board: &mut Board,
        now: Instant,
    ) -> bool {
        let Some(stderr) = stderr_slot else {
            return false;
        };
        let mut available = 0u32;
        // SAFETY: Peeking an open pipe handle with no buffer only reports the byte count.
        let open = unsafe {
            PeekNamedPipe(
                stderr.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } != 0;
        if open && available == 0 {
            return false;
        }
        if open
            && output
                .read(stderr, available as usize, board, now)
                .is_ok_and(|n| n > 0)
        {
            return true;
        }
        *stderr_slot = None;
        output.finish(board, now);
        false
    }
}

/// A snapshot can exceed the small Windows pipe buffer. Keep reading while the UI paints;
/// if the consumer is slower for a sustained period, apply backpressure rather than drop rows.
fn read_entries(mut stdout: impl Read, sender: SyncSender<io::Result<Entry>>, wake: impl Fn()) {
    let mut input = Input::default();
    let mut buf = [0; 16 * 1024];
    let result = loop {
        let n = match stdout.read(&mut buf) {
            Ok(0) => break input.finish(),
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => break Err(error),
        };
        let mut connected = true;
        let result = input.feed(&buf[..n], |entry| {
            if connected {
                connected = sender.send(Ok(entry)).is_ok();
                if connected {
                    wake();
                }
            }
        });
        if !connected {
            return;
        }
        if let Err(error) = result {
            break Err(error);
        }
    };
    if let Err(error) = result {
        let _ = sender.send(Err(error));
    }
    drop(sender);
    wake();
}

fn kill_on_close_job() -> io::Result<OwnedHandle> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{capture::fixture, protocol::Phase};

    #[test]
    fn stdout_delivers_a_large_complete_row_before_its_truncated_successor() {
        let event = fixture::event(1, 1, Phase::Capturing);
        let mut row = fixture::frame(event, 1.0, 73.0);
        // A row larger than the read buffer must not need another poll or a new complete row.
        row["padding"] = "x".repeat(20 * 1024).into();
        let bytes = format!("{row}\n{{");
        thread::scope(|scope| {
            let (send, recv) = mpsc::sync_channel(1);
            scope.spawn(move || read_entries(bytes.as_bytes(), send, || {}));
            let mut board = Board::new(None);
            board.observe(recv.recv().unwrap().unwrap(), Instant::now());
            assert_eq!(board.total_damage(), 73.0);
            let Err(error) = recv.recv().unwrap() else {
                panic!("incomplete JSONL was accepted");
            };
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
            assert!(recv.recv().is_err());
        });
    }

    #[test]
    fn external_fifo_preserves_placement_across_batched_state_and_entry_pairs() {
        let mut collector = Collector::external();
        let mut board = Board::new(None);
        let now = Instant::now();
        let tile = serde_json::json!({
            "level": "Activities/ACT3AUTOCHESS/level_act3autochess_m05",
            "width": 55,
            "height": 36,
            "units": [{"key": "char_103_angel", "col": 21, "row": 24, "height": 1, "card_uid": 101, "player_index": 1}]
        });
        for seq in 1..=3u64 {
            let ev = fixture::event(seq, 1, Phase::Capturing);
            let mut row = fixture::frame(ev, seq as f64 * 0.05, seq as f64 * 100.0);
            row["local_seat"] = 1.into();
            row["board"] = tile.clone();
            collector.push_external_state(ev.to_wire_line());
            collector.push_external_entry(&row.to_string());
        }
        // Drain in lockstep just like App::tick() does: placement must stay present on every frame.
        for _ in 1..=3 {
            collector.poll(&mut board, now);
            let entry = collector.next_entry().expect("entry").expect("valid");
            board.observe(entry, now);
            assert!(
                board.placement().is_some(),
                "placement was dropped while draining batched external FIFO pairs"
            );
        }
    }

    #[test]
    fn unconfirmed_external_eof_does_not_report_success_and_confirmed_code_wins() {
        // Unconfirmed EOF (no `feed-exit` received before Quit) must fail, never succeed.
        let mut unconfirmed = Collector::external();
        unconfirmed.mark_external_exit(None);
        let exit = unconfirmed.finished().expect("unconfirmed exit");
        assert!(!exit.success());
        assert_eq!(exit.code(), None);

        // Confirmed `feed-exit 1` followed by EOF keeps exit code 1 (failure).
        let mut failed = Collector::external();
        failed.mark_external_exit(Some(1));
        failed.mark_external_exit(None);
        let exit = failed.finished().expect("failed exit");
        assert!(!exit.success());
        assert_eq!(exit.code(), Some(1));

        // Confirmed `feed-exit 0` followed by EOF preserves clean success.
        let mut ok = Collector::external();
        ok.mark_external_exit(Some(0));
        ok.mark_external_exit(None);
        let exit = ok.finished().expect("clean exit");
        assert!(exit.success());
        assert_eq!(exit.code(), Some(0));
    }

    #[test]
    fn corrupt_external_entry_surfaces_error_identically_when_drained_before_fallback() {
        let mut collector = Collector::external();
        let mut board = Board::new(None);
        let now = Instant::now();
        collector.push_external_entry("{");
        collector.poll(&mut board, now);
        assert!(matches!(collector.next_entry(), Some(Err(_))));
        assert!(!collector.has_pending_external_events());
    }
}
