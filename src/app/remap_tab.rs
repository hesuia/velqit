use super::text::model_of;
use super::{State, with_state};
use crate::model::RemapRule;
use crate::{Example, MainWindow, Remap, RemapRow, keys, remap};
use slint::{ComponentHandle, Model};

/// Ready-made rules, shown as templates the user can add with one click.
const EXAMPLES: &[(&str, &str, &str)] = &[
    ("CapsLock", "LCtrl", "CapsLock を Ctrl として使う"),
    ("Ctrl+H", "Backspace", "Ctrl+H で1文字消す"),
    ("Muhenkan+J", "Ctrl+Left", "無変換を押しながら J で単語単位で左へ"),
    ("Henkan+H", "Left", "変換を押しながら H で ←（変換だけを押して離すと本来の変換）"),
    ("Insert", "Disabled", "Insert キーを無効にする"),
];

/// State of the remap tab.
#[derive(Default)]
pub struct RemapView {
    /// The rules being edited; applied to the settings with the apply button.
    pub draft: Vec<RemapRule>,
    /// The row and side (`true` = output) whose keys are being recorded.
    pub capturing: Option<(usize, bool)>,
}

pub fn setup(w: &MainWindow) {
    let c = w.global::<Remap>();
    c.set_key_names(keys::KEYS.iter().map(|k| k.name).collect::<Vec<_>>().join(" ").into());
    c.on_enabled_toggled(|i, on| {
        with_state(|s| {
            if let Some(r) = s.remap.draft.get_mut(i as usize) {
                r.enabled = on;
            }
            s.remap_refresh();
        });
    });
    c.on_from_edited(|i, t| {
        with_state(|s| {
            if let Some(r) = s.remap.draft.get_mut(i as usize) {
                r.from = t.to_string();
            }
            s.remap_update_row(i as usize);
        });
    });
    c.on_to_edited(|i, t| {
        with_state(|s| {
            if let Some(r) = s.remap.draft.get_mut(i as usize) {
                r.to = t.to_string();
            }
            s.remap_update_row(i as usize);
        });
    });
    c.on_capture(|i, is_to| {
        with_state(|s| {
            s.stop_capture();
            s.remap.capturing = Some((i as usize, is_to));
            if let Err(e) = s.platform.start_capture() {
                s.remap.capturing = None;
                s.set_status(e);
            }
            s.remap_refresh();
        });
    });
    c.on_cancel_capture(|| {
        with_state(|s| {
            s.stop_capture();
            s.remap_refresh();
        });
    });
    c.on_remove(|i| {
        with_state(|s| {
            s.stop_capture();
            if (i as usize) < s.remap.draft.len() {
                s.remap.draft.remove(i as usize);
            }
            s.remap_refresh();
        });
    });
    c.on_add(|| {
        with_state(|s| {
            s.remap.draft.push(RemapRule { enabled: true, from: String::new(), to: String::new() });
            s.remap_refresh();
        });
    });
    c.on_add_example(|i| {
        with_state(|s| {
            if let Some(&(from, to, _)) = EXAMPLES.get(i as usize) {
                s.remap.draft.push(RemapRule { enabled: true, from: from.into(), to: to.into() });
                s.remap_refresh();
            }
        });
    });
    c.on_apply(|| {
        with_state(|s| {
            s.stop_capture();
            s.data.settings.remaps = s.remap.draft.clone();
            s.apply_settings();
        });
    });
    c.on_revert(|| {
        with_state(|s| {
            s.stop_capture();
            s.remap.draft = s.data.settings.remaps.clone();
            s.remap_refresh();
        });
    });
}

fn row_of(i: usize, r: &RemapRule, capturing: Option<(usize, bool)>) -> RemapRow {
    let (status, kind) = match remap::validate(r) {
        Err(e) => (e, 1),
        Ok(()) if !r.enabled => ("無効".to_string(), 2),
        Ok(()) => ("OK".to_string(), 0),
    };
    let cap = match capturing {
        Some((row, is_to)) if row == i => 1 + is_to as i32,
        _ => 0,
    };
    RemapRow { enabled: r.enabled, from: r.from.as_str().into(), to: r.to.as_str().into(), status: status.into(), status_kind: kind, capturing: cap }
}

impl State {
    /// Takes the recorded keys once the user has released them.
    pub fn remap_poll_capture(&mut self) {
        let Some((row, is_to)) = self.remap.capturing else { return };
        let Some(recorded) = self.platform.poll_capture() else { return };
        if let Some(r) = self.remap.draft.get_mut(row) {
            *(if is_to { &mut r.to } else { &mut r.from }) = keys::combo_from_keys(&recorded);
        }
        self.remap.capturing = None;
        if self.window.is_some() {
            self.remap_refresh();
        }
    }

    /// Updates one row's status without rebuilding the list, so typing keeps its focus.
    fn remap_update_row(&mut self, i: usize) {
        let Some(r) = self.remap.draft.get(i) else { return };
        let row = row_of(i, r, self.remap.capturing);
        let c = self.win().global::<Remap>();
        if let Some(m) = c.get_rows().as_any().downcast_ref::<slint::VecModel<RemapRow>>() {
            m.set_row_data(i, row);
        }
        c.set_changed(self.remap.draft != self.data.settings.remaps);
    }

    pub fn remap_refresh(&mut self) {
        let rows: Vec<RemapRow> = self.remap.draft.iter().enumerate().map(|(i, r)| row_of(i, r, self.remap.capturing)).collect();
        let examples: Vec<Example> = EXAMPLES
            .iter()
            .map(|&(from, to, what)| Example { from: from.into(), to: to.into(), what: what.into(), exists: self.remap.draft.iter().any(|r| r.from == from) })
            .collect();
        let changed = self.remap.draft != self.data.settings.remaps;
        let c = self.win().global::<Remap>();
        if !c.get_examples_open() && self.remap.draft.is_empty() {
            c.set_examples_open(true);
        }
        c.set_rows(model_of(rows));
        c.set_examples(model_of(examples));
        c.set_changed(changed);
    }
}
