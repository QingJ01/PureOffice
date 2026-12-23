//! Editable category charts shared by spreadsheets and presentations.
use crate::xml::{self, Node, esc};
use quick_xml::{NsReader, events::{BytesStart, Event}, name::ResolveResult};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind { Column, Bar, Line, Pie, Combo, StackedColumn, PercentColumn, StackedBar, PercentBar, Area, StackedArea, PercentArea, Scatter, Doughnut, Radar }

/// How a chart's series combine along the value axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stacking { None, Stacked, Percent }

impl ChartKind {
    /// Every kind a chart menu offers, in menu order (Combo last).
    pub const ALL: [ChartKind; 15] = [ChartKind::Column, ChartKind::StackedColumn, ChartKind::PercentColumn, ChartKind::Bar, ChartKind::StackedBar, ChartKind::PercentBar, ChartKind::Line, ChartKind::Area, ChartKind::StackedArea, ChartKind::PercentArea, ChartKind::Pie, ChartKind::Doughnut, ChartKind::Scatter, ChartKind::Radar, ChartKind::Combo];
    /// Categories down the side, values across.
    pub fn horizontal(self) -> bool { matches!(self, ChartKind::Bar | ChartKind::StackedBar | ChartKind::PercentBar) }
    pub fn bars(self) -> bool { matches!(self, ChartKind::Column | ChartKind::StackedColumn | ChartKind::PercentColumn | ChartKind::Bar | ChartKind::StackedBar | ChartKind::PercentBar) }
    pub fn area(self) -> bool { matches!(self, ChartKind::Area | ChartKind::StackedArea | ChartKind::PercentArea) }
    pub fn stacking(self) -> Stacking {
        match self { ChartKind::StackedColumn | ChartKind::StackedBar | ChartKind::StackedArea => Stacking::Stacked, ChartKind::PercentColumn | ChartKind::PercentBar | ChartKind::PercentArea => Stacking::Percent, _ => Stacking::None }
    }
    /// Pie and doughnut color each point; the rest color each series.
    pub fn point_colors(self) -> bool { matches!(self, ChartKind::Pie | ChartKind::Doughnut) }
    /// Drawn without category / value axes.
    pub fn round(self) -> bool { matches!(self, ChartKind::Pie | ChartKind::Doughnut | ChartKind::Radar) }
    /// Series drawn as lines (their color is the line's).
    pub fn lines(self) -> bool { matches!(self, ChartKind::Line | ChartKind::Radar | ChartKind::Scatter) }
    /// 中文 / English names, as menus show them.
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            ChartKind::Column => ("簇状柱形图", "Clustered column"), ChartKind::StackedColumn => ("堆积柱形图", "Stacked column"), ChartKind::PercentColumn => ("百分比堆积柱形图", "100% stacked column"),
            ChartKind::Bar => ("簇状条形图", "Clustered bar"), ChartKind::StackedBar => ("堆积条形图", "Stacked bar"), ChartKind::PercentBar => ("百分比堆积条形图", "100% stacked bar"),
            ChartKind::Line => ("折线图", "Line"), ChartKind::Area => ("面积图", "Area"), ChartKind::StackedArea => ("堆积面积图", "Stacked area"), ChartKind::PercentArea => ("百分比堆积面积图", "100% stacked area"),
            ChartKind::Pie => ("饼图", "Pie"), ChartKind::Doughnut => ("圆环图", "Doughnut"), ChartKind::Scatter => ("散点图", "Scatter"), ChartKind::Radar => ("雷达图", "Radar"), ChartKind::Combo => ("组合图", "Combo"),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesPlot { Column, Line }
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
    pub category_formula: Option<String>,
    pub value_formula: Option<String>,
    pub plot: Option<SeriesPlot>,
    /// 散点图: this series' own X values, when they aren't the chart's
    /// `categories`. The other kinds keep them, unused, for switching back.
    pub x: Option<Vec<String>>,
}

/// The heading of a column of [`Series::x`] in the data sheets of the chart
/// editors, 中文 / English.
pub const X_HEAD: (&str, &str) = ("X 值（下一系列）", "X values (next series)");

#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub title: String,
    pub kind: ChartKind,
    pub categories: Vec<String>,
    pub series: Vec<Series>,
    /// Optional RGB colors, indexed by series except for per-point Pie colors.
    pub colors: Vec<Option<u32>>,
}

fn color_from_sppr(sppr: &Node, line: bool) -> Option<u32> {
    let rgb = |node: Option<&Node>| node.and_then(|fill| fill.child("srgbClr"))
        .and_then(|color| color.attr("val")).and_then(|value| u32::from_str_radix(value, 16).ok())
        .filter(|color| *color <= 0xFF_FFFF);
    let fill=rgb(sppr.child("solidFill")); let stroke=sppr.child("ln").and_then(|line| rgb(line.child("solidFill")));
    if line { stroke.or(fill) } else { fill.or(stroke) }
}

fn color_sppr(color: u32) -> String {
    let color = format!("{:06X}", color & 0xFF_FFFF);
    format!("<c:spPr><a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill><a:ln><a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill></a:ln></c:spPr>")
}

fn points(n: &Node) -> Vec<String> {
    let count = n.child("ptCount").and_then(|n| n.attr("val")).and_then(|s| s.parse::<usize>().ok()).unwrap_or(0).min(10000);
    let mut out = vec![String::new(); count];
    for p in n.children.iter().filter(|n| n.name == "pt") {
        let Some(i) = p.attr("idx").and_then(|s| s.parse::<usize>().ok()).filter(|i| *i < 10000) else { continue };
        if out.len() <= i { out.resize(i + 1, String::new()); }
        out[i] = p.child("v").map(Node::texts).unwrap_or_default();
    }
    out
}

/// A title as the editor shows it: `a:t` runs, with a line break between
/// paragraphs and at `a:br`. The whitespace indenting the XML is not text.
fn title_text(title: &Node) -> String {
    fn runs(node: &Node, out: &mut String) { for child in &node.children { match child.name.as_str() { "t" => out.push_str(&child.text), "br" => out.push('\n'), _ => runs(child, out) } } }
    if let Some(rich) = title.find("rich") { return rich.children.iter().filter(|p| p.name == "p").map(|p| { let mut line = String::new(); runs(p, &mut line); line }).collect::<Vec<_>>().join("\n"); }
    title.find("v").map(Node::texts).unwrap_or_default()
}

/// One `a:p` per title line, so a multi-line title reads back the same.
fn title_paragraphs(title: &str) -> String { title.split('\n').map(|line| format!("<a:p><a:r><a:t>{}</a:t></a:r></a:p>", esc(line))).collect() }

fn title_only_chart(root: &Node) -> Option<Chart> {
    if root.name != "chartSpace" { return None; }
    let chart = root.child("chart")?;
    if chart.children.iter().any(|node| !matches!(node.name.as_str(), "title" | "autoTitleDeleted" | "plotVisOnly")) { return None; }
    let title_node = chart.child("title")?;
    if title_node.children.iter().any(|node| !matches!(node.name.as_str(), "tx" | "overlay" | "spPr")) { return None; }
    let title = title_text(title_node);
    if title.is_empty() { return None; }
    // LibreOffice can write the title before the first plot exists; an empty
    // column model carries that title without inventing any series.
    Some(Chart { title, kind: ChartKind::Column, categories: vec![], series: vec![], colors: vec![] })
}

impl Chart {
    /// A scatter series' X values: its own, else the ones the chart shares.
    pub fn series_x<'a>(&'a self, s: &'a Series) -> &'a [String] { s.x.as_deref().unwrap_or(&self.categories) }

    /// The data sheet: `corner` and the series names, then a row per category.
    /// X values a scatter series has to itself are a column of their own
    /// before its values, headed `x_head`.
    pub fn data_rows(&self, corner: &str, x_head: &str) -> Vec<Vec<String>> {
        let own = |s: &Series| s.x.is_some() && self.kind == ChartKind::Scatter;
        let mut n = self.categories.len();
        if self.series.iter().any(own) { n = self.series.iter().map(|s| s.values.len().max(self.series_x(s).len())).fold(n, usize::max); }
        let mut rows = vec![vec![corner.to_string()]];
        rows.extend((0..n).map(|i| vec![self.categories.get(i).cloned().unwrap_or_default()]));
        for s in &self.series {
            if own(s) { for (i, row) in rows.iter_mut().enumerate() { row.push(if i == 0 { x_head.into() } else { self.series_x(s).get(i - 1).cloned().unwrap_or_default() }); } }
            for (i, row) in rows.iter_mut().enumerate() { row.push(if i == 0 { s.name.clone() } else { s.values.get(i - 1).copied().flatten().map(|v| v.to_string()).unwrap_or_default() }); }
        }
        rows
    }

    /// Takes the columns headed [`X_HEAD`] back out of a data sheet: for each
    /// series column left, the X values it had to itself.
    pub fn take_x_columns(rows: &mut [Vec<String>]) -> Vec<Option<Vec<String>>> {
        let (mut own, mut col) = (vec![], 1);
        while col < rows.first().map_or(0, Vec::len) {
            let x_at = |c: usize| rows[0].get(c).map(|h| h == X_HEAD.0 || h == X_HEAD.1);
            own.push((x_at(col) == Some(true) && x_at(col + 1) == Some(false)).then(|| {
                let mut x: Vec<String> = rows.iter_mut().map(|r| if col < r.len() { r.remove(col) } else { String::new() }).collect();
                x.remove(0);
                x
            }));
            col += 1;
        }
        own
    }

    /// Gives a scatter chart read from a data sheet the columns
    /// [`Chart::take_x_columns`] took out. Such series are not all as long, so
    /// the blank cells below the shorter ones are no points.
    pub fn set_own_x(&mut self, own: Vec<Option<Vec<String>>>) {
        if self.kind != ChartKind::Scatter || own.iter().all(Option::is_none) { return; }
        fn end<T>(v: &[T], filled: impl Fn(&T) -> bool) -> usize { v.iter().rposition(filled).map_or(0, |i| i + 1) }
        let text = |s: &String| !s.trim().is_empty();
        let shared = self.series.iter().zip(&own).filter(|(_, x)| x.is_none()).map(|(s, _)| end(&s.values, Option::is_some)).fold(end(&self.categories, text), usize::max);
        self.categories.truncate(shared);
        for (s, x) in self.series.iter_mut().zip(own) {
            let Some(mut x) = x else { s.values.truncate(shared); continue };
            x.truncate(end(&x, text));
            s.values.truncate(end(&s.values, Option::is_some).max(x.len()));
            s.x = Some(x).filter(|x| *x != self.categories);
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.kind != ChartKind::Combo {
            if self.series.iter().any(|series| series.plot.is_some()) { return Err("Only combo charts may assign a plot per series"); }
            if self.kind == ChartKind::Pie && (self.series.len() != 1 || self.series.iter().flat_map(|series| series.values.iter().flatten()).any(|value| *value < 0.)) {
                return Err("Pie charts require one nonnegative series");
            }
            if self.kind == ChartKind::Doughnut && (self.series.is_empty() || self.series.iter().flat_map(|series| series.values.iter().flatten()).any(|value| *value < 0.)) {
                return Err("Doughnut charts require nonnegative series");
            }
            return Ok(());
        }
        if !(2..=64).contains(&self.series.len()) { return Err("Combo charts require 2 to 64 series"); }
        if self.series.iter().any(|series| series.plot.is_none()) { return Err("Every combo series must be Column or Line"); }
        if !self.series.iter().any(|series| series.plot == Some(SeriesPlot::Column)) || !self.series.iter().any(|series| series.plot == Some(SeriesPlot::Line)) {
            return Err("Combo charts require at least one Column and one Line series");
        }
        if self.series.iter().fold(0usize, |count, series| count.saturating_add(series.values.len())) > 10_000 {
            return Err("Combo charts may contain at most 10000 value points");
        }
        if self.categories.len() > 10_000 { return Err("Combo charts may contain at most 10000 categories"); }
        if self.series.iter().flat_map(|series| series.values.iter().flatten()).any(|value| !value.is_finite()) {
            return Err("Combo chart values must be finite");
        }
        if self.series.iter().any(|series| series.category_formula.as_ref().is_some_and(String::is_empty) || series.value_formula.as_ref().is_some_and(String::is_empty)) {
            return Err("Combo chart formulas must not be empty");
        }
        if self.colors.iter().flatten().any(|color| *color > 0xFF_FFFF) || self.colors.iter().skip(self.series.len()).any(Option::is_some) {
            return Err("Combo chart colors must be valid RGB values assigned to a series");
        }
        Ok(())
    }

    pub fn set_kind(&mut self, kind: ChartKind) -> Result<(), &'static str> {
        let mut candidate = self.clone();
        match kind {
            ChartKind::Combo if self.kind != ChartKind::Combo => {
                let last = candidate.series.len().saturating_sub(1);
                for (index, series) in candidate.series.iter_mut().enumerate() {
                    series.plot = Some(if index == last { SeriesPlot::Line } else { SeriesPlot::Column });
                }
            }
            ChartKind::Combo => {}
            _ => for series in &mut candidate.series { series.plot = None; },
        }
        candidate.kind = kind;
        candidate.validate()?;
        *self = candidate;
        Ok(())
    }

    pub fn to_xml_validated(&self) -> Result<String, &'static str> {
        self.validate()?;
        Ok(self.to_xml())
    }

    pub fn parse(text: &str) -> Option<Self> {
        let root = xml::parse(text)?;
        let Some(plot) = root.find("plotArea") else { return title_only_chart(&root); };
        if plot.children.iter().filter(|n| n.name.ends_with("Chart")).count() > 1 {
            return parse_combo(text).map(|(chart, _)| chart);
        }
        let grouping = |n: &Node| n.child("grouping").and_then(|n| n.attr("val")).unwrap_or("standard").to_string();
        let (node, kind) = if let Some(n) = plot.child("barChart") {
            let bar = n.child("barDir").and_then(|n| n.attr("val")) == Some("bar");
            (n, match (grouping(n).as_str(), bar) { ("stacked", false) => ChartKind::StackedColumn, ("stacked", true) => ChartKind::StackedBar, ("percentStacked", false) => ChartKind::PercentColumn, ("percentStacked", true) => ChartKind::PercentBar, ("clustered" | "standard", true) => ChartKind::Bar, ("clustered" | "standard", false) => ChartKind::Column, _ => return None })
        }
            else if let Some(n) = plot.child("lineChart") { if grouping(n) != "standard" { return None; } (n, ChartKind::Line) }
            else if let Some(n) = plot.child("areaChart") { (n, match grouping(n).as_str() { "standard" => ChartKind::Area, "stacked" => ChartKind::StackedArea, "percentStacked" => ChartKind::PercentArea, _ => return None }) }
            else if let Some(n) = plot.child("scatterChart") { (n, ChartKind::Scatter) }
            else if let Some(n) = plot.child("doughnutChart") { (n, ChartKind::Doughnut) }
            else if let Some(n) = plot.child("radarChart") { (n, ChartKind::Radar) }
            else { (plot.child("pieChart")?, ChartKind::Pie) };
        if plot.children.iter().filter(|n| n.name.ends_with("Chart")).count() != 1 { return None; }
        let (cat_tag, val_tag) = if kind == ChartKind::Scatter { ("xVal", "yVal") } else { ("cat", "val") };
        let title = root.find("title").map(title_text).unwrap_or_default();
        let mut chart = Chart { title, kind, categories: vec![], series: vec![], colors: vec![] };
        let mut xs = vec![];
        for s in node.children.iter().filter(|n| n.name == "ser") {
            let cat = s.child(cat_tag);
            let labels = || cat.and_then(|n| n.find("strCache").or_else(|| n.find("strLit")).or_else(|| n.find("numCache")).or_else(|| n.find("numLit"))).map(points).unwrap_or_default();
            if kind == ChartKind::Scatter { xs.push(labels()); }
            if chart.categories.is_empty() { chart.categories = labels(); }
            let val = s.child(val_tag)?;
            let values = val.find("numCache").or_else(|| val.find("numLit")).map(points).unwrap_or_default().iter().map(|s| s.parse::<f64>().ok().filter(|v| v.is_finite())).collect();
            chart.series.push(Series { name: s.child("tx").and_then(|n| n.find("v")).map(Node::texts).unwrap_or_default(), values,
                category_formula: cat.and_then(|n| n.find("f")).map(Node::texts), value_formula: val.find("f").map(Node::texts), plot: None, x: None });
            if !kind.point_colors() {
                let sppr = if kind == ChartKind::Scatter { s.child("marker").and_then(|m| m.child("spPr")).or_else(|| s.child("spPr")) } else { s.child("spPr") };
                chart.colors.push(sppr.and_then(|sp|color_from_sppr(sp,kind.lines() && kind != ChartKind::Scatter)));
            }
        }
        // Every scatter series says where its own points are.
        for (s, x) in chart.series.iter_mut().zip(xs) { if x != chart.categories { s.x = Some(x); } }
        if kind.point_colors() {
            for series in node.children.iter().filter(|n| n.name == "ser") {
                for point in series.children.iter().filter(|n| n.name == "dPt") {
                    let Some(index) = point.child("idx").and_then(|n| n.attr("val")).and_then(|s| s.parse::<usize>().ok()).filter(|i| *i < 10000) else { continue };
                    let Some(color) = point.child("spPr").and_then(|sp|color_from_sppr(sp,false)) else { continue };
                    if chart.colors.len() <= index { chart.colors.resize(index + 1, None); }
                    chart.colors[index] = Some(color);
                }
            }
        } else if !chart.colors.iter().any(Option::is_some) {
            chart.colors.clear();
        }
        if chart.kind==ChartKind::Pie && (chart.series.len()!=1 || chart.series.iter().flat_map(|s|s.values.iter().flatten()).any(|v|*v<0.)) { return None; }
        if chart.kind==ChartKind::Doughnut && chart.validate().is_err() { return None; }
        Some(chart)
    }

    pub fn to_xml(&self) -> String {
        if self.kind == ChartKind::Combo { return self.to_combo_xml(); }
        self.to_single_type_xml()
    }

    fn series_xml(&self, i: usize, s: &Series) -> String {
        let labels = if self.kind == ChartKind::Scatter { self.series_x(s) } else { &self.categories };
        let cats: String = labels.iter().enumerate().map(|(i, c)| format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(c))).collect();
        let cp = format!("<c:ptCount val=\"{}\"/>{cats}", labels.len());
        // Scatter X values are numbers when every one of them reads as one.
        let numeric_x = self.kind == ChartKind::Scatter && !labels.is_empty() && labels.iter().all(|c| c.trim().parse::<f64>().is_ok_and(f64::is_finite));
        let cat = match (&s.category_formula, numeric_x) {
            (Some(f), false) => format!("<c:strRef><c:f>{}</c:f><c:strCache>{cp}</c:strCache></c:strRef>", esc(f)),
            (None, false) => format!("<c:strLit>{cp}</c:strLit>"),
            (f, true) => {
                let pts: String = labels.iter().enumerate().map(|(i, c)| format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(c.trim()))).collect();
                let cache = format!("<c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>{pts}", labels.len());
                match f { Some(f) => format!("<c:numRef><c:f>{}</c:f><c:numCache>{cache}</c:numCache></c:numRef>", esc(f)), None => format!("<c:numLit>{cache}</c:numLit>") }
            }
        };
        let values: String = s.values.iter().enumerate().filter_map(|(j, v)| v.filter(|n| n.is_finite()).map(|v| format!("<c:pt idx=\"{j}\"><c:v>{v}</c:v></c:pt>"))).collect();
        let vp = format!("<c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>{values}", s.values.len());
        let val = match &s.value_formula { Some(f) => format!("<c:numRef><c:f>{}</c:f><c:numCache>{vp}</c:numCache></c:numRef>", esc(f)), None => format!("<c:numLit>{vp}</c:numLit>") };
        let color = if self.kind.point_colors() { String::new() }
            else if self.kind == ChartKind::Scatter { let fill = self.colors.get(i).copied().flatten().map(|c| format!("<c:spPr><a:solidFill><a:srgbClr val=\"{:06X}\"/></a:solidFill></c:spPr>", c & 0xFF_FFFF)).unwrap_or_default(); format!("<c:spPr><a:ln w=\"19050\"><a:noFill/></a:ln></c:spPr><c:marker><c:symbol val=\"circle\"/><c:size val=\"5\"/>{fill}</c:marker>") }
            else { self.colors.get(i).copied().flatten().map(color_sppr).unwrap_or_default() };
        let pie_colors = if self.kind.point_colors() {
            self.colors.iter().take(10000).enumerate().filter_map(|(idx, color)| color.map(|color| format!("<c:dPt><c:idx val=\"{idx}\"/>{}</c:dPt>", color_sppr(color)))).collect()
        } else { String::new() };
        let (cat_tag, val_tag) = if self.kind == ChartKind::Scatter { ("xVal", "yVal") } else { ("cat", "val") };
        // A scatter series without any X values counts 1, 2, 3 ….
        let cat = if self.kind == ChartKind::Scatter && s.category_formula.is_none() && s.x.as_ref().is_some_and(Vec::is_empty) { String::new() } else { format!("<c:{cat_tag}>{cat}</c:{cat_tag}>") };
        format!("<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/><c:tx><c:v>{}</c:v></c:tx>{color}{pie_colors}{cat}<c:{val_tag}>{val}</c:{val_tag}></c:ser>", esc(&s.name))
    }

    fn to_single_type_xml(&self) -> String {
        let mut series = String::new();
        for (i, s) in self.series.iter().enumerate() { series.push_str(&self.series_xml(i, s)); }
        let stacked_bar = "<c:overlap val=\"100\"/>";
        let (tag, options, after) = match self.kind {
            ChartKind::Column => ("barChart", "<c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>", ""), ChartKind::Bar => ("barChart", "<c:barDir val=\"bar\"/><c:grouping val=\"clustered\"/>", ""),
            ChartKind::StackedColumn => ("barChart", "<c:barDir val=\"col\"/><c:grouping val=\"stacked\"/>", stacked_bar), ChartKind::PercentColumn => ("barChart", "<c:barDir val=\"col\"/><c:grouping val=\"percentStacked\"/>", stacked_bar),
            ChartKind::StackedBar => ("barChart", "<c:barDir val=\"bar\"/><c:grouping val=\"stacked\"/>", stacked_bar), ChartKind::PercentBar => ("barChart", "<c:barDir val=\"bar\"/><c:grouping val=\"percentStacked\"/>", stacked_bar),
            ChartKind::Line => ("lineChart", "<c:grouping val=\"standard\"/>", ""), ChartKind::Pie => ("pieChart", "<c:varyColors val=\"1\"/>", ""),
            ChartKind::Area => ("areaChart", "<c:grouping val=\"standard\"/>", ""), ChartKind::StackedArea => ("areaChart", "<c:grouping val=\"stacked\"/>", ""), ChartKind::PercentArea => ("areaChart", "<c:grouping val=\"percentStacked\"/>", ""),
            ChartKind::Scatter => ("scatterChart", "<c:scatterStyle val=\"lineMarker\"/><c:varyColors val=\"0\"/>", ""),
            ChartKind::Doughnut => ("doughnutChart", "<c:varyColors val=\"1\"/>", "<c:firstSliceAng val=\"0\"/><c:holeSize val=\"50\"/>"),
            ChartKind::Radar => ("radarChart", "<c:radarStyle val=\"marker\"/><c:varyColors val=\"0\"/>", ""),
            ChartKind::Combo => unreachable!(),
        };
        let ids = if self.kind.point_colors() { "" } else { "<c:axId val=\"100\"/><c:axId val=\"200\"/>" };
        let axes = if self.kind.point_colors() { String::new() } else {
            let (cat_pos, val_pos) = if self.kind.horizontal() { ("l", "b") } else { ("b", "l") };
            let value_axis = |id: u32, pos: &str, cross: u32, grid: &str| format!("<c:valAx><c:axId val=\"{id}\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"{pos}\"/>{grid}<c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:crossAx val=\"{cross}\"/><c:crosses val=\"autoZero\"/></c:valAx>");
            if self.kind == ChartKind::Scatter { format!("{}{}", value_axis(100, "b", 200, ""), value_axis(200, "l", 100, "<c:majorGridlines/>")) }
            else { format!("<c:catAx><c:axId val=\"100\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"{cat_pos}\"/><c:crossAx val=\"200\"/><c:crosses val=\"autoZero\"/></c:catAx>{}", value_axis(200, val_pos, 100, "<c:majorGridlines/>")) }
        };
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/>{}</c:rich></c:tx></c:title><c:plotArea><c:layout/><c:{tag}>{options}{series}{after}{ids}</c:{tag}>{axes}</c:plotArea><c:legend><c:legendPos val=\"b\"/></c:legend><c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart></c:chartSpace>", title_paragraphs(&self.title))
    }

    fn to_combo_xml(&self) -> String {
        let group = |plot: SeriesPlot| {
            let series: String = self.series.iter().enumerate().filter(|(_, series)| series.plot == Some(plot)).map(|(index, series)| self.series_xml(index, series)).collect();
            let (tag, options) = match plot { SeriesPlot::Column => ("barChart", "<c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>"), SeriesPlot::Line => ("lineChart", "<c:grouping val=\"standard\"/>") };
            format!("<c:{tag}>{options}{series}<c:axId val=\"100\"/><c:axId val=\"200\"/></c:{tag}>")
        };
        let axes = "<c:catAx><c:axId val=\"100\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"b\"/><c:crossAx val=\"200\"/><c:crosses val=\"autoZero\"/></c:catAx><c:valAx><c:axId val=\"200\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"l\"/><c:majorGridlines/><c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:crossAx val=\"100\"/><c:crosses val=\"autoZero\"/></c:valAx>";
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{}</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:layout/>{}{}{}</c:plotArea><c:legend><c:legendPos val=\"b\"/></c:legend><c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart></c:chartSpace>", esc(&self.title), group(SeriesPlot::Column), group(SeriesPlot::Line), axes)
    }
}

const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const DRAWING_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

#[derive(Debug)]
struct StrictNode {
    namespace: String,
    name: String,
    attributes: Vec<(String, String, String)>,
    children: Vec<StrictNode>,
    text: String,
}

impl StrictNode {
    fn child(&self, namespace: &str, name: &str) -> Option<&Self> {
        let mut children = self.children.iter().filter(|node| node.namespace == namespace && node.name == name);
        let child = children.next()?;
        if children.next().is_some() { None } else { Some(child) }
    }

    fn children(&self, namespace: &str, name: &str) -> Vec<&Self> {
        self.children.iter().filter(|node| node.namespace == namespace && node.name == name).collect()
    }

    fn attr(&self, name: &str) -> Option<&str> {
        let mut attributes = self.attributes.iter().filter(|(namespace, local, _)| namespace.is_empty() && local == name).map(|(_, _, value)| value.as_str());
        let value = attributes.next()?;
        if attributes.next().is_some() { None } else { Some(value) }
    }

}

fn namespace_uri(result: ResolveResult<'_>) -> Option<String> {
    match result {
        ResolveResult::Unbound => Some(String::new()),
        ResolveResult::Bound(namespace) => std::str::from_utf8(namespace.as_ref()).ok().map(str::to_owned),
        ResolveResult::Unknown(_) => None,
    }
}

fn strict_node(reader: &NsReader<&[u8]>, namespace: &str, element: &BytesStart<'_>) -> Option<StrictNode> {
    let name = String::from_utf8(element.local_name().as_ref().to_vec()).ok()?;
    let mut attributes = Vec::new();
    for attribute in element.attributes().with_checks(true) {
        let attribute = attribute.ok()?;
        if attribute.key.as_namespace_binding().is_some() { continue; }
        let (namespace, name) = reader.resolve_attribute(attribute.key);
        let namespace = namespace_uri(namespace)?;
        let name = String::from_utf8(name.as_ref().to_vec()).ok()?;
        let value = attribute.unescape_value().ok()?.into_owned();
        attributes.push((namespace, name, value));
    }
    Some(StrictNode { namespace: namespace.to_owned(), name, attributes, children: Vec::new(), text: String::new() })
}

fn append_strict_node(root: &mut Option<StrictNode>, stack: &mut [StrictNode], node: StrictNode) -> Option<()> {
    if let Some(parent) = stack.last_mut() { parent.children.push(node); }
    else if root.is_none() { *root = Some(node); }
    else { return None; }
    Some(())
}

fn parse_strict_xml(text: &str) -> Option<StrictNode> {
    let mut reader = NsReader::from_str(text);
    let mut stack = Vec::new();
    let mut root = None;
    loop {
        let (namespace, event) = reader.read_resolved_event().ok()?;
        match event {
            Event::Start(element) => {
                if stack.is_empty() && root.is_some() { return None; }
                let namespace = namespace_uri(namespace)?;
                stack.push(strict_node(&reader, &namespace, &element)?);
            }
            Event::Empty(element) => {
                let namespace = namespace_uri(namespace)?;
                append_strict_node(&mut root, &mut stack, strict_node(&reader, &namespace, &element)?)?;
            }
            Event::End(_) => {
                let node = stack.pop()?;
                append_strict_node(&mut root, &mut stack, node)?;
            }
            Event::Text(value) => {
                let value = value.unescape().ok()?;
                if let Some(node) = stack.last_mut() { node.text.push_str(&value); }
                else if !value.trim().is_empty() { return None; }
            }
            Event::CData(value) => {
                let value = value.decode().ok()?;
                if let Some(node) = stack.last_mut() { node.text.push_str(&value); }
                else if !value.trim().is_empty() { return None; }
            }
            Event::DocType(_) => return None,
            Event::Eof => return if stack.is_empty() { root } else { None },
            _ => {}
        }
    }
}

fn one_child<'a>(parent: &'a StrictNode, namespace: &str, names: &[&str]) -> Option<&'a StrictNode> {
    let mut found = parent.children.iter().filter(|node| node.namespace == namespace && names.contains(&node.name.as_str()));
    let node = found.next()?;
    if found.next().is_some() { None } else { Some(node) }
}

fn only_attributes(node: &StrictNode, names: &[&str]) -> bool {
    node.attributes.iter().all(|(namespace, name, _)| namespace.is_empty() && names.contains(&name.as_str()))
}

fn leaf_attribute<'a>(node: &'a StrictNode, name: &str) -> Option<&'a str> {
    if !only_attributes(node, &[name]) || !node.children.is_empty() || !node.text.trim().is_empty() { return None; }
    node.attr(name)
}

fn empty_leaf(node: &StrictNode) -> Option<()> {
    if node.attributes.is_empty() && node.children.is_empty() && node.text.trim().is_empty() { Some(()) } else { None }
}

fn strict_points(cache: &StrictNode, numeric: bool) -> Option<Vec<String>> {
    let allowed = if numeric { &["formatCode", "ptCount", "pt"][..] } else { &["ptCount", "pt"][..] };
    if !cache.attributes.is_empty() || !cache.text.trim().is_empty() || cache.children.iter().any(|child| child.namespace != CHART_NS || !allowed.contains(&child.name.as_str())) { return None; }
    let count_node = cache.child(CHART_NS, "ptCount")?;
    let count = leaf_attribute(count_node, "val")?.parse::<usize>().ok()?;
    if cache.children(CHART_NS, "formatCode").len() > 1 || cache.child(CHART_NS, "formatCode").is_some_and(|format| !format.attributes.is_empty() || !format.children.is_empty()) { return None; }
    if count > 10_000 { return None; }
    let mut points = vec![String::new(); count];
    let mut seen = HashSet::new();
    for point in cache.children(CHART_NS, "pt") {
        if !only_attributes(point, &["idx"]) || point.children.len() != 1 || point.children.iter().any(|child| child.namespace != CHART_NS || child.name != "v") || !point.text.trim().is_empty() { return None; }
        let index = point.attr("idx")?.parse::<usize>().ok()?;
        if index >= count || !seen.insert(index) { return None; }
        let value = point.child(CHART_NS, "v")?;
        if !value.attributes.is_empty() || !value.children.is_empty() { return None; }
        points[index] = value.text.clone();
    }
    Some(points)
}

fn strict_formula(reference: &StrictNode) -> Option<String> {
    let formula = reference.child(CHART_NS, "f")?;
    if !reference.text.trim().is_empty() || reference.children(CHART_NS, "f").len() != 1 || !formula.attributes.is_empty() || !formula.children.is_empty() { return None; }
    (!formula.text.is_empty()).then(|| formula.text.clone())
}

fn strict_categories(category: &StrictNode) -> Option<(Option<String>, Vec<String>)> {
    if !category.attributes.is_empty() || category.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "strRef" | "strLit" | "numRef")) { return None; }
    let source = one_child(category, CHART_NS, &["strRef", "strLit", "numRef"])?;
    if !source.attributes.is_empty() || !source.text.trim().is_empty() { return None; }
    match source.name.as_str() {
        "strRef" | "numRef" => {
            let (formula_name, cache_name, numeric) = if source.name == "strRef" { ("f", "strCache", false) } else { ("f", "numCache", true) };
            if source.children.iter().any(|child| child.namespace != CHART_NS || ![formula_name, cache_name].contains(&child.name.as_str())) { return None; }
            let formula = strict_formula(source)?;
            if source.children(CHART_NS, cache_name).len() > 1 { return None; }
            let cache = match source.child(CHART_NS, cache_name) { Some(cache) => strict_points(cache, numeric)?, None => Vec::new() };
            Some((Some(formula), cache))
        }
        "strLit" => Some((None, strict_points(source, false)?)),
        _ => None,
    }
}

fn strict_values(value: &StrictNode) -> Option<(Option<String>, Vec<Option<f64>>)> {
    if !value.attributes.is_empty() || !value.text.trim().is_empty() || value.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "numRef" | "numLit")) { return None; }
    let source = one_child(value, CHART_NS, &["numRef", "numLit"])?;
    if !source.attributes.is_empty() || !source.text.trim().is_empty() { return None; }
    let (formula, cache) = if source.name == "numRef" {
        if source.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "f" | "numCache")) { return None; }
        let formula = strict_formula(source)?;
        if source.children(CHART_NS, "numCache").len() > 1 { return None; }
        let cache = match source.child(CHART_NS, "numCache") { Some(cache) => strict_points(cache, true)?, None => Vec::new() };
        (Some(formula), cache)
    } else {
        (None, strict_points(source, true)?)
    };
    let values = cache.iter().map(|value| {
        if value.is_empty() { Some(None) }
        else { let number = value.parse::<f64>().ok()?; number.is_finite().then_some(Some(number)) }
    }).collect::<Option<Vec<_>>>()?;
    Some((formula, values))
}

fn strict_text(source: &StrictNode, allow_string_reference: bool) -> Option<String> {
    let allowed = if allow_string_reference { &["v", "rich", "strRef"][..] } else { &["v", "rich"][..] };
    if !source.attributes.is_empty() || !source.text.trim().is_empty() || source.children.iter().any(|child| child.namespace != CHART_NS || !allowed.contains(&child.name.as_str())) { return None; }
    let text = one_child(source, CHART_NS, allowed)?;
    if text.name == "v" {
        if !text.attributes.is_empty() || !text.children.is_empty() { return None; }
        return Some(text.text.clone());
    }
    if text.name == "strRef" {
        if !text.attributes.is_empty() || text.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "f" | "strCache")) { return None; }
        strict_formula(text)?;
        let cache = text.child(CHART_NS, "strCache")?;
        let values = strict_points(cache, false)?;
        if values.len() != 1 || cache.children(CHART_NS, "pt").len() != 1 { return None; }
        return values.into_iter().next();
    }
    if !text.attributes.is_empty() || text.children.iter().any(|child| child.namespace != DRAWING_NS || !matches!(child.name.as_str(), "bodyPr" | "lstStyle" | "p"))
        || text.children(DRAWING_NS, "bodyPr").len() > 1 || text.children(DRAWING_NS, "lstStyle").len() > 1 { return None; }
    if text.children.iter().filter(|child| child.namespace == DRAWING_NS && matches!(child.name.as_str(), "bodyPr" | "lstStyle"))
        .any(|child| !child.attributes.is_empty() || !child.children.is_empty()) { return None; }
    let paragraphs = text.children(DRAWING_NS, "p");
    if paragraphs.len() != 1 { return None; }
    let mut result = String::new();
    for paragraph in paragraphs {
        if !paragraph.attributes.is_empty() || paragraph.children.iter().any(|child| child.namespace != DRAWING_NS || child.name != "r") { return None; }
        for run in paragraph.children(DRAWING_NS, "r") {
            if !run.attributes.is_empty() || run.children.len() != 1 || run.children.iter().any(|child| child.namespace != DRAWING_NS || child.name != "t") { return None; }
            let value = run.child(DRAWING_NS, "t")?;
            if !value.attributes.is_empty() || !value.children.is_empty() { return None; }
            result.push_str(&value.text);
        }
    }
    Some(result)
}

fn strict_series(series: &StrictNode, plot: SeriesPlot) -> Option<(Series, Vec<String>, Option<u32>, u32, u32)> {
    if !series.attributes.is_empty() || !series.text.trim().is_empty() || series.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "idx" | "order" | "tx" | "spPr" | "cat" | "val")) { return None; }
    if series.children(CHART_NS, "tx").len() > 1 || series.children(CHART_NS, "spPr").len() > 1 { return None; }
    let idx = leaf_attribute(one_child(series, CHART_NS, &["idx"])?, "val")?.parse::<u32>().ok()?;
    let order = leaf_attribute(one_child(series, CHART_NS, &["order"])?, "val")?.parse::<u32>().ok()?;
    let category = one_child(series, CHART_NS, &["cat"])?;
    let value = one_child(series, CHART_NS, &["val"])?;
    let (category_formula, categories) = strict_categories(category)?;
    let (value_formula, values) = strict_values(value)?;
    let name = match series.child(CHART_NS, "tx") { Some(title) => strict_text(title, true)?, None => String::new() };
    let color = match series.child(CHART_NS, "spPr") { Some(properties) => strict_color(properties, plot == SeriesPlot::Line)?, None => None };
    Some((Series { name, values, category_formula, value_formula, plot: Some(plot),x:None }, categories, color, idx, order))
}

fn strict_rgb_fill(fill: Option<&StrictNode>) -> Option<Option<u32>> {
    let Some(fill) = fill else { return Some(None); };
    if !fill.attributes.is_empty() || !fill.text.trim().is_empty() || fill.children.len() != 1 { return None; }
    let color = fill.children.first()?;
    if color.namespace != DRAWING_NS || color.name != "srgbClr" || !color.children.is_empty() { return None; }
    let value = leaf_attribute(color, "val")?;
    if value.len() != 6 { return None; }
    Some(Some(u32::from_str_radix(value, 16).ok()?))
}

fn strict_color(properties: &StrictNode, line: bool) -> Option<Option<u32>> {
    if !properties.attributes.is_empty() || !properties.text.trim().is_empty() || properties.children.iter().any(|child| child.namespace != DRAWING_NS || !matches!(child.name.as_str(), "solidFill" | "ln"))
        || properties.children(DRAWING_NS, "solidFill").len() > 1 || properties.children(DRAWING_NS, "ln").len() > 1 { return None; }
    let fill = strict_rgb_fill(properties.child(DRAWING_NS, "solidFill"))?;
    let stroke = match properties.child(DRAWING_NS, "ln") {
        Some(stroke) if !stroke.attributes.is_empty() || stroke.children.iter().any(|child| child.namespace != DRAWING_NS || child.name != "solidFill") || stroke.children(DRAWING_NS, "solidFill").len() > 1 => return None,
        Some(stroke) => strict_rgb_fill(stroke.child(DRAWING_NS, "solidFill"))?,
        None => None,
    };
    if fill.is_some() && stroke.is_some() && fill != stroke { return None; }
    Some(if line { stroke.or(fill) } else { fill.or(stroke) })
}

fn axis_id(axis: &StrictNode) -> Option<u32> {
    leaf_attribute(one_child(axis, CHART_NS, &["axId"])?, "val")?.parse::<u32>().ok().filter(|id| *id != 0)
}

fn validate_combo_axis(axis: &StrictNode, name: &str, expected_id: u32, cross_id: u32, position: &str) -> Option<()> {
    if axis.name != name || !axis.attributes.is_empty() || !axis.text.trim().is_empty() || axis_id(axis)? != expected_id { return None; }
    if axis.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "axId" | "scaling" | "axPos" | "crossAx" | "crosses" | "majorGridlines" | "numFmt")) { return None; }
    if axis.children(CHART_NS, "majorGridlines").len() > 1 || axis.children(CHART_NS, "numFmt").len() > 1 { return None; }
    let scaling = one_child(axis, CHART_NS, &["scaling"])?;
    if !scaling.attributes.is_empty() || !scaling.text.trim().is_empty() || scaling.children.iter().any(|child| child.namespace != CHART_NS || child.name != "orientation") { return None; }
    if leaf_attribute(one_child(scaling, CHART_NS, &["orientation"])?, "val")? != "minMax" { return None; }
    if leaf_attribute(one_child(axis, CHART_NS, &["axPos"])?, "val")? != position { return None; }
    if leaf_attribute(one_child(axis, CHART_NS, &["crossAx"])?, "val")?.parse::<u32>().ok()? != cross_id { return None; }
    if leaf_attribute(one_child(axis, CHART_NS, &["crosses"])?, "val")? != "autoZero" { return None; }
    if axis.child(CHART_NS, "majorGridlines").is_some_and(|gridlines| empty_leaf(gridlines).is_none()) { return None; }
    if axis.child(CHART_NS, "numFmt").is_some_and(|format| !only_attributes(format, &["formatCode", "sourceLinked"]) || !format.children.is_empty() || !format.text.trim().is_empty() || format.attr("formatCode") != Some("General") || format.attr("sourceLinked") != Some("1")) { return None; }
    Some(())
}

type NamespaceScope=BTreeMap<String,String>;
const OFFICE_CHART_EXT_NS:&str="http://schemas.microsoft.com/office/drawing/2012/chart";

fn resolved_element(text:&str,node:&Node,inherited:&NamespaceScope)->Option<(NamespaceScope,String)> {
    let mut scope=inherited.clone();let mut declarations=HashSet::new();
    for (name,value) in &node.attrs {
        let prefix=if name=="xmlns" {Some("")} else {name.strip_prefix("xmlns:")};
        let Some(prefix)=prefix else {continue};
        if !declarations.insert(prefix.to_string()) {return None;}
        let expected=match prefix {"c"=>Some(CHART_NS),"a"=>Some(DRAWING_NS),"c15"=>Some(OFFICE_CHART_EXT_NS),"xml"=>Some("http://www.w3.org/XML/1998/namespace"),"xmlns"=>return None,_=>None};
        if expected.is_some_and(|expected|expected!=value){return None;}
        scope.insert(prefix.to_string(),value.clone());
    }
    let raw=text.get(node.span.0..node.span.1)?.strip_prefix('<')?;
    let qname=raw.split(|ch:char|ch.is_ascii_whitespace()||matches!(ch,'/'|'>')).next()?;
    let (prefix,local)=qname.split_once(':').unwrap_or(("",qname));
    if local!=node.name||prefix=="xmlns" {return None;}
    let namespace=if prefix=="xml" {"http://www.w3.org/XML/1998/namespace".to_string()}else{scope.get(prefix).cloned().unwrap_or_default()};
    if !prefix.is_empty()&&!scope.contains_key(prefix) {return None;}
    if (prefix=="c"&&namespace!=CHART_NS)||(prefix=="a"&&namespace!=DRAWING_NS)||(prefix=="c15"&&namespace!=OFFICE_CHART_EXT_NS) {return None;}
    Some((scope,namespace))
}

fn validate_namespace_tree(text:&str,node:&Node,inherited:&NamespaceScope)->Option<()> {
    let (scope,_)=resolved_element(text,node,inherited)?;
    for child in &node.children {validate_namespace_tree(text,child,&scope)?;}
    Some(())
}

fn node_text_is_whitespace(node:&Node)->bool {node.text.trim().is_empty()}
fn node_attrs_are(node:&Node,allowed:&[&str])->bool {
    let mut seen=HashSet::new();node.attrs.iter().all(|(name,_)|allowed.contains(&name.as_str())&&seen.insert(name.as_str()))
}
fn child_count(node:&Node,name:&str)->usize {node.children.iter().filter(|child|child.name==name).count()}
fn children_are(node:&Node,allowed:&[&str])->bool {node.children.iter().all(|child|allowed.contains(&child.name.as_str()))}

fn safe_style_node(text:&str,node:&Node,inherited:&NamespaceScope)->bool {
    let Some((scope,namespace))=resolved_element(text,node,inherited) else {return false;};
    if !node_text_is_whitespace(node) {return false;}
    match (namespace.as_str(),node.name.as_str()) {
        (CHART_NS,"spPr")=>node.attrs.is_empty()&&children_are(node,&["solidFill","noFill","ln"])
            &&child_count(node,"solidFill")<=1&&child_count(node,"noFill")<=1&&child_count(node,"ln")<=1
            &&!(child_count(node,"solidFill")>0&&child_count(node,"noFill")>0)
            &&node.children.iter().all(|child|safe_style_node(text,child,&scope)),
        (DRAWING_NS,"solidFill")=>node.attrs.is_empty()&&node.children.len()==1&&node.children[0].name=="srgbClr"&&safe_style_node(text,&node.children[0],&scope),
        (DRAWING_NS,"srgbClr")=>node_attrs_are(node,&["val"])&&node.children.is_empty()&&node.attr("val").is_some_and(|value|value.len()==6&&u32::from_str_radix(value,16).is_ok()),
        (DRAWING_NS,"noFill"|"round")=>node.attrs.is_empty()&&node.children.is_empty(),
        (DRAWING_NS,"ln")=>node_attrs_are(node,&["w"])&&node.attr("w").is_none_or(|value|value.parse::<u32>().is_ok())
            &&children_are(node,&["solidFill","noFill","round"])&&child_count(node,"solidFill")<=1&&child_count(node,"noFill")<=1&&child_count(node,"round")<=1
            &&!(child_count(node,"solidFill")>0&&child_count(node,"noFill")>0)
            &&node.children.iter().all(|child|safe_style_node(text,child,&scope)),
        _=>false,
    }
}

fn valid_text_style_attrs(node:&Node)->bool {
    node.attrs.iter().all(|(name,value)|match name.as_str() {
        "b"|"i"=>matches!(value.as_str(),"0"|"1"),
        "sz"=>value.parse::<u32>().ok().is_some_and(|value|(1..=400_000).contains(&value)),
        "spc"|"baseline"=>value.parse::<i32>().ok().is_some_and(|value|(-400_000..=400_000).contains(&value)),
        "strike"=>matches!(value.as_str(),"noStrike"|"sngStrike"|"dblStrike"),
        "lang"=>!value.is_empty(),
        "u"=>matches!(value.as_str(),"none"|"sng"|"dbl"|"heavy"|"words"|"dotted"|"dash"|"dotDash"|"dotDotDash"|"wavy"),
        "cap"=>matches!(value.as_str(),"none"|"small"|"all"),
        _=>false,
    })
}

fn safe_text_style(text:&str,node:&Node,inherited:&NamespaceScope)->bool {
    let Some((scope,namespace))=resolved_element(text,node,inherited) else {return false;};
    let empty=node_text_is_whitespace(node);
    match (namespace.as_str(),node.name.as_str()) {
        (CHART_NS,"rich"|"txPr")=>node.attrs.is_empty()&&empty&&children_are(node,&["bodyPr","lstStyle","p"])
            &&child_count(node,"bodyPr")==1&&child_count(node,"lstStyle")==1&&child_count(node,"p")==1
            &&node.children.iter().all(|child|safe_text_style(text,child,&scope)),
        (DRAWING_NS,"bodyPr")=>node_attrs_are(node,&["rot","wrap"])&&node.children.is_empty()&&empty
            &&node.attr("rot").is_none_or(|value|value.parse::<i32>().is_ok_and(|value|(-21_600_000..=21_600_000).contains(&value)))
            &&node.attr("wrap").is_none_or(|value|matches!(value,"square"|"none")),
        (DRAWING_NS,"lstStyle")=>node.attrs.is_empty()&&node.children.is_empty()&&empty,
        (DRAWING_NS,"p")=>node.attrs.is_empty()&&empty&&children_are(node,&["pPr","r","endParaRPr"])
            &&child_count(node,"pPr")<=1&&child_count(node,"endParaRPr")<=1&&!node.children.is_empty()
            &&node.children.iter().all(|child|safe_text_style(text,child,&scope)),
        (DRAWING_NS,"pPr")=>node.attrs.is_empty()&&empty&&children_are(node,&["defRPr"])&&child_count(node,"defRPr")<=1
            &&node.children.iter().all(|child|safe_text_style(text,child,&scope)),
        (DRAWING_NS,"r")=>node.attrs.is_empty()&&empty&&children_are(node,&["rPr","t"])&&child_count(node,"rPr")<=1&&child_count(node,"t")==1
            &&node.children.iter().all(|child|safe_text_style(text,child,&scope)),
        (DRAWING_NS,"rPr"|"defRPr"|"endParaRPr")=>valid_text_style_attrs(node)&&empty&&children_are(node,&["solidFill","latin","ea","uFillTx"])
            &&child_count(node,"solidFill")<=1&&child_count(node,"latin")<=1&&child_count(node,"ea")<=1&&child_count(node,"uFillTx")<=1
            &&node.children.iter().all(|child|safe_text_style(text,child,&scope)),
        (DRAWING_NS,"uFillTx")=>node.attrs.is_empty()&&node.children.is_empty()&&empty,
        (DRAWING_NS,"t")=>node.attrs.is_empty()&&node.children.is_empty(),
        (DRAWING_NS,"solidFill")=>safe_style_node(text,node,inherited),
        (DRAWING_NS,"latin"|"ea")=>node_attrs_are(node,&["typeface"])&&node.attr("typeface").is_some_and(|value|!value.is_empty())&&node.children.is_empty()&&empty,
        _=>false,
    }
}

fn safe_data_label_extension(text:&str,node:&Node,inherited:&NamespaceScope)->bool {
    let Some((scope,namespace))=resolved_element(text,node,inherited) else {return false;};
    if namespace!=CHART_NS||node.name!="extLst"||!node.attrs.is_empty()||!node_text_is_whitespace(node)||node.children.len()!=1{return false;}
    let ext=&node.children[0];let Some((ext_scope,ext_namespace))=resolved_element(text,ext,&scope) else {return false;};
    if ext_namespace!=CHART_NS||ext.name!="ext"||!node_text_is_whitespace(ext)||ext.children.len()!=1
        ||!node_attrs_are(ext,&["uri","xmlns:c15"])||ext.attr("uri")!=Some("{CE6537A1-D6FC-4f65-9D91-7224C49458BB}")
        ||ext.attrs.iter().find(|(name,_)|name=="xmlns:c15").is_none_or(|(_,value)|value!=OFFICE_CHART_EXT_NS) {return false;}
    let entry=&ext.children[0];let Some((_,entry_namespace))=resolved_element(text,entry,&ext_scope) else {return false;};
    entry_namespace==OFFICE_CHART_EXT_NS&&entry.name=="showLeaderLines"&&node_attrs_are(entry,&["val"])
        &&entry.attr("val")==Some("1")&&entry.children.is_empty()&&node_text_is_whitespace(entry)
}

fn hidden_data_labels(text:&str,node:&Node,inherited:&NamespaceScope)->bool {
    let Some((scope,namespace))=resolved_element(text,node,inherited) else {return false;};
    let flags=["showLegendKey","showVal","showCatName","showSerName","showPercent"];
    if namespace!=CHART_NS||node.name!="dLbls"||!node.attrs.is_empty()||!node_text_is_whitespace(node)||!children_are(node,&["txPr","dLblPos","showLegendKey","showVal","showCatName","showSerName","showPercent","separator","showLeaderLines","extLst"]){return false;}
    if flags.iter().any(|flag|child_count(node,flag)!=1){return false;}
    if ["txPr","dLblPos","separator","showLeaderLines","extLst"].iter().any(|name|child_count(node,name)>1){return false;}
    node.children.iter().all(|child|{
        let Some((_,child_namespace))=resolved_element(text,child,&scope) else {return false;};
        if child_namespace!=CHART_NS||!node_text_is_whitespace(child){return false;}
        match child.name.as_str() {
            "txPr"=>safe_text_style(text,child,&scope),
            "dLblPos"=>node_attrs_are(child,&["val"])&&matches!(child.attr("val"),Some("bestFit"|"b"|"ctr"|"inBase"|"inEnd"|"l"|"outEnd"|"r"|"t"))&&child.children.is_empty(),
            "separator"=>child.attrs.is_empty()&&child.children.is_empty()&&child.text==" ",
            "showLeaderLines"=>node_attrs_are(child,&["val"])&&child.attr("val")==Some("1")&&child.children.is_empty(),
            name if flags.contains(&name)=>node_attrs_are(child,&["val"])&&child.attr("val")==Some("0")&&child.children.is_empty(),
            "extLst"=>safe_data_label_extension(text,child,&scope),
            _=>false,
        }
    })
}

fn parent_is(path:&[(String,String)],namespace:&str,names:&[&str])->bool {
    path.last().is_some_and(|(parent_namespace,name)|parent_namespace==namespace&&names.contains(&name.as_str()))
}

fn ancestor_is(path:&[(String,String)],namespace:&str,name:&str)->bool {
    path.iter().any(|(parent_namespace,parent_name)|parent_namespace==namespace&&parent_name==name)
}

fn legal_style_location(namespace:&str,name:&str,path:&[(String,String)])->bool {
    match (namespace,name) {
        (CHART_NS,"lang"|"roundedCorners"|"date1904")=>parent_is(path,CHART_NS,&["chartSpace"]),
        (CHART_NS,"autoTitleDeleted")=>parent_is(path,CHART_NS,&["chart"]),
        (CHART_NS,"rich")=>parent_is(path,CHART_NS,&["tx"]),
        (CHART_NS,"overlay")=>parent_is(path,CHART_NS,&["title","legend"]),
        (CHART_NS,"varyColors")=>parent_is(path,CHART_NS,&["barChart","lineChart"]),
        (CHART_NS,"gapWidth"|"overlap")=>parent_is(path,CHART_NS,&["barChart"]),
        (CHART_NS,"marker")=>parent_is(path,CHART_NS,&["lineChart"]),
        (CHART_NS,"smooth")=>parent_is(path,CHART_NS,&["ser"])&&ancestor_is(path,CHART_NS,"lineChart"),
        (CHART_NS,"invertIfNegative")=>parent_is(path,CHART_NS,&["ser"])&&ancestor_is(path,CHART_NS,"barChart"),
        (CHART_NS,"dLbls")=>parent_is(path,CHART_NS,&["ser"]),
        (CHART_NS,"txPr")=>parent_is(path,CHART_NS,&["title","legend","catAx","valAx","dLbls"]),
        (CHART_NS,"spPr")=>parent_is(path,CHART_NS,&["chartSpace","chart","title","legend","plotArea","barChart","lineChart","ser","catAx","valAx","majorGridlines","hiLowLines"]),
        (CHART_NS,"hiLowLines")=>parent_is(path,CHART_NS,&["lineChart"]),
        (CHART_NS,"majorGridlines")=>parent_is(path,CHART_NS,&["valAx"]),
        (CHART_NS,"delete"|"numFmt"|"majorTickMark"|"minorTickMark"|"tickLblPos")=>parent_is(path,CHART_NS,&["catAx","valAx"]),
        (CHART_NS,"auto"|"lblAlgn"|"lblOffset"|"noMultiLvlLbl")=>parent_is(path,CHART_NS,&["catAx"]),
        (CHART_NS,"crossBetween")=>parent_is(path,CHART_NS,&["valAx"]),
        (DRAWING_NS,"bodyPr"|"lstStyle"|"p")=>parent_is(path,CHART_NS,&["rich","txPr"]),
        (DRAWING_NS,"pPr"|"r"|"endParaRPr")=>parent_is(path,DRAWING_NS,&["p"]),
        (DRAWING_NS,"defRPr")=>parent_is(path,DRAWING_NS,&["pPr"]),
        (DRAWING_NS,"rPr"|"t")=>parent_is(path,DRAWING_NS,&["r"]),
        (DRAWING_NS,"solidFill")=>parent_is(path,CHART_NS,&["spPr"])||parent_is(path,DRAWING_NS,&["ln","rPr","defRPr","endParaRPr"]),
        (DRAWING_NS,"srgbClr")=>parent_is(path,DRAWING_NS,&["solidFill"]),
        (DRAWING_NS,"ln")=>parent_is(path,CHART_NS,&["spPr"]),
        (DRAWING_NS,"noFill")=>parent_is(path,CHART_NS,&["spPr"])||parent_is(path,DRAWING_NS,&["ln"]),
        (DRAWING_NS,"round")=>parent_is(path,DRAWING_NS,&["ln"]),
        (DRAWING_NS,"latin"|"ea"|"uFillTx")=>parent_is(path,DRAWING_NS,&["rPr","defRPr","endParaRPr"]),
        _=>false,
    }
}

fn style_candidate(namespace:&str,name:&str)->bool {
    match namespace {
        CHART_NS=>matches!(name,"lang"|"roundedCorners"|"date1904"|"autoTitleDeleted"|"overlay"|"varyColors"|"gapWidth"|"overlap"|"marker"|"smooth"|"invertIfNegative"|"delete"|"noMultiLvlLbl"|"numFmt"|"majorTickMark"|"minorTickMark"|"tickLblPos"|"auto"|"lblAlgn"|"lblOffset"|"crossBetween"|"dLbls"|"txPr"|"spPr"|"hiLowLines"|"majorGridlines"|"rich"),
        DRAWING_NS=>matches!(name,"bodyPr"|"lstStyle"|"p"|"pPr"|"defRPr"|"rPr"|"endParaRPr"|"r"|"t"|"solidFill"|"srgbClr"|"noFill"|"ln"|"round"|"latin"|"ea"|"uFillTx"),
        _=>false,
    }
}

fn singleton_style_node(namespace:&str,name:&str)->bool {
    style_candidate(namespace,name)&&!matches!((namespace,name),(DRAWING_NS,"p")|(DRAWING_NS,"r"))
}

fn simple_style_leaf(node:&Node,allowed:&[&str],valid:impl FnOnce(&str)->bool)->bool {
    node_attrs_are(node,allowed)&&node.children.is_empty()&&node_text_is_whitespace(node)&&node.attr("val").is_some_and(valid)
}

fn strip_libreoffice_style(text:&str)->Option<String> {
    let root=xml::parse(text)?;let (scope,namespace)=resolved_element(text,&root,&NamespaceScope::new())?;
    if root.name!="chartSpace"||namespace!=CHART_NS||scope.get("c").map(String::as_str)!=Some(CHART_NS)||scope.get("a").map(String::as_str)!=Some(DRAWING_NS) {return None;}
    validate_namespace_tree(text,&root,&NamespaceScope::new())?;
    if !root.children.iter().any(|node|node.name=="lang"&&resolved_element(text,node,&scope).is_some_and(|(_,namespace)|namespace==CHART_NS)) {return None;}
    fn collect(text:&str,node:&Node,inherited:&NamespaceScope,path:&mut Vec<(String,String)>,in_series:bool,in_rich:bool,edits:&mut Vec<(usize,usize)>)->Option<()> {
        let (scope,namespace)=resolved_element(text,node,inherited)?;let name=node.name.as_str();
        let candidate=style_candidate(&namespace,name);
        if candidate&&!legal_style_location(&namespace,name,path){return None;}
        let series=in_series||(namespace==CHART_NS&&name=="ser");
        let rich=in_rich||(namespace==CHART_NS&&name=="rich");
        if namespace==CHART_NS&&name=="rich"&&!safe_text_style(text,node,inherited){return None;}
        if namespace==DRAWING_NS&&matches!(name,"p"|"r"|"t")&&!safe_text_style(text,node,inherited){return None;}
        let removable=match (namespace.as_str(),name) {
            (CHART_NS,"lang")=>simple_style_leaf(node,&["val"],|value|!value.is_empty()),
            (CHART_NS,"date1904")=>simple_style_leaf(node,&["val"],|value|value=="0"),
            (CHART_NS,"roundedCorners"|"autoTitleDeleted"|"overlay"|"varyColors")=>simple_style_leaf(node,&["val"],|value|matches!(value,"0"|"1")),
            (CHART_NS,"gapWidth")=>simple_style_leaf(node,&["val"],|value|value.parse::<u16>().ok().is_some_and(|value|value<=500)),
            (CHART_NS,"overlap")=>simple_style_leaf(node,&["val"],|value|value.parse::<i16>().ok().is_some_and(|value|(-100..=100).contains(&value))),
            (CHART_NS,"marker"|"smooth")=>simple_style_leaf(node,&["val"],|value|matches!(value,"0"|"1")),
            (CHART_NS,"invertIfNegative"|"delete"|"noMultiLvlLbl")=>simple_style_leaf(node,&["val"],|value|value=="0"),
            (CHART_NS,"numFmt")=>node_attrs_are(node,&["formatCode","sourceLinked"])&&node.attr("formatCode").is_some_and(|value|!value.is_empty())&&node.attr("sourceLinked").is_some_and(|value|matches!(value,"0"|"1"))&&node.children.is_empty()&&node_text_is_whitespace(node),
            (CHART_NS,"majorTickMark"|"minorTickMark")=>simple_style_leaf(node,&["val"],|value|matches!(value,"none"|"inside"|"outside"|"cross")),
            (CHART_NS,"tickLblPos")=>simple_style_leaf(node,&["val"],|value|matches!(value,"nextTo"|"high"|"low"|"none")),
            (CHART_NS,"auto")=>simple_style_leaf(node,&["val"],|value|value=="1"),
            (CHART_NS,"lblAlgn")=>simple_style_leaf(node,&["val"],|value|matches!(value,"ctr"|"l"|"r")),
            (CHART_NS,"lblOffset")=>simple_style_leaf(node,&["val"],|value|value.parse::<u16>().ok().is_some_and(|value|value<=1000)),
            (CHART_NS,"crossBetween")=>simple_style_leaf(node,&["val"],|value|matches!(value,"between"|"midCat")),
            (CHART_NS,"dLbls")=>hidden_data_labels(text,node,inherited),
            (CHART_NS,"txPr")=>safe_text_style(text,node,inherited),
            (CHART_NS,"spPr")=>safe_style_node(text,node,inherited),
            (CHART_NS,"hiLowLines"|"majorGridlines")=>node.attrs.is_empty()&&node_text_is_whitespace(node)&&node.children.len()==1&&node.children[0].name=="spPr"&&safe_style_node(text,&node.children[0],&scope),
            (DRAWING_NS,"bodyPr"|"lstStyle"|"pPr"|"rPr"|"defRPr"|"endParaRPr")=>rich&&safe_text_style(text,node,inherited),
            _=>false,
        };
        if namespace==CHART_NS&&matches!(name,"lang"|"roundedCorners"|"date1904"|"autoTitleDeleted"|"overlay"|"varyColors"|"gapWidth"|"overlap"|"marker"|"smooth"|"invertIfNegative"|"delete"|"noMultiLvlLbl"|"numFmt"|"majorTickMark"|"minorTickMark"|"tickLblPos"|"auto"|"lblAlgn"|"lblOffset"|"crossBetween"|"dLbls"|"txPr"|"hiLowLines"|"majorGridlines") {
            if !removable{return None;}edits.push(node.span);return Some(());
        }
        if namespace==CHART_NS&&name=="spPr" {
            if !removable{return None;}
            if series {
                let fill=node.children.iter().find(|child|child.name=="solidFill").and_then(|fill|fill.children.first()).and_then(|color|color.attr("val"));
                if let Some(line)=node.children.iter().find(|child|child.name=="ln") {
                    let stroke=line.children.iter().find(|child|child.name=="solidFill").and_then(|fill|fill.children.first()).and_then(|color|color.attr("val"));
                    if fill.is_none()||fill!=stroke{return None;}
                    edits.push(line.span);
                }
            } else {edits.push(node.span);return Some(());}
        }
        if namespace==DRAWING_NS&&matches!(name,"bodyPr"|"lstStyle"|"pPr"|"rPr"|"defRPr"|"endParaRPr")&&rich {
            if !removable{return None;}edits.push(node.span);return Some(());
        }
        let mut seen=HashSet::new();
        for child in &node.children {
            let (_,child_namespace)=resolved_element(text,child,&scope)?;
            if singleton_style_node(&child_namespace,&child.name)&&!seen.insert((child_namespace,child.name.clone())){return None;}
        }
        path.push((namespace.clone(),name.to_string()));
        for child in &node.children {collect(text,child,&scope,path,series,rich,edits)?;}
        path.pop();
        Some(())
    }
    let mut edits=Vec::new();collect(text,&root,&NamespaceScope::new(),&mut Vec::new(),false,false,&mut edits)?;
    edits.sort_by_key(|(start,_)|std::cmp::Reverse(*start));
    let mut output=text.to_string();for (start,end) in edits {output.replace_range(start..end,"");}Some(output)
}

fn parse_combo(text: &str) -> Option<(Chart, Vec<usize>)> {
    let normalized=strip_libreoffice_style(text);
    let source=normalized.as_deref().unwrap_or(text);
    let root = parse_strict_xml(source)?;
    if root.namespace != CHART_NS || root.name != "chartSpace" || !root.attributes.is_empty() || !root.text.trim().is_empty() { return None; }
    if root.children.iter().any(|child| child.namespace != CHART_NS || child.name != "chart") { return None; }
    let chart_node = one_child(&root, CHART_NS, &["chart"])?;
    if !chart_node.attributes.is_empty() || !chart_node.text.trim().is_empty()
        || chart_node.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "title" | "plotArea" | "legend" | "plotVisOnly" | "dispBlanksAs"))
        || chart_node.children(CHART_NS, "title").len() > 1
        || chart_node.children(CHART_NS, "plotVisOnly").len() > 1
        || chart_node.children(CHART_NS, "dispBlanksAs").len() > 1 { return None; }
    if chart_node.child(CHART_NS, "title").is_some_and(|title| !title.attributes.is_empty() || title.children.iter().any(|child| child.namespace != CHART_NS || child.name != "tx")) { return None; }
    let plot_area = one_child(chart_node, CHART_NS, &["plotArea"])?;
    if !plot_area.attributes.is_empty() || !plot_area.text.trim().is_empty()
        || plot_area.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "layout" | "barChart" | "lineChart" | "catAx" | "valAx")) { return None; }
    if plot_area.children(CHART_NS, "layout").len() > 1 || plot_area.child(CHART_NS, "layout").is_some_and(|layout| !layout.attributes.is_empty() || !layout.children.is_empty() || !layout.text.trim().is_empty()) { return None; }
    let groups: Vec<_> = plot_area.children.iter().filter(|node| node.name.ends_with("Chart")).collect();
    if groups.len() != 2 || groups.iter().any(|group| group.namespace != CHART_NS) { return None; }
    let column_group = one_child(plot_area, CHART_NS, &["barChart"])?;
    let line_group = one_child(plot_area, CHART_NS, &["lineChart"])?;
    if groups.iter().any(|group| !group.attributes.is_empty() || !group.text.trim().is_empty())
        || column_group.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "barDir" | "grouping" | "ser" | "axId"))
        || line_group.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "grouping" | "ser" | "axId")) { return None; }
    if leaf_attribute(one_child(column_group, CHART_NS, &["barDir"])?, "val")? != "col"
        || leaf_attribute(one_child(column_group, CHART_NS, &["grouping"])?, "val")? != "clustered"
        || leaf_attribute(one_child(line_group, CHART_NS, &["grouping"])?, "val")? != "standard" { return None; }
    let legend = one_child(chart_node, CHART_NS, &["legend"])?;
    if !legend.attributes.is_empty() || !legend.text.trim().is_empty() || legend.children.iter().any(|child| child.namespace != CHART_NS || !matches!(child.name.as_str(), "legendPos" | "overlay"))
        || leaf_attribute(one_child(legend, CHART_NS, &["legendPos"])?, "val")? != "b"
        || legend.children(CHART_NS, "overlay").len() > 1
        || legend.child(CHART_NS, "overlay").is_some_and(|overlay| leaf_attribute(overlay, "val") != Some("0")) { return None; }
    if chart_node.child(CHART_NS, "plotVisOnly").is_some_and(|value| leaf_attribute(value, "val") != Some("1"))
        || chart_node.child(CHART_NS, "dispBlanksAs").is_some_and(|value| leaf_attribute(value, "val") != Some("gap")) { return None; }
    let column_axes: Vec<u32> = column_group.children(CHART_NS, "axId").iter().map(|axis| leaf_attribute(axis, "val")?.parse::<u32>().ok()).collect::<Option<Vec<_>>>()?;
    let line_axes: Vec<u32> = line_group.children(CHART_NS, "axId").iter().map(|axis| leaf_attribute(axis, "val")?.parse::<u32>().ok()).collect::<Option<Vec<_>>>()?;
    if column_axes.len() != 2 || line_axes.len() != 2 || column_axes.iter().copied().collect::<HashSet<_>>().len() != 2
        || line_axes.iter().copied().collect::<HashSet<_>>() != column_axes.iter().copied().collect::<HashSet<_>>() { return None; }
    let axes: Vec<_> = plot_area.children.iter().filter(|node| node.name.ends_with("Ax")).collect();
    if axes.len() != 2 || axes.iter().any(|axis| axis.namespace != CHART_NS) { return None; }
    let category_axis = one_child(plot_area, CHART_NS, &["catAx"])?;
    let value_axis = one_child(plot_area, CHART_NS, &["valAx"])?;
    let category_id = axis_id(category_axis)?;
    let value_id = axis_id(value_axis)?;
    if category_id == value_id || column_axes.iter().copied().collect::<HashSet<_>>() != HashSet::from([category_id, value_id]) { return None; }
    validate_combo_axis(category_axis, "catAx", category_id, value_id, "b")?;
    validate_combo_axis(value_axis, "valAx", value_id, category_id, "l")?;

    let mut ids = HashSet::new();
    let mut orders = BTreeMap::new();
    let mut physical_index = 0;
    let mut value_points = 0usize;
    let mut categories = None;
    for group in groups {
        let plot = match group.name.as_str() { "barChart" => SeriesPlot::Column, "lineChart" => SeriesPlot::Line, _ => return None };
        for series_node in group.children(CHART_NS, "ser") {
            if physical_index >= 64 { return None; }
            let (series, series_categories, color, idx, order) = strict_series(series_node, plot)?;
            value_points = value_points.saturating_add(series.values.len());
            if value_points > 10_000 { return None; }
            if let Some(previous) = &categories { if previous != &series_categories { return None; } }
            else { categories = Some(series_categories); }
            if !ids.insert(idx) || orders.insert(order, (physical_index, series, color)).is_some() { return None; }
            physical_index += 1;
        }
    }
    if orders.len() < 2 || orders.len() > 64 { return None; }
    let global_order: Vec<usize> = orders.values().map(|(physical_index, _, _)| *physical_index).collect();
    let mut series = Vec::with_capacity(orders.len());
    let mut colors = Vec::with_capacity(orders.len());
    for (_, (_, parsed, color)) in orders {
        series.push(parsed);
        colors.push(color);
    }
    let title = match chart_node.child(CHART_NS, "title") {
        Some(title) => strict_text(one_child(title, CHART_NS, &["tx"])?, false)?,
        None => String::new(),
    };
    if !colors.iter().any(Option::is_some) { colors.clear(); }
    let chart = Chart { title, kind: ChartKind::Combo, categories: categories.unwrap_or_default(), series, colors };
    chart.validate().ok()?;
    Some((chart, global_order))
}

pub fn supported_chart(text: &str) -> Option<Chart> { Chart::parse(text) }

pub fn has_explicit_axes(text: &str) -> bool {
    let Some(root)=xml::parse(text) else { return false; };
    root.find("plotArea").is_some_and(|plot|plot.children.iter().any(|node|matches!(node.name.as_str(),"catAx"|"valAx"|"dateAx"|"serAx")))
}

pub fn global_series_order(text: &str) -> Option<Vec<usize>> {
    supported_chart(text)?;
    let root = xml::parse(text)?;
    let plot = root.find("plotArea")?;
    if plot.children.iter().filter(|node| node.name.ends_with("Chart")).count() > 1 { return parse_combo(text).map(|(_, order)| order); }
    let node = plot.children.iter().find(|node| node.name.ends_with("Chart"))?;
    Some(node.children.iter().filter(|series| series.name == "ser").enumerate().map(|(index, _)| index).collect())
}

pub fn has_opaque_combo_styles(text:&str)->bool {
    parse_combo(text).is_some()&&strip_libreoffice_style(text).is_some_and(|normalized|normalized!=text)
}

fn replace_attribute_value(text:&str,node:&Node,name:&str,value:&str)->Option<String> {
    let raw=text.get(node.span.0..node.span.1)?;
    let mut quote=None;let mut tag_end=None;
    for (index,byte) in raw.bytes().enumerate() {
        if let Some(current)=quote {if byte==current {quote=None;}}
        else if matches!(byte,b'\''|b'"') {quote=Some(byte);}
        else if byte==b'>' {tag_end=Some(index);break;}
    }
    let tag_end=tag_end?;let tag=&raw[..tag_end];let key=format!("{name}=");let at=tag.find(&key)?;
    if at>0&&!tag.as_bytes()[at-1].is_ascii_whitespace(){return None;}
    let quote=tag.as_bytes().get(at+key.len()).copied()?;if !matches!(quote,b'\''|b'"'){return None;}
    let start=at+key.len()+1;let end=tag[start..].find(quote as char)?+start;
    let mut changed=raw.to_string();changed.replace_range(start..end,value);Some(changed)
}

fn replace_node_text(text:&str,node:&Node,value:&str)->Option<String> {
    let raw=text.get(node.span.0..node.span.1)?;let start=raw.find('>')?+1;let end=raw.rfind("</")?;
    if end<start{return None;}let mut changed=raw.to_string();changed.replace_range(start..end,&esc(value));Some(changed)
}

fn find_nodes<'a>(node:&'a Node,name:&str,output:&mut Vec<&'a Node>) {
    if node.name==name {output.push(node);}
    for child in &node.children {find_nodes(child,name,output);}
}

fn cache_values<'a>(series:&'a Node,slot:&str,reference_name:&str,cache_name:&str)->Option<Vec<Option<&'a Node>>> {
    let slot=series.child(slot)?;if slot.children.len()!=1{return None;}
    let reference=&slot.children[0];if reference.name!=reference_name{return None;}
    let caches=reference.children.iter().filter(|node|node.name==cache_name).collect::<Vec<_>>();
    if caches.len()!=1{return None;}
    let cache=caches[0];let counts=cache.children.iter().filter(|node|node.name=="ptCount").collect::<Vec<_>>();
    if counts.len()!=1{return None;}
    let count=counts[0].attr("val")?.parse::<usize>().ok()?;
    if count>10_000{return None;}
    let mut points=vec![None;count];
    for point in cache.children.iter().filter(|node|node.name=="pt") {
        let index=point.attr("idx")?.parse::<usize>().ok()?;if index>=count||points[index].is_some()||point.children.len()!=1||point.children[0].name!="v"{return None;}
        points[index]=Some(&point.children[0]);
    }
    Some(points)
}

pub fn preserve_combo_properties(source:&str,target:&Chart)->Option<String> {
    let original=supported_chart(source)?;
    if original.kind!=ChartKind::Combo||target.kind!=ChartKind::Combo||original.series.len()!=target.series.len()||original.categories.len()!=target.categories.len(){return None;}
    if original.categories.iter().zip(&target.categories).any(|(before,after)|before.is_empty()!=after.is_empty()){return None;}
    if original.series.iter().zip(&target.series).any(|(before,after)|before.name!=after.name||before.values.len()!=after.values.len()||before.values.iter().zip(&after.values).any(|(before,after)|before.is_some()!=after.is_some())||before.category_formula!=after.category_formula||before.value_formula!=after.value_formula||before.plot!=after.plot){return None;}
    let original_colors=if original.colors.iter().any(Option::is_some){original.colors.clone()}else{vec![None;original.series.len()]};
    let target_colors=if target.colors.iter().any(Option::is_some){target.colors.clone()}else{vec![None;target.series.len()]};
    if target_colors.len()>target.series.len(){return None;}
    let root=xml::parse(source)?;let order=global_series_order(source)?;let plot=root.find("plotArea")?;
    let physical:Vec<&Node>=plot.children.iter().filter(|node|node.name.ends_with("Chart")).flat_map(|group|group.children.iter().filter(|node|node.name=="ser")).collect();
    if order.len()!=target.series.len()||physical.len()!=target.series.len(){return None;}
    let mut edits:Vec<((usize,usize),String)>=Vec::new();
    if original.title!=target.title {
        let title=root.find("title")?;let mut text_nodes=Vec::new();find_nodes(title,"t",&mut text_nodes);
        if text_nodes.is_empty(){return None;}
        let weights=text_nodes.iter().map(|node|node.text.chars().count()).collect::<Vec<_>>();let total=weights.iter().sum::<usize>();let chars=target.title.chars().collect::<Vec<_>>();let mut cumulative=0;let mut start=0;
        for (index,node) in text_nodes.iter().enumerate(){
            cumulative+=weights[index];let end=if index+1==text_nodes.len()||total==0{chars.len()}else{(chars.len() as u128*cumulative as u128/total as u128) as usize};
            let text=chars[start..end].iter().collect::<String>();start=end;edits.push((node.span,replace_node_text(source,node,&text)?));
        }
    }
    if original.categories!=target.categories {
        for series in &physical {
            let category=series.child("cat")?;let reference=category.children.first()?;
            let (reference_name,cache_name)=match reference.name.as_str() {"strRef"=>("strRef","strCache"),"numRef"=>("numRef","numCache"),_=>return None};
            let points=cache_values(series,"cat",reference_name,cache_name)?;
            if points.len()!=target.categories.len(){return None;}
            for (node,value) in points.into_iter().zip(&target.categories) {
                match (node,reference_name,value.is_empty()) {
                    (Some(node),_,false)=>{
                        let text=if cache_name=="numCache" {if value.is_empty(){String::new()}else{value.parse::<f64>().ok()?.to_string()}}else{value.clone()};
                        edits.push((node.span,replace_node_text(source,node,&text)?));
                    }
                    (Some(_),_,true)|(None,_,true)=>(),
                    _=>return None,
                }
            }
        }
    }
    for (logical,physical_index) in order.iter().copied().enumerate() {
        let before_values=&original.series[logical].values;let after_values=&target.series[logical].values;
        if before_values!=after_values {
            let points=cache_values(physical.get(physical_index)?,"val","numRef","numCache")?;
            if points.len()!=after_values.len(){return None;}
            for (node,value) in points.into_iter().zip(after_values) {
                match (node,value) {
                    (Some(node),Some(value)) if value.is_finite()=>edits.push((node.span,replace_node_text(source,node,&value.to_string())?)),
                    (Some(_),None)=>(),
                    (None,None)=>(),
                    (None,Some(_))=>return None,
                    (Some(_),Some(_))=>return None,
                }
            }
        }
        let before=original_colors.get(logical).copied().flatten();let after=target_colors.get(logical).copied().flatten();
        if before==after {continue;}
        let color=after?;
        let series=physical.get(physical_index)?;let properties=series.child("spPr")?;let mut colors=Vec::new();find_nodes(properties,"srgbClr",&mut colors);
        if colors.is_empty(){return None;}
        for node in colors {edits.push((node.span,replace_attribute_value(source,node,"val",&format!("{color:06x}"))?));}
    }
    let mut output=source.to_string();edits.sort_by_key(|((start,_),_)|std::cmp::Reverse(*start));
    for ((start,end),replacement) in edits {output.replace_range(start..end,&replacement);}
    (supported_chart(&output).as_ref()==Some(target)).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn combo_chart() -> Chart {
        Chart {
            title: "Income & costs".into(), kind: ChartKind::Combo, categories: vec!["Q1".into(), "Q2".into()],
            series: vec![
                Series { name: "Column one".into(), values: vec![Some(10.), None], category_formula: Some("Data!$A$2:$A$3".into()), value_formula: Some("Data!$B$2:$B$3".into()), plot: Some(SeriesPlot::Column), x: None },
                Series { name: "Line one".into(), values: vec![Some(2.), Some(4.)], category_formula: Some("Data!$A$2:$A$3".into()), value_formula: Some("Data!$C$2:$C$3".into()), plot: Some(SeriesPlot::Line), x: None },
                Series { name: "Column two".into(), values: vec![Some(30.), Some(40.)], category_formula: Some("Data!$A$2:$A$3".into()), value_formula: Some("Data!$D$2:$D$3".into()), plot: Some(SeriesPlot::Column), x: None },
                Series { name: "Line two".into(), values: vec![Some(5.), Some(6.)], category_formula: Some("Data!$A$2:$A$3".into()), value_formula: Some("Data!$E$2:$E$3".into()), plot: Some(SeriesPlot::Line), x: None },
            ],
            colors: vec![Some(0x12_34_56), Some(0x65_43_21), None, Some(0xAB_CDEF)],
        }
    }

    fn rich_paragraphs(paragraphs: &[&str]) -> String {
        paragraphs.iter().map(|text| {
            if text.is_empty() { "<a:p/>".to_string() }
            else { format!("<a:p><a:r><a:t>{}</a:t></a:r></a:p>", esc(text)) }
        }).collect()
    }

    fn rich_series_name(xml: &str, paragraphs: &[&str]) -> String {
        let original = "<c:tx><c:v>Column one</c:v></c:tx>";
        let replacement = format!("<c:tx><c:rich><a:bodyPr/><a:lstStyle/>{}</c:rich></c:tx>", rich_paragraphs(paragraphs));
        assert!(xml.contains(original));
        xml.replacen(original, &replacement, 1)
    }

    fn rich_title(xml: &str, paragraphs: &[&str]) -> String {
        let original = "<a:p><a:r><a:t>Income &amp; costs</a:t></a:r></a:p>";
        assert!(xml.contains(original));
        xml.replacen(original, &rich_paragraphs(paragraphs), 1)
    }

    fn replace_after(text: &str, anchor: &str, from: &str, to: &str) -> String {
        let anchor = text.find(anchor).unwrap();
        let start = anchor + text[anchor..].find(from).unwrap();
        format!("{}{}{}", &text[..start], to, &text[start + from.len()..])
    }

    fn reverse_combo_groups(xml: &str) -> String {
        let bar_start = xml.find("<c:barChart>").unwrap();
        let bar_end = bar_start + xml[bar_start..].find("</c:barChart>").unwrap() + "</c:barChart>".len();
        let line_start = xml.find("<c:lineChart>").unwrap();
        let line_end = line_start + xml[line_start..].find("</c:lineChart>").unwrap() + "</c:lineChart>".len();
        assert!(bar_end <= line_start);
        format!("{}{}{}{}{}", &xml[..bar_start], &xml[line_start..line_end], &xml[bar_end..line_start], &xml[bar_start..bar_end], &xml[line_end..])
    }

    #[test]
    fn chart_round_trip_all_kinds() {
        for kind in [ChartKind::Column, ChartKind::Bar, ChartKind::Line, ChartKind::Pie] {
            let values = if kind == ChartKind::Pie { vec![Some(2.5), None, Some(7.)] } else { vec![Some(-2.5), None, Some(7.)] };
            let c = Chart { title: "收入 & 成本".into(), kind, categories: vec!["一月".into(), "二月".into(), "三月".into()], series: vec![Series { name: "销售".into(), values, category_formula: Some("'Data'!$A$2:$A$4".into()), value_formula: Some("'Data'!$B$2:$B$4".into()), plot: None, x: None }], colors: if kind == ChartKind::Pie { vec![Some(0x4472C4), None, Some(0xED7D31)] } else { vec![Some(0x4472C4)] } };
            assert_eq!(Chart::parse(&c.to_xml()).unwrap(), c);
        }
        let negative_pie = Chart { title: "收入".into(), kind: ChartKind::Pie, categories: vec!["一月".into()], series: vec![Series { name: "销售".into(), values: vec![Some(-2.5)], category_formula: None, value_formula: None, plot: None, x: None }], colors: vec![] };
        assert!(Chart::parse(&negative_pie.to_xml()).is_none());
    }

    #[test]
    fn new_chart_kinds_round_trip_with_their_grouping_and_axes() {
        let two = |kind: ChartKind, cats: Vec<&str>| Chart { title: "新图表".into(), kind, categories: cats.iter().map(|c| c.to_string()).collect(),
            series: vec![Series { name: "甲".into(), values: vec![Some(1.), None, Some(3.)], category_formula: Some("'Data'!$A$2:$A$4".into()), value_formula: Some("'Data'!$B$2:$B$4".into()), plot: None, x: None },
                Series { name: "乙".into(), values: vec![Some(2.), Some(5.), Some(1.5)], category_formula: Some("'Data'!$A$2:$A$4".into()), value_formula: Some("'Data'!$C$2:$C$4".into()), plot: None, x: None }],
            colors: if kind.point_colors() { vec![Some(0x4472C4), None, Some(0xED7D31)] } else { vec![Some(0x4472C4), Some(0x70AD47)] } };
        let marks = [(ChartKind::StackedColumn, "<c:grouping val=\"stacked\"/>"), (ChartKind::PercentColumn, "<c:grouping val=\"percentStacked\"/>"), (ChartKind::StackedBar, "<c:barDir val=\"bar\"/><c:grouping val=\"stacked\"/>"), (ChartKind::PercentBar, "<c:barDir val=\"bar\"/><c:grouping val=\"percentStacked\"/>"),
            (ChartKind::Area, "<c:areaChart><c:grouping val=\"standard\"/>"), (ChartKind::StackedArea, "<c:areaChart><c:grouping val=\"stacked\"/>"), (ChartKind::PercentArea, "<c:areaChart><c:grouping val=\"percentStacked\"/>"),
            (ChartKind::Doughnut, "<c:holeSize val=\"50\"/>"), (ChartKind::Radar, "<c:radarChart><c:radarStyle val=\"marker\"/>"), (ChartKind::Scatter, "<c:xVal><c:numRef>")];
        for (kind, mark) in marks {
            let chart = two(kind, if kind == ChartKind::Scatter { vec!["1", "2.5", "4"] } else { vec!["一", "二", "三"] });
            let xml = chart.to_xml_validated().unwrap();
            assert!(xml.contains(mark), "{kind:?}: {xml}");
            assert_eq!(Chart::parse(&xml).unwrap(), chart, "{kind:?}");
            assert!(has_explicit_axes(&xml) != kind.point_colors(), "{kind:?}");
        }
        // A series with X values of its own keeps them: numbers, text, fewer
        // than the others or none at all.
        for own in [vec!["100", "200", "3e2"], vec!["x", "", "2"], vec!["100"], vec![]] {
            let mut c = two(ChartKind::Scatter, vec!["1", "2.5", "4"]);
            c.series[1].category_formula = (!own.is_empty()).then(|| "'Data'!$E$2:$E$4".to_string());
            c.series[1].x = Some(own.iter().map(|x| x.to_string()).collect());
            let xml = c.to_xml_validated().unwrap();
            assert_eq!((xml.matches("<c:xVal>").count(), xml.contains("$E$2:$E$4</c:f><c:numCache>")), (1 + !own.is_empty() as usize, own.first() == Some(&"100")), "{xml}");
            assert_eq!(Chart::parse(&xml).unwrap(), c, "{own:?}");
            // …in the data sheet too, where a changed cell is all that changes.
            let sheet = |c: &Chart, edit: &dyn Fn(&mut Vec<Vec<String>>)| {
                let mut rows = c.data_rows("", X_HEAD.1);
                edit(&mut rows);
                let own = Chart::take_x_columns(&mut rows);
                let mut back = c.clone();
                back.categories = rows[1..].iter().map(|r| r[0].clone()).collect();
                for (i, s) in back.series.iter_mut().enumerate() { s.x = None; s.name = rows[0][i + 1].clone(); s.values = rows[1..].iter().map(|r| r[i + 1].parse().ok()).collect(); }
                back.set_own_x(own);
                back
            };
            assert_eq!(c.data_rows("", X_HEAD.0)[0], ["", "甲", X_HEAD.0, "乙"]);
            assert_eq!(sheet(&c, &|_| {}), c, "{own:?}");
            let longer = sheet(&c, &|rows| rows.push(["", "", "7", "8"].map(String::from).to_vec()));
            assert_eq!((longer.categories.len(), longer.series[0].values.len(), longer.series[1].values.last(), longer.series[1].x.as_ref().unwrap()[3].as_str()), (3, 3, Some(&Some(8.)), "7"));
            assert_eq!(sheet(&c, &|rows| for r in rows { r.remove(2); }).series[1].x, None);
            // Another kind and back: the X values are still there, and no other kind writes them.
            let mut turned = c.clone();
            turned.set_kind(ChartKind::Column).unwrap();
            assert_eq!((turned.data_rows("", X_HEAD.0)[0].len(), Chart::parse(&turned.to_xml()).unwrap().series[1].x.as_ref()), (3, None));
            turned.set_kind(ChartKind::Scatter).unwrap();
            assert_eq!(turned, c);
        }
        // The same X values again are the shared ones.
        let mut same = two(ChartKind::Scatter, vec!["1", "2.5", "4"]);
        same.set_own_x(vec![None, Some(["1", "2.5", "4"].map(String::from).to_vec())]);
        assert_eq!(same, two(ChartKind::Scatter, vec!["1", "2.5", "4"]));
        // Text X values stay text; a negative doughnut is refused.
        let text_x = two(ChartKind::Scatter, vec!["a", "b", "c"]);
        assert!(text_x.to_xml().contains("<c:xVal><c:strRef>"));
        assert_eq!(Chart::parse(&text_x.to_xml()).unwrap(), text_x);
        let mut negative = two(ChartKind::Doughnut, vec!["a", "b", "c"]);
        negative.series[0].values[0] = Some(-1.);
        assert!(negative.validate().is_err() && Chart::parse(&negative.to_xml()).is_none());
        // Stacked lines are still not editable.
        let stacked_line = two(ChartKind::Line, vec!["a", "b", "c"]).to_xml().replace("<c:grouping val=\"standard\"/>", "<c:grouping val=\"stacked\"/>");
        assert!(Chart::parse(&stacked_line).is_none());
        let mut c = two(ChartKind::Column, vec!["a", "b", "c"]);
        c.set_kind(ChartKind::PercentArea).unwrap();
        assert_eq!(c.kind.stacking(), Stacking::Percent);
        assert!(ChartKind::ALL.iter().all(|k| !k.label().0.is_empty()));
    }

    #[test]
    fn chart_title_keeps_paragraph_and_explicit_line_breaks() {
        // LibreOffice indents the rich text; that whitespace is not part of the title.
        let rich = "<c:title><c:tx><c:rich>\n  <a:bodyPr/>\n  <a:p>\n    <a:r><a:t>Sales</a:t></a:r>\n  </a:p>\n  <a:p><a:r><a:rPr b=\"1\"/><a:t>2026</a:t></a:r><a:br/><a:r><a:t>Q1 </a:t></a:r><a:fld id=\"x\"><a:t>plan</a:t></a:fld></a:p>\n</c:rich></c:tx><c:overlay val=\"0\"/></c:title>";
        let title_only = format!("<c:chartSpace xmlns:c=\"c\" xmlns:a=\"a\"><c:chart>{rich}<c:autoTitleDeleted val=\"0\"/></c:chart></c:chartSpace>");
        assert_eq!(Chart::parse(&title_only).unwrap().title, "Sales\n2026\nQ1 plan");
        let plotted = Chart { title: "Old".into(), kind: ChartKind::Column, categories: vec!["Q1".into()], series: vec![Series { name: "S".into(), values: vec![Some(1.)], category_formula: None, value_formula: None, plot: None, x: None }], colors: vec![] };
        let xml = plotted.to_xml().replacen("<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Old</a:t></a:r></a:p></c:rich></c:tx></c:title>", rich, 1);
        assert_eq!(Chart::parse(&xml).unwrap().title, "Sales\n2026\nQ1 plan");
        // Each title line is written as its own paragraph and reads back unchanged.
        for title in ["Sales\n2026", "A\n\nB", "One line", ""] {
            let chart = Chart { title: title.into(), ..plotted.clone() };
            let xml = chart.to_xml();
            assert_eq!(xml.matches("<a:p>").count(), title.split('\n').count(), "{title:?}");
            assert_eq!(Chart::parse(&xml).unwrap(), chart);
        }
        assert!(plotted.to_xml().contains("<a:p><a:r><a:t>Old</a:t></a:r></a:p>"), "a one-line title is written as before");
    }

    #[test]
    fn chart_sparse_series_colors_and_theme_colors() {
        let mut chart = Chart {
            title: "Colors".into(), kind: ChartKind::Line, categories: vec!["A".into()],
            series: vec![
                Series { name: "One".into(), values: vec![Some(1.)], category_formula: None, value_formula: None, plot: None, x: None },
                Series { name: "Two".into(), values: vec![Some(2.)], category_formula: None, value_formula: None, plot: None, x: None },
                Series { name: "Three".into(), values: vec![Some(3.)], category_formula: None, value_formula: None, plot: None, x: None },
            ],
            colors: vec![None, Some(0x12_34_56), None],
        };
        let xml = chart.to_xml();
        assert_eq!(xml.matches("<c:spPr>").count(), 1);
        assert_eq!(Chart::parse(&xml).unwrap(), chart);

        chart.kind = ChartKind::Pie;
        chart.series.truncate(1);
        chart.colors = vec![None, Some(0x12_34_56), None, Some(0xAB_CDEF)];
        let xml = chart.to_xml();
        assert!(xml.contains("<c:idx val=\"1\"/>"));
        assert!(xml.contains("<c:idx val=\"3\"/>"));
        assert_eq!(Chart::parse(&xml).unwrap(), chart);
        let too_sparse = xml.replace("<c:idx val=\"1\"/>", "<c:idx val=\"10000\"/>")
            .replace("<c:idx val=\"3\"/>", "<c:idx val=\"10001\"/>");
        assert!(Chart::parse(&too_sparse).unwrap().colors.is_empty());

        let themed = xml.replace(
            "<c:dPt><c:idx val=\"1\"/><c:spPr><a:solidFill><a:srgbClr val=\"123456\"/></a:solidFill><a:ln><a:solidFill><a:srgbClr val=\"123456\"/></a:solidFill></a:ln></c:spPr></c:dPt>",
            "<c:dPt><c:idx val=\"1\"/><c:spPr><a:solidFill><a:schemeClr val=\"accent1\"/></a:solidFill></c:spPr></c:dPt>",
        );
        assert_eq!(Chart::parse(&themed).unwrap().colors, vec![None, None, None, Some(0xAB_CDEF)]);

        chart.kind = ChartKind::Line;
        chart.series.truncate(1);
        chart.colors = vec![Some(0x12_34_56)];
        let line_xml = chart.to_xml().replace(
            "<c:spPr><a:solidFill><a:srgbClr val=\"123456\"/></a:solidFill><a:ln><a:solidFill><a:srgbClr val=\"123456\"/></a:solidFill></a:ln></c:spPr>",
            "<c:spPr><a:ln><a:solidFill><a:srgbClr val=\"123456\"/></a:solidFill></a:ln></c:spPr>",
        );
        assert_eq!(Chart::parse(&line_xml).unwrap().colors, vec![Some(0x12_34_56)]);
        let mixed=line_xml.replace("<c:spPr>","<c:spPr><a:solidFill><a:srgbClr val=\"ABCDEF\"/></a:solidFill>");
        assert_eq!(Chart::parse(&mixed).unwrap().colors,vec![Some(0x12_34_56)]);
    }

    #[test]
    fn legacy_chart_xml_bytes_match_baseline() {
        let baselines = [
            (ChartKind::Column, "b7dc8123efb36b206e7c0019183fa4a42274fd4a5c3ec3f5dacc5382bf6cf97a"),
            (ChartKind::Bar, "381e2c25521d4cbe8fb09ae56187164f5985bc6c1bf3dc9c7aa63a895eb0a143"),
            (ChartKind::Line, "ae97359bfce28d7444aab070f7ae68ecb4ec0e3e5d4461a25b1973ceb4ddb32f"),
            (ChartKind::Pie, "3531b11a9e5a40509f8e597e4935bb2dd97589fcb389d9ceba0f3aa3996318ba"),
        ];
        for (kind, expected) in baselines {
            let chart = Chart {
                title: "Baseline".into(), kind, categories: vec!["A".into(), "B".into()],
                series: vec![Series { name: "Series".into(), values: vec![Some(1.), None], category_formula: None, value_formula: None, plot: None, x: None }],
                colors: vec![],
            };
            assert_eq!(format!("{:x}", Sha256::digest(chart.to_xml().as_bytes())), expected, "{kind:?}");
        }
    }

    #[test]
    fn combo_chart_serializes_groups_and_round_trips_logical_order() {
        let chart = combo_chart();
        assert!(chart.validate().is_ok());
        let xml = chart.to_xml();
        assert_eq!(xml.matches("<c:barChart>").count(), 1);
        assert_eq!(xml.matches("<c:lineChart>").count(), 1);
        assert!(xml.contains("<c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>"));
        assert!(xml.contains("<c:grouping val=\"standard\"/>"));
        let physical_names: Vec<_> = xml.match_indices("<c:tx><c:v>").map(|(at, _)| {
            let start = at + "<c:tx><c:v>".len();
            xml[start..].split_once("</c:v>").unwrap().0
        }).filter(|name| name.starts_with("Column") || name.starts_with("Line")).collect();
        assert_eq!(physical_names, vec!["Column one", "Column two", "Line one", "Line two"]);
        assert_eq!(global_series_order(&xml).unwrap(), vec![0, 2, 1, 3]);
        assert_eq!(supported_chart(&xml).unwrap(), chart);
        assert_eq!(Chart::parse(&xml).unwrap(), chart);
        assert_eq!(chart.to_xml_validated().unwrap(), xml);
    }

    #[test]
    fn combo_parser_keeps_rejecting_unmodeled_drawing_effects() {
        let xml=combo_chart().to_xml();
        let unsafe_style=xml.replace("</c:chartSpace>","<c:spPr><a:effectLst><a:outerShdw/></a:effectLst></c:spPr></c:chartSpace>");
        assert!(Chart::parse(&unsafe_style).is_none());
        let unsupported_plot=xml.replace("<c:lineChart>","<c:areaChart>").replace("</c:lineChart>","</c:areaChart>");
        assert!(Chart::parse(&unsupported_plot).is_none());
    }

    #[test]
    fn opaque_combo_detection_preserves_every_normalized_style_and_rejects_structure_edits() {
        let chart=combo_chart();let canonical=chart.to_xml();
        assert!(!has_opaque_combo_styles(&canonical));
        let base=canonical.replace("<c:majorGridlines/>","");assert_eq!(Chart::parse(&base),Some(chart.clone()));
        let with_lang=base.replace("<c:chart>","<c:lang val=\"en-US\"/><c:chart>");
        let width=with_lang.replacen("<a:ln>","<a:ln w=\"25400\">",1);
        let gap_width=with_lang.replacen("</c:ser><c:axId","</c:ser><c:gapWidth val=\"180\"/><c:axId",1);
        let mut structural=chart.clone();structural.series[0].plot=Some(SeriesPlot::Line);assert!(structural.validate().is_ok());
        assert_eq!(Chart::parse(&structural.to_xml()),Some(structural.clone()));
        for (source,style) in [(width.as_str(),"w=\"25400\""),(gap_width.as_str(),"<c:gapWidth val=\"180\"/>")] {
            assert_eq!(Chart::parse(source),Some(chart.clone()),"{style}");
            assert!(has_opaque_combo_styles(source));
            let mut edited=chart.clone();edited.title="Preserved style".into();
            let preserved=preserve_combo_properties(source,&edited).expect("supported edits retain normalized styles");
            assert!(preserved.contains(style));assert_eq!(Chart::parse(&preserved),Some(edited));
            assert!(preserve_combo_properties(source,&structural).is_none());
        }
    }

    #[test]
    fn combo_parser_rejects_rich_text_with_multiple_paragraphs() {
        let layouts: [&[&str]; 3] = [&["first", "second"], &["first", ""], &["first", "", "second"]];
        for paragraphs in layouts {
            let xml = rich_title(&combo_chart().to_xml(), paragraphs);
            assert!(Chart::parse(&xml).is_none(), "multi-paragraph title {paragraphs:?} is not representable");

            let xml = rich_series_name(&combo_chart().to_xml(), paragraphs);
            assert!(Chart::parse(&xml).is_none(), "multi-paragraph series name {paragraphs:?} is not representable");
        }

        let mut xml = rich_title(&combo_chart().to_xml(), &["Income"]);
        xml = xml.replace("</a:r></a:p>", "</a:r><a:r><a:t> &amp; costs</a:t></a:r></a:p>");
        let parsed = Chart::parse(&xml).expect("one rich title paragraph with multiple runs is supported");
        assert_eq!(parsed.title, "Income & costs");

        let mut edited=Chart::parse(&xml).unwrap();edited.title="Longer new chart".into();let preserved=preserve_combo_properties(&xml,&edited).expect("multi-run title edits preserve run styles");
        let preserved_root=xml::parse(&preserved).unwrap();let title=preserved_root.find("title").unwrap();let mut nodes=Vec::new();find_nodes(title,"t",&mut nodes);
        assert_eq!(nodes.len(),2);assert_eq!(nodes.iter().map(|node|node.text.as_str()).collect::<String>(),"Longer new chart");assert_eq!(preserved[title.span.0..title.span.1].matches("<a:r>").count(),2);assert_eq!(Chart::parse(&preserved),Some(edited));

        let mut xml = rich_series_name(&combo_chart().to_xml(), &["Column"]);
        xml = xml.replace("</a:r></a:p>", "</a:r><a:r><a:t> one</a:t></a:r></a:p>");
        let parsed = Chart::parse(&xml).expect("one rich series-name paragraph with multiple runs is supported");
        assert_eq!(parsed.series[0].name, "Column one");
    }

    #[test]
    fn combo_parser_round_trips_all_four_series_plot_assignments_and_group_orders() {
        for mask in 1u8..15 {
            let mut chart = combo_chart();
            for (index, series) in chart.series.iter_mut().enumerate() {
                series.plot = Some(if mask & (1 << index) == 0 { SeriesPlot::Column } else { SeriesPlot::Line });
            }
            assert!(chart.validate().is_ok());
            let xml = chart.to_xml();
            assert_eq!(Chart::parse(&xml), Some(chart.clone()), "plot assignment {mask:04b}");

            let reversed = reverse_combo_groups(&xml);
            assert_eq!(Chart::parse(&reversed), Some(chart.clone()), "reversed groups for plot assignment {mask:04b}");
            let mut physical_series = Vec::new();
            for plot in [SeriesPlot::Line, SeriesPlot::Column] {
                for index in 0..4 { if chart.series[index].plot == Some(plot) { physical_series.push(index); } }
            }
            let expected_order: Vec<usize> = (0..4).map(|logical| physical_series.iter().position(|index| *index == logical).unwrap()).collect();
            assert_eq!(global_series_order(&reversed), Some(expected_order), "reversed groups for plot assignment {mask:04b}");
        }
    }

    #[test]
    fn combo_parser_normalizes_empty_colors_and_rejects_unmodeled_colors() {
        let mut chart = combo_chart();
        chart.colors.clear();
        assert_eq!(Chart::parse(&chart.to_xml()).unwrap().colors, Vec::<Option<u32>>::new());
        chart.colors = vec![None; chart.series.len()];
        assert_eq!(Chart::parse(&chart.to_xml()).unwrap().colors, Vec::<Option<u32>>::new());
        let themed = combo_chart().to_xml().replace("<a:srgbClr val=\"123456\"/>", "<a:schemeClr val=\"accent1\"/>");
        assert!(Chart::parse(&themed).is_none());
    }

    #[test]
    fn combo_parser_accepts_cached_reference_names_numeric_categories_and_custom_formats() {
        let mut xml = combo_chart().to_xml()
            .replace("<c:cat><c:strRef>", "<c:cat><c:numRef>")
            .replace("</c:strRef></c:cat>", "</c:numRef></c:cat>")
            .replace("<c:strCache>", "<c:numCache><c:formatCode>0.000</c:formatCode>")
            .replace("</c:strCache>", "</c:numCache>")
            .replace("<c:v>Q1</c:v>", "<c:v>1.25</c:v>")
            .replace("<c:v>Q2</c:v>", "<c:v>2.50</c:v>")
            .replace("<c:formatCode>General</c:formatCode>", "<c:formatCode>$#,##0.00</c:formatCode>");
        xml = xml.replace("<c:tx><c:v>Column one</c:v></c:tx>", "<c:tx><c:strRef><c:f>Data!$B$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>Column one</c:v></c:pt></c:strCache></c:strRef></c:tx>");
        let parsed = Chart::parse(&xml).unwrap();
        assert_eq!(parsed.series[0].name, "Column one");
        assert_eq!(parsed.categories, vec!["1.25", "2.50"]);
        assert!(parsed.series.iter().all(|series| series.category_formula.as_deref() == Some("Data!$A$2:$A$3")));
        assert_eq!(parsed.series[0].value_formula.as_deref(), Some("Data!$B$2:$B$3"));
        assert!(xml.contains("<c:f>Data!$B$1</c:f>"));
        assert!(xml.contains("<c:formatCode>$#,##0.00</c:formatCode>"));
    }

    #[test]
    fn combo_parser_accepts_aliases_and_sparse_global_ids_and_orders() {
        let xml = combo_chart().to_xml();
        let mut sparse = xml
            .replace("<c:ser><c:idx val=\"0\"/><c:order val=\"0\"/>", "<c:ser><c:idx val=\"17\"/><c:order val=\"40\"/>")
            .replace("<c:ser><c:idx val=\"2\"/><c:order val=\"2\"/>", "<c:ser><c:idx val=\"88\"/><c:order val=\"9\"/>")
            .replace("<c:ser><c:idx val=\"1\"/><c:order val=\"1\"/>", "<c:ser><c:idx val=\"5\"/><c:order val=\"22\"/>")
            .replace("<c:ser><c:idx val=\"3\"/><c:order val=\"3\"/>", "<c:ser><c:idx val=\"700\"/><c:order val=\"31\"/>");
        sparse = sparse.replace("xmlns:c=", "xmlns:chart=").replace("c:", "chart:")
            .replace("xmlns:a=", "xmlns:drawing=").replace("a:", "drawing:");
        let parsed = Chart::parse(&sparse).unwrap();
        assert_eq!(parsed.series.iter().map(|series| series.name.as_str()).collect::<Vec<_>>(), vec!["Column two", "Line one", "Line two", "Column one"]);
        assert_eq!(parsed.series[0].plot, Some(SeriesPlot::Column));
        assert_eq!(parsed.series[1].plot, Some(SeriesPlot::Line));
        assert_eq!(global_series_order(&sparse).unwrap(), vec![1, 2, 3, 0]);

        let default_namespace = xml.replace("xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"", "xmlns=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"")
            .replace("<c:", "<").replace("</c:", "</");
        assert_eq!(Chart::parse(&default_namespace), Some(combo_chart()));
        let local_alias = xml.replace("<c:barDir val=\"col\"/>", "<x:barDir val=\"col\" xmlns:x=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"/>");
        assert_eq!(Chart::parse(&local_alias), Some(combo_chart()));
    }

    #[test]
    fn combo_parser_rejects_spoofed_namespaces_and_attributes() {
        let xml = combo_chart().to_xml();
        let spoofed_group = xml.replace("<c:barChart>", "<x:barChart xmlns:x=\"urn:spoof\">").replace("</c:barChart>", "</x:barChart>");
        assert!(Chart::parse(&spoofed_group).is_none());
        let spoofed_attribute = xml.replace("<c:barDir val=\"col\"/>", "<c:barDir evil:val=\"col\" xmlns:evil=\"urn:spoof\"/>");
        assert!(Chart::parse(&spoofed_attribute).is_none());
        let valid_and_spoofed_attribute = xml.replace("<c:idx val=\"0\"/>", "<c:idx val=\"0\" evil:val=\"7\" xmlns:evil=\"urn:spoof\"/>");
        assert!(Chart::parse(&valid_and_spoofed_attribute).is_none());
        let group_axis_spoof = replace_after(&xml, "<c:barChart>", "<c:axId val=\"100\"/>", "<c:axId val=\"100\" evil:val=\"7\" xmlns:evil=\"urn:spoof\"/>");
        assert!(Chart::parse(&group_axis_spoof).is_none());
        let root_attribute=xml.replace("<c:chartSpace xmlns:c=", "<c:chartSpace evil:mode=\"1\" xmlns:evil=\"urn:spoof\" xmlns:c=");
        let chart_attribute=xml.replace("<c:chart>", "<c:chart evil:mode=\"1\" xmlns:evil=\"urn:spoof\">");
        let plot_attribute=xml.replace("<c:plotArea>", "<c:plotArea evil:mode=\"1\" xmlns:evil=\"urn:spoof\">");
        let layout_attribute=xml.replace("<c:layout/>", "<c:layout evil:mode=\"1\" xmlns:evil=\"urn:spoof\"/>");
        let layout_text=xml.replace("<c:layout/>", "<c:layout>unexpected</c:layout>");
        for invalid in [root_attribute,chart_attribute,plot_attribute,layout_attribute,layout_text] {assert!(Chart::parse(&invalid).is_none());}
        let axis_leaf_child = replace_after(&xml, "<c:catAx>", "<c:axId val=\"100\"/>", "<c:axId val=\"100\"><c:evil/></c:axId>");
        assert!(Chart::parse(&axis_leaf_child).is_none());
    }

    #[test]
    fn combo_parser_rejects_duplicate_or_missing_series_ids_and_orders() {
        let xml = combo_chart().to_xml();
        let duplicate_idx = xml.replace("<c:ser><c:idx val=\"1\"/>", "<c:ser><c:idx val=\"0\"/>");
        let duplicate_order = xml.replace("<c:ser><c:idx val=\"1\"/><c:order val=\"1\"/>", "<c:ser><c:idx val=\"1\"/><c:order val=\"0\"/>");
        let missing_idx = xml.replacen("<c:ser><c:idx val=\"0\"/><c:order val=\"0\"/>", "<c:ser><c:order val=\"0\"/>", 1);
        let missing_order = xml.replacen("<c:ser><c:idx val=\"0\"/><c:order val=\"0\"/>", "<c:ser><c:idx val=\"0\"/>", 1);
        for unsupported in [duplicate_idx, duplicate_order, missing_idx, missing_order] { assert!(Chart::parse(&unsupported).is_none()); }
    }

    #[test]
    fn combo_parser_rejects_unmodeled_axis_and_group_semantics() {
        let xml = combo_chart().to_xml();
        let secondary = replace_after(&xml, "<c:lineChart>", "<c:axId val=\"200\"/>", "<c:axId val=\"300\"/>");
        let stacked = xml.replace("<c:grouping val=\"clustered\"/>", "<c:grouping val=\"stacked\"/>");
        let explicit_minimum = xml.replace("<c:orientation val=\"minMax\"/>", "<c:orientation val=\"minMax\"/><c:min val=\"0\"/>");
        let logarithmic = xml.replace("<c:orientation val=\"minMax\"/>", "<c:orientation val=\"minMax\"/><c:logBase val=\"10\"/>");
        let unknown_group = xml.replace("<c:lineChart>", "<c:areaChart>").replace("</c:lineChart>", "</c:areaChart>");
        let three_dimensional = xml.replace("<c:barChart>", "<c:bar3DChart>").replace("</c:barChart>", "</c:bar3DChart>");
        let wrong_cross_axis = xml.replace("<c:crossAx val=\"200\"/>", "<c:crossAx val=\"300\"/>");
        let duplicate_axis = replace_after(&xml, "<c:valAx>", "<c:axId val=\"200\"/>", "<c:axId val=\"100\"/>");
        let wrong_axis_direction = xml.replace("<c:axPos val=\"l\"/>", "<c:axPos val=\"r\"/>");
        let formatted_title = xml.replace("<a:r><a:t>Income &amp; costs</a:t></a:r>", "<a:r><a:rPr b=\"1\"/><a:t>Income &amp; costs</a:t></a:r>");
        for unsupported in [secondary, stacked, explicit_minimum, logarithmic, unknown_group, three_dimensional, wrong_cross_axis, duplicate_axis, wrong_axis_direction, formatted_title] {
            assert!(Chart::parse(&unsupported).is_none());
        }
    }

    #[test]
    fn single_type_parse_keeps_its_existing_axis_tolerance() {
        let chart = Chart { title: "Single".into(), kind: ChartKind::Column, categories: vec!["A".into()],
            series: vec![Series { name: "One".into(), values: vec![Some(1.)], category_formula: None, value_formula: None, plot: None, x: None }], colors: vec![] };
        let with_log_axis = chart.to_xml().replace("<c:orientation val=\"minMax\"/>", "<c:orientation val=\"minMax\"/><c:logBase val=\"10\"/>");
        assert!(Chart::parse(&with_log_axis).is_some());
    }

    #[test]
    fn combo_parser_rejects_conflicting_category_caches() {
        let xml = combo_chart().to_xml();
        let conflicting = replace_after(&xml, "<c:lineChart>", "<c:v>Q1</c:v>", "<c:v>Other</c:v>");
        assert!(Chart::parse(&conflicting).is_none());
    }

    #[test]
    fn combo_validation_enforces_series_and_point_budgets() {
        let mut chart = combo_chart();
        chart.series.truncate(1);
        chart.colors.truncate(1);
        chart.series[0].values = vec![Some(1.); 5_000];
        chart.series.push(Series { name: "Line".into(), values: vec![Some(2.); 5_000], category_formula: None, value_formula: None, plot: Some(SeriesPlot::Line), x: None });
        chart.series[0].plot = Some(SeriesPlot::Column);
        assert!(chart.validate().is_ok());
        chart.series[1].values.push(Some(2.));
        assert!(chart.validate().is_err());
        assert!(chart.to_xml_validated().is_err());

        let mut too_many = combo_chart();
        too_many.series = (0..65).map(|index| Series {
            name: format!("Series {index}"), values: vec![], category_formula: None, value_formula: None,
            plot: Some(if index % 2 == 0 { SeriesPlot::Column } else { SeriesPlot::Line }),
            x: None,
        }).collect();
        too_many.colors.clear();
        assert!(too_many.validate().is_err());
        assert!(Chart::parse(&too_many.to_xml()).is_none());
        too_many.series.truncate(64);
        assert!(too_many.validate().is_ok());
        assert!(Chart::parse(&too_many.to_xml()).is_some());

        let mut one_series = combo_chart();
        one_series.series.truncate(1);
        assert!(one_series.validate().is_err());
        assert!(Chart::parse(&one_series.to_xml()).is_none());
    }

    #[test]
    fn combo_parser_rejects_over_budget_value_points() {
        let mut chart = combo_chart();
        chart.series.truncate(2);
        chart.series[0].values = vec![Some(1.); 5_001];
        chart.series[1].values = vec![Some(2.); 5_000];
        assert!(chart.validate().is_err());
        assert!(Chart::parse(&chart.to_xml()).is_none());
    }

    #[test]
    fn combo_validation_rejects_values_that_cannot_round_trip() {
        let mut chart = combo_chart();
        assert!(Chart::parse(&chart.to_xml_validated().unwrap()).is_some());

        chart.series[0].values[0] = Some(f64::INFINITY);
        assert!(chart.validate().is_err());
        assert!(chart.to_xml_validated().is_err());

        let mut too_many_categories = combo_chart();
        too_many_categories.categories = vec![String::new(); 10_001];
        assert!(too_many_categories.validate().is_err());

        let mut invalid_rgb = combo_chart();
        invalid_rgb.colors[0] = Some(0x1_00_0000);
        assert!(invalid_rgb.validate().is_err());

        let mut unassigned_rgb = combo_chart();
        unassigned_rgb.colors.push(Some(0x12_34_56));
        assert!(unassigned_rgb.validate().is_err());

        let mut missing_values = combo_chart();
        missing_values.series[0].values = vec![None, None];
        assert!(missing_values.validate().is_ok());
        assert_eq!(Chart::parse(&missing_values.to_xml()).unwrap().series[0].values, vec![None, None]);
    }

    #[test]
    fn combo_kind_conversion_is_validated_and_transactional() {
        let mut chart = combo_chart();
        let original_plots: Vec<_> = chart.series.iter().map(|series| series.plot).collect();
        chart.set_kind(ChartKind::Combo).unwrap();
        assert_eq!(chart.series.iter().map(|series| series.plot).collect::<Vec<_>>(), original_plots);
        chart.set_kind(ChartKind::Line).unwrap();
        assert!(chart.series.iter().all(|series| series.plot.is_none()));
        chart.set_kind(ChartKind::Combo).unwrap();
        assert_eq!(chart.series.iter().map(|series| series.plot).collect::<Vec<_>>(), vec![Some(SeriesPlot::Column), Some(SeriesPlot::Column), Some(SeriesPlot::Column), Some(SeriesPlot::Line)]);
        let combo_before_pie = chart.clone();
        assert!(chart.set_kind(ChartKind::Pie).is_err());
        assert_eq!(chart, combo_before_pie);

        let mut invalid = Chart { kind: ChartKind::Column, series: vec![Series { name: "One".into(), values: vec![], category_formula: None, value_formula: None, plot: None, x: None }], ..chart.clone() };
        let before = invalid.clone();
        assert!(invalid.set_kind(ChartKind::Combo).is_err());
        assert_eq!(invalid, before);
    }
}
