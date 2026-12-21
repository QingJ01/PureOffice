//! A data-declared modal for the newer 文字 commands (形状格式, 水印, 页面
//! 边框, 分栏, 样式, 制表位, 书签, 交叉引用, …): rows of labelled fields,
//! choices, checkboxes and pick lists. The caller describes the rows in a
//! [`FormSpec`]; 确定 (or an extra footer button) emits
//! `DialogResult::Form` with every value keyed by the row's `key`.

use super::{widgets::*, Dialog, DialogResult, Dialogs};
use crate::input::{TextField, TextFieldEvent};
use crate::model::BlockId;
use crate::settings::tr;
use gpui::{prelude::FluentBuilder, *};

/// One row as the caller declares it.
#[derive(Clone)]
pub enum Row {
    /// A text field seeded with `value`; `area` makes it multiline.
    Field { key: &'static str, label: SharedString, value: String, area: bool },
    /// A segmented choice; `selected` indexes `options`.
    Choice { key: &'static str, label: SharedString, options: Vec<SharedString>, selected: usize },
    Check { key: &'static str, label: SharedString, on: bool },
    /// A scrolling pick list (书签名, 样式, 标题…); `None` = nothing picked.
    List { key: &'static str, label: SharedString, items: Vec<SharedString>, selected: Option<usize> },
    Note(SharedString),
}

impl Row {
    pub fn field(key: &'static str, label: &'static str, en: &'static str, value: impl Into<String>) -> Row { Row::Field { key, label: tr(label, en).into(), value: value.into(), area: false } }
    pub fn area(key: &'static str, label: &'static str, en: &'static str, value: impl Into<String>) -> Row { Row::Field { key, label: tr(label, en).into(), value: value.into(), area: true } }
    pub fn choice(key: &'static str, label: &'static str, en: &'static str, options: &[(&'static str, &'static str)], selected: usize) -> Row {
        Row::Choice { key, label: tr(label, en).into(), options: options.iter().map(|(zh, en)| SharedString::from(tr(zh, en))).collect(), selected: selected.min(options.len().saturating_sub(1)) }
    }
    pub fn check(key: &'static str, label: &'static str, en: &'static str, on: bool) -> Row { Row::Check { key, label: tr(label, en).into(), on } }
    pub fn list(key: &'static str, label: &'static str, en: &'static str, items: Vec<String>, selected: Option<usize>) -> Row {
        let selected = selected.filter(|i| *i < items.len());
        Row::List { key, label: tr(label, en).into(), items: items.into_iter().map(SharedString::from).collect(), selected }
    }
    pub fn note(zh: &'static str, en: &'static str) -> Row { Row::Note(tr(zh, en).into()) }
}

/// What the caller hands to [`Dialogs::open_form`].
#[derive(Clone)]
pub struct FormSpec {
    /// Element id and dispatch key (`dlg-shape`, `dlg-watermark`, …).
    pub id: &'static str,
    pub title: SharedString,
    pub rows: Vec<Row>,
    /// Extra footer buttons before 确定: (action key, label). A click
    /// validates and emits with `action = Some(key)`.
    pub buttons: Vec<(&'static str, SharedString)>,
    /// The object the dialog edits (a shape, a table…), echoed back.
    pub target: Option<BlockId>,
    pub width: f32,
    pub validate: Option<fn(&FormValues) -> Result<(), &'static str>>,
}

impl FormSpec {
    pub fn new(id: &'static str, zh: &'static str, en: &'static str, rows: Vec<Row>) -> FormSpec {
        FormSpec { id, title: tr(zh, en).into(), rows, buttons: vec![], target: None, width: 460., validate: None }
    }
    pub fn button(mut self, key: &'static str, zh: &'static str, en: &'static str) -> Self { self.buttons.push((key, tr(zh, en).into())); self }
    pub fn target(mut self, id: BlockId) -> Self { self.target = Some(id); self }
    pub fn validate(mut self, f: fn(&FormValues) -> Result<(), &'static str>) -> Self { self.validate = Some(f); self }
    pub fn width(mut self, w: f32) -> Self { self.width = w; self }
}

/// The confirmed values, keyed like the rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormValues {
    pub id: &'static str,
    pub target: Option<BlockId>,
    /// The extra footer button pressed (`None` = 确定).
    pub action: Option<&'static str>,
    pub texts: Vec<(&'static str, String)>,
    pub choices: Vec<(&'static str, usize)>,
    pub checks: Vec<(&'static str, bool)>,
    pub lists: Vec<(&'static str, Option<usize>)>,
}

impl FormValues {
    pub fn text(&self, key: &str) -> &str { self.texts.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| v.as_str()) }
    /// A number field (accepts a trailing unit like `磅`/`厘米`/`pt`).
    pub fn num(&self, key: &str) -> Option<f32> {
        let t = self.text(key).trim();
        let end = t.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(t.len());
        t[..end].parse::<f32>().ok().filter(|v| v.is_finite())
    }
    pub fn choice(&self, key: &str) -> usize { self.choices.iter().find(|(k, _)| *k == key).map_or(0, |(_, v)| *v) }
    pub fn check(&self, key: &str) -> bool { self.checks.iter().any(|(k, v)| *k == key && *v) }
    pub fn list(&self, key: &str) -> Option<usize> { self.lists.iter().find(|(k, _)| *k == key).and_then(|(_, v)| *v) }
}

/// A live row: fields own their `TextField`.
#[derive(Clone)]
pub enum LiveRow {
    Field { key: &'static str, label: SharedString, field: Entity<TextField>, area: bool },
    Choice { key: &'static str, label: SharedString, options: Vec<SharedString>, selected: usize },
    Check { key: &'static str, label: SharedString, on: bool },
    List { key: &'static str, label: SharedString, items: Vec<SharedString>, selected: Option<usize> },
    Note(SharedString),
}

#[derive(Clone)]
pub struct FormDialog {
    pub spec_id: &'static str,
    pub title: SharedString,
    pub rows: Vec<LiveRow>,
    pub buttons: Vec<(&'static str, SharedString)>,
    pub target: Option<BlockId>,
    pub width: f32,
    pub validate: Option<fn(&FormValues) -> Result<(), &'static str>>,
    pub error: Option<&'static str>,
}

impl FormDialog {
    pub(super) fn values(&self, action: Option<&'static str>, cx: &App) -> FormValues {
        let mut v = FormValues { id: self.spec_id, target: self.target, action, ..Default::default() };
        for row in &self.rows {
            match row {
                LiveRow::Field { key, field, .. } => v.texts.push((key, field.read(cx).text.trim().to_string())),
                LiveRow::Choice { key, selected, .. } => v.choices.push((key, *selected)),
                LiveRow::Check { key, on, .. } => v.checks.push((key, *on)),
                LiveRow::List { key, selected, .. } => v.lists.push((key, *selected)),
                LiveRow::Note(_) => {}
            }
        }
        v
    }
    pub(super) fn result(&self, action: Option<&'static str>, cx: &App) -> Result<DialogResult, &'static str> {
        let v = self.values(action, cx);
        if let Some(f) = self.validate { f(&v)?; }
        Ok(DialogResult::Form(v))
    }
    pub(super) fn fields(&self) -> Vec<Entity<TextField>> {
        self.rows.iter().filter_map(|r| match r { LiveRow::Field { field, .. } => Some(field.clone()), _ => None }).collect()
    }
}

impl Dialogs {
    /// Open a declared form: builds its fields (under the Writer's light
    /// tokens), wires Enter / ESC / Tab, focuses the first field.
    pub fn open_form(&mut self, spec: FormSpec, window: &mut Window, cx: &mut Context<Self>) {
        self.form_subs.clear();
        let mut rows = vec![];
        for row in spec.rows {
            rows.push(match row {
                Row::Field { key, label, value, area } => {
                    let field = cx.new(|cx| crate::theme::light(|| {
                        let mut f = TextField::new("", cx);
                        f.size = 13.; f.line_height = 20.; f.tab_events = true; f.multiline = area; f.wrap = area;
                        f.set_text(&value, cx);
                        f
                    }));
                    self.form_subs.push(cx.subscribe_in(&field, window, |this, _, ev: &TextFieldEvent, window, cx| this.on_form_field(ev, window, cx)));
                    LiveRow::Field { key, label, field, area }
                }
                Row::Choice { key, label, options, selected } => LiveRow::Choice { key, label, options, selected },
                Row::Check { key, label, on } => LiveRow::Check { key, label, on },
                Row::List { key, label, items, selected } => LiveRow::List { key, label, items, selected },
                Row::Note(s) => LiveRow::Note(s),
            });
        }
        let dialog = FormDialog { spec_id: spec.id, title: spec.title, rows, buttons: spec.buttons, target: spec.target, width: spec.width, validate: spec.validate, error: None };
        let first = dialog.fields().first().cloned();
        self.active = Some(Dialog::Form(dialog));
        if let Some(f) = first {
            window.focus(&f.focus_handle(cx));
            f.update(cx, |f, cx| f.select_all_text(cx));
        } else {
            window.focus(&self.focus);
        }
        cx.notify();
    }

    /// The open form's values (tests and the harness read them).
    pub fn form_values(&self, cx: &App) -> Option<FormValues> {
        match &self.active { Some(Dialog::Form(f)) => Some(f.values(None, cx)), _ => None }
    }

    /// Set a form field's text (tests / devtools).
    pub fn set_form_text(&mut self, key: &str, text: &str, cx: &mut Context<Self>) {
        if let Some(Dialog::Form(f)) = &self.active {
            for row in &f.rows { if let LiveRow::Field { key: k, field, .. } = row && *k == key { field.update(cx, |f, cx| f.set_text(text, cx)); } }
        }
    }

    /// Pick a choice / list entry or flip a checkbox by key.
    pub fn set_form_pick(&mut self, key: &str, index: usize, cx: &mut Context<Self>) {
        if let Some(Dialog::Form(f)) = &mut self.active {
            for row in &mut f.rows {
                match row {
                    LiveRow::Choice { key: k, selected, options, .. } if *k == key => *selected = index.min(options.len().saturating_sub(1)),
                    LiveRow::List { key: k, selected, items, .. } if *k == key => *selected = (index < items.len()).then_some(index),
                    LiveRow::Check { key: k, on, .. } if *k == key => *on = index != 0,
                    _ => {}
                }
            }
            f.error = None;
        }
        cx.notify();
    }

    /// 确定 or an extra footer button: validate and emit.
    pub fn confirm_form(&mut self, action: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Form(f)) = self.active.clone() else { return };
        match f.result(action, cx) {
            Ok(r) => self.finish(r, window, cx),
            Err(e) => { if let Some(Dialog::Form(f)) = &mut self.active { f.error = Some(e); } cx.notify(); }
        }
    }

    fn on_form_field(&mut self, ev: &TextFieldEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Form(f)) = &mut self.active else { return };
        match ev {
            TextFieldEvent::Submit => { if !f.rows.iter().any(|r| matches!(r, LiveRow::Field { area: true, field, .. } if field.read(cx).is_focused(window))) { self.confirm_form(None, window, cx); } }
            TextFieldEvent::ShiftSubmit => self.confirm_form(None, window, cx),
            TextFieldEvent::Cancel => self.cancel(window, cx),
            TextFieldEvent::Tab | TextFieldEvent::ShiftTab => {
                let fields = f.fields();
                if fields.is_empty() { return; }
                let at = fields.iter().position(|x| x.read(cx).is_focused(window)).unwrap_or(0);
                let n = fields.len();
                let next = if matches!(ev, TextFieldEvent::Tab) { (at + 1) % n } else { (at + n - 1) % n };
                window.focus(&fields[next].focus_handle(cx));
                fields[next].update(cx, |f, cx| f.select_all_text(cx));
            }
            TextFieldEvent::Changed => { f.error = None; cx.notify(); }
            _ => {}
        }
    }
}

pub(super) fn render_form(d: &Dialogs, f: &FormDialog, cx: &mut Context<Dialogs>) -> AnyElement {
    let weak = cx.weak_entity();
    let id = f.spec_id;
    let mut card = modal(f.title.clone(), px(f.width), cx).debug_selector(move || id.into());
    for (ri, row) in f.rows.iter().enumerate() {
        card = card.child(match row {
            LiveRow::Field { label, field, area, key } => {
                let k = *key;
                let ctl = if *area { field_box(field) } else { field_div(field) };
                dlg_row(label.clone(), ctl.debug_selector(move || format!("{id}-{k}")).into_any_element())
            }
            LiveRow::Choice { label, options, selected, key } => {
                let k = *key;
                let chips = div().flex().flex_wrap().gap(px(6.)).children(options.iter().enumerate().map(|(i, o)| {
                    chip(SharedString::from(format!("{id}-{k}-{i}")), o.clone(), i == *selected).debug_selector(move || format!("{id}-{k}-{i}"))
                        .on_click(listen(&weak, move |d, _, _, cx| d.set_form_pick(k, i, cx)))
                }));
                dlg_row(label.clone(), chips.into_any_element())
            }
            LiveRow::Check { label, on, key } => {
                let (k, on) = (*key, *on);
                div().child(checkbox(SharedString::from(format!("{id}-{k}")), on, label.clone(), listen(&weak, move |d, _, _, cx| d.set_form_pick(k, (!on) as usize, cx))).debug_selector(move || format!("{id}-{k}")))
            }
            LiveRow::List { label, items, selected, key } => {
                let k = *key;
                let list = div().id(("dlg-form-list", ri)).flex().flex_col().max_h(px(180.)).overflow_y_scroll().border_1().border_color(crate::fluent::divider()).rounded(px(4.))
                    .when(items.is_empty(), |d| d.child(div().p(px(8.)).text_size(px(12.)).text_color(crate::fluent::text_secondary()).child(tr("（空）", "(empty)"))))
                    .children(items.iter().enumerate().map(|(i, it)| {
                        let on = *selected == Some(i);
                        div().id(SharedString::from(format!("{id}-{k}-{i}"))).debug_selector(move || format!("{id}-{k}-{i}")).px(px(8.)).py(px(4.)).text_size(px(13.)).cursor_pointer()
                            .when(on, |d| d.bg(crate::fluent::accent_soft(pureoffice_opc::Family::Writer)))
                            .hover(|d| d.bg(crate::fluent::hover())).child(it.clone())
                            .on_click(listen(&weak, move |d, ev: &ClickEvent, window, cx| { d.set_form_pick(k, i, cx); if ev.click_count() == 2 { d.confirm_form(None, window, cx); } }))
                    }));
                div().flex().flex_col().gap(px(4.)).child(div().text_size(px(13.)).child(label.clone())).child(list)
            }
            LiveRow::Note(s) => div().text_size(px(12.)).text_color(crate::fluent::text_secondary()).child(s.clone()),
        });
    }
    card = card.child(error_line(d));
    let mut footer = crate::fd::footer().mx(px(-24.)).debug_selector(|| "dlg-footer".into());
    for (key, label) in &f.buttons {
        let key = *key;
        footer = footer.child(crate::fd::secondary(SharedString::from(format!("{id}-btn-{key}")), label.clone()).debug_selector(move || format!("{id}-btn-{key}")).on_click(cx.listener(move |d, _, window, cx| d.confirm_form(Some(key), window, cx))));
    }
    footer = footer
        .child(crate::fd::secondary("dlg-cancel", tr("取消", "Cancel")).debug_selector(|| "dlg-cancel".into()).on_click(cx.listener(|d, _, window, cx| d.cancel(window, cx))))
        .child(crate::fd::primary("dlg-ok", tr("确定", "OK"), pureoffice_opc::Family::Writer).debug_selector(|| "dlg-ok".into()).on_click(cx.listener(|d, _, window, cx| d.confirm_form(None, window, cx))));
    card.child(footer).into_any_element()
}
