//! Shared dialog chrome: the modal shell, field rows, chips, checkboxes,
//! the OK/Cancel button pair — plus `render_host`, the `Dialogs::render`
//! body that layers the scrim, the card and the popovers.

use super::{forms, panels, Dialog, Dialogs, FieldSlot};
use crate::input::TextField;
use crate::settings::tr;
use crate::theme::{self, Theme, craft};
use crate::ui;
use gpui::*;

/// Like `cx.listener` but built from a weak handle, so it can live inside
/// builder closures without keeping `cx` borrowed (the per-dialog toggles
/// are factories called with a `which` parameter).
pub(super) fn listen<E: ?Sized>(
    weak: &WeakEntity<Dialogs>,
    f: impl Fn(&mut Dialogs, &E, &mut Window, &mut Context<Dialogs>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let weak = weak.clone();
    move |e: &E, window: &mut Window, cx: &mut App| {
        weak.update(cx, |d, cx| f(d, e, window, cx)).ok();
    }
}

/// The overlay stack: TableGrid is a popover (no scrim, dismisses on click
/// outside); everything else sits centred on a dimmed veil.
pub(super) fn render_host(d: &mut Dialogs, window: &mut Window, cx: &mut Context<Dialogs>) -> AnyElement {
    let Some(dialog) = d.active.clone() else {
        return div().into_any_element();
    };
    if let Dialog::TableGrid = dialog {
        return panels::render_table_grid(d, window, cx).into_any_element();
    }
    let card = match &dialog {
        Dialog::PageSetup(p) => forms::render_page_setup(d, p, cx),
        Dialog::FontStyle(s) => forms::render_font(d, s, window, cx),
        Dialog::Paragraph(p) => forms::render_paragraph(d, p, cx),
        Dialog::TableSize => forms::render_table_size(d, cx),
        Dialog::Equation(e) => forms::render_equation(d, e, window, cx),
        Dialog::WordCount(c) => panels::render_word_count(d, c, cx),
        Dialog::Link(_) => forms::render_link(d, cx),
        Dialog::Comment(c) => forms::render_comment(d, c, false, cx),
        Dialog::EditComment(c) => forms::render_comment(d, c, true, cx),
        Dialog::Caption(_) => forms::render_caption(d, cx),
        Dialog::HeaderFooter(h) => forms::render_header_footer(d, h, cx),
        Dialog::TocLevel(t) => panels::render_toc_level(d, t, cx),
        Dialog::About(a) => panels::render_about(d, a, cx),
        Dialog::FromTemplate(t) => panels::render_template(d, t, cx),
        Dialog::TableGrid => unreachable!(),
    };
    // The veil catches outside clicks (cancel) and carries the dialog keys
    // (read-only dialogs hold its focus; field dialogs get Enter/ESC via
    // TextField events).
    div()
        .id("dlg-veil")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(ui::scrim())
        .key_context("WriterDialog")
        .track_focus(&d.focus_handle(cx))
        .on_action(cx.listener(|d, _: &super::DialogConfirm, window, cx| d.confirm(window, cx)))
        .on_action(cx.listener(|d, _: &super::DialogCancel, window, cx| d.cancel(window, cx)))
        .on_action(cx.listener(|d, _: &super::DialogTab, window, cx| d.focus_step(true, window, cx)))
        .on_action(cx.listener(|d, _: &super::DialogShiftTab, window, cx| d.focus_step(false, window, cx)))
        .on_mouse_down(MouseButton::Left, cx.listener(|d, _, window, cx| d.cancel(window, cx)))
        .child(div().id("dlg-card-wrap").on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(card))
        .into_any_element()
}

/// The white card shell every modal uses: title row with the close disc,
/// then the body rows the caller appends. `width` is the card width.
pub(super) fn modal(title: impl Into<SharedString>, width: Pixels, cx: &mut Context<Dialogs>) -> Stateful<Div> {
    ui::dialog("dlg-modal")
        .w(width)
        .overflow_hidden()
        // Header: bold title + ✕, hairline under it.
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(52.))
                .px(px(24.))
                .border_b_1()
                .border_color(Theme::line_divider())
                .child(div().text_size(px(15.)).line_height(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(Theme::text()).child(title.into()))
                .child(ui::close_button("dlg-x").on_click(cx.listener(|d, _, window, cx| d.cancel(window, cx)))),
        )
        .child(
            div()
                .id("dlg-body")
                .px(px(24.))
                .py(px(16.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .max_h(px(560.))
                .overflow_y_hidden(),
        )
        .occlude()
}

/// One `label [control]` row matching the reference: a 230px label column
/// and the control on the right.
pub(super) fn dlg_row(lbl: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .child(
            div()
                .w(px(230.))
                .flex_none()
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(Theme::text())
                .child(lbl.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
}

/// A field row: `dlg_row` with the `TextField` in its bordered box.
pub(super) fn dlg_field(d: &Dialogs, lbl: impl Into<SharedString>, slot: FieldSlot) -> Div {
    dlg_row(lbl, field_div(d.field(slot)).into_any_element())
}

/// The white rounded box the reference draws around each input: 30px high,
/// a hairline border.
pub(super) fn field_div(field: &Entity<TextField>) -> Div {
    div()
        .h(px(30.))
        .px(px(8.))
        .flex()
        .items_center()
        .bg(theme::raised(Theme::bg_body()))
        .border_1()
        .border_color(Theme::line_border())
        .rounded(px(5.))
        .child(field.clone())
}

/// Same as [`field_div`] but sized for a multiline field (批注内容).
pub(super) fn field_box(field: &Entity<TextField>) -> Div {
    div()
        .min_h(px(64.))
        .px(px(8.))
        .py(px(5.))
        .bg(theme::raised(Theme::bg_body()))
        .border_1()
        .border_color(Theme::line_border())
        .rounded(px(5.))
        .child(field.clone())
}

/// A toggle chip (方向/对齐/字形 chips): blue border + accent tint while on.
pub(super) fn chip(id: impl Into<ElementId>, lbl: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let mut e = div()
        .id(id)
        .h(px(30.))
        .min_w(px(64.))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .border_1()
        .rounded(px(5.))
        .text_size(px(13.))
        .line_height(px(20.))
        .hover(|s| s.bg(Theme::fill_hover()))
        .child(lbl.into());
    if on {
        e = e.border_color(Theme::primary()).text_color(Theme::primary()).bg(theme::c(craft::B50));
    } else {
        e = e.border_color(Theme::line_border()).text_color(Theme::text());
    }
    e
}

/// Two chips side by side (方向: 纵向/横向); each takes its own click.
pub(super) fn chip_pair(
    options: [(&'static str, &'static str); 2],
    first_on: bool,
    first: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    second: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let (a_id, a) = options[0];
    let (b_id, b) = options[1];
    div()
        .flex()
        .gap(px(8.))
        .child(chip(a_id, a, first_on).on_click(first))
        .child(chip(b_id, b, !first_on).on_click(second))
}

/// A labelled checkbox row (首页不同, 区分大小写, 独立成行).
pub(super) fn checkbox(id: impl Into<ElementId>, on: bool, lbl: impl Into<SharedString>, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .child(ui::checkbox(on))
        .child(div().text_size(px(13.)).line_height(px(20.)).text_color(Theme::text()).child(lbl.into()))
        .on_click(on_click)
}

/// A smaller group heading inside a card (版式).
pub(super) fn section(lbl: impl Into<SharedString>) -> Div {
    div()
        .mt(px(4.))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(Theme::text_caption())
        .child(lbl.into())
}

/// The validation error line under the fields (`页边距过大或纸张过小`, …).
pub(super) fn error_line(d: &Dialogs) -> Div {
    div()
        .min_h(px(18.))
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(Theme::danger())
        .children(d.error())
}

/// `取消` / `确定` — the reference's button pair, right-aligned.
pub(super) fn ok_cancel(cx: &mut Context<Dialogs>) -> Div {
    div()
        .mt(px(6.))
        .flex()
        .justify_end()
        .gap(px(10.))
        .child(ui::secondary_button("dlg-cancel", tr("取消", "Cancel")).on_click(cx.listener(|d, _, window, cx| d.cancel(window, cx))))
        .child(ui::primary_button("dlg-ok", tr("确定", "OK")).on_click(cx.listener(|d, _, window, cx| d.confirm(window, cx))))
}

/// A single 关闭 button (字数统计, 关于).
pub(super) fn close_row(cx: &mut Context<Dialogs>) -> Div {
    div()
        .mt(px(6.))
        .flex()
        .justify_end()
        .child(ui::primary_button("dlg-close", tr("关闭", "Close")).on_click(cx.listener(|d, _, window, cx| d.cancel(window, cx))))
}
