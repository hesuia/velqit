#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod keys;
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
            install_cjk_font(&cc.egui_ctx);
            let (clip_tx, clip_rx) = crossbeam_channel::unbounded();
            let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
            clipboard::spawn_watcher(clip_tx, cc.egui_ctx.clone());
            let platform = platform::Platform::start(cc.egui_ctx.clone(), ev_tx);
            Ok(Box::new(app::VelqitApp::new(&cc.egui_ctx, data, clip_rx, ev_rx, platform)))
        }),
    )
}

/// Fraction of the font size by which the CJK font is shifted down.
const CJK_Y_OFFSET: f32 = 0.15;

/// egui's bundled fonts have no Japanese glyphs, so borrow one from the system.
fn install_cjk_font(ctx: &egui::Context) {
    const CANDIDATES: &[&str] = &[
        r"C:\Windows\Fonts\YuGothM.ttc",
        r"C:\Windows\Fonts\meiryo.ttc",
        r"C:\Windows\Fonts\msgothic.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
    ];
    let Some(bytes) = CANDIDATES.iter().find_map(|p| std::fs::read(p).ok()) else {
        return;
    };
    let families = [egui::FontFamily::Proportional, egui::FontFamily::Monospace]
        .into_iter()
        .map(|family| egui::epaint::text::InsertFontFamily {
            family,
            priority: egui::epaint::text::FontPriority::Lowest,
        })
        .collect();
    // CJK system fonts sit higher on the line than the bundled Latin font; push them down to share a baseline.
    let mut data = egui::FontData::from_owned(bytes);
    data.tweak.y_offset_factor = CJK_Y_OFFSET;
    ctx.add_font(egui::epaint::text::FontInsert {
        name: "cjk".into(),
        data,
        families,
    });
}
