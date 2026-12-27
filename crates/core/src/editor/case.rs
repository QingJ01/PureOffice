//! 更改大小写 / 全角半角 (Ribbon 开始 › 字体): a text edit over the
//! selection that keeps every run's marks. Byte lengths can change (ß → SS,
//! A → Ａ), so the selection end follows the new text.

use super::core::{Core, EditKind, TITLE, TrackEditError};
use crate::model::*;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseChange {
    /// 全部大写.
    Upper,
    /// 全部小写.
    Lower,
    /// 句首字母大写: the first letter of each sentence, the rest lower.
    Sentence,
    /// 每个单词首字母大写.
    Title,
    /// 切换大小写.
    Toggle,
    /// 半角: full-width ASCII forms and the ideographic space → ASCII.
    HalfWidth,
    /// 全角: printable ASCII and space → full-width forms.
    FullWidth,
}

/// Walks one paragraph's characters; `start` is a sentence start, `prev`
/// the last character (word boundaries).
struct Walk {
    mode: CaseChange,
    start: bool,
    prev: Option<char>,
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '\'' | '’')
}

impl Walk {
    fn new(mode: CaseChange) -> Self {
        Walk { mode, start: true, prev: None }
    }

    fn push(&mut self, c: char, out: &mut String) {
        use CaseChange::*;
        match self.mode {
            Upper => out.extend(c.to_uppercase()),
            Lower => out.extend(c.to_lowercase()),
            Toggle if c.is_uppercase() => out.extend(c.to_lowercase()),
            Toggle if c.is_lowercase() => out.extend(c.to_uppercase()),
            Toggle => out.push(c),
            Sentence => {
                if c.is_alphabetic() {
                    if std::mem::take(&mut self.start) { out.extend(c.to_uppercase()) } else { out.extend(c.to_lowercase()) }
                } else {
                    if matches!(c, '.' | '!' | '?' | '。' | '！' | '？' | '\n') { self.start = true; }
                    out.push(c);
                }
            }
            Title => {
                if c.is_alphabetic() && !self.prev.is_some_and(word_char) { out.extend(c.to_uppercase()) } else if c.is_alphabetic() { out.extend(c.to_lowercase()) } else { out.push(c) }
            }
            HalfWidth => out.push(match c {
                '\u{3000}' => ' ',
                '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
                _ => c,
            }),
            FullWidth => out.push(match c {
                ' ' => '\u{3000}',
                '!'..='~' => char::from_u32(c as u32 + 0xFEE0).unwrap_or(c),
                _ => c,
            }),
        }
        self.prev = Some(c);
    }
}

/// `text[range]` converted run by run; inline objects stay as they are.
pub fn convert(text: &RichText, range: Range<usize>, mode: CaseChange) -> RichText {
    let part = text.slice(range);
    let mut walk = Walk::new(mode);
    let mut out = RichText::default();
    for (span, marks) in part.spans() {
        let s = &part.text[span];
        if marks.inline.is_some() {
            out.push(s, marks.clone());
            continue;
        }
        let mut t = String::with_capacity(s.len());
        s.chars().for_each(|c| walk.push(c, &mut t));
        out.push(&t, marks.clone());
    }
    out
}

impl Core {
    /// 更改大小写 over the selected text of each paragraph (the title
    /// excluded, as for marks). One undo step; refused under 跟踪修订 and
    /// inside pending revisions, whose text belongs to the review.
    pub fn change_case(&mut self, mode: CaseChange) {
        if self.sel.is_collapsed() && self.cell_sel.is_none() {
            return;
        }
        let us = self.units();
        let targets: Vec<(BlockId, Range<usize>)> = if self.cell_sel.is_some() {
            self.cell_text_blocks().into_iter().map(|id| (id, 0..self.len_of(id))).collect()
        } else {
            us.iter().filter(|u| u.text && u.id != TITLE).filter_map(|u| self.range_in(u.id, &us).map(|r| (u.id, r))).collect()
        };
        let targets: Vec<_> = targets.into_iter().filter(|(_, r)| !r.is_empty()).collect();
        let revised = |c: &Core, id: BlockId, r: &Range<usize>| {
            c.block(id).is_some_and(|b| b.move_revision.is_some())
                || c.text_of(id).is_some_and(|t| t.spans().any(|(s, m)| s.start < r.end && r.start < s.end && (m.tracked.is_some() || m.format_revision.is_some())))
        };
        if !targets.is_empty() && (self.doc.tracking.enabled || targets.iter().any(|(id, r)| revised(self, *id, r))) {
            self.reject_track_edit(TrackEditError::Formatting);
            return;
        }
        let edits: Vec<(BlockId, Range<usize>, RichText)> = targets
            .into_iter()
            .filter_map(|(id, r)| {
                let text = self.text_of(id)?;
                let new = convert(text, r.clone(), mode);
                (new.text != text.text[r.clone()]).then_some((id, r, new))
            })
            .collect();
        if edits.is_empty() {
            return;
        }
        self.checkpoint(EditKind::Other);
        for (id, r, new) in edits {
            let end = r.start + new.len();
            if let Some(t) = self.text_mut(id) {
                t.replace(r.clone(), &new);
            }
            for p in [&mut self.sel.anchor, &mut self.sel.head] {
                if p.block == id && p.offset == r.end {
                    p.offset = end;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::core::{Pos, Selection};

    fn core(parts: &[(&str, Marks)]) -> (Core, BlockId) {
        let mut text = RichText::default();
        for (s, m) in parts {
            text.push(s, m.clone());
        }
        let b = Block::new(BlockKind::Text, text);
        let id = b.id;
        (Core::new(Document { blocks: vec![b], ..Default::default() }), id)
    }

    fn run(mode: CaseChange, s: &str) -> String {
        convert(&RichText::plain(s), 0..s.len(), mode).text
    }

    #[test]
    fn modes_convert_text() {
        assert_eq!(run(CaseChange::Upper, "straße ok"), "STRASSE OK");
        assert_eq!(run(CaseChange::Lower, "HeLLo 中文"), "hello 中文");
        assert_eq!(run(CaseChange::Sentence, "hELLO world. tWO? yes"), "Hello world. Two? Yes");
        assert_eq!(run(CaseChange::Title, "don't stop-me NOW"), "Don't Stop-Me Now");
        assert_eq!(run(CaseChange::Toggle, "aBc"), "AbC");
        assert_eq!(run(CaseChange::FullWidth, "A1, b!"), "Ａ１，\u{3000}ｂ！");
        assert_eq!(run(CaseChange::HalfWidth, "Ａ１，\u{3000}ｂ！中"), "A1, b!中");
    }

    #[test]
    fn keeps_marks_moves_selection_and_undoes() {
        let bold = Marks { bold: true, ..Default::default() };
        let (mut c, id) = core(&[("ab", Marks::default()), ("cd", bold.clone()), ("ef", Marks::default())]);
        c.sel = Selection { anchor: Pos::new(id, 1), head: Pos::new(id, 5) };
        c.change_case(CaseChange::FullWidth);
        let t = &c.doc.blocks[0].text;
        assert_eq!(t.text, "aｂｃｄｅf");
        assert_eq!(t.runs.iter().map(|r| r.len).collect::<Vec<_>>(), [4, 6, 4]);
        assert!(t.runs[1].marks.bold);
        assert_eq!((c.sel.anchor.offset, c.sel.head.offset), (1, 13));
        c.change_case(CaseChange::Upper);
        assert_eq!(c.doc.blocks[0].text.text, "aＢＣＤＥf");
        assert!(c.undo());
        assert!(c.undo());
        assert_eq!(c.doc.blocks[0].text.text, "abcdef");
    }

    #[test]
    fn caret_and_tracking_change_nothing() {
        let (mut c, id) = core(&[("abc", Marks::default())]);
        c.sel = Selection::caret(Pos::new(id, 1));
        c.change_case(CaseChange::Upper);
        assert_eq!(c.doc.blocks[0].text.text, "abc");
        c.set_tracking(true, "A");
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 3) };
        c.change_case(CaseChange::Upper);
        assert_eq!(c.doc.blocks[0].text.text, "abc");
        assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
    }

    #[test]
    fn inline_objects_survive() {
        let eq = Marks { inline: Some(crate::docxml::to_inline(InlineKind::Equation("x".into()))), ..Default::default() };
        let (mut c, id) = core(&[("ab", Marks::default()), ("\u{FFFC}", eq.clone()), ("c", Marks::default())]);
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, c.len_of(id)) };
        c.change_case(CaseChange::Upper);
        let t = &c.doc.blocks[0].text;
        assert_eq!(t.text, "AB\u{FFFC}C");
        assert_eq!(t.runs[1].marks, eq);
    }
}
