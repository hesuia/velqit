//! Persistent data: snippets, notes and settings (the clipboard history is in [`crate::history`]).
//!
//! Each part has its own file in [`Data::dir`] so that the shareable ones can be synced between
//! machines (git, chezmoi, ...) independently: `settings.json`, `snippets.json` and `notes.json`
//! can be shared; `local.json` (machine-specific settings) and `history.db` cannot.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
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
    /// Row id in the history database (0 for an entry that is not stored there).
    #[serde(skip)]
    pub id: i64,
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
        Self { id: 0, text, time: t, pinned: false, kind, created: t, count: 1, source, edited: None, original: None }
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
    pub(crate) fn from_token(v: &str) -> Option<Self> {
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
    pub(crate) fn matches(self, e: &ClipEntry) -> bool {
        match self {
            TypeSel::Kind(k) => e.kind == k,
            TypeSel::Content(c) => e.kind == ClipKind::Text && c.detect(&e.text),
        }
    }

    /// The value of a `type:` search token.
    pub(crate) fn from_token(v: &str) -> Option<Self> {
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
/// further, see [`crate::search`].
#[derive(Clone, Default, PartialEq, Debug)]
pub struct ClipFilter {
    /// Matched case-insensitively against the text and the source window title.
    pub query: String,
}

impl ClipFilter {
    /// Parses the query once and returns a predicate for the entries to show.
    pub fn matcher(&self, now: u64) -> impl Fn(&ClipEntry) -> bool {
        let p = crate::search::Parsed::new(&self.query);
        let since = p.period.since(now);
        move |e| {
            if p.ty.is_some_and(|t| !t.matches(e))
                || p.app.as_ref().is_some_and(|a| !e.source.app.to_lowercase().contains(a.as_str()))
                || e.time < since
                || (p.pinned && !e.pinned)
                || (p.edited && e.edited.is_none())
            {
                return false;
            }
            p.text.is_empty() || e.text.to_lowercase().contains(&p.text) || e.source.title.to_lowercase().contains(&p.text)
        }
    }

    /// The part of the query SQL can check, to narrow what [`matcher`](Self::matcher) has to look at.
    pub fn sql(&self, now: u64) -> crate::history::Query {
        let p = crate::search::Parsed::new(&self.query);
        let chars = p.text.chars().count();
        let indexed = chars == 0 || chars >= crate::history::FTS_MIN_CHARS;
        crate::history::Query {
            kind: match p.ty {
                Some(TypeSel::Kind(k)) => Some(k),
                Some(TypeSel::Content(_)) => Some(ClipKind::Text),
                None => None,
            },
            app: p.app,
            since: p.period.since(now),
            pinned: p.pinned,
            edited: p.edited,
            exact: indexed && !matches!(p.ty, Some(TypeSel::Content(_))),
            text: if indexed { p.text } else { String::new() },
        }
    }

    #[cfg(test)]
    pub fn matches(&self, e: &ClipEntry, now: u64) -> bool {
        self.matcher(now)(e)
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
        Self { clipboard: "Ctrl+Alt+V".into(), snippets: "Ctrl+Alt+S".into(), new_note: "Ctrl+Alt+N".into() }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Unpinned history entries kept (0 = no limit).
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
    /// Hide the main window when another application gets the focus.
    pub hide_on_blur: bool,
}

/// Renderer names accepted by `Settings::renderer` (first is the default).
pub const RENDERERS: [&str; 2] = ["software", "femtovg"];

impl Default for Settings {
    fn default() -> Self {
        Self {
            history_limit: 0,
            paste_after_select: true,
            note_expire_days: 0,
            hotkeys: Hotkeys::default(),
            remaps: Vec::new(),
            record_files: true,
            excluded_apps: Vec::new(),
            hide_on_blur: false,
        }
    }
}

/// Settings that only make sense on this machine (`local.json`), kept apart from [`Settings`] so
/// that `settings.json` can be shared. Not part of backups or exports.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalSettings {
    /// Slint renderer, applied at startup: one of `RENDERERS`.
    pub renderer: String,
    /// Write a backup of the data at most once a day.
    pub auto_backup: bool,
    /// Number of backup generations to keep.
    pub backup_keep: usize,
}

impl Default for LocalSettings {
    fn default() -> Self {
        Self { renderer: RENDERERS[0].into(), auto_backup: true, backup_keep: 7 }
    }
}

/// `local.json` as read: the settings plus history kept there when the history database is unavailable.
#[derive(Default, Deserialize)]
#[serde(default)]
struct LocalIn {
    #[serde(flatten)]
    local: LocalSettings,
    history: Vec<ClipEntry>,
}

/// `local.json` as written (see [`LocalIn`]).
#[derive(Serialize)]
struct LocalOut<'a> {
    #[serde(flatten)]
    local: &'a LocalSettings,
    #[serde(skip_serializing_if = "<[ClipEntry]>::is_empty")]
    history: &'a [ClipEntry],
}

const SETTINGS_FILE: &str = "settings.json";
const LOCAL_FILE: &str = "local.json";
const SNIPPETS_FILE: &str = "snippets.json";
const NOTES_FILE: &str = "notes.json";

/// What [`Data::load`] found.
pub struct Loaded {
    pub data: Data,
    /// A problem the user should hear about (shown in the status bar).
    pub warning: Option<String>,
    /// False when a data file exists but could not be read or moved aside, so saving would overwrite it.
    pub writable: bool,
}

/// Writes `bytes` to a temporary file next to `path`, flushes it to disk and renames it over
/// `path`, so a crash leaves either the old or the new file, never a truncated one.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(tmp, path)
}

/// Reads `dir/name`. A missing file gives the default; a broken one is moved aside first. Problems
/// go to `warnings`, and `writable` is cleared when saving would destroy a file still there.
fn load_part<T: DeserializeOwned + Default>(dir: &Path, name: &str, warnings: &mut Vec<String>, writable: &mut bool) -> T {
    let path = dir.join(name);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        // The file is there but unreadable (locked, no permission, ...): saving would destroy it.
        Err(e) => {
            warnings.push(format!("{name} を読み込めませんでした（{e}）。上書きしないよう保存を止めています"));
            *writable = false;
            return T::default();
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            let broken = dir.join(format!("{}-broken-{}.json", name.trim_end_matches(".json"), stamp(now())));
            match std::fs::rename(&path, &broken) {
                Ok(()) => warnings.push(format!("{name} が壊れていたため {} に退避し、空の状態で開始しました（{e}）", broken.display())),
                Err(re) => {
                    warnings.push(format!("{name} が壊れていて退避もできませんでした（{e} / {re}）。上書きしないよう保存を止めています"));
                    *writable = false;
                }
            }
            T::default()
        }
    }
}

/// Writes `value` as pretty JSON to `dir/name`, unless the file already holds exactly that: an
/// unchanged file keeps its timestamp, which keeps git / chezmoi quiet.
fn write_part(dir: &Path, name: &str, value: &impl Serialize) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    let path = dir.join(name);
    if std::fs::read(&path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    write_atomic(&path, &bytes)
}

/// Everything velqit keeps outside the history database. Deserializing it reads the combined
/// format of backups and exports (see [`Data::to_json`]).
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Data {
    pub settings: Settings,
    /// Machine-specific settings; never taken from a backup or export.
    #[serde(skip)]
    pub local: LocalSettings,
    /// Clipboard history as found in a file (backups, exports). The running app keeps the history
    /// in [`crate::history::History`]; this is moved there at startup and on import, and is empty
    /// otherwise (it stays here, saved in `local.json`, only when the database is unavailable).
    pub history: Vec<ClipEntry>,
    pub snippets: Vec<Snippet>,
    pub notes: Vec<Note>,
}

impl Data {
    pub fn dir() -> PathBuf {
        directories::ProjectDirs::from("", "", "velqit").map(|d| d.data_dir().to_path_buf()).unwrap_or_else(|| PathBuf::from("."))
    }

    /// Reads the data files. Missing files give defaults; broken ones are moved aside first.
    pub fn load() -> Loaded {
        Self::load_from(&Self::dir())
    }

    fn load_from(dir: &Path) -> Loaded {
        let (mut warnings, mut writable) = (Vec::new(), true);
        let settings = load_part(dir, SETTINGS_FILE, &mut warnings, &mut writable);
        let LocalIn { local, history } = load_part(dir, LOCAL_FILE, &mut warnings, &mut writable);
        let snippets = load_part(dir, SNIPPETS_FILE, &mut warnings, &mut writable);
        let notes = load_part(dir, NOTES_FILE, &mut warnings, &mut writable);
        let mut data = Data { settings, local, history, snippets, notes };
        data.normalize();
        Loaded { data, warning: (!warnings.is_empty()).then(|| warnings.join(" / ")), writable }
    }

    /// Parses saved data. Rejects JSON that has none of the known sections, so that importing an
    /// unrelated file cannot replace everything with empty data.
    fn parse(bytes: &[u8]) -> Result<Data, String> {
        let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if !v.as_object().is_some_and(|o| ["settings", "history", "snippets", "notes"].iter().any(|k| o.contains_key(*k))) {
            return Err("velqit のデータではありません".into());
        }
        let mut d: Data = serde_json::from_value(v).map_err(|e| e.to_string())?;
        d.normalize();
        Ok(d)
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

    /// Writes each data file that changed.
    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::dir())
    }

    fn save_to(&self, dir: &Path) -> std::io::Result<()> {
        write_part(dir, SETTINGS_FILE, &self.settings)?;
        write_part(dir, LOCAL_FILE, &LocalOut { local: &self.local, history: &self.history })?;
        write_part(dir, SNIPPETS_FILE, &self.snippets)?;
        write_part(dir, NOTES_FILE, &self.notes)
    }

    pub fn backups_dir() -> PathBuf {
        Self::dir().join("backups")
    }

    pub fn export_dir() -> PathBuf {
        Self::dir().join("export")
    }

    /// No snippets, notes or remaps (the history is checked separately).
    pub fn is_empty(&self) -> bool {
        self.snippets.is_empty() && self.notes.is_empty() && self.settings.remaps.is_empty()
    }

    pub fn load_file(path: &Path) -> Result<Data, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        Self::parse(&bytes).map_err(|e| format!("読み込めない形式です: {e}"))
    }

    /// Adds snippets and notes from `other` that are not present yet. Settings are left alone;
    /// the caller merges `other.history` into the history database.
    pub fn merge(&mut self, other: Data) {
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

    /// Everything as JSON, with `history` (from the database) in place of `self.history`.
    pub fn to_json(&self, history: &[ClipEntry]) -> serde_json::Result<Vec<u8>> {
        #[derive(Serialize)]
        struct Full<'a> {
            settings: &'a Settings,
            history: &'a [ClipEntry],
            snippets: &'a [Snippet],
            notes: &'a [Note],
        }
        serde_json::to_vec_pretty(&Full { settings: &self.settings, history, snippets: &self.snippets, notes: &self.notes })
    }

    /// Writes snippets, notes and pinned text `history` as Markdown.
    pub fn to_markdown(&self, history: &[ClipEntry]) -> String {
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
        for e in history.iter().filter(|e| e.pinned && e.kind == ClipKind::Text) {
            let mut meta = format!("{} / {}", datetime(e.created), e.source.describe());
            if let Some(t) = e.edited {
                meta.push_str(&format!(" / 編集 {}", datetime(t)));
            }
            out.push_str(&format!("\n_{meta}_\n\n{}\n", fence(&e.text)));
        }
        out
    }

    /// Writes a timestamped copy of the data (with `history`) into `dir` and prunes old generations.
    pub fn backup_to(&self, history: &[ClipEntry], dir: &Path, keep: usize) -> std::io::Result<PathBuf> {
        let path = dir.join(format!("data-{}.json", stamp(now())));
        write_atomic(&path, &self.to_json(history)?)?;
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
                time: f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()),
                path: f.path(),
            })
            .collect();
        v.sort_by(|a, b| b.path.cmp(&a.path));
        v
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
    ago_from(t, now())
}

/// Like [`ago`], relative to `now` (taken once when formatting many rows).
pub fn ago_from(t: u64, now: u64) -> String {
    let d = now.saturating_sub(t);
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

    #[test]
    fn save_splits_files_and_loads_back() {
        let dir = std::env::temp_dir().join(format!("velqit-test-{}-{}", std::process::id(), now()));
        let mut d = Data::default();
        d.settings.hide_on_blur = true;
        d.local.renderer = "femtovg".into();
        d.snippets.push(Snippet { name: "s".into(), body: "b".into(), ..Default::default() });
        d.notes.push(Note { id: 1, title: "t".into(), body: String::new(), created: 0, updated: 0, pinned: false, source: Source::default() });
        d.save_to(&dir).unwrap();
        let settings = std::fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        assert!(!settings.contains("renderer"), "machine-specific settings stay out of settings.json");
        assert!(!std::fs::read_to_string(dir.join(LOCAL_FILE)).unwrap().contains("history"));
        let modified = |f| std::fs::metadata(dir.join(f)).unwrap().modified().unwrap();
        let before = modified(NOTES_FILE);
        std::thread::sleep(std::time::Duration::from_millis(20));
        d.save_to(&dir).unwrap();
        assert_eq!(modified(NOTES_FILE), before, "an unchanged file is not rewritten");

        std::fs::write(dir.join(NOTES_FILE), "<<<<<<< conflict").unwrap();
        let l = Data::load_from(&dir);
        assert!(l.writable && l.warning.is_some_and(|w| w.contains(NOTES_FILE)));
        assert!(l.data.settings.hide_on_blur && l.data.local.renderer == "femtovg");
        assert_eq!(l.data.snippets.len(), 1);
        assert!(l.data.notes.is_empty() && !dir.join(NOTES_FILE).exists(), "a broken file is moved aside");
        std::fs::remove_dir_all(&dir).unwrap();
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
        let q = |q: &str| ClipFilter { query: q.into() };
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
        let mut b = Data::default();
        b.snippets.push(snip("s", "b"));
        b.snippets.push(snip("t", "c"));
        a.merge(b);
        assert_eq!(a.snippets.len(), 2);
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
        Data::default().backup_to(&[], &dir, 2).unwrap();
        let names: Vec<_> = Data::list_backups(&dir).iter().map(|b| b.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 2);
        assert!(!names.contains(&"data-20260101-000000.json".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_rejects_foreign_json() {
        assert!(Data::parse(b"{}").is_err());
        assert!(Data::parse(b"[1, 2]").is_err());
        assert!(Data::parse(b"{\"notes\": [}").is_err());
        assert!(Data::parse(b"{\"history\": \"x\"}").is_err());
        let d = Data::parse(br#"{"notes": [], "history": [{"text": "a", "time": 5}]}"#).unwrap();
        // normalize() ran: the creation time is filled in.
        assert_eq!(d.history[0].created, 5);
    }

    #[test]
    fn write_atomic_replaces_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!("velqit-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("data.json");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
