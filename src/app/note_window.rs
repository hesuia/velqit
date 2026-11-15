//! Notes opened in their own window: edit, preview as Markdown, or both side by side.
//! Each window is always on top by default (toggle in the window).

use super::markdown;
use super::text::{model_of, note_title};
use super::{State, with_state};
use crate::{NoteWindow, model};
use slint::ComponentHandle;

pub struct NoteWin {
    pub id: u64,
    pub win: NoteWindow,
    /// The body the preview blocks were built from, so unchanged notes are not re-parsed.
    previewed: String,
}

impl State {
    /// Opens the note in its own window, or brings its window to the front if already open.
    pub fn open_note_window(&mut self, id: u64) {
        if let Some(w) = self.note_wins.iter().find(|w| w.id == id) {
            let _ = w.win.show();
            w.win.window().set_minimized(false);
            crate::platform::window_created();
            return;
        }
        let win = NoteWindow::new().expect("create note window");
        win.on_title_edited(move || {
            with_state(|s| s.note_win_edited(id));
        });
        win.on_body_edited(move || {
            with_state(|s| s.note_win_edited(id));
        });
        win.on_toggle_pin(move || {
            with_state(|s| {
                if let Some(n) = s.data.notes.iter_mut().find(|n| n.id == id) {
                    n.pinned = !n.pinned;
                    n.updated = model::now();
                    s.dirty = true;
                }
                s.after_note_change();
            });
        });
        win.on_copy_body(move || {
            with_state(|s| s.copy_note(id));
        });
        win.on_delete_note(move || {
            // The window is destroyed by this, so let the callback return first.
            let _ = slint::invoke_from_event_loop(move || {
                with_state(|s| s.delete_note(id));
            });
        });
        win.window().on_close_requested(move || {
            let _ = slint::invoke_from_event_loop(move || {
                with_state(|s| s.note_wins.retain(|w| w.id != id));
            });
            slint::CloseRequestResponse::HideWindow
        });
        if let Some(n) = self.data.notes.iter().find(|n| n.id == id) {
            win.set_note_title(n.title.as_str().into());
            win.set_body(n.body.as_str().into());
        }
        // sync_note_windows builds the preview.
        self.note_wins.push(NoteWin { id, win, previewed: String::new() });
        self.sync_note_windows();
        let w = &self.note_wins.last().expect("just pushed").win;
        let _ = w.show();
        w.invoke_focus_body();
        crate::platform::window_created();
        // With hide-on-blur the launcher gets out of the way once its job (opening the note) is done.
        if self.data.settings.hide_on_blur {
            self.hide();
        }
    }

    fn note_win_edited(&mut self, id: u64) {
        let Some(w) = self.note_wins.iter().find(|w| w.id == id) else { return };
        let (title, body) = (w.win.get_note_title().to_string(), w.win.get_body().to_string());
        let Some(n) = self.data.notes.iter_mut().find(|n| n.id == id) else { return };
        if n.title == title && n.body == body {
            return;
        }
        n.title = title;
        n.body = body;
        n.updated = model::now();
        self.dirty = true;
        self.after_note_change();
    }

    /// Refreshes the notes tab (if shown) and the note windows after a change.
    fn after_note_change(&mut self) {
        if self.window.is_some() {
            // Load the editor fields too: the change may have come from a note window.
            self.notes_refresh(self.note_sel.is_some());
        }
        self.sync_note_windows();
    }

    /// Brings note windows in line with the data: closes windows of deleted notes, updates
    /// titles, pins and any text that was edited elsewhere.
    pub fn sync_note_windows(&mut self) {
        let notes = &self.data.notes;
        self.note_wins.retain(|w| {
            let keep = notes.iter().any(|n| n.id == w.id);
            if !keep {
                let _ = w.win.hide();
            }
            keep
        });
        for w in &mut self.note_wins {
            let Some(n) = notes.iter().find(|n| n.id == w.id) else { continue };
            w.win.set_window_title(format!("{} - velqit", note_title(n)).into());
            w.win.set_pinned(n.pinned);
            if w.win.get_note_title() != n.title.as_str() {
                w.win.set_note_title(n.title.as_str().into());
            }
            if w.win.get_body() != n.body.as_str() {
                w.win.set_body(n.body.as_str().into());
            }
            if w.previewed != n.body {
                w.win.set_blocks(model_of(markdown::blocks(&n.body)));
                w.previewed.clone_from(&n.body);
            }
        }
    }
}
