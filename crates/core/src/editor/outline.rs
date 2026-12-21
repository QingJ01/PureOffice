//! 大纲视图: a heading's section (the heading and what follows it up to the
//! next heading of its level or higher), moved up / down past its sibling
//! sections, and headings promoted / demoted. Top-level blocks only.

use super::core::{Core, DropPlace};
use crate::model::{BlockId, BlockKind};
use std::ops::Range;

pub const MAX_LEVEL: u8 = 9;

fn level(kind: &BlockKind) -> Option<u8> {
    match kind { BlockKind::Heading { level, .. } => Some(*level), _ => None }
}

impl Core {
    /// Top-level indices of the section heading `id` leads.
    pub fn section_range(&self, id: BlockId) -> Option<Range<usize>> {
        let blocks = &self.doc.blocks;
        let i = blocks.iter().position(|b| b.id == id)?;
        let l = level(&blocks[i].kind)?;
        let end = blocks[i + 1..].iter().position(|b| level(&b.kind).is_some_and(|x| x <= l)).map_or(blocks.len(), |n| i + 1 + n);
        Some(i..end)
    }

    /// 上移 / 下移: the whole section past its previous / next sibling
    /// section (same level, same parent). False at either end.
    pub fn move_section(&mut self, id: BlockId, up: bool) -> bool {
        let Some(r) = self.section_range(id) else { return false };
        let blocks = &self.doc.blocks;
        let l = level(&blocks[r.start].kind).unwrap_or(1);
        let (target, place) = if up {
            let Some(j) = blocks[..r.start].iter().rposition(|b| level(&b.kind).is_some_and(|x| x <= l)) else { return false };
            if level(&blocks[j].kind) != Some(l) { return false; }
            (blocks[j].id, DropPlace::Before)
        } else {
            let Some(next) = blocks.get(r.end).filter(|b| level(&b.kind) == Some(l)) else { return false };
            let Some(nr) = self.section_range(next.id) else { return false };
            (self.doc.blocks[nr.end - 1].id, DropPlace::After)
        };
        let ids: Vec<BlockId> = self.doc.blocks[r].iter().map(|b| b.id).collect();
        self.move_blocks(&ids, target, place)
    }

    /// 升级 (`delta` < 0) / 降级 a heading, staying within 1..=`MAX_LEVEL`.
    pub fn shift_heading(&mut self, id: BlockId, delta: i8) -> bool {
        let Some(BlockKind::Heading { level: old, seq_auto }) = self.block(id).map(|b| b.kind.clone()) else { return false };
        let new = (old as i8 + delta).clamp(1, MAX_LEVEL as i8) as u8;
        if new == old { return false; }
        self.turn_into(&[id], BlockKind::Heading { level: new, seq_auto });
        self.block(id).is_some_and(|b| level(&b.kind) == Some(new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, Document, RichText};

    fn h(level: u8, text: &str) -> Block { Block::new(BlockKind::Heading { level, seq_auto: false }, RichText::plain(text)) }

    fn texts(c: &Core) -> Vec<String> { c.doc.blocks.iter().map(|b| b.text.text.clone()).collect() }

    #[test]
    fn sections_move_past_their_siblings_and_headings_shift() {
        let doc = Document { blocks: vec![Block::text("引言"), h(1, "一"), Block::text("一正文"), h(2, "一.1"), Block::text("一.1正文"), h(2, "一.2"), h(1, "二"), Block::text("二正文")], ..Default::default() };
        let mut c = Core::new(doc);
        let ids: Vec<_> = c.doc.blocks.iter().map(|b| b.id).collect();
        assert_eq!(c.section_range(ids[1]), Some(1..6));
        assert_eq!(c.section_range(ids[3]), Some(3..5));
        // 二 moves above 一 with its body; 一 then moves back down.
        assert!(c.move_section(ids[6], true));
        assert_eq!(texts(&c), ["引言", "二", "二正文", "一", "一正文", "一.1", "一.1正文", "一.2"]);
        assert!(!c.move_section(ids[6], true), "nothing above the first sibling");
        assert!(c.move_section(ids[6], false));
        assert_eq!(texts(&c), ["引言", "一", "一正文", "一.1", "一.1正文", "一.2", "二", "二正文"]);
        // A subsection stays under its parent.
        assert!(!c.move_section(ids[3], true));
        assert!(c.move_section(ids[3], false));
        assert_eq!(texts(&c), ["引言", "一", "一正文", "一.2", "一.1", "一.1正文", "二", "二正文"]);
        assert!(!c.move_section(ids[3], false), "the next heading is the parent's sibling");
        c.undo();
        assert_eq!(texts(&c)[3], "一.1");
        // Promote / demote.
        assert!(c.shift_heading(ids[3], -1));
        assert_eq!(c.block(ids[3]).unwrap().kind, BlockKind::Heading { level: 1, seq_auto: false });
        assert!(!c.shift_heading(ids[3], -1));
        assert!(c.shift_heading(ids[3], 2));
        assert_eq!(c.section_range(ids[1]), Some(1..6));
        assert!(!c.shift_heading(ids[2], 1), "body text is not a heading");
    }
}
