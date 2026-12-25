//! 文字溢出: text too long for its cell runs on over the empty cells beside
//! it, as in Excel. Shared by the grid and PDF export; no GPUI types.

use super::text::{self, Horizontal};
use pureoffice_sheet::{Workbook, calc::types::{Cell, CellType, HorizontalAlignment as H, MergedCell, Style}};

/// A cell's text reaching over the columns `first..=last`. It starts `x` from
/// the cell's left edge (negative: to the left of it).
#[derive(Clone, Debug, PartialEq)]
pub struct Spill { pub col: i32, pub first: i32, pub last: i32, pub x: f32 }

impl Spill {
    /// Whether the text crosses the edge between `col` and the next column.
    pub fn crosses(&self, col: i32) -> bool { self.first <= col && col < self.last }
}

/// The width of a cell's text in its style (bold too when its table style is).
pub type Measure<'a> = dyn Fn(&Style, bool, &str) -> f32 + 'a;

/// What a row's cells show: the text, and whether it is a formula (显示公式).
pub type Shown<'a> = dyn Fn(i32) -> (String, bool) + 'a;

/// The texts of `row` that reach out of their cell into the columns `view`,
/// in pixels scaled by `unit`. Cells with contents and merges stop them;
/// numbers, wrapped and filled text never leave their cell.
pub fn row_spills(wb: &Workbook, sheet: u32, row: i32, merges: &[MergedCell], view: (i32, i32), unit: f32, width: &dyn Fn(i32) -> f32, shown: &Shown, measure: &Measure) -> Vec<Spill> {
    let Ok(data) = wb.model.get_model().workbook.worksheet(sheet).map(|w| &w.sheet_data) else { return vec![] };
    // The contents in view, and the nearest on either side of it.
    let (mut taken, mut before, mut after) = (vec![], 0, 16_385);
    for (c, _) in data.cells_in_row_between(row, 1, 16_384).filter(|(_, cell)| !matches!(**cell, Cell::EmptyCell { .. })) {
        if c < view.0 { before = before.max(c); } else if c > view.1 { after = after.min(c); } else { taken.push((c, c, true)); }
    }
    if before > 0 { taken.push((before, before, true)); }
    if after < 16_385 { taken.push((after, after, true)); }
    taken.retain(|t| !merges.iter().any(|m| row >= m.row && row <= m.last_row() && t.0 >= m.column && t.0 <= m.last_column()));
    taken.extend(merges.iter().filter(|m| row >= m.row && row <= m.last_row()).map(|m| (m.column, m.last_column(), false)));
    taken.sort_unstable();
    let formulas = wb.show_formulas(sheet);
    let mut out = vec![];
    for (i, &(col, _, single)) in taken.iter().enumerate() {
        let free = (if i == 0 { 1 } else { taken[i - 1].1 + 1 }, taken.get(i + 1).map_or(16_384, |t| t.0 - 1));
        if !single || free == (col, col) { continue; }
        let Some(cell) = data.cell(row, col).filter(|c| c.get_type() == CellType::Text || formulas && c.has_formula()) else { continue };
        let own = width(col);
        if own <= 0. { continue; }
        let Ok(ext) = wb.model.get_extended_cell_style(sheet, row, col) else { continue };
        let alignment = ext.style.alignment.as_ref();
        if ext.icon.is_some() || alignment.is_some_and(|a| a.wrap_text || matches!(a.horizontal, H::Fill | H::Justify | H::Distributed)) { continue; }
        let (text, formula) = shown(col);
        if text.is_empty() || !formula && cell.get_type() != CellType::Text { continue; }
        let text = text::single_line(text);
        let pad = 3. * unit;
        // No character is wider than this, so most text needs no measuring.
        if text.chars().count() as f32 * text::font_px(ext.style.font.sz) * unit * 1.5 + 2. * pad <= own { continue; }
        let need = measure(&ext.style, wb.table_paint(sheet, row, col).is_some_and(|p| p.bold), &text);
        let over = need + 2. * pad - own;
        if over <= 0.5 { continue; }
        let (mut left, mut right, x) = match text::horizontal(alignment, Some(CellType::Text)) {
            Horizontal::Left => (0., over, pad),
            Horizontal::Right => (over, 0., own - pad - need),
            Horizontal::Center => (over / 2., over / 2., (own - need) / 2.),
        };
        let (mut first, mut last) = (col, col);
        while left > 0. && first > free.0 { first -= 1; left -= width(first); }
        while right > 0. && last < free.1 { last += 1; right -= width(last); }
        if (first, last) != (col, col) && first <= view.1 && last >= view.0 { out.push(Spill { col, first, last, x }); }
    }
    out
}

/// A cell's column width in pixels, 0 when hidden.
pub fn column_width(wb: &Workbook, sheet: u32, col: i32) -> f32 {
    if wb.model.get_model().is_column_hidden(sheet, col).unwrap_or(false) { 0. } else { wb.model.get_column_width(sheet, col).unwrap_or(90.) as f32 }
}

/// What a cell shows: its value, or its formula with 显示公式 (one hidden on a
/// protected sheet stays hidden).
pub fn shown(wb: &Workbook, sheet: u32, row: i32, col: i32) -> (String, bool) {
    if wb.show_formulas(sheet)
        && let Some(f) = wb.model.get_cell_content(sheet, row, col).ok().filter(|t| t.starts_with('=') && !(wb.sheet_protection(sheet).is_some() && wb.cell_lock(sheet, row, col).hidden)) { return (f, true); }
    (wb.model.get_formatted_cell_value(sheet, row, col).unwrap_or_default(), false)
}

/// The last column text runs on into past column `cols`, for the pages a
/// sheet prints on; `cols` when none does.
pub fn reach(wb: &Workbook, sheet: u32, cols: i32, measure: &Measure) -> i32 {
    let Ok(ws) = wb.model.get_model().workbook.worksheet(sheet) else { return cols };
    let hidden: std::collections::HashSet<i32> = ws.rows.iter().filter(|r| r.hidden).map(|r| r.r).collect();
    let merges = wb.model.get_merged_cells(sheet).unwrap_or_default();
    ws.sheet_data.rows().into_iter().filter(|r| !hidden.contains(r)).flat_map(|r| row_spills(wb, sheet, r, &merges, (cols + 1, 16_384), 1., &|c| column_width(wb, sheet, c), &|c| shown(wb, sheet, r, c), measure)).map(|s| s.last).fold(cols, i32::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_sheet::calc::types::Alignment;

    fn sheet(cells: &[(i32, i32, &str)]) -> Workbook {
        let mut wb = Workbook::new("Spill");
        for &(r, c, t) in cells { wb.model.set_user_input(0, r, c, t).unwrap(); }
        wb
    }
    /// Ten pixels a character, in the default 90-pixel columns.
    fn spills(wb: &Workbook, row: i32, view: (i32, i32)) -> Vec<(i32, i32, i32, f32)> {
        let merges = wb.model.get_merged_cells(0).unwrap();
        row_spills(wb, 0, row, &merges, view, 1., &|c| column_width(wb, 0, c), &|c| shown(wb, 0, row, c), &|_, _, t| t.chars().count() as f32 * 10.).into_iter().map(|s| (s.col, s.first, s.last, s.x)).collect()
    }
    fn align(wb: &mut Workbook, row: i32, col: i32, h: H, wrap: bool) {
        let mut st = wb.model.get_cell_style(0, row, col).unwrap();
        st.alignment = Some(Alignment { horizontal: h, wrap_text: wrap, ..Default::default() });
        wb.model.set_selected_cell(row, col).unwrap();
        wb.model.on_paste_styles(&[vec![st]]).unwrap();
    }

    #[test]
    fn long_text_runs_over_empty_cells_only() {
        let wb = sheet(&[(1, 6, "Formula witness"), (2, 1, "Formula witness"), (2, 2, "x"), (3, 1, "A text long enough for three"), (3, 3, "x"), (4, 1, "short"), (5, 1, "1234567890123456789")]);
        assert_eq!(spills(&wb, 1, (1, 10)), [(6, 6, 7, 3.)], "over the empty G1");
        assert_eq!(spills(&wb, 2, (1, 10)), [], "B2 is taken");
        assert_eq!(spills(&wb, 3, (1, 10)), [(1, 1, 2, 3.)], "as far as C3");
        assert_eq!(spills(&wb, 4, (1, 10)), []);
        assert_eq!(spills(&wb, 5, (1, 10)), [], "a number stays in its cell");
        // Scrolled: the cell is out of view, its text still reaches in.
        assert_eq!(spills(&wb, 1, (7, 12)), [(6, 6, 7, 3.)]);
        assert_eq!(spills(&wb, 1, (8, 12)), []);
        assert_eq!(reach(&wb, 0, 6, &|_, _, t| t.chars().count() as f32 * 10.), 7);
        assert_eq!(reach(&wb, 0, 6, &|_, _, t| t.chars().count() as f32), 6);
    }

    #[test]
    fn alignment_wrap_and_merges_decide_where_text_runs() {
        let mut wb = sheet(&[(1, 3, "Formula witness"), (2, 3, "Formula witness"), (3, 3, "Formula witness"), (4, 3, "Formula witness"), (5, 3, "Formula witness")]);
        align(&mut wb, 1, 3, H::Right, false);
        align(&mut wb, 2, 3, H::Center, false);
        align(&mut wb, 3, 3, H::Left, true);
        align(&mut wb, 4, 3, H::Fill, false);
        assert_eq!(spills(&wb, 1, (1, 10)), [(3, 2, 3, -63.)]);
        assert_eq!(spills(&wb, 2, (1, 10)), [(3, 2, 4, -30.)]);
        assert_eq!((spills(&wb, 3, (1, 10)), spills(&wb, 4, (1, 10))), (vec![], vec![]), "wrapped and filled text");
        wb.model.merge_cells(&pureoffice_sheet::calc::expressions::types::Area { sheet: 0, row: 5, column: 4, width: 2, height: 1 }).unwrap();
        assert_eq!(spills(&wb, 5, (1, 10)), [], "a merge beside it");
        // Formatting alone doesn't stop text, and a hidden column takes none of it.
        align(&mut wb, 1, 2, H::Center, false);
        wb.model.set_columns_hidden(0, 2, 2, true).unwrap();
        assert_eq!(spills(&wb, 1, (1, 10)), [(3, 1, 3, -63.)]);
    }

    #[gpui::test]
    fn the_grid_draws_text_over_empty_cells(cx: &mut gpui::TestAppContext) {
        use gpui::{px, size};
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let wb = sheet(&[(1, 6, "Formula witness"), (2, 6, "Formula witness"), (2, 7, "x")]);
        let (view, cx) = cx.add_window_view(|window, cx| super::super::SheetView::build(wb, None, "spill".into(), window, cx));
        cx.simulate_resize(size(px(1200.), px(700.)));
        let draw = |cx: &mut gpui::VisualTestContext| cx.update(|window, app| { window.refresh(); window.draw(app).clear() });
        draw(cx);
        let b = cx.debug_bounds("sheet-spill-1-6").expect("F1 runs on");
        assert_eq!(b.size.width, px(180.));
        assert!(cx.debug_bounds("sheet-spill-2-6").is_none(), "F2 stops at G2");
        // Scrolled past F, the rest of it still shows in G.
        view.update(cx, |v, cx| { v.wb.model.set_top_left_visible_cell(1, 7).unwrap(); cx.notify(); });
        draw(cx);
        assert_eq!(cx.debug_bounds("sheet-spill-1-6").unwrap().size.width, px(90.));
    }
}
