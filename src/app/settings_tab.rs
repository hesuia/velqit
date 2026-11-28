use super::text::strings;
use super::{Capture, State, with_state};
use crate::model::{Data, RENDERERS};
use crate::{MainWindow, SettingsTab, clipboard, platform};
use slint::ComponentHandle;

pub fn setup(w: &MainWindow) {
    let c = w.global::<SettingsTab>();
    c.set_autostart_supported(platform::AUTOSTART_SUPPORTED);
    c.on_hk_edited(|| {
        with_state(|s| {
            let w = s.win().clone_strong();
            let c = w.global::<SettingsTab>();
            s.draft_hotkeys.clipboard = c.get_hk_clipboard().to_string();
            s.draft_hotkeys.snippets = c.get_hk_snippets().to_string();
            s.draft_hotkeys.new_note = c.get_hk_new_note().to_string();
            c.set_hk_changed(s.draft_hotkeys != s.data.settings.hotkeys);
        });
    });
    c.on_hk_capture(|i| {
        with_state(|s| {
            s.start_capture(Capture::Hotkey(i as usize));
            s.settings_refresh();
        });
    });
    c.on_hk_cancel_capture(|| {
        with_state(|s| {
            s.stop_capture();
            s.settings_refresh();
        });
    });
    c.on_hk_apply(|| {
        with_state(|s| {
            s.stop_capture();
            s.data.settings.hotkeys = s.draft_hotkeys.clone();
            s.apply_settings();
        });
    });
    c.on_hk_revert(|| {
        with_state(|s| {
            s.stop_capture();
            s.draft_hotkeys = s.data.settings.hotkeys.clone();
            s.settings_refresh();
        });
    });
    c.on_changed(|| {
        with_state(|s| {
            let w = s.win().clone_strong();
            let c = w.global::<SettingsTab>();
            let st = &mut s.data.settings;
            st.clip_paste = c.get_clip_paste();
            st.snippet_paste = c.get_snippet_paste();
            st.record_files = c.get_record_files();
            st.hide_on_blur = c.get_hide_on_blur();
            // 0 = no limit; otherwise keep at least a few.
            st.history_limit = match c.get_history_limit().max(0) as usize {
                0 => 0,
                n => n.max(10),
            };
            st.note_expire_days = c.get_note_expire_days().max(0) as u32;
            let r = s.history.trim(s.data.settings.history_limit);
            s.db(r);
            clipboard::configure(&s.data.settings);
            s.dirty = true;
        });
    });
    c.on_renderer_selected(|i| {
        with_state(|s| {
            if let Some(r) = RENDERERS.get(i as usize) {
                s.data.local.renderer = (*r).into();
                s.dirty = true;
                s.settings_refresh();
            }
        });
    });
    c.on_exclude_remove(|i| {
        with_state(|s| {
            if (i as usize) < s.data.settings.excluded_apps.len() {
                s.data.settings.excluded_apps.remove(i as usize);
                s.excluded_changed();
            }
        });
    });
    c.on_exclude_add(|| {
        with_state(|s| {
            let input = s.win().global::<SettingsTab>().get_excl_input().to_string();
            let app = clipboard::normalize_app(&input);
            s.win().global::<SettingsTab>().set_excl_input("".into());
            s.exclude(app);
        });
    });
    c.on_exclude_last(|| {
        with_state(|s| s.exclude(clipboard::last_source()));
    });
    c.on_autostart_toggled(|| {
        with_state(|s| {
            let want = s.win().global::<SettingsTab>().get_autostart();
            if let Err(e) = platform::set_autostart(want) {
                s.set_status(format!("自動起動の設定に失敗しました: {e}"));
            }
            s.win().global::<SettingsTab>().set_autostart(platform::autostart_enabled());
        });
    });
    c.on_quit(|| {
        let _ = slint::quit_event_loop();
    });
}

impl State {
    fn exclude(&mut self, app: String) {
        let ex = &mut self.data.settings.excluded_apps;
        if !app.is_empty() && !ex.contains(&app) {
            ex.push(app);
            self.excluded_changed();
        }
    }

    fn excluded_changed(&mut self) {
        clipboard::configure(&self.data.settings);
        self.dirty = true;
        self.settings_refresh();
    }

    pub fn settings_refresh(&mut self) {
        let st = &self.data.settings;
        let last = clipboard::last_source();
        let c = self.win().global::<SettingsTab>();
        c.set_hk_clipboard(self.draft_hotkeys.clipboard.as_str().into());
        c.set_hk_snippets(self.draft_hotkeys.snippets.as_str().into());
        c.set_hk_new_note(self.draft_hotkeys.new_note.as_str().into());
        c.set_hk_changed(self.draft_hotkeys != st.hotkeys);
        c.set_hk_capturing(match self.capture {
            Some(Capture::Hotkey(i)) => i as i32,
            _ => -1,
        });
        c.set_clip_paste(st.clip_paste);
        c.set_snippet_paste(st.snippet_paste);
        c.set_record_files(st.record_files);
        c.set_hide_on_blur(st.hide_on_blur);
        c.set_history_limit(st.history_limit as i32);
        c.set_note_expire_days(st.note_expire_days as i32);
        c.set_excluded(strings(st.excluded_apps.clone()));
        c.set_last_excludable(!last.is_empty() && !st.excluded_apps.contains(&last));
        c.set_last_source(last.into());
        c.set_autostart(platform::autostart_enabled());
        c.set_data_dir(Data::dir().display().to_string().into());
        c.set_renderers(strings(RENDERERS.iter().map(|r| r.to_string()).collect::<Vec<_>>()));
        c.set_renderer_index(RENDERERS.iter().position(|r| *r == self.data.local.renderer).unwrap_or(0) as i32);
        c.set_renderer_restart(crate::ACTIVE_RENDERER.get().is_some_and(|a| *a != self.data.local.renderer));
    }
}
