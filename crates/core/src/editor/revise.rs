//! 修订 of whole blocks: what is put in while it is on ([`Core::put_tracked`]),
//! Enter and Backspace, and what accepting or rejecting does with it. One paste
//! is one insertion: its text, the ends of its paragraphs, its tables and
//! pictures have the same id, author and time, and are reviewed together.

use super::clip::has_format;
use super::core::*;
use crate::model::*;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

/// What a review settles, apart from single pieces of text.
#[derive(Default)]
pub(super) struct Pick {
    /// The text of this insertion, wherever it is.
    pub text: Option<Tracked>,
    /// Tables that are new, or deleted, as a whole.
    pub tables: HashSet<BlockId>,
    /// Blocks whose end is.
    pub ends: HashSet<BlockId>,
}

impl Pick {
    pub fn is_empty(&self) -> bool { self.text.is_none() && self.tables.is_empty() && self.ends.is_empty() }

    fn hits(&self, b: &Block) -> bool {
        self.ends.contains(&b.id) || self.tables.contains(&b.id)
            || self.text.as_ref().is_some_and(|t| b.text.runs.iter().any(|r| r.marks.tracked.as_ref() == Some(t)))
            || b.children.iter().any(|c| self.hits(c))
            || matches!(&b.kind, BlockKind::Table(t) if t.rows.iter().flatten().any(|c| c.blocks.iter().any(|b| self.hits(b))))
    }
}

fn plain(b: &Block) -> bool { matches!(b.kind, BlockKind::Text) && b.children.is_empty() }

pub(super) fn texty(b: &Block) -> bool { b.kind.has_text() && !matches!(b.kind, BlockKind::Code { .. }) }

/// The same kind of paragraph with the same format. Its number, a tick and 首字下沉 are its own.
fn alike(a: &Block, b: &Block) -> bool {
    let kind = |b: &Block| match &b.kind { BlockKind::Ordered { .. } | BlockKind::Todo { .. } => b.kind.clone().reset_for_split(), k => k.clone() };
    let ext = |b: &Block| b.ext.as_ref().and_then(|e| e.for_split());
    texty(a) && kind(a) == kind(b) && (a.align, &a.bg, a.para, ext(a)) == (b.align, &b.bg, b.para, ext(b))
}

/// A paragraph like `b` for the part of its text that goes into one of its own.
fn like(b: &Block, text: RichText) -> Block {
    let mut n = Block::new(b.kind.clone().reset_for_split(), text);
    (n.align, n.bg, n.para, n.ext) = (b.align, b.bg.clone(), b.para, b.ext.as_ref().and_then(|e| e.for_split()));
    n
}

/// Nothing in `t` was there before the revisions.
fn all_new(t: &RichText) -> bool { t.runs.iter().all(|r| r.marks.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins)) }

fn mark_text(t: &mut RichText, mark: &Tracked) {
    let len = t.len();
    if len > 0 { t.update_marks(0..len, |m| if m.inline.is_none() { (m.tracked, m.format_revision) = (Some(mark.clone()), None); }); }
}

/// `b` as new in the document: its text, what is in it, its end.
fn insert_whole(b: &mut Block, mark: &Tracked) {
    fn text_in(b: &mut Block, mark: &Tracked) {
        if texty(b) { mark_text(&mut b.text, mark); }
        for c in &mut b.children { text_in(c, mark); }
        if let BlockKind::Table(t) = &mut b.kind { for c in t.rows.iter_mut().flatten().flat_map(|c| &mut c.blocks) { text_in(c, mark); } }
    }
    if matches!(b.kind, BlockKind::Table(_)) {
        text_in(b, mark);
        if let BlockKind::Table(t) = &mut b.kind { t.row_revisions = vec![Some(mark.clone()); t.rows.len()]; }
        return;
    }
    mark_text(&mut b.text, mark);
    for c in &mut b.children { insert_whole(c, mark); }
    b.paragraph_mark = Some(mark.clone());
}

/// What can be recorded as new: 引用, 高亮块, 分栏 and code as the paragraphs
/// in them. `lost`: something was left out; `flat`: something is only its paragraphs.
fn insertable(blocks: Vec<Block>, lost: &mut bool, flat: &mut bool) -> Vec<Block> {
    let mut out = vec![];
    for mut b in blocks {
        match &b.kind {
            k if k.is_container() => { *flat = true; out.append(&mut insertable(b.into_data().children, lost, flat)); }
            BlockKind::Code { .. } => { *flat = true; out.extend(b.text.plain_text().split('\n').map(Block::text)); }
            k if k.has_text() => {
                b.folded = false;
                if !b.children.is_empty() { b.children = insertable(std::mem::take(&mut b.children), lost, flat); }
                out.push(b);
            }
            BlockKind::Image { .. } | BlockKind::Divider | BlockKind::PageBreak | BlockKind::Table(_) => out.push(b),
            _ => *lost = true,
        }
    }
    out
}

/// A 行内对象 in a paragraph: an insertion of one can't be recorded. In a table it is new with its row.
fn has_object(b: &Block) -> bool { block_has_inline_object(b) || b.children.iter().any(has_object) }

/// Accept or reject what `pick` takes in `list`. None: a paragraph can't go into what
/// follows it while that is new (or deleted) itself, or half of a move. `moved`: where text went, and how far into it.
pub(super) fn settle(list: &mut Vec<Block>, pick: &Pick, accept: bool, moved: &mut Vec<(BlockId, Pos)>) -> Option<()> { settle_in(list, pick, accept, moved, None).map(|_| ()) }

/// `on_after`: after the last of `list`, in an item or a quote, a paragraph follows that what is left of
/// that one can go into: it is given back. False: not one with a tick, see [`takes_tick`].
fn settle_in(list: &mut Vec<Block>, pick: &Pick, accept: bool, moved: &mut Vec<(BlockId, Pos)>, on_after: Option<bool>) -> Option<Option<Block>> {
    let gone = |t: &Tracked| (t.kind == TrackKind::Del) == accept;
    let mut was = counts(list);
    let mut rest = None;
    for i in (0..list.len()).rev() {
        if !pick.hits(&list[i]) { continue }
        let b = &mut list[i];
        if let Some(new) = &pick.text && b.text.runs.iter().any(|r| r.marks.tracked.as_ref() == Some(new)) { b.text = without(&b.text, new, !gone(new)); }
        if b.children.iter().any(|c| pick.hits(c)) {
            let last = i + 1 == list.len();
            let on = matches!(list[i].kind, BlockKind::Quote) || texty(&list[i]);
            let on = if !on { None } else if last { on_after } else { first_paragraph(&mut list[i + 1]).map(|next| takes_tick(next, &gone)) };
            if let Some(b) = settle_in(&mut list[i].children, pick, accept, moved, on)? {
                if list.get(i + 1).is_some_and(|next| next.move_revision.is_some()) { return None }
                match list.get_mut(i + 1).and_then(first_paragraph) { Some(next) => prepend(next, b, moved), None => rest = Some(b) }
            }
        }
        // (Nothing is left between what was before it and what comes after.)
        if list[i].kind.is_container() && list[i].children.is_empty() { list.remove(i); continue }
        let b = &mut list[i];
        let whole = pick.tables.contains(&b.id);
        if let BlockKind::Table(t) = &mut b.kind {
            let mark = t.all_rows_revised().filter(|_| whole).cloned();
            if mark.as_ref().is_some_and(gone) { list.remove(i); continue }
            for cell in t.rows.iter_mut().flatten().filter(|c| c.blocks.iter().any(|b| pick.hits(b))) { settle(&mut cell.blocks, pick, accept, moved)?; }
            // What is in the cells came, or stays, with the table.
            if mark.is_some() { for r in 0..t.rows.len() { keep_row(t, r); } }
            continue;
        }
        if !pick.ends.contains(&b.id) { continue }
        if !b.paragraph_mark.take().as_ref().is_some_and(gone) { continue }
        if !b.kind.has_text() { list.remove(i); continue }
        if !b.text.is_empty() && b.children.first().is_some_and(texty) {
            // What follows it is the first item in it.
            let first = b.children.remove(0).into_data();
            moved.push((first.id, Pos::new(b.id, b.text.len())));
            // The end that stays has the format, as below.
            if first.paragraph_mark.is_none() {
                let new = all_new(&b.text);
                match (&mut b.kind, first.kind) {
                    (BlockKind::Ordered { .. }, BlockKind::Ordered { .. }) => {}
                    (BlockKind::Todo { done }, BlockKind::Todo { done: ticked }) => if new { *done = ticked; },
                    (kind, first) => *kind = first,
                }
                (b.align, b.bg, b.para, b.ext, b.paragraph_format_revision) = (first.align, first.bg, first.para, first.ext, first.paragraph_format_revision);
            }
            b.text.append(&first.text);
            b.paragraph_mark = first.paragraph_mark;
            b.children.splice(0..0, first.children);
            continue;
        }
        if b.text.is_empty() {
            let children = list.remove(i).into_data().children;
            list.splice(i..i, children);
            continue;
        }
        match list.get(i + 1) {
            // A line or a table in it comes first: that goes too, or its end stays.
            _ if let Some(first) = list[i].children.first() => if pending(first, &gone) { return None },
            Some(next) if next.move_revision.is_some() => return None,
            // A tick would be lost on the way.
            Some(next) if ticked(&list[i]) && texty(next) && !takes_tick(next, &gone) => return None,
            Some(next) if texty(next) => {
                let next = list.remove(i + 1).into_data();
                let b = &mut list[i];
                let below = all_new(&b.text) && marked(&next.kind);
                let ticked = if let BlockKind::Todo { done } = b.kind && !below { Some(done) } else { None };
                moved.push((next.id, Pos::new(b.id, b.text.len())));
                b.text.append(&next.text);
                let same = { let mut n = like(b, RichText::default()); (n.kind, n.align, n.bg, n.para, n.ext) = (next.kind.clone(), next.align, next.bg.clone(), next.para, next.ext.clone()); alike(b, &n) };
                // The end of a paragraph has its format: that of the next one stays.
                if let Some(count) = was.get(&next.id).copied() {
                    let own = was.get(&b.id).copied().filter(|_| same && !below || count.number.is_none() || count.from == Some(b.id));
                    was.insert(b.id, own.unwrap_or(count));
                    was.insert(next.id, Count { from: Some(b.id), ..count });
                }
                if !same || next.paragraph_format_revision.is_some() { (b.kind, b.align, b.bg, b.para, b.ext, b.paragraph_format_revision) = (next.kind, next.align, next.bg, next.para, next.ext, next.paragraph_format_revision); }
                else { b.paragraph_format_revision = None; if below { b.kind = next.kind; } }
                if let (BlockKind::Todo { done }, Some(ticked)) = (&mut b.kind, ticked) { *done = ticked; }
                b.folded |= next.folded;
                b.children.extend(next.children);
                b.paragraph_mark = next.paragraph_mark;
            }
            Some(next) if pending(next, &gone) => return None,
            Some(next) if matches!(next.kind, BlockKind::Quote) && begins(next) => {
                if ticked(&list[i]) && first_paragraph(&mut list[i + 1]).is_some_and(|next| !takes_tick(next, &gone)) { return None }
                let b = list.remove(i);
                if let Some(next) = first_paragraph(&mut list[i]) { prepend(next, b, moved); }
            }
            None if on_after == Some(false) && rest.is_none() && ticked(&list[i]) => return None,
            None if on_after.is_some() => {
                let b = list.remove(i);
                if let Some(next) = &mut rest { prepend(next, b, moved); } else { rest = Some(b); }
            }
            // Nothing it could go into: its end stays, unless all of its text is still to go.
            _ => if list[i].text.runs.iter().all(|r| r.marks.tracked.as_ref().is_some_and(gone)) { return None },
        }
    }
    count_on(list, &was);
    Some(rest)
}

/// It has a tick, or a number of its own: a paragraph in parts has that of the first one with
/// something that was there.
fn marked(kind: &BlockKind) -> bool { matches!(kind, BlockKind::Todo { .. } | BlockKind::Ordered { seq: Some(_) }) }

/// The paragraph `b` begins with, as it is or in a quote.
fn first_paragraph(b: &mut Block) -> Option<&mut Block> {
    if matches!(b.kind, BlockKind::Quote) { return b.children.first_mut().and_then(first_paragraph) }
    texty(b).then_some(b)
}

fn ticked(b: &Block) -> bool { matches!(b.kind, BlockKind::Todo { done: true }) }

/// A tick that goes into `b` is still there once the end of that one, which goes away too, is settled.
fn takes_tick(b: &Block, gone: &impl Fn(&Tracked) -> bool) -> bool { matches!(b.kind, BlockKind::Todo { .. }) || !b.paragraph_mark.as_ref().is_some_and(gone) }

fn begins(b: &Block) -> bool { if matches!(b.kind, BlockKind::Quote) { b.children.first().is_some_and(begins) } else { texty(b) } }

/// What is left of paragraph `id` goes before the text of `next`.
fn prepend(next: &mut Block, b: Block, moved: &mut Vec<(BlockId, Pos)>) {
    let BlockData { id, kind, mut text, .. } = b.into_data();
    moved.extend([(next.id, Pos::new(next.id, text.len())), (id, Pos::new(next.id, 0))]);
    if let (BlockKind::Todo { done }, BlockKind::Todo { done: ticked }, false) = (&mut next.kind, kind, all_new(&text)) { *done = ticked; }
    text.append(&next.text);
    next.text = text;
}

/// The place of a block and, of an item, its number, whether it says that itself, and the item
/// it counts on from.
#[derive(Clone, Copy, Default)]
pub(super) struct Count { at: usize, number: Option<u32>, own: bool, from: Option<BlockId> }

/// The numbers in `list`. An item counts on from the one before it or, if it says a number that
/// is not the next one there, from one further up that has the number before that.
fn counts(list: &[Block]) -> HashMap<BlockId, Count> {
    let (mut out, mut seen, mut last) = (HashMap::default(), HashMap::default(), None);
    for (at, b) in list.iter().enumerate() {
        let BlockKind::Ordered { seq } = b.kind else { out.insert(b.id, Count { at, ..Default::default() }); last = None; continue };
        let next = last.map(|(_, n): (_, u32)| n.saturating_add(1));
        let number = seq.or(next).unwrap_or(1);
        let from = if seq.is_none() { last.map(|(id, _)| id) } else if next == seq { None } else { seen.get(&number.saturating_sub(1)).copied() };
        out.insert(b.id, Count { at, number: Some(number), own: seq.is_some(), from });
        seen.insert(number, b.id);
        last = Some((b.id, number));
    }
    out
}

/// With some of its items gone, the rest of `list` counts on from what is left of those before it,
/// or has the number of the first of them, if nothing stands between the two any more.
fn count_on(list: &mut [Block], was: &HashMap<BlockId, Count>) {
    let (mut numbers, mut last, mut other) = (HashMap::default(), None, None);
    for b in list {
        let count = was.get(&b.id).copied().unwrap_or_default();
        let BlockKind::Ordered { seq } = b.kind else { (last, other) = (None, Some(count.at)); continue };
        let next = last.map(|n: u32| n.saturating_add(1));
        let mut counted = None;
        for id in std::iter::successors(count.from, |id| was.get(id)?.from).take(was.len()) {
            if let Some(n) = numbers.get(&id) { counted = Some((u32::saturating_add(*n, 1), true)); break }
            let Some(gone) = was.get(&id) else { break };
            if other.is_none_or(|at| at <= gone.at) { counted = gone.number.map(|n| (n, gone.own)).or(counted); }
        }
        let new = match (seq, counted) {
            (_, Some((n, own))) => (next != Some(n) && (own || seq.is_some())).then_some(n),
            _ => seq,
        };
        if new != seq { b.kind = BlockKind::Ordered { seq: new }; }
        let number = new.or(next).unwrap_or(1);
        numbers.insert(b.id, number);
        last = Some(number);
    }
}

/// `x` was divided and has its number: what counted on from it does so from its last part.
fn past(was: &mut HashMap<BlockId, Count>, x: BlockId, end: BlockId) {
    was.insert(x, Count::default());
    for count in was.values_mut().filter(|c| c.from == Some(x)) { count.from = Some(end); }
}

/// All of `b` goes away in a review that has not taken it yet.
fn pending(b: &Block, gone: &impl Fn(&Tracked) -> bool) -> bool {
    match &b.kind {
        BlockKind::Table(t) => t.all_rows_revised().is_some_and(gone),
        k if k.is_container() => !b.children.is_empty() && b.children.iter().all(|c| pending(c, gone)),
        k if k.has_text() => b.paragraph_mark.as_ref().is_some_and(gone) && b.text.runs.iter().all(|r| r.marks.tracked.as_ref().is_some_and(gone)),
        _ => b.paragraph_mark.as_ref().is_some_and(gone),
    }
}

/// `t` with the text of `new` settled: it stays, or goes.
fn without(t: &RichText, new: &Tracked, stays: bool) -> RichText {
    let mut out = RichText::default();
    for (r, m) in t.spans() {
        if m.tracked.as_ref() != Some(new) { out.push(&t.text[r], m.clone()); } else if stays { out.push(&t.text[r], Marks { tracked: None, ..m.clone() }); }
    }
    out
}

/// Row `r` of `t` stays, and what came with it.
pub(super) fn keep_row(t: &mut Table, r: usize) {
    if let Some(mark) = t.row_revisions[r].take() { for cell in &mut t.rows[r] { keep(&mut cell.blocks, &mark); } }
}

/// Settle what `list` has of a table that stays: the same change by the same author at the same time.
fn keep(list: &mut [Block], mark: &Tracked) {
    let same = |t: &Tracked| same_change(t, mark);
    let any = |b: &Block| b.paragraph_mark.as_ref().is_some_and(same) || b.text.runs.iter().any(|r| r.marks.tracked.as_ref().is_some_and(same));
    for b in list {
        if any(b) {
            let len = b.text.len();
            if len > 0 { b.text.update_marks(0..len, |m| if m.tracked.as_ref().is_some_and(same) { m.tracked = None }); }
            b.paragraph_mark.take_if(|t| same(t));
        }
        if !b.children.is_empty() { keep(&mut b.children, mark); }
        if let BlockKind::Table(t) = &mut b.kind {
            for r in &mut t.row_revisions { r.take_if(|r| same(r)); }
            for cell in t.rows.iter_mut().flatten() { keep(&mut cell.blocks, mark); }
        }
    }
}

/// Every table in `blocks` that is new, or deleted, as a whole.
pub(super) fn each_whole_table<'a>(blocks: &'a [Block], f: &mut impl FnMut(&'a Block, &'a Table, &'a Tracked)) {
    for b in blocks {
        if let BlockKind::Table(t) = &b.kind {
            if let Some(mark) = t.whole_revision() { f(b, t, mark); }
            for cell in t.rows.iter().flatten() { each_whole_table(&cell.blocks, f); }
        }
        each_whole_table(&b.children, f);
    }
}

/// The blocks in rows that are new, or deleted, with what those are.
pub fn within_rows(blocks: &[Block]) -> HashMap<BlockId, Tracked> {
    fn walk(blocks: &[Block], within: Option<&Tracked>, out: &mut HashMap<BlockId, Tracked>) {
        for b in blocks {
            if let Some(mark) = within { out.insert(b.id, mark.clone()); }
            walk(&b.children, within, out);
            if let BlockKind::Table(t) = &b.kind {
                for (r, row) in t.rows.iter().enumerate() { for cell in row { walk(&cell.blocks, within.or(t.row_revisions.get(r).and_then(Option::as_ref)), out); } }
            }
        }
    }
    let mut out = HashMap::default();
    if blocks_have_row_revisions(blocks) { walk(blocks, None, &mut out); }
    out
}

/// One change as far as can be told: Word gives each piece of it an id of its own.
pub fn same_change(a: &Tracked, b: &Tracked) -> bool { (a.kind, &a.author, &a.date) == (b.kind, &b.author, &b.date) }

impl Core {
    /// The insertion or deletion `id` stands for, if text, ends of paragraphs and tables make it up together.
    pub fn joint_change(&self, id: &str) -> Option<Tracked> { joint_changes(&self.doc.blocks).remove(id) }

    /// The whole tables with a row of revision `id`, or the one `at` is the place of a row in.
    pub(super) fn whole_tables(&self, id: &str, at: Option<Pos>) -> HashSet<BlockId> {
        let mut out = HashSet::default();
        each_whole_table(&self.doc.blocks, &mut |b, t, _| {
            if t.row_revisions.iter().enumerate().any(|(r, m)| m.as_ref().is_some_and(|m| m.id == id) && at.is_none_or(|at| row_review_position(t, r) == Some(at))) { out.insert(b.id); }
        });
        out
    }

    /// Tables whose rows are all new, or all deleted, in several changes, and all in `targets`: they
    /// are settled as a whole, and their rows are no longer in `targets`.
    pub(super) fn take_tables(&self, targets: &mut Vec<ReviewTarget>) -> HashSet<BlockId> {
        let (mut out, mut rows) = (HashSet::default(), HashSet::default());
        let listed: HashSet<_> = targets.iter().filter(|t| t.kind == ReviewKind::TableRow).map(|t| (t.position.block, t.id.clone())).collect();
        if listed.is_empty() { return out }
        self.doc.for_each_block(|b| if let BlockKind::Table(t) = &b.kind && t.all_rows_revised().is_some() && t.whole_revision().is_none() {
            // (A row with nothing of its own goes with the others.)
            let all: Vec<_> = t.row_revisions.iter().enumerate().filter_map(|(r, m)| Some((row_review_position(t, r)?.block, m.as_ref()?.id.clone()))).collect();
            if !all.is_empty() && all.iter().all(|row| listed.contains(row)) { out.insert(b.id); rows.extend(all); }
        });
        targets.retain(|t| t.kind != ReviewKind::TableRow || !rows.contains(&(t.position.block, t.id.clone())));
        out
    }

    /// The ends of paragraphs (and pictures, lines) with revision `id`, or the one at `at`.
    pub(super) fn ends(&self, id: &str, at: Option<Pos>) -> HashSet<BlockId> {
        let mut out = HashSet::default();
        self.doc.for_each_block(|b| if b.paragraph_mark.as_ref().is_some_and(|m| m.id == id) && at.is_none_or(|at| at.block == b.id) { out.insert(b.id); });
        out
    }

    /// Accept or reject the end of a paragraph, a whole table, or the insertion or deletion they are part of.
    /// None if the revision is of another kind.
    pub(super) fn review_blocks(&mut self, kind: ReviewKind, id: &str, at: Option<Pos>, accept: bool) -> Option<bool> {
        if !matches!(kind, ReviewKind::Text | ReviewKind::ParagraphMark | ReviewKind::TableRow) { return None }
        if let Some(change) = self.joint_change(id) { return Some(self.review_joint(&change, accept)) }
        let pick = match kind {
            ReviewKind::ParagraphMark => Pick { ends: self.ends(id, at), ..Default::default() },
            ReviewKind::TableRow => Pick { tables: self.whole_tables(id, at), ..Default::default() },
            _ => return None,
        };
        (kind == ReviewKind::ParagraphMark || !pick.is_empty()).then(|| self.review_pick(&pick, accept))
    }

    /// Accept or reject an insertion or a deletion with all there is of it.
    fn review_joint(&mut self, change: &Tracked, accept: bool) -> bool {
        let mut pick = Pick { text: Some(change.clone()), ..Default::default() };
        each_whole_table(&self.doc.blocks, &mut |b, _, mark| if mark == change { pick.tables.insert(b.id); });
        self.doc.for_each_block(|b| if b.paragraph_mark.as_ref() == Some(change) { pick.ends.insert(b.id); });
        self.review_pick(&pick, accept)
    }

    /// Accept or reject what `pick` takes, as one step. All of it or, with the reason told, nothing.
    pub(super) fn review_pick(&mut self, pick: &Pick, accept: bool) -> bool {
        if pick.is_empty() { return false }
        let mut blocks = self.doc.blocks.clone();
        let mut moved = vec![];
        if settle(&mut blocks, pick, accept, &mut moved).is_none() { self.reject_track_edit(TrackEditError::ReviewLater); return false }
        self.checkpoint_table_rows();
        self.break_coalescing();
        let units = self.units();
        let mut sel = self.sel;
        if let Some(new) = pick.text.as_ref().filter(|t| (t.kind == TrackKind::Del) == accept) {
            for id in [sel.anchor.block, sel.head.block] {
                let gone: Vec<_> = self.text_of(id).map(|t| t.spans().filter(|(_, m)| m.tracked.as_ref() == Some(new)).map(|(r, _)| r).collect()).unwrap_or_default();
                sel = without_ranges(sel, id, &gone);
                if sel.anchor.block == sel.head.block { break }
            }
        }
        self.doc.blocks = blocks;
        self.normalize();
        self.sel = Selection { anchor: self.place_after(sel.anchor, &units, &moved), head: self.place_after(sel.head, &units, &moved) };
        if self.cell_sel.is_some_and(|s| self.table(s.table).is_none()) { self.cell_sel = None; }
        if let Some(s) = self.block_sel && (self.path(s.anchor).is_none() || self.path(s.head).is_none()) { self.block_sel = None; }
        self.fix_selection();
        true
    }

    /// Where `p` is once text moved and blocks went: the nearest text that was after it, or before.
    pub(super) fn place_after(&self, mut p: Pos, units: &[Unit], moved: &[(BlockId, Pos)]) -> Pos {
        for (from, to) in moved { if p.block == *from { p = Pos::new(to.block, to.offset + p.offset); } }
        if p.block == TITLE || self.path(p.block).is_some() { return p }
        let Some(i) = units.iter().position(|u| u.id == p.block) else { return p };
        let here = |u: &&Unit| u.text && u.id != TITLE && self.path(u.id).is_some();
        let scope = units[i].scope;
        let near = |same: bool| units[i..].iter().filter(|u| !same || u.scope == scope).find(here).map(|u| Pos::new(u.id, 0))
            .or_else(|| units[..i].iter().rev().filter(|u| !same || u.scope == scope).find(here).map(|u| Pos::new(u.id, self.len_of(u.id))));
        near(true).or_else(|| near(false)).unwrap_or(p)
    }

    /// Blocks at the caret, all of them one insertion: with it rejected the document is as it was.
    /// Text goes in after what of its paragraph is selected, which is deleted.
    pub fn put_tracked(&mut self, blocks: Vec<Block>) {
        if self.guard_pending_moves() { return }
        if self.cell_sel.is_some() { return self.reject_track_edit(TrackEditError::Structure) }
        self.leave_block_sel();
        let (s, e) = self.ordered();
        if s.block != e.block { return self.replace_across(EditKind::Other, |c| c.put_tracked(blocks)) }
        let Some(x) = self.block(s.block).cloned() else { return self.reject_track_edit(TrackEditError::Structure) };
        if matches!(x.kind, BlockKind::Code { .. }) { return self.reject_track_edit(TrackEditError::CodeBlock) }
        let mut solid = blocks.iter().filter(|b| !(plain(b) && b.text.is_empty()));
        if let (Some(BlockKind::Table(_)), None) = (solid.next().map(|b| &b.kind), solid.next()) && self.is_in_table(x.id) { return self.reject_track_edit(TrackEditError::PasteCells) }
        let (mut lost, mut flat) = (false, false);
        let mut blocks = insertable(blocks, &mut lost, &mut flat);
        if self.path(x.id).is_some_and(|p| p.len() != 1) {
            let n = blocks.len();
            blocks.retain(|b| !matches!(b.kind, BlockKind::PageBreak));
            if blocks.len() < n { self.notice = Some(super::clip::NOT_HERE); if blocks.is_empty() { return } }
        }
        if blocks.is_empty() { return self.reject_track_edit(TrackEditError::PasteObject) }
        if blocks.iter().any(has_object) { return self.reject_track_edit(TrackEditError::Object) }
        if foreign_insertion_intersects(&x.text, &(s.offset..e.offset), &self.track_author()) { return self.reject_track_edit(TrackEditError::DifferentAuthorInsertion) }
        // A new end on a paragraph whose format is a revision can't be told apart in a file.
        let one = blocks.len() == 1 && plain(&blocks[0]);
        if x.paragraph_format_revision.is_some() && s.offset > 0 && e.offset < x.text.len() && !one { return self.reject_track_edit(TrackEditError::ParagraphBoundary) }
        let Some(id) = self.allocate_track_id() else { return self.reject_track_edit(TrackEditError::IdExhausted) };
        let mark = self.track_metadata(TrackKind::Ins, id);
        let mut at = s.offset;
        let generation = self.generation;
        if s != e {
            self.tracked_replace_range(x.id, s.offset..e.offset, "", EditKind::Other);
            if self.track_error.is_some() { return }
            // Deleted already: what is new goes after it.
            at = if self.generation == generation { e.offset } else { self.sel.head.offset };
        }
        if self.generation == generation { self.checkpoint(EditKind::Other); }
        self.break_coalescing();
        self.pending_marks = None;
        if lost { self.notice = Some("修订模式下不能粘贴分节符、文本框、图表和附件，已略过"); }
        else if flat { self.notice = Some("修订模式下，引用、高亮块、分栏和代码块按普通段落粘贴"); }

        let Some(path) = self.path(x.id) else { return };
        let Some((list, i)) = container_mut(&mut self.doc.blocks, &path) else { return };
        let x = list[i].clone();
        let len = x.text.len();
        let text = x.kind.has_text();
        let (mut head, tail) = if text { (x.text.slice(0..at.min(len)), x.text.slice(at.min(len)..len)) } else { Default::default() };
        // As pasting without 修订: a first paragraph joins the text before the caret, but into an empty one it brings its own format.
        let blank = at == 0 && plain(&x) && (tail.is_empty() || blocks.len() > 1);
        let mut front = !text || at > 0;
        if text && plain(&blocks[0]) && !(blank && has_format(&blocks[0])) {
            let mut first = blocks.remove(0).into_data().text;
            mark_text(&mut first, &mark);
            head.append(&first);
            front = true;
        }
        if blocks.is_empty() {
            let caret = Pos::new(x.id, head.len());
            head.append(&tail);
            list[i].text = head;
            self.sel = Selection::caret(caret);
            return;
        }
        // The last one joins the text after it, which is in the paragraph it was in.
        let last = blocks.last().filter(|b| texty(b) && b.children.is_empty() && (alike(b, &x) || plain(b) && !has_format(b) && !tail.is_empty()));
        let last = last.filter(|_| text && (at == 0 || x.paragraph_format_revision.is_none()) && (!tail.is_empty() || x.children.is_empty())).is_some().then(|| blocks.pop().unwrap_or_else(|| Block::text("")));
        for b in &mut blocks { insert_whole(b, &mark); }
        let ends = blocks.last().map(|b| (b.id, texty(b)));
        let mut caret = None;
        // `x` is where what was there begins: before what is new, or after it.
        let above = !front || all_new(&x.text.slice(0..at.min(len)));
        let (number, own) = if let BlockKind::Ordered { seq } = x.kind { (ordered_number(list, i).saturating_add(u32::from(front)), seq.filter(|_| !front)) } else { (0, None) };
        let back = (last.is_some() || !tail.is_empty() || !front).then(|| {
            let mut t = RichText::default();
            if let Some(last) = &last { t = last.text.clone(); mark_text(&mut t, &mark); }
            let end = t.len();
            t.append(&tail);
            let mut b = if above { x.clone() } else { let mut b = like(&x, RichText::default()); (b.children, b.folded, b.paragraph_mark) = (x.children.clone(), x.folded, x.paragraph_mark.clone()); b };
            // It counts on past what is no item.
            if let BlockKind::Ordered { seq } = &mut b.kind && (front || !blocks.is_empty()) { *seq = blocks.last().is_some_and(|b| !matches!(b.kind, BlockKind::Ordered { .. })).then_some(number); }
            b.text = t;
            if last.is_some() { caret = Some(Pos::new(b.id, end)); }
            b
        });
        let mut new = vec![];
        if front {
            let mut b = x.clone();
            if text { b.text = head; }
            if back.is_some() {
                if above { b = like(&x, std::mem::take(&mut b.text)); if let BlockKind::Ordered { .. } = x.kind { b.kind = x.kind.clone(); } }
                (b.children, b.folded, b.paragraph_mark) = (vec![], false, Some(mark.clone()));
            } else if matches!(b.kind, BlockKind::Heading { .. }) { b.folded = false; }
            new.push(b);
        }
        // Pasted items go on counting in the list they are put into.
        let next = back.as_ref().or(list.get(i + 1));
        if next.is_some_and(|n| matches!(n.kind, BlockKind::Ordered { seq: None })) {
            let from = blocks.iter().rposition(|b| !matches!(b.kind, BlockKind::Ordered { .. })).map(|j| j + 1);
            for (j, b) in blocks.iter_mut().enumerate().skip(from.unwrap_or(0)) { b.kind = BlockKind::Ordered { seq: if j > 0 { (from == Some(j) && number > 0).then_some(number) } else { own } }; }
        }
        new.append(&mut blocks);
        let more = back.is_some() || list.get(i + 1).is_some_and(texty);
        let after = back.as_ref().map(|b| b.id).or_else(|| list.get(i + 1).map(|b| b.id));
        let back_id = back.as_ref().map(|b| b.id);
        new.extend(back);
        let caret = match (caret, ends) {
            (Some(p), _) => Some(p),
            (_, Some((_, true))) => None,
            _ if more => after.map(|id| Pos::new(id, 0)),
            // Nothing to write in after a table or a picture: a paragraph, new as well.
            _ => { let mut b = Block::text(""); b.paragraph_mark = Some(mark); let id = b.id; new.push(b); Some(Pos::new(id, 0)) }
        };
        // What follows goes on counting from the last part of `x`, or the pasted item right before it.
        let end = back_id.or_else(|| new.last().filter(|b| matches!(b.kind, BlockKind::Ordered { .. })).map(|b| b.id)).unwrap_or(x.id);
        let mut was = if number > 0 { counts(list) } else { HashMap::default() };
        past(&mut was, x.id, end);
        list.splice(i..i + 1, new);
        if number > 0 { count_on(list, &was); }
        match (caret, ends) {
            (Some(p), _) => self.sel = Selection::caret(p),
            (None, Some((id, _))) => self.caret_to_end_of(id),
            _ => {}
        }
        self.fix_selection();
    }

    /// Whether `t` is an insertion of the one who writes now.
    fn own(&self, t: &Tracked) -> bool { t.kind == TrackKind::Ins && !t.id.is_empty() && t.author == self.track_author() }

    pub(super) fn sibling_before(&self, id: BlockId) -> Option<&Block> {
        let path = self.path(id)?;
        siblings_at(&self.doc.blocks, &path).and_then(|(list, i)| list.get(i.checked_sub(1)?))
    }

    /// This author's new end of a paragraph right at `offset` in `id`: writing there goes on with it.
    pub(super) fn own_end_at(&self, id: BlockId, offset: usize, last: bool) -> Option<Tracked> {
        let here = if last { self.block(id).and_then(|b| b.paragraph_mark.as_ref()) } else { None };
        let before = if offset == 0 { self.sibling_before(id).and_then(|b| b.paragraph_mark.as_ref()) } else { None };
        before.or(here).into_iter().chain(here).find(|t| self.own(t)).cloned()
    }

    /// This author's deleted end of the paragraph before `id` or (`last`) of its own: deleting goes on with it.
    pub(super) fn own_gone_end_at(&self, id: BlockId, first: bool, last: bool) -> Option<Tracked> {
        let end = |b: Option<&Block>| b.and_then(|b| b.paragraph_mark.as_ref()).filter(|t| t.kind == TrackKind::Del && !t.id.is_empty() && t.author == self.track_author()).cloned();
        end(self.sibling_before(id).filter(|_| first)).or_else(|| end(self.block(id).filter(|_| last)))
    }

    /// `id` is a paragraph this author put in: what it is and how it looks is no change by itself.
    pub fn own_new(&self, id: BlockId) -> bool {
        let Some(b) = self.block(id).filter(|b| texty(b) && b.children.is_empty() && b.paragraph_format_revision.is_none()) else { return false };
        b.text.runs.iter().all(|r| r.marks.tracked.as_ref().is_some_and(|t| self.own(t)))
            && (b.paragraph_mark.as_ref().is_some_and(|t| self.own(t)) || self.sibling_before(id).is_some_and(|p| alike(p, b) && p.children.is_empty() && p.paragraph_mark.as_ref().is_some_and(|t| self.own(t))))
    }

    pub(super) fn all_own_new(&self, ids: &[BlockId]) -> bool { !ids.is_empty() && ids.iter().all(|id| self.own_new(*id)) }

    /// Whether nothing that was there comes after `id` in its item: moved out of that, it takes what follows along.
    pub(super) fn only_new_after(&self, id: BlockId) -> bool {
        // (One without a new end of its own has that of what was there.)
        let own = |b: &Block| self.own_new(b.id) && b.paragraph_mark.as_ref().is_some_and(|t| self.own(t));
        self.path(id).is_some_and(|path| siblings_at(&self.doc.blocks, &path).is_some_and(|(list, i)| list[i + 1..].iter().all(own)))
    }

    /// Of a new paragraph and the one before it, the new one gets the new end: they are the same
    /// until one of them changes.
    pub(super) fn own_ends(&mut self, ids: &[BlockId]) {
        for id in ids {
            if !self.own_new(*id) || self.block(*id).and_then(|b| b.paragraph_mark.as_ref()).is_some_and(|t| self.own(t)) { continue }
            let Some(before) = self.sibling_before(*id).map(|b| b.id) else { continue };
            let end = self.block_mut(*id).and_then(|b| b.paragraph_mark.take());
            let new = self.block_mut(before).and_then(|b| std::mem::replace(&mut b.paragraph_mark, end));
            if let Some(b) = self.block_mut(*id) { b.paragraph_mark = new; }
        }
    }

    /// The numbers in the lists `ids` are in, for `recount` once some are new or gone there.
    pub(super) fn counted(&self, ids: &[BlockId]) -> Vec<(Vec<Seg>, HashMap<BlockId, Count>)> {
        let mut out: Vec<(Vec<Seg>, _)> = vec![];
        for path in ids.iter().filter(|_| self.doc.tracking.enabled).filter_map(|id| self.path(*id)) {
            if out.iter().any(|(p, _)| siblings_at(&self.doc.blocks, p).map(|s| s.0.as_ptr()) == siblings_at(&self.doc.blocks, &path).map(|s| s.0.as_ptr())) { continue }
            if let Some((list, _)) = siblings_at(&self.doc.blocks, &path) { let was = counts(list); out.push((path, was)); }
        }
        out
    }

    pub(super) fn recount(&mut self, lists: Vec<(Vec<Seg>, HashMap<BlockId, Count>)>) {
        for (path, was) in lists { if let Some((list, _)) = container_mut(&mut self.doc.blocks, &path) { count_on(list, &was); } }
    }

    /// `recount` after `x` was divided: what follows counts on from its last part.
    fn recount_past(&mut self, mut lists: Vec<(Vec<Seg>, HashMap<BlockId, Count>)>, x: BlockId, end: BlockId) {
        for (_, was) in &mut lists { past(was, x, end); }
        self.recount(lists);
    }

    /// Enter while 修订 is on: the end of a paragraph is new, or the whole of the one it makes.
    pub(super) fn tracked_enter(&mut self) {
        if self.block_sel.is_some() || self.cell_sel.is_some() { return self.reject_track_edit(TrackEditError::Structure) }
        let (s, e) = self.ordered();
        if s.block != e.block { return self.replace_across(EditKind::Other, |c| c.tracked_enter()) }
        let Some(x) = self.block(s.block).filter(|b| texty(b)).cloned() else { return self.reject_track_edit(TrackEditError::Structure) };
        if x.text.is_empty() && self.own_new(x.id) && self.leave_list(x.id) { return }
        if foreign_insertion_intersects(&x.text, &(s.offset..e.offset), &self.track_author()) { return self.reject_track_edit(TrackEditError::DifferentAuthorInsertion) }
        // Neither the end nor the format of a paragraph is a revision twice; objects stay where the paragraph began.
        let within = s.offset > 0 && e.offset < x.text.len();
        if within && (x.paragraph_format_revision.is_some() || block_has_inline_object(&x)) { return self.reject_track_edit(TrackEditError::ParagraphBoundary) }
        let beside = |at: usize| x.text.spans().find(|(r, _)| r.start < at && at <= r.end).or_else(|| x.text.spans().find(|(r, _)| r.start == at)).and_then(|(_, m)| m.tracked.clone()).filter(|t| self.own(t));
        let mark = match beside(e.offset).or_else(|| self.own_end_at(x.id, s.offset, e.offset == x.text.len())) {
            Some(t) => t,
            None => { let Some(id) = self.allocate_track_id() else { return self.reject_track_edit(TrackEditError::IdExhausted) }; self.track_metadata(TrackKind::Ins, id) }
        };
        let generation = self.generation;
        let mut at = s.offset;
        if s != e {
            self.tracked_replace_range(x.id, s.offset..e.offset, "", EditKind::Other);
            if self.track_error.is_some() { return }
            at = if self.generation == generation { e.offset } else { self.sel.head.offset };
        }
        if self.generation == generation { self.checkpoint(EditKind::Other); }
        self.break_coalescing();
        let Some(mut x) = self.block(x.id).cloned() else { return };
        let (len, lists) = (x.text.len(), if let BlockKind::Ordered { .. } = x.kind { self.counted(&[x.id]) } else { vec![] });
        if at < len && all_new(&x.text.slice(0..at)) {
            // A new one above, or an empty one.
            let kind = match &x.kind { BlockKind::Heading { .. } => BlockKind::Text, k => k.clone().reset_for_split() };
            let mut b = if at > 0 { like(&x, x.text.slice(0..at)) } else { let mut b = Block::new(kind, RichText::default()); b.align = x.align; b };
            b.paragraph_mark = Some(mark);
            if let Some(x) = self.block_mut(x.id) {
                x.text = x.text.slice(at..len);
                // It has the number, and the old one the next.
                if let (BlockKind::Ordered { seq: number }, BlockKind::Ordered { seq }) = (&mut b.kind, &mut x.kind) { *number = seq.take(); }
            }
            self.insert_before(x.id, b);
            self.recount_past(lists, x.id, x.id);
            self.sel = Selection::caret(Pos::new(x.id, 0));
            return;
        }
        let mut typing = self.pending_marks.take().unwrap_or_else(|| x.text.marks_at(at));
        (typing.inline, typing.link, typing.code, typing.tracked, typing.format_revision) = (None, None, false, None, None);
        if at < len {
            let tail = x.text.split_off(at);
            let mut b = like(&x, tail);
            (b.children, b.folded, b.paragraph_mark) = (std::mem::take(&mut x.children), std::mem::take(&mut x.folded), x.paragraph_mark.replace(mark));
            let (id, end) = (x.id, b.id);
            self.sel = Selection::caret(Pos::new(end, 0));
            self.put_beside(x, b);
            self.recount_past(lists, id, end);
            return;
        }
        self.pending_marks = Some(typing);
        let kind = match &x.kind { BlockKind::Heading { level, .. } if x.folded => BlockKind::Heading { level: *level, seq_auto: false }, BlockKind::Heading { .. } => BlockKind::Text, k => k.clone().reset_for_split() };
        let mut b = Block::new(kind, RichText::default());
        b.align = if x.is_display_equation() { Align::Left } else { x.align };
        if matches!(x.kind, BlockKind::Text) { (b.para, b.ext) = (x.para, x.ext.as_ref().and_then(|e| e.for_split())); }
        let (id, end) = (x.id, b.id);
        self.sel = Selection::caret(Pos::new(end, 0));
        if alike(&x, &b) && x.children.is_empty() && x.paragraph_format_revision.is_none() && !block_has_inline_object(&x) {
            b.paragraph_mark = x.paragraph_mark.replace(mark);
            self.put_beside(x, b);
        } else {
            b.paragraph_mark = Some(mark);
            if !x.children.is_empty() && !x.folded { if let Some(x) = self.block_mut(x.id) { x.children.insert(0, b); } } else { let after = self.fold_end(x.id); self.put_after(after, b); }
        }
        self.recount_past(lists, id, end);
    }

    /// `x` as it is now, and `next` after it.
    fn put_beside(&mut self, x: Block, next: Block) {
        let id = x.id;
        if let Some(b) = self.block_mut(id) { *b = x; }
        self.put_after(id, next);
    }

    /// Enter in an empty new item, or an empty new last line of a quote: out of the list, of the quote.
    fn leave_list(&mut self, id: BlockId) -> bool {
        let Some(b) = self.block(id).cloned() else { return false };
        let nested = self.parent_is_text_block(id);
        let quote = self.parent_of(id).filter(|p| plain(&b) && matches!(p.kind, BlockKind::Quote | BlockKind::Callout { .. }) && p.children.len() > 1 && p.children.last().map(|c| c.id) == Some(id)).map(|p| p.id);
        if !b.kind.is_list() && !nested && quote.is_none() || nested && !self.only_new_after(id) { return false }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.own_ends(&[id]);
        let lists = self.counted(&[id]);
        if nested { self.outdent_one(id); }
        else if let Some(quote) = quote { if let Some(b) = self.remove_subtree(id) { self.put_after(quote, b); } }
        else if let Some(b) = self.block_mut(id) { b.kind = BlockKind::Text; }
        self.recount(lists);
        self.sel = Selection::caret(Pos::new(id, 0));
        true
    }

    /// Backspace at the start of a new paragraph: no heading or item any more, then further out.
    pub(super) fn tracked_degrade(&mut self, id: BlockId) -> bool {
        if !self.own_new(id) { return false }
        let nested = self.parent_is_text_block(id);
        if self.block(id).is_some_and(|b| matches!(b.kind, BlockKind::Text)) && !(nested && self.only_new_after(id)) { return false }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.own_ends(&[id]);
        let lists = self.counted(&[id]);
        match self.block_mut(id) { Some(b) if !matches!(b.kind, BlockKind::Text) => b.kind = BlockKind::Text, _ => { self.outdent_one(id); } }
        self.recount(lists);
        true
    }

    /// Take the end between two paragraphs away, where one of them is new. The caret only goes
    /// past one deleted already; `forward`: to `right`.
    pub(super) fn tracked_join(&mut self, left: BlockId, right: BlockId, forward: bool) -> bool {
        let (Some(l), Some(r)) = (self.block(left).cloned(), self.block(right).cloned()) else { return false };
        let len = l.text.len();
        let end = r.paragraph_mark.as_ref().is_some_and(|t| self.own(t)) && r.children.is_empty();
        if texty(&r) && r.text.is_empty() && (end || self.own_new(right) && (!texty(&l) || self.next_paragraph_sibling(left) != Some(right))) {
            // Nothing to join: it is just gone.
            let gone = if end { right } else { self.sibling_before(right).map_or(right, |b| b.id) };
            if !self.review_pick(&Pick { ends: [gone].into_iter().collect(), ..Default::default() }, false) { return false }
            self.sel = Selection::caret(Pos::new(left, len));
            return true;
        }
        if self.next_paragraph_sibling(left) != Some(right) || !texty(&l) || !texty(&r) { return false }
        if l.paragraph_mark.as_ref().is_some_and(|t| t.kind == TrackKind::Del) {
            self.sel = Selection::caret(if forward { Pos::new(right, 0) } else { Pos::new(left, len) });
            self.break_coalescing();
            return true;
        }
        let new = l.paragraph_mark.as_ref().is_some_and(|t| self.own(t));
        // Both new: the text goes on as what `left` is.
        let on = new && end && !l.text.is_empty() && l.children.is_empty() && l.paragraph_format_revision.is_none() && r.paragraph_format_revision.is_none();
        if new && !on {
            if !self.review_pick(&Pick { ends: [left].into_iter().collect(), ..Default::default() }, false) { return false }
            self.sel = Selection::caret(if self.path(left).is_some() { Pos::new(left, len) } else { Pos::new(right, 0) });
            return true;
        }
        if on || self.own_new(right) {
            self.checkpoint(EditKind::Other);
            self.break_coalescing();
            let lists = self.counted(&[right]);
            self.remove_subtree(right);
            if let Some(b) = self.block_mut(left) {
                if on && all_new(&b.text) && marked(&r.kind) && (std::mem::discriminant(&b.kind) == std::mem::discriminant(&r.kind) || !all_new(&r.text)) { b.kind = r.kind.clone(); }
                b.text.append(&r.text);
                if on { b.paragraph_mark = r.paragraph_mark.clone(); }
            }
            self.recount(lists);
            self.sel = Selection::caret(Pos::new(left, len));
            return true;
        }
        false
    }
}

/// The insertions and deletions more than one kind of change makes up, by id.
pub fn joint_changes(blocks: &[Block]) -> HashMap<String, Tracked> {
    fn add<'a>(seen: &mut HashMap<&'a str, (&'a Tracked, u8)>, t: &'a Tracked, kind: u8) {
        if t.id.is_empty() { return }
        let e = seen.entry(&t.id).or_insert((t, 0));
        if e.0 == t { e.1 |= kind; }
    }
    fn walk<'a>(blocks: &'a [Block], seen: &mut HashMap<&'a str, (&'a Tracked, u8)>) {
        for b in blocks {
            for t in b.text.runs.iter().filter_map(|r| r.marks.tracked.as_ref()) { add(seen, t, 1); }
            if let Some(t) = &b.paragraph_mark { add(seen, t, 2); }
            walk(&b.children, seen);
            if let BlockKind::Table(t) = &b.kind {
                if let Some(mark) = t.whole_revision() && t.row_revisions.iter().all(|r| r.as_ref() == Some(mark)) { add(seen, mark, 4); }
                for cell in t.rows.iter().flatten() { walk(&cell.blocks, seen); }
            }
        }
    }
    let mut seen = HashMap::default();
    walk(blocks, &mut seen);
    seen.into_iter().filter(|(_, (_, kinds))| kinds.count_ones() > 1).map(|(id, (t, _))| (id.to_string(), t.clone())).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::docxml::{parse, serialize};

    pub const TARGETS: &[&str] = &[
        "<p>ab</p>", "<p></p>", "<p>ab</p><p>cd</p>", "<p>a<b>b</b></p><p></p><p>cd</p>", "<h1>ab</h1><p>cd</p>", "<p align=\"center\">ab</p><hr/><p>cd</p>",
        "<ol><li seq=\"3\">ab</li><li seq=\"auto\">cd</li><li seq=\"7\">e</li><li seq=\"auto\">f</li></ol><p>g</p>", "<ul><li>ab<ul><li>cd</li></ul></li><li>e</li></ul>", "<checkbox done=\"true\">ab</checkbox><p>c</p>",
        "<blockquote><p>ab</p><p>cd</p></blockquote><p>e</p>", "<callout emoji=\"💡\"><p>ab</p></callout><p>c</p>",
        "<grid><column width-ratio=\"0.5\"><p>ab</p></column><column width-ratio=\"0.5\"><p>c</p></column></grid><p>e</p>",
        "<table><tr><td><p>ab</p></td><td><p>c</p></td></tr><tr><td><p>d</p></td><td><p>e</p></td></tr></table><p>f</p>",
        "<table><tr><td><table><tr><td><p>ab</p></td><td><p>c</p></td></tr></table><p>d</p></td><td><p>e</p></td></tr></table><p>f</p>",
    ];
    pub const PICTURE: &str = "<img src=\"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==\" width=\"1\" height=\"1\"/>";
    const TABLE: &str = "<table><thead><tr><th><p>H</p></th><th><p>I</p></th></tr></thead><tbody><tr><td colspan=\"2\"><p>J</p></td></tr></tbody></table>";

    fn pastes() -> Vec<String> {
        let mut out: Vec<String> = ["<p>X</p><p>Y</p>", "<p>X</p><p></p>", "<p></p><p>X</p>", "<p>X</p><h2>Y</h2>", "<h2>X</h2><p>Y</p>", "<h2>X</h2>", "<p align=\"center\">X</p><p align=\"center\">Y</p>",
            "<ul><li>X</li><li>Y</li></ul>", "<ol><li seq=\"1\">X</li></ol><p>Y</p><h2>Z</h2>", "<p>X</p><ol><li seq=\"5\">Y</li></ol>", "<ol><li seq=\"1\">X</li><li seq=\"auto\">Y</li></ol>", "<ul><li>X<ul><li>Y</li></ul></li></ul>", "<p>X</p><blockquote><p>Y</p></blockquote><p>Z</p>", "<hr/>", "<p>X</p><hr/><p>Y</p>", "<page-break/>", "<p>X</p><page-break/><p>Y</p>",
            "<checkbox done=\"false\">X</checkbox><checkbox done=\"true\">Y</checkbox>"].map(String::from).into();
        out.extend([PICTURE.to_string(), format!("<p>X</p>{PICTURE}<p>Y</p>"), format!("{TABLE}<p>X</p>"), format!("<p>X</p>{TABLE}"), format!("<p>X</p>{TABLE}<p>Y</p>"), TABLE.into(), format!("{TABLE}{TABLE}"), format!("<table><tr><td>{TABLE}<p>X</p></td><td><p>Y</p></td></tr></table><p></p>")]);
        out
    }

    pub fn doc(x: &str) -> Core {
        let mut c = Core::new(parse(&format!("<title>t</title>{x}")).unwrap());
        c.set_tracking(true, "Ada");
        c
    }

    pub fn xml(blocks: &[Block]) -> String { serialize(&Document { blocks: blocks.to_vec(), ..Default::default() }).split_once("</title>").map(|(_, b)| b.lines().map(str::trim_start).collect()).unwrap_or_default() }

    pub fn body(c: &Core) -> String { xml(&c.doc.blocks) }

    /// The letters there are, but for what is deleted: new paragraphs may be divided otherwise than without 修订.
    pub fn letters(c: &Core) -> Vec<char> {
        let mut out = vec![];
        c.doc.for_each_block(|b| out.extend(b.text.spans().filter(|(_, m)| m.tracked.as_ref().is_none_or(|t| t.kind != TrackKind::Del)).flat_map(|(r, _)| b.text.text[r].chars())));
        out.sort();
        out
    }

    pub fn stops(c: &Core) -> Vec<ReviewTarget> {
        let mut out: Vec<ReviewTarget> = vec![];
        while let Some(t) = c.next_review(out.last().map_or(Pos::new(TITLE, 0), |t| t.position), out.last(), true) {
            if out.contains(&t) { break }
            out.push(t);
        }
        out
    }

    /// The text of each paragraph, and what there is of tables, pictures and lines.
    pub fn lines(xml: &str) -> Vec<&str> { xml.split(['<', '>']).filter(|s| !s.is_empty() && !["p", "ul", "ol", "li", "checkbox", "blockquote"].contains(&s.trim_start_matches('/').split(' ').next().unwrap())).collect() }

    /// `c` once saved as docx and opened again.
    pub fn reopened(c: &Core, what: &str) -> Core {
        let bytes = crate::docx::export(&c.doc, &Default::default()).bytes;
        let mut doc = crate::docx::import(&bytes, &crate::docx::ImportOptions { columns: true, ..Default::default() }).unwrap_or_else(|e| panic!("{what}: {e}\n{}", body(c))).doc;
        doc.tracking = c.doc.tracking.clone();
        Core::new(doc)
    }

    /// Carets in every paragraph of `c`: at its start, in it, at its end.
    pub fn carets(c: &Core) -> Vec<Pos> {
        c.units().iter().filter(|u| u.text && u.id != TITLE).flat_map(|u| { let n = c.len_of(u.id); let mut at = vec![0, n / 2, n]; at.dedup(); at.into_iter().map(|o| Pos::new(u.id, o)) }).collect()
    }

    // One test each for the threads.
    /// With 修订 on, `put` into the document at `offset` of the paragraph that reads `text`.
    fn put(c: &mut Core, text: &str, offset: usize, put: impl FnOnce(&mut Core)) {
        let id = c.units().iter().find(|u| u.text && u.id != TITLE && c.text_of(u.id).is_some_and(|t| t.text == text)).unwrap().id;
        c.sel = Selection::caret(Pos::new(id, offset));
        put(c);
    }

    #[test]
    fn only_what_is_selected_is_reviewed() {
        let mut c = doc("<p>ab</p><p>cd</p>");
        put(&mut c, "ab", 1, |c| c.paste_lines("X\nY\nZ"));
        let id = |c: &Core, i: usize| c.doc.blocks[i].id;
        // The first two of the three new pieces, with the ends of their paragraphs.
        let (from, to) = (Pos::new(id(&c, 0), 0), Pos::new(id(&c, 2), 0));
        let whole = c.doc.clone();
        assert!(c.review_range(from, to, true) > 0 && c.take_track_error().is_none());
        assert_eq!(c.doc.blocks.iter().map(|b| (b.text.text.as_str(), b.paragraph_mark.is_some(), b.text.runs.iter().any(|r| r.marks.tracked.is_some()))).collect::<Vec<_>>(),
            [("aX", false, false), ("Y", false, false), ("Zb", false, true), ("cd", false, false)]);
        let mut c = Core::new(whole);
        assert!(c.review_range(from, to, false) > 0 && c.take_track_error().is_none());
        assert_eq!(c.doc.blocks.iter().map(|b| b.text.text.as_str()).collect::<Vec<_>>(), ["aZb", "cd"]);
    }

    /// Word gives each row, each end of a paragraph and each piece of text an id of its own.
    #[test]
    fn a_table_from_word_is_one_change_and_so_is_a_row() {
        let new = |id: u32, by: &str| format!("{by}-id=\"{id}\" {by}-author=\"Bo\" {by}-date=\"2026-01-01T00:00:00Z\"");
        let row = |id: u32| format!("<tr row-change=\"ins\" {}><td><p pmark=\"ins\" {}><span track=\"ins\" {}>x</span></p><p><span track=\"ins\" {}>y</span></p></td></tr>", new(id, "row"), new(id + 1, "pmark"), new(id + 2, "track"), new(id + 3, "track"));
        for (table, left) in [(format!("<table>{}{}</table>", row(5), row(15)), ""), (format!("<table><tr><td><p>old</p></td></tr>{}</table>", row(5)), "old")] {
            for accept in [true, false] {
                let mut c = doc(&format!("<p>ab</p>{table}<p>cd</p>"));
                let stops = stops(&c);
                assert_eq!(stops.len(), 1, "{stops:?}");
                assert!(c.review_target(&stops[0], accept), "{:?}", c.take_track_error());
                assert!(!body(&c).contains("Bo"), "{}", body(&c));
                let mut want: Vec<char> = format!("abcd{left}{}", if !accept { "" } else if left.is_empty() { "xyxy" } else { "xy" }).chars().collect();
                want.sort();
                assert_eq!(letters(&c).into_iter().filter(|c| c.is_alphabetic()).collect::<Vec<_>>(), want);
            }
        }
    }

    #[test]
    fn what_cant_be_recorded_is_refused_with_a_reason() {
        let refused = |from: &str, text: &str, offset: usize, d: &str| {
            let mut c = doc(from);
            let before = body(&c);
            put(&mut c, text, offset, |c| c.paste_doc(parse(d).unwrap(), false));
            assert_eq!(body(&c), before);
            c.take_track_error()
        };
        let cells = "<table><tr><td><p>ab</p></td><td><p>c</p></td></tr></table>";
        assert_eq!(refused(cells, "ab", 0, TABLE), Some(TrackEditError::PasteCells));
        assert_eq!(refused("<p>ab</p>", "ab", 1, "<whiteboard token=\"x\"/>"), Some(TrackEditError::PasteObject));
        // Of more than that only that is left out.
        let mut c = doc("<p>ab</p>");
        put(&mut c, "ab", 1, |c| c.paste_doc(parse("<p>X</p><whiteboard token=\"x\"/><p>Y</p>").unwrap(), false));
        assert!(c.take_track_error().is_none() && c.notice.is_some());
        assert_eq!(c.doc.blocks.iter().map(|b| b.text.text.as_str()).collect::<Vec<_>>(), ["aX", "Yb"]);
    }

    /// Enter before the text of an item: the new one above it has its number, and goes with it.
    #[test]
    fn enter_and_backspace_in_a_list_are_taken_back() {
        let from = "<ol><li seq=\"3\">ab</li><li seq=\"auto\">cd</li></ol><checkbox done=\"true\">e</checkbox>";
        for (text, offset) in [("ab", 0), ("ab", 1), ("ab", 2), ("cd", 0), ("cd", 1), ("e", 0), ("e", 1)] {
            let mut c = doc(from);
            let before = body(&c);
            put(&mut c, text, offset, |c| c.enter());
            assert!(c.take_track_error().is_none() && c.doc.blocks.len() == 4, "{text} {offset}");
            let mut again = Core::new(c.doc.clone());
            assert!(c.review_all(false) > 0);
            assert_eq!(body(&c), before, "{text} {offset}");
            // Its own new end goes at once; an empty item is a paragraph first.
            again.sel = Selection::caret(Pos::new(again.doc.blocks[if text == "ab" { 1 } else if text == "cd" { 2 } else { 3 }].id, 0));
            for _ in 0..2 { if body(&again) != before { again.backspace(); } }
            assert_eq!(body(&again), before, "{text} {offset}");
        }
    }

    #[test]
    fn a_paste_is_one_insertion_in_text() { a_paste_is_one_insertion(&TARGETS[..4]); }

    #[test]
    fn a_paste_is_one_insertion_around_text() { a_paste_is_one_insertion(&TARGETS[4..6]); }

    #[test]
    fn a_paste_is_one_insertion_in_lists() { a_paste_is_one_insertion(&TARGETS[6..9]); }

    #[test]
    fn a_paste_is_one_insertion_in_containers() { a_paste_is_one_insertion(&TARGETS[9..12]); }

    #[test]
    fn a_paste_is_one_insertion_in_tables() { a_paste_is_one_insertion(&TARGETS[12..]); }

    fn a_paste_is_one_insertion(targets: &[&str]) {
        let mut n = 0;
        for target in targets { for paste in pastes() {
            let from = doc(target);
            for at in carets(&from) {
                let d = parse(&format!("<title></title>{paste}")).unwrap();
                let what = format!("{paste}\n at {} of {target}", at.offset);
                let mut c = Core::new(from.doc.clone());
                let mut free = Core::new(from.doc.clone());
                free.set_tracking(false, "Ada");
                (c.sel, free.sel) = (Selection::caret(at), Selection::caret(at));
                let before = body(&c);
                c.paste_doc(d.clone(), false);
                if let Some(e) = c.take_track_error() {
                    let mut solid = d.blocks.iter().filter(|b| !(plain(b) && b.text.is_empty()));
                    let table = matches!(solid.next().map(|b| &b.kind), Some(BlockKind::Table(_))) && solid.next().is_none();
                    assert!(e == TrackEditError::PasteCells && table && c.is_in_table(at.block), "{what}: {e:?}");
                    assert_eq!(body(&c), before);
                    continue;
                }
                let after = body(&c);
                if paste == "<page-break/>" && c.path(at.block).unwrap().len() > 1 { assert!(after == before && c.notice.take().is_some(), "{what}"); continue }
                n += 1;
                assert_eq!(xml(&parse(&format!("<title></title>{after}")).unwrap_or_else(|e| panic!("{what}: {e:?}\n{after}")).blocks), after, "{what}");
                assert!(c.path(c.sel.head.block).is_some() && c.sel.is_collapsed(), "{what}");
                let stops = stops(&c);
                assert_eq!(stops.len(), 1, "{what}\n{after}\n{stops:?}");
                free.paste_doc(d, false);
                for all in [true, false] { for accept in [true, false] {
                    let mut c = Core::new(c.doc.clone());
                    if all { assert!(c.review_all(accept) > 0, "{what}"); } else { assert!(c.review_target(&stops[0], accept), "{what}: {:?}", c.take_track_error()); }
                    if accept { assert_eq!(letters(&c), letters(&free), "{what}"); assert!(!body(&c).contains("Ada"), "{what}\n{}", body(&c)); } else { assert_eq!(body(&c), before, "{what}\n{after}"); }
                    assert!(c.undo());
                    assert_eq!(body(&c), after, "{what}");
                } }
                let saved = reopened(&c, &what);
                assert_eq!(body(&reopened(&saved, &what)), body(&saved), "{what}\n{after}");
                for accept in [true, false] {
                    let (mut c, mut saved) = (Core::new(c.doc.clone()), Core::new(saved.doc.clone()));
                    let stops = self::stops(&saved);
                    assert_eq!(stops.len(), 1, "{what}\n{after}\n{}\n{stops:?}", body(&saved));
                    assert!(c.review_all(accept) > 0 && saved.review_target(&stops[0], accept));
                    let (saved, plain) = (body(&saved), body(&reopened(&c, &what)));
                    // Accepted, what comes after new items keeps the number and the level it had.
                    if accept { assert_eq!(lines(&saved), lines(&plain), "{what}\n{after}") } else { assert_eq!(saved, plain, "{what}\n{after}") }
                }
                assert!(c.undo());
                assert_eq!(body(&c), before, "{what}");
                assert!(!c.undo() || body(&c) == before);
            }
        } }
        assert!(n > 90, "{n}");
    }

    /// A table all new, or all deleted, in several changes: each is reviewed by itself, or, where
    /// what is left could not be kept, none of them until all are.
    #[test]
    fn rows_of_several_changes_are_reviewed_apart() {
        let by = |kind, id: &str, author: &str, date: &str| Some(Tracked { kind, id: id.into(), author: author.into(), date: format!("2026-02-03T04:0{date}:00Z") });
        let plain = "<table><tr><td><p>a</p></td><td><p>b</p></td></tr><tr><td><p>c</p></td><td><p>d</p></td></tr><tr><td><p>e</p></td><td><p>f</p></td></tr></table>";
        let header = plain.replacen("<table><tr><td><p>a</p></td><td><p>b</p></td></tr>", "<table><thead><tr><th><p>a</p></th><th><p>b</p></th></tr></thead>", 1);
        let merged = "<table><tr><td rowspan=\"2\"><p>a</p></td><td><p>b</p></td></tr><tr><td><p>d</p></td></tr><tr><td><p>e</p></td><td><p>f</p></td></tr></table>";
        let letters = |c: &Core| c.units().iter().filter(|u| u.text && u.id != TITLE).map(|u| c.text_of(u.id).unwrap().text.clone()).collect::<String>();
        for (shape, x) in [("plain", format!("<p>x</p>{plain}")), ("header", format!("<p>x</p>{header}")), ("merged", format!("<p>x</p>{merged}")), ("nested", format!("<p>x</p><table><tr><td>{plain}</td></tr></table>"))] {
            for kind in [TrackKind::Ins, TrackKind::Del] { for (author, date) in [("Grace", "6"), ("Ada", "7")] { for ids in [["1", "2", "2"], ["", "", ""]] {
                let mut c = doc(&x);
                let mut table = None;
                c.doc.for_each_block(|b| if let BlockKind::Table(t) = &b.kind && t.rows.len() == 3 { table = Some(b.id); });
                let table = table.unwrap();
                c.table_mut(table).unwrap().row_revisions = vec![by(kind, ids[0], "Ada", "6"), by(kind, ids[1], author, date), by(kind, ids[2], author, date)];
                let all = letters(&c);
                let what = format!("{shape} {kind:?} {author} {ids:?}");
                // Rows with one id are one stop.
                assert_eq!(stops(&c).len(), if ids[0].is_empty() { 3 } else { 2 }, "{what}");
                // A file keeps whose each row is.
                let back = reopened(&c, &what);
                let mut marks = vec![];
                back.doc.for_each_block(|b| if let BlockKind::Table(t) = &b.kind && t.rows.len() == 3 { marks = t.row_revisions.iter().flatten().map(|m| (m.kind, m.author.clone(), m.date.clone())).collect(); });
                assert_eq!(marks, c.table(table).unwrap().row_revisions.iter().flatten().map(|m| (m.kind, m.author.clone(), m.date.clone())).collect::<Vec<_>>(), "{what}");
                // The first change taken by itself: the other one stays as it is.
                for accept in [true, false] {
                    let mut one = Core::new(c.doc.clone());
                    let first = stops(&one)[0].clone();
                    let gone = (kind == TrackKind::Del) == accept;
                    if one.review_target(&first, accept) {
                        assert!(shape != "merged" || !gone, "{what}");
                        let t = one.table(table).unwrap();
                        assert_eq!((t.rows.len(), t.row_revisions.iter().flatten().count()), (if gone { 2 } else { 3 }, 2), "{what} {accept}");
                        assert_eq!(t.row_revisions[t.rows.len() - 1], by(kind, ids[2], author, date));
                        assert_eq!(letters(&one), if gone { all.replacen("ab", "", 1) } else { all.clone() }, "{what} {accept}");
                        assert_eq!(crate::docxml::parse(&serialize(&one.doc)).unwrap().blocks.len(), one.doc.blocks.len(), "{what} {accept}");
                        if shape != "nested" { reopened(&one, &what); }
                        assert!(one.undo() && one.doc.blocks == c.doc.blocks, "{what} {accept}");
                    } else {
                        assert!(matches!(one.take_track_error(), Some(TrackEditError::ReviewTable)) && one.doc.blocks == c.doc.blocks, "{what} {accept}");
                        assert!(shape == "merged" || shape == "nested" && !gone, "{what} {accept}");
                    }
                    // All of them, however that is asked for.
                    for selected in [false, true] {
                        let mut every = Core::new(c.doc.clone());
                        let us: Vec<_> = every.units().iter().filter(|u| u.text && u.id != TITLE).map(|u| u.id).collect();
                        let (from, to) = (Pos::new(us[0], 0), Pos::new(*us.last().unwrap(), 1));
                        assert!(if selected { every.review_range(from, to, accept) } else { every.review_all(accept) } > 0, "{what}");
                        assert!(!every.has_tracked(), "{what} {accept} {selected}");
                        assert_eq!(letters(&every), if gone { "x".to_string() } else { all.clone() }, "{what} {accept} {selected}");
                    }
                }
            } } }
        }
    }

    /// Whatever a paragraph goes through on its way back, it has the tick and the format it had.
    #[test]
    fn a_divided_paragraph_comes_back_with_its_tick_and_format() {
        let new = |id: &str| format!("pmark=\"ins\" pmark-id=\"{id}\" pmark-author=\"Ada\" pmark-date=\"2026-02-03T04:0{id}:00Z\"");
        let text = |id: &str, t: &str| format!("<span track=\"ins\" track-id=\"{id}\" track-author=\"Ada\" track-date=\"2026-02-03T04:0{id}:00Z\">{t}</span>");
        for (x, want) in [
            // The first part of a ticked one last in an item, in front of a heading that is new.
            (format!("<ul><li {}><checkbox done=\"true\" {}>do</checkbox></li></ul><h2 {}>{}</h2><checkbox done=\"false\">ne</checkbox>", new("1"), new("2"), new("3"), text("3", "X")), "<checkbox done=\"true\">done</checkbox>"),
            // The same in front of a quote.
            (format!("<checkbox done=\"true\" {}>do</checkbox><blockquote><p {}>{}</p><checkbox done=\"false\">ne</checkbox></blockquote>", new("1"), new("2"), text("2", "X")), "<blockquote><checkbox done=\"true\">done</checkbox></blockquote>"),
            // The last part in an item that is new.
            (format!("<p {}>quo</p><ol><li seq=\"1\" {}>{}<p align=\"center\">ted</p></li></ol>", new("1"), new("2"), text("2", "X")), "<p align=\"center\">quoted</p>"),
            (format!("<checkbox done=\"false\" {}>{}<checkbox done=\"true\">b</checkbox></checkbox>", new("1"), text("2", "X")), "<checkbox done=\"true\">b</checkbox>"),
        ] {
            let c = doc(&x);
            let mut all = Core::new(c.doc.clone());
            all.review_all(false);
            assert_eq!(body(&all), want, "{x}");
            // One by one, whichever comes first.
            for first in 0..stops(&c).len() { for forward in [true, false] {
                let mut one = Core::new(c.doc.clone());
                one.review_target(&stops(&c)[first], false);
                one.take_track_error();
                for _ in 0..20 {
                    let left = stops(&one);
                    let next = if forward { left.iter().find(|t| Core::new(one.doc.clone()).review_target(t, false)) } else { left.iter().rev().find(|t| Core::new(one.doc.clone()).review_target(t, false)) };
                    let Some(t) = next.cloned() else { break };
                    one.review_target(&t, false);
                }
                assert_eq!(body(&one), want, "{first} {forward}: {x}");
            } }
        }
    }
}
