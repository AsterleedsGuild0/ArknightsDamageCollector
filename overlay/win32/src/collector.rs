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

pub struct Collector {
    child: Child,
    stderr: Option<ChildStderr>,
    output: Output,
    entries: Receiver<io::Result<Entry>>,
    drained: bool,
    exit: Option<ExitStatus>,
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
            child,
            stderr,
            output: Output::default(),
            entries,
            drained: false,
            exit: None,
        })
    }

    /// One unbuffered binary byte, not an ASCII number or a line.
    pub fn control(&mut self, byte: u8) -> io::Result<()> {
        self.child
            .stdin
            .as_mut()
            .expect("collector stdin is piped")
            .write_all(&[byte])
    }

    pub fn next_entry(&mut self) -> Option<io::Result<Entry>> {
        if self.drained {
            return None;
        }
        match self.entries.try_recv() {
            Ok(entry) => Some(entry),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.drained = true;
                None
            }
        }
    }

    pub fn input_drained(&self) -> bool {
        self.drained
    }

    /// A child can exit while its final settlement is still buffered in our reader.
    pub fn finished(&self) -> Option<ExitStatus> {
        self.exit.filter(|_| self.drained)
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
        if self.exit.is_none() {
            self.exit = self.child.try_wait().ok().flatten();
        }
        let was_open = self.stderr.is_some();
        let mut changed = false;
        while self.read_available(board, now) {
            changed = true;
        }
        if self.exit.is_some() && self.stderr.take().is_some() {
            self.output.finish(board, now);
        }
        changed || was_open != self.stderr.is_some()
    }

    fn read_available(&mut self, board: &mut Board, now: Instant) -> bool {
        let Some(stderr) = &mut self.stderr else {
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
            && self
                .output
                .read(stderr, available as usize, board, now)
                .is_ok_and(|n| n > 0)
        {
            return true;
        }
        self.stderr = None;
        self.output.finish(board, now);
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
}
