//! Persistent data: clipboard history, snippets, notes and settings.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipKind {
    #[default]
    Text,
    /// `image` names a PNG in [`Data::images_dir`]; `text` is a short description.
    Image,
    /// `text` holds one path per line.
    Files,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ClipEntry {
    pub text: String,
    pub time: u64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub kind: ClipKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    pub body: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Note {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub created: u64,
    pub updated: u64,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct RemapRule {
    pub enabled: bool,
    pub from: String,
    pub to: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub clipboard: String,
    pub snippets: String,
    pub new_note: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            clipboard: "Ctrl+Alt+V".into(),
            snippets: "Ctrl+Alt+S".into(),
            new_note: "Ctrl+Alt+N".into(),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub history_limit: usize,
    /// Paste into the previously focused window after choosing an item.
    pub paste_after_select: bool,
    /// Unpinned notes older than this are deleted (0 = keep forever).
    pub note_expire_days: u32,
    pub hotkeys: Hotkeys,
    pub remaps: Vec<RemapRule>,
    /// Record copied images / copied files (Explorer) in the history.
    pub record_images: bool,
    pub record_files: bool,
    /// Executable names (e.g. `keepass.exe`) whose copies are never recorded.
    pub excluded_apps: Vec<String>,
    /// Write a backup of the data at most once a day.
    pub auto_backup: bool,
    /// Number of backup generations to keep.
    pub backup_keep: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            history_limit: 300,
            paste_after_select: true,
            note_expire_days: 0,
            hotkeys: Hotkeys::default(),
            remaps: Vec::new(),
            record_images: true,
            record_files: true,
            excluded_apps: Vec::new(),
            auto_backup: true,
            backup_keep: 7,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    pub settings: Settings,
    pub history: Vec<ClipEntry>,
    pub snippets: Vec<Snippet>,
    pub notes: Vec<Note>,
}

impl Data {
    pub fn dir() -> PathBuf {
        directories::ProjectDirs::from("", "", "velqit")
            .map(|d| d.data_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn path() -> PathBuf {
        Self::dir().join("data.json")
    }

    pub fn load() -> Self {
        match std::fs::read(Self::path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                eprintln!("data.json is broken ({e}); backing it up and starting fresh");
                let _ = std::fs::rename(Self::path(), Self::dir().join("data.json.broken"));
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(Self::dir())?;
        let tmp = Self::dir().join("data.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, Self::path())?;
        self.gc_images();
        Ok(())
    }

    pub fn images_dir() -> PathBuf {
        Self::dir().join("images")
    }

    pub fn backups_dir() -> PathBuf {
        Self::dir().join("backups")
    }

    pub fn export_dir() -> PathBuf {
        Self::dir().join("export")
    }

    /// Adds clipboard text to the top of the history, moving it if it already exists.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn push_clip(&mut self, text: String) {
        self.push_item(ClipKind::Text, text, None);
    }

    /// Adds an entry to the top of the history, moving an identical one if it already exists.
    pub fn push_item(&mut self, kind: ClipKind, text: String, image: Option<String>) {
        let same = |e: &ClipEntry| e.kind == kind && e.text == text && e.image == image;
        if let Some(pos) = self.history.iter().position(same) {
            let mut e = self.history.remove(pos);
            e.time = now();
            self.history.insert(0, e);
        } else {
            self.history.insert(0, ClipEntry { text, time: now(), pinned: false, kind, image });
        }
        self.trim_history();
    }

    /// Deletes stored images that no history entry refers to any more.
    pub fn gc_images(&self) {
        let Ok(dir) = std::fs::read_dir(Self::images_dir()) else { return };
        let used: std::collections::HashSet<&str> = self.history.iter().filter_map(|e| e.image.as_deref()).collect();
        for f in dir.flatten() {
            if !used.contains(f.file_name().to_string_lossy().as_ref()) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.history.is_empty() && self.snippets.is_empty() && self.notes.is_empty() && self.settings.remaps.is_empty()
    }

    pub fn load_file(path: &Path) -> Result<Data, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        serde_json::from_slice(&bytes).map_err(|e| format!("読み込めない形式です: {e}"))
    }

    /// Adds items from `other` that are not present yet. Settings are left alone.
    pub fn merge(&mut self, other: Data) {
        for e in other.history {
            if !self.history.iter().any(|x| x.kind == e.kind && x.text == e.text && x.image == e.image) {
                self.history.push(e);
            }
        }
        self.history.sort_by_key(|e| std::cmp::Reverse(e.time));
        self.trim_history();
        for s in other.snippets {
            if !self.snippets.iter().any(|x| x.name == s.name && x.body == s.body) {
                self.snippets.push(s);
            }
        }
        for mut n in other.notes {
            if !self.notes.iter().any(|x| x.title == n.title && x.body == n.body) {
                n.id = self.notes.iter().map(|x| x.id).max().unwrap_or(0) + 1;
                self.notes.push(n);
            }
        }
    }

    /// Writes snippets, notes and pinned text history as Markdown.
    pub fn to_markdown(&self) -> String {
        let mut out = String::from("# velqit export\n");
        out.push_str("\n## スニペット\n");
        for s in &self.snippets {
            out.push_str(&format!("\n### {}\n\n{}\n", s.name, fence(&s.body)));
        }
        out.push_str("\n## メモ\n");
        for n in &self.notes {
            let title = if n.title.trim().is_empty() { "（無題）" } else { n.title.trim() };
            out.push_str(&format!("\n### {title}\n\n{}\n", n.body.trim_end()));
        }
        out.push_str("\n## ピン留めしたクリップボード履歴\n");
        for e in self.history.iter().filter(|e| e.pinned && e.kind != ClipKind::Image) {
            out.push_str(&format!("\n{}\n", fence(&e.text)));
        }
        out
    }

    /// Writes a timestamped copy of the data into `dir` and prunes old generations.
    pub fn backup_to(&self, dir: &Path, keep: usize) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("data-{}.json", stamp(now())));
        std::fs::write(&path, serde_json::to_vec_pretty(self)?)?;
        let backups = Self::list_backups(dir);
        for old in backups.iter().skip(keep.max(1)) {
            let _ = std::fs::remove_file(&old.path);
        }
        Ok(path)
    }

    /// Backups in `dir`, newest first.
    pub fn list_backups(dir: &Path) -> Vec<Backup> {
        let mut v: Vec<Backup> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|f| {
                let n = f.file_name().to_string_lossy().into_owned();
                n.starts_with("data-") && n.ends_with(".json")
            })
            .map(|f| Backup {
                time: f
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs()),
                path: f.path(),
            })
            .collect();
        v.sort_by(|a, b| b.path.cmp(&a.path));
        v
    }

    pub fn trim_history(&mut self) {
        let limit = self.settings.history_limit.max(1);
        let mut unpinned = 0;
        self.history.retain(|e| {
            if e.pinned {
                return true;
            }
            unpinned += 1;
            unpinned <= limit
        });
    }

    /// Removes expired notes. Returns true if anything was removed.
    pub fn expire_notes(&mut self) -> bool {
        let days = self.settings.note_expire_days;
        if days == 0 {
            return false;
        }
        let cutoff = now().saturating_sub(days as u64 * 86400);
        let before = self.notes.len();
        self.notes.retain(|n| n.pinned || n.updated >= cutoff);
        before != self.notes.len()
    }
}

pub struct Backup {
    pub path: PathBuf,
    pub time: u64,
}

fn fence(text: &str) -> String {
    let mut ticks = "```".to_string();
    while text.contains(&ticks) {
        ticks.push('`');
    }
    format!("{ticks}\n{}\n{ticks}", text.trim_end())
}

/// `YYYYMMDD-HHMMSS` in UTC.
pub fn stamp(t: u64) -> String {
    let (days, rem) = ((t / 86400) as i64, t % 86400);
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Short human-readable age like "3分前".
pub fn ago(t: u64) -> String {
    let d = now().saturating_sub(t);
    match d {
        0..60 => "たった今".into(),
        60..3600 => format!("{}分前", d / 60),
        3600..86400 => format!("{}時間前", d / 3600),
        _ => format!("{}日前", d / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_with_limit(limit: usize) -> Data {
        let mut d = Data::default();
        d.settings.history_limit = limit;
        d
    }

    #[test]
    fn duplicate_moves_to_top() {
        let mut d = data_with_limit(10);
        d.push_clip("a".into());
        d.push_clip("b".into());
        d.push_clip("a".into());
        let texts: Vec<_> = d.history.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["a", "b"]);
    }

    #[test]
    fn same_text_different_kind_is_distinct() {
        let mut d = data_with_limit(10);
        d.push_clip("x".into());
        d.push_item(ClipKind::Files, "x".into(), None);
        assert_eq!(d.history.len(), 2);
    }

    #[test]
    fn limit_keeps_pinned() {
        let mut d = data_with_limit(2);
        d.push_clip("old".into());
        d.history[0].pinned = true;
        for t in ["1", "2", "3"] {
            d.push_clip(t.into());
        }
        let texts: Vec<_> = d.history.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["3", "2", "old"]);
    }

    #[test]
    fn notes_expire_unless_pinned() {
        let mut d = Data::default();
        d.settings.note_expire_days = 1;
        let old = now() - 3 * 86400;
        for (id, pinned) in [(1, false), (2, true)] {
            d.notes.push(Note { id, title: String::new(), body: String::new(), created: old, updated: old, pinned });
        }
        assert!(d.expire_notes());
        assert_eq!(d.notes.len(), 1);
        assert!(d.notes[0].pinned);
    }

    #[test]
    fn merge_skips_existing() {
        let mut a = Data::default();
        a.snippets.push(Snippet { name: "s".into(), body: "b".into() });
        a.push_clip("x".into());
        let mut b = Data::default();
        b.snippets.push(Snippet { name: "s".into(), body: "b".into() });
        b.snippets.push(Snippet { name: "t".into(), body: "c".into() });
        b.push_clip("x".into());
        b.push_clip("y".into());
        a.merge(b);
        assert_eq!(a.snippets.len(), 2);
        assert_eq!(a.history.len(), 2);
    }

    #[test]
    fn stamp_formats_utc() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_709_210_096), "20240229-123456");
    }

    #[test]
    fn markdown_fence_grows_around_backticks() {
        assert_eq!(fence("a ``` b"), "````\na ``` b\n````");
    }

    #[test]
    fn backups_are_pruned() {
        let dir = std::env::temp_dir().join(format!("velqit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["data-20260101-000000.json", "data-20260102-000000.json", "data-20260103-000000.json"] {
            std::fs::write(dir.join(n), "{}").unwrap();
        }
        Data::default().backup_to(&dir, 2).unwrap();
        let names: Vec<_> = Data::list_backups(&dir).iter().map(|b| b.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 2);
        assert!(!names.contains(&"data-20260101-000000.json".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
