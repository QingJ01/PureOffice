//! The writer's Ribbon: the tab strip (开始/插入/页面布局/引用/审阅/视图) and
//! each tab's groups. M1 lays out the real structure and wires the tab switch,
//! the zoom buttons and the 页面设置 summary; the individual commands are
//! placeholders that M2 connects to `writer::*` actions.

use super::WriterView;
use crate::office::DocCommand;
use crate::theme::{Theme, craft};
use gpui::{prelude::FluentBuilder, *};

pub const TABS_H: f32 = 34.;
pub const BODY_H: f32 = 122.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RibbonTab {
    #[default]
    Start,
    Insert,
    Layout,
    References,
    Review,
    View,
}

impl RibbonTab {
    pub const ALL: [RibbonTab; 6] = [RibbonTab::Start, RibbonTab::Insert, RibbonTab::Layout, RibbonTab::References, RibbonTab::Review, RibbonTab::View];

    pub fn label(self) -> &'static str {
        match self {
            RibbonTab::Start => "开始",
            RibbonTab::Insert => "插入",
            RibbonTab::Layout => "页面布局",
            RibbonTab::References => "引用",
            RibbonTab::Review => "审阅",
            RibbonTab::View => "视图",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            RibbonTab::Start => "tab-start",
            RibbonTab::Insert => "tab-insert",
            RibbonTab::Layout => "tab-layout",
            RibbonTab::References => "tab-references",
            RibbonTab::Review => "tab-review",
            RibbonTab::View => "tab-view",
        }
    }
}

#[derive(Default)]
pub struct RibbonState {
    pub tab: RibbonTab,
}

fn ribbon_bg() -> Hsla {
    crate::theme::c(craft::N50)
}

/// A small tool button: icon/label, 26 tall.
fn tool(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(26.))
        .px(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(Theme::text())
        .cursor_pointer()
        .hover(|s| s.bg(Theme::fill_hover()))
        .child(label)
}

/// A large button (粘贴, 表格, 页码 …): label under a glyph box.
fn big(id: &'static str, glyph: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(50.))
        .min_w(px(48.))
        .px(px(6.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(Theme::fill_hover()))
        .child(
            div()
                .w(px(26.))
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .bg(Theme::block_selected())
                .text_size(px(13.))
                .child(glyph),
        )
        .child(div().text_size(px(11.)).line_height(px(14.)).text_color(Theme::text_caption()).child(label))
}

/// One labelled group; the hairline is drawn between groups.
fn group(name: &'static str, items: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .h_full()
        .px(px(8.))
        .border_r_1()
        .border_color(Theme::line_divider())
        .child(div().flex().flex_1().items_center().gap(px(2.)).children(items))
        .child(div().text_size(px(10.)).line_height(px(12.)).pb(px(4.)).text_color(Theme::text_caption()).child(name))
}

fn row(items: Vec<AnyElement>) -> AnyElement {
    div().flex().flex_col().items_start().gap(px(2.)).children(items).into_any_element()
}

pub fn render_ribbon(view: &WriterView, cx: &mut Context<WriterView>) -> AnyElement {
    let state = view.ribbon.tab;
    // Row 1: 文件 + quick commands + tabs + 查找.
    let mut tabs = div().flex().items_end().h(px(TABS_H)).gap(px(2.));
    for tab in RibbonTab::ALL {
        let on = tab == state;
        tabs = tabs.child(
            div()
                .id(tab.id())
                .h(px(28.))
                .px(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_t(px(4.))
                .text_size(px(13.))
                .line_height(px(20.))
                .when(on, |d| d.bg(ribbon_bg()).text_color(Theme::primary_500()).font_weight(FontWeight::SEMIBOLD))
                .when(!on, |d| d.text_color(Theme::text()).hover(|s| s.text_color(Theme::primary_500())))
                .cursor_pointer()
                .child(tab.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ribbon.tab = tab;
                    cx.notify();
                })),
        );
    }

    let head = div()
        .h(px(TABS_H))
        .flex()
        .items_end()
        .pr(px(16.))
        .child(
            div()
                .id("ribbon-file")
                .h(px(28.))
                .px(px(14.))
                .mr(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_t(px(4.))
                .bg(Theme::primary_500())
                .text_color(white())
                .text_size(px(13.))
                .cursor_pointer()
                .child(crate::settings::text("文件"))
                .child("▾"),
        )
        .child(div().mr(px(10.)).flex().items_center().gap(px(2.)).children([
            tool("rb-save", "保存").on_click(cx.listener(|this, _, window, cx| this.save_doc(false, window, cx))),
            tool("rb-undo", "撤销").on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
            tool("rb-redo", "重做").on_click(cx.listener(|this, _, _, cx| this.redo(cx))),
            tool("rb-print", "打印").on_click(cx.listener(|this, _, window, cx| this.send_command(DocCommand::Print, window, cx))),
        ]))
        .child(tabs)
        .child(div().flex_1())
        .child(
            div()
                .h(px(24.))
                .mb(px(4.))
                .mr(px(4.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(12.))
                .border_1()
                .border_color(Theme::line_border())
                .text_size(px(12.))
                .text_color(Theme::text_caption())
                .child(crate::settings::text("查找 (⌘F)")),
        );

    // Row 2: the current tab's groups.
    let body = match state {
        RibbonTab::Start => row(vec![
            div()
                .h_full()
                .flex()
                .children(vec![
                    group("剪贴板", vec![big("rb-paste", "📋", "粘贴").on_click(cx.listener(|this, _, _, cx| this.paste(cx))).into_any_element(), div().flex().flex_col().gap(px(2.)).children([tool("rb-cut", "剪切").on_click(cx.listener(|this, _, _, cx| this.cut(cx))).into_any_element(), tool("rb-copy", "复制").on_click(cx.listener(|this, _, _, cx| this.copy(cx))).into_any_element(), tool("rb-brush", "格式刷").on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| this.copy_format(ev.click_count() >= 2, cx))).into_any_element()]).into_any_element()]),
                    group("字体", vec![row(vec![
                        div().flex().gap(px(4.)).children([tool("rb-font", "宋体 ▾").on_click(cx.listener(|this, _, window, cx| this.open_font_dialog(window, cx))), tool("rb-size", "五号 ▾").on_click(cx.listener(|this, _, window, cx| this.open_font_dialog(window, cx))), tool("rb-grow", "A⁺").on_click(cx.listener(|this, _, _, cx| this.grow_font(2., cx))), tool("rb-shrink", "A⁻").on_click(cx.listener(|this, _, _, cx| this.grow_font(-2., cx)))]).into_any_element(),
                        div().flex().gap(px(2.)).children([tool("rb-b", "B").on_click(cx.listener(|this, _, _, cx| this.bold(cx))), tool("rb-i", "I").on_click(cx.listener(|this, _, _, cx| this.italic(cx))), tool("rb-u", "U").on_click(cx.listener(|this, _, _, cx| this.underline(cx))), tool("rb-s", "S").on_click(cx.listener(|this, _, _, cx| this.strike(cx))), tool("rb-sup", "x²").on_click(cx.listener(|this, _, _, cx| { this.set_vert(Some(crate::model::Vert::Superscript), cx); this.apply_brush(cx) })), tool("rb-sub", "x₂").on_click(cx.listener(|this, _, _, cx| { this.set_vert(Some(crate::model::Vert::Subscript), cx); this.apply_brush(cx) })), tool("rb-color", "A").on_click(cx.listener(|this, _, window, cx| this.open_font_dialog(window, cx))), tool("rb-hl", "🖍").on_click(cx.listener(|this, _, _, cx| this.toggle_highlight(cx)))]).into_any_element(),
                    ])]),
                    group("段落", vec![row(vec![
                        div().flex().gap(px(2.)).children([tool("rb-bullet", "•").on_click(cx.listener(|this, _, _, cx| this.set_list(0, cx))), tool("rb-num", "1.").on_click(cx.listener(|this, _, _, cx| this.set_list(1, cx))), tool("rb-multi", "ⅰ").on_click(cx.listener(|this, _, _, cx| this.set_list(3, cx))), tool("rb-todo", "☑").on_click(cx.listener(|this, _, _, cx| this.set_list(2, cx))), tool("rb-out", "⇤").on_click(cx.listener(|this, _, _, cx| this.indent(true, cx))), tool("rb-in", "⇥").on_click(cx.listener(|this, _, _, cx| this.indent(false, cx)))]).into_any_element(),
                        div().flex().gap(px(2.)).children([tool("rb-al", "左").on_click(cx.listener(|this, _, _, cx| this.align_selection(crate::model::Align::Left, cx))), tool("rb-ac", "中").on_click(cx.listener(|this, _, _, cx| this.align_selection(crate::model::Align::Center, cx))), tool("rb-ar", "右").on_click(cx.listener(|this, _, _, cx| this.align_selection(crate::model::Align::Right, cx))), tool("rb-aj", "两端").on_click(cx.listener(|this, _, _, cx| this.align_selection(crate::model::Align::Justify, cx))), tool("rb-para", "段落…").on_click(cx.listener(|this, _, window, cx| this.open_para_dialog(window, cx)))]).into_any_element(),
                    ])]),
                    group("样式", vec![div().flex().gap(px(4.)).children([
                        big("rb-p", "Aa", "正文").on_click(cx.listener(|this, _, _, cx| this.set_heading(None, cx))).into_any_element(),
                        big("rb-h1", "Aa", "标题 1").on_click(cx.listener(|this, _, _, cx| this.set_heading(Some(1), cx))).into_any_element(),
                        big("rb-h2", "Aa", "标题 2").on_click(cx.listener(|this, _, _, cx| this.set_heading(Some(2), cx))).into_any_element(),
                        big("rb-h3", "Aa", "标题 3").on_click(cx.listener(|this, _, _, cx| this.set_heading(Some(3), cx))).into_any_element(),
                    ]).into_any_element()]),
                    group("编辑", vec![row(vec![big("rb-find", "🔍", "查找替换").on_click(cx.listener(|this, _, window, cx| this.open_find(window, cx))).into_any_element(), tool("rb-all", "全选").on_click(cx.listener(|this, _, _, cx| this.select_all(cx))).into_any_element()])]),
                ])
                .into_any_element(),
        ]),
        RibbonTab::Insert => row(vec![
            div()
                .h_full()
                .flex()
                .children(vec![
                    group("表格", vec![big("rb-table", "▦", "表格").on_click(cx.listener(|this, _, window, cx| this.open_table_dialog(window, cx))).into_any_element()]),
                    group("插图", vec![big("rb-img", "🖼", "图片").on_click(cx.listener(|this, _, window, cx| this.pick_image(window, cx))).into_any_element(), big("rb-eq", "Σ", "公式").on_click(cx.listener(|this, _, window, cx| this.open_equation_dialog(window, cx))).into_any_element()]),
                    group("页", vec![big("rb-break", "⏎", "分页").on_click(cx.listener(|this, _, window, cx| this.send_command(DocCommand::InsertPageBreak, window, cx))).into_any_element(), big("rb-div", "—", "分隔线").on_click(cx.listener(|this, _, _, cx| this.insert_divider(cx))).into_any_element(), big("rb-toc", "≡", "目录").on_click(cx.listener(|this, _, window, cx| this.open_toc_level(window, cx))).into_any_element()]),
                    group("页眉页脚", vec![big("rb-header", "页眉", "页眉").on_click(cx.listener(|this, _, window, cx| this.open_header_footer(window, cx))).into_any_element(), big("rb-footer", "页脚", "页脚").on_click(cx.listener(|this, _, window, cx| this.open_header_footer(window, cx))).into_any_element(), big("rb-page-no", "#", "页码").on_click(cx.listener(|this, _, _, cx| this.toggle_page_number(cx))).into_any_element()]),
                    group("链接与批注", vec![big("rb-link", "🔗", "超链接").on_click(cx.listener(|this, _, window, cx| this.open_link_dialog(window, cx))).into_any_element(), big("rb-comment", "💬", "批注").on_click(cx.listener(|this, _, window, cx| this.open_comment_dialog(window, cx))).into_any_element(), big("rb-date", "📅", "日期").on_click(cx.listener(|this, _, _, cx| this.insert_date(cx))).into_any_element()]),
                ])
                .into_any_element(),
        ]),
        RibbonTab::Layout => row(vec![
            div()
                .h_full()
                .flex()
                .children(vec![
                    group("页面设置", vec![tool("rb-margins", "页边距 ▾").on_click(cx.listener(|this, _, window, cx| this.open_page_setup(window, cx))).into_any_element(), tool("rb-orient", "纸张方向").on_click(cx.listener(|this, _, _, cx| this.toggle_orientation(cx))).into_any_element(), tool("rb-paper", "纸张大小 ▾").on_click(cx.listener(|this, _, window, cx| this.open_page_setup(window, cx))).into_any_element(), tool("rb-page-setup", "页面设置…").on_click(cx.listener(|this, _, window, cx| this.open_page_setup(window, cx))).into_any_element()]),
                    group("分隔符", vec![tool("rb-lay-break", "分页符").on_click(cx.listener(|this, _, window, cx| this.send_command(DocCommand::InsertPageBreak, window, cx))).into_any_element()]),
                    group("当前", vec![div().text_size(px(11.)).line_height(px(15.)).text_color(Theme::text_caption()).child(view.setup.summary()).into_any_element()]),
                ])
                .into_any_element(),
        ]),
        RibbonTab::References => row(vec![
            div()
                .h_full()
                .flex()
                .children(vec![
                    group("目录", vec![big("rb-ref-toc", "≡", "插入目录").on_click(cx.listener(|this, _, window, cx| this.open_toc_level(window, cx))).into_any_element(), tool("rb-ref-update", "更新目录").on_click(cx.listener(|this, _, _, cx| this.update_toc(cx))).into_any_element(), tool("rb-ref-nav", "目录窗格").on_click(cx.listener(|this, _, _, cx| this.toggle_nav(cx))).into_any_element()]),
                    group("标题级别", vec![tool("rb-lv1", "1 级").on_click(cx.listener(|this, _, _, cx| this.set_heading(Some(1), cx))).into_any_element(), tool("rb-lv2", "2 级").on_click(cx.listener(|this, _, _, cx| this.set_heading(Some(2), cx))).into_any_element(), tool("rb-lv3", "3 级").on_click(cx.listener(|this, _, _, cx| this.set_heading(Some(3), cx))).into_any_element(), tool("rb-lv0", "正文").on_click(cx.listener(|this, _, _, cx| this.set_heading(None, cx))).into_any_element()]),
                    group("题注", vec![tool("rb-caption", "图片题注").on_click(cx.listener(|this, _, window, cx| this.open_caption_dialog(window, cx))).into_any_element()]),
                ])
                .into_any_element(),
        ]),
        RibbonTab::Review => row(vec![
            div()
                .h_full()
                .flex()
                .children(vec![
                    group("批注", vec![big("rb-rv-new", "💬", "新建批注").on_click(cx.listener(|this, _, window, cx| this.open_comment_dialog(window, cx))).into_any_element(), tool("rb-rv-del", "删除批注").on_click(cx.listener(|this, _, _, cx| this.delete_comment_at_caret(cx))).into_any_element(), tool("rb-rv-prev", "上一条").on_click(cx.listener(|this, _, _, cx| this.step_comment(false, cx))).into_any_element(), tool("rb-rv-next", "下一条").on_click(cx.listener(|this, _, _, cx| this.step_comment(true, cx))).into_any_element(), tool("rb-rv-show", "显示批注").on_click(cx.listener(|this, _, _, cx| this.toggle_comments(cx))).into_any_element()]),
                    group("校对", vec![big("rb-word-count", "T", "字数统计").on_click(cx.listener(|this, _, window, cx| this.open_word_count(window, cx))).into_any_element()]),
                ])
                .into_any_element(),
        ]),
        RibbonTab::View => {
            let zoom_label = if view.zoom > 0. { format!("{:.0}%", view.zoom * 100.) } else { "页宽".to_string() };
            row(vec![
                div()
                    .h_full()
                    .flex()
                    .children(vec![
                        group("显示", vec![tool("rb-vw-nav", "导航").on_click(cx.listener(|this, _, _, cx| this.toggle_nav(cx))).into_any_element(), tool("rb-vw-marks", "编辑标记").on_click(cx.listener(|this, _, _, cx| this.toggle_format_marks(cx))).into_any_element(), tool("rb-vw-comments", "隐藏批注").on_click(cx.listener(|this, _, _, cx| this.toggle_comments(cx))).into_any_element()]),
                        group("显示比例", vec![
                            tool("rb-zoom-100", "100%")
                                .on_click(cx.listener(|this, _, _, cx| this.set_zoom(1.0, cx)))
                                .into_any_element(),
                            tool("rb-zoom-width", "页宽")
                                .on_click(cx.listener(|this, _, _, cx| this.set_zoom(0., cx)))
                                .into_any_element(),
                            tool("rb-zoom-in", "放大")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let next = (this.zoom_used() + 0.1).min(2.);
                                    this.set_zoom(next, cx);
                                }))
                                .into_any_element(),
                            tool("rb-zoom-out", "缩小")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let next = (this.zoom_used() - 0.1).max(0.25);
                                    this.set_zoom(next, cx);
                                }))
                                .into_any_element(),
                            div().text_size(px(11.)).text_color(Theme::text_caption()).child(zoom_label).into_any_element(),
                        ]),
                    ])
                    .into_any_element(),
            ])
        }
    };

    div()
        .flex_none()
        .flex()
        .flex_col()
        .bg(ribbon_bg())
        .border_b_1()
        .border_color(Theme::line_border())
        .child(head)
        .child(div().h(px(BODY_H)).px(px(6.)).flex().items_start().child(body))
        .into_any_element()
}
