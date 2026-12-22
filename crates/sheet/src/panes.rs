//! 拆分窗口: a top / left pane that scrolls on its own. At run time it rides
//! on IronCalc's frozen-pane counts (the pane's size) plus the first row /
//! column it shows; the main pane scrolls as the sheet's view does. In the
//! file it is `<pane state="split">` (sizes in twips) with each pane's first
//! cell, which IronCalc neither reads nor writes.

use crate::{Workbook, column_name};
use pureoffice_opc::xml::parse;

/// The split pane shows `rows` rows from `top` and `cols` columns from `left`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Split { pub top: i32, pub left: i32, pub rows: i32, pub cols: i32 }

/// Pixels → twips (0.75 pt per pixel, 20 twips per point).
const TWIPS: f64 = 15.;

/// `<pane state="split">` of the first sheet view: the split, and the main
/// pane's first row and column.
pub(crate) fn read_sheet(xml: &str, model: &crate::UserModel, sheet: u32) -> Option<(Split, (i32, i32))> {
    let root = parse(xml)?;
    let view = root.child("sheetViews")?.child("sheetView")?;
    let pane = view.child("pane")?;
    if pane.attr("state").is_some_and(|s| s != "split") { return None }
    let (top, left) = view.attr("topLeftCell").and_then(crate::autofilter::cell_ref).unwrap_or((1, 1));
    let tw = |k: &str| pane.attr(k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.);
    let count = |limit: f64, start: i32, rows: bool| -> i32 {
        if limit <= 0. { return 0 }
        let (mut sum, mut n) = (0., 0);
        while sum * TWIPS < limit - 1. && n < 500 {
            let i = start + n;
            sum += if rows { model.get_row_height(sheet, i).unwrap_or(20.) } else { model.get_column_width(sheet, i).unwrap_or(90.) };
            n += 1;
        }
        n.max(1)
    };
    let s = Split { top, left, rows: count(tw("ySplit"), top, true), cols: count(tw("xSplit"), left, false) };
    let main = pane.attr("topLeftCell").and_then(crate::autofilter::cell_ref).unwrap_or(((s.top + s.rows).min(1_048_576), (s.left + s.cols).min(16_384)));
    (s.rows > 0 || s.cols > 0).then_some((s, main))
}

/// Saving: the frozen pane IronCalc wrote becomes the split pane.
pub(crate) fn apply(pkg: &mut pureoffice_opc::Package, wb: &Workbook) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let Some(s) = wb.x.sheets.get(&name).and_then(|x| x.split) else { continue };
        let Some(sheet) = wb.sheet_names().iter().position(|n| *n == name) else { continue };
        let Some(mut xml) = pkg.text(&part) else { continue };
        let Some(start) = xml.match_indices("<sheetView").map(|m| m.0).find(|&i| xml[i + 10..].starts_with([' ', '>', '/'])) else { continue };
        let (tag, end, closed) = crate::outline::start_tag(&xml, start);
        let px = |rows: bool, from: i32, n: i32| -> f64 { (from..from + n).map(|i| if rows { wb.model.get_row_height(sheet as u32, i).unwrap_or(20.) } else { wb.model.get_column_width(sheet as u32, i).unwrap_or(90.) }).sum::<f64>() * TWIPS };
        let mut pane = String::from("<pane");
        if s.cols > 0 { pane += &format!(" xSplit=\"{}\"", px(false, s.left, s.cols).round()); }
        if s.rows > 0 { pane += &format!(" ySplit=\"{}\"", px(true, s.top, s.rows).round()); }
        // The main pane is where its own scrolling left it. Side by side, the
        // panes show the same rows; one above the other, the same columns.
        let (row, col) = wb.model.get_top_left_visible_cell(sheet as u32).unwrap_or((s.top + s.rows, s.left + s.cols));
        let (top, left) = (if s.rows > 0 { s.top } else { row }, if s.cols > 0 { s.left } else { col });
        let active = match (s.rows > 0, s.cols > 0) { (true, true) => "bottomRight", (true, false) => "bottomLeft", _ => "topRight" };
        pane += &format!(" topLeftCell=\"{}{}\" activePane=\"{active}\" state=\"split\"/>", column_name(col), row);
        let tag = crate::outline::set_attr(&tag, "topLeftCell", Some(format!("{}{}", column_name(left), top)));
        // The view's body: drop the frozen pane, keep its selections.
        let (body, tail) = if closed { (String::new(), &xml[end..]) } else {
            let close = xml[end..].find("</sheetView>").map_or(end, |i| end + i);
            (xml[end..close].to_string(), &xml[close + "</sheetView>".len()..])
        };
        let body = match (body.find("<pane "), body.find("<pane/>")) { (Some(i), _) => { let e = i + body[i..].find("/>").map_or(0, |e| e + 2); format!("{}{}", &body[..i], &body[e..]) } _ => body };
        xml = format!("{}{tag}>{pane}{body}</sheetView>{tail}", &xml[..start]);
        pkg.put(&part, xml, None);
    }
}

impl Workbook {
    pub fn split(&self, sheet: u32) -> Option<Split> { self.sheet_name(sheet).and_then(|n| self.x.sheets.get(&n)).and_then(|s| s.split) }

    /// 拆分 (or 取消拆分 with `None`); a split replaces frozen panes and back.
    pub fn set_split(&mut self, sheet: u32, split: Option<Split>) -> Result<(), String> {
        let name = self.sheet_name(sheet).ok_or("no sheet")?;
        let (rows, cols) = split.map_or((0, 0), |s| (s.rows, s.cols));
        self.model.set_frozen_rows_count(sheet, rows)?;
        self.model.set_frozen_columns_count(sheet, cols)?;
        self.x.sheet_mut(&name).split = split;
        Ok(())
    }

    /// Scrolls the split pane by rows / columns.
    pub fn scroll_split(&mut self, sheet: u32, dr: i32, dc: i32) -> bool {
        let Some(name) = self.sheet_name(sheet) else { return false };
        let Some(s) = self.x.sheet_mut(&name).split.as_mut() else { return false };
        let before = (s.top, s.left);
        if s.rows > 0 { s.top = (s.top + dr).clamp(1, 1_048_576 - s.rows + 1); }
        if s.cols > 0 { s.left = (s.left + dc).clamp(1, 16_384 - s.cols + 1); }
        before != (s.top, s.left)
    }

    /// After opening: the split panes' sizes as frozen counts, and the main
    /// panes scrolled to their `starts` (first row and column by sheet).
    pub(crate) fn restore_splits(&mut self, starts: Vec<(u32, (i32, i32))>) {
        for (i, name) in self.sheet_names().into_iter().enumerate() {
            if let Some(s) = self.x.sheets.get(&name).and_then(|x| x.split) {
                let _ = self.model.set_frozen_rows_count(i as u32, s.rows);
                let _ = self.model.set_frozen_columns_count(i as u32, s.cols);
            }
        }
        let selected = self.model.get_selected_sheet();
        for (sheet, (row, col)) in starts { if self.model.set_selected_sheet(sheet).is_ok() { let _ = self.model.set_top_left_visible_cell(row, col); } }
        let _ = self.model.set_selected_sheet(selected);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::{FileKind, Package};

    #[test]
    fn split_panes_round_trip_and_give_way_to_freezing() {
        let mut wb = Workbook::new("split");
        wb.model.set_user_input(0, 1, 1, "x").unwrap();
        wb.set_split(0, Some(Split { top: 5, left: 1, rows: 3, cols: 2 })).unwrap();
        assert_eq!((wb.model.get_frozen_rows_count(0).unwrap(), wb.model.get_frozen_columns_count(0).unwrap()), (3, 2));
        assert!(wb.scroll_split(0, 2, -5));
        assert_eq!(wb.split(0), Some(Split { top: 7, left: 1, rows: 3, cols: 2 }));
        wb.model.set_top_left_visible_cell(10, 3).unwrap();
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let xml = Package::read(&bytes).unwrap().text("xl/worksheets/sheet1.xml").unwrap();
        let row = wb.model.get_row_height(0, 7).unwrap() * 3. * TWIPS;
        let col = wb.model.get_column_width(0, 1).unwrap() * 2. * TWIPS;
        assert!(xml.contains(&format!("<pane xSplit=\"{}\" ySplit=\"{}\" topLeftCell=\"C10\" activePane=\"bottomRight\" state=\"split\"/>", col.round(), row.round())), "{xml}");
        assert!(xml.contains("<sheetView topLeftCell=\"A7\"") || xml.contains(" topLeftCell=\"A7\"><pane"), "{xml}");
        assert!(!xml.contains("state=\"frozen\"") && xml.contains("<sheetViews><sheetView"));
        let back = Workbook::open(&bytes, FileKind::Xlsx, "split").unwrap();
        assert_eq!(back.split(0), wb.split(0));
        assert_eq!(back.model.get_frozen_rows_count(0).unwrap(), 3);
        // Removing the split leaves no pane; frozen panes stay IronCalc's.
        let mut back = back;
        back.set_split(0, None).unwrap();
        back.model.set_frozen_rows_count(0, 1).unwrap();
        let xml = Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap().text("xl/worksheets/sheet1.xml").unwrap();
        assert!(xml.contains("state=\"frozen\"") && !xml.contains("state=\"split\""), "{xml}");
        // An Excel-style split (sizes in twips, no state attribute).
        let mut pkg = Package::read(&bytes).unwrap();
        let x = pkg.text("xl/worksheets/sheet1.xml").unwrap();
        let i = x.find("<pane").unwrap(); let e = i + x[i..].find("/>").unwrap() + 2;
        pkg.put("xl/worksheets/sheet1.xml", format!("{}<pane ySplit=\"{}\" topLeftCell=\"A20\" activePane=\"bottomLeft\"/>{}", &x[..i], (wb.model.get_row_height(0, 7).unwrap() * 4. * TWIPS).round(), &x[e..]), None);
        let excel = Workbook::open(&pkg.write(), FileKind::Xlsx, "split").unwrap();
        assert_eq!(excel.split(0), Some(Split { top: 7, left: 1, rows: 4, cols: 0 }));
        assert_eq!(excel.model.get_top_left_visible_cell(0).unwrap(), (20, 1));
    }

    #[test]
    fn each_pane_reopens_where_it_was_scrolled() {
        // Split at C5 with the main pane scrolled to C50, on a sheet that isn't the one shown.
        let mut wb = Workbook::new("split");
        for _ in 0..3 { wb.model.new_sheet().unwrap(); }
        let splits = [Split { top: 1, left: 1, rows: 4, cols: 2 }, Split { top: 3, left: 1, rows: 4, cols: 0 }, Split { top: 1, left: 2, rows: 0, cols: 2 }];
        let starts = [(50, 3), (30, 8), (40, 9)];
        for (i, (s, at)) in splits.into_iter().zip(starts).enumerate() {
            wb.model.set_selected_sheet(i as u32).unwrap();
            wb.set_split(i as u32, Some(s)).unwrap();
            wb.model.set_top_left_visible_cell(at.0, at.1).unwrap();
        }
        wb.model.set_selected_sheet(3).unwrap();
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let pkg = Package::read(&bytes).unwrap();
        // One above the other the panes share their columns, side by side their rows.
        for (i, (view, main)) in [("A1", "C50"), ("H3", "H30"), ("B40", "I40")].into_iter().enumerate() {
            let xml = pkg.text(&format!("xl/worksheets/sheet{}.xml", i + 1)).unwrap();
            let root = parse(&xml).unwrap();
            let v = root.child("sheetViews").unwrap().child("sheetView").unwrap();
            assert_eq!((v.attr("topLeftCell"), v.child("pane").unwrap().attr("topLeftCell")), (Some(view), Some(main)), "{xml}");
        }
        let back = Workbook::open(&bytes, FileKind::Xlsx, "split").unwrap();
        for (i, at) in starts.into_iter().enumerate() { assert_eq!(back.model.get_top_left_visible_cell(i as u32).unwrap(), at); }
        assert_eq!([0, 1, 2].map(|i| back.split(i).map(|s| (s.rows, s.cols))), splits.map(|s| Some((s.rows, s.cols))));
        assert_eq!((back.split(0).unwrap().top, back.split(1).unwrap().top, back.split(2).unwrap().left), (1, 3, 2));
        assert_eq!(back.model.get_selected_sheet(), 0, "scrolling them back leaves the first sheet shown");
        // And saves the same again.
        let again = Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap();
        for i in 1..=3 { let part = format!("xl/worksheets/sheet{i}.xml"); let pane = |p: &Package| { let x = p.text(&part).unwrap(); let a = x.find("<sheetView ").unwrap(); x[a..x.find("</sheetView>").unwrap()].to_string() }; assert_eq!(pane(&pkg), pane(&again)); }
    }
}
