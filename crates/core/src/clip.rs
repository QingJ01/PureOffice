//! What a copied document (`editor::clip`) looks like to other programs: plain
//! text, and HTML with the formats written on every element, as Word, WPS and
//! browsers read it from the clipboard.

use crate::model::*;
use crate::palette::{self, Rgba};
use std::fmt::Write;

/// A paragraph per line, a table row with tabs between its cells.
pub fn text(blocks: &[Block]) -> String {
    fn walk(blocks: &[Block], out: &mut Vec<String>) {
        for b in blocks {
            match &b.kind {
                BlockKind::Table(t) => out.extend(t.rows.iter().map(|row| row.iter().map(|c| {
                    let mut lines = vec![];
                    walk(&c.blocks, &mut lines);
                    lines.join(" ").replace(['\n', '\t'], " ")
                }).collect::<Vec<_>>().join("\t"))),
                k if k.has_text() || matches!(k, BlockKind::TextBox(_)) && !b.text.is_empty() => out.push(b.text.plain_text()),
                _ => {}
            }
            walk(&b.children, out);
        }
    }
    let mut out = vec![];
    walk(blocks, &mut out);
    out.join("\n")
}

/// `picture`: the address an image is shown from (a `data:` one, what the clipboard's reader can open).
pub fn html(blocks: &[Block], picture: &mut dyn FnMut(&Block) -> Option<String>) -> String {
    let mut out = String::from("<meta charset=\"utf-8\">");
    list(blocks, &mut out, picture);
    out
}

fn hex(c: Rgba) -> String {
    // On white: Word reads no alpha.
    let on = |v: u8| (v as f32 * c.a + 255. * (1. - c.a)).round() as u8;
    format!("#{:02X}{:02X}{:02X}", on(c.r), on(c.g), on(c.b))
}

fn esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

/// Text as HTML keeps it: every space, tab and line break.
fn chars(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev = '\n';
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\n' => out.push_str("<br>"),
            '\t' => out.push_str("<span style=\"white-space:pre;mso-tab-count:1\">\t</span>"),
            ' ' if matches!(prev, ' ' | '\n') || it.peek().is_none_or(|n| *n == '\n') => out.push_str("&nbsp;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{fffc}' => {}
            c => out.push(c),
        }
        prev = c;
    }
    out
}

fn runs(t: &RichText, out: &mut String) {
    for (r, m) in t.spans() {
        let s = match m.inline.as_ref() { Some(i) => i.equation().unwrap_or_default(), None => &t.text[r] };
        if s.is_empty() { continue }
        let ext = m.ext();
        let mut css = String::new();
        if let Some(f) = &m.font { let _ = write!(css, "font-family:'{}';", f.replace(['\'', '"', ';', '<', '&'], "")); }
        if let Some(v) = m.size { let _ = write!(css, "font-size:{v}pt;"); }
        if let Some(c) = m.color_hex.map(|c| format!("#{:06X}", c & 0xFF_FFFF)).or_else(|| m.text_color.as_ref().and_then(|c| palette::text_color(&c.0)).map(hex)) { let _ = write!(css, "color:{c};"); }
        if let Some(c) = m.bg_color.as_ref().and_then(|c| palette::bg_color(&c.0)) { let _ = write!(css, "background-color:{};", hex(c)); }
        if let Some(v) = ext.spacing { let _ = write!(css, "letter-spacing:{v}pt;"); }
        if m.regular() { css.push_str("font-weight:normal;"); }
        let mut tags = vec![];
        if let Some(l) = m.link.as_ref().filter(|l| crate::paste::link_ok(l)) { tags.push(("a", format!(" href=\"{}\"", esc(l)))); }
        if !css.is_empty() { tags.push(("span", format!(" style=\"{css}\""))); }
        for (on, tag) in [(m.bold, "b"), (m.italic, "i"), (m.underline, "u"), (m.strike, "s"), (m.code, "code"), (m.vert == Some(Vert::Superscript), "sup"), (m.vert == Some(Vert::Subscript), "sub"), (ext.ruby.is_some(), "ruby")] {
            if on { tags.push((tag, String::new())); }
        }
        for (tag, attrs) in &tags { let _ = write!(out, "<{tag}{attrs}>"); }
        out.push_str(&chars(s));
        if let Some(r) = &ext.ruby { let _ = write!(out, "<rt>{}</rt>", esc(r)); }
        for (tag, _) in tags.iter().rev() { let _ = write!(out, "</{tag}>"); }
    }
}

/// `style` of a paragraph.
fn para(b: &Block) -> String {
    let p = &b.para;
    let mut css = format!("margin:{}px {}px {}px {}px;", p.space_before, p.indent_right, p.space_after, p.indent_left);
    match b.align { Align::Left => {} Align::Center => css.push_str("text-align:center;"), Align::Right => css.push_str("text-align:right;"), Align::Justify => css.push_str("text-align:justify;") }
    if p.indent_first != 0. { let _ = write!(css, "text-indent:{}px;", p.indent_first); }
    match p.absolute_line_spacing {
        Some(s) => { let _ = write!(css, "line-height:{}pt;mso-line-height-rule:{};", s.twips() as f32 / 20., if matches!(s, AbsoluteLineSpacing::Exact(_)) { "exactly" } else { "at-least" }); }
        None if p.line_spacing > 0. => { let _ = write!(css, "line-height:{}%;", (p.line_spacing * 100.).round()); }
        None => {}
    }
    if let Some(c) = b.bg.as_ref().and_then(|c| palette::block_bg(&c.0)) { let _ = write!(css, "background-color:{};", hex(c)); }
    css
}

fn line(tag: &str, b: &Block, lead: &str, out: &mut String) {
    let _ = write!(out, "<{tag} style=\"{}\">{lead}", para(b));
    if b.text.is_empty() { out.push_str("<br>"); } else { runs(&b.text, out); }
}

fn list(blocks: &[Block], out: &mut String, picture: &mut dyn FnMut(&Block) -> Option<String>) {
    // The list the item before is in.
    let mut open: Option<&str> = None;
    for b in blocks {
        let tag = match b.kind { BlockKind::Bullet => Some("ul"), BlockKind::Ordered { .. } => Some("ol"), _ => None };
        let seq = if let BlockKind::Ordered { seq } = b.kind { seq } else { None };
        if open != tag {
            if let Some(t) = open { let _ = write!(out, "</{t}>"); }
            match (tag, seq) { (Some(t), Some(n)) => { let _ = write!(out, "<{t} start=\"{n}\">"); } (Some(t), None) => { let _ = write!(out, "<{t}>"); } _ => {} }
        }
        match &b.kind {
            BlockKind::Bullet | BlockKind::Ordered { .. } => {
                match seq { Some(n) if open == tag => { let _ = write!(out, "<li value=\"{n}\""); } _ => out.push_str("<li") }
                let _ = write!(out, " style=\"{}\">", para(b));
                runs(&b.text, out);
                list(&b.children, out, picture);
                out.push_str("</li>");
            }
            BlockKind::Text | BlockKind::Heading { .. } | BlockKind::Todo { .. } => {
                let tag = if let BlockKind::Heading { level, .. } = b.kind { format!("h{}", level.clamp(1, 6)) } else { "p".into() };
                line(&tag, b, match b.kind { BlockKind::Todo { done: true } => "☑ ", BlockKind::Todo { .. } => "☐ ", _ => "" }, out);
                let _ = write!(out, "</{tag}>");
                if !b.children.is_empty() {
                    out.push_str("<div style=\"margin-left:24px\">");
                    list(&b.children, out, picture);
                    out.push_str("</div>");
                }
            }
            BlockKind::Code { lang, .. } => {
                let lang = lang.to_lowercase().replace(|c: char| !c.is_alphanumeric() && !matches!(c, '+' | '#' | '-'), "-");
                let _ = write!(out, "<pre><code class=\"language-{lang}\">{}</code></pre>", esc(&b.text.plain_text()));
            }
            BlockKind::Quote => {
                out.push_str("<blockquote>");
                list(&b.children, out, picture);
                out.push_str("</blockquote>");
            }
            BlockKind::Callout { bg, .. } => {
                let _ = write!(out, "<div style=\"padding:8px;background-color:{}\">", bg.as_ref().and_then(|c| palette::callout_bg(&c.0)).map_or_else(|| "#F2F3F5".into(), hex));
                list(&b.children, out, picture);
                out.push_str("</div>");
            }
            BlockKind::Grid | BlockKind::Column { .. } => list(&b.children, out, picture),
            BlockKind::Divider => out.push_str("<hr>"),
            BlockKind::PageBreak => out.push_str("<br clear=\"all\" style=\"page-break-before:always\">"),
            BlockKind::Image { width, height, caption, .. } => if let Some(src) = picture(b) {
                let _ = write!(out, "<p style=\"{}\"><img src=\"{}\"", para(b), esc(&src));
                for (k, v) in [("width", width), ("height", height)] { if let Some(v) = v { let _ = write!(out, " {k}=\"{}\"", v.round()); } }
                if let Some(c) = caption { let _ = write!(out, " alt=\"{}\"", esc(c)); }
                out.push_str("></p>");
            }
            BlockKind::TextBox(_) if !b.text.is_empty() => {
                out.push_str("<p style=\"margin:0px\">");
                runs(&b.text, out);
                out.push_str("</p>");
            }
            BlockKind::Table(t) => table(b, t, out, picture),
            _ => {}
        }
        open = tag;
    }
    if let Some(t) = open { let _ = write!(out, "</{t}>"); }
}

fn table(b: &Block, t: &Table, out: &mut String, picture: &mut dyn FnMut(&Block) -> Option<String>) {
    let ext = b.ext();
    let look = ext.table.as_ref();
    let plain = crate::table_style::is_plain(look);
    let side = match b.align { Align::Center => "margin:0 auto;", Align::Right => "margin:0 0 0 auto;", _ => "" };
    let _ = write!(out, "<table{} cellspacing=\"0\" cellpadding=\"4\" style=\"border-collapse:collapse;{side}\"><colgroup>", if plain { "" } else { " border=\"1\"" });
    for w in &t.col_widths { let _ = write!(out, "<col width=\"{}\">", w.round()); }
    out.push_str("</colgroup>");
    for (r, row) in t.rows.iter().enumerate() {
        if r == 0 { out.push_str(if t.header_rows > 0 { "<thead>" } else { "<tbody>" }); } else if r == t.header_rows { out.push_str("</thead><tbody>"); }
        out.push_str("<tr>");
        for (c, cell) in row.iter().enumerate().filter(|(_, c)| !c.is_covered()) {
            let l = look.map(|l| crate::table_style::cell_look(t, l, r, c)).unwrap_or_default();
            out.push_str("<td");
            if cell.colspan > 1 { let _ = write!(out, " colspan=\"{}\"", cell.colspan); }
            if cell.rowspan > 1 { let _ = write!(out, " rowspan=\"{}\"", cell.rowspan); }
            let line = cell.border.as_ref().and_then(|c| palette::text_color(&c.0)).map(hex).or(l.border.map(|c| format!("#{c:06X}"))).unwrap_or_else(|| "#BFBFBF".into());
            let mut css = if plain && cell.border.is_none() { "border:none;".to_string() } else { format!("border:0.5pt solid {line};") };
            if let Some(c) = cell.bg.as_ref().and_then(|c| palette::block_bg(&c.0)).map(hex).or(l.fill.map(|c| format!("#{c:06X}"))) { let _ = write!(css, "background-color:{c};"); }
            if let Some(v) = &cell.valign { let _ = write!(css, "vertical-align:{};", esc(v)); }
            if let Some(c) = l.text { let _ = write!(css, "color:#{c:06X};"); }
            if l.bold { css.push_str("font-weight:bold;"); }
            let _ = write!(out, " style=\"{css}\">");
            list(&cell.blocks, out, picture);
            out.push_str("</td>");
        }
        out.push_str("</tr>");
    }
    out.push_str(if t.rows.len() <= t.header_rows { "</thead></table>" } else { "</tbody></table>" });
}
