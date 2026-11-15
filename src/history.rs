//! Clipboard history, stored in SQLite (`history.db` next to `data.json`).
//!
//! Every change is written immediately (no full-file rewrite), so the history can grow large.
//! Entries are ordered by `seq`, which is bumped whenever an entry is copied again; pinned
//! entries are listed first. Only the UI thread uses the connection.

use crate::model::{self, ClipEntry, ClipKind, Source, VELQIT};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::path::{Path, PathBuf};

/// Row id of an entry in the database.
pub type ClipId = i64;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS clips (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    seq      INTEGER NOT NULL,
    kind     INTEGER NOT NULL,
    hash     INTEGER NOT NULL,
    text     TEXT    NOT NULL,
    time     INTEGER NOT NULL,
    created  INTEGER NOT NULL,
    count    INTEGER NOT NULL,
    pinned   INTEGER NOT NULL DEFAULT 0,
    app      TEXT    NOT NULL DEFAULT '',
    title    TEXT    NOT NULL DEFAULT '',
    edited   INTEGER,
    original TEXT
);
CREATE INDEX IF NOT EXISTS clips_hash ON clips(hash);
CREATE INDEX IF NOT EXISTS clips_order ON clips(pinned, seq);
";

/// Columns read into a [`ClipEntry`], in the order [`entry`] expects.
const COLS: &str = "id, kind, text, time, created, count, pinned, app, title, edited, original";
/// Like [`COLS`] but without `original`, which list scans never need.
const LIST_COLS: &str = "id, kind, text, time, created, count, pinned, app, title, edited, NULL";

pub struct History {
    conn: Connection,
    /// False for the in-memory fallback used when the file could not be opened.
    persistent: bool,
}

/// What [`History::open_default`] found.
pub struct Opened {
    pub history: History,
    /// A problem the user should hear about (shown in the status bar).
    pub warning: Option<String>,
}

fn kind_code(k: ClipKind) -> i64 {
    match k {
        ClipKind::Text => 0,
        ClipKind::Files => 1,
    }
}

fn kind_from(code: i64) -> ClipKind {
    match code {
        1 => ClipKind::Files,
        _ => ClipKind::Text,
    }
}

/// FNV-1a over the kind and the text: a stable key for finding duplicates through an index.
fn key_hash(kind: ClipKind, text: &str) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in std::iter::once(kind_code(kind) as u8).chain(text.bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h as i64
}

fn entry(r: &Row) -> rusqlite::Result<ClipEntry> {
    Ok(ClipEntry {
        id: r.get(0)?,
        kind: kind_from(r.get(1)?),
        text: r.get(2)?,
        time: r.get::<_, i64>(3)? as u64,
        created: r.get::<_, i64>(4)? as u64,
        count: r.get::<_, i64>(5)?.clamp(1, u32::MAX as i64) as u32,
        pinned: r.get(6)?,
        source: Source::new(r.get::<_, String>(7)?, r.get::<_, String>(8)?),
        edited: r.get::<_, Option<i64>>(9)?.map(|t| t as u64),
        original: r.get(10)?,
    })
}

fn is_corrupt(e: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    matches!(e.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase))
}

impl History {
    pub fn path() -> PathBuf {
        model::Data::dir().join("history.db")
    }

    /// Opens (or creates) `history.db`. A corrupt file is moved aside and a new one started; if
    /// the file cannot be used at all, the history lives in memory for this run.
    pub fn open_default() -> Opened {
        let path = Self::path();
        let memory = |warning: String| Opened { history: Self::in_memory(), warning: Some(warning) };
        match Self::open(&path) {
            Ok(history) => Opened { history, warning: None },
            Err(e) if is_corrupt(&e) => {
                let broken = path.with_file_name(format!("history-broken-{}.db", model::stamp(model::now())));
                if let Err(re) = std::fs::rename(&path, &broken) {
                    return memory(format!("history.db が壊れていて退避もできませんでした（{e} / {re}）。この起動中の履歴は保存されません"));
                }
                // The journal belongs to the broken file; keep it with it.
                for ext in ["-wal", "-shm"] {
                    let mut from = path.as_os_str().to_owned();
                    from.push(ext);
                    let mut to = broken.as_os_str().to_owned();
                    to.push(ext);
                    let _ = std::fs::rename(from, to);
                }
                match Self::open(&path) {
                    Ok(history) => Opened {
                        history,
                        warning: Some(format!("history.db が壊れていたため {} に退避し、空の履歴で開始しました（{e}）", broken.display())),
                    },
                    Err(e) => memory(format!("履歴を開けませんでした（{e}）。この起動中の履歴は保存されません")),
                }
            }
            Err(e) => memory(format!("history.db を開けませんでした（{e}）。この起動中の履歴は保存されません")),
        }
    }

    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        // WAL: each change is a small append instead of rewriting pages in place.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn, true)
    }

    pub fn in_memory() -> Self {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        Self::init(conn, false).expect("in-memory schema")
    }

    fn init(conn: Connection, persistent: bool) -> rusqlite::Result<Self> {
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn, persistent })
    }

    /// False when the history only lives in memory for this run.
    pub fn is_persistent(&self) -> bool {
        self.persistent
    }

    pub fn len(&self) -> rusqlite::Result<usize> {
        self.conn.query_row("SELECT count(*) FROM clips", [], |r| r.get::<_, i64>(0)).map(|n| n as usize)
    }

    pub fn get(&self, id: ClipId) -> rusqlite::Result<Option<ClipEntry>> {
        self.conn.query_row(&format!("SELECT {COLS} FROM clips WHERE id = ?1"), [id], entry).optional()
    }

    fn next_seq(&self) -> rusqlite::Result<i64> {
        self.conn.query_row("SELECT coalesce(max(seq), 0) + 1 FROM clips", [], |r| r.get(0))
    }

    fn find(&self, kind: ClipKind, text: &str) -> rusqlite::Result<Option<ClipEntry>> {
        self.conn
            .query_row(
                &format!("SELECT {COLS} FROM clips WHERE hash = ?1 AND kind = ?2 AND text = ?3"),
                params![key_hash(kind, text), kind_code(kind), text],
                entry,
            )
            .optional()
    }

    fn insert(&self, e: &ClipEntry, seq: i64) -> rusqlite::Result<ClipId> {
        self.conn.execute(
            "INSERT INTO clips (seq, kind, hash, text, time, created, count, pinned, app, title, edited, original)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                seq,
                kind_code(e.kind),
                key_hash(e.kind, &e.text),
                e.text,
                e.time as i64,
                e.created as i64,
                e.count as i64,
                e.pinned,
                e.source.app,
                e.source.title,
                e.edited.map(|t| t as i64),
                e.original,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Adds an entry to the top of the history, moving an identical one if it already exists,
    /// then trims to `limit` unpinned entries. Returns the entry's id.
    ///
    /// A known external source replaces the stored one (the latest copy wins); velqit's own
    /// reuse of an entry keeps where it originally came from.
    pub fn push(&self, kind: ClipKind, text: String, source: Source, limit: usize) -> rusqlite::Result<ClipId> {
        let tx = self.conn.unchecked_transaction()?;
        let seq = self.next_seq()?;
        let id = match self.find(kind, &text)? {
            Some(mut e) => {
                e.count = e.count.saturating_add(1);
                if !source.app.is_empty() && (source.app != VELQIT || e.source.is_empty()) {
                    e.source = source;
                }
                self.conn.execute(
                    "UPDATE clips SET seq = ?2, time = ?3, count = ?4, app = ?5, title = ?6 WHERE id = ?1",
                    params![e.id, seq, model::now() as i64, e.count as i64, e.source.app, e.source.title],
                )?;
                e.id
            }
            None => self.insert(&ClipEntry::new(kind, text, source), seq)?,
        };
        self.trim(limit)?;
        tx.commit()?;
        Ok(id)
    }

    /// Writes back the editable fields of an entry read with [`get`](Self::get).
    pub fn update(&self, e: &ClipEntry) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE clips SET text = ?2, hash = ?3, pinned = ?4, edited = ?5, original = ?6 WHERE id = ?1",
            params![e.id, e.text, key_hash(e.kind, &e.text), e.pinned, e.edited.map(|t| t as i64), e.original],
        )?;
        Ok(())
    }

    pub fn set_pinned(&self, id: ClipId, pinned: bool) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE clips SET pinned = ?2 WHERE id = ?1", params![id, pinned])?;
        Ok(())
    }

    pub fn delete(&self, id: ClipId) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM clips WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn clear_unpinned(&self) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM clips WHERE pinned = 0", [])?;
        Ok(())
    }

    /// Keeps the newest `limit` (at least 1) unpinned entries; pinned ones always stay.
    pub fn trim(&self, limit: usize) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM clips WHERE pinned = 0 AND id NOT IN (SELECT id FROM clips WHERE pinned = 0 ORDER BY seq DESC LIMIT ?1)",
            [limit.max(1) as i64],
        )?;
        Ok(())
    }

    /// Calls `f` on every entry, pinned first, then newest first, until it returns false.
    /// `original` is not read (always `None`).
    pub fn scan(&self, mut f: impl FnMut(ClipEntry) -> bool) -> rusqlite::Result<()> {
        let mut st = self.conn.prepare(&format!("SELECT {LIST_COLS} FROM clips ORDER BY pinned DESC, seq DESC"))?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            if !f(entry(r)?) {
                break;
            }
        }
        Ok(())
    }

    /// Every entry, newest first (pinned or not), for export and backups.
    pub fn all(&self) -> rusqlite::Result<Vec<ClipEntry>> {
        let mut st = self.conn.prepare(&format!("SELECT {COLS} FROM clips ORDER BY seq DESC"))?;
        st.query_map([], entry)?.collect()
    }

    /// Source apps with their entry counts, most frequent first.
    pub fn top_apps(&self, n: usize) -> rusqlite::Result<Vec<(String, usize)>> {
        let mut st = self.conn.prepare("SELECT app, count(*) AS c FROM clips WHERE app <> '' GROUP BY app ORDER BY c DESC, app LIMIT ?1")?;
        st.query_map([n as i64], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?.collect()
    }

    /// Adds entries that are not present yet (same kind and text), placed by their copy time
    /// among the existing ones, then trims to `limit`. `entries` are newest first.
    pub fn merge(&self, mut entries: Vec<ClipEntry>, limit: usize) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        // Oldest first, keeping the given order among equal times, so later ids are newer.
        entries.reverse();
        entries.sort_by_key(|e| e.time);
        let mut added = false;
        for e in entries {
            if self.find(e.kind, &e.text)?.is_none() {
                self.insert(&e, 0)?;
                added = true;
            }
        }
        if added {
            // Renumber everything by copy time; existing entries keep their relative order.
            self.conn.execute(
                "UPDATE clips SET seq = o.rn FROM (SELECT id, row_number() OVER (ORDER BY time, seq, id) AS rn FROM clips) AS o WHERE o.id = clips.id",
                [],
            )?;
        }
        self.trim(limit)?;
        tx.commit()
    }

    /// Replaces the whole history (restoring a backup). `entries` are newest first.
    pub fn replace(&self, entries: Vec<ClipEntry>, limit: usize) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.conn.execute("DELETE FROM clips", [])?;
        let n = entries.len() as i64;
        for (i, e) in entries.iter().enumerate() {
            self.insert(e, n - i as i64)?;
        }
        self.trim(limit)?;
        tx.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(h: &History) -> Vec<String> {
        let mut v = Vec::new();
        h.scan(|e| {
            v.push(e.text);
            true
        })
        .unwrap();
        v
    }

    fn push(h: &History, t: &str) -> ClipId {
        h.push(ClipKind::Text, t.into(), Source::default(), 10).unwrap()
    }

    #[test]
    fn duplicate_moves_to_top() {
        let h = History::in_memory();
        let a = push(&h, "a");
        push(&h, "b");
        assert_eq!(push(&h, "a"), a, "the same entry is reused");
        assert_eq!(texts(&h), ["a", "b"]);
    }

    #[test]
    fn same_text_different_kind_is_distinct() {
        let h = History::in_memory();
        push(&h, "x");
        h.push(ClipKind::Files, "x".into(), Source::default(), 10).unwrap();
        assert_eq!(h.len().unwrap(), 2);
    }

    #[test]
    fn repeat_copy_counts_and_tracks_source() {
        let h = History::in_memory();
        let id = h.push(ClipKind::Text, "a".into(), Source::new("notepad.exe", "メモ帳"), 10).unwrap();
        h.conn.execute("UPDATE clips SET created = 100", []).unwrap();
        h.push(ClipKind::Text, "a".into(), Source::new(VELQIT, "履歴から"), 10).unwrap();
        let e = h.get(id).unwrap().unwrap();
        assert_eq!(e.count, 2);
        assert_eq!(e.created, 100, "first copy time is kept");
        assert_eq!(e.source.app, "notepad.exe", "velqit reuse keeps the origin");
        h.push(ClipKind::Text, "a".into(), Source::new("chrome.exe", "page"), 10).unwrap();
        assert_eq!(h.get(id).unwrap().unwrap().source.app, "chrome.exe", "a new external copy wins");
        h.push(ClipKind::Text, "a".into(), Source::default(), 10).unwrap();
        let e = h.get(id).unwrap().unwrap();
        assert_eq!(e.source.app, "chrome.exe", "unknown source keeps the old one");
        assert_eq!(e.count, 4);
    }

    #[test]
    fn limit_keeps_pinned() {
        let h = History::in_memory();
        let old = push(&h, "old");
        h.set_pinned(old, true).unwrap();
        for t in ["1", "2", "3"] {
            h.push(ClipKind::Text, t.into(), Source::default(), 2).unwrap();
        }
        assert_eq!(texts(&h), ["old", "3", "2"]);
        h.trim(1).unwrap();
        assert_eq!(texts(&h), ["old", "3"]);
        h.clear_unpinned().unwrap();
        assert_eq!(texts(&h), ["old"]);
    }

    #[test]
    fn edit_is_stored_and_found_by_new_text() {
        let h = History::in_memory();
        let id = push(&h, "abc");
        let mut e = h.get(id).unwrap().unwrap();
        e.edit("xyz".into());
        h.update(&e).unwrap();
        let e = h.get(id).unwrap().unwrap();
        assert_eq!((e.text.as_str(), e.original.as_deref()), ("xyz", Some("abc")));
        assert!(e.edited.is_some());
        assert_eq!(push(&h, "xyz"), id, "the edited text is the dedupe key");
        h.delete(id).unwrap();
        assert!(h.get(id).unwrap().is_none());
        assert_ne!(push(&h, "next"), id, "ids are never reused (an open edit must not land on another entry)");
    }

    #[test]
    fn merge_skips_existing_and_orders_by_time() {
        let h = History::in_memory();
        let entry = |t: &str, time| {
            let mut e = ClipEntry::new(ClipKind::Text, t.into(), Source::default());
            e.time = time;
            e
        };
        h.replace(vec![entry("new", 300), entry("mid", 200)], 10).unwrap();
        // Equal times keep the given (newest first) order.
        h.merge(vec![entry("tie2", 50), entry("tie1", 50)], 10).unwrap();
        assert_eq!(texts(&h), ["new", "mid", "tie2", "tie1"]);
        h.conn.execute("DELETE FROM clips WHERE time = 50", []).unwrap();
        h.merge(vec![entry("mid", 999), entry("newest", 400), entry("oldest", 100), entry("between", 250)], 10).unwrap();
        assert_eq!(texts(&h), ["newest", "new", "between", "mid", "oldest"]);
        let all: Vec<_> = h.all().unwrap().into_iter().map(|e| e.text).collect();
        assert_eq!(all, ["newest", "new", "between", "mid", "oldest"]);
    }

    #[test]
    fn top_apps_counts() {
        let h = History::in_memory();
        for (t, app) in [("a", "x.exe"), ("b", "y.exe"), ("c", "y.exe"), ("d", "")] {
            h.push(ClipKind::Text, t.into(), Source::new(app, ""), 10).unwrap();
        }
        assert_eq!(h.top_apps(5).unwrap(), [("y.exe".to_string(), 2), ("x.exe".to_string(), 1)]);
    }

    #[test]
    fn file_roundtrip_and_corrupt_detection() {
        let dir = std::env::temp_dir().join(format!("velqit-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("history.db");
        {
            let h = History::open(&path).unwrap();
            assert!(h.is_persistent());
            push(&h, "kept");
        }
        assert_eq!(texts(&History::open(&path).unwrap()), ["kept"]);
        let junk = dir.join("junk.db");
        std::fs::write(&junk, vec![b'x'; 4096]).unwrap();
        let e = History::open(&junk).err().expect("junk must not open");
        assert!(is_corrupt(&e), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
