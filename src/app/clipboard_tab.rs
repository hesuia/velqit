use super::text::{header, model_of, one_line, step, strings, truncate};
use super::{State, Tab, with_state};
use crate::history::{self, ClipId};
use crate::model::{ClipEntry, ClipKind, Snippet};
use crate::search::{self, ClipFilter};
use crate::time;
use crate::{Clip, KV, ListItem, MainWindow};
use slint::ComponentHandle;

/// Search tokens offered after `[`: (description, token).
const TYPE_ENTRIES: [(&str, &str); 8] = [
    ("URL", "type:url"),
    ("メールアドレス", "type:mail"),
    ("カラーコード", "type:color"),
    ("ファイルパス", "type:path"),
    ("IPアドレス", "type:ip"),
    ("数値", "type:num"),
    ("ファイル", "type:file"),
    ("テキスト", "type:text"),
];
const PERIOD_ENTRIES: [(&str, &str); 3] = [("今日", "in:today"), ("7日以内", "in:week"), ("30日以内", "in:month")];
const STATE_ENTRIES: [(&str, &str); 2] = [("ピン留めのみ", "is:pin"), ("編集済みのみ", "is:edited")];
/// How many source apps are offered for completion.
const SUGGEST_APPS: usize = 30;
/// At most this many matching entries are listed; the rest are only counted (narrow the search to reach them).
const ROW_LIMIT: usize = 2000;

/// Every search token that can be completed, with a short description: the keys first, then
/// the values grouped as type, app, period, state. `apps` are source apps with entry counts.
fn token_candidates(apps: Vec<(String, usize)>) -> Vec<(String, String)> {
    let keys = [("type:", "種類"), ("app:", "コピー元"), ("in:", "期間"), ("is:", "状態")];
    let apps = apps.into_iter().map(|(a, n)| (format!("app:{a}"), format!("{n}件")));
    let value = |(l, t): &(&str, &str)| (t.to_string(), l.to_string());
    keys.iter()
        .map(|(k, d)| (k.to_string(), d.to_string()))
        .chain(TYPE_ENTRIES.iter().map(value))
        .chain(apps)
        .chain(PERIOD_ENTRIES.iter().map(value))
        .chain(STATE_ENTRIES.iter().map(value))
        .collect()
}

/// State of the clipboard tab.
#[derive(Default)]
pub struct ClipView {
    pub filter: ClipFilter,
    /// Ids of the entries shown, in order, and the cursor into that list.
    pub items: Vec<ClipId>,
    pub sel: usize,
    /// For each list row, its index in `items` (`None` for section headers).
    pub rows: Vec<Option<usize>>,
    /// Search tokens offered for completion, the highlighted one, and whether Esc dismissed them.
    pub sugg: Vec<String>,
    pub sugg_sel: usize,
    pub sugg_off: bool,
    /// The entry being edited.
    pub edit: Option<ClipId>,
    /// Entry the cursor should stay on through the next refresh (set while new history arrives).
    pub follow: Option<ClipId>,
}

pub fn setup(w: &MainWindow) {
    let c = w.global::<Clip>();
    c.on_nav(|d| {
        with_state(|s| {
            if !s.clip.sugg.is_empty() {
                s.clip.sugg_sel = step(s.clip.sugg_sel, d, s.clip.sugg.len());
                s.clip_refresh();
                return;
            }
            s.clip.sel = step(s.clip.sel, d, s.clip.items.len());
            s.confirm_key += 1;
            s.clip_refresh_selection();
        });
    });
    c.on_enter(|| {
        with_state(|s| {
            if !s.clip.sugg.is_empty() {
                s.clip_accept_suggestion(s.clip.sugg_sel);
                return;
            }
            if s.clip.edit.is_none() {
                s.clip_choose_selected(None);
            }
        });
    });
    c.on_row_clicked(|row| {
        with_state(|s| {
            let Some(k) = s.clip.rows.get(row as usize).copied().flatten() else { return };
            s.clip.sel = k;
            s.confirm_key += 1;
            s.clip_refresh();
        });
    });
    c.on_row_double_clicked(|row| {
        with_state(|s| {
            if let Some(k) = s.clip.rows.get(row as usize).copied().flatten() {
                s.clip.sel = k;
                s.clip_choose_selected(None);
            }
        });
    });
    c.on_star_clicked(|row| {
        with_state(|s| s.clip_row_action(row, Row::Pin));
    });
    c.on_menu_choose(|row| {
        with_state(|s| s.clip_row_action(row, Row::Choose));
    });
    c.on_menu_pin(|row| {
        with_state(|s| s.clip_row_action(row, Row::Pin));
    });
    c.on_menu_delete(|row| {
        with_state(|s| s.clip_row_action(row, Row::Delete));
    });
    c.on_search_edited(|| {
        with_state(|s| {
            s.clip.filter.query = s.win().global::<Clip>().get_search().to_string();
            s.clip.sugg_off = false;
            s.clip.sugg_sel = 0;
            s.clip.sel = 0;
            s.clip_refresh();
        });
    });
    c.on_sugg_accept(|| {
        with_state(|s| {
            let any = !s.clip.sugg.is_empty();
            if any {
                s.clip_accept_suggestion(s.clip.sugg_sel);
            }
            any
        })
        .unwrap_or(false)
    });
    c.on_sugg_clicked(|i| {
        with_state(|s| s.clip_accept_suggestion(i.max(0) as usize));
    });
    c.on_clear_unpinned(|| {
        with_state(|s| {
            let r = s.history.clear_unpinned();
            s.db(r);
            s.clip_refresh();
        });
    });
    c.on_choose(|paste| {
        with_state(|s| s.clip_choose_selected(Some(paste)));
    });
    c.on_toggle_pin(|| {
        with_state(|s| {
            if let Some(e) = s.clip_entry() {
                let r = s.history.set_pinned(e.id, !e.pinned);
                s.db(r);
                s.clip_refresh();
            }
        });
    });
    c.on_delete_entry(|| {
        with_state(|s| {
            if let Some(id) = s.clip_current() {
                let r = s.history.delete(id);
                s.db(r);
                s.clip_refresh();
            }
        });
    });
    c.on_start_edit(|| {
        with_state(|s| {
            if let Some(e) = s.clip_entry() {
                s.clip.edit = Some(e.id);
                s.win().global::<Clip>().set_edit_text(e.text.as_str().into());
                s.clip_refresh();
                s.refresh_shell();
            }
        });
    });
    c.on_save_edit(|| {
        with_state(|s| {
            if let Some(mut e) = s.clip_entry() {
                e.edit(s.win().global::<Clip>().get_edit_text().to_string());
                let r = s.history.update(&e);
                s.db(r);
            }
            s.clip.edit = None;
            s.clip_refresh();
            s.refresh_shell();
        });
    });
    c.on_save_edit_new(|| {
        with_state(|s| {
            let mut added = None;
            if let Some(e) = s.clip_entry() {
                let text = s.win().global::<Clip>().get_edit_text().to_string();
                let r = s.history.push(e.kind, text, e.source, s.data.settings.history_limit);
                added = s.db(r);
                if added.is_some() {
                    s.set_status("新しい項目として保存しました");
                }
            }
            s.clip.edit = None;
            // Select the new (or moved) entry if the filters let it show.
            s.clip.follow = added;
            s.clip_refresh();
            s.clip.follow = None;
            s.refresh_shell();
        });
    });
    c.on_cancel_edit(|| {
        with_state(|s| {
            s.clip.edit = None;
            s.clip_refresh();
            s.refresh_shell();
        });
    });
    c.set_transform_options(strings(crate::format::ALL.iter().map(|t| t.label())));
    c.on_transform(|idx| {
        with_state(|s| {
            let Some(t) = usize::try_from(idx).ok().and_then(|n| crate::format::ALL.get(n)) else { return };
            if s.clip.edit.is_none() {
                return;
            }
            let g = s.win().global::<Clip>();
            let text = g.get_edit_text().to_string();
            let out = t.apply(&text);
            if out == text {
                s.set_status("変化はありませんでした");
            } else {
                g.set_edit_text(out.into());
                s.set_status(format!("整形しました: {}（保存するまで反映されません）", t.label()));
            }
        });
    });
    c.on_revert(|| {
        with_state(|s| {
            if let Some(mut e) = s.clip_entry() {
                e.revert();
                let r = s.history.update(&e);
                s.db(r);
                s.clip_refresh();
            }
        });
    });
    c.on_to_snippet(|| {
        with_state(|s| {
            let Some(e) = s.clip_entry() else { return };
            let name = one_line(e.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("新しいスニペット"), 30);
            let sn = Snippet::new(name, e.text.clone(), e.source.clone());
            s.data.snippets.push(sn);
            s.snip.sel = Some(s.data.snippets.len() - 1);
            s.dirty = true;
            s.go(Tab::Snippets);
        });
    });
    c.on_to_note(|| {
        with_state(|s| {
            let Some(e) = s.clip_entry() else { return };
            s.new_note(e.text, e.source);
            s.go(Tab::Notes);
        });
    });
    c.on_filter_app(|| {
        with_state(|s| {
            if let Some(e) = s.clip_entry() {
                let token = format!("app:{}", e.source.app);
                s.clip_set_query(search::toggle_token(&s.clip.filter.query, &token));
            }
        });
    });
}

enum Row {
    Choose,
    Pin,
    Delete,
}

impl State {
    /// Id of the entry under the cursor.
    pub(super) fn clip_current(&self) -> Option<ClipId> {
        self.clip.items.get(self.clip.sel).copied()
    }

    /// The entry under the cursor, read from the database.
    fn clip_entry(&self) -> Option<ClipEntry> {
        self.clip_current().and_then(|id| self.history.get(id).ok().flatten())
    }

    /// Copies the entry under the cursor; `paste` None follows the setting.
    fn clip_choose_selected(&mut self, paste: Option<bool>) {
        if let Some(e) = self.clip_entry() {
            self.choose_entry(e, 0, paste.unwrap_or(self.data.settings.clip_paste));
        }
    }

    fn clip_row_action(&mut self, row: i32, action: Row) {
        let Some(k) = self.clip.rows.get(row as usize).copied().flatten() else { return };
        let Some(e) = self.history.get(self.clip.items[k]).ok().flatten() else { return };
        let r = match action {
            Row::Choose => {
                self.choose_entry(e, 0, self.data.settings.clip_paste);
                return;
            }
            Row::Pin => self.history.set_pinned(e.id, !e.pinned),
            Row::Delete => self.history.delete(e.id),
        };
        self.db(r);
        self.clip_refresh();
    }

    /// Replaces the search text (also shown in the search box) and refreshes the list.
    fn clip_accept_suggestion(&mut self, k: usize) {
        if let Some(token) = self.clip.sugg.get(k) {
            let query = search::complete(&self.clip.filter.query, token);
            self.clip_set_query(query);
        }
    }

    fn clip_set_query(&mut self, query: String) {
        self.clip.sugg_off = false;
        self.clip.sugg_sel = 0;
        let c = self.win().global::<Clip>();
        c.set_search(query.as_str().into());
        // Put the cursor at the end, where the next word or the value goes.
        c.set_cursor_pos(query.len() as i32);
        c.set_cursor_token(c.get_cursor_token() + 1);
        self.clip.filter.query = query;
        self.clip.sel = 0;
        self.clip_refresh();
    }

    /// Search, filters, the history list and the detail pane.
    pub fn clip_refresh(&mut self) {
        let now = time::now();
        let found = {
            let matches = self.clip.filter.matcher(now);
            self.history.search(&self.clip.filter.sql(now), matches, ROW_LIMIT)
        };
        let found = self.db(found).unwrap_or(history::Found { entries: Vec::new(), matched: 0 });
        let matched = found.matched;
        let mut items: Vec<ClipId> = Vec::new();
        let mut rows = Vec::new();
        let mut map = Vec::new();
        let mut prev_pinned = None;
        // Pinned entries come first, so a header goes before the first pinned and the first unpinned one after them.
        for e in found.entries {
            let section = match prev_pinned {
                None if e.pinned => Some("ピン留め"),
                Some(true) if !e.pinned => Some("履歴"),
                _ => None,
            };
            if let Some(h) = section {
                rows.push(header(h));
                map.push(None);
            }
            prev_pinned = Some(e.pinned);
            let text = match e.kind {
                ClipKind::Files => format!("[ファイル] {}", one_line(&e.text, 300)),
                _ => one_line(&e.text, 300),
            };
            rows.push(ListItem { text: text.into(), meta: time::ago_from(e.time, now).into(), star: e.pinned as i32, header: false });
            map.push(Some(items.len()));
            items.push(e.id);
        }
        if let Some(id) = self.clip.follow
            && let Some(k) = items.iter().position(|&i| i == id)
        {
            self.clip.sel = k;
        }
        self.clip.sel = self.clip.sel.min(items.len().saturating_sub(1));
        self.clip.rows = map;

        let f = &self.clip.filter;
        // Suggestions only appear inside an open `[`, so the app counts are not queried otherwise.
        let (sugg, sugg_labels) = if self.clip.sugg_off || self.clip.edit.is_some() || !f.query.contains('[') {
            (Vec::new(), Vec::new())
        } else {
            let cands = token_candidates(self.history.top_apps(SUGGEST_APPS).unwrap_or_default());
            let tokens: Vec<String> = cands.iter().map(|(t, _)| t.clone()).collect();
            let shown = search::suggestions(&f.query, &tokens);
            let labels: Vec<String> = shown.iter().map(|&i| format!("{}    {}", cands[i].0, cands[i].1)).collect();
            (shown.iter().map(|&i| tokens[i].clone()).collect::<Vec<String>>(), labels)
        };
        let sugg_sel = self.clip.sugg_sel.min(sugg.len().saturating_sub(1));
        self.clip.sugg = sugg;
        self.clip.sugg_sel = sugg_sel;

        let total = self.history.len();
        let total = self.db(total).unwrap_or(0);
        let count = if matched > items.len() {
            format!("{matched} / {total} 件（先頭 {} 件を表示）", items.len())
        } else {
            format!("{matched} / {total} 件")
        };
        self.clip.items = items;
        let choose = self.choose_label(self.data.settings.clip_paste);
        let paste = self.data.settings.clip_paste;
        let c = self.win().global::<Clip>();
        c.set_rows(model_of(rows));
        c.set_count(count.into());
        c.set_has_history(total > 0);
        c.set_choose_label(choose.into());
        c.set_paste_default(paste);
        c.set_suggestions(strings(sugg_labels));
        c.set_sugg_selected(sugg_sel as i32);
        self.clip_refresh_selection();
    }

    /// The highlighted row and the detail pane; enough when only the cursor moved.
    fn clip_refresh_selection(&mut self) {
        let current = self.clip_current();
        // An edit belongs to the entry it started on; drop it if the selection moved away.
        let edit_dropped = self.clip.edit.is_some_and(|id| current != Some(id));
        if edit_dropped {
            self.clip.edit = None;
        }
        let sel_row = self.clip.rows.iter().position(|r| *r == Some(self.clip.sel)).filter(|_| current.is_some()).map_or(-1, |r| r as i32);
        let entry = self.clip_entry();
        let f = &self.clip.filter;
        let can_filter_app = entry.as_ref().is_some_and(|e| {
            let app = &e.source.app;
            !app.is_empty() && !f.query.to_lowercase().split_whitespace().any(|w| w.strip_prefix("app:").is_some_and(|a| app.to_lowercase().contains(a)))
        });
        let c = self.win().global::<Clip>();
        c.set_selected(sel_row);
        c.set_select_key(self.confirm_key);
        c.set_editing(self.clip.edit.is_some());
        if edit_dropped {
            // The hints shown depend on whether an edit is open.
            self.refresh_shell();
        }

        let Some(e) = entry else {
            c.set_has_detail(false);
            return;
        };
        let title = match e.kind {
            ClipKind::Text => "テキスト",
            ClipKind::Files => "ファイル",
        };
        let kv = |k: &str, v: String| KV { k: k.into(), v: v.into() };
        let mut meta = vec![kv("コピー元", if e.source.app.is_empty() { "不明".into() } else { e.source.app.clone() })];
        if !e.source.title.is_empty() {
            meta.push(kv("ウィンドウ", one_line(&e.source.title, 200)));
        }
        meta.push(match e.kind {
            ClipKind::Text => kv("サイズ", format!("{} 文字・{} 行・{} バイト", e.text.chars().count(), e.text.lines().count(), e.text.len())),
            ClipKind::Files => kv("ファイル", format!("{} 件", e.text.lines().count())),
        });
        meta.push(kv("最終コピー", format!("{}（{}）", time::datetime(e.time), time::ago(e.time))));
        meta.push(kv("初回コピー", format!("{}（計 {} 回）", time::datetime(e.created), e.count)));
        if let Some(t) = e.edited {
            meta.push(kv("編集", time::datetime(t)));
        }
        c.set_has_detail(true);
        c.set_detail_title(title.into());
        c.set_is_text(e.kind == ClipKind::Text);
        c.set_pinned(e.pinned);
        c.set_meta(model_of(meta));
        c.set_text(truncate(&e.text, 5000).into());
        c.set_original(e.original.as_deref().map(|o| truncate(o, 5000)).unwrap_or_default().into());
        c.set_can_filter_app(can_filter_app);
    }
}
