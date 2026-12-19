//! Contents of the main window and of the tray panel.

use super::app::{Act, MenuKind, State};
use super::core::*;
use super::gfx::*;
use super::{t, turkish};
use crate::config::*;
use crate::curve;
use crate::ec::Driver;
use crate::engine::{Cmd, Control, Link, Snapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overview,
    Keyboard,
    Settings,
}

const NAV: f32 = 190.0;

pub fn mode_label(m: u8) -> String {
    match m {
        MODE_DEFAULT => t("Dengeli", "Balanced").into(),
        MODE_PERFORMANCE => t("Performans", "Performance").into(),
        MODE_COOL => t("Serin", "Cool").into(),
        0x00 => t("Eski · Dengeli", "Legacy · Balanced").into(),
        0x01 => t("Eski · Performans", "Legacy · Performance").into(),
        0x02 => t("Eski · Serin", "Legacy · Cool").into(),
        0x03 => t("Eski · Sessiz", "Legacy · Quiet").into(),
        0x04 => t("Eski · Uç performans", "Legacy · Extreme").into(),
        m => format!("{} {}", t("Seviye", "Level"), mode_name(m)),
    }
}
pub fn gpu_labels() -> [&'static str; 3] {
    [
        t("Temel", "Base"),
        t("Yüksek", "High"),
        t("En yüksek", "Maximum"),
    ]
}
pub const GPU_LEVELS: [GpuLevel; 3] = [GpuLevel::Minimum, GpuLevel::Medium, GpuLevel::Maximum];

pub fn control_label(c: &Control) -> String {
    match c {
        Control::Auto(m) => format!("{} · {}", t("Otomatik", "Automatic"), mode_label(*m)),
        Control::Program(n) => n.clone(),
        Control::Manual(l) => {
            format!(
                "{} {}/{}",
                t("Sabit", "Constant"),
                l[0] as u32 * 100,
                l[1] as u32 * 100
            )
        }
        Control::Max => "MAX".into(),
        Control::Off => t("Kapalı", "Off").into(),
    }
}
fn degrees(v: Option<u8>) -> String {
    v.map_or("--".into(), |v| format!("{v}°"))
}
fn percent(v: u8) -> String {
    if turkish() {
        format!("%{v}")
    } else {
        format!("{v}%")
    }
}
/// 2847 → "2 850": steadier to look at than the raw reading.
pub fn rpm(v: u16) -> String {
    let v = (v as u32 + 5) / 10 * 10;
    if v >= 1000 {
        format!("{} {:03}", v / 1000, v % 1000)
    } else {
        v.to_string()
    }
}

/// "Hottest: Chipset 63°", the temperature that fan programs act on.
pub fn hottest_text(s: &Snapshot) -> Option<String> {
    let name = sensor_label(s.hottest_source.as_deref()?);
    Some(format!(
        "{}: {name} {}°",
        t("En sıcak", "Hottest"),
        s.hottest?
    ))
}

// --- Frame --------------------------------------------------------------------

pub fn main_window(ui: &mut Ui, s: &mut State) {
    // An open list gets all the input; the page below only draws itself.
    let held = s.select.is_some().then(|| {
        std::mem::replace(
            &mut ui.input,
            Input {
                x: -1.0,
                y: -1.0,
                ..Default::default()
            },
        )
    });
    let (w, h) = ui.c.size;
    let p = ui.p;
    ui.c.fill(rect(0.0, 0.0, NAV, h), 0.0, p.surface);
    ui.c.brand_mark(30.0, 36.0, 12.0, p.text, p.accent);
    ui.c.text(
        rect(50.0, 20.0, 134.0, 32.0),
        "Open Omen Hub",
        Style::new(14.5, p.text).bold(),
    );

    let keyboard = s.snap.info.as_ref().is_some_and(|i| i.backlight);
    let mut pages = vec![(Page::Overview, "\u{E9D9}", t("Genel bakış", "Overview"))];
    if keyboard {
        pages.push((Page::Keyboard, "\u{E765}", t("Klavye", "Keyboard")));
    }
    for (i, (page, icon, label)) in pages.iter().enumerate() {
        let r = rect(12.0, 76.0 + i as f32 * 42.0, NAV - 24.0, 38.0);
        nav(ui, s, r, *page, icon, label);
    }
    let r = rect(12.0, h - 52.0, NAV - 24.0, 38.0);
    nav(
        ui,
        s,
        r,
        Page::Settings,
        "\u{E713}",
        t("Ayarlar", "Settings"),
    );
    if s.page == Page::Keyboard && !keyboard && s.snap.link == Link::Ready {
        s.page = Page::Overview;
    }

    let body = rect(NAV + 28.0, 22.0, w - NAV - 56.0, h - 44.0);
    match s.snap.link {
        Link::Starting => {
            let m = t("Donanıma bağlanılıyor…", "Connecting to the hardware…");
            ui.c.text(body, m, Style::new(14.0, p.muted).center());
        }
        Link::Unsupported if s.page != Page::Settings => unsupported(ui, body, s),
        _ => match s.page {
            Page::Overview => overview(ui, body, s),
            Page::Keyboard => keyboard_page(ui, body, s),
            Page::Settings => settings(ui, body, s),
        },
    }
    banner(ui, s, w, h);
    if let Some(held) = held {
        ui.input = held;
        super::select::show(ui, s);
    }
}

fn nav(ui: &mut Ui, s: &mut State, r: Rect, page: Page, icon: &str, label: &str) {
    let wid = id("nav", page as usize);
    let (hover, clicked) = ui.hit(wid, r);
    let p = ui.p;
    let on = s.page == page;
    let h = ui.ease(wid, hover as u8 as f32, 18.0);
    let k = ui.ease(wid ^ 7, on as u8 as f32, 18.0);
    ui.c.fill(r, 7.0, p.raised.alpha((0.5 * h).max(k)));
    let icon_color = p.muted.mix(p.accent, k);
    ui.c.text(
        rect(r.x + 8.0, r.y, 28.0, r.h),
        icon,
        Style::new(16.0, icon_color).icon(),
    );
    let style = Style::new(13.5, p.muted.mix(p.text, k.max(h)));
    let label_box = rect(r.x + 44.0, r.y, r.w - 48.0, r.h);
    ui.c.text(label_box, label, if on { style.bold() } else { style });
    ui.focus_ring(wid, r, 7.0);
    if clicked {
        s.page = page;
        s.scroll = 0.0;
        s.edit_name = None;
        ui.animating = true;
    }
}

fn unsupported(ui: &mut Ui, b: Rect, s: &State) {
    let p = ui.p;
    let y = b.cy() - 60.0;
    ui.c.rotor(b.cx(), y - 50.0, 34.0, 0.08, p.raised, p.muted);
    let title = t(
        "Bu bilgisayarda HP oyun BIOS'u bulunamadı",
        "No HP gaming BIOS found on this PC",
    );
    ui.c.text(
        rect(b.x, y, b.w, 30.0),
        title,
        Style::new(18.0, p.text).bold().center(),
    );
    let note = t(
        "Open Omen Hub, OMEN ve Victus dizüstülerdeki BIOS arayüzüyle çalışır.",
        "Open Omen Hub needs the BIOS interface of OMEN and Victus laptops.",
    );
    ui.c.text(
        rect(b.x, y + 32.0, b.w, 22.0),
        note,
        Style::new(14.0, p.muted).center(),
    );
    if let Some(e) = &s.snap.error {
        ui.c.text(
            rect(b.x, y + 60.0, b.w, 20.0),
            e,
            Style::new(12.0, p.muted).center(),
        );
    }
}

/// Last error or notice, at the bottom of the window until dismissed.
fn banner(ui: &mut Ui, s: &mut State, w: f32, h: f32) {
    let Some((msg, bad)) = s.notice.clone() else {
        return;
    };
    let p = ui.p;
    let r = rect(NAV + 28.0, h - 58.0, w - NAV - 56.0, 42.0);
    ui.c.fill(r, 8.0, p.raised);
    ui.c.border(r, 8.0, 1.0, if bad { p.danger } else { p.accent });
    let glyph = if bad { "\u{E7BA}" } else { "\u{E73E}" };
    let color = if bad { p.danger } else { p.accent };
    ui.c.text(
        rect(r.x + 10.0, r.y, 24.0, r.h),
        glyph,
        Style::new(15.0, color).icon(),
    );
    ui.c.text(
        rect(r.x + 44.0, r.y, r.w - 90.0, r.h),
        &msg,
        Style::new(13.0, p.text),
    );
    let close = rect(r.right() - 37.0, r.y + 5.0, 32.0, 32.0);
    if ui.icon_button(id("banner", 0), close, "\u{E711}") {
        s.notice = None;
    }
}

fn heading(ui: &mut Ui, b: Rect, title: &str, note: &str) -> f32 {
    let p = ui.p;
    ui.c.text(
        rect(b.x, b.y, b.w * 0.5, 34.0),
        title,
        Style::new(22.0, p.text).bold(),
    );
    ui.c.text(
        rect(b.x + b.w * 0.4, b.y, b.w * 0.6, 34.0),
        note,
        Style::new(13.0, p.muted).right(),
    );
    b.y + 50.0
}
fn label(ui: &mut Ui, x: f32, y: f32, w: f32, text: &str) {
    ui.c.text(rect(x, y, w, 20.0), text, Style::new(13.0, ui.p.muted));
}

// --- Overview --------------------------------------------------------------------

fn overview(ui: &mut Ui, b: Rect, s: &mut State) {
    let p = ui.p;
    let snap = s.snap.clone();
    let mut b = b;
    let no_driver = snap.info.as_ref().is_some_and(|i| i.driver == Driver::None);
    if no_driver {
        driver_offer(ui, s, rect(b.x, b.y, b.w, 52.0));
        b.y += 64.0;
        b.h -= 64.0;
    }
    let y = heading(ui, b, t("Genel bakış", "Overview"), &power_text(&snap));

    // Compact Processor & GPU temperature cards with running / max watts.
    let cpu_max_w = crate::os::cpu_max_watts();
    let gpu_max_w = snap.gpu_power_limits.map(|[def_w, enf_w, max_w]| match snap.gpu_power {
        Some(GpuLevel::Minimum) => def_w,
        Some(GpuLevel::Medium) => enf_w.max((def_w + max_w) / 2.0),
        Some(GpuLevel::Maximum) => max_w,
        None => enf_w,
    });
    let temp_row = rect(b.x, y, b.w, 52.0);
    for (i, (name, v, w, max_w, color)) in [
        (
            t("İşlemci", "Processor"),
            snap.cpu,
            snap.cpu_watts,
            cpu_max_w,
            p.accent,
        ),
        ("GPU", snap.gpu, snap.gpu_watts, gpu_max_w, p.cool),
    ]
    .into_iter()
    .enumerate()
    {
        let c = temp_row.col(i, 2, 14.0);
        ui.c.fill(c, 10.0, p.surface);
        ui.c.circle(c.x + 20.0, c.cy(), 4.5, color);
        ui.c.text(
            rect(c.x + 32.0, c.cy() - 10.0, c.w - 220.0, 20.0),
            name,
            Style::new(13.0, p.muted),
        );
        let watts = match (w, max_w) {
            (Some(w), Some(m)) => format!("{w:.0}/{m:.0}W"),
            (Some(w), None) => format!("{w:.0} W"),
            (None, Some(m)) => format!("--/{m:.0}W"),
            (None, None) => "-- W".into(),
        };
        ui.c.text(
            rect(c.right() - 188.0, c.cy() - 11.0, 96.0, 22.0),
            &watts,
            Style::new(14.0, if w.is_some() { p.text } else { p.muted })
                .figures()
                .right(),
        );
        let heat = v.map_or(p.muted, |v| p.heat(v));
        ui.c.text(
            rect(c.right() - 92.0, c.y + 4.0, 76.0, 44.0),
            &degrees(v),
            Style::new(32.0, heat).figures().right(),
        );
    }

    // Extra sensor temperatures (Chipset, RAM, NVMe/SSD/HDD, and any other active EC sensor).
    let extra_temps: Vec<(String, u8)> = s
        .cfg
        .sensors
        .iter()
        .zip(&snap.temps)
        .filter(|(q, v)| v.is_some() && !matches!(q.source.as_str(), "CPUT" | "GPTM"))
        .filter_map(|(q, v)| {
            let label = match q.source.as_str() {
                "TMP1" => "RAM".into(),
                "TNT3" | "TNT4" => crate::os::storage_label().into(),
                src => sensor_label(src),
            };
            Some((label, (*v)?))
        })
        .collect();
    let mut y = temp_row.bottom() + 6.0;
    if !extra_temps.is_empty() {
        let n = extra_temps.len();
        let erow = rect(b.x, y, b.w, 34.0);
        for (i, (name, v)) in extra_temps.into_iter().enumerate() {
            let c = erow.col(i, n, 10.0);
            ui.c.fill(c, 8.0, p.surface);
            ui.c.text(
                rect(c.x + 12.0, c.y, c.w - 58.0, c.h),
                &name,
                Style::new(12.5, p.muted),
            );
            ui.c.text(
                rect(c.right() - 52.0, c.y, 40.0, c.h),
                &degrees(Some(v)),
                Style::new(14.5, p.heat(v)).figures().right(),
            );
        }
        y = erow.bottom() + 6.0;
    }

    // Fans (left & right) and CPU / GPU / RAM load (center).
    let row = rect(b.x, y, b.w, 86.0);
    fan_gauge(
        ui,
        row.col(0, 3, 14.0),
        t("İşlemci fanı", "CPU fan"),
        snap.rpm[0],
        s.cfg.fan_max,
        0,
        &snap.control,
    );
    let c = row.col(1, 3, 14.0);
    let load = [
        (t("İşlemci yükü", "CPU load"), snap.cpu_load, p.accent),
        ("GPU load", snap.gpu_load, p.cool),
        (t("Bellek", "Memory"), Some(snap.mem_load), p.text.alpha(0.75)),
    ];
    for (i, (name, v, col)) in load.into_iter().enumerate() {
        let top = c.y + 4.0 + i as f32 * 28.0;
        ui.c.text(
            rect(c.x, top, c.w - 48.0, 16.0),
            name,
            Style::new(12.0, p.muted),
        );
        let value = v.map_or("--".into(), percent);
        ui.c.text(
            rect(c.right() - 52.0, top, 52.0, 16.0),
            &value,
            Style::new(12.0, p.text).right().bold(),
        );
        let bar = rect(c.x, top + 18.0, c.w, 4.5);
        ui.c.fill(bar, 2.25, p.raised);
        let k = ui.ease(id("load", i), v.unwrap_or(0) as f32 / 100.0, 8.0);
        ui.c.fill(rect(bar.x, bar.y, bar.w * k, bar.h), 2.25, col);
    }
    fan_gauge(
        ui,
        row.col(2, 3, 14.0),
        t("GPU fanı", "GPU fan"),
        snap.rpm[1],
        s.cfg.fan_max,
        1,
        &snap.control,
    );

    // Full fan controls (Automatic / Program / Constant / MAX / Off).
    let mut y = row.bottom() + 8.0;
    let driver = snap.info.as_ref().is_some_and(|i| i.driver != Driver::None);
    let mut items = vec![
        t("Otomatik", "Automatic"),
        t("Program", "Program"),
        t("Sabit", "Constant"),
        "MAX",
    ];
    if driver {
        items.push(t("Kapalı", "Off"));
    }
    let sel = match snap.control {
        Control::Auto(_) => 0,
        Control::Program(_) => 1,
        Control::Manual(_) => 2,
        Control::Max => 3,
        Control::Off => 4,
    };
    if let Some(i) = ui.segmented("fan-control", rect(b.x, y, b.w, 34.0), &items, Some(sel)) {
        match i {
            0 => s.control(Control::Auto(MODE_PERFORMANCE)),
            1 => match s.cfg.programs.get(s.program).or(s.cfg.programs.first()) {
                Some(p) => {
                    let name = p.name.clone();
                    s.control(Control::Program(name));
                }
                None => new_program(s),
            },
            2 => {
                let l = snap
                    .level
                    .map(|l| l.clamp(s.cfg.fan_min + 5, s.cfg.fan_max));
                s.manual = l;
                s.control(Control::Manual(l));
            }
            3 => s.control(Control::Max),
            _ => s.control(Control::Off),
        }
    }
    if s.omenmon_running {
        let r = rect(b.x, y + 42.0, b.w, 44.0);
        ui.c.fill(r, 8.0, p.surface);
        ui.c.border(r, 8.0, 1.5, p.danger);
        let icon = rect(r.x + 12.0, r.y, 26.0, r.h);
        ui.c.text(icon, "\u{E7BA}", Style::new(16.0, p.danger).icon());
        let m = t(
            "OmenMon açık ve buradaki fan ayarlarını birkaç saniyede bir eziyor",
            "OmenMon is running and keeps overruling the fan settings made here",
        );
        ui.c.text(
            rect(r.x + 50.0, r.y, r.w - 220.0, r.h),
            m,
            Style::new(13.5, p.text),
        );
        let bt = rect(r.right() - 160.0, r.y + 5.0, 148.0, 34.0);
        if ui.button(
            id("fans-retire", 0),
            bt,
            t("OmenMon'u kapat", "Close OmenMon"),
            true,
        ) {
            s.acts.push(Act::RetireOmenMon);
        }
        y += 52.0;
    }

    // Reserve space at the bottom for Graphics & display controls.
    let info = snap.info.clone();
    let has_gpu_power = info.as_ref().is_some_and(|i| i.gpu_power);
    let has_rates = s.rates.len() > 1;
    let has_gpu_switch = info.as_ref().is_some_and(|i| i.gpu_switch);
    let mut gfx_h = 34.0; // Display off / Reload colour profile row
    if has_gpu_power || has_rates {
        gfx_h += 62.0;
    }
    if has_gpu_switch {
        gfx_h += 44.0;
    }
    if s.advanced_optimus {
        gfx_h += 50.0;
    }

    let area_y = y + 44.0;
    let area_h = (b.bottom() - area_y - gfx_h - 14.0).max(160.0);
    let area = rect(b.x, area_y, b.w, area_h);
    match &snap.control {
        Control::Auto(m) => fan_auto(ui, area, s, *m),
        Control::Program(n) => fan_program(ui, area, s, n),
        Control::Manual(l) => fan_manual(ui, area, s, *l),
        Control::Max => {
            let m = t(
                "Fanlar donanımın izin verdiği en yüksek hıza çıkıyor. Tam hıza ulaşmaları yaklaşık 10 saniye sürer.",
                "The fans are going as fast as the hardware allows. They take about 10 seconds to get there.",
            );
            ui.c.text(area, m, Style::new(14.0, p.muted).wrap());
        }
        Control::Off => {
            let m = t(
                "Fanlar kapalı. Sıcaklık 75°'ye ulaşınca Open Omen Hub otomatik denetime döner; uygulamadan çıkınca da fanlar yeniden açılır.",
                "The fans are off. At 75° Open Omen Hub returns to automatic control, and the fans restart when you quit.",
            );
            ui.c.text(area, m, Style::new(14.0, p.muted).wrap());
        }
    }

    // Graphics & display controls embedded at the bottom of Overview.
    let gy = b.bottom() - gfx_h;
    graphics_compact(ui, rect(b.x, gy, b.w, gfx_h), s);
}

/// Without the driver most sensors are missing, so say so up front.
fn driver_offer(ui: &mut Ui, s: &mut State, r: Rect) {
    let p = ui.p;
    ui.c.fill(r, 8.0, p.surface);
    ui.c.border(r, 8.0, 1.5, p.accent);
    let m = t(
        "Sensör sürücüsü yok. Tüm sıcaklıklar ve gerçek fan hızı için ücretsiz PawnIO'yu kur.",
        "No sensor driver. Install PawnIO (free) for every temperature and real fan speeds.",
    );
    ui.c.text(
        rect(r.x + 16.0, r.y, r.w - 180.0, r.h),
        m,
        Style::new(13.5, p.text),
    );
    let text = if s.busy {
        t("Kuruluyor…", "Installing…")
    } else {
        t("Kur", "Install")
    };
    let bt = rect(r.right() - 140.0, r.y + 9.0, 128.0, 34.0);
    if ui.button(id("offer-pawnio", 0), bt, text, !s.busy) && !s.busy {
        s.acts.push(Act::InstallPawnIo);
    }
}

fn power_text(s: &Snapshot) -> String {
    let battery = s
        .power
        .battery
        .map(|b| format!(" · {}", percent(b)))
        .unwrap_or_default();
    let source = match (s.power.on_ac, s.adapter) {
        (false, _) => t("Pilde", "On battery"),
        (true, 2) => t("Adaptör gücü yetersiz", "Adapter underpowered"),
        (true, 4) => t("Adaptör arızalı", "Adapter fault"),
        _ => t("Prize takılı", "Plugged in"),
    };
    let hot = if s.throttling {
        t(" · Isıl kısıtlama", " · Throttling")
    } else {
        ""
    };
    format!("{source}{battery}{hot}")
}

pub fn sensor_label(source: &str) -> String {
    match source {
        "CPUT" => t("İşlemci", "Processor").into(),
        "GPTM" => "GPU".into(),
        "RTMP" => t("Yonga seti", "Chipset").into(),
        "TMP1" => t("Bellek", "Memory").into(),
        "TNT3" => t("Depolama 1", "Storage 1").into(),
        "TNT4" => t("Depolama 2", "Storage 2").into(),
        "IRSN" => t("Kasa (IR)", "Chassis (IR)").into(),
        "BIOS" => "BIOS".into(),
        s => s.to_owned(),
    }
}

fn fan_gauge(ui: &mut Ui, r: Rect, name: &str, v: u16, max: u8, i: usize, control: &Control) {
    let p = ui.p;
    let color = if i == 0 { p.accent } else { p.cool };
    let k = ui.ease(
        id("gauge", i),
        (v as f32 / (max as f32 * 100.0)).min(1.0),
        6.0,
    );
    let (x, y, rad) = (r.x + 44.0, r.cy() - 2.0, 38.0);
    ui.c.arc(x, y, rad, -0.38, 0.38, 5.0, p.raised);
    if k > 0.01 {
        ui.c.arc(x, y, rad, -0.38, -0.38 + 0.76 * k, 5.0, color);
    }
    let blade = if v == 0 { p.muted.alpha(0.5) } else { p.text };
    ui.c.rotor(
        x,
        y,
        25.0,
        k * 0.75,
        blade,
        if v == 0 { blade } else { color },
    );
    let tx = r.x + 98.0;
    ui.c.text(
        rect(tx, r.y + 18.0, r.w - 98.0, 18.0),
        name,
        Style::new(13.0, p.muted),
    );
    let off = v == 0 && !matches!(control, Control::Off);
    let value = if off {
        t("Duruyor", "Idle").to_owned()
    } else {
        rpm(v)
    };
    let size = if off { 20.0 } else { 30.0 };
    ui.c.text(
        rect(tx, r.y + 36.0, r.w - 98.0, 36.0),
        &value,
        Style::new(size, p.text).figures(),
    );
    if !off {
        ui.c.text(
            rect(tx, r.y + 68.0, 60.0, 16.0),
            "rpm",
            Style::new(12.0, p.muted),
        );
    }
}

/// Automatic, up to three programs, full speed; and which one is active.
fn quick_choices(s: &State) -> (Vec<Control>, Option<usize>) {
    // Stopping the fans needs the EC; then there is room for one program less.
    let can_stop = s
        .snap
        .info
        .as_ref()
        .is_some_and(|i| i.driver != Driver::None);
    let room = if can_stop { 2 } else { 3 };
    let mut programs: Vec<&str> = s.cfg.programs.iter().map(|p| p.name.as_str()).collect();
    // Keep the running program in view even if it is not among the first.
    if let Control::Program(n) = &s.snap.control
        && let Some(i) = programs.iter().position(|p| p == n)
        && i >= room
    {
        programs.swap(room - 1, i);
    }
    programs.truncate(room);
    let mut all = vec![Control::Auto(MODE_PERFORMANCE)];
    all.extend(programs.into_iter().map(|p| Control::Program(p.to_owned())));
    all.push(Control::Max);
    if can_stop {
        all.push(Control::Off);
    }
    let sel = match &s.snap.control {
        Control::Auto(_) => Some(0),
        c => all.iter().position(|a| a == c),
    };
    (all, sel)
}
pub fn quick_pick(s: &mut State, i: usize) {
    let (mut all, _) = quick_choices(s);
    if i < all.len() && s.snap.link == Link::Ready {
        s.control(all.swap_remove(i));
    }
}
pub fn control_short(c: &Control) -> String {
    match c {
        Control::Auto(_) => t("Otomatik", "Automatic").into(),
        Control::Max => "MAX".into(),
        Control::Off => t("Kapalı", "Off").into(),
        c => control_label(c),
    }
}

fn quick_cooling(ui: &mut Ui, s: &mut State, r: Rect, name: &str) {
    let (all, sel) = quick_choices(s);
    let labels: Vec<String> = all.iter().map(control_short).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    if let Some(i) = ui.segmented(name, r, &labels, sel) {
        quick_pick(s, i);
    }
}

// --- Fans (embedded in Overview) -------------------------------------------------

fn fan_auto(ui: &mut Ui, b: Rect, _s: &mut State, _mode: u8) {
    let p = ui.p;
    let m = t(
        "Otomatik denetimde fan hızına bilgisayarın kendi yazılımı karar verir.",
        "With automatic control the laptop's own firmware decides the fan speed.",
    );
    ui.c.text(rect(b.x, b.y + 4.0, b.w, 28.0), m, Style::new(13.0, p.muted).wrap());
}

fn fan_manual(ui: &mut Ui, b: Rect, s: &mut State, now: [u8; 2]) {
    let p = ui.p;
    // Follow the engine, except while the user is dragging or just let go.
    if !ui.input.down && !ui.input.released {
        s.manual = now;
    }
    let names = [t("İşlemci fanı", "CPU fan"), t("GPU fanı", "GPU fan")];
    for i in 0..2 {
        let y = b.y + i as f32 * 76.0;
        ui.c.text(
            rect(b.x, y, 200.0, 24.0),
            names[i],
            Style::new(14.0, p.text),
        );
        let real = format!("{} {} rpm", t("Şu an", "Now"), rpm(s.snap.rpm[i]));
        ui.c.text(
            rect(b.x + 110.0, y, 200.0, 24.0),
            &real,
            Style::new(13.0, p.muted),
        );
        let v = s.manual[i];
        let value = if v >= s.cfg.fan_max {
            "MAX".to_owned()
        } else {
            format!("{} rpm", rpm(v as u16 * 100))
        };
        ui.c.text(
            rect(b.right() - 160.0, y, 160.0, 24.0),
            &value,
            Style::new(16.0, p.text).figures().right(),
        );
        let color = if i == 0 { p.accent } else { p.cool };
        let (lo, hi) = (s.cfg.fan_min as f32, s.cfg.fan_max as f32);
        let wid = id("manual", i);
        let r = rect(b.x, y + 28.0, b.w, 28.0);
        if let Some(n) = ui.slider(wid, r, v as f32, lo, hi, color) {
            s.manual[i] = n as u8;
            // With the mouse, wait for the release; each write takes a while.
            if !ui.input.down {
                let m = s.manual;
                s.control(Control::Manual(m));
            }
        }
        if ui.active == wid && ui.input.released && s.manual != now {
            let m = s.manual;
            s.control(Control::Manual(m));
        }
    }
    let m = t(
        "Sürgüyü bırakınca hız uygulanır; fanların yetişmesi birkaç saniye sürer. Sıcaklık 97°'ye ulaşırsa otomatik denetime dönülür.",
        "The speed applies when you let go; the fans take a few seconds to follow. At 97° it returns to automatic control.",
    );
    ui.c.text(
        rect(b.x, b.y + 164.0, b.w, 40.0),
        m,
        Style::new(13.0, p.muted).wrap(),
    );
}

fn new_program(s: &mut State) {
    let mut n = s.cfg.programs.len() + 1;
    let name = loop {
        let name = format!("{} {n}", t("Program", "Program"));
        if s.cfg.program(&name).is_none() {
            break name;
        }
        n += 1;
    };
    let base = s.cfg.programs.get(s.program).cloned();
    let p = match base {
        Some(p) => Program {
            name: name.clone(),
            ..p
        },
        None => Program {
            name: name.clone(),
            ..Config::default().programs[0].clone()
        },
    };
    s.cfg.programs.push(p);
    s.program = s.cfg.programs.len() - 1;
    s.save();
    s.control(Control::Program(name));
}

fn fan_program(ui: &mut Ui, b: Rect, s: &mut State, running: &str) {
    let p = ui.p;
    let Some(index) = s.cfg.programs.iter().position(|q| q.name == running) else {
        return;
    };
    if s.program != index {
        s.program = index;
        s.point = None;
        s.edit_name = None;
    }

    // Program list.
    let lw = 158.0;
    let names: Vec<String> = s.cfg.programs.iter().map(|q| q.name.clone()).collect();
    let room = ((b.h - 46.0) / 38.0) as usize;
    let first = index.saturating_sub(room.saturating_sub(1));
    for (row, (i, name)) in names.iter().enumerate().skip(first).take(room).enumerate() {
        let r = rect(b.x, b.y + row as f32 * 38.0, lw, 34.0);
        let wid = id("program", i);
        let (hover, clicked) = ui.hit(wid, r);
        let on = i == index;
        let h = ui.ease(wid, hover as u8 as f32, 18.0);
        let bg = if on {
            p.raised
        } else {
            p.raised.alpha(0.5 * h)
        };
        ui.c.fill(r, 7.0, bg);
        let st = Style::new(13.5, if on { p.text } else { p.muted.mix(p.text, h) });
        ui.c.text(r.inset(12.0, 0.0), name, if on { st.bold() } else { st });
        ui.focus_ring(wid, r, 7.0);
        if clicked && !on {
            s.control(Control::Program(name.clone()));
        }
    }
    let shown = names.len().min(room) as f32;
    let add = rect(b.x, b.y + shown * 38.0 + 6.0, lw, 32.0);
    if ui.button(
        id("program-new", 0),
        add,
        t("Yeni program", "New program"),
        false,
    ) {
        return new_program(s);
    }

    // Curve.
    let x = b.x + lw + 22.0;
    let w = b.right() - x;
    let plot_h = (b.h - 156.0).max(80.0);
    let plot = rect(x + 34.0, b.y + 26.0, w - 44.0, plot_h);
    legend(ui, x + 34.0, b.y, s);
    curve_editor(ui, plot, s, index);

    // What else the program sets (fan mode is hardcoded to Performance).
    let y = plot.bottom() + 26.0;
    let prog = s.cfg.programs[index].clone();
    label(ui, x, y, w, t("GPU gücü", "GPU power"));
    let seg = rect(x, y + 20.0, w, 32.0);
    let sel = GPU_LEVELS.iter().position(|g| *g == prog.gpu_power);
    if let Some(i) = ui.segmented("program-gpu", seg, &gpu_labels(), sel) {
        s.cfg.programs[index].gpu_power = GPU_LEVELS[i];
        s.save();
        s.gpu_power(GPU_LEVELS[i]);
    }

    // Name and removal.
    let y = y + 60.0;
    let mut name = s.edit_name.clone().unwrap_or_else(|| prog.name.clone());
    let field = rect(x, y, (w - 196.0).max(160.0), 32.0);
    if ui.text_field(id("program-name", 0), field, &mut name, "", 32) {
        s.edit_name = Some(name.clone());
    }
    let trimmed = name.trim().to_owned();
    let valid = trimmed != prog.name && !trimmed.is_empty() && s.cfg.program(&trimmed).is_none();
    if valid {
        let r = rect(x + w - 188.0, y, 110.0, 32.0);
        if ui.button(
            id("program-rename", 0),
            r,
            t("Adı kaydet", "Save name"),
            true,
        ) {
            s.rename_program(index, trimmed);
        }
    }
    let r = rect(x + w - 70.0, y, 70.0, 32.0);
    if ui.button(id("program-delete", 0), r, t("Sil", "Delete"), false) {
        s.acts.push(Act::DeleteProgram(index));
    }
}

fn legend(ui: &mut Ui, x: f32, y: f32, s: &mut State) {
    let p = ui.p;
    let mut x = x;
    for (i, (name, color)) in [
        (t("İşlemci fanı", "CPU fan"), p.accent),
        (t("GPU fanı", "GPU fan"), p.cool),
    ]
    .into_iter()
    .enumerate()
    {
        let w = ui.c.measure(name, Style::new(13.0, p.text), 999.0).0 + 34.0;
        let r = rect(x, y - 4.0, w, 26.0);
        let wid = id("legend", i);
        let (_, clicked) = ui.hit(wid, r);
        let on = s.fan == i;
        ui.c.fill(r, 6.0, if on { p.raised } else { p.raised.alpha(0.0) });
        ui.c.circle(x + 13.0, r.cy(), 4.5, color);
        let style = Style::new(13.0, if on { p.text } else { p.muted });
        ui.c.text(rect(x + 24.0, r.y, w, r.h), name, style);
        ui.focus_ring(wid, r, 6.0);
        if clicked {
            s.fan = i;
        }
        x += w + 8.0;
    }
    let hint = t(
        "Çift tıkla: nokta ekle · Sağ tıkla: sil",
        "Double-click: add point · Right-click: remove",
    );
    let r = rect(x, y - 4.0, ui.c.size.0 - 38.0 - x, 26.0);
    ui.c.text(r, hint, Style::new(12.0, p.muted).right());
}

fn curve_editor(ui: &mut Ui, r: Rect, s: &mut State, index: usize) {
    let p = ui.p;
    let (tmin, tmax) = (20.0f32, 100.0f32);
    let top = s.cfg.fan_max as f32 + 5.0;
    let px = |t: f32| r.x + ((t - tmin) / (tmax - tmin)).clamp(0.0, 1.0) * r.w;
    let py = |l: f32| r.bottom() - (l / top).clamp(0.0, 1.0) * r.h;

    for t in (20..=100).step_by(10) {
        let x = px(t as f32);
        ui.c.line((x, r.y), (x, r.bottom()), 1.0, p.line.alpha(0.6));
        let tag = rect(x - 20.0, r.bottom() + 6.0, 40.0, 16.0);
        ui.c.text(tag, &format!("{t}°"), Style::new(11.0, p.muted).center());
    }
    let mut l = 0.0;
    while l <= top {
        let y = py(l);
        ui.c.line((r.x, y), (r.right(), y), 1.0, p.line);
        let tag = rect(r.x - 40.0, y - 8.0, 32.0, 16.0);
        ui.c.text(
            tag,
            &format!("{}", l as u32 * 100),
            Style::new(11.0, p.muted).right(),
        );
        l += 10.0;
    }

    // Where the machine is right now.
    if let Some(t) = s.snap.hottest {
        let x = px(t as f32);
        ui.c.line((x, r.y), (x, r.bottom()), 1.5, p.text.alpha(0.5));
        let left = x > r.right() - 50.0;
        let tag = if left {
            rect(x - 46.0, r.y, 40.0, 16.0)
        } else {
            rect(x + 6.0, r.y, 40.0, 16.0)
        };
        let st = Style::new(12.0, p.text).bold();
        ui.c.text(tag, &format!("{t}°"), if left { st.right() } else { st });
    }

    let cfg = s.cfg.clone();
    let wid = id("curve", 0);
    let pad = r.inset(-10.0, -10.0);
    let hover = ui.hovered(pad);
    ui.hit(wid, pad);
    if ui.show_focus {
        ui.focus_ring(wid, r, 4.0);
    }
    if hover {
        ui.cursor = Cursor::Arrow;
    }
    let (mx, my) = (ui.input.x, ui.input.y);
    let at_temp = (tmin + (mx - r.x) / r.w * (tmax - tmin))
        .round()
        .clamp(0.0, 100.0) as u8;
    let at_level = ((r.bottom() - my) / r.h * top).round().clamp(0.0, 99.0) as u8;

    let prog = &mut s.cfg.programs[index];
    let floor = curve::levels(&prog.points, tmin as u8, &cfg);
    let pos = |q: &Point, fan: usize| {
        // The anchor at 0° lies off the chart; show it where the line enters.
        let l = match fan {
            f if (q.temp as f32) < tmin => floor[f],
            0 => q.cpu,
            _ => q.gpu,
        };
        (px(q.temp as f32), py(l as f32))
    };
    // The closest point under the mouse; the selected fan wins a tie.
    let mut near: Option<(usize, usize, f32)> = None;
    if hover {
        for fan in [s.fan, 1 - s.fan] {
            for (i, q) in prog.points.iter().enumerate() {
                let (x, y) = pos(q, fan);
                let d = (x - mx).hypot(y - my);
                if d < 14.0 && near.is_none_or(|n| d + 3.0 < n.2) {
                    near = Some((i, fan, d));
                }
            }
        }
    }
    let mut changed = false;
    if hover && ui.input.double && near.is_none() {
        if let Some(i) = curve::insert(prog, at_temp, &cfg) {
            s.point = Some(i);
            changed = true;
        }
    } else if hover && ui.input.pressed {
        s.point = near.map(|n| n.0);
        if let Some((_, fan, _)) = near {
            s.fan = fan;
        }
    } else if hover && ui.input.right {
        if let Some((i, ..)) = near
            && i > 0
            && prog.points.len() > 2
        {
            prog.points.remove(i);
            s.point = None;
            changed = true;
        }
    } else if ui.active == wid
        && ui.input.down
        && let Some(i) = s.point
    {
        curve::drag(prog, i, s.fan, at_temp, at_level, &cfg);
        ui.cursor = Cursor::Hand;
    }
    if near.is_some() {
        ui.cursor = Cursor::Hand;
    }
    // Keyboard: arrows move the selected point, Delete removes it.
    if ui.focus == wid
        && let Some(i) = s.point.filter(|i| *i < prog.points.len())
        && let Some(k) = ui.input.key
    {
        let q = prog.points[i];
        let l = if s.fan == 0 { q.cpu } else { q.gpu };
        let mut go = |t: u8, l: u8| {
            curve::drag(prog, i, s.fan, t, l, &cfg);
            changed = true;
        };
        match k {
            Key::Left => go(q.temp.saturating_sub(1), l),
            Key::Right => go(q.temp + 1, l),
            Key::Up => go(q.temp, l.max(cfg.fan_min - 1) + 1),
            Key::Down => go(q.temp, if l <= cfg.fan_min { 0 } else { l - 1 }),
            Key::Delete if i > 0 && prog.points.len() > 2 => {
                prog.points.remove(i);
                s.point = None;
                changed = true;
            }
            _ => {}
        }
        ui.input.key = None;
    }
    if ui.active == wid && ui.input.released && s.point.is_some() {
        changed = true;
    }

    // Draw what will really happen, including steps and minimum speeds.
    ui.c.clip(pad);
    for fan in [1 - s.fan, s.fan] {
        let color = if fan == 0 { p.accent } else { p.cool };
        let front = fan == s.fan;
        let line: Vec<(f32, f32)> = (20..=100u8)
            .flat_map(|t| {
                let l = curve::levels(&prog.points, t, &cfg)[fan];
                let prev = curve::levels(&prog.points, t.max(21) - 1, &cfg)[fan];
                let jump = l.abs_diff(prev) > 5 || !cfg.smooth;
                let corner = jump.then(|| (px(t as f32), py(prev as f32)));
                corner.into_iter().chain([(px(t as f32), py(l as f32))])
            })
            .collect();
        let shade = if front { color } else { color.alpha(0.55) };
        ui.c.polyline(&line, if front { 2.5 } else { 2.0 }, shade);
        for (i, q) in prog.points.iter().enumerate() {
            let (x, y) = pos(q, fan);
            let hot = near.is_some_and(|n| n.0 == i && n.1 == fan);
            let picked = front && s.point == Some(i);
            let rad = if picked || hot {
                6.5
            } else if front {
                5.0
            } else {
                3.0
            };
            ui.c.circle(x, y, rad, if front { color } else { p.bg.mix(color, 0.55) });
            if front {
                ui.c.circle(x, y, rad - 2.5, if picked { p.text } else { p.bg });
            }
        }
    }
    ui.c.unclip();

    // Readout of the point being edited.
    if let Some(q) = s.point.and_then(|i| prog.points.get(i)) {
        let l = if s.fan == 0 { q.cpu } else { q.gpu };
        let (x, y) = pos(q, s.fan);
        let text = format!("{}° → {} rpm", q.temp, rpm(l as u16 * 100));
        let w =
            ui.c.measure(&text, Style::new(12.0, p.text).bold(), 999.0)
                .0
                + 18.0;
        let bx = (x - w / 2.0).clamp(r.x, r.right() - w);
        let by = if y - 38.0 < r.y { y + 14.0 } else { y - 38.0 };
        let tag = rect(bx, by, w, 25.0);
        ui.c.fill(tag, 5.0, p.text);
        ui.c.text(tag, &text, Style::new(12.0, p.bg).bold().center());
    }
    if changed {
        s.save();
    }
}

// --- Graphics (embedded in Overview) ----------------------------------------------

fn graphics_compact(ui: &mut Ui, b: Rect, s: &mut State) {
    let p = ui.p;
    let snap = s.snap.clone();
    let info = snap.info.clone();
    let mut y = b.y;
    let has_gpu_power = info.as_ref().is_some_and(|i| i.gpu_power);
    let has_rates = s.rates.len() > 1;

    ui.c.line((b.x, y - 6.0), (b.right(), y - 6.0), 1.0, p.line);

    if has_gpu_power || has_rates {
        let cols = if has_gpu_power && has_rates { 2 } else { 1 };
        let mut ci = 0usize;
        if has_gpu_power {
            let c = rect(b.x, y, b.w, 56.0).col(ci, cols, 16.0);
            ui.c.text(
                rect(c.x, c.y, c.w, 18.0),
                "GPU power limit",
                Style::new(12.5, p.muted),
            );
            let sel = GPU_LEVELS.iter().position(|l| Some(*l) == snap.gpu_power);
            if let Some(i) = ui.segmented(
                "gpu-power",
                rect(c.x, c.y + 20.0, c.w, 34.0),
                &gpu_labels(),
                sel,
            ) {
                s.gpu_power(GPU_LEVELS[i]);
            }
            ci += 1;
        }
        if has_rates {
            let c = rect(b.x, y, b.w, 56.0).col(ci, cols, 16.0);
            ui.c.text(
                rect(c.x, c.y, c.w, 18.0),
                "Refresh rate",
                Style::new(12.5, p.muted),
            );
            let mut rates = s.rates.clone();
            if rates.len() > 6 {
                rates.drain(..rates.len() - 6);
            }
            let labels: Vec<String> = rates.iter().map(|r| format!("{r} Hz")).collect();
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            let sel = rates.iter().position(|r| *r == s.rate);
            if let Some(i) =
                ui.segmented("rate", rect(c.x, c.y + 20.0, c.w, 34.0), &labels, sel)
            {
                s.acts.push(Act::RefreshRate(rates[i]));
            }
        }
        y += 62.0;
    }

    if info.as_ref().is_some_and(|i| i.gpu_switch) {
        let items = [
            t("Hibrit", "Hybrid"),
            t("Yalnızca harici GPU", "Discrete GPU only"),
        ];
        let sel = Some(snap.discrete as usize);
        if let Some(i) = ui.segmented("gpu-mode", rect(b.x, y, 300.0, 34.0), &items, sel) {
            s.acts.push(Act::GpuMode(i == 1));
        }
        ui.c.text(
            rect(b.x + 314.0, y, b.w - 314.0, 34.0),
            "Requires a restart",
            Style::new(12.5, p.muted),
        );
        y += 44.0;
    }

    if ui.button(
        id("display-off", 0),
        rect(b.x, y, 164.0, 34.0),
        "Turn display off",
        false,
    ) {
        s.acts.push(Act::DisplayOff);
    }
    if ui.button(
        id("color-reload", 0),
        rect(b.x + 176.0, y, 194.0, 34.0),
        "Reload colour profile",
        false,
    ) {
        s.acts.push(Act::ReloadColor);
    }
    y += 42.0;

    if s.advanced_optimus {
        let r = rect(b.x, y, b.w, 44.0);
        if ui.toggle_row(
            "optimus-fix",
            r,
            "Advanced Optimus brightness fix",
            "Restarts Explorer and the NVIDIA service after switching to the discrete GPU",
            s.cfg.optimus_fix,
        ) {
            s.cfg.optimus_fix = !s.cfg.optimus_fix;
            s.save();
        }
    }
}

fn section(ui: &mut Ui, x: f32, y: f32, w: f32, text: &str) {
    ui.c.text(
        rect(x, y, w, 24.0),
        text,
        Style::new(15.0, ui.p.text).bold(),
    );
}

// --- Keyboard -----------------------------------------------------------------------

fn keyboard_page(ui: &mut Ui, b: Rect, s: &mut State) {
    let p = ui.p;
    let snap = s.snap.clone();
    let on = snap.backlight == Some(true);
    let mut y = heading(ui, b, t("Klavye", "Keyboard"), "");
    let r = rect(b.x, y, b.w, 46.0);
    if ui.toggle_row("backlight", r, t("Arka ışık", "Backlight"), "", on) {
        s.snap.backlight = Some(!on);
        s.acts.push(Act::Cmd(Cmd::Backlight(!on)));
    }
    y += 62.0;
    if snap.backlight_stuck {
        let m = t(
            "BIOS komutu kabul etti ama ışık değişmedi. Bu modelde ışığı klavyedeki ışık tuşu yönetiyor (üzerinde parlayan klavye simgesi olan F tuşu).",
            "The BIOS accepted the command but the light did not change. On this model only the backlight key on the keyboard controls it.",
        );
        ui.c.text(
            rect(b.x, y, b.w, 44.0),
            m,
            Style::new(13.5, p.accent).wrap(),
        );
        y += 54.0;
    }
    let colors = snap.info.as_ref().is_some_and(|i| i.colors);
    let Some(hw) = snap.colors.filter(|_| colors) else {
        let m = t(
            "Bu klavyede renk bölgesi yok; yalnızca ışık açılıp kapatılabilir.",
            "This keyboard has no colour zones; the light can only be switched on and off.",
        );
        ui.c.text(rect(b.x, y, b.w, 40.0), m, Style::new(13.0, p.muted).wrap());
        return;
    };
    let mut c = s.colors.unwrap_or(hw);

    let numpad = snap.info.as_ref().is_some_and(|i| i.numpad);
    let kb = rect(b.x, y, b.w, 210.0);
    draw_keyboard(ui, kb, &c, on, numpad, s);
    y = kb.bottom() + 20.0;

    // Colour of the selected zone.
    let zones = [
        t("Sağ", "Right"),
        t("Orta", "Middle"),
        t("Sol", "Left"),
        "WASD",
    ];
    let order = [2, 3, 1, 0]; // left to right on the keyboard
    let mut labels: Vec<&str> = order.iter().map(|z| zones[*z]).collect();
    labels.push(t("Tümü", "All"));
    let sel = s
        .zone
        .map_or(Some(4), |z| order.iter().position(|o| *o == z));
    let left = (b.w * 0.5).min(400.0);
    if let Some(i) = ui.segmented("zone", rect(b.x, y, left, 36.0), &labels, sel) {
        s.zone = order.get(i).copied();
        s.hsv = None;
        s.hex = None;
    }
    let z = s.zone.unwrap_or(2);
    let cur = c[z];
    // Remember hue while the colour is grey, or the hue slider would jump.
    let mut hsv = s
        .hsv
        .filter(|h| to_rgb(*h) == cur)
        .unwrap_or_else(|| to_hsv(cur));
    let before = hsv;
    let mut set = None;

    let mode_y = y + 46.0;
    ui.c.text(
        rect(b.x, mode_y, 120.0, 28.0),
        "Color",
        Style::new(13.0, p.muted),
    );
    if let Some(m) = ui.segmented(
        "kbd-mode",
        rect(b.x + left - 168.0, mode_y, 168.0, 28.0),
        &["Basic", "Advanced"],
        Some(usize::from(s.kbd_advanced)),
    ) {
        s.kbd_advanced = m == 1;
    }

    let cy = mode_y + 38.0;
    if !s.kbd_advanced {
        const PALETTE: [[u8; 3]; 19] = [
            [0xFF, 0x00, 0x00], // Red
            [0xFF, 0x33, 0x00], // Red-Orange
            [0xFF, 0x66, 0x00], // Orange
            [0xFF, 0x99, 0x00], // Amber
            [0xFF, 0xCC, 0x00], // Gold
            [0xFF, 0xFF, 0x00], // Yellow
            [0x99, 0xFF, 0x00], // Lime
            [0x00, 0xFF, 0x00], // Green
            [0x00, 0xFF, 0x66], // Spring
            [0x00, 0xFF, 0xCC], // Mint
            [0x00, 0xFF, 0xFF], // Cyan
            [0x00, 0x88, 0xFF], // Sky Blue
            [0x00, 0x00, 0xFF], // Blue
            [0x66, 0x00, 0xFF], // Indigo
            [0xAA, 0x00, 0xFF], // Purple
            [0xFF, 0x00, 0xFF], // Magenta
            [0xFF, 0x00, 0x7F], // Hot Pink
            [0xFF, 0xFF, 0xFF], // White
            [0x00, 0x00, 0x00], // Off
        ];
        let cols = 10usize;
        let gap = 6.0;
        let sw_size = ((left - gap * (cols as f32 - 1.0)) / cols as f32).min(34.0);
        for (i, &col) in PALETTE.iter().enumerate() {
            let row = i / cols;
            let ci = i % cols;
            let sr = rect(
                b.x + ci as f32 * (sw_size + gap),
                cy + row as f32 * (sw_size + gap),
                sw_size,
                sw_size,
            );
            let wid = id("swatch", i);
            let (hover, clicked) = ui.hit(wid, sr);
            let is_off = col == [0, 0, 0];
            if is_off {
                ui.c.fill(sr, 4.0, p.raised);
                ui.c.ring(sr.cx(), sr.cy(), sw_size * 0.28, 1.8, p.muted);
                let d = sw_size * 0.19;
                ui.c.line(
                    (sr.cx() - d, sr.cy() + d),
                    (sr.cx() + d, sr.cy() - d),
                    1.8,
                    p.muted,
                );
            } else {
                ui.c.fill(sr, 4.0, col.into());
            }
            if cur == col {
                ui.c.border(sr, 4.0, 2.0, rgb(0xFFFFFF));
            } else if hover {
                ui.c.border(sr, 4.0, 1.5, p.text.alpha(0.65));
            }
            ui.focus_ring(wid, sr, 4.0);
            if clicked {
                set = Some(col);
                s.hsv = None;
                s.hex = None;
            }
        }
    } else {
        let hue_col: Color = to_rgb([hsv[0], 1.0, 1.0]).into();
        let cur_col: Color = to_rgb(hsv).into();

        // Hue slider
        ui.c.text(rect(b.x, cy, left, 18.0), "Hue", Style::new(12.5, p.muted));
        let bar = rect(b.x, cy + 22.0, left, 14.0);
        let rainbow: Vec<Color> = (0..=6)
            .map(|i| to_rgb([i as f32 / 6.0, 1.0, 1.0]).into())
            .collect();
        ui.c.gradient(bar, 7.0, &rainbow, false);
        let wid = id("hue", 0);
        ui.hit(wid, bar);
        if ui.active == wid && ui.input.down {
            hsv[0] = ((ui.input.x - bar.x) / bar.w).clamp(0.0, 0.9999);
        }
        ui.focus_ring(wid, bar, 7.0);
        let hx = bar.x + 7.0 + hsv[0] * (bar.w - 14.0);
        ui.c.circle(hx, bar.cy(), 8.0, rgb(0xFFFFFF));
        ui.c.circle(hx, bar.cy(), 5.5, hue_col);

        // Intensity (brightness / value) slider
        let iy = cy + 48.0;
        ui.c.text(
            rect(b.x, iy, left, 18.0),
            "Intensity",
            Style::new(12.5, p.muted),
        );
        let ibar = rect(b.x, iy + 22.0, left, 14.0);
        ui.c.gradient(ibar, 7.0, &[rgb(0x000000), rgb(0xFFFFFF)], false);
        let wid = id("intensity", 0);
        ui.hit(wid, ibar);
        if ui.active == wid && ui.input.down {
            hsv[2] = ((ui.input.x - ibar.x) / ibar.w).clamp(0.0, 1.0);
        }
        ui.focus_ring(wid, ibar, 7.0);
        let ix = ibar.x + 7.0 + hsv[2] * (ibar.w - 14.0);
        ui.c.circle(ix, ibar.cy(), 8.0, rgb(0xFFFFFF));
        ui.c.circle(ix, ibar.cy(), 5.5, cur_col);

        // Saturation slider
        let sy = iy + 48.0;
        ui.c.text(
            rect(b.x, sy, left, 18.0),
            "Saturation",
            Style::new(12.5, p.muted),
        );
        let sbar = rect(b.x, sy + 22.0, left, 14.0);
        ui.c.gradient(sbar, 7.0, &[rgb(0xFFFFFF), hue_col], false);
        let wid = id("sat", 0);
        ui.hit(wid, sbar);
        if ui.active == wid && ui.input.down {
            hsv[1] = ((ui.input.x - sbar.x) / sbar.w).clamp(0.0, 1.0);
        }
        ui.focus_ring(wid, sbar, 7.0);
        let sx = sbar.x + 7.0 + hsv[1] * (sbar.w - 14.0);
        ui.c.circle(sx, sbar.cy(), 8.0, rgb(0xFFFFFF));
        ui.c.circle(sx, sbar.cy(), 5.5, cur_col);
    }

    if hsv != before {
        s.hex = None;
        set = Some(to_rgb(hsv));
    }
    s.hsv = Some(hsv);

    // Hex value and presets.
    let x = b.x + left + 28.0;
    let w = b.right() - x;
    let swatch = rect(x, y, 36.0, 36.0);
    ui.c.fill(swatch, 8.0, cur.into());
    ui.c.border(swatch, 8.0, 1.0, p.muted.alpha(0.6));
    let mut hex = s
        .hex
        .clone()
        .unwrap_or_else(|| format!("{:02X}{:02X}{:02X}", cur[0], cur[1], cur[2]));
    if ui.text_field(
        id("hex", 0),
        rect(x + 46.0, y, 110.0, 36.0),
        &mut hex,
        "RRGGBB",
        7,
    ) {
        set = parse_rgb(&hex).or(set);
        s.hex = Some(hex);
    }
    if let Some(v) = set {
        match s.zone {
            Some(z) => c[z] = v,
            None => c = [v; 4],
        }
        s.colors = Some(c);
        if !ui.input.down {
            s.acts.push(Act::Cmd(Cmd::Colors(c)));
        }
    }
    if ui.input.released && s.colors.is_some_and(|c| c != hw) {
        s.acts.push(Act::Cmd(Cmd::Colors(s.colors.unwrap_or(c))));
    }

    label(ui, x, y + 46.0, w, t("Hazır renkler", "Presets"));
    let presets = s.cfg.presets.clone();
    let (mut px, mut py) = (x, y + 72.0);
    for (i, pr) in presets.iter().enumerate() {
        let Some(pc) = parse_colors(&pr.colors) else {
            continue;
        };
        let tw =
            ui.c.measure(&pr.name, Style::new(13.0, p.text), 999.0)
                .0
                .min(w - 40.0);
        let cw = tw + 44.0;
        if px + cw > b.right() {
            px = x;
            py += 38.0;
        }
        if py + 32.0 > b.bottom() - 40.0 {
            break;
        }
        let r = rect(px, py, cw, 32.0);
        let wid = id("preset", i);
        let (hover, clicked) = ui.hit(wid, r);
        let h = ui.ease(wid, hover as u8 as f32, 18.0);
        let on = pc == c;
        ui.c.fill(r, 7.0, p.raised.mix(p.text, 0.10 * h));
        if on {
            ui.c.border(r, 7.0, 1.5, p.accent);
        }
        for (k, z) in [2usize, 1, 0].into_iter().enumerate() {
            ui.c.fill(
                rect(r.x + 10.0 + k as f32 * 5.0, r.cy() - 7.0, 5.0, 14.0),
                0.0,
                pc[z].into(),
            );
        }
        ui.c.text(
            rect(r.x + 32.0, r.y, tw + 8.0, r.h),
            &pr.name,
            Style::new(13.0, p.text),
        );
        ui.focus_ring(wid, r, 7.0);
        if clicked {
            s.colors = Some(pc);
            s.hsv = None;
            s.hex = None;
            s.acts.push(Act::Cmd(Cmd::Colors(pc)));
        }
        if ui.hovered(r) && ui.input.right {
            s.acts.push(Act::DeletePreset(i));
        }
        px += cw + 8.0;
    }
    let fy = b.bottom() - 34.0;
    let mut name = std::mem::take(&mut s.preset_name);
    let bw = 80.0;
    let hint = t("Ön ayar adı", "Preset name");
    ui.text_field(
        id("preset-name", 0),
        rect(x, fy, w - bw - 10.0, 34.0),
        &mut name,
        hint,
        24,
    );
    let r = rect(b.right() - bw, fy, bw, 34.0);
    let ready = !name.trim().is_empty();
    if ui.button(id("preset-save", 0), r, t("Kaydet", "Save"), ready) && ready {
        let pr = Preset {
            name: name.trim().to_owned(),
            colors: format_colors(&c),
        };
        match s.cfg.presets.iter_mut().find(|q| q.name == pr.name) {
            Some(q) => *q = pr,
            None => s.cfg.presets.push(pr),
        }
        s.save();
        name.clear();
    }
    s.preset_name = name;
}

/// The keyboard with its four zones; click a key to pick its zone.
fn draw_keyboard(
    ui: &mut Ui,
    r: Rect,
    c: &crate::bios::Colors,
    on: bool,
    numpad: bool,
    s: &mut State,
) {
    let p = ui.p;
    ui.c.fill(r, 10.0, p.surface);
    let cols = if numpad { 19.0 } else { 15.0 };
    let k = ((r.w - 24.0) / cols).min((r.h - 24.0) / 6.0 * 1.35);
    let kh = (r.h - 24.0) / 6.0;
    let ox = r.x + (r.w - k * cols) / 2.0;
    let oy = r.y + 12.0;
    // Widths of the keys in each row, in units of one key.
    let rows: [&[f32]; 6] = [
        &[1.0; 15],
        &[
            1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.0,
        ],
        &[
            1.5, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.5,
        ],
        &[
            1.8, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.2,
        ],
        &[2.3, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.7],
        &[1.3, 1.0, 1.0, 1.2, 5.5, 1.0, 1.0, 1.0, 1.0, 1.0],
    ];
    let hovering = ui.hovered(r);
    let wid = id("keyboard", 0);
    ui.hit(wid, r);
    ui.focus_ring(wid, r, 10.0);
    let click = hovering && ui.input.released && ui.active == wid;
    for (y, row) in rows.iter().enumerate() {
        let mut x = 0.0;
        let extra = if numpad { 4 } else { 0 };
        for (i, w) in row
            .iter()
            .copied()
            .chain(std::iter::repeat_n(1.0, extra))
            .enumerate()
        {
            let wasd = matches!((y, i), (2, 2) | (3, 1..=3));
            let zone = if wasd {
                3
            } else if x + w / 2.0 < 5.6 {
                2
            } else if x + w / 2.0 < 11.6 {
                1
            } else {
                0
            };
            let key = rect(ox + x * k, oy + y as f32 * kh, w * k, kh).inset(1.5, 1.5);
            let picked = s.zone.is_none_or(|z| z == zone);
            let col: Color = c[zone].into();
            let col = if on { col } else { p.raised };
            ui.c.fill(
                key,
                3.5,
                if picked || !on {
                    col
                } else {
                    p.surface.mix(col, 0.45)
                },
            );
            if click && key.inset(-1.5, -1.5).contains(ui.input.x, ui.input.y) {
                s.zone = Some(zone);
                s.hsv = None;
                s.hex = None;
            }
            x += w;
        }
    }
}

fn to_rgb([h, s, v]: [f32; 3]) -> [u8; 3] {
    let f = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        ((v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0).round() as u8
    };
    [f(5.0), f(3.0), f(1.0)]
}
fn to_hsv(c: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = c.map(|v| v as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h / 6.0, if max > 0.0 { d / max } else { 0.0 }, max]
}

// --- Settings -------------------------------------------------------------------------

fn settings(ui: &mut Ui, b: Rect, s: &mut State) {
    let top = heading(ui, b, t("Ayarlar", "Settings"), "");
    let view = rect(b.x - 10.0, top, b.w + 24.0, ui.c.size.1 - top);
    let limit = (s.content - view.h).max(0.0);
    if ui.input.wheel != 0.0 {
        s.scroll -= ui.input.wheel * 90.0;
    }
    s.scroll = s.scroll.clamp(0.0, limit);
    let scroll = ui.ease(id("scroll", 0), s.scroll, 24.0);
    ui.push_clip(view);
    let mut y = top - scroll;
    let start = y;
    let p = ui.p;
    let w = b.w;
    let mut save = false;
    macro_rules! row {
        ($h:expr) => {{
            let r = rect(b.x, y, w, $h);
            y += $h;
            r
        }};
    }
    macro_rules! title {
        ($text:expr) => {{
            section(ui, b.x, y + 4.0, w, $text);
            y += 36.0;
        }};
    }
    macro_rules! flag {
        ($name:literal, $field:ident, $label:expr, $note:expr) => {{
            let r = row!(if $note.is_empty() { 42.0 } else { 52.0 });
            if ui.toggle_row($name, r, $label, $note, s.cfg.$field) {
                s.cfg.$field = !s.cfg.$field;
                save = true;
            }
        }};
    }
    macro_rules! choice {
        ($name:literal, $kind:expr, $label:expr, $note:expr, $value:expr) => {{
            let r = row!(if $note.is_empty() { 44.0 } else { 52.0 });
            if ui.choice_row($name, r, $label, $note, $value) {
                s.menu($kind, rect(r.right() - 210.0, r.cy() - 16.0, 210.0, 32.0));
            }
        }};
    }

    title!(t("Başlangıç", "Startup"));
    let r = row!(52.0);
    let note = t(
        "Oturum açılınca arka planda çalışır",
        "Runs in the background after you sign in",
    );
    if ui.toggle_row(
        "autostart",
        r,
        t("Windows ile başlat", "Start with Windows"),
        note,
        s.autostart,
    ) {
        s.acts.push(Act::Autostart(!s.autostart));
    }
    flag!(
        "apply-start",
        apply_on_start,
        t(
            "Açılışta fan programını başlat",
            "Run the fan program at startup"
        ),
        t(
            "Kapalıyken Open Omen Hub donanıma sen istemeden dokunmaz",
            "When off, Open Omen Hub changes nothing until you do"
        )
    );
    let name = s.cfg.default_program.clone();
    choice!(
        "default-program",
        MenuKind::DefaultProgram,
        t("Fan programı", "Fan program"),
        "",
        &name
    );
    let name = if s.cfg.battery_program.is_empty() {
        t("Değiştirme", "No change").to_owned()
    } else {
        s.cfg.battery_program.clone()
    };
    choice!(
        "battery-program",
        MenuKind::BatteryProgram,
        t("Pildeyken", "On battery"),
        "",
        &name
    );
    let level = GPU_LEVELS
        .iter()
        .position(|g| *g == s.cfg.startup_gpu_power)
        .unwrap_or(0);
    choice!(
        "startup-gpu",
        MenuKind::StartupGpu,
        t("GPU gücü", "GPU power"),
        "",
        gpu_labels()[level]
    );
    y += 18.0;

    title!(t("Görünüm ve görev çubuğu", "Appearance and taskbar"));
    flag!(
        "widget",
        taskbar_widget,
        t("Görev çubuğunda göster", "Show on the taskbar"),
        t(
            "Sıcaklık ve fan hızı saatin yanında durur",
            "Temperatures and fan speeds next to the clock"
        )
    );
    flag!(
        "tray-temp",
        tray_temperature,
        t("Simgede sıcaklık", "Temperature in the tray icon"),
        ""
    );
    if s.cfg.tray_temperature {
        flag!(
            "tray-bg",
            tray_background,
            t("Simge arka planı", "Icon background"),
            ""
        );
    }
    flag!(
        "on-top",
        stay_on_top,
        t("Pencere hep üstte", "Keep the window on top"),
        ""
    );
    flag!(
        "notify",
        notifications,
        t("Bildirimler", "Notifications"),
        ""
    );
    let v = theme_labels()[s.cfg.theme as usize];
    choice!("theme", MenuKind::Theme, t("Tema", "Theme"), "", v);
    y += 18.0;

    title!(t("Hızlı geçiş", "Quick switching"));
    flag!(
        "hotkeys",
        hotkeys,
        t("Kısayol tuşları", "Keyboard shortcuts"),
        t(
            "Win+F9 sonraki soğutma modu · Win+F8 tam hız · Win+F10 hızlı panel",
            "Win+F9 next cooling mode · Win+F8 full speed · Win+F10 quick panel",
        )
    );
    let r = row!(40.0);
    let m = t(
        "Görev çubuğundaki göstergede: teker modu değiştirir, orta tık tam hıza alır. Panelde 1-5 tuşları mod seçer.",
        "On the taskbar readout: the wheel changes the mode, a middle click toggles full speed. In the panel, keys 1-5 pick a mode.",
    );
    ui.c.text(r, m, Style::new(12.5, p.muted));
    y += 18.0;

    title!(t("OMEN tuşu", "OMEN key"));
    let v = key_labels()[s.cfg.key_action as usize];
    choice!(
        "key-action",
        MenuKind::KeyAction,
        t("Basınca", "When pressed"),
        "",
        v
    );
    if s.cfg.key_action == KeyAction::Command {
        let r = row!(44.0);
        ui.row_text(r, t("Komut", "Command"), "", 420.0);
        let f = rect(r.right() - 400.0, r.y + 5.0, 400.0, 34.0);
        save |= ui.text_field(
            id("key-cmd", 0),
            f,
            &mut s.cfg.key_command,
            "notepad.exe",
            260,
        );
        let r = row!(44.0);
        ui.row_text(r, t("Parametreler", "Arguments"), "", 420.0);
        let f = rect(r.right() - 400.0, r.y + 5.0, 400.0, 34.0);
        save |= ui.text_field(id("key-args", 0), f, &mut s.cfg.key_args, "", 1000);
        flag!(
            "key-min",
            key_minimized,
            t("Simge durumunda çalıştır", "Run minimised"),
            ""
        );
    }
    y += 18.0;

    title!(t("Fan davranışı", "Fan behaviour"));
    flag!(
        "smooth",
        smooth,
        t("Yumuşak geçiş", "Smooth curve"),
        t(
            "Noktalar arasında kademesiz hız",
            "Continuous speed between curve points"
        )
    );
    let r = row!(52.0);
    let v = format!("{}°", s.cfg.hysteresis);
    let note = t(
        "Fanlar yavaşlamadan önce beklenen düşüş",
        "How far it must cool before the fans slow down",
    );
    let d = ui.stepper_row(
        "hysteresis",
        r,
        t("Soğuma payı", "Cooling margin"),
        note,
        &v,
    );
    if d != 0 {
        s.cfg.hysteresis = s.cfg.hysteresis.saturating_add_signed(d as i8).min(10);
        save = true;
    }
    let r = row!(52.0);
    let v = format!("{} rpm", rpm(s.cfg.fan_max as u16 * 100));
    let note = t(
        "Eğri ve sürgülerin üst sınırı",
        "Upper end of curves and sliders",
    );
    let d = ui.stepper_row("fan-max", r, t("En yüksek hız", "Highest speed"), note, &v);
    if d != 0 {
        s.cfg.fan_max = s.cfg.fan_max.saturating_add_signed(d as i8).clamp(30, 70);
        save = true;
    }
    flag!(
        "sleep",
        release_on_sleep,
        t("Uykuda denetimi bırak", "Let go during sleep"),
        t("Uyanınca kaldığı yerden sürer", "Continues after waking up")
    );
    flag!(
        "via-ec",
        level_via_ec,
        t("Hızı EC üzerinden yaz", "Write speeds through the EC"),
        t(
            "Yalnızca fan programı etkisiz kalıyorsa dene",
            "Only try this if fan programs have no effect"
        )
    );
    flag!(
        "manual-first",
        level_needs_manual,
        t("Önce elle denetime geç", "Enter manual mode first"),
        t("Bazı modellerde gerekli", "Needed by some models")
    );
    y += 18.0;

    title!(t(
        "Fan programının izlediği sensörler",
        "Sensors that drive fan programs"
    ));
    for i in 0..s.cfg.sensors.len() {
        let q = s.cfg.sensors[i].clone();
        let now = s.snap.temps.get(i).copied().flatten();
        let name = format!("{}   {}", sensor_label(&q.source), degrees(now));
        let r = row!(38.0);
        if ui.toggle_row(&format!("sensor{i}"), r, &name, "", q.used) {
            s.cfg.sensors[i].used = !q.used;
            // A program needs at least one sensor to follow.
            if !s.cfg.sensors.iter().any(|q| q.used) {
                s.cfg.sensors[i].used = true;
            }
            save = true;
        }
    }
    y += 18.0;

    title!(t("Sensör sürücüsü", "Sensor driver"));
    let driver = s.snap.info.as_ref().map_or(Driver::None, |i| i.driver);
    let (head, note) = match driver {
        Driver::PawnIo => (
            "PawnIO",
            t("Tüm sensörler kullanılabilir", "All sensors are available"),
        ),
        Driver::WinRing0 => (
            "WinRing0",
            t(
                "Başka bir program yüklemiş. Güvenlik için PawnIO önerilir.",
                "Loaded by another program. PawnIO is the safer choice.",
            ),
        ),
        Driver::None => (
            t("Yüklü değil", "Not installed"),
            t(
                "Open Omen Hub BIOS ile çalışıyor. PawnIO tüm sensörleri ve gerçek fan hızını ekler.",
                "Running on the BIOS alone. PawnIO adds every sensor and real fan speeds.",
            ),
        ),
    };
    let r = row!(54.0);
    ui.row_text(r, head, note, 190.0);
    if driver != Driver::PawnIo {
        let bt = rect(r.right() - 170.0, r.cy() - 17.0, 170.0, 34.0);
        let text = if s.busy {
            t("Kuruluyor…", "Installing…")
        } else {
            t("PawnIO'yu kur", "Install PawnIO")
        };
        if ui.button(id("pawnio", 0), bt, text, !s.busy) && !s.busy {
            s.acts.push(Act::InstallPawnIo);
        }
    }
    y += 18.0;

    if s.omenmon_file.is_some() || s.omenmon_running {
        title!("OmenMon");
        if s.omenmon_file.is_some() {
            let r = row!(54.0);
            let note = t(
                "Fan programları, renkler ve tercihler",
                "Fan programs, colours and preferences",
            );
            ui.row_text(r, t("Ayarları içe aktar", "Import settings"), note, 190.0);
            let bt = rect(r.right() - 170.0, r.cy() - 17.0, 170.0, 34.0);
            if ui.button(id("import", 0), bt, t("İçe aktar", "Import"), false) {
                s.acts.push(Act::ImportOmenMon);
            }
        }
        if s.omenmon_running {
            let r = row!(54.0);
            let note = t(
                "İkisi birden fanları yönetmeye çalışır; biri kapanmalı",
                "Both try to control the fans; only one should run",
            );
            ui.row_text(r, t("OmenMon çalışıyor", "OmenMon is running"), note, 190.0);
            let bt = rect(r.right() - 170.0, r.cy() - 17.0, 170.0, 34.0);
            if ui.button(
                id("retire", 0),
                bt,
                t("OmenMon'u kapat", "Close OmenMon"),
                true,
            ) {
                s.acts.push(Act::RetireOmenMon);
            }
        }
        y += 18.0;
    }

    title!(t("Hakkında", "About"));
    if let Some(i) = s.snap.info.clone() {
        let r = row!(26.0);
        let text = format!(
            "{} · {} {} · BIOS {}",
            i.model,
            t("Kart", "Board"),
            i.board,
            i.bios_version
        );
        ui.c.text(r, &text, Style::new(13.0, p.text));
    }
    let r = row!(26.0);
    let text = format!(
        "Open Omen Hub {} · GPL-3.0 · {}",
        env!("CARGO_PKG_VERSION"),
        t(
            "OmenMon'un araştırmasına dayanır. HP ile bağlantılı değildir.",
            "Built on OmenMon's research. Not affiliated with HP."
        )
    );
    ui.c.text(r, &text, Style::new(12.5, p.muted));
    y += 10.0;
    let r = row!(34.0);
    let folder = rect(r.x, r.y, 170.0, 34.0);
    if ui.button(
        id("folder", 0),
        folder,
        t("Ayar dosyasını aç", "Open settings file"),
        false,
    ) {
        s.acts.push(Act::OpenConfig);
    }
    let quit = rect(r.x + 182.0, r.y, 150.0, 34.0);
    if ui.button(
        id("quit", 0),
        quit,
        t("Open Omen Hub'tan çık", "Quit Open Omen Hub"),
        false,
    ) {
        s.acts.push(Act::Quit);
    }
    y += 30.0;
    ui.pop_clip();

    s.content = y - start;
    if let Some(f) = ui.reveal.filter(|f| f.x >= b.x - 1.0) {
        if f.y < view.y + 10.0 {
            s.scroll -= view.y + 40.0 - f.y;
        } else if f.bottom() > view.bottom() - 10.0 {
            s.scroll += f.bottom() - view.bottom() + 40.0;
        }
        ui.animating = true;
    }
    if limit > 0.0 {
        let k = view.h / s.content;
        let bar = rect(
            b.right() + 12.0,
            view.y + scroll * k,
            4.0,
            (view.h * k - 8.0).max(30.0),
        );
        ui.c.fill(bar, 2.0, p.muted.alpha(0.5));
    }
    if save {
        s.save();
    }
}

pub fn theme_labels() -> [&'static str; 3] {
    [
        t("Windows ile aynı", "Same as Windows"),
        t("Koyu", "Dark"),
        t("Açık", "Light"),
    ]
}
pub fn key_labels() -> [&'static str; 5] {
    [
        t("Hızlı paneli aç", "Open quick panel"),
        t("Pencereyi aç", "Open window"),
        t("Sonraki soğutma moduna geç", "Next cooling mode"),
        t("Komut çalıştır", "Run a command"),
        t("Hiçbir şey yapma", "Do nothing"),
    ]
}

// --- Tray panel --------------------------------------------------------------------------

pub const PANEL_WIDTH: f32 = 368.0;
/// Height of the constant-speed sliders.
const SLIDERS: f32 = 70.0;

pub fn panel_height(s: &State) -> f32 {
    let i = s.snap.info.as_ref();
    let mut h = 262.0 + SLIDERS;
    if i.is_some_and(|i| i.gpu_power) {
        h += 74.0;
    }
    h + 92.0
}

pub fn panel(ui: &mut Ui, s: &mut State) {
    let (w, h) = ui.c.size;
    let p = ui.p;
    let m = 18.0;
    let b = rect(m, m, w - 2.0 * m, h - 2.0 * m);
    let snap = s.snap.clone();

    ui.c.brand_mark(b.x + 11.0, b.y + 12.0, 10.0, p.text, p.accent);
    let title = control_label(&snap.control);
    ui.c.text(
        rect(b.x + 32.0, b.y, b.w - 110.0, 24.0),
        &title,
        Style::new(14.0, p.text).bold(),
    );
    let r = rect(b.right() - 66.0, b.y - 4.0, 32.0, 32.0);
    if ui.icon_button(id("p-settings", 0), r, "\u{E713}") {
        s.page = Page::Settings;
        s.acts.push(Act::OpenMain);
    }
    let r = rect(b.right() - 32.0, b.y - 4.0, 32.0, 32.0);
    if ui.icon_button(id("p-open", 0), r, "\u{E8A7}") {
        s.acts.push(Act::OpenMain);
    }

    // Readouts with a small history each.
    let y = b.y + 42.0;
    for (i, (name, v, color)) in [
        (t("İşlemci", "Processor"), snap.cpu, p.accent),
        ("GPU", snap.gpu, p.cool),
    ]
    .into_iter()
    .enumerate()
    {
        let c = rect(b.x, y, b.w, 96.0).col(i, 2, 12.0);
        ui.c.fill(c, 9.0, p.surface);
        ui.c.circle(c.x + 16.0, c.y + 18.0, 4.0, color);
        ui.c.text(
            rect(c.x + 27.0, c.y + 8.0, 90.0, 20.0),
            name,
            Style::new(12.5, p.muted),
        );
        let heat = v.map_or(p.muted, |v| p.heat(v));
        ui.c.text(
            rect(c.x + 12.0, c.y + 26.0, 90.0, 42.0),
            &degrees(v),
            Style::new(36.0, heat).figures(),
        );
        let fan = format!("{} rpm", rpm(snap.rpm[i]));
        ui.c.text(
            rect(c.x + 12.0, c.y + 70.0, 110.0, 18.0),
            &fan,
            Style::new(12.5, p.text),
        );
        let plot = rect(c.x + c.w * 0.54, c.y + 34.0, c.w * 0.40, 30.0);
        let n = 60;
        let recent: Vec<u8> = snap
            .history
            .iter()
            .rev()
            .take(n)
            .rev()
            .map(|h| h[i])
            .collect();
        let line: Vec<(f32, f32)> = recent
            .iter()
            .enumerate()
            .filter(|(_, v)| **v > 0)
            .map(|(k, v)| {
                let x = plot.right() - (recent.len() - 1 - k) as f32 / (n - 1) as f32 * plot.w;
                (
                    x,
                    plot.bottom() - (*v as f32 - 35.0).clamp(0.0, 60.0) / 60.0 * plot.h,
                )
            })
            .collect();
        ui.c.polyline(&line, 1.75, color);
    }

    // What the fans follow, and what they are told to do.
    let line = rect(b.x, y + 104.0, b.w, 20.0);
    if let Some(text) = hottest_text(&snap) {
        ui.c.text(line, &text, Style::new(12.5, p.muted));
    }
    if let Some([a, z]) = snap.target {
        let text = format!(
            "{} {} / {}",
            t("Hedef", "Target"),
            rpm(a as u16 * 100),
            rpm(z as u16 * 100)
        );
        ui.c.text(line, &text, Style::new(12.5, p.muted).right());
    }

    let mut y = y + 138.0;
    label(ui, b.x, y, b.w, t("Soğutma", "Cooling"));
    quick_cooling(ui, s, rect(b.x, y + 24.0, b.w, 36.0), "p-cooling");
    y += 70.0;
    panel_sliders(ui, s, rect(b.x, y, b.w, SLIDERS - 6.0));
    y += SLIDERS + 4.0;
    if snap.info.as_ref().is_some_and(|i| i.gpu_power) {
        label(ui, b.x, y, b.w, t("GPU gücü", "GPU power"));
        let sel = snap
            .gpu_power
            .and_then(|g| GPU_LEVELS.iter().position(|l| *l == g));
        if let Some(i) = ui.segmented("p-gpu", rect(b.x, y + 24.0, b.w, 36.0), &gpu_labels(), sel) {
            s.gpu_power(GPU_LEVELS[i]);
        }
        y += 74.0;
    }

    // Tiles.
    let row = rect(b.x, y + 4.0, b.w, 64.0);
    let light = snap.backlight.filter(|_| !snap.backlight_stuck);
    let tiles = 2 + light.is_some() as usize;
    let mut i = 0;
    if let Some(on) = light {
        let l = t("Klavye ışığı", "Key light");
        if tile(ui, 0, row.col(i, tiles, 10.0), "\u{E765}", l, on) {
            s.snap.backlight = Some(!on);
            s.acts.push(Act::Cmd(Cmd::Backlight(!on)));
        }
        i += 1;
    }
    let (hi, lo) = s.rate_pair();
    let fast = s.rate == hi && hi != lo;
    if tile(
        ui,
        1,
        row.col(i, tiles, 10.0),
        "\u{E7F4}",
        &format!("{} Hz", s.rate),
        fast,
    ) && hi != lo
    {
        s.acts.push(Act::RefreshRate(if fast { lo } else { hi }));
    }
    i += 1;
    if tile(
        ui,
        2,
        row.col(i, tiles, 10.0),
        "\u{E708}",
        t("Ekranı kapat", "Display off"),
        false,
    ) {
        s.acts.push(Act::DisplayOff);
    }
}

/// Constant speed without leaving the panel: dragging switches to it.
fn panel_sliders(ui: &mut Ui, s: &mut State, b: Rect) {
    let p = ui.p;
    let held = matches!(s.snap.control, Control::Manual(_));
    let (lo, hi) = (s.cfg.fan_min, s.cfg.fan_max);
    if !ui.input.down && !ui.input.released {
        s.manual = match s.snap.control {
            Control::Manual(l) => l,
            _ => s.snap.level.map(|l| l.clamp(lo, hi)),
        };
    }
    for i in 0..2 {
        let r = rect(b.x, b.y + i as f32 * 32.0, b.w, 28.0);
        // Short and the same in every language, so that it always fits.
        let name = ["CPU", "GPU"][i];
        let ink = if held { p.text } else { p.muted };
        ui.c.text(
            rect(r.x, r.y, 40.0, r.h),
            name,
            Style::new(12.5, ink).bold(),
        );
        let value = if s.manual[i] >= hi {
            "MAX".to_owned()
        } else {
            rpm(s.manual[i] as u16 * 100)
        };
        let st = Style::new(14.0, ink).figures().right();
        ui.c.text(rect(r.right() - 50.0, r.y, 50.0, r.h), &value, st);
        let color = if i == 0 { p.accent } else { p.cool };
        let color = if held || ui.active == id("p-manual", i) {
            color
        } else {
            color.alpha(0.45)
        };
        let wid = id("p-manual", i);
        let track = rect(r.x + 44.0, r.y, r.w - 102.0, r.h);
        let moved = ui.slider(wid, track, s.manual[i] as f32, lo as f32, hi as f32, color);
        if let Some(n) = moved {
            s.manual[i] = n as u8;
        }
        let dropped = ui.active == wid && ui.input.released;
        if dropped || (moved.is_some() && !ui.input.down) {
            let m = s.manual;
            s.control(Control::Manual(m));
        }
    }
}

fn tile(ui: &mut Ui, n: usize, r: Rect, icon: &str, text: &str, on: bool) -> bool {
    let p = ui.p;
    let wid = id("tile", n);
    let (hover, clicked) = ui.hit(wid, r);
    let h = ui.ease(wid, hover as u8 as f32, 18.0);
    let k = ui.ease(wid ^ 3, on as u8 as f32, 18.0);
    ui.c.fill(r, 9.0, p.raised.mix(p.accent, k).mix(p.text, 0.08 * h));
    let fg = p.text.mix(p.on_accent, k);
    ui.c.text(
        rect(r.x, r.y + 8.0, r.w, 26.0),
        icon,
        Style::new(17.0, fg).icon(),
    );
    ui.c.text(
        rect(r.x + 4.0, r.y + 36.0, r.w - 8.0, 18.0),
        text,
        Style::new(12.0, fg).center(),
    );
    ui.focus_ring(wid, r, 9.0);
    clicked
}

/// OMEN-style compact draggable dark HUD overlay toggled with Shift+F2.
pub fn overlay(ui: &mut Ui, s: &mut State) {
    let (w, h) = ui.c.size;
    let p = ui.p;
    let snap = s.snap.clone();
    let card = rect(0.0, 0.0, w, h);
    ui.c.fill(card, 10.0, rgb(0x050608));
    ui.c.border(card.inset(0.5, 0.5), 10.0, 1.0, p.accent.alpha(0.55));

    // Header (drag zone).
    ui.c.brand_mark(18.0, 17.0, 6.5, p.text, p.accent);
    ui.c.text(
        rect(30.0, 8.0, 150.0, 18.0),
        "OPEN OMEN HUB",
        Style::new(10.5, p.text).bold(),
    );
    ui.c.text(
        rect(w - 72.0, 8.0, 60.0, 18.0),
        "Shift+F2",
        Style::new(9.5, p.muted).right(),
    );
    ui.c.line((12.0, 30.0), (w - 12.0, 30.0), 1.0, p.line);

    // Content width excludes the right vertical GPU power rail.
    let rail_w = 46.0;
    let rail_x = w - rail_w - 8.0;
    let cw = rail_x - 10.0; // right edge of main content area

    let cpu_max = crate::os::cpu_max_watts();
    let gpu_max = snap.gpu_power_limits.map(|[def_w, enf_w, max_w]| match snap.gpu_power {
        Some(GpuLevel::Minimum) => def_w,
        Some(GpuLevel::Medium) => enf_w.max((def_w + max_w) / 2.0),
        Some(GpuLevel::Maximum) => max_w,
        None => enf_w,
    });
    let fmt_w = |cur: Option<f32>, max: Option<f32>| match (cur, max) {
        (Some(c), Some(m)) => format!("{c:.0}/{m:.0}W"),
        (Some(c), None) => format!("{c:.0}W"),
        (None, Some(m)) => format!("--/{m:.0}W"),
        (None, None) => "--".into(),
    };

    let rows = [
        (
            "CPU",
            degrees(snap.cpu),
            snap.cpu.map_or(p.muted, |v| p.heat(v)),
            fmt_w(snap.cpu_watts, cpu_max),
            snap.cpu_load.map_or("--".into(), percent),
            p.accent,
        ),
        (
            "GPU",
            degrees(snap.gpu),
            snap.gpu.map_or(p.muted, |v| p.heat(v)),
            fmt_w(snap.gpu_watts, gpu_max),
            snap.gpu_load.map_or("--".into(), percent),
            p.cool,
        ),
    ];

    let mut y = 36.0;
    for (name, temp, tcol, watts, load_txt, bcol) in rows {
        ui.c.circle(16.0, y + 8.0, 3.0, bcol);
        ui.c.text(rect(24.0, y, 36.0, 16.0), name, Style::new(11.5, p.text).bold());
        ui.c.text(
            rect(64.0, y, 38.0, 16.0),
            &temp,
            Style::new(12.0, tcol).figures(),
        );
        ui.c.text(
            rect(108.0, y, 66.0, 16.0),
            &watts,
            Style::new(11.0, p.muted).figures(),
        );
        ui.c.text(
            rect(176.0, y, 36.0, 16.0),
            &load_txt,
            Style::new(11.5, p.text).figures().bold(),
        );
        y += 20.0;
    }

    // RAM / NET on the left + FPS (off placeholder) box on the right.
    let mid_y = y + 3.0;
    let fps_w = 50.0;
    let fps_x = cw - fps_w - 2.0;

    let fmt_mem = |bytes: u64| {
        const GB: f64 = 1_073_741_824.0;
        const MB: f64 = 1_048_576.0;
        if bytes as f64 >= GB {
            format!("{:.1} GB", bytes as f64 / GB)
        } else {
            format!("{:.0} MB", bytes as f64 / MB)
        }
    };
    let ram_txt = if snap.mem_total > 0 {
        format!("{} / {}", fmt_mem(snap.mem_used), fmt_mem(snap.mem_total))
    } else {
        percent(snap.mem_load)
    };
    ui.c.text(rect(12.0, mid_y, 34.0, 16.0), "RAM", Style::new(10.5, p.muted).bold());
    ui.c.text(
        rect(48.0, mid_y, fps_x - 52.0, 16.0),
        &ram_txt,
        Style::new(10.5, p.text).figures().bold(),
    );

    let fmt_rate = |bps: f32| {
        if bps >= 1_048_576.0 {
            format!("{:.1} MB/s", bps / 1_048_576.0)
        } else {
            format!("{:.0} KB/s", bps / 1024.0)
        }
    };
    let net_txt = match snap.net_speed {
        Some((rx, tx)) => format!("↓ {} ↑ {}", fmt_rate(rx), fmt_rate(tx)),
        None => "↓ -- ↑ --".into(),
    };
    ui.c.text(
        rect(12.0, mid_y + 18.0, 34.0, 16.0),
        "NET",
        Style::new(10.5, p.muted).bold(),
    );
    ui.c.text(
        rect(48.0, mid_y + 18.0, fps_x - 52.0, 16.0),
        &net_txt,
        Style::new(10.0, p.text).figures(),
    );

    // FPS clickable toggle box (ON/OFF) powered by Vanguard-safe PresentMon ETW.
    let fps_box = rect(fps_x, mid_y, fps_w, 34.0);
    let fid = id("ov-fps-toggle", 0);
    let (fhover, fclick) = ui.hit(fid, fps_box);
    if fclick {
        s.ov_fps = !s.ov_fps;
        if s.ov_fps {
            crate::fps::start();
        } else {
            crate::fps::stop();
        }
    }
    let fps_val = if s.ov_fps {
        crate::fps::current().map_or("--".to_owned(), |f| f.to_string())
    } else {
        "OFF".to_owned()
    };
    ui.c.fill(
        fps_box,
        6.0,
        if s.ov_fps {
            p.accent.alpha(0.18)
        } else if fhover {
            p.raised.alpha(0.85)
        } else {
            p.raised.alpha(0.55)
        },
    );
    if s.ov_fps {
        ui.c.border(fps_box, 6.0, 1.0, p.accent.alpha(0.75));
    }
    ui.c.text(
        rect(fps_box.x, fps_box.y + 3.0, fps_box.w, 13.0),
        "FPS",
        Style::new(9.5, if s.ov_fps { p.accent } else { p.muted })
            .center()
            .bold(),
    );
    ui.c.text(
        rect(fps_box.x, fps_box.y + 16.0, fps_box.w, 15.0),
        &fps_val,
        Style::new(
            if s.ov_fps { 10.5 } else { 9.5 },
            if s.ov_fps { p.text } else { p.muted },
        )
        .figures()
        .center()
        .bold(),
    );

    // Bottom row: Fan RPM on left + Auto | MAX | Prog on right.
    let by = h - 31.0;
    let fan_txt = if snap.rpm[0] == 0 && snap.rpm[1] == 0 {
        "Idle".into()
    } else {
        format!("{} / {} rpm", rpm(snap.rpm[0]), rpm(snap.rpm[1]))
    };
    ui.c.text(
        rect(12.0, by, 92.0, 24.0),
        &fan_txt,
        Style::new(10.0, p.text).figures(),
    );
    let fan_sel = match snap.control {
        Control::Auto(_) => Some(0),
        Control::Max => Some(1),
        Control::Program(_) => Some(2),
        _ => None,
    };
    let fbox = rect(104.0, by, cw - 104.0, 24.0);
    if let Some(i) = ui.segmented("ov-fan", fbox, &["Auto", "MAX", "Prog"], fan_sel) {
        match i {
            0 => s.control(Control::Auto(MODE_PERFORMANCE)),
            1 => s.control(Control::Max),
            _ => match s.cfg.programs.get(s.program).or(s.cfg.programs.first()) {
                Some(pr) => {
                    let name = pr.name.clone();
                    s.control(Control::Program(name));
                }
                None => new_program(s),
            },
        }
    }

    // Right vertical rail: GPU power (Base / High / Max).
    let rail = rect(rail_x, 36.0, rail_w, h - 44.0);
    ui.c.fill(rail, 7.0, p.raised.alpha(0.75));
    let gpu_sel = GPU_LEVELS.iter().position(|l| Some(*l) == snap.gpu_power);
    let labels = ["Base", "High", "Max"];
    let bh = (rail.h - 6.0) / 3.0;
    for (i, label) in labels.iter().enumerate() {
        let br = rect(rail.x + 3.0, rail.y + 3.0 + i as f32 * bh, rail.w - 6.0, bh).inset(0.0, 1.5);
        let wid = id("ov-gpu-v", i);
        let (hover, clicked) = ui.hit(wid, br);
        let active = gpu_sel == Some(i);
        if active {
            ui.c.fill(br, 5.0, p.accent);
        } else if hover {
            ui.c.fill(br, 5.0, p.text.alpha(0.10));
        }
        let tc = if active { rgb(0x0D0F14) } else { p.muted };
        ui.c.text(br, label, Style::new(10.0, tc).center().bold());
        if clicked {
            s.gpu_power(GPU_LEVELS[i]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trip() {
        for c in [
            [255, 136, 0],
            [0, 0, 0],
            [255, 255, 255],
            [15, 132, 250],
            [1, 2, 3],
            [255, 0, 1],
        ] {
            assert_eq!(to_rgb(to_hsv(c)), c);
        }
    }
    #[test]
    fn rpm_text() {
        assert_eq!(rpm(2847), "2 850");
        assert_eq!(rpm(999), "1 000");
        assert_eq!(rpm(0), "0");
    }
}
