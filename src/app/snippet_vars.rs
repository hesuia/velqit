//! Variable expansion for snippet bodies: `{date}`, `{time}`, `{datetime}`, `{clipboard}`, `{cursor}`.

use chrono::NaiveDateTime;

/// A snippet body with its variables replaced.
#[derive(Debug, PartialEq, Eq)]
pub struct Expanded {
    pub text: String,
    /// How many characters lie after `{cursor}`, i.e. how many times to press Left after pasting.
    pub cursor_back: usize,
}

/// Replaces the variables in `body`. Unknown `{...}` is kept verbatim, and substituted text
/// (e.g. the clipboard) is never expanded again. Only the first `{cursor}` counts; later ones vanish.
pub fn expand(body: &str, now: NaiveDateTime, clipboard: &str) -> Expanded {
    let mut out = String::with_capacity(body.len());
    let mut cursor: Option<usize> = None;
    let mut rest = body;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find('}') else { break };
        match &rest[1..end] {
            "date" => out.push_str(&now.format("%Y-%m-%d").to_string()),
            "time" => out.push_str(&now.format("%H:%M").to_string()),
            "datetime" => out.push_str(&now.format("%Y-%m-%d %H:%M").to_string()),
            "clipboard" => out.push_str(clipboard),
            "cursor" => {
                cursor.get_or_insert(out.len());
            }
            _ => {
                // Not a variable: emit just the brace so an inner `{` can still start one.
                out.push('{');
                rest = &rest[1..];
                continue;
            }
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    let cursor_back = cursor.map_or(0, |at| out[at..].chars().count());
    Expanded { text: out, cursor_back }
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
