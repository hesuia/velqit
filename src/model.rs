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

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipKind {
    #[default]
    Text,
    /// `text` holds one path per line.
    Files,
}

/// Where an item came from.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Source {
    /// Lower-case executable name (`chrome.exe`), or [`VELQIT`] for items velqit made itself.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app: String,
    /// Window title at copy time, or a description such as the snippet name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
}

/// `Source::app` for items created inside velqit.
pub const VELQIT: &str = "velqit";

impl Source {
    pub fn new(app: impl Into<String>, title: impl Into<String>) -> Self {
        Self { app: app.into(), title: title.into() }
    }

    pub fn is_empty(&self) -> bool {
        self.app.is_empty() && self.title.is_empty()
    }

    /// `chrome.exe — タイトル`, or "不明".
    pub fn describe(&self) -> String {
        match (self.app.is_empty(), self.title.is_empty()) {
            (true, true) => "不明".into(),
            (false, true) => self.app.clone(),
            (true, false) => self.title.clone(),
            (false, false) => format!("{} — {}", self.app, self.title),
        }
    }
}

fn one() -> u32 {
    1
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ClipEntry {
    pub text: String,
    /// Last time this was copied (or chosen in velqit).
    pub time: u64,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub kind: ClipKind,
    /// First time this was copied. 0 in data from older versions until [`Data::normalize`].
    #[serde(default)]
    pub created: u64,
    /// How many times it was copied or reused.
    #[serde(default = "one")]
    pub count: u32,
    #[serde(default, skip_serializing_if = "Source::is_empty")]
    pub source: Source,
    /// When the text was last edited in velqit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<u64>,
    /// The text as copied, kept after the first edit so it can be restored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
}

impl ClipEntry {
    pub fn new(kind: ClipKind, text: String, source: Source) -> Self {
        let t = now();
        Self { text, time: t, pinned: false, kind, created: t, count: 1, source, edited: None, original: None }
    }

    /// Replaces the text, remembering what was originally copied.
    pub fn edit(&mut self, text: String) {
        if text == self.text {
            return;
        }
        if self.original.is_none() {
            self.original = Some(std::mem::replace(&mut self.text, text));
        } else {
            self.text = text;
        }
        if self.original.as_ref() == Some(&self.text) {
            self.original = None;
            self.edited = None;
        } else {
            self.edited = Some(now());
        }
    }

    pub fn revert(&mut self) {
        if let Some(o) = self.original.take() {
            self.text = o;
        }
        self.edited = None;
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    pub body: String,
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub updated: u64,
    /// Last time it was pasted.
    #[serde(default)]
    pub last_used: u64,
    #[serde(default)]
    pub uses: u32,
    /// Set when the snippet was made from a history entry.
    #[serde(default, skip_serializing_if = "Source::is_empty")]
    pub source: Source,
}

impl Snippet {
    pub fn new(name: String, body: String, source: Source) -> Self {
        let t = now();
        Self { name, body, created: t, updated: t, last_used: 0, uses: 0, source }
    }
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
    /// Set when the note was made from a history entry.
    #[serde(default, skip_serializing_if = "Source::is_empty")]
    pub source: Source,
}

/// Time range filter, relative to now.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Period {
    #[default]
    All,
    Today,
    Week,
    Month,
}

impl Period {
    pub const ALL: [Period; 4] = [Period::All, Period::Today, Period::Week, Period::Month];

    pub fn label(self) -> &'static str {
        match self {
            Period::All => "全期間",
            Period::Today => "今日",
            Period::Week => "7日以内",
            Period::Month => "30日以内",
        }
    }

    /// The value of an `in:` search token.
    fn from_token(v: &str) -> Option<Self> {
        match v {
            "today" => Some(Period::Today),
            "week" => Some(Period::Week),
            "month" => Some(Period::Month),
            _ => None,
        }
    }

    /// Earliest timestamp inside the range.
    pub fn since(self, now: u64) -> u64 {
        match self {
            Period::All => 0,
            Period::Today => local_midnight(now),
            Period::Week => now.saturating_sub(7 * 86400),
            Period::Month => now.saturating_sub(30 * 86400),
        }
    }
}

/// What an entry has to be: a stored kind, or a kind of text detected from its content.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TypeSel {
    Kind(ClipKind),
    Content(crate::content::Content),
}

impl TypeSel {
    fn matches(self, e: &ClipEntry) -> bool {
        match self {
            TypeSel::Kind(k) => e.kind == k,
            TypeSel::Content(c) => e.kind == ClipKind::Text && c.detect(&e.text),
        }
    }

    /// The value of a `type:` search token.
    fn from_token(v: &str) -> Option<Self> {
        use crate::content::Content as C;
        Some(match v {
            "text" => TypeSel::Kind(ClipKind::Text),
            "file" | "files" => TypeSel::Kind(ClipKind::Files),
            "url" => TypeSel::Content(C::Url),
            "mail" | "email" => TypeSel::Content(C::Email),
            "color" | "colour" => TypeSel::Content(C::Color),
            "path" => TypeSel::Content(C::Path),
            "ip" => TypeSel::Content(C::Ip),
            "num" | "number" => TypeSel::Content(C::Number),
            _ => return None,
        })
    }
}

/// Which history entries to show. The search text may contain tokens that narrow the list
/// further: `type:url`, `app:chrome`, `in:today|week|month`, `is:pin|edited`.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct ClipFilter {
    /// Matched case-insensitively against the text and the source window title.
    pub query: String,
}

/// A search string split into its tokens and the remaining free text.
#[derive(Default, Debug, PartialEq)]
struct Parsed {
    text: String,
    ty: Option<TypeSel>,
    /// Lower-case part of the source executable name.
    app: Option<String>,
    period: Period,
    pinned: bool,
    edited: bool,
}

impl Parsed {
    fn new(query: &str) -> Self {
        let mut p = Parsed::default();
        let mut words = Vec::new();
        for w in query.split_whitespace() {
            let lower = w.to_lowercase();
            let hit = match lower.split_once(':') {
                Some(("type", v)) => TypeSel::from_token(v).inspect(|&t| p.ty = Some(t)).is_some(),
                Some(("app", v)) if !v.is_empty() => {
                    p.app = Some(v.to_string());
                    true
                }
                Some(("in", v)) => Period::from_token(v).inspect(|&x| p.period = x).is_some(),
                Some(("is", "pin" | "pinned")) => {
                    p.pinned = true;
                    true
                }
                Some(("is", "edited")) => {
                    p.edited = true;
                    true
                }
                _ => false,
            };
            if !hit {
                words.push(w);
            }
        }
        p.text = words.join(" ").to_lowercase();
        p
    }
}

/// Toggles `token` in `query`: removes it when present, otherwise appends it after dropping
/// every token that starts with `exclusive` (one value per group, e.g. a single `type:`).
pub fn toggle_token(query: &str, token: &str, exclusive: Option<&str>) -> String {
    let on = query.split_whitespace().any(|w| w.eq_ignore_ascii_case(token));
    let mut words: Vec<&str> = query
        .split_whitespace()
        .filter(|w| !w.eq_ignore_ascii_case(token) && !exclusive.is_some_and(|p| w.to_lowercase().starts_with(p)))
        .collect();
    if !on {
        words.push(token);
    }
    words.join(" ")
}

/// The search token keys, for completion.
const TOKEN_KEYS: [&str; 4] = ["type:", "app:", "in:", "is:"];
/// Most completions shown at once.
const MAX_SUGGESTIONS: usize = 8;

/// Indices into `all` (search tokens) that complete the word being typed at the end of `query`:
/// `type:u` offers `type:url`, and a bare `ty` offers every `type:` value. Nothing is offered
/// when the query ends in whitespace or the word is already a complete token.
pub fn suggestions(query: &str, all: &[String]) -> Vec<usize> {
    if query.ends_with(char::is_whitespace) {
        return Vec::new();
    }
    let Some(word) = query.split_whitespace().last().map(str::to_lowercase) else { return Vec::new() };
    let prefix = if word.contains(':') {
        word.clone()
    } else if word.chars().count() >= 2 {
        match TOKEN_KEYS.iter().find(|k| k.starts_with(word.as_str())) {
            Some(k) => k.to_string(),
            None => return Vec::new(),
        }
    } else {
        return Vec::new();
    };
    (0..all.len()).filter(|&i| all[i].to_lowercase().starts_with(&prefix) && all[i].to_lowercase() != word).take(MAX_SUGGESTIONS).collect()
}

/// `query` with its last word replaced by `token`, ready for the next word.
pub fn complete(query: &str, token: &str) -> String {
    let head = query.trim_end().rsplit_once(char::is_whitespace).map_or("", |(h, _)| h);
    if head.is_empty() { format!("{token} ") } else { format!("{head} {token} ") }
}

impl ClipFilter {
    pub fn matches(&self, e: &ClipEntry, now: u64) -> bool {
        let p = Parsed::new(&self.query);
        if p.ty.is_some_and(|t| !t.matches(e))
            || p.app.as_ref().is_some_and(|a| !e.source.app.to_lowercase().contains(a.as_str()))
            || e.time < p.period.since(now)
            || (p.pinned && !e.pinned)
            || (p.edited && e.edited.is_none())
        {
            return false;
        }
        p.text.is_empty() || e.text.to_lowercase().contains(&p.text) || e.source.title.to_lowercase().contains(&p.text)
    }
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
    /// Record copied files (Explorer) in the history.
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
        let mut d = match std::fs::read(Self::path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                eprintln!("data.json is broken ({e}); backing it up and starting fresh");
                let _ = std::fs::rename(Self::path(), Self::dir().join("data.json.broken"));
                Self::default()
            }),
            Err(_) => Self::default(),
        };
        d.normalize();
        d
    }

    /// Fills in metadata missing from data written by older versions.
    pub fn normalize(&mut self) {
        for e in &mut self.history {
            if e.created == 0 || e.created > e.time {
                e.created = e.time;
            }
            e.count = e.count.max(1);
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(Self::dir())?;
        let tmp = Self::dir().join("data.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, Self::path())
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
        self.push_item(ClipKind::Text, text, Source::default());
    }

    /// Adds an entry to the top of the history, moving an identical one if it already exists.
    ///
    /// A known external source replaces the stored one (the latest copy wins); velqit's own
    /// reuse of an entry keeps where it originally came from.
    pub fn push_item(&mut self, kind: ClipKind, text: String, source: Source) {
        let same = |e: &ClipEntry| e.kind == kind && e.text == text;
        if let Some(pos) = self.history.iter().position(same) {
            let mut e = self.history.remove(pos);
            e.time = now();
            e.count = e.count.saturating_add(1);
            if !source.app.is_empty() && (source.app != VELQIT || e.source.is_empty()) {
                e.source = source;
            }
            self.history.insert(0, e);
        } else {
            self.history.insert(0, ClipEntry::new(kind, text, source));
        }
        self.trim_history();
    }

    pub fn is_empty(&self) -> bool {
        self.history.is_empty() && self.snippets.is_empty() && self.notes.is_empty() && self.settings.remaps.is_empty()
    }

    pub fn load_file(path: &Path) -> Result<Data, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let mut d: Data = serde_json::from_slice(&bytes).map_err(|e| format!("読み込めない形式です: {e}"))?;
        d.normalize();
        Ok(d)
    }

    /// Adds items from `other` that are not present yet. Settings are left alone.
    pub fn merge(&mut self, other: Data) {
        for e in other.history {
            if !self.history.iter().any(|x| x.kind == e.kind && x.text == e.text) {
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
        for e in self.history.iter().filter(|e| e.pinned && e.kind == ClipKind::Text) {
            let mut meta = format!("{} / {}", datetime(e.created), e.source.describe());
            if let Some(t) = e.edited {
                meta.push_str(&format!(" / 編集 {}", datetime(t)));
            }
            out.push_str(&format!("\n_{meta}_\n\n{}\n", fence(&e.text)));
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

/// Local `YYYY-MM-DD HH:MM`, or "不明" for 0.
pub fn datetime(t: u64) -> String {
    use chrono::TimeZone;
    match (t, chrono::Local.timestamp_opt(t as i64, 0).single()) {
        (1.., Some(d)) => d.format("%Y-%m-%d %H:%M").to_string(),
        _ => "不明".into(),
    }
}

/// Start of the local day containing `t`.
fn local_midnight(t: u64) -> u64 {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_opt(t as i64, 0)
        .single()
        .and_then(|d| d.date_naive().and_hms_opt(0, 0, 0))
        .and_then(|m| chrono::Local.from_local_datetime(&m).earliest())
        .map_or(t.saturating_sub(86400), |m| m.timestamp().max(0) as u64)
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
        d.push_item(ClipKind::Files, "x".into(), Source::default());
        assert_eq!(d.history.len(), 2);
    }

    #[test]
    fn repeat_copy_counts_and_tracks_source() {
        let mut d = data_with_limit(10);
        d.push_item(ClipKind::Text, "a".into(), Source::new("notepad.exe", "メモ帳"));
        d.history[0].created = 100;
        d.push_item(ClipKind::Text, "a".into(), Source::new(VELQIT, "履歴から"));
        assert_eq!(d.history[0].count, 2);
        assert_eq!(d.history[0].created, 100, "first copy time is kept");
        assert_eq!(d.history[0].source.app, "notepad.exe", "velqit reuse keeps the origin");
        d.push_item(ClipKind::Text, "a".into(), Source::new("chrome.exe", "page"));
        assert_eq!(d.history[0].source.app, "chrome.exe", "a new external copy wins");
        d.push_item(ClipKind::Text, "a".into(), Source::default());
        assert_eq!(d.history[0].source.app, "chrome.exe", "unknown source keeps the old one");
        assert_eq!(d.history[0].count, 4);
    }

    #[test]
    fn edit_keeps_original_and_reverts() {
        let mut e = ClipEntry::new(ClipKind::Text, "abc".into(), Source::default());
        e.edit("abd".into());
        e.edit("abe".into());
        assert_eq!(e.original.as_deref(), Some("abc"));
        assert!(e.edited.is_some());
        e.revert();
        assert_eq!(e.text, "abc");
        assert!(e.edited.is_none() && e.original.is_none());
        e.edit("x".into());
        e.edit("abc".into());
        assert!(e.edited.is_none() && e.original.is_none(), "editing back to the original clears the mark");
    }

    #[test]
    fn filter_matches_metadata() {
        let t = now();
        let mut a = ClipEntry::new(ClipKind::Text, "Hello".into(), Source::new("chrome.exe", "Docs - Chrome"));
        a.time = t;
        let mut b = ClipEntry::new(ClipKind::Files, "C:\\x".into(), Source::default());
        b.time = t - 10 * 86400;
        b.pinned = true;
        let f = |f: ClipFilter| [&a, &b].iter().map(|e| f.matches(e, t)).collect::<Vec<_>>();
        let q = |q: &str| ClipFilter { query: q.into(), ..Default::default() };
        assert_eq!(f(ClipFilter::default()), [true, true]);
        assert_eq!(f(q("docs")), [true, false]);
        assert_eq!(f(q("type:file")), [false, true]);
        assert_eq!(f(q("type:file docs")), [false, false]);
        assert_eq!(f(q("app:chrome")), [true, false]);
        assert_eq!(f(q("APP:Chrome.exe")), [true, false]);
        assert_eq!(f(q("in:week")), [true, false]);
        assert_eq!(f(q("is:pin")), [false, true]);
        assert_eq!(f(q("is:edited")), [false, false]);
        // Unknown tokens are plain text.
        assert_eq!(f(q("type:bogus")), [false, false]);
        let mut u = ClipEntry::new(ClipKind::Text, "https://example.com".into(), Source::default());
        u.time = t;
        let url = q("type:url");
        assert_eq!([&a, &b, &u].map(|e| url.matches(e, t)), [false, false, true]);
        assert_eq!(toggle_token("foo", "type:url", Some("type:")), "foo type:url");
        assert_eq!(toggle_token("foo type:url", "type:mail", Some("type:")), "foo type:mail");
        assert_eq!(toggle_token("foo TYPE:URL", "type:url", Some("type:")), "foo");
        assert_eq!(toggle_token("is:pin", "is:edited", None), "is:pin is:edited");
        let all: Vec<String> = ["type:url", "type:mail", "app:chrome.exe", "in:today", "is:pin"].map(String::from).into();
        assert_eq!(suggestions("foo ty", &all), [0, 1]);
        assert_eq!(suggestions("type:u", &all), [0]);
        assert_eq!(suggestions("type:url", &all), Vec::<usize>::new());
        assert_eq!(suggestions("APP:", &all), [2]);
        assert_eq!(suggestions("foo ", &all), Vec::<usize>::new());
        assert_eq!(suggestions("t", &all), Vec::<usize>::new());
        assert_eq!(suggestions("hello", &all), Vec::<usize>::new());
        assert_eq!(complete("foo type:u", "type:url"), "foo type:url ");
        assert_eq!(complete("ty", "type:url"), "type:url ");
    }

    #[test]
    fn old_data_loads_and_normalizes() {
        let json = r#"{"history":[{"text":"a","time":50}],"snippets":[{"name":"n","body":"b"}]}"#;
        let mut d: Data = serde_json::from_str(json).unwrap();
        d.normalize();
        assert_eq!(d.history[0].created, 50);
        assert_eq!(d.history[0].count, 1);
        assert!(d.history[0].source.is_empty());
        assert_eq!(d.snippets[0].uses, 0);
    }

    #[test]
    fn today_starts_at_local_midnight() {
        let t = now();
        let m = Period::Today.since(t);
        assert!(m <= t && t - m < 86400 + 3600);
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
            d.notes.push(Note { id, title: String::new(), body: String::new(), created: old, updated: old, pinned, source: Source::default() });
        }
        assert!(d.expire_notes());
        assert_eq!(d.notes.len(), 1);
        assert!(d.notes[0].pinned);
    }

    #[test]
    fn merge_skips_existing() {
        let mut a = Data::default();
        let snip = |n: &str, b: &str| Snippet::new(n.into(), b.into(), Source::default());
        a.snippets.push(snip("s", "b"));
        a.push_clip("x".into());
        let mut b = Data::default();
        b.snippets.push(snip("s", "b"));
        b.snippets.push(snip("t", "c"));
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
