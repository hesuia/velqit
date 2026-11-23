#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod content;
mod format;
mod history;
mod keys;
mod model;
mod platform;
mod remap;
mod search;
mod time;

slint::include_modules!();

fn main() {
    if !platform::ensure_single_instance() {
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| args.iter().skip_while(|a| *a != flag).nth(1).cloned();
    // velqit always starts without a window; it opens on a hotkey or a tray click. Only the debug
    // aids `--tab N` (0 = clipboard ... 5 = settings) and `--open-note` open one at startup.
    let open_note = args.iter().any(|a| a == "--open-note");
    let tab = args.iter().any(|a| a == "--tab").then(|| value("--tab").and_then(|n| n.parse().ok()).unwrap_or(0));
    let start = (tab.is_some() || open_note).then(|| app::Startup { tab: tab.unwrap_or(0), open_note });
    let loaded = model::Data::load();
    // Debug aid: `--renderer NAME` overrides the saved setting for this run.
    let renderer = value("--renderer").unwrap_or_else(|| loaded.data.local.renderer.clone());
    ACTIVE_RENDERER.set(select_renderer(&renderer)).ok();
    app::run(loaded, start);
}

/// Renderer in use for this run (the setting only takes effect on the next start).
pub static ACTIVE_RENDERER: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Select the Slint renderer before any window exists. Falls back to software if the name is unknown or selection is
/// rejected. A renderer that only fails later (e.g. no OpenGL when the first window is created) is not caught here;
/// recover with `--renderer software`.
fn select_renderer(name: &str) -> &'static str {
    let wanted = model::RENDERERS.iter().copied().find(|r| *r == name).unwrap_or(model::RENDERERS[0]);
    let select = |r: &str| slint::BackendSelector::new().backend_name("winit".into()).renderer_name(r.into()).select();
    if wanted != model::RENDERERS[0] && select(wanted).is_ok() {
        return wanted;
    }
    match select(model::RENDERERS[0]) {
        Ok(()) => model::RENDERERS[0],
        // Nothing explicit worked; Slint falls back to its own default when the first window is created.
        Err(_) => "default",
    }
}
