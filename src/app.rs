use crate::clipboard::{self, ClipItem};
use crate::keys;
use crate::model::{self, ClipEntry, ClipFilter, ClipKind, Data, Hotkeys, Note, Period, RemapRule, Snippet, Source, VELQIT};
use crate::remap;
use crate::platform::{self, Event, HotkeyAction, Platform};
use crossbeam_channel::Receiver;
use eframe::egui::{self, Key, RichText, ViewportCommand};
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

#[derive(Clone, Copy, PartialEq)]
enum SnippetSort {
    Name,
    Updated,
    MostUsed,
    RecentlyUsed,
}

impl SnippetSort {
    const ALL: [SnippetSort; 4] = [SnippetSort::Name, SnippetSort::Updated, SnippetSort::MostUsed, SnippetSort::RecentlyUsed];

    fn label(self) -> &'static str {
        match self {
            SnippetSort::Name => "名前順",
            SnippetSort::Updated => "更新順",
            SnippetSort::MostUsed => "よく使う順",
            SnippetSort::RecentlyUsed => "最近使った順",
        }
    }
}

/// A history entry being edited, identified by its text when editing started.
struct ClipEdit {
    kind: ClipKind,
    before: String,
    buf: String,
}

enum DetailAction {
    Choose,
    Edit,
    SaveEdit,
    CancelEdit,
    Revert,
    ToSnippet,
    ToNote,
    FilterApp,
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
    clip_filter: ClipFilter,
    show_detail: bool,
    clip_edit: Option<ClipEdit>,
    /// What velqit itself last put on the clipboard, so the watcher's echo is not counted again.
    self_set: Option<(ClipKind, String)>,
    snippet_sort: SnippetSort,
    note_period: Period,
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
            clip_filter: ClipFilter::default(),
            show_detail: true,
            clip_edit: None,
            self_set: None,
            snippet_sort: SnippetSort::Name,
            note_period: Period::All,
            snippet_sel: None,
            note_sel: None,
            focus_note: false,
            autostart: platform::autostart_enabled(),
            excl_input: String::new(),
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
        self.go(tab);
        // A hotkey should always show the newest items.
        self.clip_filter = ClipFilter::default();
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Switches tabs inside the window.
    fn go(&mut self, tab: Tab) {
        self.stop_capture();
        self.tab = tab;
        self.search.clear();
        self.selected = 0;
        self.focus_search = true;
        self.clip_edit = None;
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
    fn choose_snippet(&mut self, ctx: &egui::Context, i: usize) {
        let s = &mut self.data.snippets[i];
        s.last_used = model::now();
        s.uses = s.uses.saturating_add(1);
        let source = Source::new(VELQIT, format!("スニペット「{}」", s.name));
        let entry = ClipEntry::new(ClipKind::Text, s.body.clone(), source);
        self.choose_entry(ctx, entry);
    }

    fn choose_entry(&mut self, ctx: &egui::Context, entry: ClipEntry) {
        if let Err(e) = clipboard::set_entry(&entry) {
            self.status = format!("クリップボードに書き込めません: {e}");
            return;
        }
        self.self_set = Some((entry.kind, entry.text.clone()));
        // A reused history entry carries its own source, so its origin is kept.
        self.data.push_item(entry.kind, entry.text, entry.source);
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
        self.data.notes.push(Note { id, title: String::new(), body: String::new(), created: t, updated: t, pinned: false, source: Source::default() });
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
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("本文・ウィンドウ名で検索…")
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
        }
        let before = self.clip_filter.clone();
        self.clip_filter.query.clone_from(&self.search);
        self.filter_bar(ui);
        if self.clip_filter != before {
            self.selected = 0;
        }

        let now = model::now();
        let mut items: Vec<usize> =
            (0..self.data.history.len()).filter(|&i| self.clip_filter.matches(&self.data.history[i], now)).collect();
        items.sort_by_key(|&i| !self.data.history[i].pinned);
        self.selected = self.selected.min(items.len().saturating_sub(1));

        if self.clip_edit.is_none() && (search.has_focus() || !ctx.egui_wants_keyboard_input()) {
            let enter = list_keys(ui, &mut self.selected, items.len());
            if enter && let Some(&i) = items.get(self.selected) {
                let entry = self.data.history[i].clone();
                self.choose_entry(&ctx, entry);
                return;
            }
        }
        ui.separator();

        let current = items.get(self.selected).copied();
        if self.show_detail {
            egui::Panel::right("clip_detail").resizable(true).default_size(280.0).show(ui, |ui| {
                self.clip_detail(ui, current);
            });
        }

        egui::CentralPanel::default_margins().show(ui, |ui| {
            let mut chosen = None;
            let mut remove = None;
            egui::ScrollArea::vertical().auto_shrink(false).max_height(ui.available_height() - 30.0).show(ui, |ui| {
                if items.is_empty() {
                    if self.data.history.is_empty() {
                        ui.weak("履歴はまだありません。何かをコピーするとここに表示されます。");
                    } else {
                        ui.weak("条件に合う履歴はありません。");
                    }
                }
                for (row, &i) in items.iter().enumerate() {
                    let e = &mut self.data.history[i];
                    ui.horizontal(|ui| {
                        if ui.selectable_label(e.pinned, if e.pinned { "★" } else { "☆" }).on_hover_text("ピン留め").clicked() {
                            e.pinned = !e.pinned;
                            self.dirty = true;
                        }
                        if ui.small_button("×").on_hover_text("削除").clicked() {
                            remove = Some(i);
                        }
                        ui.weak(model::ago(e.time));
                        if !e.source.app.is_empty() {
                            ui.weak(app_label(&e.source.app));
                        }
                        if e.edited.is_some() {
                            ui.colored_label(ui.visuals().warn_fg_color, "編集");
                        }
                        let label = match e.kind {
                            ClipKind::Files => format!("[ファイル] {}", preview(&e.text, 300)),
                            _ => preview(&e.text, 300),
                        };
                        let r = ui.add(egui::Button::selectable(row == self.selected, label).truncate());
                        if row == self.selected {
                            r.scroll_to_me(None);
                        }
                        let r = r.on_hover_text(format!("{}\n\n{}", preview(&e.text, 2000), entry_meta(e)));
                        if r.double_clicked() || (r.clicked() && !self.show_detail) {
                            chosen = Some(e.clone());
                        } else if r.clicked() {
                            self.selected = row;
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
                ui.weak(format!("{} / {} 件", items.len(), self.data.history.len()));
                if ui.button("ピン以外をすべて削除").clicked() {
                    self.data.history.retain(|e| e.pinned);
                    self.dirty = true;
                }
                if ui.checkbox(&mut self.show_detail, "詳細を表示").on_hover_text("オフにするとクリック1回で貼り付け").changed() {
                    self.clip_edit = None;
                }
            });
        });
    }

    fn filter_bar(&mut self, ui: &mut egui::Ui) {
        let apps = self.data.history_apps();
        let f = &mut self.clip_filter;
        ui.horizontal_wrapped(|ui| {
            let kind_label = |k: Option<ClipKind>| match k {
                None => "すべての種類",
                Some(ClipKind::Text) => "テキスト",
                Some(ClipKind::Files) => "ファイル",
            };
            egui::ComboBox::from_id_salt("filter_kind").selected_text(kind_label(f.kind)).show_ui(ui, |ui| {
                for k in [None, Some(ClipKind::Text), Some(ClipKind::Files)] {
                    ui.selectable_value(&mut f.kind, k, kind_label(k));
                }
            });
            let app_text = match &f.app {
                None => "すべてのコピー元".to_string(),
                Some(a) => app_label(a),
            };
            egui::ComboBox::from_id_salt("filter_app").selected_text(app_text).show_ui(ui, |ui| {
                ui.selectable_value(&mut f.app, None, "すべてのコピー元");
                for (a, n) in &apps {
                    ui.selectable_value(&mut f.app, Some(a.clone()), format!("{}（{n}）", app_label(a)));
                }
            });
            egui::ComboBox::from_id_salt("filter_period").selected_text(f.period.label()).show_ui(ui, |ui| {
                for p in Period::ALL {
                    ui.selectable_value(&mut f.period, p, p.label());
                }
            });
            ui.checkbox(&mut f.pinned_only, "ピンのみ");
            ui.checkbox(&mut f.edited_only, "編集済みのみ");
            if f.is_active() && ui.small_button("解除").clicked() {
                *f = ClipFilter { query: f.query.clone(), ..Default::default() };
            }
        });
    }

    /// Metadata, editing and conversions for the selected history entry.
    fn clip_detail(&mut self, ui: &mut egui::Ui, current: Option<usize>) {
        let ctx = ui.ctx().clone();
        // An edit belongs to the entry it started on; drop it if the selection moved away.
        let key = current.map(|i| (self.data.history[i].kind, self.data.history[i].text.clone()));
        if self.clip_edit.as_ref().is_some_and(|ed| Some((ed.kind, ed.before.clone())) != key) {
            self.clip_edit = None;
        }
        let Some(i) = current else {
            ui.weak("項目を選択すると詳細を表示します。");
            return;
        };
        let e = &self.data.history[i];
        egui::Grid::new("clip_meta").num_columns(2).spacing([8.0, 2.0]).show(ui, |ui| {
            let mut row = |k: &str, v: String| {
                ui.weak(k);
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            };
            row("種類", match e.kind {
                ClipKind::Text => format!("テキスト（{} 文字）", e.text.chars().count()),
                ClipKind::Files => format!("ファイル（{} 件）", e.text.lines().count()),
            });
            row("コピー元", if e.source.app.is_empty() { "不明".into() } else { e.source.app.clone() });
            if !e.source.title.is_empty() {
                row("ウィンドウ", e.source.title.clone());
            }
            row("初回", model::datetime(e.created));
            row("最終", format!("{}（{}）", model::datetime(e.time), model::ago(e.time)));
            row("回数", format!("{} 回", e.count));
            row("編集", e.edited.map_or("なし".into(), model::datetime));
        });

        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button("貼り付け").clicked() {
                action = Some(DetailAction::Choose);
            }
            if e.kind == ClipKind::Text && self.clip_edit.is_none() && ui.button("編集").clicked() {
                action = Some(DetailAction::Edit);
            }
            if e.kind == ClipKind::Text && ui.button("スニペットにする").clicked() {
                action = Some(DetailAction::ToSnippet);
            }
            if e.kind == ClipKind::Text && ui.button("メモにする").clicked() {
                action = Some(DetailAction::ToNote);
            }
            if self.clip_filter.app.as_ref() != Some(&e.source.app) && ui.button("このコピー元で絞り込む").clicked() {
                action = Some(DetailAction::FilterApp);
            }
        });
        ui.separator();

        if let Some(ed) = &mut self.clip_edit {
            egui::ScrollArea::vertical().max_height(ui.available_height() - 30.0).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut ed.buf).desired_width(f32::INFINITY).desired_rows(8));
            });
            ui.horizontal(|ui| {
                if ui.button("保存").clicked() {
                    action = Some(DetailAction::SaveEdit);
                }
                if ui.button("キャンセル").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    action = Some(DetailAction::CancelEdit);
                }
            });
        } else {
            egui::ScrollArea::vertical().id_salt("clip_text").max_height(ui.available_height() - 30.0).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(preview(&e.text, 5000)).monospace()).wrap());
                if let Some(o) = &e.original {
                    ui.separator();
                    ui.weak("元のテキスト");
                    ui.add(egui::Label::new(RichText::new(preview(o, 5000)).monospace().weak()).wrap());
                }
            });
            if e.original.is_some() && ui.button("元に戻す").clicked() {
                action = Some(DetailAction::Revert);
            }
        }

        let e = &mut self.data.history[i];
        match action {
            None => {}
            Some(DetailAction::Choose) => {
                let entry = e.clone();
                self.choose_entry(&ctx, entry);
            }
            Some(DetailAction::Edit) => {
                self.clip_edit = Some(ClipEdit { kind: e.kind, before: e.text.clone(), buf: e.text.clone() });
            }
            Some(DetailAction::SaveEdit) => {
                if let Some(ed) = self.clip_edit.take() {
                    e.edit(ed.buf);
                    self.dirty = true;
                }
            }
            Some(DetailAction::CancelEdit) => self.clip_edit = None,
            Some(DetailAction::Revert) => {
                e.revert();
                self.dirty = true;
            }
            Some(DetailAction::ToSnippet) => {
                let name = preview(e.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("新しいスニペット"), 30);
                let s = Snippet::new(name, e.text.clone(), e.source.clone());
                self.data.snippets.push(s);
                self.go(Tab::Snippets);
                self.snippet_sel = Some(self.data.snippets.len() - 1);
                self.dirty = true;
            }
            Some(DetailAction::ToNote) => {
                let (body, source) = (e.text.clone(), e.source.clone());
                self.new_note();
                if let Some(n) = self.data.notes.last_mut() {
                    n.body = body;
                    n.source = source;
                }
                self.go(Tab::Notes);
            }
            Some(DetailAction::FilterApp) => self.clip_filter.app = Some(e.source.app.clone()),
        }
    }

    fn snippets_tab(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let q = self.search.to_lowercase();
        let mut items: Vec<usize> = (0..self.data.snippets.len())
            .filter(|&i| {
                let s = &self.data.snippets[i];
                q.is_empty() || s.name.to_lowercase().contains(&q) || s.body.to_lowercase().contains(&q)
            })
            .collect();
        let sn = &self.data.snippets;
        match self.snippet_sort {
            SnippetSort::Name => items.sort_by_key(|&i| sn[i].name.to_lowercase()),
            SnippetSort::Updated => items.sort_by_key(|&i| std::cmp::Reverse(sn[i].updated)),
            SnippetSort::MostUsed => items.sort_by_key(|&i| (std::cmp::Reverse(sn[i].uses), std::cmp::Reverse(sn[i].last_used))),
            SnippetSort::RecentlyUsed => items.sort_by_key(|&i| std::cmp::Reverse(sn[i].last_used)),
        }

        egui::Panel::left("snippet_list").resizable(true).default_size(240.0).show(ui, |ui| {
            let search = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("検索…"));
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            if search.changed() {
                self.selected = 0;
            }
            ui.horizontal(|ui| {
                if ui.button("＋ 新規スニペット").clicked() {
                    self.data.snippets.push(Snippet::new("新しいスニペット".into(), String::new(), Source::default()));
                    self.snippet_sel = Some(self.data.snippets.len() - 1);
                    self.search.clear();
                    self.dirty = true;
                }
                let sort = &mut self.snippet_sort;
                egui::ComboBox::from_id_salt("snippet_sort").selected_text(sort.label()).show_ui(ui, |ui| {
                    for o in SnippetSort::ALL {
                        ui.selectable_value(sort, o, o.label());
                    }
                });
            });
            ui.separator();
            if search.has_focus() || !ui.ctx().egui_wants_keyboard_input() {
                let enter = list_keys(ui, &mut self.selected, items.len());
                if enter && let Some(&i) = items.get(self.selected) {
                    self.choose_snippet(&ctx, i);
                    return;
                }
            }
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for (row, &i) in items.iter().enumerate() {
                    let s = &self.data.snippets[i];
                    let r = ui.selectable_label(row == self.selected || self.snippet_sel == Some(i), &s.name);
                    let r = r.on_hover_text(format!("{}\n\n{}", preview(&s.body, 2000), snippet_meta(s)));
                    if r.double_clicked() {
                        self.choose_snippet(&ctx, i);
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
            let mut paste = false;
            let mut changed = false;
            let s = &mut self.data.snippets[i];
            ui.horizontal(|ui| {
                ui.label("名前");
                changed |= ui.text_edit_singleline(&mut s.name).changed();
                paste = ui.button("貼り付け").clicked();
                delete = ui.button("削除").clicked();
            });
            ui.weak(snippet_meta(s).replace('\n', " ・ "));
            egui::ScrollArea::vertical().show(ui, |ui| {
                let edit = egui::TextEdit::multiline(&mut s.body)
                    .desired_width(f32::INFINITY)
                    .desired_rows(16)
                    .code_editor();
                changed |= ui.add(edit).changed();
            });
            if changed {
                s.updated = model::now();
                self.dirty = true;
            }
            if delete {
                self.data.snippets.remove(i);
                self.snippet_sel = None;
                self.dirty = true;
            } else if paste {
                self.choose_snippet(&ctx, i);
            }
        });
    }

    fn notes_tab(&mut self, ui: &mut egui::Ui) {
        self.data.notes.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated.cmp(&a.updated)));

        egui::Panel::left("note_list").resizable(true).default_size(220.0).show(ui, |ui| {
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("タイトル・本文で検索…"));
            ui.horizontal(|ui| {
                if ui.button("＋ 新規メモ").clicked() {
                    self.search.clear();
                    self.note_period = Period::All;
                    self.new_note();
                }
                let period = &mut self.note_period;
                egui::ComboBox::from_id_salt("note_period").selected_text(period.label()).show_ui(ui, |ui| {
                    for p in Period::ALL {
                        ui.selectable_value(period, p, p.label());
                    }
                })
                .response
                .on_hover_text("更新日で絞り込む");
            });
            if self.data.settings.note_expire_days > 0 {
                ui.weak(format!("ピンなしのメモは {} 日で自動削除", self.data.settings.note_expire_days));
            }
            ui.separator();
            let q = self.search.trim().to_lowercase();
            let since = self.note_period.since(model::now());
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let sel = self.note_sel;
                let visible = |n: &&Note| {
                    // Keep the open note listed even when it stops matching while being edited.
                    sel == Some(n.id)
                        || (n.updated >= since
                            && (q.is_empty() || n.title.to_lowercase().contains(&q) || n.body.to_lowercase().contains(&q)))
                };
                for n in self.data.notes.iter().filter(visible) {
                    let title = note_title(n);
                    let label = if n.pinned { format!("★ {title}") } else { title };
                    let r = ui.selectable_label(self.note_sel == Some(n.id), label);
                    if r.on_hover_text(note_meta(n).replace(" ・ ", "\n")).clicked() {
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
            ui.weak(note_meta(n));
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
            ui.weak(format!("保存先: {}", Data::backups_dir().display()));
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
            if self.self_set.take().is_some_and(|(k, t)| k == item.kind && t == item.text) {
                continue;
            }
            self.data.push_item(item.kind, item.text, item.source);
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
        if ctx.input(|i| i.key_pressed(Key::Escape)) && matches!(self.tab, Tab::Clipboard | Tab::Snippets) && self.clip_edit.is_none() {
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
                        self.go(tab);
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

fn preview(text: &str, max: usize) -> String {
    let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = if max > 200 { text } else { one_line.as_str() };
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// `chrome.exe` -> `chrome`; empty -> "不明".
fn app_label(app: &str) -> String {
    match app {
        "" => "不明".into(),
        a => a.strip_suffix(".exe").unwrap_or(a).to_string(),
    }
}

fn entry_meta(e: &ClipEntry) -> String {
    let mut s = format!("コピー元: {}\n初回: {}\n最終: {}（{} 回）", e.source.describe(), model::datetime(e.created), model::datetime(e.time), e.count);
    if let Some(t) = e.edited {
        s.push_str(&format!("\n編集: {}", model::datetime(t)));
    }
    s
}

fn snippet_meta(s: &Snippet) -> String {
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

fn note_meta(n: &Note) -> String {
    let mut s = format!("作成: {} ・ 更新: {}（{}）", model::datetime(n.created), model::datetime(n.updated), model::ago(n.updated));
    if !n.source.is_empty() {
        s.push_str(&format!(" ・ 由来: {}", n.source.describe()));
    }
    s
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
