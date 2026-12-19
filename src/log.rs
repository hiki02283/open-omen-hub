//! A small activity log in `%APPDATA%\OpenOmenHub\open-omen-hub.log`, for diagnosing
//! hardware that does not do what it is told.

use std::io::Write;
use std::sync::Mutex;
use std::time::SystemTime;

static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
const LIMIT: u64 = 512 * 1024;

pub fn write(line: &str) {
    let Ok(mut f) = FILE.lock() else { return };
    if f.is_none() {
        let path = crate::config::Config::path().with_file_name("open-omen-hub.log");
        // Start over rather than grow without bound.
        let fresh = std::fs::metadata(&path).is_ok_and(|m| m.len() > LIMIT);
        *f = std::fs::OpenOptions::new()
            .create(true)
            .append(!fresh)
            .write(true)
            .truncate(fresh)
            .open(path)
            .ok();
    }
    if let Some(f) = f.as_mut() {
        let secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() % 86_400_000);
        let (h, m, s, ms) = (
            secs / 3_600_000,
            secs / 60_000 % 60,
            secs / 1000 % 60,
            secs % 1000,
        );
        let _ = writeln!(f, "{h:02}:{m:02}:{s:02}.{ms:03} UTC  {line}");
    }
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::log::write(&format!($($t)*)) };
}
