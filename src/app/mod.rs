//! The Slint side: owns the shared data, creates windows lazily and reacts to platform events.
//!
//! No window exists until the first hotkey / tray action (startup opens none, except with the debug aids `--tab` / `--open-note`),
//! which keeps the resident memory of a hidden tray app small. Each tab has its own module with
//! a `setup` (registers the Slint callbacks once) and a `refresh` (pushes data into the UI).
//! All UI state lives in `State`, reached through the thread-local `STATE`.

mod clipboard_tab;
mod data_tab;
mod markdown;
mod note_window;
mod notes_tab;
mod remap_tab;
mod settings_tab;
mod snippet_vars;
mod snippets_tab;
mod text;

use crate::clipboard::{self, ClipItem};
use crate::history::{self, History};
use crate::model::{self, ClipEntry, ClipKind, Data, Hotkeys, Note, Period, Source, VELQIT};
use crate::platform::{self, Event, HotkeyAction, Platform, Waker};
use crate::search::ClipFilter;
use crate::time;
use crate::{Hint, MainWindow, Shell};
use crossbeam_channel::Receiver;
use slint::{ComponentHandle, Timer, TimerMode};
use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What a key recording fills in.
#[derive(Clone, Copy, PartialEq)]
pub enum Capture {
    /// A remap rule's row and side (`true` = the keys sent).
    Remap(usize, bool),
    /// A hotkey, as an index into `HotkeyAction::ALL`.
    Hotkey(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Clipboard = 0,
    Snippets = 1,
    Notes = 2,
    Remap = 3,
    Data = 4,
    Settings = 5,
}

impl Tab {
    /// The hotkey that opens this tab (for the notes tab: starts a new note).
    fn hotkey(self) -> Option<HotkeyAction> {
        match self {
            Tab::Clipboard => Some(HotkeyAction::Clipboard),
            Tab::Snippets => Some(HotkeyAction::Snippets),
            Tab::Notes => Some(HotkeyAction::NewNote),
            _ => None,
        }
    }

    fn from_index(i: i32) -> Tab {
        match i {
            0 => Tab::Clipboard,
            1 => Tab::Snippets,
            2 => Tab::Notes,
            3 => Tab::Remap,
            4 => Tab::Data,
            _ => Tab::Settings,
        }
    }
}

pub struct State {
    data: Data,
    /// The clipboard history (not part of `data`, which holds it only while it is moved in from a file).
    history: History,
    dirty: bool,
    /// False when a data file could not be read at startup; saving would overwrite it.
    writable: bool,
    /// The last save failed (already reported).
    save_failed: bool,
    platform: Platform,
    clip_rx: Receiver<ClipItem>,
    ev_rx: Receiver<Event>,
    window: Option<MainWindow>,
    last_expire: Instant,
    errors: Vec<String>,
    status: String,
    remap_paused: bool,
    clip_paused: bool,
    tab: Tab,
    /// What velqit itself last put on the clipboard, so the watcher's echo is not counted again.
    self_set: Option<(ClipKind, String)>,

    clip: clipboard_tab::ClipView,
    snip: snippets_tab::SnipView,
    note: notes_tab::NoteView,
    remap: remap_tab::RemapView,
    /// The main window has had the focus since it was shown (so losing it later means "switched away").
    was_active: bool,
    /// The main window has been given its initial position.
    placed: bool,
    /// Whose keys are being recorded, if any (recording swallows every key).
    capture: Option<Capture>,
    // settings tab
    draft_hotkeys: Hotkeys,
    // bumped to disarm "really?" buttons
    confirm_key: i32,
    focus_token: i32,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static TIMER: RefCell<Option<Timer>> = const { RefCell::new(None) };
}

/// Runs `f` on the state. Returns `None` if the state is not ready or already borrowed
/// (a Slint callback fired synchronously from inside another state update).
pub fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(f)))
}

/// Debug aids that open a window at startup (`--tab N`, `--open-note`).
pub struct Startup {
    pub tab: i32,
    pub open_note: bool,
}

/// Runs the event loop until the user quits from the tray.
pub fn run(loaded: model::Loaded, startup: Option<Startup>) {
    // The platform code needs the event loop to exist (it removes winit's raw-input
    // registration), so everything else starts from inside the loop.
    Timer::single_shot(Duration::ZERO, move || start(loaded, startup));
    slint::run_event_loop_until_quit().expect("event loop");
    with_state(|s| {
        s.save();
        s.platform.shutdown();
    });
}

fn start(loaded: model::Loaded, startup: Option<Startup>) {
    let model::Loaded { data, warning, writable } = loaded;
    let history::Opened { history, warning: history_warning } = History::open_default();
    let (clip_tx, clip_rx) = crossbeam_channel::unbounded();
    let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
    // Background threads queue work, then ask the UI thread to drain it.
    let wake: Waker = Arc::new(|| {
        let _ = slint::invoke_from_event_loop(pump);
    });
    clipboard::configure(&data.settings);
    clipboard::spawn_watcher(clip_tx, wake.clone());
    let platform = Platform::start(wake, ev_tx);
    let errors = platform.apply(&data.settings);
    let mut state = State {
        draft_hotkeys: data.settings.hotkeys.clone(),
        remap: remap_tab::RemapView { draft: data.settings.remaps.clone() },
        capture: None,
        data,
        history,
        dirty: false,
        writable,
        save_failed: false,
        platform,
        clip_rx,
        ev_rx,
        window: None,
        last_expire: Instant::now(),
        errors,
        status: [warning, history_warning].into_iter().flatten().collect::<Vec<_>>().join(" / "),
        remap_paused: false,
        clip_paused: false,
        tab: Tab::Clipboard,
        self_set: None,
        clip: Default::default(),
        snip: Default::default(),
        note: Default::default(),
        was_active: false,
        placed: false,
        confirm_key: 0,
        focus_token: 0,
    };
    // History kept in local.json while the database was unavailable moves into it.
    if !state.data.history.is_empty() {
        state.adopt_history(false);
    }
    state.dirty |= state.data.expire_notes();
    state.auto_backup();
    STATE.with(|s| *s.borrow_mut() = Some(state));
    // Periodic work: debounced save, note expiry, daily backup.
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), || {
        with_state(State::tick);
    });
    TIMER.with(|t| *t.borrow_mut() = Some(timer));
    if let Some(startup) = startup {
        with_state(|s| {
            s.show(Tab::from_index(startup.tab));
            // Debug aid: `--open-note` also opens the first note in its own window.
            if startup.open_note
                && let Some(id) = s.data.notes.first().map(|n| n.id)
            {
                s.open_note_window(id);
            }
        });
    }
}

/// Drains what the background threads queued. Runs on the UI thread.
fn pump() {
    with_state(|s| {
        let mut added = false;
        while let Ok(item) = s.clip_rx.try_recv() {
            if s.self_set.take().is_some_and(|(k, t)| k == item.kind && t == item.text) {
                continue;
            }
            if !added && s.tab == Tab::Clipboard && s.window_visible() {
                // New entries shift the history; keep the cursor (and any edit) on the same entry.
                s.clip.follow = s.clip_current();
            }
            added = true;
            let r = s.history.push(item.kind, item.text, item.source, s.data.settings.history_limit);
            s.db(r);
        }
        if added {
            if s.tab == Tab::Clipboard && s.window_visible() {
                s.clip_refresh();
            }
            s.clip.follow = None;
        }
        s.poll_capture();
    });
    let events: Vec<Event> = with_state(|s| s.ev_rx.try_iter().collect()).unwrap_or_default();
    for ev in events {
        if let Event::TrayQuit = ev {
            let _ = slint::quit_event_loop();
        } else {
            // One borrow per event: handling one may run Slint callbacks that need the state.
            with_state(|s| s.handle_event(ev));
        }
    }
}

impl State {
    fn handle_event(&mut self, ev: Event) {
        match ev {
            Event::Hotkey(HotkeyAction::Clipboard) => self.show(Tab::Clipboard),
            Event::Hotkey(HotkeyAction::Snippets) => self.show(Tab::Snippets),
            Event::Hotkey(HotkeyAction::NewNote) => {
                self.new_note(String::new(), Source::default());
                self.show(Tab::Notes);
            }
            Event::TrayOpen => self.show(self.tab),
            Event::TrayToggleRemap => self.set_remap_paused(!self.remap_paused),
            Event::TrayToggleClip => self.set_clip_paused(!self.clip_paused),
            Event::ForegroundChanged { own } => self.foreground_changed(own),
            Event::TrayQuit => {}
        }
    }

    fn win(&self) -> &MainWindow {
        self.window.as_ref().expect("main window")
    }

    fn window_visible(&self) -> bool {
        self.window.as_ref().is_some_and(|w| w.window().is_visible())
    }

    fn tick(&mut self) {
        if self.last_expire.elapsed() > Duration::from_secs(60) {
            self.last_expire = Instant::now();
            if self.data.expire_notes() {
                self.dirty = true;
                self.sync_note_windows();
            }
            self.auto_backup();
        }
        if self.dirty {
            self.save();
        }
    }

    fn save(&mut self) {
        if !self.writable {
            return;
        }
        match self.data.save() {
            Ok(()) => {
                self.dirty = false;
                self.save_failed = false;
            }
            // Retried every tick; report only the first failure so the status is not reset each second.
            Err(e) if !self.save_failed => {
                self.save_failed = true;
                self.set_status(format!("保存に失敗しました: {e}"));
            }
            Err(_) => {}
        }
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = msg.into();
        self.refresh_shell();
    }

    pub fn set_remap_paused(&mut self, paused: bool) {
        self.remap_paused = paused;
        self.platform.set_remap_paused(paused);
        self.refresh_shell();
    }

    pub fn set_clip_paused(&mut self, paused: bool) {
        self.clip_paused = paused;
        clipboard::set_paused(paused);
        self.refresh_shell();
    }

    /// Reports a failed history read or write in the status bar.
    fn db<T>(&mut self, r: rusqlite::Result<T>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.set_status(format!("履歴の読み書きに失敗しました: {e}"));
                None
            }
        }
    }

    /// Puts `data.history` (read from a file) into the database, replacing or merging with what is there.
    /// Without a database file (in-memory fallback) it is left in `data` untouched, so local.json keeps it.
    fn adopt_history(&mut self, replace: bool) {
        if !self.history.is_persistent() {
            return;
        }
        let limit = self.data.settings.history_limit;
        let entries = std::mem::take(&mut self.data.history);
        let r = if replace { self.history.replace(entries.clone(), limit) } else { self.history.merge(entries.clone(), limit) };
        if self.db(r).is_none() {
            // Keep it in local.json rather than lose it.
            self.data.history = entries;
        }
        self.dirty = true;
    }

    /// Writes a backup now and reports it in the status bar. Returns false if it failed.
    fn backup_now(&mut self) -> bool {
        let Some(history) = self.db(self.history.all()) else { return false };
        match self.data.backup_to(&history, &Data::backups_dir(), self.data.local.backup_keep) {
            Ok(p) => {
                self.set_status(format!("バックアップしました: {}", p.display()));
                true
            }
            Err(e) => {
                self.set_status(format!("バックアップに失敗しました: {e}"));
                false
            }
        }
    }

    /// Writes a backup when the newest one is more than a day old (and there is data worth saving).
    fn auto_backup(&mut self) {
        if !self.data.local.auto_backup || (self.data.is_empty() && self.history.len().is_ok_and(|n| n == 0)) {
            return;
        }
        let latest = Data::list_backups(&Data::backups_dir()).first().map(|b| b.time);
        if latest.is_none_or(|t| time::now().saturating_sub(t) > 86400) {
            let _ = self.backup_now();
        }
    }

    /// Creates the window on first use and wires up all callbacks.
    fn ensure_window(&mut self) {
        if self.window.is_some() {
            return;
        }
        let w = MainWindow::new().expect("create window");
        // The close button only hides; quitting is done from the tray or the settings tab.
        w.window().on_close_requested(|| {
            with_state(State::hide);
            slint::CloseRequestResponse::KeepWindowShown
        });
        let shell = w.global::<Shell>();
        shell.on_tab_selected(|i| {
            with_state(|s| s.go(Tab::from_index(i)));
        });
        shell.on_clear_status(|| {
            with_state(|s| s.set_status(""));
        });
        shell.on_toggle_remap_pause(|| {
            with_state(|s| s.set_remap_paused(!s.remap_paused));
        });
        shell.on_toggle_clip_pause(|| {
            with_state(|s| s.set_clip_paused(!s.clip_paused));
        });
        let weak = w.as_weak();
        shell.on_drag_window(move |hit| {
            if let Some(w) = weak.upgrade() {
                platform::begin_window_drag(w.window(), hit);
            }
        });
        shell.on_escape(|| {
            with_state(State::escape);
        });
        clipboard_tab::setup(&w);
        snippets_tab::setup(&w);
        notes_tab::setup(&w);
        remap_tab::setup(&w);
        data_tab::setup(&w);
        settings_tab::setup(&w);
        self.window = Some(w);
    }

    /// Shows the window on `tab`, as after a hotkey or a tray click.
    fn show(&mut self, tab: Tab) {
        self.ensure_window();
        // A hotkey should always show the newest items.
        self.clip.filter = ClipFilter::default();
        self.go(tab);
        // A window that was hidden always reappears at the same place (screen center).
        let was_hidden = !self.window_visible();
        let first = !std::mem::replace(&mut self.placed, true);
        let w = self.win();
        if first {
            // Before its first show the native window does not exist and `size()` is not
            // reliable (it can be 0), so use the size from main.slint (`preferred-width/height`).
            // Slint creates the window at the position set here.
            if let Some((x, y)) = platform::initial_window_origin(900, 540) {
                w.window().set_position(slint::PhysicalPosition::new(x, y));
            }
        }
        let _ = w.show();
        w.window().set_minimized(false);
        platform::raise_main_window(was_hidden);
        if first {
            // Slint creates the native window later, from the event loop, so the raise above found
            // nothing and the window has no keyboard focus (Esc would not work). Raise again once
            // it exists; try twice in case the first attempt is still too early.
            for ms in [60, 300] {
                Timer::single_shot(Duration::from_millis(ms), || {
                    with_state(|s| {
                        if s.window_visible() {
                            platform::raise_main_window(false);
                            s.was_active = platform::foreground_is_own() == Some(true);
                        }
                    });
                });
            }
        }
        // Only a later switch away counts; the raise may not have taken effect yet.
        self.was_active = platform::foreground_is_own() == Some(true);
        // winit may re-register raw input when a window is created, which silences the keyboard hook.
        platform::window_created();
    }

    /// Called when the foreground window changes. Hides the window once another application takes
    /// the focus (if enabled). Our own windows, such as a note window, count as ours. A remap
    /// recording in progress is never interrupted.
    fn foreground_changed(&mut self, own: bool) {
        if own {
            self.was_active = true;
        } else if self.was_active && self.data.settings.hide_on_blur && self.window_visible() && self.capture.is_none() {
            self.hide();
        }
    }

    fn hide(&mut self) {
        self.was_active = false;
        self.stop_capture();
        if let Some(w) = &self.window {
            let _ = w.hide();
        }
    }

    /// Switches tabs inside the window.
    fn go(&mut self, tab: Tab) {
        self.stop_capture();
        self.tab = tab;
        self.clip.sel = 0;
        self.clip.edit = None;
        self.confirm_key += 1;
        self.focus_token += 1;
        let w = self.win();
        w.global::<Shell>().set_current_tab(tab as i32);
        w.global::<Shell>().set_focus_token(self.focus_token);
        self.win().global::<crate::Clip>().set_search("".into());
        self.win().global::<crate::Snip>().set_search("".into());
        self.win().global::<crate::Notes>().set_search("".into());
        self.clip.filter.query.clear();
        self.refresh_tab();
        self.refresh_shell();
    }

    fn escape(&mut self) {
        match self.tab {
            Tab::Clipboard if !self.clip.sugg.is_empty() => {
                self.clip.sugg_off = true;
                self.clip_refresh();
            }
            Tab::Clipboard if self.clip.edit.is_some() => {
                self.clip.edit = None;
                self.clip_refresh();
            }
            Tab::Clipboard | Tab::Snippets => self.hide(),
            _ => {}
        }
    }

    pub fn refresh_tab(&mut self) {
        match self.tab {
            Tab::Clipboard => self.clip_refresh(),
            Tab::Snippets => self.snip_refresh(true),
            Tab::Notes => self.notes_refresh(true),
            Tab::Remap => self.remap_refresh(),
            Tab::Data => self.data_refresh(),
            Tab::Settings => self.settings_refresh(),
        }
    }

    /// Status line, errors and the keyboard hints of the current tab.
    pub fn refresh_shell(&self) {
        let Some(w) = &self.window else { return };
        let shell = w.global::<Shell>();
        shell.set_status(self.status.as_str().into());
        shell.set_errors(self.errors.join("\n").into());
        shell.set_remap_paused(self.remap_paused);
        shell.set_clip_paused(self.clip_paused);
        let hint = |k: &str, what: &str| Hint { key: k.into(), what: what.into() };
        let clip_choose = self.choose_label(self.data.settings.clip_paste);
        let snip_choose = self.choose_label(self.data.settings.snippet_paste);
        let mut v = match self.tab {
            Tab::Clipboard if self.clip.edit.is_some() => vec![hint("Ctrl+S", "保存"), hint("Esc", "編集をやめる")],
            Tab::Clipboard => {
                vec![
                    hint("↑↓", "選択"),
                    hint("Enter", clip_choose),
                    hint("ダブルクリック", clip_choose),
                    hint("右クリック", "ピン留め・削除"),
                    hint("Ctrl+P", "ピン留め"),
                    hint("Ctrl+F", "検索"),
                    hint("Esc", "閉じる"),
                ]
            }
            Tab::Snippets => vec![
                hint("↑↓", "選択"),
                hint("Enter", snip_choose),
                hint("ダブルクリック", snip_choose),
                hint("Ctrl+N", "新規"),
                hint("Ctrl+F", "検索"),
                hint("Esc", "閉じる"),
            ],
            Tab::Notes => vec![hint("↑↓", "選択"), hint("Enter", "本文を編集"), hint("Ctrl+N", "新規"), hint("Ctrl+P", "ピン留め"), hint("Ctrl+F", "検索")],
            _ => Vec::new(),
        };
        v.push(hint("Ctrl+1〜6", "タブ切替"));
        if let Some(key) = self.hotkey_for(self.tab) {
            v.push(hint(key, if self.tab == Tab::Notes { "どこからでも新規メモ" } else { "どこからでも開く" }));
        }
        shell.set_hints(text::model_of(v));
    }

    /// The hotkey that opens `tab`, if any, for hints in the UI.
    fn hotkey_for(&self, tab: Tab) -> Option<&str> {
        let key = self.data.settings.hotkeys.get(tab.hotkey()?);
        (!key.trim().is_empty()).then_some(key)
    }

    /// What choosing an item does, as a button label.
    fn choose_label(&self, paste: bool) -> &'static str {
        if paste { "貼り付け" } else { "コピー" }
    }

    /// Recording swallows every key, so it must never outlive its tab being visible.
    fn stop_capture(&mut self) {
        if self.capture.take().is_some() {
            self.platform.cancel_capture();
        }
    }

    /// Starts recording keys for `target`, replacing any recording in progress.
    fn start_capture(&mut self, target: Capture) {
        self.stop_capture();
        self.capture = Some(target);
        if let Err(e) = self.platform.start_capture() {
            self.capture = None;
            self.set_status(e);
        }
    }

    /// Takes the recorded keys once the user has released them.
    fn poll_capture(&mut self) {
        let Some(target) = self.capture else { return };
        let Some(recorded) = self.platform.poll_capture() else { return };
        self.capture = None;
        let combo = crate::keys::combo_from_keys(&recorded);
        match target {
            Capture::Remap(row, is_to) => {
                if let Some(r) = self.remap.draft.get_mut(row) {
                    *(if is_to { &mut r.to } else { &mut r.from }) = combo;
                }
                if self.window.is_some() {
                    self.remap_refresh();
                }
            }
            Capture::Hotkey(action) => {
                if let Err(e) = crate::keys::parse_hotkey(&combo) {
                    self.set_status(e);
                } else if let Some(a) = HotkeyAction::ALL.get(action) {
                    *self.draft_hotkeys.get_mut(*a) = combo;
                }
                if self.window.is_some() {
                    self.settings_refresh();
                }
            }
        }
    }

    fn choose_snippet(&mut self, i: usize, paste: bool) {
        let Some(s) = self.data.snippets.get_mut(i) else { return };
        s.mark_used();
        let source = Source::new(VELQIT, format!("スニペット「{}」", s.name));
        // The clipboard is read before it gets overwritten by the expanded text.
        let clip = if s.body.contains("{clipboard}") { clipboard::get_text().unwrap_or_default() } else { String::new() };
        let ex = snippet_vars::expand(&s.body, chrono::Local::now().naive_local(), &clip);
        let entry = ClipEntry::new(ClipKind::Text, ex.text, source);
        self.choose_entry(entry, ex.cursor_back, paste);
    }

    /// Puts an entry on the clipboard and, if `paste`, pastes it into the previous window and
    /// then moves the caret `cursor_back` characters to the left.
    fn choose_entry(&mut self, entry: ClipEntry, cursor_back: usize, paste: bool) {
        if !self.copy_entry(entry) {
            return;
        }
        // Choosing always closes the window; whether it also pastes depends on the caller.
        self.hide();
        if paste {
            self.platform.paste_to_previous(cursor_back);
        }
    }

    /// Puts an entry on the clipboard and at the top of the history. velqit records it itself,
    /// with `entry.source`, so the watcher's echo is skipped. Reports failure in the status bar.
    fn copy_entry(&mut self, entry: ClipEntry) -> bool {
        if let Err(e) = clipboard::set_entry(&entry) {
            self.set_status(format!("クリップボードに書き込めません: {e}"));
            return false;
        }
        self.self_set = Some((entry.kind, entry.text.clone()));
        // A reused history entry carries its own source, so its origin is kept.
        let r = self.history.push(entry.kind, entry.text, entry.source, self.data.settings.history_limit);
        self.db(r);
        true
    }

    /// Copies a note's body (from the notes tab or a note window).
    fn copy_note(&mut self, id: u64) {
        let Some(n) = self.data.note(id) else { return };
        let source = Source::new(VELQIT, format!("メモ「{}」", text::note_title(n)));
        if self.copy_entry(ClipEntry::new(ClipKind::Text, n.body.clone(), source)) {
            self.set_status("メモをコピーしました");
        }
    }

    /// Adds a note and selects it. The list is re-sorted afterwards, so refer to it by id, not position.
    fn new_note(&mut self, body: String, source: Source) {
        let id = self.data.next_note_id();
        let t = time::now();
        self.data.notes.push(Note { id, title: String::new(), body, created: t, updated: t, pinned: false, source });
        self.note.sel = Some(id);
        self.dirty = true;
        if self.window.is_some() {
            self.win().global::<crate::Notes>().set_search("".into());
            self.note.period = Period::All;
            self.notes_refresh(true);
            self.focus_note_body();
        }
    }

    fn replace_data(&mut self, d: Data) {
        self.stop_capture();
        // Machine-specific settings are not part of backups or exports.
        self.data = Data { local: std::mem::take(&mut self.data.local), ..d };
        self.adopt_history(true);
        self.draft_hotkeys = self.data.settings.hotkeys.clone();
        self.remap.draft = self.data.settings.remaps.clone();
        self.note.sel = None;
        self.note.wins.clear();
        self.snip.sel = None;
        clipboard::configure(&self.data.settings);
        self.apply_settings();
    }

    fn apply_settings(&mut self) {
        self.errors = self.platform.apply(&self.data.settings);
        self.status = if self.errors.is_empty() { "適用しました".into() } else { String::new() };
        self.dirty = true;
        self.refresh_tab();
        self.refresh_shell();
    }
}
