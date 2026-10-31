//! Persistent data: clipboard history, snippets, notes and settings.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ClipEntry {
    pub text: String,
    pub time: u64,
    #[serde(default)]
    pub pinned: bool,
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
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            history_limit: 300,
            paste_after_select: true,
            note_expire_days: 0,
            hotkeys: Hotkeys::default(),
            remaps: Vec::new(),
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
        std::fs::rename(tmp, Self::path())
    }

    /// Adds clipboard text to the top of the history, moving it if it already exists.
    pub fn push_clip(&mut self, text: String) {
        if let Some(pos) = self.history.iter().position(|e| e.text == text) {
            let mut e = self.history.remove(pos);
            e.time = now();
            self.history.insert(0, e);
        } else {
            self.history.insert(0, ClipEntry { text, time: now(), pinned: false });
        }
        self.trim_history();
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
