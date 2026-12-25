//! 分页预览: the sheet view mode (`sheetView view="pageBreakPreview"`, with
//! 页面布局 `pageLayout` kept as read) and the pages a sheet prints on, for
//! drawing page boundaries and numbers over the grid.

use crate::Workbook;
use crate::printing::Page;
use pureoffice_opc::xml::parse;
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode { #[default] Normal, PageBreakPreview, PageLayout }

/// What 分页预览 draws: the pages (numbered in order), and the rows /
/// columns starting a new page with whether that break is manual.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PagePreview { pub pages: Vec<Page>, pub rows: Vec<(i32, bool)>, pub cols: Vec<(i32, bool)>, pub fit: bool }

pub(crate) fn read_sheet(xml: &str) -> ViewMode {
    let mode = parse(xml).and_then(|root| Some(root.child("sheetViews")?.child("sheetView")?.attr("view")?.to_string()));
    match mode.as_deref() { Some("pageBreakPreview") => ViewMode::PageBreakPreview, Some("pageLayout") => ViewMode::PageLayout, _ => ViewMode::Normal }
}

/// IronCalc writes no `view`; ours goes back on the first sheet view.
pub(crate) fn apply(pkg: &mut pureoffice_opc::Package, wb: &Workbook) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let view = match wb.x.sheets.get(&name).map(|s| s.view).unwrap_or_default() { ViewMode::Normal => continue, ViewMode::PageBreakPreview => "pageBreakPreview", ViewMode::PageLayout => "pageLayout" };
        let Some(xml) = pkg.text(&part) else { continue };
        let Some(start) = xml.match_indices("<sheetView").map(|m| m.0).find(|&i| xml[i + 10..].starts_with([' ', '>', '/'])) else { continue };
        let (tag, end, closed) = crate::outline::start_tag(&xml, start);
        let tag = crate::outline::set_attr(&tag, "view", Some(view.to_string()));
        pkg.put(&part, format!("{}{tag}{}{}", &xml[..start], if closed { "/>" } else { ">" }, &xml[end..]), None);
    }
}

impl Workbook {
    pub fn view_mode(&self, sheet: u32) -> ViewMode { self.sheet_name(sheet).and_then(|n| self.x.sheets.get(&n)).map(|s| s.view).unwrap_or_default() }

    pub fn set_view_mode(&mut self, sheet: u32, mode: ViewMode) {
        if let Some(n) = self.sheet_name(sheet) { self.x.sheet_mut(&n).view = mode; }
    }

    /// The rows × columns that print: the used range, merges, 迷你图 cells
    /// and floating objects (charts, pictures, shapes).
    pub fn printed_extent(&self, sheet: u32) -> (i32, i32) {
        let Some(name) = self.sheet_name(sheet) else { return (0, 0) };
        let m = &self.model;
        let (mut rows, mut cols) = self.used(sheet);
        for l in self.x.sparklines.iter().filter(|g| g.sheet == name).flat_map(|g| &g.lines) { rows = rows.max(l.cell.0); cols = cols.max(l.cell.1); }
        for merge in m.get_merged_cells(sheet).unwrap_or_default() { rows = rows.max(merge.last_row()); cols = cols.max(merge.last_column()); }
        let rects: Vec<_> = self.charts.iter().filter(|c| c.sheet == name).filter_map(|c| self.chart_rect(c)).chain(self.x.drawings.iter().filter(|d| d.sheet == name).filter_map(|d| self.drawing_rect(d))).collect();
        let rightmost = rects.iter().map(|r| (r.x + r.width) as f32 * 0.75).fold(0., f32::max);
        let lowest = rects.iter().map(|r| (r.y + r.height) as f32 * 0.75).fold(0., f32::max);
        let hidden_c = |c: i32| m.get_model().is_column_hidden(sheet, c).unwrap_or(false);
        let hidden_r = |r: i32| m.get_model().is_row_hidden(sheet, r).unwrap_or(false);
        let mut cw: f32 = (1..=cols).map(|c| if hidden_c(c) { 0. } else { m.get_column_width(sheet, c).unwrap_or(90.) as f32 * 0.75 }).sum();
        let mut rh: f32 = (1..=rows).map(|r| if hidden_r(r) { 0. } else { m.get_row_height(sheet, r).unwrap_or(25.) as f32 * 0.75 }).sum();
        while cw < rightmost && cols < 16_384 { cols += 1; cw += m.get_column_width(sheet, cols).unwrap_or(90.) as f32 * 0.75; }
        while rh < lowest && rows < 1_048_576 { rows += 1; rh += m.get_row_height(sheet, rows).unwrap_or(25.) as f32 * 0.75; }
        (rows, cols)
    }

    /// The pages 分页预览 shows (the same pagination as printing).
    pub fn page_preview(&self, sheet: u32) -> PagePreview { self.page_preview_to(sheet, 0) }

    /// The same, with text running on as far as column `reach`.
    pub fn page_preview_to(&self, sheet: u32, reach: i32) -> PagePreview {
        let (r, c) = self.printed_extent(sheet);
        let c = c.max(reach);
        let layout = self.layout(sheet, r, c);
        let (rb, cb) = self.page_breaks(sheet);
        // A break is where one page goes on from another (not where an area starts).
        let below: HashSet<_> = layout.pages.iter().map(|p| (p.rows.1 + 1, p.cols)).collect();
        let beside: HashSet<_> = layout.pages.iter().map(|p| (p.cols.1 + 1, p.rows)).collect();
        let starts = |at: BTreeSet<i32>, manual: &[i32]| at.into_iter().map(|i| (i, manual.contains(&i))).collect();
        let rows = starts(layout.pages.iter().filter(|p| below.contains(&(p.rows.0, p.cols))).map(|p| p.rows.0).collect(), &rb);
        let cols = starts(layout.pages.iter().filter(|p| beside.contains(&(p.cols.0, p.rows))).map(|p| p.cols.0).collect(), &cb);
        PagePreview { pages: layout.pages, rows, cols, fit: self.page_setup(sheet).fit }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::{FileKind, Package};

    #[test]
    fn page_break_preview_mode_pages_and_breaks_round_trip() {
        let mut wb = Workbook::new("pages");
        for r in 1..=120 { wb.model.set_user_input(0, r, 1, &format!("{r}")).unwrap(); }
        wb.model.set_user_input(0, 1, 12, "wide").unwrap();
        let before = wb.page_preview(0);
        assert!(before.pages.len() >= 4 && before.rows.iter().all(|b| !b.1) && !before.cols.is_empty(), "{before:?}");
        // A manual break, then dragging an automatic one: both become manual.
        wb.insert_page_break(0, 20, 1);
        let auto = wb.page_preview(0).rows.iter().find(|b| !b.1).unwrap().0;
        wb.move_page_break(0, true, auto, auto - 3);
        let p = wb.page_preview(0);
        assert!(p.rows.contains(&(20, true)) && p.rows.contains(&(auto - 3, true)), "{p:?}");
        assert_eq!(p.pages[0].rows, (1, 19));
        wb.set_view_mode(0, ViewMode::PageBreakPreview);
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let xml = Package::read(&bytes).unwrap().text("xl/worksheets/sheet1.xml").unwrap();
        assert!(xml.contains("view=\"pageBreakPreview\"") && xml.contains("<rowBreaks"), "{xml}");
        let back = Workbook::open(&bytes, FileKind::Xlsx, "pages").unwrap();
        assert_eq!(back.view_mode(0), ViewMode::PageBreakPreview);
        assert_eq!(back.page_preview(0), p);
        // A picture past the data stretches the printed range.
        let mut back = back;
        back.set_view_mode(0, ViewMode::Normal);
        let xml = Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap().text("xl/worksheets/sheet1.xml").unwrap();
        assert!(!xml.contains("view=\"pageBreakPreview\""));
        let (_, cols) = back.printed_extent(0);
        let i = back.add_shape(0, crate::drawings::ShapeKind::Rect).unwrap();
        back.set_drawing_rect(i, crate::ChartRect { x: 2000., y: 10., width: 100., height: 40. }).unwrap();
        assert!(back.printed_extent(0).1 > cols);
        // 页面布局 is kept as read.
        let mut pkg = Package::read(&bytes).unwrap();
        pkg.put("xl/worksheets/sheet1.xml", pkg.text("xl/worksheets/sheet1.xml").unwrap().replace("pageBreakPreview", "pageLayout"), None);
        let layout = Workbook::open(&pkg.write(), FileKind::Xlsx, "pages").unwrap();
        assert_eq!(layout.view_mode(0), ViewMode::PageLayout);
        assert!(Package::read(&layout.save(FileKind::Xlsx).unwrap()).unwrap().text("xl/worksheets/sheet1.xml").unwrap().contains("view=\"pageLayout\""));
    }
}
