//! 迷你图: line, column and win/loss charts inside cells, saved as the
//! sheet's `x14:sparklineGroups` extension (other extensions stay as they were).

use crate::{Workbook, calc, column_name, printing::Rect};
use pureoffice_opc::xml::{Node, esc, parse};

pub const EXT_URI: &str = "{05C60535-1F16-4fd2-B633-F4F36F0B64E0}";
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SparkKind { #[default] Line, Column, WinLoss }

impl SparkKind {
    pub const ALL: [SparkKind; 3] = [SparkKind::Line, SparkKind::Column, SparkKind::WinLoss];
    pub fn label(self) -> (&'static str, &'static str) { match self { SparkKind::Line => ("折线", "Line"), SparkKind::Column => ("柱形", "Column"), SparkKind::WinLoss => ("盈亏", "Win/Loss") } }
    fn xml(self) -> &'static str { match self { SparkKind::Line => "line", SparkKind::Column => "column", SparkKind::WinLoss => "stacked" } }
}

/// The 显示 points: high, low, first, last, negative, markers (all points of a line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SparkPoint { High, Low, First, Last, Negative, Markers }

impl SparkPoint {
    pub const ALL: [SparkPoint; 6] = [SparkPoint::High, SparkPoint::Low, SparkPoint::Negative, SparkPoint::First, SparkPoint::Last, SparkPoint::Markers];
    pub fn label(self) -> (&'static str, &'static str) {
        match self { SparkPoint::High => ("高点", "High point"), SparkPoint::Low => ("低点", "Low point"), SparkPoint::First => ("首点", "First point"), SparkPoint::Last => ("尾点", "Last point"), SparkPoint::Negative => ("负点", "Negative points"), SparkPoint::Markers => ("标记", "Markers") }
    }
    fn attr(self) -> &'static str { match self { SparkPoint::High => "high", SparkPoint::Low => "low", SparkPoint::First => "first", SparkPoint::Last => "last", SparkPoint::Negative => "negative", SparkPoint::Markers => "markers" } }
    fn color(self) -> &'static str { match self { SparkPoint::High => "colorHigh", SparkPoint::Low => "colorLow", SparkPoint::First => "colorFirst", SparkPoint::Last => "colorLast", SparkPoint::Negative => "colorNegative", SparkPoint::Markers => "colorMarkers" } }
}

/// A color: `rgb`, or theme / indexed attributes kept as written.
#[derive(Clone, Debug, PartialEq)]
pub enum SparkColor { Rgb(u32), Raw(String) }

#[derive(Clone, Debug, PartialEq)]
pub struct Sparkline { pub cell: (i32, i32), pub data: String }

#[derive(Clone, Debug, PartialEq)]
pub struct SparkGroup {
    pub sheet: String,
    pub kind: SparkKind,
    pub points: Vec<SparkPoint>,
    /// colorSeries, colorNegative, colorAxis, colorMarkers, colorFirst / Last / High / Low.
    pub colors: Vec<(String, SparkColor)>,
    pub lines: Vec<Sparkline>,
    /// Attributes and children this model doesn't edit, verbatim.
    pub extra_attrs: String,
    pub extra: String,
}

const COLOR_ORDER: [&str; 8] = ["colorSeries", "colorNegative", "colorAxis", "colorMarkers", "colorFirst", "colorLast", "colorHigh", "colorLow"];

impl SparkGroup {
    pub fn new(sheet: &str, kind: SparkKind) -> SparkGroup {
        // The spreadsheet apps' default look: dark blue series, red highlights.
        let colors = [("colorSeries", 0x376092), ("colorNegative", 0xD00000), ("colorAxis", 0x000000), ("colorMarkers", 0xD00000), ("colorFirst", 0xD00000), ("colorLast", 0xD00000), ("colorHigh", 0xD00000), ("colorLow", 0xD00000)];
        // Blank cells are gaps, said outright: without it the format means zeros.
        SparkGroup { sheet: sheet.into(), kind, points: vec![], colors: colors.iter().map(|(k, c)| (k.to_string(), SparkColor::Rgb(*c))).collect(), lines: vec![], extra_attrs: " displayEmptyCellsAs=\"gap\"".into(), extra: String::new() }
    }
    /// What a line does at a blank cell: "gap" (breaks), "span" (goes on to
    /// the next value) or, as when the file doesn't say, "zero".
    pub fn blanks(&self) -> &str { self.extra_attrs.split(" displayEmptyCellsAs=\"").nth(1).and_then(|s| s.split('"').next()).unwrap_or("zero") }
    pub fn color(&self, key: &str) -> Option<&SparkColor> { self.colors.iter().find(|c| c.0 == key).map(|c| &c.1) }
    pub fn has(&self, p: SparkPoint) -> bool { self.points.contains(&p) }
}

/// What to paint for one sparkline, in a unit box (0..1 from the top left).
#[derive(Clone, Debug, PartialEq)]
pub enum SparkMark { Line(Vec<(f32, f32)>, u32), Bar(f32, f32, f32, f32, u32), Dot(f32, f32, u32) }

fn color_xml(name: &str, c: &SparkColor) -> String {
    match c { SparkColor::Rgb(v) => format!("<x14:{name} rgb=\"FF{v:06X}\"/>"), SparkColor::Raw(a) => format!("<x14:{name}{a}/>") }
}

fn group_xml(g: &SparkGroup) -> String {
    let mut s = String::from("<x14:sparklineGroup");
    if g.kind != SparkKind::Line { s += &format!(" type=\"{}\"", g.kind.xml()); }
    for p in SparkPoint::ALL { if g.has(p) { s += &format!(" {}=\"1\"", p.attr()); } }
    s += &g.extra_attrs;
    s += ">";
    for k in COLOR_ORDER { if let Some(c) = g.color(k) { s += &color_xml(k, c); } }
    s += &g.extra;
    s += "<x14:sparklines>";
    for l in &g.lines { s += &format!("<x14:sparkline><xm:f>{}</xm:f><xm:sqref>{}{}</xm:sqref></x14:sparkline>", esc(&l.data), column_name(l.cell.1), l.cell.0); }
    s + "</x14:sparklines></x14:sparklineGroup>"
}

fn ext_xml(groups: &[&SparkGroup]) -> String {
    format!("<ext uri=\"{EXT_URI}\" xmlns:x14=\"{X14}\"><x14:sparklineGroups xmlns:xm=\"{XM}\">{}</x14:sparklineGroups></ext>", groups.iter().map(|g| group_xml(g)).collect::<String>())
}

fn local(n: &str) -> &str { n.rsplit(':').next().unwrap_or(n) }

fn parse_group(xml: &str, g: &Node, sheet: &str) -> SparkGroup {
    let kind = match g.attr("type") { Some("column") => SparkKind::Column, Some("stacked") => SparkKind::WinLoss, _ => SparkKind::Line };
    let points = SparkPoint::ALL.into_iter().filter(|p| g.attr(p.attr()).is_some_and(|v| v == "1" || v == "true")).collect();
    let known = ["type", "high", "low", "first", "last", "negative", "markers"];
    let extra_attrs = g.attrs.iter().filter(|(k, _)| !known.contains(&k.as_str()) && !k.starts_with("xmlns")).map(|(k, v)| format!(" {k}=\"{}\"", esc(v))).collect();
    let mut colors = vec![];
    let mut extra = String::new();
    let mut lines = vec![];
    for c in &g.children {
        let name = local(&c.name);
        if COLOR_ORDER.contains(&name) {
            let rgb = c.attr("rgb").and_then(|v| u32::from_str_radix(v.get(v.len().saturating_sub(6)..).unwrap_or(v), 16).ok());
            let col = match rgb { Some(v) if c.attrs.len() == 1 => SparkColor::Rgb(v), _ => SparkColor::Raw(c.attrs.iter().map(|(k, v)| format!(" {k}=\"{}\"", esc(v))).collect()) };
            colors.push((name.to_string(), col));
        } else if name == "sparklines" {
            for l in c.children.iter().filter(|l| local(&l.name) == "sparkline") {
                let f = l.children.iter().find(|x| local(&x.name) == "f").map(|x| x.text.clone()).unwrap_or_default();
                let at = l.children.iter().find(|x| local(&x.name) == "sqref").and_then(|x| crate::autofilter::cell_ref(x.text.trim()));
                if let Some(cell) = at { lines.push(Sparkline { cell, data: f }); }
            }
        } else { extra += &xml[c.span.0..c.span.1]; }
    }
    SparkGroup { sheet: sheet.into(), kind, points, colors, lines, extra_attrs, extra }
}

/// The groups of one sheet's XML.
pub(crate) fn read_sheet(xml: &str, sheet: &str) -> Vec<SparkGroup> {
    let Some(root) = parse(xml) else { return vec![] };
    let Some(ext) = root.child("extLst").and_then(|l| l.children.iter().find(|e| e.attr("uri") == Some(EXT_URI))) else { return vec![] };
    ext.children.iter().filter(|c| local(&c.name) == "sparklineGroups").flat_map(|gs| gs.children.iter().filter(|g| local(&g.name) == "sparklineGroup")).map(|g| parse_group(xml, g, sheet)).collect()
}

pub(crate) fn read(pkg: &pureoffice_opc::Package, x: &mut crate::ext::Ext) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        if let Some(xml) = pkg.text(&part) { x.sparklines.extend(read_sheet(&xml, &name)); }
    }
}

/// Saving: the sparkline extension of each changed sheet is rewritten;
/// its other extensions stay as the merge copied them.
pub(crate) fn apply(pkg: &mut pureoffice_opc::Package, wb: &Workbook) {
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let now: Vec<&SparkGroup> = wb.x.sparklines.iter().filter(|g| g.sheet == name).collect();
        let was: Vec<&SparkGroup> = wb.x_orig.sparklines.iter().filter(|g| g.sheet == name).collect();
        let Some(xml) = pkg.text(&part) else { continue };
        let present = xml.contains(EXT_URI);
        if now == was && present == !now.is_empty() { continue }
        let mut inner = String::new();
        if let Some(root) = parse(&xml) && let Some(l) = root.child("extLst") {
            for e in l.children.iter().filter(|e| e.attr("uri") != Some(EXT_URI)) { inner += &xml[e.span.0..e.span.1]; }
        }
        if !now.is_empty() { inner = ext_xml(&now) + &inner; }
        let el = (!inner.is_empty()).then(|| format!("<extLst>{inner}</extLst>"));
        pkg.put(&part, crate::preserve::set_child(&xml, "extLst", crate::preserve::SHEET_ORDER, el.as_deref()), None);
    }
}

/// The marks of one sparkline in a unit box.
pub fn marks(g: &SparkGroup, values: &[Option<f64>], resolve: &dyn Fn(&SparkColor) -> u32) -> Vec<SparkMark> {
    let col = |k: &str, d: u32| g.color(k).map(resolve).unwrap_or(d);
    let series = col("colorSeries", 0x376092);
    if values.iter().all(Option::is_none) { return vec![] }
    let blank = (g.kind == SparkKind::Line && g.blanks() == "zero").then_some(0.);
    let nums: Vec<(usize, f64)> = values.iter().enumerate().filter_map(|(i, v)| v.or(blank).map(|v| (i, v))).collect();
    let n = values.len().max(1) as f32;
    let (lo, hi) = nums.iter().fold((f64::MAX, f64::MIN), |(a, b), &(_, v)| (a.min(v), b.max(v)));
    let (first, last) = (nums[0].0, nums[nums.len() - 1].0);
    let point_color = |i: usize, v: f64| -> Option<u32> {
        let pick = |p: SparkPoint, ok: bool| (g.has(p) && ok).then(|| col(p.color(), 0xD00000));
        pick(SparkPoint::High, v == hi).or_else(|| pick(SparkPoint::Low, v == lo)).or_else(|| pick(SparkPoint::First, i == first)).or_else(|| pick(SparkPoint::Last, i == last)).or_else(|| pick(SparkPoint::Negative, v < 0.))
    };
    let pad = 0.1;
    match g.kind {
        SparkKind::Line => {
            let y = |v: f64| if hi == lo { 0.5 } else { (pad + (1. - 2. * pad) * (hi - v) / (hi - lo)) as f32 };
            let x = |i: usize| if values.len() == 1 { 0.5 } else { 0.04 + 0.92 * i as f32 / (n - 1.) };
            // One line per run of values; a value with a gap on both sides is a dot.
            let mut runs: Vec<Vec<(usize, f64)>> = vec![];
            for &(i, v) in &nums {
                match runs.last_mut() { Some(run) if g.blanks() == "span" || run[run.len() - 1].0 + 1 == i => run.push((i, v)), _ => runs.push(vec![(i, v)]) }
            }
            let mut out: Vec<SparkMark> = runs.iter().filter(|run| run.len() > 1).map(|run| SparkMark::Line(run.iter().map(|&(i, v)| (x(i), y(v))).collect(), series)).collect();
            for run in &runs { for &(i, v) in run {
                let c = point_color(i, v).or_else(|| g.has(SparkPoint::Markers).then(|| col("colorMarkers", 0xD00000))).or((run.len() == 1).then_some(series));
                if let Some(c) = c { out.push(SparkMark::Dot(x(i), y(v), c)); }
            } }
            out
        }
        SparkKind::Column | SparkKind::WinLoss => {
            let w = 1. / n;
            let (top, bottom) = if g.kind == SparkKind::WinLoss { (1., -1.) } else { (hi.max(0.), lo.min(0.)) };
            let span = (top - bottom).max(f64::EPSILON);
            let y = |v: f64| (pad + (1. - 2. * pad) * (top - v) / span) as f32;
            nums.iter().filter(|&&(_, v)| g.kind != SparkKind::WinLoss || v != 0.).map(|&(i, v)| {
                let v = if g.kind == SparkKind::WinLoss { v.signum() } else { v };
                let (a, b) = (y(v.max(0.)), y(v.min(0.)));
                let c = point_color(i, values[i].unwrap_or(v)).unwrap_or(series);
                // A tiny visible bar for values on the axis.
                let h = (b - a).max(0.02);
                SparkMark::Bar(i as f32 * w + w * 0.12, a.min(b - 0.02), w * 0.76, h, c)
            }).collect()
        }
    }
}

impl Workbook {
    pub fn sparkline_at(&self, sheet: u32, r: i32, c: i32) -> Option<(usize, usize)> {
        let name = self.sheet_name(sheet)?;
        self.x.sparklines.iter().enumerate().filter(|(_, g)| g.sheet == name).find_map(|(i, g)| g.lines.iter().position(|l| l.cell == (r, c)).map(|j| (i, j)))
    }

    /// The values a sparkline plots (blank and text cells are gaps).
    pub fn spark_values(&self, sheet: u32, data: &str) -> Vec<Option<f64>> {
        let Some((s, (r1, c1, r2, c2))) = self.parse_area(data, sheet) else { return vec![] };
        if (r2 - r1 + 1) as i64 * (c2 - c1 + 1) as i64 > 10_000 { return vec![] }
        (r1..=r2).flat_map(|r| (c1..=c2).map(move |c| (r, c))).map(|(r, c)| match self.model.get_model().get_cell_value_by_index(s, r, c) { Ok(calc::cell::CellValue::Number(n)) => Some(n), _ => None }).collect()
    }

    pub fn spark_marks(&self, sheet: u32, r: i32, c: i32) -> Option<Vec<SparkMark>> {
        let (g, l) = self.sparkline_at(sheet, r, c)?;
        let g = &self.x.sparklines[g];
        let values = self.spark_values(sheet, &g.lines[l].data);
        let resolve = |c: &SparkColor| match c {
            SparkColor::Rgb(v) => *v,
            SparkColor::Raw(a) => {
                let get = |k: &str| a.split(&format!("{k}=\"")).nth(1).and_then(|s| s.split('"').next());
                let color = match (get("theme").and_then(|t| t.parse().ok()), get("rgb")) {
                    (Some(t), _) => calc::types::Color::Theme(t, get("tint").and_then(|t| t.parse().ok()).unwrap_or(0.)),
                    (None, Some(rgb)) => calc::types::Color::Rgb(format!("#{}", &rgb[rgb.len().saturating_sub(6)..])),
                    _ => return 0x376092,
                };
                u32::from_str_radix(self.model.resolve_color(&color).trim_start_matches('#'), 16).unwrap_or(0x376092)
            }
        };
        Some(marks(g, &values, &resolve))
    }

    /// 插入迷你图: one sparkline per row (or column) of `data`, in the cells of `at`.
    pub fn add_sparklines(&mut self, sheet: u32, kind: SparkKind, data: (u32, Rect), at: Rect) -> Result<usize, String> {
        let name = self.sheet_name(sheet).ok_or("no sheet")?;
        let dname = self.sheet_name(data.0).ok_or("no sheet")?;
        let (r1, c1, r2, c2) = data.1;
        let (a1, b1, a2, b2) = at;
        let cells: Vec<(i32, i32)> = (a1..=a2).flat_map(|r| (b1..=b2).map(move |c| (r, c))).collect();
        if a1 != a2 && b1 != b2 { return Err("位置范围必须是单行或单列 / The location must be one row or one column".into()) }
        let quoted = if dname.chars().all(|c| c.is_alphanumeric() || c == '_') { dname } else { format!("'{}'", dname.replace('\'', "''")) };
        let part = |a: i32, b: i32, c: i32, d: i32| format!("{quoted}!{}{a}:{}{c}", column_name(b), column_name(d));
        let lines: Vec<Sparkline> = if cells.len() == 1 { vec![Sparkline { cell: cells[0], data: part(r1, c1, r2, c2) }] }
            else if a1 != a2 && (r2 - r1 + 1) as usize == cells.len() { cells.iter().zip(r1..=r2).map(|(&cell, r)| Sparkline { cell, data: part(r, c1, r, c2) }).collect() }
            else if b1 != b2 && (c2 - c1 + 1) as usize == cells.len() { cells.iter().zip(c1..=c2).map(|(&cell, c)| Sparkline { cell, data: part(r1, c, r2, c) }).collect() }
            else { return Err("数据范围与位置范围的大小不一致 / The data range doesn't match the location range".into()) };
        // A new group replaces sparklines already in those cells.
        for g in self.x.sparklines.iter_mut().filter(|g| g.sheet == name) { g.lines.retain(|l| !cells.contains(&l.cell)); }
        self.x.sparklines.retain(|g| !g.lines.is_empty());
        let mut g = SparkGroup::new(&name, kind);
        let n = lines.len();
        g.lines = lines;
        self.x.sparklines.push(g);
        Ok(n)
    }

    pub fn set_spark_kind(&mut self, g: usize, kind: SparkKind) { if let Some(g) = self.x.sparklines.get_mut(g) { g.kind = kind; } }
    pub fn set_spark_point(&mut self, g: usize, p: SparkPoint, on: bool) {
        if let Some(g) = self.x.sparklines.get_mut(g) { g.points.retain(|x| *x != p); if on { g.points.push(p); } }
    }
    /// 迷你图颜色 ("colorSeries") or 标记颜色 (every point color).
    pub fn set_spark_color(&mut self, g: usize, series: bool, rgb: u32) {
        let Some(g) = self.x.sparklines.get_mut(g) else { return };
        let keys: Vec<&str> = if series { vec!["colorSeries"] } else { SparkPoint::ALL.iter().map(|p| p.color()).collect() };
        for k in keys { if let Some(c) = g.colors.iter_mut().find(|c| c.0 == k) { c.1 = SparkColor::Rgb(rgb); } else { g.colors.push((k.into(), SparkColor::Rgb(rgb))); } }
    }
    /// 清除 the sparklines in `area` (empty groups go).
    pub fn clear_sparklines(&mut self, sheet: u32, area: Rect) -> bool {
        let Some(name) = self.sheet_name(sheet) else { return false };
        let before: usize = self.x.sparklines.iter().map(|g| g.lines.len()).sum();
        for g in self.x.sparklines.iter_mut().filter(|g| g.sheet == name) { g.lines.retain(|l| !((area.0..=area.2).contains(&l.cell.0) && (area.1..=area.3).contains(&l.cell.1))); }
        self.x.sparklines.retain(|g| !g.lines.is_empty());
        before != self.x.sparklines.iter().map(|g| g.lines.len()).sum::<usize>()
    }

    /// Inserted / deleted rows or columns move the sparkline cells and the
    /// same-sheet data ranges.
    pub(crate) fn sparklines_shift(&mut self, sheet: u32, rows: bool, at: i32, n: i32) {
        let Some(name) = self.sheet_name(sheet) else { return };
        let mv = |x: i32| if x >= at { if n < 0 && x < at - n { -1 } else { x + n } } else { x };
        let names = self.sheet_names();
        let pos = |s: &str| names.iter().position(|x| x == s);
        let me = pos(&name);
        for g in self.x.sparklines.iter_mut() {
            if g.sheet == name {
                for l in g.lines.iter_mut() { if rows { l.cell.0 = mv(l.cell.0) } else { l.cell.1 = mv(l.cell.1) } }
                g.lines.retain(|l| l.cell.0 > 0 && l.cell.1 > 0);
            }
            g.lines.retain_mut(|l| {
                let Some((sh, rng)) = l.data.rsplit_once('!') else { return true };
                let from = pos(&sh.trim_matches('\'').replace("''", "'"));
                if from.is_none() || from != me { return true }
                let Some((r1, c1, r2, c2)) = crate::autofilter::ref_range(&rng.replace('$', "")) else { return true };
                let (a, b) = if rows { (r1, r2) } else { (c1, c2) };
                // Ends that fall into deleted cells clamp to what remains.
                let (na, nb) = (if mv(a) < 0 { at } else { mv(a) }, if mv(b) < 0 { at - 1 } else { mv(b) });
                // The whole source deleted: the sparkline goes, rather than plot what moved in.
                if nb < na { return false }
                let (r1, c1, r2, c2) = if rows { (na, c1, nb, c2) } else { (r1, na, r2, nb) };
                l.data = format!("{sh}!{}{r1}:{}{r2}", column_name(c1), column_name(c2));
                true
            });
        }
        self.x.sparklines.retain(|g| !g.lines.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::{FileKind, Package};

    fn book() -> Workbook {
        let mut wb = Workbook::new("spark");
        for (r, row) in [[3., -1., 4., 1.], [2., 2., 0., -5.]].iter().enumerate() { for (c, v) in row.iter().enumerate() { wb.model.set_user_input(0, r as i32 + 1, c as i32 + 1, &v.to_string()).unwrap(); } }
        wb.model.evaluate();
        wb
    }

    #[test]
    fn sparklines_plot_and_round_trip_beside_other_extensions() {
        let mut wb = book();
        assert_eq!(wb.add_sparklines(0, SparkKind::Line, (0, (1, 1, 2, 4)), (1, 5, 2, 5)).unwrap(), 2);
        assert!(wb.add_sparklines(0, SparkKind::Line, (0, (1, 1, 2, 4)), (1, 5, 3, 5)).is_err());
        wb.set_spark_point(0, SparkPoint::High, true);
        wb.set_spark_point(0, SparkPoint::Markers, true);
        let m = wb.spark_marks(0, 1, 5).unwrap();
        let SparkMark::Line(pts, 0x376092) = &m[0] else { panic!("{m:?}") };
        assert_eq!(pts.len(), 4);
        assert!(pts[2].1 < pts[0].1 && pts[1].1 > pts[3].1, "4 is highest, -1 lowest");
        assert!(m.contains(&SparkMark::Dot(pts[2].0, pts[2].1, 0xD00000)));
        wb.add_sparklines(0, SparkKind::WinLoss, (0, (2, 1, 2, 4)), (2, 6, 2, 6)).unwrap();
        let bars = wb.spark_marks(0, 2, 6).unwrap();
        assert_eq!(bars.len(), 3, "zero draws nothing");
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let xml = Package::read(&bytes).unwrap().text("xl/worksheets/sheet1.xml").unwrap();
        for needle in ["<x14:sparklineGroup high=\"1\" markers=\"1\" displayEmptyCellsAs=\"gap\"><x14:colorSeries rgb=\"FF376092\"/>", "<xm:f>Sheet1!A1:D1</xm:f><xm:sqref>E1</xm:sqref>", "<x14:sparklineGroup type=\"stacked\" displayEmptyCellsAs=\"gap\">"] { assert!(xml.contains(needle), "{needle}: {xml}"); }
        let mut back = Workbook::open(&bytes, FileKind::Xlsx, "spark").unwrap();
        assert_eq!(back.x.sparklines, wb.x.sparklines);
        // A foreign group (theme colors, unknown attributes) and another extension survive an edit.
        let foreign = format!(r#"<extLst><ext uri="{{78C0D931-6437-407d-A8EE-F0AAD7539E65}}" xmlns:x14="{X14}"><x14:conditionalFormattings/></ext><ext uri="{EXT_URI}" xmlns:x14="{X14}"><x14:sparklineGroups xmlns:xm="{XM}"><x14:sparklineGroup type="column" displayEmptyCellsAs="gap" manualMax="9"><x14:colorSeries theme="4" tint="-0.5"/><x14:sparklines><x14:sparkline><xm:f>Sheet1!A2:D2</xm:f><xm:sqref>H2</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup></x14:sparklineGroups></ext></extLst>"#);
        let groups = read_sheet(&format!("<worksheet>{foreign}</worksheet>"), "Sheet1");
        assert_eq!(groups[0].extra_attrs, " displayEmptyCellsAs=\"gap\" manualMax=\"9\"");
        assert_eq!(groups[0].color("colorSeries"), Some(&SparkColor::Raw(" theme=\"4\" tint=\"-0.5\"".into())));
        back.x.sparklines.extend(groups);
        assert!(back.spark_marks(0, 2, 8).is_some_and(|m| m.len() == 4));
        back.set_spark_kind(0, SparkKind::Column);
        let mut pkg = Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap();
        let xml = pkg.text("xl/worksheets/sheet1.xml").unwrap();
        assert!(xml.contains("manualMax=\"9\"><x14:colorSeries theme=\"4\" tint=\"-0.5\"/>"), "{xml}");
        // Another sheet extension stays when only sparklines change.
        let with_other = crate::preserve::set_child(&xml, "extLst", crate::preserve::SHEET_ORDER, Some(&foreign));
        pkg.put("xl/worksheets/sheet1.xml", with_other, None);
        let mut third = Workbook::open(&pkg.write(), FileKind::Xlsx, "spark").unwrap();
        third.clear_sparklines(0, (1, 1, 100, 100));
        let xml = Package::read(&third.save(FileKind::Xlsx).unwrap()).unwrap().text("xl/worksheets/sheet1.xml").unwrap();
        assert!(xml.contains("x14:conditionalFormattings") && !xml.contains(EXT_URI), "{xml}");
        assert!(back.compatibility_report(FileKind::Xls).issues.iter().any(|i| i.code == "sheet.sparklines"));
    }

    /// A line stops at a blank cell, goes on past it or drops to zero, as the
    /// group says; the other kinds leave the place empty.
    #[test]
    fn lines_break_at_blank_cells_unless_told_otherwise() {
        let mut wb = Workbook::new("gaps");
        for (c, v) in [(1, "1"), (3, "3"), (4, "2"), (6, "文字"), (7, "4")] { wb.model.set_user_input(0, 1, c, v).unwrap(); }
        wb.model.evaluate();
        wb.add_sparklines(0, SparkKind::Line, (0, (1, 1, 1, 7)), (2, 1, 2, 1)).unwrap();
        // The columns each line runs over, and those with a dot.
        let at = |x: f32| ((x - 0.04) / 0.92 * 6.).round() as i32 + 1;
        let drawn = |wb: &Workbook| {
            let m = wb.spark_marks(0, 2, 1).unwrap();
            let lines: Vec<Vec<i32>> = m.iter().filter_map(|m| if let SparkMark::Line(p, _) = m { Some(p.iter().map(|p| at(p.0)).collect()) } else { None }).collect();
            let dots: Vec<(i32, u32)> = m.iter().filter_map(|m| if let SparkMark::Dot(x, _, c) = m { Some((at(*x), *c)) } else { None }).collect();
            (lines, dots)
        };
        let gaps = (vec![vec![3, 4]], vec![(1, 0x376092), (7, 0x376092)]);
        assert_eq!(drawn(&wb), gaps, "values on their own are dots");
        let back = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "gaps").unwrap();
        assert_eq!((back.x.sparklines[0].blanks(), drawn(&back)), ("gap", gaps));
        wb.set_spark_point(0, SparkPoint::High, true);
        assert_eq!(drawn(&wb).1, [(1, 0x376092), (7, 0xD00000)], "one dot each");
        wb.set_spark_point(0, SparkPoint::High, false);
        wb.x.sparklines[0].extra_attrs = " displayEmptyCellsAs=\"span\" manualMax=\"9\"".into();
        assert_eq!(drawn(&wb), (vec![vec![1, 3, 4, 7]], vec![]));
        // Not said, as in files by others: zeros, which are then the lowest points.
        wb.x.sparklines[0].extra_attrs.clear();
        wb.set_spark_point(0, SparkPoint::Low, true);
        assert_eq!(drawn(&wb), (vec![vec![1, 2, 3, 4, 5, 6, 7]], vec![(2, 0xD00000), (5, 0xD00000), (6, 0xD00000)]));
        wb.set_spark_kind(0, SparkKind::Column);
        assert_eq!(wb.spark_marks(0, 2, 1).unwrap().len(), 4);
        for c in 1..=7 { wb.model.set_user_input(0, 1, c, "").unwrap(); }
        wb.set_spark_kind(0, SparkKind::Line);
        assert_eq!(wb.spark_marks(0, 2, 1).unwrap(), [], "nothing to plot");
    }

    #[test]
    fn renaming_a_source_sheet_rewrites_sparkline_data() {
        let mut wb = book();
        wb.model.new_sheet().unwrap();
        // A sparkline on Sheet2 draws from Sheet1; one on Sheet1 from itself.
        wb.add_sparklines(1, SparkKind::Line, (0, (1, 1, 1, 4)), (1, 1, 1, 1)).unwrap();
        wb.add_sparklines(0, SparkKind::Line, (0, (2, 1, 2, 4)), (2, 5, 2, 5)).unwrap();
        wb.rename_sheet(0, "O'数据 表").unwrap();
        let data: Vec<&str> = wb.x.sparklines.iter().map(|g| g.lines[0].data.as_str()).collect();
        assert_eq!(data, ["'O''数据 表'!A1:D1", "'O''数据 表'!A2:D2"]);
        assert_eq!(wb.spark_values(1, data[0]), [Some(3.), Some(-1.), Some(4.), Some(1.)]);
        // Row shifts still find the renamed sheet.
        wb.model.insert_rows(0, 1, 1).unwrap();
        wb.x_adjust(0, true, 1, 1, true);
        assert_eq!(wb.x.sparklines[0].lines[0].data, "'O''数据 表'!A2:D2");
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let back = Workbook::open(&bytes, FileKind::Xlsx, "spark").unwrap();
        let lines = |w: &Workbook| { let mut v: Vec<(String, (i32, i32), String)> = w.x.sparklines.iter().flat_map(|g| g.lines.iter().map(|l| (g.sheet.clone(), l.cell, l.data.clone()))).collect(); v.sort(); v };
        assert_eq!(lines(&back), lines(&wb));
        assert_eq!(back.spark_values(1, "'O''数据 表'!A2:D2"), [Some(3.), Some(-1.), Some(4.), Some(1.)]);
    }

    #[test]
    fn copied_sheet_sparklines_draw_from_the_copy() {
        let mut wb = book();
        wb.model.new_sheet().unwrap();
        // On Sheet1: one from its own row 1, one from Sheet2.
        wb.add_sparklines(0, SparkKind::Line, (0, (1, 1, 1, 4)), (1, 5, 1, 5)).unwrap();
        wb.add_sparklines(0, SparkKind::Line, (1, (1, 1, 1, 4)), (2, 5, 2, 5)).unwrap();
        let copy = wb.copy_sheet(0, None).unwrap();
        let name = wb.sheet_name(copy).unwrap();
        let mut data: Vec<String> = wb.x.sparklines.iter().filter(|g| g.sheet == name).flat_map(|g| g.lines.iter().map(|l| l.data.clone())).collect();
        data.sort();
        let own = format!("{}!A1:D1", if name.chars().all(|c| c.is_alphanumeric() || c == '_') { name.clone() } else { format!("'{name}'") });
        assert_eq!(data, [own.clone(), "Sheet2!A1:D1".to_string()]);
        // Editing the copy's data moves its sparkline, not the original's.
        wb.model.set_user_input(copy, 1, 1, "9").unwrap();
        wb.model.evaluate();
        assert_eq!(wb.spark_values(copy, &own)[0], Some(9.));
        assert_eq!(wb.spark_values(0, "Sheet1!A1:D1")[0], Some(3.));
    }

    #[test]
    fn sparklines_follow_inserted_rows() {
        let mut wb = book();
        wb.add_sparklines(0, SparkKind::Column, (0, (1, 1, 2, 4)), (1, 5, 2, 5)).unwrap();
        wb.model.insert_rows(0, 1, 1).unwrap();
        wb.x_adjust(0, true, 1, 1, true);
        assert_eq!(wb.x.sparklines[0].lines.iter().map(|l| (l.cell, l.data.as_str())).collect::<Vec<_>>(), [((2, 5), "Sheet1!A2:D2"), ((3, 5), "Sheet1!A3:D3")]);
        wb.model.delete_rows(0, 2, 1).unwrap();
        wb.x_adjust(0, true, 2, 1, false);
        assert_eq!(wb.x.sparklines[0].lines.iter().map(|l| (l.cell, l.data.as_str())).collect::<Vec<_>>(), [((2, 5), "Sheet1!A2:D2")]);
    }

    #[test]
    fn a_sparkline_whose_whole_source_is_deleted_goes() {
        let mut wb = book();
        wb.model.new_sheet().unwrap();
        // On Sheet2: one from Sheet1!A1:D1, one from Sheet1!A2:H2.
        wb.add_sparklines(1, SparkKind::Line, (0, (1, 1, 1, 4)), (1, 1, 1, 1)).unwrap();
        wb.add_sparklines(1, SparkKind::Line, (0, (2, 1, 2, 8)), (2, 1, 2, 1)).unwrap();
        wb.model.delete_columns(0, 1, 4).unwrap();
        wb.x_adjust(0, false, 1, 4, false);
        let lines: Vec<_> = wb.x.sparklines.iter().flat_map(|g| g.lines.iter().map(|l| (l.cell, l.data.clone()))).collect();
        assert_eq!(lines, [((2, 1), "Sheet1!A2:D2".to_string())], "the one with nothing left goes; the other keeps what remains");
    }
}
