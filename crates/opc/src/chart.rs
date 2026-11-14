//! Editable category charts shared by spreadsheets and presentations.
use crate::xml::{self, Node, esc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind { Column, Bar, Line, Pie }
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
    pub category_formula: Option<String>,
    pub value_formula: Option<String>,
}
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

impl Chart {
    pub fn parse(text: &str) -> Option<Self> {
        let root = xml::parse(text)?;
        let plot = root.find("plotArea")?;
        let (node, kind) = if let Some(n) = plot.child("barChart") { (n, if n.child("barDir").and_then(|n| n.attr("val")) == Some("bar") { ChartKind::Bar } else { ChartKind::Column }) }
            else if let Some(n) = plot.child("lineChart") { (n, ChartKind::Line) }
            else { (plot.child("pieChart")?, ChartKind::Pie) };
        if node.child("grouping").and_then(|n| n.attr("val")).is_some_and(|g| !matches!(g, "clustered" | "standard")) || plot.children.iter().filter(|n| n.name.ends_with("Chart")).count() != 1 { return None; }
        let title = root.find("title").and_then(|n| n.find("rich").or_else(|| n.find("v"))).map(Node::texts).unwrap_or_default();
        let mut chart = Chart { title, kind, categories: vec![], series: vec![], colors: vec![] };
        for s in node.children.iter().filter(|n| n.name == "ser") {
            let cat = s.child("cat");
            if chart.categories.is_empty() { chart.categories = cat.and_then(|n| n.find("strCache").or_else(|| n.find("strLit")).or_else(|| n.find("numCache"))).map(points).unwrap_or_default(); }
            let val = s.child("val")?;
            let values = val.find("numCache").or_else(|| val.find("numLit")).map(points).unwrap_or_default().iter().map(|s| s.parse::<f64>().ok().filter(|v| v.is_finite())).collect();
            chart.series.push(Series { name: s.child("tx").and_then(|n| n.find("v")).map(Node::texts).unwrap_or_default(), values,
                category_formula: cat.and_then(|n| n.find("f")).map(Node::texts), value_formula: val.find("f").map(Node::texts) });
            if kind != ChartKind::Pie {
                chart.colors.push(s.child("spPr").and_then(|sp|color_from_sppr(sp,kind==ChartKind::Line)));
            }
        }
        if kind == ChartKind::Pie {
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
        Some(chart)
    }

    pub fn to_xml(&self) -> String {
        let cats: String = self.categories.iter().enumerate().map(|(i, c)| format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(c))).collect();
        let mut series = String::new();
        for (i, s) in self.series.iter().enumerate() {
            let cp = format!("<c:ptCount val=\"{}\"/>{cats}", self.categories.len());
            let cat = match &s.category_formula { Some(f) => format!("<c:strRef><c:f>{}</c:f><c:strCache>{cp}</c:strCache></c:strRef>", esc(f)), None => format!("<c:strLit>{cp}</c:strLit>") };
            let values: String = s.values.iter().enumerate().filter_map(|(j, v)| v.filter(|n| n.is_finite()).map(|v| format!("<c:pt idx=\"{j}\"><c:v>{v}</c:v></c:pt>"))).collect();
            let vp = format!("<c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>{values}", s.values.len());
            let val = match &s.value_formula { Some(f) => format!("<c:numRef><c:f>{}</c:f><c:numCache>{vp}</c:numCache></c:numRef>", esc(f)), None => format!("<c:numLit>{vp}</c:numLit>") };
            let color = if self.kind == ChartKind::Pie { String::new() } else { self.colors.get(i).copied().flatten().map(color_sppr).unwrap_or_default() };
            let pie_colors = if self.kind == ChartKind::Pie {
                self.colors.iter().take(10000).enumerate().filter_map(|(idx, color)| color.map(|color| format!("<c:dPt><c:idx val=\"{idx}\"/>{}</c:dPt>", color_sppr(color)))).collect()
            } else { String::new() };
            series.push_str(&format!("<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/><c:tx><c:v>{}</c:v></c:tx>{color}{pie_colors}<c:cat>{cat}</c:cat><c:val>{val}</c:val></c:ser>", esc(&s.name)));
        }
        let (tag, options) = match self.kind { ChartKind::Column => ("barChart", "<c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>"), ChartKind::Bar => ("barChart", "<c:barDir val=\"bar\"/><c:grouping val=\"clustered\"/>"), ChartKind::Line => ("lineChart", "<c:grouping val=\"standard\"/>"), ChartKind::Pie => ("pieChart", "<c:varyColors val=\"1\"/>") };
        let ids = if self.kind == ChartKind::Pie { "" } else { "<c:axId val=\"100\"/><c:axId val=\"200\"/>" };
        let axes = if self.kind == ChartKind::Pie { String::new() } else {
            let (cat_pos, val_pos) = if self.kind == ChartKind::Bar { ("l", "b") } else { ("b", "l") };
            format!("<c:catAx><c:axId val=\"100\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"{cat_pos}\"/><c:crossAx val=\"200\"/><c:crosses val=\"autoZero\"/></c:catAx><c:valAx><c:axId val=\"200\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"{val_pos}\"/><c:majorGridlines/><c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:crossAx val=\"100\"/><c:crosses val=\"autoZero\"/></c:valAx>")
        };
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{}</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:layout/><c:{tag}>{options}{series}{ids}</c:{tag}>{axes}</c:plotArea><c:legend><c:legendPos val=\"b\"/></c:legend><c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart></c:chartSpace>", esc(&self.title))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chart_round_trip_all_kinds() {
        for kind in [ChartKind::Column, ChartKind::Bar, ChartKind::Line, ChartKind::Pie] {
            let values = if kind == ChartKind::Pie { vec![Some(2.5), None, Some(7.)] } else { vec![Some(-2.5), None, Some(7.)] };
            let c = Chart { title: "收入 & 成本".into(), kind, categories: vec!["一月".into(), "二月".into(), "三月".into()], series: vec![Series { name: "销售".into(), values, category_formula: Some("'Data'!$A$2:$A$4".into()), value_formula: Some("'Data'!$B$2:$B$4".into()) }], colors: if kind == ChartKind::Pie { vec![Some(0x4472C4), None, Some(0xED7D31)] } else { vec![Some(0x4472C4)] } };
            assert_eq!(Chart::parse(&c.to_xml()).unwrap(), c);
        }
        let negative_pie = Chart { title: "收入".into(), kind: ChartKind::Pie, categories: vec!["一月".into()], series: vec![Series { name: "销售".into(), values: vec![Some(-2.5)], category_formula: None, value_formula: None }], colors: vec![] };
        assert!(Chart::parse(&negative_pie.to_xml()).is_none());
    }

    #[test]
    fn chart_sparse_series_colors_and_theme_colors() {
        let mut chart = Chart {
            title: "Colors".into(), kind: ChartKind::Line, categories: vec!["A".into()],
            series: vec![
                Series { name: "One".into(), values: vec![Some(1.)], category_formula: None, value_formula: None },
                Series { name: "Two".into(), values: vec![Some(2.)], category_formula: None, value_formula: None },
                Series { name: "Three".into(), values: vec![Some(3.)], category_formula: None, value_formula: None },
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
}
