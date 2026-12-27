//! Measured blocks (`layout::lay`) go on pages here, and after an edit only
//! what changed is measured and placed again.
//!
//! A page depends on where it starts (`Start`: the line it begins with and what
//! is carried over from the page before) and on the blocks from there on, one
//! past its end at most. So after a change the pages before the one it is on
//! stay, and placing goes on until a page starts exactly as one did before with
//! nothing changed after it: the pages from there on are the old ones, further
//! down. Everything that reaches further than that is a change of its own
//! before placing begins: a block showing a number that is another one now
//! (equations, notes), a 目录 or 索引 with more or fewer lines, a picture whose
//! file changed. The numbers of a list count on to its end: the items after a
//! change stay where they are and only have their markers rewritten, unless the
//! numbers take more or less room now. Sections that come, go or change the size
//! of a page place the whole document again, with the blocks as they were measured.
//!
//! A long document opens in parts: its first blocks are laid out as if they
//! were all of it, and the next ones are a change at their end.

use super::layout::*;
use super::notes::{self, Endnote};
use crate::model::{Block, BlockId, BlockKind, Document, ImageWrap, SectionBreak};
use crate::page::PageSetup;
use pureoffice_core::changes::{Change, apply, changes};
use std::ops::Range;
use std::sync::Arc;

/// The fonts and language text is measured with, which neither it nor its style says.
pub type Shaping = (&'static str, &'static str, f32, bool);

/// Counts on through blocks: what the first number in each paragraph is.
pub type Count<'a> = &'a dyn Fn(&[Block], &mut Numbers, &mut u32);

/// Flow `doc` into pages for `setup`, from nothing.
#[cfg(test)]
pub fn paginate(doc: &Document, setup: &PageSetup, measure: Measure) -> Pages {
    let mut pages = Pages::default();
    let news = pages.look(doc, usize::MAX, &Arc::new(setup.clone()), Default::default(), None, &|_, _, _| {});
    pages.place(news, measure);
    pages
}

/// Where a page starts, and what placing goes on with from there.
#[derive(Clone, Debug, Default, PartialEq)]
struct Start {
    /// The top-level block, the chunk of it and the line of that.
    at: (usize, usize, usize),
    /// The chunk was begun on the page before, though maybe no line of it fit.
    continued: bool,
    own: Option<Arc<Own>>,
    /// The notes of the block that are on a page already.
    seen: Vec<usize>,
    /// Not a page of its own: the notes the one before had no room for.
    rest: bool,
}

/// Lines broken for another width than the chunk was measured for: beside a
/// picture, or begun in another column.
#[derive(Clone, Debug, PartialEq)]
struct Own { lines: Vec<Line>, indent_right: f32, width: f32 }

impl Start {
    /// Whether everything after goes the same way. `shift` is how much further
    /// down the block of `self` is now.
    fn same(&self, now: &Start, shift: isize) -> bool {
        !self.rest && self.at.0.wrapping_add_signed(shift) == now.at.0 && (self.at.1, self.at.2) == (now.at.1, now.at.2)
            && self.continued == now.continued && self.own == now.own && self.seen == now.seen
    }

    fn moved(&self, shift: isize) -> Start { Start { at: (self.at.0.wrapping_add_signed(shift), self.at.1, self.at.2), ..self.clone() } }
}

/// What is known about a page besides what is on it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Sheet {
    start: Start,
    headings: Vec<Block>,
    ends: Vec<Endnote>,
}

/// A section: the blocks before the 分节符 `id`, or the document's last ones.
/// `block` is that 分节符, if it is laid out already.
#[derive(Clone, Debug)]
struct Part { id: Option<BlockId>, block: Option<Block>, setup: Arc<PageSetup>, room: (f32, f32), tops: Range<usize> }

/// Sections that follow each other on the same page, from a page of their own on.
#[derive(Clone, Debug, Default)]
struct Plan {
    parts: Vec<Part>,
    /// 分栏: each column is (x, width) inside the text area; blocks measure at
    /// the first column's width and remeasure in a column of another width.
    cols: Vec<(f32, f32)>,
    pages: Range<usize>,
}

impl Plan {
    fn tops(&self) -> Range<usize> { self.parts[0].tops.start..self.parts[self.parts.len() - 1].tops.end }

    /// With the 分节符 at its end.
    fn all(&self) -> Range<usize> { let t = self.tops(); t.start..t.end + usize::from(self.parts.last().is_some_and(|p| p.block.is_some())) }

    fn is_empty(&self) -> bool { self.parts.iter().all(|p| p.tops.is_empty()) }

    /// The room its blocks are measured for.
    fn column(&self) -> (f32, f32) { (self.cols[0].1, self.parts[0].room.1) }

    fn part_of(&self, top: usize) -> usize { self.parts.partition_point(|p| p.tops.end <= top).min(self.parts.len() - 1) }

    /// The same sections on the same paper.
    fn alike(&self, old: &Plan) -> bool {
        self.cols == old.cols && self.parts.len() == old.parts.len() && self.parts.iter().zip(&old.parts).all(|(a, b)| a.id == b.id && a.room == b.room)
    }

    fn blank(&self) -> Page { let p = &self.parts[0]; Page { setup: p.setup.clone(), content_w: p.room.0, content_h: p.room.1, ..Default::default() } }

    /// The sections with something on a page: its headers and size are the first one's.
    fn own(&self, page: &mut Page, parts: &[usize]) {
        let first = &self.parts[parts[0]];
        page.section_targets = parts.iter().map(|&p| self.parts[p].id).collect();
        page.section_id = first.id;
        page.setup = first.setup.clone();
        (page.content_w, page.content_h) = first.room;
    }
}

fn same_page_geometry(a: &PageSetup, b: &PageSetup) -> bool {
    // 分栏 is page geometry here: a continuous break that changes the
    // column count starts a new page.
    a.size_px() == b.size_px() && a.margins == b.margins && a.columns == b.columns
}

/// The last layout, for the next one: a list with an entry per top-level block
/// each, and one per page.
#[derive(Clone, Debug, Default)]
pub struct Kept {
    shaping: Shaping,
    blocks: Vec<Block>,
    /// `has::*` of each.
    flags: Vec<u8>,
    /// How many have each flag.
    with: [usize; 8],
    /// What each shows if it is a numbered item.
    items: Vec<Item>,
    laid: Vec<Arc<Laid>>,
    generated: Generated,
    /// The same with the blocks that aren't laid out yet, which a 目录 has room for from the start.
    shown: Generated,
    /// Some weren't.
    partly: bool,
    /// The empty paragraph that stood for the marks waiting at the caret.
    waiting: Option<usize>,
    plans: Vec<Plan>,
    setup: Arc<PageSetup>,
    sheets: Vec<Sheet>,
    /// The endnotes, and how many pages they take after the others.
    ends: Vec<Endnote>,
    tail: usize,
    /// Blocks measured and pages placed by the last layout.
    #[cfg(test)]
    pub work: (usize, usize),
    /// What `place` returned.
    #[cfg(test)]
    pub told: bool,
}

impl Kept {
    /// Whether the next layout goes on from the same things.
    #[cfg(test)]
    pub fn equals(&self, other: &Kept) -> Result<(), String> {
        if self.flags != other.flags || self.with != other.with || self.items != other.items || self.generated != other.generated { return Err(format!("what blocks hold differs: {:?} {:?}, {:?} {:?}", self.with, self.generated, other.with, other.generated)); }
        if self.ends != other.ends || self.tail != other.tail || self.laid.len() != other.laid.len() { return Err("endnotes differ".into()); }
        for (i, (a, b)) in self.laid.iter().zip(&other.laid).enumerate() { if a.room != b.room || a.numbers != b.numbers || !a.goes_like(b) { return Err(format!("block {i} is measured another way:\n{a:?}\n{b:?}")); } }
        for (i, (a, b)) in self.sheets.iter().zip(&other.sheets).enumerate() { if a != b { return Err(format!("page {i} starts another way:\n{a:?}\n{b:?}")); } }
        for (a, b) in self.plans.iter().zip(&other.plans) { if a.pages != b.pages || !a.alike(b) || a.all() != b.all() { return Err(format!("sections differ:\n{a:?}\n{b:?}")); } }
        Ok(())
    }

    fn has(&self, flag: u8) -> bool { self.with[flag.trailing_zeros() as usize] > 0 }

    fn tops_with(&self, flags: u8) -> impl Iterator<Item = usize> + '_ { self.flags.iter().enumerate().filter(move |(_, f)| **f & flags != 0).map(|(i, _)| i) }

    fn count(&mut self, block: &Block, flags: u8, by: usize) {
        for (k, n) in self.with.iter_mut().enumerate() { if flags & 1 << k != 0 { *n = n.wrapping_add(by); } }
        if flags & has::HEADING != 0 { count_headings(block, &mut self.generated.headings, by); }
    }

    /// Number the lists that `changes`, which made `gone` of some blocks, are in or
    /// next to; `all` has the blocks that aren't laid out yet as well. Returns the
    /// blocks that show another number now, or keep other room for it.
    fn number(&mut self, changes: &[Change], gone: &[Block], all: &[Block]) -> Vec<usize> {
        let had = apply(&mut self.items, changes, |_| Item { n: 0, w: 0. });
        let seq = |b: &Block| if let BlockKind::Ordered { seq } = b.kind { Some(seq) } else { None };
        // Another text leaves the numbers as they are.
        let (mut at, mut lists) = (0, vec![]);
        for c in changes {
            let was = at..at + c.old.len();
            at = was.end;
            if gone[was.clone()].iter().map(seq).eq(self.blocks[c.new.clone()].iter().map(seq)) { self.items[c.new.clone()].copy_from_slice(&had[was]); } else { lists.push(c.new.clone()); }
        }
        // The rest of a list may be laid out later, but its numbers have their room from the start.
        if all.len() > self.blocks.len() || self.partly { lists.push(self.blocks.len()..self.blocks.len()); }
        let (mut out, mut done) = (vec![], 0);
        for c in lists {
            let (mut from, mut to) = (c.start.max(done), c.end.max(done));
            while from > done && self.flags[from - 1] & has::NUMBER != 0 { from -= 1; }
            while to < all.len() && is_numbered(&all[to]) { to += 1; }
            for (i, item) in (from..self.blocks.len()).zip(items(&all[from..to], 0)) { if self.items[i] != item { self.items[i] = item; out.push(i); } }
            done = to.min(self.blocks.len());
        }
        out
    }

    /// The pages that start in a top-level block, and the one before, which it may begin on.
    fn pages_of(&self, top: usize) -> Range<usize> {
        let mut first = self.sheets.partition_point(|s| s.start.at < (top, 0, 0)).saturating_sub(1);
        while first > 0 && self.sheets[first].start.rest { first -= 1; }
        first..self.sheets.partition_point(|s| s.start.at.0 <= top)
    }

    /// Sections and which of them share pages.
    fn plan(&self, setup: &Arc<PageSetup>, last: Option<BlockId>) -> Vec<Plan> {
        let mut known = self.plans.iter().flat_map(|p| &p.parts);
        let mut part = |id: Option<BlockId>, block: Option<&Block>, tops: Range<usize>| {
            let known = known.next();
            let setup = match block.map(|b| &b.kind) {
                Some(BlockKind::Section { setup, .. }) => known.filter(|p| p.block.as_ref().zip(block).is_some_and(|(a, b)| a.same(b))).map_or_else(|| Arc::new((**setup).clone()), |p| p.setup.clone()),
                _ => setup.clone(),
            };
            Part { id, block: block.cloned(), room: (setup.content_w(), setup.content_h()), setup, tops }
        };
        let (mut parts, mut from) = (vec![], 0);
        for i in self.tops_with(has::SECTION) {
            let b = &self.blocks[i];
            if matches!(b.kind, BlockKind::Section { .. }) { parts.push(part(Some(b.id), Some(b), from..i)); from = i + 1; }
        }
        parts.push(part(last, None, from..self.blocks.len()));
        let mut plans: Vec<Plan> = vec![];
        for part in parts {
            if let Some(plan) = plans.last_mut() && part.setup.section_start == SectionBreak::Continuous && same_page_geometry(&plan.parts[0].setup, &part.setup) {
                plan.parts.push(part);
            } else {
                let cols = part.setup.columns.as_ref().filter(|c| c.count > 1).map(|c| c.layout(part.room.0)).unwrap_or_else(|| vec![(0., part.room.0)]);
                plans.push(Plan { parts: vec![part], cols, pages: 0..0 });
            }
        }
        plans
    }
}

fn count_headings(block: &Block, of: &mut [usize; 9], by: usize) {
    each_below(block, &mut |b| if let BlockKind::Heading { level, .. } = b.kind { let n = &mut of[level.clamp(1, 9) as usize - 1]; *n = n.wrapping_add(by); });
}

/// Where a part of about `amount` bytes of text that begins at block `from` ends.
pub fn part(blocks: &[Block], from: usize, amount: usize) -> usize {
    let mut sum = 0;
    blocks[from..].iter().position(|b| { each_below(b, &mut |b| sum += 64 + b.text.len()); sum >= amount }).map_or(blocks.len(), |i| from + i + 1)
}

/// What `look` found: which blocks changed, and whether the sections are still where they were.
pub struct News { changes: Vec<Change>, numbered: Vec<usize>, sections: bool, renumbered: bool, indexed: bool, waiting: Option<usize>, setup: Arc<PageSetup>, last: Option<BlockId> }

/// `changes`, and the blocks at `tops` as well (positions in the new version, in order).
fn also(changes: Vec<Change>, tops: Vec<usize>) -> Vec<Change> {
    let (mut out, mut shift) = (Vec::<Change>::new(), 0isize);
    let mut push = |c: Change| match out.last_mut() {
        Some(last) if last.old.end == c.old.start && last.new.end == c.new.start => { last.old.end = c.old.end; last.new.end = c.new.end; }
        _ => out.push(c),
    };
    let mut tops = tops.into_iter().peekable();
    for c in changes {
        while let Some(i) = tops.next_if(|i| *i < c.new.start) { let old = i.wrapping_add_signed(-shift); push(Change { old: old..old + 1, new: i..i + 1 }); }
        while tops.next_if(|i| *i < c.new.end).is_some() {}
        shift += c.new.len() as isize - c.old.len() as isize;
        push(c);
    }
    for i in tops { let old = i.wrapping_add_signed(-shift); push(Change { old: old..old + 1, new: i..i + 1 }); }
    out
}

/// Where the block that was at `old` is now, unless it changed.
fn now_at(changes: &[Change], old: usize) -> Option<usize> {
    let passed = changes.iter().take_while(|c| c.old.end <= old);
    let at = old.wrapping_add_signed(passed.map(|c| c.new.len() as isize - c.old.len() as isize).sum());
    changes.iter().all(|c| !c.old.contains(&old)).then_some(at)
}

impl Pages {
    /// First half of a layout: what changed in the document since the last one.
    /// After it the equations and footnotes have their numbers, which the
    /// measuring that `place` does may ask for. `waiting` is the empty
    /// paragraph that stands for the marks waiting at the caret, if one does.
    /// Only the first `upto` blocks are laid out, where they will be once the rest is.
    pub fn look(&mut self, doc: &Document, upto: usize, setup: &Arc<PageSetup>, shaping: Shaping, waiting: Option<usize>, equations: Count) -> News {
        let (now, later) = doc.blocks.split_at(upto.min(doc.blocks.len()));
        // The section they end in has its 分节符 further down.
        let (last, setup) = later.iter().find_map(|b| if let BlockKind::Section { setup, .. } = &b.kind { Some((Some(b.id), Arc::new((**setup).clone()))) } else { None }).unwrap_or_else(|| (None, setup.clone()));
        if self.kept.shaping != shaping || self.pages.len() != self.kept.sheets.len() + self.kept.tail { *self = Pages::default(); }
        let kept = &mut self.kept;
        kept.shaping = shaping;
        let changes = changes(&kept.blocks, now);
        let gone = apply(&mut kept.blocks, &changes, |i| now[i].clone());
        let gone_flags = apply(&mut kept.flags, &changes, |i| contents(&doc.blocks[i]));
        let numbered = kept.number(&changes, &gone, &doc.blocks);
        let partly = !later.is_empty() | std::mem::replace(&mut kept.partly, !later.is_empty());
        let mut touched = 0;
        for (b, &f) in gone.iter().zip(&gone_flags) { kept.count(b, f, usize::MAX); touched |= f; }
        for i in changes.iter().flat_map(|c| c.new.clone()) { let f = kept.flags[i]; kept.count(&doc.blocks[i], f, 1); touched |= f; }
        let (mut at, mut sections) = (0, true);
        if touched & has::SECTION != 0 {
            let ids = |blocks: &[Block]| blocks.iter().filter(|b| matches!(b.kind, BlockKind::Section { .. })).map(|b| b.id).collect::<Vec<_>>();
            for c in &changes { sections &= ids(&gone[at..at + c.old.len()]) == ids(&doc.blocks[c.new.clone()]); at += c.old.len(); }
        }
        let count = |kept: &Kept, flag: u8, from: u32, count: Count| {
            let (mut map, mut n) = (Numbers::default(), from);
            for i in kept.tops_with(flag) { count(std::slice::from_ref(&doc.blocks[i]), &mut map, &mut n); }
            Arc::new(map)
        };
        if touched & has::EQUATION != 0 { self.eq_nos = count(kept, has::EQUATION, 0, equations); }
        if touched & has::NOTE != 0 { self.note_nos = count(kept, has::NOTE, 1, &notes::number); }
        if touched & has::ENTRY != 0 || partly {
            let mut entries = vec![];
            for i in kept.tops_with(has::ENTRY) { pureoffice_core::index::entries_in(&now[i], &mut entries); }
            for b in later { pureoffice_core::index::entries_in(b, &mut entries); }
            kept.generated.index_lines = pureoffice_core::index::build(entries.into_iter().map(|(e, ..)| (e, 0))).len();
        }
        let mut shown = kept.generated;
        for b in later { count_headings(b, &mut shown.headings, 1); }
        let indexed = shown != std::mem::replace(&mut kept.shown, shown);
        News { sections, renumbered: touched & (has::EQUATION | has::NOTE) != 0, indexed, waiting, setup, last, changes, numbered }
    }

    /// Second half: measure what changed and put it on pages. Returns whether
    /// a heading is another one or on another page now.
    pub fn place(&mut self, news: News, measure: Measure) -> bool {
        let News { changes, numbered, sections, renumbered, indexed, waiting, setup, last } = news;
        let kept = &mut self.kept;
        let mut plans = kept.plan(&setup, last);
        let alike = sections && plans.len() == kept.plans.len() && plans.iter().zip(&kept.plans).all(|(a, b)| a.alike(b));
        let waited = kept.waiting.take().and_then(|i| now_at(&changes, i));
        kept.waiting = waiting;

        // Measure: the blocks that changed …
        let mut meter = Meter::new(measure);
        let (generated, numbers) = (kept.shown, [&*self.eq_nos, &*self.note_nos]);
        for i in changes.iter().flat_map(|c| c.old.clone()) { meter.know(&kept.laid[i]); }
        let mut rooms = vec![];
        for p in &plans { rooms.push((p.all().end, p.column())); }
        let room = |i: usize| rooms[rooms.partition_point(|r| r.0 <= i)].1;
        let (blocks, items) = (&kept.blocks, &kept.items);
        let mut gone = apply(&mut kept.laid, &changes, |i| Arc::new(lay(&blocks[i], items[i], room(i), generated, numbers, &mut meter)));
        let mut fresh: Vec<usize> = changes.iter().flat_map(|c| c.new.clone()).collect();
        // … a number as wide as before is another marker in the same place …
        let mut markers = rustc_hash::FxHashMap::default();
        let mut wider = vec![];
        for i in numbered {
            if fresh.binary_search(&i).is_ok() { continue }
            if kept.laid[i].item.w != kept.items[i].w { wider.push(i); continue }
            markers.insert(kept.blocks[i].id, (i, Arc::make_mut(&mut kept.laid[i]).renumber(kept.items[i])));
        }
        // … and those that come out another way because of something else.
        let (mut again, mut moved) = (vec![], vec![]);
        for i in 0..kept.laid.len() {
            let (laid, f) = (&kept.laid[i], kept.flags[i]);
            let changed = !alike && laid.room != room(i) || waiting == Some(i) || waited == Some(i) || wider.binary_search(&i).is_ok()
                || f & has::GENERATED != 0 && indexed
                || f & has::PICTURE != 0 && !pictures_fit(laid)
                || f & (has::EQUATION | has::NOTE) != 0 && renumbered && laid.numbers.iter().zip(numbers).any(|(own, now)| own.iter().any(|(id, n)| now.get(id) != Some(n)));
            if !changed || fresh.binary_search(&i).is_ok() { continue }
            meter.know(laid);
            let now = Arc::new(lay(&kept.blocks[i], kept.items[i], room(i), generated, numbers, &mut meter));
            if !now.goes_like(laid) { moved.push(i); }
            again.push(i);
            gone.push(std::mem::replace(&mut kept.laid[i], now));
        }
        fresh.extend(again);
        for l in &gone {
            for (id, _) in &l.inlines { self.inlines.remove(id); }
            for (id, _) in &l.table_rows { self.table_rows.remove(id); }
        }
        for &i in &fresh { let l = &kept.laid[i]; self.inlines.extend(l.inlines.iter().cloned()); self.table_rows.extend(l.table_rows.iter().cloned()); }
        #[cfg(test)]
        { kept.work = (fresh.len(), 0); }
        let changes = also(changes, moved);

        // Place, flow by flow: `regions` are the old pages that make way for new ones.
        let mut regions: Vec<Region> = vec![];
        let mut at = 0;
        let mut shift = 0isize;
        if alike {
            for (plan, old) in plans.iter_mut().zip(&kept.plans) {
                let first = regions.len();
                let (new_all, old_all) = (plan.all(), old.all());
                let own: Vec<Change> = changes.iter().filter_map(|c| {
                    let clip = |r: &Range<usize>, of: &Range<usize>| { let s = r.start.clamp(of.start, of.end); s..r.end.clamp(s, of.end) };
                    let c = Change { old: clip(&c.old, &old_all), new: clip(&c.new, &new_all) };
                    (!c.old.is_empty() || !c.new.is_empty()).then_some(c)
                }).collect();
                let mut flow = Flowing::new(plan, &kept.laid, &mut meter);
                if own.is_empty() {
                } else if plan.is_empty() || old.is_empty() {
                    flow.all();
                    shift += new_all.len() as isize - old_all.len() as isize;
                    regions.push(Region { old: old.pages.clone(), new: flow.out, shift });
                } else {
                    flow.again(&own, &kept.sheets, old.pages.clone(), &mut shift, &mut regions);
                }
                let len = old.pages.len() + regions[first..].iter().map(|r| r.new.len()).sum::<usize>() - regions[first..].iter().map(|r| r.old.len()).sum::<usize>();
                plan.pages = at..at + len;
                at += len;
            }
        } else {
            let mut out = vec![];
            for plan in &mut plans {
                let mut flow = Flowing::new(plan, &kept.laid, &mut meter);
                flow.all();
                let new = flow.out;
                plan.pages = out.len()..out.len() + new.len();
                out.extend(new);
            }
            regions.push(Region { old: 0..kept.sheets.len(), new: out, shift: 0 });
        }
        #[cfg(test)]
        { kept.work.1 = regions.iter().map(|r| r.new.len()).sum(); }
        let headings = self.splice(regions);
        if let (Some(from), Some(to)) = (markers.values().map(|m| m.0).min(), markers.values().map(|m| m.0).max()) {
            let on = self.kept.pages_of(from).start..self.kept.pages_of(to).end;
            for p in self.pages[on].iter_mut().flat_map(|p| &mut p.bands).flat_map(|b| &mut b.placements) {
                if p.marker.is_some() && let Some((_, now)) = markers.get(&p.id) { p.marker = now.clone(); }
            }
        }
        #[cfg(test)]
        { self.kept.told = headings; }
        self.finish(plans, setup, meter);
        headings
    }

    /// Put the new pages in the place of the old ones and move on those after them.
    fn splice(&mut self, regions: Vec<Region>) -> bool {
        let kept = &mut self.kept;
        let mut delta = 0isize;
        let mut page_changes = vec![];
        for r in &regions {
            let start = r.old.start.wrapping_add_signed(delta);
            page_changes.push(Change { old: r.old.clone(), new: start..start + r.new.len() });
            delta += r.new.len() as isize - r.old.len() as isize;
        }
        // The positions of the pages that stay but come after a change.
        for (i, r) in regions.iter().enumerate() {
            let to = regions.get(i + 1).map_or(kept.sheets.len(), |r| r.old.start);
            if r.shift == 0 { continue }
            for sheet in &mut kept.sheets[r.old.end..to] { sheet.start.at.0 = sheet.start.at.0.wrapping_add_signed(r.shift); }
        }
        let headings = regions.iter().any(|r| r.new.len() != r.old.len()) && !kept.generated.headings.iter().all(|n| *n == 0);
        let (mut pages, mut sheets): (Vec<_>, Vec<_>) = regions.into_iter().flat_map(|r| r.new).map(|(p, s)| (Some(p), Some(s))).unzip();
        let mut of = vec![0; page_changes.last().map_or(0, |c| c.new.end)];
        let mut k = 0;
        for c in &page_changes { for i in c.new.clone() { of[i] = k; k += 1; } }
        apply(&mut self.pages, &page_changes, |i| pages[of[i]].take().unwrap_or_default());
        let new_headings = |sheets: &[Option<Sheet>], c: &Change| c.new.clone().map(|i| sheets[of[i]].as_ref().map_or(vec![], |s| s.headings.clone())).collect::<Vec<_>>();
        let now: Vec<_> = page_changes.iter().map(|c| new_headings(&sheets, c)).collect();
        let gone = apply(&mut kept.sheets, &page_changes, |i| sheets[of[i]].take().unwrap_or_default());
        let mut gone = gone.iter();
        headings || page_changes.iter().zip(now).any(|(c, now)| {
            let old: Vec<_> = gone.by_ref().take(c.old.len()).collect();
            if old.len() != now.len() { return old.iter().any(|s| !s.headings.is_empty()) || now.iter().any(|h| !h.is_empty()) }
            old.iter().zip(&now).any(|(s, h)| s.headings.len() != h.len() || s.headings.iter().zip(h).any(|(a, b)| !a.same(b)))
        })
    }

    /// What pages have from the document as a whole: sections, endnotes.
    fn finish(&mut self, plans: Vec<Plan>, setup: Arc<PageSetup>, mut meter: Meter) {
        let kept = &mut self.kept;
        let flowed = kept.sheets.len();
        let sections = plans.len() > 1 || plans[0].parts.len() > 1;
        for plan in &plans {
            // Headers and footers don't change where anything is.
            for page in &mut self.pages[plan.pages.clone()] {
                if let Some(part) = plan.parts.iter().find(|p| p.id == page.section_id) && !Arc::ptr_eq(&part.setup, &page.setup) { page.setup = part.setup.clone(); }
            }
            if !sections { continue }
            for page in &mut self.pages[plan.pages.clone()] { page.section_ends.clear(); page.section_end = None; }
            let mut after = None;
            for part in &plan.parts {
                after = part.tops.clone().last().or(after);
                let Some(id) = part.id.filter(|_| part.block.is_some()) else { continue };
                let on = match after {
                    None if plan.is_empty() => plan.pages.end - 1,
                    None => plan.pages.start,
                    Some(top) => {
                        kept.pages_of(top).rev().find(|&i| page_has_block(&self.pages[i], kept.blocks[top].id)).unwrap_or(plan.pages.end - 1)
                    }
                };
                add_section_end(&mut self.pages[on], id);
            }
        }
        // Endnotes follow the last page, as wide as the last section.
        let ends: Vec<Endnote> = if kept.has(has::NOTE) { kept.sheets.iter().flat_map(|s| s.ends.iter().cloned()).collect() } else { vec![] };
        if ends != kept.ends || !Arc::ptr_eq(&setup, &kept.setup) {
            self.pages.truncate(flowed);
            let lines = notes::remeasure_endnotes(&ends, setup.content_w(), meter.raw());
            notes::append_endnotes(&mut self.pages, lines, &setup);
            (kept.ends, kept.tail) = (ends, self.pages.len() - flowed);
        }
        if sections {
            let mut seen: std::collections::HashSet<Option<BlockId>> = Default::default();
            for page in &mut self.pages {
                page.section_first = !seen.contains(&page.section_id);
                seen.insert(page.section_id);
                seen.extend(page.section_targets.iter().copied());
            }
        } else {
            for (i, page) in self.pages.iter_mut().enumerate() { page.section_first = i == 0; }
        }
        self.content_h = self.pages.iter().map(|p| p.content_h).fold(0f32, f32::max);
        kept.plans = plans;
        #[cfg(test)]
        { self.fingerprint = fingerprint(&Document { blocks: kept.blocks.clone(), ..Default::default() }, &setup); }
        kept.setup = setup;
    }

    /// The headings that have a line of text on a page, with the page they begin on.
    pub fn headings(&self) -> impl Iterator<Item = (&Block, usize)> { self.kept.sheets.iter().enumerate().flat_map(|(i, s)| s.headings.iter().map(move |b| (b, i))) }

    /// The pages a top-level block (at `top`, unless the document changed since
    /// this layout) can be on, for finding what is in it without looking at all of them.
    pub fn with_top(&self, top: usize, id: BlockId) -> Range<usize> {
        let sheets = &self.kept.sheets;
        let all = 0..self.pages.len();
        if sheets.len() + self.kept.tail != all.end { return all }
        let top = if self.kept.blocks.get(top).is_some_and(|b| b.id == id) { top } else { match self.kept.blocks.iter().position(|b| b.id == id) { Some(i) => i, None => return all } };
        self.kept.pages_of(top)
    }

    /// How many blocks are laid out.
    pub fn laid(&self) -> usize { self.kept.blocks.len() }

    /// Whether the pages of a top-level block, and the next one with text,
    /// stay as they are when more blocks follow.
    pub fn settled(&self, top: usize) -> bool {
        let sheets = &self.kept.sheets;
        let after = sheets.partition_point(|s| s.start.at.0 <= top);
        // A page looks at the block after the one it ends in, too.
        (after + 1..sheets.len()).take_while(|&i| sheets[i].start.at.0 + 1 < self.laid()).any(|i| self.pages[i - 1].bands.iter().flat_map(|b| &b.placements).any(|p| !p.atomic && !p.lines.is_empty()))
    }

    /// The top-level blocks with 索引项 in them.
    pub fn with_entries(&self) -> impl Iterator<Item = (usize, &Block)> { self.kept.tops_with(has::ENTRY).map(|i| (i, &self.kept.blocks[i])) }
}

fn add_section_end(page: &mut Page, id: BlockId) {
    if !page.section_ends.contains(&id) { page.section_ends.push(id); }
    page.section_end = Some(id);
}

/// Old pages and the new ones in their place. The pages after them, up to the
/// next region, stay: their blocks are `shift` further down.
struct Region { old: Range<usize>, new: Vec<(Page, Sheet)>, shift: isize }

/// Puts the chunks of a flow on pages.
struct Flowing<'a, 'm> {
    plan: &'a Plan,
    laid: &'a [Arc<Laid>],
    meter: &'a mut Meter<'m>,
    end: usize,
    /// The pages done …
    out: Vec<(Page, Sheet)>,
    /// … whether there are any before them, and the one being filled.
    later: bool,
    page: Page,
    sheet: Sheet,
    parts: Vec<usize>,
    note_parts: Vec<(BlockId, usize)>,
    y: f32,
    col: usize,
    /// task-30 环绕: the bottom and the lane 四周型/紧密型 floats take on this
    /// page; text chunks beside them get `indent_right` and the band clears
    /// once `y` climbs past it.
    float: (f32, f32),
    seen: Vec<usize>,
}

impl<'a, 'm> Flowing<'a, 'm> {
    fn new(plan: &'a Plan, laid: &'a [Arc<Laid>], meter: &'a mut Meter<'m>) -> Self {
        Flowing { plan, laid, meter, end: plan.tops().end, out: vec![], later: false, page: Page::default(), sheet: Sheet::default(), parts: vec![], note_parts: vec![], y: 0., col: 0, float: (0., 0.), seen: vec![] }
    }

    /// The first chunk from `at` on.
    fn chunk_at(&self, (mut top, mut sub): (usize, usize)) -> (usize, usize) {
        while top < self.end && sub >= self.laid[top].chunks.len() { top += 1; sub = 0; }
        (top, sub)
    }

    fn first(&self) -> (usize, usize, usize) { let (top, sub) = self.chunk_at((self.plan.tops().start, 0)); (top, sub, 0) }

    /// All of it.
    fn all(&mut self) {
        if self.plan.is_empty() {
            let mut page = self.plan.blank();
            self.plan.own(&mut page, &(0..self.plan.parts.len()).collect::<Vec<_>>());
            let start = Start { at: (self.plan.tops().start, 0, 0), ..Default::default() };
            self.out.push((page, Sheet { start, ..Default::default() }));
            return;
        }
        self.run(Start { at: self.first(), ..Default::default() }, &mut |_| false);
    }

    /// The last page of `pages` that starts before the block at `old` (`new`
    /// now), and was begun without looking at it: a heading at the top of a page
    /// or a column, or running on over it, is there because of the block after it.
    fn before(&self, sheets: &[Sheet], pages: Range<usize>, c: &Change, shift: isize) -> usize {
        let mut k = pages.start + sheets[pages.clone()].partition_point(|s| s.start.at.0 < c.old.start);
        while k > pages.start + 1 {
            k -= 1;
            let s = &sheets[k].start;
            let (top, sub) = (s.at.0.wrapping_add_signed(shift), s.at.1);
            let looked = self.laid[top].chunks[sub].looks_ahead() && self.chunk_at((top, sub + 1)).0 >= c.new.start;
            if !s.rest && !looked { return k; }
        }
        pages.start
    }

    /// The pages `changes` are on, and those after them until one starts as it did.
    fn again(&mut self, changes: &[Change], sheets: &[Sheet], pages: Range<usize>, shift: &mut isize, regions: &mut Vec<Region>) {
        let (mut next, mut from) = (0, pages.start);
        while next < changes.len() {
            let k = self.before(sheets, from..pages.end, &changes[next], *shift);
            // Unless new pages come before it by now, the first page starts with whatever is first.
            let first = k == pages.start && next == 0;
            let start = if first { Start { at: self.first(), ..Default::default() } } else { sheets[k].start.moved(*shift) };
            let mut met = None;
            let mut place = Flowing { later: !first, ..Flowing::new(self.plan, self.laid, &mut *self.meter) };
            place.run(start, &mut |s| {
                let (mut n, mut by) = (next, *shift);
                while let Some(c) = changes.get(n) && c.new.end <= s.at.0 { by += c.new.len() as isize - c.old.len() as isize; n += 1; }
                // Before the change, or in one.
                if n == next || changes.get(n).is_some_and(|c| c.new.start < s.at.0) { return false }
                let old = (s.at.0.wrapping_add_signed(-by), s.at.1, s.at.2);
                let j = from + sheets[from..pages.end].partition_point(|o| o.start.at < old);
                let Some(j) = (j..pages.end).take_while(|&j| sheets[j].start.at == old).find(|&j| sheets[j].start.same(s, by)) else { return false };
                // Up to the next change, if there is a page to keep.
                if let Some(c) = changes.get(n) {
                    let last = pages.start + sheets[pages.start..pages.end].partition_point(|o| o.start.at.0 < c.old.start);
                    if last <= j + 1 { return false }
                }
                met = Some((j, n, by));
                true
            });
            let (new, to_end) = (place.out, met.is_none());
            let (to, n, by) = met.unwrap_or_else(|| {
                let by = changes[next..].iter().fold(*shift, |by, c| by + c.new.len() as isize - c.old.len() as isize);
                (pages.end, changes.len(), by)
            });
            (*shift, next, from) = (by, n, to);
            regions.push(Region { old: k..to, new, shift: by });
            if to_end { break }
        }
    }

    /// Place from `start` on until `stop` says so, asked whenever a page is
    /// begun, or to the end.
    fn run(&mut self, start: Start, stop: &mut dyn FnMut(&Start) -> bool) {
        let laid = self.laid;
        let content_h = self.plan.parts[0].room.1;
        let first_w = self.plan.cols[0].1;
        let (mut top, mut sub, _) = start.at;
        self.seen = start.seen.clone();
        let mut going = (start.at.2 > 0 || start.continued).then(|| start.clone());
        self.page = self.plan.blank();
        self.sheet = Sheet { start, ..Default::default() };
        while top < self.end {
            let notes = &laid[top].notes[..];
            let c = &laid[top].chunks[sub];
            let next = self.chunk_at((top, sub + 1));
            // A page that starts in this chunk.
            macro_rules! page { ($line:expr, $continued:expr, $own:expr) => { if self.begin((top, sub, $line), $continued, $own, stop) { return } }; }
            if c.page_break {
                let flushed = (self.y > 0. || !self.page.bands.is_empty()) && self.flush(true);
                if next.0 != top { self.seen.clear(); }
                (top, sub) = next;
                if flushed { page!(0, false, None); }
                continue;
            }
            // Keep-with-next: a heading stays with the first line it introduces.
            if c.looks_ahead() && self.y > 0. && next.0 < self.end {
                let n = &laid[next.0].chunks[next.1];
                let next_line = n.cuts.at.first().copied().unwrap_or_else(|| n.lines.first().map_or(n.style.line, |l| l.h_or(n.style.line)));
                let need = c.before + c.h + c.after + n.before.max(0.) + next_line;
                if self.y + need + notes::height(&self.page) > content_h && self.page.used > 0. && self.flush(false) { page!(0, false, None); }
            }
            let before = if self.y == 0. { c.top } else { c.before };
            let avail = content_h - self.y - before;
            if c.atomic && !c.lines.is_empty() {
                let mut from = going.take().map_or(0, |s| s.at.2);
                while from < c.lines.len() {
                    let before = if from > 0 { 0. } else if self.y == 0. { c.top } else { c.before };
                    let room = content_h - self.y - before - notes::height(&self.page) - TOC_PAD;
                    let n = (room / TOC_LINE + 0.001).floor().max(0.) as usize;
                    if n == 0 && self.y > 0. {
                        if self.flush(false) { page!(from, from > 0, None); }
                        continue;
                    }
                    let to = (from + n.max(1)).min(c.lines.len());
                    let h = TOC_PAD + (to - from) as f32 * TOC_LINE;
                    self.put(c, top, Placed { lines: c.lines[from..to].to_vec(), y: self.y + before, atomic: true, h, continued: from > 0, ..c.placed() }, false);
                    self.y += before + h + c.after;
                    from = to;
                    if from < c.lines.len() && self.flush(false) { page!(from, true, None); }
                }
            } else if !c.cuts.at.is_empty() {
                // As many rows of a table as there is room for, with their notes; at least one on a fresh page.
                let (cuts, n) = (&c.cuts, c.cuts.at.len());
                let mut k = going.take().map_or(0, |s| s.at.2);
                while k < n {
                    let from = if k > 0 { cuts.at[k - 1] } else { 0. };
                    let head = if k > 0 { cuts.head } else { 0. };
                    let before = if k > 0 { 0. } else if self.y == 0. { c.top } else { c.before };
                    let room = content_h - self.y - before - head;
                    let (mut to, mut refs) = (k, vec![]);
                    while to < n {
                        let flow = notes::Flow { notes, seen: &mut self.seen };
                        let next: Vec<usize> = (0..cuts.notes.len()).filter(|i| cuts.notes[*i] >= 0. && cuts.notes[*i] < cuts.at[to] - 0.01 && !flow.seen.contains(i)).collect();
                        let tall = cuts.at[to] - from;
                        let mut added = flow.height(&next);
                        // Notes too tall even for a fresh page can start here and continue.
                        if added > 0. && added + notes::GAP + head + tall > content_h { added = flow.first_height(&next); }
                        let note_h = notes::height(&self.page) + added + if self.page.notes.is_empty() && added > 0. { notes::GAP } else { 0. };
                        if tall + note_h > room + 0.01 && (to > k || self.y > 0.) { break; }
                        (to, refs) = (to + 1, next);
                    }
                    if to > k {
                        self.accept(notes, &refs, top);
                        let part = (k > 0 || to < n).then(|| TablePart { from, to: cuts.at[to - 1], head });
                        let h = head + cuts.at[to - 1] - from + if to == n { c.h - cuts.at[n - 1] } else { 0. };
                        self.put(c, top, Placed { y: self.y + before, atomic: true, h, continued: k > 0, part, ..c.placed() }, k == 0);
                        self.y += before + h + if to == n { c.after } else { 0. };
                        k = to;
                    }
                    if k < n && self.flush(false) { page!(k, k > 0, None); }
                }
            } else if c.atomic {
                let refs = notes::Flow { notes, seen: &mut self.seen }.atomic_refs(&c.block);
                let flow = notes::Flow { notes, seen: &mut self.seen };
                let added = flow.height(&refs);
                let reserve = if added > 0. && added + notes::GAP + c.h > content_h { flow.first_height(&refs) } else { added };
                let note_h = notes::height(&self.page) + reserve;
                let note_h = note_h + if self.page.notes.is_empty() && note_h > 0. { notes::GAP } else { 0. };
                // 环绕 (task-30): the float anchors here and takes no flow height;
                // 四周型/紧密型 also reserve the right lane until their bottom.
                if let Some(float) = c.float {
                    let y = self.y + before + float.at.1;
                    self.accept(notes, &refs, top);
                    self.put(c, top, Placed { y, x: c.x + float.at.0, atomic: true, overlay: true, h: c.h, ..c.placed() }, true);
                    if matches!(float.wrap, ImageWrap::Square | ImageWrap::Tight) { self.float = (y + c.h, float.w + 8.); }
                } else {
                    if c.h + before + note_h > avail && self.y > 0. {
                        if self.flush(false) { page!(0, false, None); }
                        continue;
                    }
                    self.accept(notes, &refs, top);
                    self.put(c, top, Placed { y: self.y + before, atomic: true, h: c.h, ..c.placed() }, true);
                    self.y += before + c.h + if c.h + before > content_h { 0. } else { c.after };
                }
            } else {
                // Split by whole lines. A tail that starts a page drops its space
                // before (before must be recomputed after every flush).
                // task-30: while a 环绕 float band is live the column loses its lane
                // on the right; the whole chunk remeasures at the narrowed width.
                let mut indent_right = c.indent_right;
                let mut own: Option<Vec<Line>> = None;
                let mut measured_w = self.plan.cols[self.col].1;
                let (mut line_ix, mut continued) = (0, false);
                if let Some(s) = going.take() {
                    (line_ix, continued) = (s.at.2, s.continued);
                    if let Some(o) = &s.own { (own, indent_right, measured_w) = (Some(o.lines.clone()), o.indent_right, o.width); }
                } else {
                    let narrowed = self.float.1 > 0. && self.float.0 > self.y;
                    if narrowed || (measured_w - first_w).abs() > 0.5 {
                        if narrowed { indent_right += self.float.1; }
                        own = Some(measure_paragraph(&c.block, &c.style, (measured_w - c.x - c.style.marker - c.indent_right - c.indent_first - if narrowed { self.float.1 } else { 0. }).max(8.), self.meter));
                    }
                }
                loop {
                    let lines = own.as_deref().unwrap_or(&c.lines);
                    let before = if line_ix > 0 { 0. } else if self.y == 0. { c.top } else { c.before };
                    let avail = (content_h - self.y - before).max(0.);
                    // Rows have real heights (equations inflate theirs): take as many
                    // whole lines as fit, but always at least one on a fresh page.
                    let mut fit = 0usize;
                    let mut used = 0f32;
                    let mut refs = vec![];
                    let mut note_h = notes::height(&self.page);
                    let flow = notes::Flow { notes, seen: &mut self.seen };
                    for l in &lines[line_ix..] {
                        let lh = l.h_or(c.style.line);
                        let next = flow.refs(c.block.id, l.start..l.end);
                        let added = flow.height(&next);
                        let next_h = note_h + added + if note_h == 0. && added > 0. { notes::GAP } else { 0. };
                        // Notes too tall even for a fresh page can start here and continue.
                        let required = if added > 0. && added + notes::GAP + lh > content_h {
                            note_h + flow.first_height(&next) + if note_h == 0. { notes::GAP } else { 0. }
                        } else { next_h };
                        if used + lh + required > avail + 0.01 { break; }
                        refs.extend(next);
                        note_h = next_h;
                        fit += 1;
                        used += lh;
                    }
                    let mut last = false;
                    if fit > 0 || self.y <= 0. {
                        if fit == 0 {
                            fit = 1; // a page shorter than one line still shows that line
                            refs = flow.refs(c.block.id, lines[line_ix].start..lines[line_ix].end);
                        }
                        let n = fit.min(lines.len() - line_ix);
                        let slice = lines[line_ix..line_ix + n].to_vec();
                        let h: f32 = slice.iter().map(|l| l.h_or(c.style.line)).sum();
                        last = line_ix + n >= lines.len();
                        self.accept(notes, &refs, top);
                        self.put(c, top, Placed { lines: slice, y: self.y + before, h, continued, indent_right, ..c.placed() }, line_ix == 0);
                        self.y += before + h + if last { c.after } else { 0. };
                        line_ix += n;
                    }
                    if last { break; }
                    let turned = self.flush(false);
                    // A paragraph running on into a column of another width rewraps its tail.
                    let w = self.plan.cols[self.col].1;
                    let lines = own.as_deref().unwrap_or(&c.lines);
                    if (w - measured_w).abs() > 0.5 && line_ix < lines.len() {
                        let from = lines[line_ix].start;
                        let mut tail = c.block.clone();
                        tail.text = c.block.text.slice(from..c.block.text.text.len());
                        let mut next = measure_paragraph(&tail, &c.style, (w - c.x - c.style.marker - c.indent_right - c.indent_first).max(8.), self.meter);
                        for l in &mut next { l.start += from; l.end += from; }
                        own = Some(lines[..line_ix].iter().copied().chain(next).collect());
                        measured_w = w;
                    }
                    continued = true;
                    if turned {
                        let kept = (own.is_some() || measured_w != first_w || indent_right != c.indent_right).then(|| Arc::new(Own { lines: own.clone().unwrap_or_else(|| c.lines.clone()), indent_right, width: measured_w }));
                        page!(line_ix, true, kept);
                    }
                }
            }
            if next.0 != top { self.seen.clear(); }
            (top, sub) = next;
        }
        if self.y > 0. || !self.page.bands.is_empty() || (self.out.is_empty() && !self.later) { self.finish(); }
    }

    /// The next column, or after the last one (`whole`: 分页符) the next page. Returns whether it is a page.
    fn flush(&mut self, whole: bool) -> bool {
        (self.y, self.float) = (0., (0., 0.));
        if !whole && self.col + 1 < self.plan.cols.len() { self.col += 1; return false }
        self.col = 0;
        self.finish();
        true
    }

    /// What the page just begun starts with. Returns whether to stop there.
    fn begin(&mut self, at: (usize, usize, usize), continued: bool, own: Option<Arc<Own>>, stop: &mut dyn FnMut(&Start) -> bool) -> bool {
        self.sheet.start = Start { at, continued, own, seen: self.seen.clone(), rest: false };
        stop(&self.sheet.start)
    }

    fn finish(&mut self) {
        let mut done = vec![];
        notes::finish_page(&mut done, std::mem::replace(&mut self.page, self.plan.blank()));
        let (mut parts, note_parts, mut sheet) = (std::mem::take(&mut self.parts), std::mem::take(&mut self.note_parts), std::mem::take(&mut self.sheet));
        let rest = Start { rest: true, own: None, ..sheet.start.clone() };
        for mut page in done {
            if parts.is_empty() {
                for note in &page.notes { if let Some(&(_, p)) = note_parts.iter().find(|n| n.0 == note.pos.block) && !parts.contains(&p) { parts.push(p); } }
            }
            if parts.is_empty() { parts = (0..self.plan.parts.len()).collect(); }
            self.plan.own(&mut page, &parts);
            self.out.push((page, std::mem::replace(&mut sheet, Sheet { start: rest.clone(), ..Default::default() })));
            parts.clear();
        }
    }

    fn accept(&mut self, notes: &[notes::Note], refs: &[usize], top: usize) {
        if refs.is_empty() { return }
        let part = self.plan.part_of(top);
        self.note_parts.extend(refs.iter().map(|&i| (notes[i].pos.block, part)));
        notes::Flow { notes, seen: &mut self.seen }.accept(refs, &mut self.page, &mut self.sheet.ends);
    }

    /// A placement goes into its column: the column's left edge shifts `x` and
    /// the rest of the text area becomes right indent.
    fn put(&mut self, c: &Chunk, top: usize, mut placed: Placed, marked: bool) {
        let (cx, cw) = self.plan.cols[self.col];
        placed.x += cx;
        placed.indent_right += self.plan.parts[0].room.0 - cx - cw;
        let part = self.plan.part_of(top);
        if !self.parts.contains(&part) { self.parts.push(part); }
        if !placed.continued && matches!(c.block.kind, BlockKind::Heading { .. }) { self.sheet.headings.push(c.block.clone()); }
        if marked { placed.marker = c.marker.clone(); }
        push_placed(&mut self.page, placed);
    }
}
