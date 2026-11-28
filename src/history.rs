//! Clipboard history, stored in SQLite (`history.db` next to the other data files).
//!
//! Every change is written immediately (no full-file rewrite), so the history can grow large.
//! Entries are ordered by `seq`, which is bumped whenever an entry is copied again; pinned
//! entries are listed first. Only the UI thread uses the connection.

use crate::model::{self, ClipEntry, ClipKind, Source, VELQIT};
use crate::time;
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

/// Full-text index over the text and the source window title. Trigrams match any substring of
/// three or more characters, case-insensitively, which suits Japanese text without word breaks.
/// It holds no copy of the text (`content='clips'`); triggers keep it in step with `clips`.
const FTS_SCHEMA: &str = "
CREATE VIRTUAL TABLE clips_fts USING fts5(text, title, content='clips', content_rowid='id', tokenize='trigram');
CREATE TRIGGER clips_fts_ai AFTER INSERT ON clips BEGIN
    INSERT INTO clips_fts(rowid, text, title) VALUES (new.id, new.text, new.title);
END;
CREATE TRIGGER clips_fts_ad AFTER DELETE ON clips BEGIN
    INSERT INTO clips_fts(clips_fts, rowid, text, title) VALUES ('delete', old.id, old.text, old.title);
END;
CREATE TRIGGER clips_fts_au AFTER UPDATE OF text, title ON clips BEGIN
    INSERT INTO clips_fts(clips_fts, rowid, text, title) VALUES ('delete', old.id, old.text, old.title);
    INSERT INTO clips_fts(rowid, text, title) VALUES (new.id, new.text, new.title);
END;
INSERT INTO clips_fts(clips_fts) VALUES ('rebuild');
";

/// Shortest free text the trigram index can look up.
pub const FTS_MIN_CHARS: usize = 3;

/// Conditions for [`History::search`] that SQL can check. The caller's matcher still decides each row.
#[derive(Default, Debug, PartialEq)]
pub struct Query {
    pub kind: Option<ClipKind>,
    /// Lower-case part of the source executable name.
    pub app: Option<String>,
    /// Earliest last-copy time.
    pub since: u64,
    pub pinned: bool,
    pub edited: bool,
    /// Lower-case free text found through the index (empty, or at least [`FTS_MIN_CHARS`] characters).
    pub text: String,
    /// The conditions above decide a match exactly, so entries can be counted in SQL and only
    /// the listed ones read. False when the matcher checks more (a detected content type, or
    /// free text too short for the index): then every candidate is read.
    pub exact: bool,
}

/// A search result: the first entries (pinned first, then newest first) and how many match in all.
pub struct Found {
    pub entries: Vec<ClipEntry>,
    pub matched: usize,
}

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
                let broken = path.with_file_name(format!("history-broken-{}.db", time::stamp(time::now())));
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
        let has_fts: bool = conn.query_row("SELECT count(*) > 0 FROM sqlite_master WHERE name = 'clips_fts'", [], |r| r.get(0))?;
        if !has_fts {
            // Created once, then filled from the entries already there.
            conn.execute_batch(&format!("BEGIN; {FTS_SCHEMA} COMMIT;"))?;
        }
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
                    params![e.id, seq, time::now() as i64, e.count as i64, e.source.app, e.source.title],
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

    /// Keeps the newest `limit` unpinned entries (0 = no limit); pinned ones always stay.
    pub fn trim(&self, limit: usize) -> rusqlite::Result<()> {
        if limit == 0 {
            return Ok(());
        }
        self.conn
            .execute("DELETE FROM clips WHERE pinned = 0 AND id NOT IN (SELECT id FROM clips WHERE pinned = 0 ORDER BY seq DESC LIMIT ?1)", [limit as i64])?;
        Ok(())
    }

    /// Entries meeting `q` and `keep`, pinned first, then newest first: at most `limit` of them,
    /// plus the number of all matches. Listed entries have no `original` (always `None`).
    pub fn search(&self, q: &Query, keep: impl Fn(&ClipEntry) -> bool, limit: usize) -> rusqlite::Result<Found> {
        use rusqlite::types::Value;
        let mut cond = vec!["1".to_string()];
        let mut args: Vec<Value> = Vec::new();
        let mut arg = |c: &str, v: Value| {
            args.push(v);
            cond.push(c.replace('?', &format!("?{}", args.len())));
        };
        if let Some(k) = q.kind {
            arg("kind = ?", Value::Integer(kind_code(k)));
        }
        if let Some(a) = &q.app {
            arg("instr(lower(app), ?) > 0", Value::Text(a.clone()));
        }
        if q.since > 0 {
            arg("time >= ?", Value::Integer(q.since as i64));
        }
        if !q.text.is_empty() {
            // One quoted phrase: trigram phrases match the text as a substring.
            arg("id IN (SELECT rowid FROM clips_fts WHERE clips_fts MATCH ?)", Value::Text(format!("\"{}\"", q.text.replace('"', "\"\""))));
        }
        if q.pinned {
            cond.push("pinned = 1".into());
        }
        if q.edited {
            cond.push("edited IS NOT NULL".into());
        }
        let cond = cond.join(" AND ");
        let params = rusqlite::params_from_iter(args.iter());
        let list = format!("SELECT {LIST_COLS} FROM clips WHERE {cond} ORDER BY pinned DESC, seq DESC");
        let mut entries = Vec::new();
        if q.exact {
            let matched = self.conn.query_row(&format!("SELECT count(*) FROM clips WHERE {cond}"), params.clone(), |r| r.get::<_, i64>(0))? as usize;
            let mut st = self.conn.prepare(&format!("{list} LIMIT ?{}", args.len() + 1))?;
            let limit = Value::Integer(limit.min(i64::MAX as usize) as i64);
            let mut rows = st.query(rusqlite::params_from_iter(args.iter().chain([&limit])))?;
            while let Some(r) = rows.next()? {
                let e = entry(r)?;
                if keep(&e) {
                    entries.push(e);
                }
            }
            return Ok(Found { entries, matched });
        }
        let mut matched = 0;
        let mut st = self.conn.prepare(&list)?;
        let mut rows = st.query(params)?;
        while let Some(r) = rows.next()? {
            let e = entry(r)?;
            if keep(&e) {
                matched += 1;
                if entries.len() < limit {
                    entries.push(e);
                }
            }
        }
        Ok(Found { entries, matched })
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
        h.search(&Query { exact: true, ..Default::default() }, |_| true, usize::MAX).unwrap().entries.into_iter().map(|e| e.text).collect()
    }

    fn found(h: &History, q: Query) -> (Vec<String>, usize) {
        let f = h.search(&q, |_| true, 2).unwrap();
        (f.entries.into_iter().map(|e| e.text).collect(), f.matched)
    }

    #[test]
    fn search_uses_index_and_filters() {
        let h = History::in_memory();
        h.push(ClipKind::Text, "東京都千代田区".into(), Source::new("chrome.exe", "地図"), 0).unwrap();
        h.push(ClipKind::Text, "Hello World".into(), Source::new("notepad.exe", "メモ帳"), 0).unwrap();
        let id = h.push(ClipKind::Text, "hello again".into(), Source::new("chrome.exe", ""), 0).unwrap();
        h.push(ClipKind::Files, "C:\\hello.txt".into(), Source::default(), 0).unwrap();
        let q = |text: &str| Query { text: text.into(), exact: true, ..Default::default() };
        assert_eq!(found(&h, q("千代田")).0, ["東京都千代田区"]);
        assert_eq!(
            found(&h, q("hello")),
            (vec!["C:\\hello.txt".to_string(), "hello again".to_string()], 3),
            "case-insensitive, listed up to the limit, all counted"
        );
        assert_eq!(found(&h, q("メモ帳")).0, ["Hello World"], "the window title is indexed too");
        assert_eq!(found(&h, Query { kind: Some(ClipKind::Text), app: Some("chrome".into()), ..q("hello") }).0, ["hello again"]);
        h.set_pinned(id, true).unwrap();
        assert_eq!(found(&h, Query { pinned: true, ..q("") }).0, ["hello again"]);
        // Edits and deletes reach the index through the triggers.
        let mut e = h.get(id).unwrap().unwrap();
        e.edit("bye".into());
        h.update(&e).unwrap();
        assert_eq!(found(&h, q("hello")).1, 2);
        assert_eq!(found(&h, Query { edited: true, ..q("bye") }).0, ["bye"]);
        h.delete(id).unwrap();
        assert_eq!(found(&h, q("bye")).1, 0);
        // A matcher that is not exact sees every candidate.
        let f = h.search(&Query::default(), |e| e.text.contains("o"), 1).unwrap();
        assert_eq!((f.entries.len(), f.matched), (1, 2));
    }

    #[test]
    fn search_matches_the_filter() {
        let h = History::in_memory();
        for t in ["say \"hi\" twice", "ab", "x ab y", "https://example.com", "two words here"] {
            push(&h, t);
        }
        let now = time::now();
        let run = |q: &str| {
            let f = crate::search::ClipFilter { query: q.into() };
            let mut v: Vec<String> = h.search(&f.sql(now), f.matcher(now), 100).unwrap().entries.into_iter().map(|e| e.text).collect();
            v.sort();
            v
        };
        assert_eq!(run("\"hi\""), ["say \"hi\" twice"], "quotes are searched literally");
        assert_eq!(run("WORDS HERE"), ["two words here"], "several words form one phrase");
        assert_eq!(run("ab"), ["ab", "x ab y"], "text too short for the index is still found");
        assert_eq!(run("[type:url]"), ["https://example.com"]);
        assert_eq!(run("[type:url] exa"), ["https://example.com"]);
        assert_eq!(run("[type:url] nothing"), Vec::<String>::new());
    }

    #[test]
    fn existing_entries_are_indexed_when_the_index_is_added() {
        let h = History::in_memory();
        push(&h, "before index");
        h.conn.execute_batch("DROP TABLE clips_fts; DROP TRIGGER clips_fts_ai; DROP TRIGGER clips_fts_ad; DROP TRIGGER clips_fts_au;").unwrap();
        let h = History::init(h.conn, false).unwrap();
        assert_eq!(found(&h, Query { text: "index".into(), exact: true, ..Default::default() }).0, ["before index"]);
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
        h.trim(0).unwrap();
        assert_eq!(texts(&h).len(), 3, "0 means no limit");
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
