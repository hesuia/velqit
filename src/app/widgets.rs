//! Small layout building blocks shared by the tabs, and text formatting helpers.
//!
//! The tabs follow one pattern so the layout itself tells what things do:
//! a list to choose from on the left, the chosen item on the right with its main
//! action first and the destructive one last, and settings grouped in titled blocks.

use crate::model::{self, ClipEntry, Note, Snippet};
use eframe::egui::{self, Key, Margin, Response, RichText, Ui};

/// A titled, framed block with a one-line explanation of what it is for.
pub(super) fn section(ui: &mut Ui, title: &str, desc: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::group(ui.style()).inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).strong().size(15.0));
        if !desc.is_empty() {
            ui.weak(desc);
        }
        ui.add_space(6.0);
        add(ui);
    });
    ui.add_space(8.0);
}

/// A small heading inside a list, e.g. separating pinned items from the rest.
pub(super) fn list_heading(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).small().strong().weak());
}

/// The main action of a pane, drawn filled so it stands out.
pub(super) fn primary_button(ui: &mut Ui, text: &str) -> Response {
    let v = ui.visuals();
    let label = RichText::new(text).strong().color(v.selection.stroke.color);
    let fill = v.selection.bg_fill;
    ui.add(egui::Button::new(label).fill(fill))
}

/// A destructive action, in the error color.
pub(super) fn danger_button(ui: &mut Ui, text: &str) -> Response {
    let color = ui.visuals().error_fg_color;
    ui.add(egui::Button::new(RichText::new(text).color(color)))
}

/// A button that needs a second click to act: the first click turns it into
/// "really?" / "cancel". Returns true when confirmed.
pub(super) fn confirm_button(ui: &mut Ui, armed: &mut bool, text: &str, confirm: &str) -> bool {
    if !*armed {
        *armed = danger_button(ui, text).clicked();
        return false;
    }
    let yes = danger_button(ui, confirm).clicked();
    if yes || ui.button("やめる").clicked() {
        *armed = false;
    }
    yes
}

/// Message for a pane with nothing to show, centered so it reads as a placeholder.
pub(super) fn empty_state(ui: &mut Ui, title: &str, body: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.25);
        ui.label(RichText::new(title).strong());
        ui.add_space(4.0);
        ui.weak(body);
    });
}

/// A row of "key  what it does" pairs, keys drawn as key caps.
pub(super) fn key_hints(ui: &mut Ui, hints: &[(String, &str)]) {
    for (key, what) in hints {
        key_cap(ui, key);
        ui.weak(*what);
        ui.add_space(6.0);
    }
}

pub(super) fn key_cap(ui: &mut Ui, key: &str) {
    egui::Frame::new()
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(3)
        .inner_margin(Margin::symmetric(4, 0))
        .show(ui, |ui| ui.label(RichText::new(key).small()));
}

/// Footer for settings that only take effect when applied. Returns (apply, revert).
pub(super) fn apply_bar(ui: &mut Ui, changed: bool) -> (bool, bool) {
    ui.horizontal(|ui| {
        let apply = ui.add_enabled_ui(changed, |ui| primary_button(ui, "適用")).inner.clicked();
        let revert = ui.add_enabled(changed, egui::Button::new("元に戻す")).clicked();
        if changed {
            ui.colored_label(ui.visuals().warn_fg_color, "未適用の変更があります");
        } else {
            ui.weak("適用済み");
        }
        (apply, revert)
    })
    .inner
}

/// Handles Up/Down in a list; returns true when Enter was pressed.
pub(super) fn list_keys(ui: &Ui, selected: &mut usize, len: usize) -> bool {
    ui.input_mut(|i| {
        if i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
            *selected = (*selected + 1).min(len.saturating_sub(1));
        }
        if i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
            *selected = selected.saturating_sub(1);
        }
        i.consume_key(egui::Modifiers::NONE, Key::Enter)
    })
}

/// A list row filling the width: the text on the left (truncated), weak details on the right.
pub(super) fn list_row(ui: &mut Ui, selected: bool, text: impl Into<egui::WidgetText>, right: &str) -> Response {
    let right = RichText::new(right).small().weak();
    let width = ui.available_width();
    ui.add(egui::Button::selectable(selected, text).truncate().right_text(right).min_size(egui::vec2(width, 0.0)))
}

pub(super) fn preview(text: &str, max: usize) -> String {
    let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = if max > 200 { text } else { one_line.as_str() };
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// `chrome.exe` -> `chrome`; empty -> "不明".
pub(super) fn app_label(app: &str) -> String {
    match app {
        "" => "不明".into(),
        a => a.strip_suffix(".exe").unwrap_or(a).to_string(),
    }
}

pub(super) fn entry_meta(e: &ClipEntry) -> String {
    let mut s = format!("コピー元: {}\n初回: {}\n最終: {}（{} 回）", e.source.describe(), model::datetime(e.created), model::datetime(e.time), e.count);
    if let Some(t) = e.edited {
        s.push_str(&format!("\n編集: {}", model::datetime(t)));
    }
    s
}

pub(super) fn snippet_meta(s: &Snippet) -> String {
    let mut v = vec![format!("作成: {}", model::datetime(s.created)), format!("更新: {}", model::datetime(s.updated))];
    v.push(match s.uses {
        0 => "未使用".into(),
        n => format!("最終使用: {}（{n} 回）", model::datetime(s.last_used)),
    });
    if !s.source.is_empty() {
        v.push(format!("由来: {}", s.source.describe()));
    }
    v.join("\n")
}

pub(super) fn note_title(n: &Note) -> String {
    let t = n.title.trim();
    if !t.is_empty() {
        return preview(t, 40);
    }
    match n.body.lines().find(|l| !l.trim().is_empty()) {
        Some(l) => preview(l, 40),
        None => "（無題）".into(),
    }
}
