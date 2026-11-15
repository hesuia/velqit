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
    // velqit always starts without a window; it opens on a hotkey or a tray click. Only the debug
    // aids `--tab` / `--open-note` open one at startup.
    let start_hidden = !std::env::args().any(|a| a == "--tab" || a == "--open-note");
    // Debug aid: `--tab N` opens on that tab (0 = clipboard ... 5 = settings).
    let tab = std::env::args().skip_while(|a| a != "--tab").nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
    let data = model::Data::load();
    // Debug aid: `--renderer NAME` overrides the saved setting for this run.
    let arg = std::env::args().skip_while(|a| a != "--renderer").nth(1);
    let renderer = arg.unwrap_or_else(|| data.settings.renderer.clone());
    ACTIVE_RENDERER.set(select_renderer(&renderer)).ok();
    app::run(data, start_hidden, tab);
}

/// Renderer in use for this run (the setting only takes effect on the next start).
pub static ACTIVE_RENDERER: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Select the Slint renderer before any window exists. Falls back to software if the name is unknown or selection is
/// rejected. A renderer that only fails later (e.g. no OpenGL when the first window is created) is not caught here;
/// recover with `--renderer software`.
fn select_renderer(name: &str) -> &'static str {
    let wanted = model::RENDERERS.iter().copied().find(|r| *r == name).unwrap_or(model::RENDERERS[0]);
    let select = |r: &str| slint::BackendSelector::new().backend_name("winit".into()).renderer_name(r.into()).select();
    if select(wanted).is_ok() {
        return wanted;
    }
    let _ = select(model::RENDERERS[0]);
    model::RENDERERS[0]
}
