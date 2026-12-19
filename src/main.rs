#![windows_subsystem = "windows"]

use open_omen_hub::os;
use open_omen_hub::ui::app::{self, Options};
use open_omen_hub::ui::pages::Page;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
use windows::core::w;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |n: &str| args.iter().any(|a| a == n);
    let demo = has("--demo");
    let background = has("--background");

    if !demo {
        // Already running: just bring it up. Needs no elevation.
        if show_running(background) {
            return;
        }
        if !os::is_elevated() {
            os::relaunch_elevated(&args.join(" "));
            return;
        }
        let first = unsafe {
            let m = CreateMutexW(None, false, w!("Local\\OpenOmenHubInstance"));
            m.is_ok() && GetLastError() != ERROR_ALREADY_EXISTS
        };
        if !first {
            return;
        }
    }
    let page = args.iter().find_map(|a| {
        Some(match a.strip_prefix("--page=")? {
            "keyboard" => Page::Keyboard,
            "settings" => Page::Settings,
            _ => Page::Overview,
        })
    });
    let language = args
        .iter()
        .find_map(|a| Some(a.strip_prefix("--lang=")?.to_owned()));
    let _ = app::run(Options {
        demo,
        background,
        page,
        panel: has("--panel"),
        language,
    });
}

fn show_running(background: bool) -> bool {
    unsafe {
        let Ok(h) = FindWindowW(app::HOST_CLASS, None) else {
            return false;
        };
        background || PostMessageW(Some(h), app::WM_SHOW, WPARAM(0), LPARAM(0)).is_ok()
    }
}
