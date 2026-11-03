//! A small Markdown renderer for note previews: headings, lists, task lists, quotes,
//! code blocks, rules and inline bold / italic / strike / code / links.
//! egui has no bold face, so bold is drawn in the strong text color.

use eframe::egui::{self, text::LayoutJob, Color32, FontId, Stroke, TextFormat, TextStyle, Ui};

pub fn render(ui: &mut Ui, src: &str) {
    
    let mut in_code = false;
    let mut code = String::new();
    for raw in src.lines() {
        let line = raw.trim_end();
        if line.trim_start().starts_with("```") {
            if in_code {
                code_block(ui, &code);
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
            ui.add_space(6.0);
        } else if let Some((level, text)) = heading(t) {
            let size = [26.0, 22.0, 19.0, 17.0, 15.0, 14.0][level - 1];
            ui.add_space(4.0);
            inline(ui, text, size, true);
            if level <= 2 {
                ui.separator();
            }
        } else if is_rule(t) {
            ui.separator();
        } else if let Some(rest) = t.strip_prefix('>') {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(3.0, 16.0), egui::Sense::hover());
                ui.painter().rect_filled(r, 1.0, ui.visuals().weak_text_color());
                inline(ui, rest.trim_start(), 14.0, false);
            });
        } else if let Some((mark, text)) = list_item(t) {
            ui.horizontal_top(|ui| {
                ui.add_space(indent);
                ui.label(mark);
                inline(ui, text, 14.0, false);
            });
        } else {
            inline(ui, t, 14.0, false);
        }
    }
    if in_code {
        code_block(ui, &code);
    }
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
    if digits > 0 && digits <= 9 && let Some(rest) = t[digits..].strip_prefix(". ") {
        return Some((format!("{}.", &t[..digits]), rest));
    }
    None
}

fn code_block(ui: &mut Ui, code: &str) {
    egui::Frame::group(ui.style()).fill(ui.visuals().extreme_bg_color).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new(code).monospace());
    });
}

/// One wrapped line of text with inline formatting.
fn inline(ui: &mut Ui, text: &str, size: f32, heading: bool) {
    let v = ui.visuals();
    let base = if heading { v.strong_text_color() } else { v.text_color() };
    let strong = v.strong_text_color();
    let link = v.hyperlink_color;
    let code_bg = v.extreme_bg_color;
    let prop = FontId::proportional(size);
    let mono = TextStyle::Monospace.resolve(ui.style());
    let fmt = |color: Color32, italics: bool, strike: bool| TextFormat {
        font_id: prop.clone(),
        color,
        italics,
        strikethrough: if strike { Stroke::new(1.0, color) } else { Stroke::NONE },
        ..Default::default()
    };

    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    let (mut bold, mut italic, mut strike) = (false, false, false);
    let mut buf = String::new();
    let flush = |job: &mut LayoutJob, buf: &mut String, bold: bool, italic: bool, strike: bool| {
        if !buf.is_empty() {
            job.append(buf, 0.0, fmt(if bold { strong } else { base }, italic, strike));
            buf.clear();
        }
    };
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match (c, next) {
            ('\\', Some(n)) if "\\`*_~[]()#>-+!".contains(n) => {
                buf.push(n);
                i += 2;
            }
            ('*', Some('*')) | ('_', Some('_')) => {
                flush(&mut job, &mut buf, bold, italic, strike);
                bold = !bold;
                i += 2;
            }
            ('~', Some('~')) => {
                flush(&mut job, &mut buf, bold, italic, strike);
                strike = !strike;
                i += 2;
            }
            ('*', _) => {
                flush(&mut job, &mut buf, bold, italic, strike);
                italic = !italic;
                i += 1;
            }
            ('`', _) => match chars[i + 1..].iter().position(|&x| x == '`') {
                Some(len) => {
                    flush(&mut job, &mut buf, bold, italic, strike);
                    let code: String = chars[i + 1..i + 1 + len].iter().collect();
                    job.append(&code, 0.0, TextFormat { font_id: mono.clone(), color: base, background: code_bg, ..Default::default() });
                    i += len + 2;
                }
                None => {
                    buf.push(c);
                    i += 1;
                }
            },
            ('[', _) => match link_at(&chars, i) {
                Some((label, end)) => {
                    flush(&mut job, &mut buf, bold, italic, strike);
                    let mut f = fmt(link, italic, strike);
                    f.underline = Stroke::new(1.0, link);
                    job.append(&label, 0.0, f);
                    i = end;
                }
                None => {
                    buf.push(c);
                    i += 1;
                }
            },
            _ => {
                buf.push(c);
                i += 1;
            }
        }
    }
    flush(&mut job, &mut buf, bold, italic, strike);
    ui.label(job);
}

/// `[label](url)` starting at `i`: the label and the index after the closing paren.
fn link_at(chars: &[char], i: usize) -> Option<(String, usize)> {
    let close = i + chars[i..].iter().position(|&c| c == ']')?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let end = close + 2 + chars[close + 2..].iter().position(|&c| c == ')')?;
    Some((chars[i + 1..close].iter().collect(), end + 1))
}
