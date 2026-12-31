//! The layered windows widgets are drawn in: click-through, except in edit mode, where they take
//! the mouse so the user can move and scale them.
use crate::{
    paint::Painter,
    view::{Picture, Rect},
    wide,
};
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
            CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetMessagePos,
            GetWindowLongPtrW, HWND_TOPMOST, IDC_SIZEALL, LoadCursorW, MA_NOACTIVATE,
            RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SWP_NOZORDER, SetCursor, SetWindowLongPtrW, SetWindowPos, ShowWindow,
            WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEWHEEL,
            WM_SETCURSOR, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};

const CLASS: &str = "ArknightsDamageOverlayWidget";

/// Mouse input on a widget, which only reaches it in edit mode.
pub enum Input {
    /// A press on a widget, with where in the widget it landed, from its top-left corner.
    Press(HWND, (i32, i32)),
    /// The button went up or the widget lost the mouse.
    Release(Option<(i32, i32)>),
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
            // Capture the actual drop even if press and release arrive in the same tick.
            // SAFETY: Reads the screen position of the message on this thread.
            let at = unsafe { GetMessagePos() };
            push(Input::Release(Some((
                i32::from(at as i16),
                i32::from((at >> 16) as i16),
            ))));
            // SAFETY: Releases this thread's capture, if any.
            unsafe { ReleaseCapture() };
            0
        }
        WM_CAPTURECHANGED => {
            push(Input::Release(None));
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
    pub natural: Option<Picture>,
    pub compact: [Option<Picture>; 2],
    use_compact: Option<usize>,
    /// The selected picture is what the window holds.
    painted: bool,
    painted_size: Option<(i32, i32)>,
    at: (i32, i32),
    shown: bool,
    /// Covered parts of the painted bitmap, in widget coordinates.
    holes: Vec<Rect>,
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
            natural: None,
            compact: [None, None],
            use_compact: None,
            painted: false,
            painted_size: None,
            at: (0, 0),
            shown: false,
            holes: Vec::new(),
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
        self.content()
            .map(|picture| (picture.width, picture.height))
    }

    pub fn sizes(&self) -> Option<crate::placement::Sizes> {
        let size = |p: &Picture| (p.width, p.height);
        Some(crate::placement::Sizes {
            natural: size(self.natural.as_ref()?),
            compact: self
                .compact
                .each_ref()
                .map(|picture| picture.as_ref().map(size)),
        })
    }

    pub fn content(&self) -> Option<&Picture> {
        self.use_compact
            .and_then(|side| self.compact[side].as_ref())
            .or(self.natural.as_ref())
    }

    pub fn compact_width(&self) -> Option<i32> {
        self.use_compact
            .and_then(|side| self.compact[side].as_ref().map(|p| p.width))
    }

    /// Sets what the widget shows; it is painted when shown, and only if it changed.
    pub fn set(&mut self, content: Option<Picture>) {
        self.set_layout(content, [None, None]);
    }

    pub fn set_layout(&mut self, natural: Option<Picture>, compact: [Option<Picture>; 2]) {
        if natural != self.natural || compact != self.compact {
            self.natural = natural;
            self.compact = compact;
            self.use_compact = None;
            self.painted = false;
        }
    }

    pub fn select_compact(&mut self, compact: Option<usize>) {
        if compact != self.use_compact {
            self.use_compact = compact;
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

    /// Shows the content at `at`, repainting if the picture or its covered parts changed.
    pub fn show(
        &mut self,
        painter: &mut Painter,
        at: (i32, i32),
        covered: &[Rect],
    ) -> io::Result<()> {
        let Some(picture) = self
            .use_compact
            .and_then(|side| self.compact[side].as_ref())
            .or(self.natural.as_ref())
        else {
            self.hide();
            return Ok(());
        };
        let size = (picture.width, picture.height);
        let holes = covered_parts(covered, at, size);
        if !self.painted || !holes.clone().eq(self.holes.iter().copied()) {
            let resize = self.painted_size != Some(size);
            let reposition = !self.shown || self.at != at;
            self.holes.clear();
            self.holes.extend(holes);
            painter.paint(self.hwnd, picture, at, &self.holes, resize, reposition)?;
            self.painted = true;
            self.painted_size = Some(size);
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

/// Intersect screen-pixel cover with this window and translate it into bitmap pixels.
fn covered_parts(
    covered: &[Rect],
    (x, y): (i32, i32),
    (width, height): (i32, i32),
) -> impl Iterator<Item = Rect> + Clone + '_ {
    covered.iter().filter_map(move |bounds| {
        let rect = Rect {
            left: bounds.left.max(x) - x,
            top: bounds.top.max(y) - y,
            right: bounds.right.min(x + width) - x,
            bottom: bounds.bottom.min(y + height) - y,
        };
        (rect.left < rect.right && rect.top < rect.bottom).then_some(rect)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_widgets_clip_cover_in_their_own_coordinates() {
        let rect = |left, top, right, bottom| Rect {
            left,
            top,
            right,
            bottom,
        };
        let covered = [rect(-40, 110, 20, 150), rect(60, 0, 90, 130)];
        assert_eq!(
            covered_parts(&covered, (-20, 100), (80, 30)).collect::<Vec<_>>(),
            [rect(0, 10, 40, 30)]
        );
        assert_eq!(
            covered_parts(&covered, (10, 105), (80, 30)).collect::<Vec<_>>(),
            [rect(0, 5, 10, 30), rect(50, 0, 80, 25)]
        );
        assert_eq!(covered_parts(&covered, (100, 100), (80, 30)).next(), None);
    }
}
