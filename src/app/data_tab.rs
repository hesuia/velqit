use super::text::model_of;
use super::{State, with_state};
use crate::model::{self, Data};
use crate::{BackupRow, DataTab, MainWindow};
use slint::ComponentHandle;
use std::path::{Path, PathBuf};

pub fn setup(w: &MainWindow) {
    let c = w.global::<DataTab>();
    let export = Data::export_dir().join("velqit-export.json").display().to_string();
    c.set_export_path(export.clone().into());
    c.set_import_path(export.into());
    c.on_settings_changed(|| {
        with_state(|s| {
            let w = s.win().clone_strong();
            let c = w.global::<DataTab>();
            s.data.settings.auto_backup = c.get_auto_backup();
            s.data.settings.backup_keep = c.get_backup_keep().max(1) as usize;
            s.dirty = true;
        });
    });
    c.on_backup_now(|| {
        with_state(|s| {
            let _ = s.backup_now();
            s.data_refresh();
        });
    });
    c.on_restore(|file| {
        with_state(|s| {
            // By name, not row: an automatic backup may have been added since the list was shown.
            let backups = Data::list_backups(&Data::backups_dir());
            let Some(b) = backups.iter().find(|b| b.path.file_name().is_some_and(|n| n == file.as_str())) else { return };
            match Data::load_file(&b.path) {
                Ok(d) => {
                    // Never replace everything without a copy to go back to.
                    if !s.backup_now() {
                        let msg = format!("{}（バックアップできないため中止しました）", s.status);
                        s.set_status(msg);
                        return;
                    }
                    s.replace_data(d);
                    s.set_status("バックアップから復元しました");
                }
                Err(e) => s.set_status(e),
            }
        });
    });
    c.on_export_json(|| {
        with_state(|s| {
            let r = s.history.all().map_err(|e| e.to_string()).and_then(|h| s.data.to_json(&h).map_err(|e| e.to_string()));
            s.write_export(r);
        });
    });
    c.on_export_markdown(|| {
        with_state(|s| {
            let r = s.history.all().map(|h| s.data.to_markdown(&h).into_bytes()).map_err(|e| e.to_string());
            s.write_export(r);
        });
    });
    c.on_import_merge(|| {
        with_state(|s| {
            let path = s.win().global::<DataTab>().get_import_path().to_string();
            match Data::load_file(Path::new(&path)) {
                Ok(mut d) => {
                    let history = std::mem::take(&mut d.history);
                    let r = s.history.merge(history, s.data.settings.history_limit);
                    let ok = s.db(r).is_some();
                    s.data.merge(d);
                    s.dirty = true;
                    if ok {
                        s.set_status("読み込みました");
                    }
                }
                Err(e) => s.set_status(e),
            }
        });
    });
    c.on_import_replace(|| {
        with_state(|s| {
            let path = s.win().global::<DataTab>().get_import_path().to_string();
            match Data::load_file(Path::new(&path)) {
                Ok(d) => {
                    // Never replace everything without a copy to go back to.
                    if !s.backup_now() {
                        let msg = format!("{}（バックアップできないため中止しました）", s.status);
                        s.set_status(msg);
                        return;
                    }
                    s.replace_data(d);
                    s.set_status("置き換えました");
                }
                Err(e) => s.set_status(e),
            }
        });
    });
}

impl State {
    fn write_export(&mut self, bytes: Result<Vec<u8>, String>) {
        let path = PathBuf::from(self.win().global::<DataTab>().get_export_path().to_string());
        let result = bytes.and_then(|b| {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, b).map_err(|e| e.to_string())
        });
        self.set_status(match result {
            Ok(()) => format!("書き出しました: {}", path.display()),
            Err(e) => format!("書き出しに失敗しました: {e}"),
        });
    }

    pub fn data_refresh(&mut self) {
        let backups: Vec<BackupRow> = Data::list_backups(&Data::backups_dir())
            .iter()
            .map(|b| BackupRow {
                when: format!("{}（{}）", model::datetime(b.time), model::ago(b.time)).into(),
                file: b.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into(),
            })
            .collect();
        let (auto, keep) = (self.data.settings.auto_backup, self.data.settings.backup_keep as i32);
        let c = self.win().global::<DataTab>();
        c.set_backups(model_of(backups));
        c.set_backups_dir(Data::backups_dir().display().to_string().into());
        c.set_auto_backup(auto);
        c.set_backup_keep(keep);
        c.set_replace_key(self.confirm_key);
    }
}
