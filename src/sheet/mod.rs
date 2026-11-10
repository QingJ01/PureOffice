//! 表格: the spreadsheet component. The grid draws only the visible cells
//! of IronCalc's model; one hidden [`TextField`] keeps keyboard focus the
//! whole time, so typing (IME included) starts editing the active cell the
//! way Excel and WPS do, while navigation keys are caught before it.
//!
//! compile-clean 2026-11-09 (task-28 UI: 自动筛选 / 填充柄 / 条件格式 / 选择性粘贴)

mod ribbon;

use crate::fluent;
use crate::input::{self as field, TextField, TextFieldEvent};
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use gpui::{prelude::FluentBuilder, *};
use pureoffice_opc::{Family, FileKind};
use pureoffice_sheet::{Clip, Edges, Workbook, calc, column_name};
use std::collections::HashMap;
use std::path::PathBuf;

const HEAD_H: f32 = 24.;
const ROW_HEAD_W: f32 = 46.;
const TABS_H: f32 = 30.;
const FORMULA_H: f32 = 30.;
/// cellIs 规则的条件 (→ `ValueOperator` in apply_cf) and the 自定义筛选's;
/// the last entry is the 公式 rule (op index 6).
const CF_OPS: [(&str, &str); 7] = [("大于", ">"), ("小于", "<"), ("等于", "="), ("介于", "between"), ("大于等于", ">="), ("小于等于", "<="), ("使用公式", "Use formula")];
const F_OPS: [(&str, &str); 10] = [("大于", ">"), ("小于", "<"), ("等于", "="), ("大于等于", ">="), ("小于等于", "<="), ("不等于", "≠"), ("前 N 项", "Top N"), ("后 N 项", "Bottom N"), ("前 N %", "Top N %"), ("后 N %", "Bottom N %")];
/// 突出显示 presets (fill, font; Excel's light fill / dark text sets).
const CF_PRESETS: [(&str, &str, Option<u32>, Option<u32>); 4] = [
    ("浅红填充色深红色文本", "Light red fill, dark red text", Some(0xFFC7CE), Some(0x9C0006)),
    ("黄填充色深黄色文本", "Yellow fill, dark yellow text", Some(0xFFEB9C), Some(0x9C6500)),
    ("绿填充色深绿色文本", "Green fill, dark green text", Some(0xC6EFCE), Some(0x006100)),
    ("红色文本", "Red text only", None, Some(0x9C0006)),
];
/// IronCalc's default sizes in px (`constants.rs`, not re-exported).
const DEF_ROW_H: f64 = 25.;
const DEF_COL_W: f64 = 90.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// The cell is selected; typing replaces it.
    Ready,
    /// Typing into the cell: arrows commit and move.
    Enter,
    /// F2 / double-click: arrows move the caret.
    Edit,
}

pub struct SheetView {
    pub wb: Workbook,
    pub field: Entity<TextField>,
    pub mode: Mode,
    pub path: Option<PathBuf>,
    pub title: String,
    pub dirty: bool,
    pub ribbon: crate::ribbon::RibbonState,
    pub zoom: f32,
    dragging: bool,
    anchor: (i32, i32),
    clip: Option<(Clip, bool)>,
    wheel: (f32, f32),
    /// The grid's visible size, from the last frame.
    grid_size: (f32, f32),
    /// A message for the status line (import notes, errors).
    pub note: Option<SharedString>,
    /// 查找和替换 bar: (find, replace with).
    find: Option<(Entity<TextField>, Entity<TextField>)>,
    /// The last color a 字体颜色 / 填充颜色 face applies.
    pub font_color: u32,
    pub fill_color: u32,
    /// The open 自动筛选 dropdown: the column it belongs to.
    filter_menu: Option<i32>,
    /// Fill-handle drag in progress: the cell under the pointer.
    filling: Option<(i32, i32)>,
    /// The open 条件格式 / 自定义筛选 dialog (fields created on open).
    dlg: Option<Dlg>,
    _subs: Vec<Subscription>,
}

/// A modal dialog over the grid; its TextFields hold the rule's operands.
pub enum Dlg {
    /// cellIs 规则: (条件, 值1, 值2(between only), preset index).
    CellIs(usize, Entity<TextField>, Entity<TextField>, usize),
    /// 自定义筛选 for column i32: (op index, value field).
    Filter(i32, usize, Entity<TextField>),
    /// 页面设置 for the active sheet.
    PageSetup(PageSetupDlg),
}

/// 页面设置 dialog state: sel indices + the text fields (cm values).
pub struct PageSetupDlg {
    orient: usize,
    paper: usize,
    scale_mode: usize,
    scale: Entity<TextField>,
    fit_w: Entity<TextField>,
    fit_h: Entity<TextField>,
    m_top: Entity<TextField>,
    m_bottom: Entity<TextField>,
    m_left: Entity<TextField>,
    m_right: Entity<TextField>,
    m_head: Entity<TextField>,
    m_foot: Entity<TextField>,
    opts: usize, // bit0 grid, bit1 headings, bit2 hCenter, bit3 vCenter
}

const PAPERS: &[(&str, &str, i32)] = &[("A4", "A4", 9), ("A3", "A3", 8), ("Letter", "Letter", 1), ("Legal", "Legal", 5), ("B5", "B5", 13)];
const PS_OPT: &[(&str, &str)] = &[("打印网格线", "Print gridlines"), ("打印行号列号", "Print headings"), ("水平居中", "Horiz. centered"), ("垂直居中", "Vert. centered")];

fn fmt_cm(inch: f64) -> String {
    let cm = inch * 2.54;
    if (cm * 100.).round().fract() < 1e-6 { format!("{}", (cm * 100.).round() / 100.) } else { format!("{cm:.2}") }
}

/// Icon-set CF decorations as text glyphs (no extra svg assets needed).
fn cf_icon_glyph(i: &calc::cf_types::Icon) -> &'static str {
    use calc::cf_types::Icon as I;
    match i {
        I::ArrowUp => "↑", I::ArrowRight => "→", I::ArrowDown => "↓",
        I::ArrowAngleUp => "↗", I::ArrowAngleDown => "↘",
        I::Circle => "●", I::TriangleUp | I::TriangleUpFilled => "▲",
        I::TriangleDown | I::TriangleDownFilled => "▼",
        I::FlatRectangle => "■", I::Rhombus => "◆", I::Flag => "⚑",
        I::Check => "✓", I::Cross => "✗", I::Exclamation => "!",
        I::Star => "★", I::Heart => "♥", I::ThumbsUp => "👍", I::ThumbsDown => "👎",
    }
}

/// One select-chip in the 页面设置 dialog.
fn ps_chip(i: usize, cur: usize, zh: &'static str, en: &'static str, accent: Hsla, f: impl Fn(&mut PageSetupDlg) + 'static, cx: &mut Context<SheetView>) -> AnyElement {
    div().id(("ps", i)).h(px(24.)).px(px(8.)).flex().items_center().rounded(px(4.)).border_1().border_color(if i == cur { accent } else { fluent::stroke() }).text_size(px(12.)).text_color(if i == cur { accent } else { fluent::text() }).cursor_pointer().on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::PageSetup(d)) = &mut v.dlg { f(d) } cx.notify(); })).child(crate::settings::tr(zh, en)).into_any_element()
}

impl SheetView {
    fn build(wb: Workbook, path: Option<PathBuf>, title: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut f = TextField::new("", cx);
            f.tab_events = true;
            f.size = 13.;
            f
        });
        let subs = vec![cx.subscribe_in(&field, window, |this, _f, ev: &TextFieldEvent, window, cx| this.on_field(*ev, window, cx))];
        let mut v = SheetView { wb, field, mode: Mode::Ready, path, title, dirty: false, ribbon: Default::default(), zoom: 1., dragging: false, anchor: (1, 1), clip: None, wheel: (0., 0.), grid_size: (800., 600.), note: None, find: None, font_color: 0xC00000, fill_color: 0xFFFF00, filter_menu: None, filling: None, dlg: None, _subs: subs };
        let (_, r, c) = v.wb.model.get_selected_cell();
        v.anchor = (r, c);
        v
    }

    pub fn sheet(&self) -> u32 {
        self.wb.model.get_selected_sheet()
    }

    pub fn cursor(&self) -> (i32, i32) {
        let (_, r, c) = self.wb.model.get_selected_cell();
        (r, c)
    }

    pub fn changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.emit(DocViewEvent::Changed);
        cx.notify();
    }

    fn select(&mut self, anchor: (i32, i32), cursor: (i32, i32), cx: &mut Context<Self>) {
        self.select2(anchor, cursor, false, cx)
    }

    /// `stay` keeps the viewport on the anchor side — column/row header
    /// picks span to the sheet edge, whose far end would scroll it away.
    fn select2(&mut self, anchor: (i32, i32), cursor: (i32, i32), stay: bool, cx: &mut Context<Self>) {
        self.anchor = anchor;
        self.wb.select(anchor, cursor);
        // IronCalc's selection keeps the anchor as active cell; ours too.
        self.scroll_into_view(if stay { anchor } else { cursor });
        cx.notify();
    }

    fn scroll_into_view(&mut self, (r, c): (i32, i32)) {
        let v = self.wb.model.get_selected_view();
        let (rows, cols) = self.visible_counts();
        let mut top = v.top_row;
        let mut left = v.left_column;
        if r < top {
            top = r;
        } else if r >= top + rows - 1 {
            top = (r - rows + 2).max(1);
        }
        if c < left {
            left = c;
        } else if c >= left + cols - 1 {
            left = (c - cols + 2).max(1);
        }
        if (top, left) != (v.top_row, v.left_column) {
            let _ = self.wb.model.set_top_left_visible_cell(top, left);
        }
    }

    /// Rough visible rows / columns (default sizes), for scrolling.
    fn visible_counts(&self) -> (i32, i32) {
        let (w, h) = self.grid_size;
        (((h / (DEF_ROW_H as f32 * self.zoom)) as i32).max(3), ((w / (DEF_COL_W as f32 * self.zoom)) as i32).max(2))
    }

    // ---- editing ----

    fn begin_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (r, c) = self.cursor();
        let text = self.wb.model.get_cell_content(self.sheet(), r, c).unwrap_or_default();
        self.field.update(cx, |f, cx| f.set_text(&text, cx));
        self.mode = Mode::Edit;
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if self.mode == Mode::Ready {
            return;
        }
        let text = self.field.read(cx).text.clone();
        let (r, c) = self.cursor();
        let sheet = self.sheet();
        let before = self.wb.model.get_cell_content(sheet, r, c).unwrap_or_default();
        if text != before {
            let _ = self.wb.model.set_user_input(sheet, r, c, &text);
            self.wb.model.evaluate();
            self.changed(cx);
        }
        self.cancel(cx);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::Ready;
        self.field.update(cx, |f, cx| f.set_text("", cx));
        cx.notify();
    }

    fn on_field(&mut self, ev: TextFieldEvent, _window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TextFieldEvent::Changed if self.mode == Mode::Ready => {
                if !self.field.read(cx).text.is_empty() {
                    self.mode = Mode::Enter;
                    cx.notify();
                }
            }
            TextFieldEvent::Changed => cx.notify(),
            TextFieldEvent::Submit => {
                self.commit(cx);
                self.step(1, 0, cx);
            }
            TextFieldEvent::ShiftSubmit => {
                self.commit(cx);
                self.step(-1, 0, cx);
            }
            TextFieldEvent::Tab => {
                self.commit(cx);
                self.step(0, 1, cx);
            }
            TextFieldEvent::ShiftTab => {
                self.commit(cx);
                self.step(0, -1, cx);
            }
            TextFieldEvent::Cancel => self.cancel(cx),
            TextFieldEvent::BackspaceEmpty if self.mode == Mode::Ready => self.clear_contents(cx),
            _ => {}
        }
    }

    pub fn step(&mut self, dr: i32, dc: i32, cx: &mut Context<Self>) {
        let (r, c) = self.cursor();
        let n = ((r + dr).max(1), (c + dc).max(1));
        self.select(n, n, cx);
    }

    fn extend(&mut self, dr: i32, dc: i32, cx: &mut Context<Self>) {
        let (r1, c1, r2, c2) = self.wb.selection();
        let a = self.anchor;
        // The moving corner is the one opposite the anchor.
        let far = (if a.0 == r1 { r2 } else { r1 }, if a.1 == c1 { c2 } else { c1 });
        let to = ((far.0 + dr).max(1), (far.1 + dc).max(1));
        self.anchor = a;
        self.wb.select(a, to);
        self.scroll_into_view(to);
        cx.notify();
    }

    /// Keys the grid handles itself before the hidden field sees them.
    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        let cmd = m.platform || (cfg!(not(target_os = "macos")) && m.control);
        let arrow = match k.key.as_str() {
            "up" => Some((-1, 0)),
            "down" => Some((1, 0)),
            "left" => Some((0, -1)),
            "right" => Some((0, 1)),
            _ => None,
        };
        // Keys typed into the 查找 bar are its own.
        if !self.field.focus_handle(cx).is_focused(window) {
            return;
        }
        let handled = match self.mode {
            Mode::Edit => false,
            Mode::Enter => match arrow {
                Some((dr, dc)) if !cmd && !m.shift => {
                    self.commit(cx);
                    self.step(dr, dc, cx);
                    true
                }
                _ => false,
            },
            Mode::Ready => match (k.key.as_str(), cmd, m.shift) {
                (_, false, false) if arrow.is_some() => {
                    let (dr, dc) = arrow.unwrap();
                    self.step(dr, dc, cx);
                    true
                }
                (_, false, true) if arrow.is_some() => {
                    let (dr, dc) = arrow.unwrap();
                    self.extend(dr, dc, cx);
                    true
                }
                (_, true, _) if arrow.is_some() => {
                    use calc::worksheet::NavigationDirection::*;
                    let d = match k.key.as_str() { "up" => Up, "down" => Down, "left" => Left, _ => Right };
                    let _ = self.wb.model.on_navigate_to_edge_in_direction(d);
                    let (_, r, c) = self.wb.model.get_selected_cell();
                    self.select((r, c), (r, c), cx);
                    true
                }
                ("enter", false, s) => {
                    self.step(if s { -1 } else { 1 }, 0, cx);
                    true
                }
                ("tab", false, s) => {
                    self.step(0, if s { -1 } else { 1 }, cx);
                    true
                }
                ("delete", false, _) | ("backspace", false, _) => {
                    self.clear_contents(cx);
                    true
                }
                ("f2", _, _) => {
                    self.begin_edit(window, cx);
                    true
                }
                ("pagedown", _, _) | ("pageup", _, _) => {
                    let (rows, _) = self.visible_counts();
                    self.step(if k.key == "pagedown" { rows - 1 } else { 1 - rows }, 0, cx);
                    true
                }
                ("c", true, false) => { self.copy(false, cx); true }
                ("x", true, false) => { self.copy(true, cx); true }
                ("v", true, false) => { self.paste(cx); true }
                ("z", true, false) => { self.undo(cx); true }
                ("z", true, true) | ("y", true, false) => { self.redo(cx); true }
                ("a", true, false) => {
                    let (r, c) = self.wb.used(self.sheet());
                    self.select((1, 1), (r.max(1), c.max(1)), cx);
                    true
                }
                ("b", true, false) => { self.toggle_style("font.b", |s| s.font.b, cx); true }
                ("i", true, false) => { self.toggle_style("font.i", |s| s.font.i, cx); true }
                ("u", true, false) => { self.toggle_style("font.u", |s| s.font.u, cx); true }
                _ => false,
            },
        };
        if handled {
            cx.stop_propagation();
        }
    }

    /// An arrow from the field's bindings: moves the grid unless the cell
    /// is in 编辑 mode (then the caret moves).
    fn grid_arrow(&mut self, dr: i32, dc: i32, extend: bool, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Edit => return,
            Mode::Enter if extend => return,
            Mode::Enter => self.commit(cx),
            Mode::Ready => {}
        }
        if extend { self.extend(dr, dc, cx) } else { self.step(dr, dc, cx) }
        cx.stop_propagation();
    }

    /// Run `f` for a field-bound key while only a cell is selected.
    fn ready(&mut self, window: &Window, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, &mut Context<Self>)) {
        if self.mode == Mode::Ready && self.field.focus_handle(cx).is_focused(window) {
            f(self, cx);
            cx.stop_propagation();
        }
    }

    // ---- commands ----

    pub fn clear_contents(&mut self, cx: &mut Context<Self>) {
        let a = self.wb.area();
        if self.wb.model.range_clear_contents(&a).is_ok() {
            self.changed(cx);
        }
    }

    pub fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        if let Some(c) = self.wb.copy() {
            crate::clipboard::write_text(c.csv.clone(), cx);
            self.clip = Some((c, cut));
        }
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = crate::clipboard::read_text(cx) else { return };
        let (clip, cut) = match &self.clip {
            Some((c, cut)) => (Some(c.clone()), *cut),
            None => (None, false),
        };
        match self.wb.paste(clip.as_ref(), &text, cut) {
            Ok(()) => {
                if cut {
                    self.clip = None;
                }
                self.wb.model.evaluate();
                self.changed(cx);
            }
            Err(e) => self.note = Some(e.into()),
        }
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if self.wb.model.undo().is_ok() {
            self.changed(cx);
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        if self.wb.model.redo().is_ok() {
            self.changed(cx);
        }
    }

    pub fn active_style(&self) -> calc::types::Style {
        let (r, c) = self.cursor();
        self.wb.model.get_cell_style(self.sheet(), r, c).unwrap_or_default()
    }

    pub fn set_style(&mut self, path: &str, value: &str, cx: &mut Context<Self>) {
        let a = self.wb.area();
        match self.wb.model.update_range_style(&a, path, value) {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    pub fn toggle_style(&mut self, path: &str, get: fn(&calc::types::Style) -> bool, cx: &mut Context<Self>) {
        let on = get(&self.active_style());
        self.set_style(path, if on { "false" } else { "true" }, cx);
    }

    pub fn border(&mut self, edges: Edges, style: &str, cx: &mut Context<Self>) {
        match self.wb.border(edges, style, "#000000") {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    pub fn set_font_name(&mut self, name: &str, cx: &mut Context<Self>) {
        let keep = (self.anchor, self.cursor(), self.wb.selection());
        match self.wb.set_font_name(name) {
            Ok(()) => {
                // Pasting styles reselects; put the user's selection back.
                let (_, _, (r1, c1, r2, c2)) = keep;
                self.wb.select((r1, c1), (r2, c2));
                self.anchor = keep.0;
                self.changed(cx)
            }
            Err(e) => self.note = Some(e.into()),
        }
    }

    pub fn set_color(&mut self, fill: bool, c: Option<u32>, cx: &mut Context<Self>) {
        if let Some(c) = c {
            if fill { self.fill_color = c } else { self.font_color = c }
        }
        let v = c.map(|c| format!("#{c:06X}")).unwrap_or_default();
        self.set_style(if fill { "fill.color" } else { "font.color" }, &v, cx);
    }

    pub fn active_font(&self) -> String {
        let n = self.active_style().font.name;
        if n.is_empty() { "等线".into() } else { n }
    }

    pub fn filter(&mut self, cx: &mut Context<Self>) {
        match self.wb.filter_by_active() {
            Ok(n) => {
                self.note = Some(format!("{} {n} {}", crate::settings::tr("已隐藏", "Hid"), crate::settings::tr("行", "rows")).into());
                self.changed(cx)
            }
            Err(e) => self.note = Some(e.into()),
        }
    }

    pub fn clear_filter(&mut self, cx: &mut Context<Self>) {
        if self.wb.clear_filter().is_ok() {
            self.changed(cx);
        }
    }

    /// 筛选 toggle: add an autoFilter around the cursor's table, or remove
    /// the one the cursor is in.
    pub fn toggle_filter(&mut self, cx: &mut Context<Self>) {
        match self.wb.toggle_filter() {
            Ok(_) => self.changed(cx),
            Err(e) => {
                self.note = Some(e.into());
                cx.notify();
            }
        }
    }

    /// Apply a value checklist to `col` (`None` = show all again).
    pub fn filter_values(&mut self, col: i32, keep: Option<std::collections::HashSet<String>>, cx: &mut Context<Self>) {
        if self.wb.filter_values(col, keep).is_ok() {
            self.changed(cx);
        }
    }

    /// The distinct values a filter column lists in its dropdown.
    pub fn filter_options(&self, col: i32) -> (Vec<String>, Option<std::collections::HashSet<String>>) {
        let cur = self.wb.auto_filter(self.sheet()).and_then(|f| match f.on(col) {
            Some(pureoffice_sheet::FilterCol::Values { values, .. }) => Some(values.clone()),
            _ => None,
        });
        (self.wb.filter_column_values(col), cur)
    }

    /// Toggle one value in `col`'s checklist (`None` when every value shows).
    pub fn toggle_filter_value(&mut self, col: i32, val: String, cx: &mut Context<Self>) {
        let (vals, cur) = self.filter_options(col);
        let mut keep = cur.unwrap_or_else(|| vals.iter().cloned().collect());
        if !keep.remove(&val) {
            keep.insert(val);
        }
        let all = vals.iter().all(|v| keep.contains(v));
        self.filter_values(col, if all { None } else { Some(keep) }, cx);
    }

    /// Sort the filter's table by `col` (dropdown rows call this).
    pub fn filter_sort(&mut self, col: i32, desc: bool, cx: &mut Context<Self>) {
        match self.wb.sort_filter_col(col, desc) {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    /// One of the dynamic filters (`None` clears the column's rule).
    pub fn filter_dynamic(&mut self, col: i32, kind: Option<&str>, cx: &mut Context<Self>) {
        match self.wb.filter_dynamic(col, kind) {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    /// A color filter on `col`: (by_fill, "#RRGGBB"); `None` clears.
    pub fn filter_color(&mut self, col: i32, cond: Option<(bool, String)>, cx: &mut Context<Self>) {
        match self.wb.filter_color(col, cond) {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    /// 选择性粘贴: `rows` is `&Clip::text` (formulas) or `&Clip::vals`
    /// (values); `formats` writes only the styles.
    pub fn paste_part(&mut self, values: bool, formulas: bool, formats: bool, cx: &mut Context<Self>) {
        let Some((clip, _)) = &self.clip else { return };
        let clip = clip.clone();
        let rows = if values { Some(&clip.vals) } else if formulas { Some(&clip.text) } else { None };
        match self.wb.paste_part(&clip, rows, formats) {
            Ok(()) => {
                self.wb.model.evaluate();
                self.changed(cx)
            }
            Err(e) => self.note = Some(e.into()),
        }
    }

    /// 条件格式: add a rule over the selection and re-evaluate.
    pub fn cf_add(&mut self, rule: calc::cf_types::CfRuleInput, cx: &mut Context<Self>) {
        match self.wb.cf_add(rule) {
            Ok(()) => {
                self.wb.model.evaluate();
                self.changed(cx)
            }
            Err(e) => self.note = Some(e.into()),
        }
    }

    /// 清除规则: every rule touching the selection; returns how many.
    pub fn cf_clear(&mut self, cx: &mut Context<Self>) {
        let n = self.wb.cf_clear();
        if n > 0 {
            self.note = Some(format!("{} {n} {}", crate::settings::tr("已清除", "Cleared"), crate::settings::tr("条规则", "rules")).into());
            self.changed(cx)
        } else {
            self.note = Some(crate::settings::tr("没有条件格式规则", "No conditional formatting").into());
            cx.notify();
        }
    }

    /// Open the cellIs dialog with `op` (0..5) and `preset` (0..3).
    pub fn open_cf(&mut self, op: usize, preset: usize, window: &mut Window, cx: &mut Context<Self>) {
        let f1 = cx.new(|cx| TextField::new(crate::settings::tr("值", "Value"), cx));
        let f2 = cx.new(|cx| TextField::new(crate::settings::tr("到", "and"), cx));
        let sub = cx.subscribe_in(&f1, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
            TextFieldEvent::Submit => v.apply_cf(window, cx),
            TextFieldEvent::Cancel => v.close_dlg(window, cx),
            _ => {}
        });
        let sub2 = cx.subscribe_in(&f2, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
            TextFieldEvent::Submit => v.apply_cf(window, cx),
            TextFieldEvent::Cancel => v.close_dlg(window, cx),
            _ => {}
        });
        self._subs.extend([sub, sub2]);
        self.dlg = Some(Dlg::CellIs(op, f1.clone(), f2, preset));
        window.focus(&f1.focus_handle(cx));
        cx.notify();
    }

    /// Open the 自定义筛选 dialog for `col`.
    pub fn open_custom_filter(&mut self, col: i32, window: &mut Window, cx: &mut Context<Self>) {
        let f = cx.new(|cx| TextField::new(crate::settings::tr("值", "Value"), cx));
        let sub = cx.subscribe_in(&f, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
            TextFieldEvent::Submit => v.apply_custom_filter(window, cx),
            TextFieldEvent::Cancel => v.close_dlg(window, cx),
            _ => {}
        });
        self._subs.push(sub);
        self.dlg = Some(Dlg::Filter(col, 0, f.clone()));
        window.focus(&f.focus_handle(cx));
        cx.notify();
    }

    fn close_dlg(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dlg = None;
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    /// Open 页面设置 for the active sheet, seeded from `wb.page_setup`.
    pub fn open_page_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ps = self.wb.page_setup(self.sheet());
        let mk = |v: &mut Self, s: String, ph: &'static str, cx: &mut Context<Self>| {
            let f = cx.new(|cx| {
                let mut f = TextField::new(ph, cx);
                f.set_text(&s, cx);
                f
            });
            let sub = cx.subscribe_in(&f, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.apply_page_setup(window, cx),
                TextFieldEvent::Cancel => v.close_dlg(window, cx),
                _ => {}
            });
            v._subs.push(sub);
            f
        };
        let cm = |x| fmt_cm(x);
        let opts = (ps.grid as usize) | (ps.headings as usize) << 1 | (ps.h_center as usize) << 2 | (ps.v_center as usize) << 3;
        let d = PageSetupDlg {
            orient: ps.landscape as usize,
            paper: PAPERS.iter().position(|p| p.2 == ps.paper).unwrap_or(0),
            scale_mode: ps.fit as usize,
            scale: mk(self, ps.scale.to_string(), "100", cx),
            fit_w: mk(self, ps.fit_w.to_string(), "1", cx),
            fit_h: mk(self, ps.fit_h.to_string(), "1", cx),
            m_top: mk(self, cm(ps.margins[2]), "上 / Top", cx),
            m_bottom: mk(self, cm(ps.margins[3]), "下 / Bottom", cx),
            m_left: mk(self, cm(ps.margins[0]), "左 / Left", cx),
            m_right: mk(self, cm(ps.margins[1]), "右 / Right", cx),
            m_head: mk(self, cm(ps.margins[4]), "页眉 / Header", cx),
            m_foot: mk(self, cm(ps.margins[5]), "页脚 / Footer", cx),
            opts,
        };
        self.dlg = Some(Dlg::PageSetup(d));
        if let Some(Dlg::PageSetup(d)) = &self.dlg {
            window.focus(&d.scale.focus_handle(cx));
        }
        cx.notify();
    }

    /// Commit 页面设置: cm → inches, mark the sheet's print block dirty.
    fn apply_page_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::PageSetup(d)) = &self.dlg else { return };
        let num = |f: &Entity<TextField>, dflt: f64| f.read(cx).text.trim().parse::<f64>().unwrap_or(dflt);
        let mut ps = self.wb.page_setup(self.sheet());
        ps.landscape = d.orient == 1;
        ps.paper = PAPERS.get(d.paper).map(|p| p.2).unwrap_or(9);
        ps.fit = d.scale_mode == 1;
        ps.scale = num(&d.scale, 100.).round() as i32;
        ps.fit_w = num(&d.fit_w, 1.).round().max(0.) as i32;
        ps.fit_h = num(&d.fit_h, 1.).round().max(0.) as i32;
        let cm = |f: &Entity<TextField>, dflt: f64| (num(f, dflt * 2.54) / 2.54).clamp(0., 49.);
        ps.margins = [cm(&d.m_left, 0.7), cm(&d.m_right, 0.7), cm(&d.m_top, 0.75), cm(&d.m_bottom, 0.75), cm(&d.m_head, 0.3), cm(&d.m_foot, 0.3)];
        ps.grid = d.opts & 1 != 0;
        ps.headings = d.opts & 2 != 0;
        ps.h_center = d.opts & 4 != 0;
        ps.v_center = d.opts & 8 != 0;
        self.wb.set_page_setup(self.sheet(), ps);
        self.close_dlg(window, cx);
        self.changed(cx);
    }

    /// Commit the cellIs dialog into a CF rule on the selection.
    fn apply_cf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::CellIs(op, f1, f2, preset)) = &self.dlg else { return };
        let (op, v1, v2, preset) = (*op, f1.read(cx).text.clone(), f2.read(cx).text.clone(), *preset);
        use calc::cf_types::ValueOperator as O;
        let p = CF_PRESETS[preset];
        let format = pureoffice_sheet::fill_style(p.2.map(|c| format!("#{c:06X}")).as_deref(), p.3.map(|f| format!("#{f:06X}")).as_deref());
        let rule = if op == 6 {
            // 使用公式: the expression is evaluated per cell relative to the
            // sqref anchor; a leading '=' the user typed is stripped.
            calc::cf_types::CfRuleInput::Formula { formula: v1.trim().trim_start_matches('=').to_string(), format, stop_if_true: false }
        } else {
            let (operator, formula2) = match op {
                0 => (O::GreaterThan, None),
                1 => (O::LessThan, None),
                2 => (O::Equal, None),
                3 => (O::Between, Some(v2)),
                4 => (O::GreaterThanOrEqual, None),
                _ => (O::LessThanOrEqual, None),
            };
            calc::cf_types::CfRuleInput::CellIs { operator, formula: v1, formula2, format, stop_if_true: false }
        };
        if let Err(e) = self.wb.cf_add(rule) {
            self.note = Some(e.into());
        }
        self.wb.model.evaluate();
        self.close_dlg(window, cx);
        self.changed(cx);
    }

    /// Commit the 自定义筛选 dialog.
    fn apply_custom_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Filter(col, op, f)) = &self.dlg else { return };
        let (col, op, val) = (*col, *op, f.read(cx).text.clone());
        use pureoffice_sheet::Cmp;
        let res = if op < 6 {
            let c = [Cmp::Gt, Cmp::Lt, Cmp::Eq, Cmp::Ge, Cmp::Le, Cmp::Ne][op];
            self.wb.filter_custom(col, Some((c, val)))
        } else {
            self.wb.filter_top10(col, Some((val.trim().parse().unwrap_or(10.), op % 2 == 0, op >= 8)))
        };
        if let Err(e) = res {
            self.note = Some(e.into());
        }
        self.close_dlg(window, cx);
        self.changed(cx);
    }

    pub fn hide(&mut self, rows: bool, hidden: bool, cx: &mut Context<Self>) {
        let (r1, c1, r2, c2) = self.wb.selection();
        let sheet = self.sheet();
        let res = if rows { self.wb.model.set_rows_hidden(sheet, r1, r2.min(r1 + 100_000), hidden) } else { self.wb.model.set_columns_hidden(sheet, c1, c2, hidden) };
        if res.is_ok() {
            self.changed(cx);
        }
    }

    /// Open (or focus) the 查找和替换 bar.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(cx);
        if self.find.is_none() {
            let f = cx.new(|cx| TextField::new(crate::settings::tr("查找内容", "Find"), cx));
            let r = cx.new(|cx| TextField::new(crate::settings::tr("替换为", "Replace with"), cx));
            let sub = cx.subscribe_in(&f, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.find_next(cx),
                TextFieldEvent::Cancel => v.close_find(window, cx),
                _ => {}
            });
            let sub2 = cx.subscribe_in(&r, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.replace_all(cx),
                TextFieldEvent::Cancel => v.close_find(window, cx),
                _ => {}
            });
            self._subs.extend([sub, sub2]);
            self.find = Some((f, r));
        }
        if let Some((f, _)) = &self.find {
            window.focus(&f.focus_handle(cx));
        }
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    fn find_next(&mut self, cx: &mut Context<Self>) {
        let Some((f, _)) = &self.find else { return };
        let needle = f.read(cx).text.clone();
        match self.wb.find(&needle) {
            Some(cell) => {
                self.note = None;
                self.select(cell, cell, cx)
            }
            None => {
                self.note = Some(crate::settings::tr("找不到匹配的内容", "No matches").into());
                cx.notify()
            }
        }
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some((f, r)) = &self.find else { return };
        let (needle, with) = (f.read(cx).text.clone(), r.read(cx).text.clone());
        let n = self.wb.replace_all(&needle, &with);
        self.note = Some(format!("{} {n} {}", crate::settings::tr("已替换", "Replaced"), crate::settings::tr("处", "cells")).into());
        if n > 0 { self.changed(cx) } else { cx.notify() }
    }

    pub fn clear_format(&mut self, cx: &mut Context<Self>) {
        let a = self.wb.area();
        if self.wb.model.range_clear_formatting(&a).is_ok() {
            self.changed(cx);
        }
    }

    /// 合并居中 toggle: any merge intersecting the selection splits; a bare
    /// multi-cell selection merges centred (and a single cell splits the
    /// merge it's inside).
    pub fn merge_center(&mut self, cx: &mut Context<Self>) {
        let a = self.wb.area();
        let (r1, c1, r2, c2) = self.wb.selection();
        let sheet = self.sheet();
        let overlap = self.wb.model.get_merged_cells(sheet).unwrap_or_default().iter().any(|m| {
            m.row <= r2 && m.last_row() >= r1 && m.column <= c2 && m.last_column() >= c1
        });
        let res = if a.width == 1 && a.height == 1 || overlap {
            self.wb.model.unmerge_cells(&a)
        } else {
            self.wb.model.merge_cells_center(&a)
        };
        match res {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    pub fn insert_rows(&mut self, cx: &mut Context<Self>) {
        let (r1, _, r2, _) = self.wb.selection();
        if self.wb.model.insert_rows(self.sheet(), r1, r2 - r1 + 1).is_ok() {
            self.changed(cx);
        }
    }

    pub fn insert_cols(&mut self, cx: &mut Context<Self>) {
        let (_, c1, _, c2) = self.wb.selection();
        if self.wb.model.insert_columns(self.sheet(), c1, c2 - c1 + 1).is_ok() {
            self.changed(cx);
        }
    }

    pub fn delete_rows(&mut self, cx: &mut Context<Self>) {
        let (r1, _, r2, _) = self.wb.selection();
        if self.wb.model.delete_rows(self.sheet(), r1, r2 - r1 + 1).is_ok() {
            self.changed(cx);
        }
    }

    pub fn delete_cols(&mut self, cx: &mut Context<Self>) {
        let (_, c1, _, c2) = self.wb.selection();
        if self.wb.model.delete_columns(self.sheet(), c1, c2 - c1 + 1).is_ok() {
            self.changed(cx);
        }
    }

    /// 自动求和 and the other quick functions: under a vertical selection,
    /// or over the run of numbers above a single cell.
    pub fn quick_function(&mut self, f: &str, cx: &mut Context<Self>) {
        let sheet = self.sheet();
        let (r1, c1, r2, c2) = self.wb.selection();
        let is_num = |w: &Workbook, r: i32, c: i32| matches!(w.model.get_model().get_cell_value_by_index(sheet, r, c), Ok(calc::cell::CellValue::Number(_)));
        let (target, range) = if r1 == r2 && c1 == c2 {
            let mut top = r1;
            while top > 1 && is_num(&self.wb, top - 1, c1) {
                top -= 1;
            }
            if top == r1 {
                // Nothing above: fall back to the run on the left.
                let mut left = c1;
                while left > 1 && is_num(&self.wb, r1, left - 1) {
                    left -= 1;
                }
                ((r1, c1), (left != c1).then(|| format!("{}{}:{}{}", column_name(left), r1, column_name(c1 - 1), r1)))
            } else {
                ((r1, c1), Some(format!("{0}{1}:{0}{2}", column_name(c1), top, r1 - 1)))
            }
        } else {
            ((r2 + 1, c1), Some(format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2)))
        };
        let formula = format!("={f}({})", range.unwrap_or_default());
        let _ = self.wb.model.set_user_input(sheet, target.0, target.1, &formula);
        self.wb.model.evaluate();
        self.select(target, target, cx);
        self.changed(cx);
    }

    /// 升序 / 降序 on the selected rows, keyed by the active cell's column.
    pub fn sort(&mut self, desc: bool, cx: &mut Context<Self>) {
        let sheet = self.sheet();
        let (r1, c1, r2, c2) = self.wb.selection();
        let (ur, uc) = self.wb.used(sheet);
        let key = self.cursor().1.clamp(c1, c2);
        if self.wb.sort_rows(sheet, r1, r2.min(ur), c1, c2.min(uc), key, desc, false).is_ok() {
            self.changed(cx);
        }
    }

    pub fn freeze(&mut self, rows: i32, cols: i32, cx: &mut Context<Self>) {
        let s = self.sheet();
        let _ = self.wb.model.set_frozen_rows_count(s, rows);
        let _ = self.wb.model.set_frozen_columns_count(s, cols);
        self.changed(cx);
    }

    pub fn toggle_grid(&mut self, cx: &mut Context<Self>) {
        let s = self.sheet();
        let on = self.wb.model.get_show_grid_lines(s).unwrap_or(true);
        let _ = self.wb.model.set_show_grid_lines(s, !on);
        self.changed(cx);
    }

    pub fn set_zoom(&mut self, z: f32, cx: &mut Context<Self>) {
        self.zoom = z.clamp(0.5, 3.);
        cx.notify();
    }

    pub fn add_sheet(&mut self, cx: &mut Context<Self>) {
        if self.wb.model.new_sheet().is_ok() {
            let n = self.wb.sheet_names().len() as u32;
            let _ = self.wb.model.set_selected_sheet(n - 1);
            self.changed(cx);
        }
    }

    pub fn delete_sheet(&mut self, cx: &mut Context<Self>) {
        if self.wb.sheet_names().len() > 1 && self.wb.model.delete_sheet(self.sheet()).is_ok() {
            self.changed(cx);
        }
    }

    /// The dropdown under a filter arrow at grid position (x, y).
    fn filter_menu_el(&mut self, col: i32, x: f32, y: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let accent = fluent::accent(Family::Sheet);
        let vp = window.viewport_size();
        let (vals, cur) = self.filter_options(col);
        let active = self.wb.auto_filter(self.sheet()).is_some_and(|f| f.filters_column(col));
        let group: SharedString = "fl".into();
        let close = |v: &mut Self, cx: &mut Context<Self>| {
            v.filter_menu = None;
            cx.notify();
        };
        let backdrop = deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.))).child(
            div().id("fl-backdrop").occlude().w(vp.width).h(vp.height).on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| close(v, cx))),
        ))
        .with_priority(1);
        let menu_row = |id: &'static str, label: &'static str| -> Stateful<Div> { crate::ui::menu_row(id, group.clone()).child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).child(label)) };
        let mut rows: Vec<AnyElement> = vec![
            menu_row("fl-asc", crate::settings::tr("升序", "Sort A to Z")).on_click(cx.listener(move |v, _, _, cx| { v.filter_menu = None; v.filter_sort(col, false, cx); })).into_any_element(),
            menu_row("fl-desc", crate::settings::tr("降序", "Sort Z to A")).on_click(cx.listener(move |v, _, _, cx| { v.filter_menu = None; v.filter_sort(col, true, cx); })).into_any_element(),
            menu_row("fl-custom", crate::settings::tr("自定义筛选…", "Custom Filter…")).on_click(cx.listener(move |v, _, w, cx| { v.filter_menu = None; v.open_custom_filter(col, w, cx); })).into_any_element(),
        ];
        // Dynamic filters: numeric averages and date windows (Excel's
        // 数字筛选/日期筛选 entries); each is one menu row, not a submenu.
        const DYN: [(&str, &str, &str); 6] = [
            ("aboveAverage", "高于平均值", "Above Average"),
            ("belowAverage", "低于平均值", "Below Average"),
            ("today", "今天", "Today"),
            ("yesterday", "昨天", "Yesterday"),
            ("thisWeek", "本周", "This Week"),
            ("thisMonth", "本月", "This Month"),
        ];
        for (i, &(kind, zh, en)) in DYN.iter().enumerate() {
            rows.push(crate::ui::menu_row(("fl-dyn", i as u32), group.clone()).child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).child(crate::settings::tr(zh, en))).on_click(cx.listener(move |v, _, _, cx| { v.filter_menu = None; v.filter_dynamic(col, Some(kind), cx); })).into_any_element());
        }
        // Color filters: one swatch row per distinct fill / font color.
        let (fills, fonts) = self.wb.filter_column_colors(col);
        for (list, zh, en, by_fill) in [(fills, "按填充色筛选", "Filter by Fill Color", true), (fonts, "按字体颜色筛选", "Filter by Font Color", false)] {
            for (i, rgb_s) in list.iter().enumerate() {
                let c = u32::from_str_radix(rgb_s.trim_start_matches('#'), 16).unwrap_or(0);
                let rgb_s = rgb_s.clone();
                rows.push(
                    crate::ui::menu_row(("fl-c", i as u32 + if by_fill { 0 } else { 64 }), group.clone())
                        .child(div().size(px(14.)).flex_none().rounded(px(3.)).border_1().border_color(fluent::stroke()).bg(rgb(c)))
                        .child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).child(crate::settings::tr(zh, en)))
                        .on_click(cx.listener(move |v, _, _, cx| { v.filter_menu = None; v.filter_color(col, Some((by_fill, rgb_s.clone())), cx); }))
                        .into_any_element(),
                );
            }
        }
        if active {
            rows.push(menu_row("fl-clear", crate::settings::tr("清除筛选", "Clear Filter")).on_click(cx.listener(move |v, _, _, cx| { v.filter_menu = None; v.filter_values(col, None, cx); })).into_any_element());
        }
        rows.push(div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(fluent::divider()).into_any_element());
        // Checklist rows: a box + the value, whole row toggles it.
        let check = |on: bool| -> Div {
            div().size(px(14.)).flex_none().rounded(px(3.)).border_1().border_color(if on { accent } else { fluent::stroke() }).when(on, |d| d.bg(accent)).flex().items_center().justify_center().text_size(px(10.)).text_color(gpui::white()).child(if on { "✓" } else { "" })
        };
        let all = vals.iter().all(|v| cur.as_ref().map(|k| k.contains(v)).unwrap_or(true));
        let none_vals: std::collections::HashSet<String> = Default::default();
        rows.push(
            crate::ui::menu_row("fl-all", group.clone())
                .child(check(all))
                .child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).child(crate::settings::tr("（全选）", "(Select All)")))
                .on_click(cx.listener(move |v, _, _, cx| v.filter_values(col, if all { Some(none_vals.clone()) } else { None }, cx)))
                .into_any_element(),
        );
        let mut list = vec![];
        for (i, val) in vals.iter().enumerate() {
            let val = val.clone();
            let label = if val.is_empty() { crate::settings::tr("（空白）", "(Blanks)").to_string() } else { val.clone() };
            let on = cur.as_ref().map(|k| k.contains(&val)).unwrap_or(true);
            list.push(
                crate::ui::menu_row(("fl-v", i as u32), group.clone())
                    .child(check(on))
                    .child(div().text_size(px(13.)).whitespace_nowrap().overflow_hidden().text_color(fluent::text()).child(label))
                    .on_click(cx.listener(move |v, _, _, cx| v.toggle_filter_value(col, val.clone(), cx)))
                    .into_any_element(),
            );
        }
        let panel = deferred(anchored().snap_to_window_with_margin(px(8.)).child(
            crate::ui::popover()
                .id("fl-panel")
                .occlude()
                .mt(px(2.))
                .py(px(4.))
                .w(px(230.))
                .children(rows)
                .child(div().id("fl-list").max_h(px(200.)).overflow_y_scroll().children(list)),
        ))
        .with_priority(2);
        div().absolute().left(px(x)).top(px(y)).size(px(0.)).child(backdrop).child(panel).into_any_element()
    }

    /// The modal dialog for 突出显示规则 / 自定义筛选, over a scrim.
    fn dialog_el(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let accent = fluent::accent(Family::Sheet);
        let (title, body, ok) = match &self.dlg {
            Some(Dlg::CellIs(op, f1, f2, preset)) => {
                let op = *op;
                let preset = *preset;
                let ops: Vec<AnyElement> = CF_OPS
                    .iter()
                    .enumerate()
                    .map(|(i, (zh, en))| {
                        let label = crate::settings::tr(zh, en);
                        div().id(("cf-op", i)).h(px(24.)).px(px(8.)).flex().items_center().rounded(px(4.)).border_1().border_color(if i == op { accent } else { fluent::stroke() }).text_size(px(12.)).text_color(if i == op { accent } else { fluent::text() }).cursor_pointer().on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::CellIs(o, ..)) = &mut v.dlg { *o = i } cx.notify(); })).child(label).into_any_element()
                    })
                    .collect();
                let presets: Vec<AnyElement> = CF_PRESETS
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let sel = i == preset;
                        div().id(("cf-preset", i)).h(px(24.)).px(px(8.)).flex().items_center().rounded(px(4.)).text_size(px(12.)).cursor_pointer().when_some(p.2, |d, c| d.bg(rgb(c))).text_color(p.3.map(|f| rgb(f).into()).unwrap_or_else(fluent::text)).border_1().border_color(if sel { accent } else { transparent_black() }).when(sel, |d| d.border_2()).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::CellIs(_, _, _, pr)) = &mut v.dlg { *pr = i } cx.notify(); })).child(crate::settings::tr(p.0, p.1)).into_any_element()
                    })
                    .collect();
                let bx = |f: &Entity<TextField>| div().w(px(150.)).h(px(26.)).px(px(6.)).flex().items_center().border_1().border_color(fluent::stroke()).rounded(px(4.)).child(f.clone()).into_any_element();
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(ops))
                    .child(div().flex().gap(px(8.)).child(bx(f1)).when(op == 3, |d| d.child(bx(f2))))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(presets));
                (crate::settings::tr("突出显示单元格规则", "Highlight Cells Rules"), body.into_any_element(), "cf-ok")
            }
            Some(Dlg::Filter(col, op, f)) => {
                let col = *col;
                let op = *op;
                let ops: Vec<AnyElement> = F_OPS
                    .iter()
                    .enumerate()
                    .map(|(i, (zh, en))| {
                        let label = crate::settings::tr(zh, en);
                        div().id(("f-op", i)).h(px(24.)).px(px(8.)).flex().items_center().rounded(px(4.)).border_1().border_color(if i == op { accent } else { fluent::stroke() }).text_size(px(12.)).text_color(if i == op { accent } else { fluent::text() }).cursor_pointer().on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::Filter(_, o, _)) = &mut v.dlg { *o = i } cx.notify(); })).child(label).into_any_element()
                    })
                    .collect();
                let _ = col;
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(ops))
                    .child(div().w(px(200.)).h(px(26.)).px(px(6.)).flex().items_center().border_1().border_color(fluent::stroke()).rounded(px(4.)).child(f.clone()));
                (crate::settings::tr("自定义筛选", "Custom Filter"), body.into_any_element(), "f-ok")
            }
            Some(Dlg::PageSetup(d)) => {
                let bx = |f: &Entity<TextField>| div().w(px(72.)).h(px(24.)).px(px(6.)).flex().items_center().border_1().border_color(fluent::stroke()).rounded(px(4.)).child(f.clone()).into_any_element();
                let row = |zh: &'static str, en: &'static str, f: &Entity<TextField>| {
                    div().flex().gap(px(6.)).items_center().child(div().w(px(52.)).text_size(px(12.)).text_color(fluent::text()).child(crate::settings::tr(zh, en))).child(bx(f)).into_any_element()
                };
                let orients = vec![ps_chip(0, d.orient, "纵向", "Portrait", accent, |d| d.orient = 0, cx), ps_chip(1, d.orient, "横向", "Landscape", accent, |d| d.orient = 1, cx)];
                let papers = PAPERS.iter().enumerate().map(|(i, p)| ps_chip(i, d.paper, p.0, p.1, accent, move |d: &mut PageSetupDlg| d.paper = i, cx)).collect::<Vec<_>>();
                let modes = vec![ps_chip(0, d.scale_mode, "按比例", "Adjust scale", accent, |d| d.scale_mode = 0, cx), ps_chip(1, d.scale_mode, "调整为", "Fit to pages", accent, |d| d.scale_mode = 1, cx)];
                let opts = PS_OPT.iter().enumerate().map(|(i, (zh, en))| {
                    let on = d.opts >> i & 1 == 1;
                    div().id(("ps-opt", i)).h(px(24.)).px(px(8.)).flex().items_center().rounded(px(4.)).border_1().border_color(if on { accent } else { fluent::stroke() }).text_size(px(12.)).text_color(if on { accent } else { fluent::text() }).cursor_pointer().on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::PageSetup(d)) = &mut v.dlg { d.opts ^= 1 << i } cx.notify(); })).child(crate::settings::tr(zh, en)).into_any_element()
                }).collect::<Vec<_>>();
                let scale_row = if d.scale_mode == 0 {
                    row("缩放", "Scale %", &d.scale)
                } else {
                    div().flex().gap(px(6.)).items_center().child(div().w(px(52.)).text_size(px(12.)).text_color(fluent::text()).child(crate::settings::tr("宽", "Wide"))).child(bx(&d.fit_w)).child(div().w(px(52.)).text_size(px(12.)).text_color(fluent::text()).child(crate::settings::tr("高", "Tall"))).child(bx(&d.fit_h)).into_any_element()
                };
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().flex().gap(px(6.)).children(orients))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(papers))
                    .child(div().flex().gap(px(6.)).children(modes))
                    .child(scale_row)
                    .child(div().flex().flex_wrap().gap(px(6.)).children([row("上", "Top", &d.m_top), row("下", "Bottom", &d.m_bottom), row("左", "Left", &d.m_left), row("右", "Right", &d.m_right)]))
                    .child(div().flex().flex_wrap().gap(px(6.)).children([row("页眉", "Header", &d.m_head), row("页脚", "Footer", &d.m_foot)]))
                    .child(div().flex().flex_wrap().gap(px(6.)).children(opts));
                (crate::settings::tr("页面设置（单位：厘米）", "Page setup (cm)"), body.into_any_element(), "ps-ok")
            }
            None => return div().into_any_element(),
        };
        let card = crate::ui::dialog("sheet-dlg")
            .w(px(360.))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(body)
            .child(div().flex().justify_end().gap(px(8.)).children([
                crate::ui::secondary_button("dlg-cancel", "取消 / Cancel").on_click(cx.listener(|v, _, w, cx| v.close_dlg(w, cx))).into_any_element(),
                crate::ui::primary_button(ok, "确定 / OK").on_click(cx.listener(|v, _, w, cx| match &v.dlg {
                    Some(Dlg::CellIs(..)) => v.apply_cf(w, cx),
                    Some(Dlg::Filter(..)) => v.apply_custom_filter(w, cx),
                    Some(Dlg::PageSetup(..)) => v.apply_page_setup(w, cx),
                    None => {}
                })).into_any_element(),
            ]));
        deferred(div().absolute().inset_0().flex().items_center().justify_center().bg(crate::ui::scrim()).child(card)).into_any_element()
    }

    fn save_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("xlsx");
        let kind = match FileKind::from_ext(ext) {
            k @ (FileKind::Xlsx | FileKind::Xlsm | FileKind::Xltx | FileKind::Xls | FileKind::Csv | FileKind::Tsv) => k,
            _ => FileKind::Xlsx,
        };
        match self.wb.save(kind).map_err(|e| e.to_string()).and_then(|b| std::fs::write(&path, b).map_err(|e| e.to_string())) {
            Ok(()) => {
                self.title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.path = Some(path);
                self.wb.kind = kind;
                self.dirty = false;
                self.note = None;
                cx.emit(DocViewEvent::Saved);
            }
            Err(e) => self.note = Some(crate::localized_format!("保存失败：{}", "Save failed: {}", e).into()),
        }
        cx.notify();
    }
}

impl Focusable for SheetView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl EventEmitter<DocViewEvent> for SheetView {}

impl DocView for SheetView {
    const FAMILY: Family = Family::Sheet;

    fn open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let blank = || crate::settings::tr("工作簿1", "Book 1").to_string();
        match open {
            DocOpen::File(p) => {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(blank);
                let bytes = std::fs::read(p).unwrap_or_default();
                let kind = pureoffice_opc::sniff(&bytes, p.extension().and_then(|e| e.to_str()).unwrap_or(""));
                match Workbook::open(&bytes, kind, &name) {
                    Ok(wb) => {
                        let legacy = !kind.writable();
                        let mut v = Self::build(wb, (!legacy).then(|| p.clone()), name, window, cx);
                        if legacy {
                            v.note = Some(crate::settings::tr("兼容模式：保存时将另存为 .xlsx（单元格格式未导入）", "Compatibility mode: saves as .xlsx (cell formatting was not imported)").into());
                        } else if kind == FileKind::Xls {
                            v.note = Some(crate::settings::tr("兼容模式：保存时公式写为计算结果", "Compatibility mode: formulas save as their results").into());
                        }
                        v
                    }
                    Err(e) => {
                        let mut v = Self::build(Workbook::new(&name), None, name, window, cx);
                        v.note = Some(crate::localized_format!("无法打开：{}", "Cannot open: {}", e).into());
                        v
                    }
                }
            }
            DocOpen::Backup(meta, bytes) => {
                let wb = Workbook::open(bytes, FileKind::Xlsx, &meta.title).unwrap_or_else(|_| Workbook::new(&meta.title));
                let mut v = Self::build(wb, meta.path.clone(), meta.title.clone(), window, cx);
                v.dirty = true;
                v
            }
            _ => Self::build(Workbook::new(&blank()), None, blank(), window, cx),
        }
    }

    fn title(&self, _cx: &App) -> SharedString {
        self.title.clone().into()
    }

    fn path(&self) -> Option<PathBuf> {
        self.path.clone()
    }

    fn dirty(&self, _cx: &App) -> bool {
        self.dirty
    }

    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(cx);
        if !as_copy && let Some(p) = self.path.clone() {
            return self.save_to(p, cx);
        }
        let stem = self.title.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| self.title.clone());
        let ext = if self.wb.kind.writable() { self.wb.kind.ext() } else { "xlsx" };
        let rx = crate::transfer::save_path(&format!("{stem}.{ext}"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = rx.await else { return };
            this.update(cx, |v, cx| v.save_to(path, cx)).ok();
        })
        .detach();
    }

    fn command(&mut self, command: DocCommand, _window: &mut Window, cx: &mut Context<Self>) {
        match command {
            DocCommand::ZoomIn => self.set_zoom(self.zoom + 0.1, cx),
            DocCommand::ZoomOut => self.set_zoom(self.zoom - 0.1, cx),
            DocCommand::ZoomReset | DocCommand::ZoomPageWidth => self.set_zoom(1., cx),
            DocCommand::ClearFormat => self.clear_format(cx),
            DocCommand::Find | DocCommand::Replace => self.open_find(_window, cx),
            DocCommand::ExportPdf => {
                let stem = self.title.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| self.title.clone());
                crate::export_pdf::save(format!("{stem}.pdf"), crate::export_pdf::sheet_doc(&self.wb), _window, cx);
            }
            _ => {}
        }
    }

    /// 打印预览: the same paint ops as ExportPdf, as bytes.
    fn pdf_bytes(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Vec<u8>> {
        pureoffice_core::pdf::render(&crate::export_pdf::sheet_doc(&self.wb)).ok()
    }

    fn ribbon(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = ribbon::ribbon();
        Some(crate::ribbon::render(&r, self, window, cx))
    }

    fn backup_snapshot(&self, _cx: &App) -> Option<Vec<u8>> {
        self.wb.save(FileKind::Xlsx).ok()
    }

    fn backup_ext(&self) -> &'static str {
        "xlsx"
    }

    fn status_items(&self, _cx: &App) -> Vec<SharedString> {
        let mut v = vec![];
        if let Some(n) = &self.note {
            v.push(n.clone());
        }
        let s = self.wb.stats();
        let (r1, c1, r2, c2) = self.wb.selection();
        if (r1, c1) != (r2, c2) && s.count > 0 {
            if s.numbers > 0 {
                v.push(crate::localized_format!("平均值: {}", "Average: {}", fmt_num(s.sum / s.numbers as f64)).into());
            }
            v.push(crate::localized_format!("计数: {}", "Count: {}", s.count).into());
            if s.numbers > 0 {
                v.push(crate::localized_format!("求和: {}", "Sum: {}", fmt_num(s.sum)).into());
            }
        }
        v
    }

    fn kind_label(&self, _cx: &App) -> &'static str {
        match self.wb.kind {
            FileKind::Xlsm => "XLSM",
            FileKind::Csv => "CSV",
            FileKind::Tsv => "TSV",
            FileKind::Xls | FileKind::Et => "XLS",
            FileKind::Ods => "ODS",
            FileKind::Xlsb => "XLSB",
            _ => "XLSX",
        }
    }

    fn commands(&self) -> Vec<crate::ribbon::CmdInfo> {
        ribbon::ribbon().infos()
    }

    fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        ribbon::ribbon().run(id, self, window, cx)
    }

    fn zoom_pct(&self, _cx: &App) -> u32 {
        (self.zoom * 100.).round() as u32
    }
}

fn fmt_num(x: f64) -> String {
    if x.fract() == 0. && x.abs() < 1e15 { format!("{x:.0}") } else { format!("{:.6}", x).trim_end_matches('0').trim_end_matches('.').to_string() }
}

fn parse_color(s: &str) -> Option<Hsla> {
    let h = s.trim_start_matches('#');
    let h = if h.len() == 8 { &h[2..] } else { h };
    u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6).map(|v| rgb(v).into())
}

impl Render for SheetView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = fluent::accent(Family::Sheet);
        let z = self.zoom;
        let sheet = self.sheet();
        let view = self.wb.model.get_selected_view();
        let (r1, c1, r2, c2) = self.wb.selection();
        let (cr, cc) = (view.row, view.column);
        let vp = window.viewport_size();
        // Rows/columns that fit, frozen ones first.
        let fr = self.wb.model.get_frozen_rows_count(sheet).unwrap_or(0);
        let fc = self.wb.model.get_frozen_columns_count(sheet).unwrap_or(0);
        let grid_w = f32::from(vp.width) - ROW_HEAD_W;
        let grid_h = f32::from(vp.height) - 220.;
        self.grid_size = (grid_w, grid_h.max(100.));
        self.wb.model.set_window_width(grid_w as f64);
        self.wb.model.set_window_height(grid_h.max(100.) as f64);
        let mut cols: Vec<(i32, f32, f32)> = vec![];
        let mut x = 0.;
        for c in (1..=fc).chain(view.left_column.max(fc + 1)..) {
            if x > grid_w || c > 16384 {
                break;
            }
            if self.wb.model.get_model().is_column_hidden(sheet, c).unwrap_or(false) {
                continue;
            }
            let w = self.wb.model.get_column_width(sheet, c).unwrap_or(DEF_COL_W) as f32 * z;
            cols.push((c, x, w));
            x += w;
        }
        let mut rows: Vec<(i32, f32, f32)> = vec![];
        let mut y = 0.;
        for r in (1..=fr).chain(view.top_row.max(fr + 1)..) {
            if y > grid_h + 200. || r > 1_048_576 {
                break;
            }
            if self.wb.model.get_model().is_row_hidden(sheet, r).unwrap_or(false) {
                continue;
            }
            let h = self.wb.model.get_row_height(sheet, r).unwrap_or(DEF_ROW_H) as f32 * z;
            rows.push((r, y, h));
            y += h;
        }
        let grid_lines = self.wb.model.get_show_grid_lines(sheet).unwrap_or(true);
        let line = fluent::divider();
        let font = 13. * z;
        // Merged cells: `cover` maps every covered (non-anchor) cell to its
        // merge, `merges_at` anchors to the merge for the expanded box.
        let merges = self.wb.model.get_merged_cells(sheet).unwrap_or_default();
        let mut cover: HashMap<(i32, i32), &calc::types::MergedCell> = HashMap::new();
        let mut merges_at: HashMap<(i32, i32), &calc::types::MergedCell> = HashMap::new();
        for m in &merges {
            merges_at.insert((m.row, m.column), m);
            for r in m.row..=m.last_row() {
                for c in m.column..=m.last_column() {
                    if (r, c) != (m.row, m.column) {
                        cover.insert((r, c), m);
                    }
                }
            }
        }
        let merge_span = |m: &calc::types::MergedCell| -> Option<(f32, f32)> {
            let rs: Vec<_> = rows.iter().filter(|e| e.0 >= m.row && e.0 <= m.last_row()).collect();
            let cs: Vec<_> = cols.iter().filter(|e| e.0 >= m.column && e.0 <= m.last_column()).collect();
            Some((cs.last().map(|e| e.1 + e.2)? - cs.first()?.1, rs.last().map(|e| e.1 + e.2)? - rs.first()?.1))
        };
        let mut cells: Vec<AnyElement> = Vec::with_capacity(rows.len() * cols.len());
        for &(r, ry, rh) in &rows {
            for &(c, cx_, cw) in &cols {
                // Covered cells paint only the merge's perimeter edges.
                if let Some(m) = cover.get(&(r, c)) {
                    let style = self.wb.model.get_cell_style(sheet, r, c).ok();
                    if let Some(b) = style.as_ref().map(|s| &s.border) {
                        let edge = |it: &Option<calc::types::BorderItem>| {
                            it.as_ref().map(|i| {
                                use calc::types::BorderStyle as B;
                                let w = match i.style { B::Medium | B::MediumDashed | B::MediumDashDot | B::MediumDashDotDot => 2., B::Thick | B::Double => 3., _ => 1. };
                                let col = (i.color != calc::types::Color::None).then(|| parse_color(&self.wb.model.resolve_color(&i.color))).flatten().unwrap_or(hex(0x000000));
                                (w, col)
                            })
                        };
                        for (side, it) in [(0, &b.top), (1, &b.bottom), (2, &b.left), (3, &b.right)] {
                            let on_edge = match side {
                                0 => r == m.row,
                                1 => r == m.last_row(),
                                2 => c == m.column,
                                _ => c == m.last_column(),
                            };
                            if !on_edge {
                                continue;
                            }
                            let Some((w, col)) = edge(it) else { continue };
                            let d = div().absolute().bg(col);
                            let d = match side {
                                0 => d.left(px(cx_ - 1.)).top(px(ry - w / 2.)).w(px(cw + 1.)).h(px(w)),
                                1 => d.left(px(cx_ - 1.)).top(px(ry + rh - w / 2. - 0.5)).w(px(cw + 1.)).h(px(w)),
                                2 => d.left(px(cx_ - w / 2.)).top(px(ry - 1.)).w(px(w)).h(px(rh + 1.)),
                                _ => d.left(px(cx_ + cw - w / 2. - 0.5)).top(px(ry - 1.)).w(px(w)).h(px(rh + 1.)),
                            };
                            cells.push(d.into_any_element());
                        }
                    }
                    continue;
                }
                // Extended style: conditional formatting (dxf, color scale)
                // overlays the base style; data bars and icon sets decorate.
                let ext = self.wb.model.get_extended_cell_style(sheet, r, c).ok();
                // An icon-set rule with 仅图标 suppresses the value.
                let text = match ext.as_ref().and_then(|e| e.icon.as_ref()) {
                    Some(ic) if !ic.show_value => String::new(),
                    _ => self.wb.model.get_formatted_cell_value(sheet, r, c).unwrap_or_default(),
                };
                let style = ext.as_ref().map(|e| &e.style);
                let fill = style.and_then(|s| (s.fill.color != calc::types::Color::None).then(|| self.wb.model.resolve_color(&s.fill.color))).and_then(|s| parse_color(&s));
                let bordered = style.is_some_and(|s| s.border.top.is_some() || s.border.bottom.is_some() || s.border.left.is_some() || s.border.right.is_some());
                // A merge anchor paints over the whole merge rectangle.
                let (mut cw, mut rh) = (cw, rh);
                if let Some(m) = merges_at.get(&(r, c)) && let Some((w, h)) = merge_span(m) {
                    (cw, rh) = (w, h);
                }
                let bar = ext.as_ref().and_then(|e| e.data_bar.as_ref()).and_then(|b| {
                    let col = parse_color(&self.wb.model.resolve_color(&b.positive_color))?;
                    // `value` is the fill proportion of the span; `axis_position`
                    // is where zero falls (0 = all-positive range).
                    let (x, w) = if b.axis_position > 0.0 && b.value < b.axis_position {
                        ((cw - 2.) * b.axis_position as f32, (cw - 2.) * (b.axis_position - b.value) as f32)
                    } else {
                        ((cw - 2.) * b.axis_position as f32, (cw - 2.) * (b.value - b.axis_position) as f32)
                    };
                    Some((cx_ + 1. + x, w.max(1.), col))
                });
                if text.is_empty() && fill.is_none() && !grid_lines && !bordered && bar.is_none() && !merges_at.contains_key(&(r, c)) {
                    continue;
                }
                if let Some((bx, bw, bcol)) = bar {
                    cells.push(div().absolute().left(px(bx)).top(px(ry + 3.)).w(px(bw)).h(px(rh - 6.)).bg(bcol).into_any_element());
                }
                let ty = if text.is_empty() { None } else { self.wb.model.get_cell_type(sheet, r, c).ok() };
                let mut el = div().absolute().left(px(cx_)).top(px(ry)).w(px(cw)).h(px(rh)).px(px(3. * z)).flex().items_end().pb(px(3. * z)).overflow_hidden().text_size(px(font)).line_height(px(font + 4.)).text_color(fluent::text());
                if grid_lines {
                    el = el.border_r_1().border_b_1().border_color(line);
                }
                if let Some(f) = fill {
                    el = el.bg(f);
                }
                if let Some(s) = &style {
                    let f = &s.font;
                    if f.b {
                        el = el.font_weight(FontWeight::BOLD);
                    }
                    if f.i {
                        el = el.italic();
                    }
                    if f.u {
                        el = el.underline();
                    }
                    if f.strike {
                        el = el.line_through();
                    }
                    if f.color != calc::types::Color::None && let Some(col) = parse_color(&self.wb.model.resolve_color(&f.color)) {
                        el = el.text_color(col);
                    }
                    if let Some(fam) = crate::fonts::family(&f.name) {
                        el = el.font_family(fam);
                    }
                    if f.sz > 0 && f.sz != 11 {
                        let sz = f.sz as f32 * 13. / 11. * z;
                        el = el.text_size(px(sz)).line_height(px(sz + 4.));
                    }
                    use calc::types::HorizontalAlignment as H;
                    let h = s.alignment.as_ref().map(|a| a.horizontal.clone()).unwrap_or(H::General);
                    el = match h {
                        H::Center | H::CenterContinuous => el.justify_center(),
                        H::Right => el.justify_end(),
                        H::General if matches!(ty, Some(calc::types::CellType::Number)) => el.justify_end(),
                        H::General if matches!(ty, Some(calc::types::CellType::LogicalValue | calc::types::CellType::ErrorValue)) => el.justify_center(),
                        _ => el,
                    };
                    if s.alignment.as_ref().is_some_and(|a| a.wrap_text) {
                        el = el.items_start().pt(px(2.)).whitespace_normal();
                    } else {
                        el = el.whitespace_nowrap();
                    }
                }
                // Icon-set rule: glyph left, value pinned right (Excel style).
                if let Some(ic) = ext.as_ref().and_then(|e| e.icon.as_ref()) {
                    let col = parse_color(&self.wb.model.resolve_color(&ic.color)).unwrap_or_else(fluent::text);
                    el = el.child(div().flex_none().mr(px(1.)).text_color(col).child(cf_icon_glyph(&ic.icon))).child(div().flex_1());
                }
                if !text.is_empty() {
                    el = el.child(text);
                }
                cells.push(el.into_any_element());
                // Borders on top of the cell: one absolute line per edge.
                if let Some(b) = style.as_ref().map(|s| &s.border).filter(|_| bordered) {
                    let edge = |it: &Option<calc::types::BorderItem>| {
                        it.as_ref().map(|i| {
                            use calc::types::BorderStyle as B;
                            let w = match i.style { B::Medium | B::MediumDashed | B::MediumDashDot | B::MediumDashDotDot => 2., B::Thick | B::Double => 3., _ => 1. };
                            let col = (i.color != calc::types::Color::None).then(|| parse_color(&self.wb.model.resolve_color(&i.color))).flatten().unwrap_or(hex(0x000000));
                            (w, col)
                        })
                    };
                    for (side, it) in [(0, &b.top), (1, &b.bottom), (2, &b.left), (3, &b.right)] {
                        let Some((w, col)) = edge(it) else { continue };
                        let d = div().absolute().bg(col);
                        let d = match side {
                            0 => d.left(px(cx_ - 1.)).top(px(ry - w / 2.)).w(px(cw + 1.)).h(px(w)),
                            1 => d.left(px(cx_ - 1.)).top(px(ry + rh - w / 2. - 0.5)).w(px(cw + 1.)).h(px(w)),
                            2 => d.left(px(cx_ - w / 2.)).top(px(ry - 1.)).w(px(w)).h(px(rh + 1.)),
                            _ => d.left(px(cx_ + cw - w / 2. - 0.5)).top(px(ry - 1.)).w(px(w)).h(px(rh + 1.)),
                        };
                        cells.push(d.into_any_element());
                    }
                }
            }
        }
        // Selection rectangle.
        let span = |lo: i32, hi: i32, v: &[(i32, f32, f32)]| -> Option<(f32, f32)> {
            let inside: Vec<_> = v.iter().filter(|e| e.0 >= lo && e.0 <= hi).collect();
            Some((inside.first()?.1, inside.last().map(|e| e.1 + e.2)?))
        };
        let sel_rect = span(r1, r2, &rows).zip(span(c1, c2, &cols));
        let sel = sel_rect.map(|((y0, y1), (x0, x1))| div().absolute().left(px(x0 - 1.)).top(px(y0 - 1.)).w(px(x1 - x0 + 1.)).h(px(y1 - y0 + 1.)).border_2().border_color(accent).when((r1, c1) != (r2, c2), |d| d.bg(fluent::accent_soft(Family::Sheet))));
        // The 填充柄: a small square on the selection's bottom-right corner,
        // plus the outline of where an in-progress drag would fill to.
        let handle = sel_rect.map(|((_, y1), (_, x1))| div().absolute().left(px(x1 - 4.)).top(px(y1 - 4.)).size(px(6.)).bg(accent).border_1().border_color(gpui::white()));
        let fill_prev = self.filling.and_then(|(fr, fc)| {
            let (fy0, fy1) = span(fr.min(r1), fr.max(r2), &rows)?;
            let (fx0, fx1) = span(fc.min(c1), fc.max(c2), &cols)?;
            Some(div().absolute().left(px(fx0)).top(px(fy0)).w(px(fx1 - fx0)).h(px(fy1 - fy0)).border_1().border_color(accent).into_any_element())
        });
        // 自动筛选: one arrow per header cell of the filter's range, and the
        // dropdown of the open one (sort / checklist / 自定义筛选).
        let mut arrows: Vec<AnyElement> = vec![];
        let mut filter_panel: Option<AnyElement> = None;
        if let Some(f) = self.wb.auto_filter(sheet).cloned() {
            for c in f.range.1..=f.range.3 {
                let Some((_, y1)) = span(f.range.0, f.range.0, &rows) else { continue };
                let Some((x0, x1)) = span(c, c, &cols) else { continue };
                let on = f.filters_column(c);
                let open = self.filter_menu == Some(c);
                arrows.push(
                    div()
                        .id(("f-arrow", c as usize))
                        .absolute()
                        .left(px(x1 - 16.))
                        .top(px(y1 - 17.))
                        .size(px(14.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.))
                        .occlude()
                        .cursor_pointer()
                        .bg(fluent::surface())
                        .border_1()
                        .border_color(if on { accent } else { fluent::divider() })
                        .when(open, |d| d.bg(fluent::accent_soft(Family::Sheet)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.filter_menu = if open { None } else { Some(c) };
                            cx.notify();
                        }))
                        .child(fluent::icon("chevron_down", 9., if on { accent } else { fluent::text_secondary() }))
                        .into_any_element(),
                );
                if open {
                    filter_panel = Some(self.filter_menu_el(c, x0, y1, window, cx));
                }
            }
        }
        // The cell editor over the active cell.
        let editing = self.mode != Mode::Ready;
        let editor = span(cr, cr, &rows).zip(span(cc, cc, &cols)).filter(|_| editing).map(|((y0, y1), (x0, x1))| {
            div().absolute().left(px(x0 - 1.)).top(px(y0 - 1.)).min_w(px(x1 - x0 + 2.)).h(px(y1 - y0 + 2.)).px(px(3.)).flex().items_center().bg(fluent::surface()).border_2().border_color(accent).shadow_md().child(self.field.clone())
        });
        // Mouse: one handler pair on the grid layer, hit-testing the layout.
        let hit = {
            let rows = rows.clone();
            let cols = cols.clone();
            move |p: Point<Pixels>, origin: Point<Pixels>| -> Option<(i32, i32)> {
                let (x, y) = (f32::from(p.x - origin.x), f32::from(p.y - origin.y));
                let r = rows.iter().find(|e| y >= e.1 && y < e.1 + e.2)?.0;
                let c = cols.iter().find(|e| x >= e.1 && x < e.1 + e.2)?.0;
                Some((r, c))
            }
        };
        let origin = Rc2::default();
        let o1 = origin.clone();
        let o2 = origin.clone();
        let handle_xy = sel_rect.map(|((_, y1), (_, x1))| (x1, y1));
        let (h1, h2) = (hit.clone(), hit);
        let grid = div()
            .id("sheet-grid")
            .relative()
            .flex_1()
            .overflow_hidden()
            .bg(fluent::surface())
            .child(canvas(move |b, _, _| o1.set(b.origin), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .children(cells)
            .children(sel)
            .children(handle)
            .children(fill_prev)
            .children(arrows)
            .children(editor)
            .children(filter_panel)
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                // The fill handle sits over the corner cell; grab it first.
                if let Some((hx, hy)) = handle_xy {
                    let p = ev.position - o2.get();
                    if (f32::from(p.x) - hx).abs() <= 6. && (f32::from(p.y) - hy).abs() <= 6. {
                        v.filling = h1(ev.position, o2.get());
                        v.dragging = false;
                        window.focus(&v.field.focus_handle(cx));
                        cx.notify();
                        return;
                    }
                }
                let Some(cell) = h1(ev.position, o2.get()) else { return };
                if v.mode != Mode::Ready {
                    v.commit(cx);
                }
                if ev.click_count >= 2 {
                    v.select(cell, cell, cx);
                    v.begin_edit(window, cx);
                    return;
                }
                if ev.modifiers.shift {
                    let a = v.anchor;
                    v.wb.select(a, cell);
                } else {
                    v.select(cell, cell, cx);
                }
                v.dragging = true;
                window.focus(&v.field.focus_handle(cx));
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |v, ev: &MouseMoveEvent, _, cx| {
                if v.filling.is_some() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    if let Some(cell) = h2(ev.position, origin.get()) {
                        v.filling = Some(cell);
                        cx.notify();
                    }
                    return;
                }
                if !v.dragging || ev.pressed_button != Some(MouseButton::Left) {
                    v.dragging = false;
                    return;
                }
                if let Some(cell) = h2(ev.position, origin.get()) {
                    let a = v.anchor;
                    v.wb.select(a, cell);
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, cx| {
                v.dragging = false;
                if let Some((r, c)) = v.filling.take() {
                    match v.wb.fill_to(r, c) {
                        Ok(Some((a, b, x, y))) => {
                            v.wb.select((a, b), (x, y));
                            v.changed(cx);
                        }
                        Ok(None) => cx.notify(),
                        Err(e) => {
                            v.note = Some(e.into());
                            cx.notify();
                        }
                    }
                }
            }))
            .on_scroll_wheel(cx.listener(|v, ev: &ScrollWheelEvent, _, cx| {
                let d = ev.delta.pixel_delta(px(20.));
                v.wheel.0 -= f32::from(d.y);
                v.wheel.1 -= f32::from(d.x);
                let rh = DEF_ROW_H as f32 * v.zoom;
                let cw = DEF_COL_W as f32 * v.zoom;
                let (dr, dc) = ((v.wheel.0 / rh) as i32, (v.wheel.1 / cw) as i32);
                if dr != 0 || dc != 0 {
                    v.wheel.0 -= dr as f32 * rh;
                    v.wheel.1 -= dc as f32 * cw;
                    let view = v.wb.model.get_selected_view();
                    let _ = v.wb.model.set_top_left_visible_cell((view.top_row + dr).max(1), (view.left_column + dc).max(1));
                    cx.notify();
                }
            }));
        // Column and row headers.
        let head_bg = hex(0xF5F5F5);
        let col_heads = div().relative().h(px(HEAD_H)).flex_1().overflow_hidden().bg(head_bg).border_b_1().border_color(fluent::stroke()).children(cols.iter().map(|&(c, x, w)| {
            let on = c >= c1 && c <= c2;
            div()
                .id(("ch", c as usize))
                .absolute()
                .left(px(x))
                .w(px(w))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .border_r_1()
                .border_color(fluent::divider())
                .text_size(px(12.))
                .text_color(if on { accent } else { fluent::text_secondary() })
                .when(on, |d| d.bg(fluent::accent_soft(Family::Sheet)).border_b_2().border_color(accent))
                .cursor_pointer()
                .on_click(cx.listener(move |v, _, _, cx| v.select2((1, c), (1_048_576, c), true, cx)))
                .child(column_name(c))
        }));
        let row_heads = div().relative().w(px(ROW_HEAD_W)).h_full().overflow_hidden().bg(head_bg).border_r_1().border_color(fluent::stroke()).children(rows.iter().map(|&(r, y, h)| {
            let on = r >= r1 && r <= r2;
            div()
                .id(("rh", r as usize))
                .absolute()
                .top(px(y))
                .h(px(h))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .border_b_1()
                .border_color(fluent::divider())
                .text_size(px(12.))
                .text_color(if on { accent } else { fluent::text_secondary() })
                .when(on, |d| d.bg(fluent::accent_soft(Family::Sheet)))
                .cursor_pointer()
                .on_click(cx.listener(move |v, _, _, cx| v.select2((r, 1), (r, 16384), true, cx)))
                .child(r.to_string())
        }));
        // Formula bar: name box + content.
        let name = if (r1, c1) == (r2, c2) { format!("{}{}", column_name(cc), cr) } else { format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2) };
        let content: SharedString = if editing { self.field.read(cx).text.clone().into() } else { self.wb.model.get_cell_content(sheet, cr, cc).unwrap_or_default().into() };
        let formula = div()
            .h(px(FORMULA_H))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .bg(fluent::surface())
            .border_b_1()
            .border_color(fluent::divider())
            .child(div().w(px(90.)).h(px(22.)).px(px(6.)).flex().items_center().border_1().border_color(fluent::stroke()).rounded(px(4.)).text_size(px(12.)).child(name))
            .child(div().text_color(fluent::text_secondary()).text_size(px(13.)).italic().child("fx"))
            .child(
                div()
                    .id("formula-content")
                    .flex_1()
                    .h(px(22.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(fluent::stroke())
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .cursor_text()
                    .on_click(cx.listener(|v, _, window, cx| {
                        if v.mode == Mode::Ready {
                            v.begin_edit(window, cx);
                        }
                    }))
                    .child(content),
            );
        // Sheet tabs.
        let names = self.wb.sheet_names();
        let tabs = div()
            .h(px(TABS_H))
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(8.))
            .bg(fluent::window_bg())
            .border_t_1()
            .border_color(fluent::divider())
            .children(names.into_iter().enumerate().map(|(i, n)| {
                let on = i as u32 == sheet;
                div()
                    .id(("sheet-tab", i))
                    .h(px(24.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(fluent::surface()).text_color(accent).font_weight(FontWeight::SEMIBOLD).border_b_2().border_color(accent))
                    .when(!on, |d| d.text_color(fluent::text_secondary()).hover(|d| d.bg(fluent::hover())))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.commit(cx);
                        let _ = v.wb.model.set_selected_sheet(i as u32);
                        let (_, r, c) = v.wb.model.get_selected_cell();
                        v.anchor = (r, c);
                        cx.notify();
                    }))
                    .child(n)
            }))
            .child(
                div()
                    .id("sheet-add")
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|d| d.bg(fluent::hover()))
                    .on_click(cx.listener(|v, _, _, cx| v.add_sheet(cx)))
                    .child(fluent::icon("add", 14., fluent::text_secondary())),
            );
        // The field stays in the tree (it holds focus) even when hidden.
        let hidden_field = (!editing).then(|| div().absolute().size(px(1.)).overflow_hidden().opacity(0.).child(self.field.clone()));
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context("Sheet")
            .capture_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| v.on_key(ev, window, cx)))
            // The field binds these itself; while a cell is only selected
            // (or being typed into, for arrows) they belong to the grid.
            .capture_action(cx.listener(|v, _: &field::Up, _, cx| v.grid_arrow(-1, 0, false, cx)))
            .capture_action(cx.listener(|v, _: &field::Down, _, cx| v.grid_arrow(1, 0, false, cx)))
            .capture_action(cx.listener(|v, _: &field::Left, _, cx| v.grid_arrow(0, -1, false, cx)))
            .capture_action(cx.listener(|v, _: &field::Right, _, cx| v.grid_arrow(0, 1, false, cx)))
            .capture_action(cx.listener(|v, _: &field::SelectLeft, _, cx| v.grid_arrow(0, -1, true, cx)))
            .capture_action(cx.listener(|v, _: &field::SelectRight, _, cx| v.grid_arrow(0, 1, true, cx)))
            .capture_action(cx.listener(|v, _: &field::Copy, w, cx| v.ready(w, cx, |v, cx| v.copy(false, cx))))
            .capture_action(cx.listener(|v, _: &field::Cut, w, cx| v.ready(w, cx, |v, cx| v.copy(true, cx))))
            .capture_action(cx.listener(|v, _: &field::Paste, w, cx| v.ready(w, cx, |v, cx| v.paste(cx))))
            .capture_action(cx.listener(|v, _: &field::Delete, w, cx| v.ready(w, cx, |v, cx| v.clear_contents(cx))))
            .capture_action(cx.listener(|v, _: &field::Backspace, w, cx| v.ready(w, cx, |v, cx| v.clear_contents(cx))))
            .capture_action(cx.listener(|v, _: &field::SelectAll, w, cx| v.ready(w, cx, |v, cx| { let (r, c) = v.wb.used(v.sheet()); v.select((1, 1), (r.max(1), c.max(1)), cx) })))
            .capture_action(cx.listener(|v, _: &field::Home, w, cx| v.ready(w, cx, |v, cx| { let r = v.cursor().0; v.select((r, 1), (r, 1), cx) })))
            .capture_action(cx.listener(|v, _: &field::Swallow, w, cx| v.ready(w, cx, |v, cx| v.undo(cx))))
            .child(formula)
            .children(self.find.as_ref().map(|(f, r)| {
                let bx = |e: &Entity<TextField>| div().w(px(200.)).h(px(24.)).px(px(6.)).flex().items_center().bg(fluent::surface()).border_1().border_color(fluent::stroke()).rounded(px(4.)).child(e.clone());
                let btn = |id: &'static str, label: &'static str| div().id(id).h(px(24.)).px(px(10.)).flex().items_center().rounded(px(4.)).border_1().border_color(fluent::stroke()).bg(fluent::surface()).text_size(px(12.)).cursor_pointer().hover(|d| d.bg(fluent::hover())).child(crate::ui::ui_text(label));
                div()
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .bg(fluent::window_bg())
                    .border_b_1()
                    .border_color(fluent::divider())
                    .text_size(px(12.))
                    .child(fluent::icon("search", 16., fluent::text_secondary()))
                    .child(bx(f))
                    .child(btn("find-next", crate::settings::tr("查找下一个", "Find next")).on_click(cx.listener(|v, _, _, cx| v.find_next(cx))))
                    .child(bx(r))
                    .child(btn("replace-all", crate::settings::tr("全部替换", "Replace all")).on_click(cx.listener(|v, _, _, cx| v.replace_all(cx))))
                    .child(div().flex_1())
                    .child(div().id("find-close").size(px(24.)).flex().items_center().justify_center().rounded(px(4.)).cursor_pointer().hover(|d| d.bg(fluent::hover())).on_click(cx.listener(|v, _, w, cx| v.close_find(w, cx))).child(fluent::icon("dismiss", 14., fluent::text_secondary())))
            }))
            .child(div().flex().child(div().w(px(ROW_HEAD_W)).h(px(HEAD_H)).bg(head_bg).border_r_1().border_b_1().border_color(fluent::stroke())).child(col_heads))
            .child(div().flex().flex_1().min_h_0().child(row_heads).child(grid))
            .child(tabs)
            .children(hidden_field)
            .when(self.dlg.is_some(), |d| d.child(self.dialog_el(window, cx)))
    }
}

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}

/// A shared, settable point: the grid layer's origin captured at paint.
#[derive(Clone, Default)]
struct Rc2(std::rc::Rc<std::cell::Cell<Point<Pixels>>>);

impl Rc2 {
    fn set(&self, p: Point<Pixels>) {
        self.0.set(p)
    }
    fn get(&self) -> Point<Pixels> {
        self.0.get()
    }
}
