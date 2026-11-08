//! Text formatting for clipboard entries (case, width, kana, whitespace, line operations).
//! Pure functions, no OS or UI dependencies.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Transform {
    Upper,
    Lower,
    SwapCase,
    TitleCase,
    ToFull,
    ToHalf,
    SwapWidth,
    AlnumToHalf,
    KanaToFull,
    HiraToKata,
    KataToHira,
    TrimEnds,
    TrimLines,
    RemoveSpaces,
    RemoveAllWhitespace,
    CollapseSpaces,
    RemoveNewlines,
    NewlinesToSpace,
    RemoveBlankLines,
    SortLines,
    DedupeLines,
    ReverseLines,
}

/// Menu order; the UI shows `label()` and passes back the index.
pub const ALL: &[Transform] = &[
    Transform::Upper,
    Transform::Lower,
    Transform::SwapCase,
    Transform::TitleCase,
    Transform::ToFull,
    Transform::ToHalf,
    Transform::SwapWidth,
    Transform::AlnumToHalf,
    Transform::KanaToFull,
    Transform::HiraToKata,
    Transform::KataToHira,
    Transform::TrimEnds,
    Transform::TrimLines,
    Transform::RemoveSpaces,
    Transform::RemoveAllWhitespace,
    Transform::CollapseSpaces,
    Transform::RemoveNewlines,
    Transform::NewlinesToSpace,
    Transform::RemoveBlankLines,
    Transform::SortLines,
    Transform::DedupeLines,
    Transform::ReverseLines,
];

impl Transform {
    pub fn label(self) -> &'static str {
        match self {
            Self::Upper => "大文字にする",
            Self::Lower => "小文字にする",
            Self::SwapCase => "大文字・小文字を入れ替え",
            Self::TitleCase => "単語の先頭だけ大文字にする",
            Self::ToFull => "全角にする（英数記号・カナ）",
            Self::ToHalf => "半角にする（英数記号・カナ）",
            Self::SwapWidth => "全角・半角を入れ替え（英数記号）",
            Self::AlnumToHalf => "全角英数記号だけ半角にする",
            Self::KanaToFull => "半角カナを全角にする",
            Self::HiraToKata => "ひらがなをカタカナにする",
            Self::KataToHira => "カタカナをひらがなにする",
            Self::TrimEnds => "前後の空白・改行を削除",
            Self::TrimLines => "各行の前後の空白を削除",
            Self::RemoveSpaces => "空白をすべて削除（改行は残す）",
            Self::RemoveAllWhitespace => "空白と改行をすべて削除",
            Self::CollapseSpaces => "連続する空白を1つにする",
            Self::RemoveNewlines => "改行を削除",
            Self::NewlinesToSpace => "改行を空白に置き換え",
            Self::RemoveBlankLines => "空行を削除",
            Self::SortLines => "行を並べ替え（昇順）",
            Self::DedupeLines => "重複する行を削除",
            Self::ReverseLines => "行の順序を逆にする",
        }
    }

    pub fn apply(self, s: &str) -> String {
        match self {
            Self::Upper => s.to_uppercase(),
            Self::Lower => s.to_lowercase(),
            Self::SwapCase => s
                .chars()
                .flat_map(|c| -> Vec<char> {
                    if c.is_uppercase() {
                        c.to_lowercase().collect()
                    } else if c.is_lowercase() {
                        c.to_uppercase().collect()
                    } else {
                        vec![c]
                    }
                })
                .collect(),
            Self::TitleCase => title_case(s),
            Self::ToFull => to_full(s, true),
            Self::ToHalf => to_half(s, true),
            Self::SwapWidth => s
                .chars()
                .map(|c| {
                    if is_ascii_printable(c) || c == ' ' {
                        ascii_to_full(c)
                    } else {
                        full_to_ascii(c).unwrap_or(c)
                    }
                })
                .collect(),
            Self::AlnumToHalf => to_half(s, false),
            Self::KanaToFull => to_full_kana(s),
            Self::HiraToKata => s.chars().map(hira_to_kata).collect(),
            Self::KataToHira => s.chars().map(kata_to_hira).collect(),
            Self::TrimEnds => s.trim().to_string(),
            Self::TrimLines => map_lines(s, |ls| ls.iter().map(|l| l.trim().to_string()).collect()),
            Self::RemoveSpaces => s.chars().filter(|c| *c == '\n' || *c == '\r' || !c.is_whitespace()).collect(),
            Self::RemoveAllWhitespace => s.chars().filter(|c| !c.is_whitespace()).collect(),
            Self::CollapseSpaces => collapse_spaces(s),
            Self::RemoveNewlines => s.chars().filter(|c| *c != '\n' && *c != '\r').collect(),
            Self::NewlinesToSpace => s.lines().collect::<Vec<_>>().join(" "),
            Self::RemoveBlankLines => map_lines(s, |ls| ls.iter().filter(|l| !l.trim().is_empty()).cloned().collect()),
            Self::SortLines => map_lines(s, |ls| {
                let mut v = ls.to_vec();
                v.sort();
                v
            }),
            Self::DedupeLines => map_lines(s, |ls| {
                let mut seen = std::collections::HashSet::new();
                ls.iter().filter(|l| seen.insert((*l).clone())).cloned().collect()
            }),
            Self::ReverseLines => map_lines(s, |ls| ls.iter().rev().cloned().collect()),
        }
    }
}

/// Applies `f` to the lines and joins them with `\n`, keeping a trailing newline if there was one.
fn map_lines(s: &str, f: impl FnOnce(&[String]) -> Vec<String>) -> String {
    let lines: Vec<String> = s.lines().map(str::to_string).collect();
    let eol = if s.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = f(&lines).join(eol);
    if s.ends_with('\n') && !out.is_empty() {
        out.push_str(eol);
    }
    out
}

fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_word = false;
    for c in s.chars() {
        if c.is_alphabetic() {
            if in_word {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            in_word = true;
        } else {
            // Apostrophes and digits stay inside a word ("don't", "abc123def").
            in_word = in_word && (c == '\'' || c.is_numeric());
            out.push(c);
        }
    }
    out
}

/// Runs of spaces/tabs (including full-width spaces) become one space; newlines are kept.
fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.chars() {
        let space = c.is_whitespace() && c != '\n' && c != '\r';
        if space {
            if !prev_space {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
        prev_space = space;
    }
    out
}

fn is_ascii_printable(c: char) -> bool {
    ('!'..='~').contains(&c)
}

fn ascii_to_full(c: char) -> char {
    match c {
        ' ' => '\u{3000}',
        c if is_ascii_printable(c) => char::from_u32(c as u32 + 0xFEE0).unwrap_or(c),
        c => c,
    }
}

fn full_to_ascii(c: char) -> Option<char> {
    match c {
        '\u{3000}' => Some(' '),
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0),
        _ => None,
    }
}

// Half-width katakana U+FF61.. in code point order, and their full-width counterparts.
const HALF_KANA: &str = "｡｢｣､･ｦｧｨｩｪｫｬｭｮｯｰｱｲｳｴｵｶｷｸｹｺｻｼｽｾｿﾀﾁﾂﾃﾄﾅﾆﾇﾈﾉﾊﾋﾌﾍﾎﾏﾐﾑﾒﾓﾔﾕﾖﾗﾘﾙﾚﾛﾜﾝ";
const FULL_KANA: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";
const DAKUTEN: char = 'ﾞ';
const HANDAKUTEN: char = 'ﾟ';
const VOICED: &str = "ガギグゲゴザジズゼゾダヂヅデドバビブベボヴ";
const VOICED_BASE: &str = "カキクケコサシスセソタチツテトハヒフヘホウ";
const SEMI: &str = "パピプペポ";
const SEMI_BASE: &str = "ハヒフヘホ";

fn nth(s: &str, i: usize) -> Option<char> {
    s.chars().nth(i)
}

fn pos(s: &str, c: char) -> Option<usize> {
    s.chars().position(|x| x == c)
}

fn to_full_kana(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        let Some(full) = pos(HALF_KANA, c).and_then(|i| nth(FULL_KANA, i)) else {
            out.push(c);
            continue;
        };
        match it.peek() {
            Some(&DAKUTEN) => {
                if let Some(v) = pos(VOICED_BASE, full).and_then(|i| nth(VOICED, i)) {
                    out.push(v);
                    it.next();
                    continue;
                }
            }
            Some(&HANDAKUTEN) => {
                if let Some(p) = pos(SEMI_BASE, full).and_then(|i| nth(SEMI, i)) {
                    out.push(p);
                    it.next();
                    continue;
                }
            }
            _ => {}
        }
        out.push(full);
    }
    // Stray marks that did not combine become the full-width ones.
    out.replace(DAKUTEN, "゛").replace(HANDAKUTEN, "゜")
}

fn to_full(s: &str, kana: bool) -> String {
    let converted: String = s.chars().map(ascii_to_full).collect();
    if kana { to_full_kana(&converted) } else { converted }
}

fn to_half(s: &str, kana: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if let Some(a) = full_to_ascii(c) {
            out.push(a);
        } else if !kana {
            out.push(c);
        } else if let Some(h) = pos(FULL_KANA, c).and_then(|i| nth(HALF_KANA, i)) {
            out.push(h);
        } else if let Some(i) = pos(VOICED, c) {
            out.extend(nth(VOICED_BASE, i).and_then(|b| pos(FULL_KANA, b)).and_then(|j| nth(HALF_KANA, j)));
            out.push(DAKUTEN);
        } else if let Some(i) = pos(SEMI, c) {
            out.extend(nth(SEMI_BASE, i).and_then(|b| pos(FULL_KANA, b)).and_then(|j| nth(HALF_KANA, j)));
            out.push(HANDAKUTEN);
        } else {
            out.push(match c {
                '゛' => DAKUTEN,
                '゜' => HANDAKUTEN,
                c => c,
            });
        }
    }
    out
}

fn hira_to_kata(c: char) -> char {
    match c {
        '\u{3041}'..='\u{3096}' | '\u{309D}'..='\u{309E}' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
        c => c,
    }
}

fn kata_to_hira(c: char) -> char {
    match c {
        '\u{30A1}'..='\u{30F6}' | '\u{30FD}'..='\u{30FE}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        c => c,
    }
}

#[cfg(test)]
mod tests {
    use super::Transform::*;

    #[test]
    fn case() {
        assert_eq!(Upper.apply("abc ß"), "ABC SS");
        assert_eq!(Lower.apply("ABC"), "abc");
        assert_eq!(SwapCase.apply("aBc1"), "AbC1");
        assert_eq!(TitleCase.apply("hello wORLD don't abc123def"), "Hello World Don't Abc123def");
    }

    #[test]
    fn width() {
        assert_eq!(ToFull.apply("Abc 1!"), "Ａｂｃ　１！");
        assert_eq!(ToHalf.apply("Ａｂｃ　１！"), "Abc 1!");
        assert_eq!(SwapWidth.apply("aＡ 　"), "ａA\u{3000} ");
        assert_eq!(AlnumToHalf.apply("Ａ１カナ"), "A1カナ");
    }

    #[test]
    fn kana_width() {
        assert_eq!(ToFull.apply("ｶﾞｷﾞﾊﾟﾝｳﾞｱ｡"), "ガギパンヴア。");
        assert_eq!(KanaToFull.apply("ｶﾞｯｺｰ"), "ガッコー");
        assert_eq!(ToHalf.apply("ガパンヴ"), "ｶﾞﾊﾟﾝｳﾞ");
        assert_eq!(KanaToFull.apply("ｱﾞ"), "ア゛");
    }

    #[test]
    fn hira_kata() {
        assert_eq!(HiraToKata.apply("ひらがな・ー"), "ヒラガナ・ー");
        assert_eq!(KataToHira.apply("カタカナヴ"), "かたかなゔ");
    }

    #[test]
    fn whitespace() {
        assert_eq!(TrimEnds.apply("  a b \n"), "a b");
        assert_eq!(TrimLines.apply(" a \n\tb \n"), "a\nb\n");
        assert_eq!(RemoveSpaces.apply("a b\u{3000}c\n d"), "abc\nd");
        assert_eq!(RemoveAllWhitespace.apply("a b\nc"), "abc");
        assert_eq!(CollapseSpaces.apply("a   b\t\u{3000}c\n  d"), "a b c\n d");
        assert_eq!(RemoveNewlines.apply("a\r\nb\nc"), "abc");
        assert_eq!(NewlinesToSpace.apply("a\r\nb\nc"), "a b c");
    }

    #[test]
    fn lines() {
        assert_eq!(RemoveBlankLines.apply("a\n\n  \nb\n"), "a\nb\n");
        assert_eq!(SortLines.apply("b\na\nc"), "a\nb\nc");
        assert_eq!(DedupeLines.apply("a\nb\na\nb\nc"), "a\nb\nc");
        assert_eq!(ReverseLines.apply("a\nb\nc\n"), "c\nb\na\n");
        assert_eq!(ReverseLines.apply("a\r\nb\r\n"), "b\r\na\r\n");
    }
}
