//! In-memory document model. Mirrors the DocxXML block structure closely so
//! that load → edit → save round-trips without loss.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use serde::{Deserialize, Serialize};

use crate::page::PageSetup;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(pub u64);

impl BlockId {
    /// A fresh id; deliberately not `Default`, which would read as a fixed value.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        BlockId(NEXT_ID.fetch_add(1, Ordering::Relaxed))
    }
}

/// What a document with an empty title is called.
pub const UNTITLED: &str = "未命名文档";

/// A document title as shown in lists and links.
pub fn display_title(t: &str) -> String {
    let t = t.trim();
    if t.is_empty() { UNTITLED.to_string() } else { t.to_string() }
}

/// Named palette color as used by DocxXML (`red`, `light-blue`, `medium-gray`, ...).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ColorName(pub String);

/// 图片环绕方式 (`wp:anchor`'s wrap child); None = 嵌入型 inline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageWrap {
    /// `wrapSquare` — text wraps a rectangle around the image.
    Square,
    /// `wrapTight` — wraps the image's opaque bounds (laid out as Square).
    Tight,
    /// `wrapTopAndBottom` — no text beside the image.
    TopBottom,
    /// `wrapNone` in front of text (`behindDoc=0`).
    InFront,
    /// `wrapNone` behind text (`behindDoc=1`).
    Behind,
}

impl ImageWrap {
    /// The `wrapX` element name, when the anchor uses a standard one.
    pub fn elem(self) -> &'static str {
        match self {
            ImageWrap::Square => "wrapSquare",
            ImageWrap::Tight => "wrapTight",
            ImageWrap::TopBottom => "wrapTopAndBottom",
            ImageWrap::InFront | ImageWrap::Behind => "wrapNone",
        }
    }
}

/// 上标 / 下标 (`Marks.vert`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Vert {
    Superscript,
    Subscript,
}

/// A rich-text run's formatting. `size`/`font`/`color_hex`/`vert` are the M3
/// additions: DocxXML keeps them as `<span size= font= color= vert=>`, DOCX as
/// `w:sz` / `w:rFonts` / `w:color` / `w:vertAlign`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
    pub text_color: Option<ColorName>,
    pub bg_color: Option<ColorName>,
    /// 批注 anchor: the `id` of a [`Comment`] in `doc.comments` covering this
    /// run's text. It is metadata, not styling, but rides `Marks` so typing
    /// inside an anchor extends it the way Word does.
    pub comment: Option<String>,
    /// Inline object (equation, button, mention, ...). Each object is one
    /// U+FFFC in the text.
    pub inline: Option<Inline>,
    /// 字号 in points (None: the block style's size).
    pub size: Option<f32>,
    /// 字体名; None follows the block style / theme.
    pub font: Option<String>,
    /// A colour picked as `#RRGGBB` (the palette names keep using
    /// `text_color`); the writer and the DOCX exporter prefer this one.
    pub color_hex: Option<u32>,
    pub vert: Option<Vert>,
    /// 修订: this run is an insertion/deletion under review (w:ins/w:del).
    /// Metadata like `comment`, not styling.
    pub tracked: Option<Tracked>,
    pub format_revision: Option<RunFormatRevision>,
    pub word_art_effect_xml: Option<Vec<String>>,
    /// Less common character properties (字符间距, 书签, 中文版式).
    pub ext: Option<Box<MarkExt>>,
}

/// 字符扩展属性: `w:spacing`, a 书签 range, 拼音指南 (`w:ruby`), 带圈字符
/// (`w:fitText`-free `eq \o\ac` in Word; here a plain enclosure) and 双行合一
/// (`w:eastAsianLayout w:combine`).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MarkExt {
    /// 字符间距 in pt (positive 加宽, negative 紧缩).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spacing: Option<f32>,
    /// 书签 name covering this run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bookmark: Option<String>,
    /// 拼音指南: the reading drawn above the run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ruby: Option<String>,
    /// Which reading `ruby` is, so that two in a row that read the same
    /// (人人: rén rén) stay two. Absent in documents from before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ruby_id: Option<u32>,
    /// 带圈字符.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enclose: Option<Enclose>,
    /// 双行合一.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub combine: bool,
    /// 域: the run is the shown result of this field code (`REF b1 \h`,
    /// `PAGEREF b1 \h`, `MERGEFIELD 姓名`, `SEQ 表 \* ARABIC`…).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Which field `field` belongs to, so that two in a row with the same
    /// code («姓名»«姓名») stay two. Absent in documents from before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_id: Option<u32>,
    /// 索引项 (`XE "主:次"`) marked on this text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<String>,
    /// 不加粗, said outright (`w:b w:val="0"`): a heading is bold of itself,
    /// so `Marks::bold` being off is not enough there. Kept in headings only.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub regular: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Enclose { #[default] Circle, Square, Triangle, Diamond }

impl Marks {
    pub fn ext(&self) -> MarkExt { self.ext.as_deref().cloned().unwrap_or_default() }
    /// Not bold even in a heading (see [`MarkExt::regular`]).
    pub fn regular(&self) -> bool { !self.bold && self.ext.as_deref().is_some_and(|e| e.regular) }
    pub fn set_regular(&mut self, on: bool) { if on != self.ext.as_deref().is_some_and(|e| e.regular) { self.ext_mut(|e| e.regular = on); } }
    /// The run is no part of a 域 (typing beside one, its value merged in).
    pub fn clear_field(&mut self) { self.ext_mut(|e| { e.field = None; e.field_id = None; }); }
    /// The 域 the run shows: its code and which one it is.
    pub fn field(&self) -> Option<(&str, Option<u32>)> { self.ext.as_deref().and_then(|e| e.field.as_deref().map(|f| (f, e.field_id))) }
    /// The 拼音指南 over the run: its reading and which one it is.
    pub fn ruby(&self) -> Option<(&str, Option<u32>)> { self.ext.as_deref().and_then(|e| e.ruby.as_deref().map(|r| (r, e.ruby_id))) }
    /// Edit the extension, dropping it again when it ends up empty.
    pub fn ext_mut(&mut self, f: impl FnOnce(&mut MarkExt)) {
        let mut e = self.ext();
        f(&mut e);
        self.ext = (e != MarkExt::default()).then(|| Box::new(e));
    }
}

/// A tracked change on a run (`w:ins`/`w:del` attrs + kind).
#[derive(Clone, Debug, PartialEq)]
pub struct Tracked {
    pub kind: TrackKind,
    /// `w:id` — groups the runs of one change; shared by import and the
    /// accept/reject UI. Empty = no id round-trips.
    pub id: String,
    pub author: String,
    pub date: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RevisionMetadata {
    pub id: String,
    pub author: String,
    pub date: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveRevision {
    pub metadata: RevisionMetadata,
    pub name: String,
    pub from_range: String,
    pub to_range: String,
    pub run_id: String,
    pub paragraph_id: String,
    pub source: bool,
    pub index: usize,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SectionRevision {
    pub metadata: RevisionMetadata,
    pub previous: Box<PageSetup>,
    pub raw: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunFormatRevision {
    pub metadata: RevisionMetadata,
    pub previous: Box<Marks>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Ins,
    Del,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackSettings {
    pub enabled: bool,
    pub author: String,
}

impl Default for TrackSettings {
    fn default() -> Self {
        Self { enabled: false, author: "Local Author".into() }
    }
}

/// An inline object. `xml` is its element exactly as read or as
/// `docxml::to_inline` wrote it, and is what gets saved, so attributes we
/// don't model survive; `kind` is what it means, parsed once on load.
#[derive(Clone, Debug)]
pub struct Inline {
    pub kind: InlineKind,
    pub xml: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InlineKind {
    /// `<latex>`: its LaTeX source.
    Equation(String),
    /// `<source>` in a paragraph (文本视图); the card it becomes as a block.
    File(FileBlock),
    Button(InlineButton),
    Reminder(InlineReminder),
    DocLink(InlineDocLink),
    /// 脚注/尾注 (`<footnote>`/`<endnote>`): editable plain-text body; the
    /// DOCX round-trip is word/footnotes.xml via w:footnoteReference.
    Note(NoteBody),
    /// Kept verbatim and shown as its text (`<cite type="user">`, ...).
    Other { tag: String },
}

/// A footnote/endnote's content: `end` marks the kind, `body` is the note's
/// text (inline marks preserved across DOCX).
#[derive(Clone, Debug, PartialEq)]
pub struct NoteBody {
    pub end: bool,
    pub body: RichText,
}

// `kind` follows from `xml`.
impl PartialEq for Inline {
    fn eq(&self, other: &Self) -> bool {
        self.xml == other.xml
    }
}

impl Eq for Inline {}

impl std::hash::Hash for Inline {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.xml.hash(h)
    }
}

impl Inline {
    pub fn equation(&self) -> Option<&str> {
        match &self.kind {
            InlineKind::Equation(src) => Some(src),
            _ => None,
        }
    }

    pub fn file(&self) -> Option<&FileBlock> {
        match &self.kind {
            InlineKind::File(f) => Some(f),
            _ => None,
        }
    }

    pub fn button(&self) -> Option<&InlineButton> {
        match &self.kind {
            InlineKind::Button(b) => Some(b),
            _ => None,
        }
    }

    pub fn reminder(&self) -> Option<&InlineReminder> {
        match &self.kind {
            InlineKind::Reminder(r) => Some(r),
            _ => None,
        }
    }

    pub fn doc_link(&self) -> Option<&InlineDocLink> {
        match &self.kind {
            InlineKind::DocLink(l) => Some(l),
            _ => None,
        }
    }
}

/// 按钮 (`<button action src background-color>文字</button>`).
#[derive(Clone, Debug, PartialEq)]
pub struct InlineButton {
    pub text: String,
    pub action: ButtonAction,
    /// OpenLink's URL.
    pub src: String,
    /// `light-blue`, `deep-red`, ... (orange also arrives as `origin`; both
    /// are accepted).
    pub color: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonAction {
    OpenLink,
    DuplicatePage,
    FollowPage,
}

impl ButtonAction {
    pub fn name(self) -> &'static str {
        match self {
            ButtonAction::OpenLink => "OpenLink",
            ButtonAction::DuplicatePage => "DuplicatePage",
            ButtonAction::FollowPage => "FollowPage",
        }
    }

    /// The type menu's label, also a new button's text.
    pub fn label(self) -> &'static str {
        match self {
            ButtonAction::OpenLink => "打开超链接",
            ButtonAction::DuplicatePage => "创建副本",
            ButtonAction::FollowPage => "关注文档更新",
        }
    }
}

pub const BUTTON_DEFAULT_COLOR: &str = "light-blue";

impl InlineButton {
    pub fn new(action: ButtonAction) -> Self {
        InlineButton { text: action.label().into(), action, src: String::new(), color: BUTTON_DEFAULT_COLOR.into() }
    }
}

/// 日期提醒 (`<time>`); times are unix ms. DocxXML 里没有全天标记
/// （模型里有 `isWholeDay`）：我们写 `is-whole-day`；没有这个属性、
/// 且到期时间是本地 23:59 的提醒，也按全天处理。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InlineReminder {
    pub expire: i64,
    pub notify: i64,
    pub should_notify: bool,
    pub whole_day: bool,
}

impl InlineReminder {
    /// `LL` and, unless whole-day, `sep` + `LT` ("2026年10月23日，14:00").
    pub fn label(&self, sep: &str) -> String {
        let (y, m, d, h, mi) = crate::time::civil(self.expire.max(0) as u64 / 1000);
        if self.whole_day { format!("{y}年{m}月{d}日") } else { format!("{y}年{m}月{d}日{sep}{h:02}:{mi:02}") }
    }
}

/// @文档 a mention (`<cite type="doc" doc-id file-type>`).
/// The title is kept as its text, for exports and for a document that is
/// gone; the live title comes from the library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineDocLink {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub len: usize,
    pub marks: Marks,
}

/// Plain text plus a run-length list of marks. `runs` always covers `text`
/// exactly (sum of lens == text.len()), with no zero-length runs and adjacent
/// runs having different marks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RichText {
    pub text: String,
    pub runs: Vec<Run>,
}

impl RichText {
    /// The text with equations replaced by their LaTeX source and other inline
    /// objects dropped.
    pub fn plain_text(&self) -> String {
        if !self.text.contains('\u{fffc}') {
            return self.text.clone();
        }
        let mut out = String::with_capacity(self.text.len());
        for (r, m) in self.spans() {
            match m.inline.as_ref().and_then(Inline::equation) {
                Some(src) => {
                    for _ in self.text[r].chars() {
                        out.push_str(src);
                    }
                }
                None => out.push_str(&self.text[r].replace('\u{fffc}', "")),
            }
        }
        out
    }

    pub fn plain(s: impl Into<String>) -> Self {
        let text: String = s.into();
        let runs = if text.is_empty() {
            vec![]
        } else {
            vec![Run { len: text.len(), marks: Marks::default() }]
        };
        RichText { text, runs }
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn push(&mut self, s: &str, marks: Marks) {
        if s.is_empty() {
            return;
        }
        self.text.push_str(s);
        match self.runs.last_mut() {
            Some(last) if last.marks == marks => last.len += s.len(),
            _ => self.runs.push(Run { len: s.len(), marks }),
        }
    }

    pub fn append(&mut self, other: &RichText) {
        let mut off = 0;
        for run in &other.runs {
            self.push(&other.text[off..off + run.len], run.marks.clone());
            off += run.len;
        }
    }

    /// Iterate `(range, marks)` for every run.
    pub fn spans(&self) -> impl Iterator<Item = (Range<usize>, &Marks)> {
        let mut off = 0;
        self.runs.iter().map(move |r| {
            let range = off..off + r.len;
            off += r.len;
            (range, &r.marks)
        })
    }

    pub fn marks_at(&self, offset: usize) -> Marks {
        // Marks that typing at `offset` should inherit: the run ending at or
        // containing offset (prefer the left side, like most editors).
        let mut last = Marks::default();
        for (range, marks) in self.spans() {
            if range.start < offset && offset < range.end {
                // Strictly inside a run: links and inline code extend too.
                return Marks { inline: None, ..marks.clone() };
            }
            if range.start < offset && offset == range.end {
                return typing_marks(marks);
            }
            if range.start >= offset {
                if offset == 0 {
                    return typing_marks(marks);
                }
                break;
            }
            last = marks.clone();
        }
        typing_marks(&last)
    }

    /// `range` clamped to the text and moved back onto character
    /// boundaries, so a stale offset can't panic in a string slice.
    fn clamp(&self, range: Range<usize>) -> Range<usize> {
        debug_assert!(self.text.is_char_boundary(range.start.min(self.len())) && self.text.is_char_boundary(range.end.min(self.len())), "{range:?} in {:?}", self.text);
        let e = self.text.floor_char_boundary(range.end);
        self.text.floor_char_boundary(range.start).min(e)..e
    }

    pub fn slice(&self, range: Range<usize>) -> RichText {
        let range = self.clamp(range);
        let mut out = RichText::default();
        for (r, marks) in self.spans() {
            let s = r.start.max(range.start);
            let e = r.end.min(range.end);
            if s < e {
                out.push(&self.text[s..e], marks.clone());
            }
        }
        out
    }

    pub fn replace(&mut self, range: Range<usize>, insert: &RichText) {
        let mut out = self.slice(0..range.start);
        out.append(insert);
        out.append(&self.slice(range.end..self.len()));
        *self = out;
    }

    pub fn insert_plain(&mut self, offset: usize, s: &str, marks: Marks) {
        let mut ins = RichText::default();
        ins.push(s, marks);
        self.replace(offset..offset, &ins);
    }

    pub fn split_off(&mut self, offset: usize) -> RichText {
        let tail = self.slice(offset..self.len());
        *self = self.slice(0..offset);
        tail
    }

    /// Apply `f` to marks of every run overlapping `range`.
    pub fn update_marks(&mut self, range: Range<usize>, f: impl Fn(&mut Marks)) {
        let range = self.clamp(range);
        if range.is_empty() {
            return;
        }
        let mut out = RichText::default();
        for (r, marks) in self.spans() {
            let a = r.start;
            let b = r.end;
            let s = a.max(range.start).min(b);
            let e = b.min(range.end).max(s);
            out.push(&self.text[a..s], marks.clone());
            let mut m = marks.clone();
            f(&mut m);
            out.push(&self.text[s..e], m);
            out.push(&self.text[e..b], marks.clone());
        }
        *self = out;
    }

    /// True if every char in range satisfies predicate.
    pub fn all_marks(&self, range: Range<usize>, f: impl Fn(&Marks) -> bool) -> bool {
        if range.is_empty() {
            return f(&self.marks_at(range.start));
        }
        self.spans()
            .filter(|(r, _)| r.start < range.end && r.end > range.start)
            .all(|(_, m)| f(m))
    }
}

/// Marks inherited by newly typed text: links, code and inline objects don't extend.
fn typing_marks(m: &Marks) -> Marks {
    Marks {
        link: None,
        code: false,
        inline: None,
        ..m.clone()
    }
}

/// 段落属性 (M3): px at 96 dpi; `line_spacing` is a multiple (1.0 = single).
/// DocxXML keeps them as attributes on the block tag; DOCX as `w:pPr`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AbsoluteLineSpacing { Exact(i32), AtLeast(i32) }

impl AbsoluteLineSpacing {
    pub fn parse(rule: &str, value: &str) -> Option<Self> {
        let value = value.parse().ok()?;
        match rule { "exact" => Some(Self::Exact(value)), "atLeast" => Some(Self::AtLeast(value)), _ => None }
    }
    pub fn rule(self) -> &'static str { match self { Self::Exact(_) => "exact", Self::AtLeast(_) => "atLeast" } }
    pub fn twips(self) -> i32 { match self { Self::Exact(value) | Self::AtLeast(value) => value } }
}

#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Paragraph {
    pub indent_first: f32,
    pub indent_left: f32,
    pub indent_right: f32,
    pub line_spacing: f32,
    #[serde(default)]
    pub absolute_line_spacing: Option<AbsoluteLineSpacing>,
    pub space_before: f32,
    pub space_after: f32,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ParagraphFormat {
    pub align: Align,
    pub bg: Option<ColorName>,
    pub para: Paragraph,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParagraphFormatRevision {
    pub metadata: RevisionMetadata,
    pub previous: ParagraphFormat,
}

impl Paragraph {
    pub fn line_height(&self, inherited: f32) -> f32 {
        match self.absolute_line_spacing {
            Some(AbsoluteLineSpacing::Exact(twips)) => (twips as f32 / 15.).max(1.),
            Some(AbsoluteLineSpacing::AtLeast(twips)) => inherited.max(twips as f32 / 15.),
            None if self.line_spacing > 0. => inherited * self.line_spacing,
            None => inherited,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Paragraph::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    /// 两端对齐: every line but the last stretches to the column.
    Justify,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableCell {
    pub blocks: Vec<Block>,
    pub bg: Option<ColorName>,
    /// Cell border colour override (`border-color`); None uses the table's
    /// default hairline.
    pub border: Option<ColorName>,
    pub valign: Option<String>,
    pub colspan: u32,
    pub rowspan: u32,
    /// 文字方向: top to bottom, columns right to left (`w:textDirection tbRl`).
    pub vertical: bool,
}

impl TableCell {
    pub fn empty() -> Self {
        TableCell {
            blocks: vec![Block::text("")],
            bg: None,
            border: None,
            valign: None,
            colspan: 1,
            rowspan: 1,
            vertical: false,
        }
    }

    /// A grid slot hidden under a merged cell (spans 0 × 0, no content).
    pub fn covered() -> Self {
        TableCell { blocks: vec![], bg: None, border: None, valign: None, colspan: 0, rowspan: 0, vertical: false }
    }

    pub fn is_covered(&self) -> bool {
        self.colspan == 0
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnRevision {
    pub metadata: RevisionMetadata,
    pub deleted: bool,
    pub cell_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnGrid {
    pub id: String,
    pub previous: Vec<i32>,
    pub current: Vec<i32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub col_widths: Vec<f32>,
    pub col_aligns: Vec<Option<Align>>,
    pub header_rows: usize,
    /// The first column is a header column (标题列).
    pub header_col: bool,
    /// A full rows × columns grid; slots hidden under a merged cell hold
    /// [`TableCell::covered`] (DocxXML simply omits them).
    pub rows: Vec<Vec<TableCell>>,
    pub row_revisions: Vec<Option<Tracked>>,
    pub column_revisions: Vec<Option<ColumnRevision>>,
    pub column_grid: Option<ColumnGrid>,
}

impl Table {
    pub const DEFAULT_WIDTH: f32 = 100.;
    pub const MIN_WIDTH: f32 = 50.;

    pub fn ncols(&self) -> usize {
        self.col_widths.len()
    }

    pub fn row_revisions_aligned(&self) -> bool {
        self.row_revisions.len() == self.rows.len()
    }

    pub fn has_row_revisions(&self) -> bool {
        self.row_revisions.iter().any(Option::is_some)
    }

    pub fn has_column_revisions(&self) -> bool { self.column_revisions.iter().any(Option::is_some) }

    pub fn column_revisions_aligned(&self) -> bool { self.column_revisions.len() == self.ncols() }

    pub fn has_pending_revisions(&self) -> bool { self.has_row_revisions() || self.has_column_revisions() }

    pub fn column_revision_shape_valid(&self) -> bool {
        let Some(first) = self.column_revisions.iter().flatten().next() else { return self.column_grid.is_none() && self.column_revisions_aligned(); };
        let Some(grid) = &self.column_grid else { return false };
        if !self.column_revisions_aligned() || self.has_row_revisions() || self.header_col || self.rows.is_empty()
            || self.header_rows > self.rows.len() || (!self.col_aligns.is_empty() && self.col_aligns.len() != self.ncols())
            || !self.row_revisions_aligned() || self.col_widths.iter().any(|width| !width.is_finite() || *width <= 0. || *width != crate::page::px_to_twips(*width) as f32 / 15.)
            || self.rows.iter().any(|row| row.len() != self.ncols() || row.iter().any(|cell| cell.colspan != 1 || cell.rowspan != 1 || cell.blocks.is_empty()))
            || self.column_revisions.iter().all(Option::is_some)
        { return false; }
        let physical: Vec<_> = self.col_widths.iter().map(|width| crate::page::px_to_twips(*width)).collect();
        let kept: Vec<_> = physical.iter().enumerate().filter_map(|(col, width)| self.column_revisions[col].is_none().then_some(*width)).collect();
        let mut ids = std::collections::HashSet::new();
        if grid.id != first.metadata.id || !crate::column_revision::id_key(&grid.id).is_some_and(|id| ids.insert(id)) || physical.iter().any(|width| *width <= 0)
            || grid.previous.iter().chain(&grid.current).any(|width| *width <= 0)
            || (first.deleted && (physical != grid.previous || (kept != grid.current && physical != grid.current)))
            || (!first.deleted && (physical != grid.current || kept != grid.previous))
        { return false; }
        self.column_revisions.iter().flatten().all(|revision| {
            revision.metadata == first.metadata && revision.deleted == first.deleted
                && revision.cell_ids.len() == self.rows.len() && revision.cell_ids.iter().all(|id| crate::column_revision::id_key(id).is_some_and(|id| ids.insert(id)))
                && [&revision.metadata.author, &revision.metadata.date].iter().all(|value| value.chars().all(|c| c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}')))
        })
    }

    /// Every row is new, or every row is deleted, in one change or in several, whatever the table's shape.
    pub fn all_rows_revised(&self) -> Option<&Tracked> {
        let first = self.row_revisions.first()?.as_ref()?;
        (self.row_revisions_aligned() && self.row_revisions.iter().all(|r| r.as_ref().is_some_and(|r| r.kind == first.kind))).then_some(first)
    }

    /// The same by one author at one time: the table itself is new, or deleted.
    pub fn whole_revision(&self) -> Option<&Tracked> {
        self.all_rows_revised().filter(|first| self.row_revisions.iter().flatten().all(|r| (&r.author, &r.date) == (&first.author, &first.date)))
    }

    pub fn row_revision_shape_valid(&self) -> bool {
        if self.all_rows_revised().is_some() { return self.ncols() > 0 && !self.has_column_revisions() && self.rows.iter().all(|row| row.len() == self.ncols()); }
        if !self.row_revisions_aligned() || self.rows.is_empty() || self.ncols() == 0
            || self.rows.iter().any(|row| row.len() != self.ncols() || row.iter().any(|cell| cell.colspan != 1 || cell.rowspan != 1))
            || self.row_revisions.iter().enumerate().any(|(row, marker)| row < self.header_rows && marker.is_some())
            || self.row_revisions.iter().all(Option::is_some)
        { return false; }
        let kind = self.row_revisions.iter().flatten().next().map(|marker| marker.kind);
        self.row_revisions.iter().flatten().all(|marker| Some(marker.kind) == kind)
    }

    /// The visible cell whose span covers slot `(r, c)`.
    pub fn origin(&self, r: usize, c: usize) -> (usize, usize) {
        for or in (0..=r).rev() {
            for oc in (0..=c).rev() {
                let cell = &self.rows[or][oc];
                if !cell.is_covered() && or + cell.rowspan as usize > r && oc + cell.colspan as usize > c {
                    return (or, oc);
                }
            }
        }
        (r, c)
    }

    /// Visible cells in reading order.
    pub fn cells(&self) -> impl Iterator<Item = (usize, usize, &TableCell)> {
        self.rows
            .iter()
            .enumerate()
            .flat_map(|(r, row)| row.iter().enumerate().map(move |(c, cell)| (r, c, cell)))
            .filter(|(_, _, cell)| !cell.is_covered())
    }

    /// Make the grid rectangular and every span fit: rows padded to the column
    /// count, spans clipped to the grid, and orphaned covered slots revived.
    pub fn repair(&mut self) {
        if (self.has_column_revisions() || self.column_grid.is_some()) && !self.column_revision_shape_valid() { return; }
        if !self.row_revisions_aligned() {
            if self.has_row_revisions() { return; }
            self.row_revisions.resize(self.rows.len(), None);
            self.row_revisions.truncate(self.rows.len());
        }
        if self.has_row_revisions() && !self.row_revision_shape_valid() { return; }
        let n = self.rows.iter().map(|r| r.len()).max().unwrap_or(0).max(self.col_widths.len()).max(1);
        self.col_widths.resize(n, Self::DEFAULT_WIDTH);
        self.column_revisions.resize(n, None);
        if !self.col_aligns.is_empty() {
            self.col_aligns.resize(n, None);
            if self.col_aligns.iter().all(Option::is_none) { self.col_aligns.clear(); }
        }
        if self.rows.is_empty() {
            self.rows.push(vec![]);
            self.row_revisions.push(None);
        }
        for row in &mut self.rows {
            row.resize_with(n, TableCell::empty);
        }
        let nrows = self.rows.len();
        let mut owned = vec![vec![false; n]; nrows];
        for r in 0..nrows {
            for c in 0..n {
                if owned[r][c] {
                    if !self.rows[r][c].is_covered() {
                        self.rows[r][c] = TableCell::covered();
                    }
                    continue;
                }
                let cell = &mut self.rows[r][c];
                if cell.is_covered() {
                    *cell = TableCell::empty();
                }
                let mut cs = (cell.colspan.max(1) as usize).min(n - c);
                // A span may not run into a slot an earlier cell already owns.
                if let Some(k) = (1..cs).find(|k| owned[r][c + k]) {
                    cs = k;
                }
                let rs = (cell.rowspan.max(1) as usize).min(nrows - r);
                let rs = (1..rs).find(|k| (c..c + cs).any(|x| owned[r + k][x])).unwrap_or(rs);
                cell.colspan = cs as u32;
                cell.rowspan = rs as u32;
                for row in owned.iter_mut().skip(r).take(rs) {
                    row[c..c + cs].iter_mut().for_each(|o| *o = true);
                }
            }
        }
        self.header_rows = self.header_rows.min(nrows);
    }

    fn uniform_column_align(&self, col: usize) -> Option<Align> {
        let mut align = None;
        for row in &self.rows {
            let Some(cell) = row.get(col) else { continue };
            if cell.is_covered() { continue; }
            for block in &cell.blocks {
                if align.is_some_and(|a| a != block.align) { return None; }
                align = Some(block.align);
            }
        }
        align
    }

    pub fn markdown_column_align(&self, col: usize) -> Option<Align> {
        match self.uniform_column_align(col)? {
            Align::Left if self.col_aligns.get(col).copied().flatten() == Some(Align::Left) => Some(Align::Left),
            Align::Center => Some(Align::Center),
            Align::Right => Some(Align::Right),
            _ => None,
        }
    }

    pub fn sync_col_aligns(&mut self) {
        let old = std::mem::take(&mut self.col_aligns);
        let aligns: Vec<Option<Align>> = (0..self.ncols()).map(|col| {
            match self.uniform_column_align(col) {
                Some(Align::Left) if old.get(col).copied().flatten().is_some() => Some(Align::Left),
                Some(Align::Center) => Some(Align::Center),
                Some(Align::Right) => Some(Align::Right),
                _ => None,
            }
        }).collect();
        if aligns.iter().any(Option::is_some) { self.col_aligns = aligns; }
    }

    /// Visible cells as `(top, left, rowspan, colspan, cell)`.
    fn take_cells(&mut self) -> Vec<(usize, usize, usize, usize, TableCell)> {
        let mut out = vec![];
        for (r, row) in std::mem::take(&mut self.rows).into_iter().enumerate() {
            for (c, cell) in row.into_iter().enumerate() {
                if !cell.is_covered() {
                    out.push((r, c, cell.rowspan as usize, cell.colspan as usize, cell));
                }
            }
        }
        out
    }

    /// Lays cells out on an `nrows × ncols` grid; free slots get empty cells.
    fn put_cells(&mut self, nrows: usize, cells: Vec<(usize, usize, usize, usize, TableCell)>) {
        let n = self.col_widths.len();
        let mut rows: Vec<Vec<Option<TableCell>>> = (0..nrows).map(|_| (0..n).map(|_| None).collect()).collect();
        for (r, c, rs, cs, mut cell) in cells {
            if rs == 0 || cs == 0 || r >= nrows || c >= n {
                continue;
            }
            cell.rowspan = rs as u32;
            cell.colspan = cs as u32;
            for row in rows.iter_mut().skip(r).take(rs) {
                for slot in row.iter_mut().skip(c).take(cs) {
                    *slot = Some(TableCell::covered());
                }
            }
            rows[r][c] = Some(cell);
        }
        self.rows = rows.into_iter().map(|row| row.into_iter().map(|c| c.unwrap_or_else(TableCell::empty)).collect()).collect();
        self.repair();
    }

    /// A new empty row before row `at`; cells merged across that boundary grow.
    pub fn insert_row(&mut self, at: usize) {
        if !self.row_revisions_aligned() { return; }
        let at = at.min(self.rows.len());
        let reference = if at > 0 { self.rows.get(at - 1) } else { self.rows.first() };
        let aligns: Vec<Align> = (0..self.ncols()).map(|col| {
            reference.and_then(|row| row.get(col)).and_then(|cell| cell.blocks.first()).map(|block| block.align).or_else(|| self.col_aligns.get(col).copied().flatten()).unwrap_or(Align::Left)
        }).collect();
        let nrows = self.rows.len() + 1;
        let cells = self.take_cells().into_iter().map(|(r, c, rs, cs, cell)| {
            let (top, end) = (r + (r >= at) as usize, r + rs + (r + rs > at) as usize);
            (top, c, end - top, cs, cell)
        });
        let cells = cells.collect();
        self.row_revisions.insert(at, None);
        self.put_cells(nrows, cells);
        if let Some(row) = self.rows.get_mut(at) {
            for (col, cell) in row.iter_mut().enumerate() {
                if !cell.is_covered() {
                    for block in &mut cell.blocks { block.align = aligns.get(col).copied().unwrap_or(Align::Left); }
                }
            }
        }
    }

    /// A new empty column before column `at` (default width).
    pub fn insert_col(&mut self, at: usize) {
        self.column_revisions.resize(self.ncols(), None);
        let at = at.min(self.col_widths.len());
        let nrows = self.rows.len();
        let cells = self.take_cells().into_iter().map(|(r, c, rs, cs, cell)| {
            let (left, end) = (c + (c >= at) as usize, c + cs + (c + cs > at) as usize);
            (r, left, rs, end - left, cell)
        });
        let cells = cells.collect();
        if !self.col_aligns.is_empty() { self.col_aligns.insert(at, None); }
        self.col_widths.insert(at, Self::DEFAULT_WIDTH);
        self.column_revisions.insert(at, None);
        self.put_cells(nrows, cells);
    }

    /// Removes rows `range`; merged cells shrink, and one that started in
    /// the range moves (with its content) to the first row after it.
    pub fn delete_rows(&mut self, range: std::ops::Range<usize>) {
        if !self.row_revisions_aligned() { return; }
        let (a, b) = (range.start, range.end.min(self.rows.len()));
        if a >= b {
            return;
        }
        let f = |x: usize| if x <= a { x } else if x >= b { x - (b - a) } else { a };
        let nrows = self.rows.len() - (b - a);
        let cells = self.take_cells().into_iter().map(|(r, c, rs, cs, cell)| {
            let (top, end) = (f(r), f(r + rs));
            (top, c, end.saturating_sub(top), cs, cell)
        });
        let cells = cells.collect();
        self.row_revisions.drain(a..b);
        self.put_cells(nrows, cells);
    }

    pub fn delete_cols(&mut self, range: std::ops::Range<usize>) {
        self.column_revisions.resize(self.ncols(), None);
        let (a, b) = (range.start, range.end.min(self.col_widths.len()));
        if a >= b {
            return;
        }
        let f = |x: usize| if x <= a { x } else if x >= b { x - (b - a) } else { a };
        let nrows = self.rows.len();
        let cells = self.take_cells().into_iter().map(|(r, c, rs, cs, cell)| {
            let (left, end) = (f(c), f(c + cs));
            (r, left, rs, end.saturating_sub(left), cell)
        });
        let cells = cells.collect();
        if !self.col_aligns.is_empty() { self.col_aligns.drain(a..b); }
        self.col_widths.drain(a..b);
        self.column_revisions.drain(a..b);
        self.put_cells(nrows, cells);
    }

    /// Moves rows `range` before row `to` (numbered as before the move, not
    /// inside the range). Callers keep merged cells whole: none may cross
    /// the range's edges or boundary `to`.
    pub fn move_rows(&mut self, range: std::ops::Range<usize>, to: usize) {
        let order = reordered(self.rows.len(), range, to);
        self.rows = permute(std::mem::take(&mut self.rows), &order);
        self.row_revisions = permute(std::mem::take(&mut self.row_revisions), &order);
        self.repair();
    }

    pub fn move_cols(&mut self, range: std::ops::Range<usize>, to: usize) {
        self.column_revisions.resize(self.ncols(), None);
        let order = reordered(self.col_widths.len(), range, to);
        self.column_revisions = permute(std::mem::take(&mut self.column_revisions), &order);
        if !self.col_aligns.is_empty() { self.col_aligns = order.iter().map(|&i| self.col_aligns.get(i).copied().flatten()).collect(); }
        self.col_widths = order.iter().map(|&i| self.col_widths[i]).collect();
        for row in &mut self.rows {
            *row = permute(std::mem::take(row), &order);
        }
        self.repair();
    }

    /// The smallest rectangle holding `r` that no merged cell crosses.
    pub fn expand(&self, mut r: CellRange) -> CellRange {
        loop {
            let mut grown = r;
            for row in r.top..=r.bottom {
                for col in r.left..=r.right {
                    let (or, oc) = self.origin(row, col);
                    let cell = &self.rows[or][oc];
                    grown.top = grown.top.min(or);
                    grown.left = grown.left.min(oc);
                    grown.bottom = grown.bottom.max(or + cell.rowspan.max(1) as usize - 1);
                    grown.right = grown.right.max(oc + cell.colspan.max(1) as usize - 1);
                }
            }
            if grown == r {
                return r;
            }
            r = grown;
        }
    }

    /// Visible cells inside `r` (reading order).
    pub fn cells_in(&self, r: CellRange) -> Vec<(usize, usize)> {
        self.cells().filter(|(row, col, _)| r.contains(*row, *col)).map(|(row, col, _)| (row, col)).collect()
    }

    /// Merges `r` into its top-left cell, which takes every non-empty
    /// cell's content in reading order.
    pub fn merge(&mut self, r: CellRange) {
        let r = self.expand(r);
        let cells = self.cells_in(r);
        if cells.len() < 2 {
            return;
        }
        let mut blocks = vec![];
        for &(row, col) in &cells {
            let cell = std::mem::replace(&mut self.rows[row][col], TableCell::covered());
            let empty = cell.blocks.iter().all(|b| b.text.is_empty() && b.children.is_empty() && b.kind.has_text());
            if !empty {
                blocks.extend(cell.blocks);
            }
            if (row, col) == (r.top, r.left) {
                self.rows[row][col] = TableCell { blocks: vec![], ..cell };
            }
        }
        let origin = &mut self.rows[r.top][r.left];
        if blocks.is_empty() {
            blocks.push(Block::text(""));
        }
        origin.blocks = blocks;
        origin.rowspan = (r.bottom - r.top + 1) as u32;
        origin.colspan = (r.right - r.left + 1) as u32;
    }

    /// Splits the merged cell at `(r, c)`; its content stays in the first slot.
    pub fn unmerge(&mut self, r: usize, c: usize) {
        let (rs, cs) = { let cell = &self.rows[r][c]; (cell.rowspan as usize, cell.colspan as usize) };
        let aligns: Vec<Align> = (c..c + cs).map(|col| {
            self.rows.iter().find_map(|row| row.get(col).filter(|cell| !cell.is_covered()).and_then(|cell| cell.blocks.first()).map(|block| block.align)).or_else(|| self.col_aligns.get(col).copied().flatten()).unwrap_or(Align::Left)
        }).collect();
        self.rows[r][c].rowspan = 1;
        self.rows[r][c].colspan = 1;
        for row in self.rows.iter_mut().skip(r).take(rs) {
            for (col_index, slot) in row.iter_mut().enumerate().skip(c).take(cs) {
                if slot.is_covered() {
                    *slot = TableCell::empty();
                    for block in &mut slot.blocks { block.align = aligns[col_index - c]; }
                }
            }
        }
    }

}

/// The old index of each of `n` lines after `range` moves before `to`.
fn reordered(n: usize, range: std::ops::Range<usize>, to: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).filter(|i| !range.contains(i)).collect();
    let at = order.iter().filter(|&&i| i < to).count();
    order.splice(at..at, range);
    order
}

fn permute<T>(v: Vec<T>, order: &[usize]) -> Vec<T> {
    let mut old: Vec<Option<T>> = v.into_iter().map(Some).collect();
    order.iter().filter_map(|&i| old.get_mut(i)?.take()).collect()
}

/// An inclusive rectangle of grid slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRange {
    pub top: usize,
    pub left: usize,
    pub bottom: usize,
    pub right: usize,
}

impl CellRange {
    pub fn span(a: (usize, usize), b: (usize, usize)) -> Self {
        CellRange { top: a.0.min(b.0), left: a.1.min(b.1), bottom: a.0.max(b.0), right: a.1.max(b.1) }
    }

    pub fn contains(&self, r: usize, c: usize) -> bool {
        (self.top..=self.bottom).contains(&r) && (self.left..=self.right).contains(&c)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SectionBreak {
    #[default]
    NextPage,
    NextColumn,
    Continuous,
    EvenPage,
    OddPage,
}

impl SectionBreak {
    pub fn is_next_page(&self) -> bool { *self == Self::NextPage }
    pub fn from_ooxml(value: Option<&str>) -> Self {
        match value {
            Some("nextColumn") => Self::NextColumn,
            Some("continuous") => Self::Continuous,
            Some("evenPage") => Self::EvenPage,
            Some("oddPage") => Self::OddPage,
            _ => Self::NextPage,
        }
    }

    pub fn ooxml(self) -> &'static str {
        match self {
            Self::NextPage => "nextPage",
            Self::NextColumn => "nextColumn",
            Self::Continuous => "continuous",
            Self::EvenPage => "evenPage",
            Self::OddPage => "oddPage",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BlockKind {
    Text,
    Heading { level: u8, seq_auto: bool },
    Bullet,
    Ordered { seq: Option<u32> },
    Todo { done: bool },
    Code { lang: String, caption: Option<String>, wrap: bool },
    Quote,
    Callout {
        emoji: String,
        bg: Option<ColorName>,
        border: Option<ColorName>,
        text_color: Option<ColorName>,
    },
    Divider,
    /// 分页符: a local extension (`<page-break/>`); the writer paginates, the
    /// note editor draws a dashed marker.
    PageBreak,
    Image {
        /// Which DocxXML attribute carries the source: `path`, `href` or `src`.
        src_kind: String,
        src: String,
        /// Displayed size in px of the visible (cropped) part; None: the
        /// natural size.
        width: Option<f32>,
        height: Option<f32>,
        caption: Option<String>,
        /// Visible part as [left, top, right, bottom] fractions of the full
        /// image (the `image.crop` attribute); None: uncropped.
        crop: Option<[f32; 4]>,
        /// Text wrapping (docx `wp:anchor`): None = 嵌入型 (`wp:inline`).
        wrap: Option<ImageWrap>,
    },
    /// 分节符: the section *ending here* (docx `w:pPr/w:sectPr`). `setup` is
    /// the parsed page setup; `raw` keeps the imported `w:sectPr` verbatim
    /// and is written back untouched unless `set_section_page` clears it.
    Section {
        setup: Box<PageSetup>,
        raw: String,
        /// Resolved source-package references, retained when section properties change.
        source_hf_refs: Option<Box<SectionHeaderFooterRefs>>,
    },
    /// 文本框/形状 (task-35): an atomic box whose `text` is the body
    /// (one RichText; docx `w:txbxContent` / `v:textbox`). Edited through a
    /// dialog — `has_text` stays false so the caret never enters it.
    TextBox(TextBox),
    /// 图表 (插入 › 图表): an atomic category chart, docx `c:chartSpace`.
    Chart(Box<ChartBlock>),
    Table(Table),
    Grid,
    /// One column of a grid; children hold content.
    Column { ratio: f32 },
    /// 子页面列表 (`<sub-page-list/>`): lists the document's child pages.
    SubPageList,
    /// 倒计时 (an add-on block; `<countdown …/>` is ours).
    Countdown(Countdown),
    /// 视频或文件 (`<source>`, or `<figure view-type><source/></figure>`).
    File(FileBlock),
    /// Any element we don't model; kept verbatim for round-tripping.
    Raw { tag: String, xml: String },
}

impl BlockKind {
    /// Blocks that own a rich-text line that the caret can enter.
    pub fn has_text(&self) -> bool {
        matches!(
            self,
            BlockKind::Text
                | BlockKind::Heading { .. }
                | BlockKind::Bullet
                | BlockKind::Ordered { .. }
                | BlockKind::Todo { .. }
                | BlockKind::Code { .. }
        )
    }

    /// Container blocks whose children are rendered inside them.
    pub fn is_container(&self) -> bool {
        matches!(
            self,
            BlockKind::Quote | BlockKind::Callout { .. } | BlockKind::Grid | BlockKind::Column { .. }
        )
    }

    /// Text blocks that take indented children (Tab, drop as first child).
    pub fn nests(&self) -> bool {
        matches!(self, BlockKind::Text | BlockKind::Heading { .. } | BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. })
    }

    pub fn is_list(&self) -> bool {
        matches!(self, BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. })
    }

    /// Blocks the handle menu's 颜色 can give a background (the
    /// `background_color` block style).
    pub fn takes_bg(&self) -> bool {
        matches!(
            self,
            BlockKind::Text | BlockKind::Heading { .. } | BlockKind::Bullet | BlockKind::Ordered { .. } | BlockKind::Todo { .. } | BlockKind::Quote
        )
    }
}

/// 图表: the chart model shared with 表格 and 演示 (`pureoffice_opc::chart`)
/// at a displayed size in px.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartBlock {
    pub chart: pureoffice_opc::chart::Chart,
    pub w: f32,
    pub h: f32,
}

impl ChartBlock {
    /// A starter chart of `kind` (三个系列 × 四个类别, like the other apps).
    pub fn sample(kind: pureoffice_opc::chart::ChartKind) -> ChartBlock {
        use pureoffice_opc::chart::{Chart, ChartKind, Series};
        let series = |name: &str, values: [f64; 4]| Series { name: name.into(), values: values.iter().map(|v| Some(*v)).collect(), category_formula: None, value_formula: None, plot: None, x: None };
        let mut chart = Chart { title: "图表标题".into(), kind: ChartKind::Column, categories: ["类别 1", "类别 2", "类别 3", "类别 4"].map(String::from).to_vec(), series: vec![series("系列 1", [4.3, 2.5, 3.5, 4.5]), series("系列 2", [2.4, 4.4, 1.8, 2.8]), series("系列 3", [2., 2., 3., 5.])], colors: vec![] };
        if kind == ChartKind::Pie { chart.series.truncate(1); }
        let _ = chart.set_kind(kind);
        ChartBlock { chart, w: 480., h: 288. }
    }
}

/// A text box / preset shape (docx `wps:wsp`, VML `v:shape`).
/// The body lives on `Block::text`; `TextBox` carries only the geometry.
#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    /// Box width/height in px (docx `wp:extent`/`v:shape` style); `None`
    /// autosizes to the body.
    pub w: Option<f32>,
    pub h: Option<f32>,
    /// Solid fill (`solidFill`/`fillcolor`); `None` = the theme surface.
    pub fill: Option<ColorName>,
    /// Outline color (`a:ln`/`strokecolor`); `None` = the theme line.
    pub stroke: Option<ColorName>,
    /// 0 = none; px of the outline.
    pub stroke_w: f32,
    /// The preset geometry.
    pub shape: BoxShape,
    /// Floating wrap like an Image (`wp:anchor`); `None` = 嵌入型.
    pub wrap: Option<ImageWrap>,
    pub word_art: Option<WordArt>,
    /// A floating shape's offset in px from its column (x) and anchor
    /// paragraph (y): `wp:positionH/V wp:posOffset`. Ignored while 嵌入型.
    pub pos: (f32, f32),
    /// 竖排: top to bottom, columns right to left (`vert="eaVert"`).
    pub vertical: bool,
}

impl Default for TextBox {
    fn default() -> Self {
        TextBox { w: Some(200.), h: Some(80.), fill: None, stroke: None, stroke_w: 1., shape: BoxShape::Rect, wrap: None, word_art: None, pos: (0., 0.), vertical: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WordArt {
    pub fill: ColorName,
    pub outline: Option<ColorName>,
    pub outline_width: f32,
    pub shadow: bool,
    /// Text size in px.
    pub font_size: f32,
    pub gradient: Option<ColorName>,
    pub warp: WordArtWarp,
    pub warp_amount: Option<f32>,
    pub warp_shift: f32,
    pub glow: Option<ColorName>,
    pub reflection: bool,
    pub style_present: bool,
    pub opaque_warp_xml: Option<String>,
    pub opaque_effect_xml: Vec<String>,
    pub opaque_empty_effect_runs: Vec<String>,
    pub emit_native_empty_effects: bool,
}

impl Default for WordArt {
    fn default() -> Self { Self {fill:ColorName("blue".into()),outline:None,outline_width:1.,shadow:false,font_size:32.,gradient:None,warp:WordArtWarp::None,warp_amount:None,warp_shift:0.,glow:None,reflection:false,style_present:true,opaque_warp_xml:None,opaque_effect_xml:vec![],opaque_empty_effect_runs:vec![],emit_native_empty_effects:false} }
}
impl WordArt {
    pub fn advanced(&self) -> bool {self.warp!=WordArtWarp::None || self.gradient.is_some() || self.glow.is_some() || self.reflection || self.opaque_warp_xml.is_some() || !self.opaque_effect_xml.is_empty() || !self.opaque_empty_effect_runs.is_empty()}
}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum WordArtWarp { #[default] None, CurveUp, CurveDown, Wave, Inflate, Deflate }
impl WordArtWarp {
    pub fn name(self) -> &'static str {match self {Self::None=>"textNoShape",Self::CurveUp=>"textCurveUp",Self::CurveDown=>"textCurveDown",Self::Wave=>"textWave1",Self::Inflate=>"textInflate",Self::Deflate=>"textDeflate"}}
    pub fn of(s:&str) -> Option<Self> {match s {"textNoShape"|"textPlain"=>Some(Self::None),"textCurveUp"=>Some(Self::CurveUp),"textCurveDown"=>Some(Self::CurveDown),"textWave1"=>Some(Self::Wave),"textInflate"=>Some(Self::Inflate),"textDeflate"=>Some(Self::Deflate),_=>None}}
    pub fn adjustment(self) -> (f32,f32) {match self {Self::CurveUp|Self::CurveDown=>(0.45977,0.56338),Self::Wave=>(0.125,0.2),Self::Inflate=>(0.1875,0.2),Self::Deflate=>(0.1875,0.375),Self::None=>(0.,0.)}}
}

/// Preset shapes we draw + round-trip (`a:prstGeom` / VML `o:shapeType` or
/// `path`): the 插入 › 形状 gallery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoxShape {
    #[default]
    Rect,
    RoundRect,
    Ellipse,
    Triangle,
    Diamond,
    Hexagon,
    Star,
    /// `line`: a stroked line (w = its length, h ignored).
    Line,
    Arrow,
    /// 标注: a rectangle with a speech tail (`wedgeRectCallout`).
    Callout,
}

impl BoxShape {
    /// The 插入 › 形状 gallery: (shape, 中文, English).
    pub const GALLERY: [(BoxShape, &'static str, &'static str); 10] = [(BoxShape::Rect, "矩形", "Rectangle"), (BoxShape::RoundRect, "圆角矩形", "Rounded rectangle"), (BoxShape::Ellipse, "椭圆", "Oval"), (BoxShape::Triangle, "三角形", "Triangle"), (BoxShape::Diamond, "菱形", "Diamond"), (BoxShape::Hexagon, "六边形", "Hexagon"), (BoxShape::Star, "五角星", "Star"), (BoxShape::Arrow, "右箭头", "Right arrow"), (BoxShape::Line, "直线", "Line"), (BoxShape::Callout, "矩形标注", "Callout")];
    /// `a:prstGeom` / docxml `shape` value.
    pub fn name(self) -> &'static str {
        match self {
            BoxShape::Rect => "rect",
            BoxShape::RoundRect => "roundRect",
            BoxShape::Ellipse => "ellipse",
            BoxShape::Triangle => "triangle",
            BoxShape::Diamond => "diamond",
            BoxShape::Hexagon => "hexagon",
            BoxShape::Star => "star5",
            BoxShape::Line => "line",
            BoxShape::Arrow => "rightArrow",
            BoxShape::Callout => "wedgeRectCallout",
        }
    }
    pub fn of(s: &str) -> Self {
        match s {
            "ellipse" | "oval" => BoxShape::Ellipse,
            "roundRect" | "roundrect" => BoxShape::RoundRect,
            "triangle" => BoxShape::Triangle,
            "diamond" => BoxShape::Diamond,
            "hexagon" => BoxShape::Hexagon,
            "star5" => BoxShape::Star,
            "line" | "straightConnector1" => BoxShape::Line,
            "rightArrow" | "arrow" => BoxShape::Arrow,
            "wedgeRectCallout" => BoxShape::Callout,
            _ => BoxShape::Rect,
        }
    }
    /// VML `o:shapeType` (plain `v:shape` ≈ rect).
    pub fn vml(self) -> &'static str {
        match self {
            BoxShape::RoundRect => "roundrect",
            BoxShape::Ellipse => "oval",
            BoxShape::Line => "line",
            _ => "rect",
        }
    }
    /// The outline as a closed polygon in a `w`×`h` box (y down); empty for
    /// `Line` (a stroke, not a region). Screen and PDF draw the same points.
    pub fn outline(self, w: f32, h: f32) -> Vec<(f32, f32)> {
        use std::f32::consts::{PI, TAU};
        let ring = |n: usize, r: &dyn Fn(usize) -> f32, start: f32| (0..n).map(|i| { let a = start + i as f32 * TAU / n as f32; (w / 2. + w / 2. * r(i) * a.cos(), h / 2. + h / 2. * r(i) * a.sin()) }).collect::<Vec<_>>();
        match self {
            BoxShape::Line => vec![],
            BoxShape::Rect => vec![(0., 0.), (w, 0.), (w, h), (0., h)],
            BoxShape::RoundRect => {
                let r = w.min(h) * 0.1667;
                let mut pts = vec![];
                for (cx, cy, a0) in [(w - r, r, -PI / 2.), (w - r, h - r, 0.), (r, h - r, PI / 2.), (r, r, PI)] {
                    for i in 0..=6 { let a = a0 + i as f32 * PI / 12.; pts.push((cx + r * a.cos(), cy + r * a.sin())); }
                }
                pts
            }
            BoxShape::Ellipse => ring(64, &|_| 1., 0.),
            BoxShape::Triangle => vec![(w / 2., 0.), (w, h), (0., h)],
            BoxShape::Diamond => vec![(w / 2., 0.), (w, h / 2.), (w / 2., h), (0., h / 2.)],
            BoxShape::Hexagon => { let d = w * 0.25; vec![(d, 0.), (w - d, 0.), (w, h / 2.), (w - d, h), (d, h), (0., h / 2.)] }
            BoxShape::Star => ring(10, &|i| if i % 2 == 0 { 1. } else { 0.382 }, -PI / 2.),
            BoxShape::Arrow => { let (t, s) = (h * 0.25, w - (h / 2.).min(w * 0.5)); vec![(0., t), (s, t), (s, 0.), (w, h / 2.), (s, h), (s, h - t), (0., h - t)] }
            BoxShape::Callout => { let b = h * 0.78; vec![(0., 0.), (w, 0.), (w, b), (w * 0.42, b), (w * 0.2, h), (w * 0.25, b), (0., b)] }
        }
    }
    /// Where the body text sits inside the outline: (left, top, right, bottom)
    /// insets as fractions of the box.
    pub fn text_inset(self) -> (f32, f32, f32, f32) {
        match self {
            BoxShape::Triangle => (0.25, 0.45, 0.25, 0.05),
            BoxShape::Diamond => (0.25, 0.25, 0.25, 0.25),
            BoxShape::Hexagon => (0.15, 0., 0.15, 0.),
            BoxShape::Star => (0.3, 0.35, 0.3, 0.25),
            BoxShape::Ellipse => (0.14, 0.14, 0.14, 0.14),
            BoxShape::Arrow => (0., 0.25, 0.25, 0.25),
            BoxShape::Callout => (0., 0., 0., 0.22),
            _ => (0., 0., 0., 0.),
        }
    }
}

/// The countdown add-on's record: `{duration, startTime, isNotify, color,
/// timingType, settingData}`.
#[derive(Clone, Debug, PartialEq)]
pub struct Countdown {
    /// Seconds; the set length plus one, as the add-on stores it.
    pub duration: f64,
    /// Unix ms the countdown started; 0: never set (shows 00:00:00:00).
    pub start: u64,
    /// 倒计时结束时显示气泡提醒.
    pub notify: bool,
    /// One of `COUNTDOWN_COLORS`.
    pub color: String,
    /// 选择具体日期 (else 输入倒计时时长).
    pub by_date: bool,
    /// The settings dialog's last values: days, hours, minutes, seconds.
    pub dhms: [u32; 4],
    /// …and the end as "YYYY-MM-DD" / "HH:mm".
    pub date: String,
    pub time: String,
}

/// An attachment: a local file (`path`, under the library's assets) or a
/// cloud token we can't fetch.
#[derive(Clone, Debug, PartialEq)]
pub struct FileBlock {
    /// `path` or `token`.
    pub src_kind: String,
    pub src: String,
    pub name: String,
    pub view: FileView,
}

/// 卡片视图 / 预览视图 (文本视图 is an inline `<source>` in a paragraph).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileView {
    Card,
    Preview,
}

/// 红 / 橙 / 黄 / 绿 / 蓝 / 紫 / 灰; orange is the default.
pub const COUNTDOWN_COLORS: [&str; 7] = ["#F76964", "#FF8800", "#FFC60A", "#62D256", "#4E83FD", "#935AF6", "#BBBFC4"];

impl Default for Countdown {
    fn default() -> Self {
        Countdown {
            duration: 0.,
            start: 0,
            notify: true,
            color: COUNTDOWN_COLORS[1].into(),
            by_date: false,
            dhms: [0; 4],
            date: String::new(),
            time: String::new(),
        }
    }
}

impl Countdown {
    /// Whole seconds left at `now_ms` (`round(duration) - ceil(elapsed)`),
    /// never below 0.
    pub fn remaining(&self, now_ms: u64) -> u64 {
        if self.start == 0 {
            return 0;
        }
        let elapsed = (now_ms.saturating_sub(self.start) as f64 / 1000.).ceil();
        (self.duration.round() - elapsed).max(0.) as u64
    }
}

/// Default, even, first; each pair is header then footer.
pub type SectionHeaderFooterRefs = [Option<String>; 6];

/// A block of a document: a shared handle on its [`BlockData`]. Cloning one
/// (so cloning a whole document: an undo step, the copy a save writes) only
/// counts another owner; the first change to a shared block, its children and
/// table cells included, copies that block and leaves the other owners' alone.
/// Two handles on the same data are therefore always equal ([`Block::same`]).
#[derive(Clone)]
pub struct Block(std::sync::Arc<BlockData>);

impl std::ops::Deref for Block {
    type Target = BlockData;
    fn deref(&self) -> &BlockData { &self.0 }
}

impl std::ops::DerefMut for Block {
    fn deref_mut(&mut self) -> &mut BlockData { std::sync::Arc::make_mut(&mut self.0) }
}

impl PartialEq for Block {
    fn eq(&self, other: &Self) -> bool { self.same(other) || *self.0 == *other.0 }
}

impl std::fmt::Debug for Block {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.0.fmt(f) }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlockData {
    pub id: BlockId,
    pub kind: BlockKind,
    pub text: RichText,
    pub align: Align,
    /// Whole-block background (`background-color` on the block's tag), drawn
    /// behind the block and its children.
    pub bg: Option<ColorName>,
    pub children: Vec<Block>,
    /// Collapsed (`folded="true"`): hides children, and for a heading its
    /// section too.
    pub folded: bool,
    /// 段落属性: indents, line spacing, space before/after.
    pub para: Paragraph,
    pub paragraph_format_revision: Option<ParagraphFormatRevision>,
    pub paragraph_mark: Option<Tracked>,
    pub section_revision: Option<SectionRevision>,
    pub move_revision: Option<MoveRevision>,
    /// 样式、段落边框、制表位、首字下沉 (None for the common plain paragraph).
    pub ext: Option<Box<ParaExt>>,
}

/// Paragraph properties beyond [`Paragraph`]: the applied 样式 id
/// (`w:pStyle`), 段落边框 (`w:pBdr`), 制表位 (`w:tabs`) and 首字下沉
/// (`w:framePr w:dropCap`).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ParaExt {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub borders: Option<ParaBorders>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<TabStop>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drop_cap: Option<DropCap>,
    /// 表格样式 (table blocks only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<TableLook>,
}

/// A table's built-in style (`crate::table_style`) and which conditional
/// parts show; 标题行 / 首列 are the table's own `header_rows` / `header_col`.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TableLook {
    pub style: String,
    pub banded_rows: bool,
    pub banded_cols: bool,
    pub last_row: bool,
}

impl ParaExt {
    /// What a paragraph split off by Enter keeps (not the 首字下沉).
    pub fn for_split(&self) -> Option<Box<ParaExt>> {
        let e = ParaExt { drop_cap: None, ..self.clone() };
        (e != ParaExt::default()).then(|| Box::new(e))
    }
}

/// 段落边框: one line on the chosen sides (top, left, bottom, right).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ParaBorders {
    pub line: crate::page::BorderLine,
    pub sides: [bool; 4],
}

/// 制表位: `pos` px from the paragraph's left edge (the text column).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TabStop {
    pub pos: f32,
    pub align: TabAlign,
    pub leader: TabLeader,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TabAlign { #[default] Left, Center, Right, Decimal }
impl TabAlign {
    pub const ALL: [(TabAlign, &'static str, &'static str); 4] = [(TabAlign::Left, "左对齐", "Left"), (TabAlign::Center, "居中", "Center"), (TabAlign::Right, "右对齐", "Right"), (TabAlign::Decimal, "小数点对齐", "Decimal")];
    pub fn ooxml(self) -> &'static str { match self { Self::Left => "left", Self::Center => "center", Self::Right => "right", Self::Decimal => "decimal" } }
    pub fn of(v: &str) -> Option<Self> { match v { "left" | "start" => Some(Self::Left), "center" => Some(Self::Center), "right" | "end" => Some(Self::Right), "decimal" => Some(Self::Decimal), _ => None } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TabLeader { #[default] None, Dot, Hyphen, Underscore, MiddleDot }
impl TabLeader {
    pub const ALL: [(TabLeader, &'static str, &'static str); 5] = [(TabLeader::None, "无", "None"), (TabLeader::Dot, "……", "Dots"), (TabLeader::Hyphen, "------", "Hyphens"), (TabLeader::Underscore, "______", "Underline"), (TabLeader::MiddleDot, "······", "Middle dots")];
    pub fn ooxml(self) -> &'static str { match self { Self::None => "none", Self::Dot => "dot", Self::Hyphen => "hyphen", Self::Underscore => "underscore", Self::MiddleDot => "middleDot" } }
    pub fn of(v: &str) -> Self { match v { "dot" => Self::Dot, "hyphen" => Self::Hyphen, "underscore" | "heavy" => Self::Underscore, "middleDot" => Self::MiddleDot, _ => Self::None } }
    /// The fill character drawn across the tab's gap.
    pub fn fill(self) -> Option<char> { match self { Self::None => None, Self::Dot => Some('.'), Self::Hyphen => Some('-'), Self::Underscore => Some('_'), Self::MiddleDot => Some('·') } }
}

/// 首字下沉: the first character spans `lines` lines, in the text (下沉)
/// or in the left margin (悬挂).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DropCap {
    pub lines: u8,
    pub margin: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// Gap to the text, px.
    #[serde(default)]
    pub distance: f32,
}

/// 样式: a named paragraph style. Applying one writes its properties onto
/// the paragraph (and its runs); editing it rewrites the paragraphs that
/// use it. Built-in ids (`Normal`, `Heading1`…) override those styles.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct StyleDef {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub based_on: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// pt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    /// "left" | "center" | "right" | "both".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    /// px.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_before: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_after: Option<f32>,
    /// Line spacing multiple.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_spacing: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent_left: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent_first: Option<f32>,
}

impl From<BlockData> for Block {
    fn from(data: BlockData) -> Self { Block(std::sync::Arc::new(data)) }
}

impl Block {
    /// 独立成行 (DOCX `m:oMathPara`): an equation alone in its paragraph,
    /// centred or at the right.
    pub fn is_display_equation(&self) -> bool {
        matches!(self.kind, BlockKind::Text) && matches!(self.align, Align::Center | Align::Right) && self.text.text == "\u{fffc}"
            && self.text.spans().all(|(_, m)| m.inline.as_ref().is_some_and(|o| o.equation().is_some()))
    }

    /// Whether both are the same data, not only equal: one was cloned from the
    /// other and neither changed since. Costs one comparison.
    pub fn same(&self, other: &Block) -> bool { std::sync::Arc::ptr_eq(&self.0, &other.0) }

    /// The data, moved out when nothing else shares it.
    pub fn into_data(self) -> BlockData { std::sync::Arc::unwrap_or_clone(self.0) }

    pub fn new(kind: BlockKind, text: RichText) -> Self {
        BlockData {
            id: BlockId::new(),
            kind,
            text,
            align: Align::Left,
            bg: None,
            children: vec![],
            folded: false,
            para: Paragraph::default(),
            paragraph_format_revision: None,
            paragraph_mark: None,
            section_revision: None,
            move_revision: None,
            ext: None,
        }
        .into()
    }

    pub fn ext(&self) -> ParaExt { self.ext.as_deref().cloned().unwrap_or_default() }
    /// Edit the paragraph extension, dropping it again when it ends up empty.
    pub fn ext_mut(&mut self, f: impl FnOnce(&mut ParaExt)) {
        let mut e = self.ext();
        f(&mut e);
        self.ext = (e != ParaExt::default()).then(|| Box::new(e));
    }

    pub fn text(s: &str) -> Self {
        Block::new(BlockKind::Text, RichText::plain(s))
    }

    pub fn with_children(mut self, children: Vec<Block>) -> Self {
        self.children = children;
        self
    }

    /// Deep clone with fresh ids (used for paste / duplicate).
    pub fn fresh_ids(&self) -> Block {
        let mut b = self.clone();
        fn walk(b: &mut Block) {
            b.id = BlockId::new();
            for c in &mut b.children {
                walk(c);
            }
            if let BlockKind::Table(t) = &mut b.kind {
                for row in &mut t.rows {
                    for cell in row {
                        for c in &mut cell.blocks {
                            walk(c);
                        }
                    }
                }
            }
        }
        walk(&mut b);
        b
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub title: RichText,
    /// 文档图标: an emoji shown before the title (file-level, not undone).
    pub icon: Option<String>,
    pub cover: Option<Cover>,
    pub blocks: Vec<Block>,
    /// 批注 list: each [`Comment::id`] anchors into the block text via
    /// `Marks::comment`. Kept on the document (not Meta) so it travels with
    /// DocxXML round-trips, history snapshots and DOCX export.
    pub comments: Vec<Comment>,
    pub tracking: TrackSettings,
    /// 样式 definitions (custom styles and built-in overrides).
    pub styles: Vec<StyleDef>,
}

/// 批注: one margin note anchored to a run of text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comment {
    /// Anchor id (`Marks::comment`); unique inside one document.
    pub id: String,
    pub author: String,
    /// A date-only value from the dialog or an imported ISO timestamp.
    pub date: String,
    pub text: String,
    /// 已解决: the strip keeps it (grey) until 删除 removes the anchor too.
    pub resolved: bool,
}

impl Comment {
    pub fn new(id: impl Into<String>, author: impl Into<String>, date: impl Into<String>, text: impl Into<String>) -> Self {
        Comment { id: id.into(), author: author.into(), date: date.into(), text: text.into(), resolved: false }
    }
}

/// 封面: a local image plus `offset_ratio_x/y` (0 = centred).
#[derive(Clone, Debug, PartialEq)]
pub struct Cover {
    pub src: String,
    pub x: f32,
    pub y: f32,
}

impl Default for Document {
    fn default() -> Self {
        Document {
            title: RichText::default(),
            icon: None,
            cover: None,
            blocks: vec![Block::text("")],
            comments: vec![],
            tracking: TrackSettings::default(),
            styles: vec![],
        }
    }
}

/// Visit every RichText in the block tree, including table cells (the only
/// place nested text lives outside `Block.children`). Blocks whose text stays
/// as it was stay shared.
pub fn each_text_mut(blocks: &mut [Block], f: &mut dyn FnMut(&mut RichText)) {
    fn each(list: &[Block], f: &mut dyn FnMut(&mut RichText)) -> Option<Vec<Block>> {
        let mut own = list.to_vec();
        each_text_mut(&mut own, f);
        own.iter().zip(list).any(|(a, b)| !a.same(b)).then_some(own)
    }
    for b in blocks {
        let mut text = b.text.clone();
        f(&mut text);
        if text != b.text { b.text = text; }
        let cells: Vec<(usize, usize)> = if let BlockKind::Table(t) = &b.kind { t.rows.iter().enumerate().flat_map(|(r, row)| (0..row.len()).map(move |c| (r, c))).collect() } else { vec![] };
        for (r, c) in cells {
            let BlockKind::Table(t) = &b.kind else { break };
            if let Some(own) = each(&t.rows[r][c].blocks, f) && let BlockKind::Table(t) = &mut b.kind { t.rows[r][c].blocks = own; }
        }
        if let Some(own) = each(&b.children, f) { b.children = own; }
    }
}

pub fn each_text(blocks: &[Block], f: &mut dyn FnMut(&RichText)) {
    for b in blocks {
        f(&b.text);
        if let BlockKind::Table(t) = &b.kind {
            for row in &t.rows {
                for cell in row {
                    each_text(&cell.blocks, f);
                }
            }
        }
        each_text(&b.children, f);
    }
}

/// First block whose marks carry comment `id` and the byte range its anchor
/// covers there (first marked byte .. last marked byte). `None` when the
/// anchor text was deleted.
pub fn comment_anchor(blocks: &[Block], id: &str) -> Option<(BlockId, std::ops::Range<usize>)> {
    for b in blocks {
        let mut range: Option<std::ops::Range<usize>> = None;
        for (r, m) in b.text.spans() {
            if m.comment.as_deref() == Some(id) {
                range = Some(match range {
                    Some(e) => e.start..r.end,
                    None => r,
                });
            }
        }
        if let Some(r) = range {
            return Some((b.id, r));
        }
        if let BlockKind::Table(t) = &b.kind {
            for row in &t.rows {
                for cell in row {
                    if let Some(found) = comment_anchor(&cell.blocks, id) {
                        return Some(found);
                    }
                }
            }
        }
        if let Some(found) = comment_anchor(&b.children, id) {
            return Some(found);
        }
    }
    None
}

/// Every comment's anchor in `blocks`, in the order `comment_anchor` finds them: the first one with
/// an id is that comment's.
pub fn comment_anchors(blocks: &[Block], out: &mut Vec<(String, BlockId, std::ops::Range<usize>)>) {
    for b in blocks {
        let from = out.len();
        for (r, m) in b.text.spans() {
            let Some(id) = m.comment.as_deref() else { continue };
            match out[from..].iter_mut().find(|a| a.0 == id) { Some(a) => a.2.end = r.end, None => out.push((id.to_string(), b.id, r)) }
        }
        if let BlockKind::Table(t) = &b.kind { for cell in t.rows.iter().flatten() { comment_anchors(&cell.blocks, out); } }
        comment_anchors(&b.children, out);
    }
}

/// An @文档 mention: the document it points at, the block holding it, and
/// that block's text as plain runs (`Some(id)`: a mention, shown with the
/// target's live title).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DocLink {
    pub target: String,
    pub block: usize,
    pub line: Vec<(String, Option<String>)>,
}

fn link_line(t: &RichText) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = vec![];
    for (r, m) in t.spans() {
        let seg = &t.text[r];
        match m.inline.as_ref().and_then(Inline::doc_link) {
            Some(l) => out.push((l.title.clone(), Some(l.id.clone()))),
            None => {
                let s = match m.inline.as_ref().and_then(Inline::equation) {
                    Some(src) => src.to_string(),
                    None => seg.replace(['\u{fffc}', '\n'], " "),
                };
                match out.last_mut() {
                    Some((p, None)) => p.push_str(&s),
                    _ => out.push((s, None)),
                }
            }
        }
    }
    out
}

impl Document {
    /// A fresh, untouched document: no title and a single empty paragraph.
    pub fn is_blank(&self) -> bool {
        self.title.is_empty()
            && self.icon.is_none()
            && self.cover.is_none()
            && matches!(self.blocks.as_slice(), [b] if matches!(b.kind, BlockKind::Text) && b.text.is_empty() && b.children.is_empty())
    }

    /// Plain text of the whole document (for search and snippets).
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        fn walk(blocks: &[Block], out: &mut String) {
            for b in blocks {
                if !b.text.is_empty() {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(&b.text.plain_text());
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
        walk(&self.blocks, &mut out);
        out
    }

    /// Visit every block in document order, including table cells.
    pub fn for_each_block(&self, mut f: impl FnMut(&Block)) {
        fn walk(blocks: &[Block], f: &mut dyn FnMut(&Block)) {
            for b in blocks {
                f(b);
                walk(&b.children, f);
                if let BlockKind::Table(t) = &b.kind {
                    for row in &t.rows {
                        for cell in row {
                            walk(&cell.blocks, f);
                        }
                    }
                }
            }
        }
        walk(&self.blocks, &mut f);
    }

    /// The 日期提醒 in the document.
    pub fn reminders(&self) -> Vec<InlineReminder> {
        let mut out = vec![];
        self.for_each_block(|b| out.extend(b.text.runs.iter().filter_map(|r| r.marks.inline.as_ref().and_then(Inline::reminder)).copied()));
        out
    }

    /// Its @文档 mentions, one per (target, block): the block's position in
    /// `for_each_block` order and its text, for 反向引用.
    pub fn doc_links(&self) -> Vec<DocLink> {
        let mut out: Vec<DocLink> = vec![];
        let mut ord = 0;
        self.for_each_block(|b| {
            let here = ord;
            ord += 1;
            if !b.text.text.contains('\u{fffc}') {
                return;
            }
            let mut line: Option<Vec<(String, Option<String>)>> = None;
            for (_, m) in b.text.spans() {
                let Some(l) = m.inline.as_ref().and_then(Inline::doc_link) else { continue };
                if out.iter().any(|d| d.block == here && d.target == l.id) {
                    continue;
                }
                let line = line.get_or_insert_with(|| link_line(&b.text)).clone();
                out.push(DocLink { target: l.id.clone(), block: here, line });
            }
        });
        out
    }

    /// Sources of the images and attachments (blocks and inline files).
    pub fn asset_sources(&self) -> Vec<String> {
        let mut out = vec![];
        self.for_each_block(|b| {
            match &b.kind {
                BlockKind::Image { src, .. } => out.push(src.clone()),
                BlockKind::File(f) if f.src_kind == "path" => out.push(f.src.clone()),
                _ => {}
            }
            for r in &b.text.runs {
                if let Some(f) = r.marks.inline.as_ref().and_then(Inline::file)
                    && f.src_kind == "path"
                {
                    out.push(f.src.clone());
                }
            }
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rich_text_replace_and_marks() {
        let mut t = RichText::plain("hello world");
        t.update_marks(0..5, |m| m.bold = true);
        assert_eq!(t.runs.len(), 2);
        assert!(t.all_marks(0..5, |m| m.bold));
        t.replace(5..6, &RichText::plain(", "));
        assert_eq!(t.text, "hello, world");
        assert_eq!(t.runs.len(), 2);
        let tail = t.split_off(7);
        assert_eq!(tail.text, "world");
        assert_eq!(t.text, "hello, ");
        assert!(t.marks_at(3).bold);
        assert!(!t.marks_at(7).bold);
        assert!(t.marks_at(5).bold);
    }

    fn grid(nr: usize, nc: usize) -> Table {
        let rows = (0..nr)
            .map(|r| (0..nc).map(|c| TableCell { blocks: vec![Block::text(&format!("{r}{c}"))], ..TableCell::empty() }).collect())
            .collect();
        Table { column_grid: None, column_revisions: vec![None; nc], col_widths: vec![100.; nc], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None; nr], rows }
    }

    fn text(t: &Table, r: usize, c: usize) -> String {
        t.rows[r][c].blocks.iter().map(|b| b.text.text.clone()).collect::<Vec<_>>().join("+")
    }

    #[test]
    fn table_row_revision_indices_follow_model_edits_and_repair_keeps_orphans() {
        let mut t = grid(3, 2);
        let marker = Tracked { kind: TrackKind::Ins, id: "42".into(), author: "Ada".into(), date: "date".into() };
        t.row_revisions[1] = Some(marker.clone());
        t.insert_row(0);
        assert_eq!(t.row_revisions[2], Some(marker.clone()));
        t.delete_rows(0..1);
        assert_eq!(t.row_revisions[1], Some(marker.clone()));
        t.move_rows(1..2, 3);
        assert_eq!(t.row_revisions[2], Some(marker.clone()));
        assert!(t.row_revisions_aligned());
        t.row_revisions.push(Some(marker));
        let invalid = t.clone();
        t.repair();
        assert_eq!(t, invalid);
    }

    #[test]
    fn table_merge_insert_delete() {
        let mut t = grid(3, 3);
        t.merge(CellRange::span((0, 0), (1, 1)));
        assert_eq!((t.rows[0][0].rowspan, t.rows[0][0].colspan), (2, 2));
        assert_eq!(text(&t, 0, 0), "00+01+10+11");
        assert!(t.rows[1][1].is_covered());
        assert_eq!(t.origin(1, 1), (0, 0));
        // A range touching a merged cell grows to hold all of it.
        assert_eq!(t.expand(CellRange::span((1, 1), (1, 2))), CellRange::span((0, 0), (1, 2)));
        // Inserting inside the merge stretches it; at its edge it doesn't.
        t.insert_row(1);
        assert_eq!(t.rows.len(), 4);
        assert_eq!(t.rows[0][0].rowspan, 3);
        assert!(!t.rows[1][2].is_covered());
        t.insert_col(0);
        assert_eq!(t.ncols(), 4);
        assert_eq!(t.rows[0][1].colspan, 2);
        // Deleting the merge's first row moves it down a row.
        t.delete_rows(0..1);
        assert_eq!(t.rows[0][1].rowspan, 2);
        assert_eq!(text(&t, 0, 1), "00+01+10+11");
        t.delete_cols(1..2);
        assert_eq!(t.rows[0][1].colspan, 1);
        t.unmerge(0, 1);
        assert_eq!(t.cells().count(), 9);
    }
}
