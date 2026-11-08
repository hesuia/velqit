//! Notes opened in their own window: edit, preview as Markdown, or both side by side.
//! Each window is an egui viewport that stays on top of other windows by default.

use super::VelqitApp;
use super::widgets::{confirm_button, note_title};
use crate::{clipboard, markdown, model};
use eframe::egui::{self, ViewportBuilder, ViewportCommand, ViewportId};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum NoteMode {
    Edit,
    Split,
    Preview,
}

pub(super) struct NoteWindow {
    pub id: u64,
    mode: NoteMode,
    on_top: bool,
    confirm_delete: bool,
    /// Raise the window on the next frame (it was asked to open while already open).
    raise: bool,
    focus_body: bool,
}

impl VelqitApp {
    /// Opens the note in its own window, or brings its window to the front if already open.
    pub(super) fn open_note_window(&mut self, id: u64) {
        if let Some(w) = self.note_windows.iter_mut().find(|w| w.id == id) {
            w.raise = true;
            return;
        }
        let mode = NoteMode::Split;
        self.note_windows.push(NoteWindow { id, mode, on_top: true, confirm_delete: false, raise: false, focus_body: true });
    }

    /// Draws every open note window. Called once per frame from the main window.
    pub(super) fn note_windows(&mut self, ctx: &egui::Context) {
        let mut windows = std::mem::take(&mut self.note_windows);
        windows.retain_mut(|w| {
            let Some(title) = self.data.notes.iter().find(|n| n.id == w.id).map(note_title) else {
                return false;
            };
            let builder = ViewportBuilder::default()
                .with_title(format!("{title} - velqit"))
                .with_inner_size([860.0, 560.0])
                .with_min_inner_size([360.0, 240.0])
                .with_window_level(level(w.on_top));
            let mut keep = true;
            ctx.show_viewport_immediate(ViewportId::from_hash_of(("note", w.id)), builder, |ui, _class| {
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    keep = false;
                }
                if std::mem::take(&mut w.raise) {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Focus);
                }
                keep &= self.note_window_ui(ui, w);
            });
            keep
        });
        // Windows opened while drawing (none today) must not be lost.
        windows.append(&mut self.note_windows);
        self.note_windows = windows;
    }

    /// Returns false when the note was deleted.
    fn note_window_ui(&mut self, ui: &mut egui::Ui, w: &mut NoteWindow) -> bool {
        let Some(idx) = self.data.notes.iter().position(|n| n.id == w.id) else { return false };
        let mut changed = false;
        let mut delete = false;
        let n = &mut self.data.notes[idx];

        egui::Panel::top(("note_win_top", w.id)).show(ui, |ui| {
            ui.add_space(2.0);
            changed |= ui
                .add(egui::TextEdit::singleline(&mut n.title).font(egui::TextStyle::Heading).hint_text("タイトル（空なら本文の1行目）").desired_width(f32::INFINITY))
                .changed();
            ui.horizontal(|ui| {
                for (mode, label) in [(NoteMode::Edit, "編集"), (NoteMode::Split, "分割"), (NoteMode::Preview, "プレビュー")] {
                    ui.selectable_value(&mut w.mode, mode, label);
                }
                ui.separator();
                let pin = if n.pinned { "★ ピン留め中" } else { "☆ ピン留め" };
                changed |= ui.toggle_value(&mut n.pinned, pin).on_hover_text("一覧の上に固定し、自動削除の対象から外す").changed();
                if ui.toggle_value(&mut w.on_top, "最前面").on_hover_text("他のウィンドウより手前に表示し続ける").changed() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::WindowLevel(level(w.on_top)));
                }
                if ui.button("本文をコピー").clicked() {
                    let _ = clipboard::set_text(&n.body);
                }
                ui.separator();
                delete = confirm_button(ui, &mut w.confirm_delete, "削除", "本当に削除する");
            });
            ui.add_space(2.0);
        });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            let mut edit = |ui: &mut egui::Ui, n: &mut model::Note, focus: &mut bool| {
                egui::ScrollArea::vertical().id_salt("edit").auto_shrink(false).show(ui, |ui| {
                    let body = ui.add_sized(ui.available_size(), egui::TextEdit::multiline(&mut n.body).hint_text("Markdownでメモを書く…"));
                    if std::mem::take(focus) {
                        body.request_focus();
                    }
                    changed |= body.changed();
                });
            };
            let preview = |ui: &mut egui::Ui, body: &str| {
                egui::ScrollArea::vertical().id_salt("preview").auto_shrink(false).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    markdown::render(ui, body);
                });
            };
            match w.mode {
                NoteMode::Edit => edit(ui, n, &mut w.focus_body),
                NoteMode::Preview => preview(ui, &n.body),
                NoteMode::Split => {
                    egui::Panel::left(("note_win_edit", w.id)).resizable(true).default_size(ui.available_width() / 2.0).show(ui, |ui| edit(ui, n, &mut w.focus_body));
                    egui::CentralPanel::default_margins().show(ui, |ui| preview(ui, &n.body));
                }
            }
        });

        if changed {
            n.updated = model::now();
            self.dirty = true;
        }
        if delete {
            self.data.notes.remove(idx);
            if self.note_sel == Some(w.id) {
                self.note_sel = None;
            }
            self.dirty = true;
            return false;
        }
        true
    }
}

fn level(on_top: bool) -> egui::WindowLevel {
    if on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal }
}
