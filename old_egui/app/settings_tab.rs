use super::VelqitApp;
use super::widgets::{apply_bar, danger_button, section};
use crate::clipboard;
use crate::model::Data;
use crate::platform;
use eframe::egui::{self, Key, ViewportCommand};

impl VelqitApp {
    pub(super) fn settings_tab(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            section(ui, "ホットキー", "どのアプリを使っていても、このキーで velqit を呼び出せます。空欄にすると無効。", |ui| {
                egui::Grid::new("hotkeys").num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
                    for (label, what, value) in [
                        ("クリップボード履歴", "履歴を開く", &mut self.draft_hotkeys.clipboard),
                        ("スニペット", "スニペットを開く", &mut self.draft_hotkeys.snippets),
                        ("新規メモ", "新しいメモを作って開く", &mut self.draft_hotkeys.new_note),
                    ] {
                        ui.label(label);
                        ui.add_sized([150.0, 20.0], egui::TextEdit::singleline(value).hint_text("Ctrl+Alt+V"));
                        ui.weak(what);
                        ui.end_row();
                    }
                });
                ui.add_space(4.0);
                let changed = self.draft_hotkeys != self.data.settings.hotkeys;
                let (apply, revert) = apply_bar(ui, changed);
                if apply {
                    self.data.settings.hotkeys = self.draft_hotkeys.clone();
                    self.apply_settings();
                }
                if revert {
                    self.draft_hotkeys = self.data.settings.hotkeys.clone();
                }
            });

            let mut changed = false;
            section(ui, "履歴", "コピーした内容の記録のしかたと、選んだときの動作。", |ui| {
                let s = &mut self.data.settings;
                changed |= ui.checkbox(&mut s.paste_after_select, "選んだら直前のウィンドウに貼り付ける").on_hover_text("オフにするとクリップボードにコピーするだけ").changed();
                changed |= ui.checkbox(&mut s.record_files, "エクスプローラーでのファイルのコピーも記録する").changed();
                ui.horizontal(|ui| {
                    ui.label("最大件数");
                    changed |= ui.add(egui::DragValue::new(&mut s.history_limit).range(10..=10000).suffix(" 件")).changed();
                    ui.weak("超えた分は古い順に削除（ピン留めは残る）");
                });
            });
            section(ui, "メモ", "", |ui| {
                ui.horizontal(|ui| {
                    ui.label("ピン留めしていないメモを");
                    changed |= ui.add(egui::DragValue::new(&mut self.data.settings.note_expire_days).range(0..=3650).suffix(" 日")).changed();
                    ui.label("で自動削除");
                    ui.weak("（0 で削除しない）");
                });
            });
            if changed {
                self.data.trim_history();
                clipboard::configure(&self.data.settings);
                self.dirty = true;
            }

            section(ui, "記録しないアプリ", "パスワード管理ソフトなど、ここに挙げたアプリでコピーした内容は履歴に残しません。", |ui| {
                self.excluded_apps(ui);
            });

            section(ui, "起動", "", |ui| {
                let autostart = egui::Checkbox::new(&mut self.autostart, "ログイン時に起動してトレイに常駐する");
                if ui.add_enabled(cfg!(windows), autostart).changed() {
                    if let Err(e) = platform::set_autostart(self.autostart) {
                        self.status = format!("自動起動の設定に失敗しました: {e}");
                    }
                    self.autostart = platform::autostart_enabled();
                }
                ui.horizontal(|ui| {
                    ui.weak("データの保存先");
                    ui.monospace(Data::dir().display().to_string());
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if danger_button(ui, "velqit を終了").clicked() {
                        self.quitting = true;
                        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    }
                    ui.weak("ウィンドウを閉じてもトレイに残ります。完全に止めるときはこちら。");
                });
            });
        });
    }

    fn excluded_apps(&mut self, ui: &mut egui::Ui) {
        let mut remove = None;
        let mut add = None;
        if self.data.settings.excluded_apps.is_empty() {
            ui.weak("（なし）");
        }
        for (i, app) in self.data.settings.excluded_apps.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.monospace(app);
                if ui.small_button("×").on_hover_text("除外をやめる").clicked() {
                    remove = Some(i);
                }
            });
        }
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.excl_input).hint_text("keepass.exe").desired_width(180.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if (ui.button("追加").clicked() || enter) && !self.excl_input.trim().is_empty() {
                add = Some(clipboard::normalize_app(&self.excl_input));
                self.excl_input.clear();
            }
        });
        let last = clipboard::last_source();
        if !last.is_empty() {
            ui.horizontal(|ui| {
                ui.weak("直近のコピー元:");
                ui.monospace(&last);
                if !self.data.settings.excluded_apps.contains(&last) && ui.small_button("これを除外").clicked() {
                    add = Some(last.clone());
                }
            });
        } else if !cfg!(windows) {
            ui.weak("※ コピー元アプリの判定は Windows のみ対応です。");
        }
        let ex = &mut self.data.settings.excluded_apps;
        let mut changed = false;
        if let Some(i) = remove {
            ex.remove(i);
            changed = true;
        }
        if let Some(a) = add.filter(|a| !a.is_empty() && !ex.contains(a)) {
            ex.push(a);
            changed = true;
        }
        if changed {
            clipboard::configure(&self.data.settings);
            self.dirty = true;
        }
    }
}
