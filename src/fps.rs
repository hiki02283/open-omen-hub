//! Vanguard-safe universal FPS monitor using Intel PresentMon (pure Windows ETW).
//!
//! Never injects DLLs or hooks graphics APIs. Only runs while the user has
//! toggled FPS ON in the overlay, and stops cleanly when toggled OFF or closed.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SESSION_NAME: &str = "OpenOmenHubFps";

struct Sample {
    fps: f32,
    at: Instant,
}

struct Inner {
    child: Option<Child>,
    stop: Arc<AtomicBool>,
    by_pid: Arc<Mutex<HashMap<u32, Sample>>>,
    last: Arc<Mutex<Option<(u32, Sample)>>>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            child: None,
            stop: Arc::new(AtomicBool::new(false)),
            by_pid: Arc::new(Mutex::new(HashMap::new())),
            last: Arc::new(Mutex::new(None)),
        }
    }
}

static MONITOR: OnceLock<Mutex<Inner>> = OnceLock::new();

fn state() -> &'static Mutex<Inner> {
    MONITOR.get_or_init(|| Mutex::new(Inner::default()))
}

fn presentmon_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        let beside = exe.with_file_name("PresentMon.exe");
        if beside.exists() {
            return Some(beside);
        }
        // When running from target\release\OpenOmenHub.exe in development.
        let dev = exe
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .map(|root| root.join("assets").join("presentmon").join("PresentMon.exe"));
        if let Some(p) = dev.filter(|p| p.exists()) {
            return Some(p);
        }
    }
    None
}

/// Starts PresentMon ETW capture (no-op if already running or missing).
pub fn start() {
    let Ok(mut g) = state().lock() else {
        return;
    };
    if g.child.is_some() {
        return;
    }
    let Some(exe) = presentmon_path() else {
        crate::log!("fps: PresentMon.exe not found");
        return;
    };
    let stop = Arc::new(AtomicBool::new(false));
    let by_pid = Arc::new(Mutex::new(HashMap::<u32, Sample>::new()));
    let last = Arc::new(Mutex::new(None));

    let spawned = Command::new(&exe)
        .args([
            "--session_name",
            SESSION_NAME,
            "--stop_existing_session",
            "--output_stdout",
            "--no_console_stats",
            "--v1_metrics",
            "--exclude",
            "dwm.exe",
            "--exclude",
            "OpenOmenHub.exe",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            crate::log!("fps: failed to start PresentMon: {e}");
            return;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        return;
    };

    g.stop = stop.clone();
    g.by_pid = by_pid.clone();
    g.last = last.clone();
    g.child = Some(child);

    std::thread::Builder::new()
        .name("fps-etw".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let reader = BufReader::new(stdout);
            let mut pid_col: Option<usize> = None;
            let mut ms_col: Option<usize> = None;
            for line in reader.lines() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(line) = line else {
                    break;
                };
                if line.is_empty() {
                    continue;
                }
                if pid_col.is_none() || ms_col.is_none() {
                    let cols: Vec<&str> = line.split(',').map(str::trim).collect();
                    pid_col = cols
                        .iter()
                        .position(|c| c.eq_ignore_ascii_case("ProcessID"));
                    ms_col = cols.iter().position(|c| {
                        c.eq_ignore_ascii_case("msBetweenPresents")
                            || c.eq_ignore_ascii_case("FrameTime")
                    });
                    continue;
                }
                let (Some(pi), Some(mi)) = (pid_col, ms_col) else {
                    continue;
                };
                let cols: Vec<&str> = line.split(',').collect();
                let (Some(pid_s), Some(ms_s)) = (cols.get(pi), cols.get(mi)) else {
                    continue;
                };
                let Ok(pid) = pid_s.trim().parse::<u32>() else {
                    continue;
                };
                let Ok(ms) = ms_s.trim().parse::<f32>() else {
                    continue;
                };
                if !(0.5..=2000.0).contains(&ms) {
                    continue;
                }
                let inst_fps = 1000.0 / ms;
                let now = Instant::now();
                let smoothed = if let Ok(mut map) = by_pid.lock() {
                    let entry = map.entry(pid).or_insert(Sample {
                        fps: inst_fps,
                        at: now,
                    });
                    if now.duration_since(entry.at) > Duration::from_secs(2) {
                        entry.fps = inst_fps;
                    } else {
                        entry.fps = entry.fps * 0.85 + inst_fps * 0.15;
                    }
                    entry.at = now;
                    entry.fps
                } else {
                    inst_fps
                };
                if let Ok(mut l) = last.lock() {
                    *l = Some((
                        pid,
                        Sample {
                            fps: smoothed,
                            at: now,
                        },
                    ));
                }
            }
        })
        .ok();
}

/// Stops PresentMon and tears down its ETW session cleanly.
pub fn stop() {
    let child = {
        let Ok(mut g) = state().lock() else {
            return;
        };
        g.stop.store(true, Ordering::Relaxed);
        if let Ok(mut m) = g.by_pid.lock() {
            m.clear();
        }
        if let Ok(mut l) = g.last.lock() {
            *l = None;
        }
        g.child.take()
    };
    if let Some(mut c) = child {
        let _ = c.kill();
        let _ = c.wait();
    }
    if let Some(exe) = presentmon_path() {
        let _ = Command::new(exe)
            .args([
                "--session_name",
                SESSION_NAME,
                "--terminate_existing_session",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
}

/// Returns the live FPS for the foreground app (or most recent presenting app within 1.5s).
pub fn current() -> Option<u32> {
    let Ok(g) = state().lock() else {
        return None;
    };
    g.child.as_ref()?;
    let mut fg_pid = 0u32;
    unsafe {
        let hwnd = GetForegroundWindow();
        if !hwnd.0.is_null() {
            GetWindowThreadProcessId(hwnd, Some(&mut fg_pid));
        }
    }
    let now = Instant::now();
    let max_age = Duration::from_millis(1500);
    if fg_pid != 0
        && let Ok(map) = g.by_pid.lock()
        && let Some(s) = map.get(&fg_pid)
        && now.duration_since(s.at) <= max_age
    {
        return Some(s.fps.round() as u32);
    }
    if let Ok(l) = g.last.lock()
        && let Some((_, s)) = &*l
        && now.duration_since(s.at) <= max_age
    {
        return Some(s.fps.round() as u32);
    }
    None
}
