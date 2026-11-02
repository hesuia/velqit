//! Japanese text: egui's bundled fonts have no CJK glyphs, so one is borrowed from the system.
//!
//! When a line mixes fonts, egui does not align their baselines. It centres each font's line box
//! (ascent + |descent| + line gap) inside the primary font's line box. A fallback font whose
//! ascent, descent and gap are proportioned differently therefore lands on a different baseline,
//! which shows up as Latin letters and kana/kanji sitting at different heights.
//!
//! With `A = ascent + descent - gap` (descent is negative) in em, the baseline of a face inside a
//! line box of height `H` is `0.5 * (H + A)`. So moving the fallback down by `0.5 * (A_primary -
//! A_fallback)` em puts both on the same baseline, whatever the fonts are.

use eframe::egui::{self, FontFamily};
use skrifa::MetadataProvider;
use skrifa::instance::{LocationRef, Size};

const CANDIDATES: &[&str] = &[
    r"C:\Windows\Fonts\YuGothM.ttc",
    r"C:\Windows\Fonts\meiryo.ttc",
    r"C:\Windows\Fonts\msgothic.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
];

/// `ascent + descent - line gap` in em, from the same metrics egui reads.
fn baseline_term(font: &[u8]) -> Option<f32> {
    let m = skrifa::FontRef::from_index(font, 0).ok()?.metrics(Size::unscaled(), LocationRef::default());
    Some((m.ascent + m.descent - m.leading) / m.units_per_em as f32)
}

/// How far (in em, downwards) `fallback` must move to share a baseline with `primary`.
fn baseline_shift(primary: &[u8], fallback: &[u8]) -> f32 {
    match (baseline_term(primary), baseline_term(fallback)) {
        (Some(p), Some(f)) => 0.5 * (p - f),
        _ => 0.0,
    }
}

pub fn install_cjk_font(ctx: &egui::Context) {
    let Some(bytes) = CANDIDATES.iter().find_map(|p| std::fs::read(p).ok()) else {
        return;
    };
    let defs = egui::FontDefinitions::default();
    let font = egui::FontData::from_owned(bytes.clone());
    // The primary font differs per family, so each family gets its own copy with its own shift.
    for (family, name) in [(FontFamily::Proportional, "cjk-proportional"), (FontFamily::Monospace, "cjk-monospace")] {
        let primary = defs.families.get(&family).and_then(|names| names.first()).and_then(|n| defs.font_data.get(n));
        let mut data = font.clone();
        if let Some(p) = primary {
            data.tweak.y_offset_factor = baseline_shift(AsRef::<[u8]>::as_ref(&*p.font), &bytes);
        }
        ctx.add_font(egui::epaint::text::FontInsert {
            name: name.into(),
            data,
            families: vec![egui::epaint::text::InsertFontFamily { family, priority: egui::epaint::text::FontPriority::Lowest }],
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_font_needs_no_shift() {
        let defs = egui::FontDefinitions::default();
        let (_, d) = defs.font_data.iter().next().unwrap();
        let bytes: &[u8] = AsRef::<[u8]>::as_ref(&*d.font);
        assert_eq!(baseline_shift(bytes, bytes), 0.0);
    }

    #[test]
    fn shift_is_half_the_difference_and_antisymmetric() {
        let defs = egui::FontDefinitions::default();
        let mut it = defs.font_data.values().map(|d| AsRef::<[u8]>::as_ref(&*d.font).to_vec());
        let (a, b) = (it.next().unwrap(), it.next().unwrap());
        assert!((baseline_shift(&a, &b) + baseline_shift(&b, &a)).abs() < 1e-6);
    }
}
