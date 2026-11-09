#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod content;
mod format;
mod keys;
mod model;
mod platform;
mod remap;
mod search;

slint::include_modules!();

fn main() {
    if !platform::ensure_single_instance() {
        return;
    }
    let start_hidden = std::env::args().any(|a| a == "--hidden");
    // Debug aid: `--tab N` opens on that tab (0 = clipboard ... 5 = settings).
    let tab = std::env::args().skip_while(|a| a != "--tab").nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
    app::run(model::Data::load(), start_hidden, tab);
}
