//! Deleting while 修订 is on, of more than text in one paragraph: the text, the ends of its
//! paragraphs, tables, pictures and lines are marked as one deletion ([`Core::tracked_delete`]),
//! which is reviewed as one. What this author put in before is gone at once.

use super::core::*;
use super::revise::{settle, texty, Pick};
use crate::model::*;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::ops::Range;

/// What is to be deleted.
pub(super) enum Area {
    /// From one position to another one after it, in another block.
    Text(Pos, Pos),
    /// All there is of these blocks.
    Blocks(Vec<BlockId>),
    /// What is in these cells of a table.
    Cells(BlockId, Vec<(usize, usize)>),
}

/// The blocks that text runs through, lists and quotes with what is in them, up to the end of the
/// document, a cell, a callout or a column.
enum Piece {
    /// `past`: with its end.
    Text { id: BlockId, taken: Option<Range<usize>>, past: bool },
    /// A table, a picture and the like; `gone`: all of it.
    Other { id: BlockId, gone: bool },
}

/// What happens to which block.
#[derive(Default)]
struct Plan {
    text: HashMap<BlockId, Range<usize>>,
    ends: HashSet<BlockId>,
    /// Tables, pictures and lines that go as a whole.
    whole: HashSet<BlockId>,
    /// All of these, and what they are in.
    touched: HashSet<BlockId>,
    /// Ends this author put in that go at once: something follows them to join.
    own: Pick,
}

/// What a deletion can be recorded of, apart from text: `paragraph_mark` stands for all of it.
fn erasable(kind: &BlockKind) -> bool { matches!(kind, BlockKind::Image { .. } | BlockKind::Divider | BlockKind::PageBreak) }

struct Walk<'a> {
    part: &'a dyn Fn(&Block) -> Option<(Range<usize>, bool)>,
    whole: &'a dyn Fn(&Block) -> bool,
    cell: &'a dyn Fn(BlockId, usize, usize) -> bool,
    plan: Plan,
    /// With whether all of it goes, what it is in as well.
    flows: Vec<(Vec<Piece>, bool)>,
}

impl Walk<'_> {
    /// `all`: whatever is in `list` goes. Whether anything does.
    fn list(&mut self, list: &[Block], all: bool, flow: &mut Vec<Piece>) -> Result<bool, TrackEditError> {
        let mut any = false;
        for b in list {
            let all = all || (self.whole)(b);
            let hit = match &b.kind {
                k if k.has_text() => {
                    let taken = if all { Some((0..b.text.len(), true)) } else { (self.part)(b) };
                    let hit = taken.is_some();
                    if hit && !texty(b) { return Err(TrackEditError::CodeBlock) }
                    let (taken, past) = taken.map_or((None, false), |(r, past)| (Some(r), past));
                    if let Some(r) = &taken { self.plan.text.insert(b.id, r.clone()); }
                    flow.push(Piece::Text { id: b.id, taken, past });
                    self.list(&b.children, all, flow)? || hit
                }
                BlockKind::Quote => self.list(&b.children, all, flow)?,
                BlockKind::Callout { .. } | BlockKind::Column { .. } => {
                    let hit = self.apart(&b.children, all, all)?;
                    flow.push(Piece::Other { id: b.id, gone: all });
                    hit
                }
                BlockKind::Grid => {
                    let mut hit = false;
                    for c in &b.children { hit |= self.apart(&c.children, all, all)?; if hit { self.plan.touched.insert(c.id); } }
                    flow.push(Piece::Other { id: b.id, gone: all });
                    hit
                }
                BlockKind::Table(t) => {
                    let mut hit = all;
                    if all { self.plan.whole.insert(b.id); } else {
                        for (r, row) in t.rows.iter().enumerate() { for (c, cell) in row.iter().enumerate() { hit |= self.apart(&cell.blocks, (self.cell)(b.id, r, c), false)?; } }
                    }
                    flow.push(Piece::Other { id: b.id, gone: all });
                    hit
                }
                _ => {
                    let hit = all || (self.part)(b).is_some();
                    if hit && !erasable(&b.kind) { return Err(TrackEditError::DeleteObject) }
                    if hit { self.plan.whole.insert(b.id); }
                    flow.push(Piece::Other { id: b.id, gone: hit });
                    hit
                }
            };
            if hit { self.plan.touched.insert(b.id); any = true; }
        }
        Ok(any)
    }

    /// `list` is a cell, a callout or a column; `whole`: which goes with it.
    fn apart(&mut self, list: &[Block], all: bool, whole: bool) -> Result<bool, TrackEditError> {
        let mut flow = vec![];
        let any = self.list(list, all, &mut flow)?;
        if any { self.flows.push((flow, whole)); }
        Ok(any)
    }
}

impl Core {
    /// Mark what is in `area` as one deletion. False, with the reason told, if that can't be recorded;
    /// nothing is changed then. The caret goes after what is deleted: text that replaces it goes there.
    pub(super) fn tracked_delete(&mut self, area: Area, kind: EditKind) -> bool {
        match self.erase(&area) {
            Ok((blocks, caret, changed)) => {
                if changed {
                    if self.cell_sel.is_some() || blocks_have_row_revisions(&blocks) { self.checkpoint_table_rows(); self.break_coalescing(); } else { self.checkpoint(kind); }
                    self.doc.blocks = blocks;
                    self.normalize();
                }
                self.track_error = None;
                (self.block_sel, self.cell_sel) = (None, None);
                self.sel = Selection::caret(caret);
                self.fix_selection();
                true
            }
            Err(e) => { self.reject_track_edit(e); false }
        }
    }

    /// Backspace at the beginning of paragraph `id`, or (`forward`) Delete at its end: the end before
    /// what is next to it goes, or the picture or line there. Past what is deleted already.
    pub(super) fn tracked_boundary(&mut self, id: BlockId, forward: bool) {
        let units = self.units();
        let Some(i) = units.iter().position(|u| u.id == id) else { return };
        let gone = |b: &Block| match &b.kind { BlockKind::Table(t) => t.all_rows_revised(), _ => b.paragraph_mark.as_ref() }.is_some_and(|t| t.kind == TrackKind::Del);
        let over = |u: &&Unit| {
            let table = if u.scope == units[i].scope { None } else { self.enclosing_table_in(u.id, units[i].scope) };
            !u.text && self.block(u.id).is_some_and(gone) || table.and_then(|t| self.block(t)).is_some_and(gone)
        };
        let beside = if forward { units[i + 1..].iter().find(|u| !over(u)) } else { units[..i].iter().rev().find(|u| !over(u)) };
        let Some(beside) = beside.filter(|u| u.scope == units[i].scope && u.id != TITLE) else { return self.reject_track_edit(TrackEditError::ParagraphBoundary) };
        let here = self.sel;
        if !beside.text {
            if self.tracked_delete(Area::Blocks(vec![beside.id]), EditKind::Other) { self.sel = here; }
            return;
        }
        let (left, right) = if forward { (id, beside.id) } else { (beside.id, id) };
        let (from, to) = (Pos::new(left, self.len_of(left)), Pos::new(right, 0));
        if self.block(left).is_some_and(gone) { self.sel = Selection::caret(if forward { to } else { from }); return self.break_coalescing() }
        if self.tracked_delete(Area::Text(from, to), EditKind::Other) { self.sel = Selection::caret(if forward { to } else { from }); self.fix_selection(); }
    }

    /// The document without what is in `area`, where the caret is then, and whether that is any change.
    fn erase(&mut self, area: &Area) -> Result<(Vec<Block>, Pos, bool), TrackEditError> {
        let units = self.units();
        let at = unit_positions(&units);
        let place = |id: BlockId| at.get(&id).copied();
        let (from, to) = match area { Area::Text(s, e) => (place(s.block), place(e.block)), _ => (None, None) };
        let first = match area { Area::Text(s, _) => Some(s.block), _ => None };
        if first == Some(TITLE) { return Err(TrackEditError::Structure) }
        let part = |b: &Block| {
            let (Area::Text(s, e), Some(from), Some(to)) = (area, from, to) else { return None };
            let i = place(b.id).filter(|i| (from..=to).contains(i))?;
            Some((if i == from { s.offset } else { 0 }..if i == to { e.offset } else { b.text.len() }, i != to))
        };
        let whole = |b: &Block| match area {
            Area::Blocks(ids) => ids.contains(&b.id),
            Area::Text(s, e) if matches!(b.kind, BlockKind::Table(_) | BlockKind::Callout { .. } | BlockKind::Grid) => {
                let inside = units_of(b);
                let end = |u: Option<&Unit>| u.and_then(|u| place(u.id));
                let (Some(a), Some(z), Some(from), Some(to)) = (end(inside.first()), end(inside.last()), from, to) else { return false };
                (from < a || from == a && s.offset == 0) && (z < to || z == to && e.offset >= self.len_of(e.block)) && (from < a || z < to)
            }
            _ => false,
        };
        let cell = |table: BlockId, r: usize, c: usize| matches!(area, Area::Cells(t, cells) if *t == table && cells.contains(&(r, c)));
        let mut walk = Walk { part: &part, whole: &whole, cell: &cell, plan: Plan::default(), flows: vec![] };
        let mut flow = vec![];
        walk.list(&self.doc.blocks, false, &mut flow)?;
        walk.flows.push((flow, false));
        let Walk { mut plan, flows, .. } = walk;

        let me = self.track_author();
        let own = |t: &Tracked| t.kind == TrackKind::Ins && !t.id.is_empty() && t.author == me;
        let mut blocks: HashMap<BlockId, Block> = HashMap::default();
        self.doc.for_each_block(|b| if plan.touched.contains(&b.id) { blocks.insert(b.id, b.clone()); });
        for (flow, whole) in &flows {
            // What stays behind a paragraph (a part of the deletion, or not), and what follows it once this author's own is gone.
            let (mut stays, mut next) = (None, None);
            for piece in flow.iter().rev() {
                match piece {
                    Piece::Other { id, gone } => {
                        if !gone { stays = Some(None); }
                        let new = |b: &Block| match &b.kind { BlockKind::Table(t) => t.all_rows_revised().is_some_and(own), _ => b.paragraph_mark.as_ref().is_some_and(own) };
                        if !gone || !blocks.get(id).is_some_and(new) { next = Some(false); }
                    }
                    Piece::Text { id, taken, past } => {
                        let Some(b) = blocks.get(id).filter(|_| taken.is_some()) else { (stays, next) = (Some(Some(false)), Some(true)); continue };
                        // The last paragraph of a cell keeps its end, and so does one that nothing it could join follows.
                        let goes = *past && (*whole || if first == Some(*id) { stays == Some(Some(true)) } else { stays.is_some() });
                        let new = b.paragraph_mark.as_ref().is_some_and(own);
                        let nothing = b.text.runs.iter().all(|r| r.marks.tracked.as_ref().is_some_and(own)) && taken == &Some(0..b.text.len());
                        if goes { plan.ends.insert(*id); } else { stays = Some(Some(true)); }
                        if goes && new && (nothing || next == Some(true)) { plan.own.ends.insert(*id); }
                        if !(goes && new && nothing) { next = Some(true); }
                    }
                }
            }
        }

        // From the end of a cell to the next one: there is nothing to delete.
        if matches!(area, Area::Text(..)) && plan.whole.is_empty() && plan.ends.is_empty() && plan.text.values().all(Range::is_empty) { return Err(TrackEditError::ParagraphBoundary) }

        // One deletion goes on with one it takes in, or begins or ends at.
        let gone = |t: &&Tracked| t.kind == TrackKind::Del && !t.id.is_empty() && t.author == me;
        let mut again = None;
        self.doc.for_each_block(|b| if again.is_none() && let Some(r) = plan.text.get(&b.id) {
            again = b.text.spans().filter(|(s, _)| s.start <= r.end && r.start <= s.end).find_map(|(_, m)| m.tracked.as_ref().filter(gone))
                .or(b.paragraph_mark.as_ref().filter(|_| plan.ends.contains(&b.id)).filter(gone)).cloned();
        });
        if let Area::Blocks(ids) = area {
            let all = || ids.iter().filter_map(|id| self.block(*id)).flat_map(units_of).filter_map(|u| place(u.id));
            let beside = |i: Option<usize>| i.and_then(|i| units.get(i)).filter(|u| u.id != TITLE).and_then(|u| self.block(u.id));
            let next = beside(all().max().map(|i| i + 1)).and_then(|b| b.text.spans().next().map_or(b.paragraph_mark.as_ref(), |(_, m)| m.tracked.as_ref()));
            again = again.or_else(|| next.filter(gone).or(beside(all().min().and_then(|i| i.checked_sub(1))).and_then(|b| b.paragraph_mark.as_ref().or(b.text.runs.last().and_then(|r| r.marks.tracked.as_ref()))).filter(gone)).cloned());
        }
        let mark = match again { Some(t) => t, None => { let id = self.allocate_track_id().ok_or(TrackEditError::IdExhausted)?; self.track_metadata(TrackKind::Del, id) } };
        let mut blocks = self.doc.blocks.clone();
        let mut done = Done { changed: false, len: HashMap::default() };
        erase_in(&mut blocks, &plan, &mark, &own, &mut done)?;

        // After what is deleted of the last paragraph, or of the first one if the two stay apart.
        let after = |id: BlockId| done.len.get(&id).map(|len| Pos::new(id, *len));
        let (caret, end) = match area {
            Area::Text(s, e) => (after(e.block).filter(|_| plan.ends.contains(&s.block) || !plan.text.contains_key(&s.block)).or_else(|| after(s.block)), to),
            Area::Blocks(ids) => (None, ids.iter().filter_map(|id| self.block(*id)).flat_map(units_of).filter_map(|u| place(u.id)).max()),
            Area::Cells(t, cells) => (cells.first().and_then(|(r, c)| self.table(*t)?.rows.get(*r)?.get(*c)).and_then(|cell| cell.blocks.iter().flat_map(units_of).filter_map(|u| after(u.id)).next_back()), None),
        };
        let text = |u: &&Unit| u.text && u.id != TITLE;
        let end = end.map_or(units.len(), |i| i + 1);
        let caret = caret.or_else(|| units[end..].iter().find(text).map(|u| Pos::new(u.id, 0)))
            .or_else(|| units[..end].iter().rev().filter(text).find(|u| !plan.touched.contains(&u.id)).map(|u| Pos::new(u.id, self.len_of(u.id))))
            .or_else(|| units.iter().rev().find_map(|u| after(u.id))).unwrap_or(self.sel.head);
        let mut moved = vec![];
        if !plan.own.is_empty() {
            settle(&mut blocks, &plan.own, false, &mut moved).ok_or(TrackEditError::ReviewLater)?;
            done.changed = true;
        }
        let before = std::mem::replace(&mut self.doc.blocks, blocks);
        let caret = self.place_after(caret, &units, &moved);
        let blocks = std::mem::replace(&mut self.doc.blocks, before);
        Ok((blocks, caret, done.changed))
    }
}

struct Done {
    changed: bool,
    /// How far into a paragraph its deleted part goes now.
    len: HashMap<BlockId, usize>,
}

fn erase_in(list: &mut Vec<Block>, plan: &Plan, mark: &Tracked, own: &impl Fn(&Tracked) -> bool, done: &mut Done) -> Result<(), TrackEditError> {
    let mut i = 0;
    while i < list.len() {
        if !plan.touched.contains(&list[i].id) { i += 1; continue }
        let b = &mut list[i];
        if plan.whole.contains(&b.id) {
            let new = match &b.kind {
                BlockKind::Table(t) => match t.all_rows_revised() {
                    None if t.has_pending_revisions() => return Err(TrackEditError::PendingRowRevisions),
                    Some(_) if t.row_revisions.iter().flatten().any(|m| own(m) != t.all_rows_revised().is_some_and(own)) => return Err(TrackEditError::DifferentAuthorInsertion),
                    mark => mark,
                },
                _ => b.paragraph_mark.as_ref(),
            };
            match new {
                Some(t) if own(t) => { list.remove(i); done.changed = true; continue }
                Some(t) if t.kind == TrackKind::Ins => return Err(TrackEditError::DifferentAuthorInsertion),
                Some(_) => {}
                None => {
                    if let BlockKind::Table(t) = &mut b.kind { t.row_revisions = vec![Some(mark.clone()); t.rows.len()]; } else { b.paragraph_mark = Some(mark.clone()); }
                    done.changed = true;
                }
            }
            i += 1;
            continue;
        }
        if let Some(r) = plan.text.get(&b.id) {
            let (len, mut text, mut changed) = (b.text.len(), b.text.slice(0..r.start), false);
            for (_, m) in b.text.slice(r.clone()).spans() {
                match &m.tracked {
                    Some(t) if t.kind == TrackKind::Ins && !own(t) => return Err(TrackEditError::DifferentAuthorInsertion),
                    None if m.inline.is_some() => return Err(TrackEditError::Object),
                    None if m.format_revision.is_some() => return Err(TrackEditError::Formatting),
                    _ => {}
                }
            }
            for (at, m) in b.text.slice(r.clone()).spans() {
                let new = m.tracked.as_ref().is_some_and(own);
                changed |= new || m.tracked.is_none();
                if !new { text.push(&b.text.text[r.start + at.start..r.start + at.end], Marks { tracked: m.tracked.clone().or_else(|| Some(mark.clone())), ..m.clone() }); }
            }
            done.len.insert(b.id, text.len());
            if changed { text.append(&b.text.slice(r.end..len)); b.text = text; done.changed = true; }
        }
        if plan.ends.contains(&b.id) && !plan.own.ends.contains(&b.id) {
            match &b.paragraph_mark {
                None => { b.paragraph_mark = Some(mark.clone()); done.changed = true; }
                Some(t) if t.kind == TrackKind::Ins && !own(t) => return Err(TrackEditError::DifferentAuthorInsertion),
                Some(_) => {}
            }
        }
        if b.children.iter().any(|c| plan.touched.contains(&c.id)) { erase_in(&mut b.children, plan, mark, own, done)?; }
        // (Asked first: taken as `mut`, a paragraph is laid out again, changed or not.)
        if matches!(b.kind, BlockKind::Table(_)) && let BlockKind::Table(t) = &mut b.kind {
            for cell in t.rows.iter_mut().flatten() { if cell.blocks.iter().any(|b| plan.touched.contains(&b.id)) { erase_in(&mut cell.blocks, plan, mark, own, done)?; } }
        }
        i += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::revise::tests::{body, carets, doc, letters, lines, reopened, stops, xml, PICTURE, TARGETS};
    use super::*;
    use crate::docxml::parse;

    /// More of what can lie between two positions.
    fn between() -> Vec<String> {
        ["<p>ab</p><p>c</p><h2>de</h2><p>f</p>", "<p>ab</p><hr/><p>c</p>", "<p>ab</p><page-break/><p>c</p>", "<ul><li>ab<ul><li>c<ul><li>de</li></ul></li><li>f</li></ul></li><li>g</li></ul><p>h</p>",
            "<ol><li seq=\"1\">ab<ol><li seq=\"1\">c</li><li seq=\"auto\">d</li></ol></li><li seq=\"auto\">e</li></ol>", "<p>ab</p><blockquote><p>c</p><ul><li>d</li></ul></blockquote><p>e</p>",
            "<p>ab</p><table><tr><td><p>c</p></td><td><p>d</p><p>e</p></td></tr></table>", "<p>ab</p><callout emoji=\"💡\"><p>c</p><p>d</p></callout><p>e</p>"].into_iter().map(String::from)
            .chain([format!("<p>ab</p>{PICTURE}<p>c</p>"), format!("{PICTURE}<p>ab</p>{PICTURE}")]).collect()
    }

    /// Places to begin or end at: in every paragraph, and the pictures and lines.
    fn places(c: &Core) -> Vec<Pos> {
        let texts = carets(c);
        c.units().iter().filter(|u| u.id != TITLE).flat_map(|u| if u.text { texts.iter().filter(|p| p.block == u.id).copied().collect() } else { vec![Pos::new(u.id, 0)] }).collect()
    }

    #[test]
    fn a_deletion_is_one_change_in_text() { a_deletion_is_one_change(TARGETS[..9].iter().map(|s| s.to_string()).collect()); }

    #[test]
    fn a_deletion_is_one_change_in_containers() { a_deletion_is_one_change(TARGETS[9..].iter().map(|s| s.to_string()).collect()); }

    #[test]
    fn a_deletion_is_one_change_whatever_is_between() { a_deletion_is_one_change(between()); }

    fn a_deletion_is_one_change(targets: Vec<String>) {
        let mut n = 0;
        for target in targets {
            let from = doc(&target);
            let all = places(&from);
            for (i, s) in all.iter().enumerate() { for to in all[i + 1..].iter().filter(|e| e.block != s.block) {
                let what = format!("{target}\n from {} to {}", i, all.iter().position(|p| p == to).unwrap());
                let mut c = Core::new(from.doc.clone());
                let mut free = Core::new(from.doc.clone());
                free.set_tracking(false, "Ada");
                let sel = Selection { anchor: *s, head: *to };
                (c.sel, free.sel) = (sel, sel);
                let before = body(&c);
                c.delete_selection();
                let after = body(&c);
                if let Some(e) = c.take_track_error() {
                    assert!(e == TrackEditError::ParagraphBoundary && after == before && s.offset == from.len_of(s.block) && to.offset == 0, "{what}: {e:?}");
                    continue;
                }
                free.delete_selection();
                n += 1;
                assert_eq!(xml(&parse(&format!("<title></title>{after}")).unwrap_or_else(|e| panic!("{what}: {e:?}\n{after}")).blocks), after, "{what}");
                assert!(c.path(c.sel.head.block).is_some() && c.sel.is_collapsed(), "{what}");
                let stops = stops(&c);
                assert_eq!(stops.len(), 1, "{what}\n{after}\n{stops:?}");
                for all in [true, false] { for accept in [true, false] {
                    let mut c = Core::new(c.doc.clone());
                    if all { assert!(c.review_all(accept) > 0, "{what}"); } else { assert!(c.review_target(&stops[0], accept), "{what}: {:?}", c.take_track_error()); }
                    if accept {
                        assert_eq!(letters(&c), letters(&free), "{what}\n{after}");
                        assert!(!body(&c).contains("Ada"), "{what}\n{}", body(&c));
                    } else { assert_eq!(body(&c), before, "{what}\n{after}"); }
                    assert!(c.undo());
                    assert_eq!(body(&c), after, "{what}");
                } }
                let saved = reopened(&c, &what);
                assert_eq!(body(&reopened(&saved, &what)), body(&saved), "{what}\n{after}");
                for accept in [true, false] {
                    let (mut c, mut saved) = (Core::new(c.doc.clone()), Core::new(saved.doc.clone()));
                    let stops = super::super::revise::tests::stops(&saved);
                    assert_eq!(stops.len(), 1, "{what}\n{after}\n{}\n{stops:?}", body(&saved));
                    assert!(c.review_all(accept) > 0 && saved.review_target(&stops[0], accept));
                    let (saved, plain) = (body(&saved), body(&reopened(&c, &what)));
                    if accept { assert_eq!(lines(&saved), lines(&plain), "{what}\n{after}") } else { assert_eq!(saved, plain, "{what}\n{after}") }
                }
                assert!(c.undo());
                assert_eq!(body(&c), before, "{what}");
            } }
        }
        assert!(n > 90, "{n}");
    }

    /// What takes the place of a selection goes in once, where the deletion ends, and all of it is one step.
    #[test]
    fn what_replaces_a_selection_is_an_insertion() {
        let targets: Vec<String> = TARGETS.iter().map(|s| s.to_string()).chain(between()).collect();
        let mut n = 0;
        for target in targets {
            let from = doc(&target);
            let all = places(&from);
            for (i, s) in all.iter().enumerate() { for to in all[i + 1..].iter().filter(|e| e.block != s.block) { for way in 0..4 {
                let what = format!("{way}: {target}\n from {} to {}", i, all.iter().position(|p| p == to).unwrap());
                let mut c = Core::new(from.doc.clone());
                let before = body(&c);
                c.sel = Selection { anchor: *to, head: *s };
                match way {
                    0 => { for t in ["Q", "R"] { c.insert_text(t); } }
                    1 => c.enter(),
                    2 => c.paste_doc(parse("<title></title><p>Q</p><p>R</p>").unwrap(), false),
                    _ => c.paste_lines("Q\nR"),
                }
                let after = body(&c);
                if let Some(e) = c.take_track_error() {
                    assert!(e == TrackEditError::ParagraphBoundary && after == before && s.offset == from.len_of(s.block) && to.offset == 0, "{what}: {e:?}");
                    continue;
                }
                n += 1;
                assert!(c.sel.is_collapsed() && c.path(c.sel.head.block).is_some(), "{what}\n{after}");
                assert_eq!(letters(&c).iter().filter(|x| matches!(x, 'Q' | 'R')).count(), if way == 1 { 0 } else { 2 }, "{what}\n{after}");
                let mut free = Core::new(from.doc.clone());
                free.set_tracking(false, "Ada");
                free.sel = Selection { anchor: *s, head: *to };
                free.delete_selection();
                let mut want = letters(&free);
                if way != 1 { want.extend(['Q', 'R']); want.sort(); }
                for accept in [true, false] {
                    let mut c = Core::new(c.doc.clone());
                    assert!(c.review_all(accept) > 0 && !body(&c).contains("Ada"), "{what}\n{after}");
                    if accept { assert_eq!(letters(&c), want, "{what}\n{after}\n{}", body(&c)); } else { assert_eq!(body(&c), before, "{what}\n{after}"); }
                }
                let mut saved = reopened(&c, &what);
                saved.review_all(false);
                assert_eq!(lines(&body(&saved)), lines(&body(&reopened(&from, &what))), "{what}\n{after}");
                assert!(c.undo());
                assert_eq!(body(&c), before, "{what}: one step");
                assert!(!c.undo(), "{what}");
            } } }
        }
        assert!(n > 1000, "{n}");
    }

    /// Blocks and cells that are selected go too; what is in them comes back with ⌘Z and 拒绝.
    #[test]
    fn selected_blocks_and_cells_are_deleted() {
        use super::super::table_ops::{CellSel, CellSelKind};
        let table = "<table><tr><td><p>ab</p><p>c</p></td><td><p>d</p></td></tr><tr><td><p></p></td><td><table><tr><td><p>e</p></td></tr></table><p>f</p></td></tr></table>";
        let from = doc(&format!("<p>x</p>{PICTURE}<hr/><page-break/>{table}<callout emoji=\"💡\"><p>g</p></callout><ul><li>h<ul><li>i</li></ul></li></ul><p>y</p>"));
        let before = body(&from);
        let run = |what: &str, left: &str, put: &dyn Fn(&mut Core)| {
            let mut c = Core::new(from.doc.clone());
            put(&mut c);
            assert!(c.take_track_error().is_none(), "{what}");
            assert!((c.cell_sel, c.block_sel) == (None, None) && c.sel.is_collapsed(), "{what}");
            let after = body(&c);
            assert_eq!(stops(&c).len(), 1, "{what}\n{after}");
            let mut accepted = Core::new(c.doc.clone());
            accepted.review_all(true);
            assert_eq!(letters(&accepted).into_iter().collect::<String>(), left, "{what}\n{after}");
            let mut saved = reopened(&c, what);
            assert!(saved.review_all(false) > 0);
            assert_eq!(body(&saved), body(&reopened(&from, what)), "{what}\n{after}");
            let mut rejected = Core::new(c.doc.clone());
            rejected.review_all(false);
            assert_eq!(body(&rejected), before, "{what}");
            assert!(c.undo());
            assert_eq!(body(&c), before, "{what}");
            body(&accepted)
        };
        for (i, left) in ["abcdefghiy", "abcdefghixy", "abcdefghixy", "abcdefghixy", "ghixy", "abcdefhixy", "abcdefgxy", "abcdefghix"].into_iter().enumerate() {
            let id = from.doc.blocks[i].id;
            let whole = run(&format!("block {i}"), left, &|c| { c.select_block(id); c.delete_selected_blocks(); });
            // (The last paragraph has nothing to go with.)
            assert_eq!(parse(&format!("<title></title>{whole}")).unwrap().blocks.len(), if i == 7 { 8 } else { 7 }, "{i}: {whole}");
            run(&format!("delete {i}"), left, &|c| c.delete_block(id));
        }
        let id = from.doc.blocks[4].id;
        for (anchor, head, left) in [((0, 0), (0, 0), "defghixy"), ((0, 0), (0, 1), "efghixy"), ((0, 0), (1, 1), "ghixy"), ((1, 1), (1, 1), "abcdghixy")] {
            run(&format!("cells {anchor:?} {head:?}"), left, &|c| { c.select_cells(CellSel { table: id, anchor, head, kind: CellSelKind::Range }); c.table_clear_cells(); });
        }
        for kind in [CellSelKind::Rows, CellSelKind::Cols] {
            run(&format!("{kind:?}"), "ghixy", &|c| { c.select_cells(CellSel { table: id, anchor: (0, 0), head: (1, 1), kind }); c.table_delete_selected(); });
        }
    }

    /// What this author put in is gone at once; what another one did can't be marked, and then nothing is changed.
    #[test]
    fn insertions_in_a_deletion() {
        let mut c = doc("<p>ab</p><p>cd</p><table><tr><td><p>t</p></td></tr></table><p>ef</p>");
        let start = body(&c);
        let at = |c: &Core, i: usize, o: usize| Pos::new(c.doc.blocks[i].id, o);
        c.sel = Selection::caret(at(&c, 0, 1));
        c.paste_doc(parse(&format!("<title></title><p>X</p>{PICTURE}<table><tr><td><p>Z</p></td></tr></table><p>Y</p>")).unwrap(), false);
        let last = c.doc.blocks.len() - 1;
        let mut other = Core::new(c.doc.clone());
        // All of it, and nothing else: it was never there.
        c.sel = Selection { anchor: at(&c, 0, 1), head: at(&c, 3, 1) };
        c.delete_selection();
        assert_eq!((body(&c), c.sel.head.offset), (start.clone(), 1));
        assert!(c.undo());
        // With what was there before: that is deleted.
        c.sel = Selection { anchor: at(&c, 0, 0), head: at(&c, last, 1) };
        c.delete_selection();
        let x = body(&c);
        let mut text = String::new();
        c.doc.for_each_block(|b| text += &b.text.text);
        assert!(text == "abcdtef" && !x.contains("<img") && !x.contains("\"ins\"") && stops(&c).len() == 1, "{x}");
        c.review_all(false);
        assert_eq!(body(&c), start);

        other.doc.tracking.author = "Bo".into();
        let before = body(&other);
        for (from, to) in [((0, 0), (last, 1)), ((0, 0), (1, 0)), ((3, 0), (4, 1)), ((3, 0), (4, 0))] {
            other.sel = Selection { anchor: at(&other, from.0, from.1), head: at(&other, to.0, to.1) };
            let sel = other.sel;
            for put in [(|c| c.delete_selection()) as fn(&mut Core), |c| c.insert_text("Q"), |c| c.enter(), |c| c.paste_lines("Q\nR"), |c| c.backspace()] {
                put(&mut other);
                assert_eq!(other.take_track_error(), Some(TrackEditError::DifferentAuthorInsertion), "{from:?} {to:?}");
                assert_eq!((body(&other), other.sel), (before.clone(), sel));
                assert!(!other.undo());
            }
        }
    }

    /// The caret stays at the text it is at, whatever goes before it.
    #[test]
    fn the_caret_stays_after_a_review() {
        for (start, want) in [("<p>ab</p><p>cd</p><p>ef</p>", ["aQ|f", "ab cd e|f"]), ("<ul><li>ab</li><li>cd</li></ul><p>ef</p>", ["aQ|f", "ab cd e|f"]), ("<table><tr><td><p>ab</p></td><td><p>ef</p></td></tr></table>", ["aQ| f", "ab| ef"])] {
            for (accept, want) in [(true, want[0]), (false, want[1])] { for way in 0..4 {
                let mut c = doc(start);
                let ids: Vec<_> = carets(&c).iter().map(|p| p.block).collect();
                c.sel = Selection { anchor: Pos::new(ids[0], 1), head: Pos::new(*ids.last().unwrap(), 1) };
                c.insert_text("Q");
                let last = *ids.last().unwrap();
                let all = Selection { anchor: Pos::new(ids[0], 0), head: Pos::new(last, c.len_of(last)) };
                match way {
                    0 => { c.review_all(accept); }
                    1 => for t in stops(&c) { c.review_target(&t, accept); },
                    2 => { c.review_range(all.anchor, all.head, accept); }
                    // What is selected is still.
                    _ => { c.sel = all; c.review_range(all.anchor, all.head, accept); }
                }
                let mut got = String::new();
                for u in c.units().iter().filter(|u| u.text && u.id != TITLE) {
                    if !got.is_empty() { got.push(' '); }
                    let mut t = c.text_of(u.id).unwrap().text.clone();
                    if u.id == c.sel.head.block { t.insert(c.sel.head.offset, '|'); }
                    got += &t;
                }
                let want = if way == 3 { want.replace('|', "") + "|" } else { want.to_string() };
                assert_eq!(got, want, "{accept} {way} {start}");
            } }
        }
    }

    /// Going on with ⌫, ⌦ and new selections beside a deletion is the same change; ⌫ goes past what is gone already.
    #[test]
    fn a_deletion_goes_on() {
        let mut c = doc(&format!("<p>ab</p><p>cd</p>{PICTURE}<p>ef</p><p>gh</p>"));
        let before = body(&c);
        c.sel = Selection::caret(Pos::new(c.doc.blocks[4].id, 1));
        for _ in 0..11 { c.backspace(); assert!(c.take_track_error().is_none()); }
        // (It is after what it deleted: what is typed goes there.)
        assert_eq!(c.sel.head, Pos::new(c.doc.blocks[0].id, 2));
        assert_eq!(stops(&c).len(), 1, "{}", body(&c));
        let mut accepted = Core::new(c.doc.clone());
        accepted.review_all(true);
        assert_eq!(body(&accepted), "<p>h</p>");
        c.review_all(false);
        assert_eq!(body(&c), before);
        c.sel = Selection::caret(Pos::new(c.doc.blocks[0].id, 1));
        for _ in 0..9 { c.delete_forward(); assert!(c.take_track_error().is_none()); }
        assert_eq!(stops(&c).len(), 1, "{}", body(&c));
        c.review_all(true);
        assert_eq!(body(&c), "<p>agh</p>");
        // What is deleted already, selected and deleted again or pasted over with nothing.
        let mut c = doc("<p>abcd</p><p>ef</p>");
        let (a, b) = (c.doc.blocks[0].id, c.doc.blocks[1].id);
        for (from, to) in [(Pos::new(a, 1), Pos::new(a, 3)), (Pos::new(a, 1), Pos::new(b, 1))] {
            c.sel = Selection { anchor: to, head: from };
            c.delete_selection();
            let (once, steps) = (body(&c), c.history().0.len());
            for paste in [false, true] {
                c.sel = Selection { anchor: to, head: from };
                if paste { c.paste_doc(Document { blocks: vec![Block::text("")], ..Default::default() }, false); } else { c.delete_selection(); }
                assert!(c.take_track_error().is_none());
                assert_eq!((c.sel, body(&c), c.history().0.len()), (Selection::caret(to), once.clone(), steps));
            }
        }
    }

    /// A paragraph that is deleted can have its format changed as well, in a file too.
    #[test]
    fn a_deleted_paragraph_with_a_format_change() {
        let mut c = doc("<p>ab</p><p>cd</p><p>ef</p>");
        let before = body(&c);
        let ids: Vec<_> = c.doc.blocks.iter().map(|b| b.id).collect();
        c.set_align(&ids[..2], Align::Center);
        c.sel = Selection { anchor: Pos::new(ids[0], 1), head: Pos::new(ids[2], 1) };
        c.delete_selection();
        assert!(c.take_track_error().is_none());
        for mut c in [reopened(&c, "format"), c] {
            let mut all = Core::new(c.doc.clone());
            assert!(all.review_all(true) > 0 && c.review_all(false) > 0);
            assert_eq!((body(&all).as_str(), body(&c)), ("<p>af</p>", before.clone()));
        }
    }
}
