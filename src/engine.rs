//! Owns the hardware on a thread of its own. The interface sends commands and
//! reads snapshots, so a slow BIOS call can never freeze a window.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::bios::{Colors, ComGuard};
use crate::config::{Config, GpuLevel, MODE_DEFAULT, MODE_PERFORMANCE, Point};
use crate::curve::{self, Lag};
use crate::hal::{Demo, Hal, Info, Laptop, Logged, gpu_level};
use crate::os::{self, Power};

/// Who decides how fast the fans spin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// The firmware, in the given performance mode.
    Auto(u8),
    /// One of the configured fan programs.
    Program(String),
    /// Constant levels, ×100 rpm.
    Manual([u8; 2]),
    Max,
    Off,
}

#[derive(Debug)]
pub enum Cmd {
    Control(Control),
    GpuPower(GpuLevel),
    /// Discrete GPU only (true) or hybrid; needs a reboot.
    GpuMode(bool),
    Backlight(bool),
    Colors(Colors),
    Config(Box<Config>),
    /// Whether a window is open, which calls for frequent, complete updates.
    Visible(bool),
    Suspend,
    Resume,
    PowerChanged,
    /// Look for an EC driver again.
    Reconnect,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Starting,
    Ready,
    /// No HP BIOS interface on this machine.
    Unsupported,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub link: Link,
    pub info: Option<Info>,
    pub control: Control,
    pub mode: Option<u8>,
    pub temps: Vec<Option<u8>>,
    pub cpu: Option<u8>,
    pub gpu: Option<u8>,
    /// Hottest sensor in use.
    pub hottest: Option<u8>,
    pub hottest_source: Option<String>,
    /// Levels the fans were told to run at, while Open Omen Hub is in control.
    pub target: Option<[u8; 2]>,
    pub rpm: [u16; 2],
    pub level: [u8; 2],
    pub countdown: Option<u8>,
    pub gpu_power: Option<GpuLevel>,
    pub discrete: bool,
    pub backlight: Option<bool>,
    /// The BIOS accepted a backlight change but did not carry it out.
    pub backlight_stuck: bool,
    pub colors: Option<Colors>,
    pub throttling: bool,
    pub adapter: u8,
    pub power: Power,
    pub cpu_load: Option<u8>,
    pub gpu_load: Option<u8>,
    pub cpu_watts: Option<f32>,
    pub gpu_watts: Option<f32>,
    /// Verified NVML GPU power limits `[default_w, enforced_w, max_w]`.
    pub gpu_power_limits: Option<[f32; 3]>,
    pub net_speed: Option<(f32, f32)>,
    pub mem_load: u8,
    pub mem_used: u64,
    pub mem_total: u64,
    /// CPU and GPU temperatures, oldest first.
    pub history: VecDeque<[u8; 2]>,
    /// Most recent problem and how often something failed so far.
    pub error: Option<String>,
    pub errors: u32,
}

pub const HISTORY: usize = 150;

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            link: Link::Starting,
            info: None,
            control: Control::Auto(MODE_DEFAULT),
            mode: None,
            temps: Vec::new(),
            cpu: None,
            gpu: None,
            hottest: None,
            hottest_source: None,
            target: None,
            rpm: [0; 2],
            level: [0; 2],
            countdown: None,
            gpu_power: None,
            discrete: false,
            backlight: None,
            backlight_stuck: false,
            colors: None,
            throttling: false,
            adapter: 0,
            power: Power::default(),
            cpu_load: None,
            gpu_load: None,
            cpu_watts: None,
            gpu_watts: None,
            gpu_power_limits: None,
            net_speed: None,
            mem_load: 0,
            mem_used: 0,
            mem_total: 0,
            history: VecDeque::new(),
            error: None,
            errors: 0,
        }
    }
}

pub type Shared = Arc<Mutex<Snapshot>>;
pub fn lock(s: &Shared) -> MutexGuard<'_, Snapshot> {
    s.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Engine {
    tx: Sender<Cmd>,
    pub state: Shared,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    /// `notify` runs on the engine thread whenever the snapshot changed.
    pub fn start(cfg: Config, demo: bool, notify: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let state = Shared::default();
        let shared = state.clone();
        let thread = std::thread::Builder::new()
            .name("engine".into())
            .stack_size(512 * 1024)
            .spawn(move || run(cfg, demo, rx, shared, notify))
            .expect("cannot start the engine thread");
        Self {
            tx,
            state,
            thread: Some(thread),
        }
    }
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
    /// Returns the fans to the firmware and waits for the thread to finish.
    pub fn stop(&mut self) {
        self.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(cfg: Config, demo: bool, rx: Receiver<Cmd>, shared: Shared, notify: impl Fn()) {
    let _com = ComGuard::new();
    let open = || -> Result<Box<dyn Hal>, String> {
        if demo {
            Ok(Box::new(Demo::default()))
        } else {
            Ok(Box::new(Logged(Laptop::open()?)))
        }
    };
    let mut hal = match open() {
        Ok(h) => h,
        Err(e) => {
            let mut s = lock(&shared);
            s.link = Link::Unsupported;
            s.error = Some(e);
            drop(s);
            notify();
            return;
        }
    };
    let mut core = Core::new(cfg, shared);
    core.start(&mut *hal);
    notify();

    let mut due = Instant::now();
    'main: loop {
        let wait = due.saturating_duration_since(Instant::now());
        let mut queue = match rx.recv_timeout(wait) {
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => Vec::new(),
            // BIOS calls are slow. When clicks come in faster than they can be
            // carried out, only the last of each kind matters.
            Ok(c) => coalesce(std::iter::once(c).chain(rx.try_iter())),
        };
        let mut run = Vec::new();
        for c in queue.drain(..) {
            match c {
                Cmd::Quit => break 'main,
                Cmd::Reconnect => {
                    if let Ok(h) = open() {
                        hal = h;
                        core.info(&mut *hal);
                    }
                }
                c => run.push(c),
            }
        }
        let busy = !run.is_empty();
        let step = catch_unwind(AssertUnwindSafe(|| {
            for c in run {
                core.command(&mut *hal, c);
            }
            core.tick(&mut *hal, busy);
        }));
        if step.is_err() {
            // Never leave the fans stuck because of a bug in here.
            let _ = catch_unwind(AssertUnwindSafe(|| {
                core.fail("internal error, fans returned to automatic".into());
                core.apply(&mut *hal, Control::Auto(MODE_DEFAULT));
            }));
        }
        // After a command, read everything back soon but not right away, so
        // that the next click does not have to wait for it.
        let pause = if busy {
            Duration::from_millis(350)
        } else {
            core.interval()
        };
        due = Instant::now() + pause;
        notify();
    }
    core.release(&mut *hal);
}

/// Drops commands that a later one of the same kind makes pointless.
fn coalesce(cmds: impl Iterator<Item = Cmd>) -> Vec<Cmd> {
    use std::mem::discriminant;
    let mut out: Vec<Cmd> = Vec::new();
    for c in cmds {
        let absorbs = matches!(
            c,
            Cmd::Control(_)
                | Cmd::GpuPower(_)
                | Cmd::Backlight(_)
                | Cmd::Colors(_)
                | Cmd::Config(_)
        );
        // Only within the latest run of such commands: their order relative
        // to suspend, resume and the like has to stay.
        if absorbs {
            let from = out
                .iter()
                .rposition(|o| matches!(o, Cmd::Suspend | Cmd::Resume | Cmd::Quit));
            let from = from.map_or(0, |i| i + 1);
            if let Some(i) = out[from..]
                .iter()
                .position(|o| discriminant(o) == discriminant(&c))
            {
                out.remove(from + i);
            }
        }
        out.push(c);
    }
    out
}

/// The decision making, separate from the thread so that it can be tested.
struct Core {
    cfg: Config,
    shared: Shared,
    visible: bool,
    suspended: bool,
    on_ac: bool,
    lag_cpu: Lag,
    lag_gpu: Lag,
    /// Levels last written, and when the firmware was last told to keep them.
    written: Option<[u8; 2]>,
    refreshed: Option<Instant>,
    /// What to go back to when a program ends.
    before: Option<(u8, Option<GpuLevel>)>,
    blind: u32,
    misses: Vec<u32>,
    load: os::CpuLoad,
    slow_due: Option<Instant>,
    /// GPU power to set a second time; the first request is sometimes ignored.
    gpu_again: Option<(Instant, GpuLevel)>,
    /// When full speed was asked for, until it has been checked.
    full_since: Option<Instant>,
    /// Levels did not do it on this model; use the firmware's switch.
    full_by_switch: bool,
}

/// The firmware takes the fans back after 120 s without a sign of life.
const KEEP_ALIVE: Duration = Duration::from_secs(30);
/// More than any fan can do; the firmware stops at the real limit. That is
/// faster than its own maximum-speed switch, which holds back a little.
const FULL: u8 = 80;
/// How long fans may take to get going before full speed counts as failed.
const SPIN_UP: Duration = Duration::from_secs(15);
/// Readings a program may miss in a row before it gives up.
const MAX_BLIND: u32 = 5;
/// Built-in independent Automatic fan curve for boards whose BIOS leaves fans
/// slow during CPU-only load (e.g. HP Victus 8E5F BIOS F.15).
/// CPU fan tracks CPU temp; GPU fan tracks GPU temp independently.
const AUTO_CURVE: &[Point] = &[
    Point {
        temp: 0,
        cpu: 0,
        gpu: 0,
    },
    Point {
        temp: 45,
        cpu: 0,
        gpu: 0,
    },
    Point {
        temp: 50,
        cpu: 20,
        gpu: 0,
    },
    Point {
        temp: 55,
        cpu: 24,
        gpu: 20,
    },
    Point {
        temp: 60,
        cpu: 27,
        gpu: 24,
    },
    Point {
        temp: 68,
        cpu: 35,
        gpu: 34,
    },
    Point {
        temp: 76,
        cpu: 43,
        gpu: 44,
    },
    Point {
        temp: 82,
        cpu: 49,
        gpu: 52,
    },
    Point {
        temp: 86,
        cpu: 53,
        gpu: 56,
    },
    Point {
        temp: 90,
        cpu: 57,
        gpu: 56,
    },
];

impl Core {
    fn new(cfg: Config, shared: Shared) -> Self {
        Self {
            cfg,
            shared,
            visible: false,
            suspended: false,
            on_ac: os::power().on_ac,
            lag_cpu: Lag::default(),
            lag_gpu: Lag::default(),
            written: None,
            refreshed: None,
            before: None,
            blind: 0,
            misses: Vec::new(),
            load: os::CpuLoad::default(),
            slow_due: None,
            gpu_again: None,
            full_since: None,
            full_by_switch: false,
        }
    }

    fn set_gpu(&mut self, hal: &mut dyn Hal, l: GpuLevel) {
        let r = hal.set_gpu_power(l);
        self.check(r);
        self.state().gpu_power = Some(l);
        self.gpu_again = Some((Instant::now() + Duration::from_millis(200), l));
    }

    fn state(&self) -> MutexGuard<'_, Snapshot> {
        lock(&self.shared)
    }
    fn fail(&self, e: String) {
        crate::log!("error: {e}");
        let mut s = self.state();
        s.error = Some(e);
        s.errors += 1;
    }
    fn check(&self, r: Result<(), String>) {
        if let Err(e) = r {
            self.fail(e);
        }
    }

    fn auto_curve_active(&self) -> bool {
        self.state()
            .info
            .as_ref()
            .is_some_and(|i| crate::hal::uses_auto_curve(&i.board))
    }

    fn release_auto(&mut self, hal: &mut dyn Hal) {
        if self.written == Some([0xFF; 2]) {
            return;
        }
        if self.cfg.level_needs_manual {
            hal.set_manual(false);
        }
        let _ = hal.set_levels([0xFF; 2], false);
        let r = hal.set_mode(MODE_PERFORMANCE);
        hal.release_manual();
        self.check(r);
        self.written = Some([0xFF; 2]);
        self.refreshed = None;
        self.state().target = None;
    }

    fn interval(&self) -> Duration {
        let running =
            !matches!(self.state().control, Control::Auto(_)) || self.auto_curve_active();
        Duration::from_secs(if self.suspended {
            3600
        } else if self.visible {
            self.cfg.interval_visible as u64
        } else if self.cfg.tray_temperature || self.cfg.taskbar_widget || running {
            self.cfg.interval_background as u64
        } else {
            60
        })
    }

    fn info(&mut self, hal: &mut dyn Hal) {
        let i = hal.info();
        self.state().info = Some(i);
        self.slow_due = None;
    }

    fn start(&mut self, hal: &mut dyn Hal) {
        self.info(hal);
        // Adopt whatever the machine is doing right now.
        let control = if hal.off() {
            Control::Off
        } else if hal.max() {
            Control::Max
        } else {
            Control::Auto(hal.mode().unwrap_or(MODE_DEFAULT))
        };
        {
            let mut s = self.state();
            s.control = control.clone();
            s.link = Link::Ready;
        }
        if matches!(control, Control::Auto(_)) && self.auto_curve_active() {
            // Assume firmware is in control at startup so a cool idle launch
            // sends zero writes, while a hot launch ramps up on the first tick.
            self.written = Some([0xFF; 2]);
        }
        if self.cfg.apply_on_start {
            let has_gpu = self.state().info.as_ref().is_some_and(|i| i.gpu_power);
            if has_gpu {
                self.set_gpu(hal, self.cfg.startup_gpu_power);
            }
            let name = self.program_for_power();
            if self.cfg.program(&name).is_some() {
                self.apply(hal, Control::Program(name));
            }
        }
    }

    fn program_for_power(&self) -> String {
        if self.on_ac || self.cfg.battery_program.is_empty() {
            self.cfg.default_program.clone()
        } else {
            self.cfg.battery_program.clone()
        }
    }

    fn command(&mut self, hal: &mut dyn Hal, c: Cmd) {
        match c {
            Cmd::Control(c) => {
                crate::log!("asked: {c:?}");
                self.apply(hal, c)
            }
            Cmd::GpuPower(l) => {
                self.set_gpu(hal, l);
                self.slow_due = None;
            }
            Cmd::GpuMode(d) => {
                let r = hal.set_gpu_mode(d);
                self.check(r);
                self.slow_due = None;
            }
            Cmd::Backlight(on) => {
                let r = hal.set_backlight(on);
                let obeyed = r.is_ok() && hal.backlight() == Some(on);
                self.state().backlight_stuck = !obeyed;
                self.slow_due = None;
            }
            Cmd::Colors(c) => {
                let r = hal.set_colors(&c);
                self.check(r);
                self.state().colors = Some(c);
            }
            Cmd::Config(c) => {
                self.cfg = *c;
                // An edited curve takes effect on the next tick; a deleted
                // program must not leave the fans at its last level.
                let current = self.state().control.clone();
                if let Control::Program(n) = current {
                    match self.cfg.program(&n) {
                        Some(_) => self.refreshed = None,
                        None => self.apply(hal, Control::Auto(MODE_DEFAULT)),
                    }
                }
            }
            Cmd::Visible(v) => {
                self.visible = v;
                self.slow_due = None;
                self.load.reset();
                self.load.sample();
            }
            Cmd::Suspend => {
                if self.cfg.release_on_sleep && !self.suspended {
                    self.release(hal);
                }
                self.suspended = true;
            }
            Cmd::Resume => {
                if self.suspended {
                    self.suspended = false;
                    let c = self.state().control.clone();
                    // `before` still holds the state from before the program,
                    // so ending it later restores the right thing.
                    if !matches!(c, Control::Auto(_)) {
                        self.apply(hal, c);
                    } else if self.auto_curve_active() {
                        self.written = None;
                        self.refreshed = None;
                        self.lag_cpu = Lag::default();
                        self.lag_gpu = Lag::default();
                    }
                }
            }
            Cmd::PowerChanged => {
                let now = os::power().on_ac;
                if now != self.on_ac {
                    self.on_ac = now;
                    let running = matches!(self.state().control, Control::Program(_));
                    if running && !self.cfg.battery_program.is_empty() {
                        let name = self.program_for_power();
                        if self.cfg.program(&name).is_some() {
                            self.apply(hal, Control::Program(name));
                        }
                    }
                }
                self.slow_due = None;
            }
            Cmd::Reconnect | Cmd::Quit => {}
        }
    }

    /// Switches between the ways of controlling the fans.
    fn apply(&mut self, hal: &mut dyn Hal, target: Control) {
        if let Control::Program(n) = &target
            && self.cfg.program(n).is_none()
        {
            return self.fail(format!("no such fan program: {n}"));
        }
        let from = self.state().control.clone();
        // Programs and full speed bring a fan mode of their own.
        let moded = |c: &Control| matches!(c, Control::Program(_) | Control::Max);
        let (was_moded, to_moded) = (moded(&from), moded(&target));

        // Leave the current state. Off and Max mask every other setting.
        if target != Control::Off && hal.off() {
            let r = hal.set_off(false);
            self.check(r);
        }
        if hal.max() {
            let r = hal.set_max(false);
            self.check(r);
        }
        if was_moded && !to_moded {
            self.end_program(hal, !matches!(target, Control::Auto(_)));
            self.before = None;
        }
        if to_moded && self.before.is_none() {
            let mode = match from {
                Control::Auto(m) => m,
                _ => hal.mode().unwrap_or(MODE_PERFORMANCE),
            };
            self.before = Some((mode, hal.gpu_power().map(gpu_level)));
        }

        self.written = None;
        self.state().target = None;
        self.refreshed = None;
        self.blind = 0;
        self.lag_cpu = Lag::default();
        self.lag_gpu = Lag::default();
        let r = match &target {
            Control::Auto(_) if self.auto_curve_active() => {
                // `drive` evaluates AUTO_CURVE immediately on this tick and
                // releases cleanly to firmware when temps are cool or blind.
                Ok(())
            }
            Control::Auto(_) => {
                if self.cfg.level_needs_manual {
                    hal.set_manual(false);
                }
                // Not every model accepts this; the mode change still counts.
                let _ = hal.set_levels([0xFF; 2], false);
                let r = hal.set_mode(MODE_PERFORMANCE);
                hal.release_manual();
                r
            }
            Control::Program(n) => {
                // `drive` sets levels and mode.
                let want = self.cfg.program(n).map(|p| p.gpu_power);
                if let (Some(want), Some(now)) = (want, hal.gpu_power().map(gpu_level))
                    && want != now
                {
                    self.set_gpu(hal, want);
                }
                Ok(())
            }
            Control::Manual(_) => Ok(()),
            // `drive` takes it from here.
            Control::Max => {
                self.full_since = Some(Instant::now());
                Ok(())
            }
            Control::Off => hal.set_off(true),
        };
        let ok = r.is_ok();
        self.check(r);
        let mut s = self.state();
        s.control = match target {
            // Report what is actually the case if the switch failed.
            Control::Off if !ok => Control::Auto(s.mode.unwrap_or(MODE_DEFAULT)),
            t => t,
        };
        drop(s);
        self.slow_due = None;
    }

    /// Undoes what the running program changed.
    fn end_program(&mut self, hal: &mut dyn Hal, restore_mode: bool) {
        let _ = hal.set_levels([0xFF; 2], false);
        if self.cfg.level_needs_manual {
            hal.set_manual(false);
        }
        if let Some((mode, gpu)) = self.before {
            if restore_mode {
                let r = hal.set_mode(mode);
                self.check(r);
            }
            if let Some(g) = gpu
                && hal.gpu_power().map(gpu_level) != Some(g)
            {
                self.set_gpu(hal, g);
            }
        }
        hal.release_manual();
    }

    /// Gives the fans back to the firmware, on exit and before sleep.
    fn release(&mut self, hal: &mut dyn Hal) {
        let c = self.state().control.clone();
        match c {
            Control::Program(_) | Control::Max => {
                if hal.max() {
                    let r = hal.set_max(false);
                    self.check(r);
                }
                self.end_program(hal, true);
            }
            Control::Manual(_) => {
                let _ = hal.set_levels([0xFF; 2], false);
                if self.cfg.level_needs_manual {
                    hal.set_manual(false);
                }
                let r = hal.set_mode(MODE_PERFORMANCE);
                hal.release_manual();
                self.check(r);
            }
            // Stopped fans must not outlive the program that stopped them.
            Control::Off => {
                let r = hal.set_off(false);
                self.check(r);
            }
            Control::Auto(_) if self.auto_curve_active() => {
                if self.written.is_some_and(|w| w != [0xFF; 2]) {
                    self.release_auto(hal);
                }
            }
            Control::Auto(_) => {}
        }
    }

    /// With `quick` set, leaves out everything that can wait.
    fn tick(&mut self, hal: &mut dyn Hal, quick: bool) {
        if self.suspended {
            return;
        }
        if let Some((at, l)) = self.gpu_again
            && Instant::now() >= at
        {
            self.gpu_again = None;
            let r = hal.set_gpu_power(l);
            self.check(r);
        }
        self.read_temperatures(hal);
        self.drive(hal);
        if !quick {
            self.read_rest(hal);
        }
    }

    fn read_temperatures(&mut self, hal: &mut dyn Hal) {
        let control = self.state().control.clone();
        let running = matches!(control, Control::Program(_) | Control::Off);
        let n = self.cfg.sensors.len();
        self.misses.resize(n, 0);
        let mut temps = std::mem::take(&mut self.state().temps);
        temps.resize(n, None);
        let mut fresh = false;
        for (i, sensor) in self.cfg.sensors.iter().enumerate() {
            let main = matches!(sensor.source.as_str(), "CPUT" | "GPTM");
            if !(main || self.visible || (running && sensor.used)) {
                continue;
            }
            match hal.temperature(&sensor.source) {
                Some(t) => {
                    temps[i] = Some(t);
                    self.misses[i] = 0;
                    fresh |= sensor.used;
                }
                // Keep the last value through the odd failed read.
                None => {
                    self.misses[i] += 1;
                    if self.misses[i] > 2 {
                        temps[i] = None;
                    }
                }
            }
        }
        self.blind = if fresh { 0 } else { self.blind + 1 };

        let by_name = |name: &str| {
            let i = self.cfg.sensors.iter().position(|s| s.source == name)?;
            temps[i]
        };
        let (cpu, gpu) = (by_name("CPUT"), by_name("GPTM"));
        let used = self.cfg.sensors.iter().zip(&temps).filter(|(s, _)| s.used);
        let hottest = used
            .filter_map(|(s, t)| Some(((*t)?, &s.source)))
            .max_by_key(|h| h.0);
        let mut s = self.state();
        s.cpu = cpu;
        s.gpu = gpu;
        s.hottest = hottest.map(|h| h.0);
        s.hottest_source = hottest.map(|h| h.1.clone());
        s.temps = temps;
        s.history.push_back([cpu.unwrap_or(0), gpu.unwrap_or(0)]);
        while s.history.len() > HISTORY {
            s.history.pop_front();
        }
    }

    /// Writes fan levels when they change, and often enough to keep them.
    fn drive(&mut self, hal: &mut dyn Hal) {
        let (control, hottest, cpu_temp, gpu_temp) = {
            let s = self.state();
            (s.control.clone(), s.hottest, s.cpu, s.gpu)
        };
        let (levels, mode) = match &control {
            Control::Auto(_) if self.auto_curve_active() => {
                if self.blind >= MAX_BLIND {
                    self.release_auto(hal);
                    return;
                }
                let Some(t_cpu) = cpu_temp.or(hottest) else {
                    self.release_auto(hal);
                    return;
                };
                let t_cpu = self.lag_cpu.update(t_cpu, self.cfg.hysteresis);
                let cpu_lvl = curve::levels(AUTO_CURVE, t_cpu, &self.cfg)[0];
                let gpu_lvl = match gpu_temp {
                    Some(t_gpu) => {
                        let t_gpu = self.lag_gpu.update(t_gpu, self.cfg.hysteresis);
                        curve::levels(AUTO_CURVE, t_gpu, &self.cfg)[1]
                    }
                    None => 0,
                };
                let levels = [cpu_lvl, gpu_lvl];
                if levels == [0, 0] {
                    // Never send [0, 0] on 8E5F (latches fans to 0 RPM).
                    self.release_auto(hal);
                    return;
                }
                (levels, Some(MODE_PERFORMANCE))
            }
            Control::Program(name) => {
                let Some(p) = self.cfg.program(name) else {
                    return;
                };
                if self.blind >= MAX_BLIND {
                    self.fail("temperature sensors stopped responding".into());
                    return self.apply(hal, Control::Auto(MODE_PERFORMANCE));
                }
                // CPU fan follows CPU temp (fallback to hottest); GPU fan follows GPU temp independently.
                let Some(t_cpu) = cpu_temp.or(hottest) else {
                    return;
                };
                let t_cpu = self.lag_cpu.update(t_cpu, self.cfg.hysteresis);
                let cpu_lvl = curve::levels(&p.points, t_cpu, &self.cfg)[0];
                let gpu_lvl = match gpu_temp {
                    Some(t_gpu) => {
                        let t_gpu = self.lag_gpu.update(t_gpu, self.cfg.hysteresis);
                        curve::levels(&p.points, t_gpu, &self.cfg)[1]
                    }
                    None => 0, // dGPU sleeping (D3) -> keep GPU fan off/idle
                };
                ([cpu_lvl, gpu_lvl], Some(MODE_PERFORMANCE))
            }
            // A constant speed must not cook the machine either.
            Control::Manual(_) if hottest.is_some_and(|t| t >= 97) => {
                self.fail("too hot for this fan speed, back to automatic".into());
                return self.apply(hal, Control::Auto(MODE_PERFORMANCE));
            }
            // The top of the slider means as fast as the fan can go.
            Control::Manual(l) => {
                let (top, full) = (self.cfg.fan_max, self.full_level());
                (l.map(|v| if v >= top { full } else { v }), Some(MODE_PERFORMANCE))
            }
            Control::Max => {
                self.check_full(hal);
                // The firmware allows a few hundred rpm more in this mode.
                ([self.full_level(); 2], Some(MODE_PERFORMANCE))
            }
            Control::Off if hottest.is_none_or(|t| t >= 75) => {
                self.fail("too hot for stopped fans, back to automatic".into());
                return self.apply(hal, Control::Auto(MODE_PERFORMANCE));
            }
            _ => return,
        };
        let stale = self.refreshed.is_none_or(|t| t.elapsed() >= KEEP_ALIVE);
        if self.written == Some(levels) && !stale {
            return;
        }
        if stale && self.cfg.level_needs_manual {
            hal.set_manual(true);
        }
        if stale {
            // The mode goes first: setting it makes the firmware forget the
            // levels. For the same reason it is left alone once it is right.
            let want = mode.unwrap_or(MODE_PERFORMANCE);
            if self.refreshed.is_none() || hal.mode() != Some(want) {
                let r = hal.set_mode(want);
                self.check(r);
            }
        }
        // Some models report an error although the level is applied, so this
        // is only worth a message the first time.
        let r = hal.set_levels(levels, self.cfg.level_via_ec);
        if self.written.is_none() {
            self.check(r);
        }
        self.written = Some(levels);
        self.state().target = Some(levels);
        if stale {
            hal.set_countdown(120);
            if control == Control::Max && self.full_by_switch {
                let r = hal.set_max(true);
                self.check(r);
            }
            self.refreshed = Some(Instant::now());
        }
    }

    /// Boards that lock up at full duty stay at the configured top speed.
    fn freeze_risk(&self) -> bool {
        let s = self.state();
        s.info
            .as_ref()
            .is_some_and(|i| crate::hal::max_fan_freezes(&i.board))
    }
    fn full_level(&self) -> u8 {
        if self.freeze_risk() {
            self.cfg.fan_max
        } else {
            FULL
        }
    }

    /// Falls back to the firmware's switch if the fans did not speed up.
    fn check_full(&mut self, hal: &mut dyn Hal) {
        if self.full_since.is_some_and(|t| t.elapsed() > SPIN_UP) {
            self.full_since = None;
            let level = hal.fans().level;
            if !self.freeze_risk() && level[0].max(level[1]) < self.cfg.fan_max / 5 * 4 {
                self.full_by_switch = true;
                self.refreshed = None;
            }
        }
    }

    fn read_rest(&mut self, hal: &mut dyn Hal) {
        if self.visible || self.cfg.taskbar_widget {
            let f = hal.fans();
            let mut s = self.state();
            s.rpm = f.rpm;
            s.level = f.level;
            s.countdown = f.countdown;
        }
        if !self.visible {
            return;
        }
        let load = self.load.sample();
        let gpu_load = hal.gpu_load();
        let cpu_watts = hal.cpu_watts();
        let gpu_watts = hal.gpu_watts();
        let gpu_power_limits = hal.gpu_power_limits();
        let net_speed = os::network_speed();
        let (mem_used, mem_total) = os::memory_usage();
        {
            let mut s = self.state();
            s.cpu_load = load;
            s.gpu_load = gpu_load;
            s.cpu_watts = cpu_watts;
            s.gpu_watts = gpu_watts;
            if gpu_power_limits.is_some() {
                s.gpu_power_limits = gpu_power_limits;
            }
            s.net_speed = net_speed;
            s.mem_load = os::memory_load();
            s.mem_used = mem_used;
            s.mem_total = mem_total;
            s.power = os::power();
        }
        // Things that rarely change on their own.
        if self.slow_due.is_some_and(|d| Instant::now() < d) {
            return;
        }
        self.slow_due = Some(Instant::now() + Duration::from_secs(5));
        let info = self.state().info.clone();
        let has = |f: fn(&Info) -> bool| info.as_ref().is_some_and(f);
        let mode = hal.mode();
        let gpu_power = hal.gpu_power().map(gpu_level);
        let discrete = has(|i| i.gpu_switch) && hal.gpu_mode() == 1;
        let backlight = if has(|i| i.backlight) {
            hal.backlight()
        } else {
            None
        };
        let colors = if has(|i| i.colors) {
            hal.colors()
        } else {
            None
        };
        let throttling = hal.throttling();
        let adapter = hal.adapter();
        let mut s = self.state();
        s.mode = mode;
        if let (Control::Auto(m), Some(now)) = (&mut s.control, mode) {
            *m = now; // Changed elsewhere, e.g. with a function key.
        }
        s.gpu_power = gpu_power;
        s.discrete = discrete;
        s.backlight = backlight;
        s.colors = colors.or(s.colors);
        s.throttling = throttling;
        s.adapter = adapter;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hal::{Fans, Res};

    /// Records writes; the test sets the temperature.
    struct Fake {
        board: Option<&'static str>,
        temp: Option<u8>,
        cpu_temp: Option<Option<u8>>,
        gpu_temp: Option<Option<u8>>,
        log: Vec<String>,
        max: bool,
        off: bool,
        gpu: GpuLevel,
        inner: Demo,
    }
    impl Fake {
        fn new(temp: u8) -> Self {
            Self {
                board: None,
                temp: Some(temp),
                cpu_temp: None,
                gpu_temp: None,
                log: vec![],
                max: false,
                off: false,
                gpu: GpuLevel::Medium,
                inner: Demo::default(),
            }
        }
        fn on_board(board: &'static str, cpu: Option<u8>, gpu: Option<u8>) -> Self {
            Self {
                board: Some(board),
                temp: None,
                cpu_temp: Some(cpu),
                gpu_temp: Some(gpu),
                log: vec![],
                max: false,
                off: false,
                gpu: GpuLevel::Maximum,
                inner: Demo::default(),
            }
        }
        fn take(&mut self) -> Vec<String> {
            std::mem::take(&mut self.log)
        }
    }
    impl Hal for Fake {
        fn info(&mut self) -> Info {
            let mut info = self.inner.info();
            if let Some(b) = self.board {
                info.board = b.into();
            }
            info
        }
        fn temperature(&mut self, source: &str) -> Option<u8> {
            match source {
                "CPUT" if self.cpu_temp.is_some() => self.cpu_temp.unwrap(),
                "GPTM" if self.gpu_temp.is_some() => self.gpu_temp.unwrap(),
                _ => self.temp,
            }
        }
        fn fans(&mut self) -> Fans {
            Fans::default()
        }
        fn set_levels(&mut self, v: [u8; 2], _: bool) -> Res {
            self.log.push(format!("levels {} {}", v[0], v[1]));
            Ok(())
        }
        fn set_manual(&mut self, _: bool) {}
        fn set_countdown(&mut self, _: u8) {}
        fn release_manual(&mut self) {
            self.log.push("release_manual".into());
        }
        fn mode(&mut self) -> Option<u8> {
            self.inner.mode()
        }
        fn set_mode(&mut self, m: u8) -> Res {
            self.log.push(format!("mode {m:#x}"));
            self.inner.set_mode(m)
        }
        fn max(&mut self) -> bool {
            self.max
        }
        fn set_max(&mut self, on: bool) -> Res {
            self.log.push(format!("max {on}"));
            self.max = on;
            Ok(())
        }
        fn off(&mut self) -> bool {
            self.off
        }
        fn set_off(&mut self, on: bool) -> Res {
            self.log.push(format!("off {on}"));
            self.off = on;
            Ok(())
        }
        fn gpu_power(&mut self) -> Option<crate::bios::GpuPower> {
            Some(crate::hal::gpu_bits(self.gpu))
        }
        fn set_gpu_power(&mut self, l: GpuLevel) -> Res {
            self.log.push(format!("gpu {l:?}"));
            self.gpu = l;
            Ok(())
        }
        fn gpu_mode(&mut self) -> u8 {
            0
        }
        fn set_gpu_mode(&mut self, _: bool) -> Res {
            Ok(())
        }
        fn backlight(&mut self) -> Option<bool> {
            None
        }
        fn set_backlight(&mut self, _: bool) -> Res {
            Ok(())
        }
        fn colors(&mut self) -> Option<Colors> {
            None
        }
        fn set_colors(&mut self, _: &Colors) -> Res {
            Ok(())
        }
        fn throttling(&mut self) -> bool {
            false
        }
        fn adapter(&mut self) -> u8 {
            0
        }
    }

    fn core() -> Core {
        Core::new(Config::default(), Shared::default())
    }
    fn control(c: &Core) -> Control {
        c.state().control.clone()
    }

    #[test]
    fn touches_nothing_by_default() {
        let (mut c, mut h) = (core(), Fake::new(60));
        c.start(&mut h);
        for _ in 0..5 {
            c.tick(&mut h, false);
        }
        c.release(&mut h);
        assert!(h.log.is_empty(), "{:?}", h.log);
    }
    #[test]
    fn program_writes_once_and_restores() {
        let (mut c, mut h) = (core(), Fake::new(80));
        c.start(&mut h);
        c.apply(&mut h, Control::Program("Silent".into()));
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["gpu Minimum", "mode 0x31", "levels 50 50"]);
        c.tick(&mut h, false);
        assert!(h.take().is_empty()); // same level, recently refreshed
        h.temp = Some(70);
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["levels 43 43"]); // 73 °C with hysteresis
        c.release(&mut h);
        assert_eq!(
            h.take(),
            ["levels 255 255", "mode 0x30", "gpu Medium", "release_manual"]
        );
    }
    #[test]
    fn switching_programs_remembers_the_original_state() {
        let (mut c, mut h) = (core(), Fake::new(50));
        c.start(&mut h);
        c.apply(&mut h, Control::Program("Power".into()));
        c.tick(&mut h, false);
        c.apply(&mut h, Control::Program("Silent".into()));
        c.tick(&mut h, false);
        h.take();
        c.apply(&mut h, Control::Auto(0x50));
        assert_eq!(
            h.take(),
            [
                "levels 255 255",
                "gpu Medium",
                "release_manual",
                "levels 255 255",
                "mode 0x31",
                "release_manual",
            ]
        );
    }
    #[test]
    fn gives_up_when_blind() {
        let (mut c, mut h) = (core(), Fake::new(50));
        c.start(&mut h);
        c.apply(&mut h, Control::Program("Power".into()));
        c.tick(&mut h, false);
        h.temp = None;
        for _ in 0..MAX_BLIND {
            c.tick(&mut h, false);
        }
        assert_eq!(control(&c), Control::Auto(MODE_PERFORMANCE));
        assert!(c.state().error.is_some());
    }
    #[test]
    fn stopped_fans_restart_when_hot_and_on_exit() {
        let (mut c, mut h) = (core(), Fake::new(50));
        c.start(&mut h);
        c.tick(&mut h, false);
        c.apply(&mut h, Control::Off);
        c.tick(&mut h, false);
        assert!(h.off);
        h.temp = Some(76);
        c.tick(&mut h, false);
        assert!(!h.off);
        h.temp = Some(50);
        c.apply(&mut h, Control::Off);
        c.release(&mut h);
        assert!(!h.off);
    }
    #[test]
    fn max_is_left_before_anything_else() {
        let (mut c, mut h) = (core(), Fake::new(50));
        c.start(&mut h);
        // Switched on by another program: has to go first.
        h.max = true;
        c.apply(&mut h, Control::Manual([30, 30]));
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["max false", "mode 0x31", "levels 30 30"]);
    }
    #[test]
    fn full_speed_with_fallback() {
        let (mut c, mut h) = (core(), Fake::new(50));
        c.start(&mut h);
        c.apply(&mut h, Control::Max);
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["mode 0x31", "levels 80 80"]);
        // The fake's fans never move, so the switch has to help.
        c.full_since = Instant::now().checked_sub(SPIN_UP * 2);
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["mode 0x31", "levels 80 80", "max true"]);
        c.release(&mut h);
        assert_eq!(
            h.take(),
            ["max false", "levels 255 255", "mode 0x30", "release_manual"]
        );
    }
    #[test]
    fn sleep_and_resume() {
        let (mut c, mut h) = (core(), Fake::new(80));
        c.start(&mut h);
        c.apply(&mut h, Control::Program("Silent".into()));
        c.tick(&mut h, false);
        h.take();
        c.command(&mut h, Cmd::Suspend);
        assert_eq!(
            h.take(),
            ["levels 255 255", "mode 0x30", "gpu Medium", "release_manual"]
        );
        c.tick(&mut h, false);
        assert!(h.take().is_empty());
        c.command(&mut h, Cmd::Resume);
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["gpu Minimum", "mode 0x31", "levels 50 50"]);
        c.release(&mut h);
        assert!(h.take().contains(&"gpu Medium".to_string()));
    }
    #[test]
    fn deleting_the_running_program_is_safe() {
        let (mut c, mut h) = (core(), Fake::new(80));
        c.start(&mut h);
        c.apply(&mut h, Control::Program("Silent".into()));
        let mut cfg = Config::default();
        cfg.programs.clear();
        c.command(&mut h, Cmd::Config(Box::new(cfg)));
        assert_eq!(control(&c), Control::Auto(MODE_DEFAULT));
    }
    #[test]
    fn only_the_last_click_counts() {
        let q = coalesce(
            [
                Cmd::Control(Control::Max),
                Cmd::GpuPower(GpuLevel::Minimum),
                Cmd::Control(Control::Auto(1)),
                Cmd::Suspend,
                Cmd::Resume,
                Cmd::Control(Control::Off),
                Cmd::GpuPower(GpuLevel::Maximum),
                Cmd::Control(Control::Auto(2)),
            ]
            .into_iter(),
        );
        let names: Vec<String> = q.iter().map(|c| format!("{c:?}")).collect();
        assert_eq!(
            names,
            [
                "GpuPower(Minimum)",
                "Control(Auto(1))",
                "Suspend",
                "Resume",
                "GpuPower(Maximum)",
                "Control(Auto(2))"
            ]
        );
    }

    #[test]
    fn board_8e5f_auto_idle_never_sends_zero_level() {
        let (mut c, mut h) = (core(), Fake::on_board("8E5F", Some(40), Some(40)));
        c.start(&mut h);
        assert_eq!(c.interval(), Duration::from_secs(c.cfg.interval_background as u64));
        c.tick(&mut h, false);
        assert!(h.take().is_empty()); // idle startup touches nothing
        h.cpu_temp = Some(Some(60));
        h.gpu_temp = Some(Some(45));
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["mode 0x31", "levels 27 0"]);
        // Cooling below 45°C (past hysteresis) releases to firmware 0xFF, never [0, 0].
        h.cpu_temp = Some(Some(40));
        c.tick(&mut h, false);
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["levels 255 255", "mode 0x31", "release_manual"]);
        // Subsequent idle ticks do not spam firmware.
        c.tick(&mut h, false);
        assert!(h.take().is_empty());
    }

    #[test]
    fn board_8e5f_auto_ramps_independently_on_cpu_stress() {
        let (mut c, mut h) = (core(), Fake::on_board("8E5F", Some(90), Some(50)));
        c.start(&mut h);
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["mode 0x31", "levels 57 0"]);

        h.cpu_temp = Some(Some(100));
        h.gpu_temp = Some(Some(64));
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["levels 57 29"]);

        h.gpu_temp = Some(Some(86));
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["levels 57 56"]);

        // Sleeping dGPU (D3) returns None -> cleared after >2 missed reads.
        h.gpu_temp = Some(None);
        for _ in 0..3 {
            c.tick(&mut h, false);
        }
        assert_eq!(h.take(), ["levels 57 0"]);
    }

    #[test]
    fn board_8e5f_auto_releases_on_sleep_exit_and_blind() {
        let (mut c, mut h) = (core(), Fake::on_board("8E5F", Some(90), Some(50)));
        c.start(&mut h);
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["mode 0x31", "levels 57 0"]);

        // Suspend releases back to firmware.
        c.command(&mut h, Cmd::Suspend);
        assert_eq!(h.take(), ["levels 255 255", "mode 0x31", "release_manual"]);
        c.tick(&mut h, false);
        assert!(h.take().is_empty());

        // Resume re-engages the curve when still hot.
        c.command(&mut h, Cmd::Resume);
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["mode 0x31", "levels 57 0"]);

        // Blind sensors release cleanly once.
        h.cpu_temp = Some(None);
        h.gpu_temp = Some(None);
        for _ in 0..MAX_BLIND {
            c.tick(&mut h, false);
        }
        assert_eq!(h.take(), ["levels 255 255", "mode 0x31", "release_manual"]);
        c.tick(&mut h, false);
        assert!(h.take().is_empty());

        // Restore sensors, ramp up (85 + 3 hysteresis = 88°C -> 55), then release on exit.
        h.cpu_temp = Some(Some(85));
        h.gpu_temp = Some(Some(45));
        c.tick(&mut h, false);
        assert_eq!(h.take(), ["mode 0x31", "levels 55 0"]);
        c.release(&mut h);
        assert_eq!(h.take(), ["levels 255 255", "mode 0x31", "release_manual"]);
    }
}
