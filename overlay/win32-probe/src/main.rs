//! Win32 overlay feasibility probe: two click-through, non-activating, topmost layered
//! windows pinned to the top-left and bottom-right corners of the Unity client area.
//!
//! Usage: `w32probe.exe [--owned]`; under Proton start it with `overlay/proton-run.sh`.
//! `--owned` makes the game window the owner. Under Proton with xwayland-satellite (niri)
//! only owned windows follow the game; unowned ones attach to an arbitrary X11 toplevel.
//! On Windows a cross-process owner attaches both threads' input queues, so a stalled
//! owned overlay also stalls game input; unowned stays the Windows default until tested.
use std::{
    ffi::c_void,
    mem::size_of,
    ptr::{null, null_mut},
    thread::sleep,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
    UI::WindowsAndMessaging::*,
};

const W: i32 = 520;
const H: i32 = 56;
const CLEAR: i32 = 70; // right strip inside the border: alpha 0, then alpha 1 (Proton draws alpha 0 black)

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

unsafe fn paint(hwnd: HWND, x: i32, y: i32, text: &str) {
    unsafe {
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: W,
                biHeight: -H,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let old = SelectObject(dc, bitmap);
        let font = CreateFontW(
            -22,
            0,
            0,
            0,
            700,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            NONANTIALIASED_QUALITY as u32,
            0,
            null(),
        );
        let old_font = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x00FF_FFFF);
        let label: Vec<u16> = text.encode_utf16().collect();
        TextOutW(dc, 12, 16, label.as_ptr(), label.len() as i32);
        GdiFlush();
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (W * H) as usize);
        for py in 0..H {
            for px in 0..W {
                let p = &mut pixels[(py * W + px) as usize];
                let border = px < 3 || py < 3 || px >= W - 3 || py >= H - 3;
                *p = if border {
                    0xFFFF_00FF // opaque magenta
                } else if px >= W - CLEAR {
                    if px >= W - CLEAR / 2 { 0x0100_0000 } else { 0 } // alpha 1 | alpha 0
                } else if *p & 0x00FF_FFFF != 0 {
                    0xFFFF_FFFF // opaque text
                } else {
                    0xA00A_0C0F // premultiplied dark background, alpha 0xA0
                };
            }
        }
        let size = SIZE { cx: W, cy: H };
        let dst = POINT { x, y };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let ok = UpdateLayeredWindow(hwnd, screen, &dst, &size, dc, &src, 0, &blend, ULW_ALPHA);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if ok == 0 {
            println!(
                "UpdateLayeredWindow failed: {}",
                std::io::Error::last_os_error()
            );
        }
        SelectObject(dc, old_font);
        DeleteObject(font);
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
    }
}

fn main() {
    let owned = std::env::args().any(|a| a == "--owned");
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let class = wide("AdcProbe");
        let unity = wide("UnityWndClass");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let mut game = FindWindowW(unity.as_ptr(), null());
        while game.is_null() {
            sleep(Duration::from_millis(500));
            game = FindWindowW(unity.as_ptr(), null());
        }
        let owner = if owned { game } else { null_mut() };
        let ex =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let markers: Vec<HWND> = ["TL", "BR"]
            .iter()
            .map(|name| {
                let title = wide(&format!("adc-probe-{name}"));
                CreateWindowExW(
                    ex,
                    class.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    W,
                    H,
                    owner,
                    null_mut(),
                    instance,
                    null(),
                )
            })
            .collect();
        println!("owned={owned} game={game:?} markers={markers:?}");

        let mut last = None;
        let mut tick = 0u64;
        loop {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let game = FindWindowW(unity.as_ptr(), null());
            let state = if game.is_null() || IsIconic(game) != 0 {
                None
            } else {
                let mut rc = RECT::default();
                GetClientRect(game, &mut rc);
                let mut origin = POINT { x: 0, y: 0 };
                ClientToScreen(game, &mut origin);
                Some((origin.x, origin.y, rc.right, rc.bottom))
            };
            if state != last {
                println!(
                    "game client={state:?} foreground={}",
                    GetForegroundWindow() == game
                );
                match state {
                    None => markers.iter().for_each(|&m| {
                        ShowWindow(m, SW_HIDE);
                    }),
                    Some((x, y, w, h)) => {
                        paint(
                            markers[0],
                            x,
                            y,
                            &format!("WIN32 TL client {x},{y} {w}x{h}"),
                        );
                        paint(markers[1], x + w - W, y + h - H, "WIN32 BR");
                    }
                }
                last = state;
            }
            if tick.is_multiple_of(50) {
                for &m in &markers {
                    let mut rc = RECT::default();
                    GetWindowRect(m, &mut rc);
                    println!(
                        "marker {m:?} rect=({},{})-({},{}) visible={}",
                        rc.left,
                        rc.top,
                        rc.right,
                        rc.bottom,
                        IsWindowVisible(m)
                    );
                }
            }
            tick += 1;
            sleep(Duration::from_millis(100));
        }
    }
}
