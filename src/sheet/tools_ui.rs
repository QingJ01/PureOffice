//! 数据 › 自定义排序 / 分列 / 删除重复项 over `pureoffice_sheet::tools`;
//! each applies as one history step.

use super::*;
use calc::cell::CellValue;
use pureoffice_sheet::{SortKey, Split};

pub struct SortDialog {
    pub sheet: u32,
    pub range: (i32, i32, i32, i32),
    pub header: bool,
    pub keys: Vec<SortKey>,
    pub error: Option<SharedString>,
}

pub struct SplitDialog {
    pub sheet: u32,
    pub column: i32,
    pub rows: (i32, i32),
    pub fixed: bool,
    /// Tab, comma, semicolon, space.
    pub delims: [bool; 4],
    pub other: Entity<TextField>,
    pub merge: bool,
    /// 固定宽度: break positions, "4, 6".
    pub breaks: Entity<TextField>,
    pub error: Option<SharedString>,
    /// Whether the last split asked about replaces data on its right.
    over: std::cell::RefCell<Option<(Split, bool)>>,
}

pub struct DedupeDialog {
    pub sheet: u32,
    pub range: (i32, i32, i32, i32),
    pub header: bool,
    pub columns: Vec<bool>,
    pub error: Option<SharedString>,
}

const DELIMS: [(&str, &str, char); 4] = [("Tab 键", "Tab", '\t'), ("逗号", "Comma", ','), ("分号", "Semicolon", ';'), ("空格", "Space", ' ')];

fn range_text((r1, c1, r2, c2): (i32, i32, i32, i32)) -> String {
    format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2)
}

impl SplitDialog {
    fn split(&self, cx: &App) -> Result<Split, &'static str> {
        if self.fixed {
            let mut at = vec![];
            for part in self.breaks.read(cx).text.split([',', '，', ' ']).filter(|p| !p.trim().is_empty()) {
                at.push(part.trim().parse::<usize>().ok().filter(|v| *v > 0).ok_or("breaks")?);
            }
            if at.is_empty() { return Err("breaks") }
            at.sort_unstable();
            at.dedup();
            Ok(Split::Fixed(at))
        } else {
            let mut chars: Vec<char> = DELIMS.iter().zip(self.delims).filter(|(_, on)| *on).map(|(d, _)| d.2).collect();
            chars.extend(self.other.read(cx).text.chars().take(1));
            if chars.is_empty() { return Err("delims") }
            Ok(Split::Delimited { chars, merge: self.merge })
        }
    }

    /// Whether any row's fields land on data; looked up once per setting.
    fn overwrites(&self, wb: &pureoffice_sheet::Workbook, split: &Split) -> bool {
        let mut last = self.over.borrow_mut();
        if let Some((s, over)) = &*last && s == split { return *over }
        let over = wb.split_overwrites(self.sheet, self.column, self.rows, split);
        *last = Some((split.clone(), over));
        over
    }
}

impl SheetView {
    /// The rectangle a data tool works on: the selection (cut to the used
    /// range), or the current region around a single selected cell.
    fn data_range(&self) -> Option<(i32, i32, i32, i32)> {
        let sheet = self.sheet();
        let (r1, c1, r2, c2) = self.wb.selection();
        let (ur, uc) = self.wb.used(sheet);
        if ur == 0 { return None }
        // A single cell, or one column inside a wider table, means the
        // whole table (the default of the expand-selection prompt).
        let g = self.wb.region(sheet, r1, c1);
        let inside = g.0 <= r1 && r2.min(ur) <= g.2 && g.1 <= c1 && c2 <= g.3;
        let r = if (r1, c1) == (r2, c2) || (c1 == c2 && inside && g.3 > g.1) { g } else { (r1, c1, r2.min(ur), c2.min(uc)) };
        (r.0 <= r.2 && r.1 <= r.3).then_some(r)
    }

    /// Excel's guess: a first row of text over a row with numbers, or a
    /// bold first row, is a header.
    fn guess_header(&self, sheet: u32, (r1, c1, r2, c2): (i32, i32, i32, i32)) -> bool {
        if r2 <= r1 { return false }
        let m = self.wb.model.get_model();
        let text_top = (c1..=c2).all(|c| matches!(m.get_cell_value_by_index(sheet, r1, c), Ok(CellValue::String(_))));
        let numbers_below = (c1..=c2).any(|c| matches!(m.get_cell_value_by_index(sheet, r1 + 1, c), Ok(CellValue::Number(_))));
        let bold = (c1..=c2).all(|c| self.wb.model.get_cell_style(sheet, r1, c).is_ok_and(|s| s.font.b));
        text_top && (numbers_below || bold)
    }

    fn column_label(&self, sheet: u32, top: i32, header: bool, c: i32) -> String {
        let title = if header { self.wb.model.get_formatted_cell_value(sheet, top, c).unwrap_or_default() } else { String::new() };
        if title.trim().is_empty() { format!("{} {}", crate::settings::tr("列", "Column"), column_name(c)) } else { format!("{} · {}", column_name(c), title.trim()) }
    }

    fn no_data(&mut self, cx: &mut Context<Self>) {
        self.note = Some(crate::settings::tr("请先选择包含数据的区域", "Select a range with data first").into());
        cx.notify();
    }

    // ---- 自定义排序 ----

    pub fn open_sort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Sort, cx) { return; }
        if self.dlg.is_some() { return }
        if !self.settle(cx) { return }
        let Some(range) = self.data_range() else { return self.no_data(cx) };
        let sheet = self.sheet();
        // The table around one unlocked cell may hold locked ones.
        if self.refuse_area(range, cx) { return }
        let header = self.guess_header(sheet, range);
        let column = self.cursor().1.clamp(range.1, range.3);
        self.dlg = Some(Dlg::Sort(SortDialog { sheet, range, header, keys: vec![SortKey { column, desc: false }], error: None }));
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn apply_sort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Sort(d)) = &self.dlg else { return };
        let (sheet, range, header, keys) = (d.sheet, d.range, d.header, d.keys.clone());
        match self.wb.sort_by_keys(sheet, range, &keys, header) {
            Ok(()) => { self.close_dlg(window, cx); self.changed(cx) }
            Err(e) => { if let Some(Dlg::Sort(d)) = &mut self.dlg { d.error = Some(errors::tool(&e)); } cx.notify(); }
        }
    }

    pub(super) fn sort_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::Sort(d)) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let (r1, c1, _, c2) = d.range;
        let n = d.keys.len();
        let levels = d.keys.iter().enumerate().map(|(i, k)| {
            let step = |delta: i32| cx.listener(move |v: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                if let Some(Dlg::Sort(d)) = &mut v.dlg { let k = &mut d.keys[i]; k.column = if k.column + delta < c1 { c2 } else if k.column + delta > c2 { c1 } else { k.column + delta }; d.error = None; }
                cx.notify();
            });
            let order = [(false, "升序", "Ascending"), (true, "降序", "Descending")].into_iter().map(|(desc, zh, en)| crate::fd::segment(("sort-order", i * 2 + desc as usize), tr(zh, en), k.desc == desc, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::Sort(d)) = &mut v.dlg { d.keys[i].desc = desc; } cx.notify(); })).into_any_element()).collect::<Vec<_>>();
            div().flex().items_center().gap(px(8.))
                .child(div().w(px(72.)).flex_none().text_size(px(13.)).child(if i == 0 { tr("主要关键字", "Sort by") } else { tr("次要关键字", "Then by") }))
                .child(crate::fd::icon_button(("sort-prev", i), "chevron_up", "Previous column").on_click(step(-1)))
                .child(div().w(px(150.)).h(px(28.)).px(px(8.)).flex().items_center().rounded(px(4.)).border_1().border_color(fluent::stroke()).text_size(px(13.)).overflow_hidden().whitespace_nowrap().child(self.column_label(d.sheet, r1, d.header, k.column)))
                .child(crate::fd::icon_button(("sort-next", i), "chevron_down", "Next column").on_click(step(1)))
                .child(crate::fd::segments().children(order))
                .when(n > 1, |e| e.child(crate::fd::icon_button(("sort-del", i), "dismiss", "Delete level").on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::Sort(d)) = &mut v.dlg { d.keys.remove(i); } cx.notify(); }))))
                .into_any_element()
        }).collect::<Vec<_>>();
        div().flex().flex_col().gap(px(10.))
            .child(div().flex().items_center().gap(px(16.))
                .child(crate::fd::subtle("sort-add", "add", tr("添加条件", "Add level")).on_click(cx.listener(|v, _, _, cx| {
                    if let Some(Dlg::Sort(d)) = &mut v.dlg && d.keys.len() < 64 { let c = d.keys.last().map_or(d.range.1, |k| (k.column + 1).min(d.range.3)); d.keys.push(SortKey { column: c, desc: false }); }
                    cx.notify();
                })))
                .child(crate::fd::checkbox("sort-header", tr("数据包含标题", "My data has headers"), d.header, Family::Sheet).on_click(cx.listener(|v, _, _, cx| { if let Some(Dlg::Sort(d)) = &mut v.dlg { d.header = !d.header; } cx.notify(); }))))
            .children(levels)
            .child(crate::fd::hint(format!("{}{}", tr("排序区域：", "Range: "), range_text(d.range))))
            .when_some(d.error.clone(), |e, error| e.child(crate::fd::error(error)))
            .into_any_element()
    }

    // ---- 分列 ----

    pub fn open_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Cells, cx) { return; }
        if self.dlg.is_some() { return }
        if !self.settle(cx) { return }
        let sheet = self.sheet();
        let (r1, c1, r2, c2) = self.wb.selection();
        if c1 != c2 { self.note = Some(crate::settings::tr("分列一次只能处理一列", "Text to columns works on one column at a time").into()); cx.notify(); return; }
        let (ur, _) = self.wb.used(sheet);
        let rows = if r1 == r2 { let g = self.wb.region(sheet, r1, c1); (g.0, g.2) } else { (r1, r2.min(ur.max(r1))) };
        let mk = |v: &mut Self, ph: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            let f = cx.new(|cx| TextField::new(ph, cx));
            v._subs.push(cx.subscribe_in(&f, window, |v, _, ev: &TextFieldEvent, w, cx| match ev {
                TextFieldEvent::Submit => v.apply_split(w, cx),
                TextFieldEvent::Cancel => v.close_dlg(w, cx),
                TextFieldEvent::Changed => { if let Some(Dlg::Split(d)) = &mut v.dlg { d.error = None; } cx.notify(); }
                _ => {}
            }));
            f
        };
        let other = mk(self, "", window, cx);
        other.update(cx, |f, _| f.max_len = Some(1));
        let breaks = mk(self, "4, 8", window, cx);
        let sample = self.wb.model.get_cell_content(sheet, rows.0, c1).unwrap_or_default();
        let delims = [sample.contains('\t'), sample.contains(','), sample.contains(';'), false];
        let delims = if delims.iter().any(|d| *d) { delims } else { [false, true, false, false] };
        self.dlg = Some(Dlg::Split(SplitDialog { sheet, column: c1, rows, fixed: false, delims, other, merge: false, breaks, error: None, over: Default::default() }));
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn apply_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Split(d)) = &self.dlg else { return };
        let split = match d.split(cx) {
            Ok(s) => s,
            Err(which) => {
                if let Some(Dlg::Split(d)) = &mut self.dlg { d.error = Some(if which == "breaks" { crate::settings::tr("请输入分列位置，如 4, 8。", "Enter break positions, such as 4, 8.") } else { crate::settings::tr("请至少选择一种分隔符号。", "Choose at least one delimiter.") }.into()); }
                cx.notify();
                return;
            }
        };
        let (sheet, column, rows) = (d.sheet, d.column, d.rows);
        match self.wb.text_to_columns(sheet, column, rows, &split) {
            Ok(_) => { self.close_dlg(window, cx); self.changed(cx) }
            Err(e) => { if let Some(Dlg::Split(d)) = &mut self.dlg { d.error = Some(errors::tool(&e)); } cx.notify(); }
        }
    }

    pub(super) fn split_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::Split(d)) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let modes = [(false, "分隔符号", "Delimited"), (true, "固定宽度", "Fixed width")].into_iter().map(|(fixed, zh, en)| crate::fd::segment(("split-mode", fixed as usize), tr(zh, en), d.fixed == fixed, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::Split(d)) = &mut v.dlg { d.fixed = fixed; d.error = None; } cx.notify(); })).into_any_element()).collect::<Vec<_>>();
        let options = if d.fixed {
            crate::fd::field(tr("分列位置（字符数，用逗号分隔）", "Break after characters (comma separated)"), crate::fd::input(&d.breaks).w(px(200.))).into_any_element()
        } else {
            let checks = DELIMS.iter().enumerate().map(|(i, (zh, en, _))| crate::fd::checkbox(("split-delim", i), tr(zh, en), d.delims[i], Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::Split(d)) = &mut v.dlg { d.delims[i] = !d.delims[i]; d.error = None; } cx.notify(); })).into_any_element()).collect::<Vec<_>>();
            div().flex().flex_col().gap(px(8.))
                .child(div().flex().flex_wrap().items_center().gap_x(px(16.)).gap_y(px(6.)).children(checks)
                    .child(div().flex().items_center().gap(px(6.)).text_size(px(13.)).child(tr("其他", "Other")).child(crate::fd::input(&d.other).w(px(48.)))))
                .child(crate::fd::checkbox("split-merge", tr("连续分隔符号视为单个处理", "Treat consecutive delimiters as one"), d.merge, Family::Sheet).on_click(cx.listener(|v, _, _, cx| { if let Some(Dlg::Split(d)) = &mut v.dlg { d.merge = !d.merge; } cx.notify(); })))
                .into_any_element()
        };
        // Preview: the first rows as they will split, and whether cells to
        // the right get overwritten.
        let split = d.split(cx).ok();
        let sample: Vec<Vec<String>> = (d.rows.0..=d.rows.1.min(d.rows.0 + 5)).map(|r| {
            match (&split, self.wb.split_source(d.sheet, r, d.column)) {
                (Some(sp), Some(t)) => pureoffice_sheet::tools::split_text(&t, sp),
                (_, Some(t)) => vec![t],
                _ => vec![self.wb.model.get_cell_content(d.sheet, r, d.column).unwrap_or_default()],
            }
        }).collect();
        let width = sample.iter().map(Vec::len).max().unwrap_or(1);
        let overwrite = split.as_ref().is_some_and(|s| d.overwrites(&self.wb, s));
        let grid = div().id("split-preview").max_h(px(150.)).overflow_y_scroll().border_1().border_color(fluent::divider()).rounded(px(4.)).text_size(px(12.)).children(sample.into_iter().enumerate().map(|(i, row)| {
            div().id(("split-row", i)).flex().border_b_1().border_color(fluent::divider()).children((0..width).map(|j| div().w(px(90.)).flex_none().px(px(6.)).py(px(3.)).border_r_1().border_color(fluent::divider()).overflow_hidden().whitespace_nowrap().child(row.get(j).cloned().unwrap_or_default())))
        }));
        div().flex().flex_col().gap(px(10.))
            .child(div().flex().child(crate::fd::segments().children(modes)))
            .child(options)
            .child(crate::fd::field(tr("数据预览", "Preview"), grid))
            .when(overwrite, |e| e.child(crate::fd::message(crate::fd::Tone::Warning, tr("右侧单元格中已有数据，分列结果将覆盖它们。", "Cells to the right already hold data; the split fields will replace it.")).debug_selector(|| "split-overwrite".to_string())))
            .child(crate::fd::hint(format!("{}{}{}:{}{}", tr("分列区域：", "Range: "), column_name(d.column), d.rows.0, column_name(d.column), d.rows.1)))
            .when_some(d.error.clone(), |e, error| e.child(crate::fd::error(error)))
            .into_any_element()
    }

    // ---- 删除重复项 ----

    pub fn open_dedupe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Cells, cx) { return; }
        if self.dlg.is_some() { return }
        if !self.settle(cx) { return }
        let Some(range) = self.data_range() else { return self.no_data(cx) };
        let sheet = self.sheet();
        // The table around one unlocked cell may hold locked ones.
        if self.refuse_area(range, cx) { return }
        let header = self.guess_header(sheet, range);
        self.dlg = Some(Dlg::Dedupe(DedupeDialog { sheet, range, header, columns: vec![true; (range.3 - range.1 + 1) as usize], error: None }));
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn apply_dedupe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Dedupe(d)) = &self.dlg else { return };
        let columns: Vec<i32> = d.columns.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| d.range.1 + i as i32).collect();
        let (sheet, range, header) = (d.sheet, d.range, d.header);
        match self.wb.remove_duplicates(sheet, range, &columns, header) {
            Ok((removed, kept)) => {
                self.close_dlg(window, cx);
                self.note = Some(if removed == 0 { crate::settings::tr("未发现重复值", "No duplicate values found").to_string() } else { format!("{} {removed} {}{kept} {}", crate::settings::tr("已删除", "Removed"), crate::settings::tr("个重复值，保留 ", "duplicate rows; "), crate::settings::tr("个唯一值", "unique rows remain")) }.into());
                if removed > 0 { self.changed(cx) } else { cx.notify() }
            }
            Err(e) => { if let Some(Dlg::Dedupe(d)) = &mut self.dlg { d.error = Some(errors::tool(&e)); } cx.notify(); }
        }
    }

    pub(super) fn dedupe_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::Dedupe(d)) = &self.dlg else { return div().into_any_element() };
        let tr = crate::settings::tr;
        let checks = d.columns.iter().enumerate().map(|(i, on)| {
            crate::fd::checkbox(("dedupe-col", i), self.column_label(d.sheet, d.range.0, d.header, d.range.1 + i as i32), *on, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::Dedupe(d)) = &mut v.dlg { d.columns[i] = !d.columns[i]; d.error = None; } cx.notify(); })).into_any_element()
        }).collect::<Vec<_>>();
        let all = |on: bool| cx.listener(move |v: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| { if let Some(Dlg::Dedupe(d)) = &mut v.dlg { d.columns.iter_mut().for_each(|c| *c = on); } cx.notify(); });
        div().flex().flex_col().gap(px(10.))
            .child(div().flex().items_center().gap(px(8.))
                .child(crate::fd::secondary("dedupe-all", tr("全选", "Select all")).on_click(all(true)))
                .child(crate::fd::secondary("dedupe-none", tr("取消全选", "Unselect all")).on_click(all(false)))
                .child(div().flex_1())
                .child(crate::fd::checkbox("dedupe-header", tr("数据包含标题", "My data has headers"), d.header, Family::Sheet).on_click(cx.listener(|v, _, _, cx| { if let Some(Dlg::Dedupe(d)) = &mut v.dlg { d.header = !d.header; } cx.notify(); }))))
            .child(crate::fd::field(tr("按以下列比较", "Compare columns"), div().id("dedupe-cols").max_h(px(200.)).overflow_y_scroll().flex().flex_col().gap(px(6.)).children(checks)))
            .child(crate::fd::hint(format!("{}{}{}", tr("区域：", "Range: "), range_text(d.range), tr("。保留每组重复值中的第一行。", ". The first row of each duplicate set is kept."))))
            .when_some(d.error.clone(), |e, error| e.child(crate::fd::error(error)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::range_text;

    #[test]
    fn range_labels_read_like_the_name_box() {
        assert_eq!(range_text((1, 1, 20, 4)), "A1:D20");
    }

    /// A dialog without text fields keeps focus in the sheet: typing does
    /// not reach the cell and Esc closes it. A single column inside a table
    /// sorts the whole table.
    /// A sort merged cells stop says so and leaves no step to undo.
    #[gpui::test]
    fn a_refused_sort_says_why_and_records_nothing(cx: &mut gpui::TestAppContext) {
        use super::super::{Dlg, SheetView};
        let mut wb = pureoffice_sheet::Workbook::new("Merged");
        wb.fill(0, &[vec!["2".into(), "标题".into(), String::new()], vec!["1".into(), "乙".into(), "不能丢".into()]]).unwrap();
        wb.model.merge_cells(&pureoffice_sheet::calc::expressions::types::Area { sheet: 0, row: 1, column: 2, width: 2, height: 1 }).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "Merged".into(), window, cx));
        cx.update(|w, a| view.update(a, |v, cx| {
            let why = super::errors::tool(pureoffice_sheet::tools::MERGED);
            v.wb.select((1, 1), (2, 3));
            v.sort(false, cx);
            assert_eq!(v.note, Some(why.clone()));
            v.open_sort(w, cx);
            v.apply_sort(w, cx);
            let Some(Dlg::Sort(d)) = &v.dlg else { panic!("the dialog stays open") };
            assert_eq!(d.error, Some(why));
            assert_eq!([(1, 1), (2, 1), (2, 3)].map(|(r, c)| v.wb.model.get_formatted_cell_value(0, r, c).unwrap()), ["2", "1", "不能丢"]);
            assert!(!v.history.can_undo());
        }));
    }

    /// 分列 warns about data a row below the preview would replace, and only
    /// about data that is really in the way.
    #[gpui::test]
    fn split_warns_about_rows_below_the_preview(cx: &mut gpui::TestAppContext) {
        use super::super::{Dlg, SheetView};
        let mut wb = pureoffice_sheet::Workbook::new("Split");
        for r in 1..=6 { wb.model.set_user_input(0, r, 1, "one").unwrap(); wb.model.set_user_input(0, r, 2, "beside").unwrap(); }
        wb.model.set_user_input(0, 7, 1, "left,right").unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "Split".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
        let semicolon = [false, false, true, false];
        // The one that warns comes last: bounds outlive the frame they are from.
        for (b7, delims, warns) in [("", None, false), ("important", Some(semicolon), false), ("important", None, true)] {
            cx.update(|w, a| view.update(a, |v, cx| {
                v.wb.model.set_user_input(0, 7, 2, b7).unwrap();
                v.wb.select((1, 1), (7, 1));
                v.open_split(w, cx);
                let Some(Dlg::Split(d)) = &mut v.dlg else { panic!("no dialog") };
                if let Some(on) = delims { d.delims = on; }
            }));
            cx.update(|w, a| w.draw(a).clear());
            assert_eq!(cx.debug_bounds("split-overwrite").is_some(), warns, "{b7:?} {delims:?}");
            // Another delimiter in the same dialog asks again.
            cx.update(|w, a| view.update(a, |v, cx| {
                let Some(Dlg::Split(d)) = &mut v.dlg else { panic!("no dialog") };
                for on in [semicolon, [false, true, false, false]] {
                    d.delims = on;
                    assert_eq!(d.overwrites(&v.wb, &d.split(cx).unwrap()), on != semicolon && !b7.is_empty());
                }
                v.close_dlg(w, cx);
            }));
        }
    }

    #[gpui::test]
    fn field_less_dialogs_swallow_typing_and_close_on_escape(cx: &mut gpui::TestAppContext) {
        use super::super::{Dlg, SheetView};
        use gpui::{px, size};
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let mut wb = pureoffice_sheet::Workbook::new("Dialogs");
        wb.fill(0, &[vec!["Name".into(), "Qty".into()], vec!["b".into(), "2".into()], vec!["a".into(), "1".into()]]).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "Dialogs".into(), window, cx));
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|w, a| w.draw(a).clear());
        cx.update(|w, a| view.update(a, |v, cx| { v.wb.select((2, 2), (3, 2)); v.open_sort(w, cx); }));
        cx.update(|w, a| w.draw(a).clear());
        view.update(cx, |v, _| { let Some(Dlg::Sort(d)) = &v.dlg else { panic!("sort dialog missing") }; assert_eq!(d.range, (1, 1, 3, 2)); assert!(d.header); });
        cx.simulate_input("x");
        cx.simulate_keystrokes("escape");
        cx.update(|w, a| w.draw(a).clear());
        view.update(cx, |v, _| {
            assert!(v.dlg.is_none(), "Esc closes the dialog");
            assert_eq!(v.wb.model.get_formatted_cell_value(0, 2, 2).unwrap(), "2", "typing did not reach the cell");
            assert_eq!(v.mode, super::super::Mode::Ready);
        });
    }
}
