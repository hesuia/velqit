//! Variable expansion for snippet bodies: `{date}`, `{time}`, `{datetime}`, `{clipboard}`, `{cursor}`.
//! The time variables take an optional chrono strftime format: `{date:%Y/%m/%d}`.

use chrono::NaiveDateTime;

/// A snippet body with its variables replaced.
#[derive(Debug, PartialEq, Eq)]
pub struct Expanded {
    pub text: String,
    /// How many characters lie after `{cursor}`, i.e. how many times to press Left after pasting.
    pub cursor_back: usize,
}

/// Replaces the variables in `body`. Unknown `{...}`, including an invalid format such as `%Q` or
/// `%z` (there is no time zone), is kept verbatim; an empty format (`{date:}`) means the default one.
/// A format cannot contain `{` or `}`. Substituted text (e.g. the clipboard) is never expanded again.
/// Only the first `{cursor}` counts; later ones vanish.
pub fn expand(body: &str, now: NaiveDateTime, clipboard: &str) -> Expanded {
    let mut out = String::with_capacity(body.len());
    let mut cursor: Option<usize> = None;
    let mut rest = body;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find('}') else { break };
        let var = &rest[1..end];
        let (name, fmt) = var.split_once(':').map_or((var, None), |(n, f)| (n, Some(f)));
        let done = match (name, fmt) {
            ("clipboard", None) => {
                out.push_str(clipboard);
                true
            }
            ("cursor", None) => {
                cursor.get_or_insert(out.len());
                true
            }
            // A `{` in the format means an inner `{` starts the real variable (`{date:{time}`).
            (_, f) if f.is_some_and(|f| f.contains('{')) => false,
            _ => default_format(name).is_some_and(|d| push_time(&mut out, now, fmt.filter(|f| !f.is_empty()).unwrap_or(d))),
        };
        if !done {
            // Not a variable: emit just the brace so an inner `{` can still start one.
            out.push('{');
            rest = &rest[1..];
            continue;
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    let cursor_back = cursor.map_or(0, |at| out[at..].chars().count());
    Expanded { text: out, cursor_back }
}

/// The format used by a time variable written without one.
fn default_format(name: &str) -> Option<&'static str> {
    match name {
        "date" => Some("%Y-%m-%d"),
        "time" => Some("%H:%M"),
        "datetime" => Some("%Y-%m-%d %H:%M"),
        _ => None,
    }
}

/// Appends `now` in the strftime format `fmt`; returns false (appending nothing) if `fmt` is invalid.
fn push_time(out: &mut String, now: NaiveDateTime, fmt: &str) -> bool {
    use std::fmt::Write;
    let len = out.len();
    // Unlike `to_string`, `write!` reports an invalid format as an error instead of panicking.
    let ok = write!(out, "{}", now.format(fmt)).is_ok();
    if !ok {
        out.truncate(len);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn t() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 3, 9).unwrap().and_hms_opt(7, 5, 0).unwrap()
    }

    #[test]
    fn date_and_time() {
        let e = expand("{date} {time} / {datetime}", t(), "");
        assert_eq!(e.text, "2026-03-09 07:05 / 2026-03-09 07:05");
        assert_eq!(e.cursor_back, 0);
    }

    #[test]
    fn custom_formats() {
        let e = expand("{date:%Y年%m月%d日} {time:%H時%M分} {datetime:%m/%d %H:%M}", t(), "");
        assert_eq!(e.text, "2026年03月09日 07時05分 03/09 07:05");
    }

    #[test]
    fn invalid_format_and_non_time_format_kept() {
        assert_eq!(expand("{date:%Q} {date}", t(), "").text, "{date:%Q} 2026-03-09");
        assert_eq!(expand("{date:%z}", t(), "").text, "{date:%z}");
        assert_eq!(expand("{date:}", t(), "").text, "2026-03-09");
        assert_eq!(expand("{date:{time}", t(), "").text, "{date:07:05");
        assert_eq!(expand("{clipboard:x} {foo:%Y}", t(), "c").text, "{clipboard:x} {foo:%Y}");
    }

    #[test]
    fn listed_formats_are_valid() {
        // Every specifier shown in the snippet tab's format list (ui/snippets_tab.slint).
        for f in [
            "%Y", "%y", "%C", "%m", "%b", "%h", "%B", "%d", "%e", "%a", "%A", "%w", "%u", "%j", "%U", "%W", "%G", "%g", "%V", "%F", "%D", "%x", "%H", "%k",
            "%I", "%l", "%p", "%P", "%M", "%S", "%f", "%.3f", "%.6f", "%.9f", "%R", "%T", "%X", "%r", "%c", "%n", "%t", "%%", "%-d", "%_d", "%0e",
        ] {
            let v = format!("{{date:{f}}}");
            assert_ne!(expand(&v, t(), "").text, v, "{f} should expand");
        }
        assert_eq!(expand("{date:%c}", t(), "").text, "Mon Mar  9 07:05:00 2026");
    }

    #[test]
    fn clipboard_is_not_reexpanded() {
        assert_eq!(expand("[{clipboard}]", t(), "{date}").text, "[{date}]");
    }

    #[test]
    fn cursor_counts_chars_after() {
        let e = expand("<a>{cursor}</a>", t(), "");
        assert_eq!(e.text, "<a></a>");
        assert_eq!(e.cursor_back, 4);
        assert_eq!(expand("{cursor}あい", t(), "").cursor_back, 2);
    }

    #[test]
    fn cursor_after_clipboard_and_duplicates() {
        let e = expand("{clipboard}{cursor}x{cursor}", t(), "あ");
        assert_eq!(e.text, "あx");
        assert_eq!(e.cursor_back, 1);
    }

    #[test]
    fn unknown_and_unclosed_kept() {
        assert_eq!(expand("{foo} {", t(), "").text, "{foo} {");
        assert_eq!(expand("{ {date}", t(), "").text, "{ 2026-03-09");
        assert_eq!(expand("fn() { x }", t(), "").text, "fn() { x }");
    }
}
