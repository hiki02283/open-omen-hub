//! User interface (English only).

pub mod app;
mod core;
mod gfx;
pub mod pages;
mod select;
mod tray;

pub struct Language {
    pub code: &'static str,
    pub name: &'static str,
}

pub static LANGUAGES: &[Language] = &[Language {
    code: "en",
    name: "English",
}];

fn set_language(_code: &str) {}

pub fn language_for(_lang_id: u16) -> &'static str {
    "en"
}

fn turkish() -> bool {
    false
}

/// Returns the English text directly (all other languages removed).
fn t(_tr: &'static str, en: &'static str) -> &'static str {
    en
}
