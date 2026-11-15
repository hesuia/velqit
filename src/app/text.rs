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
/// Stops reading once `max` is reached, so long entries cost no more than short ones.
pub fn one_line(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    for word in text.split_whitespace() {
        if n > 0 {
            if n == max {
                out.push('…');
                return out;
            }
            out.push(' ');
            n += 1;
        }
        for c in word.chars() {
            if n == max {
                out.push('…');
                return out;
            }
            out.push(c);
            n += 1;
        }
    }
    out
}

/// The text cut to `max` characters (line breaks kept); for detail panes.
pub fn truncate(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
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
        return one_line(t, 40);
    }
    match n.body.lines().find(|l| !l.trim().is_empty()) {
        Some(l) => one_line(l, 40),
        None => "（無題）".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_collapses_and_cuts() {
        assert_eq!(one_line("  a \n\t b  ", 10), "a b");
        assert_eq!(one_line("abc def", 3), "abc…");
        assert_eq!(one_line("abc def", 4), "abc …");
        assert_eq!(one_line("abc def", 7), "abc def");
        assert_eq!(one_line("あいう", 2), "あい…");
        assert_eq!(one_line("", 5), "");
    }

    #[test]
    fn truncate_keeps_lines() {
        assert_eq!(truncate("a\nb", 5), "a\nb");
        assert_eq!(truncate("a\nbc", 3), "a\nb…");
    }
}
