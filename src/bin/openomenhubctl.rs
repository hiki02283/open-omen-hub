//! Command-line companion: BIOS and EC access, monitoring, fan programs.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use open_omen_hub::bios::ComGuard;
use open_omen_hub::config::{self, Config, FAN_MODES, GpuLevel};
use open_omen_hub::ec::reg;
use open_omen_hub::engine::{Control, Engine, Link, lock};
use open_omen_hub::hal::{Hal, Laptop, gpu_level};
use open_omen_hub::{engine::Cmd, os};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::core::BOOL;

const USAGE: &str = "\
openomenhubctl - command-line control for HP OMEN and Victus laptops

USAGE (from an elevated terminal)
  openomenhubctl info                     Everything the BIOS and EC report
  openomenhubctl watch                    Live temperatures and fan speeds

  openomenhubctl fan auto [MODE]          Firmware control (Default, Performance, Cool, ...)
  openomenhubctl fan max on|off           Maximum fan speed
  openomenhubctl fan off on|off           Stop the fans (EC driver needed)
  openomenhubctl fan set CPU GPU          Fan levels x100 rpm; reverts after 120 s
  openomenhubctl fan table                Firmware fan table
  openomenhubctl fan table F1,F2,T ...    Replace it (no effect on most laptops)
  openomenhubctl program                  List fan programs
  openomenhubctl program NAME             Run a fan program until Ctrl+C

  openomenhubctl gpu power min|med|max    GPU power level
  openomenhubctl gpu mode hybrid|discrete Graphics mode, after a reboot
  openomenhubctl cpu pl1|pl4|gpu WATTS    CPU power limits
  openomenhubctl xmp on|off               Memory profile
  openomenhubctl idle on|off              Idle mode

  openomenhubctl light on|off             Keyboard backlight
  openomenhubctl color PRESET|C:C:C:C     Zone colours RRGGBB: right:middle:left:WASD
  openomenhubctl anim [HEX]               LED animation table

  openomenhubctl ec                       Dump all EC registers
  openomenhubctl ec REG[=VALUE] ...       Read or write; REG(2) for a 16-bit word
  openomenhubctl ec watch [FILE]          Report register changes, optionally to a file
  openomenhubctl autostart [on|off]       Start Open Omen Hub with Windows

Writing EC registers directly can crash or damage the machine.
";

static STOP: AtomicBool = AtomicBool::new(false);
unsafe extern "system" fn on_ctrl(_: u32) -> BOOL {
    STOP.store(true, Ordering::SeqCst);
    BOOL(1)
}
fn stopped() -> bool {
    STOP.load(Ordering::SeqCst)
}
fn pause(seconds: u32) {
    for _ in 0..seconds * 10 {
        if !stopped() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

type Res<T = ()> = Result<T, String>;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Err(e) = run(&args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run(args: &[&str]) -> Res {
    if matches!(args, [] | ["help" | "-h" | "--help" | "/?"]) {
        print!("{USAGE}");
        return Ok(());
    }
    if matches!(args, ["version" | "-V" | "--version"]) {
        println!("openomenhubctl {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if !os::is_elevated() {
        return Err("administrator rights are required; use an elevated terminal".into());
    }
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(on_ctrl), true);
    }
    let (cfg, _) = Config::load();
    let _com = ComGuard::new();

    match args {
        ["program"] => {
            for p in &cfg.programs {
                println!(
                    "{} ({}, GPU {:?})",
                    p.name,
                    config::mode_name(p.fan_mode),
                    p.gpu_power
                );
                for q in &p.points {
                    println!("  {:>3} C  CPU {:>2}  GPU {:>2}", q.temp, q.cpu, q.gpu);
                }
            }
            return Ok(());
        }
        ["program", name] => return run_program(cfg, name),
        ["autostart"] => {
            println!("{}", if os::autostart_enabled() { "on" } else { "off" });
            return Ok(());
        }
        ["autostart", v] => return autostart(flag(v)?),
        _ => {}
    }

    let mut hw = Laptop::open()?;
    let s = |r: Result<(), open_omen_hub::bios::BiosError>| r.map_err(|e| e.to_string());
    match args {
        ["info"] => info(&mut hw, &cfg),
        ["watch"] => watch(&mut hw, &cfg),

        ["fan", "auto", rest @ ..] => {
            let name = rest.first().copied().unwrap_or("Default");
            let mode = config::parse_mode(name).ok_or_else(|| {
                let all: Vec<_> = FAN_MODES.iter().map(|(n, _)| *n).collect();
                format!("unknown mode; one of {}", all.join(", "))
            })?;
            let _ = hw.set_max(false);
            let _ = hw.set_levels([0xFF; 2], false);
            let r = hw.set_mode(mode);
            hw.release_manual();
            r
        }
        ["fan", "max", v] => hw.set_max(flag(v)?),
        ["fan", "off", v] => hw.set_off(flag(v)?),
        ["fan", "set", a, b] => {
            let v = [number(a)?, number(b)?];
            if v.iter().any(|v| *v > 70) {
                return Err("levels go up to 70".into());
            }
            hw.set_levels(v, cfg.level_via_ec)
        }
        ["fan", "table"] => {
            let d = hw.bios().fan_table().map_err(|e| e.to_string())?;
            println!("{} fans, {} levels", d[0], d[1]);
            for l in d[2..].as_chunks::<3>().0.iter().take(d[1] as usize) {
                println!("  {:>3} C  {:>2} {:>2}", l[2], l[0], l[1]);
            }
            Ok(())
        }
        ["fan", "table", levels @ ..] => {
            let mut t = Vec::new();
            for l in levels {
                let v: Vec<u8> = l.split(',').map(number).collect::<Res<_>>()?;
                t.push(<[u8; 3]>::try_from(v).map_err(|_| "expected F1,F2,T")?);
            }
            if t.len() > 14 {
                return Err("at most 14 levels".into());
            }
            s(hw.bios().set_fan_table(&t))
        }

        ["gpu", "power", v] => hw.set_gpu_power(match *v {
            "min" | "minimum" => GpuLevel::Minimum,
            "med" | "medium" => GpuLevel::Medium,
            "max" | "maximum" => GpuLevel::Maximum,
            _ => return Err("expected min, med or max".into()),
        }),
        ["gpu", "mode", v] => {
            hw.set_gpu_mode(match *v {
                "hybrid" | "optimus" => false,
                "discrete" => true,
                _ => return Err("expected hybrid or discrete".into()),
            })?;
            println!("Restart Windows to apply the change.");
            Ok(())
        }
        // Undocumented: raw BIOS call, for porting to new models.
        ["raw", cmd, kind, out, rest @ ..] => {
            let input: Vec<u8> = rest.iter().map(|b| number(b)).collect::<Res<_>>()?;
            let t = std::time::Instant::now();
            let input = (!input.is_empty()).then_some(&input[..]);
            let r = hw.bios().call(
                number(cmd)?,
                number(kind)?,
                input,
                number::<u32>(out)? as usize,
            );
            println!(
                "{} in {:?}",
                r.map_or_else(|e| e.to_string(), |d| hex(&d)),
                t.elapsed()
            );
            Ok(())
        }
        ["cpu", which, w] => {
            let w = number(w)?;
            s(hw.bios().set_cpu_power(match *which {
                "pl1" => [w, w, 0xFF, 0xFF],
                "pl4" => [0xFF, 0xFF, w, 0xFF],
                "gpu" => [0xFF, 0xFF, 0xFF, w],
                _ => return Err("expected pl1, pl4 or gpu".into()),
            }))
        }
        ["xmp", v] => s(hw.bios().set_xmp(flag(v)?)),
        ["idle", v] => s(hw.bios().set_idle(flag(v)?)),

        ["light", v] => hw.set_backlight(flag(v)?),
        ["color", v] => {
            let preset = cfg.presets.iter().find(|p| p.name.eq_ignore_ascii_case(v));
            let c = config::parse_colors(preset.map_or(v, |p| &p.colors))
                .ok_or("expected a preset name or RRGGBB:RRGGBB:RRGGBB:RRGGBB")?;
            hw.set_colors(&c)
        }
        ["anim"] => {
            println!(
                "{}",
                hex(&hw.bios().anim_table().map_err(|e| e.to_string())?)
            );
            Ok(())
        }
        ["anim", v] => {
            if !v.is_ascii() || v.len() % 2 != 0 || v.len() > 256 {
                return Err("expected up to 128 bytes as hex".into());
            }
            let b = (0..v.len() / 2).map(|i| u8::from_str_radix(&v[i * 2..i * 2 + 2], 16));
            let b: Vec<u8> = b.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
            s(hw.bios().set_anim_table(&b))
        }

        ["ec"] => ec_dump(&hw),
        ["ec", "watch", rest @ ..] => ec_watch(&hw, rest.first().copied()),
        ["ec", regs @ ..] => regs.iter().try_for_each(|r| ec_one(&hw, r)),
        _ => Err("unknown command, see openomenhubctl help".into()),
    }
}

fn flag(s: &str) -> Res<bool> {
    match s.to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" => Ok(true),
        "off" | "0" | "false" | "no" => Ok(false),
        _ => Err("expected on or off".into()),
    }
}
fn number<T: TryFrom<u32>>(s: &str) -> Res<T> {
    let n = match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    };
    n.and_then(|n| T::try_from(n).ok())
        .ok_or_else(|| format!("not a valid number: {s}"))
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02X}")).collect()
}

fn autostart(on: bool) -> Res {
    if !on {
        return os::set_autostart(false);
    }
    // The task has to start the windowed program, not this one.
    let gui = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("OpenOmenHub.exe");
    if !gui.exists() {
        return Err("OpenOmenHub.exe is not next to openomenhubctl.exe".into());
    }
    os::set_autostart_for(&gui)
}

fn info(hw: &mut Laptop, cfg: &Config) -> Res {
    let i = hw.info();
    println!("Model            {}", i.model);
    println!("Board            {}", i.board);
    println!("BIOS             {}  (born {})", i.bios_version, i.born);
    println!("System data      {:?}", i.system);
    println!("EC driver        {:?}", i.driver);
    println!(
        "Backlight        {} (four zones: {}, numpad: {})",
        i.backlight, i.colors, i.numpad
    );
    println!("Backlight on     {:?}", hw.backlight());
    println!(
        "Colours          {:?}",
        hw.colors().map(|c| config::format_colors(&c))
    );
    println!(
        "GPU power        {:?} {:?}",
        hw.gpu_power().map(gpu_level),
        hw.gpu_power()
    );
    println!(
        "GPU mode         {} (switchable: {})",
        hw.gpu_mode(),
        i.gpu_switch
    );
    println!("Adapter          {}", hw.adapter());
    println!("Throttling       {}", hw.bios().throttling());
    println!("Overclocking     {}", hw.bios().has_overclock());
    println!("Memory profile   {}", hw.bios().has_memory_overclock());
    println!(
        "Fan count/type   {:?} {:02x?}",
        hw.bios().fan_count(),
        hw.bios().fan_type()
    );
    println!("Fan mode         {:?}", hw.mode().map(config::mode_name));
    println!("Max fan / off    {} / {}", hw.max(), hw.off());
    let t = std::time::Instant::now();
    println!("Fans             {:?}", hw.fans());
    println!("  (read in {:?})", t.elapsed());
    for s in &cfg.sensors {
        let t = std::time::Instant::now();
        let v = hw.temperature(&s.source);
        let used = if s.used { "" } else { "(not used)" };
        println!("Sensor {:<10}{:?} in {:?} {used}", s.source, v, t.elapsed());
    }
    Ok(())
}

fn watch(hw: &mut Laptop, cfg: &Config) -> Res {
    while !stopped() {
        let f = hw.fans();
        let temps: Vec<String> = cfg
            .sensors
            .iter()
            .filter_map(|s| Some(format!("{} {}", s.source, hw.temperature(&s.source)?)))
            .collect();
        println!("{:>5} {:>5} rpm  {}", f.rpm[0], f.rpm[1], temps.join("  "));
        pause(1);
    }
    Ok(())
}

fn run_program(cfg: Config, name: &str) -> Res {
    let p = cfg
        .programs
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name));
    let name = p
        .ok_or("no such program, see openomenhubctl program")?
        .name
        .clone();
    let seconds = cfg.interval_background;
    let mut engine = Engine::start(
        Config {
            apply_on_start: false,
            ..cfg
        },
        false,
        || {},
    );
    engine.send(Cmd::Control(Control::Program(name.clone())));
    println!("Running {name}; Ctrl+C returns the fans to the firmware.");
    while !stopped() {
        pause(seconds);
        let s = lock(&engine.state).clone();
        if s.link == Link::Unsupported {
            return Err(s.error.unwrap_or_default());
        }
        if s.control != Control::Program(name.clone()) {
            return Err(s.error.unwrap_or_else(|| "the program was stopped".into()));
        }
        println!(
            "{:>3} C  {:>4} {:>4} rpm",
            s.hottest.unwrap_or(0),
            s.rpm[0],
            s.rpm[1]
        );
    }
    engine.stop();
    Ok(())
}

const NO_EC: &str = "no EC driver: install PawnIO (winget install namazso.PawnIO)";

fn ec_dump(hw: &Laptop) -> Res {
    let d = hw.ec().ok_or(NO_EC)?.dump().ok_or("EC read failed")?;
    println!("     0  1  2  3  4  5  6  7  8  9  A  B  C  D  E  F");
    for (i, row) in d.chunks(16).enumerate() {
        let cells: Vec<String> = row.iter().map(|b| format!("{b:02X}")).collect();
        println!("{i:X}0: {}", cells.join(" "));
    }
    Ok(())
}

fn ec_one(hw: &Laptop, arg: &str) -> Res {
    let ec = hw.ec().ok_or(NO_EC)?;
    let (r, value) = arg
        .split_once('=')
        .map_or((arg, None), |(r, v)| (r, Some(v)));
    let (r, word) = r.strip_suffix("(2)").map_or((r, false), |r| (r, true));
    let n = reg::parse(r).ok_or_else(|| format!("unknown register: {r}"))?;
    if let Some(v) = value {
        let ok = if word {
            ec.write_word(n, number(v)?)
        } else {
            ec.write(n, number(v)?)
        };
        if !ok {
            return Err("EC write failed".into());
        }
    }
    let v = if word {
        ec.read_word(n).map(u32::from)
    } else {
        ec.read(n).map(u32::from)
    };
    let v = v.ok_or("EC read failed")?;
    println!(
        "{} (0x{n:02X}) = 0x{v:02X} = {v}",
        reg::name(n).unwrap_or("?")
    );
    Ok(())
}

fn ec_watch(hw: &Laptop, file: Option<&str>) -> Res {
    use std::io::Write;
    let ec = hw.ec().ok_or(NO_EC)?;
    let mut out = match file {
        Some(f) => Some(std::fs::File::create(f).map_err(|e| e.to_string())?),
        None => None,
    };
    let start = std::time::Instant::now();
    let mut last = ec.dump().ok_or("EC read failed")?;
    while !stopped() {
        pause(1);
        let Some(now) = ec.dump() else { continue };
        for r in 0..256 {
            if now[r] != last[r] {
                let name = reg::name(r as u8).unwrap_or("");
                let t = start.elapsed().as_secs();
                let line = format!(
                    "{t:>5}s  0x{r:02X} {name:<4} {:>3} -> {:>3}",
                    last[r], now[r]
                );
                println!("{line}");
                if let Some(f) = &mut out {
                    let _ = writeln!(f, "{line}");
                }
            }
        }
        last = now;
    }
    Ok(())
}
