//! Window management: a hidden host window that lives as long as the program,
//! and the main window and tray panel, which exist only while they are open.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Power::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCSTR, PCWSTR, w};

use super::core::*;
use super::gfx::{Canvas, Rect};
use super::pages::{self, Page};
use super::select::Select;
use super::tray::{self, Tray, Widget};
use super::{set_language, t, turkish};
use crate::bios::{self, Colors, ComGuard};
use crate::config::*;
use crate::engine::{Cmd, Control, Engine, Link, Snapshot, lock};
use crate::{import, os};

pub const HOST_CLASS: PCWSTR = w!("OpenOmenHubHost");
const WINDOW_CLASS: PCWSTR = w!("OpenOmenHubWindow");

const WM_ENGINE: u32 = WM_APP + 1;
pub const WM_TRAY: u32 = WM_APP + 2;
const WM_OMEN_KEY: u32 = WM_APP + 3;
const WM_PAWNIO_DONE: u32 = WM_APP + 4;
/// Posted to the host to bring up the window, also by a second instance.
pub const WM_SHOW: u32 = WM_APP + 5;
const WM_CLOSE_PANEL: u32 = WM_APP + 6;
/// The taskbar readout should move.
const WM_PLACE: u32 = WM_APP + 7;

const TIMER_FRAME: usize = 1;
const TIMER_TRIM: usize = 2;
const TIMER_FLASH: usize = 3;

const MAIN: isize = 1;
const PANEL: isize = 2;
const OVERLAY: isize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    DefaultProgram,
    BatteryProgram,
    StartupGpu,
    Theme,
    KeyAction,
}

/// Anything a page wants done that must not happen in the middle of a frame.
#[derive(Debug)]
pub enum Act {
    Cmd(Cmd),
    Save,
    OpenMain,
    RefreshRate(u32),
    DisplayOff,
    ReloadColor,
    GpuMode(bool),
    Autostart(bool),
    InstallPawnIo,
    ImportOmenMon,
    RetireOmenMon,
    DeleteProgram(usize),
    DeletePreset(usize),
    OpenConfig,
    Quit,
}

/// What the pages read and edit.
pub struct State {
    pub cfg: Config,
    pub snap: Snapshot,
    pub acts: Vec<Act>,
    pub page: Page,
    pub notice: Option<(String, bool)>,
    /// The drop-down list that is open, if any.
    pub select: Option<Select>,
    /// A change the engine has not confirmed yet, to avoid flicker.
    pending: Option<(Instant, Control)>,
    pending_gpu: Option<(Instant, GpuLevel)>,

    pub scroll: f32,
    pub content: f32,

    /// Selected program, curve point and fan in the editor.
    pub program: usize,
    pub point: Option<usize>,
    pub fan: usize,
    pub edit_name: Option<String>,
    pub manual: [u8; 2],

    /// Keyboard colours being edited; `zone` is `None` for all of them.
    pub colors: Option<Colors>,
    pub zone: Option<usize>,
    pub hsv: Option<[f32; 3]>,
    pub hex: Option<String>,
    pub kbd_advanced: bool,
    pub ov_fps: bool,
    pub preset_name: String,

    pub rates: Vec<u32>,
    pub rate: u32,
    pub autostart: bool,
    pub advanced_optimus: bool,
    pub omenmon_file: Option<PathBuf>,
    pub omenmon_running: bool,
    pub busy: bool,
    /// What full speed was switched on from.
    before_max: Option<Control>,
}

impl State {
    pub fn control(&mut self, c: Control) {
        self.snap.control = c.clone();
        self.pending = Some((Instant::now(), c.clone()));
        self.acts.push(Act::Cmd(Cmd::Control(c)));
    }
    pub fn gpu_power(&mut self, l: GpuLevel) {
        self.snap.gpu_power = Some(l);
        self.pending_gpu = Some((Instant::now(), l));
        self.acts.push(Act::Cmd(Cmd::GpuPower(l)));
    }
    /// Moves through automatic, every program and full speed.
    pub fn step_cooling(&mut self, by: isize) {
        let mut all = vec![Control::Auto(MODE_PERFORMANCE)];
        all.extend(
            self.cfg
                .programs
                .iter()
                .map(|p| Control::Program(p.name.clone())),
        );
        all.push(Control::Max);
        let same = |c: &Control| match (c, &self.snap.control) {
            (Control::Auto(_), Control::Auto(_)) => true,
            (a, b) => a == b,
        };
        let at = all.iter().position(same).unwrap_or(0) as isize;
        let next = (at + by).rem_euclid(all.len() as isize) as usize;
        self.control(all.swap_remove(next));
    }
    pub fn toggle_max(&mut self) {
        let c = match self.snap.control {
            Control::Max => self
                .before_max
                .take()
                .unwrap_or(Control::Auto(MODE_PERFORMANCE)),
            _ => {
                self.before_max = Some(self.snap.control.clone());
                Control::Max
            }
        };
        self.control(c);
    }
    pub fn save(&mut self) {
        if !self.acts.iter().any(|a| matches!(a, Act::Save)) {
            self.acts.insert(0, Act::Save);
        }
    }
    pub fn menu(&mut self, k: MenuKind, r: Rect) {
        self.select = Some(Select::new(k, r));
    }
    pub fn rename_program(&mut self, i: usize, name: String) {
        let old = std::mem::replace(&mut self.cfg.programs[i].name, name.clone());
        for n in [&mut self.cfg.default_program, &mut self.cfg.battery_program] {
            if *n == old {
                *n = name.clone();
            }
        }
        self.edit_name = None;
        self.save();
        if self.snap.control == Control::Program(old) {
            self.control(Control::Program(name));
        }
    }
    /// High and low refresh rates to toggle between.
    pub fn rate_pair(&self) -> (u32, u32) {
        let has = |r: u32| self.rates.contains(&r).then_some(r);
        let hi = has(self.cfg.refresh_high)
            .or(self.rates.last().copied())
            .unwrap_or(self.rate);
        let lo = has(self.cfg.refresh_low)
            .or(self.rates.first().copied())
            .unwrap_or(self.rate);
        (hi, lo)
    }

    fn refresh(&mut self, snap: Snapshot) {
        let new_error = snap.errors != self.snap.errors;
        self.snap = snap;
        if new_error && let Some(e) = &self.snap.error {
            self.notice = Some((translate_error(e), true));
            self.pending = None;
        }
        match &self.pending {
            Some((at, c)) if at.elapsed() < Duration::from_secs(3) && *c != self.snap.control => {
                self.snap.control = c.clone();
            }
            _ => self.pending = None,
        }
        match self.pending_gpu {
            Some((at, l)) if at.elapsed() < Duration::from_secs(2) => {
                self.snap.gpu_power = Some(l);
            }
            _ => self.pending_gpu = None,
        }
        if self.colors == self.snap.colors {
            self.colors = None;
        }
    }
}

fn translate_error(e: &str) -> String {
    match e {
        "temperature sensors stopped responding" => t(
            "Sıcaklık sensörleri yanıt vermiyor; otomatik denetime dönüldü",
            "The temperature sensors stopped responding; back to automatic control",
        )
        .into(),
        "too hot for stopped fans, back to automatic" => t(
            "Bilgisayar ısındı; fanlar yeniden açıldı",
            "The laptop got hot; the fans are running again",
        )
        .into(),
        "too hot for this fan speed, back to automatic" => t(
            "Bu fan hızı yetmedi; otomatik denetime dönüldü",
            "This fan speed was not enough; back to automatic control",
        )
        .into(),
        e => format!("{}: {e}", t("İşlem tamamlanamadı", "That did not work")),
    }
}

struct Window {
    hwnd: HWND,
    ui: Option<Ui>,
}

pub struct App {
    s: State,
    engine: Engine,
    host: HWND,
    demo: bool,
    tray: Tray,
    widget: Option<Widget>,
    main: Option<Window>,
    panel: Option<Window>,
    overlay: Option<Window>,
    overlay_pos: Option<(i32, i32)>,
    panel_closed: Option<Instant>,
    visible: bool,
    mux_watched: bool,
    rival_checked: Instant,
    hotkeys: bool,
    _resume: Option<HPOWERNOTIFY>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}
/// Runs `f` with the application, unless it is already in use further up the
/// stack (some Win32 calls dispatch messages from within).
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Host window for use from other threads.
static HOST: AtomicIsize = AtomicIsize::new(0);
fn post(msg: u32, wp: usize) {
    let h = HWND(HOST.load(Ordering::Relaxed) as *mut _);
    if !h.is_invalid() {
        unsafe {
            let _ = PostMessageW(Some(h), msg, WPARAM(wp), LPARAM(0));
        }
    }
}

pub struct Options {
    pub demo: bool,
    pub background: bool,
    pub page: Option<Page>,
    pub panel: bool,
    /// Overrides the configured language for this run.
    pub language: Option<String>,
}

pub fn run(o: Options) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let icon = LoadIconW(Some(instance.into()), PCWSTR(1 as *const u16)).unwrap_or_default();
        let mut class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_proc),
            hInstance: instance.into(),
            lpszClassName: HOST_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);
        class.lpfnWndProc = Some(window_proc);
        class.lpszClassName = WINDOW_CLASS;
        class.style = CS_DBLCLKS;
        class.hIcon = icon;
        class.hIconSm = icon;
        RegisterClassExW(&class);
        Widget::register(instance.into());
        tray::watch_taskbar(|| post(WM_PLACE, 0));

        let host = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            HOST_CLASS,
            w!("Open Omen Hub"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        HOST.store(host.0 as isize, Ordering::Relaxed);
        // Open Omen Hub runs elevated; let Explorer and a plain second instance in.
        for m in [taskbar_created(), WM_TRAY, WM_SHOW] {
            let _ = ChangeWindowMessageFilterEx(host, m, MSGFLT_ALLOW, None);
        }

        let (mut cfg, first) = if o.demo {
            (Config::default(), false)
        } else {
            Config::load()
        };
        if o.demo {
            cfg.notifications = false;
        }
        if let Some(l) = o.language {
            cfg.language = l;
        }
        apply_language(&cfg);
        let engine = Engine::start(cfg.clone(), o.demo, || post(WM_ENGINE, 0));
        let resume =
            RegisterSuspendResumeNotification(HANDLE(host.0), DEVICE_NOTIFY_WINDOW_HANDLE).ok();

        let s = State {
            snap: Snapshot::default(),
            acts: Vec::new(),
            page: o.page.unwrap_or(Page::Overview),
            notice: None,
            select: None,
            pending: None,
            pending_gpu: None,
            scroll: 0.0,
            content: 0.0,
            program: 0,
            point: None,
            fan: 0,
            edit_name: None,
            manual: [30, 30],
            colors: None,
            zone: None,
            hsv: None,
            hex: None,
            kbd_advanced: false,
            ov_fps: false,
            preset_name: String::new(),
            rates: Vec::new(),
            rate: 0,
            autostart: false,
            advanced_optimus: false,
            omenmon_file: None,
            omenmon_running: false,
            busy: false,
            before_max: None,
            cfg,
        };
        let app = App {
            s,
            engine,
            host,
            demo: o.demo,
            tray: Tray::new(host, icon),
            widget: None,
            main: None,
            panel: None,
            overlay: None,
            overlay_pos: None,
            panel_closed: None,
            visible: false,
            mux_watched: false,
            rival_checked: Instant::now(),
            hotkeys: false,
            _resume: resume,
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with(|a| {
            a.tray.add();
            a.apply_prefs();
        });
        dark_menus();
        std::thread::spawn(|| {
            // Explorer lists a new icon a moment after it was added.
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(500));
                if os::pin_tray_icon() {
                    break;
                }
            }
        });

        if !o.demo {
            std::thread::Builder::new()
                .name("omen-key".into())
                .stack_size(256 * 1024)
                .spawn(|| {
                    let _com = ComGuard::new();
                    let _ = bios::watch_omen_key(|| {
                        post(WM_OMEN_KEY, 0);
                        true
                    });
                })
                .ok();
        }
        // Starting up takes far more memory than sitting there.
        SetTimer(Some(host), TIMER_TRIM, 6000, None);
        if o.panel {
            toggle_panel();
        } else if !o.background {
            open_main();
        }
        if first {
            with(|a| {
                if a.s.omenmon_file.is_some() {
                    let m = t(
                        "OmenMon ayarların bulundu. Ayarlar sayfasının altından içe aktarabilirsin.",
                        "Your OmenMon settings were found. Import them at the bottom of Settings.",
                    );
                    a.s.notice = Some((m.into(), false));
                }
                let _ = a.s.cfg.save();
            });
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Take the application out first: dropping it destroys windows.
        let app = APP.with(|a| a.borrow_mut().take());
        if let Some(mut a) = app {
            a.tray.remove();
            a.engine.stop();
        }
        Ok(())
    }
}

fn apply_language(c: &Config) {
    set_language(&c.language);
}

fn taskbar_created() -> u32 {
    use std::sync::OnceLock;
    static M: OnceLock<u32> = OnceLock::new();
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

/// Lets the native menus follow the Windows dark mode setting.
fn dark_menus() {
    unsafe {
        if let Ok(ux) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) {
            // SetPreferredAppMode(AllowDark) and FlushMenuThemes; by ordinal only.
            if let Some(f) = GetProcAddress(ux, PCSTR(135 as *const u8)) {
                let f: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                f(1);
            }
            if let Some(f) = GetProcAddress(ux, PCSTR(136 as *const u8)) {
                let f: unsafe extern "system" fn() = std::mem::transmute(f);
                f();
            }
        }
    }
}

/// Runs COM work on a thread of its own, so this one needs no apartment.
fn com<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Option<R> {
    std::thread::spawn(|| {
        let _com = ComGuard::new();
        f()
    })
    .join()
    .ok()
}

impl App {
    fn window(&mut self, kind: isize) -> Option<&mut Window> {
        match kind {
            MAIN => self.main.as_mut(),
            OVERLAY => self.overlay.as_mut(),
            _ => self.panel.as_mut(),
        }
    }

    /// Draws a frame, feeding it the input collected so far.
    fn frame(&mut self, kind: isize) -> Vec<Act> {
        let palette = Palette::pick(self.s.cfg.theme);
        let Some(win) = self.window(kind) else {
            return Vec::new();
        };
        let hwnd = win.hwnd;
        let (mut r, dpi) = (RECT::default(), unsafe { GetDpiForWindow(hwnd) } as f32);
        unsafe {
            let _ = GetClientRect(hwnd, &mut r);
        }
        let (w, h) = (r.right as u32, r.bottom as u32);
        if w == 0 || h == 0 {
            return Vec::new();
        }
        let mut ui = match win.ui.take() {
            Some(mut ui) => {
                if ui.c.resize(w, h, dpi).is_err() {
                    return Vec::new();
                }
                ui
            }
            None => match Canvas::new(hwnd, w, h, dpi) {
                Ok(c) => Ui::new(c, palette),
                Err(_) => return Vec::new(),
            },
        };
        ui.p = palette;
        ui.begin();
        if kind == MAIN {
            pages::main_window(&mut ui, &mut self.s);
        } else if kind == OVERLAY {
            pages::overlay(&mut ui, &mut self.s);
        } else {
            pages::panel(&mut ui, &mut self.s);
        }
        let ok = ui.end().is_ok();
        let animating = ui.animating;
        if let Some(win) = self.window(kind) {
            // A lost target is simply rebuilt on the next frame.
            win.ui = ok.then_some(ui);
            unsafe {
                if animating || !ok {
                    SetTimer(Some(hwnd), TIMER_FRAME, 15, None);
                } else {
                    let _ = KillTimer(Some(hwnd), TIMER_FRAME);
                }
            }
        }
        std::mem::take(&mut self.s.acts)
    }

    fn invalidate(&self) {
        for w in [&self.main, &self.panel, &self.overlay]
            .into_iter()
            .flatten()
        {
            unsafe {
                let _ = InvalidateRect(Some(w.hwnd), None, false);
            }
        }
    }

    /// Tells the engine whether anyone is looking.
    fn update_visible(&mut self) {
        let main = self
            .main
            .as_ref()
            .is_some_and(|w| unsafe { !IsIconic(w.hwnd).as_bool() });
        let v = main || self.panel.is_some() || self.overlay.is_some();
        if v != self.visible {
            self.visible = v;
            self.engine.send(Cmd::Visible(v));
            unsafe {
                if v {
                    let _ = KillTimer(Some(self.host), TIMER_TRIM);
                } else {
                    SetTimer(Some(self.host), TIMER_TRIM, 1500, None);
                }
            }
        }
    }

    /// Looks up things that may have changed while no window was open.
    fn refresh_system(&mut self) {
        self.s.rates = os::refresh_rates();
        self.s.rate = os::refresh_rate();
        if self.demo {
            return;
        }
        self.s.advanced_optimus = os::has_advanced_optimus();
        self.s.omenmon_running = os::omenmon_running();
        if let Some((a, f)) = com(|| (os::autostart_enabled(), import::locate())) {
            self.s.autostart = a;
            self.s.omenmon_file = f;
        }
    }

    /// Applies preferences that live outside of the pages.
    fn apply_prefs(&mut self) {
        apply_language(&self.s.cfg);
        match (self.s.cfg.taskbar_widget, &self.widget) {
            (true, None) => self.widget = Widget::new(),
            (false, Some(_)) => self.widget = None,
            _ => {}
        }
        if self.s.cfg.hotkeys != self.hotkeys {
            self.hotkeys = self.s.cfg.hotkeys;
            for (i, key) in [VK_F8, VK_F9, VK_F10].into_iter().enumerate() {
                let i = i as i32 + 1;
                unsafe {
                    if self.hotkeys {
                        let m = MOD_WIN | MOD_NOREPEAT;
                        let _ = RegisterHotKey(Some(self.host), i, m, key.0 as u32);
                    } else {
                        let _ = UnregisterHotKey(Some(self.host), i);
                    }
                }
            }
            unsafe {
                if self.hotkeys {
                    let _ = RegisterHotKey(
                        Some(self.host),
                        4,
                        MOD_SHIFT | MOD_NOREPEAT,
                        VK_F2.0 as u32,
                    );
                } else {
                    let _ = UnregisterHotKey(Some(self.host), 4);
                }
            }
        }
        self.update_tray();
        if let Some(w) = &self.main {
            style_window(w.hwnd, self.s.cfg.theme);
            let z = if self.s.cfg.stay_on_top {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            unsafe {
                let f = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
                let _ = SetWindowPos(w.hwnd, Some(z), 0, 0, 0, 0, f);
            }
        }
        if self.s.cfg.optimus_fix && !self.mux_watched && !self.demo && os::has_advanced_optimus() {
            self.mux_watched = true;
            std::thread::spawn(|| {
                os::watch_mux(|| {
                    // The user may have switched the option off meanwhile.
                    if Config::load().0.optimus_fix {
                        os::fix_optimus_colors();
                    }
                })
            });
        }
    }

    fn update_tray(&mut self) {
        self.tray.update(&self.s.cfg, &self.s.snap);
        if let Some(w) = &mut self.widget {
            w.update(&self.s.snap);
        }
    }

    fn on_engine(&mut self) {
        let snap = lock(&self.engine.state).clone();
        let before = self.s.snap.errors;
        self.s.refresh(snap);
        if self.visible && !self.demo && self.rival_checked.elapsed() > Duration::from_secs(5) {
            self.rival_checked = Instant::now();
            self.s.omenmon_running = os::omenmon_running();
        }
        if self.s.snap.errors != before
            && self.main.is_none()
            && self.s.cfg.notifications
            && let Some((m, _)) = &self.s.notice
        {
            self.tray.balloon(m);
        }
        self.update_tray();
        self.invalidate();
    }
}

/// Screen rectangle of the tray panel, whose height depends on the hardware.
fn panel_rect(s: &State) -> RECT {
    let (work, k) = monitor_at(POINT::default());
    let (w, h) = (
        (pages::PANEL_WIDTH * k) as i32,
        (pages::panel_height(s) * k) as i32,
    );
    let gap = (12.0 * k) as i32;
    let (right, bottom) = (work.right - gap, work.bottom - gap);
    RECT {
        left: right - w,
        top: bottom - h,
        right,
        bottom,
    }
}

// --- Actions --------------------------------------------------------------------

fn perform(acts: Vec<Act>) {
    for a in acts {
        perform_one(a);
    }
    with(|a| a.invalidate());
}

fn notice(msg: &str, bad: bool) {
    with(|a| a.s.notice = Some((msg.to_owned(), bad)));
}

fn confirm(text: &str) -> bool {
    let owner = with(|a| a.main.as_ref().map(|w| w.hwnd)).flatten();
    let r = unsafe {
        MessageBoxW(
            owner,
            &HSTRING::from(text),
            w!("Open Omen Hub"),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        )
    };
    r == IDYES
}

fn perform_one(act: Act) {
    match act {
        Act::Cmd(c) => {
            with(|a| a.engine.send(c));
        }
        Act::Save => {
            with(|a| {
                a.engine.send(Cmd::Config(Box::new(a.s.cfg.clone())));
                if !a.demo
                    && let Err(e) = a.s.cfg.save()
                {
                    let m = t("Ayarlar kaydedilemedi", "Could not save the settings");
                    a.s.notice = Some((format!("{m}: {e}"), true));
                }
                a.apply_prefs();
            });
        }
        Act::OpenMain => open_main(),
        Act::RefreshRate(hz) => {
            let ok = os::set_refresh_rate(hz);
            with(|a| a.s.rate = os::refresh_rate());
            if !ok {
                notice(
                    t(
                        "Yenileme hızı değiştirilemedi",
                        "Could not change the refresh rate",
                    ),
                    true,
                );
            }
        }
        Act::DisplayOff => {
            with(|a| os::display_off(a.host));
        }
        Act::ReloadColor => {
            os::reload_color_profile();
            notice(
                t("Renk profili yenilendi", "Colour profile reloaded"),
                false,
            );
        }
        Act::GpuMode(discrete) => {
            let q = t(
                "Grafik modu değiştirilip bilgisayar yeniden başlatılsın mı? Açık işlerini önce kaydet.",
                "Change the graphics mode and restart the computer? Save your work first.",
            );
            if confirm(q) {
                let demo = with(|a| {
                    a.engine.send(Cmd::GpuMode(discrete));
                    a.demo
                });
                if demo == Some(false) {
                    // Give the engine time to pass it on, and stop on failure.
                    std::thread::sleep(Duration::from_millis(1500));
                    let failed = with(|a| {
                        let before = a.s.snap.errors;
                        a.on_engine();
                        a.s.snap.errors != before
                    });
                    if failed == Some(false) {
                        os::restart_windows();
                    }
                }
            }
        }
        Act::Autostart(on) => {
            if with(|a| a.demo) == Some(true) {
                with(|a| a.s.autostart = on);
                return;
            }
            match com(move || os::set_autostart(on)) {
                Some(Ok(())) => {
                    with(|a| a.s.autostart = on);
                }
                Some(Err(e)) => notice(&e, true),
                None => {}
            }
        }
        Act::InstallPawnIo => install_pawnio(),
        Act::ImportOmenMon => {
            let r = with(|a| {
                let f = a.s.omenmon_file.clone().ok_or_else(String::new)?;
                let xml = std::fs::read_to_string(f).map_err(|e| e.to_string())?;
                import::omenmon(&xml, &mut a.s.cfg)
            });
            match r {
                Some(Ok((programs, presets))) => {
                    perform_one(Act::Save);
                    let m = if turkish() {
                        format!("{programs} fan programı ve {presets} renk ayarı alındı")
                    } else {
                        format!("Imported {programs} fan programs and {presets} colour presets")
                    };
                    notice(&m, false);
                }
                Some(Err(e)) => {
                    let m = t("OmenMon.xml okunamadı", "Could not read OmenMon.xml");
                    notice(&format!("{m}: {e}"), true);
                }
                None => {}
            }
        }
        Act::RetireOmenMon => {
            com(os::retire_omenmon);
            let running = os::omenmon_running();
            with(|a| {
                a.s.omenmon_running = running;
                // OmenMon's EC driver goes away with it.
                a.engine.send(Cmd::Reconnect);
            });
            if running {
                notice(
                    t("OmenMon kapatılamadı", "OmenMon could not be closed"),
                    true,
                );
            } else {
                let m = t(
                    "OmenMon kapatıldı ve otomatik başlatması devre dışı bırakıldı",
                    "OmenMon was closed and will no longer start with Windows",
                );
                notice(m, false);
            }
        }
        Act::DeleteProgram(i) => {
            let name = with(|a| a.s.cfg.programs.get(i).map(|p| p.name.clone())).flatten();
            let Some(name) = name else { return };
            let q = if turkish() {
                format!("\"{name}\" fan programı silinsin mi?")
            } else {
                format!("Delete the fan program \"{name}\"?")
            };
            if confirm(&q) {
                with(|a| {
                    a.s.cfg.programs.remove(i);
                    if a.s.cfg.default_program == name {
                        let first = a.s.cfg.programs.first();
                        a.s.cfg.default_program = first.map(|p| p.name.clone()).unwrap_or_default();
                    }
                    if a.s.cfg.battery_program == name {
                        a.s.cfg.battery_program.clear();
                    }
                    a.s.program = 0;
                    a.s.point = None;
                    a.s.edit_name = None;
                });
                perform_one(Act::Save);
            }
        }
        Act::DeletePreset(i) => {
            let name = with(|a| a.s.cfg.presets.get(i).map(|p| p.name.clone())).flatten();
            let Some(name) = name else { return };
            let q = if turkish() {
                format!("\"{name}\" renk ayarı silinsin mi?")
            } else {
                format!("Delete the colour preset \"{name}\"?")
            };
            if confirm(&q) {
                with(|a| {
                    a.s.cfg.presets.remove(i);
                });
                perform_one(Act::Save);
            }
        }
        Act::OpenConfig => {
            let p = Config::path();
            os::shell_run("", "notepad.exe", &format!("\"{}\"", p.display()), true);
        }
        Act::Quit => quit(),
    }
}

fn quit() {
    close(OVERLAY);
    close(PANEL);
    close(MAIN);
    unsafe { PostQuitMessage(0) }
}

fn install_pawnio() {
    with(|a| a.s.busy = true);
    std::thread::spawn(|| {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        let done = std::process::Command::new("winget")
            .args([
                "install",
                "--id",
                "namazso.PawnIO",
                "-e",
                "--silent",
                "--source",
                "winget",
            ])
            .args(["--accept-package-agreements", "--accept-source-agreements"])
            .creation_flags(NO_WINDOW)
            .status();
        if done.is_err() {
            // No winget here: the download page is the next best thing.
            os::shell_run("", "https://pawnio.eu", "", true);
        }
        post(WM_PAWNIO_DONE, crate::ec::pawnio_installed() as usize);
    });
}

// --- Menus ------------------------------------------------------------------------

/// Switches the cooling without any window, and shows briefly what to.
pub fn quick_switch(f: impl FnOnce(&mut State)) {
    let acts = with(|a| {
        if a.s.snap.link != Link::Ready {
            return Vec::new();
        }
        f(&mut a.s);
        let label = pages::control_short(&a.s.snap.control);
        if a.widget.as_mut().is_some_and(|w| w.flash(&label)) {
            unsafe { SetTimer(Some(a.host), TIMER_FLASH, 1600, None) };
        } else if !a.visible && a.s.cfg.notifications {
            a.tray.balloon(&label);
        }
        a.tray.update(&a.s.cfg, &a.s.snap);
        std::mem::take(&mut a.s.acts)
    });
    perform(acts.unwrap_or_default());
}

pub fn redraw_widget() {
    with(|a| {
        if let Some(w) = &mut a.widget {
            w.update(&a.s.snap);
        }
    });
}

/// Right-click menu of the tray icon and the taskbar widget.
pub fn tray_menu(at: POINT) {
    enum Item {
        Act(Act),
        Control(Control),
    }
    let Some((host, snap, cfg, rates, rate)) = with(|a| {
        a.s.rates = os::refresh_rates();
        a.s.rate = os::refresh_rate();
        (
            a.host,
            a.s.snap.clone(),
            a.s.cfg.clone(),
            a.s.rate_pair(),
            a.s.rate,
        )
    }) else {
        return;
    };
    let mut items: Vec<Item> = Vec::new();
    let choice = unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let mut add = |m: HMENU, text: &str, on: bool, item: Item| {
            items.push(item);
            let check = if on { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(m, MF_STRING | check, items.len(), &HSTRING::from(text));
        };
        let line = |m: HMENU| {
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        };
        add(
            m,
            t("Open Omen Hub", "Open Omen Hub"),
            false,
            Item::Act(Act::OpenMain),
        );
        let _ = SetMenuDefaultItem(m, 1, 0);
        line(m);
        if snap.link == Link::Ready {
            for p in &cfg.programs {
                let c = Control::Program(p.name.clone());
                add(m, &p.name, snap.control == c, Item::Control(c));
            }
            line(m);
            let c = Control::Auto(MODE_PERFORMANCE);
            let text = pages::control_label(&c);
            add(m, &text, snap.control == c, Item::Control(c));
            let text = pages::control_label(&Control::Max);
            add(
                m,
                &text,
                snap.control == Control::Max,
                Item::Control(Control::Max),
            );
            line(m);
            if snap.info.as_ref().is_some_and(|i| i.gpu_power)
                && let Ok(sub) = CreatePopupMenu()
            {
                for (i, l) in pages::gpu_labels().iter().enumerate() {
                    let g = pages::GPU_LEVELS[i];
                    let on = snap.gpu_power == Some(g);
                    add(sub, l, on, Item::Act(Act::Cmd(Cmd::GpuPower(g))));
                }
                let text = HSTRING::from(t("GPU gücü", "GPU power"));
                let _ = AppendMenuW(m, MF_POPUP, sub.0 as usize, &text);
            }
        }
        if rates.0 != rates.1 {
            let to = if rate == rates.0 { rates.1 } else { rates.0 };
            let text = format!("{} {to} Hz", t("Ekranı şuna al:", "Switch display to"));
            add(m, &text, false, Item::Act(Act::RefreshRate(to)));
        }
        add(
            m,
            t("Ekranı kapat", "Turn display off"),
            false,
            Item::Act(Act::DisplayOff),
        );
        line(m);
        add(m, t("Çıkış", "Quit"), false, Item::Act(Act::Quit));

        // Without this the menu would not close on a click elsewhere.
        let _ = SetForegroundWindow(host);
        let flags = TPM_RETURNCMD | TPM_RIGHTALIGN | TPM_BOTTOMALIGN;
        let r = TrackPopupMenu(m, flags, at.x, at.y, None, host, None);
        let _ = PostMessageW(Some(host), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        r.0 as usize
    };
    let Some(i) = choice.checked_sub(1).filter(|i| *i < items.len()) else {
        return;
    };
    match items.swap_remove(i) {
        Item::Act(a) => perform(vec![a]),
        Item::Control(c) => {
            let acts = with(|a| {
                a.s.control(c);
                std::mem::take(&mut a.s.acts)
            });
            perform(acts.unwrap_or_default());
        }
    }
}

// --- Windows ----------------------------------------------------------------------

fn style_window(hwnd: HWND, theme: Theme) {
    let p = Palette::pick(theme);
    let dark = BOOL(p.dark as i32);
    let c = p.surface;
    let byte = |v: f32| (v * 255.0).round() as u32;
    let caption = COLORREF(byte(c.r) | byte(c.g) << 8 | byte(c.b) << 16);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            4,
        );
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, (&raw const caption).cast(), 4);
    }
}

fn create(kind: isize, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, r: RECT) -> Option<HWND> {
    unsafe {
        CreateWindowExW(
            ex,
            WINDOW_CLASS,
            w!("Open Omen Hub"),
            style,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            None,
            None,
            Some(GetModuleHandleW(None).ok()?.into()),
            Some(kind as *const _),
        )
        .ok()
    }
}

/// Work area and scale of the monitor at a point.
fn monitor_at(p: POINT) -> (RECT, f32) {
    unsafe {
        let m = MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY);
        let mut i = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(m, &mut i);
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        (i.rcWork, x as f32 / 96.0)
    }
}

pub fn open_main() {
    close(PANEL);
    if let Some(Some(h)) = with(|a| a.main.as_ref().map(|w| w.hwnd)) {
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    with(App::refresh_system);
    let (work, k) = monitor_at(POINT::default());
    let (ww, wh) = (work.right - work.left, work.bottom - work.top);
    let w = ((1020.0 * k) as i32).min(ww);
    let h = ((720.0 * k) as i32).min(wh);
    let (x, y) = (work.left + (ww - w) / 2, work.top + (wh - h) / 2);
    let r = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    let Some(hwnd) = create(MAIN, WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0), r) else {
        return;
    };
    with(|a| {
        style_window(hwnd, a.s.cfg.theme);
        a.main = Some(Window { hwnd, ui: None });
        a.update_visible();
    });
    unsafe {
        // Draw first, so that the window does not flash white.
        paint(MAIN);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        let top = with(|a| a.s.cfg.stay_on_top) == Some(true);
        if top {
            let f = SWP_NOMOVE | SWP_NOSIZE;
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, f);
        }
    }
}

pub fn toggle_panel() {
    // The click that closes the panel by taking the focus also lands here.
    let skip = with(|a| {
        a.panel.is_some()
            || a.panel_closed
                .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
    });
    if skip != Some(false) {
        return close(PANEL);
    }
    let Some(r) = with(|a| {
        a.s.rates = os::refresh_rates();
        a.s.rate = os::refresh_rate();
        panel_rect(&a.s)
    }) else {
        return;
    };
    let Some(hwnd) = create(PANEL, WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_TOPMOST, r) else {
        return;
    };
    with(|a| {
        style_window(hwnd, a.s.cfg.theme);
        a.panel = Some(Window { hwnd, ui: None });
        a.update_visible();
    });
    unsafe {
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            size_of_val(&round) as u32,
        );
        // Gives the borderless window the system shadow.
        let m = MARGINS {
            cyBottomHeight: 1,
            ..Default::default()
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
        paint(PANEL);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn toggle_overlay() {
    let open = with(|a| a.overlay.is_some()).unwrap_or(false);
    if open {
        return close(OVERLAY);
    }
    let k = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let (ox, oy) = with(|a| a.overlay_pos)
        .flatten()
        .unwrap_or(((18.0 * k) as i32, (18.0 * k) as i32));
    let r = RECT {
        left: ox,
        top: oy,
        right: ox + (304.0 * k) as i32,
        bottom: oy + (148.0 * k) as i32,
    };
    let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED;
    let Some(hwnd) = create(OVERLAY, WS_POPUP, ex, r) else {
        return;
    };
    with(|a| {
        a.overlay = Some(Window { hwnd, ui: None });
        a.update_visible();
    });
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 244, LWA_ALPHA);
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            size_of_val(&round) as u32,
        );
        paint(OVERLAY);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

fn close(kind: isize) {
    let hwnd = with(|a| {
        let w = match kind {
            MAIN => a.main.take(),
            OVERLAY => {
                if let Some(ov) = &a.overlay {
                    let mut rc = RECT::default();
                    if unsafe { GetWindowRect(ov.hwnd, &mut rc) }.is_ok() {
                        a.overlay_pos = Some((rc.left, rc.top));
                    }
                }
                a.s.ov_fps = false;
                crate::fps::stop();
                a.overlay.take()
            }
            _ => a.panel.take(),
        };
        if kind == PANEL && w.is_some() {
            a.panel_closed = Some(Instant::now());
        }
        a.update_visible();
        w.map(|w| w.hwnd)
    });
    if let Some(Some(h)) = hwnd {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

fn paint(kind: isize) {
    let acts = with(|a| a.frame(kind)).unwrap_or_default();
    if !acts.is_empty() {
        perform(acts);
    }
}

/// Records input with `f`. Draws at once if `now`, else with the next paint.
fn input(hwnd: HWND, kind: isize, now: bool, f: impl FnOnce(&mut Ui)) {
    with(|a| {
        if let Some(ui) = a.window(kind).and_then(|w| w.ui.as_mut()) {
            f(ui);
        }
    });
    if now {
        paint(kind);
    } else {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        let kind = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        let k = 96.0 / GetDpiForWindow(hwnd).max(96) as f32;
        let x = (lp.0 & 0xFFFF) as i16 as f32 * k;
        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 * k;
        match msg {
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                paint(kind);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_NCHITTEST if kind == OVERLAY => {
                let mut pt = POINT {
                    x: (lp.0 & 0xFFFF) as i16 as i32,
                    y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
                };
                let _ = ScreenToClient(hwnd, &mut pt);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                // Bottom 38 logical px (Auto | MAX | Prog), right 56 px below header (Base/High/Max),
                // and the FPS toggle box stay clickable; everywhere else drags the overlay smoothly.
                let btn_bottom = (38.0 / k) as i32;
                let btn_right = (56.0 / k) as i32;
                let header_h = (32.0 / k) as i32;
                let fps_hit = pt.x >= ((304.0 - 54.0 - 10.0 - 52.0) / k) as i32
                    && pt.x < rc.right - btn_right
                    && pt.y >= (74.0 / k) as i32
                    && pt.y <= (116.0 / k) as i32;
                if pt.y >= rc.bottom - btn_bottom
                    || (pt.x >= rc.right - btn_right && pt.y >= header_h)
                    || fps_hit
                {
                    return LRESULT(HTCLIENT as isize);
                }
                return LRESULT(HTCAPTION as isize);
            }
            WM_EXITSIZEMOVE if kind == OVERLAY => {
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    with(|a| a.overlay_pos = Some((rc.left, rc.top)));
                }
            }
            WM_TIMER if wp.0 == TIMER_FRAME => {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            WM_SIZE => {
                with(App::update_visible);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let f = SWP_NOZORDER | SWP_NOACTIVATE;
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, w, h, f);
            }
            WM_GETMINMAXINFO if kind == MAIN => {
                let i = &mut *(lp.0 as *mut MINMAXINFO);
                i.ptMinTrackSize = POINT { x: (920.0 / k) as i32, y: (670.0 / k) as i32 };
            }
            WM_MOUSEMOVE => {
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut t);
                let redraw = with(|a| {
                    // The curve editor reacts between its widgets as well.
                    let always = kind == MAIN
                        && a.s.page == Page::Overview
                        && matches!(a.s.snap.control, Control::Program(_));
                    let ui = a.window(kind)?.ui.as_mut()?;
                    let r = always || ui.hover_changed(x, y);
                    (ui.input.x, ui.input.y) = (x, y);
                    Some(r)
                });
                if redraw == Some(Some(true)) {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            0x02A3 /* WM_MOUSELEAVE */ => {
                input(hwnd, kind, false, |u| (u.input.x, u.input.y) = (-1.0, -1.0));
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                SetCapture(hwnd);
                input(hwnd, kind, true, |u| {
                    (u.input.x, u.input.y) = (x, y);
                    u.input.down = true;
                    u.input.pressed = true;
                    u.input.double = msg == WM_LBUTTONDBLCLK;
                });
            }
            WM_LBUTTONUP => {
                // Record the release first: giving up the capture resets `down`.
                input(hwnd, kind, false, |u| {
                    (u.input.x, u.input.y) = (x, y);
                    u.input.released = u.input.down;
                    u.input.down = false;
                });
                let _ = ReleaseCapture();
                paint(kind);
            }
            WM_CAPTURECHANGED => input(hwnd, kind, false, |u| u.input.down = false),
            WM_RBUTTONDOWN => input(hwnd, kind, true, |u| {
                (u.input.x, u.input.y) = (x, y);
                u.input.right = true;
            }),
            WM_MOUSEWHEEL => {
                let d = (wp.0 >> 16) as i16 as f32 / 120.0;
                input(hwnd, kind, true, |u| u.input.wheel = d);
            }
            WM_SETCURSOR if lp.0 & 0xFFFF == HTCLIENT as isize => {
                let c = with(|a| Some(a.window(kind)?.ui.as_ref()?.cursor)).flatten();
                let id = match c.unwrap_or_default() {
                    Cursor::Arrow => IDC_ARROW,
                    Cursor::Hand => IDC_HAND,
                    Cursor::Text => IDC_IBEAM,
                };
                SetCursor(LoadCursorW(None, id).ok());
                return LRESULT(1);
            }
            WM_KEYDOWN => {
                let key = match VIRTUAL_KEY(wp.0 as u16) {
                    VK_TAB if GetKeyState(VK_SHIFT.0 as i32) < 0 => Key::BackTab,
                    VK_TAB => Key::Tab,
                    VK_SPACE => Key::Activate,
                    VK_RETURN => Key::Enter,
                    VK_LEFT => Key::Left,
                    VK_RIGHT => Key::Right,
                    VK_UP => Key::Up,
                    VK_DOWN => Key::Down,
                    VK_DELETE => Key::Delete,
                    VK_BACK => Key::Back,
                    VK_ESCAPE => {
                        // First the open list, then the window.
                        if with(|a| a.s.select.take().is_some()) == Some(true) {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        } else {
                            close(kind);
                        }
                        return LRESULT(0);
                    }
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                };
                input(hwnd, kind, true, |u| u.input.key = Some(key));
            }
            // In the panel, 1, 2, 3... pick a cooling mode.
            WM_CHAR if kind == PANEL && (0x31..=0x35).contains(&wp.0) => {
                let acts = with(|a| {
                    pages::quick_pick(&mut a.s, wp.0 - 0x31);
                    std::mem::take(&mut a.s.acts)
                });
                perform(acts.unwrap_or_default());
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                    input(hwnd, kind, true, |u| u.input.text.push(c));
                }
            }
            WM_ACTIVATE if kind == PANEL && wp.0 & 0xFFFF == 0 => {
                // Not from in here: the window is still being deactivated.
                post(WM_CLOSE_PANEL, 0);
            }
            WM_CLOSE => close(kind),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

fn omen_key() {
    let Some((action, cmd, args, min)) = with(|a| {
        let c = &a.s.cfg;
        (
            c.key_action,
            c.key_command.clone(),
            c.key_args.clone(),
            c.key_minimized,
        )
    }) else {
        return;
    };
    match action {
        KeyAction::Panel => toggle_panel(),
        KeyAction::Window => {
            if with(|a| a.main.is_some()) == Some(true) {
                close(MAIN);
            } else {
                open_main();
            }
        }
        KeyAction::Cycle => {
            quick_switch(|s| s.step_cooling(1));
        }
        KeyAction::Command if !cmd.is_empty() => {
            os::shell_run("", &cmd, &args, !min);
        }
        _ => {}
    }
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ENGINE => {
                with(App::on_engine);
                // Opened before the hardware was known: adjust the height.
                let fit = with(|a| Some((a.panel.as_ref()?.hwnd, panel_rect(&a.s)))).flatten();
                if let Some((h, r)) = fit {
                    let mut now = RECT::default();
                    let _ = GetWindowRect(h, &mut now);
                    if now.bottom - now.top != r.bottom - r.top {
                        let f = SWP_NOZORDER | SWP_NOACTIVATE;
                        let (w, hh) = (r.right - r.left, r.bottom - r.top);
                        let _ = SetWindowPos(h, None, r.left, r.top, w, hh, f);
                    }
                }
            }
            WM_TRAY => {
                let at = POINT {
                    x: wp.0 as i16 as i32,
                    y: (wp.0 >> 16) as i16 as i32,
                };
                match (lp.0 & 0xFFFF) as u32 {
                    tray::SELECT | tray::KEY_SELECT => toggle_panel(),
                    WM_CONTEXTMENU => tray_menu(at),
                    tray::BALLOON_CLICK => open_main(),
                    _ => {}
                }
            }
            WM_OMEN_KEY => omen_key(),
            WM_SHOW => open_main(),
            WM_CLOSE_PANEL => close(PANEL),
            WM_PLACE => redraw_widget(),
            WM_PAWNIO_DONE => {
                let ok = wp.0 != 0;
                with(|a| {
                    a.s.busy = false;
                    a.engine.send(Cmd::Reconnect);
                });
                if ok {
                    notice(t("PawnIO kuruldu", "PawnIO is installed"), false);
                } else {
                    let m = t(
                        "PawnIO kurulamadı; pawnio.eu adresinden indirebilirsin",
                        "PawnIO could not be installed; get it from pawnio.eu",
                    );
                    notice(m, true);
                }
                with(|a| a.invalidate());
            }
            WM_TIMER if wp.0 == TIMER_TRIM => {
                let _ = KillTimer(Some(hwnd), TIMER_TRIM);
                os::trim_memory();
            }
            WM_TIMER if wp.0 == TIMER_FLASH => {
                let _ = KillTimer(Some(hwnd), TIMER_FLASH);
                redraw_widget();
            }
            WM_HOTKEY => match wp.0 {
                1 => quick_switch(State::toggle_max),
                2 => quick_switch(|s| s.step_cooling(1)),
                4 => toggle_overlay(),
                _ => toggle_panel(),
            },
            WM_POWERBROADCAST => {
                with(|a| match wp.0 as u32 {
                    PBT_APMSUSPEND => a.engine.send(Cmd::Suspend),
                    PBT_APMRESUMEAUTOMATIC => a.engine.send(Cmd::Resume),
                    PBT_APMPOWERSTATUSCHANGE => a.engine.send(Cmd::PowerChanged),
                    _ => {}
                });
                if wp.0 as u32 == PBT_APMSUSPEND {
                    // Windows allows about two seconds for this.
                    std::thread::sleep(Duration::from_millis(700));
                }
                return LRESULT(1);
            }
            WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
                with(|a| {
                    if msg == WM_DISPLAYCHANGE {
                        a.s.rate = os::refresh_rate();
                    }
                    a.apply_prefs();
                    a.invalidate();
                });
            }
            WM_ENDSESSION if wp.0 != 0 => {
                with(|a| a.engine.stop());
            }
            m if m == taskbar_created() => {
                with(|a| {
                    a.tray.add();
                    a.widget = None;
                    a.apply_prefs();
                });
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}
