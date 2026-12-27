//! What typing and drawing ask of the whole document: 字数, the order of its paragraphs, what 查找
//! finds, where the comments are, the revisions. Kept per top-level block, so an edit works them out
//! again for the blocks it changed.

use super::review;
use crate::editor::core::{units, units_of, Core, TITLE};
use crate::model::{comment_anchors, Block, BlockId, BlockKind, Document, TrackKind};
use pureoffice_core::changes::PerBlock;
use rustc_hash::FxHashMap as HashMap;
use std::borrow::Cow;
use std::ops::Range;

pub(super) type Match = (BlockId, usize, usize);

/// What is found in a block, and what hides the blocks after it: a folded heading does, down to the
/// next one of its level or above.
struct Found { heading: Option<(u8, bool)>, at: Vec<Match> }

#[derive(Default)]
pub(super) struct Facts {
    words: PerBlock<usize>,
    seen: PerBlock<()>,
    order: HashMap<BlockId, usize>,
    /// For this query, and whether its case counts.
    find: (String, bool, PerBlock<Found>),
    anchors: PerBlock<Vec<(String, BlockId, Range<usize>)>>,
    /// Their labels are in the language of the app (English?).
    revisions: (bool, PerBlock<Vec<review::Change>>),
}

impl Facts {
    pub fn words(&mut self, blocks: &[Block]) -> usize {
        self.words.update(blocks, |b| crate::docinfo::blocks_word_count(std::slice::from_ref(b)));
        self.words.all().iter().sum()
    }

    /// Bring `order` up to date.
    pub fn see_order(&mut self, doc: &Document) {
        if !self.seen.update(&doc.blocks, |_| ()).0.is_empty() || self.order.is_empty() {
            self.order = units(doc).iter().enumerate().map(|(i, u)| (u.id, i)).collect();
        }
    }

    /// Where each paragraph comes in the document.
    pub fn order(&self) -> &HashMap<BlockId, usize> { &self.order }

    /// All matches of `query` in document order: (block, start, end) bytes.
    pub fn find(&mut self, core: &Core, query: &str, case_sensitive: bool) -> Vec<Match> {
        if query.is_empty() { self.find = Default::default(); return vec![] }
        if (self.find.0.as_str(), self.find.1) != (query, case_sensitive) { self.find = (query.to_string(), case_sensitive, Default::default()); }
        let needle = if case_sensitive { query.to_string() } else { query.to_lowercase() };
        self.find.2.update(&core.doc.blocks, |b| Found {
            heading: match b.kind { BlockKind::Heading { level, .. } => Some((level, b.folded)), _ => None },
            at: units_of(b).iter().filter(|u| u.text && u.id != TITLE).flat_map(|u| matches_in(core, u.id, &needle, case_sensitive)).collect(),
        });
        let (mut out, mut hide_below) = (vec![], None);
        for found in self.find.2.all() {
            if hide_below.is_some_and(|below| found.heading.is_none_or(|(level, _)| level > below)) { continue }
            hide_below = found.heading.filter(|h| h.1).map(|h| h.0);
            out.extend_from_slice(&found.at);
        }
        out
    }

    /// Where the text of each comment is; the first place, if there are more.
    pub fn anchors(&mut self, blocks: &[Block]) -> HashMap<&str, (BlockId, usize)> {
        self.anchors.update(blocks, |b| { let mut out = vec![]; comment_anchors(std::slice::from_ref(b), &mut out); out });
        let mut out = HashMap::default();
        for (id, block, range) in self.anchors.all().iter().flatten() { out.entry(id.as_str()).or_insert((*block, range.start)); }
        out
    }

    /// The revisions in the order of the document; what one insertion is made up of is one.
    pub fn revisions(&mut self, blocks: &[Block]) -> Vec<Cow<'_, review::Change>> {
        let english = crate::settings::english();
        if self.revisions.0 != english { self.revisions = (english, Default::default()); }
        self.revisions.1.update(blocks, |b| { let mut out = vec![]; review::changes(std::slice::from_ref(b), &mut out); out });
        review::together(self.revisions.1.all().iter().flatten())
    }
}

fn matches_in(core: &Core, id: BlockId, needle: &str, case_sensitive: bool) -> Vec<Match> {
    let mut matches = vec![];
    let Some(text) = core.text_of(id) else { return matches };
    let lower = (!case_sensitive).then(|| text.text.to_lowercase());
    let hay = lower.as_deref().unwrap_or(&text.text);
    let mut from = 0usize;
    while let Some(at) = hay[from..].find(needle) {
        let start = from + at;
        let end = start + needle.len();
        if end > text.text.len() {
            break;
        }
        let deleted = text.spans().any(|(range, marks)| {
            range.start < end && start < range.end
                && marks.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Del)
        });
        if !deleted {
            matches.push((id, start, end));
        }
        from = end.max(start + 1);
    }
    matches
}
