//! GUI-independent editing operations on a [`Document`].
//!
//! Positions are `(block id, utf-8 byte offset)`. The title is addressed with
//! the reserved id [`TITLE`]. Every mutation goes through [`Core`], which keeps
//! the selection valid and records undo snapshots.

use super::erase::Area;
use super::table_ops::CellSel;
use crate::model::*;
use crate::page::PageSetup;
use std::cell::{Cell, RefCell};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::ops::Range;
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

pub const TITLE: BlockId = BlockId(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackEditError {
    ParagraphBoundary,
    MultilinePaste,
    DifferentAuthorInsertion,
    DifferentAuthorRevision,
    Object,
    Formatting,
    CodeBlock,
    Structure,
    PendingRowRevisions,
    HeaderFooter,
    InvalidRange,
    IdExhausted,
    InvalidPageSetup,
    /// 粘贴 of cells over cells, and of what can't be recorded as new.
    PasteCells,
    PasteObject,
    /// A deletion of something that can't be marked as deleted.
    DeleteObject,
    /// What follows a paragraph has to be reviewed first.
    ReviewLater,
    /// Some rows of a table can't be settled without the others.
    ReviewTable,
}

impl TrackEditError {
    pub fn message(self) -> (&'static str, &'static str) {
        match self {
            Self::ParagraphBoundary => ("此处的段落拆分或合并无法记录为修订；请先接受或拒绝附近的修订，或关闭修订后操作", "Splitting or merging paragraphs here cannot be recorded as a tracked change; review the changes next to it or turn tracking off."),
            Self::MultilinePaste => ("修订模式下不能把多行文字粘贴到这里；请关闭修订后粘贴", "Several lines of text cannot be pasted here as a tracked change; turn tracking off to paste them."),
            Self::DifferentAuthorInsertion => ("无法在其他作者的插入修订中编辑；请先接受或拒绝该修订", "Cannot edit inside another author's insertion; accept or reject that change first."),
            Self::DifferentAuthorRevision => ("无法覆盖其他作者的修订；请先接受或拒绝该修订", "Cannot overwrite another author's revision; accept or reject it first."),
            Self::Object => ("跟踪修订暂不支持行内对象修改", "Tracked changes do not yet support inline-object edits."),
            Self::Formatting => ("此格式更改无法作为跟踪修订保真保存；请关闭跟踪后操作", "This formatting change cannot be preserved as a tracked revision; turn tracking off to apply it."),
            Self::CodeBlock => ("代码块内的修订跟踪暂不支持", "Tracked editing is unsupported inside code blocks."),
            Self::Structure => ("跟踪修订暂不支持结构或对象修改；请关闭跟踪后操作", "Structural and object edits are not tracked; turn tracking off to make this change."),
            Self::PendingRowRevisions => ("表格中有待审的行或列修订，请先接受或拒绝后再修改表格结构", "This table has pending row or column revisions. Accept or reject them before changing its structure."),
            Self::HeaderFooter => ("跟踪修订暂不支持页眉或页脚修改；请关闭跟踪后操作", "Header and footer edits are not tracked; turn tracking off to make this change."),
            Self::InvalidRange => ("跟踪修订无法处理此文字范围", "Tracked changes cannot process this text range."),
            Self::IdExhausted => ("无法分配修订编号", "Could not allocate a revision ID."),
            Self::PasteCells => ("修订模式下不能用粘贴的表格覆盖单元格；请关闭修订后粘贴", "Pasting cells over the cells of a table is not tracked; turn tracking off to paste them."),
            Self::PasteObject => ("修订模式下不能粘贴分节符、文本框、图表和附件；请关闭修订后粘贴", "Section breaks, text boxes, charts and attachments cannot be pasted as tracked changes; turn tracking off to paste them."),
            Self::DeleteObject => ("修订模式下不能删除分节符、目录、文本框、图表和附件；请避开它们选择，或关闭修订后删除", "Section breaks, tables of contents, text boxes, charts and attachments cannot be deleted as tracked changes; leave them out of the selection, or turn tracking off."),
            Self::ReviewTable => ("这个表格的各行分几次修改，不能只处理其中几行；请选中整个表格后接受或拒绝，或者全部接受、全部拒绝", "The rows of this table were changed at different times and can't be reviewed separately. Select the whole table and accept or reject it, or use Accept All or Reject All."),
            Self::ReviewLater => ("这一段里或紧跟在后面的修订还没有处理，请先接受或拒绝它们", "A change in this paragraph, or right after it, is still pending; review that one first."),
            Self::InvalidPageSetup => ("纸张尺寸超出支持范围", "Paper dimensions are outside the supported range."),
        }
    }
}

fn track_id_key(id: &str) -> Option<String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let normalized = id.trim_start_matches('0');
    Some(if normalized.is_empty() { "0".into() } else { normalized.into() })
}

/// Every revision id `doc` uses (normalized: `007` is `7`).
pub(crate) fn tracked_ids(doc: &Document) -> HashSet<String> {
    fn scan_text(text: &RichText, ids: &mut HashSet<String>) {
        for run in &text.runs {
            if let Some(id) = run.marks.tracked.as_ref().and_then(|t| track_id_key(&t.id)) {
                ids.insert(id);
            }
            if let Some(id) = run.marks.format_revision.as_ref().and_then(|r| track_id_key(&r.metadata.id)) {
                ids.insert(id);
            }
        }
    }
    fn scan_blocks(blocks: &[Block], ids: &mut HashSet<String>) {
        for block in blocks {
            scan_text(&block.text, ids);
            if let Some(id) = block.paragraph_format_revision.as_ref().and_then(|r| track_id_key(&r.metadata.id)) { ids.insert(id); }
            if let Some(id) = block.paragraph_mark.as_ref().and_then(|r| track_id_key(&r.id)) { ids.insert(id); }
            if let Some(id) = block.section_revision.as_ref().and_then(|r| track_id_key(&r.metadata.id)) { ids.insert(id); }
            if let Some(revision) = &block.move_revision {
                for id in [&revision.metadata.id, &revision.run_id, &revision.paragraph_id, &revision.from_range, &revision.to_range] { if let Some(id) = track_id_key(id) { ids.insert(id); } }
            }
            scan_blocks(&block.children, ids);
            if let BlockKind::Table(table) = &block.kind {
                for revision in table.row_revisions.iter().flatten() {
                    if let Some(id) = track_id_key(&revision.id) { ids.insert(id); }
                }
                for revision in table.column_revisions.iter().flatten() {
                    for id in std::iter::once(&revision.metadata.id).chain(&revision.cell_ids) { if let Some(id) = crate::column_revision::id_key(id) { ids.insert(id); } }
                }
                for cell in table.rows.iter().flatten() {
                    scan_blocks(&cell.blocks, ids);
                }
            }
        }
    }
    let mut ids = HashSet::default();
    scan_text(&doc.title, &mut ids);
    scan_blocks(&doc.blocks, &mut ids);
    ids
}

pub(super) fn rectangular_unmerged_table(table: &Table) -> bool {
    table.row_revisions_aligned() && table.ncols() > 0 && !table.rows.is_empty()
        && table.rows.iter().all(|row| row.len() == table.ncols()
            && row.iter().all(|cell| !cell.is_covered() && cell.colspan == 1 && cell.rowspan == 1))
}

pub(super) fn first_block_id(blocks: &[Block]) -> Option<BlockId> {
    let block = blocks.first()?;
    if block.kind.has_text() { Some(block.id) }
    else if let BlockKind::Table(table) = &block.kind {
        table.rows.first()?.first().and_then(|cell| first_block_id(&cell.blocks))
    } else if block.kind.is_container() { first_block_id(&block.children).or(Some(block.id)) }
    else { Some(block.id) }
}

pub(super) fn row_review_position(table: &Table, row: usize) -> Option<Pos> {
    // A cell merged into the row above has nothing in it.
    table.rows.get(row)?.iter().find_map(|cell| first_block_id(&cell.blocks)).map(|id| Pos::new(id, 0))
}

fn collect_row_targets(blocks: &[Block], id: Option<&str>, position: Option<Pos>, out: &mut Vec<ReviewTarget>) {
    let mut columns = Vec::new();
    super::column_ops::targets(blocks, &mut columns);
    out.extend(columns.into_iter().filter(|target| id.is_none_or(|id| id == target.id) && position.is_none_or(|position| position == target.position)));
    for block in blocks {
        if let BlockKind::Table(table) = &block.kind {
            // A whole table is one change.
            let rows = if table.whole_revision().is_some() { 1 } else { table.row_revisions.len() };
            for (row, revision) in table.row_revisions.iter().enumerate().take(rows) {
                let Some(revision) = revision else { continue };
                if id.is_some_and(|id| revision.id != id) { continue; }
                let Some(pos) = row_review_position(table, row) else { continue };
                if position.is_some_and(|position| position != pos) { continue; }
                out.push(ReviewTarget { position: pos, kind: ReviewKind::TableRow, id: revision.id.clone() });
            }
            for cell in table.rows.iter().flatten() { collect_row_targets(&cell.blocks, id, position, out); }
        }
        collect_row_targets(&block.children, id, position, out);
    }
}

/// Take the changes of `rows` off: true, and the row goes too.
fn settle_rows(table: &mut Table, mut rows: Vec<(usize, bool)>) {
    rows.sort_by_key(|(row, _)| std::cmp::Reverse(*row));
    for (row, gone) in rows {
        if !gone { super::revise::keep_row(table, row); continue }
        table.rows.remove(row);
        table.row_revisions.remove(row);
        if row < table.header_rows { table.header_rows -= 1; }
    }
}

fn collect_row_locations(blocks: &[Block], id: &str, position: Option<Pos>, out: &mut Vec<(BlockId, usize, Tracked)>) {
    for block in blocks {
        if let BlockKind::Table(table) = &block.kind {
            for (row, revision) in table.row_revisions.iter().enumerate().filter(|_| table.whole_revision().is_none()) {
                let Some(revision) = revision else { continue };
                if revision.id != id || position.is_some_and(|position| row_review_position(table, row) != Some(position)) { continue; }
                out.push((block.id, row, revision.clone()));
            }
            for cell in table.rows.iter().flatten() { collect_row_locations(&cell.blocks, id, position, out); }
        }
        collect_row_locations(&block.children, id, position, out);
    }
}

pub(super) fn blocks_have_row_revisions(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| {
        matches!(&block.kind, BlockKind::Table(table) if table.has_pending_revisions())
            || matches!(&block.kind, BlockKind::Table(table) if table.rows.iter().flatten().any(|cell| blocks_have_row_revisions(&cell.blocks)))
            || blocks_have_row_revisions(&block.children)
    })
}

fn blocks_have_section_revisions(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| block.section_revision.is_some() || blocks_have_section_revisions(&block.children)
        || matches!(&block.kind, BlockKind::Table(table) if table.rows.iter().flatten().any(|cell| blocks_have_section_revisions(&cell.blocks))))
}

pub(super) fn foreign_insertion_intersects(text: &RichText, range: &Range<usize>, author: &str) -> bool {
    let mut insertions: Vec<(Range<usize>, String, String)> = Vec::new();
    for (span, marks) in text.spans() {
        let Some(tracked) = marks.tracked.as_ref().filter(|t| t.kind == TrackKind::Ins && t.author != author) else { continue };
        if let Some((last, id, previous_author)) = insertions.last_mut()
            && last.end == span.start && id == &tracked.id && previous_author == &tracked.author
        {
            last.end = span.end;
        } else {
            insertions.push((span, tracked.id.clone(), tracked.author.clone()));
        }
    }
    insertions.iter().any(|(span, _, _)| {
        if range.is_empty() {
            span.start < range.start && range.start < span.end
        } else {
            range.start < span.end && span.start < range.end
        }
    })
}

fn marks_at_char(text: &RichText, offset: usize) -> Marks {
    text.spans().find(|(range, _)| range.start <= offset && offset < range.end)
        .map(|(_, marks)| marks.clone()).unwrap_or_default()
}

fn formatting_snapshot(marks: &Marks) -> Marks {
    let mut snapshot = marks.clone();
    snapshot.tracked = None;
    snapshot.format_revision = None;
    snapshot.comment = None;
    snapshot.inline = None;
    snapshot.link = None;
    snapshot
}

/// `now` with the format it had before. What the text is stays as it is (a 域,
/// a 拼音指南, a ring, a bookmark): files don't keep that in the old format, and
/// it doesn't change while 修订 is on.
/// `sel` at the same text of paragraph `id` once `gone`, which a review took out, is not there.
pub(super) fn without_ranges(sel: Selection, id: BlockId, gone: &[Range<usize>]) -> Selection {
    let at = |p: Pos| if p.block != id { p } else { Pos::new(id, p.offset - gone.iter().map(|r| r.end.min(p.offset).saturating_sub(r.start)).sum::<usize>()) };
    Selection { anchor: at(sel.anchor), head: at(sel.head) }
}

fn before_format(now: &Marks, mut previous: Marks) -> Marks {
    previous.tracked = now.tracked.clone();
    previous.comment = now.comment.clone();
    previous.inline = now.inline.clone();
    previous.link = now.link.clone();
    let (ext, old) = (now.ext(), previous.ext());
    previous.ext_mut(|e| *e = crate::model::MarkExt { spacing: old.spacing, combine: old.combine, regular: old.regular, ..ext });
    previous
}

fn track_format_mutation(marks: &mut Marks, metadata: Option<&crate::model::RevisionMetadata>, mutate: &impl Fn(&mut Marks)) {
    let old = marks.format_revision.as_ref().map(|r| formatting_snapshot(&before_format(marks, (*r.previous).clone()))).unwrap_or_else(|| formatting_snapshot(marks));
    let existing = marks.format_revision.as_ref().map(|r| r.metadata.clone());
    let mut updated = marks.clone();
    mutate(&mut updated);
    let current = formatting_snapshot(&updated);
    if existing.is_none() && current == formatting_snapshot(marks) { return; }
    if current == old {
        updated.format_revision = None;
    } else if let Some(metadata) = existing.or_else(|| metadata.cloned()) {
        updated.format_revision = Some(crate::model::RunFormatRevision { metadata, previous: Box::new(old) });
    }
    *marks = updated;
}

fn marks_metadata_equal(left: &Marks, right: &Marks) -> bool {
    let mut left = left.clone();
    let mut right = right.clone();
    for marks in [&mut left, &mut right] {
        marks.bold = false;
        marks.set_regular(false);
        marks.italic = false;
        marks.underline = false;
        marks.strike = false;
        marks.code = false;
        marks.text_color = None;
        marks.bg_color = None;
        marks.size = None;
        marks.font = None;
        marks.color_hex = None;
        marks.vert = None;
    }
    left == right
}

fn tracked_run_format_reopenable(marks: &Marks) -> bool {
    let font_supported = marks.font.as_ref().is_none_or(|font| !font.trim().is_empty() && !crate::docx::import::is_code_font(font));
    let size_supported = marks.size.is_none_or(|size| {
        let half_points = size * 2.;
        size.is_finite() && (1. ..=400.).contains(&size) && half_points.is_finite() && (half_points - half_points.round()).abs() < 0.0001
    });
    let bg_supported = marks.bg_color.as_ref().is_none_or(|name| {
        crate::palette::bg_color(&name.0).is_some_and(|color| (color.r, color.g, color.b) != (242, 243, 245))
    });
    marks.color_hex.is_none_or(|color| color <= 0x00ff_ffff)
        && marks.color_hex.zip(marks.text_color.as_ref()).is_none_or(|(hex, name)| crate::palette::text_color(&name.0).is_some_and(|color| hex == ((color.r as u32) << 16 | (color.g as u32) << 8 | color.b as u32)))
        && marks.text_color.as_ref().is_none_or(|name| crate::palette::text_color(&name.0).is_some())
        && font_supported && size_supported && bg_supported && marks.word_art_effect_xml.is_none()
}

fn tracked_paragraph_format_reopenable(format: &crate::model::ParagraphFormat) -> bool {
    fn units(value: f32, scale: f32) -> bool {
        let scaled = value * scale;
        value.is_finite() && value >= 0. && scaled.is_finite() && scaled <= 31_680. && (scaled - scaled.round()).abs() < 0.001
    }
    let p = format.para;
    [p.indent_first, p.indent_left, p.indent_right, p.space_before, p.space_after].into_iter().all(|value| units(value, 15.))
        && units(p.line_spacing, 240.)
        && p.absolute_line_spacing.is_none()
        && format.bg.as_ref().is_none_or(|name| crate::palette::bg_swatch(&name.0).is_some())
}

pub(super) fn block_has_inline_object(block: &Block) -> bool {
    block.text.text.contains('\u{FFFC}') || block.text.spans().any(|(_, marks)| marks.inline.is_some())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pos {
    pub block: BlockId,
    pub offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReviewKind { Text, RunFormat, ParagraphFormat, ParagraphMark, TableRow, TableColumn, Section, Move }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewTarget { pub position: Pos, pub kind: ReviewKind, pub id: String }

impl Pos {
    pub fn new(block: BlockId, offset: usize) -> Self {
        Pos { block, offset }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
}

impl Selection {
    pub fn caret(p: Pos) -> Self {
        Selection { anchor: p, head: p }
    }
    pub fn is_collapsed(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Seg {
    Child(usize),
    Cell(usize, usize, usize),
}

pub type Path = Vec<Seg>;

/// A selectable stop in document order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unit {
    pub id: BlockId,
    /// Text-bearing (caret can move inside) vs. atomic (divider, image, ...).
    pub text: bool,
    /// Table this unit lives in, if any (selection never crosses this boundary).
    pub scope: Option<BlockId>,
}

// ------------------------------------------------------------------ tree access

pub fn find_path(blocks: &[Block], id: BlockId) -> Option<Path> {
    for (i, b) in blocks.iter().enumerate() {
        if b.id == id {
            return Some(vec![Seg::Child(i)]);
        }
        if let Some(mut p) = find_path(&b.children, id) {
            p.insert(0, Seg::Child(i));
            // Child paths are relative to `b`; re-root below.
            return Some(p);
        }
        if let BlockKind::Table(t) = &b.kind {
            for (r, row) in t.rows.iter().enumerate() {
                for (c, cell) in row.iter().enumerate() {
                    if let Some(mut p) = find_path(&cell.blocks, id) {
                        let first = match p[0] {
                            Seg::Child(k) => Seg::Cell(r, c, k),
                            s => s,
                        };
                        p[0] = first;
                        p.insert(0, Seg::Child(i));
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// Paths of every block (table cells included), for bulk lookups that would
/// otherwise call `find_path` once per block.
pub fn path_index(blocks: &[Block]) -> HashMap<BlockId, Path> {
    fn walk(blocks: &[Block], base: &[Seg], seg: &dyn Fn(usize) -> Seg, out: &mut HashMap<BlockId, Path>) {
        for (i, b) in blocks.iter().enumerate() {
            let mut p = base.to_vec();
            p.push(seg(i));
            walk(&b.children, &p, &Seg::Child, out);
            if let BlockKind::Table(t) = &b.kind {
                for (r, row) in t.rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        walk(&cell.blocks, &p, &move |k| Seg::Cell(r, c, k), out);
                    }
                }
            }
            out.entry(b.id).or_insert(p);
        }
    }
    let mut out = HashMap::default();
    walk(blocks, &[], &Seg::Child, &mut out);
    out
}

/// Whether a block is one of `ids` or nested inside one of them.
fn inside_of(paths: HashMap<BlockId, Path>, ids: &[BlockId]) -> impl Fn(BlockId) -> bool + use<> {
    let set: HashSet<Path> = ids.iter().filter_map(|id| paths.get(id)).cloned().collect();
    move |id| paths.get(&id).is_some_and(|p| (1..=p.len()).any(|n| set.contains(&p[..n])))
}

/// Every block by id (table cells included).
pub fn block_index(doc: &Document) -> HashMap<BlockId, &Block> {
    fn walk<'a>(blocks: &'a [Block], out: &mut HashMap<BlockId, &'a Block>) {
        for b in blocks {
            out.entry(b.id).or_insert(b);
            walk(&b.children, out);
            if let BlockKind::Table(t) = &b.kind {
                t.rows.iter().flatten().for_each(|c| walk(&c.blocks, out));
            }
        }
    }
    let mut out = HashMap::default();
    walk(&doc.blocks, &mut out);
    out
}

/// Position of every unit in document order.
pub fn unit_positions(units: &[Unit]) -> HashMap<BlockId, usize> {
    units.iter().enumerate().map(|(i, u)| (u.id, i)).collect()
}

// A path is interpreted as: first seg indexes the root list; each following
// seg indexes into the previous block's children (Child) or table cell (Cell).

pub fn block_at<'a>(blocks: &'a [Block], path: &[Seg]) -> Option<&'a Block> {
    let Seg::Child(i) = path[0] else { return None };
    let mut b = blocks.get(i)?;
    for seg in &path[1..] {
        b = match *seg {
            Seg::Child(k) => b.children.get(k)?,
            Seg::Cell(r, c, k) => match &b.kind {
                BlockKind::Table(t) => t.rows.get(r)?.get(c)?.blocks.get(k)?,
                _ => return None,
            },
        };
    }
    Some(b)
}

pub fn block_at_mut<'a>(blocks: &'a mut [Block], path: &[Seg]) -> Option<&'a mut Block> {
    let Seg::Child(i) = path[0] else { return None };
    let mut b = blocks.get_mut(i)?;
    for seg in &path[1..] {
        b = match *seg {
            Seg::Child(k) => b.children.get_mut(k)?,
            Seg::Cell(r, c, k) => match &mut b.kind {
                BlockKind::Table(t) => t.rows.get_mut(r)?.get_mut(c)?.blocks.get_mut(k)?,
                _ => return None,
            },
        };
    }
    Some(b)
}

/// The list containing the block at `path`, and its index in that list.
pub fn siblings_at<'a>(blocks: &'a [Block], path: &[Seg]) -> Option<(&'a [Block], usize)> {
    let (last, outer) = path.split_last()?;
    if outer.is_empty() {
        let Seg::Child(i) = *last else { return None };
        return Some((blocks, i));
    }
    let parent = block_at(blocks, outer)?;
    match (*last, &parent.kind) {
        (Seg::Child(k), _) => Some((&parent.children, k)),
        (Seg::Cell(r, c, k), BlockKind::Table(t)) => Some((&t.rows.get(r)?.get(c)?.blocks, k)),
        _ => None,
    }
}

/// `siblings_at` for writing.
pub fn container_mut<'a>(blocks: &'a mut Vec<Block>, path: &[Seg]) -> Option<(&'a mut Vec<Block>, usize)> {
    if path.len() == 1 {
        let Seg::Child(i) = path[0] else { return None };
        return Some((blocks, i));
    }
    let parent = block_at_mut(blocks, &path[..path.len() - 1])?;
    match *path.last().unwrap() {
        Seg::Child(k) => Some((&mut parent.children, k)),
        Seg::Cell(r, c, k) => match &mut parent.kind {
            BlockKind::Table(t) => Some((&mut t.rows.get_mut(r)?.get_mut(c)?.blocks, k)),
            _ => None,
        },
    }
}

pub fn parent_path(path: &[Seg]) -> Option<&[Seg]> {
    if path.len() > 1 { Some(&path[..path.len() - 1]) } else { None }
}

/// Maximum nesting of text blocks below one container.
pub const MAX_NEST_DEPTH: usize = 16;

/// Nesting depth of the block at `path` counted from its nearest container
/// (document root or table cell).
fn nest_depth(path: &[Seg]) -> usize {
    path.iter().rev().take_while(|s| matches!(s, Seg::Child(_))).count()
}

fn seg_index(s: Seg) -> usize {
    match s {
        Seg::Child(i) | Seg::Cell(_, _, i) => i,
    }
}

fn with_index(s: Seg, i: usize) -> Seg {
    match s {
        Seg::Child(_) => Seg::Child(i),
        Seg::Cell(r, c, _) => Seg::Cell(r, c, i),
    }
}

pub fn units(doc: &Document) -> Vec<Unit> {
    let mut out = vec![Unit { id: TITLE, text: true, scope: None }];
    walk_units(&doc.blocks, None, &mut out);
    out
}

/// The units of one top-level block, whether or not a folded heading above hides it.
pub fn units_of(block: &Block) -> Vec<Unit> {
    let mut out = vec![];
    walk_units(std::slice::from_ref(block), None, &mut out);
    out
}

fn walk_units(blocks: &[Block], scope: Option<BlockId>, out: &mut Vec<Unit>) {
    let mut hide_below: Option<u8> = None;
    for b in blocks {
        // Folded headings hide following siblings until a heading of the
        // same or higher level.
        if let Some(level) = hide_below {
            match b.kind {
                BlockKind::Heading { level: l, .. } if l <= level => hide_below = None,
                _ => continue,
            }
        }
        if b.kind.has_text() {
            out.push(Unit { id: b.id, text: true, scope });
            if let BlockKind::Heading { level, .. } = b.kind
                && b.folded
            {
                hide_below = Some(level);
            }
            if !b.folded {
                walk_units(&b.children, scope, out);
            }
        } else if b.kind.is_container() {
            walk_units(&b.children, scope, out);
        } else if let BlockKind::Table(t) = &b.kind {
            for row in &t.rows {
                for cell in row {
                    walk_units(&cell.blocks, Some(b.id), out);
                }
            }
        } else {
            out.push(Unit { id: b.id, text: false, scope });
        }
    }
}

pub fn prev_grapheme(s: &str, offset: usize) -> usize {
    s[..offset].grapheme_indices(true).next_back().map(|(i, _)| i).unwrap_or(0)
}

pub fn next_grapheme(s: &str, offset: usize) -> usize {
    s[offset..].graphemes(true).next().map(|g| offset + g.len()).unwrap_or(s.len())
}

pub fn prev_word(s: &str, offset: usize) -> usize {
    let mut last = 0;
    for (i, w) in s.split_word_bound_indices() {
        if i >= offset {
            break;
        }
        if !w.trim().is_empty() {
            last = i;
        }
    }
    last
}

pub fn next_word(s: &str, offset: usize) -> usize {
    for (i, w) in s.split_word_bound_indices() {
        let end = i + w.len();
        if end > offset && !w.trim().is_empty() {
            return end;
        }
    }
    s.len()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DropPlace {
    Before,
    After,
    FirstChild,
}

pub fn word_at(s: &str, offset: usize) -> Range<usize> {
    for (i, w) in s.split_word_bound_indices() {
        if offset >= i && offset < i + w.len() {
            return i..i + w.len();
        }
    }
    offset..offset
}

// ------------------------------------------------------------------ core

/// The document's 页面设置, shared with the undo steps that have the same one.
#[derive(Clone, Debug, PartialEq)]
pub struct PageState {
    setup: std::sync::Arc<PageSetup>,
}

impl PageState {
    fn new(setup: PageSetup) -> Self {
        Self { setup: std::sync::Arc::new(setup) }
    }

    pub fn setup(&self) -> &PageSetup { &self.setup }

    /// The setup as it is shared: the same one as long as nothing changed it.
    pub fn shared(&self) -> &std::sync::Arc<PageSetup> { &self.setup }

    pub fn custom_paper_mm(&self) -> Option<(f32, f32)> { self.setup.custom_paper_mm }
}

impl Default for PageState {
    fn default() -> Self { Self::new(PageSetup::default()) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderFooterSlot {
    Header,
    HeaderEven,
    Footer,
    FooterEven,
    HeaderFirst,
    FooterFirst,
}

#[derive(Clone)]
struct Snapshot {
    doc: Document,
    sel: Selection,
    cell_sel: Option<CellSel>,
    restore_cells: bool,
    pending_marks: Option<Marks>,
    page_state: PageState,
    /// Rough size of what a step always has of its own, for the undo budget …
    bytes: usize,
    /// … and of the blocks and page setup that no later step shares.
    held: usize,
}

/// The undo history keeps at most this many steps …
const UNDO_STEPS: usize = 500;
/// … and roughly this much memory (every step is a whole document, but shares
/// what did not change with the next), but never fewer than `UNDO_MIN_STEPS`
/// steps however long the document.
const UNDO_BYTES: usize = 256 << 20;
const UNDO_MIN_STEPS: usize = 20;

/// Every block below `blocks`, table cells included; `f` says whether to go on below it.
fn walk_blocks<'a>(blocks: &'a [Block], f: &mut dyn FnMut(&'a Block) -> bool) {
    for b in blocks {
        if !f(b) { continue; }
        walk_blocks(&b.children, f);
        if let BlockKind::Table(t) = &b.kind { t.rows.iter().flatten().for_each(|c| walk_blocks(&c.blocks, f)); }
    }
}

/// Rough heap size of a block without the ones below it.
fn block_bytes(b: &Block) -> usize {
    std::mem::size_of::<crate::model::BlockData>() + b.text.text.len() + b.text.runs.len() * std::mem::size_of::<crate::model::Run>() + match &b.kind {
        BlockKind::Raw { xml, .. } => xml.len(),
        BlockKind::Section { setup, .. } => page_setup_bytes(setup),
        BlockKind::Table(t) => t.rows.iter().map(|r| r.len() * std::mem::size_of::<crate::model::TableCell>()).sum(),
        _ => 0,
    }
}

/// What a step has of its own however much it shares: a handle per block and the parts that are copied.
fn own_bytes(doc: &Document) -> usize {
    std::mem::size_of::<Snapshot>() + doc.title.text.len() + doc.blocks.len() * std::mem::size_of::<Block>()
        + doc.comments.iter().map(|c| std::mem::size_of::<crate::model::Comment>() + c.text.len()).sum::<usize>() + doc.styles.len() * std::mem::size_of::<crate::model::StyleDef>()
}

/// What `old` keeps in memory that `new` does not: their undo steps go oldest first, so this is freed with `old`.
fn held_bytes(old: (&Document, &PageState), new: (&Document, &PageState)) -> usize {
    let changes = crate::changes::changes(&old.0.blocks, &new.0.blocks);
    let mut shared: HashSet<*const crate::model::BlockData> = HashSet::default();
    for c in &changes { walk_blocks(&new.0.blocks[c.new.clone()], &mut |b| shared.insert(&**b)); }
    let mut n = if std::sync::Arc::ptr_eq(&old.1.setup, &new.1.setup) { 0 } else { page_setup_bytes(&old.1.setup) };
    for c in &changes { walk_blocks(&old.0.blocks[c.old.clone()], &mut |b| { let own = !shared.contains(&(&**b as *const _)); if own { n += block_bytes(b); } own }); }
    n
}

fn page_setup_bytes(setup:&PageSetup)->usize {
    let stories=[&setup.header,&setup.header_even,&setup.footer,&setup.footer_even]
        .into_iter().chain(setup.header_first.iter()).chain(setup.footer_first.iter());
    std::mem::size_of::<PageSetup>()+stories.map(|hf|
        hf.text.capacity()+hf.align.capacity()+hf.images.capacity()*std::mem::size_of::<crate::page::HeaderFooterImage>()
            +hf.images.iter().map(|image|image.src.capacity()).sum::<usize>()
    ).sum::<usize>()
}

fn trim_undo_history(undo:&mut std::collections::VecDeque<std::sync::Arc<Snapshot>>,max_steps:usize,byte_limit:usize,min_steps:usize) {
    let mut total:usize=undo.iter().map(|snapshot|snapshot.bytes+snapshot.held).sum();
    while undo.len()>max_steps||(total>byte_limit&&undo.len()>min_steps) {
        let Some(old)=undo.pop_front() else {break};
        total-=old.bytes+old.held;
    }
}

impl Snapshot {
    fn new(doc: Document, sel: Selection, pending_marks: Option<Marks>, page_state: PageState, cell_sel: Option<CellSel>) -> Self {
        let bytes = own_bytes(&doc);
        Snapshot { doc, sel, cell_sel, restore_cells: false, pending_marks, page_state, bytes, held: 0 }
    }
}

/// The object replacement character standing for an equation.
pub const EQUATION: &str = "\u{fffc}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Delete,
    /// Typing in an equation's editor.
    Equation,
    HeaderFooterInsert(HeaderFooterSlot, Option<BlockId>),
    HeaderFooterDelete(HeaderFooterSlot, Option<BlockId>),
    Other,
}

/// The icon is file-level meta, and folding is not undoable:
/// undo and redo keep both as they are now instead of the snapshot's.
/// A block both share is folded alike already.
fn keep_outside_history(now: &Document, restored: &mut Document) {
    restored.icon = now.icon.clone();
    let changes = crate::changes::changes(&now.blocks, &restored.blocks);
    let mut folded = HashMap::default();
    for c in &changes { walk_blocks(&now.blocks[c.old.clone()], &mut |b| { folded.insert(b.id, b.folded); true }); }
    // Blocks in table cells never fold.
    fn walk(blocks: &mut [Block], folded: &HashMap<BlockId, bool>) {
        for b in blocks {
            // Only a write copies a shared block.
            if let Some(f) = folded.get(&b.id) && b.folded != *f {
                b.folded = *f;
            }
            if !b.children.is_empty() {
                walk(&mut b.children, folded);
            }
        }
    }
    for c in &changes { walk(&mut restored.blocks[c.new.clone()], &folded); }
}

/// Block-selection mode: blocks from `anchor` to `head` in visible order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockSel {
    pub anchor: BlockId,
    pub head: BlockId,
}

#[derive(Clone, Debug, PartialEq)]
enum Stop {
    Cell(BlockId, usize, usize),
    Block(BlockId),
    Root,
}

/// Whether the block at `outer` is the one at `inner` or one of its ancestors.
fn covers(outer: &[Seg], inner: &[Seg]) -> bool {
    outer.len() <= inner.len() && inner.starts_with(outer)
}

#[derive(Clone)]
pub struct Core {
    pub doc: Document,
    pub sel: Selection,
    /// Set while whole blocks are selected (Esc, handle click, ⌘A, ⇧↑ at a block edge).
    pub block_sel: Option<BlockSel>,
    /// Set while table cells are selected (a cell drag, a row / column bar
    /// click). The caret stays collapsed in the anchor cell meanwhile.
    pub cell_sel: Option<super::table_ops::CellSel>,
    /// Marks to apply to the next typed text (set by ⌘B etc. on a caret).
    pub pending_marks: Option<Marks>,
    page_state: PageState,
    undo: std::collections::VecDeque<std::sync::Arc<Snapshot>>,
    redo: Vec<std::sync::Arc<Snapshot>>,
    last_edit: Option<(EditKind, Instant, BlockId)>,
    pub dirty: bool,
    /// Bumped by every change to the document, including folding.
    pub generation: u64,
    /// `find_path` memo. Entries are checked against the tree on use, so
    /// edits never need to invalidate it; a stale entry triggers a rebuild.
    paths: RefCell<HashMap<BlockId, Path>>,
    /// Memo hits since the last rebuild.
    path_hits: Cell<u32>,
    /// Misses since the last rebuild, and how many it takes to rebuild.
    path_misses: Cell<(u32, u32)>,
    /// The top-level block the last lookup ended in: a new block is next to it.
    path_near: Cell<usize>,
    /// A message for the view to toast (e.g. 当前位置不支持粘贴表格).
    pub notice: Option<&'static str>,
    pub(super) track_error: Option<TrackEditError>,
    used_track_ids: HashSet<String>,
    next_track_id: u128,
    batch_active: bool,
    composition_active: bool,
}

impl Core {
    pub fn new(doc: Document) -> Self {
        Self::with_page_state(doc, PageSetup::default())
    }

    pub fn with_page_state(doc: Document, setup: PageSetup) -> Self {
        let used_track_ids = tracked_ids(&doc);
        let first = units(&doc).get(1).map(|u| u.id).unwrap_or(TITLE);
        let start = if doc.title.is_empty() { TITLE } else { first };
        Core {
            doc,
            sel: Selection::caret(Pos::new(start, 0)),
            block_sel: None,
            cell_sel: None,
            pending_marks: None,
            page_state: PageState::new(setup),
            undo: Default::default(),
            redo: vec![],
            last_edit: None,
            dirty: false,
            generation: 0,
            paths: Default::default(),
            path_hits: Cell::new(u32::MAX),
            path_misses: Cell::new((0, 1)),
            path_near: Cell::new(0),
            notice: None,
            track_error: None,
            used_track_ids,
            next_track_id: 1,
            batch_active: false,
            composition_active: false,
        }
    }

    pub fn page_state(&self) -> &PageState { &self.page_state }

    pub fn set_page_state(&mut self, setup: PageSetup) -> bool {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        if setup.validate_paper_size().is_err() {
            self.track_error = Some(TrackEditError::InvalidPageSetup);
            return false;
        }
        let next = PageState::new(setup);
        if self.page_state == next { return false; }
        self.checkpoint(EditKind::Other);
        self.page_state = next;
        true
    }

    pub fn insert_header_footer_text(&mut self, slot: HeaderFooterSlot, text: &str) -> bool {
        self.insert_header_footer_text_for(None, slot, text)
    }

    pub fn insert_header_footer_text_for(&mut self, section: Option<BlockId>, slot: HeaderFooterSlot, text: &str) -> bool {
        if self.guard_header_footer_edit(section) { return false; }
        if text.is_empty() || self.header_footer_text_for(section, slot).is_none() { return false; }
        self.checkpoint(EditKind::HeaderFooterInsert(slot, section));
        self.header_footer_for_mut(section, slot).unwrap().text.push_str(text);
        true
    }

    pub fn delete_header_footer_text(&mut self, slot: HeaderFooterSlot) -> bool {
        self.delete_header_footer_text_for(None, slot)
    }

    pub fn delete_header_footer_text_for(&mut self, section: Option<BlockId>, slot: HeaderFooterSlot) -> bool {
        if self.guard_header_footer_edit(section) { return false; }
        if self.header_footer_text_for(section, slot).is_none_or(str::is_empty) { return false; }
        self.checkpoint(EditKind::HeaderFooterDelete(slot, section));
        let hf = self.header_footer_for_mut(section, slot).unwrap();
        let deleted = hf.text.pop().is_some();
        if deleted {
            let len = hf.text.len();
            for image in &mut hf.images { image.offset = image.offset.min(len); }
        }
        deleted
    }

    pub fn header_footer_text_for(&self, section: Option<BlockId>, slot: HeaderFooterSlot) -> Option<&str> {
        let setup = if let Some(id) = section {
            match &self.block(id)?.kind { BlockKind::Section { setup, .. } => setup.as_ref(), _ => return None }
        } else { &self.page_state.setup };
        Some(match slot {
            HeaderFooterSlot::Header => &setup.header.text,
            HeaderFooterSlot::HeaderEven => &setup.header_even.text,
            HeaderFooterSlot::Footer => &setup.footer.text,
            HeaderFooterSlot::FooterEven => &setup.footer_even.text,
            HeaderFooterSlot::HeaderFirst => setup.header_first.as_ref().map_or("", |hf| hf.text.as_str()),
            HeaderFooterSlot::FooterFirst => setup.footer_first.as_ref().map_or("", |hf| hf.text.as_str()),
        })
    }

    pub fn set_header_footer_text_for(&mut self, section: Option<BlockId>, slot: HeaderFooterSlot, text: &str) -> bool {
        if self.guard_header_footer_edit(section) { return false; }
        if self.header_footer_text_for(section, slot).is_none_or(|current| current == text) { return false; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let hf = self.header_footer_for_mut(section, slot).unwrap();
        hf.text = text.to_string();
        for image in &mut hf.images { image.offset = image.offset.min(hf.text.len()); }
        true
    }

    fn guard_header_footer_edit(&mut self, section: Option<BlockId>) -> bool {
        if self.doc.tracking.enabled || section.and_then(|id| self.block(id)).is_some_and(|block| block.section_revision.is_some()) {
            self.reject_track_edit(TrackEditError::HeaderFooter);
            return true;
        }
        false
    }

    fn header_footer_for_mut(&mut self, section: Option<BlockId>, slot: HeaderFooterSlot) -> Option<&mut crate::page::HeaderFooter> {
        let setup = if let Some(id) = section {
            let block = self.block_mut(id)?;
            match &mut block.kind {
                BlockKind::Section { setup, raw, .. } => { raw.clear(); setup.as_mut() }
                _ => return None,
            }
        } else { std::sync::Arc::make_mut(&mut self.page_state.setup) };
        match slot {
            HeaderFooterSlot::Header => Some(&mut setup.header),
            HeaderFooterSlot::HeaderEven => Some(&mut setup.header_even),
            HeaderFooterSlot::Footer => Some(&mut setup.footer),
            HeaderFooterSlot::FooterEven => Some(&mut setup.footer_even),
            HeaderFooterSlot::HeaderFirst => Some(setup.header_first.get_or_insert_with(Default::default)),
            HeaderFooterSlot::FooterFirst => Some(setup.footer_first.get_or_insert_with(Default::default)),
        }
    }

    pub fn take_track_error(&mut self) -> Option<TrackEditError> {
        self.track_error.take()
    }

    pub(crate) fn guard_pending_moves(&mut self) -> bool {
        if crate::move_revision::present(&self.doc) { self.reject_track_edit(TrackEditError::Structure); true } else { false }
    }

    pub(crate) fn guard_move_text(&mut self, ids: &[BlockId]) -> bool {
        if ids.iter().any(|id| self.block(*id).is_some_and(|block| block.move_revision.is_some())) {
            self.reject_track_edit(TrackEditError::Formatting); true
        } else { false }
    }

    pub fn reject_track_edit(&mut self, error: TrackEditError) {
        self.track_error = Some(error);
    }

    pub fn set_tracking(&mut self, enabled: bool, author: &str) -> bool {
        let author = if author.trim().is_empty() { "Local Author" } else { author.trim() };
        let settings = TrackSettings { enabled, author: author.to_string() };
        if self.doc.tracking == settings {
            return false;
        }
        self.checkpoint(EditKind::Other);
        self.doc.tracking = settings;
        true
    }

    // ---- lookup

    pub fn text_of(&self, id: BlockId) -> Option<&RichText> {
        if id == TITLE {
            return Some(&self.doc.title);
        }
        let p = self.path(id)?;
        // Atomic blocks (divider, image, ...) have no caret text.
        block_at(&self.doc.blocks, &p).filter(|b| b.kind.has_text()).map(|b| &b.text)
    }

    /// Path of block `id` (cf. `find_path`), answered from the memo when
    /// its entry still points at the block.
    pub fn path(&self, id: BlockId) -> Option<Path> {
        let known = self.paths.borrow().get(&id).cloned();
        if let Some(p) = known.as_ref().filter(|p| block_at(&self.doc.blocks, p).is_some_and(|b| b.id == id)) {
            self.path_hits.set(self.path_hits.get().saturating_add(1));
            self.path_near.set(seg_index(p[0]));
            return known;
        }
        if let Some(p) = self.path_nearby(id, known) {
            self.path_near.set(seg_index(p[0]));
            self.paths.borrow_mut().insert(id, p.clone());
            return Some(p);
        }
        // A rebuild costs many searches. When the last one went stale before
        // it paid off (a loop restructuring the tree at every step), search
        // directly for a while, backing off further each time.
        let (misses, need) = self.path_misses.get();
        if misses + 1 < need {
            self.path_misses.set((misses + 1, need));
            return find_path(&self.doc.blocks, id);
        }
        let need = if self.path_hits.get() < 64 { (need * 2).min(1 << 16) } else { 1 };
        self.path_misses.set((0, need));
        *self.paths.borrow_mut() = path_index(&self.doc.blocks);
        self.path_hits.set(0);
        self.paths.borrow().get(&id).cloned()
    }

    /// The top-level block a block is in, or is itself.
    pub fn top_of(&self, id: BlockId) -> Option<usize> { self.path(id).map(|p| seg_index(p[0])) }

    /// Where a block went when a few were added or removed above it, and a
    /// new one: a split, an insertion. Neither is worth reading the tree for.
    fn path_nearby(&self, id: BlockId, known: Option<Path>) -> Option<Path> {
        const NEAR: usize = 8;
        let blocks = &self.doc.blocks;
        if let Some(mut p) = known {
            let at = seg_index(p[0]);
            for i in (1..=NEAR).flat_map(|k| [at.checked_sub(k), Some(at + k)]).flatten() {
                p[0] = Seg::Child(i);
                if block_at(blocks, &p).is_some_and(|b| b.id == id) { return Some(p); }
            }
        }
        let near = self.path_near.get();
        (near.saturating_sub(2)..(near + 3).min(blocks.len())).find_map(|i| {
            let mut p = find_path(&blocks[i..=i], id)?;
            p[0] = Seg::Child(i);
            Some(p)
        })
    }

    pub fn text_mut(&mut self, id: BlockId) -> Option<&mut RichText> {
        if id == TITLE {
            return Some(&mut self.doc.title);
        }
        let p = self.path(id)?;
        block_at_mut(&mut self.doc.blocks, &p).filter(|b| b.kind.has_text()).map(|b| &mut b.text)
    }

    pub fn block(&self, id: BlockId) -> Option<&Block> {
        let p = self.path(id)?;
        block_at(&self.doc.blocks, &p)
    }

    pub fn block_mut(&mut self, id: BlockId) -> Option<&mut Block> {
        self.generation += 1;
        let p = self.path(id)?;
        block_at_mut(&mut self.doc.blocks, &p)
    }

    pub fn replace_markdown_source(&mut self,id:BlockId,source:&str)->bool {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Structure); return false; }
        let Some(b)=self.block_mut(id) else {return false;};
        if crate::markdown::raw_source(b).is_none() {return false;}
        b.kind=crate::markdown::source_block(source).into_data().kind;true
    }

    pub fn parent_of(&self, id: BlockId) -> Option<&Block> {
        let p = self.path(id)?;
        let pp = parent_path(&p)?;
        block_at(&self.doc.blocks, pp)
    }

    pub fn is_in_table(&self, id: BlockId) -> bool {
        self.path(id).is_some_and(|p| p.iter().any(|s| matches!(s, Seg::Cell(..))))
    }

    pub fn units(&self) -> Vec<Unit> {
        units(&self.doc)
    }

    fn unit_index(&self, units: &[Unit], id: BlockId) -> Option<usize> {
        units.iter().position(|u| u.id == id)
    }

    pub fn len_of(&self, id: BlockId) -> usize {
        self.text_of(id).map(|t| t.len()).unwrap_or(0)
    }

    /// (start, end) of the selection in document order.
    pub fn ordered(&self) -> (Pos, Pos) {
        let s = self.sel;
        if s.anchor.block == s.head.block {
            if s.anchor.offset <= s.head.offset { (s.anchor, s.head) } else { (s.head, s.anchor) }
        } else {
            self.ordered_in(&self.units())
        }
    }

    /// `ordered` with the units already at hand.
    pub fn ordered_in(&self, us: &[Unit]) -> (Pos, Pos) {
        let s = self.sel;
        if s.anchor.block == s.head.block {
            return self.ordered();
        }
        let a = self.unit_index(us, s.anchor.block).unwrap_or(0);
        let h = self.unit_index(us, s.head.block).unwrap_or(0);
        if a <= h { (s.anchor, s.head) } else { (s.head, s.anchor) }
    }

    /// Selected byte range inside block `id`, if the selection touches it.
    pub fn range_in(&self, id: BlockId, units: &[Unit]) -> Option<Range<usize>> {
        let (s, e) = self.ordered_in(units);
        if s.block == e.block {
            return (s.block == id).then_some(s.offset..e.offset);
        }
        let si = self.unit_index(units, s.block)?;
        let ei = self.unit_index(units, e.block)?;
        let i = self.unit_index(units, id)?;
        if i < si || i > ei {
            return None;
        }
        let len = self.len_of(id);
        let a = if i == si { s.offset } else { 0 };
        let b = if i == ei { e.offset } else { len };
        Some(a..b)
    }

    /// Atomic blocks fully covered by the selection (rendered as selected).
    pub fn atomic_selected(&self, id: BlockId, units: &[Unit]) -> bool {
        let (s, e) = self.ordered_in(units);
        if s.block == id && e.block == id {
            return true;
        }
        let (Some(si), Some(ei), Some(i)) =
            (self.unit_index(units, s.block), self.unit_index(units, e.block), self.unit_index(units, id))
        else {
            return false;
        };
        si != ei && i >= si && i <= ei
    }

    pub fn selected_text(&self) -> String {
        let us = self.units();
        let (s, e) = self.ordered_in(&us);
        let si = self.unit_index(&us, s.block).unwrap_or(0);
        let ei = self.unit_index(&us, e.block).unwrap_or(0);
        let index = block_index(&self.doc);
        let mut out = String::new();
        for u in us[si..=ei.max(si)].iter().filter(|u| u.text) {
            let Some(t) = (if u.id == TITLE { Some(&self.doc.title) } else { index.get(&u.id).map(|b| &b.text) }) else { continue };
            let a = if u.id == s.block { s.offset } else { 0 };
            let b = if u.id == e.block { e.offset } else { t.len() };
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&t.text[a.min(b)..b]);
        }
        out
    }

    // ---- undo

    /// Record a snapshot before mutating. Consecutive typing in the same block
    /// coalesces into one undo step while each keystroke follows the previous
    /// one within 700 ms (the window slides).
    pub fn checkpoint(&mut self, kind: EditKind) {
        self.track_error = None;
        self.generation += 1;
        let now = Instant::now();
        let block = self.sel.head.block;
        let coalesce = self.batch_active || matches!(
            self.last_edit,
            Some((k, t, b)) if k == kind && kind != EditKind::Other && b == block
                && (kind == EditKind::Equation || self.composition_active || now.duration_since(t) < Duration::from_millis(700))
        );
        if !coalesce {
            self.push_undo(Snapshot::new(self.doc.clone(), self.sel, self.pending_marks.clone(), self.page_state.clone(), self.cell_sel));
        }
        self.last_edit = Some((kind, now, block));
        self.redo.clear();
        self.dirty = true;
    }

    /// The documents of the undo steps, oldest first, and of the redo steps.
    #[cfg(test)]
    pub(super) fn history(&self) -> (Vec<&Document>, Vec<&Document>) { (self.undo.iter().map(|s| &s.doc).collect(), self.redo.iter().map(|s| &s.doc).collect()) }

    pub(super) fn checkpoint_table_rows(&mut self) {
        self.checkpoint(EditKind::Other);
        if let Some(snapshot) = self.undo.back_mut() { std::sync::Arc::make_mut(snapshot).restore_cells = true; }
    }

    /// Put `doc` back outside the edit history (阅读模式 refusing an edit).
    pub fn restore(&mut self, doc: Document) {
        self.generation += 1;
        self.used_track_ids.extend(tracked_ids(&doc));
        self.doc = doc;
        self.pending_marks=None;
        self.block_sel = None;
        self.cell_sel = None;
        self.last_edit = None;
        self.batch_active = false;
        self.composition_active = false;
        self.dirty = false;
        self.track_error = None;
        self.fix_selection();
    }

    pub fn break_coalescing(&mut self) {
        self.last_edit = None;
    }

    pub fn begin_edit_batch(&mut self) {
        self.break_coalescing();
        self.checkpoint(EditKind::Other);
        self.batch_active = true;
    }

    /// Later checkpoints join the undo step the last one began, until
    /// [`Self::end_edit_batch`]: a batch begun by its first change, so a
    /// command that changes nothing leaves no empty step.
    pub fn join_edit_batch(&mut self) {
        self.batch_active = true;
    }

    pub(super) fn in_edit_batch(&self) -> bool {
        self.batch_active
    }

    pub fn end_edit_batch(&mut self) {
        self.batch_active = false;
        self.break_coalescing();
    }

    pub fn begin_text_composition(&mut self) {
        self.break_coalescing();
        self.composition_active = true;
    }

    pub fn end_text_composition(&mut self) {
        self.composition_active = false;
        self.break_coalescing();
    }

    fn push_undo(&mut self, s: Snapshot) {
        if let Some(last) = self.undo.back_mut() {
            let held = held_bytes((&last.doc, &last.page_state), (&s.doc, &s.page_state));
            std::sync::Arc::make_mut(last).held = held;
        }
        self.undo.push_back(std::sync::Arc::new(s));
        trim_undo_history(&mut self.undo,UNDO_STEPS,UNDO_BYTES,UNDO_MIN_STEPS);
    }

    pub fn receive_file_title(&mut self, title: &str) {
        if self.doc.title.text == title { return; }
        let rename = |doc: &mut Document, sel: &mut Selection| {
            doc.title = RichText::plain(title);
            for pos in [&mut sel.anchor, &mut sel.head] {
                if pos.block == TITLE {
                    pos.offset = title.grapheme_indices(true).map(|(i, _)| i).chain(std::iter::once(title.len()))
                        .take_while(|i| *i <= pos.offset).last().unwrap_or(0);
                }
            }
        };
        rename(&mut self.doc, &mut self.sel);
        for snapshot in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            let snapshot = std::sync::Arc::make_mut(snapshot);
            rename(&mut snapshot.doc, &mut snapshot.sel);
            snapshot.bytes = own_bytes(&snapshot.doc);
        }
        self.last_edit = None; self.generation += 1;
    }

    /// Pictures that are now in a file here: `(old src, new)`. The history has them too, and no step more.
    pub fn move_images(&mut self, moved: &[(String, String)]) {
        fn each(list: &mut [Block], moved: &[(String, String)]) {
            for b in list {
                if let BlockKind::Image { src, .. } = &b.kind {
                    if let Some((_, to)) = moved.iter().find(|(from, _)| from == src) && let BlockKind::Image { src, .. } = &mut b.kind { src.clone_from(to); }
                    continue;
                }
                let any = |list: &[Block]| { let mut any = false; walk_blocks(list, &mut |b| { any |= matches!(b.kind, BlockKind::Image { .. }); true }); any };
                if any(&b.children) { each(&mut b.children, moved); }
                if matches!(&b.kind, BlockKind::Table(t) if t.rows.iter().flatten().any(|c| any(&c.blocks))) && let BlockKind::Table(t) = &mut b.kind {
                    for c in t.rows.iter_mut().flatten().filter(|c| any(&c.blocks)) { each(&mut c.blocks, moved); }
                }
            }
        }
        each(&mut self.doc.blocks, moved);
        for s in self.undo.iter_mut().chain(self.redo.iter_mut()) { each(&mut std::sync::Arc::make_mut(s).doc.blocks, moved); }
        self.generation += 1;
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop_back() else { return false };
        self.track_error = None;
        self.generation += 1;
        let mut doc = s.doc.clone();
        keep_outside_history(&self.doc, &mut doc);
        let mut back = Snapshot::new(
            std::mem::replace(&mut self.doc, doc), self.sel, self.pending_marks.clone(), self.page_state.clone(), self.cell_sel,
        );
        back.restore_cells = s.restore_cells;
        self.redo.push(std::sync::Arc::new(back));
        self.sel = s.sel;
        self.pending_marks=s.pending_marks.clone();
        self.page_state = s.page_state.clone();
        self.block_sel = None;
        self.cell_sel = if s.restore_cells { s.cell_sel } else { None };
        self.last_edit = None;
        self.dirty = true;
        self.fix_selection();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        self.track_error = None;
        self.generation += 1;
        let mut doc = s.doc.clone();
        keep_outside_history(&self.doc, &mut doc);
        let mut back = Snapshot::new(
            std::mem::replace(&mut self.doc, doc), self.sel, self.pending_marks.clone(), self.page_state.clone(), self.cell_sel,
        );
        back.restore_cells = s.restore_cells;
        self.push_undo(back);
        self.sel = s.sel;
        self.pending_marks=s.pending_marks.clone();
        self.page_state = s.page_state.clone();
        self.block_sel = None;
        self.cell_sel = if s.restore_cells { s.cell_sel } else { None };
        self.last_edit = None;
        self.dirty = true;
        self.fix_selection();
        true
    }

    /// Clamp the selection to existing blocks / valid char boundaries.
    pub fn fix_selection(&mut self) {
        // Every unit of the document, only for a caret whose text is gone.
        let us = std::cell::OnceCell::new();
        let old = self.sel;
        let fix = |core: &Core, p: Pos| -> Pos {
            let us = || us.get_or_init(|| core.units());
            match core.text_of(p.block) {
                Some(t) => {
                    let mut o = p.offset.min(t.len());
                    while !t.text.is_char_boundary(o) {
                        o -= 1;
                    }
                    Pos::new(p.block, o)
                }
                None if us().iter().any(|u| u.id == p.block) => Pos::new(p.block, 0),
                None if core.block(p.block).is_some_and(|b| !b.kind.has_text() && !b.kind.is_container() && !matches!(&b.kind, BlockKind::Table(_))) => Pos::new(p.block, 0),
                None => Pos::new(us().get(1).map(|u| u.id).unwrap_or(TITLE), 0),
            }
        };
        let (anchor, head) = (fix(self, old.anchor), fix(self, old.head));
        self.sel = Selection { anchor, head };
        // The place of an end that is gone can be in a table, or the other end in one: only that one stays.
        let gone = old.anchor.block != anchor.block;
        if gone != (old.head.block != head.block) && self.table_scope(anchor.block) != self.table_scope(head.block) {
            self.sel = Selection::caret(if gone { head } else { anchor });
        }
    }

    // ---- primitive mutations (no checkpoint)

    fn ensure_non_empty(&mut self) {
        if self.doc.blocks.is_empty() {
            self.doc.blocks.push(Block::text(""));
        }
    }

    /// Remove a block; its children are lifted into its place.
    fn remove_lift(&mut self, id: BlockId) {
        let Some(p) = self.path(id) else { return };
        let Some((list, i)) = container_mut(&mut self.doc.blocks, &p) else { return };
        let b = list.remove(i);
        let kids = b.into_data().children;
        for (k, c) in kids.into_iter().enumerate() {
            list.insert(i + k, c);
        }
    }

    pub(super) fn remove_subtree(&mut self, id: BlockId) -> Option<Block> {
        let p = self.path(id)?;
        let (list, i) = container_mut(&mut self.doc.blocks, &p)?;
        Some(list.remove(i))
    }

    pub fn insert_after(&mut self, id: BlockId, b: Block) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Structure); return; }
        self.put_after(id, b);
    }

    /// `insert_after` for what is recorded as new, or was made for it.
    pub(super) fn put_after(&mut self, id: BlockId, b: Block) {
        if id == TITLE {
            self.doc.blocks.insert(0, b);
            return;
        }
        let Some(p) = self.path(id) else { return };
        if let Some((list, i)) = container_mut(&mut self.doc.blocks, &p) {
            list.insert(i + 1, b);
        }
    }

    /// `blocks` in order right after `id` (at the top for the title).
    fn insert_all_after(&mut self, id: BlockId, blocks: Vec<Block>) {
        let mut anchor = id;
        for b in blocks {
            let next = b.id;
            self.insert_after(anchor, b);
            anchor = next;
        }
    }

    pub(super) fn insert_before(&mut self, id: BlockId, b: Block) {
        let Some(p) = self.path(id) else { return };
        if let Some((list, i)) = container_mut(&mut self.doc.blocks, &p) {
            list.insert(i, b);
        }
    }

    /// Drop empty containers left behind after deletions/moves.
    pub(super) fn normalize(&mut self) {
        // Nothing to do in these blocks: only writing to the others leaves these shared.
        fn tidy(list: &[Block]) -> bool {
            list.iter().all(|b| tidy_in(b) && match b.kind {
                BlockKind::Quote | BlockKind::Callout { .. } => !b.children.is_empty(),
                BlockKind::Grid => b.children.len() > 1,
                _ => true,
            })
        }
        fn tidy_in(b: &Block) -> bool {
            tidy(&b.children) && match &b.kind {
                BlockKind::Table(t) => t.rows.iter().flatten().all(|cell| tidy(&cell.blocks) && (!cell.blocks.is_empty() || cell.is_covered())),
                BlockKind::Grid => b.children.iter().all(|c| !c.children.is_empty()),
                _ => true,
            }
        }
        fn walk(list: &mut Vec<Block>) {
            for b in list.iter_mut().filter(|b| !tidy_in(b)) {
                walk(&mut b.children);
                if let BlockKind::Table(t) = &mut b.kind {
                    for row in &mut t.rows {
                        for cell in row {
                            walk(&mut cell.blocks);
                            if cell.blocks.is_empty() && !cell.is_covered() {
                                cell.blocks.push(Block::text(""));
                            }
                        }
                    }
                }
                if matches!(b.kind, BlockKind::Grid) {
                    drop_empty_columns(&mut b.children);
                }
            }
            list.retain(|b| !(matches!(b.kind, BlockKind::Quote | BlockKind::Callout { .. }) && b.children.is_empty()));
            // A grid left with one column dissolves into its content.
            let mut i = 0;
            while i < list.len() {
                if matches!(list[i].kind, BlockKind::Grid) && list[i].children.len() <= 1 {
                    let g = list.remove(i);
                    let content: Vec<Block> = g.into_data().children.into_iter().flat_map(|c| c.into_data().children).collect();
                    let n = content.len();
                    list.splice(i..i, content);
                    i += n;
                } else {
                    i += 1;
                }
            }
        }
        walk(&mut self.doc.blocks);
        self.ensure_non_empty();
    }

    /// Delete the current selection (if any). Returns the collapsed caret.
    fn delete_selection_inner(&mut self) -> Pos {
        if self.doc.tracking.enabled {
            self.reject_track_edit(TrackEditError::Structure);
            return self.sel.head;
        }
        let (s, e) = self.ordered();
        if s == e {
            return s;
        }
        if s.block == e.block {
            if let Some(t) = self.text_mut(s.block) {
                t.replace(s.offset..e.offset, &RichText::default());
            } else {
                // Atomic block selected on its own.
                return self.delete_atomic(s.block);
            }
            self.sel = Selection::caret(s);
            return s;
        }
        let us = self.units();
        let si = self.unit_index(&us, s.block).unwrap_or(0);
        let ei = self.unit_index(&us, e.block).unwrap_or(0);
        let start_unit = us[si];
        let end_unit = us[ei];
        // Tail of the end block survives and joins the start block.
        let tail = if end_unit.text {
            self.text_of(e.block).map(|t| t.slice(e.offset..t.len())).unwrap_or_default()
        } else {
            RichText::default()
        };
        let middle: Vec<BlockId> = us[si + 1..ei].iter().map(|u| u.id).collect();
        let gone = self.tables_within(&us, (si, s.offset == 0), (ei, !end_unit.text || e.offset >= self.len_of(e.block)));
        if start_unit.scope != end_unit.scope {
            return self.delete_across(s, e, &middle, &gone);
        }
        for id in &gone { self.remove_subtree(*id); }
        if start_unit.text {
            let tail = if self.is_code(s.block) { RichText::plain(tail.plain_text()) } else { tail };
            if let Some(t) = self.text_mut(s.block) {
                let len = t.len();
                t.replace(s.offset..len, &tail);
            }
            for id in middle.iter().rev() {
                self.remove_lift(*id);
            }
            if e.block != TITLE {
                if end_unit.text { self.take_end(s.block, e.block); }
                // Children of the end block move under the start block when
                // it can hold them; otherwise they follow it.
                let kids = self.block_mut(e.block).map(|b| std::mem::take(&mut b.children)).unwrap_or_default();
                self.remove_lift(e.block);
                match self.block_mut(s.block) {
                    Some(b) if b.kind.nests() => {
                        let mut kids = kids;
                        kids.append(&mut b.children);
                        b.children = kids;
                    }
                    _ => self.insert_all_after(s.block, kids),
                }
            }
            self.normalize();
            self.sel = Selection::caret(s);
            s
        } else {
            // Selection starts on an atomic block: remove everything up to the end.
            for id in middle.iter().rev() {
                self.remove_lift(*id);
            }
            if end_unit.text {
                if let Some(t) = self.text_mut(e.block) {
                    t.replace(0..e.offset, &RichText::default());
                }
                self.remove_subtree(s.block);
                self.normalize();
                let p = Pos::new(e.block, 0);
                self.sel = Selection::caret(p);
                p
            } else {
                self.remove_subtree(e.block);
                self.delete_atomic(s.block)
            }
        }
    }

    /// The outermost tables a selection reaches out of and takes all of. `from`, `to`: its
    /// first and last unit, and whether that is in it from the beginning, to the end.
    fn tables_within(&self, us: &[Unit], from: (usize, bool), to: (usize, bool)) -> Vec<BlockId> {
        if us[from.0..=to.0].iter().all(|u| u.scope.is_none()) { return vec![]; }
        fn walk(list: &[Block], all: &dyn Fn(&Block) -> bool, out: &mut Vec<BlockId>) {
            for b in list {
                if let BlockKind::Table(t) = &b.kind {
                    if all(b) { out.push(b.id); } else { t.rows.iter().flatten().for_each(|c| walk(&c.blocks, all, out)); }
                }
                walk(&b.children, all, out);
            }
        }
        let at = unit_positions(us);
        let all = |b: &Block| {
            let inside = units_of(b);
            let ends = |u: Option<&Unit>| u.and_then(|u| at.get(&u.id).copied());
            let (Some(a), Some(z)) = (ends(inside.first()), ends(inside.last())) else { return false };
            (from.0 < a || from.0 == a && from.1) && (z < to.0 || z == to.0 && to.1) && (from.0 < a || z < to.0)
        };
        let mut out = vec![];
        walk(&self.doc.blocks, &all, &mut out);
        out
    }

    /// Delete a selection with one end in a table and the other out of it: what is left of the
    /// two paragraphs stays in its place. `gone`: the tables that go as a whole.
    fn delete_across(&mut self, s: Pos, e: Pos, middle: &[BlockId], gone: &[BlockId]) -> Pos {
        let kept = |core: &Core, id: BlockId| id == TITLE || core.text_of(id).is_some() && core.path(id).is_some_and(|p| !(1..p.len()).any(|n| block_at(&core.doc.blocks, &p[..n]).is_some_and(|b| gone.contains(&b.id))));
        let (first, last) = (kept(self, s.block), kept(self, e.block));
        let caret = if first { s } else if last { Pos::new(e.block, 0) } else {
            // Nothing to stand in: a new paragraph where it began.
            let b = Block::text("");
            let id = b.id;
            let top = self.path(s.block).and_then(|p| (1..=p.len()).find_map(|n| block_at(&self.doc.blocks, &p[..n]).filter(|b| b.id == s.block || gone.contains(&b.id)).map(|b| b.id)));
            self.insert_before(top.unwrap_or(s.block), b);
            Pos::new(id, 0)
        };
        for id in gone { self.remove_subtree(*id); }
        for id in middle.iter().rev() { self.remove_lift(*id); }
        if last { if let Some(t) = self.text_mut(e.block) { t.replace(0..e.offset, &RichText::default()); } } else { self.remove_subtree(e.block); }
        if first { if let Some(t) = self.text_mut(s.block) { let len = t.len(); t.replace(s.offset..len, &RichText::default()); } } else { self.remove_subtree(s.block); }
        self.normalize();
        self.sel = Selection::caret(caret);
        caret
    }

    /// Remove an atomic block, putting the caret on a neighbor (or a fresh paragraph).
    fn delete_atomic(&mut self, id: BlockId) -> Pos {
        let us = self.units();
        let i = self.unit_index(&us, id).unwrap_or(0);
        let p = self.path(id);
        let Some(p) = p else { return self.sel.head };
        let in_scope = us[i].scope;
        let next = us.get(i + 1).filter(|u| u.text && u.scope == in_scope).map(|u| u.id);
        let prev = us.get(i.wrapping_sub(1)).filter(|u| u.text && u.scope == in_scope && u.id != TITLE).map(|u| u.id);
        let (list, k) = container_mut(&mut self.doc.blocks, &p).unwrap();
        let pos = if let Some(n) = next.or(prev) {
            list.remove(k);
            if Some(n) == next { Pos::new(n, 0) } else { Pos::new(n, self.len_of(n)) }
        } else {
            let nb = Block::text("");
            let nid = nb.id;
            list[k] = nb;
            Pos::new(nid, 0)
        };
        self.normalize();
        self.sel = Selection::caret(pos);
        pos
    }

    pub(super) fn allocate_track_id(&mut self) -> Option<String> {
        loop {
            let id = u64::try_from(self.next_track_id).ok()?;
            self.next_track_id += 1;
            let text = id.to_string();
            if self.used_track_ids.insert(text.clone()) {
                return Some(text);
            }
        }
    }

    pub(super) fn track_metadata(&self, kind: TrackKind, id: String) -> Tracked {
        let secs = crate::time::now();
        let utc_secs = (secs as i64 - crate::time::local_offset()).max(0) as u64;
        let (year, month, day, hour, minute) = crate::time::civil(utc_secs);
        Tracked {
            kind,
            id,
            author: self.track_author(),
            date: format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{:02}Z", secs % 60),
        }
    }

    /// The author new revisions are recorded under.
    pub(super) fn track_author(&self) -> String {
        let author = self.doc.tracking.author.trim();
        if author.is_empty() { "Local Author".into() } else { author.into() }
    }

    pub(super) fn tracked_replace_range(&mut self, id: BlockId, range: Range<usize>, replacement: &str, kind: EditKind) { self.tracked_replace(id, range, replacement, None, kind); }

    /// `rich`: `replacement` with marks of its own, for those at the caret.
    fn tracked_replace(&mut self, id: BlockId, range: Range<usize>, replacement: &str, rich: Option<&RichText>, kind: EditKind) {
        if self.guard_move_text(&[id]) { return; }
        self.track_error = None;
        if self.block_sel.is_some() {
            self.reject_track_edit(TrackEditError::Structure);
            return;
        }
        if let Some(cell) = self.cell_sel {
            let one_cell = cell.kind == super::table_ops::CellSelKind::Range
                && cell.anchor == cell.head
                && self.cell_of(id) == Some((cell.table, cell.anchor.0, cell.anchor.1));
            if !one_cell {
                self.reject_track_edit(TrackEditError::Structure);
                return;
            }
        }
        if id == TITLE {
            self.reject_track_edit(TrackEditError::Structure);
            return;
        }
        let Some(source) = self.text_of(id).cloned() else {
            self.reject_track_edit(TrackEditError::Structure);
            return;
        };
        if self.is_code(id) {
            self.reject_track_edit(TrackEditError::CodeBlock);
            return;
        }
        if self.block(id).is_none_or(|b| !b.kind.has_text()) {
            self.reject_track_edit(TrackEditError::Structure);
            return;
        }
        if range.start > range.end
            || range.end > source.len()
            || !source.text.is_char_boundary(range.start)
            || !source.text.is_char_boundary(range.end)
            || !source.text.grapheme_indices(true).any(|(i, _)| i == range.start)
                && range.start != source.len()
            || !source.text.grapheme_indices(true).any(|(i, _)| i == range.end)
                && range.end != source.len()
        {
            self.reject_track_edit(TrackEditError::InvalidRange);
            return;
        }
        if replacement.contains('\r') || replacement.contains('\n') && replacement != "\n" {
            self.reject_track_edit(TrackEditError::MultilinePaste);
            return;
        }
        if rich.is_some_and(|t| t.runs.iter().any(|r| r.marks.inline.is_some())) {
            self.reject_track_edit(TrackEditError::Object);
            return;
        }

        let active_author = self.track_author();
        if foreign_insertion_intersects(&source, &range, &active_author) {
            self.reject_track_edit(TrackEditError::DifferentAuthorInsertion);
            return;
        }
        let mut spans = source.spans().peekable();
        let mut segments = Vec::new();
        for (offset, grapheme) in source.text[range.clone()].grapheme_indices(true) {
            let start = range.start + offset;
            let end = start + grapheme.len();
            while spans.peek().is_some_and(|(span, _)| span.end <= start) {
                spans.next();
            }
            let marks = spans.peek()
                .filter(|(span, _)| span.start <= start && start < span.end)
                .map(|(_, marks)| (*marks).clone())
                .unwrap_or_default();
            if marks.inline.is_some() {
                self.reject_track_edit(TrackEditError::Object);
                return;
            }
            segments.push((start..end, marks));
        }
        let mut insertion_marks = self.empty_para_marks(id).unwrap_or_else(|| source.marks_at(range.start));
        // As untracked: typing next to a 域 result is not part of the field.
        if insertion_marks.field().is_some() { insertion_marks.clear_field(); }
        if segments.iter().any(|(_, marks)| marks.tracked.is_none() && marks.format_revision.is_some()) { self.reject_track_edit(TrackEditError::Formatting); return; }

        let has_deletion = segments.iter().any(|(_, m)| m.tracked.is_none());
        let removes_own_insert = segments.iter().any(|(_, m)| m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins));
        if !has_deletion && !removes_own_insert && replacement.is_empty() {
            // All of it is deleted already: past it, as over more than one paragraph.
            if !self.sel.is_collapsed() { self.sel = Selection::caret(Pos::new(id, range.end)); }
            return;
        }
        // Typing or deleting next to (or over) this author's own revision of
        // the same kind continues it — one id, one 修订 entry — as WPS and
        // Word do, instead of a new revision per keystroke.
        let author = self.track_author();
        let own = |m: Option<&Marks>, kind: TrackKind| m.and_then(|m| m.tracked.as_ref()).filter(|t| t.kind == kind && t.author == author && !t.id.is_empty()).cloned();
        let left = source.spans().find(|(r, _)| r.start < range.start && range.start <= r.end).map(|(_, m)| m);
        let right = source.spans().find(|(r, _)| r.start <= range.end && range.end < r.end).map(|(_, m)| m);
        let inside = |kind: TrackKind| segments.iter().find_map(|(_, m)| own(Some(m), kind));
        let deletion = if has_deletion {
            match inside(TrackKind::Del).or_else(|| own(left, TrackKind::Del)).or_else(|| replacement.is_empty().then(|| own(right, TrackKind::Del)).flatten())
                .or_else(|| self.own_gone_end_at(id, range.start == 0, replacement.is_empty() && range.end == source.len()))
            {
                Some(tracked) => Some(tracked),
                None => {
                    let Some(id) = self.allocate_track_id() else {
                        self.reject_track_edit(TrackEditError::IdExhausted);
                        return;
                    };
                    Some(self.track_metadata(TrackKind::Del, id))
                }
            }
        } else {
            None
        };

        let mut changed_old = RichText::default();
        for (segment, marks) in &segments {
            if marks.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins && t.author == active_author) {
                continue;
            }
            let mut piece = source.slice(segment.clone());
            if marks.tracked.is_none()
                && let Some(tracked) = deletion.clone()
            {
                piece.update_marks(0..piece.len(), |m| m.tracked = Some(tracked.clone()));
            }
            changed_old.append(&piece);
        }
        // The new text sits between the kept deletions and `right`; `left`
        // and replaced own insertions only touch it when nothing is kept.
        let reuse = if changed_old.is_empty() { inside(TrackKind::Ins).or_else(|| own(left, TrackKind::Ins)) } else { None };
        let insertion = if replacement.is_empty() {
            None
        } else if let Some(tracked) = reuse.or_else(|| own(right, TrackKind::Ins)).or_else(|| self.own_end_at(id, range.start, range.end == source.len())) {
            Some(tracked)
        } else {
            let Some(id) = self.allocate_track_id() else {
                self.reject_track_edit(TrackEditError::IdExhausted);
                return;
            };
            Some(self.track_metadata(TrackKind::Ins, id))
        };
        let mut inserted_marks = self.pending_marks.clone().unwrap_or(insertion_marks);
        inserted_marks.tracked = None;
        inserted_marks.format_revision = None;
        inserted_marks.inline = None;
        if self.is_code(id) {
            inserted_marks = Marks::default();
        }
        let mut replacement_text = source.slice(0..range.start);
        replacement_text.append(&changed_old);
        if let Some(tracked) = insertion {
            if let Some(rich) = rich {
                let mut rich = rich.clone();
                rich.update_marks(0..replacement.len(), |m| (m.tracked, m.format_revision) = (Some(tracked.clone()), None));
                replacement_text.append(&rich);
            } else {
                inserted_marks.tracked = Some(tracked);
                replacement_text.push(replacement, inserted_marks);
            }
        }
        replacement_text.append(&source.slice(range.end..source.len()));
        let caret = Pos::new(id, range.start + changed_old.len() + replacement.len());
        self.checkpoint(kind);
        if let Some(text) = self.text_mut(id) {
            *text = replacement_text;
        }
        self.pending_marks = None;
        self.sel = Selection::caret(caret);
    }

    // ---- public editing commands

    pub fn delete_selection(&mut self) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled {
            let (start, end) = self.ordered();
            if start.block != end.block { self.tracked_delete(Area::Text(start, end), EditKind::Delete); return; }
            self.tracked_replace_range(start.block, start.offset..end.offset, "", EditKind::Delete);
            return;
        }
        if !self.sel.is_collapsed() {
            self.checkpoint(EditKind::Other);
            self.delete_selection_inner();
        }
    }

    /// Delete what is selected in more than one paragraph and do `f` where that ends: one step,
    /// or if either is refused none at all.
    pub(super) fn replace_across(&mut self, kind: EditKind, f: impl FnOnce(&mut Core)) {
        let before = self.clone();
        let (s, e) = self.ordered();
        if !self.tracked_delete(Area::Text(s, e), kind) { return }
        let batch = self.batch_active;
        self.batch_active |= self.generation != before.generation;
        f(self);
        self.batch_active = batch;
        if let Some(error) = self.track_error { *self = before; return self.reject_track_edit(error); }
        // What is typed next is part of it.
        self.last_edit = Some((kind, Instant::now(), self.sel.head.block));
    }

    /// Insert text at the selection. `\n` in a text block is a soft break.
    pub fn insert_text(&mut self, s: &str) {
        let mut ids = self.selected_blocks(); ids.extend([self.sel.anchor.block, self.sel.head.block]);
        if self.guard_move_text(&ids) || (!self.sel.is_collapsed() && self.guard_pending_moves()) { return; }
        if self.doc.tracking.enabled {
            let (start, end) = self.ordered();
            if start.block != end.block { return self.replace_across(EditKind::Typing, |c| c.insert_text(s)); }
            self.tracked_replace_range(start.block, start.offset..end.offset, s, EditKind::Typing);
            return;
        }
        self.checkpoint(EditKind::Typing);
        let mut p = self.delete_selection_inner();
        if self.text_of(p.block).is_none() {
            // Caret on an atomic block: typing goes into a new paragraph below.
            let b = Block::text("");
            let id = b.id;
            self.insert_after(p.block, b);
            p = Pos::new(id, 0);
        }
        let marks = match self.pending_marks.take() {
            Some(m) => m,
            // Typing next to a 域 result is not part of the field.
            None => self.empty_para_marks(p.block).or_else(|| self.text_of(p.block).map(|t| t.marks_at(p.offset))).map(|mut m| { if m.field().is_some() { m.clear_field(); } m }).unwrap_or_default(),
        };
        let mut marks = marks;
        marks.tracked = None;
        marks.format_revision = None;
        let marks = if self.is_code(p.block) || p.block == TITLE { Marks::default() } else { marks };
        if let Some(t) = self.text_mut(p.block) {
            t.insert_plain(p.offset, s, marks);
        }
        self.sel = Selection::caret(Pos::new(p.block, p.offset + s.len()));
    }

    /// Text with marks of its own at the selection (a paste), as [`Core::insert_text`] types some.
    pub(super) fn insert_rich(&mut self, t: &RichText) {
        let mut ids = self.selected_blocks(); ids.extend([self.sel.anchor.block, self.sel.head.block]);
        if self.guard_move_text(&ids) || (!self.sel.is_collapsed() && self.guard_pending_moves()) { return; }
        if self.doc.tracking.enabled {
            let (start, end) = self.ordered();
            if start.block != end.block { return self.replace_across(EditKind::Other, |c| c.insert_rich(t)); }
            self.tracked_replace(start.block, start.offset..end.offset, &t.text, Some(t), EditKind::Other);
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.cell_sel = None;
        self.leave_block_sel();
        let mut p = self.delete_selection_inner();
        if self.text_of(p.block).is_none() {
            let b = Block::text("");
            let id = b.id;
            self.insert_after(p.block, b);
            p = Pos::new(id, 0);
        }
        let t = if p.block == TITLE || self.is_code(p.block) {
            let text = t.plain_text();
            RichText::plain(if p.block == TITLE { text.replace('\n', " ") } else { text })
        } else { t.clone() };
        if let Some(text) = self.text_mut(p.block) { text.replace(p.offset..p.offset, &t); }
        self.pending_marks = None;
        self.sel = Selection::caret(Pos::new(p.block, p.offset + t.len()));
    }

    /// Replace `range` in the caret block (IME / input handler path).
    pub fn replace_in_block(&mut self, id: BlockId, range: Range<usize>, s: &str) {
        if self.guard_move_text(&[id]) { return; }
        self.track_error = None;
        if self.doc.tracking.enabled {
            self.tracked_replace_range(id, range, s, EditKind::Typing);
            return;
        }
        let Some(source) = self.text_of(id) else {
            self.reject_track_edit(TrackEditError::Structure);
            return;
        };
        if range.start > range.end || range.end > source.len()
            || !source.text.is_char_boundary(range.start) || !source.text.is_char_boundary(range.end)
        {
            self.reject_track_edit(TrackEditError::InvalidRange);
            return;
        }
        self.checkpoint(EditKind::Typing);
        let mut marks = self.empty_para_marks(id).or_else(|| self.text_of(id).map(|t| t.marks_at(range.start))).unwrap_or_default();
        if marks.field().is_some() { marks.clear_field(); }
        let mut marks = self.pending_marks.take().unwrap_or(marks);
        marks.tracked = None;
        marks.format_revision = None;
        let marks = if self.is_code(id) || id == TITLE { Marks::default() } else { marks };
        if let Some(t) = self.text_mut(id) {
            let mut ins = RichText::default();
            ins.push(s, marks);
            t.replace(range.start..range.end.min(t.len()), &ins);
        }
        self.sel = Selection::caret(Pos::new(id, range.start + s.len()));
    }

    pub fn replace_tracked_ranges(&mut self, edits: &[(BlockId, Range<usize>, String)]) -> Result<(), TrackEditError> {
        if !self.doc.tracking.enabled || edits.is_empty() {
            return Ok(());
        }
        let mut probe = self.clone();
        probe.block_sel = None;
        probe.cell_sel = None;
        for (id, range, replacement) in edits.iter().rev() {
            probe.tracked_replace_range(*id, range.clone(), replacement, EditKind::Typing);
            if let Some(error) = probe.take_track_error() {
                self.track_error = Some(error);
                return Err(error);
            }
        }
        let block_sel = self.block_sel;
        let cell_sel = self.cell_sel;
        self.block_sel = None;
        self.cell_sel = None;
        self.begin_edit_batch();
        for (id, range, replacement) in edits.iter().rev() {
            self.tracked_replace_range(*id, range.clone(), replacement, EditKind::Typing);
            if let Some(error) = self.take_track_error() {
                self.end_edit_batch();
                self.undo();
                self.block_sel = block_sel;
                self.cell_sel = cell_sel;
                self.track_error = Some(error);
                return Err(error);
            }
        }
        self.end_edit_batch();
        self.block_sel = block_sel;
        self.cell_sel = cell_sel;
        Ok(())
    }

    /// Insert an equation at the caret; returns its position.
    pub fn insert_equation(&mut self, src: &str) -> Option<Pos> {
        self.insert_object(InlineKind::Equation(src.to_string()))
    }

    /// Insert an equation 独立成行: in a centred paragraph of its own, with
    /// the text after the caret going on below it; returns its position.
    pub fn insert_display_equation(&mut self, src: &str) -> Option<Pos> {
        if self.guard_pending_moves() { return None; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return None; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let p = self.delete_selection_inner();
        self.sel = Selection::caret(p);
        let mut own = RichText::default();
        own.push(EQUATION, Marks { inline: Some(crate::docxml::to_inline(InlineKind::Equation(src.to_string()))), ..Default::default() });
        self.place_alone(own)
    }

    /// 独立成行 on or off for the equation at `p`: its own centred paragraph,
    /// or in the line (at the left when nothing else is there).
    pub fn set_equation_display(&mut self, p: Pos, display: bool) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return; }
        let Some(block) = self.block(p.block) else { return };
        if self.object_at(p).is_none_or(|o| o.equation().is_none()) { return; }
        if block.is_display_equation() == display || self.is_code(p.block) { return; }
        // With its marks: a 批注 or 书签 on it goes along.
        let range = p.offset..p.offset + EQUATION.len();
        let own = block.text.slice(range.clone());
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if !display {
            if let Some(b) = self.block_mut(p.block) { b.align = Align::Left; }
            return;
        }
        if let Some(t) = self.text_mut(p.block) { t.replace(range, &RichText::default()); }
        self.sel = Selection::caret(p);
        self.place_alone(own);
    }

    /// The equation `text` at the caret in a centred paragraph of its own (no checkpoint).
    fn place_alone(&mut self, text: RichText) -> Option<Pos> {
        let p = self.sel.head;
        if self.is_code(p.block) || p.block == TITLE { return None; }
        let block = self.block(p.block)?.clone();
        let mut own = Block::new(BlockKind::Text, text);
        own.align = Align::Center;
        let mut id = own.id;
        if block.text.is_empty() && matches!(block.kind, BlockKind::Text) {
            id = p.block;
            let b = self.block_mut(id)?;
            (b.text, b.align) = (own.text.clone(), own.align);
        } else if p.offset == 0 && !block.text.is_empty() && !block.kind.is_list() {
            self.insert_before(p.block, own);
        } else {
            // Under a list item, so that its numbering goes on.
            let inside = !block.folded && (block.kind.is_list() || !block.children.is_empty());
            let tail = self.text_mut(p.block)?.split_off(p.offset);
            let mut below = vec![own];
            if !tail.is_empty() {
                let mut b = Block::new(if inside { BlockKind::Text } else { block.kind.clone().reset_for_split() }, tail);
                (b.align, b.bg, b.para) = (block.align, block.bg.clone(), block.para);
                b.ext = block.ext.as_ref().and_then(|e| e.for_split());
                below.push(b);
            }
            if inside { self.block_mut(p.block)?.children.splice(0..0, below); } else { let after = self.fold_end(p.block); self.insert_all_after(after, below); }
        }
        self.pending_marks = None;
        self.sel = Selection::caret(Pos::new(id, EQUATION.len()));
        Some(Pos::new(id, 0))
    }

    /// Insert a 按钮 at the caret; returns its position.
    pub fn insert_button(&mut self, b: &InlineButton) -> Option<Pos> {
        self.insert_object(InlineKind::Button(b.clone()))
    }

    /// Insert a 日期提醒 at the caret; returns its position.
    pub fn insert_reminder(&mut self, r: &InlineReminder) -> Option<Pos> {
        self.insert_object(InlineKind::Reminder(*r))
    }

    /// @文档: an inline link to a local document.
    pub fn insert_doc_link(&mut self, l: &InlineDocLink) -> Option<Pos> {
        self.insert_object(InlineKind::DocLink(l.clone()))
    }

    /// 插入脚注/尾注 (`InlineKind::Note`) at the caret; superscript like docx.
    pub fn insert_note(&mut self, end: bool, body: &str) -> Option<Pos> {
        self.insert_object(InlineKind::Note(crate::model::NoteBody { end, body: RichText::plain(body) }))
    }

    /// The footnote/endnote at `p` (body text for the editor dialog).
    pub fn note_at(&self, p: Pos) -> Option<crate::model::NoteBody> {
        match &self.object_at(p)?.kind {
            InlineKind::Note(n) => Some(n.clone()),
            _ => None,
        }
    }

    /// Replace the note body at `p` (one undo step).
    pub fn set_note_body(&mut self, p: Pos, body: &str) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return; }
        let Some(n) = self.note_at(p) else { return };
        if n.body.text == body {
            return;
        }
        self.set_object(p, InlineKind::Note(crate::model::NoteBody { end: n.end, body: RichText::plain(body) }));
    }

    // ---------- 修订 (tracked changes) ----------

    /// Every text-holding block id, deepest-first not needed — review ops
    /// rebuild texts only (id order irrelevant).
    fn text_block_ids(&self) -> Vec<BlockId> {
        fn walk(bs: &[Block], out: &mut Vec<BlockId>) {
            for b in bs {
                if b.kind.has_text() || b.paragraph_mark.is_some() || matches!(b.kind, BlockKind::Callout { .. } | BlockKind::Section { .. }) {
                    out.push(b.id);
                }
                walk(&b.children, out);
                if let BlockKind::Table(t) = &b.kind {
                    for row in &t.rows {
                        for cell in row {
                            walk(&cell.blocks, out);
                        }
                    }
                }
            }
        }
        let mut out = vec![];
        walk(&self.doc.blocks, &mut out);
        out
    }

    /// Accept (`ins` kept, `del` removed) or reject (`ins` removed, `del`
    /// kept) every tracked change; `accept = false` is 拒绝. Marks that kept
    /// their text lose `tracked`. Returns how many run spans changed.
    pub fn review_all(&mut self, accept: bool) -> usize {
        if blocks_have_row_revisions(&self.doc.blocks) { self.checkpoint_table_rows(); } else { self.checkpoint(EditKind::Other); }
        self.break_coalescing();
        let saved_batch = self.batch_active;
        self.batch_active = true;
        let mut n = 0;
        for id in self.text_block_ids() {
            let Some(t) = self.text_of(id).cloned() else { continue };
            let mut out = RichText::default();
            let mut changed = false;
            let mut gone = vec![];
            for (r, m) in t.spans() {
                let seg = &t.text[r.clone()];
                let mut marks = m.clone();
                let drop = match marks.tracked.as_ref().map(|t| t.kind) {
                    Some(TrackKind::Del) if accept => { changed = true; true }
                    Some(TrackKind::Ins) if !accept => { changed = true; true }
                    Some(_) => { marks.tracked = None; changed = true; false }
                    None => false,
                };
                if !drop {
                    if let Some(revision) = marks.format_revision.take() {
                        if !accept {
                            marks = before_format(&marks, *revision.previous);
                        }
                        changed = true;
                    }
                    out.push(seg, marks);
                } else { gone.push(r); }
            }
            if changed {
                n += 1;
                self.sel = without_ranges(self.sel, id, &gone);
                if let Some(t) = self.text_mut(id) {
                    *t = out;
                }
            }
        }
        let mut structural = Vec::new();
        for id in self.text_block_ids() {
            if let Some(b) = self.block(id) {
                if let Some(r) = &b.paragraph_format_revision { structural.push(ReviewTarget { position: Pos::new(id, 0), kind: ReviewKind::ParagraphFormat, id: r.metadata.id.clone() }); }
                if let Some(r) = &b.section_revision { structural.push(ReviewTarget { position: Pos::new(id, 0), kind: ReviewKind::Section, id: r.metadata.id.clone() }); }
                if let Some(r) = &b.move_revision { structural.push(ReviewTarget { position: Pos::new(id, 0), kind: ReviewKind::Move, id: r.name.clone() }); }
            }
        }
        collect_row_targets(&self.doc.blocks, None, None, &mut structural);
        let mut column_groups = HashSet::default();
        structural.retain(|target| target.kind != ReviewKind::TableColumn || column_groups.insert(target.id.clone()));
        // Whole tables and the ends of paragraphs last, all at once: what is left of their text is known.
        let mut pick = super::revise::Pick::default();
        super::revise::each_whole_table(&self.doc.blocks, &mut |b, _, _| { pick.tables.insert(b.id); });
        structural.retain(|target| target.kind != ReviewKind::TableRow || self.whole_tables(&target.id, Some(target.position)).is_empty());
        pick.tables.extend(self.take_tables(&mut structural));
        structural.sort_by_key(|target| target.kind != ReviewKind::ParagraphFormat);
        for target in structural { if self.review_target(&target, accept) { n += 1; } }
        self.doc.for_each_block(|b| if b.paragraph_mark.is_some() { pick.ends.insert(b.id); });
        let count = pick.tables.len() + pick.ends.len();
        if self.review_pick(&pick, accept) { n += count; }
        self.batch_active = saved_batch;
        if n > 0 {
            self.fix_selection();
        }
        n
    }

    /// The tracked-change kind at `p`, for 接受/拒绝 button state.
    pub fn tracked_at(&self, p: Pos) -> Option<crate::model::TrackKind> {
        let t = self.text_of(p.block)?;
        let (_, m) = t.spans().find(|(r, _)| r.start <= p.offset && p.offset < r.end)?;
        m.tracked.as_ref().map(|t| t.kind)
    }

    /// Accept/reject the tracked change covering `p` (its whole `w:id` when
    /// set, else the contiguous same-kind range). Keeps caret sane via
    /// fix_selection.
    pub fn review_at(&mut self, p: Pos, accept: bool) -> bool {
        self.review_target_at(p, None).is_some_and(|target| self.review_target(&target, accept))
    }

    pub fn review_target_at(&self, p: Pos, kind: Option<ReviewKind>) -> Option<ReviewTarget> {
        if kind.is_none_or(|kind| kind == ReviewKind::TableColumn)
            && let Some(path) = self.path(p.block)
        {
            for (index, segment) in path.iter().enumerate().rev() {
                if let Seg::Cell(_, col, _) = segment
                    && let Some(BlockKind::Table(table)) = block_at(&self.doc.blocks, &path[..index]).map(|b| &b.kind)
                    && let Some(revision) = table.column_revisions.get(*col).and_then(Option::as_ref)
                {
                    let col = table.column_revisions.iter().position(Option::is_some)?;
                    let position = Pos::new(first_block_id(&table.rows.first()?.get(col)?.blocks)?, 0);
                    return Some(ReviewTarget { position, kind: ReviewKind::TableColumn, id: revision.metadata.id.clone() });
                }
            }
        }
        if let Some(text) = self.text_of(p.block)
            && let Some((range, marks)) = text.spans().find(|(r, _)| r.start <= p.offset && p.offset < r.end)
        {
            if kind.is_none_or(|kind| kind == ReviewKind::Text)
                && let Some(revision) = &marks.tracked
            {
                return Some(ReviewTarget { position: Pos::new(p.block, range.start), kind: ReviewKind::Text, id: revision.id.clone() });
            }
            if kind.is_none_or(|kind| kind == ReviewKind::RunFormat)
                && let Some(revision) = &marks.format_revision
            {
                return Some(ReviewTarget { position: Pos::new(p.block, range.start), kind: ReviewKind::RunFormat, id: revision.metadata.id.clone() });
            }
        }
        let block = self.block(p.block)?;
        if kind.is_none_or(|kind| kind == ReviewKind::Move) && let Some(revision) = &block.move_revision {
            return Some(ReviewTarget { position: Pos::new(block.id, 0), kind: ReviewKind::Move, id: revision.name.clone() });
        }
        if kind.is_none_or(|kind| kind == ReviewKind::Section) && let Some(revision) = &block.section_revision {
            return Some(ReviewTarget { position: Pos::new(block.id, 0), kind: ReviewKind::Section, id: revision.metadata.id.clone() });
        }
        if kind.is_none_or(|kind| kind == ReviewKind::ParagraphFormat)
            && let Some(revision) = &block.paragraph_format_revision
        {
            return Some(ReviewTarget { position: Pos::new(p.block, 0), kind: ReviewKind::ParagraphFormat, id: revision.metadata.id.clone() });
        }
        if kind.is_none_or(|kind| kind == ReviewKind::ParagraphMark)
            && let Some(revision) = &block.paragraph_mark
        {
            return Some(ReviewTarget { position: Pos::new(p.block, 0), kind: ReviewKind::ParagraphMark, id: revision.id.clone() });
        }
        if kind.is_none_or(|kind| kind == ReviewKind::TableRow) {
            return self.row_review_target_at(p.block);
        }
        None
    }

    fn row_review_target_at(&self, block: BlockId) -> Option<ReviewTarget> {
        let path = self.path(block)?;
        for (index, segment) in path.iter().enumerate() {
            if let Seg::Cell(row, _, _) = segment
                && let Some(BlockKind::Table(table)) = block_at(&self.doc.blocks, &path[..index]).map(|b| &b.kind)
                && let Some(row) = Some(if table.whole_revision().is_some() { 0 } else { *row })
                && let Some(revision) = table.row_revisions.get(row).and_then(Option::as_ref)
                && let Some(position) = row_review_position(table, row)
            {
                return Some(ReviewTarget { position, kind: ReviewKind::TableRow, id: revision.id.clone() });
            }
        }
        None
    }

    pub fn review_at_kind(&mut self, p: Pos, kind: ReviewKind, accept: bool) -> bool {
        self.review_target_at(p, Some(kind)).is_some_and(|target| self.review_target(&target, accept))
    }

    pub fn review_by_id(&mut self, kind: ReviewKind, id: &str, accept: bool) -> bool {
        if kind == ReviewKind::TableColumn { return self.review_columns(id, accept); }
        if id.is_empty() { return false; }
        if let Some(done) = self.review_blocks(kind, id, None, accept) { return done; }
        if kind == ReviewKind::TableRow && self.table_row_review_locations(id, accept, None).is_none() { return self.refuse_rows(id, None); }
        if kind == ReviewKind::TableRow { self.checkpoint_table_rows(); } else { self.checkpoint(EditKind::Other); }
        self.break_coalescing();
        self.review_by_id_inner(kind, id, accept)
    }

    pub fn review_target(&mut self, target: &ReviewTarget, accept: bool) -> bool {
        if !target.id.is_empty() { return self.review_by_id(target.kind, &target.id, accept); }
        if let Some(done) = self.review_blocks(target.kind, "", Some(target.position), accept) { return done; }
        if target.kind == ReviewKind::TableRow && self.table_row_review_locations("", accept, Some(target.position)).is_none() { return self.refuse_rows("", Some(target.position)); }
        let batch = self.batch_active;
        if target.kind == ReviewKind::TableRow { self.checkpoint_table_rows(); } else { self.checkpoint(EditKind::Other); }
        self.break_coalescing();
        self.batch_active = true;
        let changed = self.review_by_id_checkpointed(target.kind, "", accept, Some(target.position));
        self.batch_active = batch;
        changed
    }

    fn review_by_id_inner(&mut self, kind: ReviewKind, id: &str, accept: bool) -> bool {
        if id.is_empty() { return false; }
        let batch = self.batch_active;
        self.batch_active = true;
        let changed = self.review_by_id_checkpointed(kind, id, accept, None);
        self.batch_active = batch;
        changed
    }

    fn review_by_id_checkpointed(&mut self, kind: ReviewKind, id: &str, accept: bool, position: Option<Pos>) -> bool {
        if id.is_empty() && position.is_none() { return false; }
        if kind == ReviewKind::Move {
            if crate::move_revision::validate(&self.doc).is_err() { self.reject_track_edit(TrackEditError::Structure); return false; }
            if !self.doc.blocks.iter().any(|block| block.move_revision.as_ref().is_some_and(|revision| revision.name == id)) { return false; }
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let mut changed = false;
        match kind {
            ReviewKind::Move => {
                let mut retained = Vec::new();
                for mut block in std::mem::take(&mut self.doc.blocks) {
                    if block.move_revision.as_ref().is_some_and(|revision| revision.name == id) {
                        changed = true;
                        if block.move_revision.take().unwrap().source == accept { continue; }
                    }
                    retained.push(block);
                }
                self.doc.blocks = retained;
                if changed { self.block_sel = None; self.cell_sel = None; }
            }
            ReviewKind::Text => for block in self.text_block_ids() {
                if position.is_some_and(|position| position.block != block) { continue; }
                let Some(text) = self.text_of(block).cloned() else { continue };
                let mut out = RichText::default();
                let mut local = false;
                let mut gone = vec![];
                for (range, marks) in text.spans() {
                    let mut marks = marks.clone();
                    let target = marks.tracked.as_ref().is_some_and(|revision| revision.id == id)
                        && position.is_none_or(|position| range.start <= position.offset && position.offset < range.end);
                    if target {
                        let drop = matches!(marks.tracked.as_ref().map(|revision| revision.kind), Some(TrackKind::Del) if accept)
                            || matches!(marks.tracked.as_ref().map(|revision| revision.kind), Some(TrackKind::Ins) if !accept);
                        if drop { changed = true; local = true; gone.push(range); continue; }
                        marks.tracked = None;
                        local = true;
                    }
                    out.push(&text.text[range], marks);
                }
                if local { self.sel = without_ranges(self.sel, block, &gone); if let Some(current) = self.text_mut(block) { *current = out; } changed = true; }
            },
            ReviewKind::RunFormat => for block in self.text_block_ids() {
                if position.is_some_and(|position| position.block != block) { continue; }
                let Some(text) = self.text_of(block).cloned() else { continue };
                let mut out = RichText::default();
                let mut local = false;
                for (range, marks) in text.spans() {
                    let mut marks = marks.clone();
                    if marks.format_revision.as_ref().is_some_and(|r| r.metadata.id == id)
                        && position.is_none_or(|position| range.start <= position.offset && position.offset < range.end)
                    {
                        if !accept {
                            let revision = marks.format_revision.take().unwrap();
                            marks = before_format(&marks, *revision.previous);
                        } else { marks.format_revision = None; }
                        local = true;
                    }
                    out.push(&text.text[range], marks);
                }
                if local { if let Some(current) = self.text_mut(block) { *current = out; } changed = true; }
            },
            ReviewKind::ParagraphFormat => {
                let blocks = self.text_block_ids();
                for block in blocks {
                    if position.is_some_and(|position| position.block != block) { continue; }
                    if let Some(b) = self.block_mut(block)
                        && b.paragraph_format_revision.as_ref().is_some_and(|r| r.metadata.id == id)
                    {
                        if !accept {
                            let previous = b.paragraph_format_revision.as_ref().unwrap().previous.clone();
                            b.align = previous.align;
                            b.bg = previous.bg;
                            b.para = previous.para;
                        }
                        b.paragraph_format_revision = None;
                        changed = true;
                    }
                }
            }
            // Its text may go with it: `review_blocks`.
            ReviewKind::ParagraphMark => {}
            ReviewKind::Section => {
                let owners: Vec<_> = self.doc.blocks.iter().filter(|block| block.section_revision.as_ref().is_some_and(|revision|
                    revision.metadata.id == id && position.is_none_or(|position| position == Pos::new(block.id, 0)))).map(|block| block.id).collect();
                for owner in owners {
                    if let Some(block) = self.block_mut(owner) && let Some(revision) = block.section_revision.take() {
                        if !accept && let BlockKind::Section { setup, raw, .. } = &mut block.kind {
                            *setup = revision.previous;
                            *raw = revision.raw;
                        }
                        changed = true;
                    }
                }
            }
            ReviewKind::TableRow => changed = self.review_table_rows_by_id(id, accept, position),
            ReviewKind::TableColumn => changed = self.review_columns(id, accept),
        }
        if changed { self.fix_selection(); }
        changed
    }

    /// Say why rows that are there can't be settled.
    fn refuse_rows(&mut self, id: &str, position: Option<Pos>) -> bool {
        let mut rows = Vec::new();
        collect_row_locations(&self.doc.blocks, id, position, &mut rows);
        if !rows.is_empty() { self.reject_track_edit(TrackEditError::ReviewTable); }
        false
    }

    fn table_row_review_locations(&self, id: &str, accept: bool, position: Option<Pos>) -> Option<Vec<(BlockId, usize, Tracked)>> {
        let mut locations = Vec::new();
        collect_row_locations(&self.doc.blocks, id, position, &mut locations);
        if locations.is_empty() { return None; }
        let mut removals: HashMap<BlockId, usize> = HashMap::default();
        let mut seen = HashSet::default();
        for (table_id, row, revision) in &locations {
            let table = self.table(*table_id)?;
            // Of a table that is all new, or all deleted: what is left has to be a table that can be kept.
            if table.all_rows_revised().is_some() {
                if seen.insert(*table_id) {
                    let mut left = table.clone();
                    let rows: Vec<_> = locations.iter().filter(|(id, ..)| id == table_id).map(|(_, row, mark)| (*row, (mark.kind == TrackKind::Del) == accept)).collect();
                    if rows.iter().any(|(_, gone)| *gone) && table.cells().any(|(_, _, cell)| cell.rowspan != 1) { return None; }
                    settle_rows(&mut left, rows);
                    let top = self.path(*table_id).is_some_and(|path| path.len() == 1);
                    if left.rows.is_empty() || left.has_row_revisions() && left.all_rows_revised().is_none() && !(top && left.row_revision_shape_valid()) { return None; }
                }
                continue;
            }
            if !rectangular_unmerged_table(table) || !table.row_revision_shape_valid() || *row < table.header_rows || self.path(*table_id).is_none_or(|path| path.len() != 1) { return None; }
            if (revision.kind == TrackKind::Del && accept) || (revision.kind == TrackKind::Ins && !accept) {
                *removals.entry(*table_id).or_default() += 1;
            }
        }
        for (table_id, count) in &removals {
            if self.table(*table_id).is_none_or(|table| table.rows.len() <= *count) { return None; }
        }
        Some(locations)
    }

    fn review_table_rows_by_id(&mut self, id: &str, accept: bool, position: Option<Pos>) -> bool {
        let Some(locations) = self.table_row_review_locations(id, accept, position) else { return false };
        let selection_table = self.cell_sel.map(|selection| selection.table)
            .or_else(|| self.cell_of(self.sel.head.block).map(|(table, _, _)| table));
        let mut grouped: HashMap<BlockId, Vec<(usize, Tracked)>> = HashMap::default();
        for (table, row, revision) in locations { grouped.entry(table).or_default().push((row, revision)); }
        let mut grouped: Vec<_> = grouped.into_iter().collect();
        grouped.sort_by_key(|(table, _)| std::cmp::Reverse(self.path(*table).map_or(0, |path| path.len())));
        let mut removed_tables = HashSet::default();
        let mut first_removed = HashMap::default();
        for (table_id, rows) in grouped {
            let Some(block) = self.block_mut(table_id) else { return false };
            let BlockKind::Table(table) = &mut block.kind else { return false };
            let rows: Vec<_> = rows.into_iter().map(|(row, revision)| (row, (revision.kind == TrackKind::Del) == accept)).collect();
            if let Some(first) = rows.iter().filter(|(_, gone)| *gone).map(|(row, _)| *row).min() { removed_tables.insert(table_id); first_removed.insert(table_id, first); }
            settle_rows(table, rows);
        }
        if let Some(table_id) = selection_table.filter(|table| removed_tables.contains(table)) {
            self.cell_sel = None;
            if let Some(table) = self.table(table_id) {
                let row = first_removed.get(&table_id).copied().unwrap_or(0).min(table.rows.len().saturating_sub(1));
                if let Some(position) = row_review_position(table, row) { self.sel = Selection::caret(position); }
            }
        } else if !removed_tables.is_empty() && self.cell_sel.is_some_and(|selection| removed_tables.contains(&selection.table)) {
            self.cell_sel = None;
        }
        if self.cell_sel.is_some_and(|selection| self.table(selection.table).is_none()) { self.cell_sel = None; }
        true
    }

    /// Any tracked change left in the doc (toolbar badge / accept-all state).
    pub fn has_tracked(&self) -> bool {
        self.text_block_ids().iter().any(|id| {
            self.text_of(*id).is_some_and(|t| t.spans().any(|(_, m)| m.tracked.is_some() || m.format_revision.is_some()))
                || self.block(*id).is_some_and(|b| b.paragraph_mark.is_some() || b.paragraph_format_revision.is_some() || b.section_revision.is_some())
        }) || blocks_have_row_revisions(&self.doc.blocks) || crate::move_revision::present(&self.doc)
    }

    /// task-34: accept/reject the tracked spans inside `from..=to` (selection
    /// range). `from` and `to` are unordered — document order is decided from
    /// the unit list. Returns how many blocks had spans rewritten.
    pub fn review_range(&mut self, from: Pos, to: Pos, accept: bool) -> usize {
        if blocks_have_row_revisions(&self.doc.blocks) { self.checkpoint_table_rows(); } else { self.checkpoint(EditKind::Other); }
        self.break_coalescing();
        let saved_batch = self.batch_active;
        self.batch_active = true;
        let saved = self.sel;
        self.sel = Selection { anchor: from, head: to };
        let (range_start, range_end) = self.ordered();
        let units = self.units();
        let start_len = self.len_of(range_start.block);
        let end_len = self.len_of(range_end.block);
        // Select All uses the first and last body text positions, including blank endpoints.
        let mut body = units.iter().filter(|unit| unit.text && unit.id != TITLE);
        let whole_body = range_start.offset == 0 && range_end.offset == end_len
            && body.next().is_some_and(|unit| unit.id == range_start.block)
            && body.next_back().is_some_and(|unit| unit.id == range_end.block);
        let (mut n, mut left) = (0, vec![]);
        // The end of the last paragraph goes with it when it is new, or deleted, throughout.
        let ends = self.text_block_ids().into_iter().filter(|id| {
            let Some(range) = self.range_in(*id, &units).filter(|_| range_start != range_end) else { return false };
            self.block(*id).is_some_and(|b| b.paragraph_mark.as_ref().is_some_and(|mark| *id != range_end.block || !b.kind.has_text()
                || range == (0..b.text.len()) && !range.is_empty() && b.text.runs.iter().all(|r| r.marks.tracked.as_ref().is_some_and(|t| t.kind == mark.kind))))
        }).collect();
        for id in self.text_block_ids() {
            let Some(sel_r) = self.range_in(id, &units) else { continue };
            let Some(t) = self.text_of(id).cloned() else { continue };
            let mut out = RichText::default();
            let mut changed = false;
            let mut gone = vec![];
            for (r, m) in t.spans() {
                let hits = r.start < sel_r.end && sel_r.start < r.end;
                let seg = &t.text[r.clone()];
                let tracked = m.tracked.as_ref();
                if hits && tracked.is_some_and(|r| (r.kind == TrackKind::Del && accept) || (r.kind == TrackKind::Ins && !accept)) {
                    changed = true;
                    gone.push(r);
                    continue;
                }
                let mut marks = m.clone();
                if hits && tracked.is_some() { marks.tracked = None; changed = true; }
                if hits && let Some(revision) = marks.format_revision.take() {
                    if !accept {
                        let mut previous = *revision.previous;
                        previous.tracked = marks.tracked.clone();
                        previous.comment = marks.comment.clone();
                        previous.inline = marks.inline.clone();
                        previous.link = marks.link.clone();
                        marks = previous;
                    }
                    changed = true;
                }
                out.push(seg, marks);
            }
            if changed {
                n += 1;
                left.push((id, gone));
                if let Some(t) = self.text_mut(id) {
                    *t = out;
                }
            }
        }
        let mut structural: Vec<_> = self.text_block_ids().into_iter().filter_map(|id| {
            self.range_in(id, &units)?;
            let block = self.block(id)?;
            if block.section_revision.is_none() && (range_start == range_end || (id == range_end.block && range_end.offset == 0)) { return None; }
            let mut revisions = vec![];
            if let Some(revision) = &block.paragraph_format_revision { revisions.push(ReviewTarget { position: Pos::new(id, 0), kind: ReviewKind::ParagraphFormat, id: revision.metadata.id.clone() }); }
            if let Some(revision) = &block.section_revision { revisions.push(ReviewTarget { position: Pos::new(id, 0), kind: ReviewKind::Section, id: revision.metadata.id.clone() }); }
            if let Some(revision) = &block.move_revision { revisions.push(ReviewTarget { position: Pos::new(id, 0), kind: ReviewKind::Move, id: revision.name.clone() }); }
            Some(revisions)
        }).flatten().collect();
        if let Some(start) = self.unit_index(&units, range_start.block)
            && let Some(end) = self.unit_index(&units, range_end.block)
            && let Some(selected) = units.get(start..=end)
        {
            let crosses_blank_row = start_len == 0 && range_start.offset == 0
                && self.row_review_target_at(range_start.block).is_some_and(|row| {
                    row.position == range_start && selected.get(1).is_some_and(|next| {
                        self.row_review_target_at(next.id).is_none_or(|other| other.position != row.position)
                    })
                });
            let mut seen = HashSet::default();
            structural.extend(selected.iter()
                .filter(|unit| unit.scope.is_some() && (start == end || !unit.text
                    || (unit.id != range_start.block || whole_body || crosses_blank_row || range_start.offset < start_len)
                        && (unit.id != range_end.block || whole_body || range_end.offset > 0)))
                .filter_map(|unit| self.row_review_target_at(unit.id))
                .filter(|target| seen.insert(target.position.block)));
        }
        let mut column_targets = Vec::new();
        super::column_ops::targets(&self.doc.blocks, &mut column_targets);
        let mut column_groups = HashSet::default();
        structural.extend(column_targets.into_iter().filter(|target| {
            self.range_in(target.position.block, &units).is_some() && column_groups.insert(target.id.clone())
        }));
        // Whole tables and the ends of paragraphs: only those selected, whatever else is of their insertion.
        let mut pick = super::revise::Pick { ends, ..Default::default() };
        structural.retain(|target| {
            let whole = if target.kind == ReviewKind::TableRow { self.whole_tables(&target.id, Some(target.position)) } else { Default::default() };
            let keep = whole.is_empty();
            pick.tables.extend(whole);
            keep
        });
        pick.tables.extend(self.take_tables(&mut structural));
        structural.sort_by_key(|target| target.kind != ReviewKind::ParagraphFormat);
        for target in structural { if self.review_target(&target, accept) { n += 1; } }
        let sel = if saved == (Selection { anchor: from, head: to }) { self.sel } else { saved };
        self.sel = left.iter().fold(sel, |sel, (id, gone)| without_ranges(sel, *id, gone));
        let count = pick.tables.len() + pick.ends.len();
        if self.review_pick(&pick, accept) { n += count; }
        self.batch_active = saved_batch;
        if n > 0 {
            self.fix_selection();
            if self.cell_sel.is_none() {
                let units = self.units();
                let scope = |id| units.iter().find(|unit| unit.id == id).map(|unit| unit.scope);
                if scope(self.sel.anchor.block) != scope(self.sel.head.block) {
                    self.sel = Selection::caret(self.sel.head);
                    self.fix_selection();
                }
            }
        }
        n
    }

    /// task-34: the next (or previous) tracked-change start after `p`, in
    /// document order, wrapping at both ends. Returns the Pos the caret
    /// should land on (the start of the span).
    pub fn next_tracked(&self, p: Pos, forward: bool) -> Option<Pos> {
        self.next_review(p, None, forward).map(|target| target.position)
    }

    pub fn next_review(&self, p: Pos, current: Option<&ReviewTarget>, forward: bool) -> Option<ReviewTarget> {
        let ids = self.text_block_ids();
        let mut out = vec![];
        let mut add = |position: Pos, kind: ReviewKind, id: &str| out.push(ReviewTarget { position, kind, id: id.to_string() });
        let within = super::revise::within_rows(&self.doc.blocks);
        for id in &ids {
            let with_row = |t: &Tracked| within.get(id).is_some_and(|mark| super::revise::same_change(mark, t));
            if let Some(t) = self.text_of(*id) {
                for (r, m) in t.spans() {
                    if let Some(revision) = m.tracked.as_ref().filter(|t| !with_row(t)) { add(Pos::new(*id, r.start), ReviewKind::Text, &revision.id); }
                    if let Some(revision) = &m.format_revision { add(Pos::new(*id, r.start), ReviewKind::RunFormat, &revision.metadata.id); }
                }
                if let Some(revision) = self.block(*id).and_then(|b| b.paragraph_format_revision.as_ref()) {
                    add(Pos::new(*id, 0), ReviewKind::ParagraphFormat, &revision.metadata.id);
                }
            }
            if let Some(revision) = self.block(*id).and_then(|b| b.paragraph_mark.as_ref()).filter(|t| !with_row(t)) {
                add(Pos::new(*id, 0), ReviewKind::ParagraphMark, &revision.id);
            }
            if let Some(revision) = self.block(*id).and_then(|b| b.section_revision.as_ref()) {
                add(Pos::new(*id, 0), ReviewKind::Section, &revision.metadata.id);
            }
            if let Some(revision) = self.block(*id).and_then(|b| b.move_revision.as_ref()) { add(Pos::new(*id, 0), ReviewKind::Move, &revision.name); }
        }
        let mut row_targets = Vec::new();
        collect_row_targets(&self.doc.blocks, None, None, &mut row_targets);
        for target in row_targets { add(target.position, target.kind, &target.id); }
        let positions: HashMap<_, _> = self.units().into_iter().enumerate().map(|(index, unit)| (unit.id, index)).collect();
        out.sort_by_key(|target| (positions.get(&target.position.block).copied().unwrap_or(usize::MAX), target.position.offset));
        // An insertion or a deletion made up of text, paragraphs and tables is one stop.
        let joint = super::revise::joint_changes(&self.doc.blocks);
        let mut seen = HashSet::default();
        out.retain(|target| {
            let kind = if matches!(target.kind, ReviewKind::Text | ReviewKind::ParagraphMark | ReviewKind::TableRow) && joint.contains_key(&target.id) { ReviewKind::Text } else { target.kind };
            seen.insert((kind, target.id.clone(), if target.id.is_empty() { target.position } else { Pos::new(BlockId(0), 0) }))
        });
        if out.is_empty() {
            return None;
        }
        if let Some(current_index) = current.and_then(|target| out.iter().position(|candidate| candidate == target)) {
            let next = if forward { (current_index + 1) % out.len() } else { (current_index + out.len() - 1) % out.len() };
            return Some(out[next].clone());
        }
        let pi = positions.get(&p.block).copied().unwrap_or(0);
        let pos_key = |target: &ReviewTarget| (positions.get(&target.position.block).copied().unwrap_or(usize::MAX), target.position.offset);
        let at = (pi, p.offset);
        let next = if forward {
            out.iter().position(|target| pos_key(target) >= at).unwrap_or(0)
        } else {
            out.iter().rposition(|target| pos_key(target) <= at).unwrap_or(out.len() - 1)
        };
        Some(out[next].clone())
    }

    // ---------- 分节符 ----------

    /// Insert a 分节符 (next-page Section break) at the caret and land the
    /// caret in a fresh paragraph after it. The new section inherits the
    /// document page setup when `doc_page` is given.
    pub fn insert_section_break(&mut self, setup: crate::page::PageSetup) -> Option<BlockId> {
        if self.guard_pending_moves() { return None; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Structure); return None; }
        // Top-level only — docx sections don't nest in cells or containers.
        if self.path(self.sel.head.block).is_none_or(|p| p.len() != 1) {
            return None;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let p = self.delete_selection_inner();
        let sec = Block::new(BlockKind::Section { setup: Box::new(setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let sec_id = sec.id;
        let next = Block::text("");
        let next_id = next.id;
        self.insert_after(p.block, sec);
        self.insert_after(sec_id, next);
        self.sel = Selection::caret(Pos::new(next_id, 0));
        Some(next_id)
    }

    /// 插入文本框 (task-35): an atomic TextBox block after the caret's
    /// block; a fresh empty paragraph follows so there's somewhere to type.
    /// Returns the text box's BlockId.
    pub fn insert_textbox(&mut self, t: crate::model::TextBox) -> Option<BlockId> {
        if self.guard_pending_moves() { return None; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return None; }
        // Top-level only (like Section) — a box inside a cell/container's
        // paragraph would nest under <p> and lose its block identity.
        let at = self.sel.head.block;
        if at == TITLE || self.path(at).is_none_or(|p| p.len() != 1) {
            return None;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let p = self.delete_selection_inner();
        let tb = Block::new(BlockKind::TextBox(t), RichText::default());
        let id = tb.id;
        let next = Block::text("");
        let next_id = next.id;
        self.insert_after(p.block, tb);
        self.insert_after(id, next);
        self.sel = Selection::caret(Pos::new(next_id, 0));
        Some(id)
    }

    /// 插入 › 图表: an atomic chart after the caret's block (top level, like
    /// a text box), with a fresh paragraph after it. Returns the chart id.
    pub fn insert_chart(&mut self, c: crate::model::ChartBlock) -> Option<BlockId> {
        if self.guard_pending_moves() { return None; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return None; }
        let at = self.sel.head.block;
        if at == TITLE || self.path(at).is_none_or(|p| p.len() != 1) || c.chart.validate().is_err() { return None; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let p = self.delete_selection_inner();
        let b = Block::new(BlockKind::Chart(Box::new(c)), RichText::default());
        let (id, next) = (b.id, Block::text(""));
        let next_id = next.id;
        self.insert_after(p.block, b);
        self.insert_after(id, next);
        self.sel = Selection::caret(Pos::new(next_id, 0));
        Some(id)
    }

    pub fn chart(&self, id: BlockId) -> Option<crate::model::ChartBlock> {
        match &self.block(id)?.kind { BlockKind::Chart(c) => Some((**c).clone()), _ => None }
    }

    /// 图表 › 编辑数据 / 更改类型 / 大小: replace the chart (validated by the
    /// shared model). `false` = unchanged or invalid.
    pub fn set_chart(&mut self, id: BlockId, mut c: crate::model::ChartBlock) -> bool {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return false; }
        c.w = c.w.clamp(40., 2000.); c.h = c.h.clamp(40., 2000.);
        if c.chart.validate().is_err() || self.chart(id).is_none_or(|old| old == c) { return false; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(b) = self.block_mut(id) && let BlockKind::Chart(x) = &mut b.kind { **x = c; return true; }
        false
    }

    /// The TextBox's geometry (for the edit dialog).
    pub fn textbox(&self, id: BlockId) -> Option<crate::model::TextBox> {
        match &self.block(id)?.kind {
            BlockKind::TextBox(t) => Some(t.clone()),
            _ => None,
        }
    }

    /// 形状格式: replace a shape's geometry (preset, fill, outline, size,
    /// wrap, offset), keeping its body and WordArt. `false` = unchanged.
    pub fn set_textbox(&mut self, id: BlockId, mut t: crate::model::TextBox) -> bool {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        let Some(old) = self.textbox(id) else { return false };
        t.word_art = old.word_art.clone();
        t.w = t.w.map(|v| v.clamp(4., 2000.)); t.h = t.h.map(|v| v.clamp(4., 2000.)); t.stroke_w = t.stroke_w.clamp(0., 50.);
        t.pos = (t.pos.0.clamp(-2000., 2000.), t.pos.1.clamp(-2000., 2000.));
        if old == t { return false; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(b) = self.block_mut(id) && let BlockKind::TextBox(x) = &mut b.kind { *x = t; return true; }
        false
    }

    pub fn set_word_art(&mut self, id: BlockId, mut art: WordArt) -> bool {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        let Some(textbox)=self.textbox(id) else {return false};
        let old=textbox.word_art;
        if old.as_ref().is_some_and(|old|old==&art) {return false;}
        if old.as_ref().is_none_or(|old|old.fill!=art.fill || old.outline!=art.outline || old.outline_width!=art.outline_width || old.shadow!=art.shadow || old.font_size!=art.font_size || old.gradient!=art.gradient || old.glow!=art.glow || old.reflection!=art.reflection) {art.style_present=true;}
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(b) = self.block_mut(id)
            && let BlockKind::TextBox(t) = &mut b.kind
        {
            t.word_art = Some(art);
            return true;
        }
        false
    }

    /// Edit a TextBox's body (dialog): replaces its `text` with plain text.
    pub fn set_textbox_body(&mut self, id: BlockId, body: &str) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return; }
        if !matches!(self.block(id).map(|b| &b.kind), Some(BlockKind::TextBox(_))) || self.block(id).is_some_and(|b| b.text.plain_text() == body) {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(b) = self.block_mut(id).map(|b| &mut **b)
            && let BlockKind::TextBox(t) = &mut b.kind
        {
            let source=b.text.clone();
            let effect_runs:Vec<_>=source.spans().map(|(range,marks)|(source.text[range].chars().count(),marks.word_art_effect_xml.clone())).collect();
            let has_effects=effect_runs.iter().any(|(_,effects)|effects.is_some());
            let mut text=RichText::plain(body);
            let mut empty_effects=Vec::new();
            if has_effects {
                // Proportional boundaries keep effect runs ordered as replacement text changes length.
                let offsets:Vec<_>=body.char_indices().map(|(index,_)|index).chain(std::iter::once(body.len())).collect();
                let new_len=offsets.len().saturating_sub(1);
                let old_len:usize=effect_runs.iter().map(|(len,_)|len).sum();
                if new_len==0 {
                    for (_,effects) in &effect_runs {
                        if let Some(effects)=effects && !effects.is_empty() {empty_effects.push(format!("<w:rPr>{}</w:rPr>",effects.join("")));}
                    }
                } else if old_len>0 {
                    text=RichText::default();
                    let mut old_end=0usize;let mut new_start=0usize;
                    for (index,(run_len,effects)) in effect_runs.iter().enumerate() {
                        old_end+=run_len;
                        let new_end=if index+1==effect_runs.len(){new_len}else{old_end.saturating_mul(new_len).checked_div(old_len).unwrap_or_default()};
                        if new_end>new_start {
                            let start=offsets[new_start];let end=offsets[new_end];
                            text.push(&body[start..end],crate::model::Marks {word_art_effect_xml:effects.clone(),..Default::default()});
                        } else if let Some(effects)=effects && !effects.is_empty() {
                            empty_effects.push(format!("<w:rPr>{}</w:rPr>",effects.join("")));
                        }
                        new_start=new_end;
                    }
                }
            }
            if !empty_effects.is_empty() {
                let art=t.word_art.get_or_insert_with(||WordArt {style_present:false,..Default::default()});
                for raw in empty_effects {if !art.opaque_empty_effect_runs.contains(&raw){art.opaque_empty_effect_runs.push(raw);}}
            }
            b.text=text;
        }
    }

    /// The Section block's setup (for the 页面设置 dialog).
    pub fn section_setup(&self, id: BlockId) -> Option<crate::page::PageSetup> {
        match &self.block(id)?.kind {
            BlockKind::Section { setup, .. } => Some((**setup).clone()),
            _ => None,
        }
    }

    /// Edit a Section block's page setup; clears the preserved raw sectPr
    /// so the export regenerates it from `setup`.
    pub fn set_section_page(&mut self, id: BlockId, setup: PageSetup) -> bool {
        if self.guard_pending_moves() { return false; }
        if setup.validate_paper_size().is_err() {
            self.track_error = Some(TrackEditError::InvalidPageSetup);
            return false;
        }
        let Some(current) = self.section_setup(id) else { return false };
        if current == setup { return false; }
        let block = self.block(id).unwrap();
        let BlockKind::Section { raw, source_hf_refs, .. } = &block.kind else { return false };
        let mut revision = block.section_revision.clone();
        if self.doc.tracking.enabled {
            if self.path(id).is_none_or(|path| path.len() != 1) || !crate::docx::section_prior_supported(&current, raw)
                || !crate::docx::section_setup_supported(&setup)
                || !crate::docx::section_revision_same_stories(&current, &setup)
                || source_hf_refs.as_ref().is_some_and(|refs| refs.iter().any(Option::is_some))
                || revision.as_ref().is_some_and(|revision| revision.metadata.author != self.doc.tracking.author)
            { self.reject_track_edit(TrackEditError::Formatting); return false; }
            if revision.is_none() {
                let previous_raw = raw.clone();
                let Some(id) = self.allocate_track_id() else { self.reject_track_edit(TrackEditError::IdExhausted); return false };
                let metadata = self.track_metadata(TrackKind::Ins, id);
                revision = Some(SectionRevision { metadata: RevisionMetadata { id: metadata.id, author: metadata.author, date: metadata.date }, previous: Box::new(current), raw: previous_raw });
            }
        } else if revision.is_some() { self.reject_track_edit(TrackEditError::Formatting); return false; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let block = self.block_mut(id).unwrap();
        let BlockKind::Section { setup: current, raw, .. } = &mut block.kind else { unreachable!() };
        if revision.as_ref().is_some_and(|revision| *revision.previous == setup) {
            *raw = revision.take().unwrap().raw;
        } else { raw.clear(); }
        **current = setup;
        block.section_revision = revision;
        true
    }

    /// Set an Image block's text wrap (None = 嵌入型 inline).
    pub fn set_image_wrap(&mut self, id: BlockId, wrap: Option<crate::model::ImageWrap>) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return; }
        if !matches!(self.block(id).map(|b| &b.kind), Some(BlockKind::Image { .. })) || self.image_wrap(id) == wrap {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(b) = self.block_mut(id)
            && let BlockKind::Image { wrap: w, .. } = &mut b.kind
        {
            *w = wrap;
        }
    }

    /// The image's wrap kind, for the 环绕 menu's checkmark.
    pub fn image_wrap(&self, id: BlockId) -> Option<crate::model::ImageWrap> {
        if let BlockKind::Image { wrap, .. } = &self.block(id)?.kind { *wrap } else { None }
    }

    fn insert_object(&mut self, kind: InlineKind) -> Option<Pos> {
        if self.guard_pending_moves() { return None; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return None; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let p = self.delete_selection_inner();
        if self.is_code(p.block) || p.block == TITLE {
            return None;
        }
        let mut marks = self.text_of(p.block)?.marks_at(p.offset);
        marks.inline = Some(crate::docxml::to_inline(kind));
        let t = self.text_mut(p.block)?;
        let mut ins = RichText::default();
        ins.push(EQUATION, marks);
        t.replace(p.offset..p.offset, &ins);
        self.sel = Selection::caret(Pos::new(p.block, p.offset + EQUATION.len()));
        Some(p)
    }

    /// The inline object at `p`.
    pub fn object_at(&self, p: Pos) -> Option<&Inline> {
        let t = self.text_of(p.block)?;
        let (_, m) = t.spans().find(|(r, _)| r.start <= p.offset && p.offset < r.end)?;
        m.inline.as_ref()
    }

    /// Replace the object at `p` with one of `kind` (one undo step, except
    /// that an equation's live edits coalesce).
    fn set_object(&mut self, p: Pos, kind: InlineKind) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return; }
        let obj = crate::docxml::to_inline(kind);
        if self.object_at(p).is_none_or(|old| old.kind == obj.kind) {
            return;
        }
        let keep = self.sel;
        self.sel = Selection::caret(p);
        if matches!(obj.kind, InlineKind::Equation(_)) {
            self.checkpoint(EditKind::Equation);
        } else {
            self.checkpoint(EditKind::Other);
            self.break_coalescing();
        }
        self.sel = keep;
        if let Some(t) = self.text_mut(p.block) {
            t.update_marks(p.offset..p.offset + EQUATION.len(), |m| m.inline = Some(obj.clone()));
        }
    }

    pub fn doc_link_at(&self, p: Pos) -> Option<InlineDocLink> {
        self.object_at(p)?.doc_link().cloned()
    }

    /// The LaTeX source of the equation at `p`.
    pub fn equation_source(&self, p: Pos) -> Option<String> {
        self.object_at(p)?.equation().map(str::to_string)
    }

    /// Replace the source of the equation at `p` (its editor's live updates
    /// coalesce into one undo step).
    pub fn set_equation_source(&mut self, p: Pos, src: &str) {
        if self.equation_source(p).is_some() {
            self.set_object(p, InlineKind::Equation(src.to_string()));
        }
    }

    /// The 按钮 at `p`.
    pub fn button_at(&self, p: Pos) -> Option<InlineButton> {
        self.object_at(p)?.button().cloned()
    }

    /// Replace the 按钮 at `p` (one undo step).
    pub fn set_button(&mut self, p: Pos, b: &InlineButton) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return; }
        if self.button_at(p).is_some() {
            self.set_object(p, InlineKind::Button(b.clone()));
        }
    }

    /// The 日期提醒 at `p`.
    pub fn reminder_at(&self, p: Pos) -> Option<InlineReminder> {
        self.object_at(p)?.reminder().copied()
    }

    /// Replace the 日期提醒 at `p` (one undo step).
    pub fn set_reminder(&mut self, p: Pos, r: &InlineReminder) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return; }
        if self.reminder_at(p).is_some() {
            self.set_object(p, InlineKind::Reminder(*r));
        }
    }

    /// The inline attachment (文本视图) at `p`.
    pub fn file_at(&self, p: Pos) -> Option<FileBlock> {
        self.object_at(p)?.file().cloned()
    }

    /// 卡片视图 / 预览视图 of an attachment block.
    pub fn set_file_view(&mut self, id: BlockId, view: crate::model::FileView) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return; }
        if !matches!(self.kind_of(id), Some(BlockKind::File(f)) if f.view != view) {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(BlockKind::File(f)) = self.block_mut(id).map(|b| &mut b.kind) {
            f.view = view;
        }
    }

    /// 文本视图: the block becomes a paragraph holding the attachment
    /// inline (same alignment); the caret lands after it.
    pub fn file_to_inline(&mut self, id: BlockId) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return; }
        let Some(BlockKind::File(f)) = self.kind_of(id).cloned() else { return };
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let Some(b) = self.block_mut(id) else { return };
        let mut marks = crate::model::Marks::default();
        marks.inline = Some(crate::docxml::to_inline(InlineKind::File(f)));
        let mut t = RichText::default();
        t.push(EQUATION, marks);
        b.kind = BlockKind::Text;
        b.text = t;
        self.block_sel = None;
        self.sel = Selection::caret(Pos::new(id, EQUATION.len()));
    }

    /// 卡片视图 / 预览视图 of an inline attachment: it moves out of its
    /// paragraph into a block right after it (taking the paragraph's place
    /// when nothing else is left in it).
    pub fn inline_to_file(&mut self, p: Pos, view: crate::model::FileView) -> Option<BlockId> {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Object); return None; }
        let mut f = self.file_at(p)?;
        f.view = view;
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let t = self.text_mut(p.block)?;
        t.replace(p.offset..p.offset + EQUATION.len(), &RichText::default());
        let b = self.block(p.block)?;
        let empty = matches!(b.kind, BlockKind::Text) && b.text.is_empty() && b.children.is_empty();
        let id = if empty {
            let b = self.block_mut(p.block)?;
            b.kind = BlockKind::File(f);
            b.id
        } else {
            let nb = Block::new(BlockKind::File(f), RichText::default());
            let id = nb.id;
            self.insert_after(p.block, nb);
            id
        };
        self.block_sel = None;
        self.sel = Selection::caret(Pos::new(id, 0));
        Some(id)
    }

    /// Insert `blocks` in a row like `insert_block` (one undo step); the
    /// last one's id.
    pub fn insert_blocks(&mut self, blocks: Vec<Block>) -> Option<BlockId> {
        if self.guard_pending_moves() || crate::move_revision::blocks_present(&blocks) { self.reject_track_edit(TrackEditError::Structure); return None; }
        if blocks_have_section_revisions(&blocks) { self.reject_track_edit(TrackEditError::Structure); return None; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Structure); return None; }
        let mut it = blocks.into_iter();
        let mut last = self.insert_block(it.next()?);
        for b in it {
            let id = b.id;
            self.insert_after(last, b);
            last = id;
        }
        Some(last)
    }

    pub fn is_code(&self, id: BlockId) -> bool {
        self.block(id).is_some_and(|b| matches!(b.kind, BlockKind::Code { .. }))
    }

    pub fn kind_of(&self, id: BlockId) -> Option<&BlockKind> {
        self.block(id).map(|b| &b.kind)
    }

    /// Enter.
    pub fn enter(&mut self) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled {
            self.tracked_enter();
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let p = self.delete_selection_inner();
        if p.block == TITLE {
            // Enter in the title moves into the body, splitting the title text.
            let tail = self.doc.title.split_off(p.offset);
            let first = self.doc.blocks.first().map(|b| b.id);
            let first_empty = self.doc.blocks.first().is_some_and(|b| matches!(b.kind, BlockKind::Text) && b.text.is_empty() && b.children.is_empty());
            if tail.is_empty() && first_empty {
                self.sel = Selection::caret(Pos::new(first.unwrap(), 0));
            } else {
                let b = Block::new(BlockKind::Text, tail);
                let id = b.id;
                self.doc.blocks.insert(0, b);
                self.sel = Selection::caret(Pos::new(id, 0));
            }
            return;
        }
        let Some(block) = self.block(p.block).cloned() else {
            // Atomic: add a paragraph after it.
            let b = Block::text("");
            let id = b.id;
            self.insert_after(p.block, b);
            self.sel = Selection::caret(Pos::new(id, 0));
            return;
        };
        if !block.kind.has_text() {
            let b = Block::text("");
            let id = b.id;
            self.insert_after(p.block, b);
            self.sel = Selection::caret(Pos::new(id, 0));
            return;
        }
        if let BlockKind::Code { .. } = block.kind {
            // The new line keeps the current line's indentation.
            let before = &block.text.text[..p.offset];
            let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
            let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            let ins = format!("\n{indent}");
            self.text_mut(p.block).unwrap().insert_plain(p.offset, &ins, Marks::default());
            self.sel = Selection::caret(Pos::new(p.block, p.offset + ins.len()));
            return;
        }
        let empty = block.text.is_empty();
        // Empty list item / todo: outdent if nested, otherwise turn into text.
        if empty && block.kind.is_list() {
            if self.parent_is_text_block(p.block) {
                self.outdent_one(p.block);
            } else {
                self.block_mut(p.block).unwrap().kind = BlockKind::Text;
            }
            self.sel = Selection::caret(Pos::new(p.block, 0));
            return;
        }
        // Empty last paragraph inside a quote/callout exits the container.
        if empty && matches!(block.kind, BlockKind::Text) && block.children.is_empty() {
            if let Some(parent) = self.parent_of(p.block).cloned()
                && matches!(parent.kind, BlockKind::Quote | BlockKind::Callout { .. })
                && parent.children.last().map(|c| c.id) == Some(p.block)
                && parent.children.len() > 1
            {
                let b = self.remove_subtree(p.block).unwrap();
                self.insert_after(parent.id, b);
                self.sel = Selection::caret(Pos::new(p.block, 0));
                return;
            }
            if self.parent_is_text_block(p.block) {
                self.outdent_one(p.block);
                self.sel = Selection::caret(Pos::new(p.block, 0));
                return;
            }
        }
        let new_kind = match &block.kind {
            // Below a folded heading's section a paragraph would still be in
            // it, hidden; a heading of the same level ends the section.
            BlockKind::Heading { level, .. } if block.folded => BlockKind::Heading { level: *level, seq_auto: false },
            BlockKind::Heading { .. } => BlockKind::Text,
            BlockKind::Ordered { .. } => BlockKind::Ordered { seq: None },
            BlockKind::Todo { .. } => BlockKind::Todo { done: false },
            k => k.clone(),
        };
        if p.offset == 0 && !empty {
            // Caret at start: push an empty block of the same kind above.
            let kind = match &block.kind {
                BlockKind::Heading { .. } => BlockKind::Text,
                _ => new_kind,
            };
            let mut nb = Block::new(kind, RichText::default());
            nb.align = block.align;
            self.insert_before(p.block, nb);
            self.sel = Selection::caret(Pos::new(p.block, 0));
            return;
        }
        let mut typing=self.pending_marks.take().unwrap_or_else(||block.text.marks_at(p.offset));typing.inline=None;typing.link=None;typing.code=false;
        let tail = self.text_mut(p.block).unwrap().split_off(p.offset);
        if tail.is_empty() {self.pending_marks=Some(typing);}
        let mut nb = Block::new(
            if tail.is_empty() { new_kind } else { block.kind.clone().reset_for_split() },
            tail,
        );
        // Text below an equation 独立成行 doesn't stand in the middle with it.
        nb.align = if block.is_display_equation() { Align::Left } else { block.align };
        if !nb.text.is_empty() {
            nb.bg = block.bg.clone();
        }
        // 样式 / 边框 / 制表位 continue on the new paragraph (not 首字下沉).
        if matches!(nb.kind, BlockKind::Text) { nb.ext = block.ext.as_ref().and_then(|e| e.for_split()); }
        let nid = nb.id;
        let has_kids = !block.children.is_empty() && !block.folded;
        if !has_kids && block.paragraph_mark.is_some() { nb.paragraph_mark = self.block_mut(p.block).and_then(|b| b.paragraph_mark.take()); }
        if has_kids {
            // New item becomes the first child, like an outliner.
            self.block_mut(p.block).unwrap().children.insert(0, nb);
        } else {
            // A folded heading keeps its section: the new block goes below it.
            let after = self.fold_end(p.block);
            self.insert_after(after, nb);
        }
        self.sel = Selection::caret(Pos::new(nid, 0));
    }

    pub(super) fn next_paragraph_sibling(&self, id: BlockId) -> Option<BlockId> {
        self.path(id).and_then(|path| siblings_at(&self.doc.blocks, &path).and_then(|(siblings, index)| siblings.get(index + 1).map(|block| block.id)))
    }

    fn previous_sibling_has_paragraph_mark(&self, id: BlockId) -> bool {
        self.path(id).and_then(|path| siblings_at(&self.doc.blocks, &path).map(|(siblings, index)| {
            index > 0 && siblings[index - 1].paragraph_mark.is_some()
        })).unwrap_or(false)
    }

    pub(super) fn parent_is_text_block(&self, id: BlockId) -> bool {
        self.parent_of(id).is_some_and(|p| p.kind.has_text())
    }

    /// Backspace.
    pub fn backspace(&mut self) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled {
            if !self.sel.is_collapsed() {
                self.delete_selection();
                return;
            }
            let p = self.sel.head;
            if p.block == TITLE {
                self.reject_track_edit(TrackEditError::Structure);
                return;
            }
            let Some(text) = self.text_of(p.block).cloned() else {
                self.tracked_delete(Area::Blocks(vec![p.block]), EditKind::Other);
                return;
            };
            let mut start = p.offset.min(text.len());
            while start > 0 {
                start = prev_grapheme(&text.text, start);
                if marks_at_char(&text, start).tracked.is_some_and(|t| t.kind == TrackKind::Del) {
                    continue;
                }
                self.tracked_replace_range(p.block, start..p.offset, "", EditKind::Delete);
                return;
            }
            if self.tracked_degrade(p.block) { return; }
            let units = self.units();
            if let Some(i) = self.unit_index(&units, p.block).filter(|i| *i > 0)
                && units[i - 1].scope == units[i].scope
                && self.tracked_join(units[i - 1].id, p.block, false)
            { return; }
            self.tracked_boundary(p.block, false);
            return;
        }
        if !self.sel.is_collapsed() {
            self.checkpoint(EditKind::Delete);
            self.delete_selection_inner();
            return;
        }
        let p = self.sel.head;
        if p.offset > 0 {
            self.checkpoint(EditKind::Delete);
            let t = self.text_mut(p.block).unwrap();
            let start = prev_grapheme(&t.text, p.offset);
            t.replace(start..p.offset, &RichText::default());
            self.sel = Selection::caret(Pos::new(p.block, start));
            return;
        }
        if p.block == TITLE {
            return;
        }
        let Some(block) = self.block(p.block).cloned() else {
            self.checkpoint(EditKind::Other);
            self.delete_atomic(p.block);
            return;
        };
        if !block.kind.has_text() {
            self.checkpoint(EditKind::Other);
            self.delete_atomic(p.block);
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        match block.kind {
            BlockKind::Text => {}
            BlockKind::Code { .. } => {
                if block.text.is_empty() {
                    self.block_mut(p.block).unwrap().kind = BlockKind::Text;
                }
                return;
            }
            _ => {
                // Non-text block at offset 0 first degrades to a paragraph.
                let b = self.block_mut(p.block).unwrap();
                b.kind = BlockKind::Text;
                return;
            }
        }
        // Indented paragraph: outdent.
        if self.parent_is_text_block(p.block) {
            self.outdent_one(p.block);
            return;
        }
        // First paragraph in a quote/callout: lift it out.
        if let Some(parent) = self.parent_of(p.block).cloned()
            && matches!(parent.kind, BlockKind::Quote | BlockKind::Callout { .. })
            && parent.children.first().map(|c| c.id) == Some(p.block)
        {
            let b = self.remove_subtree(p.block).unwrap();
            self.insert_before(parent.id, b);
            self.normalize();
            return;
        }
        self.merge_into_previous(p.block);
    }

    /// The text of `from` now ends `to`: so does its 段落标记, with what is pending on it.
    fn take_end(&mut self, to: BlockId, from: BlockId) {
        let end = self.block(from).and_then(|b| b.paragraph_mark.clone());
        if self.block(to).is_some_and(|b| b.paragraph_mark != end) && let Some(b) = self.block_mut(to) { b.paragraph_mark = end; }
    }

    fn merge_into_previous(&mut self, id: BlockId) {
        let us = self.units();
        let Some(i) = self.unit_index(&us, id) else { return };
        if i == 0 {
            return;
        }
        let cur = us[i];
        let prev = us[i - 1];
        // Backspace never leaves a cell. An empty first line goes
        // when a paragraph follows it in the cell, which takes the caret.
        // Once the cell is empty the table gets selected, so holding
        // Backspace inside it ends up removing the table.
        if let Some(mut p) = self.path(id)
            && let Some(&Seg::Cell(r, c, 0)) = p.last()
        {
            if self.len_of(id) == 0 && self.block(id).is_some_and(|b| b.children.is_empty() && matches!(b.kind, BlockKind::Text)) {
                let table = self.table_scope_at(&p);
                *p.last_mut().unwrap() = Seg::Cell(r, c, 1);
                match block_at(&self.doc.blocks, &p).map(|b| (b.id, b.kind.has_text())) {
                    Some((next, true)) => {
                        self.remove_subtree(id);
                        self.normalize();
                        self.sel = Selection::caret(Pos::new(next, 0));
                    }
                    Some(_) => {}
                    None => {
                        if let Some(t) = table {
                            self.select_block(t);
                        }
                    }
                }
            }
            return;
        }
        if prev.scope != cur.scope {
            // Previous unit is a cell of a table right before this block:
            // an empty paragraph disappears, then the table gets selected so
            // the next Backspace removes it.
            if let Some(t) = self.enclosing_table_in(prev.id, cur.scope) {
                if self.len_of(id) == 0 && self.block(id).is_some_and(|b| b.children.is_empty() && matches!(b.kind, BlockKind::Text)) {
                    self.remove_subtree(id);
                    self.normalize();
                    self.sel = Selection::caret(Pos::new(prev.id, self.len_of(prev.id)));
                } else {
                    self.sel = Selection::caret(Pos::new(id, 0));
                }
                self.select_block(t);
            }
            return;
        }
        if !prev.text {
            // Previous is atomic (divider, image...): an empty paragraph just
            // disappears, otherwise the atomic block is removed.
            if self.len_of(id) == 0 && self.block(id).is_some_and(|b| b.children.is_empty()) {
                self.remove_subtree(id);
                self.normalize();
                self.sel = Selection::caret(Pos::new(prev.id, 0));
            } else {
                self.remove_subtree(prev.id);
                self.normalize();
                self.sel = Selection::caret(Pos::new(id, 0));
            }
            return;
        }
        if self.is_code(prev.id) {
            // Don't merge text into code; just move the caret.
            self.sel = Selection::caret(Pos::new(prev.id, self.len_of(prev.id)));
            return;
        }
        let text = self.text_of(id).cloned().unwrap_or_default();
        let kids = self.block_mut(id).map(|b| std::mem::take(&mut b.children)).unwrap_or_default();
        let at = self.len_of(prev.id);
        self.text_mut(prev.id).unwrap().append(&text);
        self.take_end(prev.id, id);
        self.remove_subtree(id);
        match self.block_mut(prev.id) {
            Some(pb) if pb.kind.nests() => pb.children.extend(kids),
            _ => self.insert_all_after(prev.id, kids),
        }
        self.normalize();
        self.sel = Selection::caret(Pos::new(prev.id, at));
    }

    /// Forward delete.
    pub fn delete_forward(&mut self) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled {
            if !self.sel.is_collapsed() {
                self.delete_selection();
                return;
            }
            let p = self.sel.head;
            if p.block == TITLE {
                self.reject_track_edit(TrackEditError::Structure);
                return;
            }
            let Some(text) = self.text_of(p.block).cloned() else {
                self.tracked_delete(Area::Blocks(vec![p.block]), EditKind::Other);
                return;
            };
            let start = p.offset.min(text.len());
            let mut end = start;
            while end < text.len() {
                let next = next_grapheme(&text.text, end);
                if marks_at_char(&text, end).tracked.is_some_and(|t| t.kind == TrackKind::Del) {
                    end = next;
                    continue;
                }
                self.tracked_replace_range(p.block, start..next, "", EditKind::Delete);
                return;
            }
            let units = self.units();
            if let Some(i) = self.unit_index(&units, p.block)
                && let Some(next) = units.get(i + 1)
                && units[i].scope == next.scope
                && self.tracked_join(p.block, next.id, true)
            { return; }
            self.tracked_boundary(p.block, true);
            return;
        }
        if !self.sel.is_collapsed() {
            self.checkpoint(EditKind::Delete);
            self.delete_selection_inner();
            return;
        }
        let p = self.sel.head;
        let Some(len) = self.text_of(p.block).map(|t| t.len()) else {
            self.checkpoint(EditKind::Other);
            self.delete_atomic(p.block);
            return;
        };
        if p.offset < len {
            self.checkpoint(EditKind::Delete);
            let t = self.text_mut(p.block).unwrap();
            let end = next_grapheme(&t.text, p.offset);
            t.replace(p.offset..end, &RichText::default());
            return;
        }
        let us = self.units();
        let Some(i) = self.unit_index(&us, p.block) else { return };
        let Some(next) = us.get(i + 1).copied() else { return };
        if next.scope != us[i].scope {
            // A table follows: select it, so the next Delete removes it.
            if let Some(t) = self.enclosing_table_in(next.id, us[i].scope) {
                let empty_paragraph = p.block != TITLE && len == 0 && self.block(p.block).is_some_and(|b| b.children.is_empty() && matches!(b.kind, BlockKind::Text));
                self.checkpoint(EditKind::Other);
                if empty_paragraph {
                    // A new end before it was made with it.
                    if let Some(before) = self.sibling_before(p.block).filter(|b| b.kind.has_text() && b.paragraph_mark.is_some()).map(|b| b.id) { self.take_end(before, p.block); }
                    self.remove_subtree(p.block);
                    self.normalize();
                    self.sel = Selection::caret(Pos::new(next.id, 0));
                }
                self.select_block(t);
            }
            return;
        }
        // Nor does Delete pull the next cell in.
        if self.path(next.id).is_some_and(|q| matches!(q.last(), Some(Seg::Cell(_, _, 0)))) {
            return;
        }
        self.checkpoint(EditKind::Other);
        if !next.text {
            self.remove_subtree(next.id);
            self.normalize();
            self.sel = Selection::caret(p);
            return;
        }
        if self.is_code(next.id) || self.is_code(p.block) {
            return;
        }
        self.merge_into_previous(next.id);
        self.sel = Selection::caret(p);
    }

    /// Delete to start of the visual line is GUI-dependent; this deletes to block start.
    pub fn delete_to_start(&mut self) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled {
            if self.sel.is_collapsed() && self.sel.head.offset > 0 {
                let p = self.sel.head;
                self.tracked_replace_range(p.block, 0..p.offset, "", EditKind::Delete);
            } else if !self.sel.is_collapsed() {
                self.delete_selection();
            }
            return;
        }
        let p = self.sel.head;
        if self.sel.is_collapsed() && p.offset > 0 {
            self.sel.anchor = Pos::new(p.block, 0);
        }
        self.backspace();
    }

    pub fn delete_word_back(&mut self) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled {
            if self.sel.is_collapsed() {
                let p = self.sel.head;
                let Some(text) = self.text_of(p.block) else {
                    self.reject_track_edit(TrackEditError::Structure);
                    return;
                };
                let start = prev_word(&text.text, p.offset);
                if start < p.offset {
                    self.tracked_replace_range(p.block, start..p.offset, "", EditKind::Delete);
                }
            } else {
                self.delete_selection();
            }
            return;
        }
        let p = self.sel.head;
        if self.sel.is_collapsed() && p.offset > 0 {
            let t = &self.text_of(p.block).unwrap().text;
            self.sel.anchor = Pos::new(p.block, prev_word(t, p.offset));
        }
        self.backspace();
    }

    // ---- indentation

    /// Blocks touched by the selection that are "top-most" (no ancestor also selected).
    pub fn selected_blocks(&self) -> Vec<BlockId> {
        if self.block_sel.is_some() {
            return self.block_sel_ids();
        }
        if self.cell_sel.is_some() {
            return self.cell_blocks();
        }
        let here = self.sel.head.block;
        if self.sel.anchor.block == here { return if here != TITLE && self.is_unit(here) { vec![here] } else { vec![] } }
        let us = self.units();
        let (s, e) = self.ordered_in(&us);
        let si = self.unit_index(&us, s.block).unwrap_or(0);
        let ei = self.unit_index(&us, e.block).unwrap_or(0);
        let ids: Vec<BlockId> = us[si..=ei].iter().map(|u| u.id).filter(|id| *id != TITLE).collect();
        self.topmost_in(&ids, &ids.iter().filter_map(|id| Some((*id, self.path(*id)?))).collect())
    }

    /// Whether `units` has this block.
    pub(super) fn is_unit(&self, id: BlockId) -> bool {
        id == TITLE || self.block(id).is_some_and(|b| b.kind.has_text() || !b.kind.is_container() && !matches!(b.kind, BlockKind::Table(_))) && !self.is_hidden(id)
    }

    pub fn indent(&mut self) {
        if self.guard_pending_moves() { return; }
        let ids = self.selected_blocks();
        if self.doc.tracking.enabled && !self.all_own_new(&ids) { self.reject_track_edit(TrackEditError::Structure); return; }
        if ids.iter().any(|id| self.block(*id).is_some_and(|block| blocks_have_row_revisions(std::slice::from_ref(block)))) { self.reject_track_edit(TrackEditError::PendingRowRevisions); return; }
        if ids.iter().any(|id| self.block(*id).is_some_and(|block| blocks_have_section_revisions(std::slice::from_ref(block)))) { self.reject_track_edit(TrackEditError::Structure); return; }
        let ids: Vec<_> = ids.into_iter().filter(|id| self.can_indent(*id)).collect();
        if ids.is_empty() {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.own_ends(&ids);
        let lists = self.counted(&ids);
        for id in ids {
            self.indent_one(id);
        }
        self.recount(lists);
    }

    /// Whether Tab would nest `id` under its previous sibling.
    pub fn can_indent(&self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        let i = seg_index(*p.last().unwrap());
        if i == 0 {
            return false;
        }
        let mut prev_path = p.clone();
        *prev_path.last_mut().unwrap() = with_index(*p.last().unwrap(), i - 1);
        let Some(prev) = block_at(&self.doc.blocks, &prev_path) else { return false };
        let can_parent = prev.kind.nests();
        let me = block_at(&self.doc.blocks, &p).unwrap();
        can_parent && !matches!(me.kind, BlockKind::Column { .. }) && nest_depth(&p) < MAX_NEST_DEPTH
    }

    /// Whether Shift+Tab would lift `id` out of its parent.
    pub fn can_outdent(&self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        let Some(pp) = parent_path(&p) else { return false };
        let Some(parent) = block_at(&self.doc.blocks, pp) else { return false };
        parent.kind.has_text() && !matches!(p.last(), Some(Seg::Cell(..)))
    }

    fn indent_one(&mut self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        let i = seg_index(*p.last().unwrap());
        if i == 0 {
            return false;
        }
        let mut prev_path = p.clone();
        *prev_path.last_mut().unwrap() = with_index(*p.last().unwrap(), i - 1);
        let Some(prev) = block_at(&self.doc.blocks, &prev_path) else { return false };
        // Nestable parents: text, headings and the list kinds.
        let can_parent = matches!(
            prev.kind,
            BlockKind::Text
                | BlockKind::Heading { .. }
                | BlockKind::Bullet
                | BlockKind::Ordered { .. }
                | BlockKind::Todo { .. }
        );
        let me = block_at(&self.doc.blocks, &p).unwrap();
        if !can_parent || matches!(me.kind, BlockKind::Column { .. }) || nest_depth(&p) >= MAX_NEST_DEPTH {
            return false;
        }
        let b = self.remove_subtree(id).unwrap();
        let prev = block_at_mut(&mut self.doc.blocks, &prev_path).unwrap();
        prev.children.push(b);
        true
    }

    pub fn outdent(&mut self) {
        if self.guard_pending_moves() { return; }
        let ids = self.selected_blocks();
        if self.doc.tracking.enabled && !self.all_own_new(&ids) { self.reject_track_edit(TrackEditError::Structure); return; }
        let ids: Vec<_> = ids.into_iter().filter(|id| self.can_outdent(*id)).collect();
        if ids.is_empty() {
            return;
        }
        if self.doc.tracking.enabled && !ids.iter().all(|id| self.only_new_after(*id)) { self.reject_track_edit(TrackEditError::Structure); return; }
        self.checkpoint(EditKind::Other);
        self.own_ends(&ids);
        let lists = self.counted(&ids);
        for id in ids.into_iter().rev() {
            self.outdent_one(id);
        }
        self.recount(lists);
    }

    /// Move a nested block after its parent; following siblings become its children.
    pub(super) fn outdent_one(&mut self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        let Some(pp) = parent_path(&p) else { return false };
        let Some(parent) = block_at(&self.doc.blocks, pp) else { return false };
        if !parent.kind.has_text() || matches!(p.last(), Some(Seg::Cell(..))) {
            return false;
        }
        let parent_id = parent.id;
        let i = seg_index(*p.last().unwrap());
        let pb = block_at_mut(&mut self.doc.blocks, pp).unwrap();
        let mut b = pb.children.remove(i);
        let following: Vec<Block> = pb.children.drain(i..).collect();
        // They stay below it: as its children, or after it when it can't hold any (code).
        let id = b.id;
        if b.kind.nests() {
            b.children.extend(following);
            self.put_after(parent_id, b);
        } else {
            self.put_after(parent_id, b);
            self.insert_all_after(id, following);
        }
        true
    }

    /// Numbering is scoped to siblings, including lists inside cells and containers.
    pub fn ordered_number_options(&self, id: BlockId) -> Option<(u32, Option<u32>)> {
        let path = self.path(id)?;
        let (list, i) = siblings_at(&self.doc.blocks, &path)?;
        if !matches!(list[i].kind, BlockKind::Ordered { .. }) { return None }
        let previous = (0..i).rev().find(|j| matches!(list[*j].kind, BlockKind::Ordered { .. }));
        Some((ordered_number(list, i), previous.map(|j| ordered_number(list, j).saturating_add(1))))
    }

    /// The first item of the list `id` is in and the number that goes on from the list
    /// before it, unless it does already.
    pub fn numbering_to_continue(&self, id: BlockId) -> Option<(BlockId, u32)> {
        let path = self.path(id)?;
        let (list, i) = siblings_at(&self.doc.blocks, &path)?;
        if !matches!(list[i].kind, BlockKind::Ordered { .. }) { return None }
        let first = (0..=i).rev().find(|j| *j == 0 || !matches!(list[*j].kind, BlockKind::Ordered { seq: None }) || !matches!(list[*j - 1].kind, BlockKind::Ordered { .. }))?;
        let (number, next) = self.ordered_number_options(list[first].id)?;
        next.filter(|n| *n != number).map(|n| (list[first].id, n))
    }

    pub fn set_ordered_number(&mut self, id: BlockId, value: u32, continue_previous: bool) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return; }
        if value == 0 || self.ordered_number_options(id).is_none() { return }
        let seq = if continue_previous {
            let Some(path) = self.path(id) else { return };
            let Some((list, i)) = siblings_at(&self.doc.blocks, &path) else { return };
            if i > 0 && matches!(list[i - 1].kind, BlockKind::Ordered { .. }) { None } else { Some(value) }
        } else { Some(value) };
        self.checkpoint(EditKind::Other);
        if let Some(b) = self.block_mut(id) { b.kind = BlockKind::Ordered { seq }; }
        self.break_coalescing();
    }

    // ---- block kind changes

    pub fn turn_into(&mut self, ids: &[BlockId], kind: BlockKind) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled && !(kind.nests() && self.all_own_new(ids)) { self.reject_track_edit(TrackEditError::Formatting); return; }
        if matches!(kind, BlockKind::Quote | BlockKind::Callout { .. }) && ids.iter().any(|id| self.block(*id).is_some_and(|block| blocks_have_row_revisions(std::slice::from_ref(block)))) { self.reject_track_edit(TrackEditError::PendingRowRevisions); return; }
        if ids.iter().any(|id| self.block(*id).is_some_and(|block| blocks_have_section_revisions(std::slice::from_ref(block)))) { self.reject_track_edit(TrackEditError::Structure); return; }
        let ids: Vec<BlockId> = ids.iter().copied().filter(|id| *id != TITLE).collect();
        if ids.is_empty() {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.own_ends(&ids);
        let lists = self.counted(&ids);
        if matches!(kind, BlockKind::Quote | BlockKind::Callout { .. }) {
            self.wrap_blocks(&ids, kind);
        } else {
            for id in &ids {
                self.turn_one(*id, kind.clone());
            }
        }
        self.recount(lists);
        self.normalize();
        self.fix_selection();
    }

    /// Keyboard turn-into toggles: when every target already has the kind,
    /// it goes back to plain text (or leaves the quote).
    pub fn toggle_turn_into(&mut self, ids: &[BlockId], kind: BlockKind) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled && !(kind.nests() && self.all_own_new(ids)) { self.reject_track_edit(TrackEditError::Formatting); return; }
        let same = |k: &BlockKind| match (k, &kind) {
            (BlockKind::Heading { level: a, .. }, BlockKind::Heading { level: b, .. }) => a == b,
            (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        };
        let already = !ids.is_empty()
            && ids.iter().all(|id| match kind {
                BlockKind::Quote => self.parent_of(*id).is_some_and(|p| matches!(p.kind, BlockKind::Quote)),
                _ => self.kind_of(*id).is_some_and(same),
            });
        if !already {
            self.turn_into(ids, kind);
        } else if matches!(kind, BlockKind::Quote) {
            self.checkpoint(EditKind::Other);
            for id in ids {
                self.lift_out_of_container(*id);
            }
            self.normalize();
            self.fix_selection();
        } else {
            self.turn_into(ids, BlockKind::Text);
        }
    }

    /// Move a container's children out in place of it.
    pub fn unwrap_container(&mut self, children: &[BlockId]) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Structure); return; }
        self.checkpoint(EditKind::Other);
        for c in children {
            self.lift_out_of_container(*c);
        }
        self.normalize();
        self.fix_selection();
    }

    /// Wrap runs of adjacent sibling blocks into one quote / callout each.
    fn wrap_blocks(&mut self, ids: &[BlockId], kind: BlockKind) {
        let disc = std::mem::discriminant(&kind);
        // Blocks already inside the same kind of container stay put.
        let ids: Vec<BlockId> = ids
            .iter()
            .copied()
            .filter(|id| !self.parent_of(*id).is_some_and(|p| std::mem::discriminant(&p.kind) == disc))
            .filter(|id| !(disc == std::mem::discriminant(&BlockKind::Quote) && self.kind_of(*id).is_some_and(|k| matches!(k, BlockKind::Quote | BlockKind::Table(_)))))
            .collect();
        let mut groups: Vec<Vec<BlockId>> = vec![];
        let mut last: Option<Path> = None;
        for id in ids {
            let Some(p) = self.path(id) else { continue };
            let adjacent = last.as_ref().is_some_and(|l| {
                l.len() == p.len()
                    && l[..l.len() - 1] == p[..p.len() - 1]
                    && seg_index(*l.last().unwrap()) + 1 == seg_index(*p.last().unwrap())
            });
            if adjacent {
                groups.last_mut().unwrap().push(id);
            } else {
                groups.push(vec![id]);
            }
            last = Some(p);
        }
        for g in groups {
            let p = self.path(g[0]).unwrap();
            let (list, i) = container_mut(&mut self.doc.blocks, &p).unwrap();
            let inner: Vec<Block> = list.drain(i..i + g.len()).collect();
            list.insert(i, Block::new(kind.clone(), RichText::default()).with_children(inner));
        }
    }

    /// Move a block out of its quote / callout, splitting the container when
    /// the block sits in the middle.
    fn lift_out_of_container(&mut self, id: BlockId) {
        let Some(parent) = self.parent_of(id).cloned() else { return };
        if !matches!(parent.kind, BlockKind::Quote | BlockKind::Callout { .. }) {
            return;
        }
        let i = parent.children.iter().position(|c| c.id == id).unwrap();
        let pp = self.path(parent.id).unwrap();
        let (list, k) = container_mut(&mut self.doc.blocks, &pp).unwrap();
        let mut before = list.remove(k);
        let kind = before.kind.clone();
        let mut after_kids = before.children.split_off(i);
        let me = after_kids.remove(0);
        let mut at = k;
        if !before.children.is_empty() {
            list.insert(at, before);
            at += 1;
        }
        list.insert(at, me);
        if !after_kids.is_empty() {
            let mut rest = Block::new(kind, RichText::default());
            rest.children = after_kids;
            list.insert(at + 1, rest);
        }
    }

    fn turn_one(&mut self, id: BlockId, kind: BlockKind) {
        if id == TITLE {
            return;
        }
        match kind {
            BlockKind::Quote | BlockKind::Callout { .. } => {
                // Already inside such a container? Then nothing to do.
                if self.parent_of(id).is_some_and(|p| std::mem::discriminant(&p.kind) == std::mem::discriminant(&kind)) {
                    return;
                }
                let Some(p) = self.path(id) else { return };
                let (list, i) = container_mut(&mut self.doc.blocks, &p).unwrap();
                let inner = list.remove(i);
                let wrapper = Block::new(kind, RichText::default()).with_children(vec![inner]);
                list.insert(i, wrapper);
            }
            k => {
                // Turning a block inside a quote/callout into plain text keeps it there.
                let Some(b) = self.block_mut(id) else { return };
                if !b.kind.has_text() {
                    return;
                }
                if let BlockKind::Code { .. } = k {
                    b.text = RichText::plain(b.text.plain_text());
                }
                // A folded heading hides its section, any other fold just the children: drop the fold
                // rather than hide or reveal the blocks below.
                if matches!(b.kind, BlockKind::Heading { .. }) != matches!(k, BlockKind::Heading { .. }) {
                    b.folded = false;
                }
                // Headings, lists and text can all hold children, so the
                // subtree stays attached; a code block can't, its children follow it instead.
                b.kind = k;
                // 不加粗 is only said in headings.
                if !matches!(b.kind, BlockKind::Heading { .. }) && b.text.spans().any(|(_, m)| m.ext.as_deref().is_some_and(|e| e.regular)) {
                    let len = b.text.len();
                    b.text.update_marks(0..len, |m| m.set_regular(false));
                }
                if !b.kind.nests() {
                    let kids = std::mem::take(&mut b.children);
                    self.insert_all_after(id, kids);
                }
            }
        }
    }

    fn guard_pending_paragraph_format(&mut self, ids: &[BlockId]) -> bool {
        if !self.doc.tracking.enabled && ids.iter().any(|id| self.block(*id).is_some_and(|block| block.paragraph_format_revision.is_some())) {
            self.reject_track_edit(TrackEditError::Formatting); true
        } else { false }
    }

    pub fn set_align(&mut self, ids: &[BlockId], align: Align) {
        if self.guard_move_text(ids) { return; }
        if self.guard_pending_paragraph_format(ids) { return; }
        if self.doc.tracking.enabled {
            self.update_paragraph_format(ids, move |format| format.align = align);
            return;
        }
        self.checkpoint(EditKind::Other);
        for id in ids {
            if let Some(b) = self.block_mut(*id) {
                b.align = align;
            }
        }
        let mut tables = vec![];
        self.doc.for_each_block(|b| if matches!(b.kind, BlockKind::Table(_)) { tables.push(b.id) });
        for id in tables {
            if let Some(b) = self.block_mut(id)
                && let BlockKind::Table(t) = &mut b.kind
            {
                t.sync_col_aligns();
            }
        }
    }

    pub fn set_block_bg(&mut self, ids: &[BlockId], bg: Option<ColorName>) {
        if self.guard_move_text(ids) { return; }
        if self.guard_pending_paragraph_format(ids) { return; }
        if self.doc.tracking.enabled {
            self.update_paragraph_format(ids, move |format| format.bg = bg.clone());
            return;
        }
        self.checkpoint(EditKind::Other);
        for id in ids {
            if let Some(b) = self.block_mut(*id)
                && b.kind.takes_bg()
            {
                b.bg = bg.clone();
            }
        }
    }

    pub fn update_paragraph(&mut self, ids: &[BlockId], update: impl Fn(&mut Paragraph) + Copy) {
        if self.guard_move_text(ids) { return; }
        if self.guard_pending_paragraph_format(ids) { return; }
        if self.doc.tracking.enabled {
            self.update_paragraph_format(ids, move |format| update(&mut format.para));
            return;
        }
        self.checkpoint(EditKind::Other);
        for id in ids {
            let Some(block) = self.block(*id).cloned() else { continue };
            let mut para = block.para;
            update(&mut para);
            if para.line_spacing != block.para.line_spacing && para.absolute_line_spacing == block.para.absolute_line_spacing { para.absolute_line_spacing = None; }
            if para == block.para { continue; }
            if let Some(block) = self.block_mut(*id) {
                block.para = para;
            }
        }
    }

    pub fn update_paragraph_format(&mut self, ids: &[BlockId], update: impl Fn(&mut crate::model::ParagraphFormat)) {
        if self.guard_move_text(ids) { return; }
        if self.guard_pending_paragraph_format(ids) { return; }
        // How a new paragraph looks is part of it being new.
        let new = self.doc.tracking.enabled && self.all_own_new(ids);
        let tracking = self.doc.tracking.enabled && !new;
        let author = if self.doc.tracking.author.trim().is_empty() { "Local Author".to_string() } else { self.doc.tracking.author.trim().to_string() };
        let mut plans = Vec::new();
        let mut seen = HashSet::default();
        for id in ids.iter().copied().filter(|id| seen.insert(*id)) {
            let Some(block) = self.block(id).cloned() else { continue };
            if tracking {
                if !matches!(block.kind, BlockKind::Text) || !block.children.is_empty()
                    || self.path(id).is_some_and(|path| (1..path.len()).any(|depth| block_at(&self.doc.blocks, &path[..depth]).is_some_and(|block| matches!(block.kind, BlockKind::Quote))))
                {
                    self.reject_track_edit(TrackEditError::Formatting);
                    return;
                }
                if block.paragraph_format_revision.as_ref().is_some_and(|revision| !author.is_empty() && revision.metadata.author != author) {
                    self.reject_track_edit(TrackEditError::DifferentAuthorRevision);
                    return;
                }
            }
            let before = crate::model::ParagraphFormat { align: block.align, bg: block.bg.clone(), para: block.para };
            let mut after = before.clone();
            update(&mut after);
            if after.para.line_spacing != before.para.line_spacing && after.para.absolute_line_spacing == before.para.absolute_line_spacing { after.para.absolute_line_spacing = None; }
            if after == before { continue; }
            if tracking {
                if block.paragraph_mark.is_some() || self.previous_sibling_has_paragraph_mark(id) {
                    self.reject_track_edit(TrackEditError::ParagraphBoundary);
                    return;
                }
                let previous = block.paragraph_format_revision.as_ref().map(|revision| &revision.previous).unwrap_or(&before);
                if !tracked_paragraph_format_reopenable(&before) || !tracked_paragraph_format_reopenable(previous)
                    || !tracked_paragraph_format_reopenable(&after)
                {
                    self.reject_track_edit(TrackEditError::Formatting);
                    return;
                }
            }
            let metadata = if let Some(revision) = &block.paragraph_format_revision {
                Some(revision.metadata.clone())
            } else if tracking {
                let Some(id) = self.allocate_track_id() else { self.reject_track_edit(TrackEditError::Structure); return };
                let tracked = self.track_metadata(TrackKind::Ins, id);
                Some(crate::model::RevisionMetadata { id: tracked.id, author: tracked.author, date: tracked.date })
            } else { None };
            plans.push((id, before, after, metadata));
        }
        if plans.is_empty() { return; }
        self.checkpoint(EditKind::Other);
        if new { self.own_ends(ids); }
        for (id, before, after, metadata) in plans {
            if let Some(block) = self.block_mut(id) {
                let previous = block.paragraph_format_revision.as_ref().map(|revision| revision.previous.clone()).unwrap_or(before);
                block.align = after.align;
                block.bg = after.bg.clone();
                block.para = after.para;
                if after == previous {
                    block.paragraph_format_revision = None;
                } else if block.paragraph_format_revision.is_none()
                    && let Some(metadata) = metadata
                {
                    block.paragraph_format_revision = Some(crate::model::ParagraphFormatRevision { metadata, previous });
                }
            }
        }
    }

    pub fn toggle_todo(&mut self, id: BlockId) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return; }
        self.checkpoint(EditKind::Other);
        if let Some(b) = self.block_mut(id)
            && let BlockKind::Todo { done } = &mut b.kind
        {
            *done = !*done;
        }
    }

    /// What folds: headings always; paragraphs with children; list
    /// and todo items with children (or still marked folded). Never inside a
    /// table or a callout.
    pub fn can_fold(&self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        if p.iter().any(|s| matches!(s, Seg::Cell(..)))
            || (1..p.len()).any(|k| block_at(&self.doc.blocks, &p[..k]).is_some_and(|a| matches!(a.kind, BlockKind::Callout { .. })))
        {
            return false;
        }
        let Some(b) = block_at(&self.doc.blocks, &p) else { return false };
        match b.kind {
            BlockKind::Heading { .. } => true,
            BlockKind::Text => !b.children.is_empty(),
            BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. } => !b.children.is_empty() || b.folded,
            _ => false,
        }
    }

    /// `folded` is part of the document (a single transaction).
    pub fn toggle_fold(&mut self, id: BlockId) {
        if self.guard_move_text(&[id]) { return; }
        self.generation += 1;
        self.dirty = true;
        if let Some(b) = self.block_mut(id) {
            b.folded = !b.folded;
        }
        self.fix_selection_after_fold(id);
    }

    /// The last block a folded heading hides (itself when nothing is hidden),
    /// so content added "after" it lands below the folded section.
    pub fn fold_end(&self, id: BlockId) -> BlockId {
        let Some(b) = self.block(id) else { return id };
        let BlockKind::Heading { level, .. } = b.kind else { return id };
        if !b.folded {
            return id;
        }
        let Some(p) = self.path(id) else { return id };
        let Some((list, i)) = siblings_at(&self.doc.blocks, &p) else { return id };
        list[i + 1..]
            .iter()
            .take_while(|s| !matches!(s.kind, BlockKind::Heading { level: l, .. } if l <= level))
            .last()
            .map(|s| s.id)
            .unwrap_or(id)
    }

    /// Unfolds whatever hides `id`: folded ancestors, and folded headings
    /// above it in the same list.
    pub fn unfold_to(&mut self, id: BlockId) {
        self.generation += 1;
        // Fold state is saved with the document, so opening one is an edit.
        fn go(list: &mut [Block], id: BlockId, changed: &mut bool) {
            let Some(i) = list.iter().position(|b| find_path(std::slice::from_ref(b), id).is_some()) else { return };
            loop {
                let mut hider: Option<(u8, usize)> = None;
                for (j, b) in list[..i].iter().enumerate() {
                    if let BlockKind::Heading { level, .. } = b.kind {
                        if hider.is_some_and(|(l, _)| level <= l) {
                            hider = None;
                        }
                        if hider.is_none() && b.folded {
                            hider = Some((level, j));
                        }
                    }
                }
                if let (Some((l, _)), BlockKind::Heading { level, .. }) = (hider, &list[i].kind)
                    && *level <= l
                {
                    hider = None;
                }
                match hider {
                    Some((_, j)) => {
                        list[j].folded = false;
                        *changed = true;
                    }
                    None => break,
                }
            }
            if list[i].id != id {
                let b = &mut list[i];
                *changed |= b.folded;
                b.folded = false;
                go(&mut b.children, id, changed);
                if let BlockKind::Table(t) = &mut b.kind {
                    t.rows.iter_mut().flatten().for_each(|cell| go(&mut cell.blocks, id, changed));
                }
            }
        }
        let mut changed = false;
        go(&mut self.doc.blocks, id, &mut changed);
        self.dirty |= changed;
    }

    /// Whether folding hides `id` (block_order's rule, without walking the
    /// whole document): a folded ancestor, or a folded heading above it or
    /// above an ancestor with no heading at its level or higher in between.
    pub fn is_hidden(&self, id: BlockId) -> bool {
        let Some(p) = self.path(id) else { return false };
        for n in 1..=p.len() {
            let Some((list, i)) = siblings_at(&self.doc.blocks, &p[..n]) else { return false };
            if n < p.len() && list[i].folded {
                return true;
            }
            let mut stop = match list[i].kind {
                BlockKind::Heading { level, .. } => level,
                _ => u8::MAX,
            };
            for b in list[..i].iter().rev() {
                if let BlockKind::Heading { level, .. } = b.kind
                    && level < stop
                {
                    if b.folded {
                        return true;
                    }
                    stop = level;
                }
            }
        }
        false
    }

    /// Unfolds whatever hides either end of the (block) selection, so no
    /// command leaves it out of sight (indenting under a folded section,
    /// lifting a folded heading out of its parent, ...).
    pub fn reveal_caret(&mut self) {
        let ends = match self.block_sel {
            Some(bs) => [bs.anchor, bs.head],
            None => [self.sel.anchor.block, self.sel.head.block],
        };
        for id in ends {
            if id != TITLE && self.is_hidden(id) {
                self.unfold_to(id);
            }
        }
    }

    fn fix_selection_after_fold(&mut self, id: BlockId) {
        let us = self.units();
        if let Some(bs) = self.block_sel {
            // A block selection reaching into what just got hidden is dropped.
            let shown = self.block_order(true);
            if !shown.contains(&bs.anchor) || !shown.contains(&bs.head) {
                self.block_sel = None;
                self.sel = Selection::caret(Pos::new(id, self.len_of(id)));
            }
        }
        if !us.iter().any(|u| u.id == self.sel.head.block) || !us.iter().any(|u| u.id == self.sel.anchor.block) {
            // The caret got hidden: move it to the end of the folded block.
            self.sel = Selection::caret(Pos::new(id, self.len_of(id)));
            self.fix_selection();
        }
    }

    /// Insert a new block after the caret block (or replace it when it's an
    /// empty paragraph), returning its id.
    pub fn insert_block(&mut self, b: Block) -> BlockId {
        if self.guard_pending_moves() || crate::move_revision::blocks_present(std::slice::from_ref(&b)) { self.reject_track_edit(TrackEditError::Structure); return self.sel.head.block; }
        if blocks_have_section_revisions(std::slice::from_ref(&b)) { self.reject_track_edit(TrackEditError::Structure); return self.sel.head.block; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Structure); return self.sel.head.block; }
        self.checkpoint(EditKind::Other);
        let id = b.id;
        let at = self.sel.head.block;
        let replace = at != TITLE
            && self.block(at).is_some_and(|x| matches!(x.kind, BlockKind::Text) && x.text.is_empty() && x.children.is_empty());
        if replace {
            let p = self.path(at).unwrap();
            let (list, i) = container_mut(&mut self.doc.blocks, &p).unwrap();
            list[i] = b;
        } else {
            self.insert_after(at, b);
        }
        id
    }

    /// Make sure something editable follows `id` (used after inserting atomic blocks).
    pub fn ensure_paragraph_after(&mut self, id: BlockId) -> BlockId {
        if self.guard_pending_moves() { return self.sel.head.block; }
        let us = self.units();
        let i = self.unit_index(&us, id);
        if let Some(i) = i
            && let Some(n) = us.get(i + 1)
            && n.text
            && n.scope == us[i].scope
        {
            return n.id;
        }
        // For tables the next unit is a cell; check the block after the table instead.
        let b = Block::text("");
        let nid = b.id;
        self.insert_after(id, b);
        nid
    }

    /// A new empty paragraph right after `id` (undoable), returning its id.
    pub fn insert_paragraph_after(&mut self, id: BlockId) -> BlockId {
        if self.guard_pending_moves() { return self.sel.head.block; }
        self.checkpoint(EditKind::Other);
        let b = Block::text("");
        let nid = b.id;
        self.insert_after(id, b);
        nid
    }

    pub fn delete_block(&mut self, id: BlockId) {
        if self.guard_pending_moves() { return; }
        if self.doc.tracking.enabled { self.tracked_delete(Area::Blocks(vec![id]), EditKind::Other); return; }
        self.checkpoint(EditKind::Other);
        let us = self.units();
        let i = self.unit_index(&us, id).unwrap_or(0);
        self.remove_subtree(id);
        self.normalize();
        let us2 = self.units();
        let target = us2.get(i.min(us2.len() - 1).max(1)).or(us2.last()).map(|u| u.id).unwrap_or(TITLE);
        self.sel = Selection::caret(Pos::new(target, 0));
    }

    /// Move block `id` before/after `target` (drag and drop).
    fn tracked_move_blocks(&mut self, ids: &[BlockId], target: BlockId, place: DropPlace) -> bool {
        if ids.is_empty() { return false; }
        let Some(target_index) = self.doc.blocks.iter().position(|block| block.id == target) else { self.reject_track_edit(TrackEditError::Structure); return false };
        let positions: Vec<_> = ids.iter().filter_map(|id| self.doc.blocks.iter().position(|block| block.id == *id)).collect();
        if place == DropPlace::FirstChild || positions.len() != ids.len() || positions.windows(2).any(|pair| pair[1] != pair[0] + 1)
            || positions.contains(&target_index)
            || positions.iter().any(|index| !crate::move_revision::plain(&self.doc.blocks[*index]) || self.doc.blocks[*index].move_revision.is_some())
        { self.reject_track_edit(TrackEditError::Structure); return false; }
        let insertion = target_index + usize::from(place == DropPlace::After);
        if insertion == positions[0] || insertion == positions[positions.len() - 1] + 1 { return false; }
        let mut identifiers = Vec::new();
        let Some(identifier_count) = ids.len().checked_mul(4).and_then(|count| count.checked_add(2)) else { self.reject_track_edit(TrackEditError::IdExhausted); return false };
        for _ in 0..identifier_count {
            let Some(id) = self.allocate_track_id() else { self.reject_track_edit(TrackEditError::IdExhausted); return false };
            identifiers.push(id);
        }
        let tracked = self.track_metadata(TrackKind::Ins, identifiers[2].clone());
        let revision = MoveRevision {
            metadata: RevisionMetadata { id: tracked.id, author: tracked.author, date: tracked.date }, name: format!("PureOfficeMove{}", identifiers[2]),
            from_range: identifiers[0].clone(), to_range: identifiers[1].clone(), run_id: String::new(), paragraph_id: String::new(), source: true, index: 0, count: ids.len(),
        };
        if self.doc.blocks.iter().any(|block| block.move_revision.as_ref().is_some_and(|old| old.name == revision.name)) { self.reject_track_edit(TrackEditError::Structure); return false; }
        let mut probe = self.doc.clone();
        let mut destination = Vec::new();
        for (index, position) in positions.iter().enumerate() {
            let mut revision = revision.clone(); revision.index = index;
            revision.run_id = identifiers[2 + index * 4].clone(); revision.paragraph_id = identifiers[3 + index * 4].clone();
            probe.blocks[*position].move_revision = Some(revision.clone());
            let mut copied = probe.blocks[*position].clone(); copied.id = BlockId::new(); revision.source = false;
            revision.run_id = identifiers[4 + index * 4].clone(); revision.paragraph_id = identifiers[5 + index * 4].clone(); copied.move_revision = Some(revision);
            destination.push(copied);
        }
        let caret = destination[0].id;
        probe.blocks.splice(insertion..insertion, destination);
        if crate::move_revision::validate(&probe).is_err() { self.reject_track_edit(TrackEditError::Structure); return false; }
        self.checkpoint(EditKind::Other); self.break_coalescing(); self.doc = probe;
        self.sel = Selection::caret(Pos::new(caret, 0)); self.block_sel = None; self.cell_sel = None;
        true
    }

    pub fn move_block(&mut self, id: BlockId, target: BlockId, after: bool) {
        if self.path(target).is_some_and(|path| path.len() != 1) && self.block(id).is_some_and(|block| blocks_have_row_revisions(std::slice::from_ref(block))) { self.reject_track_edit(TrackEditError::PendingRowRevisions); return; }
        if self.doc.tracking.enabled { self.tracked_move_blocks(&[id], target, if after { DropPlace::After } else { DropPlace::Before }); return; }
        if self.guard_pending_moves() { return; }
        if self.block(id).is_some_and(|block| blocks_have_section_revisions(std::slice::from_ref(block))) { self.reject_track_edit(TrackEditError::Structure); return; }
        if id == target {
            return;
        }
        // Can't drop a block inside itself.
        if let (Some(p), Some(t)) = (self.path(id), self.path(target))
            && t.starts_with(&p)
        {
            return;
        }
        self.checkpoint(EditKind::Other);
        let Some(b) = self.remove_subtree(id) else { return };
        if after { self.insert_after(target, b) } else { self.insert_before(target, b) }
        self.normalize();
        self.fix_selection();
    }

    /// Drag and drop: move `ids` (top-most blocks, document order) next to
    /// `target` or in as its first children. False when nothing would change.
    pub fn move_blocks(&mut self, ids: &[BlockId], target: BlockId, place: DropPlace) -> bool {
        if self.path(target).is_some_and(|path| place == DropPlace::FirstChild || path.len() != 1) && ids.iter().any(|id| self.block(*id).is_some_and(|block| blocks_have_row_revisions(std::slice::from_ref(block)))) { self.reject_track_edit(TrackEditError::PendingRowRevisions); return false; }
        if self.doc.tracking.enabled { return self.tracked_move_blocks(ids, target, place); }
        if self.guard_pending_moves() { return false; }
        if ids.iter().any(|id| self.block(*id).is_some_and(|block| blocks_have_section_revisions(std::slice::from_ref(block)))) { self.reject_track_edit(TrackEditError::Structure); return false; }
        let Some(tp) = self.path(target) else { return false };
        if ids.iter().any(|id| self.path(*id).is_none_or(|p| tp.starts_with(&p))) {
            return false;
        }
        // Only text blocks and the containers a drop can open hold children.
        if place == DropPlace::FirstChild
            && !self.kind_of(target).is_some_and(|k| k.nests() || matches!(k, BlockKind::Quote | BlockKind::Callout { .. } | BlockKind::Column { .. }))
        {
            return false;
        }
        let before = self.doc.blocks.clone();
        let blocks: Vec<Block> = ids.iter().filter_map(|id| self.remove_subtree(*id)).collect();
        let first = blocks.first().map(|b| b.id);
        match place {
            DropPlace::Before => blocks.into_iter().for_each(|b| self.insert_before(target, b)),
            DropPlace::After => self.insert_all_after(target, blocks),
            DropPlace::FirstChild => {
                if let Some(t) = self.block_mut(target) {
                    t.children.splice(0..0, blocks);
                }
            }
        }
        if self.doc.blocks == before || first.is_none() {
            self.doc.blocks = before;
            return false;
        }
        let after = std::mem::replace(&mut self.doc.blocks, before);
        self.checkpoint(EditKind::Other);
        self.doc.blocks = after;
        self.normalize();
        self.fix_selection();
        // A selection reaching into the moved blocks may now cross into or out of a table.
        let us = self.units();
        let scope = |id| us.iter().find(|u| u.id == id).map(|u| u.scope);
        if scope(self.sel.anchor.block) != scope(self.sel.head.block) {
            self.sel = Selection::caret(self.sel.head);
        }
        true
    }

    /// New blocks (dropped files) placed relative to `target`, as one edit.
    pub fn insert_blocks_at(&mut self, blocks: Vec<Block>, target: BlockId, place: DropPlace) {
        if self.guard_pending_moves() || crate::move_revision::blocks_present(&blocks) { self.reject_track_edit(TrackEditError::Structure); return; }
        if blocks_have_section_revisions(&blocks) { self.reject_track_edit(TrackEditError::Structure); return; }
        if (place == DropPlace::FirstChild || self.path(target).is_some_and(|path| path.len() != 1)) && blocks_have_row_revisions(&blocks) { self.reject_track_edit(TrackEditError::PendingRowRevisions); return; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Structure); return; }
        if blocks.is_empty() || self.path(target).is_none() {
            return;
        }
        self.checkpoint(EditKind::Other);
        match place {
            DropPlace::Before => blocks.into_iter().for_each(|b| self.insert_before(target, b)),
            DropPlace::After => self.insert_all_after(target, blocks),
            DropPlace::FirstChild => {
                if let Some(t) = self.block_mut(target) {
                    t.children.splice(0..0, blocks);
                }
            }
        }
        self.normalize();
    }

    pub fn column_ratios(&self, grid: BlockId) -> Vec<f32> {
        self.block(grid)
            .map(|g| g.children.iter().map(|c| if let BlockKind::Column { ratio } = c.kind { ratio } else { 0. }).collect())
            .unwrap_or_default()
    }

    /// The new column takes 1/(n+1), paid for by the
    /// columns that stay wider than 1/24 afterwards.
    pub fn add_column(&mut self, grid: BlockId, at: usize) -> Option<BlockId> {
        let n = self.block(grid)?.children.len();
        if n >= MAX_COLUMNS {
            return None;
        }
        self.checkpoint(EditKind::Other);
        let g = self.block_mut(grid)?;
        for c in g.children.iter_mut().filter(|c| c.children.is_empty()) {
            c.children.push(Block::text(""));
        }
        let m = 1. / (n as f32 + 1.);
        let ratio = |b: &Block| if let BlockKind::Column { ratio } = b.kind { ratio } else { 0. };
        let eligible = |r: f32| r * (1. - m) > MIN_COLUMN_RATIO;
        let o: f32 = g.children.iter().map(ratio).filter(|&r| eligible(r)).sum();
        let i = if m < o { m / o } else { 0. };
        for c in g.children.iter_mut() {
            if let BlockKind::Column { ratio } = &mut c.kind
                && eligible(*ratio)
            {
                *ratio *= 1. - i;
            }
        }
        let text = Block::text("");
        let tid = text.id;
        let col = Block::new(BlockKind::Column { ratio: m }, RichText::default()).with_children(vec![text]);
        g.children.insert(at.min(n), col);
        self.sel = Selection::caret(Pos::new(tid, 0));
        Some(tid)
    }

    /// Commit a column resize as one undo step.
    pub fn set_column_ratios(&mut self, grid: BlockId, ratios: &[f32]) {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return; }
        if self.column_ratios(grid) == ratios {
            return;
        }
        self.checkpoint(EditKind::Other);
        if let Some(g) = self.block_mut(grid) {
            for (c, &r) in g.children.iter_mut().zip(ratios) {
                if let BlockKind::Column { ratio } = &mut c.kind {
                    *ratio = r;
                }
            }
        }
    }

    /// Clicking below a column's content lands in its trailing empty
    /// paragraph, creating one if needed.
    pub fn focus_column_end(&mut self, col: BlockId) {
        let Some(c) = self.block(col) else { return };
        let reuse = c.children.last().filter(|b| matches!(b.kind, BlockKind::Text) && b.text.is_empty()).map(|b| b.id);
        let id = match reuse {
            Some(id) => id,
            None => {
                self.checkpoint(EditKind::Other);
                let b = Block::text("");
                let id = b.id;
                if let Some(c) = self.block_mut(col) {
                    c.children.push(b);
                }
                id
            }
        };
        self.sel = Selection::caret(Pos::new(id, 0));
    }

    // ---- marks

    pub fn toggle_mark(&mut self, get: fn(&Marks) -> bool, set: fn(&mut Marks, bool)) {
        let ids = self.selected_blocks(); if self.guard_move_text(&ids) { return; }
        if self.sel.is_collapsed() {
            let p = self.sel.head;
            let mut m = self.pending_marks.clone().unwrap_or_else(|| self.text_of(p.block).map(|t| t.marks_at(p.offset)).unwrap_or_default());
            let v = get(&m);
            set(&mut m, !v);
            self.pending_marks = Some(m);
            return;
        }
        let us = self.units();
        let targets: Vec<(BlockId, Range<usize>)> = us
            .iter()
            .filter(|u| u.text && u.id != TITLE && (self.doc.tracking.enabled || !self.is_code(u.id)))
            .filter_map(|u| self.range_in(u.id, &us).map(|r| (u.id, r)))
            .filter(|(_, r)| !r.is_empty())
            .collect();
        if targets.is_empty() {
            return;
        }
        let all = targets.iter().all(|(id, r)| self.text_of(*id).unwrap().all_marks(r.clone(), get));
        self.apply_mark_ranges(targets, |marks| set(marks, !all));
    }

    /// Apply a mark mutation to the selection (colors, links).
    pub fn apply_marks(&mut self, f: impl Fn(&mut Marks)) {
        let us = self.units();
        let targets: Vec<(BlockId, Range<usize>)> = us
            .iter()
            .filter(|u| u.text && u.id != TITLE && (self.doc.tracking.enabled || !self.is_code(u.id)))
            .filter_map(|u| self.range_in(u.id, &us).map(|r| (u.id, r)))
            .filter(|(_, r)| !r.is_empty())
            .collect();
        self.apply_mark_ranges(targets, f);
    }

    /// Apply to whole blocks (block menu → 颜色, selected cells); code has no marks.
    pub fn apply_marks_to_blocks(&mut self, ids: &[BlockId], f: impl Fn(&mut Marks)) {
        let mut seen = HashSet::default();
        let targets = ids.iter().copied().filter(|id| seen.insert(*id) && (self.doc.tracking.enabled || !self.is_code(*id))).filter_map(|id| {
            let len = self.text_of(id)?.len();
            (len > 0).then_some((id, 0..len))
        }).collect();
        self.apply_mark_ranges(targets, f);
    }

    fn apply_mark_ranges(&mut self, targets: Vec<(BlockId, Range<usize>)>, f: impl Fn(&mut Marks)) {
        let ids: Vec<_> = targets.iter().map(|(id, _)| *id).collect(); if self.guard_move_text(&ids) { return; }
        if targets.is_empty() { return; }
        let update = |marks: &mut Marks| {
            let color = marks.color_hex; let name = marks.text_color.clone(); f(marks);
            if marks.color_hex.is_some() && marks.color_hex != color && marks.text_color == name { marks.text_color = None; }
            else if marks.text_color.is_some() && marks.text_color != name && marks.color_hex == color { marks.color_hex = None; }
        };
        let tracking = self.doc.tracking.enabled;
        let author = if self.doc.tracking.author.trim().is_empty() { "Local Author".to_string() } else { self.doc.tracking.author.trim().to_string() };
        let mut changed = false;
        let mut needs_revision = false;
        let mut failure = None;
        for (id, range) in &targets {
            let Some(text) = self.text_of(*id) else { continue };
            for (span, marks) in text.spans() {
                if span.start >= range.end || range.start >= span.end { continue; }
                let mut after = marks.clone();
                update(&mut after);
                if &after == marks { continue; }
                changed = true;
                if !tracking { continue; }
                if self.is_code(*id) {
                    failure = Some(TrackEditError::Formatting);
                    break;
                }
                if !tracked_run_format_reopenable(marks) || !tracked_run_format_reopenable(&after)
                    || marks.format_revision.as_ref().is_some_and(|revision| !tracked_run_format_reopenable(&revision.previous))
                {
                    failure = Some(TrackEditError::Formatting);
                    break;
                }
                if !marks_metadata_equal(marks, &after)
                    || marks.link.is_some() || after.link.is_some()
                    || marks.code || after.code
                    || marks.inline.is_some() || after.inline.is_some()
                    || marks.format_revision.as_ref().is_some_and(|revision| revision.previous.code || revision.previous.inline.is_some())
                {
                    failure = Some(TrackEditError::Formatting);
                    break;
                }
                if formatting_snapshot(marks) == formatting_snapshot(&after) {
                    failure = Some(TrackEditError::Formatting);
                    break;
                }
                let own_insertion = marks.tracked.as_ref().is_some_and(|revision| revision.kind == TrackKind::Ins && revision.author == author);
                if marks.tracked.as_ref().is_some_and(|revision| revision.kind == TrackKind::Del || revision.kind == TrackKind::Ins && !own_insertion)
                    || own_insertion && marks.format_revision.is_some()
                {
                    failure = Some(TrackEditError::DifferentAuthorRevision);
                    break;
                }
                if marks.format_revision.as_ref().is_some_and(|revision| revision.metadata.author != author) {
                    failure = Some(TrackEditError::DifferentAuthorRevision);
                    break;
                }
                if !own_insertion && marks.format_revision.is_none() { needs_revision = true; }
            }
            if failure.is_some() { break; }
        }
        if let Some(error) = failure { self.reject_track_edit(error); return; }
        if !changed { return; }
        if !tracking && targets.iter().any(|(id, range)| self.text_of(*id).is_some_and(|text| text.spans().any(|(span, marks)| {
            if span.start >= range.end || range.start >= span.end || marks.format_revision.is_none() { return false; }
            let mut after = marks.clone(); update(&mut after); after.comment = marks.comment.clone(); after != *marks
        }))) {
            self.reject_track_edit(TrackEditError::Formatting); return;
        }
        let metadata = if tracking && needs_revision {
            let Some(id) = self.allocate_track_id() else { self.reject_track_edit(TrackEditError::Structure); return };
            let revision = self.track_metadata(TrackKind::Ins, id);
            Some(crate::model::RevisionMetadata { id: revision.id, author: revision.author, date: revision.date })
        } else { None };
        self.checkpoint(EditKind::Other);
        for (id, range) in targets {
            // A paragraph that already is as asked for is not written to, nor laid out again.
            let same = |(span, marks): (Range<usize>, &Marks)| span.start >= range.end || range.start >= span.end || { let mut after = marks.clone(); update(&mut after); &after == marks };
            if self.text_of(id).is_some_and(|text| text.spans().all(same)) { continue; }
            if let Some(text) = self.text_mut(id) {
                text.update_marks(range, |marks| {
                    if !tracking || marks.tracked.as_ref().is_some_and(|revision| revision.kind == TrackKind::Ins && revision.author == author) {
                        update(marks);
                    } else {
                        track_format_mutation(marks, metadata.as_ref(), &update);
                    }
                });
            }
        }
    }

    // ---- block selection (behavior-spec §4.4, §4.6, §5.4)

    pub fn in_block_mode(&self) -> bool {
        self.block_sel.is_some()
    }

    pub fn clear_block_sel(&mut self) {
        self.block_sel = None;
    }

    /// Enter block-selection mode on a single block (Esc, handle click).
    pub fn select_block(&mut self, id: BlockId) {
        if id == TITLE || self.block(id).is_none() {
            return;
        }
        self.block_sel = Some(BlockSel { anchor: id, head: id });
        self.cell_sel = None;
    }

    fn select_range(&mut self, anchor: BlockId, head: BlockId) {
        self.block_sel = Some(BlockSel { anchor, head });
        self.cell_sel = None;
    }

    /// Blocks in document order. With `visible`, content hidden by folded
    /// headings is skipped. Grid columns are layout only and never listed.
    pub fn block_order(&self, visible: bool) -> Vec<BlockId> {
        fn walk(blocks: &[Block], visible: bool, out: &mut Vec<BlockId>) {
            let mut hide_below: Option<u8> = None;
            for b in blocks {
                if visible && let Some(level) = hide_below {
                    match b.kind {
                        BlockKind::Heading { level: l, .. } if l <= level => hide_below = None,
                        _ => continue,
                    }
                }
                if !matches!(b.kind, BlockKind::Column { .. }) {
                    out.push(b.id);
                }
                if let BlockKind::Heading { level, .. } = b.kind
                    && b.folded
                {
                    hide_below = Some(level);
                }
                if !(visible && b.folded) {
                    walk(&b.children, visible, out);
                }
                if let BlockKind::Table(t) = &b.kind {
                    for row in &t.rows {
                        for cell in row {
                            walk(&cell.blocks, visible, out);
                        }
                    }
                }
            }
        }
        let mut out = vec![];
        walk(&self.doc.blocks, visible, &mut out);
        out
    }

    /// Nearest enclosing table, if any (block navigation stays inside it).
    /// Tab / Shift+Tab inside a table: caret to the end of the next / previous
    /// cell; Tab in the last cell appends a row. False outside tables.
    pub fn cell_step(&mut self, forward: bool) -> bool {
        let h = self.sel.head;
        let Some(p) = self.path(h.block) else { return false };
        let Some(i) = p.iter().rposition(|s| matches!(s, Seg::Cell(..))) else { return false };
        let Seg::Cell(r, c, _) = p[i] else { return false };
        let tpath = p[..i].to_vec();
        let Some(BlockKind::Table(t)) = block_at(&self.doc.blocks, &tpath).map(|b| &b.kind) else { return false };
        let cells: Vec<(usize, usize)> = t.cells().map(|(ri, ci, _)| (ri, ci)).collect();
        let Some(k) = cells.iter().position(|x| *x == (r, c)) else { return false };
        let target = if forward { cells.get(k + 1).copied() } else { k.checked_sub(1).map(|j| cells[j]) };
        let (tr, tc) = match target {
            Some(x) => x,
            None if forward => {
                if t.has_pending_revisions() { self.reject_track_edit(TrackEditError::PendingRowRevisions); return true; }
                // 修订 has the new row as one that is inserted, or none.
                if self.doc.tracking.enabled && let Some(id) = block_at(&self.doc.blocks, &tpath).map(|b| b.id) { self.table_insert(id, false, t.rows.len()); return true }
                self.checkpoint(EditKind::Other);
                let Some(BlockKind::Table(t)) = block_at_mut(&mut self.doc.blocks, &tpath).map(|b| &mut b.kind) else { return false };
                let n = t.rows.len();
                t.insert_row(n);
                (n, 0)
            }
            None => return true,
        };
        let Some(BlockKind::Table(t)) = block_at(&self.doc.blocks, &tpath).map(|b| &b.kind) else { return false };
        // The cell's last stop: its last block may be a container or hidden under a fold.
        let ids: Vec<BlockId> = t.rows[tr][tc].blocks.iter().map(|b| b.id).collect();
        let inside = inside_of(path_index(&self.doc.blocks), &ids);
        let Some(last) = units(&self.doc).into_iter().rev().find(|u| inside(u.id)).map(|u| u.id) else { return true };
        self.break_coalescing();
        self.sel = Selection::caret(Pos::new(last, self.len_of(last)));
        true
    }

    fn table_scope(&self, id: BlockId) -> Option<BlockId> {
        self.table_scope_at(&self.path(id)?)
    }

    fn table_scope_at(&self, p: &[Seg]) -> Option<BlockId> {
        let i = p.iter().rposition(|s| matches!(s, Seg::Cell(..)))?;
        block_at(&self.doc.blocks, &p[..i]).map(|b| b.id)
    }

    /// The table that holds `id` in its cells and itself sits in `scope`
    /// (the editing scope of a neighbouring block).
    pub(super) fn enclosing_table_in(&self, id: BlockId, scope: Option<BlockId>) -> Option<BlockId> {
        let mut t = self.table_scope(id);
        while let Some(tid) = t {
            let outer = self.table_scope(tid);
            if outer == scope {
                return Some(tid);
            }
            t = outer;
        }
        None
    }

    /// `ids` without the blocks nested inside another of them.
    fn topmost_in(&self, ids: &[BlockId], paths: &HashMap<BlockId, Path>) -> Vec<BlockId> {
        let set: HashSet<&[Seg]> = ids.iter().filter_map(|id| paths.get(id)).map(|p| p.as_slice()).collect();
        ids.iter()
            .filter(|id| paths.get(id).is_some_and(|p| !(1..p.len()).any(|n| set.contains(&p[..n]))))
            .copied()
            .collect()
    }

    /// The selected blocks in document order, top-most only. Passing over a
    /// folded heading also takes the blocks it hides.
    pub fn block_sel_ids(&self) -> Vec<BlockId> {
        let Some(bs) = self.block_sel else { return vec![] };
        let vis = self.block_order(true);
        let (Some(a), Some(h)) = (vis.iter().position(|x| *x == bs.anchor), vis.iter().position(|x| *x == bs.head))
        else {
            return vec![];
        };
        let (s, e) = if a <= h { (a, h) } else { (h, a) };
        let all = self.block_order(false);
        let first = all.iter().position(|x| *x == vis[s]).unwrap();
        // Extend the end over anything hidden behind the last visible block.
        let next_vis = vis.get(e + 1).and_then(|n| all.iter().position(|x| x == n)).unwrap_or(all.len());
        let paths = path_index(&self.doc.blocks);
        let last_path = &paths[&vis[e]];
        let mut end = all.iter().position(|x| *x == vis[e]).unwrap();
        while end + 1 < next_vis {
            // Only absorb hidden blocks; stop at anything outside the last
            // block's container (e.g. leaving a table cell).
            if !covers(&last_path[..last_path.len() - 1], &paths[&all[end + 1]]) {
                break;
            }
            end += 1;
        }
        self.topmost_in(&all[first..=end], &paths)
    }

    /// ↑ / ↓ (and ⌃P / ⌃N) in block mode. `extend` is Shift.
    /// ↓ past the last block focuses the trailing empty line, adding one if
    /// needed (the only way out of a final code block or table).
    pub fn trailing_line(&mut self) -> BlockId {
        if self.guard_pending_moves() { return self.sel.head.block; }
        if let Some(last) = self.doc.blocks.last()
            && matches!(last.kind, BlockKind::Text)
            && last.text.is_empty()
            && last.children.is_empty()
        {
            return last.id;
        }
        self.checkpoint(EditKind::Other);
        let b = Block::text("");
        let id = b.id;
        self.doc.blocks.push(b);
        id
    }

    pub fn block_sel_move(&mut self, down: bool, extend: bool) {
        let Some(bs) = self.block_sel else { return };
        let scope = self.table_scope(bs.head);
        let paths = path_index(&self.doc.blocks);
        let vis: Vec<BlockId> = self
            .block_order(true)
            .into_iter()
            .filter(|id| paths.get(id).and_then(|p| self.table_scope_at(p)) == scope)
            .collect();
        let Some(i) = vis.iter().position(|x| *x == bs.head) else { return };
        // Moving collapses onto the edge of the current range first.
        let ids = self.block_sel_ids();
        let next = if down {
            // Skip descendants of the selection when stepping down.
            let last = if extend { bs.head } else { *ids.last().unwrap_or(&bs.head) };
            let lp = paths.get(&last).cloned().unwrap_or_default();
            let li = vis.iter().position(|x| *x == last).unwrap_or(i);
            vis[li + 1..].iter().copied().find(|id| paths.get(id).is_some_and(|p| extend || !covers(&lp, p)))
        } else {
            let first = if extend { bs.head } else { *ids.first().unwrap_or(&bs.head) };
            let fi = vis.iter().position(|x| *x == first).unwrap_or(i);
            fi.checked_sub(1).map(|k| vis[k])
        };
        match next {
            Some(n) if extend => self.select_range(bs.anchor, n),
            Some(n) => self.select_block(n),
            None if down && !extend && scope.is_none() => {
                let id = self.trailing_line();
                self.block_sel = None;
                self.sel = Selection::caret(Pos::new(id, 0));
            }
            None => {}
        }
    }

    /// ← selects the parent (or folds); → selects the first child (or unfolds).
    pub fn block_sel_horizontal(&mut self, right: bool) {
        let Some(bs) = self.block_sel else { return };
        let id = bs.head;
        let Some(b) = self.block(id) else { return };
        let foldable = self.can_fold(id);
        if right {
            if b.folded {
                self.toggle_fold(id);
            } else if let Some(c) = b.children.iter().find(|c| !matches!(c.kind, BlockKind::Column { .. })).or_else(|| {
                b.children.first().and_then(|col| col.children.first())
            }) {
                let c = c.id;
                self.select_block(c);
            }
        } else if foldable && !b.folded && b.kind.has_text() {
            self.toggle_fold(id);
            self.select_block(id);
        } else {
            let mut p = self.parent_of(id).map(|p| (p.id, matches!(p.kind, BlockKind::Column { .. })));
            // Columns aren't selectable; go to the grid.
            if let Some((pid, true)) = p {
                p = self.parent_of(pid).map(|g| (g.id, false));
            }
            if let Some((pid, _)) = p {
                self.select_block(pid);
            }
        }
    }

    /// ⌘⇧↑ / ⌘⇧↓: select from the current top-level block (within the
    /// enclosing cell, callout, column or quote) to the start / end.
    pub fn block_sel_to_edge(&mut self, down: bool) {
        let cur = self.block_sel.map(|b| b.head).unwrap_or(self.sel.head.block);
        if cur == TITLE {
            let first = self.doc.blocks.first().map(|b| b.id);
            let last = self.doc.blocks.last().map(|b| b.id);
            if let (Some(f), Some(l)) = (first, last) {
                self.select_range(f, l);
            }
            return;
        }
        let Some(p) = self.path(cur) else { return };
        // Container boundary: the deepest cell / callout / column / quote ancestor.
        let mut base = 0;
        for n in (1..p.len()).rev() {
            if matches!(p[n], Seg::Cell(..)) {
                base = n;
                break;
            }
            let anc = block_at(&self.doc.blocks, &p[..n]).unwrap();
            if matches!(anc.kind, BlockKind::Callout { .. } | BlockKind::Column { .. } | BlockKind::Quote) {
                base = n;
                break;
            }
        }
        let top = block_at(&self.doc.blocks, &p[..=base]).unwrap().id;
        let siblings: Vec<BlockId> = match parent_path(&p[..=base]) {
            None => self.doc.blocks.iter().map(|b| b.id).collect(),
            Some(pp) => {
                let parent = block_at(&self.doc.blocks, pp).unwrap();
                match (p[base], &parent.kind) {
                    (Seg::Cell(r, c, _), BlockKind::Table(t)) => t.rows[r][c].blocks.iter().map(|b| b.id).collect(),
                    _ => parent.children.iter().map(|b| b.id).collect(),
                }
            }
        };
        let edge = if down { *siblings.last().unwrap() } else { siblings[0] };
        self.select_range(top, edge);
    }

    /// Shift+↑ at the start of a block / Shift+↓ at its end: switch from a
    /// text selection to selecting blocks.
    pub fn extend_into_blocks(&mut self, down: bool) {
        let id = self.sel.head.block;
        if id == TITLE {
            return;
        }
        self.select_block(id);
        self.block_sel_move(down, true);
    }

    /// Backspace / Delete in block mode.
    pub fn delete_selected_blocks(&mut self) {
        if self.guard_pending_moves() { return; }
        let ids = self.block_sel_ids();
        if ids.is_empty() {
            return;
        }
        if self.doc.tracking.enabled { self.tracked_delete(Area::Blocks(ids), EditKind::Other); return; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let us = self.units();
        let inside = inside_of(path_index(&self.doc.blocks), &ids);
        let first_unit = us.iter().position(|u| inside(u.id));
        let prev = first_unit.and_then(|i| us[..i].iter().rev().find(|u| u.id == TITLE || !inside(u.id)));
        for id in ids.iter().rev() {
            self.remove_subtree(*id);
        }
        self.normalize();
        self.block_sel = None;
        match prev.copied() {
            Some(u) if u.id == TITLE => {
                let first = self.doc.blocks[0].id;
                self.caret_to_start(first);
            }
            Some(u) if u.text => self.sel = Selection::caret(Pos::new(u.id, self.len_of(u.id))),
            Some(u) => {
                self.sel = Selection::caret(Pos::new(u.id, 0));
                self.select_block(u.id);
            }
            None => {
                let first = self.doc.blocks[0].id;
                self.caret_to_start(first);
            }
        }
        self.fix_selection();
    }

    fn caret_to_start(&mut self, id: BlockId) {
        let us = self.units();
        let inside = inside_of(path_index(&self.doc.blocks), &[id]);
        let target = us.iter().find(|u| inside(u.id)).map(|u| u.id).unwrap_or(id);
        self.sel = Selection::caret(Pos::new(target, 0));
    }

    /// Enter in block mode: caret to the end of the last selected text block,
    /// or a new paragraph after the selection.
    pub fn enter_from_block_sel(&mut self) {
        let ids = self.block_sel_ids();
        let Some(last) = ids.last().copied() else { return };
        self.block_sel = None;
        let us = self.units();
        let inside = inside_of(path_index(&self.doc.blocks), &ids);
        let target = us.iter().rev().find(|u| u.text && inside(u.id));
        if let Some(u) = target {
            self.sel = Selection::caret(Pos::new(u.id, self.len_of(u.id)));
        } else {
            self.checkpoint(EditKind::Other);
            let b = Block::text("");
            let id = b.id;
            self.insert_after(last, b);
            self.sel = Selection::caret(Pos::new(id, 0));
        }
    }

    /// ⌘A: block text → enclosing cell / table / callout → whole document.
    pub fn select_all(&mut self) {
        if self.block_sel.is_none() {
            let (s, e) = self.ordered();
            if s.block == e.block && self.text_of(s.block).is_some() {
                let len = self.len_of(s.block);
                if len > 0 && !(s.offset == 0 && e.offset == len) {
                    self.sel = Selection { anchor: Pos::new(s.block, 0), head: Pos::new(s.block, len) };
                    return;
                }
            }
        }
        let current: Vec<BlockId> = if self.block_sel.is_some() {
            self.block_sel_ids()
        } else {
            let (s, e) = self.ordered();
            if s.block == TITLE {
                vec![]
            } else if s.block == e.block {
                vec![s.block]
            } else {
                self.selected_blocks()
            }
        };
        let paths = path_index(&self.doc.blocks);
        let chains: Vec<Vec<Stop>> = current.iter().filter_map(|id| paths.get(id)).map(|p| self.stop_chain(p)).collect();
        let candidates: Vec<Stop> = match chains.first() {
            Some(c) => c.iter().filter(|s| chains.iter().all(|o| o.contains(s))).cloned().collect(),
            None => vec![Stop::Root],
        };
        for stop in candidates {
            let content = self.stop_content(&stop);
            if content != current && !content.is_empty() {
                // Ending on the last visible block still takes in what a
                // folded heading hides after it (block_sel_ids).
                let vis: HashSet<BlockId> = self.block_order(true).into_iter().collect();
                let mut shown = content.iter().filter(|id| vis.contains(id));
                if let Some(&first) = shown.next() {
                    self.select_range(first, shown.next_back().copied().unwrap_or(first));
                    return;
                }
            }
        }
    }

    /// Select-all stops from the block at `path` outward: tables, callouts,
    /// table cells, then the document root. Grids, columns and quotes are
    /// passed through.
    fn stop_chain(&self, path: &[Seg]) -> Vec<Stop> {
        let mut out = vec![];
        for n in (1..=path.len()).rev() {
            let b = block_at(&self.doc.blocks, &path[..n]).unwrap();
            if matches!(b.kind, BlockKind::Table(_) | BlockKind::Callout { .. }) {
                out.push(Stop::Block(b.id));
            }
            if n >= 2
                && let Seg::Cell(r, c, _) = path[n - 1]
            {
                let t = block_at(&self.doc.blocks, &path[..n - 1]).unwrap().id;
                out.push(Stop::Cell(t, r, c));
            }
        }
        out.push(Stop::Root);
        out
    }

    fn stop_content(&self, s: &Stop) -> Vec<BlockId> {
        match *s {
            Stop::Root => self.doc.blocks.iter().map(|b| b.id).collect(),
            Stop::Block(id) => vec![id],
            Stop::Cell(t, r, c) => match self.block(t).map(|b| &b.kind) {
                Some(BlockKind::Table(tb)) => tb.rows[r][c].blocks.iter().map(|b| b.id).collect(),
                _ => vec![],
            },
        }
    }

    // ---- Markdown-style shortcuts (behavior-spec §2)

    /// Blocks in which live Markdown conversion runs: text, headings, lists
    /// and todos (paragraphs inside quotes are plain text blocks).
    fn markdown_enabled(&self, id: BlockId) -> bool {
        id != TITLE
            && self.kind_of(id).is_some_and(|k| {
                matches!(
                    k,
                    BlockKind::Text | BlockKind::Heading { .. } | BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. }
                )
            })
    }

    fn parent_kind_is(&self, id: BlockId, f: fn(&BlockKind) -> bool) -> bool {
        self.parent_of(id).is_some_and(|p| f(&p.kind))
    }

    /// Line-start trigger for `prefix` (text before the caret, trigger
    /// character included). `enter` is true when the trigger is Enter.
    fn block_trigger(&self, id: BlockId, prefix: &str, enter: bool) -> Option<BlockKind> {
        let cur = self.kind_of(id)?;
        let in_cell = self.is_in_table(id);
        let in_quote = self.parent_kind_is(id, |k| matches!(k, BlockKind::Quote));
        let in_callout = self.parent_kind_is(id, |k| matches!(k, BlockKind::Callout { .. }));
        let code = |lang: &str| -> Option<BlockKind> {
            (!lang.contains(char::is_whitespace) && !in_callout)
                .then(|| BlockKind::Code { lang: crate::lang::resolve(lang).into(), caption: None, wrap: false })
        };
        if enter {
            return prefix.strip_prefix("```").and_then(code);
        }
        let body = prefix.strip_suffix(' ')?;
        match body {
            "-" | "*" | "+" => return Some(BlockKind::Bullet),
            "[]" | "[ ]" | "【】" => return Some(BlockKind::Todo { done: false }),
            ">" | "|" | "》" if !in_cell && !in_quote => return Some(BlockKind::Quote),
            _ => {}
        }
        if !body.is_empty() && body.len() <= 9 && body.bytes().all(|c| c == b'#') {
            let level = body.len() as u8;
            if matches!(cur, BlockKind::Heading { level: l, .. } if *l == level) {
                return None;
            }
            return Some(BlockKind::Heading { level, seq_auto: false });
        }
        if let Some(num) = body.strip_suffix('.').or_else(|| body.strip_suffix('。'))
            && !num.is_empty()
            && num.bytes().all(|c| c.is_ascii_digit())
        {
            let n: u32 = num.parse().ok()?;
            // On a heading, "1. " switches on heading auto-numbering instead.
            if let BlockKind::Heading { level, .. } = cur {
                return Some(BlockKind::Heading { level: *level, seq_auto: true });
            }
            return Some(BlockKind::Ordered { seq: (n != 1).then_some(n) });
        }
        if let Some(lang) = body.strip_prefix("```") {
            return code(lang);
        }
        None
    }

    /// Called right after a space was typed.
    pub fn markdown_block_shortcut(&mut self) -> bool {
        self.markdown_block_trigger(false)
    }

    /// Called on Enter before splitting ("```lang" + Enter makes a code block).
    pub fn markdown_enter_shortcut(&mut self) -> bool {
        self.markdown_divider() || self.markdown_block_trigger(true)
    }

    fn markdown_block_trigger(&mut self, enter: bool) -> bool {
        if self.guard_pending_moves() { return false; }
        let p = self.sel.head;
        if !self.sel.is_collapsed() || !self.markdown_enabled(p.block) {
            return false;
        }
        let prefix = self.text_of(p.block).unwrap().text[..p.offset].to_string();
        let Some(kind) = self.block_trigger(p.block, &prefix, enter) else { return false };
        // The trigger character was its own undo step; the conversion is
        // another, so the first ⌘Z restores the literal prefix.
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let t = self.text_mut(p.block).unwrap();
        t.replace(0..p.offset, &RichText::default());
        if matches!(kind, BlockKind::Quote) {
            self.wrap_blocks(&[p.block], kind);
        } else {
            if matches!(kind, BlockKind::Code { .. })
                && let Some(b) = self.block_mut(p.block)
            {
                b.text = RichText::plain(b.text.text.clone());
            }
            self.turn_one(p.block, kind);
        }
        self.normalize();
        self.sel = Selection::caret(Pos::new(p.block, 0));
        true
    }

    /// `---` (on the third dash) and `***` (on space or Enter) at the start of
    /// a line become a divider; text after the caret moves below it.
    pub fn markdown_divider(&mut self) -> bool {
        if self.guard_pending_moves() { return false; }
        let p = self.sel.head;
        if !self.sel.is_collapsed() || !self.markdown_enabled(p.block) || self.is_in_table(p.block) {
            return false;
        }
        let in_callout = self.parent_kind_is(p.block, |k| matches!(k, BlockKind::Callout { .. }));
        let text = &self.text_of(p.block).unwrap().text;
        let head = text[..p.offset].trim_end_matches(' ');
        if in_callout || !matches!(head, "---" | "***") {
            return false;
        }
        let tail = self.text_mut(p.block).unwrap().split_off(p.offset);
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let id = p.block;
        let path = self.path(id).unwrap();
        let (list, i) = container_mut(&mut self.doc.blocks, &path).unwrap();
        let old = std::mem::replace(&mut list[i], Block::new(BlockKind::Divider, RichText::default()));
        let mut nb = Block::new(BlockKind::Text, tail);
        nb.children = old.into_data().children;
        let nid = nb.id;
        list.insert(i + 1, nb);
        self.sel = Selection::caret(Pos::new(nid, 0));
        true
    }

    /// A URL followed by a typed space becomes a link (`http(s)://…`, `www.…`).
    pub fn autolink(&mut self) -> bool {
        if self.guard_pending_moves() { return false; }
        let p = self.sel.head;
        if !self.sel.is_collapsed() || !self.markdown_enabled(p.block) {
            return false;
        }
        let Some(t) = self.text_of(p.block) else { return false };
        let Some(before) = t.text[..p.offset].strip_suffix(' ') else { return false };
        let start = before.rfind(char::is_whitespace).map_or(0, |i| i + 1);
        let word = before[start..].trim_end_matches(|c: char| ".,;:!?)]}'\"。，；：！？）】、".contains(c));
        let lower = word.to_ascii_lowercase();
        let rest = ["https://", "http://", "www."].iter().find_map(|s| lower.strip_prefix(s));
        if !rest.is_some_and(|r| r.len() > 1 && r.contains(|c: char| c.is_alphanumeric())) {
            return false;
        }
        let range = start..start + word.len();
        if t.slice(range.clone()).runs.iter().any(|r| r.marks.link.is_some() || r.marks.code || r.marks.inline.is_some()) {
            return false;
        }
        let href = if lower.starts_with("www.") { format!("https://{word}") } else { word.to_string() };
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.text_mut(p.block).unwrap().update_marks(range, |m| m.link = Some(href.clone()));
        true
    }

    /// Inline Markdown, run after each typed character: the closing delimiter
    /// turns `**x**`, `__x__`, `*x*`, `_x_`, `***x***`, `~~x~~`, `~x~`
    /// (underline) and `` `x` `` into marks, in a fixed priority order.
    pub fn markdown_inline_shortcut(&mut self) -> bool {
        if self.guard_pending_moves() { return false; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        let p = self.sel.head;
        if !self.sel.is_collapsed() || !self.markdown_enabled(p.block) {
            return false;
        }
        let Some(t) = self.text_of(p.block) else { return false };
        let before = &t.text[..p.offset];
        let after = &t.text[p.offset..];
        type Setter = fn(&mut Marks);
        // (delimiter, mark, needs whitespace/line boundary on both sides)
        let rules: [(&str, Setter, bool); 9] = [
            ("***", |m| { m.bold = true; m.italic = true }, false),
            ("___", |m| { m.bold = true; m.italic = true }, true),
            ("**", |m| m.bold = true, false),
            ("__", |m| m.bold = true, true),
            ("*", |m| m.italic = true, false),
            ("_", |m| m.italic = true, true),
            ("~~", |m| m.strike = true, false),
            ("~", |m| m.underline = true, true),
            ("`", |m| m.code = true, false),
        ];
        let boundary = |c: Option<char>| c.is_none_or(char::is_whitespace);
        // `$x$` and `$$x$$` become an inline equation.
        for delim in ["$$", "$"] {
            if !before.ends_with(delim) || t.slice(0..p.offset).runs.last().is_some_and(|r| r.marks.code) {
                continue;
            }
            let inner_end = before.len() - delim.len();
            let Some(open) = before[..inner_end].rfind(delim) else { continue };
            let inner = &before[open + delim.len()..inner_end];
            if inner.trim().is_empty()
                || inner.starts_with('$')
                || inner.ends_with('$')
                || inner.contains(EQUATION)
                || before[..open].ends_with('$')
                || !boundary(before[..open].chars().next_back())
                || !boundary(after.chars().next())
                || t.slice(open..p.offset).runs.iter().any(|r| r.marks.code || r.marks.inline.is_some())
            {
                continue;
            }
            let mut marks = t.marks_at(open + delim.len());
            marks.inline = Some(crate::docxml::to_inline(InlineKind::Equation(inner.to_string())));
            self.checkpoint(EditKind::Other);
            self.break_coalescing();
            let mut ins = RichText::default();
            ins.push(EQUATION, marks);
            let t = self.text_mut(p.block).unwrap();
            t.replace(open..p.offset, &ins);
            self.sel = Selection::caret(Pos::new(p.block, open + EQUATION.len()));
            return true;
        }
        for (delim, set, bounded) in rules {
            if !before.ends_with(delim) {
                continue;
            }
            let inner_end = before.len() - delim.len();
            let Some(open) = before[..inner_end].rfind(delim) else { continue };
            let inner = &before[open + delim.len()..inner_end];
            let dc = delim.chars().next().unwrap();
            if inner.is_empty() || inner.starts_with(char::is_whitespace) || inner.starts_with(dc) || inner.ends_with(dc) {
                continue;
            }
            // The delimiter run must be exactly this long on both ends.
            if before[..open].ends_with(dc) {
                continue;
            }
            if bounded && !(boundary(before[..open].chars().next_back()) && boundary(after.chars().next())) {
                continue;
            }
            if dc != '`' && t.slice(open..inner_end).runs.iter().any(|r| r.marks.code) {
                continue;
            }
            let mut core_inner = t.slice(open + delim.len()..inner_end);
            if core_inner.runs.iter().all(|r| {
                let mut m = r.marks.clone();
                set(&mut m);
                m == r.marks
            }) {
                // Already formatted this way: leave the text alone.
                continue;
            }
            let len = core_inner.len();
            core_inner.update_marks(0..len, set);
            self.checkpoint(EditKind::Other);
            self.break_coalescing();
            let t = self.text_mut(p.block).unwrap();
            t.replace(open..p.offset, &core_inner);
            let end = open + len;
            self.sel = Selection::caret(Pos::new(p.block, end));
            // Typing after the converted span continues unformatted.
            let mut m = self.text_of(p.block).unwrap().marks_at(end);
            m.bold = false;
            m.italic = false;
            m.underline = false;
            m.strike = false;
            m.code = false;
            self.pending_marks = Some(m);
            return true;
        }
        false
    }

    // ---- paste

    /// Paste blocks at the caret. The first pasted paragraph joins the text
    /// before the caret and the text after the caret joins the last one.
    pub fn paste_blocks(&mut self, blocks: Vec<Block>) {
        if blocks_have_row_revisions(&blocks) { self.reject_track_edit(TrackEditError::PendingRowRevisions); return; }
        if self.guard_pending_moves() { return; }
        if crate::move_revision::blocks_present(&blocks) { self.reject_track_edit(TrackEditError::Structure); return; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Structure); return; }
        if blocks.is_empty() {
            return;
        }
        if blocks_have_section_revisions(&blocks) { self.reject_track_edit(TrackEditError::Structure); return; }
        let mut blocks: Vec<Block> = super::clip::settled(&blocks).iter().map(Block::fresh_ids).collect();
        // A 批注 is on one text, and comes only with its note.
        let doc = &self.doc;
        let mut ours = HashMap::default();
        each_text_mut(&mut blocks, &mut |t| for r in &mut t.runs {
            if let Some(id) = r.marks.comment.take_if(|id| !*ours.entry(id.clone()).or_insert_with(|| doc.comments.iter().any(|c| c.id == *id) && comment_anchor(&doc.blocks, id).is_none())) { drop(id); }
        });
        super::fields::number_pasted(&mut blocks, &self.doc);
        self.put_blocks(blocks, false, false);
    }

    /// `blocks`, with ids of their own, at the selection. `nested`: a table may go into a cell.
    pub(super) fn put_blocks(&mut self, mut blocks: Vec<Block>, nested: bool, over: bool) {
        // One table pasted into a table fills its cells.
        if self.paste_table_matrix(&blocks) {
            return;
        }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.cell_sel = None;
        let p = self.delete_selection_inner();
        let is_plain = |b: &Block| matches!(b.kind, BlockKind::Text) && b.children.is_empty();
        if p.block == TITLE {
            // Only the first block's text goes into the title; the rest
            // starts the body.
            let first = blocks.remove(0);
            let text = first.text.plain_text().replace('\n', " ");
            self.text_mut(TITLE).unwrap().insert_plain(p.offset, &text, Marks::default());
            self.sel = Selection::caret(Pos::new(TITLE, p.offset + text.len()));
            let mut prev = TITLE;
            for b in blocks {
                let id = b.id;
                self.insert_after(prev, b);
                prev = id;
            }
            if prev != TITLE {
                self.normalize();
                self.caret_to_end_of(prev);
            }
            return;
        }
        if self.is_code(p.block) {
            // Flattened to plain lines, two spaces per nesting level.
            fn flat(blocks: &[Block], depth: usize, out: &mut Vec<String>) {
                for b in blocks {
                    if b.kind.has_text() {
                        for line in b.text.plain_text().split('\n') {
                            out.push(format!("{}{line}", "  ".repeat(depth)));
                        }
                    }
                    if let BlockKind::Table(t) = &b.kind {
                        for (_, _, c) in t.cells() {
                            flat(&c.blocks, depth, out);
                        }
                    }
                    let nested = b.kind.has_text() && !b.kind.is_container();
                    flat(&b.children, depth + nested as usize, out);
                }
            }
            let mut lines = vec![];
            flat(&blocks, 0, &mut lines);
            let text = lines.join("\n");
            let t = self.text_mut(p.block).unwrap();
            t.insert_plain(p.offset, &text, Marks::default());
            self.sel = Selection::caret(Pos::new(p.block, p.offset + text.len()));
            return;
        }
        // Nothing is left of the paragraphs they go over, the first one's format neither.
        if over && let Some(b) = self.block_mut(p.block).filter(|b| b.kind.has_text() && !b.kind.is_container() && b.text.is_empty() && b.children.is_empty()) {
            (b.kind, b.align, b.bg, b.para, b.ext, b.folded) = (BlockKind::Text, Align::Left, None, Default::default(), None, false);
        }
        if !nested && self.is_in_table(p.block) {
            let n = blocks.len();
            blocks.retain(|b| !matches!(b.kind, BlockKind::Table(_)));
            if blocks.len() < n {
                self.notice = Some("当前位置不支持粘贴表格");
            }
            if blocks.is_empty() {
                return;
            }
        }
        let Some(cur) = self.block(p.block).cloned().filter(|b| b.kind.has_text()) else {
            // Caret on an atomic block: insert after it.
            let mut prev = p.block;
            let last = blocks.last().unwrap().id;
            for b in blocks {
                let id = b.id;
                self.insert_after(prev, b);
                prev = id;
            }
            self.normalize();
            self.caret_to_end_of(last);
            return;
        };
        let tail = self.text_mut(p.block).unwrap().split_off(p.offset);
        // First block merges into the head.
        let mut caret = Pos::new(p.block, p.offset);
        // In an empty paragraph it brings its own format.
        let blank = p.offset == 0 && is_plain(&cur) && (tail.is_empty() || blocks.len() > 1);
        if is_plain(&blocks[0]) && !(blank && super::clip::has_format(&blocks[0])) {
            let first = blocks.remove(0);
            let t = self.text_mut(p.block).unwrap();
            t.append(&first.text);
            caret = Pos::new(p.block, t.len());
        }
        let mut prev = p.block;
        let mut last_inserted = None;
        let head_empty = self.len_of(p.block) == 0;
        for b in blocks {
            let id = b.id;
            self.insert_after(prev, b);
            prev = id;
            last_inserted = Some(id);
        }
        if let Some(last) = last_inserted {
            let last_is_text = self.block(last).is_some_and(|b| b.kind.has_text() && !matches!(b.kind, BlockKind::Code { .. }));
            if last_is_text {
                let len = self.len_of(last);
                self.text_mut(last).unwrap().append(&tail);
                self.take_end(last, p.block);
                caret = Pos::new(last, len);
                // Pasting a non-text first block into an empty paragraph replaces it.
                if head_empty && matches!(cur.kind, BlockKind::Text) && cur.children.is_empty() {
                    self.remove_subtree(p.block);
                }
            } else {
                let tail_empty = tail.is_empty();
                if !tail_empty {
                    let mut nb = Block::new(cur.kind.clone().reset_for_split(), tail);
                    (nb.align, nb.bg, nb.para, nb.ext, nb.paragraph_mark) = (cur.align, cur.bg.clone(), cur.para, cur.ext.as_ref().and_then(|e| e.for_split()), cur.paragraph_mark.clone());
                    self.insert_after(last, nb);
                }
                if head_empty && matches!(cur.kind, BlockKind::Text) && cur.children.is_empty() {
                    self.remove_subtree(p.block);
                }
                if !tail_empty && cur.paragraph_mark.is_some() && let Some(b) = self.block_mut(p.block) { b.paragraph_mark = None; }
                self.normalize();
                self.caret_to_end_of(last);
                return;
            }
            if cur.paragraph_mark.is_some() && let Some(b) = self.block_mut(p.block) { b.paragraph_mark = None; }
        } else {
            self.text_mut(p.block).unwrap().append(&tail);
        }
        self.normalize();
        self.sel = Selection::caret(caret);
    }

    /// Put the caret at the end of the last text unit inside block `id`
    /// (or on it when atomic).
    pub fn caret_to_end_of(&mut self, id: BlockId) {
        let us = units(&self.doc);
        let inside = inside_of(path_index(&self.doc.blocks), &[id]);
        let target = us.iter().rev().find(|u| u.id == id || inside(u.id)).map(|u| u.id);
        // Below a folded heading it has units all the same.
        let target = target.or_else(|| units_of(self.block(id)?).last().map(|u| u.id)).unwrap_or(id);
        let len = self.len_of(target);
        self.sel = Selection::caret(Pos::new(target, len));
    }

    /// Paste plain text: newlines create paragraphs (or stay literal in code).
    pub fn paste_text(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        if self.doc.tracking.enabled {
            if self.block_sel.is_some() {
                self.reject_track_edit(TrackEditError::Structure);
                return;
            }
            if s.contains('\n') && self.sel.head.block != TITLE && !self.is_code(self.sel.head.block) { return self.put_tracked(s.split('\n').map(Block::text).collect()); }
            if s.contains('\n') { self.reject_track_edit(TrackEditError::MultilinePaste); return; }
            self.insert_text(&s);
            return;
        }
        if !s.contains('\n') || self.is_code(self.sel.head.block) {
            self.break_coalescing();
            self.insert_text(&s);
            self.break_coalescing();
            return;
        }
        let blocks: Vec<Block> = s.split('\n').map(Block::text).collect();
        self.paste_blocks(blocks);
    }

    /// Paste plain text as Markdown (behavior-spec §2.5): nothing is parsed
    /// in code or the title, a non-empty target only gets the inline rules
    /// (one paragraph per line), and the target disables the rules for its
    /// own kind.
    pub fn paste_markdown(&mut self, s: &str) {
        if self.guard_pending_moves() { return; }
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        if self.doc.tracking.enabled {
            self.paste_text(&s);
            return;
        }
        let id = self.sel.head.block;
        if id == TITLE || self.is_code(id) {
            return self.paste_text(&s);
        }
        let empty_target = self.sel.is_collapsed() && self.block_sel.is_none() && self.len_of(id) == 0;
        if !empty_target {
            return self.paste_blocks(crate::paste::markdown_inline_lines(&s));
        }
        let kind = self.kind_of(id).cloned();
        let off = crate::paste::Off {
            bullet: matches!(kind, Some(BlockKind::Bullet)),
            ordered: matches!(kind, Some(BlockKind::Ordered { .. })),
            todo: matches!(kind, Some(BlockKind::Todo { .. })),
            quote: self.parent_kind_is(id, |k| matches!(k, BlockKind::Quote)),
            code_divider: self.parent_kind_is(id, |k| matches!(k, BlockKind::Callout { .. })),
            file: false,
        };
        let blocks = crate::paste::markdown_to_blocks(&s, off);
        if blocks.is_empty() {
            return self.paste_text(&s);
        }
        self.paste_blocks(blocks);
    }

    /// Selected content as blocks (for internal copy).
    pub fn selected_blocks_content(&self) -> Vec<Block> {
        let index = block_index(&self.doc);
        if self.block_sel.is_some() {
            return self.block_sel_ids().iter().filter_map(|id| index.get(id).map(|b| (*b).clone())).collect();
        }
        let us = self.units();
        let pos = unit_positions(&us);
        let (s, e) = self.ordered_in(&us);
        let mut out = vec![];
        if s.block == e.block {
            if let Some(t) = self.text_of(s.block) {
                out.push(Block::new(BlockKind::Text, t.slice(s.offset..e.offset)));
            } else if let Some(b) = self.block(s.block) {
                out.push(b.clone());
            }
            return out;
        }
        let (si, ei) = (pos.get(&s.block).copied().unwrap_or(0), pos.get(&e.block).copied().unwrap_or(0));
        // Selected part of a block's own text (cf. `range_in`).
        let range = |id: BlockId, len: usize| {
            let i = *pos.get(&id)?;
            (si..=ei).contains(&i).then_some((if i == si { s.offset } else { 0 })..(if i == ei { e.offset } else { len }))
        };
        for id in self.selected_blocks() {
            let Some(b) = index.get(&id) else { continue };
            let mut b = (*b).clone();
            if let Some(r) = range(id, b.text.len()) {
                b.text = b.text.slice(r);
            }
            // Trim children that fall after the selection end.
            prune_after(&mut b, e, &pos);
            out.push(b);
        }
        out
    }
}

/// A column goes once its last block does, and the
/// others share its width in proportion.
pub const MAX_COLUMNS: usize = 10;
pub const MIN_COLUMN_RATIO: f32 = 1. / 24.;

fn drop_empty_columns(cols: &mut Vec<Block>) {
    let ratio = |b: &Block| if let BlockKind::Column { ratio } = b.kind { ratio } else { 0. };
    let total: f32 = cols.iter().map(ratio).sum();
    let gone: f32 = cols.iter().filter(|c| c.children.is_empty()).map(ratio).sum();
    if cols.iter().all(|c| !c.children.is_empty()) {
        return;
    }
    cols.retain(|c| !c.children.is_empty());
    let left = total - gone;
    for c in cols.iter_mut() {
        if let BlockKind::Column { ratio } = &mut c.kind
            && left > 0.
        {
            *ratio /= left;
        }
    }
}

fn prune_after(b: &mut Block, end: Pos, pos: &HashMap<BlockId, usize>) {
    let ei = pos.get(&end.block).copied().unwrap_or(usize::MAX);
    fn walk(list: &mut Vec<Block>, ei: usize, end: Pos, pos: &HashMap<BlockId, usize>) {
        list.retain(|c| pos.get(&c.id).is_none_or(|i| *i <= ei));
        for c in list.iter_mut() {
            if c.id == end.block {
                c.text = c.text.slice(0..end.offset.min(c.text.len()));
            }
            walk(&mut c.children, ei, end, pos);
        }
    }
    walk(&mut b.children, ei, end, pos);
}

impl BlockKind {
    /// Kind for the second half when a block is split in the middle.
    pub fn reset_for_split(self) -> BlockKind {
        match self {
            BlockKind::Ordered { .. } => BlockKind::Ordered { seq: None },
            BlockKind::Todo { .. } => BlockKind::Todo { done: false },
            k => k,
        }
    }
}

/// Ordered list numbering: number for each Ordered block given its siblings.
pub fn ordered_number(siblings: &[Block], index: usize) -> u32 {
    let mut n = 0u32;
    let mut i = index as isize;
    // Walk back to the start of the run of ordered items.
    while i >= 0 {
        match siblings[i as usize].kind {
            BlockKind::Ordered { seq } => {
                if let Some(s) = seq {
                    return s.saturating_add(n);
                }
                n += 1;
            }
            _ => break,
        }
        i -= 1;
    }
    n
}

/// Numbers of the auto-numbered headings (`seq="auto"`): "1." at the outer
/// depth, "1.2.3" below. Each container (page, callout, grid column, table
/// cell) counts on its own, and its depths are the heading levels it uses,
/// in order, so h2 + h4 number 1. / 1.1.
pub fn heading_orders(blocks: &[Block]) -> HashMap<BlockId, String> {
    fn gather<'a>(list: &'a [Block], run: &mut Vec<(BlockId, u8)>, containers: &mut Vec<&'a [Block]>) {
        for b in list {
            match &b.kind {
                BlockKind::Heading { level, seq_auto: true } => run.push((b.id, *level)),
                BlockKind::Callout { .. } | BlockKind::Column { .. } => {
                    containers.push(&b.children);
                    continue;
                }
                BlockKind::Table(t) => t.rows.iter().flatten().for_each(|c| containers.push(&c.blocks)),
                _ => {}
            }
            gather(&b.children, run, containers);
        }
    }
    let mut out = HashMap::default();
    let mut containers = vec![blocks];
    while let Some(list) = containers.pop() {
        let mut run = vec![];
        gather(list, &mut run, &mut containers);
        let mut levels: Vec<u8> = run.iter().map(|r| r.1).collect();
        levels.sort_unstable();
        levels.dedup();
        let mut o: Vec<u32> = vec![];
        for (id, level) in run {
            let d = levels.iter().position(|l| *l == level).unwrap_or(0) + 1;
            if o.len() < d {
                o.resize(d, 1);
            } else {
                o.truncate(d);
                o[d - 1] += 1;
            }
            let s = if d == 1 { format!("{}.", o[0]) } else { o.iter().map(u32::to_string).collect::<Vec<_>>().join(".") };
            out.insert(id, s);
        }
    }
    out
}

/// Marker text for an ordered item at nesting `depth` (1. → a. → i.).
pub fn ordered_marker(n: u32, depth: usize) -> String {
    match depth % 3 {
        0 => format!("{n}."),
        1 => format!("{}.", alpha(n)),
        // As far as Word goes; a file can ask for any number.
        2 if n < 0x8000 => format!("{}.", roman(n)),
        _ => format!("{n}."),
    }
}

fn alpha(mut n: u32) -> String {
    let mut s = vec![];
    while n > 0 {
        n -= 1;
        s.push((b'a' + (n % 26) as u8) as char);
        n /= 26;
    }
    s.iter().rev().collect()
}

fn roman(mut n: u32) -> String {
    const T: [(u32, &str); 13] = [
        (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"),
        (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i"),
    ];
    let mut s = String::new();
    for (v, r) in T {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_inherits_inline_typing_marks_and_history_restores_empty_style() {
        let marks=Marks {size:Some(40.),font:Some("Times New Roman".into()),color_hex:Some(0xFF0000),bold:true,italic:true,underline:true,strike:true,..Default::default()};let mut text=RichText::default();text.push("WRITER-RED-544",marks.clone());let b=Block::new(BlockKind::Text,text);let id=b.id;let mut c=Core::new(Document {blocks:vec![b],..Default::default()});c.sel=Selection::caret(Pos::new(id,c.len_of(id)));c.enter();assert_eq!(c.pending_marks,Some(marks.clone()));assert_eq!(c.doc.blocks.len(),2);c.insert_text("Serif Style X2");assert_eq!(c.doc.blocks[1].text.marks_at(1),marks);assert!(c.undo());assert!(c.doc.blocks[1].text.is_empty());assert_eq!(c.pending_marks,Some(marks.clone()));assert!(c.undo());assert_eq!(c.doc.blocks.len(),1);assert_eq!(c.pending_marks,None);assert!(c.redo());assert_eq!(c.pending_marks,Some(marks.clone()));assert!(c.redo());assert_eq!(c.doc.blocks[1].text.marks_at(1),marks);
        c.sel=Selection::caret(Pos::new(id,0));c.enter();assert_eq!(c.doc.blocks.len(),3);assert_eq!(c.doc.blocks[1].text.text,"WRITER-RED-544");
    }

    fn doc(xml: &str) -> Core {
        Core::new(crate::docxml::parse(xml).unwrap())
    }

    fn xml(c: &Core) -> String {
        crate::docxml::serialize(&c.doc)
    }

    fn id(c: &Core, n: usize) -> BlockId {
        c.units()[n].id
    }

    fn folded_raw_selection(reverse: bool) -> (Core, Selection, BlockId) {
        let mut c = doc(r#"<title>t</title><p>root before</p><h1>Folded region</h1><table><colgroup><col width="100"/><col width="100"/></colgroup><thead><tr><th><p>cell text</p></th><th><markdown-source>&lt;div&gt;raw&lt;/div&gt;</markdown-source></th></tr></thead><tbody><tr><td><p>body one</p></td><td><p>body two</p></td></tr></tbody></table><h1>Visible</h1><p>outside</p>"#);
        let root = c.doc.blocks[0].id;
        let heading = c.doc.blocks[1].id;
        let table = match &c.doc.blocks[2].kind {
            BlockKind::Table(table) => table,
            _ => unreachable!(),
        };
        let text = table.rows[0][0].blocks[0].id;
        let raw = table.rows[0][1].blocks[0].id;
        let cell = |id| c.path(id).unwrap().into_iter().find_map(|seg| match seg {
            Seg::Cell(row, column, _) => Some((row, column)),
            _ => None,
        }).unwrap();
        assert_ne!(cell(text), cell(raw));
        assert!(matches!(&c.block(raw).unwrap().kind, BlockKind::Raw { tag, .. } if tag == "markdown-source"));
        let initial = if reverse {
            Selection { anchor: Pos::new(raw, 0), head: Pos::new(text, 4) }
        } else {
            Selection { anchor: Pos::new(text, 4), head: Pos::new(raw, 0) }
        };
        let units = c.units();
        let text_scope = units.iter().find(|u| u.id == text).unwrap().scope;
        let raw_scope = units.iter().find(|u| u.id == raw).unwrap().scope;
        assert_eq!(text_scope, raw_scope);
        assert!(text_scope.is_some());
        c.sel = initial;
        c.fix_selection();
        assert_eq!(c.sel, initial);

        assert!(c.set_tracking(true, "Selection regression"));
        c.sel = Selection::caret(Pos::new(root, 0));
        c.toggle_fold(heading);
        assert!(c.is_hidden(text));
        assert!(c.is_hidden(raw));
        assert!(c.undo());
        assert!(c.block(raw).is_some());
        assert!(c.text_of(raw).is_none());
        c.reveal_caret();
        (c, initial, raw)
    }

    #[test]
    fn undo_reveal_preserves_hidden_atomic_head() {
        let (c, initial, raw) = folded_raw_selection(false);
        assert!(c.block(raw).is_some());
        assert_eq!(c.sel, initial);
    }

    #[test]
    fn undo_reveal_preserves_hidden_atomic_anchor() {
        let (c, initial, raw) = folded_raw_selection(true);
        assert!(c.block(raw).is_some());
        assert_eq!(c.sel, initial);
    }

    #[test]
    fn fix_selection_falls_back_when_atomic_endpoint_was_deleted() {
        let mut c = doc(r#"<title>t</title><p>root</p><markdown-source>&lt;div&gt;raw&lt;/div&gt;</markdown-source>"#);
        let root = c.units()[1].id;
        let raw = c.doc.blocks[1].id;
        c.sel = Selection::caret(Pos::new(raw, 0));
        c.delete_forward();
        assert!(c.block(raw).is_none());
        c.sel = Selection::caret(Pos::new(raw, 0));
        c.fix_selection();
        assert_eq!(c.sel, Selection::caret(Pos::new(root, 0)));
    }

    #[test]
    fn a_selection_whose_one_end_is_gone_stays_out_of_tables() {
        let (table, text) = (crate::legacy::table_block(vec![vec!["cell".into()]]), Block::text("text"));
        let (id, gone) = (text.id, Block::text("gone").id);
        let mut c = Core::new(Document { blocks: vec![table, text], ..Default::default() });
        for (anchor, head) in [(Pos::new(gone, 1), Pos::new(id, 2)), (Pos::new(id, 2), Pos::new(gone, 1))] {
            c.sel = Selection { anchor, head };
            c.fix_selection();
            assert_eq!(c.sel, Selection::caret(Pos::new(id, 2)));
        }
    }

    #[test]
    fn fix_selection_falls_back_for_existing_container_endpoints() {
        let mut c = doc("<title>t</title><p>root</p><blockquote><p>quote</p></blockquote><table><tr><td><p>cell</p></td></tr></table>");
        let root = c.units()[1].id;
        let containers = [c.doc.blocks[1].id, c.doc.blocks[2].id];
        for container in containers {
            assert!(c.path(container).is_some());
            assert!(!c.units().iter().any(|u| u.id == container));
            c.sel = Selection::caret(Pos::new(container, 0));
            c.fix_selection();
            assert_eq!(c.sel, Selection::caret(Pos::new(root, 0)));
        }
    }

    #[test]
    fn page_state_initialization_restore_and_interleaved_history() {
        let default = Core::new(Document::default());
        assert_eq!(default.page_state(), &PageState::default());
        assert!(default.undo.is_empty());
        assert!(!default.dirty);

        let mut setup = PageSetup::default();
        setup.portrait = false;
        setup.header.text = "runtime header".into();
        setup.custom_paper_mm = Some((210., 297.));
        let initial = PageState::new(setup.clone());
        let mut c = Core::with_page_state(crate::docxml::parse("<title>t</title><p></p>").unwrap(), setup.clone());
        assert_eq!(c.page_state(), &initial);
        assert!(c.undo.is_empty());
        assert!(c.redo.is_empty());
        assert!(!c.dirty);

        let p = id(&c, 1);
        c.sel = Selection::caret(Pos::new(p, 0));
        c.insert_text("A");
        let mut next = setup.clone();
        next.margins.left += 5.;
        assert!(c.set_page_state(next.clone()));
        c.insert_text("C");
        assert_eq!(c.text_of(p).unwrap().text, "AC");
        assert_eq!(c.page_state().setup(), &next);

        assert!(c.undo());
        assert_eq!(c.text_of(p).unwrap().text, "A");
        assert_eq!(c.page_state().setup(), &next);
        assert!(c.undo());
        assert_eq!(c.text_of(p).unwrap().text, "A");
        assert_eq!(c.page_state(), &initial);
        assert!(c.undo());
        assert_eq!(c.text_of(p).unwrap().text, "");
        assert_eq!(c.page_state(), &initial);

        assert!(c.redo());
        assert_eq!(c.text_of(p).unwrap().text, "A");
        assert!(c.redo());
        assert_eq!(c.page_state().setup(), &next);
        assert!(c.redo());
        assert_eq!(c.text_of(p).unwrap().text, "AC");
        assert_eq!(c.page_state().setup(), &next);

        let page_state = c.page_state().clone();
        c.restore(crate::docxml::parse("<title>restored</title><p>new</p>").unwrap());
        assert_eq!(c.page_state(), &page_state);
        assert!(!c.dirty);
    }

    #[test]
    fn page_state_transactions_reject_tracking_and_preserve_noop_redo() {
        let mut c = doc("<title>t</title><p>body</p>");
        let mut landscape = c.page_state().setup().clone();
        landscape.portrait = false;
        assert!(c.set_page_state(landscape));
        assert!(c.undo());
        assert_eq!(c.redo.len(), 1);
        c.dirty = false;
        let state = c.page_state().clone();
        assert!(!c.set_page_state(state.setup().clone()));
        assert!(!c.dirty);
        assert_eq!(c.redo.len(), 1);
        assert_eq!(c.page_state(), &state);

        let tracked = Document {
            tracking: TrackSettings { enabled: true, author: "Local Author".into() },
            ..Default::default()
        };
        let mut c = Core::new(tracked);
        let mut changed = c.page_state().setup().clone();
        changed.portrait = false;
        assert!(!c.set_page_state(changed));
        assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
        assert!(c.undo.is_empty());
        assert!(!c.dirty);
    }

    #[test]
    fn custom_paper_setup_changes_are_undoable_and_noop_preserves_redo() {
        let setup = PageSetup::default();
        let custom = Some((211.234, 298.765));
        let mut custom_setup = setup.clone();
        custom_setup.custom_paper_mm = custom;
        let mut c = Core::with_page_state(doc("<title>t</title><p>body</p>").doc, setup.clone());
        assert!(!c.dirty);
        assert!(c.set_page_state(custom_setup.clone()));
        assert_eq!(c.page_state().setup(), &custom_setup);
        assert_eq!(c.page_state().custom_paper_mm(), custom);
        assert!(c.set_page_state(setup.clone()));
        assert_eq!(c.page_state().setup(), &setup);
        assert_eq!(c.page_state().custom_paper_mm(), None);

        assert!(c.undo());
        assert_eq!(c.page_state().setup(), &custom_setup);
        assert_eq!(c.page_state().custom_paper_mm(), custom);
        assert!(c.undo());
        assert_eq!(c.page_state().setup(), &setup);
        assert_eq!(c.page_state().custom_paper_mm(), None);
        assert!(c.redo());
        assert_eq!(c.page_state().custom_paper_mm(), custom);
        assert_eq!(c.page_state().setup(), &custom_setup);
        assert!(c.redo());
        assert_eq!(c.page_state().custom_paper_mm(), None);
        assert_eq!(c.page_state().setup(), &setup);

        assert!(c.undo());
        c.dirty = false;
        let redo_len = c.redo.len();
        assert!(!c.set_page_state(custom_setup.clone()));
        assert!(!c.dirty);
        assert_eq!(c.redo.len(), redo_len);
        assert_eq!(c.page_state().setup(), &custom_setup);
        assert_eq!(c.page_state().custom_paper_mm(), custom);
        assert!(c.redo());
        assert_eq!(c.page_state().custom_paper_mm(), None);
        assert_eq!(c.page_state().setup(), &setup);
    }

    #[test]
    fn orientation_and_page_number_edits_keep_custom_paper_setup() {
        let mut setup = PageSetup::default();
        setup.custom_paper_mm = Some((211.234, 298.765));
        let portrait = setup.size_mm();
        let mut core = Core::with_page_state(doc("<title>t</title><p>body</p>").doc, setup.clone());

        setup.portrait = false;
        assert!(core.set_page_state(setup.clone()));
        assert_eq!(core.page_state().setup().custom_paper_mm, Some((211.234, 298.765)));
        assert_eq!(core.page_state().setup().size_mm(), (portrait.1, portrait.0));

        setup.footer.page_number = false;
        assert!(core.set_page_state(setup.clone()));
        assert_eq!(core.page_state().setup().custom_paper_mm, Some((211.234, 298.765)));
        assert_eq!(core.page_state().setup().size_mm(), (portrait.1, portrait.0));
    }

    #[test]
    fn setup_custom_dimensions_are_the_only_page_state_source() {
        let mut old = PageSetup::default();
        old.custom_paper_mm = Some((205.12, 290.23));
        let mut core = Core::with_page_state(Document::default(), old.clone());
        let mut updated = old.clone();
        updated.custom_paper_mm = Some((223.45, 311.67));
        assert!(core.set_page_state(updated.clone()));
        assert_eq!(core.page_state().setup(), &updated);
        assert!(core.set_page_state(PageSetup::default()));
        assert_eq!(core.page_state().custom_paper_mm(), None);
    }

    #[test]
    fn invalid_custom_paper_is_rejected_at_edit_boundaries() {
        let section = Block::new(BlockKind::Section { setup: Box::new(PageSetup::default()), raw: "raw".into(), source_hf_refs: None }, RichText::default());
        let section_id = section.id;
        let mut core = Core::new(Document { blocks: vec![section], ..Default::default() });
        let before = core.page_state().clone();
        let mut invalid = before.setup().clone();
        invalid.custom_paper_mm = Some((f32::INFINITY, 200.));
        assert!(!core.set_page_state(invalid.clone()));
        assert_eq!(core.take_track_error(), Some(TrackEditError::InvalidPageSetup));
        assert_eq!(core.page_state(), &before);
        assert!(core.undo.is_empty());
        assert!(!core.dirty);
        assert!(!core.set_section_page(section_id, invalid));
        assert_eq!(core.take_track_error(), Some(TrackEditError::InvalidPageSetup));
        assert_eq!(core.section_setup(section_id), Some(PageSetup::default()));
        assert!(matches!(&core.block(section_id).unwrap().kind, BlockKind::Section { raw, .. } if raw == "raw"));
    }

    #[test]
    fn initialized_zero_margins_allow_orientation_history() {
        let mut setup = PageSetup::default();
        setup.margins.top = 0.;
        setup.margins.bottom = 0.;
        let mut c = Core::with_page_state(Document::default(), setup.clone());
        assert!(c.undo.is_empty());
        assert!(!c.dirty);

        let mut landscape = setup.clone();
        landscape.portrait = false;
        assert!(c.set_page_state(landscape));
        assert!(c.undo());
        assert_eq!(c.page_state().setup(), &setup);
        assert!(c.redo());
        assert!(!c.page_state().setup().portrait);
    }

    /// What a snapshot takes that shares nothing with a later one.
    fn snapshot_bytes(doc: &Document, state: &PageState) -> usize {
        own_bytes(doc) + held_bytes((doc, state), (&Document::default(), &PageState::default()))
    }

    /// An undo step costs what it changed: the paragraphs it leaves alone are the
    /// same ones, so long documents keep as many steps as short ones.
    #[test]
    fn undo_steps_share_unchanged_blocks() {
        let blocks: Vec<Block> = (0..3000).map(|i| Block::text(&format!("{i} {}", "long ".repeat(200)))).collect();
        let whole = blocks.iter().map(block_bytes).sum::<usize>();
        let mut c = Core::new(Document { blocks, ..Default::default() });
        for i in 0..200 {
            c.sel = Selection::caret(Pos::new(c.doc.blocks[i * 7].id, 0));
            c.insert_text("x");
        }
        assert_eq!(c.undo.len(), 200);
        assert!(whole * 100 > UNDO_BYTES, "as whole copies they would not all be kept");
        let total: usize = c.undo.iter().map(|s| s.bytes + s.held).sum();
        assert!(total < 12 * whole / 5, "{total} bytes for 200 steps in a document of {whole}");
        for (i, s) in c.undo.iter().enumerate() {
            let next = c.undo.get(i + 1).map_or(&c.doc, |s| &s.doc);
            let own: Vec<usize> = (0..3000).filter(|&k| !s.doc.blocks[k].same(&next.blocks[k])).collect();
            assert_eq!(own, [i * 7], "step {i}");
        }
        while c.undo() {}
        assert!(c.doc.blocks.iter().all(|b| !b.text.text.contains('x')));
        assert_eq!(c.redo.len(), 200);
        while c.redo() {}
        assert_eq!(c.doc.blocks.iter().filter(|b| b.text.text.starts_with('x')).count(), 200);
        assert!(c.undo.iter().zip(c.undo.iter().skip(1)).all(|(s, next)| s.held == held_bytes((&s.doc, &s.page_state), (&next.doc, &next.page_state)) && s.held < 4096));
    }

    /// Blocks in tables and callouts are shared one by one as well, and what a step
    /// holds counts only the ones that are its own.
    #[test]
    fn held_bytes_leave_out_what_nested_blocks_share() {
        let mut table = crate::legacy::table_block(vec![vec!["a".into(), "b".repeat(50_000)]]);
        let mut old = Document { blocks: vec![Block::text(&"c".repeat(50_000)), table.clone()], ..Default::default() };
        let state = PageState::default();
        if let BlockKind::Table(t) = &mut table.kind { t.rows[0][0].blocks[0].text.push("!", Marks::default()); }
        let new = Document { blocks: vec![old.blocks[0].clone(), table], ..Default::default() };
        assert!(held_bytes((&old, &state), (&new, &state)) < 5_000);
        old.blocks[0].text.push("!", Marks::default());
        assert!((50_000..60_000).contains(&held_bytes((&old, &state), (&new, &state))));
        assert_eq!(held_bytes((&new, &state), (&new, &PageState::default())), page_setup_bytes(state.setup()));
    }

    #[test]
    fn page_state_snapshot_bytes_and_title_updates_cover_history() {
        let doc = Document::default();
        let mut empty_setup = PageSetup::default();
        empty_setup.header.align.clear();
        empty_setup.header_even.align.clear();
        empty_setup.footer.align.clear();
        empty_setup.footer_even.align.clear();
        let empty = PageState::new(empty_setup);
        let mut setup = PageSetup::default();
        setup.header.text = "header".into();
        setup.header_even.text = "even header".into();
        setup.footer.text = "footer".into();
        setup.footer_even.text = "even footer".into();
        setup.header.align = "header-align".into();
        setup.header_even.align = "header-even-align".into();
        setup.footer.align = "footer-align".into();
        setup.footer_even.align = "footer-even-align".into();
        let state = PageState::new(setup.clone());
        let extra=page_setup_bytes(state.setup())-page_setup_bytes(empty.setup());
        assert_eq!(snapshot_bytes(&doc, &state) - snapshot_bytes(&doc, &empty), extra);

        let block = Block::text("");
        let id = block.id;
        let mut c = Core::with_page_state(Document { blocks: vec![block], ..Default::default() }, setup);
        c.sel = Selection::caret(Pos::new(id, 0));
        c.insert_text("A");
        let mut changed = c.page_state().setup().clone();
        changed.header.text.push('!');
        assert!(c.set_page_state(changed));
        assert!(c.undo());
        c.receive_file_title("Renamed");
        assert!(c.undo.iter().chain(c.redo.iter()).all(|s| s.bytes == own_bytes(&s.doc)));
        assert!(c.undo.iter().chain(c.redo.iter()).all(|s| s.doc.title.text == "Renamed"));
        assert_eq!(c.page_state().setup().header.text, "header");
    }

    #[test]
    fn snapshot_bytes_count_global_and_section_header_footer_images_and_first_stories() {
        fn populated_setup(prefix:&str)->PageSetup {
            let story=|name:&str| {
                let mut src=String::with_capacity(1024);
                src.push_str("data:image/png;base64,");src.push_str(name);src.extend(std::iter::repeat_n('x',900));
                crate::page::HeaderFooter {text:format!("{prefix} {name}"),align:format!("{prefix}-{name}"),images:vec![crate::page::HeaderFooterImage {offset:0,src,width:None,height:None,crop:None}],..Default::default()}
            };
            let mut setup=PageSetup::default();
            setup.header=story("header");setup.header_even=story("header-even");setup.footer=story("footer");setup.footer_even=story("footer-even");
            setup.header_first=Some(story("header-first"));setup.footer_first=Some(story("footer-first"));
            setup
        }
        fn allocation(setup:&PageSetup)->usize {
            let mut stories=vec![&setup.header,&setup.header_even,&setup.footer,&setup.footer_even];
            stories.extend(setup.header_first.iter());stories.extend(setup.footer_first.iter());
            stories.into_iter().map(|hf|hf.text.capacity()+hf.align.capacity()+hf.images.capacity()*std::mem::size_of::<crate::page::HeaderFooterImage>()+hf.images.iter().map(|image|image.src.capacity()).sum::<usize>()).sum()
        }
        let mut empty_setup=PageSetup::default();
        for hf in [&mut empty_setup.header,&mut empty_setup.header_even,&mut empty_setup.footer,&mut empty_setup.footer_even] {hf.text.clear();hf.align.clear();}
        empty_setup.header_first=None;empty_setup.footer_first=None;
        let global=populated_setup("global");
        let empty_state=PageState::new(empty_setup.clone());let filled_state=PageState::new(global.clone());
        let empty_doc=Document::default();
        let global_delta=snapshot_bytes(&empty_doc,&filled_state)-snapshot_bytes(&empty_doc,&empty_state);
        let global_expected=allocation(filled_state.setup())-allocation(empty_state.setup());
        assert!(global_delta>=global_expected,"global stories: estimated {global_delta}, expected at least {global_expected}");

        let section_doc=|setup:PageSetup| {
            let section=Block::new(BlockKind::Section {setup:Box::new(setup),raw:String::new(),source_hf_refs:None},RichText::default());
            Document {blocks:vec![section],..Default::default()}
        };
        let empty_section=section_doc(empty_setup.clone());let filled_section=section_doc(populated_setup("section"));
        let section_delta=snapshot_bytes(&filled_section,&empty_state)-snapshot_bytes(&empty_section,&empty_state);
        let section_expected=allocation(&populated_setup("section"))-allocation(&empty_setup);
        assert!(section_delta>=section_expected,"section stories: estimated {section_delta}, expected at least {section_expected}");
    }

    #[test]
    fn undo_budget_evicts_with_bounded_header_footer_image_snapshots() {
        let mut setup=PageSetup::default();
        let mut source=String::with_capacity(2048);source.push_str("data:image/png;base64,");source.extend(std::iter::repeat_n('a',1900));
        setup.header_first=Some(crate::page::HeaderFooter {images:vec![crate::page::HeaderFooterImage {offset:0,src:source,width:None,height:None,crop:None}],..Default::default()});
        let doc=Document::default();let core=Core::with_page_state(doc.clone(),setup);
        let bytes=Snapshot::new(doc.clone(),core.sel,None,core.page_state.clone(),None).bytes;
        let mut history=std::collections::VecDeque::new();
        for _ in 0..=UNDO_MIN_STEPS {
            history.push_back(std::sync::Arc::new(Snapshot::new(doc.clone(),core.sel,None,core.page_state.clone(),None)));
        }
        assert!(history.iter().all(|snapshot|snapshot.bytes==bytes));
        trim_undo_history(&mut history,UNDO_STEPS,bytes*UNDO_MIN_STEPS,UNDO_MIN_STEPS);
        assert_eq!(history.len(),UNDO_MIN_STEPS);
        assert!(history.iter().map(|snapshot|snapshot.bytes).sum::<usize>()<=bytes*UNDO_MIN_STEPS);
    }

    #[test]
    fn header_footer_history_is_coalesced_and_separate_from_body_typing() {
        let mut c = doc("<title>t</title><p></p>");
        let p = id(&c, 1);
        c.sel = Selection::caret(Pos::new(p, 0));
        c.insert_text("A");
        c.break_coalescing();
        assert!(c.insert_header_footer_text(HeaderFooterSlot::Header, "1"));
        assert!(c.insert_header_footer_text(HeaderFooterSlot::Header, "2"));
        c.break_coalescing();
        assert!(c.insert_header_footer_text(HeaderFooterSlot::Footer, "F"));
        assert!(c.delete_header_footer_text(HeaderFooterSlot::Header));
        assert!(c.delete_header_footer_text(HeaderFooterSlot::Header));
        assert_eq!(c.page_state().setup().header.text, "");
        assert_eq!(c.page_state().setup().footer.text, "F");

        assert!(c.undo());
        assert_eq!(c.page_state().setup().header.text, "12");
        assert!(c.undo());
        assert_eq!(c.page_state().setup().footer.text, "");
        assert!(c.undo());
        assert_eq!(c.page_state().setup().header.text, "");
        assert_eq!(c.text_of(p).unwrap().text, "A");
        assert!(c.undo());
        assert_eq!(c.text_of(p).unwrap().text, "");
        assert!(c.redo());
        assert_eq!(c.text_of(p).unwrap().text, "A");
        assert!(c.redo());
        assert_eq!(c.page_state().setup().header.text, "12");
        assert!(c.redo());
        assert_eq!(c.page_state().setup().footer.text, "F");
        assert!(c.redo());
        assert_eq!(c.page_state().setup().header.text, "");
    }

    #[test]
    fn section_header_footer_set_read_and_edit_are_scoped_and_undoable() {
        let mut global = PageSetup::default();
        global.header.text = "Global".into();
        let mut first_setup = PageSetup::default();
        first_setup.header.text = "First".into();
        let first = Block::new(BlockKind::Section { setup: Box::new(first_setup), raw: "raw".into(), source_hf_refs: None }, RichText::default());
        let first_id = first.id;
        let mut second_setup = PageSetup::default();
        second_setup.header.text = "Second".into();
        let second = Block::new(BlockKind::Section { setup: Box::new(second_setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let second_id = second.id;
        let mut c = Core::with_page_state(Document { blocks: vec![first, second], ..Default::default() }, global);

        assert_eq!(c.header_footer_text_for(Some(first_id), HeaderFooterSlot::Header), Some("First"));
        assert!(c.set_header_footer_text_for(Some(first_id), HeaderFooterSlot::Header, "Changed"));
        assert!(c.insert_header_footer_text_for(Some(first_id), HeaderFooterSlot::Header, "!"));
        assert!(c.delete_header_footer_text_for(Some(first_id), HeaderFooterSlot::Header));
        assert_eq!(c.header_footer_text_for(Some(first_id), HeaderFooterSlot::Header), Some("Changed"));
        assert_eq!(c.page_state().setup.header.text, "Global");
        assert_eq!(c.header_footer_text_for(Some(second_id), HeaderFooterSlot::Header), Some("Second"));
        assert!(matches!(&c.block(first_id).unwrap().kind, BlockKind::Section { raw, .. } if raw.is_empty()));

        assert!(c.undo());
        assert_eq!(c.header_footer_text_for(Some(first_id), HeaderFooterSlot::Header), Some("Changed!"));
        assert!(c.undo());
        assert_eq!(c.header_footer_text_for(Some(first_id), HeaderFooterSlot::Header), Some("Changed"));
        assert!(c.undo());
        assert_eq!(c.header_footer_text_for(Some(first_id), HeaderFooterSlot::Header), Some("First"));
    }

    #[test]
    fn header_footer_history_does_not_coalesce_across_slots() {
        let mut c = Core::new(Document::default());
        assert!(c.insert_header_footer_text(HeaderFooterSlot::Header, "H"));
        assert!(c.insert_header_footer_text(HeaderFooterSlot::HeaderEven, "E"));
        assert_eq!(c.page_state().setup().header.text, "H");
        assert_eq!(c.page_state().setup().header_even.text, "E");
        assert!(c.undo());
        assert_eq!(c.page_state().setup().header.text, "H");
        assert_eq!(c.page_state().setup().header_even.text, "");
        assert!(c.undo());
        assert_eq!(c.page_state().setup().header.text, "");

        let mut setup = PageSetup::default();
        setup.header.text = "H".into();
        setup.header_even.text = "E".into();
        let mut c = Core::with_page_state(Document::default(), setup.clone());
        assert!(c.delete_header_footer_text(HeaderFooterSlot::Header));
        assert!(c.delete_header_footer_text(HeaderFooterSlot::HeaderEven));
        assert!(c.undo());
        assert_eq!(c.page_state().setup().header.text, "");
        assert_eq!(c.page_state().setup().header_even.text, "E");
        assert!(c.undo());
        assert_eq!(c.page_state().setup(), &setup);
    }

    #[test]
    fn header_footer_empty_and_tracked_edits_do_not_create_history() {
        let mut c = Core::new(Document::default());
        let mut setup = c.page_state().setup().clone();
        setup.portrait = false;
        assert!(c.set_page_state(setup));
        assert!(c.undo());
        let redo = c.redo.len();
        c.dirty = false;
        assert!(!c.insert_header_footer_text(HeaderFooterSlot::Header, ""));
        assert!(!c.delete_header_footer_text(HeaderFooterSlot::Header));
        assert!(!c.dirty);
        assert_eq!(c.redo.len(), redo);

        let mut c = Core::new(Document {
            tracking: TrackSettings { enabled: true, author: "Local Author".into() },
            ..Default::default()
        });
        assert!(!c.insert_header_footer_text(HeaderFooterSlot::Footer, "x"));
        assert_eq!(c.take_track_error(), Some(TrackEditError::HeaderFooter));
        assert!(!c.delete_header_footer_text(HeaderFooterSlot::Footer));
        assert_eq!(c.take_track_error(), Some(TrackEditError::HeaderFooter));
        assert!(c.undo.is_empty());
        assert!(!c.dirty);
    }

    #[test]
    fn pending_section_revision_blocks_story_edits_when_tracking_is_off() {
        let section = Block::new(BlockKind::Section { setup: Box::default(), raw: String::new(), source_hf_refs: None }, RichText::default());
        let id = section.id;
        let mut core = Core::new(Document { blocks: vec![section], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
        assert!(core.set_section_page(id, PageSetup { portrait: false, ..Default::default() }));
        core.set_tracking(false, "Ada");
        let before = core.doc.clone();
        assert!(!core.insert_header_footer_text_for(Some(id), HeaderFooterSlot::Footer, "footer"));
        assert_eq!(core.take_track_error(), Some(TrackEditError::HeaderFooter));
        assert_eq!(core.doc, before);
        assert!(core.review_at(Pos::new(id, 0), false));
        assert!(core.insert_header_footer_text_for(Some(id), HeaderFooterSlot::Footer, "footer"));
    }

    #[test]
    fn tracked_section_revision_after_docxml_reload_accepts_rounded_twip_margins() {
        for raw in [String::new(), format!("<w:sectPr>{}</w:sectPr>", crate::docx::sect_children(&PageSetup::default()))] {
            let section = Block::new(BlockKind::Section { setup: Box::default(), raw: raw.clone(), source_hf_refs: None }, RichText::default());
            let xml = crate::docxml::serialize(&Document { blocks: vec![section, Block::text("after")], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
            let mut core = Core::new(crate::docxml::parse(&xml).unwrap()); let section = core.doc.blocks[0].id;
            let prior = core.doc.clone(); let mut setup = core.section_setup(section).unwrap();
            assert!((setup.margins.header - 56.667).abs() < 0.001);
            setup.portrait = false; assert!(core.set_section_page(section, setup), "{:?}", core.take_track_error());
            assert_eq!(core.block(section).unwrap().section_revision.as_ref().unwrap().raw, raw);
            assert!(core.review_at(Pos::new(section, 0), false)); assert_eq!(core.doc, prior);
            let mut unsafe_setup = core.section_setup(section).unwrap(); unsafe_setup.margins.header += 0.005;
            assert!(!crate::docx::section_setup_supported(&unsafe_setup));
        }
    }

    #[test]
    fn tracked_section_revision_coalesces_restores_raw_and_round_trips_docxml() {
        let initial = PageSetup::default();
        let raw = format!("<w:sectPr>\n\t{}\n</w:sectPr>", crate::docx::sect_children(&initial));
        let section = Block::new(BlockKind::Section { setup: Box::new(initial.clone()), raw: raw.clone(), source_hf_refs: None }, RichText::default());
        let id = section.id;
        let mut core = Core::new(Document { blocks: vec![section, Block::text("after")], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
        let original = core.doc.clone();
        let mut changed = initial.clone(); changed.portrait = false;
        assert!(core.set_section_page(id, changed.clone()));
        let metadata = core.block(id).unwrap().section_revision.as_ref().unwrap().metadata.clone();
        changed.title_page = true;
        assert!(core.set_section_page(id, changed.clone()));
        assert_eq!(core.block(id).unwrap().section_revision.as_ref().unwrap().metadata, metadata);
        assert_eq!(*core.block(id).unwrap().section_revision.as_ref().unwrap().previous, initial);
        let pending = core.doc.clone();
        let mut xml = crate::docxml::serialize(&core.doc);
        for _ in 0..2 {
            let parsed = crate::docxml::parse(&xml).unwrap();
            let revision = parsed.blocks[0].section_revision.as_ref().unwrap();
            assert_eq!(revision.raw, raw);
            assert_eq!(revision.metadata, metadata);
            xml = crate::docxml::serialize(&parsed);
        }
        let target = core.review_target_at(Pos::new(id, 0), Some(ReviewKind::Section)).unwrap();
        assert_eq!(core.next_review(Pos::new(TITLE, 0), None, true), Some(target.clone()));
        assert!(core.review_target(&target, false));
        assert_eq!(core.doc, original);
        assert!(core.undo()); assert_eq!(core.doc, pending);
        assert!(core.redo()); assert_eq!(core.doc, original);
        assert!(core.undo());
        assert!(core.review_by_id(ReviewKind::Section, &metadata.id, true));
        assert_eq!(core.section_setup(id), Some(changed));
        assert!(!core.has_tracked());
        assert!(core.undo());
        assert!(core.set_section_page(id, initial));
        assert_eq!(core.doc, original);
    }

    #[test]
    fn tracked_section_revision_review_scope_grouping_and_single_undo() {
        for range in [false, true] {
            let section = || Block::new(BlockKind::Section { setup: Box::default(), raw: String::new(), source_hf_refs: None }, RichText::default());
            let mut core = Core::new(Document { blocks: vec![section(), section(), Block::text("after")], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
            let ids = [core.doc.blocks[0].id, core.doc.blocks[1].id];
            for id in ids { assert!(core.set_section_page(id, PageSetup { portrait: false, ..Default::default() })); core.block_mut(id).unwrap().section_revision.as_mut().unwrap().metadata.id.clear(); }
            let before = core.doc.clone();
            assert!(!core.review_by_id(ReviewKind::Section, "", true));
            let target = ReviewTarget { position: Pos::new(ids[0], 0), kind: ReviewKind::Section, id: String::new() };
            assert!(core.review_target(&target, true));
            assert!(core.block(ids[1]).unwrap().section_revision.is_some());
            assert!(core.undo()); assert_eq!(core.doc, before);
            if range { assert_eq!(core.review_range(Pos::new(ids[0], 0), Pos::new(ids[1], 0), false), 2); }
            else { assert_eq!(core.review_all(false), 2); }
            assert!(!core.has_tracked());
            assert!(core.undo()); assert_eq!(core.doc, before);
            for id in ids { core.block_mut(id).unwrap().section_revision.as_mut().unwrap().metadata.id = "shared".into(); }
            assert!(core.review_by_id(ReviewKind::Section, "shared", true));
            assert!(!core.has_tracked());
        }
    }

    #[test]
    fn tracked_section_revision_refusals_and_id_exhaustion_are_atomic() {
        let make = || Core::new(Document { blocks: vec![Block::new(BlockKind::Section { setup: Box::default(), raw: String::new(), source_hf_refs: None }, RichText::default())], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
        let mut core = make(); let id = core.doc.blocks[0].id;
        let initial = core.doc.clone();
        for invalid in [PageSetup { even_odd: true, ..Default::default() }, PageSetup { margins: crate::page::Margins::all(f32::NAN), ..Default::default() }, PageSetup { margins: crate::page::Margins::all(-1.), ..Default::default() }, PageSetup { margins: crate::page::Margins::all(2000.), ..Default::default() }] {
            assert!(!core.set_section_page(id, invalid)); assert_eq!(core.doc, initial); assert!(core.undo.is_empty());
            assert_eq!(core.take_track_error(), Some(TrackEditError::Formatting));
        }
        assert!(core.insert_section_break(PageSetup::default()).is_none());
        core.delete_block(id); assert_eq!(core.doc, initial);
        assert!(!core.set_page_state(PageSetup { portrait: false, ..Default::default() }));
        core.next_track_id = u64::MAX as u128 + 1;
        assert!(!core.set_section_page(id, PageSetup { portrait: false, ..Default::default() }));
        assert_eq!(core.take_track_error(), Some(TrackEditError::IdExhausted));
        assert_eq!(core.doc, initial); assert!(core.undo.is_empty());
        let mut core = make(); let id = core.doc.blocks[0].id;
        assert!(core.set_section_page(id, PageSetup { portrait: false, ..Default::default() }));
        core.doc.tracking.author = "Other".into();
        let before = core.doc.clone();
        assert!(!core.set_section_page(id, PageSetup { title_page: true, ..Default::default() }));
        assert_eq!(core.doc, before);
        core.doc.tracking.enabled = false;
        let before = core.doc.clone();
        assert!(!core.set_section_page(id, PageSetup::default())); assert_eq!(core.doc, before);
        core.sel = Selection::caret(Pos::new(id, 0));
        core.indent(); core.turn_into(&[id], BlockKind::Text); core.move_block(id, TITLE, false);
        assert!(!core.move_blocks(&[id], TITLE, DropPlace::FirstChild));
        core.insert_blocks(before.blocks.clone());
        assert_eq!(core.doc, before);
    }

    #[test]
    fn section_page_setup_is_noop_safe_and_preserves_global_page_state() {
        let mut setup = PageSetup::default();
        setup.section_start = SectionBreak::Continuous;
        let section = Block::new(BlockKind::Section { setup: Box::new(setup.clone()), raw: "raw section properties".into(), source_hf_refs: None }, RichText::default());
        let section_id = section.id;
        let text = Block::text("body");
        let text_id = text.id;
        let mut c = Core::with_page_state(Document { blocks: vec![section, text], ..Default::default() }, PageSetup::default());
        let global = c.page_state().clone();

        assert!(!c.set_section_page(section_id, setup.clone()));
        assert!(!c.set_section_page(text_id, PageSetup { portrait: false, ..setup.clone() }));
        assert!(c.undo.is_empty());
        assert_eq!(c.page_state(), &global);
        assert!(matches!(&c.block(section_id).unwrap().kind, BlockKind::Section { raw, .. } if raw == "raw section properties"));

        let mut changed = setup;
        changed.portrait = false;
        assert!(c.set_section_page(section_id, changed.clone()));
        assert_eq!(c.section_setup(section_id), Some(changed));
        assert_eq!(c.section_setup(section_id).unwrap().section_start, SectionBreak::Continuous);
        assert!(matches!(&c.block(section_id).unwrap().kind, BlockKind::Section { raw, .. } if raw.is_empty()));
        assert_eq!(c.page_state(), &global);
        assert!(c.undo());
        assert_eq!(c.section_setup(section_id).unwrap().section_start, SectionBreak::Continuous);
        assert!(matches!(&c.block(section_id).unwrap().kind, BlockKind::Section { raw, .. } if raw == "raw section properties"));
        assert_eq!(c.page_state(), &global);
        assert!(c.redo());
        assert!(!c.section_setup(section_id).unwrap().portrait);
        assert_eq!(c.page_state(), &global);

        let mut tracked = Core::new(Document {
            blocks: vec![Block::new(BlockKind::Section { setup: Box::new(PageSetup::default()), raw: "raw".into(), source_hf_refs: None }, RichText::default())],
            tracking: TrackSettings { enabled: true, author: "Local Author".into() },
            ..Default::default()
        });
        let tracked_id = tracked.doc.blocks[0].id;
        let mut changed = PageSetup::default();
        changed.portrait = false;
        assert!(!tracked.set_section_page(tracked_id, changed));
        assert_eq!(tracked.take_track_error(), Some(TrackEditError::Formatting));
        assert!(tracked.undo.is_empty());
        assert!(!tracked.dirty);
    }

    #[test]
    fn review_range_accepts_only_in_range() {
        // Two tracked spans, accept range covering only the first → the
        // second keeps its mark.
        let mut c = doc("<title>t</title><p>甲<span track=\"ins\">乙</span>丙<span track=\"del\">丁</span>戊</p>");
        let p = id(&c, 1);
        // 甲=0..1, 乙(ins)=1..2, 丙=2..3, 丁(del)=3..4, 戊=4..5 (byte offsets 甲/乙 are 3-byte CJK)
        let (x, y) = (Pos::new(p, 3), Pos::new(p, 6));
        let n = c.review_range(x, y, true);
        assert!(n >= 1);
        let t = c.text_of(p).unwrap();
        // ins accepted → text kept without mark; del outside range stays marked.
        // Accepted ins loses its mark and merges into plain text; 丁 (del)
        // was outside the range and stays marked.
        assert!(t.text.contains('乙'));
        assert!(!t.spans().any(|(_, m)| m.tracked.as_ref().map(|t| t.kind) == Some(crate::model::TrackKind::Ins)));
        assert!(t.spans().any(|(r, m)| t.text[r.clone()] == *"丁" && m.tracked.is_some()));
        // Rejecting the del range keeps the text but drops the mark.
        let (x, y) = (Pos::new(p, 9), Pos::new(p, 12));
        c.review_range(x, y, false);
        let t = c.text_of(p).unwrap();
        assert!(t.text.contains('丁'));
        assert!(!t.spans().any(|(_, m)| m.tracked.is_some()));
    }

    #[test]
    fn pr18_finding5_range_endpoint_does_not_review_unselected_boundary() {
        let mut second = Block::text("b"); second.paragraph_mark = Some(Tracked { kind: TrackKind::Ins, id: "1".into(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() });
        let doc = Document { blocks: vec![Block::text("a"), second, Block::text("c")], ..Default::default() };
        let mut c = Core::new(crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap()); let before = c.doc.clone();
        c.review_range(Pos::new(c.doc.blocks[0].id, 0), Pos::new(c.doc.blocks[1].id, 0), false);
        assert_eq!(c.doc, before);
    }

    #[test]
    fn review_range_is_undoable() {
        let mut c = doc("<title>t</title><p>A<span track=\"del\">B</span>C</p>");
        let p = id(&c, 1);
        let before = xml(&c);
        c.review_range(Pos::new(p, 1), Pos::new(p, 2), true);
        assert_eq!(c.text_of(p).unwrap().text, "AC");
        c.undo();
        assert_eq!(xml(&c), before);
        c.redo();
        assert_eq!(c.text_of(p).unwrap().text, "AC");
    }

    #[test]
    fn textbox_body_edit_keeps_foreign_wordart_effects() {
        fn has_effect(block:&Block,needle:&str)->bool {
            let in_text=block.text.runs.iter().any(|run|run.marks.word_art_effect_xml.as_ref().is_some_and(|xml|xml.iter().any(|raw|raw.contains(needle))));
            let in_empty=matches!(&block.kind,BlockKind::TextBox(textbox) if textbox.word_art.as_ref().is_some_and(|art|art.opaque_empty_effect_runs.iter().any(|raw|raw.contains(needle))));
            in_text||in_empty
        }
        fn assert_effects(block:&Block,one:&str,two:&str) {assert!(has_effect(block,one));assert!(has_effect(block,two));}
        let mut c=doc("<title>t</title><text-box art-fill=\"red\">source</text-box>");
        let box_id=id(&c,1);
        let one="<w14:scene3d><w14:lightRig/></w14:scene3d>";
        let two="<w14:glow><w14:srgbClr/></w14:glow>";
        let mut source=RichText::default();
        source.push("first",crate::model::Marks {word_art_effect_xml:Some(vec![one.into()]),..Default::default()});
        source.push("second",crate::model::Marks {word_art_effect_xml:Some(vec![two.into()]),..Default::default()});
        c.block_mut(box_id).unwrap().text=source;
        c.set_textbox_body(box_id,"x");
        assert_eq!(c.block(box_id).unwrap().text.plain_text(),"x");assert_effects(c.block(box_id).unwrap(),"lightRig","glow");
        assert!(c.undo());assert_eq!(c.block(box_id).unwrap().text.plain_text(),"firstsecond");assert_effects(c.block(box_id).unwrap(),"lightRig","glow");
        assert!(c.redo());assert_eq!(c.block(box_id).unwrap().text.plain_text(),"x");assert_effects(c.block(box_id).unwrap(),"lightRig","glow");
        c.set_textbox_body(box_id,"replacement text");
        assert_eq!(c.block(box_id).unwrap().text.plain_text(),"replacement text");assert_effects(c.block(box_id).unwrap(),"lightRig","glow");
        assert!(c.undo());assert_eq!(c.block(box_id).unwrap().text.plain_text(),"x");assert_effects(c.block(box_id).unwrap(),"lightRig","glow");
        assert!(c.redo());assert_eq!(c.block(box_id).unwrap().text.plain_text(),"replacement text");assert_effects(c.block(box_id).unwrap(),"lightRig","glow");
        let bytes=crate::docx::export(&c.doc,&crate::docx::Options::default()).bytes;
        let imported=crate::docx::import::import(&bytes,&crate::docx::import::ImportOptions::default()).unwrap();
        let Some(block)=imported.doc.blocks.iter().find(|block|matches!(&block.kind,BlockKind::TextBox(_))) else {panic!("textbox missing")};
        assert_eq!(block.text.plain_text(),"replacement text");assert_effects(block,"lightRig","glow");
        let docxml=crate::docxml::serialize(&imported.doc);let doc=crate::docxml::parse(&docxml).unwrap();
        let bytes=crate::docx::export(&doc,&crate::docx::Options::default()).bytes;
        let reopened=crate::docx::import::import(&bytes,&crate::docx::import::ImportOptions::default()).unwrap();
        let Some(block)=reopened.doc.blocks.iter().find(|block|matches!(&block.kind,BlockKind::TextBox(_))) else {panic!("round-trip textbox missing")};
        assert_eq!(block.text.plain_text(),"replacement text");assert_effects(block,"lightRig","glow");
        c.set_textbox_body(box_id,"");
        assert!(c.block(box_id).unwrap().text.is_empty());assert_effects(c.block(box_id).unwrap(),"lightRig","glow");
        assert!(c.undo());assert_eq!(c.block(box_id).unwrap().text.plain_text(),"replacement text");assert_effects(c.block(box_id).unwrap(),"lightRig","glow");
        assert!(c.redo());assert!(c.block(box_id).unwrap().text.is_empty());assert_effects(c.block(box_id).unwrap(),"lightRig","glow");
        let bytes=crate::docx::export(&c.doc,&crate::docx::Options::default()).bytes;
        let reopened=crate::docx::import::import(&bytes,&crate::docx::import::ImportOptions::default()).unwrap();
        let Some(textbox)=reopened.doc.blocks.iter().find_map(|block|if let BlockKind::TextBox(textbox)=&block.kind {Some(textbox)}else{None}) else {panic!("textbox missing")};
        assert!(textbox.word_art.as_ref().unwrap().opaque_empty_effect_runs.iter().any(|raw|raw.contains("lightRig")));
        assert!(textbox.word_art.as_ref().unwrap().opaque_empty_effect_runs.iter().any(|raw|raw.contains("glow")));
    }

    #[test]
    fn word_art_style_is_undoable() {
        let mut c = doc("<title>t</title><text-box shape=\"rect\" width=\"200\" height=\"80\">框内</text-box><p>后文</p>");
        let (box_id, text_id) = (c.doc.blocks[0].id, c.doc.blocks[1].id);
        let before = xml(&c);
        let art = WordArt { fill: ColorName("red".into()), outline: Some(ColorName("blue".into())), outline_width: 2., shadow: true, font_size: 48.,gradient:Some(ColorName("purple".into())),warp:WordArtWarp::Wave,glow:Some(ColorName("blue".into())),reflection:true,..Default::default() };
        assert!(!c.set_word_art(text_id, art.clone()));
        assert!(c.set_word_art(box_id, art.clone()));
        assert!(!c.set_word_art(box_id, art.clone()));
        assert_eq!(c.textbox(box_id).unwrap().word_art, Some(art.clone()));
        assert!(c.undo());
        assert_eq!(xml(&c), before);
        assert!(c.redo());
        assert_eq!(c.textbox(box_id).unwrap().word_art, Some(art));
    }

    #[test]
    fn next_tracked_walks_the_changes() {
        let mut c = doc("<title>t</title><p>一<span track=\"ins\">二</span>三</p><p>四<span track=\"del\">五</span>六</p>");
        let p1 = id(&c, 1);
        let p2 = id(&c, 2);
        c.sel = Selection::caret(Pos::new(p1, 0));
        // Forward wraps to the ins at p1 offset 3.
        assert_eq!(c.next_tracked(c.sel.head, true), Some(Pos::new(p1, 3)));
        // From the ins onward → del at p2 offset 3.
        assert_eq!(c.next_tracked(Pos::new(p1, 4), true), Some(Pos::new(p2, 3)));
        // Backward from end wraps to the last change.
        assert_eq!(c.next_tracked(Pos::new(p2, 9), false), Some(Pos::new(p2, 3)));
        // No marks → None.
        c.review_all(true);
        assert_eq!(c.next_tracked(Pos::new(p1, 0), true), None);
    }

    #[test]
    fn file_title_keeps_current_and_history_grapheme_boundaries() {
        for title in ["中文", "👩‍💻笔记", "e\u{301}cole"] {
            let mut c = doc("<title>abc</title><p>body</p>");
            c.sel = Selection::caret(Pos::new(TITLE, 1));
            c.checkpoint(EditKind::Other);
            c.receive_file_title(title);
            assert_eq!(c.sel.head.offset, 0);
            assert_eq!(c.undo.back().unwrap().sel.head.offset, 0);
            c.backspace();
            assert_eq!(c.doc.title.text, title);
            assert!(c.undo());
            assert_eq!(c.doc.title.text, title);
        }
    }

    #[test]
    fn select_all_twice_deletes_a_folded_tail() {
        let mut c = doc("<title>T</title><h1>a</h1><h2 folded=\"true\">b</h2><p>hidden</p>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        c.select_all();
        c.select_all();
        assert_eq!(c.block_sel_ids().len(), 3);
        c.delete_selected_blocks();
        assert!(!xml(&c).contains("hidden"), "{}", xml(&c));
    }

    #[test]
    fn enter_on_a_folded_heading_never_hides_the_new_line() {
        let mut c = doc("<title>T</title><h1>a</h1><p>x</p><h1 folded=\"true\">b</h1><p>hidden</p>");
        let b = id(&c, 3);
        c.sel = Selection::caret(Pos::new(b, 1));
        c.enter();
        assert!(c.units().iter().any(|u| u.id == c.sel.head.block));
        assert!(c.block(b).unwrap().folded);
        assert!(xml(&c).ends_with("<p>hidden</p>\n<h1></h1>\n"), "{}", xml(&c));
    }

    #[test]
    fn code_keeps_equations_as_source_and_never_holds_children() {
        let mut c = doc("<title>T</title><p>e <latex>x^2</latex><ul><li>kid</li></ul></p><p>b <b>bold</b></p>");
        let p = id(&c, 1);
        c.turn_into(&[p], BlockKind::Code { lang: "plaintext".into(), caption: None, wrap: false });
        assert!(xml(&c).starts_with("<title>T</title>\n<pre lang=\"plaintext\"><code>e x^2</code></pre>\n<ul>"), "{}", xml(&c));
        // Deleting into code merges the tail as plain text, its children after the code block.
        let mut c = doc("<title>T</title><pre lang=\"plaintext\"><code>c</code></pre><p>b <b>bold</b><ul><li>kid</li></ul></p>");
        c.sel = Selection { anchor: Pos::new(id(&c, 1), 1), head: Pos::new(id(&c, 2), 2) };
        c.delete_selection();
        assert!(xml(&c).starts_with("<title>T</title>\n<pre lang=\"plaintext\"><code>cbold</code></pre>\n<ul>"), "{}", xml(&c));
        // Nor does a drop open blocks that can't hold children.
        let mut c = doc("<title>T</title><hr/><p>a</p>");
        let (hr, a) = (id(&c, 1), id(&c, 2));
        assert!(!c.move_blocks(&[a], hr, DropPlace::FirstChild));
    }

    #[test]
    fn undo_keeps_folds_and_icon() {
        let mut c = doc("<title>T</title><h1>h</h1><p>a</p>");
        let h = id(&c, 1);
        c.sel = Selection::caret(Pos::new(id(&c, 2), 1));
        c.insert_text("b");
        c.toggle_fold(h);
        c.doc.icon = Some("🐱".into());
        c.undo();
        assert_eq!(c.text_of(id(&c, 1)).map(|t| t.text.as_str()), Some("h"));
        assert!(c.block(h).unwrap().folded);
        assert_eq!(c.doc.icon.as_deref(), Some("🐱"));
        assert!(xml(&c).contains("<p>a</p>"), "{}", xml(&c));
    }

    #[test]
    fn move_blocks_reorders_nests_and_undoes() {
        let mut c = doc("<title>T</title><p>a</p><p>b</p><ul><li>c</li></ul>");
        let (a, b, li) = (id(&c, 1), id(&c, 2), id(&c, 3));
        assert!(c.move_blocks(&[a], b, DropPlace::After));
        assert!(xml(&c).starts_with("<title>T</title>\n<p>b</p>\n<p>a</p>"), "{}", xml(&c));
        assert!(c.move_blocks(&[a, b], li, DropPlace::FirstChild));
        let li_el = c.block(li).unwrap();
        assert_eq!(li_el.children.iter().map(|x| x.id).collect::<Vec<_>>(), vec![a, b]);
        // Into its own subtree, or where it already is: nothing happens.
        assert!(!c.move_blocks(&[li], a, DropPlace::After));
        assert!(!c.move_blocks(&[b], a, DropPlace::After));
        c.undo();
        c.undo();
        assert!(xml(&c).starts_with("<title>T</title>\n<p>a</p>\n<p>b</p>"), "{}", xml(&c));
    }

    #[test]
    fn can_fold_follows_feishu() {
        let c = doc(concat!(
            "<title>T</title><h2>h</h2><p>plain</p><p>parent<p>child</p></p><ul><li>leaf</li><li folded=\"true\">gone</li></ul>",
            "<callout emoji=\"💡\"><ul><li>x<ul><li>y</li></ul></li></ul></callout>",
            "<table><tbody><tr><td><h2>in cell</h2></td></tr></tbody></table>"
        ));
        fn walk(list: &[Block], t: &str) -> Option<BlockId> {
            list.iter().find_map(|b| {
                let rows = match &b.kind {
                    BlockKind::Table(tb) => tb.rows.iter().flat_map(|r| r.iter()).find_map(|cell| walk(&cell.blocks, t)),
                    _ => None,
                };
                (b.text.text == t).then_some(b.id).or(rows).or_else(|| walk(&b.children, t))
            })
        }
        let find = |t: &str| walk(&c.doc.blocks, t).unwrap();
        assert!(c.can_fold(find("h")));
        assert!(!c.can_fold(find("plain")));
        assert!(c.can_fold(find("parent")));
        assert!(!c.can_fold(find("leaf")));
        // A list item stays foldable while marked folded, even with no children.
        assert!(c.can_fold(find("gone")));
        assert!(!c.can_fold(find("x")));
        assert!(!c.can_fold(find("in cell")));
    }

    #[test]
    fn undo_history_is_bounded() {
        let mut c = doc("<title>T</title><p>a</p>");
        for _ in 0..UNDO_STEPS + 10 {
            c.checkpoint(EditKind::Other);
        }
        assert_eq!(c.undo.len(), UNDO_STEPS);
        // Huge steps: memory wins, down to the minimum.
        for _ in 0..UNDO_MIN_STEPS + 5 {
            c.push_undo(Snapshot { doc: Document::default(), sel: c.sel, cell_sel: None, restore_cells: false, bytes: UNDO_BYTES / 4, held: 0, pending_marks: None, page_state: c.page_state().clone() });
        }
        assert_eq!(c.undo.len(), UNDO_MIN_STEPS);
        assert!(c.undo());
    }

    #[test]
    fn unfolding_to_a_heading_is_saved() {
        let mut c = doc("<title>T</title><h1 folded=\"true\">A</h1><h2>B</h2><p>b1</p>");
        let b = c.doc.blocks[1].id;
        c.dirty = false;
        c.unfold_to(b);
        assert!(c.dirty);
        assert_eq!(xml(&c), "<title>T</title>\n<h1>A</h1>\n<h2>B</h2>\n<p>b1</p>\n");
        // Nothing hidden: nothing to save.
        c.dirty = false;
        c.unfold_to(b);
        assert!(!c.dirty);
    }

    #[test]
    fn folding_moves_hidden_caret_and_enter_skips_section() {
        let mut c = doc("<title>T</title><h1>A</h1><p>a1</p><h2>B</h2><p>b1</p><h1>C</h1>");
        let (a, b1) = (id(&c, 1), id(&c, 4));
        c.sel = Selection::caret(Pos::new(b1, 1));
        c.toggle_fold(a);
        assert!(c.dirty);
        assert_eq!(c.sel.head, Pos::new(a, 1));
        assert_eq!(c.units().len(), 3);
        c.enter();
        assert_eq!(xml(&c), "<title>T</title>\n<h1 folded=\"true\">A</h1>\n<p>a1</p>\n<h2>B</h2>\n<p>b1</p>\n<h1></h1>\n<h1>C</h1>\n");
    }

    #[test]
    fn enter_splits_and_backspace_merges() {
        let mut c = doc("<title>T</title><p>hello world</p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 5));
        c.enter();
        assert_eq!(c.units().len(), 3);
        assert_eq!(c.text_of(c.sel.head.block).unwrap().text, " world");
        c.backspace();
        assert_eq!(xml(&c), "<title>T</title>\n<p>hello world</p>\n");
        assert_eq!(c.sel.head, Pos::new(b, 5));
    }

    #[test]
    fn code_enter_keeps_indent_and_down_leaves_last_block() {
        let mut c = doc("<title>T</title><pre lang=\"py\"><code>def f():\n    x</code></pre>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, c.len_of(b)));
        c.enter();
        c.insert_text("y");
        assert!(xml(&c).contains("<pre lang=\"python\"><code>def f():\n    x\n    y</code></pre>"), "{}", xml(&c));
        let t = c.trailing_line();
        assert_ne!(t, b);
        assert_eq!(c.trailing_line(), t);
        assert!(xml(&c).ends_with("</pre>\n<p></p>\n"), "{}", xml(&c));
    }

    #[test]
    fn backspace_stays_inside_table_cells() {
        let src = "<title>T</title><p>ab</p><table><tr><td><p>x</p></td><td><p></p><p>y</p></td></tr></table>";
        let mut c = doc(src);
        let us = c.units();
        // Start of the first cell: nothing happens, however often.
        c.sel = Selection::caret(Pos::new(us[2].id, 0));
        c.backspace();
        c.backspace();
        assert_eq!(xml(&c), xml(&doc(src)));
        assert!(!c.in_block_mode());
        // An empty first line of a cell goes; the next one takes the caret.
        c.sel = Selection::caret(Pos::new(us[3].id, 0));
        c.backspace();
        assert_eq!(c.sel.head, Pos::new(us[4].id, 0));
        assert!(xml(&c).contains("<td><p>y</p></td>"), "{}", xml(&c));
        // Then it stays put too.
        c.backspace();
        assert!(xml(&c).contains("<td><p>x</p></td><td><p>y</p></td>"), "{}", xml(&c));
        assert_eq!(c.sel.head, Pos::new(us[4].id, 0));
        assert!(!c.in_block_mode());
        // Delete at the end of a cell doesn't pull the next one in.
        c.sel = Selection::caret(Pos::new(us[2].id, 1));
        c.delete_forward();
        assert!(xml(&c).contains("<td><p>x</p></td><td><p>y</p></td>"), "{}", xml(&c));
    }

    #[test]
    fn backspace_in_empty_cell_selects_then_deletes_table() {
        let mut c = doc("<title>T</title><p>ab</p><table><tr><td><p>x</p></td><td><p></p></td></tr></table><p>cd</p>");
        let us = c.units();
        c.sel = Selection::caret(Pos::new(us[3].id, 0));
        c.backspace();
        assert!(c.in_block_mode());
        assert!(xml(&c).contains("<table>"), "{}", xml(&c));
        c.delete_selected_blocks();
        assert!(!xml(&c).contains("<table>"), "{}", xml(&c));
        // A nested table goes first, leaving the outer one.
        let mut c = doc("<title>T</title><table><tr><td><table><tr><td><p></p></td></tr></table></td><td><p>y</p></td></tr></table>");
        let us = c.units();
        c.sel = Selection::caret(Pos::new(us[1].id, 0));
        c.backspace();
        c.delete_selected_blocks();
        assert_eq!(xml(&c).matches("<table>").count(), 1, "{}", xml(&c));
    }

    #[test]
    fn backspace_after_table_selects_then_deletes_it() {
        let mut c = doc("<title>T</title><p>ab</p><table><tr><td><p>x</p></td><td><p></p></td></tr></table><p></p>");
        let last = c.units().last().unwrap().id;
        c.sel = Selection::caret(Pos::new(last, 0));
        // Empty line goes, table is selected.
        c.backspace();
        assert!(c.in_block_mode());
        assert!(xml(&c).contains("<table>"), "{}", xml(&c));
        assert!(!xml(&c).ends_with("<p></p>\n"), "{}", xml(&c));
        // Next Backspace (block mode) removes the table, caret lands on "ab".
        c.delete_selected_blocks();
        assert!(!xml(&c).contains("<table>"), "{}", xml(&c));
        assert_eq!(c.text_of(c.sel.head.block).unwrap().text, "ab");
        assert_eq!(c.sel.head.offset, 2);
        // And deletion keeps going through the text.
        c.backspace();
        assert_eq!(c.text_of(c.sel.head.block).unwrap().text, "a");

        // A non-empty line after the table stays; only the table is selected.
        let mut c = doc("<title>T</title><table><tr><td><p>x</p></td></tr></table><p>keep</p>");
        let last = c.units().last().unwrap().id;
        c.sel = Selection::caret(Pos::new(last, 0));
        c.backspace();
        assert!(c.in_block_mode());
        c.delete_selected_blocks();
        assert_eq!(xml(&c), "<title>T</title>\n<p>keep</p>\n");
    }

    #[test]
    fn delete_before_table_selects_it() {
        let mut c = doc("<title>T</title><p>ab</p><table><tr><td><p>x</p></td></tr></table>");
        let a = id(&c, 1);
        c.sel = Selection::caret(Pos::new(a, 2));
        c.delete_forward();
        assert!(c.in_block_mode());
        c.delete_selected_blocks();
        assert!(!xml(&c).contains("<table>"), "{}", xml(&c));
    }

    #[test]
    fn tab_steps_through_table_cells() {
        let mut c = doc("<title>T</title><table><tr><td><p></p></td><td><p></p></td></tr></table><p></p>");
        let a = id(&c, 1);
        c.sel = Selection::caret(Pos::new(a, 0));
        c.insert_text("a");
        assert!(c.cell_step(true));
        c.insert_text("b");
        assert!(c.cell_step(true));
        c.insert_text("c");
        assert!(c.cell_step(false));
        assert!(c.cell_step(false));
        c.insert_text("X");
        let out = xml(&c);
        assert!(out.contains("<td><p>aX</p></td>"), "{out}");
        assert!(out.contains("<td><p>b</p></td>"), "{out}");
        assert!(out.contains("<td><p>c</p></td>"), "{out}");
        assert_eq!(out.matches("<tr>").count(), 2, "{out}");
        let p = c.units().last().unwrap().id;
        c.sel = Selection::caret(Pos::new(p, 0));
        assert!(!c.cell_step(true));
    }

    #[test]
    fn typed_url_becomes_link() {
        let mut c = doc("<title>T</title><p></p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        c.insert_text("见 www.a.com/x).");
        c.insert_text(" ");
        assert!(c.autolink());
        c.insert_text("https:// ");
        assert!(!c.autolink());
        assert!(xml(&c).contains("<p>见 <a href=\"https://www.a.com/x\">www.a.com/x</a>). https:// </p>"), "{}", xml(&c));
    }

    #[test]
    fn list_enter_on_empty_exits() {
        let mut c = doc("<title>T</title><ul><li>a</li></ul>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 1));
        c.enter();
        c.enter();
        assert!(xml(&c).contains("<ul>\n  <li>a</li>\n</ul>\n<p></p>"), "{}", xml(&c));
    }

    #[test]
    fn markdown_shortcuts() {
        let mut c = doc("<title>T</title><p></p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        for ch in ["#", "#", " "] {
            c.insert_text(ch);
        }
        assert!(c.markdown_block_shortcut());
        assert!(matches!(c.kind_of(b), Some(BlockKind::Heading { level: 2, .. })));
        c.insert_text("a**b*");
        assert!(!c.markdown_inline_shortcut());
        c.insert_text("*");
        assert!(c.markdown_inline_shortcut());
        assert_eq!(xml(&c), "<title>T</title>\n<h2>a<b>b</b></h2>\n");
        c.undo();
        assert_eq!(c.text_of(b).unwrap().text, "a**b**");
    }

    #[test]
    fn markdown_equations() {
        for (typed_text, src) in [("x $a^2$", Some("a^2")), ("x $$b$$", Some("b")), ("x$a$", None), ("$ $", None)] {
            let mut c = doc("<title>T</title><p></p>");
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, 0));
            typed(&mut c, typed_text);
            let t = c.text_of(b).unwrap().text.clone();
            match src {
                Some(src) => {
                    assert_eq!(t, format!("x {EQUATION}"), "{typed_text}");
                    assert_eq!(c.equation_source(Pos::new(b, 2)).as_deref(), Some(src));
                    assert_eq!(c.sel.head.offset, t.len());
                }
                None => assert!(!t.contains(EQUATION), "{typed_text}"),
            }
        }
    }

    #[test]
    fn display_equations_stand_in_a_paragraph_of_their_own() {
        let shape = |c: &Core| c.doc.blocks.iter().map(|b| (b.text.text.replace(EQUATION, "∑"), b.is_display_equation(), b.children.iter().map(|b| b.text.text.replace(EQUATION, "∑")).collect::<Vec<_>>())).collect::<Vec<_>>();
        let row = |t: &str, d: bool| (t.to_string(), d, vec![]);
        // At the end, in the middle and at the start of a paragraph; in an empty one.
        for (offset, want) in [
            (4, vec![row("abcd", false), row("∑", true), row("", false)]),
            (2, vec![row("ab", false), row("∑", true), row("cd", false), row("", false)]),
            (0, vec![row("∑", true), row("abcd", false), row("", false)]),
        ] {
            let mut c = doc("<title>T</title><p>abcd</p><p></p>");
            let before = c.doc.clone();
            let first = id(&c, 1);
            c.sel = Selection::caret(Pos::new(first, offset));
            let p = c.insert_display_equation("x^2").unwrap();
            assert_eq!(shape(&c), want);
            assert_eq!((c.equation_source(p).as_deref(), c.sel), (Some("x^2"), Selection::caret(Pos::new(p.block, EQUATION.len()))));
            // Enter below it goes back to the left.
            c.enter();
            assert_eq!(c.block(c.sel.head.block).unwrap().align, Align::Left);
            c.undo();
            c.undo();
            assert_eq!(c.doc, before);
        }
        let mut c = doc("<title>T</title><p>abcd</p><p></p>");
        let empty = id(&c, 2);
        c.sel = Selection::caret(Pos::new(empty, 0));
        assert_eq!(c.insert_display_equation("y").unwrap().block, empty);
        // A list item keeps it, so the numbers go on.
        let mut c = doc("<title>T</title><ol><li seq=\"1\">ab</li><li seq=\"auto\">c</li></ol>");
        let item = id(&c, 1);
        c.sel = Selection::caret(Pos::new(item, 1));
        c.insert_display_equation("y").unwrap();
        assert_eq!(shape(&c)[0], ("a".to_string(), false, vec!["∑".to_string(), "b".to_string()]));
        assert_eq!(c.doc.blocks.len(), 2);
        // The checkbox on an equation in the line, and off again.
        let mut c = doc("<title>T</title><p>ab</p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 1));
        let p = c.insert_equation("z").unwrap();
        c.set_equation_display(p, true);
        assert_eq!(shape(&c), vec![row("a", false), row("∑", true), row("b", false)]);
        let p = Pos::new(c.doc.blocks[1].id, 0);
        c.set_equation_display(p, false);
        assert_eq!(shape(&c), vec![row("a", false), row("∑", false), row("b", false)]);
        assert_eq!(c.equation_source(p).as_deref(), Some("z"));
        // A 批注 and a 书签 on it go along, in a line with text, alone in one and
        // at a list item, and stay when it goes back; saved, they are still on it.
        for (xml, offset) in [("<title>T</title><p>ab</p>", 1), ("<title>T</title><p></p>", 0), ("<title>T</title><ul><li>ab</li></ul>", 2)] {
            let mut c = doc(xml);
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, offset));
            let p = c.insert_equation("z").unwrap();
            c.doc.comments.push(crate::model::Comment::new("1", "Bo", "2026-12-23", "对吗"));
            c.text_mut(p.block).unwrap().update_marks(p.offset..p.offset + EQUATION.len(), |m| m.comment = Some("1".into()));
            c.sel = Selection { anchor: p, head: Pos::new(b, offset + EQUATION.len()) };
            assert!(c.add_bookmark("式一"));
            let marked = |d: &Document| { let mut out = vec![]; d.for_each_block(|b| for (_, m) in b.text.spans() { if m.inline.as_ref().is_some_and(|i| i.equation().is_some()) { out.push((b.is_display_equation(), m.comment.is_some(), m.ext().bookmark)); } }); out };
            for display in [true, false, true] {
                let at = c.bookmark("式一").unwrap();
                c.set_equation_display(Pos::new(at.0, at.1.start), display);
                assert_eq!(marked(&c.doc), [(display, true, Some("式一".into()))], "{xml}");
                let back = crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()).unwrap().doc;
                assert_eq!(marked(&back), marked(&c.doc), "{xml}");
            }
        }
    }

    #[test]
    fn equation_edits_coalesce() {
        let mut c = doc("<title>T</title><p>ab</p>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 1));
        let p = c.insert_equation("").unwrap();
        c.break_coalescing();
        for s in ["x", "x^", "x^2"] {
            c.set_equation_source(p, s);
        }
        assert_eq!(c.equation_source(p).as_deref(), Some("x^2"));
        c.undo();
        assert_eq!(c.equation_source(p).as_deref(), Some(""));
        c.undo();
        assert_eq!(c.text_of(b).unwrap().text, "ab");
    }

    #[test]
    fn tab_indents_under_previous() {
        let mut c = doc("<title>T</title><ul><li>a</li><li>b</li><li>c</li></ul>");
        let b = id(&c, 2);
        c.sel = Selection::caret(Pos::new(b, 0));
        c.indent();
        assert_eq!(c.doc.blocks.len(), 2);
        assert_eq!(c.doc.blocks[0].children.len(), 1);
        c.outdent();
        assert_eq!(c.doc.blocks.len(), 3);
    }

    #[test]
    fn ineffective_indentation_does_not_checkpoint() {
        let mut c = doc("<title>T</title><p>a</p>");
        let block = c.doc.blocks[0].id;
        let before = c.doc.clone();
        c.select_block(block);
        c.indent();
        assert_eq!(c.doc, before);
        c.outdent();
        assert_eq!(c.doc, before);
        assert!(!c.undo());
    }

    #[test]
    fn cross_block_delete() {
        let mut c = doc("<title>T</title><p>abc</p><hr/><h1>def</h1>");
        let a = id(&c, 1);
        let d = id(&c, 3);
        c.sel = Selection { anchor: Pos::new(a, 1), head: Pos::new(d, 2) };
        c.backspace();
        assert_eq!(xml(&c), "<title>T</title>\n<p>af</p>\n");
    }

    #[test]
    fn ordered_numbering() {
        let c = doc("<title>T</title><ol><li>a</li><li>b</li></ol><p>x</p><ol><li seq=\"5\">c</li><li>d</li></ol>");
        let bl = &c.doc.blocks;
        assert_eq!(ordered_number(bl, 1), 2);
        assert_eq!(ordered_number(bl, 4), 6);
        assert_eq!(ordered_marker(3, 1), "c.");
        assert_eq!(ordered_marker(4, 2), "iv.");
    }

    #[test]
    fn paste_multiline() {
        let mut c = doc("<title>T</title><p>xy</p>");
        let a = id(&c, 1);
        c.sel = Selection::caret(Pos::new(a, 1));
        c.paste_text("1\n2\n3");
        assert_eq!(xml(&c), "<title>T</title>\n<p>x1</p>\n<p>2</p>\n<p>3y</p>\n");
        assert_eq!(c.sel.head.offset, 1);
    }

    #[test]
    fn paste_markdown_targets() {
        // An empty paragraph gets block rules.
        let mut c = doc("<title>T</title><p></p>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        c.paste_markdown("# H\n- a\n**b**");
        assert_eq!(xml(&c), "<title>T</title>\n<h1>H</h1>\n<ul>\n  <li>a</li>\n</ul>\n<p><b>b</b></p>\n");
        // A non-empty one only inline rules, one paragraph per line.
        let mut c = doc("<title>T</title><p>xy</p>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 1));
        c.paste_markdown("# H\n**b**");
        assert_eq!(xml(&c), "<title>T</title>\n<p>x# H</p>\n<p><b>b</b>y</p>\n");
        // The title takes the first line; the rest starts the body.
        let mut c = doc("<title>T</title><p>body</p>");
        c.sel = Selection::caret(Pos::new(TITLE, 1));
        c.paste_markdown("A\nB");
        assert_eq!(xml(&c), "<title>TA</title>\n<p>B</p>\n<p>body</p>\n");
        assert_eq!(c.sel.head, Pos::new(id(&c, 1), 1));
    }

    #[test]
    fn paste_blocks_into_code_flattens() {
        let mut c = doc("<title>T</title><pre lang=\"python\"><code></code></pre>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        let src = crate::docxml::parse("<title>x</title><ul><li><b>a</b><ul><li>b</li></ul></li></ul><p>c</p>").unwrap();
        c.paste_blocks(src.blocks);
        assert_eq!(c.text_of(id(&c, 1)).unwrap().text, "a\n  b\nc");
    }

    #[test]
    fn paste_table_into_table() {
        let mut c = doc("<title>T</title><table><tbody><tr><td><p>1</p></td><td><p>2</p></td></tr></tbody></table>");
        let cell = id(&c, 2);
        c.sel = Selection::caret(Pos::new(cell, 0));
        let src = crate::docxml::parse("<title>x</title><table><tbody><tr><td><p>a</p></td><td><p>b</p></td></tr><tr><td><p>c</p></td><td><p>d</p></td></tr></tbody></table>").unwrap();
        c.paste_blocks(src.blocks);
        let t = c.doc.blocks.iter().find_map(|b| match &b.kind {
            BlockKind::Table(t) => Some(t.clone()),
            _ => None,
        });
        let t = t.unwrap();
        let cells: Vec<String> = t.cells().map(|(_, _, c)| c.blocks[0].text.text.clone()).collect();
        assert_eq!((t.rows.len(), t.ncols()), (2, 3));
        assert_eq!(cells, ["1", "a", "b", "", "c", "d"]);
        assert!(c.cell_sel.is_some());
        // Anything else with a table drops it, with a notice.
        let mut c = doc("<title>T</title><table><tbody><tr><td><p>1</p></td></tr></tbody></table>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 1));
        let src = crate::docxml::parse("<title>x</title><p>p</p><table><tbody><tr><td><p>a</p></td></tr></tbody></table>").unwrap();
        c.paste_blocks(src.blocks);
        assert_eq!(c.notice, Some("当前位置不支持粘贴表格"));
        assert_eq!(c.text_of(id(&c, 1)).unwrap().text, "1p");
    }

    fn typed(c: &mut Core, s: &str) {
        for ch in s.chars() {
            c.insert_text(&ch.to_string());
            if ch == ' ' {
                c.markdown_block_shortcut();
            }
            if ch == '-' || ch == ' ' {
                c.markdown_divider();
            }
            c.markdown_inline_shortcut();
        }
    }

    #[test]
    fn markdown_block_triggers() {
        let cases = [
            ("- ", "<ul>\n  <li></li>\n</ul>"),
            ("+ ", "<ul>\n  <li></li>\n</ul>"),
            ("3. ", "<ol>\n  <li seq=\"3\"></li>\n</ol>"),
            ("1。 ", "<ol>\n  <li></li>\n</ol>"),
            ("【】 ", "<checkbox"),
            ("> ", "<blockquote>"),
            ("```rust ", "<pre lang=\"rust\""),
            ("--- ", "<hr/>"),
            ("*** ", "<hr/>"),
        ];
        for (input, want) in cases {
            let mut c = doc("<title>T</title><p></p>");
            let b = id(&c, 1);
            c.sel = Selection::caret(Pos::new(b, 0));
            typed(&mut c, input);
            assert!(xml(&c).contains(want), "{input:?} -> {}", xml(&c));
        }
        // "[x] " stays literal.
        let mut c = doc("<title>T</title><p></p>");
        c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
        typed(&mut c, "[x] ");
        assert!(xml(&c).contains("<p>[x] </p>"), "{}", xml(&c));
    }

    #[test]
    fn markdown_in_list_and_heading() {
        // Triggers also convert non-text blocks.
        let mut c = doc("<title>T</title><ul><li></li></ul>");
        let b = id(&c, 1);
        c.sel = Selection::caret(Pos::new(b, 0));
        typed(&mut c, "## ");
        assert!(matches!(c.kind_of(b), Some(BlockKind::Heading { level: 2, seq_auto: false })));
        typed(&mut c, "1. ");
        assert!(matches!(c.kind_of(b), Some(BlockKind::Heading { level: 2, seq_auto: true })));
    }

    #[test]
    fn markdown_inline_rules() {
        let cases = [
            ("a __b__ ", "<b>b</b>"),
            ("a_b_c", "a_b_c"),
            ("_i_", "<em>i</em>"),
            ("***x***", "<b><em>x</em></b>"),
            ("~~s~~", "<del>s</del>"),
            ("~u~", "<u>u</u>"),
            ("`c`", "<code>c</code>"),
            ("a * x*", "a * x*"),
        ];
        for (input, want) in cases {
            let mut c = doc("<title>T</title><p></p>");
            c.sel = Selection::caret(Pos::new(id(&c, 1), 0));
            typed(&mut c, input);
            assert!(xml(&c).contains(want), "{input:?} -> {}", xml(&c));
        }
    }

    #[test]
    fn toggle_turn_into_quote() {
        let mut c = doc("<title>T</title><p>a</p><p>b</p>");
        let (a, b) = (id(&c, 1), id(&c, 2));
        c.toggle_turn_into(&[a, b], BlockKind::Quote);
        assert_eq!(c.doc.blocks.len(), 1);
        assert_eq!(c.doc.blocks[0].children.len(), 2);
        c.toggle_turn_into(&[a, b], BlockKind::Quote);
        assert_eq!(xml(&c), "<title>T</title>\n<p>a</p>\n<p>b</p>\n");
    }

    #[test]
    fn heading_numbers() {
        let c = doc(concat!(
            "<title>T</title><h2 seq=\"auto\">a</h2><h4 seq=\"auto\">b</h4><h4 seq=\"auto\">c</h4>",
            "<h2 seq=\"auto\">d</h2><h2>e</h2><callout><h3 seq=\"auto\">f</h3></callout><h4 seq=\"auto\">g</h4>"
        ));
        let o = heading_orders(&c.doc.blocks);
        let n = |i| o.get(&id(&c, i)).map(String::as_str);
        assert_eq!([n(1), n(2), n(3), n(4), n(5), n(6), n(7)], [Some("1."), Some("1.1"), Some("1.2"), Some("2."), None, Some("1."), Some("2.1")]);
    }

    #[test]
    fn block_selection() {
        let mut c = doc("<title>T</title><p>a</p><ul><li>b<ul><li>c</li></ul></li></ul><p>d</p>");
        let (a, b, cc, d) = (id(&c, 1), id(&c, 2), id(&c, 3), id(&c, 4));
        c.select_block(a);
        c.block_sel_move(true, false);
        assert_eq!(c.block_sel_ids(), vec![b]);
        // Plain ↓ from a parent skips over its children.
        c.block_sel_move(true, false);
        assert_eq!(c.block_sel_ids(), vec![d]);
        c.block_sel_move(false, true);
        assert_eq!(c.block_sel_ids(), vec![cc, d]);
        c.block_sel_horizontal(false);
        assert_eq!(c.block_sel_ids(), vec![b]);
        c.select_range(a, cc);
        assert_eq!(c.block_sel_ids(), vec![a, b]);
        c.delete_selected_blocks();
        assert_eq!(xml(&c), "<title>T</title>\n<p>d</p>\n");
        assert_eq!(c.sel.head, Pos::new(d, 0));
    }

    #[test]
    fn select_all_escalates() {
        let mut c = doc("<title>T</title><p>x</p><callout><p>ab</p></callout>");
        let (x, ab) = (id(&c, 1), id(&c, 2));
        let callout = c.doc.blocks[1].id;
        c.sel = Selection::caret(Pos::new(ab, 1));
        c.select_all();
        assert_eq!(c.selected_text(), "ab");
        c.select_all();
        assert_eq!(c.block_sel_ids(), vec![callout]);
        c.select_all();
        assert_eq!(c.block_sel_ids(), vec![x, callout]);
    }

    #[test]
    fn block_mode_enter() {
        let mut c = doc("<title>T</title><p>ab</p><hr/>");
        let (ab, hr) = (id(&c, 1), id(&c, 2));
        c.select_range(ab, hr);
        c.enter_from_block_sel();
        assert_eq!(c.sel.head, Pos::new(ab, 2));
        c.select_block(hr);
        c.enter_from_block_sel();
        assert_eq!(c.units().len(), 4);
    }

    #[test]
    fn tracked_move_id_exhaustion_is_atomic_even_after_partial_reservation() {
        for next in [u64::MAX as u128 + 1, u64::MAX as u128 - 1] {
            let mut core = Core::new(Document { blocks: vec![Block::text("source"), Block::text("middle"), Block::text("target")], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
            core.next_track_id = next;
            let before = core.doc.clone(); let selection = core.sel;
            core.move_block(core.doc.blocks[0].id, core.doc.blocks[2].id, true);
            assert_eq!(core.take_track_error(), Some(TrackEditError::IdExhausted)); assert_eq!(core.doc, before); assert_eq!(core.sel, selection); assert!(!core.undo());
        }
    }

    fn tracked_doc(text: RichText, author: &str) -> Core {
        Core::new(Document {
            blocks: vec![Block::new(BlockKind::Text, text)],
            tracking: TrackSettings { enabled: true, author: author.into() },
            ..Default::default()
        })
    }

    #[test]
    fn tracked_replace_preserves_marks_and_uses_distinct_ids() {
        let mut text = RichText::default();
        text.push("甲", Marks { bold: true, comment: Some("c1".into()), ..Default::default() });
        let mut c = tracked_doc(text, "Local Author");
        let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 3) };
        c.insert_text("🙂");
        let runs: Vec<_> = c.text_of(id).unwrap().spans().map(|(r, m)| (r, m.clone())).collect();
        let del = runs.iter().find(|(_, m)| m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Del)).unwrap();
        assert!(del.1.bold);
        assert_eq!(del.1.comment.as_deref(), Some("c1"));
        let ins = runs.iter().find(|(_, m)| m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins)).unwrap();
        assert!(ins.1.bold);
        assert_eq!(ins.1.comment.as_deref(), Some("c1"));
        let tracked = ins.1.tracked.as_ref().unwrap();
        assert_eq!(tracked.author, "Local Author");
        assert!(tracked.id.parse::<u64>().is_ok());
        assert!(tracked.date.ends_with('Z'));
        c.sel = Selection::caret(Pos::new(id, c.text_of(id).unwrap().len()));
        c.insert_text("中");
        let ids: Vec<_> = c.text_of(id).unwrap().spans().filter_map(|(_, m)| m.tracked.as_ref().map(|t| t.id.clone())).collect();
        assert!(ids.windows(2).any(|pair| pair[0] != pair[1]));
        // Typing on after one's own insertion continues that revision.
        assert_eq!(ids.last(), ids.get(1));
        c.backspace();
        let text = c.text_of(id).unwrap();
        assert_eq!(text.text, "甲🙂");
        assert!(text.spans().any(|(r, m)| &text.text[r] == "🙂" && m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins && t.id == ids[1])));
    }

    /// 修订 lists consecutive typing by one author as one change (WPS/Word):
    /// keystrokes next to, inside or right before the author's insertion
    /// join it, pauses that break undo coalescing included; backspace and
    /// forward delete grow the adjacent deletion the same way.
    #[test]
    fn tracked_typing_and_deleting_continue_one_revision() {
        let revisions = |c: &Core, id: BlockId| -> Vec<(String, Tracked)> {
            let text = c.text_of(id).unwrap();
            let mut out: Vec<(String, Tracked)> = Vec::new();
            for (r, m) in text.spans() {
                let Some(t) = &m.tracked else { continue };
                match out.last_mut() { Some((s, last)) if last == t => s.push_str(&text.text[r]), _ => out.push((text.text[r].to_string(), t.clone())) }
            }
            out
        };
        let mut c = tracked_doc(RichText::plain("ab"), "Ada");
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 1));
        for (i, ch) in "修订测试abcdefgh".chars().enumerate() {
            if i == 6 { c.break_coalescing(); }
            c.insert_text(&ch.to_string());
        }
        let typed = revisions(&c, id);
        assert_eq!(typed.len(), 1, "{typed:?}");
        assert_eq!((typed[0].0.as_str(), typed[0].1.kind, typed[0].1.author.as_str()), ("修订测试abcdefgh", TrackKind::Ins, "Ada"));
        c.sel = Selection::caret(Pos::new(id, 1 + "修订".len()));
        c.insert_text("X");
        c.sel = Selection::caret(Pos::new(id, 1));
        c.replace_in_block(id, 1..1, "Y");
        assert_eq!(c.text_of(id).unwrap().text, "aY修订X测试abcdefghb");
        assert_eq!(revisions(&c, id), vec![("Y修订X测试abcdefgh".to_string(), typed[0].1.clone())]);
        assert!(c.review_by_id(ReviewKind::Text, &typed[0].1.id, false));
        assert_eq!(c.text_of(id).unwrap().text, "ab");

        // Another author's adjacent insertion is not continued.
        let mut text = RichText::default();
        text.push("x", Marks { tracked: Some(Tracked { kind: TrackKind::Ins, id: "7".into(), author: "Other".into(), date: "2026-01-01T00:00:00Z".into() }), ..Default::default() });
        let mut c = tracked_doc(text, "Ada");
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 1));
        c.insert_text("y");
        let ids: Vec<_> = revisions(&c, id).into_iter().map(|(s, t)| (s, t.id, t.author)).collect();
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], ("x".into(), "7".into(), "Other".into()));
        assert_ne!(ids[1].1, "7");

        let mut c = tracked_doc(RichText::plain("abcdef"), "Ada");
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 6));
        for _ in 0..3 { c.backspace(); c.break_coalescing(); }
        c.sel = Selection::caret(Pos::new(id, 0));
        for _ in 0..2 { c.delete_forward(); c.break_coalescing(); }
        let deleted = revisions(&c, id);
        assert_eq!(deleted.iter().map(|(s, t)| (s.as_str(), t.kind)).collect::<Vec<_>>(), vec![("ab", TrackKind::Del), ("def", TrackKind::Del)]);
        assert_ne!(deleted[0].1.id, deleted[1].1.id);
        assert_eq!(c.text_of(id).unwrap().text, "abcdef");
    }

    #[test]
    fn tracked_backspace_skips_existing_deletions() {
        let mut text = RichText::default();
        text.push("A", Marks::default());
        text.push("B", Marks { tracked: Some(Tracked { kind: TrackKind::Del, id: "41".into(), author: "Other".into(), date: "2026-01-01T00:00:00Z".into() }), ..Default::default() });
        let mut c = tracked_doc(text, "Local Author");
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 2));
        c.backspace();
        let spans: Vec<_> = c.text_of(id).unwrap().spans().map(|(r, m)| (c.text_of(id).unwrap().text[r].to_string(), m.tracked.clone())).collect();
        assert_eq!(spans.iter().map(|(s, _)| s.as_str()).collect::<String>(), "AB");
        assert_eq!(spans[0].1.as_ref().unwrap().kind, TrackKind::Del);
        assert_eq!(spans[1].1.as_ref().unwrap().id, "41");
    }

    #[test]
    fn tracked_foreign_insert_and_paragraph_boundary_are_atomic() {
        let mut text = RichText::default();
        text.push("A", Marks { tracked: Some(Tracked { kind: TrackKind::Ins, id: "8".into(), author: "Other".into(), date: "2026-01-01T00:00:00Z".into() }), ..Default::default() });
        let mut c = tracked_doc(text, "Local Author");
        let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) };
        let before = c.doc.clone();
        c.insert_text("X");
        assert_eq!(c.doc, before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::DifferentAuthorInsertion));
        c.sel = Selection::caret(Pos::new(id, 1));
        // After it a paragraph of one's own can begin.
        c.enter();
        assert_eq!(c.take_track_error(), None);
        assert_eq!((c.doc.blocks.len(), c.doc.blocks[0].text == before.blocks[0].text), (2, true));
        assert_eq!(c.doc.blocks[0].paragraph_mark.as_ref().unwrap().author, "Local Author");
        assert!(c.undo());
        assert_eq!(c.doc.blocks, before.blocks);
    }

    #[test]
    fn foreign_insertion_boundaries_allow_adjacent_edits_but_reject_inside() {
        let tracked = Tracked { kind: TrackKind::Ins, id: "8".into(), author: "Other".into(), date: "2026-01-01T00:00:00Z".into() };
        let foreign_text = || {
            let mut text = RichText::plain("L");
            text.push("甲", Marks { bold: true, tracked: Some(tracked.clone()), ..Default::default() });
            text.push("乙", Marks { italic: true, tracked: Some(tracked.clone()), ..Default::default() });
            text.push("R", Marks::default());
            text
        };
        for (range, replacement, expected) in [(0..1, "l", "Ll甲乙R"), (7..8, "r", "L甲乙Rr")] {
            let mut c = tracked_doc(foreign_text(), "Local Author");
            let id = c.doc.blocks[0].id;
            c.replace_in_block(id, range, replacement);
            assert_eq!(c.text_of(id).unwrap().text, expected);
            assert_eq!(c.take_track_error(), None);
            let foreign: Vec<_> = c.text_of(id).unwrap().spans().filter_map(|(_, m)| m.tracked.as_ref().filter(|t| t.id == "8").cloned()).collect();
            assert_eq!(foreign, vec![tracked.clone(), tracked.clone()]);
        }
        for (offset, expected) in [(1, "Lx甲乙R"), (7, "L甲乙xR")] {
            let mut c = tracked_doc(foreign_text(), "Local Author");
            let id = c.doc.blocks[0].id;
            c.replace_in_block(id, offset..offset, "x");
            assert_eq!(c.text_of(id).unwrap().text, expected);
            assert_eq!(c.take_track_error(), None);
            assert!(c.text_of(id).unwrap().spans().any(|(r, m)| &c.text_of(id).unwrap().text[r] == "x" && m.tracked.as_ref().is_some_and(|t| t.author == "Local Author")));
        }
        let mut c = tracked_doc(foreign_text(), "Local Author");
        let id = c.doc.blocks[0].id;
        let before = c.doc.clone();
        let history = c.undo.len();
        c.replace_in_block(id, 4..4, "x");
        assert_eq!(c.doc, before);
        assert_eq!(c.undo.len(), history);
        assert_eq!(c.take_track_error(), Some(TrackEditError::DifferentAuthorInsertion));
        c.replace_in_block(id, 1..4, "x");
        assert_eq!(c.doc, before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::DifferentAuthorInsertion));
    }

    #[test]
    fn successful_undo_and_redo_clear_prior_tracking_rejections() {
        let mut c = tracked_doc(RichText::plain("A"), "Local Author");
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 1));
        c.insert_text("B");
        assert!(c.insert_section_break(PageSetup::default()).is_none());
        assert_eq!(c.track_error, Some(TrackEditError::Structure));
        assert!(c.undo());
        assert_eq!(c.take_track_error(), None);
        assert!(c.dirty);
        assert_eq!(c.text_of(id).unwrap().text, "A");
        assert!(c.insert_section_break(PageSetup::default()).is_none());
        assert_eq!(c.track_error, Some(TrackEditError::Structure));
        assert!(c.redo());
        assert_eq!(c.take_track_error(), None);
        assert!(c.dirty);
        assert_eq!(c.text_of(id).unwrap().text, "AB");
    }

    #[test]
    fn untracked_input_does_not_inherit_existing_revision() {
        let mut text = RichText::default();
        text.push("A", Marks { tracked: Some(Tracked { kind: TrackKind::Del, id: "4".into(), author: "Other".into(), date: "2026-01-01T00:00:00Z".into() }), ..Default::default() });
        let b = Block::new(BlockKind::Text, text);
        let id = b.id;
        let mut c = Core::new(Document { blocks: vec![b], ..Default::default() });
        c.sel = Selection::caret(Pos::new(id, 1));
        c.insert_text("B");
        assert!(c.text_of(id).unwrap().spans().any(|(r, m)| &c.text_of(id).unwrap().text[r] == "B" && m.tracked.is_none()));
    }

    #[test]
    fn tracked_cell_text_and_invalid_grapheme_ranges() {
        let cell_text = Block::text("中文🙂");
        let cell_id = cell_text.id;
        let cell = TableCell { blocks: vec![cell_text], bg: None, border: None, valign: None, colspan: 1, rowspan: 1, vertical: false };
        let table = Table { column_grid: None, column_revisions: vec![None; 1], col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None], rows: vec![vec![cell]] };
        let table_block = Block::new(BlockKind::Table(table), RichText::default());
        let table_id = table_block.id;
        let mut c = Core::new(Document { blocks: vec![table_block], tracking: TrackSettings { enabled: true, author: "Local Author".into() }, ..Default::default() });
        c.cell_sel = Some(crate::editor::table_ops::CellSel { table: table_id, anchor: (0, 0), head: (0, 0), kind: crate::editor::table_ops::CellSelKind::Range });
        c.sel = Selection::caret(Pos::new(cell_id, "中文".len()));
        c.insert_text("語");
        assert!(c.text_of(cell_id).unwrap().spans().any(|(r, m)| &c.text_of(cell_id).unwrap().text[r] == "語" && m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins)));

        let mut c = tracked_doc(RichText::plain("a\u{301}b"), "Local Author");
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 1));
        let before = c.doc.clone();
        let history = c.undo.len();
        c.insert_text("x");
        assert_eq!(c.doc, before);
        assert_eq!(c.undo.len(), history);
        assert_eq!(c.take_track_error(), Some(TrackEditError::InvalidRange));
    }

    #[test]
    fn tracked_settings_undo_and_ids_are_core_local_and_never_reused() {
        let mut text = RichText::default();
        text.push("A", Marks { tracked: Some(Tracked { kind: TrackKind::Del, id: (u64::MAX - 1).to_string(), author: "Imported".into(), date: "2026-01-01T00:00:00Z".into() }), ..Default::default() });
        text.push("B", Marks { tracked: Some(Tracked { kind: TrackKind::Del, id: "1".into(), author: "Imported".into(), date: "2026-01-01T00:00:00Z".into() }), ..Default::default() });
        let mut c = tracked_doc(text, "Local Author");
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 2));
        c.insert_text("X");
        let first = c.text_of(id).unwrap().spans().find_map(|(_, m)| m.tracked.as_ref().filter(|t| t.kind == TrackKind::Ins).map(|t| t.id.clone())).unwrap();
        assert_eq!(first, "2");
        assert!(first.parse::<u64>().is_ok());
        assert!(c.undo());
        c.sel = Selection::caret(Pos::new(id, 2));
        c.insert_text("Y");
        let second = c.text_of(id).unwrap().spans().find_map(|(_, m)| m.tracked.as_ref().filter(|t| t.kind == TrackKind::Ins).map(|t| t.id.clone())).unwrap();
        assert_ne!(first, second);

        let mut other = tracked_doc(RichText::plain("A"), "Local Author");
        let other_id = other.doc.blocks[0].id;
        other.sel = Selection::caret(Pos::new(other_id, 1));
        other.insert_text("Z");
        assert_eq!(other.text_of(other_id).unwrap().spans().find_map(|(_, m)| m.tracked.as_ref().filter(|t| t.kind == TrackKind::Ins).map(|t| t.id.as_str())), Some("1"));

        let mut settings = doc("<title>T</title><p>text</p>");
        assert!(settings.set_tracking(true, "Reviewer"));
        assert!(settings.undo());
        assert!(!settings.doc.tracking.enabled);
        assert!(settings.redo());
        assert!(settings.doc.tracking.enabled);
        assert_eq!(settings.doc.tracking.author, "Reviewer");
    }

    #[test]
    fn tracked_replace_all_preflight_is_atomic() {
        let mut text = RichText::default();
        text.push("a", Marks::default());
        text.push("b", Marks { tracked: Some(Tracked { kind: TrackKind::Ins, id: "77".into(), author: "Other".into(), date: "2026-01-01T00:00:00Z".into() }), ..Default::default() });
        text.push("c", Marks::default());
        let mut c = tracked_doc(text, "Local Author");
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 3));
        let before = c.doc.clone();
        let selection = c.sel;
        let history = c.undo.len();
        let generation = c.generation;
        let edits = vec![(id, 0..1, "A".into()), (id, 1..2, "B".into())];
        assert_eq!(c.replace_tracked_ranges(&edits), Err(TrackEditError::DifferentAuthorInsertion));
        assert_eq!(c.doc, before);
        assert_eq!(c.sel, selection);
        assert_eq!(c.undo.len(), history);
        assert_eq!(c.generation, generation);
        assert!(!c.dirty);
        assert_eq!(c.take_track_error(), Some(TrackEditError::DifferentAuthorInsertion));

        let mut c = tracked_doc(RichText::plain("aba"), "Local Author");
        let id = c.doc.blocks[0].id;
        let edits = vec![(id, 0..1, "A".into()), (id, 2..3, "A".into())];
        assert!(c.replace_tracked_ranges(&edits).is_ok());
        assert_eq!(c.doc.blocks[0].text.text, "aAbaA");
        assert!(c.undo());
        assert_eq!(c.doc.blocks[0].text.text, "aba");
        assert!(c.doc.blocks[0].text.spans().all(|(_, m)| m.tracked.is_none()));
    }

    #[test]
    fn tracking_can_reject_an_imported_foreign_insertion_without_losing_metadata() {
        let tracked = Tracked { kind: TrackKind::Ins, id: "901".into(), author: "Another author".into(), date: "2025-10-04T02:03:04Z".into() };
        let mut text = RichText::plain("外来");
        text.update_marks(0..text.len(), |marks| marks.tracked = Some(tracked.clone()));
        let mut c = tracked_doc(text, "Local Author");
        let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, "外来".len()) };
        let before = c.doc.clone();
        c.delete_selection();
        assert_eq!(c.doc, before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::DifferentAuthorInsertion));
        assert_eq!(c.text_of(id).unwrap().spans().next().unwrap().1.tracked.as_ref(), Some(&tracked));
    }

    #[test]
    fn review_rejects_a_foreign_authors_inserted_text() {
        let mut text = RichText::plain("外来");
        text.update_marks(0..text.len(), |marks| marks.tracked = Some(Tracked { kind: TrackKind::Ins, id: "902".into(), author: "Another author".into(), date: "2025-10-04T02:03:04Z".into() }));
        let mut c = tracked_doc(text, "Local Author");
        let id = c.doc.blocks[0].id;
        assert!(c.review_at(Pos::new(id, 1), false));
        assert_eq!(c.text_of(id).unwrap().text, "");
    }

    #[test]
    fn pr18_finding3_imported_named_color_remains_editable_after_reopen() {
        let mut c = tracked_doc(RichText::plain("x"), "Ada"); let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) }; c.apply_marks(|marks| marks.text_color = Some(crate::model::ColorName("red".into())));
        let bytes = crate::docx::export(&c.doc, &Default::default()).bytes;
        let mut c = Core::new(crate::docx::import(&bytes, &Default::default()).unwrap().doc);
        let id = c.doc.blocks.iter().find(|block| block.text.text == "x").unwrap().id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) }; c.apply_marks(|marks| marks.italic = true);
        assert!(c.text_of(id).unwrap().marks_at(0).italic, "{:?}", c.take_track_error());
        assert!(crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()).is_ok());
    }

    #[test]
    fn pr18_new2_hyperlink_formatting_never_saves_unopenable_history() {
        let mut text = RichText::default(); text.push("link", Marks { link: Some("https://example.org".into()), ..Default::default() });
        let mut c = tracked_doc(text, "Ada"); let id = c.doc.blocks[0].id; let before = c.doc.clone();
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 4) }; c.apply_marks(|marks| marks.bold = true);
        if c.take_track_error().is_some() { assert_eq!(c.doc, before); } else {
            let result = crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()); assert!(result.is_ok(), "{:?}", result.err());
        }
    }

    #[test]
    fn tracked_formatting_coalesces_and_reject_restores_original_marks() {
        let mut c = tracked_doc(RichText::plain("🙂x"), "Local Author");
        let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, "🙂x".len()) };
        c.apply_marks(|m| m.bold = true);
        let revision_id = c.text_of(id).unwrap().spans().next().unwrap().1.format_revision.as_ref().unwrap().metadata.id.clone();
        c.apply_marks(|m| m.italic = true);
        let marks = c.text_of(id).unwrap().spans().next().unwrap().1;
        let revision = marks.format_revision.as_ref().unwrap();
        assert_eq!(revision.metadata.id, revision_id);
        assert!(!revision.previous.bold && !revision.previous.italic);
        assert!(marks.bold && marks.italic);
        assert!(c.review_by_id(ReviewKind::RunFormat, &revision_id, false));
        assert!(c.text_of(id).unwrap().spans().all(|(_, m)| !m.bold && !m.italic && m.format_revision.is_none()));
    }

    #[test]
    fn pr18_finding1_quote_split_never_saves_an_unopenable_revision() {
        let child = Block::text("ab"); let id = child.id; let mut quote = Block::new(BlockKind::Quote, RichText::default()); quote.children.push(child);
        let mut c = Core::new(Document { blocks: vec![quote, Block::text("after")], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
        c.sel = Selection::caret(Pos::new(id, 1)); let before = c.doc.clone(); c.enter();
        if c.take_track_error().is_some() { assert_eq!(c.doc, before); } else {
            let reopened = crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()); assert!(reopened.is_ok(), "{:?}", reopened.err());
        }
    }

    #[test]
    fn an_empty_new_paragraph_next_to_an_atomic_goes_with_its_revision() {
        let image = || Block::new(BlockKind::Image { src_kind: "src".into(), src: "test.png".into(), caption: None, width: None, height: None, wrap: None, crop: None }, RichText::default());
        for (label, atomic, forward) in [("image before empty left", image(), false), ("table before empty left", crate::legacy::table_block(vec![vec!["cell".into()]]), false), ("table after empty right", crate::legacy::table_block(vec![vec!["cell".into()]]), true)] {
            let mut c = tracked_doc(RichText::plain("text"), "Ada"); let left = c.doc.blocks[0].id;
            c.sel = Selection::caret(Pos::new(left, if forward { 4 } else { 0 })); c.enter(); let (left, right) = (c.doc.blocks[0].id, c.doc.blocks[1].id); c.set_tracking(false, "Ada");
            c.insert_blocks_at(vec![atomic], if forward { right } else { left }, if forward { DropPlace::After } else { DropPlace::Before });
            c.sel = Selection::caret(Pos::new(if forward { right } else { left }, 0));
            if forward { c.delete_forward(); } else { c.backspace(); }
            assert_eq!(c.doc.blocks.len(), 2, "{label}");
            assert_eq!(c.doc.blocks.iter().map(|b| (b.text.text.as_str(), b.paragraph_mark.is_some())).find(|b| !b.0.is_empty()), Some(("text", false)), "{label}");
        }
    }

    #[test]
    fn pr18_round3_0007_pending_break_allows_adjacent_image_deletion() {
        let mut c = tracked_doc(RichText::plain("ab"), "Ada"); let left = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(left, 1)); c.enter(); let right = c.doc.blocks[1].id; c.set_tracking(false, "Ada");
        let image = Block::new(BlockKind::Image { src_kind: "src".into(), src: "test.png".into(), caption: None, width: None, height: None, wrap: None, crop: None }, RichText::default()); let image_id = image.id;
        c.insert_blocks_at(vec![image], right, DropPlace::After); c.sel = Selection::caret(Pos::new(right, 1)); c.delete_forward();
        assert!(c.block(image_id).is_none()); assert!(c.block(left).unwrap().paragraph_mark.is_some());
    }

    #[test]
    fn an_untracked_merge_takes_the_pending_break_with_it() {
        let mut c = tracked_doc(RichText::plain("ab"), "Ada"); let left = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(left, 1)); c.enter(); let right = c.doc.blocks[1].id; c.doc.blocks.push(Block::text("tail"));
        c.set_tracking(false, "Ada"); c.sel = Selection::caret(Pos::new(right, 0)); c.backspace();
        // It is not a break before "tail" now.
        assert_eq!(c.doc.blocks.iter().map(|b| (b.text.text.as_str(), b.paragraph_mark.is_some())).collect::<Vec<_>>(), [("ab", false), ("tail", false)]);
    }

    #[test]
    fn tracked_paragraph_format_and_boundary_reviews_restore_or_join() {
        let mut c = tracked_doc(RichText::plain("A🙂B"), "Local Author");
        let id = c.doc.blocks[0].id;
        c.set_align(&[id], Align::Center);
        let format_id = c.block(id).unwrap().paragraph_format_revision.as_ref().unwrap().metadata.id.clone();
        c.set_align(&[id], Align::Right);
        assert_eq!(c.block(id).unwrap().paragraph_format_revision.as_ref().unwrap().metadata.id, format_id);
        assert_eq!(c.block(id).unwrap().paragraph_format_revision.as_ref().unwrap().previous.align, Align::Left);
        assert!(c.review_by_id(ReviewKind::ParagraphFormat, &format_id, false));
        assert_eq!(c.block(id).unwrap().align, Align::Left);

        c.sel = Selection::caret(Pos::new(id, 1));
        c.enter();
        let mark_id = c.block(id).unwrap().paragraph_mark.as_ref().unwrap().id.clone();
        assert_eq!(c.doc.blocks.len(), 2);
        assert_eq!(c.doc.blocks[0].text.text, "A");
        assert_eq!(c.doc.blocks[1].text.text, "🙂B");
        assert!(c.review_by_id(ReviewKind::ParagraphMark, &mark_id, false));
        assert_eq!(c.doc.blocks.len(), 1);
        assert_eq!(c.doc.blocks[0].text.text, "A🙂B");
    }

    #[test]
    fn tracked_paragraph_formatting_rejects_unsupported_blocks_and_allocation_failure_atomically() {
        let table = Block::new(BlockKind::Table(Table { column_grid: None, column_revisions: vec![None; 1],
            col_widths: vec![100.],
            col_aligns: vec![],
            header_rows: 0,
            header_col: false,
            row_revisions: vec![None],
            rows: vec![vec![TableCell::empty()]],
        }), RichText::default());
        let id = table.id;
        let mut c = Core::new(Document {
            blocks: vec![table],
            tracking: TrackSettings { enabled: true, author: "Ada".into() },
            ..Default::default()
        });
        let before = c.doc.clone();
        c.set_align(&[id], Align::Center);
        assert_eq!(c.doc, before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
        c.set_block_bg(&[id], None);
        assert_eq!(c.doc, before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
        c.update_paragraph(&[id], |paragraph| paragraph.indent_left = 4.);
        assert_eq!(c.doc, before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));

        let mut c = tracked_doc(RichText::plain("x"), "Ada");
        let id = c.doc.blocks[0].id;
        c.next_track_id = u64::MAX as u128 + 1;
        let before = c.doc.clone();
        c.set_align(&[id], Align::Center);
        assert_eq!(c.doc, before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::Structure));
    }

    #[test]
    fn tracked_paragraph_formatting_reverts_to_original_without_a_phantom_revision() {
        let mut c = tracked_doc(RichText::plain("x"), "Ada");
        let id = c.doc.blocks[0].id;
        c.set_align(&[id], Align::Center);
        assert!(c.block(id).unwrap().paragraph_format_revision.is_some());
        c.set_align(&[id], Align::Left);
        assert_eq!(c.block(id).unwrap().align, Align::Left);
        assert!(c.block(id).unwrap().paragraph_format_revision.is_none());
    }

    #[test]
    fn tracked_paragraph_formatting_rejects_classified_paragraphs_and_unreopenable_ranges() {
        for kind in [BlockKind::Heading { level: 1, seq_auto: false }, BlockKind::Bullet, BlockKind::Ordered { seq: None }, BlockKind::Todo { done: false }] {
            let block = Block::new(kind, RichText::plain("x"));
            let id = block.id;
            let mut c = Core::new(Document {
                blocks: vec![block],
                tracking: TrackSettings { enabled: true, author: "Ada".into() },
                ..Default::default()
            });
            let before = c.doc.clone();
            c.set_align(&[id], Align::Center);
            assert_eq!(c.doc, before);
            assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
        }

        let mut c = tracked_doc(RichText::plain("x"), "Ada");
        let id = c.doc.blocks[0].id;
        let before = c.doc.clone();
        c.update_paragraph(&[id], |paragraph| paragraph.indent_left = 2113.);
        assert_eq!(c.doc, before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
    }

    #[test]
    fn tracked_caret_formatting_does_not_leave_format_history_on_inserted_text() {
        let mut c = tracked_doc(RichText::plain(""), "Local Author");
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, 0));
        c.pending_marks = Some(Marks { bold: true, ..Default::default() });
        c.insert_text("加🙂");
        let marks = c.text_of(id).unwrap().spans().next().unwrap().1;
        assert!(marks.bold);
        assert_eq!(marks.tracked.as_ref().unwrap().kind, TrackKind::Ins);
        assert!(marks.format_revision.is_none());
    }

    #[test]
    fn tracked_formatting_off_preserves_link_only_changes_and_tracking_rejects_metadata_atomically() {
        let mut c = Core::new(Document { blocks: vec![Block::text("x")], ..Default::default() });
        let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) };
        c.apply_marks(|marks| marks.link = Some("https://example.test".into()));
        assert_eq!(c.text_of(id).unwrap().spans().next().unwrap().1.link.as_deref(), Some("https://example.test"));

        c.set_tracking(true, "Ada");
        let before = c.text_of(id).unwrap().spans().next().unwrap().1.clone();
        c.apply_marks(|marks| {
            marks.bold = true;
            marks.link = Some("https://other.example".into());
        });
        assert_eq!(c.text_of(id).unwrap().spans().next().unwrap().1, &before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
    }

    #[test]
    fn tracked_formatting_rejects_overlapping_foreign_insertions_and_deletions_for_apply_and_toggle() {
        fn is_bold(marks: &Marks) -> bool { marks.bold }
        fn set_bold(marks: &mut Marks, value: bool) { marks.bold = value; }

        for (kind, author) in [(TrackKind::Ins, "Grace"), (TrackKind::Del, "Ada")] {
            let mut text = RichText::default();
            text.push("x", Marks { tracked: Some(Tracked { kind, id: "foreign".into(), author: author.into(), date: "2026-01-01T00:00:00Z".into() }), ..Default::default() });
            let mut c = tracked_doc(text.clone(), "Ada");
            let id = c.doc.blocks[0].id;
            c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) };
            c.apply_marks(|marks| marks.bold = true);
            assert_eq!(c.text_of(id).unwrap(), &text);
            assert_eq!(c.take_track_error(), Some(TrackEditError::DifferentAuthorRevision));

            let mut c = tracked_doc(text.clone(), "Ada");
            let id = c.doc.blocks[0].id;
            c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) };
            c.toggle_mark(is_bold, set_bold);
            assert_eq!(c.text_of(id).unwrap(), &text);
            assert_eq!(c.take_track_error(), Some(TrackEditError::DifferentAuthorRevision));
        }
    }

    #[test]
    fn tracked_table_row_allocation_is_atomic_and_foreign_ids_stay_reserved() {
        let make = |markers| {
            let table = Table { column_grid: None, column_revisions: vec![None; 1], col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: markers, rows: vec![vec![TableCell::empty()], vec![TableCell::empty()]] };
            let block = Block::new(BlockKind::Table(table), RichText::default());
            let id = block.id;
            (Core::new(Document { blocks: vec![block], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() }), id)
        };
        let (mut c, table) = make(vec![None, None]);
        c.next_track_id = u64::MAX as u128 + 1;
        let before = c.doc.clone();
        c.table_insert(table, false, 1);
        assert_eq!(c.doc, before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::IdExhausted));
        assert!(!c.undo());
        c.select_cells(crate::editor::table_ops::CellSel { table, anchor: (1, 0), head: (1, 0), kind: crate::editor::table_ops::CellSelKind::Rows });
        let selection = c.sel;
        c.table_delete_selected();
        assert_eq!(c.doc, before); assert_eq!(c.sel, selection);
        assert_eq!(c.take_track_error(), Some(TrackEditError::IdExhausted));
        assert!(!c.undo());

        let marker = Tracked { kind: TrackKind::Ins, id: "1".into(), author: "Foreign".into(), date: "date".into() };
        let (mut c, table) = make(vec![None, Some(marker)]);
        assert!(c.review_by_id(ReviewKind::TableRow, "1", true));
        c.table_insert(table, false, 2);
        assert_ne!(c.table(table).unwrap().row_revisions[2].as_ref().unwrap().id, "1");
    }

    #[test]
    fn tracked_toggle_formatting_does_not_apply_when_revision_id_allocation_fails() {
        fn is_bold(marks: &Marks) -> bool { marks.bold }
        fn set_bold(marks: &mut Marks, value: bool) { marks.bold = value; }

        let mut c = tracked_doc(RichText::plain("x"), "Ada");
        let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) };
        c.next_track_id = u64::MAX as u128 + 1;
        c.toggle_mark(is_bold, set_bold);
        let marks = c.text_of(id).unwrap().spans().next().unwrap().1;
        assert!(!marks.bold && marks.format_revision.is_none());
        assert_eq!(c.take_track_error(), Some(TrackEditError::Structure));
    }

    #[test]
    fn pr18_finding2_code_font_guards_agree_with_reopen() {
        let mut failures = vec![];
        for font in ["Menlo", "Cascadia Code", "consol"] {
            let mut c = tracked_doc(RichText::plain("x"), "Ada"); let id = c.doc.blocks[0].id; let before = c.doc.clone();
            c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) }; c.apply_marks(|marks| marks.font = Some(font.into()));
            if c.take_track_error().is_some() { assert_eq!(c.doc, before); } else {
                let reopened = crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default());
                if let Err(error) = reopened { failures.push(format!("{font}: {error:?}")); }
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn pr18_round3_0002_brush_keeps_matching_color_representations() {
        for palette_only in [false, true] {
            let mut text = RichText::default(); text.push("text", Marks { text_color: Some(ColorName("red".into())), color_hex: Some(0xff0000), ..Default::default() });
            let mut c = tracked_doc(text, "Ada"); let id = c.doc.blocks[0].id; c.set_tracking(false, "Ada");
            c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 4) };
            c.apply_marks(|m| { if palette_only { m.color_hex = None; } else { m.text_color = None; } });
            let m = c.text_of(id).unwrap().spans().next().unwrap().1;
            if palette_only { assert_eq!(m.text_color, Some(ColorName("red".into()))); } else { assert_eq!(m.color_hex, Some(0xff0000)); }
        }
    }

    #[test]
    fn pr18_new7_recolor_discards_stale_palette_name() {
        let mut text = RichText::default(); text.push("x", Marks { text_color: Some(ColorName("red".into())), ..Default::default() });
        let source = tracked_doc(text, "Ada"); let imported = crate::docx::import(&crate::docx::export(&source.doc, &Default::default()).bytes, &Default::default()).unwrap();
        let mut c = Core::new(imported.doc); let id = c.doc.blocks[0].id; c.set_tracking(false, "Ada");
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) }; c.apply_marks(|marks| marks.color_hex = Some(0x123456));
        let marks = c.doc.blocks[0].text.spans().next().unwrap().1; assert_eq!(marks.color_hex, Some(0x123456)); assert!(marks.text_color.is_none());
        c.set_tracking(true, "Ada"); c.apply_marks(|marks| marks.bold = true); assert!(c.take_track_error().is_none());
        assert!(crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()).is_ok());
    }

    #[test]
    fn tracked_formatting_rejects_run_values_the_docx_importer_cannot_reopen() {
        fn monospace(marks: &mut Marks) { marks.font = Some("Consolas".into()); }
        fn fractional_size(marks: &mut Marks) { marks.size = Some(12.25); }
        fn oversized(marks: &mut Marks) { marks.size = Some(401.); }
        fn oversized_color(marks: &mut Marks) { marks.color_hex = Some(0x0100_0000); }
        fn code_shading(marks: &mut Marks) { marks.bg_color = Some(ColorName("light-gray".into())); }

        let updates: [fn(&mut Marks); 5] = [monospace, fractional_size, oversized, oversized_color, code_shading];
        for update in updates {
            let mut c = tracked_doc(RichText::plain("x"), "Ada");
            let id = c.doc.blocks[0].id;
            c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) };
            let before = c.doc.clone();
            c.apply_marks(update);
            assert_eq!(c.doc, before);
            assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
        }
    }

    #[test]
    fn tracked_formatting_refuses_unmodeled_wordart_run_effects() {
        let mut text = RichText::default(); text.push("x", Marks { word_art_effect_xml: Some(vec![]), ..Default::default() });
        let mut c = tracked_doc(text, "Ada"); let id = c.doc.blocks[0].id; let before = c.doc.clone();
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) }; c.apply_marks(|marks| marks.bold = true);
        assert_eq!(c.doc, before); assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
    }

    #[test]
    fn tracked_formatting_rejects_code_and_inline_object_revisions() {
        let inline = Inline { kind: InlineKind::Other { tag: "object".into() }, xml: "<object/>".into() };
        for (value, marks) in [("x", Marks { code: true, ..Default::default() }), ("\u{FFFC}", Marks { inline: Some(inline), ..Default::default() })] {
            let mut text = RichText::default();
            text.push(value, marks.clone());
            let mut c = tracked_doc(text.clone(), "Ada");
            let id = c.doc.blocks[0].id;
            c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, value.len()) };
            c.apply_marks(|marks| marks.bold = true);
            assert_eq!(c.text_of(id).unwrap(), &text);
            assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
        }

        let normal = Block::text("a");
        let code = Block::new(BlockKind::Code { lang: "plaintext".into(), caption: None, wrap: false }, RichText::plain("b"));
        let ids = [normal.id, code.id];
        let mut c = Core::new(Document {
            blocks: vec![normal, code],
            tracking: TrackSettings { enabled: true, author: "Ada".into() },
            ..Default::default()
        });
        c.sel = Selection { anchor: Pos::new(ids[0], 0), head: Pos::new(ids[1], 1) };
        c.apply_marks(|marks| marks.bold = true);
        assert!(c.text_of(ids[0]).unwrap().spans().all(|(_, marks)| !marks.bold && marks.format_revision.is_none()));
        assert!(c.text_of(ids[1]).unwrap().spans().all(|(_, marks)| !marks.bold && marks.format_revision.is_none()));
        assert_eq!(c.take_track_error(), Some(TrackEditError::Formatting));
    }

    #[test]
    fn pr18_round3_0001_comments_survive_pending_format_history() {
        let mut c = tracked_doc(RichText::plain("text"), "Ada"); let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 4) }; c.apply_marks(|m| m.bold = true); c.set_tracking(false, "Ada");
        c.apply_marks(|m| m.comment = Some("note".into()));
        assert_eq!(c.text_of(id).unwrap().spans().next().unwrap().1.comment.as_deref(), Some("note"));
        c.review_all(false); assert_eq!(c.text_of(id).unwrap().spans().next().unwrap().1.comment.as_deref(), Some("note"));
    }

    #[test]
    fn pr18_new8_untracked_formatting_does_not_get_erased_by_rejection() {
        let mut lost = vec![];
        for paragraph in [false, true] {
            let mut c = tracked_doc(RichText::plain("x"), "Ada"); let id = c.doc.blocks[0].id; c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) };
            if paragraph { c.set_align(&[id], Align::Center); } else { c.apply_marks(|marks| marks.bold = true); }
            c.set_tracking(false, "Ada"); let before = c.doc.clone();
            if paragraph { c.update_paragraph(&[id], |para| para.space_after = 12.); } else { c.apply_marks(|marks| marks.italic = true); }
            if c.take_track_error().is_some() { assert_eq!(c.doc, before); } else {
                c.review_all(false);
                let retained = if paragraph { c.doc.blocks[0].para.space_after == 12. } else { c.doc.blocks[0].text.spans().all(|(_, marks)| marks.italic) };
                if !retained { lost.push(if paragraph { "paragraph" } else { "run" }); }
            }
        }
        assert!(lost.is_empty(), "lost later untracked formatting: {lost:?}");
    }

    #[test]
    fn tracked_revision_targets_same_position_kinds_independently() {
        let mut text = RichText::default();
        text.push("x", Marks {
            bold: true,
            tracked: Some(Tracked { kind: TrackKind::Ins, id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() }),
            format_revision: Some(RunFormatRevision {
                metadata: RevisionMetadata { id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:01Z".into() },
                previous: Box::new(Marks::default()),
            }),
            ..Default::default()
        });
        let mut paragraph = Block::new(BlockKind::Text, text);
        paragraph.align = Align::Center;
        paragraph.paragraph_format_revision = Some(ParagraphFormatRevision {
            metadata: RevisionMetadata { id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:02Z".into() },
            previous: ParagraphFormat::default(),
        });
        paragraph.paragraph_mark = Some(Tracked { kind: TrackKind::Ins, id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:03Z".into() });
        let id = paragraph.id;
        let mut c = Core::new(Document { blocks: vec![paragraph, Block::text("y")], ..Default::default() });
        let position = Pos::new(id, 0);
        let mut targets = vec![c.next_review(position, None, true).unwrap()];
        for _ in 1..4 {
            let current = targets.last().cloned();
            targets.push(c.next_review(position, current.as_ref(), true).unwrap());
        }
        let kinds: Vec<_> = targets.iter().map(|target| target.kind).collect();
        assert_eq!(kinds, vec![ReviewKind::Text, ReviewKind::RunFormat, ReviewKind::ParagraphFormat, ReviewKind::ParagraphMark]);

        assert!(c.review_target(&targets[0], true));
        let marks = c.text_of(id).unwrap().spans().next().unwrap().1;
        assert!(marks.tracked.is_none());
        assert!(marks.format_revision.is_some());
        assert!(c.review_target(&targets[1], false));
        assert!(!c.text_of(id).unwrap().spans().next().unwrap().1.bold);
        assert_eq!(c.block(id).unwrap().align, Align::Center);
        assert!(c.review_target(&targets[2], false));
        assert_eq!(c.block(id).unwrap().align, Align::Left);
        assert!(c.review_target(&targets[3], false));
        assert_eq!(c.doc.blocks.len(), 1);
        assert_eq!(c.doc.blocks[0].text.text, "xy");
        assert!(!c.has_tracked());
    }

    #[test]
    fn tracked_revision_empty_ids_are_scoped_to_the_target_position() {
        let mut blocks = Vec::new();
        for text in ["a", "b", "c"] {
            let mut rich = RichText::default();
            rich.push(text, Marks {
                bold: true,
                tracked: Some(Tracked { kind: TrackKind::Ins, id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() }),
                format_revision: Some(RunFormatRevision {
                    metadata: RevisionMetadata { id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() },
                    previous: Box::new(Marks::default()),
                }),
                ..Default::default()
            });
            let mut block = Block::new(BlockKind::Text, rich);
            block.align = Align::Center;
            block.paragraph_format_revision = Some(ParagraphFormatRevision {
                metadata: RevisionMetadata { id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() },
                previous: ParagraphFormat::default(),
            });
            block.paragraph_mark = Some(Tracked { kind: TrackKind::Ins, id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() });
            blocks.push(block);
        }
        let ids: Vec<_> = blocks.iter().map(|block| block.id).collect();
        let mut c = Core::new(Document { blocks, ..Default::default() });
        assert!(!c.review_by_id(ReviewKind::Text, "", true));
        let targets = [
            ReviewTarget { position: Pos::new(ids[1], 0), kind: ReviewKind::Text, id: String::new() },
            ReviewTarget { position: Pos::new(ids[1], 0), kind: ReviewKind::RunFormat, id: String::new() },
            ReviewTarget { position: Pos::new(ids[1], 0), kind: ReviewKind::ParagraphFormat, id: String::new() },
            ReviewTarget { position: Pos::new(ids[1], 0), kind: ReviewKind::ParagraphMark, id: String::new() },
        ];
        assert!(c.review_target(&targets[0], true));
        assert!(c.text_of(ids[0]).unwrap().spans().next().unwrap().1.tracked.is_some());
        assert!(c.text_of(ids[1]).unwrap().spans().next().unwrap().1.tracked.is_none());
        assert!(c.review_target(&targets[1], false));
        assert!(c.text_of(ids[0]).unwrap().spans().next().unwrap().1.format_revision.is_some());
        assert!(!c.text_of(ids[1]).unwrap().spans().next().unwrap().1.bold);
        assert!(c.review_target(&targets[2], false));
        assert_eq!(c.block(ids[0]).unwrap().align, Align::Center);
        assert_eq!(c.block(ids[1]).unwrap().align, Align::Left);
        assert!(c.review_target(&targets[3], true));
        assert!(c.block(ids[0]).unwrap().paragraph_mark.is_some());
        assert!(c.block(ids[1]).unwrap().paragraph_mark.is_none());
    }

    #[test]
    fn tracked_revision_review_all_paragraph_changes_are_one_undo_checkpoint() {
        let mut first = Block::text("a");
        first.paragraph_mark = Some(Tracked { kind: TrackKind::Ins, id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() });
        first.paragraph_format_revision = Some(ParagraphFormatRevision {
            metadata: RevisionMetadata { id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() },
            previous: ParagraphFormat::default(),
        });
        first.align = Align::Center;
        let mut second = Block::text("b");
        second.text.update_marks(0..1, |marks| marks.format_revision = Some(RunFormatRevision {
            metadata: RevisionMetadata { id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() },
            previous: Box::new(Marks::default()),
        }));
        second.align = Align::Center;
        second.paragraph_format_revision = Some(ParagraphFormatRevision {
            metadata: RevisionMetadata { id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() },
            previous: ParagraphFormat::default(),
        });
        let mut c = Core::new(Document { blocks: vec![first, second], ..Default::default() });
        let before = c.doc.clone();
        assert!(c.review_all(false) > 0);
        assert_eq!(c.doc.blocks.len(), 1);
        assert_eq!(c.doc.blocks[0].text.text, "ab");
        assert!(!c.has_tracked());
        assert!(c.undo());
        assert_eq!(c.doc, before);
        assert!(!c.undo());
    }

    #[test]
    fn tracked_revision_review_range_paragraph_changes_are_one_undo_checkpoint() {
        let mut first = Block::text("a");
        first.paragraph_mark = Some(Tracked { kind: TrackKind::Ins, id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() });
        let mut second = Block::text("b");
        second.align = Align::Center;
        second.paragraph_format_revision = Some(ParagraphFormatRevision {
            metadata: RevisionMetadata { id: String::new(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() },
            previous: ParagraphFormat::default(),
        });
        let ids = [first.id, second.id];
        let mut c = Core::new(Document { blocks: vec![first, second], ..Default::default() });
        let before = c.doc.clone();
        assert!(c.review_range(Pos::new(ids[0], 0), Pos::new(ids[1], 1), false) > 0);
        assert_eq!(c.doc.blocks.len(), 1);
        assert_eq!(c.doc.blocks[0].text.text, "ab");
        assert!(!c.has_tracked());
        assert!(c.undo());
        assert_eq!(c.doc, before);
    }

    #[test]
    fn tracked_review_range_keeps_selection_in_scope_when_join_removes_endpoint() {
        let cell = TableCell { blocks: vec![Block::text("left"), Block::text("right")], ..TableCell::empty() };
        let table = Block::new(BlockKind::Table(Table { column_grid: None, column_revisions: vec![None; 1],
            col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None], rows: vec![vec![cell]],
        }), RichText::default());
        let outside = Block::text("outside");
        let ids = match &table.kind {
            BlockKind::Table(table) => [table.rows[0][0].blocks[0].id, table.rows[0][0].blocks[1].id],
            _ => unreachable!(),
        };
        let mut c = Core::new(Document {
            blocks: vec![outside, table],
            tracking: TrackSettings { enabled: true, author: "Ada".into() },
            ..Default::default()
        });
        c.sel = Selection::caret(Pos::new(ids[1], 0));
        c.backspace();
        c.sel = Selection { anchor: Pos::new(ids[0], 0), head: Pos::new(ids[1], 0) };
        assert!(c.review_range(Pos::new(ids[0], 0), Pos::new(ids[1], 0), true) > 0);
        assert_eq!(c.block(ids[0]).unwrap().text.text, "leftright");
        assert_eq!(c.sel.anchor.block, ids[0]);
        assert_eq!(c.sel.head.block, ids[0]);
        let units = c.units();
        let anchor_scope = units.iter().find(|unit| unit.id == c.sel.anchor.block).unwrap().scope;
        let head_scope = units.iter().find(|unit| unit.id == c.sel.head.block).unwrap().scope;
        assert_eq!(anchor_scope, head_scope);
    }

    #[test]
    fn a_rejected_paragraph_end_leaves_that_of_the_next_one() {
        for paragraph_format in [true, false] {
            let mut left = Block::text("left");
            left.paragraph_mark = Some(Tracked { kind: TrackKind::Ins, id: "left-mark".into(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() });
            let mut right = Block::text("right");
            if paragraph_format {
                right.paragraph_format_revision = Some(ParagraphFormatRevision {
                    metadata: RevisionMetadata { id: "right-format".into(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() },
                    previous: ParagraphFormat::default(),
                });
            } else {
                right.paragraph_mark = Some(Tracked { kind: TrackKind::Ins, id: "right-mark".into(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() });
            }
            let (id, mark, format) = (left.id, right.paragraph_mark.clone(), right.paragraph_format_revision.clone());
            let mut c = Core::new(Document { blocks: vec![left, right], ..Default::default() });
            let target = ReviewTarget { position: Pos::new(id, 0), kind: ReviewKind::ParagraphMark, id: "left-mark".into() };
            assert!(c.review_target(&target, false));
            let [b] = &c.doc.blocks[..] else { panic!("{:?}", c.doc.blocks) };
            assert_eq!((b.id, b.text.text.as_str(), &b.paragraph_mark, &b.paragraph_format_revision), (id, "leftright", &mark, &format));
        }
    }

    #[test]
    fn pr18_new5_quote_alignment_never_saves_unopenable_history() {
        let child = Block::text("quote"); let id = child.id; let mut quote = Block::new(BlockKind::Quote, RichText::default()); quote.children.push(child);
        let mut c = Core::new(Document { blocks: vec![quote], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() }); let before = c.doc.clone();
        c.set_align(&[id], Align::Center);
        if c.take_track_error().is_some() { assert_eq!(c.doc, before); } else {
            let result = crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()); assert!(result.is_ok(), "{:?}", result.err());
        }
    }

    #[test]
    fn tracked_paragraph_boundaries_reject_inline_objects_and_endpoint_formatting() {
        let mut c = tracked_doc(RichText::plain("abcd"), "Ada");
        let left = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(left, 2));
        c.enter();
        let right = c.doc.blocks[1].id;
        let after_first_split = c.doc.clone();
        c.set_align(&[right], Align::Center);
        assert_eq!(c.doc, after_first_split);
        assert_eq!(c.take_track_error(), Some(TrackEditError::ParagraphBoundary));
        c.set_align(&[left], Align::Center);
        assert_eq!(c.doc, after_first_split);
        assert_eq!(c.take_track_error(), Some(TrackEditError::ParagraphBoundary));

        let tail = Block::text("tail");
        let tail_id = tail.id;
        c.doc.blocks.push(tail);
        let before_delete = c.doc.clone();
        c.sel = Selection::caret(Pos::new(right, c.block(right).unwrap().text.len()));
        // The next end is a change of its own.
        c.delete_forward();
        assert_eq!(c.doc.blocks.iter().map(|b| b.paragraph_mark.as_ref().map(|t| t.kind)).collect::<Vec<_>>(), [Some(TrackKind::Ins), Some(TrackKind::Del), None]);
        assert!(c.undo());
        assert_eq!(c.doc.blocks, before_delete.blocks);
        c.sel = Selection::caret(Pos::new(tail_id, 0));
        c.backspace();
        assert_eq!(c.doc.blocks[1].paragraph_mark.as_ref().map(|t| t.kind), Some(TrackKind::Del));

        let inline = Inline { kind: InlineKind::Other { tag: "object".into() }, xml: "<object/>".into() };
        let mut object_text = RichText::default();
        object_text.push("\u{FFFC}", Marks { inline: Some(inline), ..Default::default() });
        // A paragraph can be put in after an object, but not between two parts of its paragraph.
        let mut c = tracked_doc(object_text.clone(), "Ada");
        let object = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(object, object_text.len()));
        c.enter();
        assert_eq!(c.take_track_error(), None);
        assert_eq!((c.doc.blocks.len(), &c.doc.blocks[0].text), (2, &object_text));
        let mut with_text = object_text.clone();
        with_text.push("ab", Marks::default());
        let mut c = tracked_doc(with_text.clone(), "Ada");
        c.sel = Selection::caret(Pos::new(c.doc.blocks[0].id, with_text.len() - 1));
        let before = c.doc.clone();
        c.enter();
        assert_eq!(c.doc, before);
        assert_eq!(c.take_track_error(), Some(TrackEditError::ParagraphBoundary));

        let left = Block::text("left");
        let right = Block::new(BlockKind::Text, object_text);
        let right_id = right.id;
        let mut c = Core::new(Document {
            blocks: vec![left, right],
            tracking: TrackSettings { enabled: true, author: "Ada".into() },
            ..Default::default()
        });
        // The end between two paragraphs is deleted whatever is in them.
        let before = c.doc.clone();
        for (at, back) in [(Pos::new(right_id, 0), true), (Pos::new(c.doc.blocks[0].id, c.doc.blocks[0].text.len()), false)] {
            c.sel = Selection::caret(at);
            if back { c.backspace(); } else { c.delete_forward(); }
            assert_eq!(c.doc.blocks.iter().map(|b| b.paragraph_mark.as_ref().map(|t| t.kind)).collect::<Vec<_>>(), [Some(TrackKind::Del), None]);
            assert_eq!(c.sel, Selection::caret(if back { Pos::new(c.doc.blocks[0].id, c.doc.blocks[0].text.len()) } else { Pos::new(right_id, 0) }));
            assert!(c.review_all(false) > 0);
            assert_eq!(c.doc, before);
        }
    }

    #[test]
    fn pr18_new4_partial_paragraph_review_does_not_consume_trailing_break() {
        let mut c = tracked_doc(RichText::plain("abcd"), "Ada"); let left = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(left, 2)); c.enter(); let before = c.doc.clone();
        c.review_range(Pos::new(left, 0), Pos::new(left, 1), false); assert_eq!(c.doc, before);
    }

    #[test]
    fn review_range_and_undo_cover_format_revisions_once() {
        let mut c = tracked_doc(RichText::plain("x"), "Ada");
        let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) };
        c.apply_marks(|marks| marks.bold = true);
        c.set_align(&[id], Align::Center);
        let before_review = c.doc.clone();
        assert!(c.has_tracked());
        assert!(c.review_range(Pos::new(id, 0), Pos::new(id, 1), false) > 0);
        assert!(!c.has_tracked());
        assert!(c.undo());
        assert_eq!(c.doc, before_review);
        assert!(c.redo());
        assert!(!c.has_tracked());
    }

    #[test]
    fn pr18_finding4_formatted_deletion_never_saves_nested_history() {
        let mut c = tracked_doc(RichText::plain("x"), "Ada"); let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) }; c.apply_marks(|marks| marks.bold = true);
        let before = c.doc.clone(); c.delete_selection();
        if c.take_track_error().is_some() { assert_eq!(c.doc, before); } else {
            let reopened = crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()); assert!(reopened.is_ok(), "{:?}", reopened.err());
        }
    }

    #[test]
    fn tracked_text_review_drops_insertions_and_deletions_for_id_and_position_targets() {
        for (kind, accept, empty_id) in [
            (TrackKind::Del, true, false),
            (TrackKind::Ins, false, false),
            (TrackKind::Del, true, true),
            (TrackKind::Ins, false, true),
        ] {
            let revision_id = if empty_id { String::new() } else { "text-revision".into() };
            let mut text = RichText::default();
            text.push("drop", Marks { tracked: Some(Tracked { kind, id: revision_id.clone(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() }), ..Default::default() });
            let block = Block::new(BlockKind::Text, text);
            let block_id = block.id;
            let mut c = Core::new(Document { blocks: vec![block], ..Default::default() });
            let before = c.doc.clone();
            let changed = if empty_id {
                c.review_target(&ReviewTarget { position: Pos::new(block_id, 0), kind: ReviewKind::Text, id: revision_id }, accept)
            } else {
                c.review_by_id(ReviewKind::Text, &revision_id, accept)
            };
            assert!(changed);
            assert!(c.text_of(block_id).unwrap().text.is_empty());
            assert!(!c.has_tracked());
            assert!(c.undo());
            assert_eq!(c.doc, before);
        }
    }

    #[test]
    fn tracked_revision_nonempty_ids_group_only_the_requested_kind() {
        let mut blocks = Vec::new();
        for value in ["a", "b"] {
            let mut text = RichText::default();
            text.push(value, Marks {
                bold: true,
                tracked: Some(Tracked { kind: TrackKind::Ins, id: "shared".into(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() }),
                format_revision: Some(RunFormatRevision {
                    metadata: RevisionMetadata { id: "shared".into(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() },
                    previous: Box::new(Marks::default()),
                }),
                ..Default::default()
            });
            blocks.push(Block::new(BlockKind::Text, text));
        }
        let ids: Vec<_> = blocks.iter().map(|block| block.id).collect();
        let mut c = Core::new(Document { blocks, ..Default::default() });
        assert!(c.review_target(&ReviewTarget { position: Pos::new(ids[0], 0), kind: ReviewKind::Text, id: "shared".into() }, true));
        for id in &ids {
            let marks = c.text_of(*id).unwrap().spans().next().unwrap().1;
            assert!(marks.tracked.is_none());
            assert!(marks.format_revision.is_some());
        }
        assert!(c.review_target(&ReviewTarget { position: Pos::new(ids[0], 0), kind: ReviewKind::RunFormat, id: "shared".into() }, false));
        for id in &ids {
            let marks = c.text_of(*id).unwrap().spans().next().unwrap().1;
            assert!(!marks.bold);
            assert!(marks.format_revision.is_none());
        }
    }

    #[test]
    fn tracked_revision_nonempty_paragraph_mark_ids_group_safely() {
        let mut first = Block::text("a");
        first.paragraph_mark = Some(Tracked { kind: TrackKind::Ins, id: "group".into(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() });
        let mut second = Block::text("b");
        second.paragraph_mark = Some(Tracked { kind: TrackKind::Ins, id: "group".into(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() });
        let mut c = Core::new(Document { blocks: vec![first, second, Block::text("c")], ..Default::default() });
        let target = ReviewTarget { position: Pos::new(c.doc.blocks[0].id, 0), kind: ReviewKind::ParagraphMark, id: "group".into() };
        assert!(c.review_target(&target, false));
        assert_eq!(c.doc.blocks.len(), 1);
        assert_eq!(c.doc.blocks[0].text.text, "abc");
        assert!(!c.has_tracked());
    }

    #[test]
    fn inserted_and_pasted_text_do_not_duplicate_format_history() {
        let mut c = tracked_doc(RichText::plain("x"), "Ada");
        let id = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 1) };
        c.apply_marks(|marks| marks.bold = true);
        c.sel = Selection::caret(Pos::new(id, 1));
        c.insert_text("y");
        let spans: Vec<_> = c.text_of(id).unwrap().spans().collect();
        assert!(spans[0].1.format_revision.is_some());
        assert!(spans[1].1.tracked.is_some());
        assert!(spans[1].1.format_revision.is_none());

        let mut pasted = Block::text("z");
        pasted.text.update_marks(0..1, |marks| marks.format_revision = Some(RunFormatRevision {
            metadata: RevisionMetadata { id: "copied".into(), author: "Ada".into(), date: String::new() },
            previous: Box::new(Marks::default()),
        }));
        pasted.paragraph_format_revision = Some(ParagraphFormatRevision { metadata: RevisionMetadata { id: "copied-paragraph".into(), author: "Ada".into(), date: String::new() }, previous: ParagraphFormat::default() });
        let mut target = Core::new(Document { blocks: vec![Block::text("target")], ..Default::default() });
        let target_id = target.doc.blocks[0].id;
        target.sel = Selection::caret(Pos::new(target_id, 6));
        target.paste_blocks(vec![pasted]);
        assert!(target.text_of(target_id).unwrap().spans().all(|(_, marks)| marks.format_revision.is_none()));
        assert!(target.block(target_id).unwrap().paragraph_format_revision.is_none());
    }

    #[test]
    fn pr18_new1_tracked_delete_does_not_cross_cell_boundaries() {
        let blocks = crate::markdown::from_markdown("| left | right |\n| --- | --- |\n");
        let mut c = Core::new(Document { blocks, tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
        let BlockKind::Table(table) = &c.doc.blocks[0].kind else { panic!("table") }; let left = table.rows[0][0].blocks[0].id;
        c.sel = Selection::caret(Pos::new(left, 4)); let before = c.doc.clone(); c.delete_forward(); c.review_all(true); assert_eq!(c.doc, before);
        let result = crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()); assert!(result.is_ok(), "{:?}", result.err());
    }

    #[test]
    fn tracked_empty_paragraph_boundaries_and_table_cell_deletions_review() {
        let mut empty = tracked_doc(RichText::plain(""), "Ada");
        let empty_id = empty.doc.blocks[0].id;
        empty.sel = Selection::caret(Pos::new(empty_id, 0));
        empty.enter();
        let inserted_id = empty.block(empty_id).unwrap().paragraph_mark.as_ref().unwrap().id.clone();
        assert_eq!(empty.doc.blocks.len(), 2);
        assert!(empty.doc.blocks.iter().all(|b| b.text.is_empty()));
        assert!(empty.review_by_id(ReviewKind::ParagraphMark, &inserted_id, true));
        assert_eq!(empty.doc.blocks.len(), 2);
        assert!(empty.block(empty_id).unwrap().paragraph_mark.is_none());

        let mut cell = TableCell::empty();
        cell.blocks = vec![Block::text("A"), Block::text("B")];
        let table = Table { column_grid: None, column_revisions: vec![None; 1], col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None], rows: vec![vec![cell]] };
        let table_block = Block::new(BlockKind::Table(table), RichText::default());
        let mut doc = Document { blocks: vec![table_block], ..Default::default() };
        doc.tracking.enabled = true;
        doc.tracking.author = "Ada".into();
        let mut c = Core::new(doc);
        let (left, right) = match &c.doc.blocks[0].kind {
            BlockKind::Table(table) => (table.rows[0][0].blocks[0].id, table.rows[0][0].blocks[1].id),
            _ => unreachable!(),
        };
        c.sel = Selection::caret(Pos::new(right, 0));
        c.backspace();
        let rejected_id = c.block(left).unwrap().paragraph_mark.as_ref().unwrap().id.clone();
        assert_eq!(c.block(left).unwrap().paragraph_mark.as_ref().unwrap().kind, TrackKind::Del);
        assert!(c.review_by_id(ReviewKind::ParagraphMark, &rejected_id, false));
        assert_eq!(match &c.doc.blocks[0].kind { BlockKind::Table(t) => t.rows[0][0].blocks.len(), _ => 0 }, 2);

        c.sel = Selection::caret(Pos::new(right, 0));
        c.backspace();
        let accepted_id = c.block(left).unwrap().paragraph_mark.as_ref().unwrap().id.clone();
        assert!(c.review_by_id(ReviewKind::ParagraphMark, &accepted_id, true));
        match &c.doc.blocks[0].kind {
            BlockKind::Table(table) => {
                assert_eq!(table.rows[0][0].blocks.len(), 1);
                assert_eq!(table.rows[0][0].blocks[0].text.text, "AB");
            }
            _ => unreachable!(),
        }
    }
}
