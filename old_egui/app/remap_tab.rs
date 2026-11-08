use super::VelqitApp;
use super::widgets::{apply_bar, empty_state};
use crate::keys;
use crate::model::RemapRule;
use crate::remap;
use eframe::egui::{self, Color32, RichText};

/// Ready-made rules, shown as templates the user can add with one click.
const EXAMPLES: &[(&str, &str, &str)] = &[
    ("CapsLock", "LCtrl", "CapsLock を Ctrl として使う"),
    ("Ctrl+H", "Backspace", "Ctrl+H で1文字消す"),
    ("Muhenkan+J", "Ctrl+Left", "無変換を押しながら J で単語単位で左へ"),
    ("Henkan+H", "Left", "変換を押しながら H で ←（変換だけを押して離すと本来の変換）"),
    ("Insert", "Disabled", "Insert キーを無効にする"),
];

impl VelqitApp {
    pub(super) fn remap_tab(&mut self, ui: &mut egui::Ui) {
        if let Some((row, is_to)) = self.capturing
            && let Some(keys) = self.platform.poll_capture()
        {
            if let Some(r) = self.draft_remaps.get_mut(row) {
                *(if is_to { &mut r.to } else { &mut r.from }) = keys::combo_from_keys(&keys);
            }
            self.capturing = None;
        }

        // Applying is the last step, so it stays visible at the bottom however long the table gets.
        egui::Panel::bottom("remap_apply").show(ui, |ui| {
            ui.add_space(4.0);
            let changed = self.draft_remaps != self.data.settings.remaps;
            let (apply, revert) = apply_bar(ui, changed);
            if apply {
                self.stop_capture();
                self.data.settings.remaps = self.draft_remaps.clone();
                self.apply_settings();
            }
            if revert {
                self.stop_capture();
                self.draft_remaps = self.data.settings.remaps.clone();
            }
            ui.weak("管理者として動いているアプリには、velqit も管理者として起動しないと効きません。");
        });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.label("左のキーを押すと、代わりに右のキーが送られます。");
                ui.add_space(4.0);
                if self.draft_remaps.is_empty() {
                    ui.allocate_ui(egui::vec2(ui.available_width(), 80.0), |ui| {
                        empty_state(ui, "ルールはまだありません", "下の例から追加するか、「＋ ルールを追加」で作れます。");
                    });
                } else {
                    self.remap_table(ui);
                }
                ui.add_space(4.0);
                if ui.button("＋ ルールを追加").clicked() {
                    self.draft_remaps.push(RemapRule { enabled: true, from: String::new(), to: String::new() });
                }
                ui.add_space(8.0);
                self.remap_examples(ui);
                ui.collapsing("使えるキー名", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak("修飾キー: Ctrl Alt Shift Win ／ 無効化: Disabled ／ キー:");
                        for k in keys::KEYS {
                            ui.monospace(k.name);
                        }
                        ui.weak("／ 一覧にないキーは 0x1D のようにコードで指定");
                    });
                });
            });
        });
    }

    fn remap_table(&mut self, ui: &mut egui::Ui) {
        let mut remove = None;
        let mut capture = None;
        let capturing = self.capturing;
        egui::Grid::new("remaps").striped(true).num_columns(5).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.weak("有効");
            ui.weak("押すキー");
            ui.label("");
            ui.weak("送られるキー");
            ui.weak("状態");
            ui.end_row();
            for (i, r) in self.draft_remaps.iter_mut().enumerate() {
                ui.checkbox(&mut r.enabled, "");
                for (is_to, value) in [(false, &mut r.from), (true, &mut r.to)] {
                    ui.horizontal(|ui| {
                        if capturing == Some((i, is_to)) {
                            ui.add_sized([150.0, 20.0], egui::Label::new(RichText::new("キーを押してください…").strong()));
                            if ui.small_button("中止").clicked() {
                                capture = Some(None);
                            }
                        } else {
                            let hint = if is_to { "Left / Ctrl+Left" } else { "Henkan+H" };
                            ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(150.0));
                            if ui.small_button("記録").on_hover_text("実際にキーを押して入力する").clicked() {
                                capture = Some(Some((i, is_to)));
                            }
                        }
                    });
                    if !is_to {
                        ui.label("→");
                    }
                }
                ui.horizontal(|ui| {
                    match remap::validate(r) {
                        Err(e) => ui.colored_label(ui.visuals().error_fg_color, e),
                        Ok(()) if !r.enabled => ui.weak("無効"),
                        Ok(()) => ui.colored_label(Color32::from_rgb(80, 180, 100), "OK"),
                    };
                    if ui.small_button("×").on_hover_text("このルールを削除").clicked() {
                        remove = Some(i);
                    }
                });
                ui.end_row();
            }
        });
        match capture {
            Some(Some(target)) => {
                self.capturing = Some(target);
                self.platform.start_capture();
            }
            Some(None) => self.stop_capture(),
            None => {}
        }
        if let Some(i) = remove {
            self.draft_remaps.remove(i);
            self.stop_capture();
        }
    }

    fn remap_examples(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("例から追加").default_open(self.draft_remaps.is_empty()).show(ui, |ui| {
            egui::Grid::new("remap_examples").num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
                for &(from, to, what) in EXAMPLES {
                    let exists = self.draft_remaps.iter().any(|r| r.from == from);
                    if ui.add_enabled(!exists, egui::Button::new("追加")).clicked() {
                        self.draft_remaps.push(RemapRule { enabled: true, from: from.into(), to: to.into() });
                    }
                    ui.monospace(format!("{from} → {to}"));
                    ui.weak(what);
                    ui.end_row();
                }
            });
        });
    }
}
