//! Direct2D and DirectWrite rendering into a layered window.
//!
//! ## The pipeline, and why it has a copy in it
//!
//! ```text
//!   Direct2D draws ──▶ WIC bitmap (32bpp PBGRA) ──copy──▶ DIB section ──▶ UpdateLayeredWindow
//! ```
//!
//! `UpdateLayeredWindow` takes a GDI device context backed by a 32-bit
//! premultiplied-alpha bitmap. The obvious route is `ID2D1DCRenderTarget::BindDC`, which
//! draws Direct2D content straight onto a GDI DC and skips the copy. It is not used here:
//! its alpha handling when the result is then handed to `UpdateLayeredWindow` is genuinely
//! awkward, and the failure mode is a pill with a black box around it — a rendering bug
//! that looks like a compositing bug and sends the search in the wrong direction.
//!
//! Rendering to a WIC bitmap and copying is unambiguous. The surface is about 380×64 DIPs,
//! so the copy is roughly 100 KB at 100% scaling, once per frame at 33 Hz. That is nothing,
//! and it buys a pipeline where each stage's pixel format is stated rather than inferred.
//!
//! ## Everything is laid out in DIPs
//!
//! The render target is created at the monitor's DPI, so Direct2D scales; this module never
//! multiplies a coordinate by a scale factor. That is the whole point of doing it here
//! rather than in GDI, and it is what makes §9.6's mixed-DPI case tractable: on a DPI
//! change the render target is rebuilt and the same drawing code produces a larger bitmap.

use std::time::Duration;

use windows::Win32::Foundation::{HWND, POINT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Factory,
    ID2D1RenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC,
    SelectObject,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICImagingFactory,
    WICBitmapCacheOnLoad,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::Interface;
use windows_numerics::Vector2;

use crate::window::scale;
use crate::{OverlayError, OverlayState};

/// Pill size in device-independent pixels.
pub(crate) const OVERLAY_WIDTH_DIP: f32 = 380.0;
pub(crate) const OVERLAY_HEIGHT_DIP: f32 = 64.0;

// A guard against a units mix-up: these are DIPs, so they must be plausible as logical
// sizes rather than as pixels on any particular display. Checked at compile time, in every
// build, not just under `cargo test`.
const _: () = assert!(OVERLAY_WIDTH_DIP > 100.0 && OVERLAY_WIDTH_DIP < 800.0);
const _: () = assert!(OVERLAY_HEIGHT_DIP > 20.0 && OVERLAY_HEIGHT_DIP < 200.0);

/// Corner radius, half the height, so the ends are semicircular.
const RADIUS_DIP: f32 = OVERLAY_HEIGHT_DIP / 2.0;

/// Level meter geometry.
const BARS: usize = 24;
const BAR_WIDTH_DIP: f32 = 3.0;
const BAR_GAP_DIP: f32 = 3.0;
const BAR_MAX_DIP: f32 = 26.0;
const BAR_MIN_DIP: f32 = 3.0;

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    // Direct2D takes straight (non-premultiplied) colour and premultiplies on output when
    // the target's alpha mode says so, which it does below.
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

/// Owns the factories, the render target, and the GDI bitmap the result is copied into.
///
/// Rebuilt whenever the DPI changes, which is why it is one struct rather than fields
/// scattered across the window: a partial rebuild that left the render target at the old
/// scale would draw correctly into a bitmap of the wrong size.
pub(crate) struct Renderer {
    dpi: u32,
    width_px: i32,
    height_px: i32,

    _d2d: ID2D1Factory,
    _wic: IWICImagingFactory,
    bitmap: IWICBitmap,
    target: ID2D1RenderTarget,

    body: IDWriteTextFormat,
    hint: IDWriteTextFormat,

    /// Memory DC holding `dib`, handed to `UpdateLayeredWindow`.
    dc: HDC,
    dib: HBITMAP,
    /// The DIB's pixels, owned by GDI. Written by `CopyPixels`.
    bits: *mut u8,
}

// SAFETY: every field is a COM interface or GDI handle created on, and only ever touched
// by, the overlay's own thread. The struct never crosses a thread boundary — it is created
// inside `thread_main` and dropped there — and this impl exists only because the window
// state it lives in is moved into the thread at spawn.
unsafe impl Send for Renderer {}

impl std::fmt::Debug for Renderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Renderer")
            .field("dpi", &self.dpi)
            .field("width_px", &self.width_px)
            .field("height_px", &self.height_px)
            .finish_non_exhaustive()
    }
}

impl Renderer {
    pub(crate) fn new(dpi: u32) -> Result<Self, OverlayError> {
        let err = |e: windows::core::Error| OverlayError::Graphics(e.to_string());

        let width_px = scale(OVERLAY_WIDTH_DIP, dpi);
        let height_px = scale(OVERLAY_HEIGHT_DIP, dpi);

        // SAFETY: single-threaded factory on the thread that will use it exclusively.
        let d2d: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }.map_err(err)?;

        // SAFETY: standard COM activation of the WIC factory.
        let wic: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .map_err(err)?;

        // Premultiplied BGRA is what UpdateLayeredWindow requires, so it is the format the
        // whole chain is stated in rather than converted to at the end.
        // SAFETY: dimensions are positive and the pixel format GUID is a WIC constant.
        let bitmap = unsafe {
            wic.CreateBitmap(
                width_px as u32,
                height_px as u32,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnLoad,
            )
        }
        .map_err(err)?;

        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            // Telling the render target the real DPI is what lets every coordinate below
            // be a DIP. Leave these at 96 and the pill would render at the right pixel
            // size with content laid out for a 96-dpi display inside it.
            dpiX: dpi as f32,
            dpiY: dpi as f32,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: Default::default(),
        };
        // SAFETY: `bitmap` outlives the render target, which holds a reference to it.
        let target = unsafe { d2d.CreateWicBitmapRenderTarget(&bitmap, &props) }.map_err(err)?;
        // SAFETY: the target was just created.
        unsafe { target.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };

        // SAFETY: shared factory; DirectWrite objects here are used on one thread anyway.
        let dwrite: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.map_err(err)?;

        let body = text_format(&dwrite, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let hint = text_format(&dwrite, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        // SAFETY: both formats were just created.
        unsafe {
            body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING).map_err(err)?;
            body.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).map_err(err)?;
            hint.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING).map_err(err)?;
            hint.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).map_err(err)?;
        }

        let (dc, dib, bits) = create_dib(width_px, height_px)?;

        Ok(Self {
            dpi,
            width_px,
            height_px,
            _d2d: d2d,
            _wic: wic,
            bitmap,
            target,
            body,
            hint,
            dc,
            dib,
            bits,
        })
    }

    pub(crate) fn pixel_size(&self) -> (i32, i32) {
        (self.width_px, self.height_px)
    }

    /// Draw `state` and push the result to the window.
    pub(crate) fn draw(
        &mut self,
        hwnd: HWND,
        state: OverlayState,
        level: f32,
        elapsed: Duration,
    ) -> Result<(), OverlayError> {
        let err = |e: windows::core::Error| OverlayError::Graphics(e.to_string());
        let OverlayState::Recording { locked, .. } = state else {
            return Ok(());
        };

        // SAFETY: the target is valid and BeginDraw is balanced by EndDraw below.
        unsafe {
            self.target.BeginDraw();
            self.target.Clear(Some(&rgba(0, 0, 0, 0.0)));
        }

        let w = OVERLAY_WIDTH_DIP;
        let h = OVERLAY_HEIGHT_DIP;

        // Background. Near-black at 88%, which reads over both light and dark applications
        // without the overlay becoming the brightest thing on screen.
        let bg = self.brush(rgba(18, 18, 20, 0.88))?;
        let pill = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h },
            radiusX: RADIUS_DIP,
            radiusY: RADIUS_DIP,
        };
        // SAFETY: brush and target are both live.
        unsafe { self.target.FillRoundedRectangle(&pill, &bg) };

        // Recording dot, or the lock indicator when double-tap is engaged (§8.1's Locked
        // row is "Same, plus a lock indicator").
        let accent = if locked {
            self.brush(rgba(250, 190, 60, 1.0))? // amber: held open
        } else {
            self.brush(rgba(235, 60, 60, 1.0))? // red: hold to record
        };
        let dot =
            D2D1_ELLIPSE { point: Vector2 { X: 26.0, Y: h / 2.0 }, radiusX: 6.0, radiusY: 6.0 };
        // SAFETY: brush and target are both live.
        unsafe { self.target.FillEllipse(&dot, &accent) };
        if locked {
            // A second ring, so the locked state is distinguishable without relying on
            // colour alone.
            let ring = D2D1_ELLIPSE { radiusX: 10.0, radiusY: 10.0, ..dot };
            // SAFETY: as above.
            unsafe { self.target.DrawEllipse(&ring, &accent, 1.5, None) };
        }

        // Elapsed time.
        let text = self.brush(rgba(245, 245, 247, 1.0))?;
        let elapsed_s = elapsed.as_secs();
        let label: Vec<u16> = format!("{}:{:02}", elapsed_s / 60, elapsed_s % 60)
            .encode_utf16()
            .collect();
        let time_rect = D2D_RECT_F { left: 46.0, top: 0.0, right: 100.0, bottom: h };
        // SAFETY: `label` outlives the call; the rect and format are valid.
        unsafe {
            self.target.DrawText(
                &label,
                &self.body,
                &time_rect,
                &text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                Default::default(),
            );
        }

        self.draw_meter(level, h)?;

        // The hint. §8.1 requires "Esc to cancel" to be on screen during recording — the
        // abort path is worthless if the user does not know it exists.
        let dim = self.brush(rgba(245, 245, 247, 0.55))?;
        let hint: Vec<u16> = if locked {
            "locked · Esc to cancel".encode_utf16().collect()
        } else {
            "Esc to cancel".encode_utf16().collect()
        };
        let hint_rect = D2D_RECT_F { left: w - 150.0, top: 0.0, right: w - 22.0, bottom: h };
        // SAFETY: as above.
        unsafe {
            self.target.DrawText(
                &hint,
                &self.hint,
                &hint_rect,
                &dim,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                Default::default(),
            );
        }

        // SAFETY: balances BeginDraw. A failure here means the target is lost, which for a
        // WIC target cannot happen from a device reset — so it is reported, not retried.
        unsafe { self.target.EndDraw(None, None) }.map_err(err)?;

        self.present(hwnd)
    }

    /// The level meter: a row of bars whose height follows the input level.
    ///
    /// The bars are not all the same height for a given level. Each one is scaled by a
    /// fixed profile that peaks in the middle, so the meter reads as a waveform rather than
    /// a progress bar — the point is to show that the microphone is live, and a solid block
    /// that grows and shrinks looks like loading rather than listening.
    fn draw_meter(&mut self, level: f32, h: f32) -> Result<(), OverlayError> {
        let brush = self.brush(rgba(120, 200, 255, 0.95))?;

        // Perceptual, not linear: speech RMS spends most of its time low, so a linear meter
        // barely moves. A square root spreads the bottom of the range out.
        let level = level.clamp(0.0, 1.0).sqrt();

        let left = 108.0;
        let mid = h / 2.0;
        for i in 0..BARS {
            // Triangular profile, 0.35 at the ends and 1.0 in the middle.
            let t = i as f32 / (BARS - 1) as f32;
            let profile = 0.35 + 0.65 * (1.0 - (t - 0.5).abs() * 2.0);
            let height = (BAR_MIN_DIP + (BAR_MAX_DIP - BAR_MIN_DIP) * level * profile).max(BAR_MIN_DIP);

            let x = left + i as f32 * (BAR_WIDTH_DIP + BAR_GAP_DIP);
            let bar = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: mid - height / 2.0,
                    right: x + BAR_WIDTH_DIP,
                    bottom: mid + height / 2.0,
                },
                radiusX: BAR_WIDTH_DIP / 2.0,
                radiusY: BAR_WIDTH_DIP / 2.0,
            };
            // SAFETY: brush and target are both live.
            unsafe { self.target.FillRoundedRectangle(&bar, &brush) };
        }
        Ok(())
    }

    /// Copy the rendered bitmap into the DIB and hand it to the compositor.
    fn present(&mut self, hwnd: HWND) -> Result<(), OverlayError> {
        let err = |e: windows::core::Error| OverlayError::Graphics(e.to_string());

        let stride = (self.width_px * 4) as u32;
        let len = stride as usize * self.height_px as usize;
        // SAFETY: `bits` points at a DIB section of exactly `len` bytes, allocated with
        // the same dimensions and 32 bits per pixel as the WIC bitmap being copied.
        let dest = unsafe { std::slice::from_raw_parts_mut(self.bits, len) };
        // SAFETY: null rect means the whole bitmap; stride and buffer length match above.
        unsafe { self.bitmap.CopyPixels(std::ptr::null(), stride, dest) }.map_err(err)?;

        let size = SIZE { cx: self.width_px, cy: self.height_px };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            // 255: the bitmap's own per-pixel alpha decides everything. A constant alpha
            // here would multiply on top of it and dim the whole pill.
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        // A null position and null destination DC leave the window where it is and blend
        // against the desktop — position is `SetWindowPos`'s job, not this call's.
        // SAFETY: every pointer is either null or to a live local, and `dc` holds the DIB.
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                None,
                Some(&size),
                Some(self.dc),
                Some(&src),
                Default::default(),
                Some(&blend),
                ULW_ALPHA,
            )
        }
        .map_err(err)
    }

    fn brush(&self, colour: D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush, OverlayError> {
        // SAFETY: the target is live; a null brush-properties pointer means the default.
        unsafe { self.target.CreateSolidColorBrush(&colour, None) }
            .map_err(|e| OverlayError::Graphics(e.to_string()))
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        // SAFETY: both handles were created in `new` and are released exactly once. The
        // DIB is still selected into the DC; deleting the DC first releases it.
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.dib.into());
        }
    }
}

fn text_format(
    dwrite: &IDWriteFactory,
    size_dip: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
) -> Result<IDWriteTextFormat, OverlayError> {
    // Segoe UI Variable is Windows 11's UI face and Segoe UI is the fallback DirectWrite
    // picks on its own if it is missing, so naming one is enough.
    // SAFETY: the family name and locale are static wide strings.
    unsafe {
        dwrite.CreateTextFormat(
            windows::core::w!("Segoe UI Variable Display"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size_dip,
            windows::core::w!("en-us"),
        )
    }
    .map_err(|e| OverlayError::Graphics(e.to_string()))
}

/// A top-down 32-bit DIB section and the memory DC it is selected into.
///
/// Top-down (a negative height) so that row 0 is the top, matching WIC's layout. With a
/// bottom-up DIB the pill would render upside down, which is the kind of bug that is
/// obvious on screen and invisible in code.
fn create_dib(width: i32, height: i32) -> Result<(HDC, HBITMAP, *mut u8), OverlayError> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: a null DC creates a memory DC compatible with the screen.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return Err(OverlayError::Graphics("CreateCompatibleDC failed".into()));
    }
    // SAFETY: `info` is fully initialised; `bits` receives the allocation.
    let dib = unsafe { CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) }
        .map_err(|e| OverlayError::Graphics(e.to_string()))?;
    if bits.is_null() {
        // SAFETY: both handles are valid and are being released on the failure path.
        unsafe {
            let _ = DeleteObject(dib.into());
            let _ = DeleteDC(dc);
        }
        return Err(OverlayError::Graphics("CreateDIBSection returned no pixels".into()));
    }
    // SAFETY: the DIB was just created and nothing else is selected into this fresh DC.
    unsafe { SelectObject(dc, dib.into()) };

    Ok((dc, dib, bits.cast()))
}

/// Keeps the `Interface` import honest — `IWICBitmap::CopyPixels` is reached through it.
const _: fn() = || {
    fn assert_interface<T: Interface>() {}
    assert_interface::<IWICBitmap>();
};
