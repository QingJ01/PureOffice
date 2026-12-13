//! The field-heavy dialogs: 页面设置, 字体与效果, 段落, 插入表格…, 插入公式,
//! 超链接, 批注, 图片题注. Field text lives in the `TextField`s of
//! `crate::writer::dialogs::Dialogs`; these structs only hold the toggles and
//! the seeded document state.

use super::{widgets::*, Dialog, Dialogs, FieldSlot};
use crate::page::{HeaderFooter, PageSetup};
use crate::settings::{label, tr};
use crate::theme;
use gpui::*;

// ------------------------------------------------------------------ 页面设置

/// 页面设置 (7.1): 方向 chips + 8 个厘米输入 + 版式（页眉/页脚位置 +
/// 首页不同）。`custom_mm` 记忆用户手填的非预设纸张。
#[derive(Clone)]
pub struct PageSetupDialog {
    pub setup: PageSetup,
    /// Remembered custom 纸张宽度/高度 in mm — refills 纸张宽度/高度 so a
    /// custom paper survives reopening.
    pub custom_mm: Option<(f32, f32)>,
    /// 页眉/页脚位置 (无/左/中/右 + 页码)，映射 `HeaderFooter.align` +
    /// `page_number`.
    pub header_place: HeaderPlace,
    pub footer_place: HeaderPlace,
    pub error: Option<&'static str>,
}

/// 页眉/页脚放哪边 (7.1 版式 / 7.10 位置共用的枚举).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderPlace {
    None,
    Left,
    Center,
    Right,
    /// 页脚专用：只放页码域.
    PageNumber,
}

impl HeaderPlace {
    fn align(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            _ => "center",
        }
    }

    pub fn of(hf: &HeaderFooter) -> Self {
        if hf.is_empty() {
            Self::None
        } else if hf.page_number && hf.text.trim().is_empty() {
            Self::PageNumber
        } else {
            match hf.align.as_str() {
                "left" => Self::Left,
                "right" => Self::Right,
                _ => Self::Center,
            }
        }
    }

    pub fn apply(self, hf: &mut HeaderFooter) {
        match self {
            Self::None => {
                hf.text.clear();
                hf.page_number = false;
                hf.images.clear();
            }
            Self::PageNumber => hf.page_number = true,
            _ => {
                hf.align = self.align().into();
                hf.page_number = false;
            }
        }
    }

    fn label(self) -> SharedString {
        match self {
            Self::None => tr("无", "None").into(),
            Self::Left => tr("左侧", "Left").into(),
            Self::Center => tr("中间", "Centre").into(),
            Self::Right => tr("右侧", "Right").into(),
            Self::PageNumber => tr("页码", "Page number").into(),
        }
    }

    /// Cycle the single 位置 button: 无→左→中→右(→页码)→无.
    fn next(self, footer: bool) -> Self {
        use HeaderPlace::*;
        match (self, footer) {
            (None, _) => Left,
            (Left, _) => Center,
            (Center, _) => Right,
            (Right, true) => PageNumber,
            _ => None,
        }
    }
}

#[cfg(test)]
mod header_place_tests {
    use super::HeaderPlace;
    use crate::{editor::core::Core,model::Document,page::{HeaderFooter,HeaderFooterImage,PageSetup}};

    #[test]
    fn none_clears_image_only_and_text_image_stories_without_changing_alignment_and_is_undoable() {
        let image=HeaderFooterImage {offset:0,src:"data:image/png;base64,AA==".into(),width:None,height:None,crop:None};
        for (text,page_number) in [("",false),("Visible header",true)] {
            let mut story=HeaderFooter {text:text.into(),page_number,align:"right".into(),images:vec![image.clone()]};
            HeaderPlace::None.apply(&mut story);
            assert!(story.text.is_empty());assert!(!story.page_number);assert!(story.images.is_empty());assert_eq!(story.align,"right");
        }
        let mut setup=PageSetup::default();
        setup.header=HeaderFooter {text:"Visible header".into(),page_number:true,align:"right".into(),images:vec![image]};
        let original=setup.clone();
        let mut core=Core::with_page_state(Document::default(),setup.clone());
        HeaderPlace::None.apply(&mut setup.header);
        assert!(core.set_page_state(setup.clone()));
        assert!(core.page_state().setup().header.images.is_empty());
        assert!(core.undo());assert_eq!(core.page_state().setup(),&original);
    }
}

impl PageSetupDialog {
    pub fn from_setup(setup: &PageSetup, custom_mm: Option<(f32, f32)>) -> Self {
        PageSetupDialog {
            setup: setup.clone(),
            custom_mm: custom_mm.or(setup.custom_paper_mm),
            header_place: HeaderPlace::of(&setup.header),
            footer_place: HeaderPlace::of(&setup.footer),
            error: None,
        }
    }
}

pub(super) fn render_page_setup(d: &Dialogs, p: &PageSetupDialog, cx: &mut Context<Dialogs>) -> AnyElement {
    let weak = cx.weak_entity();
    let set_portrait = |v: bool| listen(&weak, move |d, _, _, cx| {
        if let Some(Dialog::PageSetup(p)) = d.active.as_mut() {
            p.setup.portrait = v;
        }
        cx.notify();
    });
    let cycle_place = |which: &'static str| listen(&weak, move |d, _, _, cx| {
        if let Some(Dialog::PageSetup(p)) = d.active.as_mut() {
            match which {
                "h" => p.header_place = p.header_place.next(false),
                _ => p.footer_place = p.footer_place.next(true),
            }
        }
        cx.notify();
    });
    let cm = tr("厘米", "cm");
    modal(tr("页面设置", "Page Setup"), px(560.), cx)
        .child(
            // 方向: 纵向 / 横向 chip pair (纵向 highlighted when active).
            dlg_row(tr("方向", "Orientation"), chip_pair(
                [("dlg-ps-portrait", tr("纵向", "Portrait")), ("dlg-ps-landscape", tr("横向", "Landscape"))],
                p.setup.portrait,
                set_portrait(true),
                set_portrait(false),
            )).debug_selector(|| "dlg-ps-content".into()),
        )
        .child(section(tr("页边距", "Margins")))
        .child(dlg_pair(d, (tr("上", "Top"), FieldSlot::TopCm), (tr("下", "Bottom"), FieldSlot::BottomCm), cm))
        .child(dlg_pair(d, (tr("左", "Left"), FieldSlot::LeftCm), (tr("右", "Right"), FieldSlot::RightCm), cm))
        .child(section(tr("纸张大小", "Paper size")))
        .child(dlg_pair(d, (tr("宽度", "Width"), FieldSlot::PaperW), (tr("高度", "Height"), FieldSlot::PaperH), cm))
        .child(section(tr("页眉和页脚距边界", "Header and footer from edge")))
        .child(dlg_pair(d, (tr("页眉", "Header"), FieldSlot::HeaderEdge), (tr("页脚", "Footer"), FieldSlot::FooterEdge), cm))
        .child(section(tr("版式", "Layout")))
        .child(div().flex().gap(px(16.))
            .child(div().flex_1().min_w_0().child(crate::fd::field(tr("页眉位置（点击切换）", "Header (click to change)"), chip("dlg-ps-hplace", p.header_place.label(), p.header_place != HeaderPlace::None).debug_selector(|| "dlg-ps-hplace".into()).on_click(cycle_place("h")))))
            .child(div().flex_1().min_w_0().child(crate::fd::field(tr("页脚位置（点击切换）", "Footer (click to change)"), chip("dlg-ps-fplace", p.footer_place.label(), p.footer_place != HeaderPlace::None).debug_selector(|| "dlg-ps-fplace".into()).on_click(cycle_place("f"))))))
        .child(div().child(
            checkbox("dlg-ps-titlepg", p.setup.title_page, tr("首页不同：第 1 页不显示页眉、页脚和页码", "Different first page: no header, footer or page number on page 1"), listen(&weak, |d, _, _, cx| {
                if let Some(Dialog::PageSetup(p)) = d.active.as_mut() {
                    p.setup.title_page = !p.setup.title_page;
                }
                cx.notify();
            })),
        ))
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}

// ------------------------------------------------------------------ 字体

/// 字体与效果 (7.2) 的结果: `None` 保持原样，WriterView 把它折进 marks.
#[derive(Clone, Debug, Default)]
pub struct FontStyleResult {
    /// 中西文共用字体名（`None` = 不改）.
    pub font: Option<String>,
    /// 字号（磅）.
    pub size_pt: Option<f32>,
    /// `#RRGGBB`; 留空为自动.
    pub color: Option<String>,
    /// `Some(bool)` = 该开关的最终状态.
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub superscript: Option<bool>,
    pub subscript: Option<bool>,
}

#[derive(Clone, Default)]
pub struct FontStyleDialog {
    pub current: FontStyleResult,
    /// Toggles changed in this session of the dialog.
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub superscript: Option<bool>,
    pub subscript: Option<bool>,
    /// 字体名下拉是否展开.
    pub fonts_open: bool,
    pub error: Option<&'static str>,
}

impl FontStyleDialog {
    /// Chip state = dialog toggle OR the seeded caret state.
    fn chip_on(&self, which: &str) -> bool {
        match which {
            "b" => self.bold.or(self.current.bold),
            "i" => self.italic.or(self.current.italic),
            "u" => self.underline.or(self.current.underline),
            "s" => self.strike.or(self.current.strike),
            "sup" => self.superscript.or(self.current.superscript),
            _ => self.subscript.or(self.current.subscript),
        }
        .unwrap_or(false)
    }

    fn toggle(&mut self, which: &str) {
        match which {
            "b" => self.bold = Some(!self.chip_on("b")),
            "i" => self.italic = Some(!self.chip_on("i")),
            "u" => self.underline = Some(!self.chip_on("u")),
            "s" => self.strike = Some(!self.chip_on("s")),
            "sup" => self.superscript = Some(!self.chip_on("sup")),
            _ => self.subscript = Some(!self.chip_on("sub")),
        }
    }
}

pub(super) fn render_font(d: &Dialogs, s: &FontStyleDialog, window: &mut Window, cx: &mut Context<Dialogs>) -> AnyElement {
    let weak = cx.weak_entity();
    let toggle = |which: &'static str| listen(&weak, move |d, _, _, cx| {
        if let Some(Dialog::FontStyle(s)) = d.active.as_mut() {
            s.toggle(which);
        }
        cx.notify();
    });

    // 字体 row: editable field + ▼ toggle; the dropdown anchors under it.
    let mut font_row = div()
        .relative()
        .flex()
        .items_center()
        .gap(px(16.))
        .child(
            div()
                .w(px(230.))
                .flex_none()
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(crate::fluent::text())
                .child(tr("字体", "Font")),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(field_div(d.field(FieldSlot::FontName)).flex_1())
                .child(
                    div()
                        .id("dlg-font-drop-btn")
                        .size(px(26.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        .cursor_pointer()
                        .hover(|s| s.bg(crate::fluent::hover()))
                        .child(crate::fluent::icon("chevron_down", 12., crate::fluent::text_secondary()))
                        .on_click(listen(&weak, |d, _, _, cx| {
                            if let Some(Dialog::FontStyle(s)) = d.active.as_mut() {
                                s.fonts_open = !s.fonts_open;
                            }
                            cx.notify();
                        })),
                ),
        );
    if s.fonts_open {
        let typed = d.text(FieldSlot::FontName, cx);
        font_row = font_row.child(font_dropdown(&typed, &weak, window));
    }

    modal(tr("字体与字形效果", "Font and Effects"), px(620.), cx)
        .child(font_row)
        .child(dlg_field(d, tr("字号（磅）", "Size (pt)"), FieldSlot::FontSize))
        .child(dlg_field(d, tr("颜色（#RRGGBB，留空为自动）", "Colour (#RRGGBB, empty = auto)"), FieldSlot::FontColor))
        .child(dlg_row(
            tr("字形与效果", "Style"),
            div().flex().flex_wrap().gap(px(6.)).children([
                chip("dlg-f-bold", "B", s.chip_on("b")).on_click(toggle("b")),
                chip("dlg-f-italic", "I", s.chip_on("i")).on_click(toggle("i")),
                chip("dlg-f-under", "U", s.chip_on("u")).on_click(toggle("u")),
                chip("dlg-f-strike", "S", s.chip_on("s")).on_click(toggle("s")),
                chip("dlg-f-sup", "x²", s.chip_on("sup")).on_click(toggle("sup")),
                chip("dlg-f-sub", "x₂", s.chip_on("sub")).on_click(toggle("sub")),
            ]),
        ))
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}

/// 字体下拉: the Ribbon preset list (6.1) + system fonts, filtered by the
/// typed name. Anchored under the 字体 row; a click fills the field.
fn font_dropdown(typed: &str, weak: &WeakEntity<Dialogs>, window: &Window) -> Stateful<Div> {
    let mut names: Vec<String> = ["宋体", "黑体", "楷体", "仿宋", "微软雅黑", "等线", "华文宋体", "华文楷体", "Times New Roman", "Arial", "Calibri", "Helvetica", "Georgia", "Verdana", "Courier New", "Menlo"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for n in window.text_system().all_font_names() {
        let n = n.to_string();
        if !names.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
            names.push(n);
        }
    }
    names.retain(|n| typed.is_empty() || n.to_lowercase().contains(&typed.to_lowercase()));
    names.truncate(12);
    div()
        .id("dlg-font-drop")
        .occlude()
        .absolute()
        .top(px(36.))
        .left(px(246.))
        .right_0()
        .bg(crate::fluent::surface())
        .border_1()
        .border_color(crate::fluent::stroke())
        .rounded(px(8.))
        .shadow(theme::shadow_menu())
        .py(px(4.))
        .max_h(px(320.))
        .overflow_y_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(names.into_iter().enumerate().map(|(i, name)| {
            div()
                .id(("dlg-font-opt", i))
                .h(px(26.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(13.))
                .hover(|s| s.bg(crate::fluent::hover()))
                .child(label(name.clone()))
                .on_click(listen(weak, move |d, _, _, cx| {
                    d.set_text(FieldSlot::FontName, &name, cx);
                    if let Some(Dialog::FontStyle(s)) = d.active.as_mut() {
                        s.fonts_open = false;
                    }
                    cx.notify();
                }))
        }))
}

// ------------------------------------------------------------------ 段落

/// 段落设置 (7.3): `None` 不改该项.
#[derive(Clone, Debug, Default)]
pub struct ParaResult {
    /// "left" | "center" | "right" | "justify".
    pub align: Option<&'static str>,
    pub indent_left_chars: Option<f32>,
    pub indent_right_chars: Option<f32>,
    pub first_line_chars: Option<f32>,
    pub space_before_pt: Option<f32>,
    pub space_after_pt: Option<f32>,
    /// 行距（倍）.
    pub line_spacing: Option<f32>,
}

#[derive(Clone, Default)]
pub struct ParagraphDialog {
    pub current: ParaResult,
    pub align: Option<&'static str>,
    pub error: Option<&'static str>,
}

pub(super) fn render_paragraph(d: &Dialogs, p: &ParagraphDialog, cx: &mut Context<Dialogs>) -> AnyElement {
    let weak = cx.weak_entity();
    let align = p.align.or(p.current.align);
    let set_align = |a: &'static str| listen(&weak, move |d, _, _, cx| {
        if let Some(Dialog::Paragraph(s)) = d.active.as_mut() {
            s.align = Some(a);
        }
        cx.notify();
    });
    modal(tr("段落", "Paragraph"), px(620.), cx)
        .child(dlg_row(
            tr("对齐方式", "Alignment"),
            div().flex().gap(px(6.)).children([
                chip("dlg-para-l", tr("左对齐", "Left"), align == Some("left")).on_click(set_align("left")),
                chip("dlg-para-c", tr("居中", "Centre"), align == Some("center")).on_click(set_align("center")),
                chip("dlg-para-r", tr("右对齐", "Right"), align == Some("right")).on_click(set_align("right")),
                chip("dlg-para-j", tr("两端对齐", "Justify"), align == Some("justify")).on_click(set_align("justify")),
            ]),
        ))
        .child(dlg_field(d, tr("左缩进（字符）", "Left indent (chars)"), FieldSlot::ParaLeft))
        .child(dlg_field(d, tr("右缩进（字符）", "Right indent (chars)"), FieldSlot::ParaRight))
        .child(dlg_field(d, tr("首行缩进（字符）", "First-line indent (chars)"), FieldSlot::ParaFirst))
        .child(dlg_field(d, tr("段前（磅）", "Before (pt)"), FieldSlot::ParaBefore))
        .child(dlg_field(d, tr("段后（磅）", "After (pt)"), FieldSlot::ParaAfter))
        .child(dlg_field(d, tr("行距（倍）", "Line spacing (×)"), FieldSlot::ParaLine))
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}

// ------------------------------------------------------------------ 插入表格…

/// 插入表格… 完整对话框 (7.4): 行数 1-200 × 列数 1-40.
pub(super) fn render_table_size(d: &Dialogs, cx: &mut Context<Dialogs>) -> AnyElement {
    modal(tr("插入表格", "Insert Table"), px(480.), cx)
        .child(dlg_field(d, tr("行数", "Rows"), FieldSlot::TableRows))
        .child(dlg_field(d, tr("列数", "Columns"), FieldSlot::TableCols))
        .child(
            div()
                .mt(px(4.))
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(crate::fluent::text_secondary())
                .child(tr("行数 1～200，列数 1～40", "Rows 1-200, columns 1-40")),
        )
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}

// ------------------------------------------------------------------ 插入公式

/// 插入公式 (7.5): LaTeX 输入 + katex-rs 实时预览 + 独立成行开关.
#[derive(Clone, Default)]
pub struct EquationDialog {
    /// Seeded source (editing an existing formula).
    pub latex: String,
    /// 独立成行 (display mode).
    pub display: bool,
    pub error: Option<&'static str>,
}

pub(super) fn render_equation(d: &Dialogs, e: &EquationDialog, window: &mut Window, cx: &mut Context<Dialogs>) -> AnyElement {
    let weak = cx.weak_entity();
    let latex = d.text(FieldSlot::Equation, cx);
    let preview = equation_preview(&latex, e.display, window);
    modal(tr("插入公式", "Insert Equation"), px(620.), cx)
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(16.))
                .child(
                    div()
                        .w(px(230.))
                        .flex_none()
                        .pt(px(5.))
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .text_color(crate::fluent::text())
                        .child(tr("LaTeX 公式（如 \\frac{a}{b}、x^2、\\sqrt{x}、\\sum_{i=1}^n i）", "LaTeX (e.g. \\frac{a}{b}, x^2, \\sqrt{x}, \\sum_{i=1}^n i)")),
                )
                .child(div().flex_1().min_w_0().child(field_div(d.field(FieldSlot::Equation)))),
        )
        .child(
            dlg_row(
                tr("预览", "Preview"),
                div()
                    .w_full()
                    .min_h(px(64.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(crate::fluent::stroke())
                    .child(preview),
            ),
        )
        .child(dlg_row(
            tr("位置", "Placement"),
            checkbox("dlg-eq-display", e.display, tr("独立成行", "Display block"), listen(&weak, |d, _, _, cx| {
                if let Some(Dialog::Equation(e)) = d.active.as_mut() {
                    e.display = !e.display;
                }
                cx.notify();
            })),
        ))
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}

/// katex-rs 实时预览: the laid-out formula, or the spec's error strings.
fn equation_preview(latex: &str, display: bool, window: &Window) -> AnyElement {
    if latex.trim().is_empty() {
        return div()
            .text_size(px(13.))
            .text_color(crate::fluent::text_disabled())
            .child(tr("请输入公式", "Enter an equation"))
            .into_any_element();
    }
    match crate::editor::math::layout(latex, display, crate::editor::math::FONT_PX, crate::fluent::text(), 0, window) {
        Some(math) => {
            let (w, h) = (math.width.max(40.) + 16., math.ascent + math.depth);
            canvas(
                move |_, _, _| (),
                move |bounds, _, window, cx| {
                    // Baseline-centred inside the preview box.
                    let y = bounds.origin.y + (bounds.size.height - px(h)) / 2. + px(math.ascent);
                    math.paint(point(bounds.origin.x + px(8.), y), window, cx);
                },
            )
            .w(px(w))
            .h(px(h + 24.))
            .into_any_element()
        }
        None => div()
            .text_size(px(13.))
            .text_color(Hsla::from(gpui::rgb(0xC50F1F)))
            .child(tr("公式无法解析", "The equation can't be parsed"))
            .into_any_element(),
    }
}

// ------------------------------------------------------------------ 超链接

/// 超链接 (7.8): 链接地址 + 显示文字（未选文字时插入）.
#[derive(Clone, Default)]
pub struct LinkDialog {
    /// Selected text at open time (seeds 显示文字; an untouched field means
    /// the link applies to the selection).
    pub selected: Option<String>,
    pub error: Option<&'static str>,
}

pub(super) fn render_link(d: &Dialogs, cx: &mut Context<Dialogs>) -> AnyElement {
    modal(tr("超链接", "Hyperlink"), px(560.), cx)
        .child(dlg_field(d, tr("链接地址", "Link"), FieldSlot::LinkUrl))
        .child(dlg_field(d, tr("显示文字（未选文字时插入）", "Text (inserted when nothing selected)"), FieldSlot::LinkText))
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}

// ------------------------------------------------------------------ 批注

/// 插入/编辑批注 (7.9): 批注内容 + 批注日期.
#[derive(Clone)]
pub struct CommentDialog {
    pub text_box: bool,
    /// Comment block id (edit only).
    pub id: String,
    /// Original comment date when editing; today for a new comment.
    pub date: String,
    /// Existing body (edit only).
    pub existing: Option<String>,
    pub error: Option<&'static str>,
}

impl Default for CommentDialog {
    fn default() -> Self {
        CommentDialog { text_box:false, id: String::new(), date: crate::ui::format_date(crate::time::now()), existing: None, error: None }
    }
}

pub(super) fn render_comment(d: &Dialogs, c: &CommentDialog, edit: bool, cx: &mut Context<Dialogs>) -> AnyElement {
    let selector = if c.text_box { "dlg-textbox-body" } else { "dlg-comment-body" };
    let control = field_box(d.field(FieldSlot::Comment)).flex_1().id(selector).debug_selector(move || selector.to_string());
    modal(if c.text_box { tr("编辑文字", "Edit Text") } else if edit { tr("编辑批注", "Edit Comment") } else { tr("插入批注", "New Comment") }, px(560.), cx)
        .child(dlg_row(if c.text_box { tr("文字内容", "Text") } else { tr("批注内容", "Comment") }, control.into_any_element()))
        .children((!c.text_box&&(!edit||!c.date.is_empty())).then(||dlg_row(
            tr("批注日期", "Date"),
            div().text_size(px(13.)).line_height(px(20.)).text_color(crate::fluent::text_secondary()).child(c.date.clone()),
        )))
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}

// ------------------------------------------------------------------ 图片题注

/// 图片题注 (7.11).
#[derive(Clone, Default)]
pub struct CaptionDialog {
    /// Existing caption text (re-editing).
    pub existing: Option<String>,
    pub error: Option<&'static str>,
}

pub(super) fn render_caption(d: &Dialogs, cx: &mut Context<Dialogs>) -> AnyElement {
    modal(tr("图片题注", "Image Caption"), px(560.), cx)
        .child(dlg_field(d, tr("题注", "Caption"), FieldSlot::Caption))
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}

pub(super) fn render_tracking_author(d: &Dialogs, cx: &mut Context<Dialogs>) -> AnyElement {
    modal(tr("修订作者", "Review author"), px(480.), cx)
        .child(dlg_field(d, tr("本地作者", "Local author"), FieldSlot::TrackAuthor))
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}


// ------------------------------------------------------------------ 邮件合并

/// 插入合并域: one text box plus the attached recipient columns as choices.
#[derive(Clone, Default)]
pub struct MergeFieldDialog {
    pub headers: Vec<String>,
    pub error: Option<&'static str>,
}

pub(super) fn render_merge_field(d: &Dialogs, m: &MergeFieldDialog, cx: &mut Context<Dialogs>) -> AnyElement {
    let weak = cx.weak_entity();
    modal(tr("插入合并域", "Insert Merge Field"), px(560.), cx)
        .child(dlg_field(d, tr("合并域", "Merge field"), FieldSlot::MergeField))
        .children((!m.headers.is_empty()).then(|| {
            dlg_row(
                tr("可用字段", "Available fields"),
                div().flex().flex_wrap().gap(px(6.)).children(m.headers.iter().enumerate().map(|(i, name)| {
                    let name = name.clone();
                    chip(("dlg-merge-choice", i), name.clone(), false).on_click(listen(&weak, move |d, _, _, cx| {
                        d.set_text(FieldSlot::MergeField, &name, cx);
                        cx.notify();
                    }))
                })),
            )
        }))
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}

/// 预览结果: plain-text output for the current record. This is deliberately
/// not a layout preview; pagination is verified in the generated document.
#[derive(Clone)]
pub struct MergePreviewDialog {
    pub previews: Vec<String>,
    pub index: usize,
}

pub(super) fn render_merge_preview(_d: &Dialogs, m: &MergePreviewDialog, cx: &mut Context<Dialogs>) -> AnyElement {
    let weak = cx.weak_entity();
    let total = m.previews.len();
    let ix = m.index.min(total.saturating_sub(1));
    let text = m.previews.get(ix).cloned().unwrap_or_default();
    let step = |delta: isize| listen(&weak, move |d, _, _, cx| {
        if let Some(Dialog::MergePreview(p)) = d.active.as_mut() {
            let len = p.previews.len() as isize;
            if len > 0 { p.index = (p.index as isize + delta).rem_euclid(len) as usize; }
        }
        cx.notify();
    });
    modal(tr("预览结果", "Preview Results"), px(620.), cx)
        .child(dlg_row(
            tr("记录", "Record"),
            div().flex().items_center().gap(px(8.))
                .child(chip("dlg-merge-prev", tr("上一条", "Previous"), false).on_click(step(-1)))
                .child(chip("dlg-merge-next", tr("下一条", "Next"), false).on_click(step(1)))
                .child(div().text_size(px(13.)).text_color(crate::fluent::text_secondary()).child(format!("{} / {}", ix + 1, total))),
        ))
        .child(
            div()
                .id("dlg-merge-preview-text")
                .w_full()
                .min_h(px(180.))
                .max_h(px(360.))
                .overflow_y_scroll()
                .rounded(px(6.))
                .border_1()
                .border_color(crate::fluent::stroke())
                .p(px(12.))
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(crate::fluent::text())
                .children(text.lines().map(|line| div().child(if line.is_empty() { " ".to_string() } else { line.to_string() }).into_any_element())),
        )
        .child(close_row(cx))
        .into_any_element()
}

// ------------------------------------------------------------------ 页眉页脚

/// 页眉和页脚 (7.10): 文字 + 位置 + 页码 + 首页不同.
#[derive(Clone)]
pub struct HeaderFooterDialog {
    pub header_place: HeaderPlace,
    pub footer_place: HeaderPlace,
    /// Working result; clicks fold straight into it.
    pub result: HeaderFooterResult,
    pub error: Option<&'static str>,
}

/// What 页眉和页脚 确认 produces.
#[derive(Clone, Debug)]
pub struct HeaderFooterResult {
    pub setup: PageSetup,
}

impl HeaderFooterDialog {
    pub fn from_setup(setup: &PageSetup) -> Self {
        HeaderFooterDialog {
            header_place: HeaderPlace::of(&setup.header),
            footer_place: HeaderPlace::of(&setup.footer),
            result: HeaderFooterResult { setup: setup.clone() },
            error: None,
        }
    }
}

pub(super) fn render_header_footer(d: &Dialogs, h: &HeaderFooterDialog, cx: &mut Context<Dialogs>) -> AnyElement {
    let weak = cx.weak_entity();
    let cycle = |which: &'static str| listen(&weak, move |d, _, _, cx| {
        if let Some(Dialog::HeaderFooter(s)) = d.active.as_mut() {
            match which {
                "h" => s.header_place = s.header_place.next(false),
                _ => s.footer_place = s.footer_place.next(true),
            }
            s.header_place.apply(&mut s.result.setup.header);
            s.footer_place.apply(&mut s.result.setup.footer);
        }
        cx.notify();
    });
    modal(tr("页眉和页脚", "Header and Footer"), px(620.), cx)
        // 多行 (M9): the text boxes grow — Enter adds a line like in-place edit.
        .child(dlg_row(tr("页眉文字", "Header text"), field_box(d.field(FieldSlot::HeaderText)).flex_1().into_any_element()))
        .child(dlg_row(tr("页眉位置", "Header place"), chip("dlg-hf-hplace", h.header_place.label(), h.header_place != HeaderPlace::None).on_click(cycle("h"))))
        .child(dlg_row(tr("页脚文字", "Footer text"), field_box(d.field(FieldSlot::FooterText)).flex_1().into_any_element()))
        .child(dlg_row(tr("页脚位置", "Footer place"), chip("dlg-hf-fplace", h.footer_place.label(), h.footer_place != HeaderPlace::None).on_click(cycle("f"))))
        .child(dlg_row(
            tr("首页不同", "Different first page"),
            checkbox("dlg-hf-titlepg", h.result.setup.title_page, tr("首页不显示页眉页脚和页码", "No header/footer/page number on page 1"), listen(&weak, |d, _, _, cx| {
                if let Some(Dialog::HeaderFooter(s)) = d.active.as_mut() {
                    s.result.setup.title_page = !s.result.setup.title_page;
                }
                cx.notify();
            })),
        ))
        .child(error_line(d))
        .child(ok_cancel(cx))
        .into_any_element()
}
