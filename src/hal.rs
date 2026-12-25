//! Hardware abstraction: the real laptop, or a simulated one for `--demo`.

use std::time::{Duration, Instant};

use crate::bios::{self, Bios, Colors, GpuPower, SystemData};
use crate::config::{GpuLevel, MODE_COOL, MODE_DEFAULT, MODE_PERFORMANCE};
use crate::ec::{Driver, Ec, reg};
use crate::os;

pub type Res = Result<(), String>;

/// Facts that do not change while the program runs.
#[derive(Debug, Clone)]
pub struct Info {
    pub model: String,
    pub board: String,
    pub bios_version: String,
    pub born: String,
    pub system: SystemData,
    pub driver: Driver,
    pub backlight: bool,
    pub colors: bool,
    pub numpad: bool,
    pub gpu_power: bool,
    pub gpu_switch: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fans {
    pub rpm: [u16; 2],
    pub level: [u8; 2],
    pub countdown: Option<u8>,
}

pub trait Hal {
    fn info(&mut self) -> Info;
    /// `source` is an EC register or `BIOS`. `None` if it cannot be read.
    fn temperature(&mut self, source: &str) -> Option<u8>;
    fn gpu_load(&mut self) -> Option<u8> {
        None
    }
    fn cpu_watts(&mut self) -> Option<f32> {
        None
    }
    fn gpu_watts(&mut self) -> Option<f32> {
        None
    }
    fn gpu_power_limits(&mut self) -> Option<[f32; 3]> {
        None
    }
    fn fans(&mut self) -> Fans;
    fn set_levels(&mut self, levels: [u8; 2], via_ec: bool) -> Res;
    fn set_manual(&mut self, on: bool);
    fn set_countdown(&mut self, secs: u8);
    /// Clears any latched manual-control / countdown state when returning to BIOS Auto.
    fn release_manual(&mut self) {}
    fn mode(&mut self) -> Option<u8>;
    fn set_mode(&mut self, mode: u8) -> Res;
    fn max(&mut self) -> bool;
    fn set_max(&mut self, on: bool) -> Res;
    /// Switching the fans off needs the EC.
    fn off(&mut self) -> bool;
    fn set_off(&mut self, on: bool) -> Res;
    fn gpu_power(&mut self) -> Option<GpuPower>;
    fn set_gpu_power(&mut self, level: GpuLevel) -> Res;
    fn gpu_mode(&mut self) -> u8;
    fn set_gpu_mode(&mut self, discrete: bool) -> Res;
    fn backlight(&mut self) -> Option<bool>;
    fn set_backlight(&mut self, on: bool) -> Res;
    fn colors(&mut self) -> Option<Colors>;
    fn set_colors(&mut self, c: &Colors) -> Res;
    fn throttling(&mut self) -> bool;
    fn adapter(&mut self) -> u8;
}

pub fn gpu_bits(level: GpuLevel) -> GpuPower {
    GpuPower {
        custom_tgp: level != GpuLevel::Minimum,
        ppab: level == GpuLevel::Maximum,
        dstate: 1,
        peak_temp: 0,
    }
}
pub fn gpu_level(p: GpuPower) -> GpuLevel {
    // GPUs without a configurable TGP only ever report the boost flag.
    match (p.custom_tgp, p.ppab) {
        (false, false) => GpuLevel::Minimum,
        (true, false) => GpuLevel::Medium,
        (_, true) => GpuLevel::Maximum,
    }
}

// Board quirks, from the Linux kernel's hp-wmi driver.

/// Use the legacy mode numbers whatever the BIOS says about its policy.
const LEGACY_MODE_BOARDS: &[&str] = &[
    "8607", "8746", "8747", "8748", "8749", "874A", "88EE", "88F8", "8A25", "8A26", "8A3D", "8B2F",
    "8BBE", "8BD4", "8BD5", "8C99", "8C9C", "8DE1",
];
/// Have "quiet" (3) where other legacy boards have "cool" (2).
const QUIET_BOARDS: &[&str] = &["88EE", "88F8", "8A25", "8A26"];
/// Use the current mode numbers whatever the BIOS says about its policy.
const CURRENT_MODE_BOARDS: &[&str] = &[
    "8902", "8A44", "8A4D", "8BAA", "8BA9", "8BAB", "8BB3", "8BC2", "8BCA", "8BCD", "8C76", "8C77",
    "8C78", "8D26", "8D3F", "8D40", "8D41", "8D42", "8D87", "8D88", "8DD0", "8DD6", "8E35", "8E41",
    "8E5F", "8F1C",
];
/// Boards that use current mode numbers (0x30/0x31/0x50) but must still release
/// manual fan control with `[0xFF, 0xFF]` (sending `[0, 0]` latches fans to 0 RPM).
const RELEASE_FF_BOARDS: &[&str] = &["8E5F"];
/// Boards whose BIOS firmware fails to ramp fans properly under CPU-only load,
/// so Automatic mode drives a built-in independent curve (releasing cleanly to
/// firmware `[0xFF, 0xFF]` when cool/idle, on sleep, on exit, or if blind).
const AUTO_CURVE_BOARDS: &[&str] = &["8E5F"];
pub fn uses_auto_curve(board: &str) -> bool {
    AUTO_CURVE_BOARDS.contains(&board)
}
/// Return to automatic at level 0 instead of 0xFF, and only accept levels
/// right after the fan count was queried.
fn is_s_series(board: &str) -> bool {
    !RELEASE_FF_BOARDS.contains(&board)
        && !LEGACY_MODE_BOARDS[..10].contains(&board)
        && (LEGACY_MODE_BOARDS.contains(&board) || CURRENT_MODE_BOARDS.contains(&board))
}

/// Boards whose fan controller can lock up, until a reboot, when driven to
/// full duty. Collected by OmenMon-Reborn (`FanArray.HasMaxFanFreeze`).
const MAX_FAN_FREEZE: &[&str] = &[
    "8C30", "8D07", "8BAD", "8E35", "8C77", "88F4", "8748", "8A50", "8A4F", "8C9C", "8BAB", "8BD4",
    "8D3F", "8600", "8BC2", "8E41", "8D24", "8902", "88FD", "878A", "8A3D", "8C3F", "8E5C",
];
pub fn max_fan_freezes(board: &str) -> bool {
    MAX_FAN_FREEZE.contains(&board)
}

pub struct Laptop {
    bios: Bios,
    ec: Option<Ec>,
    amd_power: Option<crate::ec::AmdPower>,
    info: Info,
    zone: Option<os::ThermalZone>,
    nvml: Option<os::Nvml>,
    /// Last mode we set, for when the EC cannot tell us.
    last_mode: Option<u8>,
    legacy_modes: bool,
    s_series: bool,
    /// Asking the BIOS for fan levels takes about 0.3 s, so keep the answer.
    level: Option<(Instant, [u8; 2])>,
}

impl Laptop {
    pub fn open() -> Result<Self, String> {
        let bios = Bios::open().map_err(|e| e.to_string())?;
        let ec = Ec::open();
        let [model] = bios::cimv2_strings("Win32_ComputerSystem", ["Model"]);
        let [board] = bios::cimv2_strings("Win32_BaseBoard", ["Product"]);
        let [bios_version] = bios::cimv2_strings("Win32_BIOS", ["SMBIOSBIOSVersion"]);
        let system = bios.system().unwrap_or_default();
        let kbd = bios.kbd_type();
        // Per-key RGB keyboards speak a different protocol.
        let backlight = kbd != 3 && bios.has_backlight();
        let info = Info {
            model,
            board,
            bios_version,
            born: bios.born_date().unwrap_or_default(),
            system,
            driver: ec.as_ref().map_or(Driver::None, Ec::driver),
            backlight,
            colors: backlight && bios.colors().ok().flatten().is_some(),
            numpad: kbd == 1,
            gpu_power: bios.gpu_power().is_ok(),
            gpu_switch: system.gpu_switch & 0x0C != 0,
        };
        // The thermal zone fallback loads extra DLLs, so only when EC is absent.
        // NVML is kept available for GPU utilization (it never wakes a sleeping GPU).
        let zone = match ec {
            Some(_) => None,
            None => os::ThermalZone::open(),
        };
        let nvml = os::Nvml::open();
        let amd_power = crate::ec::AmdPower::open();
        let board = info.board.as_str();
        let legacy_modes = LEGACY_MODE_BOARDS.contains(&board)
            || (system.thermal_policy == 0 && !CURRENT_MODE_BOARDS.contains(&board));
        let s_series = is_s_series(board);
        Ok(Self {
            bios,
            ec,
            amd_power,
            info,
            zone,
            nvml,
            last_mode: None,
            legacy_modes,
            s_series,
            level: None,
        })
    }

    pub fn bios(&self) -> &Bios {
        &self.bios
    }
    pub fn ec(&self) -> Option<&Ec> {
        self.ec.as_ref()
    }

    fn ec_read(&self, r: u8) -> Option<u8> {
        self.ec.as_ref()?.read(r)
    }
    /// Older boards only know the legacy mode numbers.
    fn native_mode(&self, mode: u8) -> u8 {
        match mode {
            m if !self.legacy_modes => m,
            MODE_DEFAULT => 0,
            MODE_PERFORMANCE => 1,
            MODE_COOL if QUIET_BOARDS.contains(&self.info.board.as_str()) => 3,
            MODE_COOL => 2,
            m => m,
        }
    }
    fn bios_level(&mut self) -> [u8; 2] {
        if let Some((at, l)) = self.level
            && at.elapsed() < Duration::from_secs(5)
        {
            return l;
        }
        let l = self.bios.fan_level().unwrap_or_default();
        self.level = Some((Instant::now(), l));
        l
    }
    fn common_mode(&self, mode: u8) -> u8 {
        match mode {
            0 => MODE_DEFAULT,
            1 => MODE_PERFORMANCE,
            2 | 3 => MODE_COOL,
            m => m,
        }
    }
}

fn s<T>(r: bios::Result<T>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

impl Hal for Laptop {
    fn info(&mut self) -> Info {
        self.info.clone()
    }
    fn temperature(&mut self, source: &str) -> Option<u8> {
        let t = if source.eq_ignore_ascii_case("BIOS") {
            self.bios.temperature().ok()
        } else if self.ec.is_some() {
            self.ec_read(reg::parse(source)?)
        } else {
            match source {
                "CPUT" => self.zone.as_ref()?.read(),
                "GPTM" => self.nvml.as_ref()?.read(),
                _ => None,
            }
        };
        t.filter(|t| (1..=110).contains(t))
    }
    fn gpu_load(&mut self) -> Option<u8> {
        self.nvml.as_ref()?.utilization()
    }
    fn cpu_watts(&mut self) -> Option<f32> {
        self.amd_power.as_mut()?.sample()
    }
    fn gpu_watts(&mut self) -> Option<f32> {
        self.nvml.as_ref()?.power_watts()
    }
    fn gpu_power_limits(&mut self) -> Option<[f32; 3]> {
        self.nvml.as_ref()?.power_limits()
    }
    fn fans(&mut self) -> Fans {
        let countdown = self.ec_read(reg::XFCD);
        if let Some(ec) = &self.ec
            && let (Some(a), Some(b)) = (ec.read_word(reg::RPM1), ec.read_word(reg::RPM3))
            && a <= 8000
            && b <= 8000
            && a.max(b) > 0
        {
            let level = [a, b].map(|r| ((r + 50) / 100) as u8);
            return Fans {
                rpm: [a, b],
                level,
                countdown,
            };
        }
        // No driver, or a board without a tachometer in the usual place.
        let level = self.bios_level();
        Fans {
            rpm: level.map(|l| l as u16 * 100),
            level,
            countdown,
        }
    }
    fn set_levels(&mut self, v: [u8; 2], via_ec: bool) -> Res {
        self.level = None;
        if let (Some(ec), true) = (&self.ec, via_ec) {
            return (ec.write(reg::SRP1, v[0]) && ec.write(reg::SRP2, v[1]))
                .then_some(())
                .ok_or_else(|| "EC write failed".into());
        }
        if self.s_series {
            let _ = self.bios.fan_count();
            return s(self
                .bios
                .set_fan_level(if v == [0xFF; 2] { [0, 0] } else { v }));
        }
        s(self.bios.set_fan_level(v))
    }
    fn set_manual(&mut self, on: bool) {
        if let Some(ec) = &self.ec {
            ec.write(reg::OMCC, if on { 0x06 } else { 0x00 });
        }
    }
    fn set_countdown(&mut self, secs: u8) {
        if let Some(ec) = &self.ec {
            ec.write(reg::XFCD, secs);
        }
    }
    fn release_manual(&mut self) {
        // On 8E5F, calling 0x2E([0xFF, 0xFF]) / 0x1A leaves OMCC=0x06 and
        // XFCD=120s latched, holding the fan near its previous speed until cleared.
        if RELEASE_FF_BOARDS.contains(&self.info.board.as_str())
            && let Some(ec) = &self.ec
        {
            let omcc = ec.write(reg::OMCC, 0x00);
            let xfcd = ec.write(reg::XFCD, 0x00);
            crate::log!("release_manual OMCC=0({omcc}) XFCD=0({xfcd})");
        }
    }
    fn mode(&mut self) -> Option<u8> {
        let m = self.ec_read(reg::HPCM).or(self.last_mode)?;
        Some(self.common_mode(m))
    }
    fn set_mode(&mut self, mode: u8) -> Res {
        let native = self.native_mode(mode);
        let r = s(self.bios.set_fan_mode(native));
        if r.is_ok() {
            self.last_mode = Some(mode);
        }
        crate::log!(
            "native_mode {native:#04x} (legacy={}, s_series={}): {}",
            self.legacy_modes,
            self.s_series,
            if r.is_ok() { "ok" } else { "err" }
        );
        r
    }
    fn max(&mut self) -> bool {
        self.bios.max_fan().unwrap_or(false)
    }
    fn set_max(&mut self, on: bool) -> Res {
        s(self.bios.set_max_fan(on))
    }
    fn off(&mut self) -> bool {
        self.ec_read(reg::SFAN) == Some(2)
    }
    fn set_off(&mut self, on: bool) -> Res {
        let ec = self.ec.as_ref().ok_or("EC driver required")?;
        if ec.write(reg::SFAN, if on { 2 } else { 0 }) {
            Ok(())
        } else {
            Err("EC write failed".into())
        }
    }
    fn gpu_power(&mut self) -> Option<GpuPower> {
        self.bios.gpu_power().ok()
    }
    fn set_gpu_power(&mut self, level: GpuLevel) -> Res {
        s(self.bios.set_gpu_power(gpu_bits(level)))
    }
    fn gpu_mode(&mut self) -> u8 {
        self.bios.gpu_mode()
    }
    fn set_gpu_mode(&mut self, discrete: bool) -> Res {
        let optimus = if self.info.system.gpu_switch & 0x08 != 0 {
            2
        } else {
            0
        };
        s(self.bios.set_gpu_mode(if discrete { 1 } else { optimus }))
    }
    fn backlight(&mut self) -> Option<bool> {
        self.bios.backlight().ok()
    }
    fn set_backlight(&mut self, on: bool) -> Res {
        s(self.bios.set_backlight(on))
    }
    fn colors(&mut self) -> Option<Colors> {
        self.bios.colors().ok().flatten()
    }
    fn set_colors(&mut self, c: &Colors) -> Res {
        s(self.bios.set_colors(c))
    }
    fn throttling(&mut self) -> bool {
        self.bios.throttling() == 1
    }
    fn adapter(&mut self) -> u8 {
        self.bios.adapter().unwrap_or(0)
    }
}

/// A made-up laptop with a believable thermal response.
pub struct Demo {
    start: Instant,
    level: [u8; 2],
    auto: bool,
    max: bool,
    off: bool,
    mode: u8,
    gpu: GpuLevel,
    discrete: bool,
    light: bool,
    colors: Colors,
}
impl Default for Demo {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            level: [24, 22],
            auto: true,
            max: false,
            off: false,
            mode: MODE_DEFAULT,
            gpu: GpuLevel::Maximum,
            discrete: false,
            light: true,
            colors: [
                [0x0F, 0x84, 0xFA],
                [0x71, 0x0F, 0xFA],
                [0xF9, 0x35, 0x0F],
                [0xFA, 0xAC, 0x0F],
            ],
        }
    }
}
impl Demo {
    fn temp(&self, base: f32, swing: f32, phase: f32) -> u8 {
        let t = self.start.elapsed().as_secs_f32() + 400.0;
        (base + swing * ((t / 17.0 + phase).sin() + 0.4 * (t / 5.3 + phase).sin())) as u8
    }
}
impl Hal for Demo {
    fn info(&mut self) -> Info {
        Info {
            model: "OMEN by HP Laptop 16 (demo)".into(),
            board: "DEMO".into(),
            bios_version: "F.00".into(),
            born: "20240101".into(),
            system: SystemData {
                thermal_policy: 1,
                support: 1,
                pl4: 215,
                gpu_switch: 0x0C,
                ..Default::default()
            },
            driver: Driver::PawnIo,
            backlight: true,
            colors: true,
            numpad: true,
            gpu_power: true,
            gpu_switch: true,
        }
    }
    fn temperature(&mut self, source: &str) -> Option<u8> {
        Some(match source {
            "CPUT" => self.temp(66.0, 9.0, 0.0),
            "GPTM" => self.temp(58.0, 6.0, 1.3),
            "BIOS" => 38,
            "RTMP" => self.temp(52.0, 2.0, 2.0),
            "TMP1" => self.temp(47.0, 2.0, 0.5),
            "TNT3" => 41,
            "TNT5" => 44,
            _ => return None,
        })
    }
    fn fans(&mut self) -> Fans {
        let target = if self.off {
            [0, 0]
        } else if self.max {
            [55, 57]
        } else if self.auto {
            [self.temp(30.0, 5.0, 0.0), self.temp(28.0, 4.0, 1.0)]
        } else {
            self.level
        };
        let jitter = self.start.elapsed().as_millis() as u16 % 40;
        Fans {
            rpm: target.map(|l| if l == 0 { 0 } else { l as u16 * 100 + jitter }),
            level: target,
            countdown: (!self.auto).then_some(90),
        }
    }
    fn set_levels(&mut self, v: [u8; 2], _: bool) -> Res {
        self.auto = v == [0xFF; 2];
        if !self.auto {
            self.level = [v[0].min(58), v[1].min(56)];
        }
        Ok(())
    }
    fn set_manual(&mut self, _: bool) {}
    fn set_countdown(&mut self, _: u8) {}
    fn mode(&mut self) -> Option<u8> {
        Some(self.mode)
    }
    fn set_mode(&mut self, m: u8) -> Res {
        self.mode = m;
        Ok(())
    }
    fn max(&mut self) -> bool {
        self.max
    }
    fn set_max(&mut self, on: bool) -> Res {
        self.max = on;
        Ok(())
    }
    fn off(&mut self) -> bool {
        self.off
    }
    fn set_off(&mut self, on: bool) -> Res {
        self.off = on;
        Ok(())
    }
    fn gpu_power(&mut self) -> Option<GpuPower> {
        Some(gpu_bits(self.gpu))
    }
    fn set_gpu_power(&mut self, l: GpuLevel) -> Res {
        self.gpu = l;
        Ok(())
    }
    fn gpu_mode(&mut self) -> u8 {
        self.discrete as u8
    }
    fn set_gpu_mode(&mut self, d: bool) -> Res {
        self.discrete = d;
        Ok(())
    }
    fn backlight(&mut self) -> Option<bool> {
        Some(self.light)
    }
    fn set_backlight(&mut self, on: bool) -> Res {
        self.light = on;
        Ok(())
    }
    fn colors(&mut self) -> Option<Colors> {
        Some(self.colors)
    }
    fn set_colors(&mut self, c: &Colors) -> Res {
        self.colors = *c;
        Ok(())
    }
    fn throttling(&mut self) -> bool {
        false
    }
    fn adapter(&mut self) -> u8 {
        1
    }
}

/// Passes everything through and writes each change and its result to the log.
pub struct Logged<H>(pub H);

fn note(what: String, r: Res) -> Res {
    match &r {
        Ok(()) => crate::log!("{what}: ok"),
        Err(e) => crate::log!("{what}: FAILED {e}"),
    }
    r
}

impl<H: Hal> Hal for Logged<H> {
    fn info(&mut self) -> Info {
        let i = self.0.info();
        crate::log!(
            "{} board {} BIOS {} driver {:?} system {:?}",
            i.model,
            i.board,
            i.bios_version,
            i.driver,
            i.system
        );
        i
    }
    fn temperature(&mut self, source: &str) -> Option<u8> {
        self.0.temperature(source)
    }
    fn gpu_load(&mut self) -> Option<u8> {
        self.0.gpu_load()
    }
    fn cpu_watts(&mut self) -> Option<f32> {
        self.0.cpu_watts()
    }
    fn gpu_watts(&mut self) -> Option<f32> {
        self.0.gpu_watts()
    }
    fn gpu_power_limits(&mut self) -> Option<[f32; 3]> {
        self.0.gpu_power_limits()
    }
    fn fans(&mut self) -> Fans {
        self.0.fans()
    }
    fn set_levels(&mut self, v: [u8; 2], via_ec: bool) -> Res {
        let r = self.0.set_levels(v, via_ec);
        note(format!("levels {v:?} via_ec={via_ec}"), r)
    }
    fn set_manual(&mut self, on: bool) {
        crate::log!("manual {on}");
        self.0.set_manual(on)
    }
    fn set_countdown(&mut self, secs: u8) {
        self.0.set_countdown(secs)
    }
    fn release_manual(&mut self) {
        self.0.release_manual()
    }
    fn mode(&mut self) -> Option<u8> {
        self.0.mode()
    }
    fn set_mode(&mut self, mode: u8) -> Res {
        let r = self.0.set_mode(mode);
        note(format!("mode {mode:#04x}"), r)
    }
    fn max(&mut self) -> bool {
        self.0.max()
    }
    fn set_max(&mut self, on: bool) -> Res {
        let r = self.0.set_max(on);
        note(format!("max switch {on}"), r)
    }
    fn off(&mut self) -> bool {
        self.0.off()
    }
    fn set_off(&mut self, on: bool) -> Res {
        let r = self.0.set_off(on);
        note(format!("fans off {on}"), r)
    }
    fn gpu_power(&mut self) -> Option<GpuPower> {
        self.0.gpu_power()
    }
    fn set_gpu_power(&mut self, level: GpuLevel) -> Res {
        let r = self.0.set_gpu_power(level);
        note(format!("gpu power {level:?}"), r)
    }
    fn gpu_mode(&mut self) -> u8 {
        self.0.gpu_mode()
    }
    fn set_gpu_mode(&mut self, discrete: bool) -> Res {
        let r = self.0.set_gpu_mode(discrete);
        note(format!("gpu mode discrete={discrete}"), r)
    }
    fn backlight(&mut self) -> Option<bool> {
        self.0.backlight()
    }
    fn set_backlight(&mut self, on: bool) -> Res {
        let r = self.0.set_backlight(on);
        note(format!("backlight {on}"), r)
    }
    fn colors(&mut self) -> Option<Colors> {
        self.0.colors()
    }
    fn set_colors(&mut self, c: &Colors) -> Res {
        let r = self.0.set_colors(c);
        note(format!("colors {c:?}"), r)
    }
    fn throttling(&mut self) -> bool {
        self.0.throttling()
    }
    fn adapter(&mut self) -> u8 {
        self.0.adapter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_8e5f_uses_current_modes_and_ff_release() {
        assert!(CURRENT_MODE_BOARDS.contains(&"8E5F"));
        assert!(!is_s_series("8E5F"));
        assert!(uses_auto_curve("8E5F"));
        assert!(!uses_auto_curve("DEMO"));
    }
}
