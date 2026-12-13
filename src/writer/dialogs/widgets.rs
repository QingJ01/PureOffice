//! Shared dialog chrome on the suite's Fluent kit ([`crate::fd`]): the
//! modal shell, field rows, choices, checkboxes, the OK/Cancel pair — plus `render_host`, the `Dialogs::render`
//! body that layers the scrim, the card and the popovers.

use super::{forms, panels, Dialog, Dialogs, FieldSlot};
use crate::input::TextField;
use crate::settings::tr;
use crate::fd;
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
    FAMILY.with(|f| f.set(d.family));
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
        Dialog::TrackingAuthor => forms::render_tracking_author(d, cx),
        Dialog::HeaderFooter(h) => forms::render_header_footer(d, h, cx),
        Dialog::TocLevel(t) => panels::render_toc_level(d, t, cx),
        Dialog::About(a) => panels::render_about(d, a, cx),
        Dialog::FromTemplate(t) => panels::render_template(d, t, cx),
        Dialog::MergeField(m) => forms::render_merge_field(d, m, cx),
        Dialog::MergePreview(m) => forms::render_merge_preview(d, m, cx),
        Dialog::TableGrid => unreachable!(),
    };
    // The veil catches outside clicks (cancel) and carries the dialog keys
    // (read-only dialogs hold its focus; field dialogs get Enter/ESC via
    // TextField events).
    div()
        .id("dlg-veil")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(px(16.))
        .bg(fd::scrim_color())
        .key_context("WriterDialog")
        .track_focus(&d.focus_handle(cx))
        .on_action(cx.listener(|d, _: &super::DialogConfirm, window, cx| d.confirm(window, cx)))
        .on_action(cx.listener(|d, _: &super::DialogCancel, window, cx| d.cancel(window, cx)))
        .on_action(cx.listener(|d, _: &super::DialogTab, window, cx| d.focus_step(true, window, cx)))
        .on_action(cx.listener(|d, _: &super::DialogShiftTab, window, cx| d.focus_step(false, window, cx)))
        .on_mouse_down(MouseButton::Left, cx.listener(|d, _, window, cx| d.cancel(window, cx)))
        .child(div().id("dlg-card-wrap").debug_selector(|| "dlg-card-wrap".into()).max_w_full().min_w_0().max_h_full().overflow_y_scroll().rounded(px(8.)).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(card))
        .into_any_element()
}

/// The card every modal uses ([`crate::fd`]): title row with ✕, then the
/// body rows the caller appends. `width` is the card width.
pub(super) fn modal(title: impl Into<SharedString>, width: Pixels, cx: &mut Context<Dialogs>) -> Stateful<Div> {
    // The forms append their rows to the card itself, so the card carries
    // the side padding; header and footer bleed back out to the edges.
    fd::card("dlg-modal")
        .debug_selector(|| "dlg-modal".into())
        .block_mouse_except_scroll()
        .w(width)
        .max_w_full()
        .px(px(24.))
        .gap(px(8.))
        .child(fd::header(title, cx.listener(|d, _, window, cx| d.cancel(window, cx))).debug_selector(|| "dlg-title".into()).mx(px(-24.)))
}

/// One `label [control]` row: a fixed label column and the control.
pub(super) fn dlg_row(lbl: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_w_0()
        .child(div().w(px(150.)).flex_none().text_size(px(13.)).child(lbl.into()))
        .child(div().flex_1().min_w_0().max_w(px(280.)).child(control))
}

/// A field row: `dlg_row` with the `TextField` in its input box.
pub(super) fn dlg_field(d: &Dialogs, lbl: impl Into<SharedString>, slot: FieldSlot) -> Div {
    dlg_row(lbl, field_div(d.field(slot)).into_any_element())
}

/// Two labelled fields side by side with a unit (上 / 下 页边距).
pub(super) fn dlg_pair(d: &Dialogs, a: (&'static str, FieldSlot), b: (&'static str, FieldSlot), unit: &'static str) -> Div {
    let col = |(lbl, slot): (&'static str, FieldSlot)| div().flex_1().min_w_0().child(fd::field(lbl, fd::input_unit(d.field(slot), unit)));
    div().flex().gap(px(16.)).child(col(a)).child(col(b))
}

/// The Fluent input box around a single-line field.
pub(super) fn field_div(field: &Entity<TextField>) -> Div {
    fd::input(field)
}

/// Same as [`field_div`] but sized for a multiline field (批注内容).
pub(super) fn field_box(field: &Entity<TextField>) -> Div {
    fd::text_area(field, 72.)
}

/// A toggle choice (方向/对齐/字形).
pub(super) fn chip(id: impl Into<ElementId>, lbl: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    fd::chip(id, lbl, on, family()).h(px(30.)).min_w(px(64.)).justify_center().text_size(px(13.))
}

/// Two options as a segmented choice (方向: 纵向/横向); each takes its own click.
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
        .child(fd::segments()
            .child(fd::segment(a_id, a, first_on, family()).debug_selector(move || a_id.into()).on_click(first))
            .child(fd::segment(b_id, b, !first_on, family()).debug_selector(move || b_id.into()).on_click(second)))
}

/// A labelled checkbox row (首页不同, 区分大小写, 独立成行).
pub(super) fn checkbox(id: impl Into<ElementId>, on: bool, lbl: impl Into<SharedString>, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    fd::checkbox(id, lbl, on, family()).on_click(on_click)
}

/// A smaller group heading inside a card (版式).
pub(super) fn section(lbl: impl Into<SharedString>) -> Div {
    fd::section(lbl)
}

/// The validation message under the fields (`页边距过大或纸张过小`, …).
pub(super) fn error_line(d: &Dialogs) -> Div {
    match d.error() {
        Some(e) => fd::error(e),
        None => div(),
    }
}

/// `取消` / `确定`, right-aligned, primary last.
pub(super) fn ok_cancel(cx: &mut Context<Dialogs>) -> Div {
    let fam = family();
    fd::footer()
        .mx(px(-24.))
        .debug_selector(|| "dlg-footer".into())
        .child(fd::secondary("dlg-cancel", tr("取消", "Cancel")).debug_selector(|| "dlg-cancel".into()).on_click(cx.listener(|d, _, window, cx| d.cancel(window, cx))))
        .child(fd::primary("dlg-ok", tr("确定", "OK"), fam).debug_selector(|| "dlg-ok".into()).on_click(cx.listener(|d, _, window, cx| d.confirm(window, cx))))
}

/// A single 关闭 button (字数统计, 关于).
pub(super) fn close_row(cx: &mut Context<Dialogs>) -> Div {
    fd::footer().mx(px(-24.)).child(fd::secondary("dlg-close", tr("关闭", "Close")).on_click(cx.listener(|d, _, window, cx| d.cancel(window, cx))))
}

thread_local! {
    static FAMILY: std::cell::Cell<pureoffice_opc::Family> = const { std::cell::Cell::new(pureoffice_opc::Family::Writer) };
}

/// The family of the dialog being drawn (set by `render_host`), for the
/// helpers that have no `Dialogs` at hand.
fn family() -> pureoffice_opc::Family {
    FAMILY.with(|f| f.get())
}
