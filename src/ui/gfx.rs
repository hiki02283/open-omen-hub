//! Thin drawing layer over Direct2D and DirectWrite.
//!
//! Drawing in software is deliberate: a hardware target would load the GPU
//! driver into the process (tens of megabytes) and may wake the discrete GPU.

use std::collections::HashMap;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, ReleaseDC, SetDIBitsToDevice,
};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}
impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        rect(
            self.x + dx,
            self.y + dy,
            (self.w - dx * 2.0).max(0.0),
            (self.h - dy * 2.0).max(0.0),
        )
    }
    /// Column `i` of `n`, with a gap between columns.
    pub fn col(&self, i: usize, n: usize, gap: f32) -> Rect {
        let w = (self.w - gap * (n - 1) as f32) / n as f32;
        rect(self.x + i as f32 * (w + gap), self.y, w, self.h)
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.right(),
            bottom: self.bottom(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}
pub const fn rgb(v: u32) -> Color {
    Color {
        r: ((v >> 16) & 255) as f32 / 255.0,
        g: ((v >> 8) & 255) as f32 / 255.0,
        b: (v & 255) as f32 / 255.0,
        a: 1.0,
    }
}
impl Color {
    pub fn alpha(self, a: f32) -> Self {
        Self {
            a: self.a * a,
            ..self
        }
    }
    pub fn mix(self, o: Self, t: f32) -> Self {
        let m = |a: f32, b: f32| a + (b - a) * t;
        Self {
            r: m(self.r, o.r),
            g: m(self.g, o.g),
            b: m(self.b, o.b),
            a: m(self.a, o.a),
        }
    }
    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }
}
impl From<[u8; 3]> for Color {
    fn from(c: [u8; 3]) -> Self {
        rgb((c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Text,
    /// Narrow DIN-style figures for readouts.
    Figures,
    Icons,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub face: Face,
    pub size: f32,
    pub weight: u16,
    pub align: Align,
    pub wrap: bool,
    pub color: Color,
}
impl Style {
    pub const fn new(size: f32, color: Color) -> Self {
        Self {
            face: Face::Text,
            size,
            weight: 400,
            align: Align::Left,
            wrap: false,
            color,
        }
    }
    pub const fn bold(self) -> Self {
        Self {
            weight: 600,
            ..self
        }
    }
    pub const fn center(self) -> Self {
        Self {
            align: Align::Center,
            ..self
        }
    }
    pub const fn right(self) -> Self {
        Self {
            align: Align::Right,
            ..self
        }
    }
    pub const fn wrap(self) -> Self {
        Self { wrap: true, ..self }
    }
    pub const fn figures(self) -> Self {
        Self {
            face: Face::Figures,
            ..self
        }
    }
    pub const fn icon(self) -> Self {
        Self {
            face: Face::Icons,
            align: Align::Center,
            ..self
        }
    }
}

type FormatKey = (Face, u32, u16, Align, bool);

pub struct Canvas {
    hwnd: HWND,
    factory: ID2D1Factory,
    imaging: IWICImagingFactory,
    bitmap: IWICBitmap,
    rt: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    dwrite: IDWriteFactory,
    formats: HashMap<FormatKey, IDWriteTextFormat>,
    faces: [PCWSTR; 3],
    pub size: (f32, f32),
    pixels: (u32, u32),
    dpi: f32,
}

impl Canvas {
    pub fn new(hwnd: HWND, width: u32, height: u32, dpi: f32) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let imaging: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let (bitmap, rt, brush) = target(&factory, &imaging, width, height, dpi)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let mut fonts = None;
            dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let pick = |wanted: PCWSTR, fallback: PCWSTR| {
                let (mut i, mut found) = (0, BOOL(0));
                if let Some(f) = &fonts {
                    let _ = f.FindFamilyName(wanted, &mut i, &mut found);
                }
                if found.as_bool() { wanted } else { fallback }
            };
            let faces = [
                pick(w!("Segoe UI Variable Text"), w!("Segoe UI")),
                pick(w!("Bahnschrift"), w!("Segoe UI")),
                pick(w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")),
            ];
            Ok(Self {
                hwnd,
                factory,
                imaging,
                bitmap,
                rt,
                brush,
                dwrite,
                formats: HashMap::new(),
                faces,
                size: (width as f32 * 96.0 / dpi, height as f32 * 96.0 / dpi),
                pixels: (width, height),
                dpi,
            })
        }
    }

    pub fn resize(&mut self, width: u32, height: u32, dpi: f32) -> Result<()> {
        if self.pixels != (width, height) || self.dpi != dpi {
            (self.bitmap, self.rt, self.brush) =
                target(&self.factory, &self.imaging, width, height, dpi)?;
            self.pixels = (width, height);
            self.dpi = dpi;
            self.size = (width as f32 * 96.0 / dpi, height as f32 * 96.0 / dpi);
        }
        Ok(())
    }

    pub fn begin(&self, background: Color) {
        unsafe {
            self.rt.BeginDraw();
            self.rt.SetTransform(&Matrix3x2::identity());
            self.rt.Clear(Some(&background.d2d()));
        }
    }
    /// Finishes the frame and copies it to the window.
    pub fn end(&self) -> Result<()> {
        unsafe {
            self.rt.EndDraw(None, None)?;
            let (w, h) = (self.pixels.0 as i32, self.pixels.1 as i32);
            let lock = self
                .bitmap
                .Lock(std::ptr::null(), WICBitmapLockRead.0 as u32)?;
            let (mut size, mut data) = (0, std::ptr::null_mut());
            lock.GetDataPointer(&mut size, &mut data)?;
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dc = GetDC(Some(self.hwnd));
            let bits = data.cast_const().cast();
            SetDIBitsToDevice(
                dc,
                0,
                0,
                w as u32,
                h as u32,
                0,
                0,
                0,
                h as u32,
                bits,
                &info,
                DIB_RGB_COLORS,
            );
            ReleaseDC(Some(self.hwnd), dc);
        }
        Ok(())
    }

    fn paint(&self, c: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&c.d2d()) };
        &self.brush
    }

    pub fn fill(&self, r: Rect, radius: f32, c: Color) {
        unsafe {
            if radius <= 0.0 {
                self.rt.FillRectangle(&r.d2d(), self.paint(c));
            } else {
                let rr = D2D1_ROUNDED_RECT {
                    rect: r.d2d(),
                    radiusX: radius,
                    radiusY: radius,
                };
                self.rt.FillRoundedRectangle(&rr, self.paint(c));
            }
        }
    }
    /// A one-unit border drawn inside the rectangle.
    pub fn border(&self, r: Rect, radius: f32, width: f32, c: Color) {
        let r = r.inset(width / 2.0, width / 2.0);
        unsafe {
            let rr = D2D1_ROUNDED_RECT {
                rect: r.d2d(),
                radiusX: radius,
                radiusY: radius,
            };
            self.rt
                .DrawRoundedRectangle(&rr, self.paint(c), width, None);
        }
    }
    pub fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, c: Color) {
        unsafe {
            let (a, b) = (Vector2::new(a.0, a.1), Vector2::new(b.0, b.1));
            self.rt.DrawLine(a, b, self.paint(c), width, None);
        }
    }
    pub fn circle(&self, x: f32, y: f32, r: f32, c: Color) {
        unsafe { self.rt.FillEllipse(&ellipse(x, y, r), self.paint(c)) }
    }
    pub fn ring(&self, x: f32, y: f32, r: f32, width: f32, c: Color) {
        unsafe {
            self.rt
                .DrawEllipse(&ellipse(x, y, r), self.paint(c), width, None)
        }
    }

    fn path(&self, points: &[(f32, f32)], closed: bool) -> Option<ID2D1PathGeometry> {
        // Direct2D reads the first element of a line list even if it is empty.
        let (first, rest) = points.split_first().filter(|(_, rest)| !rest.is_empty())?;
        unsafe {
            let g = self.factory.CreatePathGeometry().ok()?;
            let sink = g.Open().ok()?;
            let begin = if closed {
                D2D1_FIGURE_BEGIN_FILLED
            } else {
                D2D1_FIGURE_BEGIN_HOLLOW
            };
            let end = if closed {
                D2D1_FIGURE_END_CLOSED
            } else {
                D2D1_FIGURE_END_OPEN
            };
            sink.SetSegmentFlags(D2D1_PATH_SEGMENT_FORCE_ROUND_LINE_JOIN);
            sink.BeginFigure(Vector2::new(first.0, first.1), begin);
            let rest: Vec<_> = rest.iter().map(|p| Vector2::new(p.0, p.1)).collect();
            sink.AddLines(&rest);
            sink.EndFigure(end);
            sink.Close().ok()?;
            Some(g)
        }
    }
    pub fn polygon(&self, points: &[(f32, f32)], c: Color) {
        if let Some(g) = self.path(points, true) {
            unsafe { self.rt.FillGeometry(&g, self.paint(c), None) }
        }
    }
    pub fn polyline(&self, points: &[(f32, f32)], width: f32, c: Color) {
        if let Some(g) = self.path(points, false) {
            unsafe { self.rt.DrawGeometry(&g, self.paint(c), width, None) }
        }
    }
    /// Arc clockwise from `from`, in turns, with zero at the top.
    pub fn arc(&self, x: f32, y: f32, r: f32, from: f32, to: f32, width: f32, c: Color) {
        let n = (((to - from).abs() * 72.0).ceil() as usize).max(2);
        let points: Vec<_> = (0..=n)
            .map(|i| {
                let t = from + (to - from) * i as f32 / n as f32;
                let (s, k) = (t * std::f32::consts::TAU).sin_cos();
                (x + r * s, y - r * k)
            })
            .collect();
        self.polyline(&points, width, c);
    }

    /// Linear gradient between two colours, horizontal or vertical.
    pub fn gradient(&self, r: Rect, radius: f32, stops: &[Color], vertical: bool) {
        let n = (stops.len().max(2) - 1) as f32;
        let stops: Vec<_> = stops
            .iter()
            .enumerate()
            .map(|(i, c)| D2D1_GRADIENT_STOP {
                position: i as f32 / n,
                color: c.d2d(),
            })
            .collect();
        unsafe {
            let Ok(list) = self.rt.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            ) else {
                return;
            };
            let end = if vertical {
                (r.x, r.bottom())
            } else {
                (r.right(), r.y)
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2::new(r.x, r.y),
                endPoint: Vector2::new(end.0, end.1),
            };
            if let Ok(b) = self.rt.CreateLinearGradientBrush(&props, None, &list) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: r.d2d(),
                    radiusX: radius,
                    radiusY: radius,
                };
                self.rt.FillRoundedRectangle(&rr, &b);
            }
        }
    }

    pub fn clip(&self, r: Rect) {
        unsafe {
            self.rt
                .PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED)
        }
    }
    pub fn unclip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() }
    }

    fn format(&mut self, s: &Style) -> Option<IDWriteTextFormat> {
        let key = (s.face, (s.size * 10.0) as u32, s.weight, s.align, s.wrap);
        if let Some(f) = self.formats.get(&key) {
            return Some(f.clone());
        }
        unsafe {
            let f = self
                .dwrite
                .CreateTextFormat(
                    self.faces[s.face as usize],
                    None,
                    DWRITE_FONT_WEIGHT(s.weight as i32),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    s.size,
                    w!("tr"),
                )
                .ok()?;
            let _ = f.SetTextAlignment(match s.align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            if s.wrap {
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            } else {
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                if s.face != Face::Icons
                    && let Ok(dots) = self.dwrite.CreateEllipsisTrimmingSign(&f)
                {
                    let trim = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        ..Default::default()
                    };
                    let _ = f.SetTrimming(&trim, &dots);
                }
            }
            self.formats.insert(key, f.clone());
            Some(f)
        }
    }

    /// Single lines are centred vertically in `r`; wrapped text starts at its top.
    pub fn text(&mut self, r: Rect, text: &str, s: Style) {
        if text.is_empty() {
            return;
        }
        let Some(f) = self.format(&s) else { return };
        let text: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.rt.DrawText(
                &text,
                &f,
                &r.d2d(),
                self.paint(s.color),
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
    /// Width and height of the text, wrapped at `width` if the style wraps.
    pub fn measure(&mut self, text: &str, s: Style, width: f32) -> (f32, f32) {
        let Some(f) = self.format(&s) else {
            return (0.0, 0.0);
        };
        let text = HSTRING::from(text);
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            if let Ok(l) = self.dwrite.CreateTextLayout(&text, &f, width, 10_000.0) {
                let _ = l
                    .cast::<IDWriteTextLayout>()
                    .and_then(|l| l.GetMetrics(&mut m));
            }
        }
        (m.widthIncludingTrailingWhitespace.ceil(), m.height.ceil())
    }

    /// The Open Omen Hub brand mark: hollow diamond emblem with center hub dot.
    pub fn brand_mark(&self, x: f32, y: f32, r: f32, outer: Color, lit: Color) {
        let outer_pts = [(x, y - r), (x + r, y), (x, y + r), (x - r, y)];
        let ri = r * 0.56;
        let inner_pts = [(x, y - ri), (x + ri, y), (x, y + ri), (x - ri, y)];
        self.polygon(&outer_pts, lit);
        self.polygon(&inner_pts, rgb(0x101420));
        self.circle(x, y, (r * 0.22).max(1.8), outer);
    }

    /// Three-blade fan rotor icon.
    pub fn rotor(&self, x: f32, y: f32, r: f32, turn: f32, blade: Color, lit: Color) {
        // Outline of the top blade in units of its length.
        const BLADE: [(f32, f32); 10] = [
            (0.0, -1.0),
            (0.235, -0.406),
            (0.21, -0.178),
            (0.136, -0.123),
            (0.095, -0.158),
            (0.0, -0.186),
            (-0.095, -0.158),
            (-0.136, -0.123),
            (-0.21, -0.178),
            (-0.235, -0.406),
        ];
        for i in 0..3 {
            let (s, c) = ((turn + i as f32 / 3.0) * std::f32::consts::TAU).sin_cos();
            let p = BLADE.map(|(a, b)| (x + r * (a * c - b * s), y + r * (a * s + b * c)));
            self.polygon(&p, if i == 1 { lit } else { blade });
        }
    }
}

/// A bitmap in system memory and everything to draw into it.
///
/// Direct2D rasterises into WIC bitmaps by itself. A window target would bring
/// in Direct3D and its WARP device, even when asked for software rendering.
fn target(
    factory: &ID2D1Factory,
    imaging: &IWICImagingFactory,
    width: u32,
    height: u32,
    dpi: f32,
) -> Result<(IWICBitmap, ID2D1RenderTarget, ID2D1SolidColorBrush)> {
    unsafe {
        let bitmap = imaging.CreateBitmap(
            width.max(1),
            height.max(1),
            &GUID_WICPixelFormat32bppBGR,
            WICBitmapCacheOnLoad,
        )?;
        let rt = factory.CreateWicBitmapRenderTarget(
            &bitmap,
            &D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            },
        )?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let brush = rt.CreateSolidColorBrush(&rgb(0).d2d(), None)?;
        Ok((bitmap, rt, brush))
    }
}

fn ellipse(x: f32, y: f32, r: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE {
        point: Vector2::new(x, y),
        radiusX: r,
        radiusY: r,
    }
}
