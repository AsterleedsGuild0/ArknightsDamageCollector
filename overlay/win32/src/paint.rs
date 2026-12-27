//! Draws a `view::Picture` into a layered window with GDI. GDI leaves alpha at 0 and blends text
//! with what is under it, so everything is drawn opaque over the background color; afterwards,
//! pixels of exactly that color take the background's alpha and all others are opaque.
use crate::{
    config::Rgba,
    view::{Align, Font, Measure, Op, Picture, Rect},
};
use std::{
    collections::HashMap,
    ffi::c_void,
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, SIZE},
    Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
        BLENDFUNCTION, BS_SOLID, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection,
        CreateFontW, CreatePen, CreateSolidBrush, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
        DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC,
        DeleteObject, DrawTextW, ExtCreatePen, FW_BOLD, FW_NORMAL, FillRect, GdiFlush, GetDC,
        GetTextExtentPoint32W, HDC, HFONT, LOGBRUSH, OUT_DEFAULT_PRECIS, PS_ENDCAP_FLAT,
        PS_GEOMETRIC, PS_SOLID, PS_USERSTYLE, Polyline, ReleaseDC, SelectObject, SetBkMode,
        SetTextColor, TRANSPARENT,
    },
    UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow},
};

/// Fonts differ only between configurations, so the cache is dropped rather than grown past this.
const MAX_FONTS: usize = 64;
/// `LOGFONTW::lfFaceName` holds 31 characters and a NUL.
const MAX_FACE: usize = 31;

/// A memory DC and the fonts created for it; measures text for `view` and paints its pictures.
pub struct Painter {
    dc: HDC,
    fonts: HashMap<Font, HFONT>,
}

impl Painter {
    pub fn new() -> io::Result<Self> {
        // SAFETY: A null DC asks for a memory DC compatible with the screen.
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            dc,
            fonts: HashMap::new(),
        })
    }

    /// The font, created on first use. A face the system lacks gets its default face; a font
    /// that cannot be created at all leaves the DC's own font.
    fn font(&mut self, font: &Font) -> HFONT {
        if let Some(&handle) = self.fonts.get(font) {
            return handle;
        }
        if self.fonts.len() >= MAX_FONTS {
            self.forget_fonts();
        }
        let face: Vec<u16> = font.face.encode_utf16().take(MAX_FACE).chain([0]).collect();
        let weight = if font.bold { FW_BOLD } else { FW_NORMAL };
        // SAFETY: The face name is NUL-terminated and outlives the call.
        let handle = unsafe {
            CreateFontW(
                -font.px,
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
        };
        self.fonts.insert(font.clone(), handle);
        handle
    }

    fn forget_fonts(&mut self) {
        for (_, handle) in self.fonts.drain() {
            // SAFETY: Fonts are selected only for the duration of one call, so none is in use.
            unsafe { DeleteObject(handle) };
        }
    }

    /// Paints `picture` into the layered window at `at`, with `holes` in bitmap coordinates.
    /// Passes `NULL` for `pptDst`/`psize` when unchanged to avoid triggering redundant X11
    /// `XConfigureWindow` / `xwayland-satellite` surface reconfigurations under Wine.
    pub fn paint(
        &mut self,
        hwnd: HWND,
        picture: &Picture,
        at: (i32, i32),
        holes: &[Rect],
        resize: bool,
        reposition: bool,
    ) -> io::Result<()> {
        let (width, height) = (picture.width, picture.height);
        let background = Rgba {
            a: 255,
            ..picture.background
        };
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
        // SAFETY: Every GDI object created here is selected out and deleted before returning;
        // the DIB pointer is only used while its bitmap is alive.
        unsafe {
            let bitmap = CreateDIBSection(self.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                return Err(io::Error::last_os_error());
            }
            let old_bitmap = SelectObject(self.dc, bitmap);
            fill(
                self.dc,
                &Rect {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                },
                background,
            );
            SetBkMode(self.dc, TRANSPARENT as i32);
            for op in &picture.ops {
                match op {
                    Op::Fill(rect, color) => fill(self.dc, rect, over(*color, background)),
                    Op::Text {
                        rect,
                        text,
                        font,
                        color,
                        align,
                    } => {
                        let old_font = SelectObject(self.dc, self.font(font));
                        SetTextColor(self.dc, colorref(over(*color, background)));
                        let text: Vec<u16> = text.encode_utf16().collect();
                        let mut rect = win32(rect);
                        let align = match align {
                            Align::Left => DT_LEFT,
                            Align::Center => DT_CENTER,
                            Align::Right => DT_RIGHT,
                        };
                        let format =
                            align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;
                        DrawTextW(self.dc, text.as_ptr(), text.len() as i32, &mut rect, format);
                        SelectObject(self.dc, old_font);
                    }
                    Op::Line {
                        points,
                        color,
                        width,
                        dashed,
                    } => {
                        let color = colorref(over(*color, background));
                        // CreatePen ignores cosmetic dash styles on strokes wider than one pixel.
                        let pen = if *dashed {
                            let brush = LOGBRUSH {
                                lbStyle: BS_SOLID,
                                lbColor: color,
                                lbHatch: 0,
                            };
                            let w = *width as u32;
                            let pattern = [(3 * w).max(5), (2 * w).max(3)];
                            ExtCreatePen(
                                (PS_GEOMETRIC | PS_USERSTYLE | PS_ENDCAP_FLAT) as u32,
                                w,
                                &brush,
                                2,
                                pattern.as_ptr(),
                            )
                        } else {
                            CreatePen(PS_SOLID, *width, color)
                        };
                        let old_pen = SelectObject(self.dc, pen);
                        let points: Vec<POINT> =
                            points.iter().map(|&(x, y)| POINT { x, y }).collect();
                        Polyline(self.dc, points.as_ptr(), points.len() as i32);
                        SelectObject(self.dc, old_pen);
                        DeleteObject(pen);
                    }
                }
            }
            GdiFlush();

            // Wine with xwayland-satellite draws alpha 0 as black, so no pixel drops below alpha 1,
            // and the opacity is applied here rather than with SourceConstantAlpha, where the
            // product could still reach 0.
            let fade =
                |alpha: u8| ((u32::from(alpha) * u32::from(picture.opacity) + 127) / 255).max(1);
            let pixels =
                std::slice::from_raw_parts_mut(bits.cast::<u32>(), (width * height) as usize);
            let key = pixel(background);
            let see_through = premultiplied(key, fade(picture.background.a));
            let drawn = fade(255);
            for value in pixels.iter_mut() {
                *value = if *value & 0x00FF_FFFF == key {
                    see_through
                } else {
                    premultiplied(*value, drawn)
                };
            }
            clear_covered(pixels, width as usize, holes);

            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let dst = POINT { x: at.0, y: at.1 };
            let size = SIZE {
                cx: width,
                cy: height,
            };
            let screen = GetDC(null_mut());
            let ok = UpdateLayeredWindow(
                hwnd,
                screen,
                if reposition || resize { &dst } else { null() },
                &size,
                self.dc,
                &POINT { x: 0, y: 0 },
                0,
                &blend,
                ULW_ALPHA,
            );
            let error = io::Error::last_os_error();
            ReleaseDC(null_mut(), screen);
            SelectObject(self.dc, old_bitmap);
            DeleteObject(bitmap);
            if ok == 0 {
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Measure for Painter {
    fn width(&mut self, text: &str, font: &Font) -> i32 {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE { cx: 0, cy: 0 };
        // SAFETY: The font is selected only for this call; the text outlives it.
        unsafe {
            let old_font = SelectObject(self.dc, self.font(font));
            GetTextExtentPoint32W(self.dc, text.as_ptr(), text.len() as i32, &mut size);
            SelectObject(self.dc, old_font);
        }
        size.cx
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.forget_fonts();
        // SAFETY: The DC is owned by this painter and deleted once.
        unsafe { DeleteDC(self.dc) };
    }
}

/// Erase covered pixels after premultiplication. Wine supplies no holes: alpha 0 there is black.
fn clear_covered(pixels: &mut [u32], width: usize, holes: &[Rect]) {
    for hole in holes {
        for row in hole.top as usize..hole.bottom as usize {
            let start = row * width;
            pixels[start + hole.left as usize..start + hole.right as usize].fill(0);
        }
    }
}

/// `color` drawn over the opaque `background`.
fn over(color: Rgba, background: Rgba) -> Rgba {
    let mix = |top: u8, bottom: u8| {
        ((u32::from(top) * u32::from(color.a) + u32::from(bottom) * (255 - u32::from(color.a)))
            / 255) as u8
    };
    Rgba::rgb(
        mix(color.r, background.r),
        mix(color.g, background.g),
        mix(color.b, background.b),
    )
}

fn win32(rect: &Rect) -> RECT {
    RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

fn colorref(color: Rgba) -> u32 {
    u32::from(color.r) | u32::from(color.g) << 8 | u32::from(color.b) << 16
}

fn pixel(color: Rgba) -> u32 {
    u32::from(color.r) << 16 | u32::from(color.g) << 8 | u32::from(color.b)
}

/// `rgb` (`0x00RRGGBB`) at `alpha`, premultiplied as layered windows expect.
fn premultiplied(rgb: u32, alpha: u32) -> u32 {
    let scaled = |shift: u32| ((rgb >> shift & 0xFF) * alpha / 255) << shift;
    alpha << 24 | scaled(16) | scaled(8) | scaled(0)
}

/// # Safety
/// `dc` must be a valid memory DC.
unsafe fn fill(dc: HDC, rect: &Rect, color: Rgba) {
    unsafe {
        let brush = CreateSolidBrush(colorref(color));
        FillRect(dc, &win32(rect), brush);
        DeleteObject(brush);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn update_layered_window_handles_steady_state_repaint_and_reposition() {
        crate::widget::register().ok();
        let window = crate::widget::Window::create().expect("create layered window");
        let mut painter = super::Painter::new().expect("create painter");
        let pic = crate::view::Picture {
            width: 120,
            height: 60,
            background: crate::config::Rgba::rgb(16, 20, 24),
            opacity: 220,
            ops: Vec::new(),
        };
        painter
            .paint(window.hwnd(), &pic, (10, 20), &[], true, true)
            .expect("initial paint with resize=true");
        painter
            .paint(window.hwnd(), &pic, (10, 20), &[], false, false)
            .expect("steady-state paint with resize=false, reposition=false");
        painter
            .paint(window.hwnd(), &pic, (30, 40), &[], false, true)
            .expect("move paint with resize=false, reposition=true");
    }
    use super::*;

    #[test]
    fn covered_parts_erase_alpha_and_color_without_touching_visible_pixels() {
        let original = 0x8844_2211;
        let mut pixels = [original; 12];
        clear_covered(&mut pixels, 4, &[]);
        assert_eq!(pixels, [original; 12]);
        clear_covered(
            &mut pixels,
            4,
            &[
                Rect {
                    left: 1,
                    top: 0,
                    right: 3,
                    bottom: 2,
                },
                Rect {
                    left: 2,
                    top: 1,
                    right: 4,
                    bottom: 3,
                },
            ],
        );
        assert_eq!(
            pixels,
            [
                original, 0, 0, original, original, 0, 0, 0, original, original, 0, 0
            ]
        );
    }
}
