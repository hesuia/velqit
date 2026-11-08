//! Detects what a piece of clipboard text is (URL, colour code, e-mail address, ...).
//! Derived on the fly from the text, never stored.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Content {
    Url,
    Email,
    Color,
    Path,
    Ip,
    Number,
}

impl Content {
    pub const ALL: [Content; 6] = [Content::Url, Content::Email, Content::Color, Content::Path, Content::Ip, Content::Number];

    pub fn label(self) -> &'static str {
        match self {
            Content::Url => "URL",
            Content::Email => "メールアドレス",
            Content::Color => "カラーコード",
            Content::Path => "ファイルパス",
            Content::Ip => "IPアドレス",
            Content::Number => "数値",
        }
    }

    /// True when the whole (trimmed) text is of this kind.
    pub fn detect(self, text: &str) -> bool {
        let t = text.trim();
        if t.is_empty() {
            return false;
        }
        match self {
            Content::Url => is_url(t),
            Content::Email => is_email(t),
            Content::Color => is_color(t),
            Content::Path => is_path(t),
            Content::Ip => is_ip(t),
            Content::Number => is_number(t),
        }
    }
}

fn single_token(t: &str) -> bool {
    !t.chars().any(char::is_whitespace)
}

fn is_url(t: &str) -> bool {
    if !single_token(t) {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    let rest = ["https://", "http://", "ftp://", "www."].iter().find_map(|p| lower.strip_prefix(p));
    rest.is_some_and(|r| r.chars().next().is_some_and(|c| c.is_alphanumeric()))
}

fn is_email(t: &str) -> bool {
    let Some((local, domain)) = t.split_once('@') else { return false };
    single_token(t)
        && !local.is_empty()
        && local.chars().all(|c| c.is_alphanumeric() || "._%+-'".contains(c))
        && domain.split('.').count() >= 2
        && domain.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '-'))
}

fn is_color(t: &str) -> bool {
    if let Some(hex) = t.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit());
    }
    let lower = t.to_ascii_lowercase();
    ["rgb(", "rgba(", "hsl(", "hsla("].iter().any(|p| {
        lower.strip_prefix(p).and_then(|r| r.strip_suffix(')')).is_some_and(|args| {
            let args = args.replace("deg", "");
            args.chars().any(|c| c.is_ascii_digit()) && args.chars().all(|c| c.is_ascii_digit() || " ,./%-".contains(c))
        })
    })
}

fn is_path(t: &str) -> bool {
    if t.contains('\n') {
        return false;
    }
    let b = t.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    drive || t.starts_with("\\\\") || (single_token(t) && (t.starts_with("/") && t[1..].contains('/') || t.starts_with("~/")))
}

fn is_ip(t: &str) -> bool {
    t.parse::<std::net::IpAddr>().is_ok()
}

fn is_number(t: &str) -> bool {
    let s = t.replace([',', ' '], "");
    let s = s.trim_start_matches(['+', '-']);
    !s.is_empty() && s.chars().any(|c| c.is_ascii_digit()) && s.parse::<f64>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::Content::*;

    #[test]
    fn detects_each_kind() {
        assert!(Url.detect(" https://example.com/a?b=1 \n"));
        assert!(Url.detect("www.example.com"));
        assert!(!Url.detect("see https://example.com"));
        assert!(!Url.detect("https://"));
        assert!(Email.detect("a.b+c@example.co.jp"));
        assert!(!Email.detect("a@b"));
        assert!(!Email.detect("a @b.com"));
        assert!(Color.detect("#fff"));
        assert!(Color.detect("#1A2b3C80"));
        assert!(!Color.detect("#12345"));
        assert!(Color.detect("rgb(255, 0, 10)"));
        assert!(Color.detect("hsla(120, 50%, 50%, 0.5)"));
        assert!(!Color.detect("rgb(a)"));
        assert!(!Color.detect("rgb(gg)"));
        assert!(Color.detect("hsl(120deg, 50%, 50%)"));
        assert!(Path.detect(r"C:\Users\x\a.txt"));
        assert!(Path.detect(r"\\server\share"));
        assert!(Path.detect("/home/x/y"));
        assert!(!Path.detect("a/b"));
        assert!(Ip.detect("192.168.0.1"));
        assert!(Ip.detect("::1"));
        assert!(!Ip.detect("999.1.1.1"));
        assert!(Number.detect("-1,234.5"));
        assert!(!Number.detect("-"));
        assert!(!Number.detect("12abc"));
    }
}
