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
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
    D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Factory, ID2D1GradientStopCollection,
    ID2D1LinearGradientBrush, ID2D1RadialGradientBrush, ID2D1RenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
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

use crate::meter::METER_BARS;
use crate::state::{DEFAULT_HEIGHT_DIP, DEFAULT_WIDTH_DIP, Hit, RecordingNotice};
use crate::window::scale;
use crate::{OverlayError, OverlayState};

/// Corner radius, half the height, so the ends are semicircular. The height is the same
/// for every state — only the width varies (see [`OverlayState::size_dip`]) — so this is
/// still a constant.
const RADIUS_DIP: f32 = DEFAULT_HEIGHT_DIP / 2.0;

/// Shared layout. Every state puts its status indicator and its first text at the same x,
/// so a transition reads as one pill changing rather than as three different pills.
const DOT_X_DIP: f32 = 26.0;
const TEXT_LEFT_DIP: f32 = 46.0;
/// Width of the right-hand hint column, and its inset from the pill's edge.
///
/// Two widths: the recording hints are sentences ("locked · Esc to cancel"), while
/// `Inserted`'s clipboard disclosure is two words. Giving the short one the wide column
/// would take 50 DIP away from the executable name, which is §8.1's entire content for that
/// row and the thing that overflows first.
const HINT_WIDE_DIP: f32 = 150.0;
const HINT_NARROW_DIP: f32 = 100.0;
const HINT_RIGHT_MARGIN_DIP: f32 = 22.0;
/// Gap between the text column and the hint column, so they never touch.
const COLUMN_GAP_DIP: f32 = 8.0;

// The text column and the hint column must not overlap, or the longest label in each will
// collide at some DPI and the bug will look like a font-rendering problem. Checked in every
// build rather than under `cargo test`, like the pill dimensions above.
//
// These assert a usable column *exists*; they cannot assert the content fits it, because
// that depends on the font and the string. Overflow is handled at the other end, by the
// no-wrap-plus-ellipsis trimming set on `body` in `Renderer::new`.
const _: () = assert!(TEXT_LEFT_DIP + 60.0 < DEFAULT_WIDTH_DIP - HINT_WIDE_DIP);
const _: () = assert!(HINT_RIGHT_MARGIN_DIP < HINT_NARROW_DIP);
const _: () = assert!(HINT_NARROW_DIP < HINT_WIDE_DIP);

/// How much of a transcript `Preview` shows.
///
/// Chosen from the box rather than guessed: ~512 DIP of text width at 15 DIP semi-bold is
/// roughly 70 characters a line, and the text area holds about four lines. 260 leaves a
/// margin for wide characters — and comfortably clears the longest real dictation recorded
/// during testing so far (201 characters), so ordinary sentences are never cut.
///
/// The cap is applied here rather than left to DirectWrite. With wrapping on, trimming
/// applies to the last line and overflowing text is simply clipped, neither of which yields
/// a count of what was hidden — and a silent cut is the one thing §5.4's safety property
/// cannot afford.
const PREVIEW_MAX_CHARS: usize = 260;

/// Split a transcript into what `Preview` displays and how many characters it hides.
///
/// Counts `char`s, not bytes: a byte-based cut can land inside a multi-byte character, and
/// the count reported to the user would be in units they do not have.
fn truncate_for_preview(text: &str) -> (String, usize) {
    let total = text.chars().count();
    if total <= PREVIEW_MAX_CHARS {
        return (text.to_owned(), 0);
    }
    let shown: String = text.chars().take(PREVIEW_MAX_CHARS).collect();
    (shown + "…", total - PREVIEW_MAX_CHARS)
}

/// Level meter geometry. The meter spans `METER_LEFT_DIP..METER_RIGHT_DIP`, split into
/// `METER_BARS` equal slots with one bar centred in each.
const METER_LEFT_DIP: f32 = 104.0;
const METER_RIGHT_DIP: f32 = 222.0;
const BAR_WIDTH_DIP: f32 = 3.0;
const BAR_MIN_DIP: f32 = 3.0;
const BAR_RANGE_DIP: f32 = 25.0;

// The bars must end before the hint column starts, or the longest hint ("locked · Esc to
// cancel") draws over the newest bars. The old meter ended at ~249 DIP against a column
// starting at 230, which is the overlap this replaces.
const _: () = assert!(METER_RIGHT_DIP < DEFAULT_WIDTH_DIP - HINT_WIDE_DIP);
// The tallest bar fits inside the pill.
const _: () = assert!(BAR_MIN_DIP + BAR_RANGE_DIP < DEFAULT_HEIGHT_DIP);

/// Halo behind the recording dot: radius, and the period of its pulse.
const HALO_RADIUS_DIP: f32 = 13.0;
const HALO_PERIOD_S: f32 = 1.2;

/// Left edge and height of bar `i` for a level `v` in 0..1, in DIPs.
fn bar_geometry(i: usize, v: f32) -> (f32, f32) {
    let slot = (METER_RIGHT_DIP - METER_LEFT_DIP) / METER_BARS as f32;
    let x = METER_LEFT_DIP + (i as f32 + 0.5) * slot - BAR_WIDTH_DIP / 2.0;
    let height = BAR_MIN_DIP + BAR_RANGE_DIP * v.clamp(0.0, 1.0);
    (x, height)
}

/// Older bars are fainter: 0.35 for the oldest, 1.0 for the newest.
fn bar_opacity(i: usize) -> f32 {
    0.35 + 0.65 * i as f32 / (METER_BARS - 1) as f32
}

/// Opacity of the halo at `t` seconds into the recording, 0.35..1.0, one pulse per period.
fn halo_opacity(t: f32) -> f32 {
    let phase = (std::f32::consts::TAU * t / HALO_PERIOD_S).sin();
    0.35 + 0.65 * (0.5 + 0.5 * phase)
}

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
    /// The logical size this renderer was built for. Kept so the window can tell whether a
    /// state change needs a rebuild — see [`Renderer::matches`].
    width_dip: f32,
    height_dip: f32,
    width_px: i32,
    height_px: i32,

    _d2d: ID2D1Factory,
    _wic: IWICImagingFactory,
    bitmap: IWICBitmap,
    target: ID2D1RenderTarget,

    body: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    /// Centred, for text inside a button rather than laid out along the pill.
    button: IDWriteTextFormat,
    /// Wrapping and top-aligned, for `Preview`'s multi-line transcript. The only format
    /// that wraps — every other row is deliberately one line.
    preview: IDWriteTextFormat,
    /// Like `hint`, but left-aligned, for the note under `Preview`'s transcript.
    hint_left: IDWriteTextFormat,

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
    pub(crate) fn new(dpi: u32, (width_dip, height_dip): (f32, f32)) -> Result<Self, OverlayError> {
        let err = |e: windows::core::Error| OverlayError::Graphics(e.to_string());

        let width_px = scale(width_dip, dpi);
        let height_px = scale(height_dip, dpi);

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
        let button = text_format(&dwrite, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let preview = text_format(&dwrite, 15.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        let hint_left = text_format(&dwrite, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        // SAFETY: both formats were just created.
        unsafe {
            body.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING).map_err(err)?;
            body.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).map_err(err)?;
            hint.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING).map_err(err)?;
            hint.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).map_err(err)?;

            // Never wrap. DirectWrite's default wraps on overflow, and in a 64-DIP pill
            // that means two cramped lines rather than a legible one. The pill is a fixed
            // width by design, so overflow is a real case: `Inserted` prints an executable
            // name, and while `notepad.exe` fits comfortably, `msedgewebview2.exe` does
            // not. Every test in this project so far has been Notepad, which is exactly
            // why this would otherwise have gone unnoticed until §9.4's injection matrix.
            // Centred in both axes, because this one is drawn into a button rect rather
            // than along the pill.
            button.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER).map_err(err)?;
            button.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).map_err(err)?;

            body.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).map_err(err)?;
            hint.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).map_err(err)?;
            button.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).map_err(err)?;

            // Preview is the exception: a transcript is a sentence, not a label, so it
            // wraps and starts at the top of its box rather than being centred in it.
            // Deliberately no trimming — the character cap is applied in `truncate_for_preview`
            // so the overflow can be counted and reported.
            preview.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING).map_err(err)?;
            preview.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR).map_err(err)?;

            hint_left.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING).map_err(err)?;
            hint_left.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER).map_err(err)?;
            hint_left.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).map_err(err)?;

            // With wrapping off, overflow clips mid-glyph unless it is trimmed. An ellipsis
            // says "there was more" where a clean cut looks like the name itself.
            let ellipsis = dwrite.CreateEllipsisTrimmingSign(&body).map_err(err)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            body.SetTrimming(&trimming, &ellipsis).map_err(err)?;
        }

        let (dc, dib, bits) = create_dib(width_px, height_px)?;

        Ok(Self {
            dpi,
            width_dip,
            height_dip,
            width_px,
            height_px,
            _d2d: d2d,
            _wic: wic,
            bitmap,
            target,
            body,
            hint,
            button,
            preview,
            hint_left,
            dc,
            dib,
            bits,
        })
    }

    pub(crate) fn pixel_size(&self) -> (i32, i32) {
        (self.width_px, self.height_px)
    }

    /// Whether this renderer was built for `dpi` at `size`, and so can draw it as-is.
    ///
    /// Both halves matter and for the same reason. A stale DPI draws content laid out for
    /// the wrong scale; a stale size draws a `Blocked` pill into a 380-wide bitmap with its
    /// buttons cropped off — while `hit_targets` still reports them at their true
    /// positions, so the user would be clicking controls they cannot see.
    pub(crate) fn matches(&self, dpi: u32, size: (f32, f32)) -> bool {
        self.dpi == dpi && self.width_dip == size.0 && self.height_dip == size.1
    }

    /// Draw `state` and push the result to the window.
    ///
    /// Dispatches on the state with an arm each, deliberately exhaustive rather than a
    /// `let ... else` that falls through: a new §8.1 row added without a drawing routine
    /// must fail to compile here, not show an empty pill and send the search into the
    /// window layer.
    pub(crate) fn draw(
        &mut self,
        hwnd: HWND,
        state: &OverlayState,
        bars: &[f32; METER_BARS],
        elapsed: Duration,
    ) -> Result<(), OverlayError> {
        let err = |e: windows::core::Error| OverlayError::Graphics(e.to_string());

        match state {
            OverlayState::Hidden => return Ok(()),
            OverlayState::Recording { .. }
            | OverlayState::Transcribing { .. }
            | OverlayState::Refining { .. }
            | OverlayState::Inserted { .. }
            | OverlayState::Blocked { .. }
            | OverlayState::Preview { .. }
            | OverlayState::Failed { .. } => {}
        }

        // SAFETY: the target is valid and BeginDraw is balanced by EndDraw below.
        unsafe {
            self.target.BeginDraw();
            self.target.Clear(Some(&rgba(0, 0, 0, 0.0)));
        }

        // EndDraw must run even when a drawing step fails: an unbalanced BeginDraw leaves
        // the target in a drawing state and every later frame fails with it. So the steps
        // run in `draw_state`, and the first error is returned only after EndDraw.
        let body = self.draw_state(state, bars, elapsed);

        // SAFETY: balances BeginDraw. A failure here means the target is lost, which for a
        // WIC target cannot happen from a device reset — so it is reported, not retried.
        let end = unsafe { self.target.EndDraw(None, None) }.map_err(err);

        body?;
        end?;

        self.present(hwnd)
    }

    /// Everything drawn between BeginDraw and EndDraw.
    fn draw_state(
        &mut self,
        state: &OverlayState,
        bars: &[f32; METER_BARS],
        elapsed: Duration,
    ) -> Result<(), OverlayError> {
        self.draw_background()?;

        match state {
            OverlayState::Hidden => unreachable!("returned before BeginDraw"),
            OverlayState::Recording { locked, notice, .. } => {
                self.draw_recording(*locked, *notice, elapsed)?
            }
            OverlayState::Transcribing { .. } => self.draw_transcribing(elapsed)?,
            OverlayState::Refining { .. } => self.draw_refining(elapsed)?,
            OverlayState::Inserted { app, chars, clipboard } => {
                self.draw_inserted(app, *chars, *clipboard)?
            }
            OverlayState::Blocked { intended, retried } => {
                self.draw_blocked(state, intended, *retried)?
            }
            OverlayState::Preview { text, app } => self.draw_preview(state, text, app)?,
            OverlayState::Failed { reason, .. } => self.draw_failed(state, reason)?,
        }

        // Only Recording has a live microphone behind it. Drawing the meter anywhere else
        // would show a waveform frozen at whatever the last sample happened to be, which
        // reads as a hang rather than as progress.
        // A mic notice replaces the meter: bars beside "no sound" would contradict it.
        if matches!(state, OverlayState::Recording { notice: None, .. }) {
            self.draw_meter(bars)?;
        }
        Ok(())
    }

    /// The pill itself, common to every visible state.
    ///
    /// A near-black vertical gradient at 90% (a touch lighter at the top) with a faint
    /// white hairline, which reads over both light and dark applications without the
    /// overlay becoming the brightest thing on screen.
    fn draw_background(&mut self) -> Result<(), OverlayError> {
        let stops = self.gradient_stops(&[
            D2D1_GRADIENT_STOP { position: 0.0, color: rgba(30, 30, 35, 0.90) },
            D2D1_GRADIENT_STOP { position: 1.0, color: rgba(14, 14, 17, 0.90) },
        ])?;
        let bg = self.linear_brush((0.0, 0.0), (0.0, self.height_dip), &stops)?;
        let pill = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: self.width_dip,
                bottom: self.height_dip,
            },
            radiusX: RADIUS_DIP,
            radiusY: RADIUS_DIP,
        };
        // SAFETY: brush and target are both live.
        unsafe { self.target.FillRoundedRectangle(&pill, &bg) };

        // Inset by half the stroke width so the 1 DIP line sits wholly inside the pill
        // instead of being clipped at the bitmap edge.
        let outline = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 0.5,
                top: 0.5,
                right: self.width_dip - 0.5,
                bottom: self.height_dip - 0.5,
            },
            radiusX: RADIUS_DIP - 0.5,
            radiusY: RADIUS_DIP - 0.5,
        };
        let line = self.brush(rgba(255, 255, 255, 0.10))?;
        // SAFETY: brush and target are both live; a null stroke style means solid.
        unsafe { self.target.DrawRoundedRectangle(&outline, &line, 1.0, None) };
        Ok(())
    }

    /// §8.1's Recording row, and its Locked variant.
    fn draw_recording(
        &mut self,
        locked: bool,
        notice: Option<RecordingNotice>,
        elapsed: Duration,
    ) -> Result<(), OverlayError> {
        let h = self.height_dip;

        // Recording dot, or the lock indicator when double-tap is engaged (§8.1's Locked
        // row is "Same, plus a lock indicator").
        let accent = if locked || notice.is_some() {
            rgba(250, 190, 60, 1.0) // amber: held open, or the mic needs attention
        } else {
            rgba(235, 60, 60, 1.0) // red: hold to record
        };
        self.draw_halo(accent, elapsed)?;
        self.draw_dot(accent)?;
        if locked {
            // A second ring, so the locked state is distinguishable without relying on
            // colour alone.
            let brush = self.brush(accent)?;
            let ring = D2D1_ELLIPSE {
                point: Vector2 { X: DOT_X_DIP, Y: h / 2.0 },
                radiusX: 10.0,
                radiusY: 10.0,
            };
            // SAFETY: brush and target are both live.
            unsafe { self.target.DrawEllipse(&ring, &brush, 1.5, None) };
        }

        self.draw_elapsed(elapsed)?;

        // A mic problem takes the meter's place and the hint's, in the column from the
        // meter's left edge to the pill's right margin. The dot and timer stay.
        if let Some(notice) = notice {
            let brush = self.brush(rgba(245, 245, 247, 1.0))?;
            let label: Vec<u16> = notice.text().encode_utf16().collect();
            let rect = D2D_RECT_F {
                left: METER_LEFT_DIP,
                top: 0.0,
                right: self.width_dip - HINT_RIGHT_MARGIN_DIP,
                bottom: h,
            };
            // SAFETY: `label` outlives the call; the rect and format are valid.
            unsafe {
                self.target.DrawText(
                    &label,
                    &self.hint_left,
                    &rect,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    Default::default(),
                );
            }
            return Ok(());
        }

        // §8.1 requires "Esc to cancel" to be on screen during recording — the abort path
        // is worthless if the user does not know it exists.
        let hint = if locked { "locked · Esc to cancel" } else { "Esc to cancel" };
        self.draw_hint(hint, HINT_WIDE_DIP)
    }

    /// §8.1's Transcribing row, reduced — see [`OverlayState::Transcribing`].
    ///
    /// No meter (the microphone has stopped) and no "Esc to cancel" (the request is not
    /// cancellable, so offering it would be a lie). What remains is a neutral dot, the
    /// elapsed counter still running, and a word for what is happening.
    fn draw_transcribing(&mut self, elapsed: Duration) -> Result<(), OverlayError> {
        // Blue rather than red: recording has stopped, and a red dot that outlives the
        // microphone is the overlay claiming to still be listening.
        self.draw_dot(rgba(120, 200, 255, 1.0))?;
        self.draw_elapsed(elapsed)?;
        self.draw_hint("transcribing…", HINT_WIDE_DIP)
    }

    /// §8.1's Refining row — same reduced contract as Transcribing, different word.
    fn draw_refining(&mut self, elapsed: Duration) -> Result<(), OverlayError> {
        // Violet-leaning blue so refine is distinct from STT without inventing a new layout.
        self.draw_dot(rgba(180, 160, 255, 1.0))?;
        self.draw_elapsed(elapsed)?;
        self.draw_hint("refining…", HINT_WIDE_DIP)
    }

    /// §8.1's Inserted row: "Target app name, brief".
    fn draw_inserted(
        &mut self,
        app: &str,
        chars: usize,
        clipboard: bool,
    ) -> Result<(), OverlayError> {
        let h = self.height_dip;

        // Green, and a tick rather than a dot, so success is not carried by colour alone.
        let accent = rgba(90, 210, 130, 1.0);
        let brush = self.brush(accent)?;
        let ring = D2D1_ELLIPSE {
            point: Vector2 { X: DOT_X_DIP, Y: h / 2.0 },
            radiusX: 9.0,
            radiusY: 9.0,
        };
        // SAFETY: brush and target are both live.
        unsafe { self.target.DrawEllipse(&ring, &brush, 1.5, None) };
        // The tick, as two strokes inside the ring.
        let (cx, cy) = (DOT_X_DIP, h / 2.0);
        // SAFETY: as above; all four points are finite.
        unsafe {
            self.target.DrawLine(
                Vector2 { X: cx - 4.0, Y: cy },
                Vector2 { X: cx - 1.0, Y: cy + 3.5 },
                &brush,
                1.8,
                None,
            );
            self.target.DrawLine(
                Vector2 { X: cx - 1.0, Y: cy + 3.5 },
                Vector2 { X: cx + 4.5, Y: cy - 3.5 },
                &brush,
                1.8,
                None,
            );
        }

        // The target application, which is the whole content of §8.1's Inserted row. It is
        // the re-verified identity from G2, so this is also the user's confirmation that
        // the text went where they meant it to.
        //
        // The name comes first and the count second, deliberately: the text is trimmed with
        // an ellipsis when it will not fit, and this ordering means a long executable name
        // costs the user the character count rather than the answer to "where did it go".
        let text = self.brush(rgba(245, 245, 247, 1.0))?;
        let label: Vec<u16> = format!("{app} · {chars} chars").encode_utf16().collect();
        // The hint column only exists when there is a disclosure to put in it; without one
        // the name gets the rest of the pill.
        let right = if clipboard {
            self.width_dip - HINT_NARROW_DIP - COLUMN_GAP_DIP
        } else {
            self.width_dip - HINT_RIGHT_MARGIN_DIP
        };
        let rect = D2D_RECT_F { left: TEXT_LEFT_DIP, top: 0.0, right, bottom: h };
        // SAFETY: `label` outlives the call; the rect and format are valid.
        unsafe {
            self.target.DrawText(
                &label,
                &self.body,
                &rect,
                &text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                Default::default(),
            );
        }

        // Invariant 5's disclosure. Amber rather than dimmed grey: this is the one thing on
        // the pill the user might need to act on, because a clipboard manager has just
        // taken a permanent copy of whatever was dictated.
        if clipboard {
            let warn = self.brush(rgba(250, 190, 60, 0.95))?;
            let hint: Vec<u16> = "clipboard used".encode_utf16().collect();
            let rect = D2D_RECT_F {
                left: self.width_dip - HINT_NARROW_DIP,
                top: 0.0,
                right: self.width_dip - HINT_RIGHT_MARGIN_DIP,
                bottom: h,
            };
            // SAFETY: as above.
            unsafe {
                self.target.DrawText(
                    &hint,
                    &self.hint,
                    &rect,
                    &warn,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    Default::default(),
                );
            }
        }
        Ok(())
    }

    /// §8.1's Blocked row: "Focus changed — Slack is no longer active", with paste-anyway.
    ///
    /// The two controls are drawn from `state.hit_targets()`, the same geometry the window
    /// hit-tests against. Laying them out separately here would let the drawn button and
    /// the clickable button drift apart, which presents as a control that works if you
    /// click slightly off it.
    fn draw_blocked(
        &mut self,
        state: &OverlayState,
        intended: &str,
        retried: bool,
    ) -> Result<(), OverlayError> {
        // Amber, not red: nothing failed and nothing was lost. G2 did exactly its job, and
        // the text is being held. Red would read as an error the user has to recover from —
        // and red is now `Failed`'s, which is the state this one must not be mistaken for.
        self.draw_dot(rgba(250, 190, 60, 1.0))?;

        // §7.6: name the window the text was *meant* for, not whatever stole focus. On a
        // retry the sentence becomes an instruction, because the user has already pressed
        // the button once and Windows declined to move focus for us.
        // Shorter than §8.1's illustrative "Focus changed — Slack is no longer active".
        // That wording is ~330 DIP at this weight and size, against a message column of
        // ~346 once the two controls are placed — and the executable name can be twice the
        // length of the example's. The trimming added for `Inserted` would then quietly eat
        // the end of the sentence, which is the half that carries the meaning. What is left
        // says the same thing: the window is not focused, so nothing was inserted.
        let message = if retried {
            format!("Click {intended}, then paste again")
        } else {
            format!("{intended} is no longer focused")
        };
        self.draw_message_row(state, &message)
    }

    /// §8.1's Failed row: "Error, plus retry. Never a dead end (G3)."
    ///
    /// Red, and the only state that uses it. `Blocked` is amber precisely because nothing
    /// went wrong there — G2 did its job and the text is safe. Here something did go wrong,
    /// and the two must not look alike: they arrive at the same moment in the pipeline, sit
    /// in the same place on screen, and say roughly the same number of words. Colour is the
    /// fastest thing the user reads, so it has to be the thing that separates them.
    ///
    /// The reason is drawn with the same trimming as every other row, which means a long
    /// provider error is cut. That is why the caller is asked to put the kind of failure
    /// first — "transcription failed: …" survives the cut; "… HTTP 503 from eastus" does
    /// not, and does not need to.
    fn draw_failed(&mut self, state: &OverlayState, reason: &str) -> Result<(), OverlayError> {
        self.draw_dot(rgba(235, 60, 60, 1.0))?;
        self.draw_message_row(state, reason)
    }

    /// A sentence in the text column, ending where the state's controls begin, then the
    /// controls themselves.
    ///
    /// The shape `Blocked` and `Failed` share. The column's right edge is derived from
    /// `hit_targets()` rather than from a constant, so a state that gains or loses a
    /// control — which `Failed` does, depending on `retryable` — gets a message column that
    /// grows or shrinks to match instead of leaving a gap or overlapping a button.
    fn draw_message_row(
        &mut self,
        state: &OverlayState,
        message: &str,
    ) -> Result<(), OverlayError> {
        let text = self.brush(rgba(245, 245, 247, 1.0))?;
        let label: Vec<u16> = message.encode_utf16().collect();
        let controls_left = state
            .hit_targets()
            .iter()
            .map(|(_, r)| r.left)
            .fold(self.width_dip, f32::min);
        let rect = D2D_RECT_F {
            left: TEXT_LEFT_DIP,
            top: 0.0,
            right: controls_left - COLUMN_GAP_DIP,
            bottom: self.height_dip,
        };
        // SAFETY: `label` outlives the call; the rect and format are valid.
        unsafe {
            self.target.DrawText(
                &label,
                &self.body,
                &rect,
                &text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                Default::default(),
            );
        }

        self.draw_controls(state)
    }

    /// Draw every control the state declares, from the state's own geometry.
    ///
    /// Shared by `Blocked` and `Preview` rather than written per state, for the same reason
    /// the geometry is defined once: a second copy would drift, and the symptom would be a
    /// button drawn where it cannot be clicked.
    fn draw_controls(&mut self, state: &OverlayState) -> Result<(), OverlayError> {
        let text = self.brush(rgba(245, 245, 247, 1.0))?;
        for (hit, r) in state.hit_targets() {
            let rect = D2D_RECT_F {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            };
            let (fill, label) = match hit {
                // The affirmative actions get the filled button. They are also the
                // irreversible ones, which is why neither sits at the outer edge where a
                // click aimed past the pill would land.
                Hit::PasteAnyway => (rgba(70, 120, 200, 0.95), "Paste anyway"),
                Hit::Accept => (rgba(70, 120, 200, 0.95), "Accept"),
                // Retry is affirmative but not irreversible — it re-runs work that already
                // failed — so it gets the filled treatment without the caution the other
                // two earn by landing text somewhere.
                Hit::Retry => (rgba(70, 120, 200, 0.95), "Retry"),
                // Labelled where it stands beside `Accept` and glyph-only elsewhere:
                // `Preview` presents a genuine choice between two actions, and a bare ✕
                // against a worded button would imply a default.
                //
                // Asked of the state rather than inferred from `text_area().is_some()`,
                // which is what this used to test. That worked only while `Preview` was the
                // one state with a text area; it was a proxy, and `Failed` is where the
                // proxy would have broken — an error message is closer to a transcript than
                // to a label, so a text area there would have put "Discard" on a button
                // that discards a *failure*, which is not a choice anyone is making.
                Hit::Dismiss if state.dismiss_is_a_choice() => {
                    (rgba(255, 255, 255, 0.10), "Discard")
                }
                Hit::Dismiss => (rgba(255, 255, 255, 0.10), "✕"),
            };
            let button = D2D1_ROUNDED_RECT {
                rect,
                radiusX: (r.bottom - r.top) / 2.0,
                radiusY: (r.bottom - r.top) / 2.0,
            };
            let brush = self.brush(fill)?;
            // SAFETY: brush and target are both live.
            unsafe { self.target.FillRoundedRectangle(&button, &brush) };

            let label: Vec<u16> = label.encode_utf16().collect();
            // SAFETY: `label` outlives the call; the rect and format are valid.
            unsafe {
                self.target.DrawText(
                    &label,
                    &self.button,
                    &rect,
                    &text,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    Default::default(),
                );
            }
        }
        Ok(())
    }

    /// §8.1's Preview row (§5.4): the transcript, with accept and discard.
    ///
    /// The controls come from `state.hit_targets()` and the text box from
    /// `state.text_area()`, so what is drawn and what is clickable are the same geometry.
    fn draw_preview(
        &mut self,
        state: &OverlayState,
        text: &str,
        app: &str,
    ) -> Result<(), OverlayError> {
        let area = state.text_area().expect("Preview defines a text area");

        // The transcript, which is the whole content of this row.
        let (shown, hidden) = truncate_for_preview(text);
        let brush = self.brush(rgba(245, 245, 247, 1.0))?;
        let label: Vec<u16> = shown.encode_utf16().collect();
        let rect = D2D_RECT_F {
            left: area.left,
            top: area.top,
            right: area.right,
            bottom: area.bottom,
        };
        // SAFETY: `label` outlives the call; the rect and format are valid.
        unsafe {
            self.target.DrawText(
                &label,
                &self.preview,
                &rect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                Default::default(),
            );
        }

        // Destination, bottom-left, opposite the controls. §5.4's danger is app-specific —
        // a wrong paste into a shell runs — so which application is about to receive this
        // is part of the decision, not decoration.
        //
        // When the transcript did not fit, the count of what is hidden replaces it and is
        // drawn in amber. Accept stays pressable on text the user cannot fully see, which
        // is a real weakening of the guarantee in the case it exists for; the least it can
        // do is not pretend the text ended where the box did.
        let (note, colour) = match hidden {
            0 => (format!("→ {app}"), rgba(245, 245, 247, 0.55)),
            n => (format!("+{n} more characters not shown"), rgba(250, 190, 60, 0.95)),
        };
        let note_brush = self.brush(colour)?;
        let note: Vec<u16> = note.encode_utf16().collect();
        let controls_top = state.hit_targets().iter().map(|(_, r)| r.top).fold(0.0, f32::max);
        let rect = D2D_RECT_F {
            left: area.left,
            top: controls_top,
            right: area.right,
            bottom: self.height_dip,
        };
        // SAFETY: as above.
        unsafe {
            self.target.DrawText(
                &note,
                &self.hint_left,
                &rect,
                &note_brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                Default::default(),
            );
        }

        self.draw_controls(state)
    }

    /// The status dot, in the same place in every state so it reads as one indicator
    /// changing colour rather than as different pills.
    fn draw_dot(&mut self, colour: D2D1_COLOR_F) -> Result<(), OverlayError> {
        let brush = self.brush(colour)?;
        let dot = D2D1_ELLIPSE {
            point: Vector2 { X: DOT_X_DIP, Y: self.height_dip / 2.0 },
            radiusX: 6.0,
            radiusY: 6.0,
        };
        // SAFETY: brush and target are both live.
        unsafe { self.target.FillEllipse(&dot, &brush) };
        Ok(())
    }

    /// The elapsed counter, shared by Recording and Transcribing so it does not jump
    /// position when the state changes underneath it.
    fn draw_elapsed(&mut self, elapsed: Duration) -> Result<(), OverlayError> {
        let text = self.brush(rgba(245, 245, 247, 1.0))?;
        let secs = elapsed.as_secs();
        let label: Vec<u16> =
            format!("{}:{:02}", secs / 60, secs % 60).encode_utf16().collect();
        let rect = D2D_RECT_F {
            left: TEXT_LEFT_DIP,
            top: 0.0,
            right: TEXT_LEFT_DIP + 54.0,
            bottom: self.height_dip,
        };
        // SAFETY: `label` outlives the call; the rect and format are valid.
        unsafe {
            self.target.DrawText(
                &label,
                &self.body,
                &rect,
                &text,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                Default::default(),
            );
        }
        Ok(())
    }

    /// Right-aligned dimmed text at the end of the pill.
    fn draw_hint(&mut self, hint: &str, width: f32) -> Result<(), OverlayError> {
        let dim = self.brush(rgba(245, 245, 247, 0.55))?;
        let hint: Vec<u16> = hint.encode_utf16().collect();
        let rect = D2D_RECT_F {
            left: self.width_dip - width,
            top: 0.0,
            right: self.width_dip - HINT_RIGHT_MARGIN_DIP,
            bottom: self.height_dip,
        };
        // SAFETY: `hint` outlives the call; the rect and format are valid.
        unsafe {
            self.target.DrawText(
                &hint,
                &self.hint,
                &rect,
                &dim,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                Default::default(),
            );
        }
        Ok(())
    }

    /// A soft glow behind the recording dot that pulses, so the pill reads as live even in
    /// a silent room. Drawn before the dot so the dot stays crisp on top.
    fn draw_halo(&mut self, accent: D2D1_COLOR_F, elapsed: Duration) -> Result<(), OverlayError> {
        let inner = D2D1_COLOR_F { a: 0.55, ..accent };
        let outer = D2D1_COLOR_F { a: 0.0, ..accent };
        let stops = self.gradient_stops(&[
            D2D1_GRADIENT_STOP { position: 0.45, color: inner },
            D2D1_GRADIENT_STOP { position: 1.0, color: outer },
        ])?;
        let centre = Vector2 { X: DOT_X_DIP, Y: self.height_dip / 2.0 };
        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: centre,
            gradientOriginOffset: Vector2 { X: 0.0, Y: 0.0 },
            radiusX: HALO_RADIUS_DIP,
            radiusY: HALO_RADIUS_DIP,
        };
        // SAFETY: the target and the stop collection are live; null brush properties mean
        // the defaults.
        let brush: ID2D1RadialGradientBrush =
            unsafe { self.target.CreateRadialGradientBrush(&props, None, &stops) }
                .map_err(|e| OverlayError::Graphics(e.to_string()))?;
        // SAFETY: the brush was just created.
        unsafe { brush.SetOpacity(halo_opacity(elapsed.as_secs_f32())) };
        let halo = D2D1_ELLIPSE {
            point: centre,
            radiusX: HALO_RADIUS_DIP,
            radiusY: HALO_RADIUS_DIP,
        };
        // SAFETY: brush and target are both live.
        unsafe { self.target.FillEllipse(&halo, &brush) };
        Ok(())
    }

    /// The level meter: a scrolling history, oldest bar on the left, newest on the right.
    ///
    /// One gradient brush spans the whole meter so the colour belongs to the position, not
    /// to each bar; older bars are drawn fainter, which makes the scroll direction obvious.
    fn draw_meter(&mut self, bars: &[f32; METER_BARS]) -> Result<(), OverlayError> {
        let stops = self.gradient_stops(&[
            D2D1_GRADIENT_STOP { position: 0.0, color: rgba(80, 200, 255, 1.0) },
            D2D1_GRADIENT_STOP { position: 1.0, color: rgba(170, 125, 255, 1.0) },
        ])?;
        let mid = self.height_dip / 2.0;
        let brush = self.linear_brush((METER_LEFT_DIP, mid), (METER_RIGHT_DIP, mid), &stops)?;

        for (i, &v) in bars.iter().enumerate() {
            let (x, height) = bar_geometry(i, v);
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
            unsafe {
                brush.SetOpacity(bar_opacity(i));
                self.target.FillRoundedRectangle(&bar, &brush);
            }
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

    fn gradient_stops(
        &self,
        stops: &[D2D1_GRADIENT_STOP],
    ) -> Result<ID2D1GradientStopCollection, OverlayError> {
        // SAFETY: the target is live and `stops` is a valid slice for the call.
        unsafe {
            self.target.CreateGradientStopCollection(stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
        }
        .map_err(|e| OverlayError::Graphics(e.to_string()))
    }

    fn linear_brush(
        &self,
        from: (f32, f32),
        to: (f32, f32),
        stops: &ID2D1GradientStopCollection,
    ) -> Result<ID2D1LinearGradientBrush, OverlayError> {
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: Vector2 { X: from.0, Y: from.1 },
            endPoint: Vector2 { X: to.0, Y: to.1 },
        };
        // SAFETY: the target and the stop collection are live; null brush properties mean
        // the defaults.
        unsafe { self.target.CreateLinearGradientBrush(&props, None, stops) }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_sit_inside_the_meter_span_and_do_not_overlap() {
        let mut prev_right = METER_LEFT_DIP;
        for i in 0..METER_BARS {
            let (x, _) = bar_geometry(i, 0.5);
            assert!(x >= prev_right, "bar {i} overlaps the previous one");
            prev_right = x + BAR_WIDTH_DIP;
            assert!(prev_right <= METER_RIGHT_DIP, "bar {i} leaves the span");
        }
    }

    #[test]
    fn bar_height_follows_level_and_is_clamped() {
        assert_eq!(bar_geometry(0, 0.0).1, BAR_MIN_DIP);
        assert_eq!(bar_geometry(0, 1.0).1, BAR_MIN_DIP + BAR_RANGE_DIP);
        assert_eq!(bar_geometry(0, 5.0).1, BAR_MIN_DIP + BAR_RANGE_DIP);
        assert_eq!(bar_geometry(0, -1.0).1, BAR_MIN_DIP);
    }

    #[test]
    fn older_bars_are_fainter() {
        assert!((bar_opacity(0) - 0.35).abs() < 1e-6);
        assert!((bar_opacity(METER_BARS - 1) - 1.0).abs() < 1e-6);
        for i in 1..METER_BARS {
            assert!(bar_opacity(i) > bar_opacity(i - 1));
        }
    }

    #[test]
    fn halo_opacity_stays_in_range_and_pulses() {
        let mut lo = f32::MAX;
        let mut hi = f32::MIN;
        for k in 0..240 {
            let o = halo_opacity(k as f32 * 0.01);
            assert!((0.0..=1.0).contains(&o), "out of range: {o}");
            lo = lo.min(o);
            hi = hi.max(o);
        }
        assert!(lo < 0.4 && hi > 0.95, "no pulse: {lo}..{hi}");
        assert!((halo_opacity(0.0) - halo_opacity(HALO_PERIOD_S)).abs() < 1e-4);
    }

    #[test]
    fn an_ordinary_dictation_is_never_truncated() {
        // The longest real dictation recorded during testing was 201 characters. If a
        // normal sentence truncates, the count under the box becomes noise the user learns
        // to ignore — and then it will not be read on the one occasion it matters.
        let ordinary = concat!(
            "Let's say something fancy. Let's talk about the videos that I watched on ",
            "YouTube about how loving solitude is important, but feeling lonely is a ",
            "completely different thing. Well, let's see how it goes.",
        );
        assert_eq!(ordinary.chars().count(), 201, "this is the real 201-character dictation");
        let (shown, hidden) = truncate_for_preview(ordinary);
        assert_eq!(hidden, 0);
        assert_eq!(shown, ordinary);
    }

    #[test]
    fn a_long_transcript_reports_exactly_what_it_hides() {
        // §5.4's guarantee is weakened whenever Accept is pressable on text the user cannot
        // see. The count is the mitigation, so it has to be right rather than approximate.
        let long: String = "a".repeat(PREVIEW_MAX_CHARS + 43);
        let (shown, hidden) = truncate_for_preview(&long);
        assert_eq!(hidden, 43);
        assert_eq!(shown.chars().count(), PREVIEW_MAX_CHARS + 1, "shown text plus the ellipsis");
        assert!(shown.ends_with('…'));
    }

    #[test]
    fn truncation_counts_characters_not_bytes() {
        // A byte-based cut can land inside a multi-byte character, and a byte-based count
        // would report a number in units the user does not have. Emoji are four bytes each.
        let text: String = "🙂".repeat(PREVIEW_MAX_CHARS + 10);
        let (shown, hidden) = truncate_for_preview(&text);
        assert_eq!(hidden, 10, "ten characters hidden, not forty bytes");
        assert_eq!(shown.chars().filter(|c| *c == '🙂').count(), PREVIEW_MAX_CHARS);
    }

    #[test]
    fn text_exactly_at_the_cap_is_shown_whole() {
        // The boundary, because an off-by-one here appends an ellipsis to complete text and
        // claims characters are hidden when none are.
        let text: String = "b".repeat(PREVIEW_MAX_CHARS);
        let (shown, hidden) = truncate_for_preview(&text);
        assert_eq!(hidden, 0);
        assert_eq!(shown, text);
        assert!(!shown.ends_with('…'));
    }
}

