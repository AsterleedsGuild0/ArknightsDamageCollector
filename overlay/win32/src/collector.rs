//! The collector child process. The overlay joins a kill-on-close job before starting it, so the
//! collector belongs to that job from its creation and ends with the overlay even if the overlay
//! crashes; every capture line is already flushed when that happens.
use crate::{capture::Board, protocol::OVERLAY_ENV, status::Output, text};
use std::{
    borrow::Cow,
    io,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, ChildStderr, Command, Stdio},
    ptr::{null, null_mut},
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
}

impl Collector {
    pub fn spawn(exe: &Path, output: &Path, allow_uac: bool) -> io::Result<Self> {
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
            .arg("--output-dir")
            .arg(output)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW);
        if allow_uac {
            command.arg("--allow-uac");
        }
        let mut child = command.spawn()?;
        let stderr = child.stderr.take();
        Ok(Self {
            child,
            stderr,
            output: Output::default(),
        })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn notice(&self, board: &Board) -> Option<&str> {
        self.output.notice(board)
    }

    pub fn status(&self, board: &Board) -> Cow<'_, str> {
        self.output.message(board)
    }

    /// Immediately apply every complete event currently in the pipe. On exit return the final
    /// diagnostic, including a last line printed just before the child closed stderr.
    pub fn poll(&mut self, board: &mut Board, now: Instant) -> Option<String> {
        let exit = self.child.try_wait().ok().flatten();
        while self.read_available(board, now) {}
        exit.map(|exit| {
            if self.stderr.take().is_some() {
                self.output.finish(board, now);
            }
            text::collector_exited(exit.code(), &self.status(board))
        })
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
