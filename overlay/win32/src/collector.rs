//! The collector child process. The overlay joins a kill-on-close job before starting it, so the
//! collector belongs to that job from its creation and ends with the overlay even if the overlay
//! crashes; every capture line is already flushed when that happens.
use crate::{capture::Phase, text};
use std::{
    io::{self, Read},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, ChildStderr, Command, Stdio},
    ptr::{null, null_mut},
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
    pending: Vec<u8>,
    status: String,
    phase: Option<Phase>,
    exited: bool,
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
            pending: Vec::new(),
            status: text::starting_collector().into(),
            phase: None,
            exited: false,
        })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// The collector's latest status line, or its exit summary.
    pub fn status(&self) -> &str {
        &self.status
    }

    /// The battle phase the collector last reported.
    pub fn phase(&self) -> Option<Phase> {
        self.phase
    }

    /// Takes in status lines without blocking. Returns true once the collector has exited;
    /// `status` then holds its exit summary.
    pub fn poll(&mut self) -> bool {
        if self.exited {
            return true;
        }
        let exit = self.child.try_wait().ok().flatten();
        self.read_available();
        if let Some(exit) = exit {
            // The collector is gone: drain the pipe so its last error line is not lost.
            while self.read_available() {}
            self.exited = true;
            self.status = text::collector_exited(exit.code(), text::collector_line(&self.status));
        }
        self.exited
    }

    /// Returns whether bytes were read.
    fn read_available(&mut self) -> bool {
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
        if !open {
            self.stderr = None;
            return false;
        }
        if available == 0 {
            return false;
        }
        let start = self.pending.len();
        self.pending.resize(start + available as usize, 0);
        match stderr.read(&mut self.pending[start..]) {
            Ok(read) => self.pending.truncate(start + read),
            Err(_) => {
                self.pending.truncate(start);
                self.stderr = None;
                return false;
            }
        }
        while let Some(end) = self.pending.iter().position(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(&self.pending[..end])
                .trim()
                .to_owned();
            self.pending.drain(..=end);
            if !line.is_empty() {
                if let Some(phase) = Phase::of(&line) {
                    self.phase = Some(phase);
                }
                self.status = line;
            }
        }
        true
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
