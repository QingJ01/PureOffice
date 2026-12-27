//! 表格样式: a small built-in library resolved per cell by the canvas, the
//! PDF and the DOCX writer (which writes the style definition with its
//! conditional parts, so other readers draw the same table).

use crate::model::{Table, TableLook};

/// One built-in style. Colours are the measured values of the same-named
/// built-in styles under Word 2013+'s default theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TableStyleDef {
    pub id: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
    /// Every cell border.
    pub border: u32,
    pub header_fill: Option<u32>,
    pub header_text: Option<u32>,
    /// 首列 fill (else it is only bold).
    pub first_col_fill: Option<u32>,
    /// Plain body cells and the odd 带状行.
    pub body_fill: Option<u32>,
    pub band_fill: Option<u32>,
}

const fn def(id: &'static str, zh: &'static str, en: &'static str, border: u32, header: Option<(u32, u32)>, first_col_fill: Option<u32>, body_fill: Option<u32>, band_fill: Option<u32>) -> TableStyleDef {
    let (header_fill, header_text) = match header { Some((f, t)) => (Some(f), Some(t)), None => (None, None) };
    TableStyleDef { id, zh, en, border, header_fill, header_text, first_col_fill, body_fill, band_fill }
}

pub const TABLE_STYLES: [TableStyleDef; 8] = [
    def("PlainTable1", "简单表格 1", "Plain table 1", 0xBFBFBF, None, None, None, Some(0xF2F2F2)),
    def("GridTable1Light", "网格表 1 浅色", "Grid table 1 light", 0x999999, None, None, None, None),
    def("GridTable4-Accent1", "网格表 4 蓝色", "Grid table 4 blue", 0x8EAADB, Some((0x4472C4, 0xFFFFFF)), None, None, Some(0xD9E2F3)),
    def("GridTable4-Accent2", "网格表 4 橙色", "Grid table 4 orange", 0xF4B083, Some((0xED7D31, 0xFFFFFF)), None, None, Some(0xFBE4D5)),
    def("GridTable4-Accent6", "网格表 4 绿色", "Grid table 4 green", 0xA8D08D, Some((0x70AD47, 0xFFFFFF)), None, None, Some(0xE2EFD9)),
    def("GridTable4", "网格表 4 灰色", "Grid table 4 gray", 0x666666, Some((0x000000, 0xFFFFFF)), None, None, Some(0xCCCCCC)),
    def("GridTable5Dark-Accent1", "网格表 5 深色", "Grid table 5 dark", 0xFFFFFF, Some((0x4472C4, 0xFFFFFF)), Some(0x4472C4), Some(0xD9E2F3), Some(0xB4C6E7)),
    def("GridTable6Colorful-Accent1", "网格表 6 彩色", "Grid table 6 colorful", 0x8EAADB, None, None, None, Some(0xD9E2F3)),
];

/// The look of a table without lines, by the name of Word's own style for one. Not in the gallery.
pub const PLAIN: &str = "TableNormal";

pub fn is_plain(look: Option<&TableLook>) -> bool { look.is_some_and(|l| l.style == PLAIN) }

pub fn table_style(id: &str) -> Option<&'static TableStyleDef> {
    TABLE_STYLES.iter().find(|d| d.id == id)
}

/// How one cell draws under a style.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellLook {
    pub fill: Option<u32>,
    pub text: Option<u32>,
    pub bold: bool,
    pub border: Option<u32>,
}

/// The cell at `(r, c)` of `t` drawn with `look`: 标题行 and 首列 follow the
/// table's own `header_rows` / `header_col`; bands start on the first body
/// row (column).
pub fn cell_look(t: &Table, look: &TableLook, r: usize, c: usize) -> CellLook {
    let (header, first_col) = (r < t.header_rows, t.header_col && c == 0);
    let Some(d) = table_style(&look.style) else { return CellLook { bold: look.style == PLAIN && (header || first_col), ..Default::default() } };
    let total = look.last_row && r + 1 == t.rows.len() && r >= t.header_rows.max(1);
    let body_r = r.saturating_sub(t.header_rows);
    let body_c = c.saturating_sub(usize::from(t.header_col));
    let band = (look.banded_rows && body_r.is_multiple_of(2)) || (look.banded_cols && !first_col && body_c.is_multiple_of(2));
    let (fill, text) = if header { (d.header_fill, d.header_text) }
        else if first_col && d.first_col_fill.is_some() { (d.first_col_fill, d.header_text) }
        else if total { (None, None) }
        else if band { (d.band_fill.or(d.body_fill), None) }
        else { (d.body_fill, None) };
    CellLook { fill, text, bold: header || first_col || total, border: Some(d.border) }
}

/// `w:tblLook` attributes for a styled table.
pub fn tbl_look_xml(t: &Table, look: &TableLook) -> String {
    let b = |on: bool| if on { "1" } else { "0" };
    format!("<w:tblLook w:firstRow=\"{}\" w:lastRow=\"{}\" w:firstColumn=\"{}\" w:lastColumn=\"0\" w:noHBand=\"{}\" w:noVBand=\"{}\"/>", b(t.header_rows > 0), b(look.last_row), b(t.header_col), b(!look.banded_rows), b(!look.banded_cols))
}

/// Reads `w:tblLook` (attributes or the legacy `w:val` bit mask) into
/// (firstRow, lastRow, firstColumn, banded rows, banded columns).
pub fn parse_tbl_look(attr: impl Fn(&str) -> Option<String>) -> (bool, bool, bool, bool, bool) {
    let mask = attr("w:val").and_then(|v| u32::from_str_radix(&v, 16).ok()).unwrap_or(0x04A0);
    let flag = |name: &str, bit: u32| attr(name).map_or(mask & bit != 0, |v| v == "1" || v == "true" || v == "on");
    (flag("w:firstRow", 0x20), flag("w:lastRow", 0x40), flag("w:firstColumn", 0x80), !flag("w:noHBand", 0x200), !flag("w:noVBand", 0x400))
}

/// The `w:style` element of a built-in table style, with its conditional
/// parts (`w:tblStylePr`).
pub fn style_xml(d: &TableStyleDef) -> String {
    let shd = |f: Option<u32>| f.map(|f| format!("<w:tcPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{f:06X}\"/></w:tcPr>")).unwrap_or_default();
    let rpr = |text: Option<u32>| format!("<w:rPr><w:b/><w:bCs/>{}</w:rPr>", text.map(|t| format!("<w:color w:val=\"{t:06X}\"/>")).unwrap_or_default());
    let mut s = format!("<w:style w:type=\"table\" w:styleId=\"{}\"><w:name w:val=\"{}\"/><w:basedOn w:val=\"TableNormal\"/><w:uiPriority w:val=\"40\"/><w:tblPr><w:tblBorders>", d.id, d.en);
    for side in ["top", "left", "bottom", "right", "insideH", "insideV"] { s.push_str(&format!("<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"{:06X}\"/>", d.border)); }
    s.push_str("</w:tblBorders></w:tblPr>");
    s.push_str(&shd(d.body_fill));
    s.push_str(&format!("<w:tblStylePr w:type=\"firstRow\">{}{}</w:tblStylePr>", rpr(d.header_text), shd(d.header_fill)));
    s.push_str(&format!("<w:tblStylePr w:type=\"lastRow\">{}<w:tblPr/><w:tcPr><w:tcBorders><w:top w:val=\"double\" w:sz=\"4\" w:space=\"0\" w:color=\"{:06X}\"/></w:tcBorders></w:tcPr></w:tblStylePr>", rpr(None), d.border));
    s.push_str(&format!("<w:tblStylePr w:type=\"firstCol\">{}{}</w:tblStylePr>", rpr(d.first_col_fill.and(d.header_text)), shd(d.first_col_fill)));
    if let Some(b) = d.band_fill { for kind in ["band1Horz", "band1Vert"] { s.push_str(&format!("<w:tblStylePr w:type=\"{kind}\">{}</w:tblStylePr>", shd(Some(b)))); } }
    s.push_str("</w:style>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: usize, cols: usize) -> Table {
        let rows: Vec<Vec<_>> = (0..rows).map(|_| (0..cols).map(|_| crate::model::TableCell::empty()).collect()).collect();
        Table { column_grid: None, column_revisions: vec![None; cols], col_widths: vec![100.; cols], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None; rows.len()], rows }
    }

    #[test]
    fn cells_resolve_header_bands_first_column_and_total_row() {
        let mut t = table(5, 3);
        t.header_rows = 1;
        let look = TableLook { style: "GridTable4-Accent1".into(), banded_rows: true, banded_cols: false, last_row: true };
        let head = cell_look(&t, &look, 0, 1);
        assert_eq!((head.fill, head.text, head.bold), (Some(0x4472C4), Some(0xFFFFFF), true));
        assert_eq!(cell_look(&t, &look, 1, 1).fill, Some(0xD9E2F3), "first body row is banded");
        assert_eq!(cell_look(&t, &look, 2, 1).fill, None);
        assert_eq!(cell_look(&t, &look, 3, 1).fill, Some(0xD9E2F3));
        let total = cell_look(&t, &look, 4, 1);
        assert_eq!((total.fill, total.bold), (None, true));
        t.header_col = true;
        assert!(cell_look(&t, &look, 2, 0).bold);
        let dark = TableLook { style: "GridTable5Dark-Accent1".into(), banded_rows: false, banded_cols: false, last_row: false };
        assert_eq!((cell_look(&t, &dark, 2, 0).fill, cell_look(&t, &dark, 2, 1).fill), (Some(0x4472C4), Some(0xD9E2F3)));
        assert_eq!(cell_look(&t, &TableLook { style: "Nope".into(), ..dark }, 0, 0), CellLook::default());
    }

    #[test]
    fn tbl_look_reads_attributes_and_the_legacy_mask() {
        let mut t = table(2, 2);
        t.header_rows = 1;
        let look = TableLook { style: "PlainTable1".into(), banded_rows: true, banded_cols: false, last_row: false };
        let xml = tbl_look_xml(&t, &look);
        let attr = |n: &str| xml.split(&format!("{n}=\"")).nth(1).and_then(|r| r.split('"').next()).map(str::to_string);
        assert_eq!(parse_tbl_look(attr), (true, false, false, true, false));
        assert_eq!(parse_tbl_look(|n| (n == "w:val").then(|| "04A0".to_string())), (true, false, true, true, false));
        for d in TABLE_STYLES { assert!(style_xml(&d).starts_with("<w:style") && style_xml(&d).ends_with("</w:style>")); }
    }
}
