//! The layered windows widgets are drawn in: click-through, except in edit mode, where they take
//! the mouse so the user can move and scale them. No pixel is ever fully transparent, because
//! Wine with xwayland-satellite draws alpha 0 as black: each window is sized to its widget.
use crate::{paint::Painter, view::Picture, wide};
use std::{
    cell::RefCell,
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetWindowLongPtrW,
            HWND_TOPMOST, IDC_SIZEALL, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SW_HIDE,
            SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetCursor,
            SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CAPTURECHANGED, WM_LBUTTONDOWN,
            WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEWHEEL, WM_SETCURSOR, WNDCLASSEXW,
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
            WS_POPUP,
        },
    },
};

const CLASS: &str = "ArknightsDamageOverlayWidget";

/// Mouse input on a widget, which only reaches it in edit mode.
pub enum Input {
    /// A press on a widget, with where in the widget it landed, from its top-left corner.
    Press(HWND, (i32, i32)),
    /// The button went up or the widget lost the mouse.
    Release,
    /// Wheel steps, 120 per notch, positive away from the user.
    Wheel(HWND, i32),
}

thread_local! {
    static INPUT: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
}

/// The input since the last call, oldest first.
pub fn take_input() -> Vec<Input> {
    INPUT.take()
}

fn push(input: Input) {
    INPUT.with_borrow_mut(|queue| queue.push(input));
}

pub fn register() -> io::Result<()> {
    let class = wide(CLASS);
    let window_class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_proc),
        // SAFETY: Null selects this executable's module.
        hInstance: unsafe { GetModuleHandleW(null()) },
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    // SAFETY: The class structure and its name outlive the call.
    if unsafe { RegisterClassExW(&window_class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            // SAFETY: Captures the mouse for this window until the button goes up.
            unsafe { SetCapture(hwnd) };
            // The low and high words are the signed position in the window.
            let at = (
                i32::from(l as u16 as i16),
                i32::from((l >> 16) as u16 as i16),
            );
            push(Input::Press(hwnd, at));
            0
        }
        WM_LBUTTONUP => {
            push(Input::Release);
            // SAFETY: Releases this thread's capture, if any.
            unsafe { ReleaseCapture() };
            0
        }
        WM_CAPTURECHANGED => {
            push(Input::Release);
            0
        }
        WM_MOUSEWHEEL => {
            push(Input::Wheel(hwnd, i32::from((w >> 16) as u16 as i16)));
            0
        }
        WM_SETCURSOR => {
            // SAFETY: Loads and sets a stock cursor.
            unsafe { SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL)) };
            1
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        // SAFETY: Forwarding the arguments Windows passed in.
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

/// One widget's window and what it shows.
pub struct Window {
    hwnd: HWND,
    /// What the widget shows; `None` keeps it hidden.
    content: Option<Picture>,
    /// `content` is what the window holds.
    painted: bool,
    at: (i32, i32),
    shown: bool,
}

impl Window {
    pub fn create() -> io::Result<Self> {
        let class = wide(CLASS);
        let style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        // SAFETY: The class is registered by `register`; the strings outlive the call.
        let hwnd = unsafe {
            CreateWindowExW(
                style,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            hwnd,
            content: None,
            painted: false,
            at: (0, 0),
            shown: false,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn at(&self) -> (i32, i32) {
        self.at
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// The size of the content, if there is any.
    pub fn size(&self) -> Option<(i32, i32)> {
        self.content
            .as_ref()
            .map(|picture| (picture.width, picture.height))
    }

    pub fn content(&self) -> Option<&Picture> {
        self.content.as_ref()
    }

    /// Sets what the widget shows; it is painted when shown, and only if it changed.
    pub fn set(&mut self, content: Option<Picture>) {
        if content != self.content {
            self.content = content;
            self.painted = false;
        }
    }

    /// Takes the mouse in edit mode; click-through otherwise.
    pub fn set_interactive(&mut self, interactive: bool) {
        // SAFETY: `hwnd` is owned by this window; only the transparent style bit changes.
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let transparent = WS_EX_TRANSPARENT as isize;
            let style = if interactive {
                style & !transparent
            } else {
                style | transparent
            };
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style);
        }
    }

    /// Shows the content at `(x, y)`, painting it if it changed; hides a widget without content.
    pub fn show(&mut self, painter: &mut Painter, at: (i32, i32)) -> io::Result<()> {
        let Some(picture) = &self.content else {
            self.hide();
            return Ok(());
        };
        if !self.painted {
            painter.paint(self.hwnd, picture, at)?;
            self.painted = true;
            self.at = at;
        } else if self.at != at {
            // SAFETY: `hwnd` is owned by this window.
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    null_mut(),
                    at.0,
                    at.1,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            self.at = at;
        }
        if !self.shown {
            // SAFETY: `hwnd` is owned by this window.
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            self.shown = true;
        }
        Ok(())
    }

    pub fn hide(&mut self) {
        if self.shown {
            // SAFETY: `hwnd` is owned by this window.
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.shown = false;
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: `hwnd` is owned by this window and destroyed once.
        unsafe { DestroyWindow(self.hwnd) };
    }
}
