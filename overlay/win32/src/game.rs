//! Finds the official client's window and its client area in screen pixels.
use crate::{placement::Space, view::Rect};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, S_OK},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{
                ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
                MonitorFromWindow,
            },
        },
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GWL_EXSTYLE, GetClassNameW, GetClientRect, GetCursorPos,
            GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
            IsIconic, IsWindow, IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindow,
            WS_EX_LAYERED, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
        },
    },
    core::BOOL,
};

use crate::clients::{self, GAME_EXE, Target};
const GAME_CLASS: &str = "UnityWndClass";

pub enum Lookup {
    None,
    One(HWND),
    /// More than one client is running; like the collector, the overlay does not pick one.
    Many,
}

pub fn find() -> Lookup {
    let mut found: Vec<(HWND, u32)> = Vec::new();
    // SAFETY: The callback only runs during this call, while `found` is alive.
    unsafe { EnumWindows(Some(collect), (&raw mut found) as LPARAM) };
    let Some(&(hwnd, pid)) = found.first() else {
        return Lookup::None;
    };
    if found.iter().any(|&(_, other)| other != pid) {
        Lookup::Many
    } else {
        Lookup::One(hwnd)
    }
}

unsafe extern "system" fn collect(hwnd: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `find` passes a pointer to its live vector.
    let found = unsafe { &mut *(found as *mut Vec<(HWND, u32)>) };
    let mut class = [0u16; 32];
    // SAFETY: The buffer length is passed alongside the buffer.
    let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    let visible = unsafe { IsWindowVisible(hwnd) } != 0;
    if visible && String::from_utf16_lossy(&class[..length.max(0) as usize]) == GAME_CLASS {
        let mut pid = 0;
        // SAFETY: `hwnd` comes from EnumWindows and `pid` is a valid out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if is_game_process(pid) {
            found.push((hwnd, pid));
        }
    }
    1
}

fn is_game_process(pid: u32) -> bool {
    // SAFETY: A failed open returns null and is handled below.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return false;
    }
    // SAFETY: OpenProcess returned a handle that nothing else owns.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut name = [0u16; 1024];
    let mut length = name.len() as u32;
    // SAFETY: `length` holds the buffer capacity in characters.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            name.as_mut_ptr(),
            &mut length,
        )
    };
    ok != 0
        && String::from_utf16_lossy(&name[..length as usize])
            .rsplit(['\\', '/'])
            .next()
            .is_some_and(|base| base.eq_ignore_ascii_case(GAME_EXE))
}

pub fn is_alive(hwnd: HWND) -> bool {
    // SAFETY: IsWindow accepts any handle value.
    unsafe { IsWindow(hwnd) != 0 }
}

pub fn is_foreground(hwnd: HWND) -> bool {
    // SAFETY: No arguments.
    unsafe { GetForegroundWindow() == hwnd }
}

/// Restores a minimized game window and brings it forward.
pub fn show(hwnd: HWND) {
    // A second process can exist before it has a visible Unity window or a
    // collector notice. On ambiguity or a failed snapshot, leave both alone.
    let Ok(Target::Game(only)) = clients::discover() else {
        return;
    };
    let mut owner = 0;
    // SAFETY: The PID out pointer is valid. Ignore a stale or reassigned window.
    unsafe {
        if GetWindowThreadProcessId(hwnd, &mut owner) == 0 || owner != only {
            return;
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
}

/// Whether the window shows on the current desktop: visible and not cloaked, as a window on
/// another virtual desktop is. Windows in front of it do not count.
pub fn is_on_screen(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: Both calls accept any handle; `cloaked` is a valid out buffer of the size passed.
    unsafe {
        IsWindowVisible(hwnd) != 0
            && (DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            ) != S_OK
                || cloaked == 0)
    }
}

/// Screen bounds of visible, non-minimized normal windows above the game in the Z order.
/// Layered click-through windows are skipped; `WS_EX_TRANSPARENT` alone is not sufficient.
/// Returns false when the game is missing from the Z order, so the cover cannot be known.
pub fn covering(game: HWND, covered: &mut Vec<Rect>) -> bool {
    covered.clear();
    let mut front = Front {
        game,
        found: false,
        covered,
    };
    // SAFETY: The callback only runs during this call, while `front` is alive.
    unsafe { EnumWindows(Some(in_front), (&raw mut front) as LPARAM) };
    front.found
}

struct Front<'a> {
    game: HWND,
    found: bool,
    covered: &'a mut Vec<Rect>,
}

unsafe extern "system" fn in_front(hwnd: HWND, front: LPARAM) -> BOOL {
    // SAFETY: `covering` passes a pointer to its live `Front`.
    let front = unsafe { &mut *(front as *mut Front<'_>) };
    if hwnd == front.game {
        front.found = true;
        return 0;
    }
    if let Some(bounds) = covering_bounds(hwnd) {
        front.covered.push(bounds);
    }
    1
}

fn covering_bounds(hwnd: HWND) -> Option<Rect> {
    let click_through = WS_EX_LAYERED | WS_EX_TRANSPARENT;
    // SAFETY: The calls accept any handle and only read; bounds is a valid out buffer.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if style & WS_EX_TOPMOST != 0
            || style & click_through == click_through
            || !is_on_screen(hwnd)
            || IsIconic(hwnd) != 0
        {
            return None;
        }
    }
    visible_frame(hwnd)
}

impl From<RECT> for Rect {
    fn from(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

/// DWM excludes the invisible resize borders included by GetWindowRect.
pub fn visible_frame(hwnd: HWND) -> Option<Rect> {
    // SAFETY: Both out buffers point to the live RECT and invalid windows fail harmlessly.
    unsafe {
        let mut bounds = RECT::default();
        let framed = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut bounds).cast(),
            size_of::<RECT>() as u32,
        ) == S_OK;
        if !framed && GetWindowRect(hwnd, &mut bounds) == 0 {
            return None;
        }
        Some(bounds.into())
    }
}

/// Work area of the monitor with the largest intersection, excluding taskbars.
pub fn dock_space(hwnd: HWND) -> Option<Space> {
    let frame = visible_frame(hwnd)?;
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The monitor comes from the window and info is a sized out buffer.
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
    }
    Space::on_monitor(frame, info.rcWork.into(), info.rcMonitor.into())
}

/// The pointer in screen pixels, if known.
pub fn cursor() -> Option<POINT> {
    let mut cursor = POINT { x: 0, y: 0 };
    // SAFETY: `cursor` is a valid out pointer.
    (unsafe { GetCursorPos(&mut cursor) } != 0).then_some(cursor)
}

pub fn cursor_in(rect: &RECT) -> bool {
    cursor().is_some_and(|cursor| {
        (rect.left..rect.right).contains(&cursor.x) && (rect.top..rect.bottom).contains(&cursor.y)
    })
}

/// The client area in screen pixels, or `None` while the window is minimized or gone.
pub fn client_rect(hwnd: HWND) -> Option<RECT> {
    let mut client = RECT::default();
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: Out pointers are valid; the calls fail harmlessly for a destroyed window.
    let ok = unsafe {
        IsWindow(hwnd) != 0
            && IsIconic(hwnd) == 0
            && GetClientRect(hwnd, &mut client) != 0
            && ClientToScreen(hwnd, &mut origin) != 0
    };
    (ok && client.right > 0 && client.bottom > 0).then(|| RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x + client.right,
        bottom: origin.y + client.bottom,
    })
}

/// Wine exports `wine_get_version` from ntdll; Windows does not.
pub fn under_wine() -> bool {
    let ntdll: Vec<u16> = "ntdll.dll".encode_utf16().chain([0]).collect();
    // SAFETY: Both names are NUL-terminated; ntdll is always loaded.
    unsafe {
        let module = GetModuleHandleW(ntdll.as_ptr());
        !module.is_null() && GetProcAddress(module, c"wine_get_version".as_ptr().cast()).is_some()
    }
}
