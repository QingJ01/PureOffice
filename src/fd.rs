//! Fluent dialog kit for the suite's components: the modal card (title,
//! close, body, footer), Fluent buttons, labelled inputs, checkboxes,
//! segmented choices, chips, color swatches and the message bar. Every
//! component's dialogs, side panes and inline bars build from these so they
//! read like the Ribbon around them: `fluent::*` neutrals, 4px controls,
//! an 8px card, the component's accent on the primary button and on
//! selected choices.
//!
//! Strings written as `中文 / English` (older code) go through [`bi`], so
//! only the half for the UI language shows.

use crate::fluent;
use gpui::{prelude::FluentBuilder, *};
use pureoffice_opc::Family;

/// The half of a `中文 / English` string for the UI language; text without
/// the separator is returned as is.
pub fn bi(text: &str) -> String {
    match text.split_once(" / ") {
        Some((zh, en)) if !zh.is_empty() && !en.is_empty() => if crate::settings::english() { en } else { zh }.trim().to_string(),
        _ => crate::settings::label(text),
    }
}

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}

/// The accent a shade darker (pressed / hovered primary button).
fn deeper(c: Hsla, by: f32) -> Hsla {
    Hsla { l: (c.l - by).max(0.), ..c }
}

/// The veil behind a modal dialog.
pub fn scrim_color() -> Hsla {
    hsla(0., 0., 0., if crate::theme::dark() { 0.5 } else { 0.32 })
}

/// Fluent's dialog elevation (shadow64).
fn elevation() -> Vec<BoxShadow> {
    vec![
        BoxShadow { color: hsla(0., 0., 0., 0.24), offset: point(px(0.), px(24.)), blur_radius: px(48.), spread_radius: px(0.) },
        BoxShadow { color: hsla(0., 0., 0., 0.18), offset: point(px(0.), px(0.)), blur_radius: px(8.), spread_radius: px(0.) },
    ]
}

/// The dialog surface: white (dark grey in dark mode), 8px corners, a
/// hairline, deep soft shadow. Callers add [`header`], [`body`], [`footer`].
pub fn card(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .flex()
        .flex_col()
        .min_w_0()
        .bg(fluent::surface())
        .rounded(px(8.))
        .border_1()
        .border_color(fluent::divider())
        .shadow(elevation())
        .font_family(crate::theme::UI_FONT)
        .text_size(px(13.))
        .text_color(fluent::text())
        .overflow_hidden()
}

/// Title row: 16pt semibold title on the left, a subtle ✕ on the right.
pub fn header(title: impl Into<SharedString>, close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .pl(px(24.))
        .pr(px(12.))
        .pt(px(14.))
        .pb(px(6.))
        .child(div().min_w_0().text_size(px(16.)).line_height(px(24.)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .child(icon_button("fd-close", "dismiss", crate::settings::tr("关闭", "Close")).on_click(close))
}

/// The scrolling content column between header and footer.
pub fn body() -> Div {
    div().flex().flex_col().gap(px(14.)).px(px(24.)).py(px(10.)).min_w_0()
}

/// Buttons, right-aligned, primary last (Fluent order).
pub fn footer() -> Div {
    div().flex_none().flex().flex_wrap().items_center().justify_end().gap(px(8.)).px(px(24.)).pt(px(12.)).pb(px(20.))
}

/// The accent button (确定 / 应用 / 保存).
pub fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>, family: Family) -> Stateful<Div> {
    let a = fluent::accent(family);
    button_base(id, label).bg(a).text_color(gpui::white()).font_weight(FontWeight::SEMIBOLD).hover(move |s| s.bg(deeper(a, 0.05))).active(move |s| s.bg(deeper(a, 0.1)))
}

/// The neutral button (取消 / 关闭 and secondary actions).
pub fn secondary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    button_base(id, label).bg(fluent::surface()).border_1().border_color(fluent::stroke()).hover(|s| s.bg(fluent::hover())).active(|s| s.bg(fluent::pressed()))
}

fn button_base(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(32.))
        .min_w(px(88.))
        .px(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(px(13.))
        .whitespace_nowrap()
        .child(label.into())
}

/// A small inline action: icon and label, no border until hovered
/// (面板里的「刷新」「删除」).
pub fn subtle(id: impl Into<ElementId>, icon: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(28.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(px(12.))
        .whitespace_nowrap()
        .text_color(fluent::text())
        .hover(|s| s.bg(fluent::hover()))
        .active(|s| s.bg(fluent::pressed()))
        .child(fluent::icon(icon, 16., fluent::text()))
        .child(label.into())
}

/// A square icon-only button (✕, ↑, ↓) with a tooltip-free label kept for
/// accessibility via the id.
pub fn icon_button(id: impl Into<ElementId>, icon: &'static str, _label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(fluent::hover()))
        .active(|s| s.bg(fluent::pressed()))
        .child(fluent::icon(icon, 16., fluent::text_secondary()))
}

/// A field caption above its control.
pub fn label(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).line_height(px(16.)).text_color(fluent::text_secondary()).child(text.into())
}

/// Label stacked over a control.
pub fn field(label_text: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap(px(4.)).min_w_0().child(label(label_text)).child(control)
}

/// Label on the left (fixed width), control on the right.
pub fn row(label_text: impl Into<SharedString>, label_w: f32, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .min_w_0()
        .child(div().w(px(label_w)).flex_none().text_size(px(13.)).text_color(fluent::text()).child(label_text.into()))
        .child(div().flex_1().min_w_0().child(control))
}

/// The bordered box around a text field: 32 tall, 4px corners.
pub fn input(field: &Entity<crate::input::TextField>) -> Div {
    div()
        .h(px(32.))
        .min_w_0()
        .px(px(10.))
        .flex()
        .items_center()
        .bg(fluent::surface())
        .border_1()
        .border_color(fluent::stroke())
        .rounded(px(4.))
        .overflow_hidden()
        .child(field.clone())
}

/// [`input`] with a unit after the text (pt, %, cm, °).
pub fn input_unit(field: &Entity<crate::input::TextField>, unit: &'static str) -> Div {
    input(field).gap(px(6.)).child(div().flex_none().text_size(px(12.)).text_color(fluent::text_secondary()).child(unit))
}

/// A multi-line text box. The field fills it, so a click anywhere inside
/// (not just on the text lines) focuses it.
pub fn text_area(field: &Entity<crate::input::TextField>, height: f32) -> Div {
    div()
        .h(px(height))
        .min_w_0()
        .flex()
        .flex_col()
        .px(px(10.))
        .py(px(6.))
        .bg(fluent::surface())
        .border_1()
        .border_color(fluent::stroke())
        .rounded(px(4.))
        .overflow_hidden()
        .child(field.clone())
}

/// A checkbox with its label; the whole row toggles.
pub fn checkbox(id: impl Into<ElementId>, label_text: impl Into<SharedString>, on: bool, family: Family) -> Stateful<Div> {
    let a = fluent::accent(family);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .min_h(px(28.))
        .cursor_pointer()
        .child(
            div()
                .size(px(16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .border_1()
                .border_color(if on { a } else { fluent::text_secondary() })
                .when(on, |d| d.bg(a).child(fluent::icon("checkmark", 12., gpui::white()))),
        )
        .child(div().text_size(px(13.)).child(label_text.into()))
}

/// The track a row of [`segment`]s sits in.
pub fn segments() -> Div {
    div().flex().flex_wrap().gap(px(2.)).p(px(2.)).rounded(px(6.)).bg(fluent::window_bg()).border_1().border_color(fluent::divider()).min_w_0()
}

/// One option of a segmented choice (线性 / 径向, 纵向 / 横向).
pub fn segment(id: impl Into<ElementId>, label_text: impl Into<SharedString>, on: bool, family: Family) -> Stateful<Div> {
    let a = fluent::accent(family);
    div()
        .id(id)
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(px(13.))
        .whitespace_nowrap()
        .when(on, |d| d.bg(fluent::surface()).text_color(a).font_weight(FontWeight::SEMIBOLD).shadow_sm())
        .when(!on, |d| d.text_color(fluent::text()).hover(|s| s.bg(fluent::hover())))
        .child(label_text.into())
}

/// A toggleable chip (字段、筛选项、条件): accent outline and tint when on.
pub fn chip(id: impl Into<ElementId>, label_text: impl Into<SharedString>, on: bool, family: Family) -> Stateful<Div> {
    let a = fluent::accent(family);
    div()
        .id(id)
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(4.))
        .border_1()
        .cursor_pointer()
        .text_size(px(12.))
        .whitespace_nowrap()
        .when(on, |d| d.border_color(a).bg(fluent::accent_soft(family)).text_color(a))
        .when(!on, |d| d.border_color(fluent::stroke()).bg(fluent::surface()).text_color(fluent::text()).hover(|s| s.bg(fluent::hover())))
        .child(label_text.into())
}

/// A group heading inside a dialog body.
pub fn section(title: impl Into<SharedString>) -> Div {
    div().pt(px(4.)).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title.into())
}

/// Explanatory text under a control.
pub fn hint(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).line_height(px(17.)).whitespace_normal().text_color(fluent::text_secondary()).child(text.into())
}

pub fn divider() -> Div {
    div().h(px(1.)).flex_none().bg(fluent::divider())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Info,
    Warning,
    Error,
}

/// Fluent's message bar: tinted strip, icon, wrapped text.
pub fn message(tone: Tone, text: impl Into<SharedString>) -> Div {
    let dark = crate::theme::dark();
    let (bg, border, fg, icon) = match (tone, dark) {
        (Tone::Error, false) => (0xFDF3F4, 0xEEACB2, 0xA4262C, "error_circle"),
        (Tone::Error, true) => (0x3F1011, 0x6E0811, 0xF1BBBC, "error_circle"),
        (Tone::Warning, false) => (0xFFF9F5, 0xFDCFB4, 0x8A3707, "warning"),
        (Tone::Warning, true) => (0x4A1E04, 0x8A3707, 0xFDCFB4, "warning"),
        (Tone::Info, false) => (0xFAFAFA, 0xE0E0E0, 0x424242, "info"),
        (Tone::Info, true) => (0x292929, 0x3D3D3D, 0xD6D6D6, "info"),
    };
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .min_w_0()
        .px(px(12.))
        .py(px(8.))
        .rounded(px(4.))
        .bg(hex(bg))
        .border_1()
        .border_color(hex(border))
        .child(div().pt(px(1.)).child(fluent::icon(icon, 16., hex(fg))))
        .child(div().flex_1().min_w_0().text_size(px(12.)).line_height(px(18.)).whitespace_normal().text_color(if tone == Tone::Error { hex(fg) } else { fluent::text() }).child(text.into()))
}

pub fn error(text: impl Into<SharedString>) -> Div {
    message(Tone::Error, text)
}

/// The dialog color grid: Office's theme row and standard colors.
pub const SWATCHES: [u32; 20] = [
    0xFFFFFF, 0x000000, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47, 0xC00000, 0xFF0000, 0xFFC000, 0xFFFF00, 0x92D050, 0x00B050, 0x00B0F0, 0x0070C0, 0x002060, 0x7030A0,
];

/// One color cell; selected ones get an accent ring.
pub fn swatch(id: impl Into<ElementId>, color: u32, selected: bool, family: Family) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(20.))
        .flex_none()
        .rounded(px(3.))
        .p(px(2.))
        .border_1()
        .border_color(if selected { fluent::accent(family) } else { transparent_black() })
        .cursor_pointer()
        .child(div().size_full().rounded(px(2.)).bg(rgb(color)).border_1().border_color(fluent::stroke()))
}

/// Parse `#RRGGBB` / `RRGGBB`.
pub fn parse_hex(s: &str) -> Option<u32> {
    let t = s.trim().trim_start_matches('#');
    (t.len() == 6).then(|| u32::from_str_radix(t, 16).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::{bi, parse_hex};

    #[test]
    fn bilingual_strings_split_and_hex_parses() {
        // Chinese UI by default in tests.
        let s = bi("应用 / Apply");
        assert!(s == "应用" || s == "Apply");
        assert_eq!(bi("无分隔"), crate::settings::label("无分隔"));
        assert_eq!(parse_hex("#1a2B3c"), Some(0x1A2B3C));
        assert_eq!(parse_hex("12345"), None);
    }
}
