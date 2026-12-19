//! User settings, stored as TOML in `%APPDATA%\OpenOmenHub\config.toml`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::bios::Colors;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Auto,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuLevel {
    /// Base TGP.
    #[default]
    Minimum,
    /// Custom TGP.
    Medium,
    /// Custom TGP and Dynamic Boost.
    Maximum,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyAction {
    #[default]
    Panel,
    Window,
    Cycle,
    Command,
    None,
}

/// Fan performance modes understood by the BIOS.
pub const FAN_MODES: &[(&str, u8)] = &[
    ("Default", 0x30),
    ("Performance", 0x31),
    ("Cool", 0x50),
    ("L0", 0x10),
    ("L1", 0x20),
    ("L3", 0x40),
    ("L5", 0x11),
    ("L6", 0x21),
    ("LegacyDefault", 0x00),
    ("LegacyPerformance", 0x01),
    ("LegacyCool", 0x02),
    ("LegacyQuiet", 0x03),
    ("LegacyExtreme", 0x04),
];
pub const MODE_DEFAULT: u8 = 0x30;
pub const MODE_PERFORMANCE: u8 = 0x31;
pub const MODE_COOL: u8 = 0x50;

pub fn mode_name(mode: u8) -> String {
    FAN_MODES
        .iter()
        .find(|(_, v)| *v == mode)
        .map_or_else(|| format!("0x{mode:02X}"), |(n, _)| (*n).to_owned())
}
pub fn parse_mode(s: &str) -> Option<u8> {
    let alias = match s.to_ascii_uppercase().as_str() {
        "L2" => "Default",
        "L4" => "Cool",
        "L7" => "Performance",
        "L8" => "LegacyExtreme",
        _ => s,
    };
    FAN_MODES
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(alias))
        .map(|(_, v)| *v)
        .or_else(|| u8::from_str_radix(s.strip_prefix("0x")?, 16).ok())
}

mod mode_serde {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(v: &u8, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::mode_name(*v))
    }
    pub fn deserialize<'d, D: Deserializer<'d>>(d: D) -> Result<u8, D::Error> {
        let s = String::deserialize(d)?;
        super::parse_mode(&s).ok_or_else(|| D::Error::custom("unknown fan mode"))
    }
}

/// One point of a fan curve: from `temp` °C on, run at these levels (×100 rpm).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub temp: u8,
    pub cpu: u8,
    pub gpu: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    #[serde(with = "mode_serde")]
    pub fan_mode: u8,
    #[serde(default)]
    pub gpu_power: GpuLevel,
    pub points: Vec<Point>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    /// `RRGGBB` for right, middle, left and WASD zones, joined with `:`.
    pub colors: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sensor {
    /// EC register name or number, or `BIOS`.
    pub source: String,
    /// Whether fan programs take this sensor into account.
    pub used: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// A code such as "de", or "auto" for the language of Windows.
    pub language: String,
    pub theme: Theme,
    /// Apply `default_program` and `startup_gpu_power` when Open Omen Hub starts.
    pub apply_on_start: bool,
    pub default_program: String,
    /// Program to switch to on battery; empty keeps the current one.
    pub battery_program: String,
    pub startup_gpu_power: GpuLevel,
    /// Hand the fans back to the firmware while the laptop sleeps.
    pub release_on_sleep: bool,

    pub tray_temperature: bool,
    pub tray_background: bool,
    pub taskbar_widget: bool,
    pub stay_on_top: bool,
    pub notifications: bool,

    /// Win+F8 full speed, Win+F9 next cooling mode, Win+F10 quick panel.
    pub hotkeys: bool,
    pub key_action: KeyAction,
    pub key_command: String,
    pub key_args: String,
    pub key_minimized: bool,
    /// Work around the colour/brightness bug after an Advanced Optimus switch.
    pub optimus_fix: bool,

    pub refresh_high: u32,
    pub refresh_low: u32,

    /// Highest and lowest fan level, ×100 rpm.
    pub fan_max: u8,
    pub fan_min: u8,
    /// Interpolate between curve points instead of stepping.
    pub smooth: bool,
    /// How far (°C) the temperature must fall before the fans slow down.
    pub hysteresis: u8,
    /// Write fan levels through the EC rather than the BIOS.
    pub level_via_ec: bool,
    /// Switch the EC to manual mode before setting levels (some models).
    pub level_needs_manual: bool,
    /// Seconds between samples with the window open / in the background.
    pub interval_visible: u32,
    pub interval_background: u32,

    pub sensors: Vec<Sensor>,
    pub programs: Vec<Program>,
    pub presets: Vec<Preset>,
}

fn program(name: &str, mode: u8, gpu: GpuLevel, points: &[(u8, u8, u8)]) -> Program {
    Program {
        name: name.into(),
        fan_mode: mode,
        gpu_power: gpu,
        points: points
            .iter()
            .map(|&(temp, cpu, gpu)| Point { temp, cpu, gpu })
            .collect(),
    }
}

impl Default for Config {
    fn default() -> Self {
        let sensor = |s: &str, used| Sensor {
            source: s.into(),
            used,
        };
        let preset = |n: &str, c: &str| Preset {
            name: n.into(),
            colors: c.into(),
        };
        Self {
            language: "auto".into(),
            theme: Theme::Auto,
            apply_on_start: false,
            default_program: "Power".into(),
            battery_program: "Silent".into(),
            startup_gpu_power: GpuLevel::Maximum,
            release_on_sleep: true,
            tray_temperature: true,
            tray_background: false,
            taskbar_widget: true,
            stay_on_top: false,
            notifications: true,
            hotkeys: true,
            key_action: KeyAction::Panel,
            key_command: String::new(),
            key_args: String::new(),
            key_minimized: true,
            optimus_fix: false,
            refresh_high: 0,
            refresh_low: 60,
            fan_max: 55,
            fan_min: 20,
            smooth: true,
            hysteresis: 3,
            level_via_ec: false,
            level_needs_manual: false,
            interval_visible: 1,
            interval_background: 3,
            sensors: vec![
                sensor("CPUT", true),
                sensor("GPTM", true),
                sensor("BIOS", false),
                sensor("RTMP", true),
                sensor("TMP1", true),
                sensor("TNT2", true),
                sensor("TNT3", true),
                sensor("TNT4", true),
                sensor("TNT5", true),
            ],
            programs: vec![
                program(
                    "Silent",
                    MODE_DEFAULT,
                    GpuLevel::Minimum,
                    &[
                        (0, 21, 0),
                        (50, 25, 0),
                        (55, 25, 25),
                        (60, 30, 30),
                        (65, 35, 35),
                        (70, 40, 40),
                        (75, 45, 45),
                        (80, 50, 50),
                        (85, 55, 57),
                    ],
                ),
                program(
                    "Power",
                    MODE_PERFORMANCE,
                    GpuLevel::Maximum,
                    &[
                        (0, 0, 0),
                        (36, 21, 0),
                        (39, 22, 22),
                        (45, 24, 26),
                        (51, 26, 29),
                        (57, 30, 33),
                        (63, 34, 37),
                        (69, 38, 43),
                        (75, 44, 49),
                        (81, 50, 55),
                        (84, 55, 57),
                    ],
                ),
            ],
            presets: vec![
                preset("Amber", "FF8800:FF8800:FF8800:FF8800"),
                preset("White", "FFFFFF:FFFFFF:FFFFFF:FFFFFF"),
                preset("Pink", "FF007F:FF007F:FF007F:FF007F"),
                preset("OMEN", "0F84FA:710FFA:F9350F:FAAC0F"),
                preset("Ice", "0080FF:00C8FF:00FFD0:FFFFFF"),
                preset("Ember", "FF0000:FF3000:FF8800:FFFFFF"),
            ],
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        // A config.toml next to the executable makes the install portable.
        if let Ok(exe) = std::env::current_exe() {
            let local = exe.with_file_name("config.toml");
            if local.exists() {
                return local;
            }
        }
        let base = std::env::var_os("APPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from);
        base.join("OpenOmenHub").join("config.toml")
    }

    /// Loads the settings. A damaged file is kept as `config.bad.toml`.
    pub fn load() -> (Self, bool) {
        let path = Self::path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return (Self::default(), true);
        };
        match toml::from_str::<Self>(&text) {
            Ok(mut c) => {
                c.sanitize();
                (c, false)
            }
            Err(_) => {
                let _ = std::fs::rename(&path, path.with_file_name("config.bad.toml"));
                (Self::default(), false)
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        // Write aside and rename, so a crash cannot leave half a file behind.
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    }

    /// Forces every value that reaches the hardware into a valid range.
    pub fn sanitize(&mut self) {
        self.fan_max = self.fan_max.clamp(30, 70);
        self.fan_min = self.fan_min.clamp(10, 25);
        self.hysteresis = self.hysteresis.min(10);
        self.interval_visible = self.interval_visible.clamp(1, 10);
        self.interval_background = self.interval_background.clamp(2, 15);
        for p in &mut self.programs {
            p.points.sort_by_key(|p| p.temp);
            p.points.dedup_by_key(|p| p.temp);
            for pt in &mut p.points {
                pt.temp = pt.temp.min(100);
                pt.cpu = pt.cpu.min(70);
                pt.gpu = pt.gpu.min(70);
            }
            if p.points.is_empty() {
                p.points.push(Point {
                    temp: 0,
                    cpu: 30,
                    gpu: 30,
                });
            }
        }
        self.presets.retain(|p| parse_colors(&p.colors).is_some());
    }

    pub fn program(&self, name: &str) -> Option<&Program> {
        self.programs.iter().find(|p| p.name == name)
    }
}

pub fn parse_colors(s: &str) -> Option<Colors> {
    let mut c = Colors::default();
    let mut parts = s.split(':');
    for zone in &mut c {
        *zone = parse_rgb(parts.next()?)?;
    }
    parts.next().is_none().then_some(c)
}
pub fn parse_rgb(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}
pub fn format_colors(c: &Colors) -> String {
    c.map(|[r, g, b]| format!("{r:02X}{g:02X}{b:02X}"))
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let c = Config::default();
        let back: Config = toml::from_str(&toml::to_string_pretty(&c).unwrap()).unwrap();
        assert_eq!(c, back);
    }
    #[test]
    fn partial_file_uses_defaults() {
        let c: Config = toml::from_str("apply_on_start = true").unwrap();
        assert!(c.apply_on_start && c.programs.len() == 2);
    }
    #[test]
    fn colors() {
        let s = "0F84FA:710FFA:F9350F:FAAC0F";
        assert_eq!(format_colors(&parse_colors(s).unwrap()), s);
        assert!(parse_colors("FFFFFF").is_none());
        assert!(parse_colors("FFFFFF:FFFFFF:FFFFFF:FFFFFF:FFFFFF").is_none());
        assert!(parse_rgb("ğğğ").is_none());
    }
    #[test]
    fn mode_aliases() {
        assert_eq!(parse_mode("l7"), Some(MODE_PERFORMANCE));
        assert_eq!(parse_mode("performance"), Some(MODE_PERFORMANCE));
        assert_eq!(parse_mode("0x31"), Some(MODE_PERFORMANCE));
        assert_eq!(parse_mode("nope"), None);
    }
}
