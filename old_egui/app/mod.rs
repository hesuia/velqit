//! The window. Each tab lives in its own module; this file holds the shared state,
//! actions used by several tabs, and the frame around them (tab bar, hint/status bar).

mod clipboard_tab;
mod data_tab;
mod note_window;
mod notes_tab;
mod remap_tab;
mod settings_tab;
mod snippets_tab;
mod widgets;

use crate::clipboard::{self, ClipItem};
use crate::model::{self, ClipEntry, ClipFilter, ClipKind, Data, Hotkeys, Note, Period, RemapRule, Source, VELQIT};
use crate::platform::{self, Event, HotkeyAction, Platform};
use crossbeam_channel::Receiver;
use eframe::egui::{self, Align, Key, Layout, RichText, ViewportCommand};
use note_window::NoteWindow;
use snippets_tab::SnippetSort;
use std::time::{Duration, Instant};
use widgets::key_hints;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Clipboard,
    Snippets,
    Notes,
    Remap,
    Data,
    Settings,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Clipboard => "クリップボード",
            Tab::Snippets => "スニペット",
            Tab::Notes => "メモ",
            Tab::Remap => "キーリマップ",
            Tab::Data => "データ",
            Tab::Settings => "設定",
        }
    }
}

/// A history entry being edited, identified by its text when editing started.
struct ClipEdit {
    kind: ClipKind,
    before: String,
    buf: String,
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
    /// A delete button in the current tab was clicked once and waits for confirmation.
    confirm_delete: bool,
    /// What velqit itself last put on the clipboard, so the watcher's echo is not counted again.
    self_set: Option<(ClipKind, String)>,
    snippet_sort: SnippetSort,
    note_period: Period,
    snippet_sel: Option<usize>,
    note_sel: Option<u64>,
    focus_note: bool,
    /// Notes open in their own windows.
    note_windows: Vec<NoteWindow>,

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
            confirm_delete: false,
            self_set: None,
            snippet_sort: SnippetSort::Name,
            note_period: Period::All,
            snippet_sel: None,
            note_sel: None,
            focus_note: false,
            note_windows: Vec::new(),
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
        self.confirm_delete = false;
        self.confirm_replace = false;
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

    /// What choosing an item does, as a button label.
    fn choose_label(&self) -> &'static str {
        if self.data.settings.paste_after_select { "貼り付け" } else { "コピー" }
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
        self.note_windows.clear();
        self.snippet_sel = None;
        clipboard::configure(&self.data.settings);
        self.apply_settings();
    }

    fn apply_settings(&mut self) {
        self.errors = self.platform.apply(&self.data.settings);
        self.status = if self.errors.is_empty() { "適用しました".into() } else { String::new() };
        self.dirty = true;
    }

    /// The hotkey that opens `tab`, if any, for hints in the UI.
    fn hotkey_for(&self, tab: Tab) -> Option<&str> {
        let h = &self.data.settings.hotkeys;
        let key = match tab {
            Tab::Clipboard => &h.clipboard,
            Tab::Snippets => &h.snippets,
            Tab::Notes => &h.new_note,
            _ => return None,
        };
        (!key.trim().is_empty()).then_some(key.as_str())
    }

    /// Daily tools on the left, configuration on the right.
    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut clicked = None;
        let mut tab_button = |ui: &mut egui::Ui, tab: Tab| {
            let text = RichText::new(tab.label()).size(14.0);
            let mut r = ui.selectable_label(self.tab == tab, text);
            if let Some(key) = self.hotkey_for(tab) {
                let what = if tab == Tab::Notes { "新規メモ" } else { "開く" };
                r = r.on_hover_text(format!("{key} でどこからでも{what}"));
            }
            if r.clicked() && self.tab != tab {
                clicked = Some(tab);
            }
        };
        ui.horizontal(|ui| {
            for tab in [Tab::Clipboard, Tab::Snippets, Tab::Notes] {
                tab_button(ui, tab);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for tab in [Tab::Settings, Tab::Data, Tab::Remap] {
                    tab_button(ui, tab);
                }
            });
        });
        if let Some(tab) = clicked {
            self.go(tab);
        }
    }

    /// Keyboard/mouse hints for the current tab, shown at the bottom of the window.
    fn hints(&self) -> Vec<(String, &'static str)> {
        let s = |k: &str| k.to_string();
        let choose = self.choose_label();
        let mut v = match self.tab {
            Tab::Clipboard if self.clip_edit.is_some() => vec![(s("Esc"), "編集をやめる")],
            Tab::Clipboard => {
                let click = if self.show_detail { "ダブルクリック" } else { "クリック" };
                vec![(s("↑↓"), "選択"), (s("Enter"), choose), (s(click), choose), (s("右クリック"), "ピン留め・削除"), (s("Esc"), "閉じる")]
            }
            Tab::Snippets => vec![(s("↑↓"), "選択"), (s("Enter"), choose), (s("ダブルクリック"), choose), (s("Esc"), "閉じる")],
            _ => Vec::new(),
        };
        if let Some(key) = self.hotkey_for(self.tab) {
            v.push((key.to_string(), if self.tab == Tab::Notes { "どこからでも新規メモ" } else { "どこからでも開く" }));
        }
        v
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        let hints = self.hints();
        if hints.is_empty() && self.errors.is_empty() && self.status.is_empty() {
            return;
        }
        egui::Panel::bottom("status").show(ui, |ui| {
            for e in &self.errors {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            if !self.status.is_empty() {
                ui.horizontal(|ui| {
                    if ui.small_button("×").on_hover_text("消す").clicked() {
                        self.status.clear();
                    }
                    ui.add(egui::Label::new(&self.status).truncate());
                });
            }
            if !hints.is_empty() {
                ui.horizontal_wrapped(|ui| key_hints(ui, &hints));
            }
        });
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
            ui.add_space(2.0);
            self.tab_bar(ui);
            ui.add_space(2.0);
        });
        self.bottom_bar(ui);

        egui::CentralPanel::default_margins().show(ui, |ui| match self.tab {
            Tab::Clipboard => self.clipboard_tab(ui),
            Tab::Snippets => self.snippets_tab(ui),
            Tab::Notes => self.notes_tab(ui),
            Tab::Remap => self.remap_tab(ui),
            Tab::Data => self.data_tab(ui),
            Tab::Settings => self.settings_tab(ui),
        });
        self.note_windows(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save();
        self.platform.shutdown();
    }
}
