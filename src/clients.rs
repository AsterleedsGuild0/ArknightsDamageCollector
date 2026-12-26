//! One client selection rule for collection and explicit window activation.
#[cfg(windows)]
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
};

pub(crate) const GAME_EXE: &str = "Arknights.exe";

pub(crate) enum Target {
    Idle,
    MultipleGames,
    Game(u32),
}

impl Target {
    fn observe(&mut self, pid: u32) {
        *self = match self {
            Self::Idle => Self::Game(pid),
            _ => Self::MultipleGames,
        };
    }
}

#[cfg(windows)]
pub(crate) fn discover() -> io::Result<Target> {
    let snapshot = snapshot(TH32CS_SNAPPROCESS, 0)?;
    let handle = snapshot.as_raw_handle();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut target = Target::Idle;
    // SAFETY: The snapshot is owned and the writable entry has its required size.
    let mut present = unsafe { Process32FirstW(handle, &mut entry) };
    while present != 0 {
        if wide_eq_ascii(wide_prefix(&entry.szExeFile), GAME_EXE) {
            target.observe(entry.th32ProcessID);
        }
        // SAFETY: The same valid snapshot and sized entry are reused.
        present = unsafe { Process32NextW(handle, &mut entry) };
    }
    end_of_snapshot()?;
    Ok(target)
}

#[cfg(windows)]
pub(crate) fn snapshot(flags: u32, pid: u32) -> io::Result<OwnedHandle> {
    // SAFETY: ToolHelp accepts these flags and PID values without borrowing any memory.
    let handle = unsafe { CreateToolhelp32Snapshot(flags, pid) };
    if handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: A successful snapshot returns a new owned CloseHandle handle.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}

#[cfg(windows)]
pub(crate) fn end_of_snapshot() -> io::Result<()> {
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
        Ok(())
    } else {
        Err(error)
    }
}

pub(crate) fn wide_prefix(terminated: &[u16]) -> &[u16] {
    terminated.split(|&c| c == 0).next().unwrap_or_default()
}

pub(crate) fn wide_eq_ascii(wide: &[u16], ascii: &str) -> bool {
    wide.len() == ascii.len()
        && wide.iter().zip(ascii.bytes()).all(|(&left, right)| {
            u8::try_from(left).is_ok_and(|left| left.eq_ignore_ascii_case(&right))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_client_without_a_window_still_makes_selection_ambiguous() {
        let mut target = Target::Idle;
        target.observe(7);
        assert!(matches!(target, Target::Game(7)));
        target.observe(8);
        assert!(matches!(target, Target::MultipleGames));
        target.observe(9);
        assert!(matches!(target, Target::MultipleGames));
    }
}
