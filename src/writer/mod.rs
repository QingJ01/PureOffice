//! The writer: a Word-like view of the same `pureoffice_core` document tree.
//!
//! PureOffice's writing mode is a pipeline of its own — `layout` paginates,
//! `render` paints page by page, `WriterView` handles input — and this module
//! follows that split instead of drawing paper behind the note editor's list.
//! M1: A4 pages, margins, header/footer/page number, multi-page flow, typing.
//! M2/M3 add the Ribbon commands, styles, tables and the DOCX bridge.

mod comment; // M2-comment (writer-dialogs): 批注 rail + 题注 wiring
mod review;
mod facts;
pub mod dialogs;
pub(crate) mod docview;
mod format;
pub(crate) mod equations;
pub(crate) mod images; // M4-equation (task-19): KaTeX geometry + paint
mod hf;
pub mod notes; // task-30: 脚注/尾注 markers + page rail
pub mod flow;
pub mod layout;
pub mod pdf;
pub mod render;
pub mod ribbon;
mod shapes;
mod chart_ui;
mod commands;
mod page_deco;
mod page_ui;
mod styles_ui;
mod ruler;
mod refs_ui;
mod para_ui;
mod table_style_ui;
mod vertical;
mod outline_ui;
mod merge_ui;
mod compare_ui;
mod index_ui;
mod autocorrect_ui;
mod numbering;
mod cells;
mod clip;
mod cjk_ui;
mod spell;

use crate::editor::core::{Core, EditKind, Pos, ReviewTarget, Selection};
use crate::editor::table_ops::{CellSel, CellSelKind};
use cells::Arrow;
use crate::model::{BlockId, BlockKind, ColorName, Document};
use crate::page::PageSetup;
use crate::theme::{self, Theme};
use gpui::prelude::FluentBuilder;
use gpui::*;

actions!(
    writer,
    [
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        LineStart,
        LineEnd,
        SelectAll,
        Backspace,
        Delete,
        Enter,
        Undo,
        Redo,
        Copy,
        Cut,
        Paste,
        PastePlain,
        InsertLink,
        AlignLeft,
        AlignCenter,
        AlignRight,
        Bold,
        Italic,
        Underline,
        Strike,
        AddComment,
        GrowFont,
        ShrinkFont,
        TableInsertRowBelow,
        TableInsertColRight,
        TableDeleteRow,
        TableDeleteCol,
        TableMerge,
        TableSplit,
        DismissTableMenu,
        Heading1,
        Heading2,
        Heading3,
        BodyText,
        TabKey,
        ShiftTabKey,
        SpellCheck,
    ]
);

/// Key bindings for the writing mode; scoped to the `Writer` key context so
/// the note editor's bindings are untouched. Called from `main`.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", MoveLeft, Some("Writer")),
        KeyBinding::new("right", MoveRight, Some("Writer")),
        KeyBinding::new("up", MoveUp, Some("Writer")),
        KeyBinding::new("down", MoveDown, Some("Writer")),
        KeyBinding::new("shift-left", SelectLeft, Some("Writer")),
        KeyBinding::new("shift-right", SelectRight, Some("Writer")),
        KeyBinding::new("shift-up", SelectUp, Some("Writer")),
        KeyBinding::new("shift-down", SelectDown, Some("Writer")),
        KeyBinding::new("home", LineStart, Some("Writer")),
        KeyBinding::new("end", LineEnd, Some("Writer")),
        KeyBinding::new("cmd-a", SelectAll, Some("Writer")),
        KeyBinding::new("backspace", Backspace, Some("Writer")),
        KeyBinding::new("delete", Delete, Some("Writer")),
        KeyBinding::new("enter", Enter, Some("Writer")),
        KeyBinding::new("shift-enter", Enter, Some("Writer")),
        KeyBinding::new("cmd-z", Undo, Some("Writer")),
        KeyBinding::new("cmd-shift-z", Redo, Some("Writer")),
        KeyBinding::new("cmd-c", Copy, Some("Writer")),
        KeyBinding::new("cmd-x", Cut, Some("Writer")),
        KeyBinding::new("cmd-v", Paste, Some("Writer")),
        KeyBinding::new("cmd-shift-v", PastePlain, Some("Writer")),
        KeyBinding::new("cmd-k", InsertLink, Some("Writer")),
        KeyBinding::new("cmd-shift-l", AlignLeft, Some("Writer")),
        KeyBinding::new("cmd-shift-e", AlignCenter, Some("Writer")),
        KeyBinding::new("cmd-shift-r", AlignRight, Some("Writer")),
        KeyBinding::new("cmd-b", Bold, Some("Writer")),
        KeyBinding::new("cmd-i", Italic, Some("Writer")),
        KeyBinding::new("cmd-u", Underline, Some("Writer")),
        KeyBinding::new("cmd-shift-x", Strike, Some("Writer")),
        KeyBinding::new("alt-cmd-m", AddComment, Some("Writer")),
        KeyBinding::new("cmd-shift-.", GrowFont, Some("Writer")),
        KeyBinding::new("cmd-shift-,", ShrinkFont, Some("Writer")),
        KeyBinding::new("cmd-alt-enter", TableInsertRowBelow, Some("Writer")),
        KeyBinding::new("cmd-alt-right", TableInsertColRight, Some("Writer")),
        KeyBinding::new("cmd-alt-backspace", TableDeleteRow, Some("Writer")),
        KeyBinding::new("cmd-alt-d", TableDeleteCol, Some("Writer")),
        KeyBinding::new("cmd-alt-j", TableMerge, Some("Writer")),
        KeyBinding::new("cmd-alt-k", TableSplit, Some("Writer")),
        KeyBinding::new("escape", DismissTableMenu, Some("Writer")),
        KeyBinding::new("cmd-alt-1", Heading1, Some("Writer")),
        KeyBinding::new("cmd-alt-2", Heading2, Some("Writer")),
        KeyBinding::new("cmd-alt-3", Heading3, Some("Writer")),
        KeyBinding::new("ctrl-cmd-0", BodyText, Some("Writer")),
        KeyBinding::new("tab", TabKey, Some("Writer")),
        KeyBinding::new("shift-tab", ShiftTabKey, Some("Writer")),
        KeyBinding::new("f7", SpellCheck, Some("Writer")),
    ]);
    // The shell's root context: its menus dispatch the same commands.
    cx.bind_keys([
        KeyBinding::new("cmd-b", Bold, Some("Office")),
        KeyBinding::new("cmd-i", Italic, Some("Office")),
        KeyBinding::new("cmd-u", Underline, Some("Office")),
        KeyBinding::new("cmd-shift-x", Strike, Some("Office")),
        KeyBinding::new("cmd-a", SelectAll, Some("Office")),
        KeyBinding::new("cmd-z", Undo, Some("Office")),
        KeyBinding::new("cmd-shift-z", Redo, Some("Office")),
        KeyBinding::new("cmd-c", Copy, Some("Office")),
        KeyBinding::new("cmd-x", Cut, Some("Office")),
        KeyBinding::new("cmd-v", Paste, Some("Office")),
        KeyBinding::new("alt-cmd-m", AddComment, Some("Office")),
        KeyBinding::new("cmd-shift-.", GrowFont, Some("Office")),
        KeyBinding::new("cmd-shift-,", ShrinkFont, Some("Office")),
        KeyBinding::new("cmd-alt-1", Heading1, Some("Office")),
        KeyBinding::new("cmd-alt-2", Heading2, Some("Office")),
        KeyBinding::new("cmd-alt-3", Heading3, Some("Office")),
        KeyBinding::new("ctrl-cmd-0", BodyText, Some("Office")),
    ]);
}

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

/// The local date of unix time `secs` as 2026-11-08.
fn date_text(secs: u64) -> String {
    let (y, m, d, ..) = pureoffice_core::time::civil(secs);
    format!("{y:04}-{m:02}-{d:02}")
}

/// 页眉/页脚 in-place editing: which band of which sheet is live (M5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HfEdit {
    pub page: usize,
    pub footer: bool,
    pub section_id: Option<BlockId>,
    pub slot: crate::editor::core::HeaderFooterSlot,
}

/// Structural table commands (context menu + keyboard).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableOp {
    InsertRowAbove,
    InsertRowBelow,
    InsertColLeft,
    InsertColRight,
    DeleteRow,
    DeleteCol,
    Merge,
    Split,
    Distribute,
    /// Selects every cell and removes the whole table.
    DeleteTable,
}

/// 图片 commands (context menu + floating bar, 7.12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // 左/中/右 are only scripted by the devtools image command
pub enum ImageOp {
    ZoomIn,
    ZoomOut,
    Reset,
    Delete,
    Caption,
    Left,
    Center,
    Right,
    /// task-30 环绕: `None` 嵌入型.
    Wrap(Option<crate::model::ImageWrap>),
}

/// How much text of a document that is being opened is laid out before it is
/// shown (documents of some twenty pages at once), and for how long the next
/// parts keep a frame.
const FIRST_PART: usize = 1 << 16;
const PART_MS: f32 = 8.;

pub struct WriterView {
    pub core: Core,
    pub pages: layout::Pages,
    pub scroll: ScrollHandle,
    pub focus: FocusHandle,
    pub ribbon: crate::ribbon::RibbonState,
    /// 0 = 页宽 (fit the pane), otherwise a fixed scale.
    pub zoom: f32,
    library_id: Option<String>,
    /// The file this document came from, once io.rs exists (M2).
    pub path: Option<PathBuf>,
    /// The file a 兼容模式 document came from (.doc, .odt …): its name and
    /// format until it is saved as .docx.
    pub origin: Option<PathBuf>,
    pub source_package: Option<std::sync::Arc<pureoffice_opc::Package>>,
    pub notice: Option<SharedString>,
    /// Whether `notice` came from the last save attempt, so a later successful
    /// save may clear it without erasing unrelated warnings.
    save_notice: bool,
    /// Open password for the next save (标题栏 › 加密); docx family only.
    pub protection: crate::crypt::ProtectionState,
    /// Scale used by the last frame, for `current_page` and the status bar.
    zoom_used: Cell<f32>,
    /// Every painted line this frame's positions came from (filled in paint).
    pub line_hits: Rc<RefCell<Vec<render::LineHit>>>,
    facts: RefCell<facts::Facts>,
    /// A selection drag is in progress.
    dragging: bool,
    /// The document changed since `pages` was computed, or they are only its first ones yet.
    pub(super) pages_stale: bool,
    /// The document is being opened: how much of it the next part to lay out takes.
    opening: Option<usize>,
    /// The modal-dialog host, painted above the Ribbon and the pages.
    pub dialogs: Entity<dialogs::Dialogs>,
    /// Unsaved edits (the shell's tab dot and quit prompt read this).
    pub(crate) dirty_flag: Cell<bool>,
    saver: crate::saving::Saver,
    /// Keeps the `DialogEvent` subscription alive.
    dialog_sub: Option<Subscription>,
    /// True inside `office::OfficeWindow`: the shell owns the tab strip, so the
    /// view does not draw its own.
    pub embedded: bool,
    /// Headings and the page each one lands on, for the on-screen TOC.
    pub toc: Vec<TocEntry>,
    /// 索引 lines with the pages their entries land on (after layout).
    pub index: Vec<pureoffice_core::index::IndexLine>,
    /// 查找替换 strip and its match list.
    pub find: Option<Entity<dialogs::FindBar>>,
    find_sub: Option<Subscription>,
    find_matches: Vec<(BlockId, usize, usize)>,
    find_ix: usize,
    ime: Option<ImeState>,
    /// Painted table cells this frame (clicks, drags, column edges).
    pub cell_hits: Rc<RefCell<Vec<render::CellHit>>>,
    /// Last frame's cell geometry, for chrome built *before* this frame paints
    /// (the floating table bar).
    cell_snapshot: Vec<render::CellHit>,
    /// 目录窗格 (M6): the left navigation pane listing headings.
    pub nav_open: bool,
    nav_scroll: ScrollHandle,
    /// 样式窗格 (开始 › 样式): the right-hand list of styles.
    pub styles_open: bool,
    /// 标尺 (视图 › 标尺) over the page area.
    pub ruler_open: bool,
    /// 大纲视图 in place of the pages.
    pub outline: outline_ui::Outline,
    /// 邮件合并's data source and preview state.
    pub merge: Option<merge_ui::Merge>,
    /// The ruler marker being dragged.
    ruler_drag: Option<ruler::Drag>,
    /// The stop a click on the ruler adds (the corner box).
    ruler_tab: crate::model::TabAlign,
    /// Where the ruler bar painted last frame.
    ruler_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// 编辑标记 (M6): ¶ / · / tab arrows painted behind the text.
    pub format_marks: bool,
    /// 格式刷: formatting picked up from the caret, applied to the next selection.
    brush: Option<crate::model::Marks>,
    /// 双击格式刷 (M9): locked — keeps applying to selections until Esc.
    brush_sticky: bool,
    /// The last font color / highlight / 底纹 the split buttons reapply.
    pub(crate) fmt: format::FormatState,
    /// 写作区 right-click menu: where it opened.
    text_menu: Option<Point<Pixels>>,
    /// The misspelled word the open text / table menu was opened on: its
    /// paragraph and suggestions (rows on top of the menu).
    spell_menu: Option<(BlockId, crate::spell::SpellMenu)>,
    /// 审阅 › 拼写检查, while open.
    spell_dialog: Option<Entity<crate::spell::SpellDialog>>,
    /// 图片 right-click menu: where it opened (the image is `block_sel`).
    pub img_menu: Option<Point<Pixels>>,
    /// Painted image boxes this frame (the floating image bar anchors here).
    pub img_hits: Rc<RefCell<Vec<images::ImgHit>>>,
    /// Last frame's image geometry, like `cell_snapshot`.
    img_snapshot: Vec<images::ImgHit>,
    /// Table bar colour popover: (borders?) — an open swatch panel.
    cell_palette: Option<bool>,
    /// The last press was on text or in a cell: what it selected takes the 格式刷.
    pressed: bool,
    /// The table under the pointer (or with a cell selection): its floating bar.
    hover_table: Option<BlockId>,
    /// The cell under the pointer: the commands on cells take it if the caret is elsewhere.
    hover_cell: Option<(usize, usize)>,
    /// 页眉/页脚 in-place edit (M5): which band of which page.
    pub(crate) hf_edit: Option<HfEdit>,
    /// Which document on the clipboard was copied here (a hash of it).
    copied: Option<u64>,
    /// Web pictures asked for.
    fetched: std::collections::HashSet<String>,
    /// An open 表格 context menu: where, which table and cell.
    table_menu: Option<(Point<Pixels>, BlockId, usize, usize)>,
    /// Dragging a column edge: (table, column, last pointer x).
    col_drag: Option<(BlockId, usize, Pixels)>,
    /// The caret is here at the end of a line that wraps, and not where the next one begins.
    line_end: Option<Pos>,
    /// ↓/↑ keep this x (the "goal column") across lines.
    goal_x: Option<Pixels>,
    /// The caret moved: bring it into the viewport on the next frame.
    autoscroll_pending: bool,
    /// M2-comment (writer-dialogs): the 批注 rail toggle (`vw-comments`).
    comments_visible: bool,
    review_visible: bool,
    review_cursor: Option<ReviewTarget>,
    /// M4-equation (task-19): the equation a double-click opened the dialog
    /// for — `InsertEquation` then edits in place instead of inserting.
    pub(crate) eq_edit_pos: Option<Pos>,
    /// task-30: a double-clicked 脚注/尾注 ref — `EditComment` then writes
    /// the note body instead of a 批注.
    pub(crate) note_edit_pos: Option<Pos>,
    /// task-34: set while a 分节符's 页面设置 dialog is open — the
    /// `DialogResult::PageSetup` routes to `set_section_page` for this id.
    pub(crate) sect_edit: Option<crate::model::BlockId>,
    /// task-35: set while a text box's body dialog is open — `EditComment`
    /// then writes `set_textbox_body` for this id.
    pub(crate) textbox_edit: Option<crate::model::BlockId>,
    /// 字数, and the `Core::generation` it was counted at.
    words: Cell<Option<(u64, usize)>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ImeState {
    block: BlockId,
    range: std::ops::Range<usize>,
    edited: bool,
    generation: u64,
}

/// One line of the 目录: a heading, its level and the page it starts on.
#[derive(Clone, Debug)]
pub struct TocEntry {
    pub level: u8,
    pub text: String,
    pub page: usize,
}

/// The entries of a 目录 of 标题 1 to `levels`.
fn toc_entries(toc: &[TocEntry], levels: u8) -> Vec<&TocEntry> { toc.iter().filter(|e| e.level <= levels).collect() }

impl WriterView {
    pub fn page_setup(&self) -> &PageSetup { self.core.page_state().setup() }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (doc, path, setup, library_id) = open_initial(cx);
        let mut view = Self::build(doc, path, setup, window, cx);
        view.library_id = library_id;
        view.embedded = false;
        view
    }

    /// Re-flow with the real text shaping (line breaks and painted widths
    /// must agree, so both go through `shape_lines`).
    pub(super) fn repaginate(&mut self, window: &mut Window) { self.lay_out(usize::MAX, window) }

    /// The pages as they are in the end, for what needs all of them.
    pub(super) fn all_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) { if self.pages_stale || self.pages.pages.is_empty() { self.repaginate(window); cx.notify(); } }

    /// The next part of a document that is being opened, as far as the caret's
    /// page and the one after it at least.
    pub(super) fn lay_out_part(&mut self, window: &mut Window) {
        let Some(mut amount) = self.opening else { return self.repaginate(window) };
        let (start, mut done) = (std::time::Instant::now(), 0);
        loop {
            self.lay_out(flow::part(&self.core.doc.blocks, self.pages.laid().min(self.core.doc.blocks.len()), amount), window);
            done += amount;
            if self.opening.is_none() { return }
            if self.core.top_of(self.core.sel.head.block).is_none_or(|top| self.pages.settled(top)) { break }
            amount *= 2;
        }
        // The next one is to take as long as a frame has to spare.
        let next = done as f32 * PART_MS / (start.elapsed().as_secs_f32() * 1000.).max(0.1);
        self.opening = Some((next as usize).clamp(done / 4, done * 4).max(1 << 12));
    }

    /// The largest sheet of the document, laid out or not.
    pub(super) fn largest_page(&self) -> (f32, f32) {
        let later = if self.opening.is_some() { &self.core.doc.blocks[self.pages.laid().min(self.core.doc.blocks.len())..] } else { &[] };
        let later = later.iter().filter_map(|b| if let crate::model::BlockKind::Section { setup, .. } = &b.kind { Some(setup.size_px()) } else { None });
        self.pages.pages.iter().map(|p| p.setup.size_px()).chain(later).fold(self.page_setup().size_px(), |a, b| (a.0.max(b.0), a.1.max(b.1)))
    }

    fn lay_out(&mut self, upto: usize, window: &mut Window) {
        let pending=self.core.pending_marks.clone();let caret=self.core.sel.head.block;
        let waiting = pending.as_ref().filter(|_| self.core.text_of(caret).is_some_and(|t| t.is_empty())).and_then(|_| self.core.top_of(caret));
        let mut pages = std::mem::take(&mut self.pages);
        let (body, mono, bold) = crate::editor::text::faces();
        let news = pages.look(&self.core.doc, upto, self.core.page_state().shared(), (body, mono, bold, crate::settings::english()), waiting, &equations::number);
        let eq_nos = pages.eq_nos.clone();
        let headings = pages.place(news, &mut |b, style, width| {
                let mut eqno=eq_nos.get(&b.id).copied().unwrap_or(0);
                let spec = render::spec_for(style, 1.);
                if b.text.text.is_empty() {
                    if b.id==caret&&let Some(m)=&pending {let mut rt=crate::model::RichText::default();rt.push(" ",m.clone());let mut lines=render::measure_inline(&rt,style,width,window);for l in &mut lines {l.start=0;l.end=0;}return lines;}
                    return vec![layout::Line { start: 0, end: 0, h: 0. }];
                }
                // Equations shape as invisible stand-ins widened to their
                // box, re-wrap, and report real row heights.
                if let Some(mut lines) = equations::measure(&b.text, &spec, width, &mut eqno, window) {
                    for l in &mut lines {let rt=render::slice_rich(&b.text,l.start..l.end);let h=render::measure_inline(&rt,style,f32::MAX,window).iter().map(|l|l.h_or(style.line)).sum::<f32>();l.h=l.h.max(h);}
                    return lines;
                }
                if b.text.text.contains('\t') {return render::measure_tabbed(b,style,width,window);}
                if b.text.spans().any(|(_,m)|m.size.is_some()||m.font.is_some()||m.vert.is_some()||m.ext.as_ref().is_some_and(|e|e.spacing.is_some()||e.combine||e.enclose.is_some()||e.ruby.is_some())) {return render::measure_inline(&b.text,style,width,window);}
                let ts = window.text_system().clone();
                let runs = crate::editor::text::build_runs(&b.text, &spec, None, None);
                let wrapped = ts
                    .shape_text(b.text.text.clone().into(), px(spec.size), &runs, Some(px(width.max(8.))), None)
                    .unwrap_or_default();
                // `WrappedLine::len()` is the *unwrapped* paragraph length; the
                // visual lines are the wrap boundaries (byte index of the glyph
                // before each break). Without this every paragraph painted as
                // one overflowing line.
                let mut out = vec![];
                let mut start = 0;
                for line in &wrapped {
                    let total = line.text.len();
                    let mut prev = 0;
                    for b in &line.wrap_boundaries {
                        let ix = line.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index;
                        if ix > prev && ix <= total {
                            out.push(layout::Line { start: start + prev, end: start + ix, h: style.line.max(f32::from(line.unwrapped_layout.ascent+line.unwrapped_layout.descent)) });
                            prev = ix;
                        }
                    }
                    if prev < total {
                        out.push(layout::Line { start: start + prev, end: start + total, h: style.line.max(f32::from(line.unwrapped_layout.ascent+line.unwrapped_layout.descent)) });
                    }
                    start += total + 1;
                }
                if out.is_empty() {
                    out.push(layout::Line { start: 0, end: b.text.text.len(), h: 0. });
                }
                out
        });
        self.pages = pages;
        self.pages_stale = upto < self.core.doc.blocks.len();
        if !self.pages_stale { self.opening = None; }
        if headings { self.toc = self.pages.headings().map(|(b, page)| TocEntry { level: if let crate::model::BlockKind::Heading { level, .. } = b.kind { level } else { 1 }, text: b.text.plain_text(), page: page + 1 }).collect(); }
        self.index = index_ui::index_lines(&self.pages);
    }

    // ------------------------------------------------------------- 表格 (M4)

    /// The selected cell rectangle of `table`, in grid slots.
    pub fn cell_selection(&self, table: BlockId) -> Option<(usize, usize, usize, usize)> {
        let sel = self.core.cell_sel?;
        if sel.table != table {
            return None;
        }
        let t = self.core.table(table)?;
        let r = sel.raw(t);
        Some((r.top, r.left, r.bottom, r.right))
    }

    fn cell_at(&self, point: Point<Pixels>) -> Option<render::CellHit> {
        let hits = self.cell_hits.borrow();
        hits.iter().find(|h| h.bounds.contains(&point)).cloned()
    }

    fn on_table_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(cell) = self.cell_at(ev.position) {
            self.hover_cell = Some((cell.row, cell.col));
            if self.hover_table != Some(cell.table) {
                self.hover_table = Some(cell.table);
                cx.notify();
            }
        }
        if let Some((table, col, last_x)) = self.col_drag {
            let dx = f32::from(ev.position.x - last_x);
            if dx.abs() > 0.01
                && let Some(t) = self.core.table(table)
                && let (Some(&wa), Some(&wb)) = (t.col_widths.get(col), t.col_widths.get(col + 1))
            {
                // Word's rule: the two neighbours trade width, the total stays.
                let min = crate::model::Table::MIN_WIDTH;
                let a = (wa + dx).clamp(min, wa + wb - min);
                let b = wa + wb - a;
                self.core.table_set_width(table, col, a);
                self.core.table_set_width(table, col + 1, b);
                self.col_drag = Some((table, col, ev.position.x));
                self.changed(cx);
            }
        }
    }

    pub fn open_table_menu(&mut self, at: Point<Pixels>, cell: &render::CellHit, cx: &mut Context<Self>) {
        // It is about the cells or the text it opens on, else the paragraph there.
        let on_cells = self.cell_selection(cell.table).is_some_and(|(r0, c0, r1, c1)| (r0..=r1).contains(&cell.row) && (c0..=c1).contains(&cell.col));
        if !on_cells {
            self.core.cell_sel = None;
            self.core.block_sel = None;
            match self.cell_pos(cell, at) {
                Some(pos) if self.selected_at(pos) => {}
                Some(pos) => self.core.sel = Selection::caret(pos),
                None => self.core.caret_in_cell(cell.table, cell.row, cell.col),
            }
        }
        self.goal_x = None;
        self.table_menu = Some((at, cell.table, cell.row, cell.col));
        cx.notify();
    }

    fn table_row_op(&mut self, insert: bool, below: bool, cx: &mut Context<Self>) {
        self.table_menu = None;
        let op = match (insert, below) {
            (true, false) => TableOp::InsertRowAbove,
            (true, true) => TableOp::InsertRowBelow,
            (false, _) => TableOp::DeleteRow,
        };
        self.table_op(op, cx);
    }

    fn table_col_op(&mut self, insert: bool, right: bool, cx: &mut Context<Self>) {
        self.table_menu = None;
        let op = match (insert, right) {
            (true, false) => TableOp::InsertColLeft,
            (true, true) => TableOp::InsertColRight,
            (false, _) => TableOp::DeleteCol,
        };
        self.table_op(op, cx);
    }

    fn table_merge_op(&mut self, cx: &mut Context<Self>) {
        self.table_menu = None;
        self.table_op(TableOp::Merge, cx);
    }

    fn table_split_op(&mut self, cx: &mut Context<Self>) {
        self.table_menu = None;
        self.table_op(TableOp::Split, cx);
    }

    fn table_distribute_op(&mut self, cx: &mut Context<Self>) {
        self.table_menu = None;
        self.table_op(TableOp::Distribute, cx);
    }

    // ------------------------------------------------ 表格 bar ops (task-23)

    /// The table the bar is about: a cell selection's table, else the
    /// hovered one.
    fn bar_table(&self) -> Option<BlockId> {
        self.core.cell_sel.map(|s| s.table).or(self.hover_table)
    }

    /// A structure edit from the bar: at the caret, or where the pointer last
    /// was in the bar's table when the caret is somewhere else.
    fn bar_op(&mut self, op: TableOp, cx: &mut Context<Self>) {
        let Some(table) = self.bar_table() else { return };
        self.cell_palette = None;
        if self.core.cell_of(self.core.sel.head.block).is_none_or(|(t, ..)| t != table) {
            let (r, c) = self.core.cell_sel.map(|s| s.head).or(self.hover_cell).unwrap_or((0, 0));
            self.core.caret_in_cell(table, r, c);
        }
        self.table_op(op, cx);
    }

    /// 标题行 / 标题列 toggle (existing `table_toggle_header_*` ops).
    pub fn table_header_op(&mut self, col: bool, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        if let Some(table) = self.bar_table() {
            if col { self.core.table_toggle_header_col(table) } else { self.core.table_toggle_header_row(table) }
            self.changed(cx);
        }
    }

    /// 垂直对齐 for the selected cells ("middle"/"bottom"; top is None).
    pub fn table_valign_op(&mut self, v: Option<&'static str>, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Formatting, cx) { return; }
        self.table_seed_sel();
        self.core.table_set_valign(v);
        self.drop_lone_cell();
        self.changed(cx);
    }

    /// Open the 边框颜色 / 单元格背景 swatch panel under the bar.
    pub fn table_palette_op(&mut self, borders: bool, cx: &mut Context<Self>) {
        self.table_seed_sel();
        self.cell_palette = Some(borders);
        cx.notify();
    }

    /// A swatch pick: bg/border colour name or None (恢复默认).
    pub fn table_color_op(&mut self, v: Option<ColorName>, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Formatting, cx) { return; }
        match self.cell_palette.take() {
            Some(true) => self.core.table_set_border(v),
            _ => self.core.table_set_bg(v),
        }
        self.drop_lone_cell();
        self.changed(cx);
    }

    /// Scripted variant: `name` applies directly (no panel), `None` opens it.
    #[cfg(feature = "devtools")]
    pub fn table_color_cmd(&mut self, borders: bool, name: Option<ColorName>, cx: &mut Context<Self>) {
        self.table_seed_sel();
        if name.is_some() {
            self.cell_palette = Some(borders);
            self.table_color_op(name, cx);
        } else {
            self.table_palette_op(borders, cx);
        }
    }

    /// ⌘⌥1/2/3 and ⌃⌘0: turn the selected blocks into a heading or body text.
    pub fn set_heading(&mut self, level: Option<u8>, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        let ids = self.core.selected_blocks();
        if ids.is_empty() {
            return;
        }
        self.core.checkpoint(EditKind::Other);
        let kind = match level {
            Some(n) => crate::model::BlockKind::Heading { level: n, seq_auto: false },
            None => crate::model::BlockKind::Text,
        };
        self.core.turn_into(&ids, kind);
        self.core.dirty = false;
        self.changed(cx);
    }

    /// Which sheet's header/footer band a window point falls in.
    fn hf_band_at(&self, point: Point<Pixels>) -> Option<(usize, bool)> {
        let zoom = self.zoom_used.get();
        // Window point → stack coordinates: the scroll container's top, its
        // scroll offset, and the 22px pad above the first sheet.
        const TOP_PAD: f32 = 22.;
        let container_top = f32::from(self.scroll.bounds().top());
        let y = f32::from(point.y) - container_top - f32::from(self.scroll.offset().y) - TOP_PAD;
        if y < 0. {
            return None;
        }
        let mut page_top = 0.;
        let mut hit = None;
        for (ix, page) in self.pages.pages.iter().enumerate() {
            let (_, page_h) = page.setup.size_px();
            if y >= page_top && y <= page_top + page_h * zoom {
                hit = Some((ix, y - page_top, page));
                break;
            }
            page_top += page_h * zoom + render::PAGE_GAP;
        }
        let (page_ix, in_page, page_geometry) = hit?;
        let setup = &page_geometry.setup;
        let m = setup.margins;
        let bands = hf::page_layout(setup, page_ix + 1, self.pages.len(), page_geometry.section_first, false, false);
        let x = f32::from(point.x);
        let header_end = (m.top.max(bands.header.y + bands.header.height)) * zoom;
        let footer_start = (bands.footer.y - 6.) * zoom;
        if in_page <= header_end && x > (m.left * zoom) * 0.4 {
            return Some((page_ix, false));
        }
        if in_page >= footer_start {
            return Some((page_ix, true));
        }
        None
    }

    /// 页眉/页脚: double-click inside the band starts editing it in place.
    pub(crate) fn start_hf_edit(&mut self, page: usize, footer: bool, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::HeaderFooter, cx) { return; }
        self.core.break_coalescing();
        let rendered = self.pages.pages.get(page);
        let section_id = rendered.and_then(|page| page.section_id);
        let effective = rendered.map(|page_state| page_state.setup.effective_header_footer_for_page(page + 1, page_state.section_first));
        let slot = match (footer, effective.map(|state| state.first), effective.map(|state| state.even)) {
            (false, Some(true), _) => crate::editor::core::HeaderFooterSlot::HeaderFirst,
            (true, Some(true), _) => crate::editor::core::HeaderFooterSlot::FooterFirst,
            (false, _, Some(true)) => crate::editor::core::HeaderFooterSlot::HeaderEven,
            (true, _, Some(true)) => crate::editor::core::HeaderFooterSlot::FooterEven,
            (false, _, _) => crate::editor::core::HeaderFooterSlot::Header,
            (true, _, _) => crate::editor::core::HeaderFooterSlot::Footer,
        };
        self.hf_edit = Some(HfEdit { page, footer, section_id, slot });
        self.dragging = false;
        cx.notify();
    }

    /// Scripted typing for the in-place 页眉/页脚 editor (devtools).
    #[cfg(feature = "devtools")]
    pub(crate) fn hf_type(&mut self, text: &str, cx: &mut Context<Self>) {
        self.hf_insert(text, cx);
    }

    fn hf_insert(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(hf) = self.hf_edit else { return };
        if self.core.insert_header_footer_text_for(hf.section_id, hf.slot, text) { self.commit_hf(cx); }
        else { self.show_track_error(cx); }
    }

    fn hf_backspace(&mut self, cx: &mut Context<Self>) {
        let Some(hf) = self.hf_edit else { return };
        if self.core.delete_header_footer_text_for(hf.section_id, hf.slot) { self.commit_hf(cx); }
        else { self.show_track_error(cx); }
    }

    /// Re-lay out from the Core-owned runtime page state.
    fn commit_hf(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.hf_edit else { return };
        self.changed(cx);
        if edit.section_id.is_some() { self.persist_library_document(cx); }
        else { self.persist_library_page(cx); }
    }

    pub fn end_hf_edit(&mut self, cx: &mut Context<Self>) {
        if self.hf_edit.take().is_some() {
            self.core.break_coalescing();
            cx.notify();
        }
    }

    /// 行/列 insertion and deletion at the caret (⌥⌘ shortcuts + context menu).
    pub fn table_op(&mut self, op: TableOp, cx: &mut Context<Self>) {
        self.table_menu = None;
        let Some((table, r, c)) = self.core.cell_of(self.core.sel.head.block) else { return };
        // (All of a table can go whatever waits in it, or the reason is told.)
        if op != TableOp::DeleteTable && self.core.table(table).is_some_and(|table| table.has_pending_revisions()) {
            self.core.reject_track_edit(crate::editor::core::TrackEditError::PendingRowRevisions);
            self.show_track_error(cx); return;
        }
        if !matches!(op, TableOp::InsertRowBelow | TableOp::InsertRowAbove | TableOp::DeleteRow | TableOp::InsertColRight | TableOp::InsertColLeft | TableOp::DeleteCol | TableOp::DeleteTable)
            && self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        match op {
            TableOp::InsertRowBelow | TableOp::InsertRowAbove | TableOp::InsertColRight | TableOp::InsertColLeft | TableOp::DeleteRow | TableOp::DeleteCol => self.table_lines_op(op, (table, r, c)),
            TableOp::Merge => self.core.table_merge(),
            TableOp::Split => {
                self.table_seed_sel();
                self.core.table_unmerge();
                self.drop_lone_cell();
            }
            TableOp::Distribute => self.core.table_distribute(table),
            TableOp::DeleteTable => {
                let t = self.core.table(table);
                let (rows, cols) = t.map_or((0, 0), |t| (t.rows.len(), t.ncols()));
                self.core.cell_sel = Some(CellSel { table, anchor: (0, 0), head: (rows.saturating_sub(1), cols.saturating_sub(1)), kind: CellSelKind::Rows });
                self.core.table_delete_selected();
                self.core.cell_sel = None;
            }
        }
        self.changed(cx);
    }

    /// 表格 shows in the Ribbon 插入 tab.
    pub fn insert_table(&mut self, rows: usize, cols: usize, cx: &mut Context<Self>) {
        // One in a cell can't be told from cells put over it.
        if self.core.cell_of(self.core.sel.head.block).is_some() && self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        let table = crate::model::Table { column_grid: None, column_revisions: vec![None; cols.max(1)],
            col_widths: vec![100.; cols.max(1)],
            col_aligns: vec![],
            header_rows: 0,
            header_col: false,
            rows: (0..rows.max(1)).map(|_| (0..cols.max(1)).map(|_| crate::model::TableCell::empty()).collect()).collect(),
            row_revisions: vec![None; rows.max(1)],
        };
        let table = crate::model::Block::new(crate::model::BlockKind::Table(table), crate::model::RichText::default());
        if self.core.doc.tracking.enabled { return self.put_tracked(table, cx) }
        self.core.checkpoint(EditKind::Other);
        self.core.insert_blocks(vec![table]);
        self.core.dirty = false;
        self.changed(cx);
    }

    /// A picture, a table or a line put in under 修订: an insertion of its own.
    fn put_tracked(&mut self, b: crate::model::Block, cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
        self.core.put_tracked(vec![b]);
        self.pasted(cx);
    }

    // ------------------------------------------------------------- 查找

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let bar = cx.new(|cx| dialogs::FindBar::new(window, cx));
            let sub = cx.subscribe_in(&bar, window, |this, _, ev: &dialogs::FindEvent, window, cx| {
                this.on_find_event(ev, window, cx);
            });
            self.find_sub = Some(sub);
            self.find = Some(bar);
        }
        if let Some(bar) = self.find.clone() {
            let selected = self.core.selected_text();
            if !selected.is_empty() && !selected.contains('\n') {
                bar.update(cx, |f, cx| f.set_query(&selected, cx));
            }
            let field = bar.read(cx).find.clone();
            window.focus(&field.read(cx).focus_handle(cx));
            self.rescan(&selected, false, cx);
        }
        cx.notify();
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.find_sub = None;
        self.find_matches.clear();
        window.focus(&self.focus);
        cx.notify();
    }

    fn on_find_event(&mut self, ev: &dialogs::FindEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            dialogs::FindEvent::QueryChanged { query, case_sensitive } => self.rescan(query, *case_sensitive, cx),
            dialogs::FindEvent::Step { forward } => self.step_match(*forward, cx),
            dialogs::FindEvent::ReplaceCurrent { query, with, case_sensitive } => {
                self.rescan(query, *case_sensitive, cx);
                self.replace_current(with);
                self.changed(cx);
                self.step_match(true, cx);
            }
            dialogs::FindEvent::ReplaceAll { query, with, case_sensitive } => {
                let old_selection = self.core.sel;
                self.rescan(query, *case_sensitive, cx);
                if !self.find_matches.is_empty() {
                    if self.replace_all(with) {
                        self.changed(cx);
                    } else {
                        self.core.sel = old_selection;
                        self.changed(cx);
                    }
                }
            }
            dialogs::FindEvent::ReplaceToggled { .. } => {}
            dialogs::FindEvent::Closed => self.close_find(window, cx),
        }
    }

    fn rescan(&mut self, query: &str, case_sensitive: bool, cx: &mut Context<Self>) {
        self.find_matches = self.facts.get_mut().find(&self.core, query, case_sensitive);
        self.find_ix = 0;
        if self.find_matches.is_empty() {
            self.report_matches(cx);
        } else {
            self.select_match(0, cx);
        }
    }

    fn refresh_find_matches(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = self.find.clone() else { return };
        let (query, case_sensitive) = bar.read(cx).search(cx);
        let previous_ix = self.find_ix;
        let previous_match = self.find_matches.get(previous_ix).copied();
        self.find_matches = self.facts.get_mut().find(&self.core, &query, case_sensitive);
        self.find_ix = if self.find_matches.is_empty() {
            0
        } else {
            previous_match.and_then(|old| self.find_matches.iter().position(|&current| current == old))
                .unwrap_or_else(|| previous_ix.min(self.find_matches.len() - 1))
        };
        self.report_matches(cx);
    }

    fn report_matches(&self, cx: &mut Context<Self>) {
        if let Some(bar) = &self.find {
            let total = self.find_matches.len();
            let done = if total == 0 { 0 } else { self.find_ix.min(total - 1) + 1 };
            bar.update(cx, |f, cx| f.set_matches(done, total, cx));
        }
    }

    fn select_match(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(&(id, start, end)) = self.find_matches.get(ix) else { return };
        self.find_ix = ix;
        self.core.sel = Selection { anchor: Pos::new(id, start), head: Pos::new(id, end) };
        self.report_matches(cx);
        cx.notify();
    }

    fn step_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.find_matches.is_empty() {
            return;
        }
        let n = self.find_matches.len();
        let next = if forward { (self.find_ix + 1) % n } else { (self.find_ix + n - 1) % n };
        self.select_match(next, cx);
    }

    fn replace_current(&mut self, with: &str) {
        let Some(&(id, start, end)) = self.find_matches.get(self.find_ix) else { return };
        if !self.core.doc.tracking.enabled { self.core.checkpoint(EditKind::Typing); }
        self.core.replace_in_block(id, start..end, with);
        self.core.dirty = false;
    }

    /// Replace every match; offsets per block are applied from the end so the
    /// earlier ranges stay valid.
    fn replace_all(&mut self, with: &str) -> bool {
        let edits: Vec<_> = self.find_matches.iter().map(|(id, start, end)| (*id, *start..*end, with.to_string())).collect();
        if self.core.doc.tracking.enabled {
            if self.core.replace_tracked_ranges(&edits).is_err() {
                return false;
            }
        } else {
            if edits.iter().any(|(id, _, _)| self.core.block(*id).is_some_and(|block| block.move_revision.is_some())) {
                self.core.reject_track_edit(crate::editor::core::TrackEditError::Formatting);
                return false;
            }
            self.core.begin_edit_batch();
            for (id, range, replacement) in edits.iter().rev() {
                self.core.replace_in_block(*id, range.clone(), replacement);
            }
            self.core.end_edit_batch();
        }
        self.core.dirty = false;
        true
    }

    /// Scroll so `page` (0-based) starts at the top of the page area.
    pub fn goto_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let zoom = self.zoom_used.get().max(0.01);
        let page = page.min(self.pages.len().saturating_sub(1));
        let y = self.page_stack_top(page, zoom);
        self.scroll.set_offset(point(px(0.), px(-y)));
        cx.notify();
    }

    fn page_stack_top(&self, page: usize, zoom: f32) -> f32 {
        render::STACK_PAD + self.pages.pages.iter().take(page).map(|p| p.setup.size_px().1 * zoom + render::PAGE_GAP).sum::<f32>()
    }

    fn page_at_scroll_offset(&self, y: f32, zoom: f32) -> usize {
        let mut top = 0.;
        for (ix, page) in self.pages.pages.iter().enumerate() {
            let bottom = top + page.setup.size_px().1 * zoom;
            if y < bottom + render::PAGE_GAP || ix + 1 == self.pages.pages.len() {
                return ix;
            }
            top = bottom + render::PAGE_GAP;
        }
        self.pages.len().saturating_sub(1)
    }

    #[cfg(test)]
    fn flat_lines(&self) -> Vec<(BlockId, usize, usize)> { self.lines_on(0..self.pages.len(), &mut Some(vec![])) }

    /// The lines of text on the pages the caret's paragraph is on, and on the nearest ones with
    /// any before and after.
    /// A selection that did not begin in a table goes over it: `extend` leaves its lines out then.
    fn lines_near(&self, extend: bool) -> Vec<(BlockId, usize, usize)> {
        let pages = comment::pages_with(&self.core, &self.pages, self.core.sel.head.block);
        let mut tables = (!extend || self.core.is_in_table(self.core.sel.anchor.block)).then(Vec::new);
        let mut out = (0..pages.start).rev().map(|i| self.lines_on(i..i + 1, &mut tables)).find(|l| !l.is_empty()).unwrap_or_default();
        out.extend(self.lines_on(pages.clone(), &mut tables));
        out.extend((pages.end..self.pages.len()).map(|i| self.lines_on(i..i + 1, &mut tables)).find(|l| !l.is_empty()).unwrap_or_default());
        out
    }

    /// With all lines of the tables that are not in `tables` yet, if there is one.
    fn lines_on(&self, pages: std::ops::Range<usize>, tables: &mut Option<Vec<BlockId>>) -> Vec<(BlockId, usize, usize)> {
        let mut out = vec![];
        for page in &self.pages.pages[pages] {
            for band in &page.bands {
                // A 目录's lines are entries, not text.
                for placed in &band.placements {
                    if placed.atomic {
                        if let Some(seen) = tables && !seen.contains(&placed.id) && let Some(t) = self.core.table(placed.id) { seen.push(placed.id); self.table_lines(t, &mut out); }
                        continue;
                    }
                    for line in &placed.lines {
                        out.push((placed.id, line.start, line.end));
                    }
                }
            }
        }
        out
    }

    /// The line the caret is on, as an index into `flat`.
    fn caret_line(&self, flat: &[(BlockId, usize, usize)]) -> Option<usize> { flat.iter().position(|line| self.caret_on(*line)) }

    /// The caret is on this line. Where a line wraps, its end is the start of the next one: there
    /// it is on the next, but for `line_end`.
    fn caret_on(&self, (id, start, end): (BlockId, usize, usize)) -> bool {
        let head = self.core.sel.head;
        if head.block != id || !(start..=end).contains(&head.offset) { return false }
        let wraps = || self.core.text_of(id).and_then(|t| t.text.get(end..)).is_some_and(|t| !t.is_empty() && !t.starts_with(['\n', '\r']));
        if start == end { true }
        else if head.offset == end { self.line_end == Some(head) || !wraps() }
        else { head.offset > start || start == 0 || self.line_end != Some(head) }
    }

    /// The caret went to `p`, which can be past the end of a line that wraps.
    fn caret_from(&mut self, p: Point<Pixels>) {
        let head = self.core.sel.head;
        let along = |h: &render::LineHit| if h.down { p.x >= h.bounds.left() && p.x < h.bounds.right() } else { p.y >= h.bounds.top() && p.y < h.bounds.bottom() };
        self.line_end = self.line_hits.borrow().iter().any(|h| h.block == head.block && h.end == head.offset && along(h)).then_some(head);
    }

    /// Re-flow after an edit or a page-setup change: the actual pagination
    /// runs at the next `render`, where a `Window` (and its shaper) exists.
    fn show_track_error(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(error) = self.core.take_track_error() else { return false };
        let (zh, en) = error.message();
        self.toast(crate::settings::tr(zh, en));
        cx.notify();
        true
    }

    pub(crate) fn reject_tracked_operation(&mut self, error: crate::editor::core::TrackEditError, cx: &mut Context<Self>) -> bool {
        if !self.core.doc.tracking.enabled {
            return false;
        }
        self.core.reject_track_edit(error);
        self.show_track_error(cx);
        true
    }

    pub fn changed(&mut self, cx: &mut Context<Self>) {
        end_stale_ime(&mut self.core, &mut self.ime);
        let rejected = self.show_track_error(cx);
        self.pages_stale = true;
        self.autoscroll_pending = true;
        self.refresh_find_matches(cx);
        if !rejected {
            self.dirty_flag.set(true);
            cx.emit(crate::office::DocViewEvent::Changed);
        }
        cx.notify();
    }

    /// 字数 for the status bar: the same count as 字数统计 (every block,
    /// nested and in tables; each paragraph ends its last word).
    pub(crate) fn document_word_count(&self) -> usize {
        let generation = self.core.generation;
        if let Some((at, words)) = self.words.get() && at == generation { return words }
        let words = self.facts.borrow_mut().words(&self.core.doc.blocks);
        self.words.set(Some((generation, words)));
        words
    }

    /// Pages that are drawn wherever the view is scrolled to: ↑ and ↓ go by the
    /// lines painted around the caret, and the bars of the selected picture and
    /// of the table in use hang on their boxes.
    fn needed_pages(&self) -> Vec<usize> {
        let page_of = |mut id: BlockId| loop {
            if let Some(i) = comment::pages_with(&self.core, &self.pages, id).find(|&i| layout::page_has_block(&self.pages.pages[i], id)) { return Some(i) }
            id = self.core.cell_of(id)?.0;
        };
        let head = self.core.sel.head;
        let caret = comment::anchor_location(&self.core, &self.pages, head).map(|at| at.0).or_else(|| page_of(head.block));
        let mut out: Vec<usize> = caret.into_iter().flat_map(|i| [i.saturating_sub(1), i, i + 1]).collect();
        out.extend(self.selected_image().filter(|_| self.core.in_block_mode()).into_iter().chain(self.bar_table()).filter_map(page_of));
        out
    }

    /// 1-based page scroll band, excluding the stack's outer padding.
    pub fn current_page(&self) -> usize {
        let zoom = self.zoom_used.get().max(0.01);
        // Scroll offsets are negative past the top (see `home_scrollbar`).
        let top = (-f32::from(self.scroll.offset().y)).max(0.);
        self.page_at_scroll_offset(top, zoom) + 1
    }

    /// Scale of the last frame (fit-width before the first one).
    pub fn zoom_used(&self) -> f32 {
        self.zoom_used.get()
    }

    pub fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.zoom = zoom.max(0.);
        cx.notify();
    }

    pub fn step_zoom(&mut self,delta:f32,cx:&mut Context<Self>) {self.set_zoom(render::next_zoom(self.zoom,self.zoom_used(),delta),cx);}

    /// Caret offset inside this line, relative to the line's start bytes.
    pub fn caret_in(&self, id: BlockId, line: &layout::Line) -> Option<usize> {
        let head = self.core.sel.head;
        // Before a 首字下沉 (outside every row) the caret sits after the letter.
        if head.block == id && head.offset < line.start && self.core.block(id).and_then(|b| b.ext.as_ref()).is_some_and(|e| e.drop_cap.is_some()) && self.core.text_of(id).is_some_and(|t| unicode_segmentation::UnicodeSegmentation::graphemes(&t.text[..line.start], true).count() == 1) { return Some(0); }
        self.caret_on((id, line.start, line.end)).then(|| head.offset - line.start)
    }

    /// The selected byte range inside this line (relative offsets), if any.
    pub fn selection_in(&self, id: BlockId, line: &layout::Line) -> Option<(usize, usize)> {
        let sel = self.core.sel;
        if sel.is_collapsed() {
            return None;
        }
        let facts = self.facts.borrow();
        let order = facts.order();
        let me = *order.get(&id)?;
        let at = |p: Pos| (order.get(&p.block).copied().unwrap_or(0), p.offset);
        let (start, end) = if at(sel.anchor) <= at(sel.head) { (sel.anchor, sel.head) } else { (sel.head, sel.anchor) };
        let a = (*order.get(&start.block)?, start.offset);
        let b = (*order.get(&end.block)?, end.offset);
        let lo = a.max((me, line.start));
        let hi = b.min((me, line.end));
        (lo < hi).then(|| (lo.1 - line.start, hi.1 - line.start))
    }

    /// Move the caret to `pos`, extending the selection when `extend`.
    pub(crate) fn move_to(&mut self, pos: Pos, extend: bool, cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
        self.core.cell_sel = None;
        self.line_end = None;
        if extend {
            self.core.sel.head = pos;
        } else {
            self.core.sel = Selection::caret(pos);
        }
        self.core.reveal_caret();
        self.autoscroll_pending = true;
        cx.notify();
    }

    /// ←/→ across lines and blocks.
    pub(crate) fn step(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
        if !extend && self.core.cell_sel.is_none() && !self.core.sel.is_collapsed() {
            // A selection ends at the side the key points to.
            let (s, e) = self.core.ordered();
            self.goal_x = None;
            return self.go(self.text_near(if forward { e } else { s }, !forward), false, cx);
        }
        let flat = self.lines_near(extend);
        let head = self.text_near(self.core.sel.head, false);
        let text = self.core.text_of(head.block).map(|t| t.text.clone()).unwrap_or_default();
        let mut pos = head;
        if forward {
            let end = self.core.len_of(head.block);
            if head.offset < end {
                pos = Pos::new(head.block, next_grapheme(&text, head.offset));
            } else if let Some(i) = self.caret_line(&flat).or_else(|| flat.iter().rposition(|(id, _, _)| *id == head.block))
                && let Some((id, start, _)) = flat.get(i + 1)
            {
                pos = Pos::new(*id, *start);
            }
        } else if head.offset > 0 {
            pos = Pos::new(head.block, crate::editor::core::prev_grapheme(&text, head.offset));
        } else if let Some(i) = self.caret_line(&flat).or_else(|| flat.iter().position(|(id, _, _)| *id == head.block))
            && i > 0
            && let Some((id, _, end)) = flat.get(i - 1)
        {
            pos = Pos::new(*id, *end);
        }
        if pos != head {
            self.goal_x = None;
            self.go(pos, extend, cx);
        }
    }

    /// ↑/↓ one visual line, keeping the x reached from (the goal column).
    pub(crate) fn step_line(&mut self, down: bool, extend: bool, _window: &mut Window, cx: &mut Context<Self>) {
        self.core.sel.head = self.text_near(self.core.sel.head, false);
        let flat = self.lines_near(extend);
        let Some(i) = self.caret_line(&flat) else { return };
        let mut goal = self.goal_x.or_else(|| self.caret_x()).unwrap_or(px(0.));
        self.goal_x = Some(goal);
        let left = |line: (BlockId, usize, usize)| self.line_hits.borrow().iter().find(|h| (h.block, h.start, h.end) == line).map(|h| h.bounds.left());
        let x = left(flat[i]).unwrap_or_default() + goal;
        let Some(t) = self.line_beyond(&flat, i, down, x) else { return };
        // Between cells, and into and out of a table, it is the place on the page that counts.
        let table = self.core.is_in_table(t.0);
        if self.core.cell_of(t.0) != self.core.cell_of(flat[i].0) && let Some(l) = left(t) { goal = x - l; }
        if let Some(pos) = self.caret_at_x(t, goal).or(table.then_some(Pos::new(t.0, t.1))) {
            self.goal_x = Some(goal);
            self.go(pos, extend, cx);
            self.line_end = (pos.offset == t.2).then_some(pos);
        }
    }

    /// `pos`, or the text beside it where that is a picture: 全选 takes those at the ends.
    fn text_near(&self, pos: Pos, after: bool) -> Pos {
        if self.core.text_of(pos.block).is_some() { return pos }
        let us = self.core.units();
        let Some(i) = us.iter().position(|u| u.id == pos.block) else { return pos };
        let text = |u: &&crate::editor::core::Unit| u.text && u.id != crate::editor::core::TITLE;
        let (next, last) = (us[i..].iter().find(text).map(|u| Pos::new(u.id, 0)), us[..i].iter().rev().find(text).map(|u| Pos::new(u.id, self.core.len_of(u.id))));
        (if after { next.or(last) } else { last.or(next) }).unwrap_or(pos)
    }

    /// The caret's x inside the text column, for the goal column.
    fn caret_x(&self) -> Option<Pixels> {
        let flat = self.lines_near(false);
        let i = self.caret_line(&flat)?;
        let (id, start, end) = flat[i];
        self.line_hits.borrow().iter().find(|h|h.block==id&&h.start==start&&h.end==end).map(|h|h.x_at(self.core.sel.head.offset))
    }

    /// The caret position in `line` closest to `goal` px.
    fn caret_at_x(&self, line: (BlockId, usize, usize), goal: Pixels) -> Option<Pos> {
        let (id, start, end) = line;
        self.line_hits.borrow().iter().find(|h|h.block==id&&h.start==start&&h.end==end).map(|h|Pos::new(id,h.offset_at(h.bounds.left()+goal)))
    }

    /// Keep the caret inside the visible part of the page area.
    fn ensure_caret_visible(&mut self, zoom: f32) {
        let Some(y) = self.caret_abs_y(zoom) else { return };
        let top = -f32::from(self.scroll.offset().y);
        let view_h = f32::from(self.scroll.bounds().size.height);
        if view_h <= 1. {
            return;
        }
        const EDGE: f32 = 28.;
        if y < top + EDGE {
            self.scroll.set_offset(point(px(0.), px(-(y - EDGE).max(0.))));
        } else if y > top + view_h - EDGE {
            self.scroll.set_offset(point(px(0.), px(-(y - view_h + EDGE).max(0.))));
        }
    }

    /// Absolute y of the caret's line inside the scrolled stack.
    fn caret_abs_y(&self, zoom: f32) -> Option<f32> {
        let (page,y)=comment::anchor_location(&self.core,&self.pages,self.core.sel.head)?;
        let geometry = self.pages.pages.get(page)?;
        Some(self.page_stack_top(page, zoom)+(geometry.setup.margins.top+y)*zoom)
    }

    /// Home / End of the caret's line.
    pub(crate) fn line_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        self.goal_x = None;
        if let Some(pos) = self.column_edge(end) {
            self.move_to(pos, extend, cx);
            self.line_end = end.then_some(pos);
            return;
        }
        let flat = self.lines_near(false);
        let head = self.core.sel.head;
        let line = self.caret_line(&flat).map(|i| flat[i]).or_else(|| {
            self.pages.inlines.get(&head.block)?.iter()
                .find(|line| head.offset >= line.start && head.offset <= line.end)
                .map(|line| (head.block, line.start, line.end))
        });
        let Some((id, s, e)) = line else { return };
        let pos = Pos::new(id, if end { e } else { s });
        self.move_to(pos, extend, cx);
        self.line_end = end.then_some(pos);
    }

    // ------------------------------------------------------------- pointing

    /// The caret position under a window point, if it is over a painted line.
    fn pos_at(&self, point: Point<Pixels>, _window: &mut Window) -> Option<Pos> {
        let hits = self.line_hits.borrow();
        let hit = hits.iter().find(|h| point.y >= h.bounds.top() && point.y < h.bounds.bottom()
            && point.x >= h.bounds.left() - px(4.) && point.x <= h.bounds.right() + px(4.))?;
        Some(Pos::new(hit.block, hit.offset_near(point)))
    }

    /// `pos` is in the selected text.
    fn selected_at(&self, pos: Pos) -> bool {
        self.selection_in(pos.block, &layout::Line { start: 0, end: self.core.len_of(pos.block), h: 0. }).is_some_and(|(a, b)| (a..=b).contains(&pos.offset))
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
        // Clicking the page takes the keyboard (the shell's Ribbon is outside
        // this view, so the focus must be claimed here).
        window.focus(&self.focus);
        self.pressed = false;
        let cell = self.cell_at(ev.position);
        if ev.click_count == 2 && cell.is_none()
            && let Some((page, footer)) = self.hf_band_at(ev.position)
        {
            self.start_hf_edit(page, footer, cx);
            return;
        }
        self.close_menus();
        self.cell_palette = None;
        (self.hover_table, self.hover_cell) = cell.as_ref().map(|c| (c.table, (c.row, c.col))).unzip();
        if self.hf_edit.take().is_some() {
            self.commit_hf(cx);
        }
        // Column edge (right border) starts a width drag instead.
        if let Some(c) = cell.as_ref().filter(|c| !c.last_col && (c.bounds.right() - ev.position.x).abs() <= px(4.)) {
            self.col_drag = Some((c.table, c.col, ev.position.x));
            return cx.notify();
        }
        let pos = match &cell { Some(c) => self.cell_pos(c, ev.position), None => self.pos_at(ev.position, window) };
        // A cell with only a picture, say.
        if let Some(c) = cell.filter(|_| pos.is_none()) { self.core.caret_in_cell(c.table, c.row, c.col); }
        if !ev.modifiers.shift { self.core.cell_sel = None; }
        if let Some(pos) = pos {
            // M4-equation: double-clicking a formula reopens its dialog with
            // the current LaTeX (the result edits in place via eq_edit_pos).
            if ev.click_count == 2
                && let Some((eq_pos, src)) = equations::eq_source_at(&self.core, pos)
            {
                self.eq_edit_pos = Some(eq_pos);
                self.core.sel = Selection::caret(Pos::new(pos.block, eq_pos.offset));
                let display = self.equation_display(eq_pos);
                self.dialogs.update(cx, |d, cx| d.open_equation_dialog(&src, display, window, cx));
                cx.notify();
                return;
            }
            // task-30: double-clicking a note marker opens its body for
            // editing (the EditComment dialog is reused; note_edit_pos
            // routes the result to `set_note_body`).
            if ev.click_count == 2
                && let Some((n_pos, _)) = notes::note_at(&self.core, pos)
            {
                self.open_note_edit(n_pos, window, cx);
                return;
            }
            self.press_text(pos, ev, cx);
        }
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.ruler_move(ev, cx) { return; }
        self.on_table_move(ev, cx);
        if !self.dragging || self.cell_drag_to(ev.position, cx) {
            return;
        }
        if let Some(pos) = self.pos_at(ev.position, window) {
            self.core.sel.head = pos;
            self.caret_from(ev.position);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _ev: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.ruler_up(cx) { return; }
        self.dragging = false;
        self.col_drag = None;
        // 格式刷 (M9): a finished selection consumes the brush; a locked
        // (double-clicked) one stays armed for the next selection.
        if std::mem::take(&mut self.pressed) && self.brush.is_some() && !self.bare_caret() {
            self.apply_brush(cx);
        }
        cx.notify();
    }

    fn on_right_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        // A misspelled word: its corrections head whichever menu opens.
        self.spell_menu = self.spell_menu_at(ev.position, window);
        if let Some(cell) = self.cell_at(ev.position) {
            self.open_table_menu(ev.position, &cell, cx);
            return;
        }
        // 正文: place the caret at the click, then open the text menu.
        if let Some(pos) = self.pos_at(ev.position, window) {
            self.core.break_coalescing();
            self.core.sel = Selection::caret(pos);
            self.core.cell_sel = None;
            self.goal_x = None;
            self.text_menu = Some(ev.position);
            cx.notify();
        } else {
            self.text_menu = Some(ev.position);
            cx.notify();
        }
    }

    // ---------------------------------------------------------------- editing

    pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
        if text.is_empty() {
            return;
        }
        if self.hf_edit.is_some() && self.core.doc.tracking.enabled {
            self.core.reject_track_edit(crate::editor::core::TrackEditError::HeaderFooter);
            self.changed(cx);
            return;
        }
        if self.hf_edit.is_some() {
            self.hf_insert(text, cx);
            return;
        }
        self.leave_cells();
        if !self.core.doc.tracking.enabled { self.core.checkpoint(EditKind::Typing); }
        self.core.insert_text(text);
        self.core.dirty = false;
        self.changed(cx);
    }

    pub fn backspace(&mut self, cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
        if self.hf_edit.is_some() && self.core.doc.tracking.enabled {
            self.core.reject_track_edit(crate::editor::core::TrackEditError::HeaderFooter);
            self.changed(cx);
            return;
        }
        if self.hf_edit.is_some() {
            self.hf_backspace(cx);
            return;
        }
        if self.clear_cells(cx) || self.delete_picture(cx) { return; }
        if !self.core.doc.tracking.enabled { self.core.checkpoint(EditKind::Delete); }
        self.core.backspace();
        self.core.dirty = false;
        self.changed(cx);
    }

    /// ⌫ and ⌦ with a picture selected. False if none is.
    fn delete_picture(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.core.in_block_mode() || self.selected_image().is_none() { return false }
        self.core.delete_selected_blocks();
        self.core.dirty = false;
        self.changed(cx);
        true
    }

    pub fn delete_forward(&mut self, cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
        if self.hf_edit.is_some() && self.core.doc.tracking.enabled {
            self.core.reject_track_edit(crate::editor::core::TrackEditError::HeaderFooter);
            self.changed(cx);
            return;
        }
        if self.hf_edit.is_some() || self.clear_cells(cx) || self.delete_picture(cx) { return; }
        if !self.core.doc.tracking.enabled { self.core.checkpoint(EditKind::Delete); }
        self.core.delete_forward();
        self.core.dirty = false;
        self.changed(cx);
    }

    pub fn enter(&mut self, cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
        if self.hf_edit.is_some() && self.core.doc.tracking.enabled {
            self.core.reject_track_edit(crate::editor::core::TrackEditError::HeaderFooter);
            self.changed(cx);
            return;
        }
        // M9: inside 页眉/页脚 editing, Enter (and Shift-Enter) adds a line.
        if self.hf_edit.is_some() {
            self.hf_insert("\n", cx);
            return;
        }
        self.leave_cells();
        if !self.core.doc.tracking.enabled { self.core.checkpoint(EditKind::Other); }
        self.core.enter();
        self.core.dirty = false;
        self.changed(cx);
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
        let page_before = self.page_setup().clone();
        let sections_before = section_page_state(&self.core.doc);
        if self.core.undo() {
            self.changed(cx);
            if self.page_setup() != &page_before { self.persist_library_page(cx); }
            if section_page_state(&self.core.doc) != sections_before { self.persist_library_document(cx); }
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
        let page_before = self.page_setup().clone();
        let sections_before = section_page_state(&self.core.doc);
        if self.core.redo() {
            self.changed(cx);
            if self.page_setup() != &page_before { self.persist_library_page(cx); }
            if section_page_state(&self.core.doc) != sections_before { self.persist_library_document(cx); }
        }
    }

    /// ⌥⌘M / Ribbon 新建批注: the dialog needs a selection first.
    pub fn comment_at_caret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        self.open_comment_dialog(window, cx);
    }

    /// Ribbon 删除批注: the comment anchored on the caret's block.
    pub fn delete_comment_at_caret(&mut self, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        let head = self.core.sel.head.block;
        let found = self
            .core
            .doc
            .comments
            .iter()
            .find(|c| crate::model::comment_anchor(&self.core.doc.blocks, &c.id).map(|(b, _)| b) == Some(head))
            .map(|c| c.id.clone());
        if let Some(id) = found {
            self.delete_comment(&id, cx);
        }
    }

    /// 列表 buttons: bullet / numbered / todo (multi-level maps to numbered),
    /// toggling the same kind again turns the blocks back into text.
    pub fn set_list(&mut self, kind: u8, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        use crate::model::BlockKind;
        let ids = self.core.selected_blocks();
        if ids.is_empty() {
            return;
        }
        self.core.checkpoint(EditKind::Other);
        let already = ids.iter().all(|id| match self.core.block(*id).map(|b| &b.kind) {
            Some(BlockKind::Bullet) => kind == 0,
            Some(BlockKind::Ordered { .. }) => kind == 1 || kind == 3,
            Some(BlockKind::Todo { .. }) => kind == 2,
            _ => false,
        });
        let target = if already {
            BlockKind::Text
        } else {
            match kind {
                0 => BlockKind::Bullet,
                2 => BlockKind::Todo { done: false },
                _ => BlockKind::Ordered { seq: None },
            }
        };
        self.core.turn_into(&ids, target);
        self.core.dirty = false;
        self.changed(cx);
    }

    /// Tab: a list item nests (Shift+Tab lifts it), in a table the next cell
    /// (or the one before) has the caret, and after the last one a new row;
    /// anything else gets a tab character that lines up at the next 制表位.
    pub fn tab_key(&mut self, shift: bool, cx: &mut Context<Self>) {
        let list = self.core.block(self.core.sel.head.block).is_some_and(|b| b.kind.is_list());
        if list && self.bare_caret() && (shift || self.core.sel.head.offset == 0) { return self.indent(shift, cx) }
        if self.hf_edit.is_none() && !self.core.is_code(self.core.sel.head.block) && self.core.is_in_table(self.core.sel.head.block) {
            end_ime(&mut self.core, &mut self.ime);
            let before = self.core.generation;
            self.core.cell_step(!shift);
            (self.core.cell_sel, self.goal_x) = (None, None);
            if self.core.generation != before { return self.changed(cx) }
            self.show_track_error(cx);
            self.autoscroll_pending = true;
            return cx.notify();
        }
        if !shift { self.insert_text("\t", cx); }
    }

    /// 缩进 增/减 (Ribbon ⇤ ⇥).
    pub fn indent(&mut self, out: bool, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        if out { self.core.outdent() } else { self.core.indent() }
        self.core.dirty = false;
        self.changed(cx);
    }

    /// 格式刷: copy the caret's run formatting. `sticky` is the Word
    /// double-click: the brush keeps applying to selections until Esc;
    /// a single click is consumed by the next one.
    pub fn copy_format(&mut self, sticky: bool, cx: &mut Context<Self>) {
        let head = self.core.sel.head;
        let marks = self
            .core
            .block(head.block)
            .map(|b| b.text.marks_at(head.offset))
            .unwrap_or_default();
        self.brush = Some(marks);
        self.brush_sticky = sticky;
        cx.notify();
    }

    /// Drop the brush (Esc, or a one-shot brush released after applying).
    fn clear_brush(&mut self) {
        self.brush = None;
        self.brush_sticky = false;
    }

    /// The ribbon 格式刷 chip's active state: a picked-up format, sticky or not.
    pub fn brush_active(&self) -> bool {
        self.brush.is_some()
    }

    /// Apply the 格式刷 (a non-empty text selection consumes it unless sticky).
    pub fn apply_brush(&mut self, cx: &mut Context<Self>) {
        let Some(brush) = self.brush.as_ref() else { return };
        if self.bare_caret() {
            return;
        }
        let brush: &'static crate::model::Marks = Box::leak(Box::new(brush.clone()));
        self.mark_selection(move |m| {
            m.bold = brush.bold;
            m.set_regular(brush.regular());
            m.italic = brush.italic;
            m.underline = brush.underline;
            m.strike = brush.strike;
            m.size = brush.size;
            m.font = brush.font.clone();
            m.color_hex = brush.color_hex;
            m.text_color = brush.text_color.clone();
            m.bg_color = brush.bg_color.clone();
            m.vert = brush.vert;
        });
        self.core.dirty = false;
        if !self.brush_sticky {
            self.clear_brush();
        }
        self.changed(cx);
    }

    /// 上标/下标. `Some(true)` superscript, `Some(false)` subscript, None clears.
    pub fn set_vert(&mut self, vert: Option<crate::model::Vert>, cx: &mut Context<Self>) {
        self.core.apply_marks(move |m| {
            m.vert = if m.vert == vert { None } else { vert };
        });
        self.core.dirty = false;
        self.changed(cx);
    }

    /// 分隔线 (Ribbon 插入 › 分隔线).
    pub fn insert_divider(&mut self, cx: &mut Context<Self>) {
        let line = crate::model::Block::new(crate::model::BlockKind::Divider, crate::model::RichText::default());
        if self.core.doc.tracking.enabled { return self.put_tracked(line, cx) }
        self.core.checkpoint(EditKind::Other);
        self.core.insert_blocks(vec![line]);
        self.core.dirty = false;
        self.changed(cx);
    }

    // ---------- task-30: 脚注/尾注, 修订, 分节符, 图片环绕 ----------

    /// 插入脚注/尾注 (Ribbon 引用): an empty note at the caret — the marker
    /// double-click (or the rail) edits its body later.
    pub fn insert_note(&mut self, end: bool, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        self.core.checkpoint(EditKind::Other);
        if self.core.insert_note(end, "").is_some() {
            self.core.dirty = false;
            self.changed(cx);
        } else if !self.show_track_error(cx) {
            self.toast("光标处不能插入注释");
        }
    }

    /// 分节符（下一页）(Ribbon 页面布局 › 分隔符): a Section block after the
    /// current paragraph; top level only (cells and containers refuse).
    pub fn insert_section_break(&mut self, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        self.core.checkpoint(EditKind::Other);
        if self.core.insert_section_break(self.page_setup().clone()).is_some() {
            self.core.dirty = false;
            self.changed(cx);
        } else if !self.show_track_error(cx) {
            self.toast("分节符只能放在正文顶层");
        }
    }

    /// 审阅 › 接受/拒绝此处修订 at the caret (falls back to a toast).
    pub fn review_at_caret(&mut self, accept: bool, cx: &mut Context<Self>) {
        let target = self.review_cursor.as_ref().filter(|target| review::selection_contains_target(&self.core.sel, target)).cloned()
            .or_else(|| self.core.review_target_at(self.core.sel.head, None));
        let reviewed = target.is_some_and(|target| self.core.review_target(&target, accept));
        if reviewed {
            self.review_cursor = None;
            self.changed(cx);
        } else if !self.show_track_error(cx) {
            self.toast("光标处没有修订");
        }
    }

    /// 审阅 › 接受/拒绝所有修订.
    pub fn review_all(&mut self, accept: bool, cx: &mut Context<Self>) {
        let n = self.core.review_all(accept);
        self.reviewed(n, "文档中没有修订", cx);
    }

    /// task-34 审阅 › 接受/拒绝所选修订: applies the review only inside the
    /// selection (a collapsed caret toasts like review_at_caret).
    pub fn review_selection(&mut self, accept: bool, cx: &mut Context<Self>) {
        if self.core.sel.is_collapsed() {
            self.toast("请先选择一段文字");
            return;
        }
        let n = self.core.review_range(self.core.sel.anchor, self.core.sel.head, accept);
        self.reviewed(n, "所选范围没有修订", cx);
    }

    /// After a review of `n` changes. Some of them can be left, with a reason: the others are reviewed all the same.
    fn reviewed(&mut self, n: usize, none: &str, cx: &mut Context<Self>) {
        let left = self.core.take_track_error();
        if n > 0 {
            self.review_cursor = None;
            self.changed(cx);
        }
        if let Some(error) = left { let (zh, en) = error.message(); self.toast(crate::settings::tr(zh, en)); cx.notify(); } else if n == 0 { self.toast(none); }
    }

    /// task-35: insert a 文本框 at the caret (插入 › 文本框).
    pub fn insert_textbox(&mut self, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        if self.core.insert_textbox(crate::model::TextBox::default()).is_some() {
            self.changed(cx);
        } else {
            self.show_track_error(cx);
        }
    }

    pub fn word_art(&mut self, preset: usize, window: &mut Window, cx: &mut Context<Self>) {
        use crate::model::{ColorName, TextBox, WordArt};
        let (fill, outline, shadow) = match preset { 1 => ("white", Some("blue"), false), 2 => ("orange", Some("red"), true), _ => ("blue", None, true) };
        let id = self.core.sel.head.block;
        let old=self.core.textbox(id).and_then(|t|t.word_art); let size=old.as_ref().map_or(40.,|a|a.font_size);
        let art = WordArt { fill: ColorName(fill.into()), outline: outline.map(|c| ColorName(c.into())), outline_width: 1.5, shadow, font_size:size,..old.unwrap_or_default() };
        if self.core.textbox(id).is_some() {
            if self.core.set_word_art(id, art) { self.changed(cx); } else { self.show_track_error(cx); }
        } else if let Some(id) = self.core.insert_textbox(TextBox { w: Some(320.), h: Some(90.), stroke_w: 0., word_art: Some(art), ..Default::default() }) {
            self.changed(cx);
            self.core.sel = Selection::caret(Pos::new(id, 0));
            self.open_textbox_edit(id, window, cx);
        } else {
            self.show_track_error(cx);
        }
    }

    pub fn word_art_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        let id = self.core.sel.head.block;
        if let Some(mut art) = self.core.textbox(id).and_then(|t| t.word_art.clone()) {
            art.font_size = (art.font_size + delta).clamp(8., 144.);
            if self.core.set_word_art(id, art) { self.changed(cx); } else { self.show_track_error(cx); }
        } else { self.toast("请先选择艺术字"); }
    }

    fn edit_word_art(&mut self,f:impl FnOnce(&mut crate::model::WordArt),cx:&mut Context<Self>) {
        let id=self.core.sel.head.block; if let Some(mut art)=self.core.textbox(id).and_then(|t|t.word_art) {f(&mut art); if self.core.set_word_art(id,art) {self.changed(cx);} else {self.show_track_error(cx);}} else {self.toast("请先选择艺术字 / Select WordArt first");}
    }
    pub fn word_art_warp(&mut self,warp:crate::model::WordArtWarp,cx:&mut Context<Self>) {self.edit_word_art(|a| {a.warp=warp; a.warp_amount=None; a.warp_shift=0.;},cx);}
    pub fn word_art_effect(&mut self,effect:usize,cx:&mut Context<Self>) {self.edit_word_art(|a|match effect {
        0=>a.gradient=if a.gradient.is_some() {None} else {Some(crate::model::ColorName("purple".into()))},
        1=>a.glow=if a.glow.is_some() {None} else {Some(a.fill.clone())},
        _=>a.reflection = !a.reflection,
    },cx);}
    pub fn word_art_bend(&mut self,delta:f32,cx:&mut Context<Self>) {self.edit_word_art(|a| {let (default,max)=a.warp.adjustment(); a.warp_amount=Some((a.warp_amount.unwrap_or(default)+delta).clamp(0.,max));},cx);}

    /// task-35: open the body editor for the TextBox `id` (dblclick).
    /// Reuses the comment-edit dialog; `textbox_edit` routes the result.
    pub fn open_textbox_edit(&mut self, id: crate::model::BlockId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.core.block(id).filter(|b| matches!(b.kind, BlockKind::TextBox(_))) else { return };
        let body = b.text.plain_text();
        self.textbox_edit = Some(id);
        self.dialogs.update(cx, |d, cx| d.open_textbox_edit(&body, window, cx));
        cx.notify();
    }

    pub fn open_tracking_author(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let author = self.core.doc.tracking.author.clone();
        self.dialogs.update(cx, |d, cx| d.open_tracking_author(&author, window, cx));
    }

    pub fn toggle_tracking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let enabled = !self.core.doc.tracking.enabled;
        let author = self.core.doc.tracking.author.clone();
        self.core.set_tracking(enabled, &author);
        self.core.dirty = false;
        self.changed(cx);
        self.focus.focus(window);
    }

    /// task-34: open the note body editor for the marker at `n_pos` (the
    /// U+FFFC Pos). Shared by the marker dblclick and the rail row dblclick.
    pub fn open_note_edit(&mut self, n_pos: Pos, window: &mut Window, cx: &mut Context<Self>) {
        let Some(n) = self.core.note_at(n_pos) else { return };
        self.note_edit_pos = Some(n_pos);
        self.core.sel = Selection::caret(n_pos);
        self.dialogs.update(cx, |d, cx| d.open_comment_edit("note", &n.body.text, window, cx));
        cx.notify();
    }

    /// task-34 审阅 › 上一条/下一条修订: caret jumps to the tracked span in
    /// document order (wrapping) and selects it.
    pub fn step_tracked(&mut self, forward: bool, cx: &mut Context<Self>) {
        let current = self.review_cursor.as_ref().filter(|target| review::selection_contains_target(&self.core.sel, target));
        if let Some(target) = self.core.next_review(self.core.sel.head, current, forward) {
            self.review_cursor = Some(target.clone());
            self.core.sel = Selection::caret(target.position);
            self.core.reveal_caret();
            self.autoscroll_pending = true;
            cx.notify();
        } else {
            self.toast("文档中没有修订");
        }
    }

    /// 日期 (Ribbon 插入 › 日期): today as 2026-11-08.
    pub fn insert_date(&mut self, cx: &mut Context<Self>) {
        self.insert_text(&date_text(pureoffice_core::time::now()), cx);
    }

    /// 页码 (Ribbon 插入 › 页码): the footer shows PAGE numbers.
    pub fn toggle_page_number(&mut self, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        let section_id = self.hf_edit.and_then(|edit| edit.section_id);
        let mut setup = match section_id {
            Some(id) => match self.core.section_setup(id) { Some(setup) => setup, None => return },
            None => self.page_setup().clone(),
        };
        let page_number = self.hf_edit.map(|edit| edit.page + 1).unwrap_or(1);
        let first_page = self.hf_edit.and_then(|edit| self.pages.pages.get(edit.page)).map_or(page_number == 1, |page| page.section_first);
        let effective = setup.effective_header_footer_for_page(page_number, first_page);
        if effective.first { let footer = setup.footer_first.get_or_insert_with(Default::default); footer.page_number = !footer.page_number; }
        else if effective.even { setup.footer_even.page_number = !setup.footer_even.page_number; }
        else { setup.footer.page_number = !setup.footer.page_number; }
        let changed = if let Some(id) = section_id { self.core.set_section_page(id, setup) } else { self.core.set_page_state(setup) };
        if changed {
            self.changed(cx);
            if section_id.is_some() { self.persist_library_document(cx); }
            else { self.persist_library_page(cx); }
        }
        else { self.show_track_error(cx); }
    }

    /// 纸张方向 (Ribbon 页面布局).
    pub fn toggle_orientation(&mut self, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        let mut setup = self.page_setup().clone();
        setup.portrait = !setup.portrait;
        if self.core.set_page_state(setup) { self.changed(cx); self.persist_library_page(cx); }
        else { self.show_track_error(cx); }
    }

    /// 更新目录 (引用 › 更新目录): re-run the heading walk and repaginate.
    pub fn update_toc(&mut self, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        self.pages_stale = true;
        self.changed(cx);
    }

    /// 字号增大/减小: adjusts the selection's runs (or the next typed text).
    pub fn grow_font(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.core.apply_marks(move |m| {
            let cur = m.size.unwrap_or(10.5);
            m.size = Some((cur + delta).clamp(5., 72.));
        });
        self.core.dirty = false;
        self.changed(cx);
    }

    /// Align the selected paragraphs (Ribbon 左/中/右).
    pub fn align_selection(&mut self, align: crate::model::Align, cx: &mut Context<Self>) {
        // Word applies paragraph alignment to the caret's paragraph too.
        let mut ids = self.core.selected_blocks();
        if ids.is_empty() {
            ids = vec![self.core.sel.head.block];
        }
        self.core.set_align(&ids, align);
        self.core.dirty = false;
        self.changed(cx);
    }

    pub fn bold(&mut self, cx: &mut Context<Self>) {
        self.toggle_mark(|m| m.bold, |m, on| m.bold = on, cx);
    }

    pub fn italic(&mut self, cx: &mut Context<Self>) {
        self.toggle_mark(|m| m.italic, |m, on| m.italic = on, cx);
    }

    pub fn underline(&mut self, cx: &mut Context<Self>) {
        self.toggle_mark(|m| m.underline, |m, on| m.underline = on, cx);
    }

    pub fn strike(&mut self, cx: &mut Context<Self>) {
        self.toggle_mark(|m| m.strike, |m, on| m.strike = on, cx);
    }

    /// 清除格式: drop run formatting (keeps 批注 anchors and inline objects);
    /// with a bare caret, of the caret's whole paragraph.
    pub fn clear_format(&mut self, cx: &mut Context<Self>) {
        let clear = |m: &mut crate::model::Marks| {
            m.bold = false;
            m.set_regular(false);
            m.italic = false;
            m.underline = false;
            m.strike = false;
            m.code = false;
            m.text_color = None;
            m.bg_color = None;
            m.size = None;
            m.font = None;
            m.color_hex = None;
            m.vert = None;
        };
        if self.bare_caret() {
            self.core.pending_marks = None;
            self.core.apply_marks_to_blocks(&[self.core.sel.head.block], clear);
        } else {
            self.mark_selection(clear);
        }
        self.core.dirty = false;
        self.changed(cx);
    }

    /// ⌘A: the whole body as one text selection. `Core::select_all` escalates
    /// to block selection, which the page painter does not draw.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        // In a table: first the cell's text, then the whole table, then the document.
        if let Some((table, ..)) = self.core.cell_of(self.core.sel.head.block) {
            let whole = self.cell_selection(table).is_some_and(|(r0, c0, r1, c1)| {
                self.core.table(table).is_some_and(|t| r0 == 0 && c0 == 0 && r1 + 1 >= t.rows.len() && c1 + 1 >= t.ncols())
            });
            if self.core.cell_sel.is_none() && let Some(text) = self.cell_text().filter(|s| !s.is_collapsed() && *s != self.core.sel) {
                self.core.sel = text;
                cx.notify();
                return;
            }
            if !whole {
                let rows = self.core.table(table).map_or(0, |t| t.rows.len());
                let cols = self.core.table(table).map_or(0, |t| t.ncols());
                self.core.cell_sel = Some(CellSel { table, anchor: (0, 0), head: (rows.saturating_sub(1), cols.saturating_sub(1)), kind: CellSelKind::Range });
                cx.notify();
                return;
            }
            self.core.cell_sel = None;
        }
        let units = self.core.units();
        // (With the pictures before and after the text.)
        let body: Vec<_> = units.iter().filter(|u| u.id != crate::editor::core::TITLE).collect();
        let (Some(first), Some(last)) = (body.first(), body.last()) else { return };
        self.core.block_sel = None;
        self.core.sel = Selection { anchor: Pos::new(first.id, 0), head: Pos::new(last.id, self.core.len_of(last.id)) };
        cx.notify();
    }

    // ----------------------------------------------------------------- chrome

    fn tab_bar(&self, _cx: &mut Context<Self>) -> AnyElement {
        let name = if self.core.doc.title.text.trim().is_empty() { "文字文稿1".to_string() } else { self.core.doc.title.text.clone() };
        div()
            .flex_none()
            .h(px(36.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .bg(crate::theme::c(crate::theme::craft::N100))
            .border_b_1()
            .border_color(Theme::line_border())
            .child(tool_chip("wt-home", crate::settings::text("首页")))
            .child(
                div()
                    .h(px(26.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded_t(px(4.))
                    .bg(white())
                    .text_size(px(12.))
                    .text_color(Theme::text())
                    .child(div().w(px(14.)).h(px(14.)).rounded(px(2.)).bg(Theme::primary_500()))
                    .child(name),
            )
            .child(
                div()
                    .id("wt-new")
                    .w(px(24.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .text_size(px(14.))
                    .text_color(Theme::text_caption())
                    .cursor_pointer()
                    .hover(|s| s.bg(Theme::fill_hover()))
                    .child("+"),
            )
            .child(div().flex_1())
            .child(div().text_size(px(12.)).text_color(Theme::text_disabled()).child("PureOffice"))
            .into_any_element()
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let parts = render::status_text(self);
        let zoom = (self.zoom_used.get() / render::BASE_SCALE * 100.).round() / 100.;
        let mut left = div().flex().items_center().gap(px(18.)).text_size(px(11.)).line_height(px(16.)).text_color(Theme::text_caption());
        for p in parts {
            left = left.child(p);
        }
        div()
            .flex_none()
            .h(px(26.))
            .px(px(12.))
            .flex()
            .items_center()
            .border_t_1()
            .border_color(Theme::line_border())
            .bg(crate::theme::c(crate::theme::craft::N50))
            .child(left)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(11.))
                    .text_color(Theme::text_caption())
                    .child(
                        div()
                            .id("wt-zoom-out")
                            .px(px(5.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(|s| s.bg(Theme::fill_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let next = (this.zoom_used() - 0.1).max(0.25);
                                this.set_zoom(next, cx);
                            }))
                            .child("−"),
                    )
                    .child(format!("{:.0}%", zoom * 100.))
                    .child(
                        div()
                            .id("wt-zoom-in")
                            .px(px(5.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(|s| s.bg(Theme::fill_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let next = (this.zoom_used() + 0.1).min(2.);
                                this.set_zoom(next, cx);
                            }))
                            .child("+"),
                    )
                    .child(
                        div()
                            .id("wt-zoom-width")
                            .px(px(6.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(|s| s.bg(Theme::fill_hover()))
                            .on_click(cx.listener(|this, _, _, cx| this.set_zoom(0., cx)))
                            .child("页宽"),
                    ),
            )
            .into_any_element()
    }

    /// 目录窗格 (M6): headings → level indent + page number, click to jump.
    fn nav_pane(&self, view_h: f32, cx: &mut Context<Self>) -> AnyElement {
        const ROW: f32 = 23.;
        const GAP: f32 = 1.;
        const PAD: f32 = 4.;
        let mut list = div().flex().flex_col().gap(px(GAP)).py(px(PAD));
        let shown = toc_entries(&self.toc, 3);
        if shown.is_empty() {
            list = list.child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(Theme::text_caption())
                    .child(crate::settings::text("文档中没有标题。为段落设置“标题 1/2/3”样式后，会在这里显示文档结构。")),
            );
        } else {
            // Only the rows in sight are drawn, with room for the others.
            let heights = vec![ROW; shown.len()];
            let near = crate::ui::in_sight(&heights, PAD, GAP, -f32::from(self.nav_scroll.offset().y), view_h);
            let room = |n: usize| (n > 0).then(|| div().flex_none().h(px(n as f32 * (ROW + GAP) - GAP)));
            let (start, rest) = (near.start, shown.len() - near.end);
            list = list.children(room(start));
            for (i, e) in shown.into_iter().enumerate().take(near.end).skip(start) {
                let page = e.page.saturating_sub(1);
                list = list.child(
                    div()
                        .id(("nav-row", i))
                        .h(px(ROW))
                        .pl(px(10. + (e.level.max(1) as f32 - 1.) * 12.))
                        .pr(px(8.))
                        .mx(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(3.))
                        .text_size(px(11.5))
                        .text_color(Theme::text())
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::fill_hover()))
                        .on_click(cx.listener(move |this, _, _, cx| this.goto_page(page, cx)))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(e.text.clone()))
                        .child(div().flex_none().text_color(Theme::text_caption()).child(e.page.to_string())),
                );
            }
            list = list.children(room(rest));
        }
        div()
            .w(px(196.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(Theme::line_border())
            .bg(Theme::window())
            .child(
                div()
                    .h(px(28.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .text_size(px(11.))
                    .text_color(Theme::text_caption())
                    .child(crate::settings::text("导航")),
            )
            .child(div().id("nav-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.nav_scroll).child(list))
            .into_any_element()
    }

    /// 编辑标记 (M6): ¶ at paragraph ends, · for spaces, → for tabs.
    pub fn toggle_format_marks(&mut self, cx: &mut Context<Self>) {
        self.format_marks = !self.format_marks;
        cx.notify();
    }

    /// `ToggleNav` (status bar ｜ Ribbon 视图 › 导航): show/hide the TOC pane.
    pub fn toggle_nav(&mut self, cx: &mut Context<Self>) {
        self.nav_open = !self.nav_open;
        self.nav_scroll = ScrollHandle::new();
        cx.notify();
    }

    /// Closes whatever the right mouse button opened.
    fn close_menus(&mut self) {
        (self.text_menu, self.table_menu, self.spell_menu, self.img_menu) = (None, None, None, None);
    }

    /// 写作区 right-click (M6): cut/copy/paste/plain paste/font/paragraph/
    /// comment/link/clear formatting.
    fn text_menu_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pos = self.text_menu?;
        let (spelling, numbering) = (self.spell_rows(cx), self.numbering_rows(cx));
        // The menu is gone before its command runs: a dialog opens over the page alone.
        let item = |id: &'static str, label: &'static str, hint: &'static str, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .h(px(27.))
                .mx(px(4.))
                .px(px(10.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(18.))
                .rounded(px(4.))
                .text_size(px(12.))
                .text_color(Theme::text())
                .cursor_pointer()
                .hover(|s| s.bg(Theme::fill_hover()))
                .child(crate::settings::label(label))
                .child(div().text_size(px(10.5)).text_color(Theme::text_caption()).child(crate::shortcuts::keys(hint)))
                .on_click(cx.listener(move |this, _, window, cx| { this.close_menus(); run(this, window, cx); cx.notify(); }))
                .into_any_element()
        };
        Some(
            deferred(
                anchored()
                    .anchor(Corner::TopLeft)
                    .position(pos)
                    .child(
                        crate::ui::popover()
                            .id("text-menu")
                            .occlude()
                            .w(px(220.))
                            .py(px(4.))
                            .children(spelling)
                            .children(numbering)
                            .children([
                                item("tm-cut", "剪切", "⌘X", |this, _, cx| this.cut(cx)),
                                item("tm-copy", "复制", "⌘C", |this, _, cx| this.copy(cx)),
                                item("tm-paste", "粘贴", "⌘V", |this, _, cx| this.paste(cx)),
                                item("tm-paste-plain", "只粘贴文本", "⇧⌘V", |this, _, cx| this.paste_plain(cx)),
                                div().h(px(1.)).mx(px(8.)).my(px(3.)).bg(Theme::line_border()).into_any_element(),
                                item("tm-font", "字体…", "", |this, window, cx| this.open_font_dialog(window, cx)),
                                item("tm-para", "段落…", "", |this, window, cx| this.open_para_dialog(window, cx)),
                                item("tm-comment", "插入批注", "⌥⌘M", |this, window, cx| this.open_comment_dialog(window, cx)),
                                item("tm-link", "超链接…", "⌘K", |this, window, cx| this.open_link_dialog(window, cx)),
                                item("tm-clear", "清除格式", "", |this, _, cx| this.clear_format(cx)),
                            ]),
                    ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    /// 表格 floating bar (M5/task-23): sits above the hovered / selected
    /// table. Structure ops plus 标题/对齐/颜色/删除表格 (feature-map 7.12).
    fn table_bar_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let table = self.core.cell_sel.map(|s| s.table).or(self.hover_table)?;
        let (mut left, mut top): (Option<Pixels>, Option<Pixels>) = (None, None);
        for h in self.cell_snapshot.iter().filter(|h| h.table == table) {
            left = Some(left.map_or(h.bounds.left(), |v: Pixels| v.min(h.bounds.left())));
            top = Some(top.map_or(h.bounds.top(), |v: Pixels| v.min(h.bounds.top())));
        }
        let (left, top) = (left?, top?);
        let mk = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(22.))
                .px(px(7.))
                .flex()
                .items_center()
                .rounded(px(3.))
                .text_size(px(11.))
                .text_color(Theme::text())
                .cursor_pointer()
                .hover(|s| s.bg(Theme::fill_hover()))
                .debug_selector(move || id.into())
                .child(crate::settings::label(label))
        };
        let op_btn = |id, label, op: TableOp| mk(id, label).on_click(cx.listener(move |this, _, _, cx| this.bar_op(op, cx)));
        let cmd = |id, label, f: fn(&mut Self, &mut Context<Self>)| mk(id, label).on_click(cx.listener(move |this, _, _, cx| f(this, cx)));
        Some(
            deferred(
                anchored()
                    .anchor(Corner::TopLeft)
                    .position(point(left, top - px(30.)))
                    .child(
                        self.float_bar("table-bar", cx)
                            .flex()
                            .gap(px(1.))
                            .p(px(3.))
                            .children([
                                cmd("tb-hrow", "标题行", |this, cx| this.table_header_op(false, cx)).into_any_element(),
                                cmd("tb-hcol", "标题列", |this, cx| this.table_header_op(true, cx)).into_any_element(),
                                op_btn("tb-merge", "合并", TableOp::Merge).into_any_element(),
                                op_btn("tb-split", "拆分", TableOp::Split).into_any_element(),
                                op_btn("tb-row", "＋行", TableOp::InsertRowBelow).into_any_element(),
                                op_btn("tb-col", "＋列", TableOp::InsertColRight).into_any_element(),
                                op_btn("tb-delr", "−行", TableOp::DeleteRow).into_any_element(),
                                op_btn("tb-delc", "−列", TableOp::DeleteCol).into_any_element(),
                                op_btn("tb-even", "均分", TableOp::Distribute).into_any_element(),
                                cmd("tb-vtop", "顶部对齐", |this, cx| this.table_valign_op(None, cx)).into_any_element(),
                                cmd("tb-vmid", "垂直居中", |this, cx| this.table_valign_op(Some("middle"), cx)).into_any_element(),
                                cmd("tb-vbot", "底部对齐", |this, cx| this.table_valign_op(Some("bottom"), cx)).into_any_element(),
                                cmd("tb-border", "边框颜色", |this, cx| this.table_palette_op(true, cx)).into_any_element(),
                                cmd("tb-bg", "单元格背景", |this, cx| this.table_palette_op(false, cx)).into_any_element(),
                                op_btn("tb-del", "删除表格", TableOp::DeleteTable).into_any_element(),
                            ]),
                    ),
            )
            .into_any_element(),
        )
    }

    /// The shell of a bar over the page. The mouse stops at it: a press that
    /// reached the page would move the caret, and the bar be gone before the
    /// click. A drag that crosses it goes on in the page.
    fn float_bar(&self, id: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        let dragging = self.dragging || self.col_drag.is_some();
        crate::ui::popover().id(id).debug_selector(move || format!("writer-{id}")).when(!dragging, |d| d.occlude())
            .on_any_mouse_down(cx.listener(|this, _, window, _| window.focus(&this.focus)))
    }

    /// The swatch panel the table bar's 边框颜色 / 单元格背景 opens.
    fn table_palette_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let borders = self.cell_palette?;
        let table = self.bar_table()?;
        let (mut left, mut top): (Option<Pixels>, Option<Pixels>) = (None, None);
        for h in self.cell_snapshot.iter().filter(|h| h.table == table) {
            left = Some(left.map_or(h.bounds.left(), |v: Pixels| v.min(h.bounds.left())));
            top = Some(top.map_or(h.bounds.top(), |v: Pixels| v.min(h.bounds.top())));
        }
        let (left, top) = (left?, top?);
        let sw = |i: usize, name: Option<&'static str>, fill: Option<Hsla>| {
            div()
                .id(("tbsw", i))
                .w(px(20.))
                .h(px(20.))
                .rounded(px(3.))
                .border_1()
                .border_color(Theme::line_border())
                .cursor_pointer()
                .hover(|s| s.border_color(Theme::text_caption()))
                .when_some(fill, |d, c| d.bg(c))
                .on_click(cx.listener(move |this, _, _, cx| this.table_color_op(name.map(|n| ColorName(n.to_string())), cx)))
        };
        let mut grid = div().flex().flex_wrap().gap(px(4.));
        for (i, name) in theme::CELL_BG_COLORS.iter().enumerate() {
            let fill = name.and_then(|n| if borders { theme::callout_border_swatch(n) } else { theme::bg_swatch(n) });
            grid = grid.child(sw(i, *name, fill));
        }
        Some(
            deferred(
                anchored()
                    .anchor(Corner::TopLeft)
                    .position(point(left, top - px(4.)))
                    .child(
                        crate::ui::popover()
                            .id("cell-palette")
                            .occlude()
                            .w(px(196.))
                            .p(px(8.))
                            .child(grid),
                    ),
            )
            .into_any_element(),
        )
    }

    /// 图片 right-click menu (7.12): zoom / reset / delete on the selected
    /// image (`block_sel`, set by the click that opened it).
    fn image_menu_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pos = self.img_menu?;
        let item = |id: &'static str, label: &'static str, op: ImageOp| {
            div()
                .id(id)
                .h(px(28.))
                .mx(px(4.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .text_size(px(12.))
                .text_color(Theme::text())
                .cursor_pointer()
                .hover(|s| s.bg(Theme::fill_hover()))
                .child(crate::settings::label(label))
                .on_click(cx.listener(move |this, _, _, cx| this.image_op(op, cx)))
        };
        Some(
            deferred(
                anchored()
                    .anchor(Corner::TopLeft)
                    .position(pos)
                    .child(
                        crate::ui::popover()
                            .id("image-menu")
                            .occlude()
                            .w(px(170.))
                            .py(px(4.))
                            .children([
                                item("im-zoom-in", "放大图片 (+25%)", ImageOp::ZoomIn).into_any_element(),
                                item("im-zoom-out", "缩小图片 (-20%)", ImageOp::ZoomOut).into_any_element(),
                                item("im-reset", "重置大小", ImageOp::Reset).into_any_element(),
                                div().h(px(1.)).mx(px(8.)).my(px(3.)).bg(Theme::line_border()).into_any_element(),
                                // task-30 环绕方式
                                item("im-wrap-inline", "嵌入型（在文字中）", ImageOp::Wrap(None)).into_any_element(),
                                item("im-wrap-square", "四周型环绕", ImageOp::Wrap(Some(crate::model::ImageWrap::Square))).into_any_element(),
                                item("im-wrap-tight", "紧密型环绕", ImageOp::Wrap(Some(crate::model::ImageWrap::Tight))).into_any_element(),
                                item("im-wrap-top", "上下型环绕", ImageOp::Wrap(Some(crate::model::ImageWrap::TopBottom))).into_any_element(),
                                item("im-wrap-front", "浮于文字上方", ImageOp::Wrap(Some(crate::model::ImageWrap::InFront))).into_any_element(),
                                item("im-wrap-behind", "衬于文字下方", ImageOp::Wrap(Some(crate::model::ImageWrap::Behind))).into_any_element(),
                                div().h(px(1.)).mx(px(8.)).my(px(3.)).bg(Theme::line_border()).into_any_element(),
                                item("im-del", "删除图片", ImageOp::Delete).into_any_element(),
                            ]),
                    ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    /// 图片 floating bar (7.12): sits above the selected image. 添加描述 /
    /// 编辑描述 opens the caption dialog (描述 == 题注文本 in this app).
    fn image_bar_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.selected_image()?;
        if !self.core.in_block_mode() {
            return None;
        }
        let hit = self.img_snapshot.iter().find(|h| h.id == id)?;
        let at = hit.bounds.origin;
        let caption = self.core.block(id).and_then(|b| match &b.kind {
            crate::model::BlockKind::Image { caption, .. } => caption.clone(),
            _ => None,
        });
        let desc = if caption.as_deref().is_some_and(|c| !c.is_empty()) { "编辑描述" } else { "添加描述" };
        let btn = |id: &'static str, label: SharedString, op: ImageOp| {
            div()
                .id(id)
                .h(px(22.))
                .px(px(7.))
                .flex()
                .items_center()
                .rounded(px(3.))
                .text_size(px(11.))
                .text_color(Theme::text())
                .cursor_pointer()
                .hover(|s| s.bg(Theme::fill_hover()))
                .child(crate::settings::label(label))
                .debug_selector(move || id.into())
                .on_click(cx.listener(move |this, _, window, cx| this.image_op_win(op, window, cx)))
        };
        Some(
            deferred(
                anchored()
                    .anchor(Corner::TopLeft)
                    .position(point(at.x, at.y - px(30.)))
                    .child(
                        self.float_bar("image-bar", cx)
                            .flex()
                            .gap(px(1.))
                            .p(px(3.))
                            .children([
                                btn("ib-reset", "重置图片".into(), ImageOp::Reset).into_any_element(),
                                btn("ib-desc", desc.into(), ImageOp::Caption).into_any_element(),
                                btn("ib-center", "居中".into(), ImageOp::Center).into_any_element(),
                                btn("ib-right", "右对齐".into(), ImageOp::Right).into_any_element(),
                            ]),
                    ),
            )
            .into_any_element(),
        )
    }

    /// 表格 context menu (right-click on a cell): structure edits.
    fn table_menu_el(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (pos, _table, _row, _col) = self.table_menu?;
        let item = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(28.))
                .mx(px(4.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .text_size(px(12.))
                .text_color(Theme::text())
                .cursor_pointer()
                .hover(|s| s.bg(Theme::fill_hover()))
                .child(crate::settings::label(label))
        };
        Some(
            deferred(
                anchored()
                    .anchor(Corner::TopLeft)
                    .position(pos)
                    .child(
                        crate::ui::popover()
                            .id("table-menu")
                            .occlude()
                            .w(px(180.))
                            .py(px(4.))
                            .children(self.spell_rows(cx))
                            .children(self.numbering_rows(cx))
                            .children([
                                item("tm-row-above", "上方插入行").on_click(cx.listener(|this, _, _, cx| this.table_row_op(true, false, cx))).into_any_element(),
                                item("tm-row-below", "下方插入行").on_click(cx.listener(|this, _, _, cx| this.table_row_op(true, true, cx))).into_any_element(),
                                item("tm-col-left", "左侧插入列").on_click(cx.listener(|this, _, _, cx| this.table_col_op(true, false, cx))).into_any_element(),
                                item("tm-col-right", "右侧插入列").on_click(cx.listener(|this, _, _, cx| this.table_col_op(true, true, cx))).into_any_element(),
                                item("tm-row-del", "删除行").on_click(cx.listener(|this, _, _, cx| this.table_row_op(false, false, cx))).into_any_element(),
                                item("tm-col-del", "删除列").on_click(cx.listener(|this, _, _, cx| this.table_col_op(false, false, cx))).into_any_element(),
                                item("tm-merge", "合并单元格").on_click(cx.listener(|this, _, _, cx| this.table_merge_op(cx))).into_any_element(),
                                item("tm-split", "拆分单元格").on_click(cx.listener(|this, _, _, cx| this.table_split_op(cx))).into_any_element(),
                                item("tm-distribute", "均分列宽").on_click(cx.listener(|this, _, _, cx| this.table_distribute_op(cx))).into_any_element(),
                                div().h(px(1.)).mx(px(8.)).my(px(3.)).bg(Theme::line_border()).into_any_element(),
                                item("tm-del", "删除表格").on_click(cx.listener(|this, _, _, cx| this.table_op(TableOp::DeleteTable, cx))).into_any_element(),
                            ]),
                    ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn page_area(&self, zoom: f32, view_h: f32, cx: &mut Context<Self>) -> AnyElement {
        let pages = render::render_pages(self, zoom, view_h, cx);
        let entity = cx.entity();
        let focus = self.focus.clone();
        let ruler = self.ruler_open.then(|| self.ruler_el(zoom, cx));
        let area = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(render::desk())
            .child(
                div()
                    .id("writer-pages")
                    .size_full()
                    .relative() // M2-comment: the rail anchors against this
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .child(pages)
                    .children(self.comment_rail(zoom, cx)),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                    },
                )
                .absolute()
                .inset_0(),
            );
        match ruler {
            Some(r) => div().flex().flex_col().flex_1().min_h_0().min_w_0().child(r).child(area).into_any_element(),
            None => area.into_any_element(),
        }
    }
}

fn tool_chip(id: &'static str, label: &'static str) -> AnyElement {
    div()
        .id(id)
        .h(px(26.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(4.))
        .text_size(px(12.))
        .text_color(Theme::text())
        .cursor_pointer()
        .hover(|s| s.bg(Theme::fill_hover()))
        .child(label)
        .into_any_element()
}

fn page_info_changed(before:(usize,usize),after:(usize,usize))->bool {before!=after}

impl Render for WriterView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.core.sel.is_collapsed() { self.facts.get_mut().see_order(&self.core.doc); }
        let repaginate=self.pages_stale||self.pages.pages.is_empty();
        let page_info_before_repaginate=repaginate.then(||(self.current_page().max(1),self.pages.len().max(1)));
        if repaginate {
            self.lay_out_part(window);
            if self.opening.is_some() { window.request_animation_frame(); }
        }
        // Filled again while painting; clicks read last frame's positions.
        self.line_hits.borrow_mut().clear();
        self.cell_snapshot = self.cell_hits.borrow().clone();
        self.cell_hits.borrow_mut().clear();
        self.img_snapshot = self.img_hits.borrow().clone();
        self.img_hits.borrow_mut().clear();
        let viewport = window.viewport_size();
        let pane = (f32::from(viewport.width), f32::from(viewport.height) - crate::ribbon::TOTAL_H - 36. - 26.);
        let page = self.largest_page();
        // `zoom` is the displayed percentage; the page is laid out at 72 dpi.
        let zoom = if self.zoom > 0. { self.zoom } else { render::fit_page(pane, page) };
        let scale = zoom * render::BASE_SCALE;
        if self.zoom_used.replace(scale)!=scale {
            cx.emit(crate::office::DocViewEvent::ZoomChanged);
        }
        if std::mem::take(&mut self.autoscroll_pending) {
            self.ensure_caret_visible(scale);
        }
        if page_info_before_repaginate.is_some_and(|before|page_info_changed(before,(self.current_page().max(1),self.pages.len().max(1)))) {
            let writer_id=cx.entity_id();
            cx.defer(move|cx|cx.notify(writer_id));
        }
        // A dialog a shortcut opened over a menu closes it too.
        if crate::office::DocView::modal_open(self, cx) { self.close_menus(); }
        // A Word page is paper: it stays light even when the app is dark.
        crate::theme::light(|| {
            div()
                .size_full()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .font_family(theme::UI_FONT)
                .text_color(Theme::text())
                .bg(render::desk())
                .track_focus(&self.focus)
                .key_context("Writer")
                .on_action(cx.listener(|this, _: &MoveLeft, window, cx| this.arrow(Arrow::Left, false, window, cx)))
                .on_action(cx.listener(|this, _: &MoveRight, window, cx| this.arrow(Arrow::Right, false, window, cx)))
                .on_action(cx.listener(|this, _: &MoveUp, window, cx| this.arrow(Arrow::Up, false, window, cx)))
                .on_action(cx.listener(|this, _: &MoveDown, window, cx| this.arrow(Arrow::Down, false, window, cx)))
                .on_action(cx.listener(|this, _: &SelectLeft, window, cx| this.arrow(Arrow::Left, true, window, cx)))
                .on_action(cx.listener(|this, _: &SelectRight, window, cx| this.arrow(Arrow::Right, true, window, cx)))
                .on_action(cx.listener(|this, _: &SelectUp, window, cx| this.arrow(Arrow::Up, true, window, cx)))
                .on_action(cx.listener(|this, _: &SelectDown, window, cx| this.arrow(Arrow::Down, true, window, cx)))
                .on_action(cx.listener(|this, _: &LineStart, _, cx| this.line_edge(false, false, cx)))
                .on_action(cx.listener(|this, _: &LineEnd, _, cx| this.line_edge(true, false, cx)))
                .on_action(cx.listener(|this, _: &Backspace, _, cx| this.backspace(cx)))
                .on_action(cx.listener(|this, _: &Delete, _, cx| this.delete_forward(cx)))
                .on_action(cx.listener(|this, _: &Enter, _, cx| this.enter(cx)))
                .on_action(cx.listener(|this, _: &Undo, _, cx| this.undo(cx)))
                .on_action(cx.listener(|this, _: &Redo, _, cx| this.redo(cx)))
                .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
                .on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(cx)))
                .on_action(cx.listener(|this, _: &Cut, _, cx| this.cut(cx)))
                .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste(cx)))
                .on_action(cx.listener(|this, _: &PastePlain, _, cx| this.paste_plain(cx)))
                .on_action(cx.listener(|this, _: &InsertLink, window, cx| this.open_link_dialog(window, cx)))
                .on_action(cx.listener(|this, _: &AlignLeft, _, cx| this.align_selection(crate::model::Align::Left, cx)))
                .on_action(cx.listener(|this, _: &AlignCenter, _, cx| this.align_selection(crate::model::Align::Center, cx)))
                .on_action(cx.listener(|this, _: &AlignRight, _, cx| this.align_selection(crate::model::Align::Right, cx)))
                .on_action(cx.listener(|this, _: &Bold, _, cx| this.bold(cx)))
                .on_action(cx.listener(|this, _: &Italic, _, cx| this.italic(cx)))
                .on_action(cx.listener(|this, _: &Underline, _, cx| this.underline(cx)))
                .on_action(cx.listener(|this, _: &Strike, _, cx| this.strike(cx)))
                .on_action(cx.listener(|this, _: &AddComment, window, cx| this.comment_at_caret(window, cx)))
                .on_action(cx.listener(|this, _: &TableInsertRowBelow, _, cx| this.table_op(TableOp::InsertRowBelow, cx)))
                .on_action(cx.listener(|this, _: &TableInsertColRight, _, cx| this.table_op(TableOp::InsertColRight, cx)))
                .on_action(cx.listener(|this, _: &TableDeleteRow, _, cx| this.table_op(TableOp::DeleteRow, cx)))
                .on_action(cx.listener(|this, _: &TableDeleteCol, _, cx| this.table_op(TableOp::DeleteCol, cx)))
                .on_action(cx.listener(|this, _: &TableMerge, _, cx| this.table_op(TableOp::Merge, cx)))
                .on_action(cx.listener(|this, _: &TableSplit, _, cx| this.table_op(TableOp::Split, cx)))
                .on_action(cx.listener(|this, _: &Heading1, _, cx| this.set_heading(Some(1), cx)))
                .on_action(cx.listener(|this, _: &Heading2, _, cx| this.set_heading(Some(2), cx)))
                .on_action(cx.listener(|this, _: &Heading3, _, cx| this.set_heading(Some(3), cx)))
                .on_action(cx.listener(|this, _: &BodyText, _, cx| this.set_heading(None, cx)))
                .on_action(cx.listener(|this, _: &TabKey, _, cx| this.tab_key(false, cx)))
                .on_action(cx.listener(|this, _: &ShiftTabKey, _, cx| this.tab_key(true, cx)))
                .on_action(cx.listener(|this, _: &SpellCheck, window, cx| crate::spell::open_dialog(this, window, cx)))
                .on_action(cx.listener(|this, _: &DismissTableMenu, _, cx| {
                    this.spell_menu = None;
                    let closed = this.table_menu.take().is_some()
                        | this.text_menu.take().is_some()
                        | this.img_menu.take().is_some()
                        | this.cell_palette.take().is_some()
                        | this.brush.take().is_some();
                    this.brush_sticky = false;
                    if this.hf_edit.is_some() {
                        this.end_hf_edit(cx);
                    }
                    if closed || this.core.cell_sel.take().is_some() {
                        cx.notify();
                    }
                }))
                .on_action(cx.listener(|this, _: &GrowFont, _, cx| this.grow_font(2., cx)))
                .on_action(cx.listener(|this, _: &ShrinkFont, _, cx| this.grow_font(-2., cx)))
                // The office menus dispatch the editor's actions.
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Bold, _, cx| this.bold(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Italic, _, cx| this.italic(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Underline, _, cx| this.underline(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Strike, _, cx| this.strike(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::SelectAll, _, cx| this.select_all(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Undo, _, cx| this.undo(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Redo, _, cx| this.redo(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Cut, _, cx| this.cut(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Copy, _, cx| this.copy(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Paste, _, cx| this.paste(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Copy, _, cx| this.copy(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Cut, _, cx| this.cut(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Paste, _, cx| this.paste(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Undo, _, cx| this.undo(cx)))
                .on_action(cx.listener(|this, _: &crate::editor::keymap::Redo, _, cx| this.redo(cx)))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
                .on_mouse_move(cx.listener(Self::on_mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .when(!self.embedded, |d| d.child(self.tab_bar(cx)))
                // The shell owns the Ribbon when the view is embedded (M3/D1).
                .when(!self.embedded, |d| d.child(ribbon::render_ribbon(self, window, cx)))
                .when_some(self.notice.clone(),|d,note| d.child(div().id("writer-notice").flex().items_center().gap(px(12.)).px(px(12.)).py(px(8.)).bg(crate::fluent::surface()).text_color(crate::fluent::text()).text_size(px(12.)).border_b_1().border_color(crate::fluent::stroke()).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).child(div().flex_1().child(note)).child(div().id("writer-notice-close").cursor_pointer().px(px(8.)).child(crate::settings::tr("关闭","Dismiss")).on_click(cx.listener(|v,_,_,cx| { v.notice=None; cx.notify(); })))))
                .when_some(self.find.clone(), |d, bar| d.child(bar))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .when(self.nav_open, |d| d.child(self.nav_pane(viewport.height.into(), cx)))
                        .child(if self.outline.open { self.outline_el(window, cx) } else { self.page_area(scale, viewport.height.into(), cx) })
                        .when(self.styles_open, |d| d.child(self.styles_pane(cx)))
                        .when(self.review_visible, |d| d.child(self.review_pane(cx))),
                )
                // The shell draws the status bar when the view is embedded.
                .when(!self.embedded, |d| d.child(self.status_bar(cx)))
                // The bars float over the page only: a dialog covers them. They come first of the
                // deferred layers, so menus, and the shell's own dialogs, are above them.
                .when(!crate::office::DocView::modal_open(self, cx), |d| d.children(self.table_bar_el(cx)).children(self.table_palette_el(cx)).children(self.image_bar_el(cx)))
                .children(self.table_menu_el(cx))
                .children(self.text_menu_el(cx))
                .children(self.image_menu_el(cx))
                .child(self.dialogs.clone())
                .children(self.spell_dialog.clone())
        })
    }
}

fn ime_state_current(core: &Core, marked: &ImeState) -> bool {
    marked.generation == core.generation
        && core.sel.anchor.block == marked.block && core.sel.head.block == marked.block
        && (marked.range.start..=marked.range.end).contains(&core.sel.anchor.offset)
        && (marked.range.start..=marked.range.end).contains(&core.sel.head.offset)
}

fn end_ime(core: &mut Core, state: &mut Option<ImeState>) {
    if state.take().is_some() { core.end_text_composition(); }
}

fn end_stale_ime(core: &mut Core, state: &mut Option<ImeState>) {
    if state.as_ref().is_some_and(|marked| !ime_state_current(core, marked)) {
        end_ime(core, state);
    }
}

fn ime_target(core: &Core, state: &Option<ImeState>, requested: Option<std::ops::Range<usize>>) -> Result<(BlockId, std::ops::Range<usize>), crate::editor::core::TrackEditError> {
    if let Some(marked) = state {
        let text = core.text_of(marked.block).ok_or(crate::editor::core::TrackEditError::Structure)?;
        if !ime_state_current(core, marked) { return Err(crate::editor::core::TrackEditError::InvalidRange); }
        if let Some(r) = requested {
            let current = crate::editor::view::to16(&text.text, marked.range.start)..crate::editor::view::to16(&text.text, marked.range.end);
            if r != current { return Err(crate::editor::core::TrackEditError::InvalidRange); }
        }
        return Ok((marked.block, marked.range.clone()));
    }
    let selection = core.sel;
    if selection.anchor.block != selection.head.block {
        return Err(crate::editor::core::TrackEditError::InvalidRange);
    }
    let id = selection.head.block;
    let text = core.text_of(id).ok_or(crate::editor::core::TrackEditError::Structure)?;
    Ok((id, requested.map(|r| crate::editor::view::from16(&text.text, r.start)..crate::editor::view::from16(&text.text, r.end))
        .unwrap_or_else(|| { let (a, b) = core.ordered(); a.offset..b.offset })))
}

fn apply_ime_update(core: &mut Core, state: &mut Option<ImeState>, requested: Option<std::ops::Range<usize>>, text: &str) -> bool {
    end_stale_ime(core, state);
    if text.is_empty() {
        return cancel_ime(core, state);
    }
    if state.is_none() && requested.is_none()
        && (core.sel.anchor.block != core.sel.head.block || core.text_of(core.sel.head.block).is_none())
    {
        core.begin_text_composition();
        let before = core.generation;
        core.insert_text(text);
        if let Some(error) = core.take_track_error() {
            core.reject_track_edit(error);
            core.end_text_composition();
            return false;
        }
        let caret = core.sel.head;
        *state = Some(ImeState { block: caret.block, range: caret.offset.saturating_sub(text.len())..caret.offset, edited: core.generation != before, generation: core.generation });
        return true;
    }
    let (block, range) = match ime_target(core, state, requested) {
        Ok(target) => target,
        Err(error) => {
            core.reject_track_edit(error);
            return false;
        }
    };
    if state.is_none() {
        core.begin_text_composition();
    }
    let before = core.generation;
    core.replace_in_block(block, range, text);
    if let Some(error) = core.take_track_error() {
        core.reject_track_edit(error);
        if state.is_none() { core.end_text_composition(); }
        return false;
    }
    let caret = core.sel.head;
    let start = caret.offset.saturating_sub(text.len());
    *state = Some(ImeState {
        block,
        range: start..caret.offset,
        edited: state.as_ref().is_some_and(|s| s.edited) || core.generation != before,
        generation: core.generation,
    });
    true
}

fn commit_ime(core: &mut Core, state: &mut Option<ImeState>, requested: Option<std::ops::Range<usize>>, text: &str) -> bool {
    end_stale_ime(core, state);
    if text.is_empty() && state.is_none() && requested.is_none() && core.sel.anchor.block != core.sel.head.block {
        let before = core.generation;
        core.delete_selection();
        return core.generation != before;
    }
    if text.is_empty() && state.is_none() {
        let (block, range) = match ime_target(core, state, requested) {
            Ok(target) => target,
            Err(error) => {
                core.reject_track_edit(error);
                return false;
            }
        };
        if range.is_empty() { return false; }
        let before = core.generation;
        core.replace_in_block(block, range, "");
        if let Some(error) = core.take_track_error() {
            core.reject_track_edit(error);
            return false;
        }
        return core.generation != before;
    }
    if !apply_ime_update(core, state, requested, text) {
        return false;
    }
    core.end_text_composition();
    *state = None;
    true
}

fn cancel_ime(core: &mut Core, state: &mut Option<ImeState>) -> bool {
    let Some(marked) = state.take() else { return false };
    let can_undo = marked.edited && ime_state_current(core, &marked);
    core.end_text_composition();
    can_undo && core.undo()
}

fn select_ime_range(core: &mut Core, marked: &ImeState, selected: Option<std::ops::Range<usize>>) -> bool {
    let Some(text) = core.text_of(marked.block) else { return false };
    if let Some(selected) = selected {
        let base = crate::editor::view::to16(&text.text, marked.range.start);
        let limit = crate::editor::view::to16(&text.text, marked.range.end).saturating_sub(base);
        if selected.start > selected.end || selected.end > limit { return false; }
        let anchor = crate::editor::view::from16(&text.text, base + selected.start);
        let head = crate::editor::view::from16(&text.text, base + selected.end);
        if anchor < marked.range.start || head > marked.range.end { return false; }
        core.sel = Selection { anchor: Pos::new(marked.block, anchor), head: Pos::new(marked.block, head) };
    } else {
        core.sel = Selection::caret(Pos::new(marked.block, marked.range.end));
    }
    true
}

fn input_text_for_range(core: &Core, block: BlockId, range16: std::ops::Range<usize>) -> Option<(String, std::ops::Range<usize>)> {
    let text = core.text_of(block)?;
    let bytes = crate::editor::view::from16(&text.text, range16.start)..crate::editor::view::from16(&text.text, range16.end);
    if bytes.start > bytes.end { return None; }
    let adjusted = crate::editor::view::to16(&text.text, bytes.start)..crate::editor::view::to16(&text.text, bytes.end);
    Some((text.text[bytes].to_string(), adjusted))
}

fn marked_range16(core: &Core, marked: &ImeState) -> Option<std::ops::Range<usize>> {
    let text = core.text_of(marked.block)?;
    Some(crate::editor::view::to16(&text.text, marked.range.start)..crate::editor::view::to16(&text.text, marked.range.end))
}

impl EntityInputHandler for WriterView {
    fn text_for_range(&mut self, range: std::ops::Range<usize>, adjusted: &mut Option<std::ops::Range<usize>>, _window: &mut Window, _cx: &mut Context<Self>) -> Option<String> {
        end_stale_ime(&mut self.core, &mut self.ime);
        if self.hf_edit.is_some() { return None; }
        let id = self.ime.as_ref().map_or(self.core.sel.head.block, |s| s.block);
        let (text, range) = input_text_for_range(&self.core, id, range)?;
        *adjusted = Some(range);
        Some(text)
    }

    fn selected_text_range(&mut self, _ignore_disabled_input: bool, _window: &mut Window, _cx: &mut Context<Self>) -> Option<UTF16Selection> {
        end_stale_ime(&mut self.core, &mut self.ime);
        if self.hf_edit.is_some() { return None; }
        let selection = self.core.sel;
        if selection.anchor.block != selection.head.block { return None; }
        let text = self.core.text_of(selection.head.block)?;
        let (start, end) = if selection.anchor.offset <= selection.head.offset {
            (selection.anchor.offset, selection.head.offset)
        } else {
            (selection.head.offset, selection.anchor.offset)
        };
        Some(UTF16Selection {
            range: crate::editor::view::to16(&text.text, start)..crate::editor::view::to16(&text.text, end),
            reversed: selection.anchor.offset > selection.head.offset,
        })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        if self.hf_edit.is_some() { return None; }
        let marked = self.ime.as_ref()?;
        if !ime_state_current(&self.core, marked) { return None; }
        marked_range16(&self.core, marked)
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        end_ime(&mut self.core, &mut self.ime);
    }

    fn replace_text_in_range(&mut self, range: Option<std::ops::Range<usize>>, text: &str, _window: &mut Window, cx: &mut Context<Self>) {
        end_stale_ime(&mut self.core, &mut self.ime);
        if self.hf_edit.is_some() {
            if self.reject_tracked_operation(crate::editor::core::TrackEditError::HeaderFooter, cx) { return; }
            self.hf_insert(text, cx);
            return;
        }
        if !text.is_empty() { self.leave_cells(); }
        let before = self.core.generation;
        let changed = if self.ime.is_some() {
            commit_ime(&mut self.core, &mut self.ime, range, text)
        } else if let Some(range) = range {
            let block = self.core.sel.head.block;
            if let Some(source) = self.core.text_of(block) {
                let bytes = crate::editor::view::from16(&source.text, range.start)..crate::editor::view::from16(&source.text, range.end);
                self.core.replace_in_block(block, bytes, text);
                self.core.generation != before
            } else {
                self.core.reject_track_edit(crate::editor::core::TrackEditError::Structure);
                false
            }
        } else {
            self.core.insert_text(text);
            self.core.generation != before
        };
        let error = self.core.take_track_error();
        if let Some(error) = error { self.core.reject_track_edit(error); }
        // 自动更正 what was just typed (its own undo step).
        if changed && error.is_none() && self.ime.is_none() && !text.is_empty() { self.autocorrect_typed(); }
        if changed || error.is_some() {
            self.changed(cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        new_text: &str,
        new_selected_range: Option<std::ops::Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        end_stale_ime(&mut self.core, &mut self.ime);
        if self.hf_edit.is_some() {
            if self.reject_tracked_operation(crate::editor::core::TrackEditError::HeaderFooter, cx) { return; }
            self.hf_insert(new_text, cx);
            return;
        }
        if !new_text.is_empty() { self.leave_cells(); }
        if apply_ime_update(&mut self.core, &mut self.ime, range, new_text) {
            if let Some(marked) = self.ime.as_ref() {
                select_ime_range(&mut self.core, marked, new_selected_range);
            }
            self.changed(cx);
        } else if let Some(error) = self.core.take_track_error() {
            self.core.reject_track_edit(error);
            self.changed(cx);
        }
    }

    fn bounds_for_range(&mut self, range_utf16: std::ops::Range<usize>, _element_bounds: Bounds<Pixels>, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        end_stale_ime(&mut self.core, &mut self.ime);
        if self.hf_edit.is_some() || range_utf16.start > range_utf16.end { return None; }
        let id = self.ime.as_ref().map_or(self.core.sel.head.block, |s| s.block);
        let text = self.core.text_of(id)?;
        let start = crate::editor::view::from16(&text.text, range_utf16.start);
        let end = crate::editor::view::from16(&text.text, range_utf16.end);
        if start > end { return None; }
        let hits = self.line_hits.borrow();
        let lines: Vec<_> = hits.iter().filter(|h| h.block == id).collect();
        // Visual lines share the wrap boundary byte: the caret is on one of the two, and
        // another empty insertion point the end of the preceding line, unless it is a
        // query at the start of live composition; a non-empty marked range starts where
        // its glyph is painted.
        let composing_at_start = self.ime.as_ref().is_some_and(|state| state.block == id && state.range.end > state.range.start && start == state.range.start);
        let contains = |h: &&render::LineHit| start >= h.start && start <= h.end;
        let hit = if start == end && !composing_at_start {
            let caret = |h: &&render::LineHit| Pos::new(id, start) == self.core.sel.head && self.caret_on((id, h.start, h.end));
            lines.iter().copied().find(caret).or_else(|| lines.iter().copied().find(contains))
        } else {
            lines.iter().copied().rfind(contains)
        }.or_else(|| lines.last().copied())?;
        if hit.down { let c = hit.caret(start.clamp(hit.start, hit.end)); return Some(Bounds::from_corners(c.origin, hit.caret(end.clamp(hit.start, hit.end)).bottom_right())) }
        let line_end = end.min(hit.end);
        let x0 = hit.bounds.left() + hit.x_at(start.clamp(hit.start, hit.end));
        let x1 = hit.bounds.left() + hit.x_at(line_end.clamp(hit.start, hit.end));
        Some(Bounds::new(point(x0, hit.bounds.top()), size((x1 - x0).max(px(0.)), hit.bounds.size.height)))
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        let pos = self.pos_at(point, window)?;
        let active = self.ime.as_ref().map_or(self.core.sel.head.block, |s| s.block);
        if pos.block != active { return None; }
        let text = self.core.text_of(pos.block)?;
        Some(crate::editor::view::to16(&text.text, pos.offset))
    }
}

/// Next grapheme boundary after `offset` (the core exports the other direction).
fn next_grapheme(text: &str, offset: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    text.grapheme_indices(true).map(|(i, g)| i + g.len()).find(|i| *i > offset).unwrap_or(text.len())
}

/// The document PureOffice would open on launch: the most recently modified
/// library entry, with its 页面设置; a blank page when the library is empty.
fn open_initial(cx: &mut Context<WriterView>) -> (Document, Option<PathBuf>, PageSetup, Option<String>) {
    let Some(mut store) = cx.try_global::<crate::shared_store::SharedStore>().cloned() else {
        return (Document::default(), None, PageSetup::default(), None);
    };
    let entries = store.list();
    for e in entries.iter().filter(|e| e.meta.folder.is_none()) {
        if let Ok(doc) = store.load_for_edit(&e.id, false) {
            return (doc, None, e.meta.page.clone(), Some(e.id.clone()));
        }
    }
    (Document::default(), None, PageSetup::default(), None)
}

fn section_page_state(doc: &Document) -> Vec<(crate::model::BlockId, PageSetup, String)> {
    let mut sections = vec![];
    doc.for_each_block(|block| {
        if let BlockKind::Section { setup, raw, .. } = &block.kind {
            sections.push((block.id, (**setup).clone(), raw.clone()));
        }
    });
    sections
}

#[cfg(test)]
mod long_tests;
#[cfg(test)]
mod flow_tests;

#[cfg(test)]
mod ime_tests {
    use super::{apply_ime_update, cancel_ime, commit_ime, end_ime, input_text_for_range, marked_range16, select_ime_range, ImeState, WriterView};
    use super::dialogs;
    use crate::editor::core::{Core, Pos, Selection};
    use crate::model::{Block, BlockId, BlockKind, Document, RichText, TextBox, TrackKind, TrackSettings};
    use crate::page::{HeaderFooter, Margins, PageSetup, mm_to_px};
    use gpui::{Bounds, EntityInputHandler, Modifiers, MouseButton, MouseDownEvent, Pixels, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, point, px, size};
    use std::ops::Range;

    struct FixtureFile(std::path::PathBuf);

    impl FixtureFile {
        fn new(bytes:&[u8])->Self {
            let root=std::env::temp_dir().join(format!("pureoffice-r0-status-{}",uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let path=root.join("r0-tokens.docx");
            std::fs::write(&path,bytes).unwrap();
            Self(path)
        }
    }

    impl Drop for FixtureFile {
        fn drop(&mut self) { if let Some(root)=self.0.parent() {let _=std::fs::remove_dir_all(root);} }
    }

    #[derive(Debug,PartialEq)]
    struct PlacementSnapshot {
        block_id:u64,
        kind:String,
        band:usize,
        slot:usize,
        y:f32,
        bottom:f32,
        details:String,
    }

    #[derive(Debug,PartialEq)]
    struct PageSnapshot {
        used:f32,
        note_title:Option<String>,
        notes:Vec<String>,
        bands:Vec<Vec<PlacementSnapshot>>,
    }

    #[derive(Debug,PartialEq)]
    struct LayoutSnapshot {
        content_w:f32,
        content_h:f32,
        fingerprint:u64,
        pages:Vec<PageSnapshot>,
        table_rows:Vec<(u64,Vec<f32>)>,
        inlines:Vec<(u64,Vec<(usize,usize,f32)>)>,
    }

    struct WriterStage {
        document:Document,
        setup:crate::page::PageSetup,
        layout:LayoutSnapshot,
        pages_stale:bool,
        page_info:(usize,usize),
    }

    fn collect_layout_kinds(blocks:&[Block],kinds:&mut std::collections::HashMap<u64,String>) {
        for block in blocks {
            let kind=if matches!(&block.kind,BlockKind::Table(_)) {"Table".into()} else {format!("{:?}",block.kind)};
            kinds.insert(block.id.0,kind);
            collect_layout_kinds(&block.children,kinds);
            if let BlockKind::Table(table)=&block.kind {
                for cell in table.rows.iter().flatten() {collect_layout_kinds(&cell.blocks,kinds);}
            }
        }
    }

    fn layout_snapshot(view:&WriterView)->LayoutSnapshot {
        let mut kinds=std::collections::HashMap::new();
        collect_layout_kinds(&view.core.doc.blocks,&mut kinds);
        let pages=view.pages.pages.iter().map(|page| PageSnapshot {
            used:page.used,
            note_title:page.note_title.map(str::to_owned),
            notes:page.notes.iter().map(|note|format!("{note:#?}")).collect(),
            bands:page.bands.iter().enumerate().map(|(band,items)| items.placements.iter().enumerate().map(|(slot,placed)| PlacementSnapshot {
                block_id:placed.id.0,
                kind:kinds.get(&placed.id.0).cloned().unwrap_or_else(||"<missing>".into()),
                band,
                slot,
                y:placed.y,
                bottom:placed.y+placed.height(),
                details:format!("{placed:#?}"),
            }).collect()).collect(),
        }).collect();
        let mut table_rows=view.pages.table_rows.iter().map(|(id,rows)|(id.0,rows.clone())).collect::<Vec<_>>();
        table_rows.sort_by_key(|(id,_)|*id);
        let mut inlines=view.pages.inlines.iter().map(|(id,lines)|(id.0,lines.iter().map(|line|(line.start,line.end,line.h)).collect())).collect::<Vec<_>>();
        inlines.sort_by_key(|(id,_)|*id);
        LayoutSnapshot {content_w:view.pages.content_w(),content_h:view.pages.content_h,fingerprint:view.pages.fingerprint,pages,table_rows,inlines}
    }

    fn writer_stage(view:&WriterView)->WriterStage {
        WriterStage {
            document:view.core.doc.clone(),
            setup:view.page_setup().clone(),
            layout:layout_snapshot(view),
            pages_stale:view.pages_stale,
            page_info:(view.current_page().max(1),view.pages.len().max(1)),
        }
    }

    fn tracked_span_count(blocks:&[Block])->usize {
        blocks.iter().map(|block| {
            let own=block.text.spans().filter(|(_,marks)|marks.tracked.is_some()).count();
            let children=tracked_span_count(&block.children);
            let cells=if let BlockKind::Table(table)=&block.kind {table.rows.iter().flatten().map(|cell|tracked_span_count(&cell.blocks)).sum()} else {0};
            own+children+cells
        }).sum()
    }

    fn layout_distribution(layout:&LayoutSnapshot)->String {
        let pages=layout.pages.iter().enumerate().map(|(page_ix,page)| {
            let bands=page.bands.iter().enumerate().map(|(band_ix,items)| {
                let blocks=items.iter().map(|item|format!("{}:{}@{:.2}..{:.2}",item.block_id,item.kind,item.y,item.bottom)).collect::<Vec<_>>().join(",");
                format!("b{band_ix}=[{blocks}]")
            }).collect::<Vec<_>>().join(" ");
            let tables=page.bands.iter().flatten().filter(|item|item.kind=="Table").map(|item|format!("{}@{:.2}..{:.2}",item.block_id,item.y,item.bottom)).collect::<Vec<_>>().join(",");
            format!("p{} {bands} tables=[{tables}]",page_ix+1)
        }).collect::<Vec<_>>().join("; ");
        format!("page_count={} [{pages}] table_rows={:?}",layout.pages.len(),layout.table_rows)
    }

    fn stable_page_info(cx:&mut gpui::VisualTestContext,view:&gpui::Entity<WriterView>)->(usize,usize) {
        cx.update(|_,app| <WriterView as crate::office::DocView>::page_info(view.read(app),app))
    }

    fn status_matches(sample:Option<&crate::office::status_test_capture::Sample>,page_info:(usize,usize))->bool {
        let suffix=format!("{}/{}",page_info.0,page_info.1);
        sample.is_some_and(|sample|sample.items.iter().any(|item|item.ends_with(&suffix)))
    }

    fn status_targets(sample:Option<&crate::office::status_test_capture::Sample>,office_id:&str,document_id:&str)->bool {
        sample.is_some_and(|sample|sample.office_id==office_id&&sample.document_id==document_id)
    }

    fn report_stage(label:&str,stage:&WriterStage,stable:Option<(usize,usize)>,status:Option<&crate::office::status_test_capture::Sample>,settled:Option<bool>) {
        let matches=status.zip(stable).is_some_and(|(sample,page_info)|status_matches(Some(sample),page_info));
        println!("OFFICE_STAGE={label} pages_stale={} cached_page_info={:?} stable_page_info={stable:?} tracked_spans={} settled={settled:?} fluent_status_seq={:?} fluent_target={:?}/{:?} fluent_items={:?} status_matches_stable={matches} {}",
            stage.pages_stale,stage.page_info,tracked_span_count(&stage.document.blocks),status.map(|sample|sample.seq),status.map(|sample|&sample.office_id),status.map(|sample|&sample.document_id),status.map(|sample|&sample.items),layout_distribution(&stage.layout));
    }

    fn settle_pending_frames(cx:&mut gpui::VisualTestContext,phase:&str)->(usize,bool) {
        let mut draws=0;
        for _ in 0..8 {
            cx.run_until_parked();
            let pending=cx.update(|window,_|window.needs_draw());
            if !pending {break;}
            cx.update(|window,app|window.draw(app).clear());
            draws+=1;
        }
        cx.run_until_parked();
        let pending=cx.update(|window,_|window.needs_draw());
        println!("OFFICE_SETTLE phase={phase} test_draws_for_pending_frames={draws} pending={pending}");
        (draws,!pending)
    }

    fn value_diff<T:std::fmt::Debug+PartialEq>(diffs:&mut Vec<String>,path:&str,before:&T,after:&T) {
        if before!=after {diffs.push(format!("{path}: initial={before:#?} final={after:#?}"));}
    }

    fn layout_differences(before:&LayoutSnapshot,after:&LayoutSnapshot)->Vec<String> {
        let mut diffs=Vec::new();
        value_diff(&mut diffs,"layout.content_w",&before.content_w,&after.content_w);
        value_diff(&mut diffs,"layout.content_h",&before.content_h,&after.content_h);
        value_diff(&mut diffs,"layout.fingerprint",&before.fingerprint,&after.fingerprint);
        value_diff(&mut diffs,"layout.page_count",&before.pages.len(),&after.pages.len());
        for page_ix in 0..before.pages.len().max(after.pages.len()) {
            let path=format!("layout.pages[{page_ix}]");
            match (before.pages.get(page_ix),after.pages.get(page_ix)) {
                (Some(a),Some(b))=>{
                    value_diff(&mut diffs,&format!("{path}.used"),&a.used,&b.used);
                    value_diff(&mut diffs,&format!("{path}.note_title"),&a.note_title,&b.note_title);
                    value_diff(&mut diffs,&format!("{path}.notes"),&a.notes,&b.notes);
                    value_diff(&mut diffs,&format!("{path}.band_count"),&a.bands.len(),&b.bands.len());
                    for band_ix in 0..a.bands.len().max(b.bands.len()) {
                        match (a.bands.get(band_ix),b.bands.get(band_ix)) {
                            (Some(a),Some(b))=>{
                                value_diff(&mut diffs,&format!("{path}.bands[{band_ix}].placement_count"),&a.len(),&b.len());
                                for placement_ix in 0..a.len().max(b.len()) {
                                    value_diff(&mut diffs,&format!("{path}.bands[{band_ix}].placements[{placement_ix}]"),&a.get(placement_ix),&b.get(placement_ix));
                                }
                            }
                            (a,b)=>value_diff(&mut diffs,&format!("{path}.bands[{band_ix}]"),&a,&b),
                        }
                    }
                }
                (a,b)=>value_diff(&mut diffs,&path,&a,&b),
            }
        }
        value_diff(&mut diffs,"layout.table_rows",&before.table_rows,&after.table_rows);
        value_diff(&mut diffs,"layout.inlines",&before.inlines,&after.inlines);
        diffs
    }

    fn debug_diff<T:std::fmt::Debug>(label:&str,before:&T,after:&T)->String {
        let before=format!("{before:#?}");
        let after=format!("{after:#?}");
        let before_lines=before.lines().collect::<Vec<_>>();
        let after_lines=after.lines().collect::<Vec<_>>();
        let first=before_lines.iter().zip(&after_lines).position(|(a,b)|a!=b).unwrap_or(before_lines.len().min(after_lines.len()));
        let start=first.saturating_sub(1);
        let end=(first+2).min(before_lines.len().max(after_lines.len()));
        let before_excerpt=before_lines.get(start..end.min(before_lines.len())).unwrap_or_default().join(" | ");
        let after_excerpt=after_lines.get(start..end.min(after_lines.len())).unwrap_or_default().join(" | ");
        format!("{label} debug_lines={} initial=[{before_excerpt}] final=[{after_excerpt}]",first+1)
    }

    fn top_level_table_cell_paragraphs(document:&Document)->(usize,Vec<usize>) {
        let tables=document.blocks.iter().filter_map(|block|if let BlockKind::Table(table)=&block.kind {Some(table)} else {None}).collect::<Vec<_>>();
        let paragraphs=tables.iter().flat_map(|table|table.rows.iter().flatten()).map(|cell|cell.blocks.len()).collect();
        (tables.len(),paragraphs)
    }

    #[gpui::test]
    fn pr18_round3_0006_zero_resets_absolute_line_spacing(cx: &mut TestAppContext) {
        let mut block = Block::text("text"); let id = block.id; block.para.absolute_line_spacing = Some(crate::model::AbsoluteLineSpacing::Exact(480));
        let view = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![block], ..Default::default() }, None, Default::default(), window, cx));
        view.update(cx, |view, window, cx| {
            view.core.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 4) };
            view.apply_dialog_result(&crate::writer::dialogs::DialogResult::Paragraph(crate::writer::dialogs::ParaResult { line_spacing: Some(0.), ..Default::default() }), window, cx);
            assert!(view.core.doc.blocks[0].para.absolute_line_spacing.is_none());
        }).unwrap();
    }

    #[test]
    fn page_info_change_detection_includes_current_and_total() {
        assert!(super::page_info_changed((1,2),(2,2)));
        assert!(super::page_info_changed((1,2),(1,3)));
        assert!(!super::page_info_changed((1,2),(1,2)));
    }

    fn tracked_core(value: &str) -> (Core, BlockId) {
        let block = Block::text(value);
        let id = block.id;
        let core = Core::new(Document {
            blocks: vec![block],
            tracking: TrackSettings { enabled: true, author: "Local Author".into() },
            ..Default::default()
        });
        (core, id)
    }

    #[gpui::test]
    fn pr25_055b81c4_0003_replace_all_cannot_leave_partial_edits_clean(cx: &mut TestAppContext) {
        for pending in [true, false] {
            let mut core = Core::new(Document { blocks: ["FindToken", "FindToken", "last"].into_iter().map(Block::text).collect(), tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
            if pending { core.move_block(core.doc.blocks[0].id, core.doc.blocks[2].id, true); }
            core.doc.tracking.enabled = false;
            let view = cx.add_window(|window, cx| WriterView::build(core.doc, None, Default::default(), window, cx));
            view.update(cx, |view, _, cx| {
                view.rescan("FindToken", true, cx);
                let before = view.core.doc.clone(); view.dirty_flag.set(false);
                let changed = view.replace_all("Replaced"); view.changed(cx);
                assert!(view.core.doc == before || view.dirty_flag.get(), "partial replacement left the document clean");
                if pending { assert!(!changed); assert_eq!(view.core.doc, before); assert!(!view.dirty_flag.get()); assert!(!view.core.undo()); }
                else { assert!(changed); assert!(view.dirty_flag.get()); assert!(view.core.undo()); assert_eq!(view.core.doc, before); }
            }).unwrap();
        }
    }

    #[gpui::test]
    fn writer_indent_adds_undo_only_for_effective_edits(cx: &mut TestAppContext) {
        let parent = Block::text("parent");
        let child = Block::text("child");
        let child_id = child.id;
        let view = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![parent, child], ..Default::default() }, None, Default::default(), window, cx));
        view.update(cx, |view, _, cx| {
            view.core.select_block(child_id);
            let before = view.core.doc.clone();
            view.indent(false, cx);
            assert_ne!(view.core.doc, before);
            assert!(view.core.undo());
            assert_eq!(view.core.doc, before);
            assert!(!view.core.undo());
        }).unwrap();

        let cell = Block::text("cell");
        let table = crate::model::Table { column_grid: None, column_revisions: vec![None],
            col_widths: vec![120.], col_aligns: vec![None], header_rows: 0, header_col: false,
            row_revisions: vec![None],
            rows: vec![vec![crate::model::TableCell { blocks: vec![cell], bg: None, border: None, valign: None, colspan: 1, rowspan: 1, vertical: false }]],
        };
        let table = Block::new(BlockKind::Table(table), RichText::default());
        let table_id = table.id;
        let mut seed = Core::new(Document {
            blocks: vec![Block::text("parent"), table],
            tracking: TrackSettings { enabled: true, author: "Ada".into() },
            ..Default::default()
        });
        seed.table_insert(table_id, true, 1);
        seed.set_tracking(false, "Ada");
        assert!(seed.table(table_id).unwrap().has_column_revisions());
        let view = cx.add_window(|window, cx| WriterView::build(seed.doc, None, Default::default(), window, cx));
        view.update(cx, |view, _, cx| {
            view.core.select_block(table_id);
            let before = view.core.doc.clone();
            view.indent(false, cx);
            assert_eq!(view.core.doc, before);
            assert!(!view.core.undo());
        }).unwrap();
    }

    fn assert_page_outputs(view: &WriterView, expected: &PageSetup) {
        assert_eq!(view.page_setup(), expected);
        assert!((view.pages.content_w() - expected.content_w()).abs() < 0.01);
        let (w, h) = expected.size_px();
        let pdf = super::pdf::to_pdf_doc(view).expect("PDF export");
        assert!((pdf.w - w * 0.75).abs() < 0.01);
        assert!((pdf.h - h * 0.75).abs() < 0.01);
        let pdf_has_text = |needle: &str| pdf.pages.iter().flat_map(|page| page.items.iter()).any(|item| match item {
            pureoffice_core::pdf::Item::Text { spans, .. } => spans.iter().any(|span| span.text.contains(needle)),
            pureoffice_core::pdf::Item::TextRow { groups, .. } => groups.iter().any(|(spans, _)| spans.iter().any(|span| span.text.contains(needle))),
            _ => false,
        });
        let total = pdf.pages.len();
        let header = expected.header.render(1, total);
        if !header.is_empty() { assert!(pdf_has_text(&header)); }
        let footer = expected.footer.render(1, total);
        if !footer.is_empty() { assert!(pdf_has_text(&footer)); }

        let docx = crate::docx::export(&view.core.doc, &crate::docx::Options { page: Some(view.page_setup()), ..Default::default() });
        let package = pureoffice_opc::Package::read(&docx.bytes).unwrap();
        let body = package.text("word/document.xml").unwrap();
        assert_eq!(body.contains("w:orient=\"landscape\""), !expected.portrait);
        if !expected.header.text.is_empty() {
            assert!(package.text("word/header1.xml").unwrap().contains(&expected.header.text));
        }
        if !expected.footer.text.is_empty() {
            assert!(package.text("word/footer1.xml").unwrap().contains(&expected.footer.text));
        }
        let recovery = pureoffice_core::recovery::writer_snapshot(&view.core.doc, view.page_setup(), None).unwrap();
        assert_eq!(pureoffice_core::recovery::read_writer(&recovery).unwrap().page, *expected);
    }

    fn textbox_selection_and_caret(view: &gpui::Entity<WriterView>, cx: &mut VisualTestContext) -> (Range<usize>, Bounds<Pixels>) {
        cx.update(|window, app| view.update(app, |view, cx| {
            let field = view.dialogs.read(cx).field(super::dialogs::FieldSlot::Comment).clone();
            field.update(cx, |field, cx| {
                let range = field.selected_text_range(false, window, cx).unwrap().range;
                let caret = field.bounds_for_range(range.end..range.end, Bounds::default(), window, cx).unwrap();
                (range, caret)
            })
        }))
    }

    fn textbox_range_bounds(view: &gpui::Entity<WriterView>, cx: &mut VisualTestContext, range: Range<usize>) -> Bounds<Pixels> {
        cx.update(|window, app| view.update(app, |view, cx| {
            let field = view.dialogs.read(cx).field(super::dialogs::FieldSlot::Comment).clone();
            field.update(cx, |field, cx| field.bounds_for_range(range, Bounds::default(), window, cx).unwrap())
        }))
    }

    fn draw_scroll_field(cx: &mut VisualTestContext) {
        for _ in 0..2 { cx.update(|window, app| { let _ = window.render_offscreen(app); }); }
    }

    fn precise_page_setup() -> PageSetup {
        let mut setup = PageSetup::default();
        setup.margins = Margins { top: 120., bottom: 83.75, left: 91.25, right: 107.5, header: 52.125, footer: 61.375 };
        setup.header = HeaderFooter { text: "Header with page number".into(), page_number: true, align: "legacy-header-align".into(), ..Default::default() };
        setup.footer = HeaderFooter { text: " \t ".into(), page_number: false, align: "legacy-footer-align".into(), ..Default::default() };
        setup
    }

    fn prepare_page_setup_test(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(crate::app::bind_keys);
    }

    fn set_page_setup_test_state(view: &mut WriterView, custom: Option<(f32, f32)>) {
        let doc = view.core.doc.clone();
        let mut setup = view.page_setup().clone();
        setup.custom_paper_mm = custom;
        view.core = Core::with_page_state(doc, setup);
    }

    fn open_page_setup_dialog(view: &gpui::Entity<WriterView>, cx: &mut VisualTestContext) {
        cx.update(|window, app| view.update(app, |view, cx| crate::writer::ribbon::ribbon().run("rb-page-setup", view, window, cx)));
        draw_scroll_field(cx);
    }

    fn click_dialog_control(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector} bounds"));
        cx.simulate_mouse_move(bounds.center(), None, Modifiers::default());
        cx.simulate_click(bounds.center(), Modifiers::default());
        draw_scroll_field(cx);
    }

    fn scroll_page_setup_to_control(cx: &mut VisualTestContext, selector: &'static str) {
        let viewport = cx.debug_bounds("dlg-card-wrap").unwrap();
        let modal = cx.debug_bounds("dlg-modal").unwrap();
        let position = point(modal.center().x, viewport.center().y);
        for _ in 0..8 {
            if cx.debug_bounds(selector).is_some() { return; }
            cx.simulate_mouse_move(position, None, Modifiers::default());
            cx.simulate_event(gpui::ScrollWheelEvent { position, delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-200.))), ..Default::default() });
            draw_scroll_field(cx);
        }
        assert!(cx.debug_bounds(selector).is_some(), "scrolling Page Setup must reveal {selector}");
    }

    fn assert_page_setup_unchanged(
        view: &gpui::Entity<WriterView>,
        cx: &mut VisualTestContext,
        expected_doc: &Document,
        expected_setup: &PageSetup,
        expected_custom: Option<(f32, f32)>,
        expected_generation: u64,
    ) {
        view.update(cx, |view, _| {
            assert_eq!(&view.core.doc, expected_doc);
            assert_eq!(view.page_setup(), expected_setup);
            assert_eq!(view.core.page_state().custom_paper_mm(), expected_custom);
            assert_eq!(view.core.generation, expected_generation);
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
        });
    }

    #[::core::prelude::v1::test]
    fn writer_ime_preedit_commit_cancel_and_utf16_ranges() {
        let (mut core, id) = tracked_core("A🙂Z");
        core.sel = Selection { anchor: Pos::new(id, 1), head: Pos::new(id, 5) };
        let mut marked = None;
        assert!(apply_ime_update(&mut core, &mut marked, Some(1..3), "临"));
        assert_eq!(core.text_of(id).unwrap().text, "A🙂临Z");
        let first = marked.as_ref().unwrap();
        assert_eq!(marked_range16(&core, first), Some(3..4));
        assert_eq!(input_text_for_range(&core, id, 1..3), Some(("🙂".into(), 1..3)));
        assert!(select_ime_range(&mut core, first, Some(0..1)));
        assert_eq!(core.sel, Selection { anchor: Pos::new(id, first.range.start), head: Pos::new(id, first.range.end) });

        let before_mismatch = core.doc.clone();
        assert!(!apply_ime_update(&mut core, &mut marked, Some(1..3), "錯"));
        assert_eq!(core.doc, before_mismatch);
        assert_eq!(core.take_track_error(), Some(crate::editor::core::TrackEditError::InvalidRange));
        let first = marked.as_ref().unwrap();
        let selection_before_invalid = core.sel;
        assert!(!select_ime_range(&mut core, first, Some(0..2)));
        assert_eq!(core.sel, selection_before_invalid);

        let (mut edge_core, edge_id) = tracked_core("A");
        edge_core.sel = Selection::caret(Pos::new(edge_id, 1));
        let mut edge_marked = None;
        assert!(apply_ime_update(&mut edge_core, &mut edge_marked, Some(1..1), "x"));
        let before_mismatch = edge_core.doc.clone();
        assert!(!apply_ime_update(&mut edge_core, &mut edge_marked, Some(1..99), "y"));
        assert_eq!(edge_core.doc, before_mismatch);
        assert_eq!(edge_core.take_track_error(), Some(crate::editor::core::TrackEditError::InvalidRange));

        assert!(apply_ime_update(&mut core, &mut marked, Some(3..4), "語"));
        assert_eq!(core.text_of(id).unwrap().text, "A🙂語Z");
        assert!(commit_ime(&mut core, &mut marked, Some(3..4), "國"));
        assert!(marked.is_none());
        assert_eq!(core.text_of(id).unwrap().text, "A🙂國Z");
        let revisions: Vec<_> = core.text_of(id).unwrap().spans().filter_map(|(_, m)| m.tracked.clone()).collect();
        assert_eq!(revisions.iter().filter(|t| t.kind == TrackKind::Del).count(), 1);
        assert_eq!(revisions.iter().filter(|t| t.kind == TrackKind::Ins).count(), 1);
        assert!(core.undo());
        let text = core.text_of(id).unwrap();
        assert_eq!(text.text, "A🙂Z");
        assert!(text.spans().all(|(_, m)| m.tracked.is_none()));

        let (mut core, id) = tracked_core("中文");
        core.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, "中文".len()) };
        let mut marked = None;
        assert!(apply_ime_update(&mut core, &mut marked, Some(0..2), "新"));
        assert_eq!(core.text_of(id).unwrap().text, "中文新");
        assert!(cancel_ime(&mut core, &mut marked));
        assert!(marked.is_none());
        let text = core.text_of(id).unwrap();
        assert_eq!(text.text, "中文");
        assert!(text.spans().all(|(_, m)| m.tracked.is_none()));

        let (mut core, id) = tracked_core("a\u{301}b");
        core.sel = Selection::caret(Pos::new(id, 1));
        let before = core.doc.clone();
        let mut marked = None;
        assert!(!apply_ime_update(&mut core, &mut marked, Some(1..1), "x"));
        assert_eq!(core.doc, before);
        assert!(marked.is_none());
        assert_eq!(core.take_track_error(), Some(crate::editor::core::TrackEditError::InvalidRange));

        let (mut core, id) = tracked_core("x");
        core.sel = Selection::caret(Pos::new(id, 1));
        let mut marked = None;
        assert!(apply_ime_update(&mut core, &mut marked, Some(1..1), "🙂"));
        end_ime(&mut core, &mut marked);
        assert!(marked.is_none());
        assert_eq!(core.text_of(id).unwrap().text, "x🙂");

        let (mut core, id) = tracked_core("A");
        core.sel = Selection::caret(Pos::new(id, 1));
        let mut marked = None;
        assert!(apply_ime_update(&mut core, &mut marked, Some(1..1), "x"));
        core.sel = Selection::caret(Pos::new(id, 0));
        core.insert_text("Z");
        assert!(!cancel_ime(&mut core, &mut marked));
        assert_eq!(core.text_of(id).unwrap().text, "ZAx");

        let (mut core, id) = tracked_core("A");
        core.sel = Selection::caret(Pos::new(id, 1));
        let mut marked = None;
        assert!(apply_ime_update(&mut core, &mut marked, Some(1..1), "x"));
        assert!(core.undo());
        assert!(apply_ime_update(&mut core, &mut marked, Some(1..1), "y"));
        assert_eq!(core.text_of(id).unwrap().text, "Ay");
    }

    #[gpui::test]
    fn writer_ime_hit_testing_uses_visual_line_and_active_block(cx:&mut TestAppContext) {
        let wrapped=Block::text(&"wrap ".repeat(120));
        let other=Block::text("other paragraph");
        let wrapped_id=wrapped.id;
        let other_id=other.id;
        let doc=Document {blocks:vec![wrapped,other],..Default::default()};
        let (view,cx)=cx.add_window_view(move |window,cx|WriterView::build(doc,None,Default::default(),window,cx));
        cx.simulate_resize(size(px(600.),px(600.)));
        cx.update(|window,app|window.draw(app).clear());
        cx.update(|window,app|view.update(app,|view,cx|{
            let (start,first_top,second_top,active_point,foreign_point)={
                let hits=view.line_hits.borrow();
                let lines:Vec<_>=hits.iter().filter(|h|h.block==wrapped_id).cloned().collect();
                let ix=(0..lines.len().saturating_sub(1)).find(|&i|lines[i].end==lines[i+1].start).expect("wrapped text must share a byte offset at a visual line break");
                let second=lines[ix+1].clone();
                let other=hits.iter().find(|h|h.block==other_id).cloned().expect("other paragraph must be painted");
                (second.start,lines[ix].bounds.top(),second.bounds.top(),point(second.bounds.left()+px(2.),second.bounds.top()+px(2.)),point(other.bounds.left()+px(2.),other.bounds.top()+px(2.)))
            };
            view.core.sel=Selection::caret(Pos::new(wrapped_id,start));
            let empty=EntityInputHandler::bounds_for_range(view,start..start,Bounds::default(),window,cx).unwrap();
            assert_eq!(empty.top(),second_top,"the caret at a wrap boundary is where the next line begins");
            view.line_end=Some(view.core.sel.head);
            let at_end=EntityInputHandler::bounds_for_range(view,start..start,Bounds::default(),window,cx).unwrap();
            assert_eq!(at_end.top(),first_top,"but for one that went to the end of its line");
            view.line_end=None;
            let bounds=EntityInputHandler::bounds_for_range(view,start..(start+1),Bounds::default(),window,cx).unwrap();
            assert_eq!(bounds.top(),second_top,"a marked range starting at a wrap boundary must anchor to the next visual line");
            view.ime=Some(ImeState {block:wrapped_id,range:start..(start+1),edited:false,generation:view.core.generation});
            let composing=EntityInputHandler::bounds_for_range(view,start..start,Bounds::default(),window,cx).unwrap();
            assert_eq!(composing.top(),second_top,"a zero-length query at the start of live composition stays on the composition line");
            assert!(EntityInputHandler::character_index_for_point(view,active_point,window,cx).is_some(),"a point in the active paragraph must still resolve");
            assert_eq!(EntityInputHandler::character_index_for_point(view,foreign_point,window,cx),None,"a point in another paragraph has no index in the active input block");
        }));
    }

    #[gpui::test]
    fn writer_table_cell_gap_matches_gpui_shaped_lines(cx:&mut TestAppContext) {
        let tracked=|kind:Option<crate::model::TrackKind>|{let mut text=RichText::default();let marks=kind.map(|kind|crate::model::Tracked {kind,id:"cell-gap".into(),author:"Writer test".into(),date:"2026-03-04T05:06:07Z".into()});text.push("A\nZ",crate::model::Marks {tracked:marks,..Default::default()});text.push(" END",Default::default());Block::new(BlockKind::Text,text)};
        let blocks=vec![tracked(None),tracked(Some(crate::model::TrackKind::Ins)),tracked(Some(crate::model::TrackKind::Del)),Block::text(&"wrap ".repeat(120)),Block::text("")];let ids=blocks.iter().map(|block|block.id).collect::<Vec<_>>();
        let rows:Vec<_>=blocks.into_iter().map(|block|vec![crate::model::TableCell {blocks:vec![block],bg:None,border:None,valign:None,colspan:1,rowspan:1,vertical:false}]).collect();
        let table=Block::new(BlockKind::Table(crate::model::Table { column_grid: None, column_revisions: vec![None; 1],col_widths:vec![100.],col_aligns:vec![None],header_rows:0,header_col:false,row_revisions:vec![None;rows.len()],rows}),RichText::default());let table_id=table.id;let doc=Document {blocks:vec![table],..Default::default()};
        let view=cx.add_window(|window,cx|WriterView::build(doc,None,Default::default(),window,cx));
        view.update(cx,|view,window,_|{view.repaginate(window);let table=view.core.doc.blocks.iter().find(|block|block.id==table_id).unwrap();let BlockKind::Table(table)=&table.kind else {unreachable!()};let mut tracked_heights=vec![];
            for (row,id) in ids.iter().enumerate() {let block=&table.rows[row][0].blocks[0];let lines=&view.pages.inlines[id];match row {0..=2=>assert_eq!(lines.len(),2),3=>assert!(lines.len()>1),_=>assert_eq!(lines.len(),1)};let children=super::layout::cell_rich_child_count(block,Some(lines));assert_eq!(children,lines.len());let style=super::layout::run_style(&block.kind,0);let expected=4.+lines.iter().map(|line|line.h_or(style.line)).sum::<f32>()+super::layout::CELL_RICH_GAP*children.saturating_sub(1) as f32;let height=view.pages.table_rows[&table_id][row];assert!((height-expected).abs()<0.01,"row {row} has {height}px, expected {expected}px");assert!(height+0.01>=expected);if row<3 {tracked_heights.push(height);} }
            assert!((tracked_heights[0]-tracked_heights[1]).abs()<0.01);assert!((tracked_heights[1]-tracked_heights[2]).abs()<0.01);
        }).unwrap();
    }

    #[gpui::test]
    fn writer_entity_input_handler_preserves_plain_replace_and_ime_semantics(cx: &mut TestAppContext) {
        let first = Block::text("ab");
        let second = Block::text("cd");
        let first_id = first.id;
        let second_id = second.id;
        let cross = cx.add_window(|window, cx| {
            let mut view = WriterView::build(Document { blocks: vec![first, second], ..Default::default() }, None, Default::default(), window, cx);
            view.core.sel = Selection { anchor: Pos::new(first_id, 1), head: Pos::new(second_id, 1) };
            view
        });
        cross.update(cx, |view, window, cx| {
            EntityInputHandler::replace_text_in_range(view, None, "X", window, cx);
            assert_eq!(view.core.doc.blocks.iter().map(|b| b.text.plain_text()).collect::<Vec<_>>().join(""), "aXd");
        }).unwrap();

        let atomic = Block::new(BlockKind::PageBreak, RichText::default());
        let atomic_id = atomic.id;
        let atomic_view = cx.add_window(|window, cx| {
            let mut view = WriterView::build(Document { blocks: vec![atomic], ..Default::default() }, None, Default::default(), window, cx);
            view.core.sel = Selection::caret(Pos::new(atomic_id, 0));
            view
        });
        atomic_view.update(cx, |view, window, cx| {
            EntityInputHandler::replace_text_in_range(view, None, "X", window, cx);
            assert!(view.core.doc.blocks.iter().any(|b| b.id != atomic_id && b.text.plain_text() == "X"));
        }).unwrap();

        let empty = Block::text("");
        let empty_id = empty.id;
        let typing = cx.add_window(|window, cx| {
            let mut view = WriterView::build(Document { blocks: vec![empty], ..Default::default() }, None, Default::default(), window, cx);
            view.core.sel = Selection::caret(Pos::new(empty_id, 0));
            view
        });
        typing.update(cx, |view, window, cx| {
            EntityInputHandler::replace_text_in_range(view, None, "a", window, cx);
            EntityInputHandler::replace_text_in_range(view, None, "b", window, cx);
            assert_eq!(view.core.text_of(empty_id).unwrap().text, "ab");
            assert!(view.core.undo());
            assert_eq!(view.core.text_of(empty_id).unwrap().text, "");
        }).unwrap();

        let block = Block::text("A🙂Z");
        let id = block.id;
        let tracked = cx.add_window(|window, cx| {
            let mut view = WriterView::build(Document {
                blocks: vec![block],
                tracking: TrackSettings { enabled: true, author: "Local Author".into() },
                ..Default::default()
            }, None, Default::default(), window, cx);
            view.core.sel = Selection { anchor: Pos::new(id, 1), head: Pos::new(id, 5) };
            view
        });
        tracked.update(cx, |view, window, cx| {
            EntityInputHandler::replace_and_mark_text_in_range(view, Some(1..3), "拼", None, window, cx);
            let text = view.core.text_of(id).unwrap().text.clone();
            assert_eq!(text, "A🙂拼Z");
            assert_eq!(EntityInputHandler::marked_text_range(view, window, cx), Some(3..4));
            EntityInputHandler::replace_and_mark_text_in_range(view, Some(1..3), "錯", None, window, cx);
            assert_eq!(view.core.text_of(id).unwrap().text, text);
            EntityInputHandler::unmark_text(view, window, cx);
            assert_eq!(view.core.text_of(id).unwrap().text, text);
            assert_eq!(EntityInputHandler::marked_text_range(view, window, cx), None);

            EntityInputHandler::replace_and_mark_text_in_range(view, Some(3..4), "X", None, window, cx);
            view.core.sel = Selection::caret(Pos::new(id, 0));
            view.core.insert_text("Q");
            let before_cancel = view.core.text_of(id).unwrap().text.clone();
            EntityInputHandler::replace_and_mark_text_in_range(view, None, "", None, window, cx);
            assert_eq!(view.core.text_of(id).unwrap().text, before_cancel);
            assert_eq!(EntityInputHandler::marked_text_range(view, window, cx), None);

            EntityInputHandler::replace_and_mark_text_in_range(view, Some(1..1), "U", None, window, cx);
            assert!(EntityInputHandler::marked_text_range(view, window, cx).is_some());
            view.dirty_flag.set(false);
            view.core.reject_track_edit(crate::editor::core::TrackEditError::ParagraphBoundary);
            assert!(view.core.undo());
            assert_eq!(EntityInputHandler::marked_text_range(view, window, cx), None);
            view.changed(cx);
            assert!(view.dirty_flag.get());
            EntityInputHandler::replace_text_in_range(view, None, "N", window, cx);
            assert!(view.core.text_of(id).unwrap().text.contains('N'));
            assert_eq!(EntityInputHandler::marked_text_range(view, window, cx), None);
        }).unwrap();
    }

    #[gpui::test]
    fn writer_refused_tracked_row_delete_preserves_typing(cx: &mut TestAppContext) {
        for (rows, header_rows) in [(1, 0), (2, 1)] {
            let rows: Vec<_> = (0..rows).map(|_| vec![crate::model::TableCell {
                blocks: vec![Block::text("cell")], ..crate::model::TableCell::empty()
            }]).collect();
            let cell_id = rows[0][0].blocks[0].id;
            let table = Block::new(BlockKind::Table(crate::model::Table {
                column_grid: None, column_revisions: vec![None],
                col_widths: vec![100.], col_aligns: vec![], header_rows, header_col: false,
                row_revisions: vec![None; rows.len()], rows,
            }), RichText::default());
            let doc = Document {
                blocks: vec![table], tracking: TrackSettings { enabled: true, author: "Ada".into() },
                ..Default::default()
            };
            let view = cx.add_window(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
            view.update(cx, |view, window, cx| {
                let caret = Selection::caret(Pos::new(cell_id, 4));
                view.core.sel = caret;
                let before = view.core.doc.clone();
                view.table_op(super::TableOp::DeleteRow, cx);
                if header_rows == 0 {
                    // Its only row is the table.
                    assert!(view.notice.is_none() && view.core.has_tracked() && view.core.undo());
                    return assert_eq!(view.core.doc, before);
                }
                assert_eq!(view.core.doc, before);
                assert!(view.notice.is_some());
                EntityInputHandler::replace_text_in_range(view, None, "!", window, cx);
                assert_eq!(view.core.text_of(cell_id).unwrap().text, "cell!", "row deletion refusal blocked typing");
                assert!(view.core.cell_sel.is_none());
            }).unwrap();
        }
    }

    #[gpui::test]
    fn writer_entity_input_handler_tracks_text_after_table_click_and_end(cx: &mut TestAppContext) {
        let cell = Block::text("CELL baseline");
        let cell_id = cell.id;
        let body = Block::text("TRACKING BASELINE");
        let body_id = body.id;
        let second_cell = Block::text("other");
        let table = crate::model::Table { column_grid: None, column_revisions: vec![None; 2],
            col_widths: vec![50., 50.],
            col_aligns: vec![None, None],
            header_rows: 0,
            header_col: false,
            row_revisions: vec![None],
            rows: vec![vec![
                crate::model::TableCell { blocks: vec![cell], bg: None, border: None, valign: None, colspan: 1, rowspan: 1, vertical: false },
                crate::model::TableCell { blocks: vec![second_cell], bg: None, border: None, valign: None, colspan: 1, rowspan: 1, vertical: false },
            ]],
        };
        let table = Block::new(BlockKind::Table(table), RichText::default());
        let table_id = table.id;
        let author = "审阅者<&>\"🙂";
        let mut core = Core::new(Document {
            blocks: vec![body, table],
            tracking: TrackSettings { enabled: true, author: author.into() },
            ..Default::default()
        });
        for inserted in ["1", "2", "3", "4", "5"] {
            core.sel = Selection::caret(Pos::new(body_id, core.len_of(body_id)));
            core.insert_text(inserted);
            core.break_coalescing();
        }
        // Keystrokes that continue one author's insertion are one revision.
        let body_text = core.text_of(body_id).unwrap();
        assert_eq!(body_text.spans().filter(|(_, marks)| marks.tracked.is_some()).map(|(r, _)| &body_text.text[r]).collect::<Vec<_>>(), ["12345"]);
        let doc = core.doc;
        let view = cx.add_window(|window, cx| {
            WriterView::build(doc, None, Default::default(), window, cx)
        });
        view.update(cx, |view, window, cx| {
            view.cell_hits.borrow_mut().push(super::render::CellHit {
                table: table_id, row: 0, col: 0,
                bounds: Bounds::new(point(px(10.), px(10.)), size(px(120.), px(30.))), last_col: false,
            });
            let click = MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(30.), px(20.)),
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            };
            view.on_mouse_down(&click, window, cx);
            assert!(view.focus.is_focused(window));
            // Nothing is painted yet: the end of the cell.
            assert_eq!(view.core.sel, Selection::caret(Pos::new(cell_id, "CELL baseline".len())));
            assert!(view.core.cell_sel.is_none());
            view.core.sel = Selection::caret(Pos::new(cell_id, 0));

            view.repaginate(window);
            view.line_edge(true, false, cx);
            assert_eq!(view.core.sel.head, Pos::new(cell_id, "CELL baseline".len()));
            assert!(view.core.cell_sel.is_none());

            EntityInputHandler::replace_text_in_range(view, None, "🙂", window, cx);
            let text = view.core.text_of(cell_id).unwrap();
            assert_eq!(text.text, "CELL baseline🙂");
            assert!(text.spans().any(|(_, marks)| marks.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins && t.author == author)));

            view.core.select_cells(super::CellSel { table: table_id, anchor: (0, 0), head: (0, 1), kind: super::CellSelKind::Range });
            // It goes to the caret, in the first of the cells.
            EntityInputHandler::replace_text_in_range(view, None, "!", window, cx);
            assert_eq!(view.core.text_of(cell_id).unwrap().text, "!CELL baseline🙂");
            assert!(view.notice.is_none() && view.core.cell_sel.is_none());
        }).unwrap();
    }

    #[gpui::test]
    fn writer_platform_input_handler_tracks_cell_text_after_click_and_end(cx: &mut TestAppContext) {
        let cell = Block::text("CELL baseline");
        let cell_id = cell.id;
        let body = Block::text("TRACKING BASELINE");
        let body_id = body.id;
        let second_cell = Block::text("other");
        let table = crate::model::Table { column_grid: None, column_revisions: vec![None; 2],
            col_widths: vec![50., 50.],
            col_aligns: vec![None, None],
            header_rows: 0,
            header_col: false,
            row_revisions: vec![None],
            rows: vec![vec![
                crate::model::TableCell { blocks: vec![cell], bg: None, border: None, valign: None, colspan: 1, rowspan: 1, vertical: false },
                crate::model::TableCell { blocks: vec![second_cell], bg: None, border: None, valign: None, colspan: 1, rowspan: 1, vertical: false },
            ]],
        };
        let table = Block::new(BlockKind::Table(table), RichText::default());
        let table_id = table.id;
        let author = "审阅者<&>\"🙂";
        let mut core = Core::new(Document {
            blocks: vec![body, table],
            tracking: TrackSettings { enabled: true, author: author.into() },
            ..Default::default()
        });
        for inserted in ["1", "2", "3", "4", "5"] {
            core.sel = Selection::caret(Pos::new(body_id, core.len_of(body_id)));
            core.insert_text(inserted);
            core.break_coalescing();
        }
        let doc = core.doc;
        cx.update(super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.update(|window, app| window.draw(app).clear());

        let cell_bounds = view.update(cx, |view, _| {
            view.cell_hits.borrow().iter().find(|hit| hit.table == table_id && hit.row == 0 && hit.col == 0).unwrap().bounds
        });
        let cell_center = point(cell_bounds.left() + cell_bounds.size.width / 2., cell_bounds.top() + cell_bounds.size.height / 2.);
        cx.simulate_click(cell_center, Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("end");
        cx.update(|window, app| window.draw(app).clear());
        cx.update(|window, app| {
            let view = view.read(app);
            assert!(view.focus.is_focused(window));
            assert_eq!(view.core.sel.head, Pos::new(cell_id, "CELL baseline".len()));
            assert!(view.core.cell_sel.is_none());
        });

        cx.simulate_input("a");
        view.update(cx, |view, _| assert_eq!(view.core.text_of(cell_id).unwrap().text, "CELL baselinea"));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("🙂");
        view.update(cx, |view, _| {
            let text = view.core.text_of(cell_id).unwrap();
            assert_eq!(text.text, "CELL baselinea🙂");
            assert_eq!(text.spans().filter(|(_, marks)| marks.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins && t.author == author)).map(|(r, _)| &text.text[r]).collect::<Vec<_>>(), ["a🙂"]);
        });
    }

    fn click_ribbon_control(cx: &mut gpui::VisualTestContext, id: &'static str) {
        let bounds = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing Ribbon control bounds for {id}"));
        cx.simulate_click(point(bounds.left() + bounds.size.width / 2., bounds.top() + bounds.size.height / 2.), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
    }

    #[cfg(feature = "devtools")]
    fn click_find_control(cx: &mut gpui::VisualTestContext, id: &'static str) {
        let bounds = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing FindBar control bounds for {id}"));
        cx.simulate_click(point(bounds.left() + bounds.size.width / 2., bounds.top() + bounds.size.height / 2.), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
    }

    fn assert_review_undo_redo(cx: &mut gpui::VisualTestContext, view: &gpui::Entity<WriterView>, before: &Document, before_text: &str, id: crate::model::BlockId, control: &'static str, selection: bool, dispatch_action: bool) {
        let start = before_text.rfind(" OK").unwrap();
        let end = before_text.len();
        view.update(cx, |view, _| {
            view.core = Core::new(before.clone());
            view.core.sel = if selection { Selection { anchor: Pos::new(id, start), head: Pos::new(id, end) } } else { Selection::caret(Pos::new(id, start)) };
            view.dirty_flag.set(false);
        });
        cx.update(|window, app| {
            view.update(app, |view, _| view.focus.focus(window));
            window.draw(app).clear();
        });
        click_ribbon_control(cx, control);
        let after = view.update(cx, |view, _| {
            assert_ne!(view.core.doc, *before);
            assert!(view.dirty_flag.get());
            view.core.doc.clone()
        });
        cx.update(|window, app| assert!(view.read(app).focus.is_focused(window)));

        if dispatch_action { cx.dispatch_action(crate::editor::keymap::Undo); } else { cx.simulate_keystrokes("cmd-z"); }
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, *before);
            assert!(view.dirty_flag.get());
        });
        if dispatch_action { cx.dispatch_action(crate::editor::keymap::Redo); } else { cx.simulate_keystrokes("cmd-shift-z"); }
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, after);
            assert!(view.dirty_flag.get());
        });
    }

    #[gpui::test]
    fn writer_review_reject_undo_redo_dispatches_after_navigation(cx: &mut TestAppContext) {
        let cell = Block::text("中文 baseline");
        let id = cell.id;
        let table = crate::model::Table { column_grid: None, column_revisions: vec![None; 1],
            col_widths: vec![120.], col_aligns: vec![None], header_rows: 0, header_col: false,
            row_revisions: vec![None],
            rows: vec![vec![crate::model::TableCell { blocks: vec![cell], bg: None, border: None, valign: None, colspan: 1, rowspan: 1, vertical: false }]],
        };
        let table = Block::new(BlockKind::Table(table), RichText::default());
        let table_id = table.id;
        let author = "审阅者<&>\"🙂";
        let mut seed = Core::new(Document {
            blocks: vec![table],
            tracking: TrackSettings { enabled: true, author: author.into() },
            ..Default::default()
        });
        let deletion = seed.text_of(id).unwrap().text.find("baseline").unwrap();
        seed.sel = Selection { anchor: Pos::new(id, deletion), head: Pos::new(id, deletion + 1) };
        seed.delete_selection();
        seed.break_coalescing();
        // Seven separate revisions: one 审阅者 each, or the keystrokes (and
        // the " OK" typed below) would continue one revision.
        for (i, inserted) in ["甲", "乙", "丙", "丁", "戊", "己", "庚"].into_iter().enumerate() {
            seed.doc.tracking.author = format!("{author}{i}");
            let end = seed.len_of(id);
            seed.sel = Selection::caret(Pos::new(id, end));
            seed.insert_text(inserted);
            seed.break_coalescing();
        }
        seed.doc.tracking.author = author.into();
        let cell_end_before_input = seed.len_of(id);
        let doc = seed.doc;
        cx.update(super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = WriterView::build(doc, None, Default::default(), window, cx);
            view.embedded = false;
            view.ribbon.tab = 4;
            view
        });
        cx.simulate_resize(size(px(2200.), px(1000.)));
        cx.update(|window, app| window.draw(app).clear());
        let cell_bounds = view.update(cx, |view, _| view.cell_hits.borrow().iter().find(|hit| hit.table == table_id && hit.row == 0 && hit.col == 0).unwrap().bounds);
        cx.simulate_click(point(cell_bounds.left() + cell_bounds.size.width / 2., cell_bounds.top() + cell_bounds.size.height / 2.), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
        cx.update(|window, app| {
            let view = view.read(app);
            assert!(view.focus.is_focused(window));
            assert_eq!(view.core.cell_of(view.core.sel.head.block), Some((table_id, 0, 0)));
            assert!(view.core.sel.is_collapsed() && view.core.cell_sel.is_none());
        });
        cx.simulate_keystrokes("end");
        cx.update(|window, app| window.draw(app).clear());
        cx.update(|_window, app| {
            let view = view.read(app);
            assert_eq!(view.core.sel.head, Pos::new(id, cell_end_before_input));
            assert!(view.core.cell_sel.is_none());
        });
        cx.update(|window, app| {
            view.update(app, |view, cx| {
                EntityInputHandler::replace_text_in_range(view, None, " OK", window, cx);
                view.core.break_coalescing();
                view.core.sel = Selection::caret(Pos::new(id, 0));
            });
            window.draw(app).clear();
        });
        let before_text = view.update(cx, |view, _| view.core.text_of(id).unwrap().text.clone());
        let before_review = view.update(cx, |view, _| {
            assert_eq!(view.core.text_of(id).unwrap().spans().filter(|(_, marks)| marks.tracked.is_some()).count(), 9);
            view.core.doc.clone()
        });

        click_ribbon_control(cx, "rb-rv-tnext");
        assert_eq!(view.update(cx, |view, _| view.core.sel.head), Pos::new(id, before_text.find("baseline").unwrap()));
        cx.update(|window, app| assert!(view.read(app).focus.is_focused(window)));
        click_ribbon_control(cx, "rb-rv-tprev");
        let ok_start = before_text.rfind(" OK").unwrap();
        assert_eq!(view.update(cx, |view, _| view.core.sel.head), Pos::new(id, ok_start));
        cx.update(|window, app| assert!(view.read(app).focus.is_focused(window)));

        view.update(cx, |view, _| view.dirty_flag.set(false));
        click_ribbon_control(cx, "rb-rv-rej");
        let after_review = view.update(cx, |view, _| view.core.doc.clone());
        assert!(!view.update(cx, |view, _| view.core.text_of(id).unwrap().text.contains(" OK")));
        assert!(view.update(cx, |view, _| view.dirty_flag.get()));
        cx.update(|window, app| assert!(view.read(app).focus.is_focused(window)));

        cx.simulate_keystrokes("cmd-z");
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, before_review);
            assert!(view.dirty_flag.get());
        });
        cx.simulate_keystrokes("cmd-shift-z");
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, after_review);
            assert!(view.dirty_flag.get());
        });
        cx.dispatch_action(crate::editor::keymap::Undo);
        view.update(cx, |view, _| assert_eq!(view.core.doc, before_review));
        cx.dispatch_action(crate::editor::keymap::Redo);
        view.update(cx, |view, _| assert_eq!(view.core.doc, after_review));

        for (ix, (control, selection)) in [
            ("rb-rv-acc", false), ("rb-rv-rej", false),
            ("rb-rv-accall", false), ("rb-rv-rejall", false),
            ("rb-rv-accsel", true), ("rb-rv-rejsel", true),
        ].into_iter().enumerate() {
            assert_review_undo_redo(cx, &view, &before_review, &before_text, id, control, selection, ix % 2 == 0);
        }
    }

    #[cfg(feature = "devtools")]
    #[gpui::test]
    fn writer_review_undo_redo_dispatches_through_office_window(cx: &mut TestAppContext) {
        let cell = Block::text("中文 baseline");
        let id = cell.id;
        let table = crate::model::Table { column_grid: None, column_revisions: vec![None; 1],
            col_widths: vec![120.], col_aligns: vec![None], header_rows: 0, header_col: false,
            row_revisions: vec![None],
            rows: vec![vec![crate::model::TableCell { blocks: vec![cell], bg: None, border: None, valign: None, colspan: 1, rowspan: 1, vertical: false }]],
        };
        let table = Block::new(BlockKind::Table(table), RichText::default());
        let table_id = table.id;
        let author = "审阅者<&>\"🙂";
        let mut seed = Core::new(Document {
            blocks: vec![table],
            tracking: TrackSettings { enabled: true, author: author.into() },
            ..Default::default()
        });
        let deletion = seed.text_of(id).unwrap().text.find("baseline").unwrap();
        seed.sel = Selection { anchor: Pos::new(id, deletion), head: Pos::new(id, deletion + 1) };
        seed.delete_selection();
        seed.break_coalescing();
        // Seven separate revisions: one 审阅者 each, or the keystrokes (and
        // the " OK" typed below) would continue one revision.
        for (i, inserted) in ["甲", "乙", "丙", "丁", "戊", "己", "庚"].into_iter().enumerate() {
            seed.doc.tracking.author = format!("{author}{i}");
            let end = seed.len_of(id);
            seed.sel = Selection::caret(Pos::new(id, end));
            seed.insert_text(inserted);
            seed.break_coalescing();
        }
        seed.doc.tracking.author = author.into();
        let doc = seed.doc;

        cx.update(super::bind_keys);
        let (office, cx) = cx.add_window_view(crate::office::OfficeWindow::new);
        cx.update(|window, app| {
            office.update(app, |office, cx| office.new_doc(window, cx));
            window.draw(app).clear();
        });
        let view = cx.update(|_, app| office.read(app).writer_view().unwrap());
        cx.simulate_resize(size(px(2200.), px(1000.)));
        cx.update(|window, app| {
            view.update(app, |view, _| {
                view.core = Core::new(doc);
                view.pages_stale = true;
                view.ribbon.tab = 4;
            });
            window.draw(app).clear();
        });
        let cell_bounds = view.update(cx, |view, _| view.cell_hits.borrow().iter().find(|hit| hit.table == table_id && hit.row == 0 && hit.col == 0).unwrap().bounds);
        cx.simulate_click(point(cell_bounds.left() + cell_bounds.size.width / 2., cell_bounds.top() + cell_bounds.size.height / 2.), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("end");
        cx.update(|window, app| window.draw(app).clear());
        cx.update(|window, app| {
            let view = view.read(app);
            assert!(view.focus.is_focused(window));
            assert_eq!(view.core.sel.head, Pos::new(id, view.core.text_of(id).unwrap().text.len()));
            assert!(view.core.cell_sel.is_none());
        });
        cx.update(|window, app| {
            view.update(app, |view, cx| {
                EntityInputHandler::replace_text_in_range(view, None, " OK", window, cx);
                view.core.break_coalescing();
                view.core.sel = Selection::caret(Pos::new(id, 0));
            });
            window.draw(app).clear();
        });
        let before_text = view.update(cx, |view, _| view.core.text_of(id).unwrap().text.clone());
        let before = view.update(cx, |view, _| {
            assert_eq!(view.core.text_of(id).unwrap().spans().filter(|(_, marks)| marks.tracked.is_some()).count(), 9);
            view.dirty_flag.set(false);
            view.core.doc.clone()
        });

        click_ribbon_control(cx, "rb-rv-tnext");
        assert_eq!(view.update(cx, |view, _| view.core.sel.head), Pos::new(id, before_text.find("baseline").unwrap()));
        let focus_after_next = cx.update(|window, app| view.read(app).focus.is_focused(window));
        click_ribbon_control(cx, "rb-rv-tprev");
        assert_eq!(view.update(cx, |view, _| view.core.sel.head), Pos::new(id, before_text.rfind(" OK").unwrap()));
        let focus_after_prev = cx.update(|window, app| view.read(app).focus.is_focused(window));

        click_ribbon_control(cx, "rb-rv-rej");
        let focus_after_review = cx.update(|window, app| view.read(app).focus.is_focused(window));
        let after = view.update(cx, |view, _| {
            assert!(view.dirty_flag.get());
            view.core.doc.clone()
        });
        cx.simulate_keystrokes("cmd-z");
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, before);
            assert!(view.dirty_flag.get());
        });
        assert!(focus_after_next && focus_after_prev && focus_after_review);
        cx.simulate_keystrokes("cmd-shift-z");
        view.update(cx, |view, _| assert_eq!(view.core.doc, after));
        cx.dispatch_action(crate::editor::keymap::Undo);
        view.update(cx, |view, _| assert_eq!(view.core.doc, before));
        cx.dispatch_action(crate::editor::keymap::Redo);
        view.update(cx, |view, _| assert_eq!(view.core.doc, after));
    }

    #[cfg(feature = "devtools")]
    #[gpui::test]
    fn writer_find_replace_field_click_routes_unicode_to_field_without_document_edit(cx: &mut TestAppContext) {
        let body = Block::text("FindToken and FindToken");
        let id = body.id;
        let mut seed = Core::new(Document {
            blocks: vec![body],
            tracking: TrackSettings { enabled: true, author: "审阅者<&>\"🙂".into() },
            ..Default::default()
        });
        let deleted = seed.text_of(id).unwrap().text.find("and").unwrap();
        seed.sel = Selection { anchor: Pos::new(id, deleted), head: Pos::new(id, deleted + 1) };
        seed.delete_selection();
        seed.break_coalescing();
        // Eight separate revisions (one 审阅者 each) after the deletion.
        for (i, inserted) in ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛"].into_iter().enumerate() {
            seed.doc.tracking.author = format!("审阅者{i}");
            let end = seed.len_of(id);
            seed.sel = Selection::caret(Pos::new(id, end));
            seed.insert_text(inserted);
            seed.break_coalescing();
        }
        seed.doc.tracking.author = "审阅者<&>\"🙂".into();
        let tracked = seed.text_of(id).unwrap().spans().filter(|(_, marks)| marks.tracked.is_some()).count();
        assert_eq!(tracked, 9);
        seed.dirty = false;
        let before = seed.doc.clone();
        let generation = seed.generation;
        let history_reference = seed.clone();

        cx.update(crate::office::bind_keys);
        cx.update(super::bind_keys);
        let (office, cx) = cx.add_window_view(crate::office::OfficeWindow::new);
        cx.update(|window, app| {
            office.update(app, |office, cx| office.new_doc(window, cx));
            window.draw(app).clear();
        });
        let view = cx.update(|_, app| office.read(app).writer_view().unwrap());
        cx.simulate_resize(size(px(2200.), px(1000.)));
        cx.update(|window, app| {
            view.update(app, |view, _| {
                view.core = seed;
                view.dirty_flag.set(false);
                view.pages_stale = true;
            });
            window.draw(app).clear();
        });

        cx.simulate_keystrokes("cmd-f");
        cx.update(|window, app| window.draw(app).clear());
        let bar = cx.update(|_, app| view.read(app).find.clone().unwrap());
        cx.simulate_input("FindToken");
        cx.update(|window, app| window.draw(app).clear());
        let (query, matches) = cx.update(|_, app| {
            let bar = bar.read(app);
            (bar.find.read(app).text.clone(), bar.matches)
        });
        assert_eq!(query, "FindToken");
        assert_eq!(matches, Some((1, 2)));

        click_find_control(cx, "find-toggle");
        assert!(cx.update(|_, app| bar.read(app).replace_open));
        click_find_control(cx, "find-replace-field");
        cx.simulate_input("替换🙂");
        cx.update(|window, app| window.draw(app).clear());

        let (query, replacement, document, core_dirty, generation_after, dirty_flag) = cx.update(|_, app| {
            let (query, replacement) = {
                let bar = bar.read(app);
                (bar.find.read(app).text.clone(), bar.replace.read(app).text.clone())
            };
            view.update(app, |view, _| (
                query,
                replacement,
                view.core.doc.clone(),
                view.core.dirty,
                view.core.generation,
                view.dirty_flag.get(),
            ))
        });
        assert_eq!(document, before);
        assert_eq!(query, "FindToken");
        assert_eq!(replacement, "替换🙂");
        assert!(!core_dirty);
        assert_eq!(generation_after, generation);
        assert!(!dirty_flag);

        let mut expected_history = history_reference;
        let mut actual_history = view.update(cx, |view, _| view.core.clone());
        let mut expected_undos = Vec::new();
        let mut actual_undos = Vec::new();
        while expected_history.undo() { expected_undos.push(expected_history.doc.clone()); }
        while actual_history.undo() { actual_undos.push(actual_history.doc.clone()); }
        assert!(!expected_undos.is_empty());
        assert_eq!(actual_undos, expected_undos);

        let selection_before_replace = view.update(cx, |view, _| view.core.sel);
        click_find_control(cx, "find-replace-all");
        let (after_replace, selection_after_replace, revision_count) = view.update(cx, |view, _| (
            view.core.doc.clone(),
            view.core.sel,
            view.core.doc.blocks[0].text.spans().filter(|(_, marks)| marks.tracked.is_some()).count(),
        ));
        let matches_after_replace = cx.update(|_, app| bar.read(app).matches);
        assert_ne!(after_replace, before);
        assert_eq!(matches_after_replace, Some((0, 0)));
        assert_eq!(revision_count, 13);

        cx.simulate_keystrokes("cmd-z");
        let (after_undo, selection_after_undo) = view.update(cx, |view, _| (view.core.doc.clone(), view.core.sel));
        let matches_after_undo = cx.update(|_, app| bar.read(app).matches);
        assert_eq!(after_undo, before);
        assert_eq!(selection_after_undo, selection_before_replace);
        assert_eq!(matches_after_undo, Some((1, 2)));
        assert_eq!(cx.update(|_, app| bar.read(app).find.read(app).text.clone()), "FindToken");

        cx.simulate_keystrokes("cmd-shift-z");
        let (after_redo, selection_after_redo) = view.update(cx, |view, _| (view.core.doc.clone(), view.core.sel));
        let matches_after_redo = cx.update(|_, app| bar.read(app).matches);
        assert_eq!(after_redo, after_replace);
        assert_eq!(selection_after_redo, selection_after_replace);
        assert_eq!(matches_after_redo, Some((0, 0)));
        assert_eq!(cx.update(|_, app| bar.read(app).find.read(app).text.clone()), "FindToken");

        view.update(cx, |view, cx| view.review_all(true, cx));
        assert_eq!(cx.update(|_, app| bar.read(app).matches), Some((0, 0)));
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(view.update(cx, |view, _| view.core.doc.clone()), after_redo);
        assert_eq!(cx.update(|_, app| bar.read(app).matches), Some((0, 0)));
        view.update(cx, |view, cx| view.review_all(false, cx));
        assert_eq!(cx.update(|_, app| bar.read(app).matches), Some((1, 2)));
    }

    #[gpui::test]
    fn writer_page_dialog_ribbon_live_header_and_body_share_history(cx: &mut TestAppContext) {
        let body = Block::text("");
        let id = body.id;
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = WriterView::build(Document { blocks: vec![body], ..Default::default() }, None, PageSetup::default(), window, cx);
            view.core.sel = Selection::caret(Pos::new(id, 0));
            view
        });
        cx.update(|window, app| {
            view.update(app, |view, cx| {
                let initial = view.core.page_state().clone();
                view.insert_text("A", cx);
                let mut setup = view.page_setup().clone();
                setup.margins.left += 5.;
                setup.header.text = "Dialog".into();
                view.apply_dialog_result(&dialogs::DialogResult::PageSetup { setup, custom_paper_mm: None }, window, cx);
                let after_page_setup = view.core.page_state().clone();

                let mut hf = view.page_setup().clone();
                hf.footer.text = "Footer".into();
                view.apply_dialog_result(&dialogs::DialogResult::HeaderFooter(dialogs::HeaderFooterResult { setup: hf }), window, cx);
                let after_header_footer = view.core.page_state().clone();
                view.toggle_orientation(cx);
                let after_orientation = view.core.page_state().clone();
                view.toggle_page_number(cx);
                let after_page_number = view.core.page_state().clone();

                view.core.dirty = false;
                view.start_hf_edit(0, false, cx);
                view.insert_text(" Live", cx);
                assert!(view.core.dirty);
                view.end_hf_edit(cx);
                let after_live_header = view.core.page_state().clone();
                view.core.dirty = false;
                view.start_hf_edit(0, true, cx);
                view.insert_text("X", cx);
                assert!(view.core.dirty);
                view.end_hf_edit(cx);
                let after_live_footer_insert = view.core.page_state().clone();
                view.core.dirty = false;
                view.start_hf_edit(0, true, cx);
                view.backspace(cx);
                assert!(view.core.dirty);
                view.end_hf_edit(cx);
                let after_live_footer_delete = view.core.page_state().clone();
                view.insert_text("C", cx);
                assert_eq!(view.core.text_of(id).unwrap().text, "AC");
                assert_eq!(view.page_setup().header.text, "Dialog Live");
                assert_eq!(view.page_setup().footer.text, "Footer");
                assert!(!view.page_setup().portrait);
                assert!(!view.page_setup().footer.page_number);
                let final_setup = view.page_setup().clone();
                view.repaginate(window);
                assert!((view.pages.content_w() - final_setup.content_w()).abs() < 0.01);
                assert_page_outputs(view, &final_setup);

                view.undo(cx);
                assert_eq!(view.core.text_of(id).unwrap().text, "A");
                view.undo(cx);
                assert_eq!(view.core.page_state(), &after_live_footer_insert);
                assert_eq!(view.page_setup().footer.text, "FooterX");
                view.undo(cx);
                assert_eq!(view.core.page_state(), &after_live_header);
                assert_eq!(view.page_setup().footer.text, "Footer");
                view.undo(cx);
                assert_eq!(view.core.page_state(), &after_page_number);
                assert_eq!(view.page_setup().header.text, "Dialog");
                view.undo(cx);
                assert_eq!(view.core.page_state(), &after_orientation);
                assert!(view.page_setup().footer.page_number);
                view.repaginate(window);
                assert_page_outputs(view, after_orientation.setup());
                view.undo(cx);
                assert_eq!(view.core.page_state(), &after_header_footer);
                view.undo(cx);
                assert_eq!(view.core.page_state(), &after_page_setup);
                view.undo(cx);
                assert_eq!(view.core.page_state(), &initial);
                assert_eq!(view.core.text_of(id).unwrap().text, "A");
                view.undo(cx);
                assert_eq!(view.core.text_of(id).unwrap().text, "");
                view.repaginate(window);
                assert_page_outputs(view, initial.setup());

                view.redo(cx);
                assert_eq!(view.core.text_of(id).unwrap().text, "A");
                view.redo(cx);
                assert_eq!(view.core.page_state(), &after_page_setup);
                view.redo(cx);
                assert_eq!(view.core.page_state(), &after_header_footer);
                view.redo(cx);
                assert_eq!(view.core.page_state(), &after_orientation);
                view.redo(cx);
                assert_eq!(view.core.page_state(), &after_page_number);
                view.redo(cx);
                assert_eq!(view.core.page_state(), &after_live_header);
                view.redo(cx);
                assert_eq!(view.core.page_state(), &after_live_footer_insert);
                view.redo(cx);
                assert_eq!(view.core.page_state(), &after_live_footer_delete);
                view.redo(cx);
                assert_eq!(view.page_setup().header.text, "Dialog Live");
                assert_eq!(view.page_setup().footer.text, "Footer");
                view.redo(cx);
                assert_eq!(view.core.text_of(id).unwrap().text, "AC");
                view.repaginate(window);
                assert!((view.pages.content_w() - final_setup.content_w()).abs() < 0.01);
                assert_page_outputs(view, &final_setup);
            });
        });
    }

    #[gpui::test]
    fn writer_page_setup_noops_escape_and_invalid_section_do_not_edit(cx: &mut TestAppContext) {
        cx.update(dialogs::bind_keys);
        let section = Block::new(BlockKind::Section {
            setup: Box::new(PageSetup::default()),
            raw: "raw section properties".into(), source_hf_refs: None,
        }, RichText::default());
        let section_id = section.id;
        let body = Block::text("");
        let body_id = body.id;
        let mut global_setup = PageSetup::default();
        global_setup.margins.top = 0.;
        global_setup.margins.bottom = 0.;
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(
            Document { blocks: vec![section, body], ..Default::default() }, None, global_setup.clone(), window, cx,
        ));
        cx.update(|window, app| view.update(app, |view, cx| {
            view.open_page_setup(window, cx);
            assert!(view.dialogs.read(cx).active.is_some());
        }));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("escape");
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |view, cx| {
            assert!(view.dialogs.read(cx).active.is_none());
            assert!(!view.core.undo());
            assert!(!view.dirty_flag.get());
            assert_eq!(view.core.page_state().setup(), &global_setup);
            assert_eq!(view.core.section_setup(section_id), Some(PageSetup::default()));
            assert!(matches!(&view.core.block(section_id).unwrap().kind, BlockKind::Section { raw, .. } if raw == "raw section properties"));
            assert!(view.sect_edit.is_none());
        });

        cx.update(|window, app| view.update(app, |view, cx| {
            view.open_section_setup(body_id, window, cx);
            assert!(view.sect_edit.is_none());
            assert!(view.dialogs.read(cx).active.is_none());
            view.open_section_setup(section_id, window, cx);
            assert_eq!(view.sect_edit, Some(section_id));
            assert!(view.dialogs.read(cx).active.is_some());
            assert!(matches!(view.dialogs.read(cx).active.as_ref(), Some(dialogs::Dialog::PageSetup(p)) if p.custom_mm.is_none()));
        }));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("escape");
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |view, cx| {
            assert!(view.sect_edit.is_none());
            assert!(view.dialogs.read(cx).active.is_none());
            assert!(!view.core.undo());
            assert!(!view.dirty_flag.get());
            assert_eq!(view.core.section_setup(section_id), Some(PageSetup::default()));
        });

        cx.update(|window, app| view.update(app, |view, cx| {
            let setup = view.page_setup().clone();
            view.apply_dialog_result(&dialogs::DialogResult::PageSetup { setup, custom_paper_mm: None }, window, cx);
            view.start_hf_edit(0, false, cx);
            view.backspace(cx);
            view.end_hf_edit(cx);
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
            assert!(!view.core.undo());

            let global = view.core.page_state().clone();
            let mut section_setup = PageSetup::default();
            section_setup.portrait = false;
            section_setup.margins.left += 4.;
            section_setup.custom_paper_mm = Some((221., 301.));
            view.sect_edit = Some(section_id);
            view.apply_dialog_result(&dialogs::DialogResult::PageSetup {
                setup: section_setup.clone(), custom_paper_mm: Some((221., 301.)),
            }, window, cx);
            assert_eq!(view.core.page_state(), &global);
            assert_eq!(view.core.section_setup(section_id), Some(section_setup.clone()));
            assert!(matches!(&view.core.block(section_id).unwrap().kind, BlockKind::Section { raw, .. } if raw.is_empty()));
            assert!(view.core.undo());
            assert_eq!(view.core.page_state(), &global);
            assert_eq!(view.core.section_setup(section_id), Some(PageSetup::default()));
            assert!(matches!(&view.core.block(section_id).unwrap().kind, BlockKind::Section { raw, .. } if raw == "raw section properties"));
            assert!(view.core.redo());
            assert_eq!(view.core.section_setup(section_id), Some(section_setup.clone()));
            assert!(view.core.undo());
            assert_eq!(view.core.section_setup(section_id), Some(PageSetup::default()));
            assert!(!view.core.undo());

            view.toggle_orientation(cx);
            assert!(!view.page_setup().portrait);
            assert_eq!(view.page_setup().margins.top, 0.);
            assert_eq!(view.page_setup().margins.bottom, 0.);
            view.core.undo();
            assert_eq!(view.page_setup(), &global_setup);
            assert!(!view.core.undo());
        }));
    }

    #[gpui::test]
    fn writer_page_dialog_roundtrips_and_preserves_redo(cx: &mut TestAppContext) {
        cx.update(dialogs::bind_keys);
        let body = Block::text("");
        let body_id = body.id;
        let mut imported_setup = PageSetup::default();
        imported_setup.margins.top = 95.12345;
        imported_setup.margins.bottom = 96.7777;
        imported_setup.margins.left = 90.1234;
        imported_setup.margins.right = 91.9876;
        imported_setup.margins.header = 30.5432;
        imported_setup.margins.footer = 45.6789;
        imported_setup.header.text = "Imported header".into();
        imported_setup.header.align.clear();
        let custom = (211.234, 298.765);
        imported_setup.custom_paper_mm = Some(custom);
        let initial = imported_setup.clone();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = WriterView::build(Document { blocks: vec![body], ..Default::default() }, None, imported_setup, window, cx);
            view.core = Core::with_page_state(view.core.doc.clone(), initial.clone());
            view.core.sel = Selection::caret(Pos::new(body_id, 0));
            view.core.insert_text("A");
            assert!(view.core.undo());
            view.core.dirty = false;
            view.dirty_flag.set(false);
            view
        });
        cx.simulate_resize(size(px(2200.), px(1000.)));
        cx.update(|window, app| window.draw(app).clear());
        let verify_redo = |view: &mut WriterView| {
            assert_eq!(view.core.page_state().setup(), &initial);
            assert_eq!(view.core.page_state().custom_paper_mm(), Some(custom));
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
            assert!(view.core.redo(), "no-op dialog must preserve the existing redo");
            assert_eq!(view.core.text_of(body_id).unwrap().text, "A");
            assert!(view.core.undo());
            assert_eq!(view.core.text_of(body_id).unwrap().text, "");
            view.core.dirty = false;
            view.dirty_flag.set(false);
        };

        cx.update(|window, app| view.update(app, |view, cx| view.open_page_setup(window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("escape");
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |view, _| verify_redo(view));

        cx.update(|window, app| view.update(app, |view, cx| view.open_page_setup(window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("enter");
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |view, cx| {
            assert!(view.dialogs.read(cx).active.is_none());
            verify_redo(view);
        });

        cx.update(|window, app| view.update(app, |view, cx| view.open_header_footer(window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.update(|window, app| view.update(app, |view, cx| view.dialogs.update(cx, |d, cx| d.cancel(window, cx))));
        view.update(cx, |view, cx| {
            assert!(view.dialogs.read(cx).active.is_none());
            verify_redo(view);
        });

        cx.update(|window, app| view.update(app, |view, cx| view.open_header_footer(window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("enter");
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |view, cx| {
            assert!(view.dialogs.read(cx).active.is_none());
            verify_redo(view);
        });
    }

    #[gpui::test]
    fn writer_imported_non_integral_page_setup_confirm_is_noop(cx: &mut TestAppContext) {
        cx.update(dialogs::bind_keys);
        let mut setup = PageSetup::default();
        setup.margins.top = 95.12345;
        setup.margins.bottom = 96.7777;
        setup.margins.left = 90.1234;
        setup.margins.right = 91.9876;
        let imported_doc = Document { blocks: vec![Block::text("")], ..Default::default() };
        let imported_bytes = crate::docx::export(&imported_doc, &crate::docx::Options { page: Some(&setup), ..Default::default() }).bytes;
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let imported_path = std::env::temp_dir().join(format!("pureoffice-writer-nonintegral-margin-{}-{nonce}.docx", std::process::id()));
        std::fs::write(&imported_path, imported_bytes).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::from_open(
            &crate::office::DocOpen::File(imported_path.clone()), window, cx,
        ));
        std::fs::remove_file(&imported_path).unwrap();
        let (body_id, initial) = view.update(cx, |view, _| {
            let initial = view.page_setup().clone();
            assert_ne!(initial.margins.top.fract(), 0.);
            assert_ne!(initial.margins.bottom.fract(), 0.);
            assert_ne!(initial.margins.left.fract(), 0.);
            (view.core.doc.blocks[0].id, initial)
        });
        view.update(cx, |view, _| {
            view.core.sel = Selection::caret(Pos::new(body_id, 0));
            view.core.insert_text("A");
            assert!(view.core.undo());
            view.core.dirty = false;
            view.dirty_flag.set(false);
        });
        cx.simulate_resize(size(px(2200.), px(1000.)));
        cx.update(|window, app| window.draw(app).clear());

        cx.update(|window, app| view.update(app, |view, cx| view.open_page_setup(window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("enter");
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |view, cx| {
            assert!(view.dialogs.read(cx).active.is_none());
            assert_eq!(view.page_setup(), &initial);
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
            assert!(view.core.redo());
            assert_eq!(view.core.text_of(body_id).unwrap().text, "A");
            assert!(view.core.undo());
            assert_eq!(view.core.text_of(body_id).unwrap().text, "");
            view.core.dirty = false;
            view.dirty_flag.set(false);
        });
    }

    #[gpui::test]
    fn writer_formal_xml_default_page_setup_enter_preserves_state_and_redo(cx: &mut TestAppContext) {
        cx.update(dialogs::bind_keys);
        let fixture_bytes = include_bytes!("../../crates/core/tests/fixtures/writer-formal-page-setup.xml");
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let fixture_path = std::env::temp_dir().join(format!("pureoffice-writer-formal-page-setup-{}-{nonce}.xml", std::process::id()));
        std::fs::write(&fixture_path, fixture_bytes).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::from_open(
            &crate::office::DocOpen::File(fixture_path.clone()), window, cx,
        ));
        std::fs::remove_file(&fixture_path).unwrap();
        let (initial_doc, initial_page, redo_doc) = view.update(cx, |view, _| {
            let body_id = view.core.doc.blocks.iter().find_map(|block| {
                view.core.text_of(block.id)
                    .filter(|text| text.text.contains("BACKGROUND PR8 FORMAL DOC"))
                    .map(|_| block.id)
            }).expect("original FormalFixture.xml body must be loaded");
            let initial_doc = view.core.doc.clone();
            let initial_page = view.core.page_state().clone();
            assert_eq!(view.page_setup().paper, crate::page::Paper::A4);
            assert!(view.page_setup().portrait);
            assert_eq!(view.page_setup().margins.left, 120.);
            assert_eq!(view.page_setup().margins.right, 120.);
            assert_eq!(initial_page.custom_paper_mm(), None);
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());

            let offset = view.core.text_of(body_id).unwrap().text.len();
            view.core.sel = Selection::caret(Pos::new(body_id, offset));
            view.core.insert_text("redo marker");
            let redo_doc = view.core.doc.clone();
            assert!(view.core.undo());
            assert_eq!(view.core.doc, initial_doc);
            view.core.dirty = false;
            view.dirty_flag.set(false);
            (initial_doc, initial_page, redo_doc)
        });
        cx.simulate_resize(size(px(2200.), px(1000.)));
        cx.update(|window, app| window.draw(app).clear());

        cx.update(|window, app| view.update(app, |view, cx| view.open_page_setup(window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("enter");
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |view, cx| {
            assert!(view.dialogs.read(cx).active.is_none());
            assert_eq!(view.core.doc, initial_doc);
            assert_eq!(view.core.page_state(), &initial_page);
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
            assert!(view.core.redo(), "unmodified PageSetup confirmation must preserve the redo entry");
            assert_eq!(view.core.doc, redo_doc);
            assert!(view.core.undo());
            assert_eq!(view.core.doc, initial_doc);
        });
    }

    fn assert_imported_zero_margin_page_setup_noop(cx: &mut TestAppContext, setup: PageSetup, name: &str) {
        let imported_doc = Document { blocks: vec![Block::text("zero margin body")], ..Default::default() };
        let imported_bytes = crate::docx::export(&imported_doc, &crate::docx::Options { page: Some(&setup), ..Default::default() }).bytes;
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let imported_path = std::env::temp_dir().join(format!("pureoffice-writer-zero-margin-{}-{name}-{nonce}.docx", std::process::id()));
        std::fs::write(&imported_path, imported_bytes).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::from_open(
            &crate::office::DocOpen::File(imported_path.clone()), window, cx,
        ));
        std::fs::remove_file(&imported_path).unwrap();
        let (body_id, initial_doc, initial_page, redo_doc) = view.update(cx, |view, _| {
            let body_id = view.core.doc.blocks[0].id;
            let initial_doc = view.core.doc.clone();
            let initial_page = view.core.page_state().clone();
            assert_eq!(view.page_setup().margins.top, setup.margins.top);
            assert_eq!(view.page_setup().margins.bottom, setup.margins.bottom);
            assert_eq!(view.page_setup().margins.left, setup.margins.left);
            assert_eq!(view.page_setup().margins.right, setup.margins.right);
            assert_eq!(view.page_setup().margins.header, setup.margins.header);
            assert_eq!(view.page_setup().margins.footer, setup.margins.footer);
            assert_eq!(view.page_setup().margins.top, 0.);
            assert_eq!(view.page_setup().margins.bottom, 0.);
            assert!(view.page_setup().content_w() > 0.);
            assert!(view.page_setup().content_h() > 0.);
            assert!(view.page_setup().margins.header > 0.);
            assert!(view.page_setup().margins.footer > 0.);
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());

            let offset = view.core.text_of(body_id).unwrap().text.len();
            view.core.sel = Selection::caret(Pos::new(body_id, offset));
            view.core.insert_text("redo marker");
            let redo_doc = view.core.doc.clone();
            assert!(view.core.undo());
            assert_eq!(view.core.doc, initial_doc);
            view.core.dirty = false;
            view.dirty_flag.set(false);
            (body_id, initial_doc, initial_page, redo_doc)
        });
        cx.simulate_resize(size(px(2200.), px(1000.)));
        cx.update(|window, app| window.draw(app).clear());

        cx.update(|window, app| view.update(app, |view, cx| view.open_page_setup(window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("enter");
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |view, cx| {
            assert!(view.dialogs.read(cx).active.is_none());
            assert_eq!(view.core.doc, initial_doc);
            assert_eq!(view.core.page_state(), &initial_page);
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
            assert!(view.core.redo(), "unmodified zero-margin confirmation must preserve redo");
            assert_eq!(view.core.doc, redo_doc);
            assert!(view.core.undo());
            assert_eq!(view.core.doc, initial_doc);
            assert_eq!(view.core.text_of(body_id).unwrap().text, "zero margin body");
        });
    }

    #[gpui::test]
    fn writer_zero_margin_page_setup_enter_preserves_imported_state_and_redo(cx: &mut TestAppContext) {
        cx.update(dialogs::bind_keys);
        let mut setup = PageSetup::default();
        setup.margins.top = 0.;
        setup.margins.bottom = 0.;
        setup.margins.header = 48.;
        setup.margins.footer = 72.;
        assert_imported_zero_margin_page_setup_noop(cx, setup, "vertical");
    }

    #[gpui::test]
    fn writer_all_zero_body_margins_page_setup_enter_preserves_imported_state_and_redo(cx: &mut TestAppContext) {
        cx.update(dialogs::bind_keys);
        let mut setup = PageSetup::default();
        setup.margins.top = 0.;
        setup.margins.bottom = 0.;
        setup.margins.left = 0.;
        setup.margins.right = 0.;
        setup.margins.header = 48.;
        setup.margins.footer = 72.;
        assert_imported_zero_margin_page_setup_noop(cx, setup, "all-body");
    }

    #[gpui::test]
    fn writer_zero_margin_section_page_setup_enter_preserves_raw_and_global_state(cx: &mut TestAppContext) {
        cx.update(dialogs::bind_keys);
        let mut section_setup = PageSetup::default();
        section_setup.margins.top = 0.;
        section_setup.margins.bottom = 0.;
        section_setup.margins.left = 0.;
        section_setup.margins.right = 0.;
        section_setup.margins.header = 48.;
        section_setup.margins.footer = 72.;
        section_setup.custom_paper_mm = Some((211.234, 298.765));
        let section = Block::new(BlockKind::Section {
            setup: Box::new(section_setup.clone()),
            raw: "raw section properties".into(), source_hf_refs: None,
        }, RichText::default());
        let section_id = section.id;
        let body = Block::text("section body");
        let body_id = body.id;
        let global_setup = PageSetup::default();
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(
            Document { blocks: vec![section, body], ..Default::default() }, None, global_setup.clone(), window, cx,
        ));
        let (initial_doc, initial_page, redo_doc) = view.update(cx, |view, _| {
            let initial_doc = view.core.doc.clone();
            let initial_page = view.core.page_state().clone();
            view.core.sel = Selection::caret(Pos::new(body_id, view.core.text_of(body_id).unwrap().text.len()));
            view.core.insert_text("redo marker");
            let redo_doc = view.core.doc.clone();
            assert!(view.core.undo());
            assert_eq!(view.core.doc, initial_doc);
            view.core.dirty = false;
            view.dirty_flag.set(false);
            (initial_doc, initial_page, redo_doc)
        });
        cx.simulate_resize(size(px(2200.), px(1000.)));
        cx.update(|window, app| window.draw(app).clear());

        cx.update(|window, app| view.update(app, |view, cx| view.open_section_setup(section_id, window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_keystrokes("enter");
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |view, cx| {
            assert!(view.dialogs.read(cx).active.is_none());
            assert!(view.sect_edit.is_none());
            assert_eq!(view.core.doc, initial_doc);
            assert_eq!(view.core.page_state(), &initial_page);
            assert_eq!(view.core.section_setup(section_id), Some(section_setup.clone()));
            assert!(matches!(&view.core.block(section_id).unwrap().kind, BlockKind::Section { raw, .. } if raw == "raw section properties"));
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
            assert!(view.core.redo(), "unmodified section confirmation must preserve redo");
            assert_eq!(view.core.doc, redo_doc);
            assert!(view.core.undo());
            assert_eq!(view.core.doc, initial_doc);
            assert_eq!(view.core.page_state().setup(), &global_setup);
            assert!(matches!(&view.core.block(section_id).unwrap().kind, BlockKind::Section { raw, .. } if raw == "raw section properties"));
        });
    }

    #[gpui::test]
    fn writer_section_autosave_preserves_external_library_edit(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!("pureoffice-writer-conflict-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
        std::fs::create_dir_all(&root).unwrap();
        let mut creator = crate::store::Store::open_at(root.clone()).unwrap();
        let section = Block::new(BlockKind::Section { setup: Box::new(PageSetup::default()), raw: String::new(), source_hf_refs: None }, RichText::default());
        let id = creator.create_from(&Document { blocks: vec![Block::text("Original"), section], ..Default::default() }).unwrap();
        drop(creator);

        let store = crate::shared_store::SharedStore::open_test_at(root.clone()).unwrap();
        cx.update(|app| app.set_global(store.clone()));
        let (view, cx) = cx.add_window_view(WriterView::new);
        let (opened_id, section_id, mut setup) = view.update(cx, |view, _| {
            let section = view.core.doc.blocks.iter().find(|block| matches!(&block.kind, BlockKind::Section { .. })).unwrap();
            (view.library_id.clone().unwrap(), section.id, view.core.section_setup(section.id).unwrap())
        });
        assert_eq!(opened_id, id);

        let mut external = store.load(&id).unwrap();
        external.blocks[0].text = RichText::plain("External edit");
        let mut external_store = crate::store::Store::open_at(root).unwrap();
        external_store.save(&id, &external).unwrap();

        setup.margins.left += 8.;
        cx.update(|window, app| view.update(app, |view, cx| {
            view.sect_edit = Some(section_id);
            view.apply_dialog_result(&dialogs::DialogResult::PageSetup { setup, custom_paper_mm: None }, window, cx);
        }));
        assert_eq!(external_store.load(&id).unwrap().blocks[0].text.text, "External edit");
    }

    #[gpui::test]
    fn writer_header_footer_edit_targets_active_section(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!("pureoffice-writer-hf-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
        std::fs::create_dir_all(&root).unwrap();
        let mut global = PageSetup::default();
        global.header.text = "Global header".into();
        global.footer.page_number = false;
        let mut first_setup = PageSetup::default();
        first_setup.header.text = "First header".into();
        let first = Block::new(BlockKind::Section { setup: Box::new(first_setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let mut second_setup = PageSetup::default();
        second_setup.header.text = "Second header".into();
        let second = Block::new(BlockKind::Section { setup: Box::new(second_setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let doc = Document { blocks: vec![Block::text("First body"), first, Block::text("Second body"), second, Block::text("Final body")], ..Default::default() };
        let mut creator = crate::store::Store::open_at(root.clone()).unwrap();
        let id = creator.create_from(&doc).unwrap();
        drop(creator);

        let store = crate::shared_store::SharedStore::open_test_at(root).unwrap();
        let loaded = store.load_for_edit(&id, false).unwrap();
        cx.update(|app| app.set_global(store.clone()));
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(loaded, None, global.clone(), window, cx));
        let (first_id, second_id) = cx.update(|window, app| view.update(app, |view, cx| {
            view.library_id = Some(id.clone());
            view.repaginate(window);
            let sections: Vec<_> = view.core.doc.blocks.iter().filter(|block| matches!(&block.kind, BlockKind::Section { .. })).map(|block| block.id).collect();
            let (first_id, second_id) = (sections[0], sections[1]);
            assert_eq!(view.pages.pages[0].section_id, Some(first_id));
            view.start_hf_edit(0, false, cx);
            assert_eq!(view.hf_edit.map(|edit| edit.section_id), Some(Some(first_id)));
            view.hf_insert("!", cx);
            view.backspace(cx);
            view.delete_forward(cx);
            assert_eq!(view.hf_edit.map(|edit| edit.section_id), Some(Some(first_id)));
            assert!(view.core.section_setup(first_id).unwrap().footer.page_number);
            view.toggle_page_number(cx);
            assert!(!view.core.page_state().setup().footer.page_number);
            assert!(!view.core.section_setup(first_id).unwrap().footer.page_number);
            (first_id, second_id)
        }));

        let (global_header, first_after, second_after, first_body) = view.update(cx, |view, _| {
            let first = view.core.section_setup(first_id).unwrap();
            let second = view.core.section_setup(second_id).unwrap();
            (view.core.page_state().setup().header.text.clone(), first, second, view.core.doc.blocks[0].text.text.clone())
        });
        assert_eq!(global_header, "Global header");
        assert_eq!(first_after.header.text, "First header");
        assert!(!first_after.footer.page_number);
        assert_eq!(second_after.header.text, "Second header");
        assert_eq!(first_body, "First body");
        let saved = store.load(&id).unwrap();
        let BlockKind::Section { setup, .. } = &saved.blocks[1].kind else { panic!("first section missing") };
        assert_eq!(setup.header.text, "First header");
        assert!(!setup.footer.page_number);
        let BlockKind::Section { setup, .. } = &saved.blocks[3].kind else { panic!("second section missing") };
        assert_eq!(setup.header.text, "Second header");
    }

    #[gpui::test]
    fn writer_even_page_section_footer_toggle_uses_even_slot(cx: &mut TestAppContext) {
        let mut first_setup = PageSetup::default();
        first_setup.footer.page_number = true;
        let first = Block::new(BlockKind::Section { setup: Box::new(first_setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let first_id = first.id;
        let mut even_setup = PageSetup::default();
        even_setup.even_odd = true;
        even_setup.footer.page_number = false;
        even_setup.footer_even.page_number = false;
        let second = Block::new(BlockKind::Section { setup: Box::new(even_setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let second_id = second.id;
        let mut blocks = vec![Block::text("First section body"), first];
        blocks.extend((0..80).map(|_| Block::text("Even section body")));
        blocks.push(second);
        let doc = Document { blocks, ..Default::default() };
        let mut global = PageSetup::default();
        global.footer.page_number = false;
        global.footer_even.page_number = false;
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(doc, None, global, window, cx));

        cx.update(|window, app| view.update(app, |view, cx| {
            view.repaginate(window);
            assert!(view.pages.pages.len() >= 3);
            assert_eq!(view.pages.pages[1].section_id, Some(second_id));
            view.start_hf_edit(1, true, cx);
            assert_eq!(view.hf_edit.map(|edit| edit.slot), Some(crate::editor::core::HeaderFooterSlot::FooterEven));
            view.toggle_page_number(cx);

            let even_section = view.core.section_setup(second_id).unwrap();
            assert!(even_section.footer_even.page_number);
            assert!(!even_section.footer.page_number);
            assert!(view.core.section_setup(first_id).unwrap().footer.page_number);
            assert!(!view.page_setup().footer.page_number);
            assert!(!view.page_setup().footer_even.page_number);
        }));
    }

    #[gpui::test]
    fn writer_continuous_shared_page_header_edit_uses_visible_owner(cx: &mut TestAppContext) {
        let mut global = PageSetup::default();
        global.section_start = crate::model::SectionBreak::Continuous;
        global.header.text = "Global header".into();
        let mut first_setup = PageSetup::default();
        first_setup.header.text = "First header".into();
        let first = Block::new(BlockKind::Section { setup: Box::new(first_setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let mut blocks = vec![Block::text("First body"), first];
        blocks.extend((0..100).map(|_| Block::text("Later body")));
        let doc = Document { blocks, ..Default::default() };
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(doc, None, global, window, cx));

        cx.update(|window, app| view.update(app, |view, cx| {
            let first_id = view.core.doc.blocks.iter()
                .find(|block| matches!(&block.kind, BlockKind::Section { .. }))
                .expect("first section must be loaded").id;
            view.repaginate(window);
            assert!(view.pages.pages.len() >= 2);
            assert!(view.pages.pages[0].section_targets.contains(&Some(first_id)));
            assert!(view.pages.pages[0].section_targets.contains(&None));
            assert_eq!(view.pages.pages[0].section_id, Some(first_id));
            assert_eq!(view.pages.pages[0].setup.header.text, "First header");
            assert_eq!(view.pages.pages[1].section_id, None);
            assert_eq!(view.pages.pages[1].setup.header.text, "Global header");

            view.start_hf_edit(0, false, cx);
            assert_eq!(view.hf_edit.map(|edit| edit.section_id), Some(Some(first_id)));
            view.hf_insert("!", cx);
            view.end_hf_edit(cx);
            assert_eq!(view.core.section_setup(first_id).unwrap().header.text, "First header!");
            assert_eq!(view.page_setup().header.text, "Global header");

            view.start_hf_edit(1, false, cx);
            assert_eq!(view.hf_edit.map(|edit| edit.section_id), Some(None));
            view.hf_insert("?", cx);
            view.end_hf_edit(cx);
            assert_eq!(view.page_setup().header.text, "Global header?");
            assert_eq!(view.core.section_setup(first_id).unwrap().header.text, "First header!");
        }));
    }

    #[gpui::test]
    fn writer_blank_first_header_edit_keeps_placeholder_and_slot(cx: &mut TestAppContext) {
        let mut setup = PageSetup::default();
        setup.title_page = true;
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(Document { blocks: vec![Block::text("Body")], ..Default::default() }, None, setup, window, cx));
        cx.update(|window, app| view.update(app, |view, cx| {
            view.repaginate(window);
            let page = &view.pages.pages[0];
            assert!(page.section_first);
            assert!(page.setup.effective_header_footer_for_page(1, page.section_first).first);
            let geometry = super::hf::page_layout(&page.setup, 1, view.pages.len(), page.section_first, true, false);
            assert!(geometry.header.visible);
            assert!(geometry.header.rows[0].parts.iter().any(|part| matches!(&part.content, super::hf::Content::Text { text, placeholder: true } if text == "页眉…")));
            view.start_hf_edit(0, false, cx);
            assert_eq!(view.hf_edit.unwrap().slot, crate::editor::core::HeaderFooterSlot::HeaderFirst);
            assert!(view.hf_edit.is_some(), "starting a blank first-story edit must retain Writer focus state");
        }));
    }

    #[gpui::test]
    fn writer_footnote_continuation_header_edit_targets_reference_section(cx: &mut TestAppContext) {
        let mut opening_setup = PageSetup::default();
        opening_setup.header.text = "Opening header".into();
        let opening = Block::new(BlockKind::Section { setup: Box::new(opening_setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let opening_id = opening.id;
        let mut later_setup = PageSetup::default();
        later_setup.section_start = crate::model::SectionBreak::Continuous;
        later_setup.header.text = "Later header".into();
        let later = Block::new(BlockKind::Section { setup: Box::new(later_setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let later_id = later.id;
        let mut reference = Block::text("Footnote reference ");
        reference.text.push("\u{fffc}", crate::model::Marks {
            inline: Some(crate::docxml::to_inline(crate::model::InlineKind::Note(crate::model::NoteBody {
                end: false, body: RichText::plain((0..180).map(|i| format!("NOTE ROW {i}")).collect::<Vec<_>>().join("\n")),
            }))), ..Default::default()
        });
        let doc = Document { blocks: vec![Block::text("Opening content"), opening, reference, later, Block::text("Final content")], ..Default::default() };
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(doc, None, PageSetup::default(), window, cx));
        cx.update(|window, app| view.update(app, |view, cx| {
            view.repaginate(window);
            assert_eq!(view.pages.pages[0].section_id, Some(opening_id));
            let continuation = view.pages.pages.iter().position(|page| page.note_title == Some("脚注（续） / Footnotes continued")).unwrap();
            assert_eq!(view.pages.pages[continuation].section_id, Some(later_id));
            assert_eq!(view.pages.pages[continuation].setup.header.text, "Later header");
            view.start_hf_edit(continuation, false, cx);
            assert_eq!(view.hf_edit.map(|edit| edit.section_id), Some(Some(later_id)));
            view.hf_insert("!", cx);
            assert_eq!(view.core.section_setup(later_id).unwrap().header.text, "Later header!");
            assert_eq!(view.core.section_setup(opening_id).unwrap().header.text, "Opening header");
            assert_eq!(view.page_setup().header.text, "");
        }));
    }

    #[gpui::test]
    fn qa_first_section_footnote_continuation_edits_visible_even_header(cx: &mut TestAppContext) {
        let imported = crate::docx::import(include_bytes!("../../crates/core/tests/fixtures/NEW-footnote-first-section.docx"), &Default::default()).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(imported.doc, None, imported.page, window, cx));
        cx.update(|window, app| view.update(app, |view, cx| {
            view.repaginate(window);
            let section = view.pages.pages[0].section_id.unwrap();
            let page = &view.pages.pages[1];
            assert_eq!(page.section_id, Some(section));
            assert!(page.bands.iter().all(|band| band.placements.is_empty()));
            assert!(!page.notes.is_empty());
            let (header, footer) = super::render::header_footer_lines_for_page(&page.setup, 2, view.pages.len(), page.section_first).unwrap();
            assert_eq!(header, vec!["OPEN EVEN HEADER"]);
            assert_eq!(footer, vec!["OPEN EVEN FOOTER"]);
            view.start_hf_edit(1, false, cx);
            assert_eq!(view.hf_edit.unwrap().slot, crate::editor::core::HeaderFooterSlot::HeaderEven);
            view.hf_insert("!", cx);
            view.end_hf_edit(cx);
            let setup = view.core.section_setup(section).unwrap();
            assert_eq!(setup.header_even.text, "OPEN EVEN HEADER!");
            assert_eq!(setup.header.text, "OPEN ODD HEADER");
            assert_eq!(view.page_setup().header_even.text, "LATER EVEN HEADER");
        }));
    }

    #[gpui::test]
    fn writer_custom_setup_dialog_saves_reopens_undoes_redoes_and_recovers(cx: &mut TestAppContext) {
        let mut store = crate::shared_store::SharedStore::open().unwrap();
        let (id, doc) = store.create().unwrap();
        let mut initial = PageSetup::default();
        initial.custom_paper_mm = Some((205.12, 290.23));
        store.set_page(&id, initial.clone()).unwrap();
        cx.update(|app| app.set_global(store.clone()));

        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = WriterView::build(doc, None, initial.clone(), window, cx);
            view.library_id = Some(id.clone());
            view
        });
        let mut changed = initial.clone();
        changed.custom_paper_mm = Some((223.45, 311.67));
        changed.portrait = false;
        cx.update(|window, app| view.update(app, |view, cx| {
            view.apply_dialog_result(&dialogs::DialogResult::PageSetup { setup: changed.clone(), custom_paper_mm: changed.custom_paper_mm }, window, cx);
        }));
        assert_eq!(store.list().into_iter().find(|entry| entry.id == id).unwrap().meta.page, changed);

        cx.update(|_window, app| view.update(app, |view, cx| {
            view.toggle_orientation(cx);
            view.toggle_page_number(cx);
        }));
        let mut toggled = changed.clone();
        toggled.portrait = true;
        toggled.footer.page_number = !changed.footer.page_number;
        assert_eq!(store.list().into_iter().find(|entry| entry.id == id).unwrap().meta.page, toggled);
        let mut orientation_only = changed.clone();
        orientation_only.portrait = true;

        cx.update(|_window, app| view.update(app, |view, cx| view.undo(cx)));
        assert_eq!(store.list().into_iter().find(|entry| entry.id == id).unwrap().meta.page, orientation_only);
        cx.update(|_window, app| view.update(app, |view, cx| view.undo(cx)));
        assert_eq!(store.list().into_iter().find(|entry| entry.id == id).unwrap().meta.page, changed);
        cx.update(|_window, app| view.update(app, |view, cx| view.redo(cx)));
        assert_eq!(store.list().into_iter().find(|entry| entry.id == id).unwrap().meta.page, orientation_only);
        cx.update(|_window, app| view.update(app, |view, cx| view.redo(cx)));
        assert_eq!(store.list().into_iter().find(|entry| entry.id == id).unwrap().meta.page, toggled);

        let recovery = view.update(cx, |view, _| pureoffice_core::recovery::writer_snapshot(&view.core.doc, view.page_setup(), None).unwrap());
        assert_eq!(pureoffice_core::recovery::read_writer(&recovery).unwrap().page, toggled);
        drop(store);
        let mut reopened = crate::shared_store::SharedStore::open().unwrap();
        assert_eq!(reopened.list().into_iter().find(|entry| entry.id == id).unwrap().meta.page, toggled);
        assert!(reopened.load(&id).is_ok());
    }

    #[gpui::test]
    fn mixed_page_navigation_uses_cumulative_page_heights(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(Document::default(), None, PageSetup::default(), window, cx));
        let mut short = PageSetup::default();
        short.custom_paper_mm = Some((160., 180.));
        let mut tall = PageSetup::default();
        tall.custom_paper_mm = Some((180., 320.));
        view.update(cx, |view, cx| {
            view.pages.pages = vec![
                super::layout::Page { setup: short.into(), ..Default::default() },
                super::layout::Page { setup: tall.into(), ..Default::default() },
                super::layout::Page { setup: PageSetup::default().into(), ..Default::default() },
            ];
            view.goto_page(1, cx);
            assert_eq!(view.current_page(), 2);
            view.goto_page(2, cx);
            assert_eq!(view.current_page(), 3);
            view.goto_page(0, cx);
            assert_eq!(view.current_page(), 1);
        });
    }

    #[gpui::test]
    fn mixed_page_current_page_excludes_outer_stack_padding(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(Document::default(), None, PageSetup::default(), window, cx));
        view.update(cx, |view, _| {
            assert_eq!(view.current_page(), 1);
            let scale = 0.78 * super::render::BASE_SCALE;
            view.zoom_used.set(scale);
            let mut short = PageSetup::default();
            short.custom_paper_mm = Some((160., 180.));
            let mut tall = PageSetup::default();
            tall.custom_paper_mm = Some((180., 320.));
            let first_band = short.size_px().1 * scale + super::render::PAGE_GAP;
            let second_band = tall.size_px().1 * scale + super::render::PAGE_GAP;
            view.pages.pages = vec![
                super::layout::Page { setup: short.into(), ..Default::default() },
                super::layout::Page { setup: tall.into(), ..Default::default() },
                super::layout::Page { setup: PageSetup::default().into(), ..Default::default() },
            ];
            for (offset, expected) in [(0., 1), (first_band - 0.5, 1), (first_band + 0.5, 2), (first_band + second_band + 0.5, 3), (10000., 3)] {
                view.scroll.set_offset(point(px(0.), px(-offset)));
                assert_eq!(view.current_page(), expected, "scroll offset {offset}");
            }
        });
    }

    #[gpui::test]
    fn writer_page_setup_rejects_invalid_dimensions_and_margins(cx: &mut TestAppContext) {
        cx.update(dialogs::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(
            Document::default(), None, PageSetup::default(), window, cx,
        ));
        let cases: [(&str, bool, &[(dialogs::FieldSlot, &str)]); 15] = [
            ("negative margin", true, &[(dialogs::FieldSlot::TopCm, "-0.01")]),
            ("NaN margin", true, &[(dialogs::FieldSlot::TopCm, "NaN")]),
            ("infinite margin", true, &[(dialogs::FieldSlot::BottomCm, "inf")]),
            ("negative paper width", true, &[(dialogs::FieldSlot::PaperW, "-0.01")]),
            ("NaN paper height", true, &[(dialogs::FieldSlot::PaperH, "NaN")]),
            ("zero paper width", true, &[(dialogs::FieldSlot::PaperW, "0")]),
            ("zero paper height", true, &[(dialogs::FieldSlot::PaperH, "0")]),
            ("portrait zero content width", true, &[(dialogs::FieldSlot::LeftCm, "10.5"), (dialogs::FieldSlot::RightCm, "10.5")]),
            ("portrait zero content height", true, &[(dialogs::FieldSlot::TopCm, "14.85"), (dialogs::FieldSlot::BottomCm, "14.85")]),
            ("landscape zero content width", false, &[(dialogs::FieldSlot::LeftCm, "14.85"), (dialogs::FieldSlot::RightCm, "14.85")]),
            ("landscape zero content height", false, &[(dialogs::FieldSlot::TopCm, "10.5"), (dialogs::FieldSlot::BottomCm, "10.5")]),
            ("portrait negative content width", true, &[(dialogs::FieldSlot::LeftCm, "10.6"), (dialogs::FieldSlot::RightCm, "10.6")]),
            ("portrait negative content height", true, &[(dialogs::FieldSlot::TopCm, "14.9"), (dialogs::FieldSlot::BottomCm, "14.9")]),
            ("landscape negative content width", false, &[(dialogs::FieldSlot::LeftCm, "14.9"), (dialogs::FieldSlot::RightCm, "14.9")]),
            ("landscape negative content height", false, &[(dialogs::FieldSlot::TopCm, "10.6"), (dialogs::FieldSlot::BottomCm, "10.6")]),
        ];
        cx.simulate_resize(size(px(2200.), px(1000.)));
        for (name, portrait, fields) in cases {
            let mut setup = PageSetup::default();
            setup.portrait = portrait;
            view.update(cx, |view, _| {
                view.core.set_page_state(setup.clone());
                view.core.dirty = false;
                view.dirty_flag.set(false);
            });
            let (initial_doc, initial_page) = view.update(cx, |view, _| (view.core.doc.clone(), view.core.page_state().clone()));
            cx.update(|window, app| view.update(app, |view, cx| view.open_page_setup(window, cx)));
            cx.update(|window, app| window.draw(app).clear());
            view.update(cx, |view, cx| view.dialogs.update(cx, |d, cx| {
                for (slot, value) in fields {
                    d.field(*slot).update(cx, |field, cx| field.set_text(value, cx));
                }
            }));
            cx.simulate_keystrokes("enter");
            cx.update(|window, app| window.draw(app).clear());
            view.update(cx, |view, cx| {
                assert!(view.dialogs.read(cx).active.is_some(), "{name} must keep Page Setup open");
                assert!(view.dialogs.read(cx).error().is_some(), "{name} must show validation error");
                assert_eq!(view.core.doc, initial_doc, "{name} must not mutate the document");
                assert_eq!(view.core.page_state(), &initial_page, "{name} must not apply page state");
                assert!(!view.core.dirty, "{name} must remain clean");
                assert!(!view.dirty_flag.get(), "{name} must not mark the view dirty");
            });
            cx.simulate_keystrokes("escape");
            cx.update(|window, app| window.draw(app).clear());
            view.update(cx, |view, cx| assert!(view.dialogs.read(cx).active.is_none(), "{name} must cancel cleanly"));
        }
    }

    /// A table in a cell is drawn there, and a click in it puts the caret there.
    #[gpui::test]
    fn a_table_in_a_cell_is_drawn_and_edited(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let inner = pureoffice_core::legacy::table_block(vec![vec!["a".into(), "b".into()], vec!["c".into(), "d".into()]]);
        let mut outer = pureoffice_core::legacy::table_block(vec![vec!["left".into(), "right".into()], vec!["".into(), "".into()]]);
        let ids = (outer.id, inner.id);
        if let BlockKind::Table(t) = &mut outer.kind { t.rows[1][1].blocks = vec![Block::text("before"), inner, Block::text("after")]; }
        let doc = Document { blocks: vec![Block::text("上文"), outer], ..Default::default() };
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        draw_scroll_field(cx);
        let hit = |view: &WriterView, table, r, c| view.cell_hits.borrow().iter().find(|h| (h.table, h.row, h.col) == (table, r, c)).unwrap_or_else(|| panic!("{r} {c}")).bounds;
        let (cell, slots) = view.update(cx, |view, _| (hit(view, ids.0, 1, 1), [(0, 0), (0, 1), (1, 0), (1, 1)].map(|(r, c)| hit(view, ids.1, r, c))));
        for s in slots { assert!(s.left() > cell.left() && s.right() < cell.right() && s.top() > cell.top() && s.bottom() < cell.bottom(), "{s:?} {cell:?}"); }
        assert!(slots[0].right() <= slots[1].left() + px(0.5) && slots[0].bottom() <= slots[2].top() + px(0.5));
        cx.simulate_click(slots[3].center(), Modifiers::default());
        draw_scroll_field(cx);
        cx.simulate_input("甲");
        draw_scroll_field(cx);
        view.update(cx, |view, _| {
            assert_eq!(view.core.cell_of(view.core.sel.head.block), Some((ids.1, 1, 1)));
            assert!(view.core.table(ids.1).unwrap().rows[1][1].blocks[0].text.text.contains('甲'));
            // A comment there stands beside its row, under the rows above of both tables.
            let y = |view: &WriterView, id| super::comment::anchor_location(&view.core, &view.pages, Pos::new(id, 0)).unwrap().1;
            let (first, last) = { let t = &view.core.table(ids.1).unwrap().rows; (t[0][0].blocks[0].id, t[1][1].blocks[0].id) };
            let above = view.core.table(ids.0).unwrap().rows[0][0].blocks[0].id;
            assert!((y(view, first) - y(view, above) - view.pages.table_rows[&ids.0][0]).abs() < 0.01);
            assert!((y(view, last) - y(view, first) - view.pages.table_rows[&ids.1][0]).abs() < 0.01);
        });
        // Beside it is still the cell around it.
        cx.simulate_click(point(cell.left() + px(9.), cell.bottom() - px(8.)), Modifiers::default());
        view.update(cx, |view, _| assert_eq!(view.core.cell_of(view.core.sel.head.block), Some((ids.0, 1, 1))));
    }

    /// A click on the table's bar works the bar, not the page below it.
    #[gpui::test]
    fn writer_table_bar_takes_its_clicks(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("上文"), Block::text("紧挨着表格的一段")], ..Default::default() };
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        view.update(cx, |view, cx| {
            let last = view.core.doc.blocks[1].id;
            view.core.sel = Selection::caret(Pos::new(last, 0));
            view.insert_table(3, 3, cx);
        });
        draw_scroll_field(cx);
        draw_scroll_field(cx);
        let table = |view: &WriterView| view.core.doc.blocks.iter().find_map(|b| if let BlockKind::Table(t) = &b.kind { Some((b.id, t.clone())) } else { None }).unwrap();
        let center = |view: &WriterView, r: usize, c: usize| view.cell_hits.borrow().iter().find(|h| (h.row, h.col) == (r, c)).unwrap().bounds.center();
        let at = view.update(cx, |view, _| center(view, 0, 0));
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.simulate_click(at, Modifiers::default());
        draw_scroll_field(cx);
        cx.simulate_input("甲");
        draw_scroll_field(cx);
        // 「＋行」 goes on into the row it adds.
        for (button, rows, header, at) in [("tb-row", 4, 0, 1), ("tb-hrow", 4, 1, 1), ("tb-row", 5, 1, 2)] {
            click_dialog_control(cx, button);
            view.update(cx, |view, _| {
                let (id, t) = table(view);
                assert_eq!((t.rows.len(), t.header_rows), (rows, header), "{button}");
                assert_eq!(t.rows[0][0].blocks[0].text.text, "甲");
                assert_eq!(view.core.cell_of(view.core.sel.head.block), Some((id, at, 0)), "{button}");
            });
        }
        // The bar of a table that is only pointed at, the caret elsewhere: the
        // row goes below the cell under the pointer.
        view.update(cx, |view, cx| {
            let first = view.core.doc.blocks[0].id;
            view.core.cell_sel = None;
            view.core.sel = Selection::caret(Pos::new(first, 0));
            cx.notify();
        });
        draw_scroll_field(cx);
        let at = view.update(cx, |view, _| center(view, 2, 1));
        cx.simulate_mouse_move(at, None, Modifiers::default());
        draw_scroll_field(cx);
        let kept = view.update(cx, |view, _| table(view).1.rows[2][0].blocks[0].id);
        click_dialog_control(cx, "tb-row");
        view.update(cx, |view, _| {
            let (id, t) = table(view);
            assert_eq!(t.rows.len(), 6);
            assert_eq!(t.rows[2][0].blocks[0].id, kept);
            assert_eq!(view.core.cell_of(view.core.sel.head.block), Some((id, 3, 0)));
        });
    }

    /// The picture's bar floats over the page, not over a dialog and its fields.
    #[gpui::test]
    fn writer_image_bar_makes_way_for_dialogs(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let image = Block::new(BlockKind::Image { src_kind: "path".into(), src: "missing.png".into(), width: Some(300.), height: Some(200.), caption: None, crop: None, wrap: None }, Default::default());
        let id = image.id;
        let doc = Document { blocks: vec![Block::text("图"), image], ..Default::default() };
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        draw_scroll_field(cx);
        // Bounds stay known once drawn: the dialog comes first.
        view.update(cx, |view, cx| { view.core.select_block(id); cx.notify(); });
        open_page_setup_dialog(&view, cx);
        assert!(cx.debug_bounds("dlg-modal").is_some() && cx.debug_bounds("writer-image-bar").is_none());
        click_dialog_control(cx, "dlg-cancel");
        assert!(cx.debug_bounds("writer-image-bar").is_some());
        // Its buttons take their clicks, and the picture stays selected.
        click_dialog_control(cx, "ib-reset");
        view.update(cx, |view, _| assert!(!matches!(view.core.block(id).unwrap().kind, BlockKind::Image { width: Some(300.), .. })));
        assert!(cx.debug_bounds("writer-image-bar").is_some());
    }

    #[cfg(unix)]
    #[gpui::test]
    fn writer_retry_save_after_permission_error_clears_notice(cx: &mut TestAppContext) {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("pureoffice-writer-save-retry-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let target = root.join("retry.docx");
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).unwrap();
        let view = cx.add_window(|window, cx| WriterView::build(Document {
            blocks: vec![Block::text("Recovered")],
            ..Default::default()
        }, None, Default::default(), window, cx));

        view.update(cx, |view, window, cx| view.save_to(target.clone(), window, cx)).unwrap();
        cx.run_until_parked();
        let first_error = view.update(cx, |view, _, _| view.notice.as_ref().map(|notice| notice.to_string())).unwrap();
        assert!(first_error.as_deref().is_some_and(|notice| notice.contains("Permission denied")), "the first save must reproduce the permission failure, got {first_error:?}");

        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        view.update(cx, |view, window, cx| view.save_to(target.clone(), window, cx)).unwrap();
        cx.run_until_parked();
        view.update(cx, |view, _, _| {
            let notice = view.notice.as_ref().map(|notice| notice.to_string());
            assert!(view.path.as_deref() == Some(target.as_path()));
            assert!(!view.dirty_flag.get());
            assert_ne!(notice, first_error, "a successful retry must replace the stale save error");
            assert!(!notice.as_deref().is_some_and(|notice| notice.contains("Permission denied")), "successful retry still shows the permission failure: {notice:?}");
        }).unwrap();
        assert!(target.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[gpui::test]
    fn writer_page_template_import_and_recovery_start_without_history(cx: &mut TestAppContext) {
        let template_xml: &'static [u8] = b"<title>Template</title><p>template body</p>";
        let (template, cx) = cx.add_window_view(|window, cx| WriterView::from_open(
            &crate::office::DocOpen::Template { id: "page-history-test", name: "Page history test", xml: Some(template_xml) },
            window, cx,
        ));
        template.update(cx, |view, _| {
            assert!(!view.core.undo());
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
        });

        let imported_doc = Document { blocks: vec![Block::text("Imported")], ..Default::default() };
        let imported_setup = PageSetup::default();
        let imported_bytes = crate::docx::export(&imported_doc, &crate::docx::Options { page: Some(&imported_setup), ..Default::default() }).bytes;
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let imported_path = std::env::temp_dir().join(format!("pureoffice-writer-page-history-{}-{nonce}.docx", std::process::id()));
        std::fs::write(&imported_path, imported_bytes).unwrap();
        let (imported, cx) = cx.add_window_view(|window, cx| WriterView::from_open(
            &crate::office::DocOpen::File(imported_path.clone()), window, cx,
        ));
        std::fs::remove_file(&imported_path).unwrap();
        imported.update(cx, |view, _| {
            assert!(!view.core.undo());
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
        });

        let recovery_doc = Document { blocks: vec![Block::text("Recovered")], ..Default::default() };
        let mut recovery_setup = PageSetup::default();
        recovery_setup.margins.left += 7.;
        recovery_setup.footer.text = "Recovered footer".into();
        let recovery_bytes = pureoffice_core::recovery::writer_snapshot(&recovery_doc, &recovery_setup, None).unwrap();
        let meta = pureoffice_core::recovery::BackupMeta {
            id: "writer-page-history-test".into(), title: "Recovered".into(), path: None, saved_at: 0,
            kind: "writer-recovery".into(),
        };
        let (recovery, cx) = cx.add_window_view(|window, cx| WriterView::from_open(
            &crate::office::DocOpen::Backup(meta, recovery_bytes), window, cx,
        ));
        recovery.update(cx, |view, _| {
            assert!(!view.core.undo());
            assert!(!view.core.dirty);
            assert!(view.dirty_flag.get());
            assert_eq!(view.page_setup(), &recovery_setup);
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
        });
    }

    #[gpui::test]
    fn writer_page_ribbon_tracking_keeps_structure_rejection(cx: &mut TestAppContext) {
        let body = Block::text("");
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(Document {
            blocks: vec![body],
            tracking: TrackSettings { enabled: true, author: "Local Author".into() },
            ..Default::default()
        }, None, PageSetup::default(), window, cx));
        view.update(cx, |view, cx| {
            let initial = view.core.page_state().clone();
            let (zh, en) = crate::editor::core::TrackEditError::Structure.message();
            let expected = crate::settings::tr(zh, en).to_string();
            view.toggle_orientation(cx);
            assert_eq!(view.notice.as_ref().map(|notice| notice.to_string()), Some(expected.clone()));
            assert_eq!(view.core.page_state(), &initial);
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
            assert!(!view.core.undo());

            view.notice = None;
            view.toggle_page_number(cx);
            assert_eq!(view.notice.as_ref().map(|notice| notice.to_string()), Some(expected));
            assert_eq!(view.core.page_state(), &initial);
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
            assert!(!view.core.undo());
        });
    }

    #[gpui::test]
    fn writer_textbox_edit_modal_controls_fit_480_square_window(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(crate::app::bind_keys);
        let long_body = "A long textbox body line that should wrap inside the editor.\n".repeat(40);
        let background_text = "Background content line.\n".repeat(100);
        let background = Block::text(&background_text);
        let block = Block::new(BlockKind::TextBox(TextBox::default()), RichText::plain(&long_body));
        let id = block.id;
        let doc = Document { blocks: vec![background, block], ..Default::default() };
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.simulate_resize(size(px(480.), px(480.)));
        cx.update(|window, app| window.draw(app).clear());
        view.update(cx, |view, _| view.scroll.set_offset(point(px(0.), px(-120.))));
        cx.update(|window, app| window.draw(app).clear());
        let background_offset = view.update(cx, |view, _| view.scroll.offset());
        assert!(background_offset.y < px(0.), "background must be scrolled before opening the modal");
        cx.update(|window, app| view.update(app, |view, cx| view.open_textbox_edit(id, window, cx)));
        cx.update(|window, app| window.draw(app).clear());

        for selector in ["dlg-card-wrap", "dlg-modal", "dlg-title", "dlg-textbox-body", "dlg-footer", "dlg-cancel", "dlg-ok"] {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector} bounds"));
            assert!(bounds.left() >= px(0.) && bounds.top() >= px(0.) && bounds.right() <= px(480.) && bounds.bottom() <= px(480.), "{selector} is clipped at 480×480: {bounds:?}");
        }
        let body = cx.debug_bounds("dlg-textbox-body").unwrap();
        let content = cx.debug_bounds("text-field-scroll-content").unwrap();
        let modal_before_scroll = cx.debug_bounds("dlg-modal").unwrap();
        let title_before_scroll = cx.debug_bounds("dlg-title").unwrap();
        let footer_before_scroll = cx.debug_bounds("dlg-footer").unwrap();
        assert!(content.size.height > body.size.height, "long wrapped body must exceed its scroll viewport: content={content:?}, viewport={body:?}");
        cx.simulate_event(ScrollWheelEvent { position: body.center(), delta: ScrollDelta::Pixels(point(px(0.), px(-120.))), ..Default::default() });
        cx.update(|window, app| window.draw(app).clear());
        let content_after_scroll = cx.debug_bounds("text-field-scroll-content").unwrap();
        assert!(content_after_scroll.top() < content.top(), "body text must scroll within its field");
        assert_eq!(cx.debug_bounds("dlg-modal").unwrap(), modal_before_scroll, "scrolling the field must not move the modal");
        assert_eq!(cx.debug_bounds("dlg-title").unwrap(), title_before_scroll, "the title must stay fixed while body text scrolls");
        assert_eq!(cx.debug_bounds("dlg-footer").unwrap(), footer_before_scroll, "the footer must stay fixed while body text scrolls");
        assert_eq!(view.update(cx, |view, _| view.scroll.offset()), background_offset, "scrolling the textbox must not move the document behind it");
        let (multiline, wrap, scroll_y) = view.update(cx, |view, cx| {
            let field = view.dialogs.read(cx).field(super::dialogs::FieldSlot::Comment).read(cx);
            (field.multiline, field.wrap, field.scroll_y)
        });
        assert_eq!((multiline, wrap, scroll_y), (true, true, true));

        let original = view.update(cx, |view, _| (view.core.block(id).unwrap().text.plain_text(), view.core.generation, view.dirty_flag.get()));
        cx.simulate_input("Discarded draft");
        let cancel = cx.debug_bounds("dlg-cancel").unwrap();
        cx.simulate_click(cancel.center(), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
        assert_eq!(view.update(cx, |view, _| (view.core.block(id).unwrap().text.plain_text(), view.core.generation, view.dirty_flag.get())), original, "Cancel must not commit a textbox draft");

        cx.update(|window, app| view.update(app, |view, cx| view.open_textbox_edit(id, window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("Enter remains a line break");
        cx.simulate_keystrokes("enter");
        assert_eq!(view.update(cx, |view, cx| view.dialogs.read(cx).field(super::dialogs::FieldSlot::Comment).read(cx).text.clone()), "Enter remains a line break\n");
        assert!(cx.debug_bounds("dlg-modal").is_some(), "Enter must not submit the multiline textbox editor");
        cx.simulate_keystrokes("escape");
        cx.update(|window, app| window.draw(app).clear());
        assert_eq!(view.update(cx, |view, _| (view.core.block(id).unwrap().text.plain_text(), view.core.generation, view.dirty_flag.get())), original, "Escape must discard the textbox draft");

        cx.update(|window, app| view.update(app, |view, cx| view.open_textbox_edit(id, window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        cx.simulate_input("Saved body");
        let ok = cx.debug_bounds("dlg-ok").unwrap();
        cx.simulate_click(ok.center(), Modifiers::default());
        cx.update(|window, app| window.draw(app).clear());
        assert_eq!(view.update(cx, |view, _| view.core.block(id).unwrap().text.plain_text()), "Saved body");
        assert!(view.update(cx, |view, _| view.dirty_flag.get()), "Save must mark the document dirty");
        view.update(cx, |view, cx| view.undo(cx));
        cx.update(|window, app| window.draw(app).clear());
        assert_eq!(view.update(cx, |view, _| view.core.block(id).unwrap().text.plain_text()), long_body, "Undo after Save must restore the original textbox body");
        view.update(cx, |view, cx| view.redo(cx));
        cx.update(|window, app| window.draw(app).clear());
        assert_eq!(view.update(cx, |view, _| view.core.block(id).unwrap().text.plain_text()), "Saved body", "Redo must reapply the textbox edit");

        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, app| window.draw(app).clear());
        cx.update(|window, app| view.update(app, |view, cx| view.open_textbox_edit(id, window, cx)));
        cx.update(|window, app| window.draw(app).clear());
        let wide = cx.debug_bounds("dlg-modal").unwrap();
        assert_eq!(wide.size.width, px(560.), "wide Edit Text layout must retain its existing card width");
        cx.simulate_keystrokes("escape");
    }

    #[gpui::test]
    fn writer_textbox_scroll_keeps_keyboard_caret_clicks_and_reopen_visible(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(crate::app::bind_keys);
        let body_text = (0..40).map(|_| "abcdefghij").collect::<Vec<_>>().join("\n");
        let block = Block::new(BlockKind::TextBox(TextBox::default()), RichText::plain(&body_text));
        let id = block.id;
        let background = Block::text(&"Background content line.\n".repeat(100));
        let doc = Document { blocks: vec![background, block], ..Default::default() };
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.simulate_resize(size(px(480.), px(480.)));
        draw_scroll_field(cx);
        view.update(cx, |view, _| view.scroll.set_offset(point(px(0.), px(-120.))));
        draw_scroll_field(cx);
        cx.update(|window, app| view.update(app, |view, cx| view.open_textbox_edit(id, window, cx)));
        draw_scroll_field(cx);

        let body = cx.debug_bounds("dlg-textbox-body").unwrap();
        let initial_content = cx.debug_bounds("text-field-scroll-content").unwrap();
        let initial_selection = textbox_selection_and_caret(&view, cx).0;
        assert_eq!(initial_selection, 0..body_text.encode_utf16().count(), "opening Edit Text keeps its initial select-all behavior");
        let first_char = textbox_range_bounds(&view, cx, 0..1);
        assert!(first_char.top() >= body.top() && first_char.bottom() <= body.bottom(), "the initial selection must be visible after opening");

        cx.simulate_keystrokes("end");
        draw_scroll_field(cx);
        let (selection, caret) = textbox_selection_and_caret(&view, cx);
        let body = cx.debug_bounds("dlg-textbox-body").unwrap();
        assert_eq!(selection, body_text.len()..body_text.len());
        assert!(caret.top() >= body.top() && caret.bottom() <= body.bottom(), "End must scroll the caret into view: {caret:?} in {body:?}");
        assert!(cx.debug_bounds("text-field-scroll-content").unwrap().top() < initial_content.top(), "End must scroll to the final lines");

        cx.simulate_input("Z");
        draw_scroll_field(cx);
        let (selection, caret) = textbox_selection_and_caret(&view, cx);
        let body = cx.debug_bounds("dlg-textbox-body").unwrap();
        assert_eq!(selection, body_text.len() + 1..body_text.len() + 1);
        assert!(caret.top() >= body.top() && caret.bottom() <= body.bottom(), "typing at the end must keep the caret visible");

        cx.simulate_keystrokes("home");
        draw_scroll_field(cx);
        for _ in 0..25 {
            cx.simulate_keystrokes("down");
            draw_scroll_field(cx);
        }
        let content = cx.debug_bounds("text-field-scroll-content").unwrap();
        let body = cx.debug_bounds("dlg-textbox-body").unwrap();
        let (_, caret) = textbox_selection_and_caret(&view, cx);
        assert!(content.top() < initial_content.top(), "Down must scroll through later lines");
        assert!(caret.top() >= body.top() && caret.bottom() <= body.bottom(), "Down must keep the caret visible: {caret:?} in {body:?}");

        let click = point(content.left() + px(2.), body.top() + body.size.height / 2.);
        cx.simulate_click(click, Modifiers::default());
        draw_scroll_field(cx);
        let (selection, caret) = textbox_selection_and_caret(&view, cx);
        let content = cx.debug_bounds("text-field-scroll-content").unwrap();
        assert_eq!(selection.start, selection.end, "clicking text places a caret");
        assert!(caret.top() <= click.y + px(10.) && caret.bottom() >= click.y - px(10.), "the clicked caret must match the scrolled text position: click={click:?}, caret={caret:?}");
        let expected_line = (f32::from(click.y - content.top()) / 20.).floor().max(0.) as usize;
        assert!(selection.start / 11 <= expected_line + 1 && selection.start / 11 + 1 >= expected_line, "click should hit the visible line: selection={selection:?}, expected line={expected_line}");

        cx.simulate_keystrokes("home");
        draw_scroll_field(cx);
        let background_offset = view.update(cx, |view, _| view.scroll.offset());
        assert!(background_offset.y < px(0.), "the document background should be scrolled before the boundary check");
        let modal_before_wheel = cx.debug_bounds("dlg-modal").unwrap();
        let title_before_wheel = cx.debug_bounds("dlg-title").unwrap();
        let footer_before_wheel = cx.debug_bounds("dlg-footer").unwrap();
        cx.simulate_event(ScrollWheelEvent { position: body.center(), delta: ScrollDelta::Pixels(point(px(0.), px(-4000.))), ..Default::default() });
        draw_scroll_field(cx);
        let body = cx.debug_bounds("dlg-textbox-body").unwrap();
        let content = cx.debug_bounds("text-field-scroll-content").unwrap();
        let last_line = textbox_range_bounds(&view, cx, body_text.len() - 10..body_text.len());
        assert!(last_line.top() >= body.top() && last_line.bottom() <= body.bottom(), "a large wheel delta must clamp at the final line: last={last_line:?}, body={body:?}, content={content:?}");
        assert!(content.top() < body.bottom() && content.bottom() > body.top(), "the textbox viewport must not be blank at the bottom: content={content:?}, body={body:?}");

        for delta_y in [-200., -20.] {
            cx.simulate_event(ScrollWheelEvent { position: body.center(), delta: ScrollDelta::Pixels(point(px(0.), px(delta_y))), ..Default::default() });
            draw_scroll_field(cx);
            let body = cx.debug_bounds("dlg-textbox-body").unwrap();
            let content = cx.debug_bounds("text-field-scroll-content").unwrap();
            let last_line = textbox_range_bounds(&view, cx, body_text.len() - 10..body_text.len());
            assert!(last_line.top() >= body.top() && last_line.bottom() <= body.bottom(), "wheel delta {delta_y} must remain clamped at the final line: last={last_line:?}, body={body:?}, content={content:?}");
            assert!(content.top() < body.bottom() && content.bottom() > body.top(), "wheel delta {delta_y} must not leave a blank textbox viewport: content={content:?}, body={body:?}");
            assert_eq!(cx.debug_bounds("dlg-modal").unwrap(), modal_before_wheel, "wheel scrolling must not move the modal");
            assert_eq!(cx.debug_bounds("dlg-title").unwrap(), title_before_wheel, "wheel scrolling must not move the title");
            assert_eq!(cx.debug_bounds("dlg-footer").unwrap(), footer_before_wheel, "wheel scrolling must not move the footer");
            assert_eq!(view.update(cx, |view, _| view.scroll.offset()), background_offset, "wheel scrolling must not move the document behind the modal");
        }

        for _ in 0..50 {
            cx.simulate_keystrokes("down");
            draw_scroll_field(cx);
        }
        let (selection, caret) = textbox_selection_and_caret(&view, cx);
        let body = cx.debug_bounds("dlg-textbox-body").unwrap();
        let last_line = textbox_range_bounds(&view, cx, body_text.len() - 10..body_text.len());
        let content = cx.debug_bounds("text-field-scroll-content").unwrap();
        let last_line_start = body_text.rfind('\n').map_or(0, |ix| ix + 1);
        assert!(selection.start >= last_line_start && selection.start <= body_text.len() + 1, "repeated Down must reach line 40: {selection:?}");
        assert!(caret.top() >= body.top() && caret.bottom() <= body.bottom(), "Down to the end must keep the caret visible: {caret:?} in {body:?}");
        assert!(last_line.top() >= body.top() && last_line.bottom() <= body.bottom(), "Down to the end must keep the final line in the viewport: {last_line:?} in {body:?}");
        assert!(content.top() < body.bottom() && content.bottom() > body.top(), "the textbox viewport must remain nonempty at the bottom");

        for _ in 0..50 {
            cx.simulate_keystrokes("up");
            draw_scroll_field(cx);
        }
        let (selection, caret) = textbox_selection_and_caret(&view, cx);
        let body = cx.debug_bounds("dlg-textbox-body").unwrap();
        let first_line = textbox_range_bounds(&view, cx, 0..1);
        let content = cx.debug_bounds("text-field-scroll-content").unwrap();
        assert_eq!(selection.start, 0, "repeated Up must reach line 1");
        assert!(caret.top() >= body.top() && caret.bottom() <= body.bottom(), "Up to the start must keep the caret visible: {caret:?} in {body:?}");
        assert!(first_line.top() >= body.top() && first_line.bottom() <= body.bottom(), "Up to the start must keep the first line in the viewport: {first_line:?} in {body:?}");
        assert!(content.top() < body.bottom() && content.bottom() > body.top(), "the textbox viewport must remain nonempty at the top");
        assert_eq!(content.top(), initial_content.top(), "Up to the start restores the initial scroll position");

        cx.simulate_keystrokes("end");
        draw_scroll_field(cx);
        cx.simulate_keystrokes("escape");
        draw_scroll_field(cx);
        cx.update(|window, app| view.update(app, |view, cx| view.open_textbox_edit(id, window, cx)));
        draw_scroll_field(cx);
        let reopened_body = cx.debug_bounds("dlg-textbox-body").unwrap();
        assert_eq!(cx.debug_bounds("text-field-scroll-content").unwrap().top(), initial_content.top(), "reopening after Cancel resets the field to its initial scroll position");
        let (selection, _) = textbox_selection_and_caret(&view, cx);
        assert_eq!(selection, 0..body_text.encode_utf16().count());
        let first_char = textbox_range_bounds(&view, cx, 0..1);
        assert!(first_char.top() >= reopened_body.top() && first_char.bottom() <= reopened_body.bottom(), "the initial selection must be visible after reopening");

        cx.simulate_keystrokes("escape");
        draw_scroll_field(cx);
        cx.update(|window, app| view.update(app, |view, cx| view.dialogs.update(cx, |dialogs, cx| dialogs.open_comment_dialog(window, cx))));
        draw_scroll_field(cx);
        let (wrap, scroll_y) = view.update(cx, |view, cx| {
            let field = view.dialogs.read(cx).field(super::dialogs::FieldSlot::Comment).read(cx);
            (field.wrap, field.scroll_y)
        });
        assert_eq!((wrap, scroll_y), (false, false), "ordinary comments must reset textbox wrapping and scrolling");
    }

    #[gpui::test]
    fn writer_page_setup_modal_scrolls_to_footer_after_resize(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(crate::app::bind_keys);
        let background = Block::text(&"Background content line.\n".repeat(100));
        let doc = Document { blocks: vec![background], ..Default::default() };
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        let original_portrait = view.update(cx, |view, _| view.page_setup().portrait);
        let open_page_setup = |cx: &mut VisualTestContext| {
            cx.update(|window, app| view.update(app, |view, cx| crate::writer::ribbon::ribbon().run("rb-page-setup", view, window, cx)));
            draw_scroll_field(cx);
        };
        let wheel = |cx: &mut VisualTestContext, position, delta_y: f32| {
            cx.simulate_mouse_move(position, None, Modifiers::default());
            cx.simulate_event(ScrollWheelEvent { position, delta: ScrollDelta::Pixels(point(px(0.), px(delta_y))), ..Default::default() });
            draw_scroll_field(cx);
        };
        let click = |cx: &mut VisualTestContext, selector: &'static str| {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector} bounds"));
            cx.simulate_mouse_move(bounds.center(), None, Modifiers::default());
            cx.simulate_click(bounds.center(), Modifiers::default());
            draw_scroll_field(cx);
        };

        cx.simulate_resize(size(px(1200.), px(800.)));
        draw_scroll_field(cx);
        view.update(cx, |view, _| view.scroll.set_offset(point(px(0.), px(-120.))));
        draw_scroll_field(cx);
        let background_offset = view.update(cx, |view, _| view.scroll.offset());
        assert!(background_offset.y < px(0.), "background must be scrolled before opening Page Setup");
        open_page_setup(cx);

        let wide_card = cx.debug_bounds("dlg-modal").unwrap();
        assert_eq!(wide_card.size.width, px(560.), "wide Page Setup must retain its existing card width");
        for selector in ["dlg-title", "dlg-footer", "dlg-cancel", "dlg-ok"] {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector} bounds"));
            assert!(bounds.left() >= px(0.) && bounds.top() >= px(0.) && bounds.right() <= px(1200.) && bounds.bottom() <= px(800.), "wide {selector} is clipped: {bounds:?}");
        }

        cx.simulate_resize(size(px(480.), px(480.)));
        draw_scroll_field(cx);
        let viewport = cx.debug_bounds("dlg-card-wrap").unwrap();
        let card_before_body_wheel = cx.debug_bounds("dlg-modal").unwrap();
        assert!(viewport.size.height < card_before_body_wheel.size.height, "the shared modal wrapper must constrain Page Setup content to a scroll viewport: wrapper={viewport:?}, card={card_before_body_wheel:?}");
        let body_point = point(card_before_body_wheel.center().x, viewport.center().y);
        for _ in 0..8 {
            wheel(cx, body_point, -200.);
        }
        let card_after_body_wheel = cx.debug_bounds("dlg-modal").unwrap();
        assert!(card_after_body_wheel.top() < card_before_body_wheel.top(), "wheel over Page Setup body must scroll the card: wrapper={viewport:?}, before={card_before_body_wheel:?}, after={card_after_body_wheel:?}");
        for selector in ["dlg-footer", "dlg-cancel", "dlg-ok"] {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector} bounds"));
            assert!(bounds.left() >= px(0.) && bounds.top() >= viewport.top() && bounds.right() <= px(480.) && bounds.bottom() <= viewport.bottom(), "body wheel must reveal {selector} inside the modal viewport: {bounds:?}, viewport={viewport:?}");
        }
        assert_eq!(view.update(cx, |view, _| view.scroll.offset()), background_offset, "scrolling Page Setup must not move the document behind it");

        let right_padding = point(card_after_body_wheel.right() - px(6.), viewport.center().y);
        for _ in 0..8 {
            wheel(cx, right_padding, 200.);
        }
        let card_after_padding_up = cx.debug_bounds("dlg-modal").unwrap();
        assert!(card_after_padding_up.top() > card_after_body_wheel.top(), "wheel over the card's right padding must scroll back toward the title");
        for selector in ["dlg-title", "dlg-ps-content"] {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector} bounds"));
            assert!(bounds.left() >= px(0.) && bounds.top() >= viewport.top() && bounds.right() <= px(480.) && bounds.bottom() <= viewport.bottom(), "right-padding wheel must reveal {selector}: {bounds:?}, viewport={viewport:?}");
        }

        let right_padding = point(card_after_padding_up.right() - px(6.), viewport.center().y);
        for _ in 0..8 {
            wheel(cx, right_padding, -200.);
        }
        for selector in ["dlg-footer", "dlg-cancel", "dlg-ok"] {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector} bounds"));
            assert!(bounds.left() >= px(0.) && bounds.top() >= viewport.top() && bounds.right() <= px(480.) && bounds.bottom() <= viewport.bottom(), "right-padding wheel must reveal {selector}: {bounds:?}, viewport={viewport:?}");
        }
        assert_eq!(view.update(cx, |view, _| view.scroll.offset()), background_offset, "neither scroll source may move the document behind Page Setup");
        let cancel = cx.debug_bounds("dlg-cancel").unwrap();
        cx.simulate_mouse_move(cancel.center(), None, Modifiers::default());
        cx.simulate_click(cancel.center(), Modifiers::default());
        draw_scroll_field(cx);
        let dialog_active = view.update(cx, |view, cx| view.dialogs.read(cx).active.is_some());
        assert!(!dialog_active, "clicking scrolled Cancel at {:?} must close Page Setup", cancel.center());
        assert_eq!(view.update(cx, |view, _| view.page_setup().portrait), original_portrait, "Cancel must discard Page Setup changes");

        open_page_setup(cx);
        let orientation = if original_portrait { "dlg-ps-landscape" } else { "dlg-ps-portrait" };
        click(cx, orientation);
        assert!(view.update(cx, |view, cx| match view.dialogs.read(cx).active.as_ref() {
            Some(super::dialogs::Dialog::PageSetup(p)) => p.setup.portrait != original_portrait,
            _ => false,
        }), "clicking the orientation control must change the Page Setup draft");
        let body_point = point(cx.debug_bounds("dlg-modal").unwrap().center().x, cx.debug_bounds("dlg-card-wrap").unwrap().center().y);
        for _ in 0..8 { wheel(cx, body_point, -200.); }
        let viewport = cx.debug_bounds("dlg-card-wrap").unwrap();
        for selector in ["dlg-footer", "dlg-ok"] {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("missing {selector} bounds"));
            assert!(bounds.left() >= px(0.) && bounds.top() >= viewport.top() && bounds.right() <= px(480.) && bounds.bottom() <= viewport.bottom(), "body wheel must reveal {selector} inside the modal viewport: {bounds:?}, viewport={viewport:?}");
        }
        click(cx, "dlg-ok");
        assert!(!view.update(cx, |view, cx| view.dialogs.read(cx).active.is_some()), "clicking scrolled OK must close Page Setup");
        assert_eq!(view.update(cx, |view, _| view.page_setup().portrait), !original_portrait, "clicking scrolled OK must apply the orientation change");

        cx.simulate_resize(size(px(1200.), px(800.)));
        draw_scroll_field(cx);
        open_page_setup(cx);
        cx.simulate_keystrokes("escape");
        draw_scroll_field(cx);
        assert!(!view.update(cx, |view, cx| view.dialogs.read(cx).active.is_some()), "Escape must cancel Page Setup after it was opened through the Ribbon");
    }

    #[gpui::test]
    fn writer_page_setup_noop_ok_and_enter_preserve_document_setup_dirty_and_history(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let first = Block::text("Page setup history baseline");
        let first_id = first.id;
        let doc = Document { blocks: vec![first, Block::text("Second paragraph")], ..Default::default() };
        let setup = precise_page_setup();
        let (view, cx) = cx.add_window_view(move |window, cx| {
            let mut view = WriterView::build(doc, None, setup, window, cx);
            view.core.sel = Selection::caret(Pos::new(first_id, view.core.text_of(first_id).unwrap().text.len()));
            view.core.insert_text(" A");
            view.core.break_coalescing();
            view.core.insert_text(" B");
            assert!(view.core.undo());
            view.core.dirty = false;
            view.dirty_flag.set(false);
            view
        });
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, setup_before, generation_before) = view.update(cx, |view, _| {
            (view.core.doc.clone(), view.page_setup().clone(), view.core.generation)
        });
        let history_before = view.update(cx, |view, _| view.core.clone());
        let mut expected_undo = history_before.clone();
        assert!(expected_undo.undo());
        let expected_undo_doc = expected_undo.doc;
        let mut expected_redo = history_before;
        assert!(expected_redo.redo());
        let expected_redo_doc = expected_redo.doc;

        open_page_setup_dialog(&view, cx);
        let displayed_top = view.update(cx, |view, cx| {
            view.dialogs.read(cx).field(super::dialogs::FieldSlot::TopCm).read(cx).text.clone()
        });
        assert_eq!(displayed_top, "3.17", "120px must seed the two-decimal centimetre display");
        click_dialog_control(cx, "dlg-ok");
        assert_page_setup_unchanged(&view, cx, &doc_before, &setup_before, None, generation_before);
        assert!(!view.update(cx, |view, cx| view.dialogs.read(cx).active.is_some()));

        open_page_setup_dialog(&view, cx);
        cx.simulate_keystrokes("enter");
        draw_scroll_field(cx);
        assert_page_setup_unchanged(&view, cx, &doc_before, &setup_before, None, generation_before);
        assert!(!view.update(cx, |view, cx| view.dialogs.read(cx).active.is_some()));

        view.update(cx, |view, cx| {
            view.redo(cx);
            assert_eq!(view.core.doc, expected_redo_doc, "the pre-existing redo entry must remain available after no-op confirms");
            view.undo(cx);
            assert_eq!(view.core.doc, doc_before);
            view.undo(cx);
            assert_eq!(view.core.doc, expected_undo_doc, "the pre-existing undo entry must remain available after no-op confirms");
            view.redo(cx);
            assert_eq!(view.core.doc, doc_before);
        });
    }

    #[gpui::test]
    fn writer_page_setup_one_margin_change_applies_and_preserves_unedited_precision(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Page setup body"), Block::text("Second paragraph")], ..Default::default() };
        let setup = precise_page_setup();
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, setup, window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, setup_before, generation_before) = view.update(cx, |view, _| {
            (view.core.doc.clone(), view.page_setup().clone(), view.core.generation)
        });

        open_page_setup_dialog(&view, cx);
        let displayed_top = view.update(cx, |view, cx| {
            view.dialogs.read(cx).field(super::dialogs::FieldSlot::TopCm).read(cx).text.clone()
        });
        assert_eq!(displayed_top, "3.17");
        cx.simulate_input("4");
        draw_scroll_field(cx);
        let edited_top = view.update(cx, |view, cx| {
            view.dialogs.read(cx).field(super::dialogs::FieldSlot::TopCm).read(cx).text.clone()
        });
        assert_eq!(edited_top, "4");
        cx.simulate_keystrokes("enter");
        draw_scroll_field(cx);

        let mut expected_setup = setup_before;
        expected_setup.margins.top = mm_to_px(40.);
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, doc_before);
            assert_eq!(view.page_setup(), &expected_setup);
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
            assert_eq!(view.core.generation, generation_before + 1);
            assert!(view.core.dirty, "a real Page Setup edit must participate in Core history");
            assert!(view.dirty_flag.get(), "a real Page Setup edit must mark the view dirty");
        });
    }

    #[gpui::test]
    fn writer_page_setup_rejects_rounded_margin_overflow_without_mutating_state(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let first = Block::text("Page setup validation history baseline");
        let first_id = first.id;
        let doc = Document { blocks: vec![first, Block::text("Second paragraph")], ..Default::default() };
        let mut setup = precise_page_setup();
        setup.paper = crate::page::Paper::A4;
        setup.portrait = true;
        setup.margins.left = mm_to_px(104.94);
        setup.margins.right = mm_to_px(10.);
        let (view, cx) = cx.add_window_view(move |window, cx| {
            let mut view = WriterView::build(doc, None, setup, window, cx);
            view.core.sel = Selection::caret(Pos::new(first_id, view.core.text_of(first_id).unwrap().text.len()));
            view.core.insert_text(" A");
            view.core.break_coalescing();
            view.core.insert_text(" B");
            assert!(view.core.undo());
            view.core.dirty = false;
            view.dirty_flag.set(false);
            view
        });
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, setup_before, generation_before) = view.update(cx, |view, _| {
            (view.core.doc.clone(), view.page_setup().clone(), view.core.generation)
        });
        let history_before = view.update(cx, |view, _| view.core.clone());
        let mut expected_undo = history_before.clone();
        assert!(expected_undo.undo());
        let expected_undo_doc = expected_undo.doc;
        let mut expected_redo = history_before;
        assert!(expected_redo.redo());
        let expected_redo_doc = expected_redo.doc;

        open_page_setup_dialog(&view, cx);
        let displayed_left = view.update(cx, |view, cx| {
            view.dialogs.read(cx).field(super::dialogs::FieldSlot::LeftCm).read(cx).text.clone()
        });
        assert_eq!(displayed_left, "10.49");
        for _ in 0..3 { cx.simulate_keystrokes("tab"); }
        cx.simulate_input("10.508");
        draw_scroll_field(cx);
        let drafted_right = view.update(cx, |view, cx| {
            view.dialogs.read(cx).field(super::dialogs::FieldSlot::RightCm).read(cx).text.clone()
        });
        assert_eq!(drafted_right, "10.508");
        click_dialog_control(cx, "dlg-ok");

        let (dialog_active, validation_error, retained_right) = view.update(cx, |view, cx| {
            let dialogs = view.dialogs.read(cx);
            (
                dialogs.active.is_some(),
                matches!(dialogs.active.as_ref(), Some(super::dialogs::Dialog::PageSetup(p)) if p.error.is_some()),
                dialogs.field(super::dialogs::FieldSlot::RightCm).read(cx).text.clone(),
            )
        });
        assert!(dialog_active, "a margin that exceeds the final A4 width must keep Page Setup open");
        assert!(validation_error, "the rejected margin draft must show a validation error");
        assert_eq!(retained_right, "10.508", "validation must retain the draft for correction");
        assert_page_setup_unchanged(&view, cx, &doc_before, &setup_before, None, generation_before);

        view.update(cx, |view, cx| {
            view.redo(cx);
            assert_eq!(view.core.doc, expected_redo_doc, "the pre-existing redo entry must survive rejected validation");
            view.undo(cx);
            assert_eq!(view.core.doc, doc_before);
            view.undo(cx);
            assert_eq!(view.core.doc, expected_undo_doc, "the pre-existing undo entry must survive rejected validation");
            view.redo(cx);
            assert_eq!(view.core.doc, doc_before);
        });
    }

    #[gpui::test]
    fn writer_page_setup_accepts_just_fitting_margin_after_display_rounding(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Just-fitting margins")], ..Default::default() };
        let mut setup = precise_page_setup();
        setup.margins.left = mm_to_px(104.96);
        setup.margins.right = mm_to_px(10.);
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, setup, window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, setup_before, generation_before) = view.update(cx, |view, _| {
            (view.core.doc.clone(), view.page_setup().clone(), view.core.generation)
        });

        open_page_setup_dialog(&view, cx);
        let displayed_left = view.update(cx, |view, cx| {
            view.dialogs.read(cx).field(super::dialogs::FieldSlot::LeftCm).read(cx).text.clone()
        });
        assert_eq!(displayed_left, "10.5");
        for _ in 0..3 { cx.simulate_keystrokes("tab"); }
        cx.simulate_input("10.50");
        draw_scroll_field(cx);
        let drafted_right = view.update(cx, |view, cx| {
            view.dialogs.read(cx).field(super::dialogs::FieldSlot::RightCm).read(cx).text.clone()
        });
        assert_eq!(drafted_right, "10.50");
        click_dialog_control(cx, "dlg-ok");

        let mut expected_setup = setup_before;
        expected_setup.margins.right = mm_to_px(105.);
        assert!(!view.update(cx, |view, cx| view.dialogs.read(cx).active.is_some()));
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, doc_before);
            assert_eq!(view.page_setup(), &expected_setup);
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
            assert_eq!(view.core.generation, generation_before + 1);
            assert!(view.core.dirty, "a valid Page Setup edit must participate in Core history");
            assert!(view.dirty_flag.get(), "a valid near-boundary margin edit must apply");
        });
    }

    #[gpui::test]
    fn writer_page_setup_checks_unchanged_custom_paper_dimensions(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Unchanged custom paper fit")], ..Default::default() };
        let mut setup = precise_page_setup();
        setup.margins.left = mm_to_px(105.051);
        setup.margins.right = mm_to_px(105.051);
        let custom = Some((210.123, 297.321));
        let (view, cx) = cx.add_window_view(move |window, cx| {
            let mut view = WriterView::build(doc, None, setup, window, cx);
            set_page_setup_test_state(&mut view, custom);
            view
        });
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, setup_before, generation_before) = view.update(cx, |view, _| {
            (view.core.doc.clone(), view.page_setup().clone(), view.core.generation)
        });

        open_page_setup_dialog(&view, cx);
        let (displayed_left, displayed_right, displayed_width) = view.update(cx, |view, cx| {
            let dialogs = view.dialogs.read(cx);
            (
                dialogs.field(super::dialogs::FieldSlot::LeftCm).read(cx).text.clone(),
                dialogs.field(super::dialogs::FieldSlot::RightCm).read(cx).text.clone(),
                dialogs.field(super::dialogs::FieldSlot::PaperW).read(cx).text.clone(),
            )
        });
        assert_eq!((displayed_left.as_str(), displayed_right.as_str(), displayed_width.as_str()), ("10.51", "10.51", "21.01"));
        click_dialog_control(cx, "dlg-ok");

        assert!(!view.update(cx, |view, cx| view.dialogs.read(cx).active.is_some()));
        assert_page_setup_unchanged(&view, cx, &doc_before, &setup_before, custom, generation_before);
    }

    #[gpui::test]
    fn writer_page_setup_checks_dimensions_without_near_preset_snapping(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Nearest preset fit")], ..Default::default() };
        let mut setup = precise_page_setup();
        setup.paper = crate::page::Paper::Letter;
        setup.margins.left = mm_to_px(104.9);
        setup.margins.right = mm_to_px(104.9);
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, setup, window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, setup_before, generation_before) = view.update(cx, |view, _| {
            (view.core.doc.clone(), view.page_setup().clone(), view.core.generation)
        });

        open_page_setup_dialog(&view, cx);
        for _ in 0..4 { cx.simulate_keystrokes("tab"); }
        cx.simulate_input("20.96");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("29.7");
        draw_scroll_field(cx);
        let (drafted_width, drafted_height) = view.update(cx, |view, cx| {
            let dialogs = view.dialogs.read(cx);
            (
                dialogs.field(super::dialogs::FieldSlot::PaperW).read(cx).text.clone(),
                dialogs.field(super::dialogs::FieldSlot::PaperH).read(cx).text.clone(),
            )
        });
        assert_eq!((drafted_width.as_str(), drafted_height.as_str()), ("20.96", "29.7"));
        click_dialog_control(cx, "dlg-ok");

        assert!(view.update(cx, |view, cx| view.dialogs.read(cx).active.is_some()));
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, doc_before);
            assert_eq!(view.page_setup(), &setup_before);
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
            assert_eq!(view.core.generation, generation_before);
            assert!(!view.core.dirty);
            assert!(!view.dirty_flag.get());
        });
        click_dialog_control(cx, "dlg-cancel");
    }

    #[gpui::test]
    fn writer_page_setup_uses_landscape_short_dimension_for_margin_fit(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Landscape margin fit")], ..Default::default() };
        let mut setup = precise_page_setup();
        setup.margins.top = mm_to_px(104.94);
        setup.margins.bottom = mm_to_px(10.);
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, setup, window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, setup_before, generation_before) = view.update(cx, |view, _| {
            (view.core.doc.clone(), view.page_setup().clone(), view.core.generation)
        });

        open_page_setup_dialog(&view, cx);
        let displayed_top = view.update(cx, |view, cx| {
            view.dialogs.read(cx).field(super::dialogs::FieldSlot::TopCm).read(cx).text.clone()
        });
        assert_eq!(displayed_top, "10.49");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("10.508");
        draw_scroll_field(cx);
        click_dialog_control(cx, "dlg-ps-landscape");
        click_dialog_control(cx, "dlg-ok");

        let (dialog_active, validation_error, retained_bottom) = view.update(cx, |view, cx| {
            let dialogs = view.dialogs.read(cx);
            (
                dialogs.active.is_some(),
                matches!(dialogs.active.as_ref(), Some(super::dialogs::Dialog::PageSetup(p)) if p.error.is_some()),
                dialogs.field(super::dialogs::FieldSlot::BottomCm).read(cx).text.clone(),
            )
        });
        assert!(dialog_active, "landscape must fit against its final short paper dimension");
        assert!(validation_error);
        assert_eq!(retained_bottom, "10.508");
        assert_page_setup_unchanged(&view, cx, &doc_before, &setup_before, None, generation_before);
    }

    #[gpui::test]
    fn writer_page_setup_orientation_change_is_applied(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Orientation baseline")], ..Default::default() };
        let setup = precise_page_setup();
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, setup, window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, generation_before) = view.update(cx, |view, _| (view.core.doc.clone(), view.core.generation));
        let mut expected_setup = view.update(cx, |view, _| view.page_setup().clone());
        expected_setup.portrait = false;

        open_page_setup_dialog(&view, cx);
        click_dialog_control(cx, "dlg-ps-landscape");
        click_dialog_control(cx, "dlg-ok");
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, doc_before);
            assert_eq!(view.page_setup(), &expected_setup, "orientation-only changes must not be swallowed by the no-op guard");
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
            assert_eq!(view.core.generation, generation_before + 1);
            assert!(view.core.dirty, "an orientation edit must participate in Core history");
            assert!(view.dirty_flag.get());
        });
    }

    #[gpui::test]
    fn writer_page_setup_header_placement_change_preserves_unchanged_footer(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Header placement baseline")], ..Default::default() };
        let setup = precise_page_setup();
        let original_footer = setup.footer.clone();
        let mut expected_setup = setup.clone();
        expected_setup.header.align = "right".into();
        expected_setup.header.page_number = false;
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, setup, window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, generation_before) = view.update(cx, |view, _| (view.core.doc.clone(), view.core.generation));

        open_page_setup_dialog(&view, cx);
        scroll_page_setup_to_control(cx, "dlg-ps-hplace");
        click_dialog_control(cx, "dlg-ps-hplace");
        click_dialog_control(cx, "dlg-ok");
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, doc_before);
            assert_eq!(view.page_setup(), &expected_setup);
            assert_eq!(view.page_setup().footer, original_footer, "changing header placement must preserve the full footer metadata");
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
            assert_eq!(view.core.generation, generation_before + 1);
            assert!(view.core.dirty, "a header placement edit must participate in Core history");
            assert!(view.dirty_flag.get());
        });
    }

    #[gpui::test]
    fn writer_page_setup_footer_placement_change_preserves_unchanged_header(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Footer placement baseline")], ..Default::default() };
        let setup = precise_page_setup();
        let original_header = setup.header.clone();
        let mut expected_setup = setup.clone();
        expected_setup.footer.align = "left".into();
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, setup, window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, generation_before) = view.update(cx, |view, _| (view.core.doc.clone(), view.core.generation));

        open_page_setup_dialog(&view, cx);
        scroll_page_setup_to_control(cx, "dlg-ps-fplace");
        click_dialog_control(cx, "dlg-ps-fplace");
        click_dialog_control(cx, "dlg-ok");
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, doc_before);
            assert_eq!(view.page_setup(), &expected_setup);
            assert_eq!(view.page_setup().header, original_header, "changing footer placement must preserve the full header metadata");
            assert_eq!(view.core.page_state().custom_paper_mm(), None);
            assert_eq!(view.core.generation, generation_before + 1);
            assert!(view.core.dirty, "a footer placement edit must participate in Core history");
            assert!(view.dirty_flag.get());
        });
    }

    #[gpui::test]
    fn writer_page_setup_noop_preserves_custom_dimensions_near_a_preset(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Custom paper baseline")], ..Default::default() };
        let setup = precise_page_setup();
        let custom = Some((210.123, 297.321));
        let (view, cx) = cx.add_window_view(move |window, cx| {
            let mut view = WriterView::build(doc, None, setup, window, cx);
            set_page_setup_test_state(&mut view, custom);
            view
        });
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, setup_before, generation_before) = view.update(cx, |view, _| {
            (view.core.doc.clone(), view.page_setup().clone(), view.core.generation)
        });

        open_page_setup_dialog(&view, cx);
        let (displayed_width, displayed_height) = view.update(cx, |view, cx| {
            let dialogs = view.dialogs.read(cx);
            (
                dialogs.field(super::dialogs::FieldSlot::PaperW).read(cx).text.clone(),
                dialogs.field(super::dialogs::FieldSlot::PaperH).read(cx).text.clone(),
            )
        });
        assert_eq!((displayed_width.as_str(), displayed_height.as_str()), ("21.01", "29.73"));
        click_dialog_control(cx, "dlg-ok");
        assert_page_setup_unchanged(&view, cx, &doc_before, &setup_before, custom, generation_before);
    }

    fn assert_large_custom_paper_survives_page_setup_edits(cx: &mut TestAppContext, custom: (f32, f32)) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Large custom paper baseline")], ..Default::default() };
        let mut setup = precise_page_setup();
        setup.custom_paper_mm = Some(custom);
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, setup, window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, setup_before, generation_before) = view.update(cx, |view, _| {
            (view.core.doc.clone(), view.page_setup().clone(), view.core.generation)
        });

        open_page_setup_dialog(&view, cx);
        click_dialog_control(cx, "dlg-ok");
        assert_page_setup_unchanged(&view, cx, &doc_before, &setup_before, Some(custom), generation_before);

        let mut landscape = setup_before.clone();
        landscape.portrait = false;
        open_page_setup_dialog(&view, cx);
        click_dialog_control(cx, "dlg-ps-landscape");
        click_dialog_control(cx, "dlg-ok");
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, doc_before);
            assert_eq!(view.page_setup(), &landscape);
            assert_eq!(view.core.page_state().custom_paper_mm(), Some(custom));
            assert_eq!(view.core.generation, generation_before + 1);
        });

        open_page_setup_dialog(&view, cx);
        cx.simulate_input("4");
        cx.simulate_keystrokes("enter");
        draw_scroll_field(cx);
        landscape.margins.top = mm_to_px(40.);
        view.update(cx, |view, _| {
            assert_eq!(view.core.doc, doc_before);
            assert_eq!(view.page_setup(), &landscape);
            assert_eq!(view.core.page_state().custom_paper_mm(), Some(custom));
            assert_eq!(view.core.generation, generation_before + 2);
            assert!(view.core.dirty);
            assert!(view.dirty_flag.get());
        });
    }

    #[gpui::test]
    fn writer_page_setup_preserves_a2_dimensions_through_noop_orientation_and_margin_edits(cx: &mut TestAppContext) {
        assert_large_custom_paper_survives_page_setup_edits(cx, (420., 594.));
    }

    #[gpui::test]
    fn writer_page_setup_preserves_600x900_dimensions_through_noop_orientation_and_margin_edits(cx: &mut TestAppContext) {
        assert_large_custom_paper_survives_page_setup_edits(cx, (600., 900.));
    }

    #[gpui::test]
    fn writer_page_setup_cancel_and_escape_discard_edited_drafts(cx: &mut TestAppContext) {
        prepare_page_setup_test(cx);
        let doc = Document { blocks: vec![Block::text("Cancel baseline")], ..Default::default() };
        let setup = precise_page_setup();
        let (view, cx) = cx.add_window_view(move |window, cx| WriterView::build(doc, None, setup, window, cx));
        cx.simulate_resize(size(px(1600.), px(1200.)));
        draw_scroll_field(cx);
        let (doc_before, setup_before, generation_before) = view.update(cx, |view, _| {
            (view.core.doc.clone(), view.page_setup().clone(), view.core.generation)
        });

        open_page_setup_dialog(&view, cx);
        cx.simulate_input("4");
        draw_scroll_field(cx);
        click_dialog_control(cx, "dlg-cancel");
        assert_page_setup_unchanged(&view, cx, &doc_before, &setup_before, None, generation_before);

        open_page_setup_dialog(&view, cx);
        cx.simulate_input("4");
        cx.simulate_keystrokes("escape");
        draw_scroll_field(cx);
        assert_page_setup_unchanged(&view, cx, &doc_before, &setup_before, None, generation_before);
        assert!(!view.update(cx, |view, cx| view.dialogs.read(cx).active.is_some()));
    }

    #[gpui::test]
    fn office_window_r0_fixture_review_undo_refreshes_fluent_page_info(cx:&mut TestAppContext) {
        let _preferences=crate::settings::test_preferences_guard();
        let test_home=std::path::PathBuf::from(std::env::var_os("PURE_OFFICE_HOME").expect("PURE_OFFICE_HOME must isolate Writer test data"));
        assert_eq!(crate::office::app_dir(),test_home,"Writer test data must use its isolated home");
        let fixture=FixtureFile::new(include_bytes!("fixtures/r0-tokens.docx"));
        let (office,cx)=cx.add_window_view(crate::office::OfficeWindow::new);
        cx.simulate_resize(size(px(1000.),px(800.)));
        let (window_id,viewport,scale)=cx.update(|window,_|(
            window.window_handle().window_id().as_u64(),
            window.viewport_size(),
            window.scale_factor(),
        ));
        println!("OFFICE_WINDOW id={window_id} requested_bounds=1000x800_GPUI_logical_pixels viewport={:.1}x{:.1}_logical_pixels scale_factor={scale:.3} native_geometry_or_CoreText_equivalence=false",f32::from(viewport.width),f32::from(viewport.height));

        cx.update(|window,app|office.update(app,|office,cx|office.open_path(fixture.0.clone(),window,cx)));
        cx.run_until_parked();
        let writer=cx.update(|_,app|office.read(app).active_writer_for_test());
        let office_id=format!("{:?}",office.entity_id());
        let document_id=format!("{:?}",writer.entity_id());
        let _status_capture=crate::office::status_test_capture::start(office_id.clone(),document_id.clone());
        writer.update(cx,|view,cx|{
            view.review_visible=true;
            view.set_zoom(0.78,cx);
        });
        let (source_path,has_source_package)=writer.update(cx,|view,_|(view.path.clone(),view.source_package.is_some()));
        println!("OFFICE_SOURCE=open_path->DocOpen::File path={} office={} writer={} embedded_fixture_bytes={} source_path_matches={} source_package_retained={} review_visible=true zoom=0.78 text_system=TestPlatform_NoOpTextSystem",fixture.0.display(),office_id,document_id,include_bytes!("fixtures/r0-tokens.docx").len(),source_path.as_deref()==Some(fixture.0.as_path()),has_source_package);

        let (initial_draws,initial_settled)=settle_pending_frames(cx,"initial-layout");
        let pre_navigation=writer.update(cx,|view,_|writer_stage(view));
        let measured_page_info=stable_page_info(cx,&writer);
        let pre_navigation_status=crate::office::status_test_capture::last();
        report_stage("initial-layout",&pre_navigation,Some(measured_page_info),pre_navigation_status.as_ref(),Some(initial_settled));
        let (top_level_tables,cell_paragraphs)=top_level_table_cell_paragraphs(&pre_navigation.document);
        let initial_spans=tracked_span_count(&pre_navigation.document.blocks);
        assert_eq!(top_level_tables,1,"fixture must import one top-level table");
        assert_eq!(cell_paragraphs,vec![12],"fixture must import the original table's twelve cell paragraphs");
        assert_eq!(initial_spans,48,"fixture must import the original 48 tracked spans");
        assert!(source_path.as_deref()==Some(fixture.0.as_path())&&has_source_package,"OfficeWindow must retain the actual DocOpen::File source package");

        let mut navigation_settled=true;
        if measured_page_info.1>1 {
            writer.update(cx,|view,cx|view.goto_page(measured_page_info.1-1,cx));
            let (_,settled)=settle_pending_frames(cx,"navigate-to-measured-last-page");
            navigation_settled=settled;
        }
        let initial=writer.update(cx,|view,_|writer_stage(view));
        let initial_page_info=stable_page_info(cx,&writer);
        let initial_status=crate::office::status_test_capture::last();
        report_stage("initial",&initial,Some(initial_page_info),initial_status.as_ref(),Some(initial_settled&&navigation_settled));
        println!("OFFICE_INITIAL measured_pages={} moved_to_last_page={} resulting_page_info={:?} status_seq={:?}",measured_page_info.1,measured_page_info.1>1,initial_page_info,initial_status.as_ref().map(|sample|sample.seq));

        println!("OFFICE_WRITER_ENTRY=WriterView::review_all(true)");
        let (before_review,before_review_status,review_entry,review_entry_status)=writer.update(cx,|view,cx|{
            let before=writer_stage(view);
            let before_status=crate::office::status_test_capture::last();
            view.review_all(true,cx);
            let entry=writer_stage(view);
            let entry_status=crate::office::status_test_capture::last();
            (before,before_status,entry,entry_status)
        });
        report_stage("before-review",&before_review,None,before_review_status.as_ref(),None);
        report_stage("review-entry",&review_entry,None,review_entry_status.as_ref(),None);
        let (accepted_draws,accepted_settled)=settle_pending_frames(cx,"review");
        let accepted=writer.update(cx,|view,_|writer_stage(view));
        let accepted_page_info=stable_page_info(cx,&writer);
        let accepted_status=crate::office::status_test_capture::last();
        report_stage("accepted-stable",&accepted,Some(accepted_page_info),accepted_status.as_ref(),Some(accepted_settled));

        println!("OFFICE_WRITER_ENTRY=WriterView::undo");
        let (before_undo,before_undo_status,undo_entry,undo_entry_status)=writer.update(cx,|view,cx|{
            let before=writer_stage(view);
            let before_status=crate::office::status_test_capture::last();
            WriterView::undo(view,cx);
            let entry=writer_stage(view);
            let entry_status=crate::office::status_test_capture::last();
            (before,before_status,entry,entry_status)
        });
        report_stage("before-undo",&before_undo,None,before_undo_status.as_ref(),None);
        report_stage("undo-entry",&undo_entry,None,undo_entry_status.as_ref(),None);
        let (undo_draws,undo_settled)=settle_pending_frames(cx,"undo");
        let undone=writer.update(cx,|view,_|writer_stage(view));
        let undone_page_info=stable_page_info(cx,&writer);
        let undo_status=crate::office::status_test_capture::last();
        report_stage("undone-stable",&undone,Some(undone_page_info),undo_status.as_ref(),Some(undo_settled));

        let initial_status_matches=status_matches(initial_status.as_ref(),initial_page_info);
        let accepted_status_matches=status_matches(accepted_status.as_ref(),accepted_page_info);
        let undo_status_matches=status_matches(undo_status.as_ref(),undone_page_info);
        let status_identities_match=status_targets(initial_status.as_ref(),&office_id,&document_id)&&status_targets(accepted_status.as_ref(),&office_id,&document_id)&&status_targets(undo_status.as_ref(),&office_id,&document_id);
        let accepted_status_advanced=accepted_status.as_ref().zip(before_review_status.as_ref()).is_some_and(|(after,before)|after.seq>before.seq);
        let undo_status_advanced=undo_status.as_ref().zip(before_undo_status.as_ref()).is_some_and(|(after,before)|after.seq>before.seq);
        let accepted_changed=initial.document!=accepted.document;
        let accepted_has_no_tracked_spans=tracked_span_count(&accepted.document.blocks)==0;
        let total_page_changed=initial_page_info.1!=accepted_page_info.1;
        let current_page_changed=initial_page_info.0!=accepted_page_info.0;
        let current_page_scenario=initial_page_info.1>1;
        let current_page_covered=!current_page_scenario||current_page_changed;
        let document_eq=initial.document==undone.document;
        let setup_eq=initial.setup==undone.setup;
        let page_info_initial_restored=initial_page_info==undone_page_info;
        let layout_eq=initial.layout==undone.layout;
        let document_diffs=if document_eq {Vec::new()} else {vec![debug_diff("document",&initial.document,&undone.document)]};
        let setup_diffs=if setup_eq {Vec::new()} else {vec![debug_diff("page_setup",&initial.setup,&undone.setup)]};
        let layout_diffs=layout_differences(&initial.layout,&undone.layout);
        let frame_stability=initial_settled&&navigation_settled&&accepted_settled&&undo_settled;
        println!("OFFICE_FINAL initial_status_matches={} accepted_status_matches={} undo_status_matches={} status_identities_match={} accepted_status_advanced={} undo_status_advanced={} accepted_changed={} accepted_no_tracked_spans={} total_page_changed={} current_page_scenario={} current_page_changed={} current_page_covered={} document_eq={} page_setup_eq={} page_info_initial_restored={} layout_eq={} frames_stable={} initial_page_info={:?} accepted_page_info={:?} undone_page_info={:?} initial_pages={} accepted_pages={} undone_pages={} additional_draws={{initial:{initial_draws},accepted:{accepted_draws},undo:{undo_draws}}} document_diff_count={} setup_diff_count={} layout_diff_count={}",
            initial_status_matches,accepted_status_matches,undo_status_matches,status_identities_match,accepted_status_advanced,undo_status_advanced,accepted_changed,accepted_has_no_tracked_spans,total_page_changed,current_page_scenario,current_page_changed,current_page_covered,document_eq,setup_eq,page_info_initial_restored,layout_eq,frame_stability,initial_page_info,accepted_page_info,undone_page_info,initial.layout.pages.len(),accepted.layout.pages.len(),undone.layout.pages.len(),document_diffs.len(),setup_diffs.len(),layout_diffs.len());
        for diff in &document_diffs {println!("WRITER_DOCUMENT_DIFF {diff}");}
        for diff in &setup_diffs {println!("WRITER_SETUP_DIFF {diff}");}
        for diff in &layout_diffs {println!("WRITER_LAYOUT_DIFF {diff}");}
        assert!(initial_status_matches&&accepted_status_matches&&undo_status_matches&&status_identities_match&&accepted_status_advanced&&undo_status_advanced
            &&accepted_changed&&accepted_has_no_tracked_spans&&total_page_changed&&current_page_covered&&document_eq&&setup_eq&&layout_eq&&frame_stability,
            "natural Fluent page status must match the stable Writer page_info after review/undo; see OFFICE_STAGE, OFFICE_FINAL, and *_DIFF output");
    }

    /// 便签 / 批注 body (PDF note dialog): the field fills its 72px box, so a
    /// click below the text line focuses it too (it used to fill one line).
    #[gpui::test]
    fn comment_body_click_below_the_text_line_focuses_the_field(cx: &mut TestAppContext) {
        use gpui::Focusable;
        cx.update(crate::input::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(Document::default(), None, Default::default(), window, cx));
        cx.simulate_resize(size(px(1000.), px(800.)));
        cx.update(|window, app| view.update(app, |view, cx| view.dialogs.update(cx, |d, cx| d.open_comment_edit("pdf-note", "", window, cx))));
        cx.update(|window, app| window.draw(app).clear());
        let body = cx.debug_bounds("dlg-comment-body").unwrap();
        assert!(body.size.height > px(60.), "{body:?}");
        let field = view.update(cx, |view, cx| view.dialogs.read(cx).field(dialogs::FieldSlot::Comment).clone());
        cx.update(|window, app| view.read(app).focus.focus(window));
        cx.update(|window, app| assert!(!field.read(app).focus_handle(app).is_focused(window)));
        cx.simulate_click(point(body.center().x, body.bottom() - px(8.)), Modifiers::default());
        cx.update(|window, app| assert!(field.read(app).focus_handle(app).is_focused(window)));
        cx.simulate_input("便签");
        assert_eq!(field.read_with(cx, |f, _| f.text.clone()), "便签");
    }
}

#[cfg(test)]
mod date_tests {
    #[test]
    fn inserted_date_is_today_not_shifted_by_epoch_offsets() {
        // Noon UTC stays the same date for any offset within ±12 h.
        let noon = pureoffice_core::time::days_from_civil(2026, 12, 21) * 86_400 + 43_200;
        assert_eq!(super::date_text(noon as u64), "2026-12-21");
        let leap = pureoffice_core::time::days_from_civil(2028, 2, 29) * 86_400 + 43_200;
        assert_eq!(super::date_text(leap as u64), "2028-02-29");
    }
}
