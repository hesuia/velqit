use super::text::{app_label, model_of, one_line, preview, strings};
use super::{State, Tab, with_state};
use crate::content::Content;
use crate::model::{self, ClipKind, Period, Snippet};
use crate::{Clip, KV, ListItem, MainWindow};
use slint::ComponentHandle;

pub fn setup(w: &MainWindow) {
    let c = w.global::<Clip>();
    c.set_content_options(strings(std::iter::once("すべての内容").chain(Content::ALL.map(Content::label))));
    c.set_period_options(strings(Period::ALL.map(Period::label)));
    c.on_nav(|d| {
        with_state(|s| {
            let last = s.clip_items.len().saturating_sub(1);
            s.clip_sel = if d < 0 { s.clip_sel.saturating_sub(1) } else { (s.clip_sel + 1).min(last) };
            s.confirm_key += 1;
            s.clip_refresh();
        });
    });
    c.on_enter(|| {
        with_state(|s| {
            if s.clip_edit.is_none() {
                s.clip_choose_selected();
            }
        });
    });
    c.on_row_clicked(|row| {
        with_state(|s| {
            let Some(k) = s.clip_rows.get(row as usize).copied().flatten() else { return };
            s.clip_sel = k;
            s.confirm_key += 1;
            s.clip_refresh();
        });
    });
    c.on_row_double_clicked(|row| {
        with_state(|s| {
            if let Some(k) = s.clip_rows.get(row as usize).copied().flatten() {
                s.clip_sel = k;
                s.clip_choose_selected();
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
            s.clip_filter.query = s.win().global::<Clip>().get_search().to_string();
            s.clip_sel = 0;
            s.clip_refresh();
        });
    });
    c.on_filter_changed(|which, idx| {
        with_state(|s| {
            let idx = idx.max(0) as usize;
            match which {
                0 => s.clip_filter.kind = [None, Some(ClipKind::Text), Some(ClipKind::Files)].get(idx).copied().flatten(),
                1 => {
                    let apps = s.data.history_apps();
                    s.clip_filter.app = idx.checked_sub(1).and_then(|i| apps.get(i)).map(|(a, _)| a.clone());
                }
                3 => s.clip_filter.content = idx.checked_sub(1).and_then(|i| Content::ALL.get(i)).copied(),
                _ => s.clip_filter.period = Period::ALL.get(idx).copied().unwrap_or_default(),
            }
            s.clip_sel = 0;
            s.clip_refresh();
        });
    });
    c.on_filters_toggled(|| {
        with_state(|s| {
            let w = s.win().clone_strong();
            let c = w.global::<Clip>();
            s.clip_filter.pinned_only = c.get_pinned_only();
            s.clip_filter.edited_only = c.get_edited_only();
            s.clip_sel = 0;
            s.clip_refresh();
        });
    });
    c.on_clear_filters(|| {
        with_state(|s| {
            s.clip_filter = model::ClipFilter { query: s.clip_filter.query.clone(), ..Default::default() };
            s.clip_sel = 0;
            s.clip_refresh();
        });
    });
    c.on_clear_unpinned(|| {
        with_state(|s| {
            s.data.history.retain(|e| e.pinned);
            s.dirty = true;
            s.clip_refresh();
        });
    });
    c.on_choose(|| {
        with_state(State::clip_choose_selected);
    });
    c.on_toggle_pin(|| {
        with_state(|s| {
            if let Some(i) = s.clip_current() {
                let e = &mut s.data.history[i];
                e.pinned = !e.pinned;
                s.dirty = true;
                s.clip_refresh();
            }
        });
    });
    c.on_delete_entry(|| {
        with_state(|s| {
            if let Some(i) = s.clip_current() {
                s.data.history.remove(i);
                s.dirty = true;
                s.clip_refresh();
            }
        });
    });
    c.on_start_edit(|| {
        with_state(|s| {
            if let Some(i) = s.clip_current() {
                let e = &s.data.history[i];
                s.clip_edit = Some((e.kind, e.text.clone()));
                s.win().global::<Clip>().set_edit_text(e.text.as_str().into());
                s.clip_refresh();
                s.refresh_shell();
            }
        });
    });
    c.on_save_edit(|| {
        with_state(|s| {
            if let Some(i) = s.clip_current() {
                let text = s.win().global::<Clip>().get_edit_text().to_string();
                s.data.history[i].edit(text);
                s.dirty = true;
            }
            s.clip_edit = None;
            s.clip_refresh();
            s.refresh_shell();
        });
    });
    c.on_save_edit_new(|| {
        with_state(|s| {
            if let Some(i) = s.clip_current() {
                let text = s.win().global::<Clip>().get_edit_text().to_string();
                let (kind, source) = (s.data.history[i].kind, s.data.history[i].source.clone());
                s.data.push_item(kind, text, source);
                s.dirty = true;
                s.set_status("新しい項目として保存しました");
            }
            s.clip_edit = None;
            s.clip_refresh();
            // The new (or moved) entry is history[0]; select it if the filters let it show.
            if let Some(p) = s.clip_items.iter().position(|&h| h == 0) {
                s.clip_sel = p;
                s.clip_refresh();
            }
            s.refresh_shell();
        });
    });
    c.on_cancel_edit(|| {
        with_state(|s| {
            s.clip_edit = None;
            s.clip_refresh();
            s.refresh_shell();
        });
    });
    c.set_transform_options(strings(crate::format::ALL.iter().map(|t| t.label())));
    c.on_transform(|idx| {
        with_state(|s| {
            let Some(t) = usize::try_from(idx).ok().and_then(|n| crate::format::ALL.get(n)) else { return };
            if s.clip_edit.is_none() {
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
            if let Some(i) = s.clip_current() {
                s.data.history[i].revert();
                s.dirty = true;
                s.clip_refresh();
            }
        });
    });
    c.on_to_snippet(|| {
        with_state(|s| {
            let Some(i) = s.clip_current() else { return };
            let e = &s.data.history[i];
            let name = preview(e.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("新しいスニペット"), 30);
            let sn = Snippet::new(name, e.text.clone(), e.source.clone());
            s.data.snippets.push(sn);
            s.snip_sel = Some(s.data.snippets.len() - 1);
            s.dirty = true;
            s.go(Tab::Snippets);
        });
    });
    c.on_to_note(|| {
        with_state(|s| {
            let Some(i) = s.clip_current() else { return };
            let (body, source) = (s.data.history[i].text.clone(), s.data.history[i].source.clone());
            s.new_note();
            if let Some(n) = s.data.notes.last_mut() {
                n.body = body;
                n.source = source;
            }
            s.go(Tab::Notes);
        });
    });
    c.on_filter_app(|| {
        with_state(|s| {
            if let Some(i) = s.clip_current() {
                s.clip_filter.app = Some(s.data.history[i].source.app.clone());
                s.clip_sel = 0;
                s.clip_refresh();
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
    /// History index of the entry under the cursor.
    fn clip_current(&self) -> Option<usize> {
        self.clip_items.get(self.clip_sel).copied()
    }

    fn clip_choose_selected(&mut self) {
        if let Some(i) = self.clip_current() {
            let entry = self.data.history[i].clone();
            self.choose_entry(entry, 0);
        }
    }

    fn clip_row_action(&mut self, row: i32, action: Row) {
        let Some(k) = self.clip_rows.get(row as usize).copied().flatten() else { return };
        let i = self.clip_items[k];
        match action {
            Row::Choose => {
                let entry = self.data.history[i].clone();
                self.choose_entry(entry, 0);
                return;
            }
            Row::Pin => self.data.history[i].pinned = !self.data.history[i].pinned,
            Row::Delete => {
                self.data.history.remove(i);
            }
        }
        self.dirty = true;
        self.clip_refresh();
    }

    /// Search, filters, the history list and the detail pane.
    pub fn clip_refresh(&mut self) {
        let now = model::now();
        let history = &self.data.history;
        let mut items: Vec<usize> = (0..history.len()).filter(|&i| self.clip_filter.matches(&history[i], now)).collect();
        items.sort_by_key(|&i| !history[i].pinned);
        self.clip_sel = self.clip_sel.min(items.len().saturating_sub(1));

        let any_pinned = items.first().is_some_and(|&i| history[i].pinned);
        let mut rows = Vec::new();
        let mut map = Vec::new();
        let mut sel_row = -1;
        let header = |t: &str| ListItem { text: t.into(), meta: "".into(), star: -1, header: true };
        for (k, &i) in items.iter().enumerate() {
            let e = &history[i];
            if any_pinned && k == 0 {
                rows.push(header("ピン留め"));
                map.push(None);
            } else if any_pinned && !e.pinned && history[items[k - 1]].pinned {
                rows.push(header("履歴"));
                map.push(None);
            }
            let text = match e.kind {
                ClipKind::Files => format!("[ファイル] {}", one_line(&e.text, 300)),
                _ => one_line(&e.text, 300),
            };
            let meta = model::ago(e.time);
            if k == self.clip_sel {
                sel_row = rows.len() as i32;
            }
            rows.push(ListItem { text: text.into(), meta: meta.into(), star: e.pinned as i32, header: false });
            map.push(Some(k));
        }
        self.clip_rows = map;

        let apps = self.data.history_apps();
        let f = &self.clip_filter;
        let mut app_options = vec!["すべてのコピー元".to_string()];
        app_options.extend(apps.iter().map(|(a, n)| format!("{}（{n}）", app_label(a))));
        let app_index = f.app.as_ref().and_then(|a| apps.iter().position(|(x, _)| x == a)).map_or(0, |p| p as i32 + 1);
        let kind_index = match f.kind {
            None => 0,
            Some(ClipKind::Text) => 1,
            Some(ClipKind::Files) => 2,
        };
        let content_index = f.content.and_then(|c| Content::ALL.iter().position(|&x| x == c)).map_or(0, |p| p as i32 + 1);
        let period_index = Period::ALL.iter().position(|&p| p == f.period).unwrap_or(0) as i32;

        let current = items.get(self.clip_sel).copied();
        self.clip_items = items;
        // An edit belongs to the entry it started on; drop it if the selection moved away.
        let key = current.map(|i| (history[i].kind, history[i].text.clone()));
        if self.clip_edit.as_ref().is_some_and(|ed| Some(ed.clone()) != key) {
            self.clip_edit = None;
        }

        let count = format!("{} / {} 件", self.clip_items.len(), self.data.history.len());
        let choose = self.choose_label();
        let (filter_active, pinned_only, edited_only) = (f.is_active(), f.pinned_only, f.edited_only);
        let can_filter_app = current.is_some_and(|i| f.app.as_ref() != Some(&history[i].source.app));
        let c = self.win().global::<Clip>();
        c.set_rows(model_of(rows));
        c.set_selected(sel_row);
        c.set_count(count.into());
        c.set_choose_label(choose.into());
        c.set_app_options(strings(app_options));
        c.set_app_index(app_index);
        c.set_kind_index(kind_index);
        c.set_content_index(content_index);
        c.set_period_index(period_index);
        c.set_pinned_only(pinned_only);
        c.set_edited_only(edited_only);
        c.set_filter_active(filter_active);
        c.set_select_key(self.confirm_key);
        c.set_editing(self.clip_edit.is_some());

        let Some(i) = current else {
            c.set_has_detail(false);
            return;
        };
        let e = &self.data.history[i];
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
        meta.push(kv("最終コピー", format!("{}（{}）", model::datetime(e.time), model::ago(e.time))));
        meta.push(kv("初回コピー", format!("{}（計 {} 回）", model::datetime(e.created), e.count)));
        if let Some(t) = e.edited {
            meta.push(kv("編集", model::datetime(t)));
        }
        c.set_has_detail(true);
        c.set_detail_title(title.into());
        c.set_is_text(e.kind == ClipKind::Text);
        c.set_pinned(e.pinned);
        c.set_meta(model_of(meta));
        c.set_text(preview(&e.text, 5000).into());
        c.set_original(e.original.as_deref().map(|o| preview(o, 5000)).unwrap_or_default().into());
        c.set_can_filter_app(can_filter_app);
    }
}

