use super::note_window::NoteWin;
use super::text::{header, model_of, note_title, step, strings};
use super::{State, with_state};
use crate::model::{Period, Source};
use crate::time;
use crate::{ListItem, MainWindow, Notes};
use slint::ComponentHandle;

/// State of the notes tab and the note windows.
#[derive(Default)]
pub struct NoteView {
    pub period: Period,
    /// Id of the opened note.
    pub sel: Option<u64>,
    /// For each list row, the note id (`None` for section headers).
    pub rows: Vec<Option<u64>>,
    pub wins: Vec<NoteWin>,
}

pub fn setup(w: &MainWindow) {
    let c = w.global::<Notes>();
    c.set_period_options(strings(Period::ALL.map(Period::label)));
    c.on_nav(|d| {
        with_state(|s| {
            let ids: Vec<u64> = s.note.rows.iter().flatten().copied().collect();
            let Some(pos) = s.note.sel.and_then(|id| ids.iter().position(|&i| i == id)) else { return };
            let pos = step(pos, d, ids.len());
            s.note.sel = Some(ids[pos]);
            s.confirm_key += 1;
            s.notes_refresh(true);
        });
    });
    c.on_enter(|| {
        with_state(State::focus_note_body);
    });
    c.on_row_clicked(|row| {
        with_state(|s| {
            if let Some(id) = s.note.rows.get(row as usize).copied().flatten() {
                s.note.sel = Some(id);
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
            s.note.period = Period::ALL.get(i as usize).copied().unwrap_or(Period::All);
            s.notes_refresh(false);
        });
    });
    c.on_add(|| {
        with_state(|s| s.new_note(String::new(), Source::default()));
    });
    c.on_title_edited(|| {
        with_state(|s| s.note_edited());
    });
    c.on_body_edited(|| {
        with_state(|s| s.note_edited());
    });
    c.on_open_window(|| {
        with_state(|s| {
            if let Some(id) = s.note.sel {
                s.open_note_window(id);
            }
        });
    });
    c.on_toggle_pin(|| {
        with_state(|s| {
            if let Some(id) = s.note.sel {
                s.toggle_note_pin(id);
            }
        });
    });
    c.on_copy_body(|| {
        with_state(|s| {
            if let Some(id) = s.note.sel {
                s.copy_note(id);
            }
        });
    });
    c.on_delete_note(|| {
        with_state(|s| {
            if let Some(id) = s.note.sel {
                s.delete_note(id);
            }
        });
    });
}

impl State {
    pub fn delete_note(&mut self, id: u64) {
        self.data.notes.retain(|n| n.id != id);
        if self.note.sel == Some(id) {
            self.note.sel = None;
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
        let Some(id) = self.note.sel else { return };
        if self.data.note_mut(id).is_some_and(|n| n.set_text(title, body)) {
            self.dirty = true;
            // The editor fields already hold the text; reloading them would move the cursor.
            self.notes_refresh(false);
            self.sync_note_windows();
        }
    }

    /// Rebuilds the list; with `load` also copies the open note into the editor fields.
    pub fn notes_refresh(&mut self, load: bool) {
        let expire = self.data.settings.note_expire_days;
        let key = self.hotkey_for(super::Tab::Notes).unwrap_or("ホットキー").to_string();
        let has_notes = !self.data.notes.is_empty();
        self.data.notes.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.updated.cmp(&a.updated)));
        // Always have a note open, so the right side is never blank.
        if self.note.sel.is_none_or(|id| self.data.note(id).is_none()) {
            self.note.sel = self.data.notes.first().map(|n| n.id);
        }
        let q = self.win().global::<Notes>().get_search().trim().to_lowercase();
        let since = self.note.period.since(time::now());
        let sel = self.note.sel;
        let visible = |n: &&crate::model::Note| {
            // Keep the open note listed even when it stops matching while being edited.
            sel == Some(n.id) || (n.updated >= since && (q.is_empty() || n.title.to_lowercase().contains(&q) || n.body.to_lowercase().contains(&q)))
        };
        let notes: Vec<&crate::model::Note> = self.data.notes.iter().filter(visible).collect();
        let any_pinned = notes.first().is_some_and(|n| n.pinned);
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
            rows.push(ListItem { text: note_title(n).into(), meta: time::ago(n.updated).into(), star: -1, pinned: n.pinned, header: false });
            map.push(Some(n.id));
        }
        self.note.rows = map;
        let period_index = Period::ALL.iter().position(|&p| p == self.note.period).unwrap_or(0) as i32;
        let current = self.note.sel.and_then(|id| self.data.note(id));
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
        let mut meta = format!("作成 {} ・ 更新 {}（{}）", time::datetime(n.created), time::datetime(n.updated), time::ago(n.updated));
        if !n.source.is_empty() {
            meta.push_str(&format!(" ・ 由来: {}", n.source.describe()));
        }
        let warn = if expire > 0 && !n.pinned {
            format!("このまま更新しないと {} に自動削除されます", time::datetime(n.updated + expire as u64 * 86400))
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
