use super::VelqitApp;
use super::widgets::{confirm_button, section};
use crate::model::{self, Data};
use eframe::egui;
use std::path::{Path, PathBuf};

impl VelqitApp {
    pub(super) fn data_tab(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            section(ui, "バックアップ", "履歴・スニペット・メモ・設定をまるごと保存します。復元すると今のデータと置き換わります。", |ui| {
                self.backups(ui);
            });
            section(ui, "書き出し", "ほかの PC への移行や、中身を読むためのファイルを作ります。", |ui| {
                ui.horizontal(|ui| {
                    ui.label("出力先");
                    ui.add(egui::TextEdit::singleline(&mut self.export_path).desired_width(f32::INFINITY));
                });
                egui::Grid::new("export").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                    if ui.button("JSON で書き出す").clicked() {
                        let r = serde_json::to_vec_pretty(&self.data).map_err(|e| e.to_string());
                        self.write_export(r);
                    }
                    ui.weak("全データ。velqit に読み込み直せます");
                    ui.end_row();
                    if ui.button("Markdown で書き出す").clicked() {
                        let md = self.data.to_markdown().into_bytes();
                        self.write_export(Ok(md));
                    }
                    ui.weak("スニペット・メモ・ピン留めを読みやすい形で");
                    ui.end_row();
                });
            });
            section(ui, "読み込み", "JSON で書き出したファイルを取り込みます。", |ui| {
                ui.horizontal(|ui| {
                    ui.label("ファイル");
                    ui.add(egui::TextEdit::singleline(&mut self.import_path).desired_width(f32::INFINITY));
                });
                egui::Grid::new("import").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                    if ui.button("追加で読み込む").clicked() {
                        match Data::load_file(Path::new(&self.import_path)) {
                            Ok(d) => {
                                self.data.merge(d);
                                self.dirty = true;
                                self.status = "読み込みました".into();
                            }
                            Err(e) => self.status = e,
                        }
                    }
                    ui.weak("今のデータに重複を除いて足す。設定は変えない");
                    ui.end_row();
                    let replace = ui.horizontal(|ui| confirm_button(ui, &mut self.confirm_replace, "置き換える…", "本当に置き換える")).inner;
                    if replace {
                        match Data::load_file(Path::new(&self.import_path)) {
                            Ok(d) => {
                                self.backup_now();
                                self.replace_data(d);
                                self.status = "置き換えました".into();
                            }
                            Err(e) => self.status = e,
                        }
                    }
                    ui.weak("設定も含めて今のデータを捨てて入れ替える（直前に自動でバックアップ）");
                    ui.end_row();
                });
            });
        });
    }

    fn backups(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            self.dirty |= ui.checkbox(&mut self.data.settings.auto_backup, "1日1回、自動で取る").changed();
            ui.label("・ 残す数");
            self.dirty |= ui.add(egui::DragValue::new(&mut self.data.settings.backup_keep).range(1..=100).suffix(" 個")).changed();
        });
        if ui.button("今すぐバックアップ").clicked() {
            self.backup_now();
        }
        ui.add_space(4.0);
        let backups = Data::list_backups(&Data::backups_dir());
        let mut restore = None;
        if backups.is_empty() {
            ui.weak("まだバックアップはありません。");
        } else {
            egui::Grid::new("backups").striped(true).num_columns(3).spacing([12.0, 2.0]).show(ui, |ui| {
                ui.weak("日時");
                ui.weak("ファイル");
                ui.label("");
                ui.end_row();
                for b in &backups {
                    ui.label(format!("{}（{}）", model::datetime(b.time), model::ago(b.time)));
                    ui.monospace(b.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                    if ui.small_button("復元").on_hover_text("今のデータと置き換える（その前に今の状態もバックアップ）").clicked() {
                        restore = Some(b.path.clone());
                    }
                    ui.end_row();
                }
            });
        }
        ui.weak(format!("保存先: {}", Data::backups_dir().display()));
        if let Some(path) = restore {
            match Data::load_file(&path) {
                Ok(d) => {
                    self.backup_now();
                    self.replace_data(d);
                    self.status = "バックアップから復元しました".into();
                }
                Err(e) => self.status = e,
            }
        }
    }

    fn write_export(&mut self, bytes: Result<Vec<u8>, String>) {
        let path = PathBuf::from(&self.export_path);
        let result = bytes.and_then(|b| {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, b).map_err(|e| e.to_string())
        });
        self.status = match result {
            Ok(()) => format!("書き出しました: {}", path.display()),
            Err(e) => format!("書き出しに失敗しました: {e}"),
        };
    }
}
