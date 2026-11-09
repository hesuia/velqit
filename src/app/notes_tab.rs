use super::text::{model_of, note_title, strings};
use super::{State, with_state};
use crate::clipboard;
use crate::model::{self, Period};
use crate::{ListItem, MainWindow, Notes};
use slint::ComponentHandle;

pub fn setup(w: &MainWindow) {
    let c = w.global::<Notes>();
    c.set_period_options(strings(Period::ALL.map(Period::label)));
    c.on_nav(|d| {
        with_state(|s| {
            let ids: Vec<u64> = s.note_rows.iter().flatten().copied().collect();
            let Some(pos) = s.note_sel.and_then(|id| ids.iter().position(|&i| i == id)) else { return };
            let pos = if d < 0 { pos.saturating_sub(1) } else { (pos + 1).min(ids.len() - 1) };
            s.note_sel = Some(ids[pos]);
            s.confirm_key += 1;
            s.notes_refresh(true);
        });
    });
    c.on_enter(|| {
        with_state(State::focus_note_body);
    });
    c.on_row_clicked(|row| {
        with_state(|s| {
            if let Some(id) = s.note_rows.get(row as usize).copied().flatten() {
                s.note_sel = Some(id);
                s.confirm_key += 1;
                s.notes_refresh(true);
            }
        });
    });
    c.on_search_edited(|| {
        with_state(|s| s.notes_refresh(false));
    });
    c.on_period_changed(|i| {
        with_state(|s| {
            s.note_period = Period::ALL[(i.max(0) as usize).min(3)];
            s.notes_refresh(false);
        });
    });
    c.on_add(|| {
        with_state(State::new_note);
    });
    c.on_title_edited(|| {
        with_state(|s| s.note_edited());
    });
    c.on_body_edited(|| {
        with_state(|s| s.note_edited());
    });
    c.on_open_window(|| {
        with_state(|s| {
            if let Some(id) = s.note_sel {
                s.open_note_window(id);
            }
        });
    });
    c.on_toggle_pin(|| {
        with_state(|s| {
            if let Some(n) = s.note_sel.and_then(|id| s.data.notes.iter_mut().find(|n| n.id == id)) {
                n.pinned = !n.pinned;
                n.updated = model::now();
                s.dirty = true;
                s.notes_refresh(false);
                s.sync_note_windows();
            }
        });
    });
    c.on_copy_body(|| {
        with_state(|s| {
            if let Some(n) = s.note_sel.and_then(|id| s.data.notes.iter().find(|n| n.id == id)) {
                let _ = clipboard::set_text(&n.body);
            }
        });
    });
    c.on_delete_note(|| {
        with_state(|s| {
            if let Some(id) = s.note_sel {
                s.delete_note(id);
            }
        });
    });
}

impl State {
    pub fn delete_note(&mut self, id: u64) {
        self.data.notes.retain(|n| n.id != id);
        if self.note_sel == Some(id) {
            self.note_sel = None;
        }
        self.dirty = true;
        self.sync_note_windows();
        if self.window.is_some() {
            self.notes_refresh(true);
        }
    }

    pub fn focus_note_body(&mut self) {
        let c = self.win().global::<Notes>();
        c.set_body_focus_token(c.get_body_focus_token() + 1);
    }

    fn note_edited(&mut self) {
        let c = self.win().global::<Notes>();
        let (title, body) = (c.get_title().to_string(), c.get_body().to_string());
        let Some(n) = self.note_sel.and_then(|id| self.data.notes.iter_mut().find(|n| n.id == id)) else { return };
        if n.title != title || n.body != body {
            n.title = title;
            n.body = body;
            n.updated = model::now();
            self.dirty = true;
        }
        self.notes_refresh(false);
        self.sync_note_windows();
    }

    /// Rebuilds the list; with `load` also copies the open note into the editor fields.
    pub fn notes_refresh(&mut self, load: bool) {
        let expire = self.data.settings.note_expire_days;
        let key = self.hotkey_for(super::Tab::Notes).unwrap_or("ホットキー").to_string();
        let has_notes = !self.data.notes.is_empty();
        self.data.notes.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated.cmp(&a.updated)));
        // Always have a note open, so the right side is never blank.
        if self.note_sel.is_none_or(|id| !self.data.notes.iter().any(|n| n.id == id)) {
            self.note_sel = self.data.notes.first().map(|n| n.id);
        }
        let q = self.win().global::<Notes>().get_search().trim().to_lowercase();
        let since = self.note_period.since(model::now());
        let sel = self.note_sel;
        let visible = |n: &&crate::model::Note| {
            // Keep the open note listed even when it stops matching while being edited.
            sel == Some(n.id) || (n.updated >= since && (q.is_empty() || n.title.to_lowercase().contains(&q) || n.body.to_lowercase().contains(&q)))
        };
        let notes: Vec<&crate::model::Note> = self.data.notes.iter().filter(visible).collect();
        let any_pinned = notes.first().is_some_and(|n| n.pinned);
        let header = |t: &str| ListItem { text: t.into(), meta: "".into(), star: -1, header: true };
        let mut rows = Vec::new();
        let mut map = Vec::new();
        let mut sel_row = -1;
        for (k, n) in notes.iter().enumerate() {
            if any_pinned && k == 0 {
                rows.push(header("ピン留め"));
                map.push(None);
            } else if any_pinned && !n.pinned && notes[k - 1].pinned {
                rows.push(header("メモ"));
                map.push(None);
            }
            if sel == Some(n.id) {
                sel_row = rows.len() as i32;
            }
            rows.push(ListItem { text: note_title(n).into(), meta: model::ago(n.updated).into(), star: -1, header: false });
            map.push(Some(n.id));
        }
        self.note_rows = map;
        let period_index = Period::ALL.iter().position(|&p| p == self.note_period).unwrap_or(0) as i32;
        let current = self.note_sel.and_then(|id| self.data.notes.iter().find(|n| n.id == id));
        let c = self.win().global::<Notes>();
        c.set_rows(model_of(rows));
        c.set_selected(sel_row);
        c.set_period_index(period_index);
        c.set_has_notes(has_notes);
        c.set_empty_body(format!("{key} を押すと、どの画面からでもすぐ新しいメモを書き始められます。").into());
        c.set_expire_note(if expire > 0 { format!("ピン留めなしは {expire} 日で自動削除") } else { String::new() }.into());
        c.set_select_key(self.confirm_key);
        let Some(n) = current else {
            c.set_has_detail(false);
            return;
        };
        let mut meta = format!("作成 {} ・ 更新 {}（{}）", model::datetime(n.created), model::datetime(n.updated), model::ago(n.updated));
        if !n.source.is_empty() {
            meta.push_str(&format!(" ・ 由来: {}", n.source.describe()));
        }
        let warn = if expire > 0 && !n.pinned {
            format!("このまま更新しないと {} に自動削除されます", model::datetime(n.updated + expire as u64 * 86400))
        } else {
            String::new()
        };
        c.set_has_detail(true);
        c.set_pinned(n.pinned);
        c.set_meta(meta.into());
        c.set_expire_warn(warn.into());
        if load {
            c.set_title(n.title.as_str().into());
            c.set_body(n.body.as_str().into());
        }
    }
}
