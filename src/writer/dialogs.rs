//! The Writer's modal dialogs: overlays matching the reference
//! implementation (`src/writer/dialogs.rs` in the binary, with `Dialog`,
//! `render_dialog`, `open_page_setup`, `open_table_dialog`, …).
//!
//! Every dialog is an overlay drawn by [`Dialogs`] (render it on top of the
//! page surface, inside the writer's root element). The host owns all
//! `TextField` entities up front and emits a single [`DialogEvent::Result`]
//! carrying a [`DialogResult`] when the user confirms; `ESC` / clicking the
//! scrim emits `DialogEvent::Cancelled`. `WriterView` opens a dialog with the
//! `open_*` methods, subscribes once, applies the result to the document,
//! then ignores what it doesn't need.
//!
//! The find/replace strip is NOT a modal — it is [`FindBar`], a separate
//! entity rendered docked under the ribbon (like `editor/find.rs`), that
//! streams [`FindEvent`]s while it stays open.

// The WriterView wiring lands with office-plan; until a caller exists the
// public API is unused on purpose.
#![allow(dead_code)]

mod find;
mod form;
mod forms;
mod panels;
mod symbols;
mod widgets;

use crate::input::{TextField, TextFieldEvent};
use crate::model::{Block, BlockKind};
use crate::page::{Margins, PageSetup, Paper};
use gpui::*;
use std::collections::HashMap;

#[allow(unused_imports)] // the API WriterView wires up (nothing imports it yet)
pub use find::{FindBar, FindEvent};
pub use form::{FormSpec, FormValues, Row};
#[allow(unused_imports)]
pub use forms::*;
#[allow(unused_imports)]
pub use panels::*;
#[allow(unused_imports)]
pub use symbols::*;
use widgets::render_host;

actions!(writer_dialog, [DialogConfirm, DialogCancel, DialogTab, DialogShiftTab]);

/// Register the dialog keys (enter / escape / tab). Called once by the app
/// wiring alongside `crate::input::bind_keys`.
pub fn bind_keys(cx: &mut App) {
    let c = Some("WriterDialog");
    cx.bind_keys([
        KeyBinding::new("enter", DialogConfirm, c),
        KeyBinding::new("escape", DialogCancel, c),
        KeyBinding::new("tab", DialogTab, c),
        KeyBinding::new("shift-tab", DialogShiftTab, c),
    ]);
}

// ------------------------------------------------------------------ results

/// What a dialog leaves behind when confirmed. The variants carry already
/// validated, already converted data — `WriterView` maps it onto the
/// document model (marks, `PageSetup`, DocxXML blocks) at its own
/// integration point.
#[derive(Clone, Debug)]
pub enum DialogResult {
    /// 页面设置: full page geometry; `custom_paper_mm` is `Some` when the
    /// user typed a 纸张宽度/高度 that matches no preset. The writer keeps
    /// it in runtime page state for reopening the dialog; it is not serialized
    /// to DOCX or recovery, while `PageSetup.paper` keeps the current preset.
    PageSetup { setup: PageSetup, custom_paper_mm: Option<(f32, f32)> },
    /// 字体与字形效果: only non-`None` fields change.
    FontStyle(FontStyleResult),
    /// 段落 (the binary's `open_para_dialog`): only non-`None` fields change.
    Paragraph(ParaResult),
    /// 插入表格: rows × cols (validated 1..=200 × 1..=40).
    InsertTable { rows: usize, cols: usize },
    /// 插入公式: LaTeX source, `display` = 独立成行.
    InsertEquation { latex: String, display: bool },
    /// 超链接: target + text to insert when nothing was selected.
    InsertLink { url: String, text: String },
    /// 插入批注: comment text (+ the captured date, for display).
    InsertComment { text: String, date: String },
    /// 编辑批注: new text for the comment `id`.
    EditComment { id: String, text: String },
    /// 图片题注.
    InsertCaption { text: String },
    /// 页眉和页脚.
    HeaderFooter(HeaderFooterResult),
    /// 插入目录: 标题级别深度 1-3.
    InsertToc { levels: usize },
    /// 从模板新建: the chosen template id (`builtin_templates` or the
    /// caller-supplied list).
    FromTemplate { id: SharedString },
    TrackingAuthor(String),
    /// 插入 › 符号: the text to insert at the caret.
    InsertSymbol(String),
    /// A declared form (`Dialogs::open_form`): values keyed by row.
    Form(FormValues),
}

/// Event the [`Dialogs`] host emits.
#[derive(Clone, Debug)]
pub enum DialogEvent {
    /// The user pressed 确定 / Enter and the fields validated.
    Result(DialogResult),
    /// ESC, 取消, the close disc or the scrim.
    Cancelled,
}

// ------------------------------------------------------------------ dialog

/// The opened dialog. Field slots are opaque indices into
/// [`Dialogs::field`]; the per-dialog structs hold toggles and seeded
/// document state only.
#[derive(Clone)]
pub enum Dialog {
    PageSetup(PageSetupDialog),
    FontStyle(FontStyleDialog),
    Paragraph(ParagraphDialog),
    TableSize,
    TableGrid,
    Equation(EquationDialog),
    WordCount(WordCounts),
    Link(LinkDialog),
    Comment(CommentDialog),
    EditComment(CommentDialog),
    Caption(CaptionDialog),
    HeaderFooter(HeaderFooterDialog),
    TocLevel(TocLevelDialog),
    About(AboutInfo),
    FromTemplate(TemplateDialog),
    TrackingAuthor,
    Symbol(SymbolDialog),
    Form(form::FormDialog),
}

impl Dialog {
    fn kind(&self) -> DialogKind {
        use Dialog::*;
        match self {
            PageSetup(_) => DialogKind::PageSetup,
            FontStyle(_) => DialogKind::FontStyle,
            Paragraph(_) => DialogKind::Paragraph,
            TableSize => DialogKind::TableSize,
            TableGrid => DialogKind::TableGrid,
            Equation(_) => DialogKind::Equation,
            WordCount(_) => DialogKind::WordCount,
            Link(_) => DialogKind::Link,
            Comment(_) => DialogKind::Comment,
            EditComment(_) => DialogKind::EditComment,
            Caption(_) => DialogKind::Caption,
            HeaderFooter(_) => DialogKind::HeaderFooter,
            TocLevel(_) => DialogKind::TocLevel,
            About(_) => DialogKind::About,
            FromTemplate(_) => DialogKind::FromTemplate,
            TrackingAuthor => DialogKind::TrackingAuthor,
            Symbol(_) => DialogKind::Symbol,
            Form(_) => DialogKind::Form,
        }
    }

    fn error_slot(&mut self) -> Option<&mut Option<&'static str>> {
        use Dialog::*;
        match self {
            PageSetup(d) => Some(&mut d.error),
            FontStyle(d) => Some(&mut d.error),
            Paragraph(d) => Some(&mut d.error),
            Equation(d) => Some(&mut d.error),
            Link(d) => Some(&mut d.error),
            Comment(d) | EditComment(d) => Some(&mut d.error),
            Caption(d) => Some(&mut d.error),
            HeaderFooter(d) => Some(&mut d.error),
            TocLevel(d) => Some(&mut d.error),
            Symbol(d) => Some(&mut d.error),
            Form(d) => Some(&mut d.error),
            TableSize | TableGrid | WordCount(_) | About(_) | FromTemplate(_) | TrackingAuthor => None,
        }
    }
}

/// Stable ids for the dialog kinds (also element-id prefixes so the harness
/// can drive them: `dlg-pagesetup`, `dlg-ok`, `dlg-cancel`, …).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DialogKind {
    PageSetup,
    FontStyle,
    Paragraph,
    TableSize,
    TableGrid,
    Equation,
    WordCount,
    Link,
    Comment,
    EditComment,
    Caption,
    HeaderFooter,
    TocLevel,
    About,
    FromTemplate,
    TrackingAuthor,
    Symbol,
    Form,
}

impl DialogKind {
    pub fn id(&self) -> &'static str {
        use DialogKind::*;
        match self {
            PageSetup => "dlg-pagesetup",
            FontStyle => "dlg-font",
            Paragraph => "dlg-para",
            TableSize => "dlg-table",
            TableGrid => "dlg-tablegrid",
            Equation => "dlg-equation",
            WordCount => "dlg-wordcount",
            Link => "dlg-link",
            Comment => "dlg-comment",
            EditComment => "dlg-comment-edit",
            Caption => "dlg-caption",
            HeaderFooter => "dlg-hf",
            TocLevel => "dlg-toclevel",
            About => "dlg-about",
            FromTemplate => "dlg-fromtemplate",
            TrackingAuthor => "dlg-track-author",
            Symbol => "dlg-symbol",
            Form => "dlg-form",
        }
    }

    /// Field order for tab cycling and primary focus.
    fn fields(&self) -> &'static [FieldSlot] {
        use FieldSlot::*;
        match self {
            DialogKind::PageSetup => &[TopCm, BottomCm, LeftCm, RightCm, PaperW, PaperH, HeaderEdge, FooterEdge],
            DialogKind::FontStyle => &[FontName, FontSize, FontColor],
            DialogKind::Paragraph => &[ParaLeft, ParaRight, ParaFirst, ParaBefore, ParaAfter, ParaLine],
            DialogKind::TableSize => &[TableRows, TableCols],
            DialogKind::Equation => &[Equation],
            DialogKind::Link => &[LinkUrl, LinkText],
            DialogKind::Comment | DialogKind::EditComment => &[Comment],
            DialogKind::Caption => &[Caption],
            DialogKind::TrackingAuthor => &[TrackAuthor],
            DialogKind::HeaderFooter => &[HeaderText, FooterText],
            DialogKind::TableGrid | DialogKind::WordCount | DialogKind::TocLevel | DialogKind::About | DialogKind::FromTemplate | DialogKind::Symbol | DialogKind::Form => &[],
        }
    }
}

// ------------------------------------------------------------------ host

/// Owns the open dialog, every `TextField` it uses and the focus/key
/// handling. `WriterView` keeps one of these next to its editor state:
///
/// ```ignore
/// let dialogs = cx.new(|cx| Dialogs::new(window, cx));
/// cx.subscribe_in(&dialogs, window, |w, _, ev, window, cx| match ev {
///     DialogEvent::Result(r) => w.apply_dialog(r.clone(), window, cx),
///     DialogEvent::Cancelled => w.close_dialog(window, cx),
/// });
/// ```
pub struct Dialogs {
    pub active: Option<Dialog>,
    /// All field entities, addressed by `FieldSlot`.
    fields: HashMap<FieldSlot, Entity<TextField>>,
    /// Anchor (px from the writer view's top-left) of the table-grid
    /// popover — it's a popover, not a modal.
    pub grid_anchor: Point<Pixels>,
    /// Hovered (rows, cols) of the 10×10 grid; drives the highlight + the
    /// `N 行 × M 列 表格` caption.
    pub grid_hover: (usize, usize),
    /// Whose accent the primary button and selections use (文字 / PDF).
    pub family: pureoffice_opc::Family,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    /// The open form's field subscriptions (replaced on every `open_form`).
    form_subs: Vec<Subscription>,
}

impl EventEmitter<DialogEvent> for Dialogs {}

impl Focusable for Dialogs {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Dialogs {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let mut fields = HashMap::new();
        let mut subs = vec![];
        for slot in FieldSlot::ALL {
            let slot = *slot;
            // TextField bakes Theme tokens in at construction; build them
            // under the Writer's forced-light override (render re-applies it).
            let f = cx.new(|cx| crate::theme::light(|| {
                let mut f = TextField::new(slot.placeholder(), cx);
                f.size = 13.;
                f.line_height = 20.;
                f.tab_events = true;
                if matches!(slot, FieldSlot::Comment | FieldSlot::HeaderText | FieldSlot::FooterText) {
                    f.multiline = true;
                }
                if matches!(slot, FieldSlot::FontSize | FieldSlot::TableRows | FieldSlot::TableCols) {
                    f.digits = true;
                }
                f
            }));
            // Field events collapse into dialog semantics — the active
            // dialog decides what each one means.
            subs.push(cx.subscribe_in(&f, window, move |this, _, ev: &TextFieldEvent, window, cx| {
                this.on_field_event(slot, ev, window, cx);
            }));
            fields.insert(slot, f);
        }
        Dialogs { active: None, fields, grid_anchor: point(px(0.), px(0.)), grid_hover: (1, 1), family: pureoffice_opc::Family::Writer, focus, _subs: subs, form_subs: vec![] }
    }

    /// The field entity for a slot.
    pub fn field(&self, slot: FieldSlot) -> &Entity<TextField> {
        self.fields.get(&slot).expect("field slot exists")
    }

    /// Field contents, trimmed.
    fn text(&self, slot: FieldSlot, cx: &App) -> String {
        self.field(slot).read(cx).text.trim().to_string()
    }

    fn set_text(&self, slot: FieldSlot, s: impl AsRef<str>, cx: &mut Context<Self>) {
        let s = s.as_ref().to_string();
        self.field(slot).update(cx, |f, cx| f.set_text(&s, cx));
    }

    /// Open a dialog: seeds its fields, focuses the first one (or the dialog
    /// shell for read-only ones) and notifies.
    fn open(&mut self, mut dialog: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = dialog.error_slot() {
            *e = None;
        }
        dialog.seed(self, cx);
        if let Dialog::Comment(c) | Dialog::EditComment(c)=&dialog {
            self.field(FieldSlot::Comment).update(cx,|f,cx| {
                f.set_placeholder(if c.text_box { "文字内容" } else { "批注内容" },cx);
                f.wrap = c.text_box;
                f.set_scroll_y(c.text_box,cx);
            });
        }
        let first = dialog.kind().fields().first().copied();
        self.active = Some(dialog);
        if let Some(slot) = first {
            let f = self.field(slot).clone();
            window.focus(&f.focus_handle(cx));
            f.update(cx, |f, cx| {
                f.select_all_text(cx);
                if f.scroll_y { f.reset_scroll(cx); }
            });
        } else {
            window.focus(&self.focus);
        }
        // Opened by a press on the page (placing a note, a double-clicked
        // equation): the page under it would take the keyboard back.
        window.prevent_default();
        cx.notify();
    }

    /// Close and emit `Cancelled` — WriterView restores its editor focus.
    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active = None;
        window.focus(&self.focus);
        cx.emit(DialogEvent::Cancelled);
        cx.notify();
    }

    /// Emit a result and close (grid-cell and template clicks emit directly,
    /// skipping field validation).
    fn finish(&mut self, result: DialogResult, window: &mut Window, cx: &mut Context<Self>) {
        self.active = None;
        window.focus(&self.focus);
        cx.emit(DialogEvent::Result(result));
        cx.notify();
    }

    /// Validate the open dialog and emit `DialogEvent::Result` on success;
    /// on failure it stays open with the error string set (校验文案来自
    /// feature-map §7).
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.active.clone() else { return };
        if let Dialog::Form(_) = dialog { return self.confirm_form(None, window, cx); }
        match dialog.validate(self, window, cx) {
            Ok(result) => {
                self.active = None;
                window.focus(&self.focus);
                cx.emit(DialogEvent::Result(result));
            }
            Err(err) => {
                if let Some(e) = self.active.as_mut().and_then(|d| d.error_slot()) {
                    *e = Some(err);
                }
            }
        }
        cx.notify();
    }

    /// The error currently shown under the fields, if any.
    pub fn error(&self) -> Option<&'static str> {
        let mut d = self.active.clone()?;
        *d.error_slot()?
    }

    /// TextField events bubble up as dialog semantics: Enter confirms,
    /// ESC cancels, Tab walks the field order, edits clear errors and
    /// refresh live state (equation preview).
    fn on_field_event(&mut self, _slot: FieldSlot, ev: &TextFieldEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.active.is_none() {
            return;
        }
        match ev {
            TextFieldEvent::Submit | TextFieldEvent::ShiftSubmit => self.confirm(window, cx),
            TextFieldEvent::Cancel => self.cancel(window, cx),
            TextFieldEvent::Tab => self.focus_step(true, window, cx),
            TextFieldEvent::ShiftTab => self.focus_step(false, window, cx),
            TextFieldEvent::Changed => {
                if let Some(e) = self.active.as_mut().and_then(|d| d.error_slot()) {
                    *e = None;
                }
                cx.notify();
            }
            _ => {}
        }
    }

    /// Tab order walks only the fields the open dialog actually shows.
    fn focus_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self.active.as_ref().map(|d| d.kind()) else { return };
        let order = kind.fields();
        if order.is_empty() {
            return;
        }
        let at = order.iter().position(|s| self.field(*s).read(cx).is_focused(window)).unwrap_or(0);
        let next = if forward { (at + 1) % order.len() } else { (at + order.len() - 1) % order.len() };
        let f = self.field(order[next]).clone();
        window.focus(&f.focus_handle(cx));
        f.update(cx, |f, cx| f.select_all_text(cx));
        cx.notify();
    }

    /// Focus the primary field of the open dialog (harness/devtools entry).
    pub fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(slot) = self.active.as_ref().and_then(|d| d.kind().fields().first().copied()) {
            let f = self.field(slot).clone();
            window.focus(&f.focus_handle(cx));
        } else {
            window.focus(&self.focus);
        }
        cx.notify();
    }

    // ------------------------------------------------------------ openers
    //
    // One `open_*` per reference implementation entry point. Callers in
    // WriterView pass the document state they already hold; the dialog
    // never reaches back into the document itself.

    /// 页面设置 (7.1). `setup` is the live `PageSetup`; `custom_mm` is the
    /// writer's remembered custom paper size, if the user overrode it.
    pub fn open_page_setup(&mut self, setup: &PageSetup, custom_mm: Option<(f32, f32)>, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::PageSetup(PageSetupDialog::from_setup(setup, custom_mm)), window, cx);
    }

    /// 字体与字形效果 (7.2). `current` pre-fills the toggles from the
    /// caret's marks.
    pub fn open_font_dialog(&mut self, current: FontStyleResult, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::FontStyle(FontStyleDialog { current, ..Default::default() }), window, cx);
    }

    /// 段落 (7.3, the binary's `open_para_dialog`). `current` seeds the
    /// indents and spacing of the paragraph under the caret.
    pub fn open_para_dialog(&mut self, current: ParaResult, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::Paragraph(ParagraphDialog { current, ..Default::default() }), window, cx);
    }

    /// 插入表格… (7.4): the full 行数/列数 dialog.
    pub fn open_table_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::TableSize, window, cx);
    }

    /// The 10×10 pick grid (7.4). Renders as a popover at `anchor` — under
    /// the 表格 ribbon button — not a modal.
    pub fn open_table_grid(&mut self, anchor: Point<Pixels>, cx: &mut Context<Self>) {
        self.active = Some(Dialog::TableGrid);
        self.grid_anchor = anchor;
        cx.notify();
    }

    /// 插入公式 (7.5). `latex` and `display` pre-fill when editing an existing formula.
    pub fn open_equation_dialog(&mut self, latex: &str, display: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::Equation(EquationDialog { latex: latex.to_string(), display, ..Default::default() }), window, cx);
    }

    /// 字数统计 (7.7) — a read-only card, 关闭 only.
    pub fn open_word_count(&mut self, counts: WordCounts, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::WordCount(counts), window, cx);
    }

    /// 字数统计 helper: counts over a DocxXML block tree (children and
    /// table cells included). `pages` comes from `layout::Pages::len()`
    /// since pagination decides the printed page count. 字数 is the status
    /// bar's `blocks_word_count`; paragraph ends are not characters.
    pub fn count(doc_blocks: &[Block], pages: usize) -> WordCounts {
        fn walk(blocks: &[Block], c: &mut WordCounts) {
            for b in blocks {
                c.paragraphs += 1;
                c.chars_no_space += crate::docinfo::char_count(&b.text.text);
                c.chars += b.text.text.chars().filter(|ch| !matches!(ch, '\u{fffc}' | '\n')).count();
                walk(&b.children, c);
                if let BlockKind::Table(t) = &b.kind {
                    for cell in t.rows.iter().flatten() {
                        walk(&cell.blocks, c);
                    }
                }
            }
        }
        let mut c = WordCounts { pages, words: crate::docinfo::blocks_word_count(doc_blocks), ..Default::default() };
        walk(doc_blocks, &mut c);
        c
    }

    /// 超链接 (7.8). `selected_text` seeds 显示文字.
    pub fn open_link_dialog(&mut self, selected_text: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::Link(LinkDialog { selected: selected_text.map(str::to_string), ..Default::default() }), window, cx);
    }

    /// 插入批注 (7.9). WriterView validates a non-empty selection first and
    /// shows `请先选择要批注的文字` itself (the dialog only knows
    /// 批注内容 + 批注日期).
    pub fn open_comment_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::Comment(CommentDialog::default()), window, cx);
    }

    /// 编辑批注: `id` identifies the comment block, `text` its current body.
    pub fn open_comment_edit(&mut self, id: impl Into<String>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_comment_edit_with_date(id,text,"",window,cx);
    }

    pub fn open_comment_edit_with_date(&mut self,id:impl Into<String>,text:&str,date:&str,window:&mut Window,cx:&mut Context<Self>) {
        self.open(Dialog::EditComment(CommentDialog {id:id.into(),date:date.into(),existing:Some(text.to_string()),..Default::default()}),window,cx);
    }

    pub fn open_textbox_edit(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::EditComment(CommentDialog { text_box:true,id:"textbox".into(),existing:Some(text.into()),..Default::default() }),window,cx);
    }

    /// 图片题注 (7.11). WriterView checks an image is selected first
    /// (`请先选中一张图片`).
    pub fn open_caption_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::Caption(CaptionDialog::default()), window, cx);
    }

    pub fn open_tracking_author(&mut self, author: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::TrackingAuthor, window, cx);
        self.set_text(FieldSlot::TrackAuthor, author, cx);
    }

    /// 页眉和页脚 (7.10). Seeds from the live `PageSetup`.
    pub fn open_header_footer(&mut self, setup: &PageSetup, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::HeaderFooter(HeaderFooterDialog::from_setup(setup)), window, cx);
    }

    /// 插入目录级别 (引用→目录). `levels` = current TOC depth (1-3).
    pub fn open_toc_level(&mut self, levels: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::TocLevel(TocLevelDialog { levels: levels.clamp(1, 3), ..Default::default() }), window, cx);
    }

    /// 插入 › 符号.
    pub fn open_symbol_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::Symbol(SymbolDialog::default()), window, cx);
    }

    /// 关于 PureOffice (1.3): the version card.
    pub fn open_about(&mut self, version: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Dialog::About(AboutInfo { version: version.into() }), window, cx);
    }

    /// 从模板新建. `templates` defaults to [`builtin_templates`] when empty.
    pub fn open_from_template(&mut self, templates: Vec<TemplateInfo>, window: &mut Window, cx: &mut Context<Self>) {
        let templates = if templates.is_empty() { builtin_templates() } else { templates };
        self.open(Dialog::FromTemplate(TemplateDialog { templates, selected: None }), window, cx);
    }
}

impl Render for Dialogs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The Writer root forces light chrome; the overlay entity is drawn
        // after that closure returns, so it must re-apply the override.
        crate::theme::light(|| render_host(self, window, cx))
    }
}

// ------------------------------------------------------------------ shared

/// Field identity: which `TextField` a row uses. One enum instead of a
/// `Vec<Entity>` keeps `Dialog` cheap to clone (the render pass clones it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldSlot {
    TopCm,
    BottomCm,
    LeftCm,
    RightCm,
    PaperW,
    PaperH,
    HeaderEdge,
    FooterEdge,
    FontName,
    FontSize,
    FontColor,
    ParaLeft,
    ParaRight,
    ParaFirst,
    ParaBefore,
    ParaAfter,
    ParaLine,
    TableRows,
    TableCols,
    Equation,
    LinkUrl,
    LinkText,
    Comment,
    Caption,
    HeaderText,
    FooterText,
    TrackAuthor,
}

impl FieldSlot {
    const ALL: &'static [FieldSlot] = &[
        Self::TopCm, Self::BottomCm, Self::LeftCm, Self::RightCm, Self::PaperW, Self::PaperH, Self::HeaderEdge, Self::FooterEdge,
        Self::FontName, Self::FontSize, Self::FontColor,
        Self::ParaLeft, Self::ParaRight, Self::ParaFirst, Self::ParaBefore, Self::ParaAfter, Self::ParaLine,
        Self::TableRows, Self::TableCols, Self::Equation, Self::LinkUrl, Self::LinkText,
        Self::Comment, Self::Caption, Self::HeaderText, Self::FooterText, Self::TrackAuthor,
    ];

    fn placeholder(self) -> &'static str {
        use FieldSlot::*;
        match self {
            TopCm | BottomCm | LeftCm | RightCm | PaperW | PaperH | HeaderEdge | FooterEdge => "厘米",
            FontName => "字体名",
            FontSize => "磅",
            FontColor => "#RRGGBB",
            ParaLeft | ParaRight | ParaFirst => "字符",
            ParaBefore | ParaAfter => "磅",
            ParaLine => "倍",
            TableRows => "1-200",
            TableCols => "1-40",
            Equation => "请输入公式",
            LinkUrl => "https://",
            LinkText => "显示文字",
            Comment => "批注内容",
            Caption => "题注",
            HeaderText => "页眉文字",
            FooterText => "页脚文字",
            TrackAuthor => "Local Author",
        }
    }
}

// ------------------------------------------------------------- validation

/// One number field parsed as centimetres: `Err` shows 请输入有效的厘米数.
fn cm_field(d: &Dialogs, slot: FieldSlot, cx: &App) -> Result<f32, &'static str> {
    cm_value(&d.text(slot, cx))
}

fn format_cm(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn cm_value(s: &str) -> Result<f32, &'static str> {
    let v: f32 = s.parse().map_err(|_| crate::settings::tr("请输入有效的厘米数", "Enter a number of centimetres"))?;
    if !(0.0..=50.).contains(&v) {
        return Err(crate::settings::tr("请输入有效的厘米数", "Enter a number of centimetres"));
    }
    Ok(v)
}

fn paper_cm_value(s: &str) -> Result<f32, &'static str> {
    let v: f32 = s.parse().map_err(|_| crate::settings::tr("请输入有效的厘米数", "Enter a number of centimetres"))?;
    let mut setup = crate::page::PageSetup::default();
    setup.custom_paper_mm = Some((v * 10., v * 10.));
    setup.validate_paper_size().map_err(|_| crate::settings::tr("纸张尺寸超出支持范围", "Paper dimensions are outside the supported range"))?;
    Ok(v)
}

fn cm_field_px_value(s: &str, original_px: f32) -> Result<f32, &'static str> {
    if s == format_cm(crate::page::px_to_mm(original_px) / 10.) {
        return Ok(original_px);
    }
    cm_value(s).map(|v| crate::page::mm_to_px(v * 10.))
}

fn cm_field_mm_value(s: &str, original_mm: f32) -> Result<f32, &'static str> {
    if s == format_cm(original_mm / 10.) {
        return Ok(original_mm);
    }
    paper_cm_value(s).map(|v| v * 10.)
}

fn cm_field_px(d: &Dialogs, slot: FieldSlot, original_px: f32, cx: &App) -> Result<f32, &'static str> {
    cm_field_px_value(&d.text(slot, cx), original_px)
}

fn cm_field_mm(d: &Dialogs, slot: FieldSlot, original_mm: f32, cx: &App) -> Result<f32, &'static str> {
    cm_field_mm_value(&d.text(slot, cx), original_mm)
}
impl Dialog {
    /// Pre-fill fields for this dialog (called by `Dialogs::open`).
    fn seed(&self, d: &Dialogs, cx: &mut Context<Dialogs>) {
        use Dialog::*;
        // cm formatting: 2.54 / 3.18 / 21 / 29.7 — no trailing zeros.
        let cm = format_cm;
        match self {
            PageSetup(p) => {
                d.set_text(FieldSlot::TopCm, cm(crate::page::px_to_mm(p.setup.margins.top) / 10.), cx);
                d.set_text(FieldSlot::BottomCm, cm(crate::page::px_to_mm(p.setup.margins.bottom) / 10.), cx);
                d.set_text(FieldSlot::LeftCm, cm(crate::page::px_to_mm(p.setup.margins.left) / 10.), cx);
                d.set_text(FieldSlot::RightCm, cm(crate::page::px_to_mm(p.setup.margins.right) / 10.), cx);
                let (w, h) = p.custom_mm.unwrap_or_else(|| p.setup.effective_paper_mm());
                d.set_text(FieldSlot::PaperW, cm(w / 10.), cx);
                d.set_text(FieldSlot::PaperH, cm(h / 10.), cx);
                d.set_text(FieldSlot::HeaderEdge, cm(crate::page::px_to_mm(p.setup.margins.header) / 10.), cx);
                d.set_text(FieldSlot::FooterEdge, cm(crate::page::px_to_mm(p.setup.margins.footer) / 10.), cx);
            }
            FontStyle(s) => {
                d.set_text(FieldSlot::FontName, s.current.font.as_deref().unwrap_or(""), cx);
                d.set_text(FieldSlot::FontSize, s.current.size_pt.map(cm).unwrap_or_default(), cx);
                d.set_text(FieldSlot::FontColor, s.current.color.as_deref().unwrap_or(""), cx);
            }
            Paragraph(s) => {
                let c = &s.current;
                d.field(FieldSlot::ParaLine).update(cx, |f, cx| f.set_placeholder(if s.rule() == LineRule::Multiple { "倍" } else { "磅" }, cx));
                let mut put = |slot: FieldSlot, v: Option<f32>| d.set_text(slot, v.map(cm).unwrap_or_default(), cx);
                put(FieldSlot::ParaLeft, c.indent_left_chars);
                put(FieldSlot::ParaRight, c.indent_right_chars);
                put(FieldSlot::ParaFirst, c.first_line_chars);
                put(FieldSlot::ParaBefore, c.space_before_pt);
                put(FieldSlot::ParaAfter, c.space_after_pt);
                put(FieldSlot::ParaLine, c.line_spacing);
            }
            TableSize => {
                d.set_text(FieldSlot::TableRows, "3", cx);
                d.set_text(FieldSlot::TableCols, "3", cx);
            }
            Equation(e) => d.set_text(FieldSlot::Equation, e.latex.clone(), cx),
            Link(l) => {
                d.set_text(FieldSlot::LinkUrl, "", cx);
                d.set_text(FieldSlot::LinkText, l.selected.clone().unwrap_or_default(), cx);
            }
            Comment(c) | EditComment(c) => d.set_text(FieldSlot::Comment, c.existing.clone().unwrap_or_default(), cx),
            Caption(c) => d.set_text(FieldSlot::Caption, c.existing.clone().unwrap_or_default(), cx),
            TrackingAuthor => d.set_text(FieldSlot::TrackAuthor, "Local Author", cx),
            HeaderFooter(h) => {
                d.set_text(FieldSlot::HeaderText, h.result.setup.header.text.clone(), cx);
                d.set_text(FieldSlot::FooterText, h.result.setup.footer.text.clone(), cx);
            }
            _ => {}
        }
    }

    /// Validate + build the result; `Err` keeps the dialog open.
    fn validate(&self, d: &Dialogs, _window: &Window, cx: &App) -> Result<DialogResult, &'static str> {
        use Dialog::*;
        Ok(match self {
            PageSetup(p) => {
                let _top = cm_field(d, FieldSlot::TopCm, cx)?;
                let _bottom = cm_field(d, FieldSlot::BottomCm, cx)?;
                let _left = cm_field(d, FieldSlot::LeftCm, cx)?;
                let _right = cm_field(d, FieldSlot::RightCm, cx)?;
                let _header = cm_field(d, FieldSlot::HeaderEdge, cx)?;
                let _footer = cm_field(d, FieldSlot::FooterEdge, cx)?;
                let (original_w_mm, original_h_mm) = p.custom_mm.unwrap_or_else(|| p.setup.effective_paper_mm());
                let paper_dimensions_unchanged =
                    d.text(FieldSlot::PaperW, cx) == format_cm(original_w_mm / 10.)
                    && d.text(FieldSlot::PaperH, cx) == format_cm(original_h_mm / 10.);
                let paper_w_mm = cm_field_mm(d, FieldSlot::PaperW, original_w_mm, cx)?;
                let paper_h_mm = cm_field_mm(d, FieldSlot::PaperH, original_h_mm, cx)?;
                let margins = Margins {
                    top: cm_field_px(d, FieldSlot::TopCm, p.setup.margins.top, cx)?,
                    bottom: cm_field_px(d, FieldSlot::BottomCm, p.setup.margins.bottom, cx)?,
                    left: cm_field_px(d, FieldSlot::LeftCm, p.setup.margins.left, cx)?,
                    right: cm_field_px(d, FieldSlot::RightCm, p.setup.margins.right, cx)?,
                    header: cm_field_px(d, FieldSlot::HeaderEdge, p.setup.margins.header, cx)?,
                    footer: cm_field_px(d, FieldSlot::FooterEdge, p.setup.margins.footer, cx)?,
                };
                if margins.top < 0. || margins.bottom < 0. || paper_w_mm <= 0. || paper_h_mm <= 0. {
                    return Err(crate::settings::tr("请输入有效的厘米数", "Enter a number of centimetres"));
                }
                // Only exact preset dimensions select a preset; nearby sizes
                // remain custom and retain their entered dimensions.
                let preset = if paper_dimensions_unchanged {
                    None
                } else {
                    [Paper::A4, Paper::A3, Paper::A5, Paper::B5, Paper::K16, Paper::Letter, Paper::Legal]
                        .iter()
                        .find(|p| {
                            let (mw, mh) = p.mm();
                            mw == paper_w_mm && mh == paper_h_mm
                        })
                        .copied()
                };
                let custom = if paper_dimensions_unchanged {
                    p.setup.custom_paper_mm.or(p.custom_mm)
                } else {
                    match preset {
                        Some(_) => None,
                        None => Some((paper_w_mm, paper_h_mm)),
                    }
                };
                let mut setup = p.setup.clone();
                if let Some(paper) = preset {
                    setup.paper = paper;
                }
                setup.custom_paper_mm = custom;
                setup.margins = margins;
                if setup.validate_paper_size().is_err() {
                    return Err(crate::settings::tr("纸张尺寸超出支持范围", "Paper dimensions are outside the supported range"));
                }
                let (resolved_paper_w_mm, resolved_paper_h_mm) = custom.unwrap_or_else(|| setup.effective_paper_mm());
                let (resolved_paper_w_mm, resolved_paper_h_mm) = if setup.portrait {
                    (resolved_paper_w_mm, resolved_paper_h_mm)
                } else {
                    (resolved_paper_h_mm, resolved_paper_w_mm)
                };
                if margins.left + margins.right >= crate::page::mm_to_px(resolved_paper_w_mm)
                    || margins.top + margins.bottom >= crate::page::mm_to_px(resolved_paper_h_mm)
                {
                    return Err(crate::settings::tr("页边距过大或纸张过小", "Margins too large for this paper"));
                }
                let place = PageSetupDialog::from_setup(&setup, custom);
                if p.header_place != place.header_place {
                    p.header_place.apply(&mut setup.header);
                }
                if p.footer_place != place.footer_place {
                    p.footer_place.apply(&mut setup.footer);
                }
                DialogResult::PageSetup { setup, custom_paper_mm: custom }
            }
            FontStyle(s) => {
                // The fields open with the caret's values; one still showing
                // its seed is left alone so OK never rewrites a mixed selection.
                let seed = &s.current;
                let mut out = FontStyleResult::default();
                let font = d.text(FieldSlot::FontName, cx);
                if !font.is_empty() && seed.font.as_deref() != Some(font.as_str()) {
                    out.font = Some(font);
                }
                let size_s = d.text(FieldSlot::FontSize, cx);
                if !size_s.is_empty() && seed.size_pt.map(format_cm).as_deref() != Some(size_s.as_str()) {
                    let v: f32 = size_s.parse().map_err(|_| crate::settings::tr("字号或颜色无效", "Invalid size or colour"))?;
                    if !(1.0..=400.).contains(&v) {
                        return Err(crate::settings::tr("字号或颜色无效", "Invalid size or colour"));
                    }
                    out.size_pt = Some(v);
                }
                let color = d.text(FieldSlot::FontColor, cx);
                if !color.is_empty() && seed.color.as_deref() != Some(color.as_str()) {
                    if parse_hex(&color).is_none() {
                        return Err(crate::settings::tr("字号或颜色无效", "Invalid size or colour"));
                    }
                    out.color = Some(normalize_hex(&color));
                }
                // Only the chips the user clicked.
                (out.bold, out.italic, out.underline, out.strike, out.superscript, out.subscript) = (s.bold, s.italic, s.underline, s.strike, s.superscript, s.subscript);
                DialogResult::FontStyle(out)
            }
            Paragraph(p) => {
                // A field still showing its seeded value is left alone, so
                // OK never rewrites what the user did not touch.
                let num = |slot: FieldSlot, seeded: Option<f32>| -> Result<Option<f32>, &'static str> {
                    let s = d.text(slot, cx);
                    if s.is_empty() || seeded.is_some_and(|v| s == format_cm(v)) {
                        return Ok(None);
                    }
                    s.parse::<f32>().map(Some).map_err(|_| crate::settings::tr("请输入有效数值", "Enter a number"))
                };
                let c = &p.current;
                let rule = p.rule();
                let mut out = ParaResult {
                    align: p.align,
                    indent_left_chars: num(FieldSlot::ParaLeft, c.indent_left_chars)?,
                    indent_right_chars: num(FieldSlot::ParaRight, c.indent_right_chars)?,
                    first_line_chars: num(FieldSlot::ParaFirst, c.first_line_chars)?,
                    space_before_pt: num(FieldSlot::ParaBefore, c.space_before_pt)?,
                    space_after_pt: num(FieldSlot::ParaAfter, c.space_after_pt)?,
                    line_spacing: num(FieldSlot::ParaLine, if p.rule.is_some_and(|r| Some(r) != c.line_rule) { None } else { c.line_spacing })?,
                    line_rule: None,
                };
                if p.rule.is_some_and(|r| Some(r) != c.line_rule.or(Some(LineRule::Multiple))) && out.line_spacing.is_none() {
                    return Err(crate::settings::tr("请输入行距", "Enter the line spacing"));
                }
                if let Some(v) = out.line_spacing {
                    if rule != LineRule::Multiple && !(0.5..=1584.).contains(&v) {
                        return Err(crate::settings::tr("行距应在 0.5～1584 磅之间", "Line spacing must be 0.5-1584 pt"));
                    }
                    if rule == LineRule::Multiple && !(0.0..=132.).contains(&v) {
                        return Err(crate::settings::tr("请输入有效数值", "Enter a number"));
                    }
                    out.line_rule = Some(rule);
                }
                DialogResult::Paragraph(out)
            }
            TableSize => {
                let rows: usize = d.text(FieldSlot::TableRows, cx).parse().unwrap_or(0);
                let cols: usize = d.text(FieldSlot::TableCols, cx).parse().unwrap_or(0);
                if !(1..=200).contains(&rows) || !(1..=40).contains(&cols) {
                    return Err(crate::settings::tr("行数 1～200，列数 1～40", "Rows 1-200, columns 1-40"));
                }
                DialogResult::InsertTable { rows, cols }
            }
            Equation(e) => {
                let latex = d.text(FieldSlot::Equation, cx);
                if latex.is_empty() {
                    return Err(crate::settings::tr("请输入公式", "Enter an equation"));
                }
                if crate::editor::math::mathml(&latex).is_none() {
                    return Err(crate::settings::tr("公式无法解析", "The equation can't be parsed"));
                }
                DialogResult::InsertEquation { latex, display: e.display }
            }
            Link(_) => {
                let url = d.text(FieldSlot::LinkUrl, cx);
                if !valid_url(&url) {
                    return Err(crate::settings::tr("请输入有效的链接", "Enter a valid link"));
                }
                DialogResult::InsertLink { url, text: d.text(FieldSlot::LinkText, cx) }
            }
            Comment(c) | EditComment(c) => {
                let text = d.text(FieldSlot::Comment, cx);
                if text.is_empty() {
                    return Err(if c.text_box { crate::settings::tr("文字内容不能为空", "The text can't be empty") } else { crate::settings::tr("批注内容不能为空", "The comment can't be empty") });
                }
                if matches!(self, EditComment(_)) {
                    DialogResult::EditComment { id: c.id.clone(), text }
                } else {
                    DialogResult::InsertComment { text, date: c.date.clone() }
                }
            }
            Caption(_) => DialogResult::InsertCaption { text: d.text(FieldSlot::Caption, cx) },
            TrackingAuthor => {
                let author = d.text(FieldSlot::TrackAuthor, cx);
                DialogResult::TrackingAuthor(if author.is_empty() { "Local Author".into() } else { author })
            }
            HeaderFooter(h) => {
                let mut out = h.result.clone();
                out.setup.header.set_text_preserving_images(d.text(FieldSlot::HeaderText, cx));
                out.setup.footer.set_text_preserving_images(d.text(FieldSlot::FooterText, cx));
                DialogResult::HeaderFooter(out)
            }
            TocLevel(t) => DialogResult::InsertToc { levels: t.levels },
            Symbol(s) => s.result()?,
            Form(f) => f.result(None, cx)?,
            TableGrid | WordCount(_) | About(_) | FromTemplate(_) => {
                // Never reached through a field: grid/template clicks emit
                // directly, read-only cards only close.
                return Ok(DialogResult::InsertToc { levels: 3 });
            }
        })
    }
}

/// `#RRGGBB` / `RRGGBB` → `0xRRGGBB`.
fn parse_hex(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    if s.len() == 6 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        u32::from_str_radix(s, 16).ok()
    } else {
        None
    }
}

fn normalize_hex(s: &str) -> String {
    format!("#{}", s.trim().trim_start_matches('#').to_uppercase())
}

/// A link the reference accepts: `http(s)://…`, `mailto:…`, an anchor, or
/// anything with a dot and no spaces.
fn valid_url(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.chars().any(|c| c.is_whitespace()) {
        return false;
    }
    s.starts_with("http://") || s.starts_with("https://") || s.starts_with("mailto:") || s.starts_with('#') || s.contains('.')
}

#[cfg(test)]
mod tests {
    use super::{cm_field_mm_value, cm_field_px_value, format_cm};
    use crate::page::{HeaderFooterImage, Margins, PageSetup, mm_to_px, px_to_mm};

    #[test]
    fn page_setup_one_cm_field_preserves_unedited_margin_pixels() {
        let original = Margins { top: 120., bottom: 96., left: 130., right: 92., header: 56.25, footer: 63.5 };
        let edited = Margins {
            top: cm_field_px_value("4", original.top).unwrap(),
            bottom: cm_field_px_value(&format_cm(px_to_mm(original.bottom) / 10.), original.bottom).unwrap(),
            left: cm_field_px_value(&format_cm(px_to_mm(original.left) / 10.), original.left).unwrap(),
            right: cm_field_px_value(&format_cm(px_to_mm(original.right) / 10.), original.right).unwrap(),
            header: cm_field_px_value(&format_cm(px_to_mm(original.header) / 10.), original.header).unwrap(),
            footer: cm_field_px_value(&format_cm(px_to_mm(original.footer) / 10.), original.footer).unwrap(),
        };

        assert_eq!(format_cm(px_to_mm(120.) / 10.), "3.17");
        assert_eq!(edited, Margins { top: mm_to_px(40.), ..original });
    }

    #[test]
    fn page_setup_unchanged_paper_dimensions_keep_precision_and_changed_dimensions_apply() {
        let original_mm = 210.123;
        let shown = format_cm(original_mm / 10.);

        assert_eq!(cm_field_mm_value(&shown, original_mm).unwrap(), original_mm);
        assert_eq!(cm_field_mm_value("22", original_mm).unwrap(), 220.);
    }

    #[test]
    fn page_setup_invalid_cm_fields_still_fail_validation() {
        assert!(cm_field_px_value("", 120.).is_err());
        assert_eq!(cm_field_mm_value("59.4", 210.).unwrap(), 594.);
        assert_eq!(cm_field_mm_value("90", 210.).unwrap(), 900.);
        assert!(cm_field_mm_value("0", 210.).is_err());
        assert!(cm_field_mm_value("50000000", 210.).is_err());
    }

    #[gpui::test]
    fn paragraph_dialog_leaves_seeded_fields_and_maps_line_rules(cx: &mut gpui::TestAppContext) {
        use super::{Dialog, DialogResult, FieldSlot, LineRule, ParaResult, ParagraphDialog};
        let current = ParaResult { indent_left_chars: Some(30. / 14.), line_spacing: Some(24.), line_rule: Some(LineRule::Exact), align: Some("left"), ..Default::default() };
        let (dialogs, test_ctx) = cx.add_window_view(super::Dialogs::new);
        let result = |test_ctx: &mut gpui::VisualTestContext| test_ctx.update(|window, app| {
            let d = dialogs.read(app);
            d.active.as_ref().unwrap().validate(d, window, app).map(|r| match r { DialogResult::Paragraph(p) => p, _ => unreachable!() })
        });
        test_ctx.update(|window, app| dialogs.update(app, |d, cx| d.open(Dialog::Paragraph(ParagraphDialog { current: current.clone(), ..Default::default() }), window, cx)));
        let untouched = result(test_ctx).unwrap();
        assert!(untouched.indent_left_chars.is_none() && untouched.line_spacing.is_none() && untouched.line_rule.is_none() && untouched.align.is_none());
        test_ctx.update(|_, app| dialogs.update(app, |d, cx| {
            if let Some(Dialog::Paragraph(p)) = d.active.as_mut() { p.rule = Some(LineRule::AtLeast); }
            d.set_text(FieldSlot::ParaLine, "18", cx);
        }));
        let at_least = result(test_ctx).unwrap();
        assert_eq!((at_least.line_rule, at_least.line_spacing), (Some(LineRule::AtLeast), Some(18.)));
        test_ctx.update(|_, app| dialogs.update(app, |d, cx| d.set_text(FieldSlot::ParaLine, "0.1", cx)));
        assert!(result(test_ctx).is_err());
        test_ctx.update(|_, app| dialogs.update(app, |d, cx| d.set_text(FieldSlot::ParaLine, "", cx)));
        assert!(result(test_ctx).is_err(), "a changed rule needs a value");
        test_ctx.update(|_, app| dialogs.update(app, |d, cx| {
            if let Some(Dialog::Paragraph(p)) = d.active.as_mut() { p.rule = Some(LineRule::Multiple); }
            d.set_text(FieldSlot::ParaLine, "1.5", cx);
        }));
        let multiple = result(test_ctx).unwrap();
        assert_eq!((multiple.line_rule, multiple.line_spacing), (Some(LineRule::Multiple), Some(1.5)));
    }

    #[gpui::test]
    fn font_dialog_shows_the_caret_values_and_applies_only_edits(cx: &mut gpui::TestAppContext) {
        use super::{Dialog, DialogResult, FieldSlot, FontStyleDialog, FontStyleResult};
        let current = FontStyleResult { font: Some("Arial".into()), size_pt: Some(10.5), bold: Some(true), italic: Some(false), ..Default::default() };
        let (dialogs, test_ctx) = cx.add_window_view(super::Dialogs::new);
        let result = |test_ctx: &mut gpui::VisualTestContext| test_ctx.update(|window, app| {
            let d = dialogs.read(app);
            d.active.as_ref().unwrap().validate(d, window, app).map(|r| match r { DialogResult::FontStyle(f) => f, _ => unreachable!() })
        });
        test_ctx.update(|window, app| dialogs.update(app, |d, cx| d.open(Dialog::FontStyle(FontStyleDialog { current: current.clone(), ..Default::default() }), window, cx)));
        let shown = test_ctx.update(|_, app| (dialogs.read(app).text(FieldSlot::FontName, app), dialogs.read(app).text(FieldSlot::FontSize, app)));
        assert_eq!(shown, ("Arial".to_string(), "10.5".to_string()));
        let untouched = result(test_ctx).unwrap();
        assert!(untouched.font.is_none() && untouched.size_pt.is_none() && untouched.bold.is_none() && untouched.italic.is_none(), "OK on a mixed selection rewrites nothing");
        test_ctx.update(|_, app| dialogs.update(app, |d, cx| {
            d.set_text(FieldSlot::FontSize, "14", cx);
            if let Some(Dialog::FontStyle(s)) = d.active.as_mut() { s.italic = Some(true); }
        }));
        let edited = result(test_ctx).unwrap();
        assert_eq!((edited.font, edited.size_pt, edited.bold, edited.italic), (None, Some(14.), None, Some(true)));
    }

    #[gpui::test]
    fn symbol_dialog_needs_a_pick(cx: &mut gpui::TestAppContext) {
        use super::{Dialog, DialogResult};
        let (dialogs, test_ctx) = cx.add_window_view(super::Dialogs::new);
        test_ctx.update(|window, app| dialogs.update(app, |d, cx| d.open_symbol_dialog(window, cx)));
        let validate = |test_ctx: &mut gpui::VisualTestContext| test_ctx.update(|window, app| { let d = dialogs.read(app); d.active.as_ref().unwrap().validate(d, window, app) });
        assert!(validate(test_ctx).is_err());
        test_ctx.update(|_, app| dialogs.update(app, |d, _| if let Some(Dialog::Symbol(s)) = d.active.as_mut() { s.picked = Some('※'); }));
        assert!(matches!(validate(test_ctx), Ok(DialogResult::InsertSymbol(s)) if s == "※"));
    }

    #[gpui::test]
    fn shortened_header_footer_dialog_text_keeps_unicode_multiline_images_in_undoable_model(cx: &mut gpui::TestAppContext) {
        let old_text="这是一个很长的页眉🙂\n末尾文字".to_string();
        let mut setup=PageSetup::default();
        setup.header.text=old_text.clone();
        setup.header.images=vec![
            HeaderFooterImage {offset:old_text.find('\n').unwrap(),src:"data:image/png;base64,AA==".into(),width:None,height:None,crop:None},
            HeaderFooterImage {offset:old_text.len(),src:"data:image/png;base64,AQ==".into(),width:None,height:None,crop:None},
        ];
        let old_images=setup.header.images.clone();
        let (dialogs,test_ctx)=cx.add_window_view(super::Dialogs::new);
        test_ctx.update(|window,app|dialogs.update(app,|d,cx| {
            d.open(super::Dialog::HeaderFooter(super::forms::HeaderFooterDialog::from_setup(&setup)),window,cx);
            let edited="短🙂\n末尾文字".to_string();
            d.field(super::FieldSlot::HeaderText).update(cx,|field,cx|field.set_text(&edited,cx));
        }));
        let updated=test_ctx.update(|window,app| {
            let d=dialogs.read(app);
            match d.active.as_ref().unwrap().validate(d,window,app).unwrap() {
                super::DialogResult::HeaderFooter(result)=>result.setup,
                _=>unreachable!(),
            }
        });
        let mut core=crate::editor::core::Core::with_page_state(crate::model::Document::default(),setup);
        assert!(core.set_page_state(updated));
        let saved=core.page_state().setup().header.images.clone();
        assert_eq!(saved.len(),2);
        assert_eq!(saved[1].offset,core.page_state().setup().header.text.len());
        assert!(saved.iter().all(|image|image.offset<=core.page_state().setup().header.text.len()&&core.page_state().setup().header.text.is_char_boundary(image.offset)));
        assert!(core.undo());
        assert_eq!(core.page_state().setup().header.images,old_images);
    }

    /// 字数 in the status bar and in 字数统计 are one rule: CJK characters
    /// one each, Latin words as words, paragraph ends ending words, nested
    /// blocks and table cells included (the status bar used to join top-level
    /// paragraphs without a break and skip quotes and tables).
    #[gpui::test]
    fn status_bar_word_count_matches_word_count_dialog(cx: &mut gpui::TestAppContext) {
        use crate::model::{Block, BlockKind, Document, RichText, Table, TableCell};
        use crate::office::DocView;
        let mut quote = Block::new(BlockKind::Quote, RichText::plain("引用 quoted text"));
        quote.children.push(Block::text("child 子段"));
        let cell = TableCell { blocks: vec![Block::text("单元格 cell")], ..TableCell::empty() };
        let table = Table { col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None], column_revisions: vec![None], column_grid: None, rows: vec![vec![cell]] };
        let blocks = vec![Block::text("你好，世界！hello"), Block::text("world 2025"), quote, Block::new(BlockKind::Table(table), RichText::default())];
        let counts = super::Dialogs::count(&blocks, 1);
        // 你好，世界！ 6 + hello, world 2025, 引用 2 + quoted text, child + 子段 2, 单元格 3 + cell.
        assert_eq!(counts.words, 6 + 1 + 2 + 2 + 2 + 1 + 2 + 3 + 1);
        assert_eq!(counts.chars_no_space, "你好，世界！helloworld2025引用quotedtextchild子段单元格cell".chars().count());
        assert_eq!(counts.chars, counts.chars_no_space + 5);
        let view = cx.add_window(|window, cx| super::super::WriterView::build(Document { blocks, ..Default::default() }, None, Default::default(), window, cx));
        view.update(cx, |view, _, cx| {
            assert_eq!(view.document_word_count(), counts.words);
            assert_eq!(view.word_count(cx), counts.words);
            assert!(super::super::render::status_text(view).contains(&format!("字数: {}", counts.words)));
            assert_eq!(super::Dialogs::count(&view.core.doc.blocks, 1).words, counts.words);
        }).unwrap();
    }
}
