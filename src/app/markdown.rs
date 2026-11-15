//! Markdown for note previews. Block structure (headings, lists, task lists, quotes, code blocks,
//! rules) is parsed here, one block per line; inline formatting is left to Slint's `StyledText`.

use crate::MdBlock;
use slint::StyledText;

const PARA: i32 = 0;
const HEADING: i32 = 1;
const CODE: i32 = 2;
const QUOTE: i32 = 3;
const LIST: i32 = 4;
const RULE: i32 = 5;
const SPACER: i32 = 6;

fn block(kind: i32) -> MdBlock {
    MdBlock { kind, size: 14.0, text: StyledText::default(), plain: "".into(), mark: "".into(), indent: 0.0 }
}

/// Inline Markdown; falls back to plain text when Slint cannot parse it (e.g. stray HTML).
fn styled(text: &str) -> StyledText {
    StyledText::from_markdown(text).unwrap_or_else(|_| StyledText::from_plain_text(text))
}

pub fn blocks(src: &str) -> Vec<MdBlock> {
    let mut out = Vec::new();
    let mut in_code = false;
    let mut code = String::new();
    let code_block = |code: &str| MdBlock { plain: code.into(), ..block(CODE) };
    for raw in src.lines() {
        let line = raw.trim_end();
        if line.trim_start().starts_with("```") {
            if in_code {
                out.push(code_block(&code));
                code.clear();
            }
            in_code = !in_code;
            continue;
        }
        if in_code {
            if !code.is_empty() {
                code.push('\n');
            }
            code.push_str(raw);
            continue;
        }
        let t = line.trim_start();
        let indent = ((line.len() - t.len()) as f32 / 2.0).min(6.0) * 12.0;
        if t.is_empty() {
            out.push(block(SPACER));
        } else if let Some((level, text)) = heading(t) {
            let size = [26.0, 22.0, 19.0, 17.0, 15.0, 14.0][level - 1];
            out.push(MdBlock { size, text: styled(&format!("**{text}**")), ..block(HEADING) });
        } else if is_rule(t) {
            out.push(block(RULE));
        } else if let Some(rest) = t.strip_prefix('>') {
            out.push(MdBlock { text: styled(rest.trim_start()), ..block(QUOTE) });
        } else if let Some((mark, text)) = list_item(t) {
            out.push(MdBlock { text: styled(text), mark: mark.into(), indent, ..block(LIST) });
        } else {
            out.push(MdBlock { text: styled(t), ..block(PARA) });
        }
    }
    if in_code {
        out.push(code_block(&code));
    }
    out
}

fn heading(t: &str) -> Option<(usize, &str)> {
    let n = t.chars().take_while(|&c| c == '#').count();
    (1..=6).contains(&n).then(|| t[n..].strip_prefix(' ').map(|r| (n, r.trim()))).flatten()
}

fn is_rule(t: &str) -> bool {
    let s: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    s.len() >= 3 && ["-", "*", "_"].iter().any(|m| s.chars().all(|c| m.starts_with(c)))
}

/// Returns the bullet / number / checkbox mark and the item text.
fn list_item(t: &str) -> Option<(String, &str)> {
    for b in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(b) {
            for (task, mark) in [("[ ] ", "☐"), ("[x] ", "☑"), ("[X] ", "☑")] {
                if let Some(r) = rest.strip_prefix(task) {
                    return Some((mark.into(), r));
                }
            }
            return Some(("•".into(), rest));
        }
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && digits <= 9
        && let Some(rest) = t[digits..].strip_prefix(". ")
    {
        return Some((format!("{}.", &t[..digits]), rest));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_kinds() {
        let b = blocks("# 見出し\n\n- [x] done\n1. one\n> quote\n---\n```\ncode\n```\ntext");
        let kinds: Vec<i32> = b.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [HEADING, SPACER, LIST, LIST, QUOTE, RULE, CODE, PARA]);
        assert_eq!(b[2].mark, "☑");
        assert_eq!(b[3].mark, "1.");
        assert_eq!(b[6].plain, "code");
    }

    #[test]
    fn inline_markdown_parses() {
        for t in ["**太字** と *斜体* と ~~取消~~", "`code` と [link](https://example.com)", "- 入れ子 **a *b* c**", "a < b > c"] {
            assert!(StyledText::from_markdown(t).is_ok(), "{t}");
        }
    }

    #[test]
    fn unclosed_code_block_is_kept() {
        assert_eq!(blocks("```\nabc")[0].kind, CODE);
    }
}
