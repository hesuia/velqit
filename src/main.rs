#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod fonts;
mod keys;
mod markdown;
mod model;
mod platform;
mod remap;

use eframe::egui;

fn main() -> eframe::Result {
    if !platform::ensure_single_instance() {
        return Ok(());
    }
    let start_hidden = std::env::args().any(|a| a == "--hidden");
    let data = model::Data::load();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("velqit")
            .with_inner_size([760.0, 520.0])
            .with_min_inner_size([420.0, 300.0])
            .with_visible(!start_hidden),
        ..Default::default()
    };
    eframe::run_native(
        "velqit",
        options,
        Box::new(move |cc| {
            fonts::install_cjk_font(&cc.egui_ctx);
            let (clip_tx, clip_rx) = crossbeam_channel::unbounded();
            let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
            let ctx = cc.egui_ctx.clone();
            let wake: platform::Waker = std::sync::Arc::new(move || ctx.request_repaint());
            clipboard::spawn_watcher(clip_tx, wake.clone());
            let platform = platform::Platform::start(wake, ev_tx);
            Ok(Box::new(app::VelqitApp::new(&cc.egui_ctx, data, clip_rx, ev_rx, platform)))
        }),
    )
}
