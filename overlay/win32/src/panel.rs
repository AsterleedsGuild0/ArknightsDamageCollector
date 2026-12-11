//! The click-through layered panel. No pixel is ever fully transparent, because Wine with
//! xwayland-satellite draws alpha 0 as black: the window is sized to the panel instead.
use crate::{text, wide};
use std::{
    ffi::c_void,
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
        BLENDFUNCTION, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
        CreateSolidBrush, DEFAULT_CHARSET, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_END_ELLIPSIS,
        DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
        DrawTextW, FW_BOLD, FW_NORMAL, FillRect, GdiFlush, GetDC, HDC, HFONT, OUT_DEFAULT_PRECIS,
        ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GW_HWNDPREV, GWL_EXSTYLE, GetWindow,
        GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, RegisterClassExW, SW_HIDE,
        SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
        ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    },
};

const CLASS: &str = "ArknightsDamageOverlayPanel";

// Layout in pixels at scale 1, which corresponds to a 1080-pixel-high client area. Microsoft
// YaHei, the Chinese face, has wider digits than Segoe UI and a full-width 秒, so the total
// column (90) fits `12,345,678` and the DPS column (104) fits `1,000,000/秒` in it.
const WIDTH: i32 = 350;
const PAD: i32 = 10;
const TITLE: i32 = 24;
const STATUS: i32 = 18;
const ROW: i32 = 24;
const NAME_END: i32 = 140;
const TOTAL_END: i32 = 230;

type Rgb = (u32, u32, u32);
const BACKGROUND: Rgb = (16, 20, 24);
const BACKGROUND_ALPHA: u32 = 200;
const BAR: Rgb = (38, 72, 110);
const ACCENT: Rgb = (0, 230, 118);
const DIM: Rgb = (160, 166, 172);
const TEXT: Rgb = (236, 238, 240);

#[derive(PartialEq)]
pub struct View {
    pub title: String,
    pub status: String,
    pub rows: Vec<Line>,
    pub scale: f32,
}

#[derive(PartialEq)]
pub struct Line {
    pub name: String,
    pub total: String,
    pub dps: String,
    pub share: f64,
}

pub fn size(view: &View) -> (i32, i32) {
    let rows = view.rows.len() as i32;
    (
        px(WIDTH, view.scale),
        px(2 * PAD + TITLE + STATUS + ROW * rows, view.scale),
    )
}

fn px(value: i32, scale: f32) -> i32 {
    (value as f32 * scale).round() as i32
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
    // SAFETY: Forwarding the arguments Windows passed in.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// Where the panel sits in the Z order.
#[derive(Clone, Copy)]
pub enum Layer {
    /// Above every normal window, under Wine, where the panel shows only while the game is active.
    Topmost,
    /// Directly above this game window, so windows in front of the game cover the panel too. An
    /// owned window would follow the game by itself, but it would share the game's input queue.
    Above(HWND),
}

pub struct Panel {
    hwnd: HWND,
    view: Option<View>,
    size: (i32, i32),
    at: (i32, i32),
    shown: bool,
    topmost: bool,
}

impl Panel {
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
            view: None,
            size: (0, 0),
            at: (0, 0),
            shown: false,
            topmost: true,
        })
    }

    /// The size of the last painted view.
    pub fn size(&self) -> (i32, i32) {
        self.size
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// Repaints when `view` differs from the painted one, moves the panel to `(x, y)`, shows it
    /// and keeps it in `layer`.
    pub fn show(&mut self, view: Option<View>, x: i32, y: i32, layer: Layer) -> io::Result<()> {
        match view {
            Some(view) if self.view.as_ref() != Some(&view) => {
                self.paint(&view, x, y)?;
                self.size = size(&view);
                self.view = Some(view);
                self.at = (x, y);
            }
            _ if self.view.is_none() => return Ok(()),
            _ if self.at != (x, y) => {
                // SAFETY: `hwnd` is owned by this panel.
                unsafe {
                    SetWindowPos(
                        self.hwnd,
                        null_mut(),
                        x,
                        y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
                self.at = (x, y);
            }
            _ => {}
        }
        let raise = !self.shown;
        if raise {
            // SAFETY: `hwnd` is owned by this panel.
            unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
            self.shown = true;
        }
        match layer {
            Layer::Topmost if raise || !self.topmost => {
                self.stack(HWND_TOPMOST);
                self.topmost = true;
            }
            Layer::Topmost => {}
            Layer::Above(game) => {
                if self.topmost {
                    self.stack(HWND_NOTOPMOST);
                    self.topmost = false;
                }
                // SAFETY: GetWindow and GetWindowLongPtrW accept any handle and only read.
                let above = unsafe { GetWindow(game, GW_HWNDPREV) };
                if above != self.hwnd {
                    // Below a topmost window, or at the very top, the game is the highest normal
                    // window, and so is the panel once at the top of the normal windows.
                    let topmost = above.is_null()
                        || unsafe { GetWindowLongPtrW(above, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST
                            != 0;
                    self.stack(if topmost { HWND_TOP } else { above });
                }
            }
        }
        Ok(())
    }

    /// Moves the panel below `after` in the Z order, or to `HWND_TOP`, `HWND_TOPMOST` or
    /// `HWND_NOTOPMOST`.
    fn stack(&self, after: HWND) {
        // SAFETY: `hwnd` is owned by this panel; `after` is only a position in the Z order.
        unsafe {
            SetWindowPos(
                self.hwnd,
                after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }

    pub fn hide(&mut self) {
        if self.shown {
            // SAFETY: `hwnd` is owned by this panel.
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.shown = false;
        }
    }

    fn paint(&self, view: &View, x: i32, y: i32) -> io::Result<()> {
        let (width, height) = size(view);
        let s = view.scale;
        // SAFETY: Every GDI object created here is selected out and deleted before returning;
        // the DIB pointer is only used while its bitmap is alive.
        unsafe {
            let screen = GetDC(null_mut());
            let dc = CreateCompatibleDC(screen);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                let error = io::Error::last_os_error();
                DeleteDC(dc);
                ReleaseDC(null_mut(), screen);
                return Err(error);
            }
            let old_bitmap = SelectObject(dc, bitmap);

            fill(
                dc,
                RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                },
                BACKGROUND,
            );
            let inner = width - 2 * px(PAD, s);
            for (index, line) in view.rows.iter().enumerate() {
                let (top, bottom) = row_span(index, s);
                let bar = (f64::from(inner) * line.share).round() as i32;
                let left = px(PAD, s);
                fill(
                    dc,
                    RECT {
                        left,
                        top: top + px(2, s),
                        right: left + bar,
                        bottom: bottom - px(2, s),
                    },
                    BAR,
                );
            }

            SetBkMode(dc, TRANSPARENT as i32);
            let title = font(px(15, s), FW_BOLD);
            let small = font(px(13, s), FW_NORMAL);
            let body = font(px(16, s), FW_NORMAL);
            let old_font = SelectObject(dc, title);
            let (left, right) = (px(PAD, s), width - px(PAD, s));
            let title_bottom = px(PAD + TITLE, s);
            text(
                dc,
                &view.title,
                RECT {
                    left,
                    top: px(PAD, s),
                    right,
                    bottom: title_bottom,
                },
                ACCENT,
                DT_LEFT,
            );
            SelectObject(dc, small);
            let status = RECT {
                left,
                top: title_bottom,
                right,
                bottom: px(PAD + TITLE + STATUS, s),
            };
            text(dc, &view.status, status, DIM, DT_LEFT);
            SelectObject(dc, body);
            for (index, line) in view.rows.iter().enumerate() {
                let (top, bottom) = row_span(index, s);
                let cell = |from: i32, to: i32| RECT {
                    left: from,
                    top,
                    right: to,
                    bottom,
                };
                text(
                    dc,
                    &line.name,
                    cell(px(PAD + 6, s), px(NAME_END, s)),
                    TEXT,
                    DT_LEFT,
                );
                text(
                    dc,
                    &line.total,
                    cell(px(NAME_END, s), px(TOTAL_END, s)),
                    TEXT,
                    DT_RIGHT,
                );
                text(
                    dc,
                    &line.dps,
                    cell(px(TOTAL_END, s), width - px(PAD + 6, s)),
                    TEXT,
                    DT_RIGHT,
                );
            }
            SelectObject(dc, old_font);
            for font in [title, small, body] {
                DeleteObject(font);
            }
            GdiFlush();

            // GDI leaves alpha at 0: make the background translucent and everything drawn opaque.
            let pixels =
                std::slice::from_raw_parts_mut(bits.cast::<u32>(), (width * height) as usize);
            let background = pixel(BACKGROUND);
            let translucent = premultiplied(BACKGROUND, BACKGROUND_ALPHA);
            for value in pixels {
                *value = if *value & 0x00FF_FFFF == background {
                    translucent
                } else {
                    *value | 0xFF00_0000
                };
            }

            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let source = POINT { x: 0, y: 0 };
            let ok = UpdateLayeredWindow(
                self.hwnd,
                screen,
                &POINT { x, y },
                &SIZE {
                    cx: width,
                    cy: height,
                },
                dc,
                &source,
                0,
                &blend,
                ULW_ALPHA,
            );
            let error = io::Error::last_os_error();
            SelectObject(dc, old_bitmap);
            DeleteObject(bitmap);
            DeleteDC(dc);
            ReleaseDC(null_mut(), screen);
            if ok == 0 {
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        // SAFETY: `hwnd` is owned by this panel and destroyed once.
        unsafe { DestroyWindow(self.hwnd) };
    }
}

fn row_span(index: usize, scale: f32) -> (i32, i32) {
    let top = PAD + TITLE + STATUS + ROW * index as i32;
    (px(top, scale), px(top + ROW, scale))
}

fn colorref((r, g, b): Rgb) -> u32 {
    r | g << 8 | b << 16
}

fn pixel((r, g, b): Rgb) -> u32 {
    r << 16 | g << 8 | b
}

fn premultiplied((r, g, b): Rgb, alpha: u32) -> u32 {
    alpha << 24 | pixel((r * alpha / 255, g * alpha / 255, b * alpha / 255))
}

/// # Safety
/// `dc` must be a valid memory DC.
unsafe fn fill(dc: HDC, rect: RECT, color: Rgb) {
    unsafe {
        let brush = CreateSolidBrush(colorref(color));
        FillRect(dc, &rect, brush);
        DeleteObject(brush);
    }
}

/// # Safety
/// `dc` must be a valid DC with a font selected.
unsafe fn text(dc: HDC, value: &str, mut rect: RECT, color: Rgb, align: DRAW_TEXT_FORMAT) {
    let value: Vec<u16> = value.encode_utf16().collect();
    let format = align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;
    unsafe {
        SetTextColor(dc, colorref(color));
        DrawTextW(dc, value.as_ptr(), value.len() as i32, &mut rect, format);
    }
}

fn font(height: i32, weight: u32) -> HFONT {
    let face = wide(text::font_face());
    // SAFETY: The face name is NUL-terminated and outlives the call.
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            u32::from(DEFAULT_CHARSET),
            u32::from(OUT_DEFAULT_PRECIS),
            u32::from(CLIP_DEFAULT_PRECIS),
            u32::from(ANTIALIASED_QUALITY),
            0,
            face.as_ptr(),
        )
    }
}
