//! Draws the button. Direct2D paints into an off-screen bitmap with a
//! see-through background, and Windows shows that bitmap as the window
//! (a "layered" window). Fading only changes how see-through the whole window
//! is, so the bitmap is redrawn only when what it shows changes.
//!
//! All sizes here are in physical pixels.

use windows::core::{Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

/// 0xAARRGGBB, like the colours in the PowerShell versions ("#E61F1F1F").
pub fn argb(c: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        a: ((c >> 24) & 0xFF) as f32 / 255.0,
        r: ((c >> 16) & 0xFF) as f32 / 255.0,
        g: ((c >> 8) & 0xFF) as f32 / 255.0,
        b: (c & 0xFF) as f32 / 255.0,
    }
}

/// "#FF2F7BEF" or "#2F7BEF" -> 0xFF2F7BEF. Falls back to `default` if it can't be read.
pub fn parse_color(s: &str, default: u32) -> u32 {
    let h = s.trim().trim_start_matches('#');
    match h.len() {
        8 => u32::from_str_radix(h, 16).unwrap_or(default),
        6 => u32::from_str_radix(h, 16)
            .map(|v| 0xFF00_0000 | v)
            .unwrap_or(default),
        _ => default,
    }
}

pub fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}

pub struct Canvas {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    memdc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    pub w: i32,
    pub h: i32,
}

impl Canvas {
    pub fn new() -> Result<Canvas> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                // 96 DPI here means 1 Direct2D unit = 1 pixel. Scaling is done by the caller.
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = d2d.CreateDCRenderTarget(&props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let memdc = CreateCompatibleDC(None);
            Ok(Canvas {
                d2d,
                dw,
                rt,
                memdc,
                bmp: HBITMAP::default(),
                old: HGDIOBJ::default(),
                w: 0,
                h: 0,
            })
        }
    }

    pub fn factory(&self) -> &ID2D1Factory {
        &self.d2d
    }

    /// Make the bitmap this size (does nothing if it already is).
    pub fn resize(&mut self, w: i32, h: i32) -> Result<()> {
        let (w, h) = (w.max(1), h.max(1));
        if w == self.w && h == self.h && !self.bmp.is_invalid() {
            return Ok(());
        }
        unsafe {
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(self.memdc), &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let prev = SelectObject(self.memdc, bmp.into());
            if !self.bmp.is_invalid() {
                let _ = DeleteObject(self.bmp.into());
            } else {
                self.old = prev;
            }
            self.bmp = bmp;
        }
        self.w = w;
        self.h = h;
        Ok(())
    }

    /// Start drawing: clears to fully see-through.
    pub fn begin(&self) -> Result<()> {
        unsafe {
            let r = RECT {
                left: 0,
                top: 0,
                right: self.w,
                bottom: self.h,
            };
            self.rt.BindDC(self.memdc, &r)?;
            self.rt.BeginDraw();
            self.rt.Clear(Some(&argb(0)));
        }
        Ok(())
    }

    pub fn end(&self) -> Result<()> {
        unsafe { self.rt.EndDraw(None, None) }
    }

    /// Show the bitmap as the window, at this overall opacity (0 = invisible).
    pub fn present(&self, hwnd: HWND, opacity: f32) {
        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let size = SIZE {
            cx: self.w,
            cy: self.h,
        };
        let src = POINT { x: 0, y: 0 };
        unsafe {
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                None,
                Some(&size),
                Some(self.memdc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    // ------------------------------ shapes ------------------------------

    /// Rounded rectangle with a fill and a 1-pixel border, like a WPF Border.
    pub fn pill(
        &self,
        r: D2D_RECT_F,
        radius: f32,
        fill: u32,
        border: u32,
        border_px: f32,
    ) -> Result<()> {
        unsafe {
            let half = border_px / 2.0;
            let rr = D2D1_ROUNDED_RECT {
                rect: rect(r.left + half, r.top + half, r.right - half, r.bottom - half),
                radiusX: (radius - half).max(0.0),
                radiusY: (radius - half).max(0.0),
            };
            let fb = self.rt.CreateSolidColorBrush(&argb(fill), None)?;
            self.rt.FillRoundedRectangle(&rr, &fb);
            if border_px > 0.0 {
                let bb = self.rt.CreateSolidColorBrush(&argb(border), None)?;
                self.rt.DrawRoundedRectangle(&rr, &bb, border_px, None);
            }
        }
        Ok(())
    }

    pub fn circle(&self, cx: f32, cy: f32, radius: f32, fill: u32) -> Result<()> {
        unsafe {
            let b = self.rt.CreateSolidColorBrush(&argb(fill), None)?;
            let rr = D2D1_ROUNDED_RECT {
                rect: rect(cx - radius, cy - radius, cx + radius, cy + radius),
                radiusX: radius,
                radiusY: radius,
            };
            self.rt.FillRoundedRectangle(&rr, &b);
        }
        Ok(())
    }

    /// Circle outline (used for the "here I am" rings).
    pub fn ring(&self, cx: f32, cy: f32, radius: f32, color: u32, width: f32) -> Result<()> {
        unsafe {
            let b = self.rt.CreateSolidColorBrush(&argb(color), None)?;
            let rr = D2D1_ROUNDED_RECT {
                rect: rect(cx - radius, cy - radius, cx + radius, cy + radius),
                radiusX: radius,
                radiusY: radius,
            };
            self.rt.DrawRoundedRectangle(&rr, &b, width, None);
        }
        Ok(())
    }

    // ------------------------------ text ------------------------------

    /// The first of these font families that is installed (e.g. Segoe Fluent
    /// Icons on Windows 11, Segoe MDL2 Assets on Windows 10).
    pub fn pick_font(&self, families: &[&str]) -> String {
        unsafe {
            let mut col = None;
            if self.dw.GetSystemFontCollection(&mut col, false).is_ok() {
                if let Some(col) = col {
                    for f in families {
                        let name = HSTRING::from(*f);
                        let mut index = 0u32;
                        let mut exists = windows::core::BOOL(0);
                        if col.FindFamilyName(&name, &mut index, &mut exists).is_ok()
                            && exists.as_bool()
                        {
                            return f.to_string();
                        }
                    }
                }
            }
        }
        families.first().map(|s| s.to_string()).unwrap_or_default()
    }

    fn format(
        &self,
        family: &str,
        size: f32,
        weight: i32,
        align: DWRITE_TEXT_ALIGNMENT,
    ) -> Result<IDWriteTextFormat> {
        unsafe {
            let fmt = self.dw.CreateTextFormat(
                &HSTRING::from(family),
                None,
                DWRITE_FONT_WEIGHT(weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size.max(1.0),
                &HSTRING::from("en-us"),
            )?;
            fmt.SetTextAlignment(align)?;
            fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            // Too long -> cut off with "..."
            let sign = self.dw.CreateEllipsisTrimmingSign(&fmt)?;
            let trim = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            fmt.SetTrimming(&trim, &sign)?;
            Ok(fmt)
        }
    }

    /// How wide this text is (never more than `max_w`).
    pub fn measure(
        &self,
        text: &str,
        family: &str,
        size: f32,
        weight: i32,
        max_w: f32,
    ) -> Result<f32> {
        if text.is_empty() {
            return Ok(0.0);
        }
        unsafe {
            let fmt = self.format(family, size, weight, DWRITE_TEXT_ALIGNMENT_LEADING)?;
            let t: Vec<u16> = text.encode_utf16().collect();
            let layout = self.dw.CreateTextLayout(&t, &fmt, max_w, size * 3.0)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            Ok(m.widthIncludingTrailingWhitespace.min(max_w).ceil())
        }
    }

    /// Draw text inside a box: vertically centred, horizontally centred or
    /// left-aligned, cut off with "..." if it doesn't fit.
    pub fn text(
        &self,
        text: &str,
        family: &str,
        size: f32,
        weight: i32,
        color: u32,
        r: D2D_RECT_F,
        center: bool,
    ) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        unsafe {
            let align = if center {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            };
            let fmt = self.format(family, size, weight, align)?;
            let b = self.rt.CreateSolidColorBrush(&argb(color), None)?;
            let t: Vec<u16> = text.encode_utf16().collect();
            self.rt.DrawText(
                &t,
                &fmt,
                &r,
                &b,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        Ok(())
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_invalid() {
                SelectObject(self.memdc, self.old);
            }
            if !self.bmp.is_invalid() {
                let _ = DeleteObject(self.bmp.into());
            }
            let _ = DeleteDC(self.memdc);
        }
    }
}

#[allow(dead_code)]
fn _unused(_: PCWSTR) {}
