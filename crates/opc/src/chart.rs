//! Editable category charts shared by spreadsheets and presentations.
use crate::xml::{self, Node, esc};
use quick_xml::{NsReader, events::{BytesStart, Event}, name::ResolveResult};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind { Column, Bar, Line, Pie, Combo }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesPlot { Column, Line }
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
    pub category_formula: Option<String>,
    pub value_formula: Option<String>,
    pub plot: Option<SeriesPlot>,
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
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.kind != ChartKind::Combo {
            if self.series.iter().any(|series| series.plot.is_some()) { return Err("Only combo charts may assign a plot per series"); }
            if self.kind == ChartKind::Pie && (self.series.len() != 1 || self.series.iter().flat_map(|series| series.values.iter().flatten()).any(|value| *value < 0.)) {
                return Err("Pie charts require one nonnegative series");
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
        let plot = root.find("plotArea")?;
        if plot.children.iter().filter(|n| n.name.ends_with("Chart")).count() > 1 {
            return parse_combo(text).map(|(chart, _)| chart);
        }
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
                category_formula: cat.and_then(|n| n.find("f")).map(Node::texts), value_formula: val.find("f").map(Node::texts), plot: None });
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
        if self.kind == ChartKind::Combo { return self.to_combo_xml(); }
        self.to_single_type_xml()
    }

    fn series_xml(&self, i: usize, s: &Series) -> String {
        let cats: String = self.categories.iter().enumerate().map(|(i, c)| format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(c))).collect();
        let cp = format!("<c:ptCount val=\"{}\"/>{cats}", self.categories.len());
        let cat = match &s.category_formula { Some(f) => format!("<c:strRef><c:f>{}</c:f><c:strCache>{cp}</c:strCache></c:strRef>", esc(f)), None => format!("<c:strLit>{cp}</c:strLit>") };
        let values: String = s.values.iter().enumerate().filter_map(|(j, v)| v.filter(|n| n.is_finite()).map(|v| format!("<c:pt idx=\"{j}\"><c:v>{v}</c:v></c:pt>"))).collect();
        let vp = format!("<c:formatCode>General</c:formatCode><c:ptCount val=\"{}\"/>{values}", s.values.len());
        let val = match &s.value_formula { Some(f) => format!("<c:numRef><c:f>{}</c:f><c:numCache>{vp}</c:numCache></c:numRef>", esc(f)), None => format!("<c:numLit>{vp}</c:numLit>") };
        let color = if self.kind == ChartKind::Pie { String::new() } else { self.colors.get(i).copied().flatten().map(color_sppr).unwrap_or_default() };
        let pie_colors = if self.kind == ChartKind::Pie {
            self.colors.iter().take(10000).enumerate().filter_map(|(idx, color)| color.map(|color| format!("<c:dPt><c:idx val=\"{idx}\"/>{}</c:dPt>", color_sppr(color)))).collect()
        } else { String::new() };
        format!("<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/><c:tx><c:v>{}</c:v></c:tx>{color}{pie_colors}<c:cat>{cat}</c:cat><c:val>{val}</c:val></c:ser>", esc(&s.name))
    }

    fn to_single_type_xml(&self) -> String {
        let mut series = String::new();
        for (i, s) in self.series.iter().enumerate() { series.push_str(&self.series_xml(i, s)); }
        let (tag, options) = match self.kind { ChartKind::Column => ("barChart", "<c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>"), ChartKind::Bar => ("barChart", "<c:barDir val=\"bar\"/><c:grouping val=\"clustered\"/>"), ChartKind::Line => ("lineChart", "<c:grouping val=\"standard\"/>"), ChartKind::Pie => ("pieChart", "<c:varyColors val=\"1\"/>"), ChartKind::Combo => unreachable!() };
        let ids = if self.kind == ChartKind::Pie { "" } else { "<c:axId val=\"100\"/><c:axId val=\"200\"/>" };
        let axes = if self.kind == ChartKind::Pie { String::new() } else {
            let (cat_pos, val_pos) = if self.kind == ChartKind::Bar { ("l", "b") } else { ("b", "l") };
            format!("<c:catAx><c:axId val=\"100\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"{cat_pos}\"/><c:crossAx val=\"200\"/><c:crosses val=\"autoZero\"/></c:catAx><c:valAx><c:axId val=\"200\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"{val_pos}\"/><c:majorGridlines/><c:numFmt formatCode=\"General\" sourceLinked=\"1\"/><c:crossAx val=\"100\"/><c:crosses val=\"autoZero\"/></c:valAx>")
        };
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{}</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:layout/><c:{tag}>{options}{series}{ids}</c:{tag}>{axes}</c:plotArea><c:legend><c:legendPos val=\"b\"/></c:legend><c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart></c:chartSpace>", esc(&self.title))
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
    Some((Series { name, values, category_formula, value_formula, plot: Some(plot) }, categories, color, idx, order))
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

fn parse_combo(text: &str) -> Option<(Chart, Vec<usize>)> {
    let root = parse_strict_xml(text)?;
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

pub fn global_series_order(text: &str) -> Option<Vec<usize>> {
    supported_chart(text)?;
    let root = xml::parse(text)?;
    let plot = root.find("plotArea")?;
    if plot.children.iter().filter(|node| node.name.ends_with("Chart")).count() > 1 { return parse_combo(text).map(|(_, order)| order); }
    let node = plot.children.iter().find(|node| matches!(node.name.as_str(), "barChart" | "lineChart" | "pieChart"))?;
    Some(node.children.iter().filter(|series| series.name == "ser").enumerate().map(|(index, _)| index).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn combo_chart() -> Chart {
        Chart {
            title: "Income & costs".into(), kind: ChartKind::Combo, categories: vec!["Q1".into(), "Q2".into()],
            series: vec![
                Series { name: "Column one".into(), values: vec![Some(10.), None], category_formula: Some("Data!$A$2:$A$3".into()), value_formula: Some("Data!$B$2:$B$3".into()), plot: Some(SeriesPlot::Column) },
                Series { name: "Line one".into(), values: vec![Some(2.), Some(4.)], category_formula: Some("Data!$A$2:$A$3".into()), value_formula: Some("Data!$C$2:$C$3".into()), plot: Some(SeriesPlot::Line) },
                Series { name: "Column two".into(), values: vec![Some(30.), Some(40.)], category_formula: Some("Data!$A$2:$A$3".into()), value_formula: Some("Data!$D$2:$D$3".into()), plot: Some(SeriesPlot::Column) },
                Series { name: "Line two".into(), values: vec![Some(5.), Some(6.)], category_formula: Some("Data!$A$2:$A$3".into()), value_formula: Some("Data!$E$2:$E$3".into()), plot: Some(SeriesPlot::Line) },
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
            let c = Chart { title: "收入 & 成本".into(), kind, categories: vec!["一月".into(), "二月".into(), "三月".into()], series: vec![Series { name: "销售".into(), values, category_formula: Some("'Data'!$A$2:$A$4".into()), value_formula: Some("'Data'!$B$2:$B$4".into()), plot: None }], colors: if kind == ChartKind::Pie { vec![Some(0x4472C4), None, Some(0xED7D31)] } else { vec![Some(0x4472C4)] } };
            assert_eq!(Chart::parse(&c.to_xml()).unwrap(), c);
        }
        let negative_pie = Chart { title: "收入".into(), kind: ChartKind::Pie, categories: vec!["一月".into()], series: vec![Series { name: "销售".into(), values: vec![Some(-2.5)], category_formula: None, value_formula: None, plot: None }], colors: vec![] };
        assert!(Chart::parse(&negative_pie.to_xml()).is_none());
    }

    #[test]
    fn chart_sparse_series_colors_and_theme_colors() {
        let mut chart = Chart {
            title: "Colors".into(), kind: ChartKind::Line, categories: vec!["A".into()],
            series: vec![
                Series { name: "One".into(), values: vec![Some(1.)], category_formula: None, value_formula: None, plot: None },
                Series { name: "Two".into(), values: vec![Some(2.)], category_formula: None, value_formula: None, plot: None },
                Series { name: "Three".into(), values: vec![Some(3.)], category_formula: None, value_formula: None, plot: None },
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
                series: vec![Series { name: "Series".into(), values: vec![Some(1.), None], category_formula: None, value_formula: None, plot: None }],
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
            series: vec![Series { name: "One".into(), values: vec![Some(1.)], category_formula: None, value_formula: None, plot: None }], colors: vec![] };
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
        chart.series.push(Series { name: "Line".into(), values: vec![Some(2.); 5_000], category_formula: None, value_formula: None, plot: Some(SeriesPlot::Line) });
        chart.series[0].plot = Some(SeriesPlot::Column);
        assert!(chart.validate().is_ok());
        chart.series[1].values.push(Some(2.));
        assert!(chart.validate().is_err());
        assert!(chart.to_xml_validated().is_err());

        let mut too_many = combo_chart();
        too_many.series = (0..65).map(|index| Series {
            name: format!("Series {index}"), values: vec![], category_formula: None, value_formula: None,
            plot: Some(if index % 2 == 0 { SeriesPlot::Column } else { SeriesPlot::Line }),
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

        let mut invalid = Chart { kind: ChartKind::Column, series: vec![Series { name: "One".into(), values: vec![], category_formula: None, value_formula: None, plot: None }], ..chart.clone() };
        let before = invalid.clone();
        assert!(invalid.set_kind(ChartKind::Combo).is_err());
        assert_eq!(invalid, before);
    }
}
