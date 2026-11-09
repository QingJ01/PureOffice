//! 表格: the spreadsheet component. The grid draws only the visible cells
//! of IronCalc's model; one hidden [`TextField`] keeps keyboard focus the
//! whole time, so typing (IME included) starts editing the active cell the
//! way Excel and WPS do, while navigation keys are caught before it.

mod ribbon;

use crate::fluent;
use crate::input::{self as field, TextField, TextFieldEvent};
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use gpui::{prelude::FluentBuilder, *};
use pureoffice_opc::{Family, FileKind};
use pureoffice_sheet::{Clip, Edges, Workbook, calc, column_name};
use std::path::PathBuf;

const HEAD_H: f32 = 24.;
const ROW_HEAD_W: f32 = 46.;
const TABS_H: f32 = 30.;
const FORMULA_H: f32 = 30.;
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
    _subs: Vec<Subscription>,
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
        let mut v = SheetView { wb, field, mode: Mode::Ready, path, title, dirty: false, ribbon: Default::default(), zoom: 1., dragging: false, anchor: (1, 1), clip: None, wheel: (0., 0.), grid_size: (800., 600.), note: None, find: None, font_color: 0xC00000, fill_color: 0xFFFF00, _subs: subs };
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
        self.anchor = anchor;
        self.wb.select(anchor, cursor);
        // IronCalc's selection keeps the anchor as active cell; ours too.
        self.scroll_into_view(cursor);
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

    pub fn merge_center(&mut self, cx: &mut Context<Self>) {
        let a = self.wb.area();
        // A single cell toggles off the merge it belongs to.
        let res = if a.width == 1 && a.height == 1 {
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
        let (r2, c2) = (r2.min(ur), c2.min(uc));
        if r2 <= r1 {
            return;
        }
        let key = self.cursor().1.clamp(c1, c2);
        let m = &self.wb.model;
        let mut rows: Vec<(calc::cell::CellValue, Vec<std::string::String>)> = (r1..=r2)
            .map(|r| (m.get_model().get_cell_value_by_index(sheet, r, key).unwrap_or(calc::cell::CellValue::None), (c1..=c2).map(|c| m.get_cell_content(sheet, r, c).unwrap_or_default()).collect()))
            .collect();
        use calc::cell::CellValue::*;
        let rank = |v: &calc::cell::CellValue| match v { Number(_) => 0, String(_) => 1, Boolean(_) => 2, None => 3 };
        rows.sort_by(|a, b| {
            let o = match (&a.0, &b.0) {
                (Number(x), Number(y)) => x.total_cmp(y),
                (String(x), String(y)) => x.cmp(y),
                (x, y) => rank(x).cmp(&rank(y)),
            };
            // Blanks stay last either way.
            if matches!(a.0, None) || matches!(b.0, None) { o } else if desc { o.reverse() } else { o }
        });
        self.wb.model.pause_evaluation();
        for (i, (_, cells)) in rows.iter().enumerate() {
            for (j, v) in cells.iter().enumerate() {
                let _ = self.wb.model.set_user_input(sheet, r1 + i as i32, c1 + j as i32, v);
            }
        }
        self.wb.model.resume_evaluation();
        self.wb.model.evaluate();
        self.changed(cx);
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
                            v.note = Some(crate::settings::tr("兼容模式：单元格格式未导入，保存时公式写为计算结果", "Compatibility mode: cell formatting was not imported; formulas save as their results").into());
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
        let mut cells: Vec<AnyElement> = Vec::with_capacity(rows.len() * cols.len());
        for &(r, ry, rh) in &rows {
            for &(c, cx_, cw) in &cols {
                let text = self.wb.model.get_formatted_cell_value(sheet, r, c).unwrap_or_default();
                let style = self.wb.model.get_cell_style(sheet, r, c).ok();
                let fill = style.as_ref().and_then(|s| (s.fill.color != calc::types::Color::None).then(|| self.wb.model.resolve_color(&s.fill.color))).and_then(|s| parse_color(&s));
                let bordered = style.as_ref().is_some_and(|s| s.border.top.is_some() || s.border.bottom.is_some() || s.border.left.is_some() || s.border.right.is_some());
                if text.is_empty() && fill.is_none() && !grid_lines && !bordered {
                    continue;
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
        let sel = span(r1, r2, &rows).zip(span(c1, c2, &cols)).map(|((y0, y1), (x0, x1))| div().absolute().left(px(x0 - 1.)).top(px(y0 - 1.)).w(px(x1 - x0 + 1.)).h(px(y1 - y0 + 1.)).border_2().border_color(accent).when((r1, c1) != (r2, c2), |d| d.bg(fluent::accent_soft(Family::Sheet))));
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
            .children(editor)
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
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
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, _| v.dragging = false))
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
                .on_click(cx.listener(move |v, _, _, cx| v.select((1, c), (1_048_576, c), cx)))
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
                .on_click(cx.listener(move |v, _, _, cx| v.select((r, 1), (r, 16384), cx)))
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
