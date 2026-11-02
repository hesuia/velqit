use crate::clipboard::{self, ClipItem};
use crate::keys;
use crate::model::{self, ClipEntry, ClipKind, Data, Hotkeys, Note, RemapRule, Snippet};
use crate::remap;
use crate::platform::{self, Event, HotkeyAction, Platform};
use crossbeam_channel::Receiver;
use eframe::egui::{self, Key, RichText, ViewportCommand};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Clipboard,
    Snippets,
    Notes,
    Remap,
    Data,
    Settings,
}

pub struct VelqitApp {
    data: Data,
    dirty: bool,
    last_save: Instant,
    last_expire: Instant,
    clip_rx: Receiver<ClipItem>,
    ev_rx: Receiver<Event>,
    platform: Platform,

    tab: Tab,
    search: String,
    selected: usize,
    focus_search: bool,
    snippet_sel: Option<usize>,
    note_sel: Option<u64>,
    focus_note: bool,

    /// Hotkeys and remaps being edited; applied with an explicit button.
    draft_hotkeys: Hotkeys,
    draft_remaps: Vec<RemapRule>,
    /// Remap field being recorded: (row, is "to" field).
    capturing: Option<(usize, bool)>,
    autostart: bool,
    excl_input: String,
    thumbs: HashMap<String, Option<egui::TextureHandle>>,
    export_path: String,
    import_path: String,
    confirm_replace: bool,
    errors: Vec<String>,
    status: String,
    quitting: bool,
}

impl VelqitApp {
    pub fn new(ctx: &egui::Context, data: Data, clip_rx: Receiver<ClipItem>, ev_rx: Receiver<Event>, platform: Platform) -> Self {
        let errors = platform.apply(&data.settings);
        let mut app = Self {
            draft_hotkeys: data.settings.hotkeys.clone(),
            draft_remaps: data.settings.remaps.clone(),
            capturing: None,
            data,
            dirty: false,
            last_save: Instant::now(),
            last_expire: Instant::now(),
            clip_rx,
            ev_rx,
            platform,
            tab: Tab::Clipboard,
            search: String::new(),
            selected: 0,
            focus_search: true,
            snippet_sel: None,
            note_sel: None,
            focus_note: false,
            autostart: platform::autostart_enabled(),
            excl_input: String::new(),
            thumbs: HashMap::new(),
            export_path: Data::export_dir().join("velqit-export.json").display().to_string(),
            import_path: Data::export_dir().join("velqit-export.json").display().to_string(),
            confirm_replace: false,
            errors,
            status: String::new(),
            quitting: false,
        };
        clipboard::configure(&app.data.settings);
        app.dirty |= app.data.expire_notes();
        app.auto_backup();
        ctx.request_repaint();
        app
    }

    fn show(&mut self, ctx: &egui::Context, tab: Tab) {
        self.stop_capture();
        self.tab = tab;
        self.search.clear();
        self.selected = 0;
        self.focus_search = true;
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    fn hide(&mut self, ctx: &egui::Context) {
        self.stop_capture();
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    /// Recording swallows every key, so it must never outlive the remap tab being visible.
    fn stop_capture(&mut self) {
        if self.capturing.take().is_some() {
            self.platform.cancel_capture();
        }
    }

    /// Puts text on the clipboard and, if enabled, pastes it into the previous window.
    fn choose(&mut self, ctx: &egui::Context, text: String) {
        let entry = ClipEntry { text, time: model::now(), pinned: false, kind: ClipKind::Text, image: None };
        self.choose_entry(ctx, entry);
    }

    fn choose_entry(&mut self, ctx: &egui::Context, entry: ClipEntry) {
        if let Err(e) = clipboard::set_entry(&entry) {
            self.status = format!("クリップボードに書き込めません: {e}");
            return;
        }
        self.data.push_item(entry.kind, entry.text, entry.image);
        self.dirty = true;
        if self.data.settings.paste_after_select {
            self.hide(ctx);
            self.platform.paste_to_previous();
        } else {
            self.status = "コピーしました".into();
        }
    }

    fn new_note(&mut self) {
        let id = self.data.notes.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        let t = model::now();
        self.data.notes.push(Note { id, title: String::new(), body: String::new(), created: t, updated: t, pinned: false });
        self.note_sel = Some(id);
        self.focus_note = true;
        self.dirty = true;
    }

    fn save(&mut self) {
        match self.data.save() {
            Ok(()) => self.dirty = false,
            Err(e) => self.status = format!("保存に失敗しました: {e}"),
        }
        self.last_save = Instant::now();
    }

    // ---- tabs ----

    fn clipboard_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let search = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("検索…").desired_width(f32::INFINITY));
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
        }
        if search.changed() {
            self.selected = 0;
        }

        let q = self.search.to_lowercase();
        let mut items: Vec<usize> = (0..self.data.history.len())
            .filter(|&i| q.is_empty() || self.data.history[i].text.to_lowercase().contains(&q))
            .collect();
        items.sort_by_key(|&i| !self.data.history[i].pinned);

        let enter = list_keys(ui, &mut self.selected, items.len());
        if enter && let Some(&i) = items.get(self.selected) {
            let entry = self.data.history[i].clone();
            self.choose_entry(&ctx, entry);
            return;
        }

        ui.separator();
        let mut chosen = None;
        let mut remove = None;
        egui::ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height() - 30.0).show(ui, |ui| {
            if items.is_empty() {
                ui.weak("履歴はまだありません。何かをコピーするとここに表示されます。");
            }
            for (row, &i) in items.iter().enumerate() {
                let e = &mut self.data.history[i];
                let visible = ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, egui::vec2(10.0, 40.0)));
                ui.horizontal(|ui| {
                    if ui.selectable_label(e.pinned, if e.pinned { "★" } else { "☆" }).on_hover_text("ピン留め").clicked() {
                        e.pinned = !e.pinned;
                        self.dirty = true;
                    }
                    if ui.small_button("×").on_hover_text("削除").clicked() {
                        remove = Some(i);
                    }
                    ui.weak(model::ago(e.time));
                    if let Some(name) = e.image.as_deref().filter(|_| e.kind == ClipKind::Image) {
                        match visible.then(|| thumb_texture(&mut self.thumbs, ui.ctx(), name)).flatten() {
                            Some(tex) => {
                                ui.add(egui::Image::new(&tex).max_height(40.0));
                            }
                            None => {
                                ui.allocate_space(egui::vec2(40.0, 40.0));
                            }
                        }
                    }
                    let label = match e.kind {
                        ClipKind::Files => format!("[ファイル] {}", preview(&e.text, 300)),
                        _ => preview(&e.text, 300),
                    };
                    let r = ui.add(egui::Button::selectable(row == self.selected, label).truncate());
                    if row == self.selected {
                        r.scroll_to_me(None);
                    }
                    if r.on_hover_text(preview(&e.text, 2000)).clicked() {
                        chosen = Some(e.clone());
                    }
                });
            }
        });
        if let Some(i) = remove {
            self.data.history.remove(i);
            self.dirty = true;
        }
        if let Some(entry) = chosen {
            self.choose_entry(&ctx, entry);
        }
        ui.horizontal(|ui| {
            ui.weak(format!("{} 件", self.data.history.len()));
            if ui.button("ピン以外をすべて削除").clicked() {
                self.data.history.retain(|e| e.pinned);
                self.dirty = true;
            }
        });
    }

    fn snippets_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let q = self.search.to_lowercase();
        let items: Vec<usize> = (0..self.data.snippets.len())
            .filter(|&i| {
                let s = &self.data.snippets[i];
                q.is_empty() || s.name.to_lowercase().contains(&q) || s.body.to_lowercase().contains(&q)
            })
            .collect();

        egui::Panel::left("snippet_list").resizable(true).default_size(240.0).show(ui, |ui| {
            let search = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("検索…"));
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            if search.changed() {
                self.selected = 0;
            }
            if ui.button("＋ 新規スニペット").clicked() {
                self.data.snippets.push(Snippet { name: "新しいスニペット".into(), body: String::new() });
                self.snippet_sel = Some(self.data.snippets.len() - 1);
                self.search.clear();
                self.dirty = true;
            }
            ui.separator();
            if search.has_focus() || !ui.ctx().egui_wants_keyboard_input() {
                let enter = list_keys(ui, &mut self.selected, items.len());
                if enter && let Some(&i) = items.get(self.selected) {
                    let body = self.data.snippets[i].body.clone();
                    self.choose(&ctx, body);
                    return;
                }
            }
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for (row, &i) in items.iter().enumerate() {
                    let s = &self.data.snippets[i];
                    let r = ui.selectable_label(row == self.selected || self.snippet_sel == Some(i), &s.name);
                    let r = r.on_hover_text(preview(&s.body, 2000));
                    if r.double_clicked() {
                        let body = s.body.clone();
                        self.choose(&ctx, body);
                    } else if r.clicked() {
                        self.snippet_sel = Some(i);
                        self.selected = row;
                    }
                }
            });
        });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            let Some(i) = self.snippet_sel.filter(|&i| i < self.data.snippets.len()) else {
                ui.weak("スニペットを選択するか新規作成してください。\nホットキーで開いて Enter で貼り付け、ダブルクリックでも貼り付けできます。");
                return;
            };
            let mut delete = false;
            let mut paste = None;
            let s = &mut self.data.snippets[i];
            ui.horizontal(|ui| {
                ui.label("名前");
                self.dirty |= ui.text_edit_singleline(&mut s.name).changed();
                if ui.button("貼り付け").clicked() {
                    paste = Some(s.body.clone());
                }
                if ui.button("削除").clicked() {
                    delete = true;
                }
            });
            egui::ScrollArea::vertical().show(ui, |ui| {
                let edit = egui::TextEdit::multiline(&mut s.body)
                    .desired_width(f32::INFINITY)
                    .desired_rows(16)
                    .code_editor();
                self.dirty |= ui.add(edit).changed();
            });
            if delete {
                self.data.snippets.remove(i);
                self.snippet_sel = None;
                self.dirty = true;
            }
            if let Some(body) = paste {
                self.choose(&ctx, body);
            }
        });
    }

    fn notes_tab(&mut self, ui: &mut egui::Ui) {
        self.data.notes.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated.cmp(&a.updated)));

        egui::Panel::left("note_list").resizable(true).default_size(220.0).show(ui, |ui| {
            if ui.button("＋ 新規メモ").clicked() {
                self.new_note();
            }
            if self.data.settings.note_expire_days > 0 {
                ui.weak(format!("ピンなしのメモは {} 日で自動削除", self.data.settings.note_expire_days));
            }
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for n in &self.data.notes {
                    let title = note_title(n);
                    let label = if n.pinned { format!("★ {title}") } else { title };
                    let r = ui.selectable_label(self.note_sel == Some(n.id), label);
                    if r.on_hover_text(model::ago(n.updated)).clicked() {
                        self.note_sel = Some(n.id);
                    }
                }
            });
        });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            let Some(idx) = self.note_sel.and_then(|id| self.data.notes.iter().position(|n| n.id == id)) else {
                ui.weak("メモを選択するか新規作成してください。");
                return;
            };
            let mut delete = false;
            let n = &mut self.data.notes[idx];
            let mut changed = false;
            ui.horizontal(|ui| {
                changed |= ui.add(egui::TextEdit::singleline(&mut n.title).hint_text("タイトル（空なら本文の1行目）")).changed();
                changed |= ui.checkbox(&mut n.pinned, "ピン留め").changed();
                if ui.button("削除").clicked() {
                    delete = true;
                }
                if ui.button("コピー").clicked() {
                    let _ = clipboard::set_text(&n.body);
                }
            });
            ui.weak(format!("更新: {}", model::ago(n.updated)));
            egui::ScrollArea::vertical().show(ui, |ui| {
                let body = ui.add_sized(
                    ui.available_size(),
                    egui::TextEdit::multiline(&mut n.body).hint_text("ここにメモを書く…"),
                );
                if std::mem::take(&mut self.focus_note) {
                    body.request_focus();
                }
                changed |= body.changed();
            });
            if changed {
                n.updated = model::now();
                self.dirty = true;
            }
            if delete {
                self.data.notes.remove(idx);
                self.note_sel = None;
                self.dirty = true;
            }
        });
    }

    fn remap_tab(&mut self, ui: &mut egui::Ui) {
        ui.label("キーやキーの組み合わせを別のキーに置き換えます。");
        ui.weak("例: CapsLock → LCtrl ／ Ctrl+H → Backspace ／ Muhenkan+J → Ctrl+Left");
        ui.weak("     Henkan+H → Left（Henkan を押している間 H が ← になる。Shift も併用可）");
        ui.weak("Henkan などの前置キーは、単独で押して離すと本来のキー（単独のリマップがあればその先）として働きます。");
        ui.separator();

        if let Some((row, is_to)) = self.capturing
            && let Some(keys) = self.platform.poll_capture()
        {
            if let Some(r) = self.draft_remaps.get_mut(row) {
                *(if is_to { &mut r.to } else { &mut r.from }) = keys::combo_from_keys(&keys);
            }
            self.capturing = None;
        }

        let mut remove = None;
        let mut capture = None;
        let capturing = self.capturing;
        egui::ScrollArea::vertical().max_height(ui.available_height() - 80.0).show(ui, |ui| {
            egui::Grid::new("remaps").striped(true).num_columns(5).show(ui, |ui| {
                ui.strong("有効");
                ui.strong("元キー");
                ui.label("");
                ui.strong("割り当て先");
                ui.label("");
                ui.end_row();
                for (i, r) in self.draft_remaps.iter_mut().enumerate() {
                    ui.checkbox(&mut r.enabled, "");
                    for (is_to, value) in [(false, &mut r.from), (true, &mut r.to)] {
                        ui.horizontal(|ui| {
                            if capturing == Some((i, is_to)) {
                                ui.add_sized([160.0, 20.0], egui::Label::new(RichText::new("キーを押してください…").strong()));
                                if ui.small_button("中止").clicked() {
                                    capture = Some(None);
                                }
                            } else {
                                let hint = if is_to { "Left / Ctrl+Left / Disabled" } else { "Henkan+H" };
                                ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(160.0));
                                if ui.small_button("入力").on_hover_text("押したキーの組み合わせを入力").clicked() {
                                    capture = Some(Some((i, is_to)));
                                }
                            }
                        });
                        if !is_to {
                            ui.label("→");
                        }
                    }
                    ui.horizontal(|ui| {
                        if ui.small_button("×").clicked() {
                            remove = Some(i);
                        }
                        match remap::validate(r) {
                            Ok(()) => ui.colored_label(egui::Color32::from_rgb(80, 180, 100), "OK"),
                            Err(e) => ui.colored_label(ui.visuals().error_fg_color, e),
                        };
                    });
                    ui.end_row();
                }
            });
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
        ui.horizontal(|ui| {
            if ui.button("＋ 追加").clicked() {
                self.draft_remaps.push(RemapRule { enabled: true, from: String::new(), to: String::new() });
            }
            let changed = self.draft_remaps != self.data.settings.remaps;
            if ui.add_enabled(changed, egui::Button::new("適用")).clicked() {
                self.data.settings.remaps = self.draft_remaps.clone();
                self.apply_settings();
            }
            if ui.add_enabled(changed, egui::Button::new("元に戻す")).clicked() {
                self.draft_remaps = self.data.settings.remaps.clone();
            }
        });
        ui.collapsing("キー名の一覧", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.weak("修飾キー: Ctrl Alt Shift Win ／ 無効化: Disabled ／ キー:");
                for k in keys::KEYS {
                    ui.monospace(k.name);
                }
                ui.weak("／ 一覧にないキーは 0x1D のようにコードで指定");
            });
        });
        ui.weak("※ 管理者権限で動いているアプリには、velqit も管理者として起動しないと効きません。");
    }

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("ホットキー");
        egui::Grid::new("hotkeys").num_columns(2).show(ui, |ui| {
            for (label, value) in [
                ("クリップボード履歴", &mut self.draft_hotkeys.clipboard),
                ("スニペット", &mut self.draft_hotkeys.snippets),
                ("新規メモ", &mut self.draft_hotkeys.new_note),
            ] {
                ui.label(label);
                ui.text_edit_singleline(value);
                ui.end_row();
            }
        });
        ui.weak("例: Ctrl+Alt+V, Win+Shift+C。空欄で無効。");
        let changed = self.draft_hotkeys != self.data.settings.hotkeys;
        if ui.add_enabled(changed, egui::Button::new("ホットキーを適用")).clicked() {
            self.data.settings.hotkeys = self.draft_hotkeys.clone();
            self.apply_settings();
        }

        ui.separator();
        ui.heading("動作");
        let s = &mut self.data.settings;
        let mut changed = false;
        changed |= ui.checkbox(&mut s.paste_after_select, "選択した項目を直前のウィンドウに貼り付ける").changed();
        ui.horizontal(|ui| {
            ui.label("履歴の最大件数（ピン留めを除く）");
            changed |= ui.add(egui::DragValue::new(&mut s.history_limit).range(10..=10000)).changed();
        });
        ui.horizontal(|ui| {
            ui.label("ピンなしメモの自動削除（日、0 で無効）");
            changed |= ui.add(egui::DragValue::new(&mut s.note_expire_days).range(0..=3650)).changed();
        });
        changed |= ui.checkbox(&mut s.record_images, "画像のコピーを履歴に記録する").changed();
        changed |= ui.checkbox(&mut s.record_files, "ファイルのコピー（エクスプローラー）を履歴に記録する").changed();
        if changed {
            self.data.trim_history();
            clipboard::configure(&self.data.settings);
            self.dirty = true;
        }

        if ui
            .add_enabled(cfg!(windows), egui::Checkbox::new(&mut self.autostart, "ログイン時に自動で起動する（トレイに常駐）"))
            .changed()
        {
            if let Err(e) = platform::set_autostart(self.autostart) {
                self.status = format!("自動起動の設定に失敗しました: {e}");
            }
            self.autostart = platform::autostart_enabled();
        }

        ui.separator();
        self.excluded_apps_section(ui);

        ui.separator();
        ui.horizontal(|ui| {
            ui.label("データの保存先:");
            ui.monospace(Data::dir().display().to_string());
        });
        ui.add_space(8.0);
        if ui.button("velqit を終了").clicked() {
            self.quitting = true;
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn excluded_apps_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("履歴に記録しないアプリ");
        ui.weak("これらのアプリでコピーした内容は履歴に残しません（exe 名。例: keepass.exe）。");
        let mut remove = None;
        for (i, app) in self.data.settings.excluded_apps.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button("×").clicked() {
                    remove = Some(i);
                }
                ui.monospace(app);
            });
        }
        let mut add = None;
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
                if !self.data.settings.excluded_apps.contains(&last) && ui.small_button("除外に追加").clicked() {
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

    fn data_tab(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.heading("バックアップ");
            ui.horizontal(|ui| {
                self.dirty |= ui.checkbox(&mut self.data.settings.auto_backup, "1日1回、自動でバックアップする").changed();
                ui.label("保存する世代数");
                self.dirty |= ui.add(egui::DragValue::new(&mut self.data.settings.backup_keep).range(1..=100)).changed();
            });
            if ui.button("今すぐバックアップ").clicked() {
                self.backup_now();
            }
            ui.weak(format!("保存先: {}（画像はバックアップに含まれません）", Data::backups_dir().display()));
            let mut restore = None;
            for b in Data::list_backups(&Data::backups_dir()) {
                ui.horizontal(|ui| {
                    if ui.small_button("復元").on_hover_text("現在のデータを置き換えます（復元前に自動でバックアップ）").clicked() {
                        restore = Some(b.path.clone());
                    }
                    ui.monospace(b.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                    ui.weak(model::ago(b.time));
                });
            }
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

            ui.separator();
            ui.heading("エクスポート");
            ui.horizontal(|ui| {
                ui.label("出力先");
                ui.add(egui::TextEdit::singleline(&mut self.export_path).desired_width(f32::INFINITY));
            });
            ui.horizontal(|ui| {
                if ui.button("JSON で書き出す（全データ）").clicked() {
                    let r = serde_json::to_vec_pretty(&self.data).map_err(|e| e.to_string());
                    self.write_export(r);
                }
                if ui.button("Markdown で書き出す（スニペット・メモ・ピン留め）").clicked() {
                    let md = self.data.to_markdown().into_bytes();
                    self.write_export(Ok(md));
                }
            });

            ui.separator();
            ui.heading("インポート");
            ui.horizontal(|ui| {
                ui.label("読み込むファイル");
                ui.add(egui::TextEdit::singleline(&mut self.import_path).desired_width(f32::INFINITY));
            });
            ui.horizontal(|ui| {
                if ui.button("追加で読み込む").on_hover_text("重複を除いて履歴・スニペット・メモを追加。設定は変えません").clicked() {
                    match Data::load_file(std::path::Path::new(&self.import_path)) {
                        Ok(d) => {
                            self.data.merge(d);
                            self.dirty = true;
                            self.status = "読み込みました".into();
                        }
                        Err(e) => self.status = e,
                    }
                }
                if self.confirm_replace {
                    if ui.button("本当に置き換える").clicked() {
                        self.confirm_replace = false;
                        match Data::load_file(std::path::Path::new(&self.import_path)) {
                            Ok(d) => {
                                self.backup_now();
                                self.replace_data(d);
                                self.status = "置き換えました".into();
                            }
                            Err(e) => self.status = e,
                        }
                    }
                    if ui.button("やめる").clicked() {
                        self.confirm_replace = false;
                    }
                } else if ui.button("設定も含めて置き換える…").clicked() {
                    self.confirm_replace = true;
                }
            });
        });
    }

    fn write_export(&mut self, bytes: Result<Vec<u8>, String>) {
        let path = std::path::PathBuf::from(&self.export_path);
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

    fn backup_now(&mut self) {
        match self.data.backup_to(&Data::backups_dir(), self.data.settings.backup_keep) {
            Ok(p) => self.status = format!("バックアップしました: {}", p.display()),
            Err(e) => self.status = format!("バックアップに失敗しました: {e}"),
        }
    }

    /// Writes a backup when the newest one is more than a day old (and there is data worth saving).
    fn auto_backup(&mut self) {
        if !self.data.settings.auto_backup || self.data.is_empty() {
            return;
        }
        let latest = Data::list_backups(&Data::backups_dir()).first().map(|b| b.time);
        if latest.is_none_or(|t| model::now().saturating_sub(t) > 86400) {
            self.backup_now();
        }
    }

    fn replace_data(&mut self, d: Data) {
        self.stop_capture();
        self.data = d;
        self.draft_hotkeys = self.data.settings.hotkeys.clone();
        self.draft_remaps = self.data.settings.remaps.clone();
        self.note_sel = None;
        self.snippet_sel = None;
        clipboard::configure(&self.data.settings);
        self.apply_settings();
    }

    fn apply_settings(&mut self) {
        self.errors = self.platform.apply(&self.data.settings);
        self.status = if self.errors.is_empty() { "適用しました".into() } else { String::new() };
        self.dirty = true;
    }
}

impl eframe::App for VelqitApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(item) = self.clip_rx.try_recv() {
            match item {
                ClipItem::Text(t) => self.data.push_item(ClipKind::Text, t, None),
                ClipItem::Files(f) => self.data.push_item(ClipKind::Files, f.join("\n"), None),
                ClipItem::Image { name, w, h } => {
                    self.data.push_item(ClipKind::Image, format!("画像 {w}×{h}"), Some(name))
                }
            }
            self.dirty = true;
        }
        while let Ok(ev) = self.ev_rx.try_recv() {
            match ev {
                Event::Hotkey(HotkeyAction::Clipboard) => self.show(ctx, Tab::Clipboard),
                Event::Hotkey(HotkeyAction::Snippets) => self.show(ctx, Tab::Snippets),
                Event::Hotkey(HotkeyAction::NewNote) => {
                    self.new_note();
                    self.show(ctx, Tab::Notes);
                }
                Event::TrayOpen => {
                    let tab = self.tab;
                    self.show(ctx, tab);
                }
                Event::TrayQuit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        if self.last_expire.elapsed() > Duration::from_secs(60) {
            self.last_expire = Instant::now();
            self.dirty |= self.data.expire_notes();
            self.auto_backup();
        }
        if self.dirty && self.last_save.elapsed() > Duration::from_secs(1) {
            self.save();
        } else if self.dirty {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide(&ctx);
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) && matches!(self.tab, Tab::Clipboard | Tab::Snippets) {
            self.hide(&ctx);
        }

        egui::Panel::top("tabs").show(ui, |ui| {
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (Tab::Clipboard, "クリップボード"),
                    (Tab::Snippets, "スニペット"),
                    (Tab::Notes, "メモ"),
                    (Tab::Remap, "キーリマップ"),
                    (Tab::Data, "データ"),
                    (Tab::Settings, "設定"),
                ] {
                    if ui.selectable_label(self.tab == tab, label).clicked() && self.tab != tab {
                        self.stop_capture();
                        self.tab = tab;
                        self.search.clear();
                        self.selected = 0;
                        self.focus_search = true;
                    }
                }
            });
        });

        if !self.errors.is_empty() || !self.status.is_empty() {
            egui::Panel::bottom("status").show(ui, |ui| {
                for e in &self.errors {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                if !self.status.is_empty() {
                    ui.label(RichText::new(&self.status).weak());
                }
            });
        }

        egui::CentralPanel::default_margins().show(ui, |ui| match self.tab {
            Tab::Clipboard => self.clipboard_tab(ui),
            Tab::Snippets => self.snippets_tab(ui),
            Tab::Notes => self.notes_tab(ui),
            Tab::Remap => self.remap_tab(ui),
            Tab::Data => self.data_tab(ui),
            Tab::Settings => self.settings_tab(ui),
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save();
        self.platform.shutdown();
    }
}

/// Handles Up/Down in a list; returns true when Enter was pressed.
fn list_keys(ui: &egui::Ui, selected: &mut usize, len: usize) -> bool {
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

/// Loads (once) the thumbnail texture for a stored image.
fn thumb_texture(
    cache: &mut HashMap<String, Option<egui::TextureHandle>>,
    ctx: &egui::Context,
    name: &str,
) -> Option<egui::TextureHandle> {
    cache
        .entry(name.to_string())
        .or_insert_with(|| clipboard::load_thumbnail(name).map(|img| ctx.load_texture(name, img, Default::default())))
        .clone()
}

fn preview(text: &str, max: usize) -> String {
    let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = if max > 200 { text } else { one_line.as_str() };
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

fn note_title(n: &Note) -> String {
    let t = n.title.trim();
    if !t.is_empty() {
        return preview(t, 40);
    }
    match n.body.lines().find(|l| !l.trim().is_empty()) {
        Some(l) => preview(l, 40),
        None => "（無題）".into(),
    }
}
