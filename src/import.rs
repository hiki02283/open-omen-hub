//! Reads fan programs, colour presets and settings from an `OmenMon.xml`.

use std::path::{Path, PathBuf};

use roxmltree::{Document, Node};

use crate::config::*;

/// Applies an OmenMon configuration on top of `cfg`.
/// Returns how many programs and presets were imported.
pub fn omenmon(xml: &str, cfg: &mut Config) -> Result<(usize, usize), String> {
    let doc = Document::parse(xml).map_err(|e| e.to_string())?;
    let root = find(doc.root_element(), "Config").ok_or("no <Config> element")?;
    let text = |n: &str| find(root, n).and_then(|n| n.text()).map(str::trim);
    let flag = |n: &str| text(n).map(|t| t.eq_ignore_ascii_case("true"));

    let mut programs = Vec::new();
    for p in find(root, "FanPrograms")
        .iter()
        .flat_map(|n| elements(*n, "Program"))
    {
        let Some(name) = p.attribute("Name") else {
            continue;
        };
        let mut points = Vec::new();
        for l in elements(p, "Level") {
            let num = |n| find(l, n)?.text()?.trim().parse::<u8>().ok();
            let temp = l
                .attribute("Temperature")
                .and_then(|t| t.trim().parse().ok());
            if let (Some(temp), Some(cpu), Some(gpu)) = (temp, num("Cpu"), num("Gpu")) {
                points.push(Point { temp, cpu, gpu });
            }
        }
        if points.is_empty() {
            continue;
        }
        programs.push(Program {
            name: name.to_owned(),
            fan_mode: find(p, "FanMode")
                .and_then(|n| parse_mode(n.text()?.trim()))
                .unwrap_or(MODE_DEFAULT),
            gpu_power: find(p, "GpuPower")
                .and_then(|n| gpu(n.text()?))
                .unwrap_or_default(),
            points,
        });
    }
    let mut presets = Vec::new();
    for p in find(root, "ColorPresets")
        .iter()
        .flat_map(|n| elements(*n, "Preset"))
    {
        if let (Some(name), Some(c)) = (p.attribute("Name"), p.text().and_then(parse_colors)) {
            presets.push(Preset {
                name: name.to_owned(),
                colors: format_colors(&c),
            });
        }
    }

    let counts = (programs.len(), presets.len());
    for p in programs {
        match cfg.programs.iter_mut().find(|q| q.name == p.name) {
            Some(q) => *q = p,
            None => cfg.programs.push(p),
        }
    }
    for p in presets {
        match cfg.presets.iter_mut().find(|q| q.name == p.name) {
            Some(q) => *q = p,
            None => cfg.presets.push(p),
        }
    }

    if let Some(v) = flag("AutoConfig") {
        cfg.apply_on_start = v;
    }
    if let Some(v) = text("FanProgramDefault") {
        cfg.default_program = v.into();
    }
    if let Some(v) = text("FanProgramDefaultAlt") {
        cfg.battery_program = v.into();
    }
    if let Some(v) = text("GpuPowerDefault").and_then(gpu) {
        cfg.startup_gpu_power = v;
    }
    if let Some(v) = flag("FanProgramSuspend") {
        cfg.release_on_sleep = v;
    }
    if let Some(v) = flag("FanLevelNeedManual") {
        cfg.level_needs_manual = v;
    }
    if let Some(v) = flag("FanLevelUseEc") {
        cfg.level_via_ec = v;
    }
    if let Some(v) = flag("GuiDynamicIcon") {
        cfg.tray_temperature = v;
    }
    if let Some(v) = flag("GuiDynamicIconHasBackground") {
        cfg.tray_background = v;
    }
    if let Some(v) = text("FanLevelMax").and_then(|t| t.parse().ok()) {
        cfg.fan_max = v;
    }
    if let Some(v) = text("FanLevelMin").and_then(|t| t.parse().ok()) {
        cfg.fan_min = v;
    }
    if let Some(v) = text("PresetRefreshRateHigh").and_then(|t| t.parse().ok()) {
        cfg.refresh_high = v;
    }
    if let Some(v) = text("PresetRefreshRateLow").and_then(|t| t.parse().ok()) {
        cfg.refresh_low = v;
    }
    if let Some(k) = find(root, "KeyCustomAction") {
        let t = |n| {
            find(k, n)
                .and_then(|n| n.text())
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        if !t("ExecCmd").is_empty() {
            cfg.key_command = t("ExecCmd");
            cfg.key_args = t("ExecArgs");
            cfg.key_minimized = t("Minimized").eq_ignore_ascii_case("true");
        }
        if t("Enabled").eq_ignore_ascii_case("true") {
            cfg.key_action = KeyAction::Command;
        }
    }
    if flag("KeyToggleFanProgram") == Some(true) {
        cfg.key_action = KeyAction::Cycle;
    }
    let sensors: Vec<_> = find(root, "Temperature")
        .iter()
        .flat_map(|n| elements(*n, "Sensor"))
        .filter_map(|s| {
            Some(Sensor {
                source: s.attribute("Name")?.to_owned(),
                used: !s
                    .attribute("Use")
                    .is_some_and(|u| u.eq_ignore_ascii_case("false")),
            })
        })
        .collect();
    if !sensors.is_empty() {
        cfg.sensors = sensors;
    }
    cfg.sanitize();
    Ok(counts)
}

/// Looks for OmenMon's configuration where its autostart task points to,
/// then in the usual places.
pub fn locate() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = crate::os::task_executable("OmenMon")
        .and_then(|p| p.parent().map(Path::to_owned))
        .into_iter()
        .collect();
    for (var, sub) in [
        ("USERPROFILE", "OmenMon"),
        ("ProgramFiles", "OmenMon"),
        ("LOCALAPPDATA", "OmenMon"),
    ] {
        if let Some(d) = std::env::var_os(var) {
            dirs.push(PathBuf::from(d).join(sub));
        }
    }
    dirs.into_iter()
        .map(|d| d.join("OmenMon.xml"))
        .find(|p| p.is_file())
}

fn gpu(s: &str) -> Option<GpuLevel> {
    match s.trim().to_ascii_lowercase().as_str() {
        "minimum" => Some(GpuLevel::Minimum),
        "medium" => Some(GpuLevel::Medium),
        "maximum" => Some(GpuLevel::Maximum),
        _ => None,
    }
}
fn find<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(name))
}
fn elements<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(move |c| c.has_tag_name(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports() {
        let xml = r#"<?xml version="1.0"?><OmenMon><Config><AutoConfig>true</AutoConfig>
          <ColorPresets><Preset Name="X">0000FF:00FF00:FF0000:FFFFFF</Preset><Preset Name="bad">1</Preset></ColorPresets>
          <FanProgramDefault>Mine</FanProgramDefault>
          <FanPrograms><Program Name="Mine"><FanMode>Cool</FanMode><GpuPower>Medium</GpuPower>
            <Level Temperature="50"><Cpu>30</Cpu><Gpu>31</Gpu></Level>
            <Level Temperature="00"><Cpu>00</Cpu><Gpu>00</Gpu></Level></Program></FanPrograms>
          <Temperature><Sensor Name="CPUT" Source="EC"/><Sensor Name="BIOS" Source="BIOS" Use="false"/></Temperature>
          </Config></OmenMon>"#;
        let mut c = Config::default();
        assert_eq!(omenmon(xml, &mut c), Ok((1, 1)));
        let p = c.program("Mine").unwrap();
        assert_eq!((p.fan_mode, p.gpu_power), (MODE_COOL, GpuLevel::Medium));
        assert_eq!(p.points[0].temp, 0);
        assert_eq!(
            p.points[1],
            Point {
                temp: 50,
                cpu: 30,
                gpu: 31
            }
        );
        assert!(c.apply_on_start && c.default_program == "Mine");
        assert_eq!(c.sensors.len(), 2);
        assert!(!c.sensors[1].used);
    }
    #[test]
    fn rejects_garbage() {
        assert!(omenmon("hello", &mut Config::default()).is_err());
    }
}
