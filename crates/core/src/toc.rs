//! 目录: a `Raw { tag: "toc" }` block (`<toc levels="1-3"/>`, DOCX `TOC`) the
//! writer fills with headings and page numbers when it lays out.

use crate::model::*;

pub const TAG: &str = "toc";

/// A 目录 of 标题 1 to `levels`.
pub fn block(levels: u8) -> Block { Block::new(BlockKind::Raw { tag: TAG.into(), xml: format!("<toc levels=\"1-{}\"/>", levels.clamp(1, 9)) }, RichText::default()) }

pub fn is_toc(b: &Block) -> bool { matches!(&b.kind, BlockKind::Raw { tag, .. } if tag == TAG) }

/// The deepest heading level of the `levels` attribute (3 when missing).
pub fn levels(xml: &str) -> u8 {
    xml.split("levels=\"").nth(1).and_then(|s| s.split('"').next()).and_then(|v| v.rsplit('-').next()).and_then(|v| v.trim().parse().ok()).unwrap_or(3u8).clamp(1, 9)
}

/// The DOCX field code: outline levels, links, no page numbers on the web.
pub fn instr(levels: u8) -> String { format!("TOC \\o \"1-{}\" \\h \\z \\u", levels.clamp(1, 9)) }

/// A `TOC` field code's deepest level; `None` for another field, and for a
/// list of figures or tables (`\c`, `\a`).
pub fn parse_instr(instr: &str) -> Option<u8> {
    let mut words = instr.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("TOC") { return None; }
    let words: Vec<&str> = words.collect();
    if words.iter().any(|w| matches!(*w, "\\c" | "\\C" | "\\a" | "\\A")) { return None; }
    let Some(at) = words.iter().position(|w| w.eq_ignore_ascii_case("\\o")) else { return Some(3) };
    // `\o` alone takes every level.
    Some(words.get(at + 1).filter(|w| !w.starts_with('\\')).and_then(|w| w.trim_matches(['"', '“', '”']).rsplit('-').next()?.parse().ok()).unwrap_or(9u8).clamp(1, 9))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_field_codes() {
        for n in 1..=9 {
            let BlockKind::Raw { xml, .. } = &block(n).kind else { panic!() };
            assert_eq!((levels(xml), parse_instr(&instr(n))), (n, Some(n)));
        }
        assert_eq!((levels("<toc/>"), levels("<toc levels=\"2\"/>")), (3, 2));
        assert_eq!(parse_instr(" toc \\h \\z \\t \"标题 1,1\" "), Some(3));
        assert_eq!(parse_instr("TOC \\o \\h"), Some(9));
        for other in ["TOC \\h \\z \\c \"图\"", "PAGE", "TOCFOO \\o", ""] { assert_eq!(parse_instr(other), None, "{other}"); }
    }
}
