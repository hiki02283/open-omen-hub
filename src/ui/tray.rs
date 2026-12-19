//! Tray icon and taskbar readout. Plain GDI, so that nothing heavier has to
//! stay loaded while Open Omen Hub sits in the background.

use std::sync::atomic::{AtomicI32, Ordering};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::app::{self, WM_TRAY};
use super::{pages, t};
use crate::config::{Config, MODE_PERFORMANCE};
use crate::engine::{Control, Snapshot};
use crate::os;

pub const SELECT: u32 = NIN_SELECT;
pub const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
pub const BALLOON_CLICK: u32 = NIN_BALLOONUSERCLICK;

const AMBER: u32 = 0xFF8A3D;
const BLUE: u32 = 0x3F9FC4;
const RED: u32 = 0xF0483A;

/// A 32-bit image drawn in memory, with premultiplied alpha.
struct Image {
    w: i32,
    h: i32,
    px: Vec<u32>,
}

impl Image {
    fn new(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            px: vec![0; (w * h) as usize],
        }
    }

    fn blend(&mut self, x: i32, y: i32, rgb: u32, a: u32) {
        if a == 0 || x < 0 || y < 0 || x >= self.w || y >= self.h {
            return;
        }
        let p = &mut self.px[(y * self.w + x) as usize];
        let mix = |shift: u32, src: u32| {
            let dst = (*p >> shift) & 255;
            ((src * a + dst * (255 - a)) / 255) << shift
        };
        *p = mix(24, 255) | mix(16, rgb >> 16 & 255) | mix(8, rgb >> 8 & 255) | mix(0, rgb & 255);
    }

    /// Anti-aliased rounded rectangle.
    fn round(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: u32, alpha: f32) {
        for py in y.floor() as i32..(y + h).ceil() as i32 {
            for px in x.floor() as i32..(x + w).ceil() as i32 {
                let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                let dx = (x + r - cx).max(cx - (x + w - r)).max(0.0);
                let dy = (y + r - cy).max(cy - (y + h - r)).max(0.0);
                let cover = (r - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
                self.blend(px, py, rgb, (cover * alpha * 255.0) as u32);
            }
        }
    }

    /// Text with per-pixel alpha, which GDI cannot do by itself: it is drawn
    /// white on black elsewhere, and the brightness serves as coverage.
    fn text(&mut self, r: RECT, text: &str, font: &Font, rgb: u32, flags: DRAW_TEXT_FORMAT) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let Some(mut s) = Surface::new(w, h) else {
            return;
        };
        let mut text: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let old = SelectObject(s.dc, font.0.into());
            SetTextColor(s.dc, COLORREF(0xFFFFFF));
            SetBkMode(s.dc, TRANSPARENT);
            let mut area = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            let f = flags | DT_SINGLELINE | DT_VCENTER | DT_NOCLIP | DT_NOPREFIX;
            DrawTextW(s.dc, &mut text, &mut area, f);
            let _ = GdiFlush();
            SelectObject(s.dc, old);
        }
        for (i, v) in s.pixels().iter().enumerate() {
            let (x, y) = (i as i32 % w, i as i32 / w);
            self.blend(r.left + x, r.top + y, rgb, v >> 8 & 255);
        }
    }

    fn into_icon(self) -> Option<HICON> {
        let mut s = Surface::new(self.w, self.h)?;
        for (d, p) in s.pixels().iter_mut().zip(&self.px) {
            // Icons want straight alpha.
            let a = p >> 24;
            let un = |c: u32| ((c & 255) * 255).checked_div(a).map_or(0, |v| v.min(255));
            *d = a << 24 | un(p >> 16) << 16 | un(p >> 8) << 8 | un(*p);
        }
        unsafe {
            let mask = CreateBitmap(self.w, self.h, 1, 1, None);
            let i = ICONINFO {
                fIcon: TRUE,
                hbmMask: mask,
                hbmColor: s.bmp,
                ..Default::default()
            };
            let icon = CreateIconIndirect(&i).ok();
            let _ = DeleteObject(mask.into());
            icon
        }
    }
}

/// Top-down 32-bit bitmap selected into a memory DC.
struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    len: usize,
}
impl Surface {
    fn new(w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let dc = CreateCompatibleDC(None);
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
            let mut bits = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, bmp.into());
            Some(Self {
                dc,
                bmp,
                old,
                bits: bits.cast(),
                len: (w * h) as usize,
            })
        }
    }
    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.len) }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Font(HFONT);
impl Font {
    fn new(face: PCWSTR, px: i32, weight: i32) -> Self {
        unsafe {
            Self(CreateFontW(
                -px,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                face,
            ))
        }
    }
}
impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

// --- Tray icon ---------------------------------------------------------------------

pub struct Tray {
    host: HWND,
    logo: HICON,
    icon: Option<HICON>,
    /// What the current icon shows, to redraw it only when that changes.
    shown: Option<(u8, bool, bool, bool)>,
    tip: String,
}

impl Tray {
    pub fn new(host: HWND, logo: HICON) -> Self {
        Self {
            host,
            logo,
            icon: None,
            shown: None,
            tip: "Open Omen Hub".into(),
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.host,
            uID: 1,
            ..Default::default()
        }
    }
    pub fn add(&self) {
        let mut d = self.data();
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = self.icon.unwrap_or(self.logo);
        copy(&mut d.szTip, &self.tip);
        unsafe {
            // Right after logon the taskbar may not be ready yet; it announces
            // itself later, and then this runs again.
            let _ = Shell_NotifyIconW(NIM_ADD, &d);
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }
    pub fn remove(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            if let Some(i) = self.icon.take() {
                let _ = DestroyIcon(i);
            }
        }
    }
    pub fn balloon(&self, text: &str) {
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_USER | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
        copy(&mut d.szInfo, text);
        copy(&mut d.szInfoTitle, "Open Omen Hub");
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    pub fn update(&mut self, cfg: &Config, s: &Snapshot) {
        let performance = match &s.control {
            Control::Auto(m) => *m == MODE_PERFORMANCE,
            Control::Program(n) => cfg
                .program(n)
                .is_some_and(|p| p.fan_mode == MODE_PERFORMANCE),
            Control::Max => true,
            _ => false,
        };
        let temp = s.hottest.filter(|_| cfg.tray_temperature);
        let want = temp.map(|t| {
            (
                t,
                cfg.tray_background,
                performance,
                os::taskbar_uses_light(),
            )
        });
        let mut tip = format!(
            "Open Omen Hub · {}\n{} {}  GPU {}\n{} / {} rpm",
            pages::control_label(&s.control),
            t("İşlemci", "CPU"),
            s.cpu.map_or("--".into(), |t| format!("{t}°")),
            s.gpu.map_or("--".into(), |t| format!("{t}°")),
            pages::rpm(s.rpm[0]),
            pages::rpm(s.rpm[1]),
        );
        if let Some(h) = pages::hottest_text(s) {
            tip += "\n";
            tip += &h;
        }
        if want == self.shown && tip == self.tip {
            return;
        }
        let mut d = self.data();
        d.uFlags = NIF_TIP | NIF_SHOWTIP;
        copy(&mut d.szTip, &tip);
        self.tip = tip;
        let mut old = None;
        if want != self.shown {
            let icon = want.and_then(|(t, bg, perf, light)| draw_icon(t, bg, perf, light));
            old = std::mem::replace(&mut self.icon, icon);
            d.uFlags |= NIF_ICON;
            d.hIcon = self.icon.unwrap_or(self.logo);
            self.shown = want;
        }
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
            if let Some(i) = old {
                let _ = DestroyIcon(i);
            }
        }
    }
}

fn copy<const N: usize>(dst: &mut [u16; N], s: &str) {
    let mut v: Vec<u16> = s.encode_utf16().take(N - 1).collect();
    v.resize(N, 0);
    dst.copy_from_slice(&v);
}

fn draw_icon(temp: u8, background: bool, performance: bool, light: bool) -> Option<HICON> {
    let dpi = unsafe { GetDpiForSystem() };
    let n = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) };
    let mut img = Image::new(n, n);
    let color = match (background, temp) {
        (true, _) => 0xFFFFFF,
        (_, 90..) => RED,
        (_, 80..) if !light => AMBER,
        (_, 80..) => 0xC2500C,
        _ if light => 0x1A1C20,
        _ => 0xFFFFFF,
    };
    if background {
        let bg = match temp {
            90.. => RED,
            _ if performance => 0xC8560F,
            _ => 0x2C7897,
        };
        img.round(0.0, 0.0, n as f32, n as f32, n as f32 * 0.22, bg, 1.0);
    }
    // Two digits fill the width; three have to squeeze in.
    let scale = match (temp > 99, background) {
        (true, _) => 0.66,
        (_, true) => 0.80,
        _ => 0.96,
    };
    let font = Font::new(
        w!("Bahnschrift SemiCondensed"),
        (n as f32 * scale).round() as i32,
        600,
    );
    let area = RECT {
        left: 0,
        top: 0,
        right: n,
        bottom: n,
    };
    img.text(area, &temp.to_string(), &font, color, DT_CENTER);
    img.into_icon()
}

// --- Taskbar readout -----------------------------------------------------------------

const CLASS: PCWSTR = w!("OpenOmenHubTaskbar");

/// Small borderless window over the taskbar, left of the notification area.
/// It is owned by the taskbar, which keeps it above it.
pub struct Widget {
    hwnd: HWND,
    shown: Option<(Content, RECT)>,
    /// Text shown for a moment in place of the readings.
    flash: Option<(String, std::time::Instant)>,
}
type Content = ([Option<u8>; 2], [u16; 2], bool, bool);

impl Widget {
    pub fn register(instance: HINSTANCE) {
        let c = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(widget_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            ..Default::default()
        };
        unsafe { RegisterClassExW(&c) };
    }

    pub fn new() -> Option<Self> {
        unsafe {
            let bar = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                CLASS,
                w!("Open Omen Hub"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(bar),
                None,
                Some(GetModuleHandleW(None).ok()?.into()),
                None,
            )
            .ok()?;
            Some(Self {
                hwnd,
                shown: None,
                flash: None,
            })
        }
    }

    /// Returns false if the readout is hidden.
    pub fn flash(&mut self, text: &str) -> bool {
        let Some((content, r)) = self.shown else {
            return false;
        };
        self.flash = Some((text.to_owned(), std::time::Instant::now()));
        let k = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32 / 96.0;
        self.draw(&content, r, k);
        true
    }

    pub fn update(&mut self, s: &Snapshot) {
        if let Some((_, at)) = &self.flash {
            if at.elapsed() < std::time::Duration::from_millis(1500) {
                return;
            }
            self.flash = None;
            self.shown = self.shown.map(|(_, r)| (Default::default(), r));
        }
        unsafe {
            if !IsWindow(Some(self.hwnd)).as_bool() {
                return; // Explorer restarted; a new one is on its way.
            }
            let place = place();
            let Some((r, k)) = place.filter(|_| !fullscreen()) else {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                self.shown = None;
                return;
            };
            let hover = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != 0;
            let rpm = s.rpm.map(|v| (v + 50) / 100 * 100);
            let content = ([s.cpu, s.gpu], rpm, hover, os::taskbar_uses_light());
            if self.shown == Some((content, r)) {
                return;
            }
            self.draw(&content, r, k);
            if self.shown.is_none() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.shown = Some((content, r));
        }
    }

    fn draw(&self, (temps, rpm, hover, light): &Content, r: RECT, k: f32) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let mut img = Image::new(w, h);
        // Fully transparent pixels would let clicks through.
        img.px.fill(0x0100_0000);
        let ink = if *light { 0x1A1C20 } else { 0xFFFFFF };
        if *hover {
            let (y, hh) = (4.0 * k, h as f32 - 8.0 * k);
            img.round(0.0, y, w as f32, hh, 5.0 * k, ink, 0.09);
        }
        let px = |v: f32| (v * k).round() as i32;
        let bold = Font::new(w!("Segoe UI Semibold"), px(12.0), 600);
        let plain = Font::new(w!("Segoe UI"), px(12.0), 400);
        if let Some((text, _)) = &self.flash {
            img.round(
                6.0 * k,
                10.0 * k,
                w as f32 - 12.0 * k,
                h as f32 - 20.0 * k,
                6.0 * k,
                AMBER,
                1.0,
            );
            let area = RECT {
                left: px(10.0),
                top: 0,
                right: w - px(10.0),
                bottom: h,
            };
            img.text(area, text, &bold, 0x1C1006, DT_CENTER | DT_END_ELLIPSIS);
            return self.present(&img, r);
        }
        let line = 16.0;
        let top = (h as f32 / k - 2.0 * line) / 2.0;
        for i in 0..2 {
            let y = top + line * i as f32;
            let color = if i == 0 { AMBER } else { BLUE };
            img.round(
                8.0 * k,
                (y + 3.0) * k,
                3.0 * k,
                10.0 * k,
                1.5 * k,
                color,
                1.0,
            );
            let row = |x: f32, w: f32| RECT {
                left: px(x),
                top: px(y),
                right: px(x + w),
                bottom: px(y + line),
            };
            let (text, c) = match temps[i] {
                Some(t) if t >= 90 => (format!("{t}°"), RED),
                Some(t) => (format!("{t}°"), ink),
                None => ("--".into(), ink),
            };
            img.text(row(16.0, 32.0), &text, &bold, c, DT_LEFT);
            img.text(row(46.0, 42.0), &rpm[i].to_string(), &plain, ink, DT_RIGHT);
        }
        self.present(&img, r);
    }

    fn present(&self, img: &Image, r: RECT) {
        let (w, h) = (img.w, img.h);
        let Some(mut s) = Surface::new(w, h) else {
            return;
        };
        s.pixels().copy_from_slice(&img.px);
        unsafe {
            let (pos, size) = (
                POINT {
                    x: r.left,
                    y: r.top,
                },
                SIZE { cx: w, cy: h },
            );
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&pos),
                Some(&size),
                Some(s.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}
impl Drop for Widget {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

const WIDTH: f32 = 96.0;
const NO_ROOM: i32 = i32::MIN;
/// No usable information about the buttons: go by the notification area.
const CLASSIC: i32 = i32::MIN + 1;
/// Left edge of the readout, as found by `watch_taskbar`.
static SPOT: AtomicI32 = AtomicI32::new(NO_ROOM);

/// Keeps `SPOT` up to date from a thread of its own.
///
/// The window rectangles of the Windows 11 taskbar do not match what it shows,
/// the less so with a customised one, so the visible buttons are looked up
/// through UI Automation.
pub fn watch_taskbar(moved: impl Fn() + Send + 'static) {
    let look = move || {
        let _com = crate::bios::ComGuard::new();
        let Ok(uia) = (unsafe {
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        }) else {
            SPOT.store(CLASSIC, Ordering::Relaxed);
            return moved();
        };
        let mut side = None;
        loop {
            let x = find_spot(&uia, &mut side).unwrap_or(CLASSIC);
            if SPOT.swap(x, Ordering::Relaxed) != x {
                moved();
            }
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
    };
    let _ = std::thread::Builder::new()
        .name("taskbar".into())
        .stack_size(256 * 1024)
        .spawn(look);
}

fn find_spot(uia: &IUIAutomation, side: &mut Option<Side>) -> Option<i32> {
    unsafe {
        let bar = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        let mut b = RECT::default();
        GetWindowRect(bar, &mut b).ok()?;
        let k = GetDpiForWindow(bar).max(96) as f32 / 96.0;
        let cache = uia.CreateCacheRequest().ok()?;
        cache.AddProperty(UIA_BoundingRectanglePropertyId).ok()?;
        cache.AddProperty(UIA_AutomationIdPropertyId).ok()?;
        let kind = VARIANT::from(UIA_ButtonControlTypeId.0);
        let buttons = uia
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &kind)
            .ok()?;
        let root = uia.ElementFromHandle(bar).ok()?;
        let all = root
            .FindAllBuildCache(TreeScope_Descendants, &buttons, &cache)
            .ok()?;
        let (mut tray, mut rest) = (Vec::new(), Vec::new());
        for i in 0..all.Length().ok()? {
            let e = all.GetElement(i).ok()?;
            let r = e.CachedBoundingRectangle().ok()?;
            if r.right <= r.left {
                continue;
            }
            match e
                .CachedAutomationId()
                .unwrap_or_default()
                .to_string()
                .as_str()
            {
                "SystemTrayIcon" | "NotifyItemIcon" => tray.push((r.left, r.right)),
                _ => rest.push((r.left, r.right)),
            }
        }
        let bar = (b.left, b.right);
        choose_spot(
            &tray,
            &rest,
            bar,
            (WIDTH * k) as i32,
            (8.0 * k) as i32,
            side,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    BeforeTray,
    AfterTray,
    BeforeStart,
}

/// Prefers the place left of the tray, then right of it, then left of Start.
/// Once a side is chosen, it is kept for as long as there is room, so that the
/// readout does not jump about as programs come and go.
fn choose_spot(
    tray: &[(i32, i32)],
    rest: &[(i32, i32)],
    bar: (i32, i32),
    width: i32,
    gap: i32,
    side: &mut Option<Side>,
) -> Option<i32> {
    let left = tray.iter().map(|t| t.0).min()?;
    let right = tray.iter().map(|t| t.1).max()?;
    let before = rest
        .iter()
        .map(|r| r.1)
        .filter(|r| *r <= left)
        .max()
        .unwrap_or(bar.0);
    let start = rest.iter().map(|r| r.0).min().unwrap_or(left);
    let need = width + 2 * gap;
    let spot = |s: Side| match s {
        Side::BeforeTray => (left - before >= need).then_some(left - width - gap / 2),
        Side::AfterTray => (bar.1 - right >= need).then_some(right + gap),
        Side::BeforeStart => (start - bar.0 >= need).then_some(start - width - gap),
    };
    let order = [Side::BeforeTray, Side::AfterTray, Side::BeforeStart];
    let found = side
        .iter()
        .copied()
        .chain(order)
        .find_map(|s| Some((s, spot(s)?)));
    *side = found.map(|f| f.0);
    Some(found.map_or(NO_ROOM, |f| f.1))
}

/// Screen rectangle for the readout and its scale. `None` while the taskbar is
/// hidden or stands upright.
fn place() -> Option<(RECT, f32)> {
    unsafe {
        let bar = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        let notify = FindWindowExW(Some(bar), None, w!("TrayNotifyWnd"), None).ok()?;
        let (mut b, mut n) = (RECT::default(), RECT::default());
        GetWindowRect(bar, &mut b).ok()?;
        GetWindowRect(notify, &mut n).ok()?;
        let k = GetDpiForWindow(bar).max(96) as f32 / 96.0;
        let m = MonitorFromWindow(bar, MONITOR_DEFAULTTOPRIMARY);
        let mut i = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(m, &mut i);
        let hidden = b.top > i.rcMonitor.bottom - 8 || b.bottom < i.rcMonitor.top + 8;
        let (w, h) = (b.right - b.left, b.bottom - b.top);
        if hidden || h > w || !IsWindowVisible(bar).as_bool() {
            return None;
        }
        let width = (WIDTH * k) as i32;
        let left = match SPOT.load(Ordering::Relaxed) {
            NO_ROOM => return None,
            CLASSIC => n.left - width - (2.0 * k) as i32,
            x => x,
        };
        Some((
            RECT {
                left,
                top: b.top,
                right: left + width,
                bottom: b.bottom,
            },
            k,
        ))
    }
}

fn fullscreen() -> bool {
    unsafe {
        SHQueryUserNotificationState().is_ok_and(|s| {
            matches!(
                s,
                QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE
            )
        })
    }
}

unsafe extern "system" fn widget_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let hover = |on: isize| {
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != on {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, on);
                app::redraw_widget();
            }
        };
        match msg {
            WM_MOUSEMOVE => {
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut t);
                hover(1);
            }
            0x02A3 /* WM_MOUSELEAVE */ => hover(0),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONUP => app::toggle_panel(),
            WM_MBUTTONUP => app::quick_switch(|s| s.toggle_max()),
            WM_MOUSEWHEEL => {
                let up = (wp.0 >> 16) as i16 > 0;
                app::quick_switch(|s| s.step_cooling(if up { 1 } else { -1 }));
            }
            WM_RBUTTONUP => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                app::tray_menu(p);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spot() {
        let rest = [(382, 427), (429, 649), (1003, 1047)];
        let full = [(0, 1090)];
        let at =
            |tray: &[_], rest: &[_], side: &mut _| choose_spot(tray, rest, (0, 1920), 96, 8, side);
        // Stock taskbar: plenty of room left of the tray.
        assert_eq!(at(&[(1600, 1900)], &rest, &mut None), Some(1500));
        // Centred, customised taskbar: no gap before the tray, but one behind.
        assert_eq!(at(&[(1087, 1558)], &rest, &mut None), Some(1566));
        // Tray at the edge and many buttons: only the left corner is free.
        assert_eq!(at(&[(1100, 1920)], &rest, &mut None), Some(278));
        assert_eq!(at(&[(1100, 1920)], &full, &mut None), Some(NO_ROOM));
        assert_eq!(at(&[], &full, &mut None), None);
    }
    #[test]
    fn stays_on_its_side() {
        let mut side = None;
        let at = |tray, rest, side: &mut _| choose_spot(&[tray], &[rest], (0, 1920), 96, 8, side);
        assert_eq!(at((1087, 1558), (400, 1047), &mut side), Some(1566));
        // Programs closed; there is room on the left now, but it stays.
        assert_eq!(at((1087, 1558), (400, 700), &mut side), Some(1566));
        // The right fills up: now it has to move.
        assert_eq!(at((1087, 1900), (400, 700), &mut side), Some(987));
    }
}
