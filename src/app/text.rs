//! Text formatting helpers shared by the tabs.

use crate::model::{self, Note, Snippet};
use slint::{ModelRc, SharedString, VecModel};

pub fn model_of<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

pub fn strings(v: impl IntoIterator<Item = impl Into<SharedString>>) -> ModelRc<SharedString> {
    model_of(v.into_iter().map(Into::into).collect())
}

/// Whitespace collapsed into single spaces, cut to `max` characters; for one-line list rows.
pub fn one_line(text: &str, max: usize) -> String {
    let s: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s,
    }
}

pub fn preview(text: &str, max: usize) -> String {
    let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = if max > 200 { text } else { one_line.as_str() };
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// `chrome.exe` -> `chrome`; empty -> "不明".
pub fn app_label(app: &str) -> String {
    match app {
        "" => "不明".into(),
        a => a.strip_suffix(".exe").unwrap_or(a).to_string(),
    }
}

pub fn snippet_meta(s: &Snippet) -> String {
    let mut v = vec![format!("作成: {}", model::datetime(s.created)), format!("更新: {}", model::datetime(s.updated))];
    v.push(match s.uses {
        0 => "未使用".into(),
        n => format!("最終使用: {}（{n} 回）", model::datetime(s.last_used)),
    });
    if !s.source.is_empty() {
        v.push(format!("由来: {}", s.source.describe()));
    }
    v.join(" ・ ")
}

pub fn note_title(n: &Note) -> String {
    let t = n.title.trim();
    if !t.is_empty() {
        return preview(t, 40);
    }
    match n.body.lines().find(|l| !l.trim().is_empty()) {
        Some(l) => preview(l, 40),
        None => "（無題）".into(),
    }
}
