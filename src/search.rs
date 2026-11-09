//! The clipboard search box: free text plus `[token]`s that narrow the list.
//!
//! Tokens: `[type:url]` `[app:chrome.exe]` `[in:today|week|month]` `[is:pin|edited]`.
//! Bare tokens without brackets (`type:url`) are understood too. A backslash makes the next
//! `[`, `]` or `\` ordinary text: `\[type:url\]` searches for that literal text.

use crate::model::{Period, TypeSel};

/// A recognised filter.
#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Type(TypeSel),
    /// Lower-case part of the source executable name.
    App(String),
    In(Period),
    Pin,
    Edited,
}

impl Tok {
    /// `type:url`, `app:chrome`, ... Case and surrounding blanks do not matter.
    fn parse(s: &str) -> Option<Tok> {
        let s = s.trim().to_lowercase();
        match s.split_once(':')? {
            ("type", v) => TypeSel::from_token(v).map(Tok::Type),
            ("app", v) if !v.trim().is_empty() => Some(Tok::App(v.trim().to_string())),
            ("in", v) => Period::from_token(v).map(Tok::In),
            ("is", "pin" | "pinned") => Some(Tok::Pin),
            ("is", "edited") => Some(Tok::Edited),
            _ => None,
        }
    }
}

/// One piece of the search string: a token, or a plain word.
struct Item {
    /// As typed, escapes included.
    raw: String,
    /// The word without escapes (empty for tokens).
    text: String,
    tok: Option<Tok>,
}

/// Index of the `]` closing a `[` whose contents start at `from`, skipping escaped characters.
fn close_bracket(chars: &[char], from: usize) -> Option<usize> {
    let mut j = from;
    while j < chars.len() {
        match chars[j] {
            '\\' => j += 2,
            ']' => return Some(j),
            '[' => return None,
            _ => j += 1,
        }
    }
    None
}

fn push_word(items: &mut Vec<Item>, raw: &mut String, text: &mut String, escaped: &mut bool) {
    if !raw.is_empty() {
        let tok = if *escaped { None } else { Tok::parse(raw) };
        items.push(Item { raw: std::mem::take(raw), text: std::mem::take(text), tok });
    }
    *escaped = false;
}

fn scan(query: &str) -> Vec<Item> {
    let chars: Vec<char> = query.chars().collect();
    let (mut items, mut raw, mut text, mut escaped) = (Vec::new(), String::new(), String::new(), false);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && chars.get(i + 1).is_some_and(|n| matches!(n, '[' | ']' | '\\')) {
            raw.push(c);
            raw.push(chars[i + 1]);
            text.push(chars[i + 1]);
            escaped = true;
            i += 2;
            continue;
        }
        if c == '['
            && let Some(j) = close_bracket(&chars, i + 1)
            && let Some(tok) = Tok::parse(&chars[i + 1..j].iter().collect::<String>())
        {
            push_word(&mut items, &mut raw, &mut text, &mut escaped);
            items.push(Item { raw: chars[i..=j].iter().collect(), text: String::new(), tok: Some(tok) });
            i = j + 1;
            continue;
        }
        if c.is_whitespace() {
            push_word(&mut items, &mut raw, &mut text, &mut escaped);
        } else {
            raw.push(c);
            text.push(c);
        }
        i += 1;
    }
    push_word(&mut items, &mut raw, &mut text, &mut escaped);
    items
}

/// A search string split into its tokens and the remaining free text.
#[derive(Default, Debug, PartialEq)]
pub struct Parsed {
    /// Lower-case free text.
    pub text: String,
    pub ty: Option<TypeSel>,
    pub app: Option<String>,
    pub period: Period,
    pub pinned: bool,
    pub edited: bool,
}

impl Parsed {
    pub fn new(query: &str) -> Self {
        let mut p = Parsed::default();
        let mut words = Vec::new();
        for it in scan(query) {
            match it.tok {
                Some(Tok::Type(t)) => p.ty = Some(t),
                Some(Tok::App(a)) => p.app = Some(a),
                Some(Tok::In(x)) => p.period = x,
                Some(Tok::Pin) => p.pinned = true,
                Some(Tok::Edited) => p.edited = true,
                None => words.push(it.text),
            }
        }
        p.text = words.join(" ").to_lowercase();
        p
    }
}

/// Toggles `[token]` in `query`: removes it when present, otherwise appends it, replacing any
/// other token of the same group (one `type:`, one `app:`, one `in:`).
pub fn toggle_token(query: &str, token: &str) -> String {
    let Some(new) = Tok::parse(token) else { return query.to_string() };
    let items = scan(query);
    let on = items.iter().any(|it| it.tok.as_ref() == Some(&new));
    let mut parts: Vec<String> = items
        .into_iter()
        .filter(|it| it.tok.as_ref().is_none_or(|t| std::mem::discriminant(t) != std::mem::discriminant(&new)))
        .map(|it| it.raw)
        .collect();
    if !on {
        parts.push(format!("[{token}]"));
    }
    parts.join(" ")
}

/// Most completions shown at once.
const MAX_SUGGESTIONS: usize = 8;

/// Byte index of the last `[` that has not been closed, ignoring escaped ones.
fn open_bracket(query: &str) -> Option<usize> {
    let mut open = None;
    let mut it = query.char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            '\\' => {
                it.next();
            }
            '[' => open = Some(i),
            ']' => open = None,
            _ => {}
        }
    }
    open
}

/// Indices into `all` (search tokens; keys end in `:`) that complete the unclosed `[` at the
/// end of `query`: after `[` the keys are offered, after `[type:u` the matching values.
pub fn suggestions(query: &str, all: &[String]) -> Vec<usize> {
    let Some(at) = open_bracket(query) else { return Vec::new() };
    let frag = query[at + 1..].trim_start().to_lowercase();
    let keys = !frag.contains(':');
    (0..all.len())
        .filter(|&i| {
            let t = all[i].to_lowercase();
            t.ends_with(':') == keys && t.starts_with(&frag)
        })
        .take(MAX_SUGGESTIONS)
        .collect()
}

/// `query` with the unclosed `[...` replaced by `token`: a key stays open for its value, a
/// full token is closed and followed by a space.
pub fn complete(query: &str, token: &str) -> String {
    let head = open_bracket(query).map_or(query, |at| &query[..at]);
    if token.ends_with(':') { format!("{head}[{token}") } else { format!("{head}[{token}] ") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::Content;
    use crate::model::ClipKind;

    #[test]
    fn parses_tokens_and_text() {
        let p = Parsed::new("Foo [type:URL] bar [app:my app.exe] [is:pin]");
        assert_eq!(p.text, "foo bar");
        assert_eq!(p.ty, Some(TypeSel::Content(Content::Url)));
        assert_eq!(p.app.as_deref(), Some("my app.exe"));
        assert!(p.pinned && !p.edited);
        // Bare tokens still work.
        let p = Parsed::new("type:file in:week");
        assert_eq!(p.ty, Some(TypeSel::Kind(ClipKind::Files)));
        assert_eq!(p.period, Period::Week);
        // Unknown tokens and stray brackets are plain text.
        assert_eq!(Parsed::new("[INFO] [type:bogus] [x").text, "[info] [type:bogus] [x");
    }

    #[test]
    fn escapes_make_text() {
        let p = Parsed::new(r"\[type:url\] \\ a\]");
        assert_eq!(p.text, r"[type:url] \ a]");
        assert!(p.ty.is_none());
        assert_eq!(Parsed::new(r"\type:url").text, r"\type:url");
        // An escaped bare token is text too.
        assert!(Parsed::new(r"type\:url").ty.is_none());
    }

    #[test]
    fn toggles_tokens() {
        assert_eq!(toggle_token("foo", "type:url"), "foo [type:url]");
        assert_eq!(toggle_token("foo [type:url]", "type:mail"), "foo [type:mail]");
        assert_eq!(toggle_token("foo [TYPE:url]", "type:url"), "foo");
        assert_eq!(toggle_token("foo type:url", "type:url"), "foo");
        assert_eq!(toggle_token("[is:pin]", "is:edited"), "[is:pin] [is:edited]");
        assert_eq!(toggle_token("[app:a b.exe]", "app:c.exe"), "[app:c.exe]");
        assert_eq!(toggle_token("x", "type:bogus"), "x");
    }

    #[test]
    fn suggests_and_completes() {
        let all: Vec<String> = ["type:", "app:", "type:url", "type:mail", "app:chrome.exe", "app:my app.exe"].map(String::from).into();
        assert_eq!(suggestions("foo [", &all), [0, 1]);
        assert_eq!(suggestions("[ty", &all), [0]);
        assert_eq!(suggestions("[type:", &all), [2, 3]);
        assert_eq!(suggestions("[TYPE:u", &all), [2]);
        assert_eq!(suggestions("[app:my a", &all), [5]);
        assert!(suggestions("foo", &all).is_empty());
        assert!(suggestions("[type:url] ", &all).is_empty());
        assert!(suggestions(r"\[ty", &all).is_empty());
        assert!(suggestions("[type:bogus", &all).is_empty());
        assert_eq!(complete("foo [ty", "type:"), "foo [type:");
        assert_eq!(complete("foo [type:u", "type:url"), "foo [type:url] ");
        assert_eq!(complete("[", "app:my app.exe"), "[app:my app.exe] ");
    }
}
