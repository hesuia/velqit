use super::widgets::{confirm_button, empty_state, list_heading, list_row, note_title, primary_button};
use super::{Tab, VelqitApp};
use crate::clipboard;
use crate::model::{self, Note, Period};
use eframe::egui::{self, RichText};

impl VelqitApp {
    /// Note list on the left; the open note on the right.
    pub(super) fn notes_tab(&mut self, ui: &mut egui::Ui) {
        if self.data.notes.is_empty() {
            let key = self.hotkey_for(Tab::Notes).unwrap_or("ホットキー");
            let body = format!("{key} を押すと、どの画面からでもすぐ新しいメモを書き始められます。");
            empty_state(ui, "メモはまだありません", &body);
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                if primary_button(ui, "＋ 新規メモ").clicked() {
                    self.new_note();
                }
            });
            return;
        }
        self.data.notes.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated.cmp(&a.updated)));
        // Always have a note open, so the right side is never blank.
        if self.note_sel.is_none_or(|id| !self.data.notes.iter().any(|n| n.id == id)) {
            self.note_sel = self.data.notes.first().map(|n| n.id);
        }

        let width = ui.available_width();
        egui::Panel::left("note_list").resizable(true).default_size((width * 0.35).max(220.0)).show(ui, |ui| {
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("タイトル・本文で検索…").desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                if ui.button("＋ 新規").clicked() {
                    self.search.clear();
                    self.note_period = Period::All;
                    self.new_note();
                }
                let period = &mut self.note_period;
                egui::ComboBox::from_id_salt("note_period").selected_text(format!("更新: {}", period.label())).show_ui(ui, |ui| {
                    for p in Period::ALL {
                        ui.selectable_value(period, p, p.label());
                    }
                });
            });
            let expire = self.data.settings.note_expire_days;
            if expire > 0 {
                ui.label(RichText::new(format!("ピン留めなしは {expire} 日で自動削除")).small().weak());
            }
            ui.separator();

            let q = self.search.trim().to_lowercase();
            let since = self.note_period.since(model::now());
            let sel = self.note_sel;
            let visible = |n: &&Note| {
                // Keep the open note listed even when it stops matching while being edited.
                sel == Some(n.id)
                    || (n.updated >= since && (q.is_empty() || n.title.to_lowercase().contains(&q) || n.body.to_lowercase().contains(&q)))
            };
            let notes: Vec<&Note> = self.data.notes.iter().filter(visible).collect();
            let any_pinned = notes.first().is_some_and(|n| n.pinned);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if notes.is_empty() {
                    ui.weak("一致するメモはありません。");
                }
                for (row, n) in notes.iter().enumerate() {
                    if any_pinned && row == 0 {
                        list_heading(ui, "ピン留め");
                    } else if any_pinned && !n.pinned && notes[row - 1].pinned {
                        list_heading(ui, "メモ");
                    }
                    if list_row(ui, sel == Some(n.id), note_title(n), &model::ago(n.updated)).clicked() {
                        self.note_sel = Some(n.id);
                        self.confirm_delete = false;
                    }
                }
            });
        });

        egui::CentralPanel::default_margins().show(ui, |ui| self.note_detail(ui));
    }

    fn note_detail(&mut self, ui: &mut egui::Ui) {
        let Some(idx) = self.note_sel.and_then(|id| self.data.notes.iter().position(|n| n.id == id)) else {
            empty_state(ui, "メモが選ばれていません", "左の一覧から選ぶか、「＋ 新規」で書き始めてください。");
            return;
        };
        let expire = self.data.settings.note_expire_days;
        let mut delete = false;
        let mut changed = false;
        let n = &mut self.data.notes[idx];

        let title = egui::TextEdit::singleline(&mut n.title)
            .font(egui::TextStyle::Heading)
            .hint_text("タイトル（空なら本文の1行目）")
            .desired_width(f32::INFINITY);
        changed |= ui.add(title).changed();
        let mut open_window = false;
        ui.horizontal(|ui| {
            open_window = primary_button(ui, "別ウィンドウで開く").on_hover_text("編集とMarkdownプレビューができる、最前面のウィンドウで開く").clicked();
            let pin = if n.pinned { "★ ピン留め中" } else { "☆ ピン留め" };
            changed |= ui.toggle_value(&mut n.pinned, pin).on_hover_text("一覧の上に固定し、自動削除の対象から外す").changed();
            if ui.button("本文をコピー").clicked() {
                let _ = clipboard::set_text(&n.body);
            }
            ui.separator();
            delete = confirm_button(ui, &mut self.confirm_delete, "削除", "本当に削除する");
        });
        let mut meta = format!("作成 {} ・ 更新 {}（{}）", model::datetime(n.created), model::datetime(n.updated), model::ago(n.updated));
        if !n.source.is_empty() {
            meta.push_str(&format!(" ・ 由来: {}", n.source.describe()));
        }
        ui.weak(meta);
        if expire > 0 && !n.pinned {
            let at = n.updated + expire as u64 * 86400;
            ui.label(RichText::new(format!("このまま更新しないと {} に自動削除されます", model::datetime(at))).small().color(ui.visuals().warn_fg_color));
        }
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            let body = ui.add_sized(ui.available_size(), egui::TextEdit::multiline(&mut n.body).hint_text("ここにメモを書く…"));
            if std::mem::take(&mut self.focus_note) {
                body.request_focus();
            }
            changed |= body.changed();
        });
        if changed {
            n.updated = model::now();
            self.dirty = true;
        }
        if open_window {
            let id = n.id;
            self.open_note_window(id);
        }
        if delete {
            self.data.notes.remove(idx);
            self.note_sel = None;
            self.dirty = true;
        }
    }
}
