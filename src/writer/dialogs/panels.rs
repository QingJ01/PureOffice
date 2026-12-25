//! The simple dialogs: 10×10 表格网格, 字数统计, 插入目录级别,
//! 关于 PureOffice, 从模板新建.

use super::{widgets::*, Dialog, DialogResult, Dialogs};
use crate::settings::{label, tr};
use crate::theme::{self, craft};
use gpui::{prelude::FluentBuilder, *};

// ------------------------------------------------------------------ 表格网格

/// 10×10 pick grid (7.4) under the 表格 ribbon button. Hover highlights
/// `rows × cols`, the caption echoes `N 行 × M 列 表格`, a click emits
/// `InsertTable` directly; `插入表格...` swaps to the full dialog.
pub(super) fn render_table_grid(d: &Dialogs, _window: &mut Window, cx: &mut Context<Dialogs>) -> AnyElement {
    // Hover state lives on the element (no field on the host).
    let anchor = d.grid_anchor;
    div()
        .id("dlg-grid-layer")
        .absolute()
        .inset_0()
        .on_mouse_down(MouseButton::Left, cx.listener(|d, _, window, cx| d.cancel(window, cx)))
        .child(
            div()
                .id("dlg-tablegrid")
                .occlude()
                .absolute()
                .left(anchor.x)
                .top(anchor.y)
                .bg(crate::fluent::surface())
                .border_1()
                .border_color(crate::fluent::stroke())
                .rounded(px(8.))
                .shadow(theme::shadow_menu())
                .p(px(10.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(grid_body(d, cx)),
        )
        .into_any_element()
}

/// The grid + caption + `插入表格...` row. Hover lives on
/// `Dialogs::grid_hover`; each cell updates it on mouse-move.
fn grid_body(d: &Dialogs, cx: &mut Context<Dialogs>) -> Stateful<Div> {
    const CELL: f32 = 16.;
    const GAP: f32 = 3.;
    let (hr, hc) = d.grid_hover;
    div()
        .id("dlg-grid-body")
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(crate::fluent::text())
                .child(label(if crate::settings::english() {
                    format!("{hr} × {hc} table")
                } else {
                    format!("{hr} 行 × {hc} 列 表格")
                })),
        )
        .child(
            div()
                .grid()
                .grid_cols(10)
                .gap(px(GAP))
                .children((0..100).map(|i| {
                    let row = i / 10 + 1;
                    let col = i % 10 + 1;
                    let on = row <= hr && col <= hc;
                    div()
                        .id(("dlg-grid-cell", i))
                        .size(px(CELL))
                        .rounded(px(3.))
                        .cursor_pointer()
                        .border_1()
                        .when(on, |e| e.bg(crate::fluent::accent_soft(pureoffice_opc::Family::Writer)).border_color(crate::fluent::accent(pureoffice_opc::Family::Writer)))
                        .when(!on, |e| e.bg(crate::fluent::window_bg()).border_color(crate::fluent::divider()))
                        .on_mouse_move(cx.listener(move |d, _, _, cx| {
                            if d.grid_hover != (row, col) {
                                d.grid_hover = (row, col);
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |d, _, window, cx| {
                            d.finish(DialogResult::InsertTable { rows: row, cols: col }, window, cx);
                        }))
                })),
        )
        .child(
            div()
                .id("dlg-grid-more")
                .h(px(28.))
                .px(px(6.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(13.))
                .hover(|s| s.bg(crate::fluent::hover()))
                .child(tr("插入表格...", "Insert Table..."))
                .on_click(cx.listener(|d, _, window, cx| d.open_table_dialog(window, cx))),
        )
}

// ------------------------------------------------------------------ 字数统计

/// 字数统计 (7.7) — all rows are display-only.
#[derive(Clone, Debug, Default)]
pub struct WordCounts {
    pub pages: usize,
    pub words: usize,
    pub chars_no_space: usize,
    pub chars: usize,
    pub paragraphs: usize,
}

pub(super) fn render_word_count(_d: &Dialogs, c: &WordCounts, cx: &mut Context<Dialogs>) -> AnyElement {
    let row = |lbl: &'static str, v: usize| {
        dlg_row(
            lbl,
            div()
                .flex()
                .justify_end()
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(crate::fluent::text())
                .child(label(format!("{v}"))),
        )
    };
    modal(tr("字数统计", "Word Count"), px(560.), cx)
        .child(row(tr("页数", "Pages"), c.pages))
        .child(row(tr("字数", "Words"), c.words))
        .child(row(tr("字符数（不计空格）", "Characters (no spaces)"), c.chars_no_space))
        .child(row(tr("字符数（计空格）", "Characters (with spaces)"), c.chars))
        .child(row(tr("段落数", "Paragraphs"), c.paragraphs))
        .child(close_row(cx))
        .into_any_element()
}

// ------------------------------------------------------------------ 插入目录级别

/// 插入目录级别 (引用→目录): level chips emit `InsertToc` on click.
#[derive(Clone)]
pub struct TocLevelDialog {
    /// Currently highlighted level (the document's TOC depth, 1-3).
    pub levels: usize,
    pub error: Option<&'static str>,
}

impl Default for TocLevelDialog {
    fn default() -> Self {
        TocLevelDialog { levels: 3, error: None }
    }
}

pub(super) fn render_toc_level(d: &Dialogs, t: &TocLevelDialog, cx: &mut Context<Dialogs>) -> AnyElement {
    let _ = d;
    modal(tr("插入目录", "Insert Table of Contents"), px(480.), cx)
        .child(dlg_row(
            tr("显示级别", "Levels"),
            div().flex().gap(px(6.)).children((1..=3).map(|n| {
                chip(("dlg-toc-lv", n), if crate::settings::english() { format!("Level {n}") } else { format!("{n} 级") }, t.levels == n).on_click(cx.listener(move |d, _, window, cx| {
                    if let Some(Dialog::TocLevel(t)) = d.active.as_mut() {
                        t.levels = n;
                    }
                    d.finish(DialogResult::InsertToc { levels: n }, window, cx);
                }))
            })),
        ))
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(crate::fluent::text_secondary())
                .child(tr("为段落设置“标题 1/2/3”样式后，目录按所选级别生成。", "Headings 1-3 feed the TOC up to the chosen depth.")),
        )
        .child(ok_cancel(cx))
        .into_any_element()
}

// ------------------------------------------------------------------ 关于

/// 关于 PureOffice (1.3): the version card.
#[derive(Clone)]
pub struct AboutInfo {
    pub version: SharedString,
}

pub(super) fn render_about(d: &Dialogs, a: &AboutInfo, cx: &mut Context<Dialogs>) -> AnyElement {
    let _ = d;
    modal(tr("关于 PureOffice", "About PureOffice"), px(400.), cx)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    // The blue `W` tile the tab bar uses.
                    div()
                        .size(px(40.))
                        .flex_none()
                        .rounded(px(9.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(crate::fluent::accent(pureoffice_opc::Family::Writer))
                        .text_color(gpui::white())
                        .text_size(px(20.))
                        .font_weight(FontWeight::BOLD)
                        .child("W"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(crate::fluent::text()).child("PureOffice"))
                        .child(div().text_size(px(12.)).text_color(crate::fluent::text_secondary()).child(label(if crate::settings::english() {
                            format!("Writer · version {}", a.version)
                        } else {
                            format!("文字文稿 · 版本 {}", a.version)
                        }))),
                ),
        )
        .child(
            div()
                .mt(px(4.))
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(crate::fluent::text_secondary())
                .child(tr("基于 pureoffice 编辑器内核的办公文档套件。", "An office suite on the pureoffice engine.")),
        )
        .child(close_row(cx))
        .into_any_element()
}

// ------------------------------------------------------------------ 从模板新建

/// One template card: id (what `writer::templates` will load), display name
/// and the one-line card description.
#[derive(Clone)]
pub struct TemplateInfo {
    pub id: SharedString,
    pub name: SharedString,
    pub desc: SharedString,
}

/// The six templates from feature-map §4.3 (home-page cards). Ids match
/// `assets/templates/*.xml` once `writer::templates` lands; the dialog only
/// reports the id — the writer does the loading.
pub fn builtin_templates() -> Vec<TemplateInfo> {
    [
        ("blank", "空白文档", "A4 · 宋体五号 · 标准页边距"),
        ("report", "工作报告", "标题、目录、分章节正文与数据表"),
        ("meeting", "会议纪要", "会议信息表、议题与决议、待办事项"),
        ("notice", "公文通知", "红头标题、仿宋正文、落款"),
        ("resume", "个人简历", "基本信息、教育与工作经历"),
        ("paper", "学术论文", "摘要、关键词、章节与公式"),
    ]
    .iter()
    .map(|(id, name, desc)| TemplateInfo { id: (*id).into(), name: (*name).into(), desc: (*desc).into() })
    .collect()
}

#[derive(Clone)]
pub struct TemplateDialog {
    pub templates: Vec<TemplateInfo>,
    /// Index of the clicked card; 确定 emits it.
    pub selected: Option<usize>,
}

pub(super) fn render_template(d: &Dialogs, t: &TemplateDialog, cx: &mut Context<Dialogs>) -> AnyElement {
    let _ = d;
    let cards = t
        .templates
        .iter()
        .enumerate()
        .map(|(i, tp)| {
            let on = t.selected == Some(i);
            div()
                .id(("dlg-tpl", i))
                .w(px(200.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .cursor_pointer()
                .child(template_thumb(tp, on, i))
                .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(crate::fluent::text()).child(crate::settings::label(tp.name.clone())))
                .child(div().text_size(px(12.)).line_height(px(16.)).text_color(crate::fluent::text_secondary()).child(crate::settings::label(tp.desc.clone())))
                .on_click(cx.listener(move |d, ev: &ClickEvent, window, cx| {
                    if let Some(Dialog::FromTemplate(t)) = d.active.as_mut() {
                        if t.selected == Some(i) || ev.click_count() >= 2 {
                            // Second click / double-click confirms.
                            let id = t.templates[i].id.clone();
                            d.finish(DialogResult::FromTemplate { id }, window, cx);
                            return;
                        }
                        t.selected = Some(i);
                    }
                    cx.notify();
                }))
        })
        .collect::<Vec<_>>();
    modal(tr("从模板新建", "New from Template"), px(700.), cx)
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(24.))
                .children(cards),
        )
        .child(div().mt(px(4.)).flex().justify_end().gap(px(10.))
            .child(crate::fd::secondary("dlg-cancel", tr("取消", "Cancel")).on_click(cx.listener(|d, _, window, cx| d.cancel(window, cx))))
            .child(crate::fd::primary("dlg-ok", tr("确定", "OK"), pureoffice_opc::Family::Writer).on_click(cx.listener(|d, _, window, cx| {
                let mut emit: Option<SharedString> = None;
                if let Some(Dialog::FromTemplate(t)) = d.active.as_mut() {
                    emit = t.selected.map(|i| t.templates[i].id.clone());
                }
                if let Some(id) = emit {
                    d.finish(DialogResult::FromTemplate { id }, window, cx);
                } else {
                    // Nothing selected: 确定 acts like 空白文档.
                    d.finish(DialogResult::FromTemplate { id: "blank".into() }, window, cx);
                }
            }))),
        )
        .into_any_element()
}

/// The card thumbnail: a white sheet with skeleton lines, colour-keyed per
/// template (公文通知 gets the red header bar, like the home-page cards).
fn template_thumb(tp: &TemplateInfo, on: bool, i: usize) -> Stateful<Div> {
    let (accent, has_box) = match tp.id.as_ref() {
        "blank" => (craft::N300, false),
        "report" => (craft::B500, true),
        "meeting" => (craft::B400, true),
        "notice" => (0xd20000, false),
        "resume" => (craft::B500, true),
        _ => (craft::N700, false),
    };
    let mut lines = div().flex().flex_col().gap(px(7.)).p(px(12.));
    // Title bar.
    lines = lines.child(
        div()
            .h(px(8.))
            .w(px(90.))
            .mx_auto()
            .rounded(px(3.))
            .bg(theme::c(accent)),
    );
    // Body lines (+ a bordered box for table-heavy templates).
    for i in 0..6 {
        if has_box && i == 2 {
            lines = lines.child(div().h(px(26.)).w_full().border_1().border_color(theme::c(craft::N300)).rounded(px(2.)));
        } else {
            let w = [150., 170., 160., 170., 120., 170.][i as usize];
            lines = lines.child(div().h(px(5.)).w(px(w)).rounded(px(2.5)).bg(theme::c(craft::N300)));
        }
    }
    let mut e = div()
        .id(("dlg-tpl-thumb", i))
        .h(px(140.))
        .w_full()
        .bg(crate::fluent::surface())
        .border_1()
        .rounded(px(6.))
        .overflow_hidden()
        .shadow(theme::shadow_button())
        .child(lines);
    if on {
        e = e.border_color(crate::fluent::accent(pureoffice_opc::Family::Writer)).border_2();
    } else {
        e = e.border_color(crate::fluent::stroke());
    }
    e
}
