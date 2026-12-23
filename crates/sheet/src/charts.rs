//! Native chart parts and drawing anchors; unsupported chart types stay in the source package.

use crate::{Error, Source, Workbook, calc};
use crate::data_validation::{Shift, adjust_formula_references};
use pureoffice_opc::chart::{Chart, ChartKind, SeriesPlot, global_series_order, supported_chart};
use pureoffice_opc::xml::{Node, esc, parse};
use pureoffice_opc::{Package, REL, Rel, next_rel_id};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const CHART_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
const DRAWING_CT: &str = "application/vnd.openxmlformats-officedocument.drawing+xml";
const MANIFEST: &str = "xl/pureoffice-chart-ranges.json";
pub(crate) const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(crate) const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
pub(crate) const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const MAX_ROWS: u32 = 1_048_576;
const MAX_COLUMNS: u32 = 16_384;
const EMU_PER_PIXEL: f64 = 9525.;

/// Native OOXML marker with zero-based row/column and EMU offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChartMarker {
    pub row: u32,
    pub col: u32,
    pub row_off: i64,
    pub col_off: i64,
}

/// Native spreadsheet drawing anchor geometry, with all dimensions in EMU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartAnchor {
    TwoCell { from: ChartMarker, to: ChartMarker },
    OneCell { from: ChartMarker, width: i64, height: i64 },
    Absolute { x: i64, y: i64, width: i64, height: i64 },
}

/// Absolute chart rectangle in unzoomed logical sheet pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChartObject {
    pub part: String,
    pub sheet: String,
    pub chart: Chart,
    /// Source cells, in one-based row/column coordinates on `sheet`.
    pub range: Option<(i32, i32, i32, i32)>,
    /// Editable native anchor geometry when the source variant is supported.
    pub anchor: Option<ChartAnchor>,
    pub(crate) retained: Option<RetainedChartXml>,
}

impl ChartObject {
    pub fn has_retained_source_xml(&self) -> bool { self.retained.is_some() }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RetainedChartXml {
    xml: String,
    model: Chart,
}

fn number(node: Option<&Node>, name: &str) -> Option<i64> {
    node?.child(name)?.text.trim().parse().ok()
}

fn marker(node: &Node) -> Option<ChartMarker> {
    let row = u32::try_from(number(Some(node), "row")?).ok()?;
    let col = u32::try_from(number(Some(node), "col")?).ok()?;
    if row >= MAX_ROWS || col >= MAX_COLUMNS { return None; }
    Some(ChartMarker {
        row,
        col,
        row_off: number(Some(node), "rowOff")?,
        col_off: number(Some(node), "colOff")?,
    })
}

fn extent(node: &Node) -> Option<(i64, i64)> {
    let width = node.attr("cx")?.parse::<i64>().ok()?;
    let height = node.attr("cy")?.parse::<i64>().ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

fn valid_rect(rect: ChartRect) -> bool {
    rect.x.is_finite() && rect.y.is_finite() && rect.width.is_finite() && rect.height.is_finite()
        && rect.x >= 0. && rect.y >= 0. && rect.width > 0. && rect.height > 0.
}

pub(crate) fn to_emu(pixels: f64) -> Option<i64> {
    if !pixels.is_finite() || pixels < 0. { return None; }
    let emu = (pixels * EMU_PER_PIXEL).round();
    (emu.is_finite() && emu < i64::MAX as f64).then_some(emu as i64)
}

fn positive_emu(pixels: f64) -> Option<i64> {
    to_emu(pixels).filter(|value| *value > 0)
}

fn validate_chart_kind(chart: &Chart) -> Result<(), Error> {
    chart.validate().map_err(|error|Error::Corrupt(error.into()))
}

pub(crate) fn parse_anchor(node: &Node) -> Option<ChartAnchor> {
    match node.name.as_str() {
        "twoCellAnchor" => Some(ChartAnchor::TwoCell { from: marker(node.child("from")?)?, to: marker(node.child("to")?)? }),
        "oneCellAnchor" => {
            let from = marker(node.child("from")?)?;
            let (width, height) = extent(node.child("ext")?)?;
            Some(ChartAnchor::OneCell { from, width, height })
        }
        "absoluteAnchor" => {
            let pos = node.child("pos")?;
            let x = pos.attr("x")?.parse::<i64>().ok()?;
            let y = pos.attr("y")?.parse::<i64>().ok()?;
            let (width, height) = extent(node.child("ext")?)?;
            Some(ChartAnchor::Absolute { x, y, width, height })
        }
        _ => None,
    }
}

pub(crate) fn drawing(pkg: &Package, sheet: &str) -> Option<String> {
    let xml = pkg.text(sheet)?;
    let root = parse(&xml)?;
    root.children.iter().find(|n| n.name == "drawing").and_then(|n| n.attr("id"))
        .and_then(|id| pkg.target(sheet, id)).filter(|r| !r.external && r.short_kind() == "drawing").map(|r| r.target)
}

fn chart_ref<'a>(anchor: &'a Node, rels: &'a [Rel]) -> Option<&'a Rel> {
    let id = anchor.find("chart")?.attr("id")?;
    rels.iter().find(|r| r.id == id && !r.external && r.short_kind() == "chart")
}

fn series_by_global_order<'a>(xml:&str,root:&'a Node)->Option<Vec<&'a Node>> {
    let plot=root.find("plotArea")?;
    let physical=plot.children.iter().filter(|node|node.name.ends_with("Chart")).flat_map(|group|group.children.iter().filter(|node|node.name=="ser")).collect::<Vec<_>>();
    let order=global_series_order(xml)?;
    if physical.len()!=order.len(){return None;}
    let mut logical=vec![None;physical.len()];
    for (index,physical_index) in order.into_iter().enumerate() {
        if physical_index>=physical.len()||logical[index].is_some(){return None;}
        logical[index]=Some(physical[physical_index]);
    }
    logical.into_iter().collect()
}

pub fn read(pkg: &Package) -> Vec<ChartObject> {
    let ranges: HashMap<String, [i32; 4]> = pkg.get(MANIFEST).and_then(|b| serde_json::from_slice(b).ok()).unwrap_or_default();
    let Some(main) = pkg.main_part() else { return vec![] };
    let mut charts = vec![];
    for (sheet, part) in crate::preserve::sheet_parts(pkg, &main) {
        let Some(draw) = drawing(pkg, &part) else { continue };
        let Some(root) = pkg.text(&draw).and_then(|x| parse(&x)) else { continue };
        let rels = pkg.rels(&draw);
        for anchor in &root.children {
            if !matches!(anchor.name.as_str(), "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor") {
                continue;
            }
            let Some(rel) = chart_ref(anchor, &rels) else { continue };
            let Some(xml) = pkg.text(&rel.target) else { continue };
            let Some(chart) = supported_chart(&xml) else { continue };
            let range = ranges.get(&rel.target).map(|[r1, c1, r2, c2]| (*r1, *c1, *r2, *c2));
            charts.push(ChartObject { part: rel.target.clone(), sheet: sheet.clone(), retained: Some(RetainedChartXml { xml, model: chart.clone() }), chart, range, anchor: parse_anchor(anchor) });
        }
    }
    charts
}

const MAX_SOURCE_CELLS: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CacheKind { String, Number }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SourceCell { sheet: u32, row: i32, column: i32 }

struct CacheEdit { start: usize, end: usize, replacement: String }

fn fail(message: impl Into<String>) -> Error { Error::Corrupt(message.into()) }

fn source_cells(wb: &Workbook, formula: &str, context: u32, total: &mut usize) -> Result<Vec<SourceCell>, Error> {
    let formula = formula.trim();
    if formula.is_empty() || formula.chars().any(|c| matches!(c, '[' | ']')) {
        return Err(fail(format!("Unsupported chart source formula: {formula}")));
    }
    let range = wb.name_range(formula, context).map_err(|e| fail(format!("Unsupported chart source formula `{formula}`: {e}")))?;
    if range.first.0 < 1 || range.first.1 < 1 || range.last.0 > MAX_ROWS as i32 || range.last.1 > MAX_COLUMNS as i32 {
        return Err(fail(format!("Chart source coordinates are out of bounds: {formula}")));
    }
    let rows = range.last.0.checked_sub(range.first.0).and_then(|v|v.checked_add(1)).ok_or_else(||fail("Chart source range is too large"))?;
    let columns = range.last.1.checked_sub(range.first.1).and_then(|v|v.checked_add(1)).ok_or_else(||fail("Chart source range is too large"))?;
    if rows < 1 || columns < 1 || (rows > 1 && columns > 1) {
        return Err(fail(format!("Chart source must be a single cell or one-dimensional range: {formula}")));
    }
    let count = usize::try_from(rows.checked_mul(columns).ok_or_else(||fail("Chart source range is too large"))?).map_err(|_| fail("Chart source range is too large"))?;
    if count > MAX_SOURCE_CELLS { return Err(fail("Chart source range exceeds the 10000-cell limit")); }
    *total = total.checked_add(count).ok_or_else(|| fail("Chart source cell budget exceeded"))?;
    if *total > MAX_SOURCE_CELLS { return Err(fail("Chart source refresh exceeds the 10000 referenced-cell limit")); }
    let mut cells = Vec::with_capacity(count);
    for row in range.first.0..=range.last.0 {
        for column in range.first.1..=range.last.1 {
            cells.push(SourceCell { sheet: range.sheet, row, column });
        }
    }
    Ok(cells)
}

fn cached_text(wb: &Workbook, cell: SourceCell) -> Result<String, Error> {
    wb.model.get_formatted_cell_value(cell.sheet, cell.row, cell.column).map_err(Error::Corrupt)
}

fn numeric_category_format(reference:&Node)->String {
    reference.children.iter().find(|node|node.name=="numCache").and_then(|cache|cache.child("formatCode")).map(Node::texts).filter(|format|!format.is_empty()).unwrap_or_else(||"General".into())
}

fn format_numeric_categories(wb:&Workbook,values:&[Option<f64>],format:&str)->Result<Vec<String>,Error> {
    let locale_name=wb.model.get_locale();let locale=calc::locale::get_locale(&locale_name).map_err(Error::Corrupt)?;
    values.iter().map(|value|match value {
        Some(value) if value.is_finite()=>{let formatted=calc::formatter::format::format_number(*value,format,locale);if formatted.error.is_some(){Err(fail("Unsupported numeric chart category formatCode"))}else{Ok(formatted.text)}},
        Some(_)=>Err(fail("Numeric chart categories must be finite numbers or blanks")),
        None=>Ok(String::new()),
    }).collect()
}

fn format_cached_numeric_categories(wb:&Workbook,values:&[String],reference:&Node)->Option<Vec<String>> {
    let numbers=values.iter().map(|value|if value.is_empty(){Some(None)}else{value.parse::<f64>().ok().filter(|number|number.is_finite()).map(Some)}).collect::<Option<Vec<_>>>()?;
    format_numeric_categories(wb,&numbers,&numeric_category_format(reference)).ok()
}

fn cached_number(wb: &Workbook, cell: SourceCell, category: bool) -> Result<Option<f64>, Error> {
    match wb.model.get_model().get_cell_value_by_index(cell.sheet, cell.row, cell.column).map_err(Error::Corrupt)? {
        calc::cell::CellValue::Number(n) if n.is_finite() => Ok(Some(n)),
        calc::cell::CellValue::None => Ok(None),
        _ if category => Err(fail("Numeric chart categories must be finite numbers or blanks")),
        _ => Ok(None),
    }
}

fn opening_tag_end(xml:&str)->Option<usize> {
    let mut quote=None;
    for (index,ch) in xml.char_indices() {
        match quote {
            Some(mark) if ch==mark => quote=None,
            Some(_) => (),
            None if ch=='\'' || ch=='"' => quote=Some(ch),
            None if ch=='>' => return Some(index),
            None => (),
        }
    }
    None
}

fn qname(xml: &str, node: &Node) -> Result<(String, String), Error> {
    let open = xml.get(node.span.0..node.span.1).ok_or_else(|| fail("Invalid chart XML span"))?;
    let end=opening_tag_end(open).ok_or_else(||fail("Invalid chart XML element"))?;
    let name = open[..end].strip_prefix('<').and_then(|s| s.split_whitespace().next()).map(|s|s.trim_end_matches('/')).ok_or_else(|| fail("Invalid chart XML element"))?;
    let (prefix, local) = name.rsplit_once(':').map_or(("", name), |(p, l)| (p, l));
    Ok((prefix.to_string(), local.to_string()))
}

fn check_cache(cache: &Node, kind: CacheKind, xml: &str) -> Result<String, Error> {
    let expected = match kind { CacheKind::String => "strCache", CacheKind::Number => "numCache" };
    if cache.name != expected { return Err(fail("Chart reference cache has the wrong numeric/string type")); }
    let mut pt_count = 0;
    let mut format_code = None;
    let mut indices = HashSet::new();
    for child in &cache.children {
        match child.name.as_str() {
            "ptCount" => {
                pt_count += 1;
                let count = child.attr("val").and_then(|s| s.parse::<usize>().ok()).ok_or_else(|| fail("Malformed chart cache point count"))?;
                if count > MAX_SOURCE_CELLS { return Err(fail("Chart cache exceeds the 10000-point limit")); }
            }
            "formatCode" if kind == CacheKind::Number && format_code.is_none() => {
                if !child.children.is_empty() { return Err(fail("Unsupported nested numeric chart cache format")); }
                format_code = Some(xml.get(child.span.0..child.span.1).ok_or_else(|| fail("Invalid chart format-code span"))?.to_string());
            }
            "pt" => {
                let index = child.attr("idx").and_then(|s| s.parse::<usize>().ok()).filter(|i| *i < MAX_SOURCE_CELLS).ok_or_else(|| fail("Malformed chart cache point index"))?;
                if !indices.insert(index) || child.children.len() != 1 || child.children[0].name != "v" { return Err(fail("Unsupported chart cache point structure")); }
            }
            _ => return Err(fail("Unsupported chart cache structure")),
        }
    }
    if pt_count != 1 { return Err(fail("Chart cache must contain one point count")); }
    Ok(format_code.unwrap_or_default())
}

fn cache_edit(xml: &str, reference: &Node, kind: CacheKind, points: &[Option<String>]) -> Result<CacheEdit, Error> {
    let expected = match kind { CacheKind::String => "strCache", CacheKind::Number => "numCache" };
    let mut formula = None;
    let mut cache = None;
    for child in &reference.children {
        match child.name.as_str() {
            "f" if formula.is_none() => formula = Some(child),
            name if name == expected && cache.is_none() => cache = Some(child),
            _ => return Err(fail("Unsupported chart reference/cache structure")),
        }
    }
    let formula = formula.ok_or_else(|| fail("Chart reference is missing its formula"))?;
    if !formula.children.is_empty() { return Err(fail("Unsupported nested chart formula")); }
    let (prefix, _) = qname(xml, cache.unwrap_or(reference))?;
    let tag = |name: &str| if prefix.is_empty() { name.to_string() } else { format!("{prefix}:{name}") };
    let preserved_format = cache.map(|node| check_cache(node, kind, xml)).transpose()?.unwrap_or_default();
    let mut body = preserved_format;
    body.push_str(&format!("<{} val=\"{}\"/>", tag("ptCount"), points.len()));
    for (idx, value) in points.iter().enumerate() {
        if let Some(value) = value { body.push_str(&format!("<{} idx=\"{idx}\"><{}>{}</{}></{}>", tag("pt"), tag("v"), value, tag("v"), tag("pt"))); }
    }
    if let Some(cache) = cache {
        let raw=xml.get(cache.span.0..cache.span.1).ok_or_else(||fail("Invalid chart cache span"))?;
        let end=opening_tag_end(raw).ok_or_else(||fail("Invalid chart cache tag"))?;
        let opening=&raw[..=end];
        let (_,local)=qname(xml,cache)?;
        let replacement=format!("{}{}</{}>",opening,body,tag(&local));
        Ok(CacheEdit { start: cache.span.0, end: cache.span.1, replacement })
    } else {
        let replacement = format!("<{}>{}</{}>", tag(expected), body, tag(expected));
        Ok(CacheEdit { start: formula.span.1, end: formula.span.1, replacement })
    }
}

fn direct_reference<'a>(container: &'a Node, accepted: &[&str], error: &str) -> Result<(&'a Node, CacheKind), Error> {
    if container.children.len() != 1 { return Err(fail(error)); }
    let node = &container.children[0];
    let kind = match node.name.as_str() { "strRef" if accepted.contains(&"strRef") => CacheKind::String, "numRef" if accepted.contains(&"numRef") => CacheKind::Number, _ => return Err(fail(error)) };
    Ok((node, kind))
}

fn formula(node: &Node) -> Result<&str, Error> {
    let fs = node.children.iter().filter(|child| child.name == "f").collect::<Vec<_>>();
    if fs.len() != 1 { return Err(fail("Chart source reference must contain exactly one formula")); }
    Ok(fs[0].text.trim())
}

fn literal_chart_name(formula:&str)->Option<String> {
    let mut chars=formula.trim().strip_prefix('"')?.strip_suffix('"')?.chars();
    let mut name=String::new();
    while let Some(ch)=chars.next() {
        if ch=='"' {if chars.next()!=Some('"'){return None;}name.push('"');}
        else{name.push(ch);}
    }
    Some(name)
}

fn refresh_foreign_chart(wb: &Workbook, original: &ChartObject) -> Result<(Chart, String), Error> {
    let retained = original.retained.as_ref().ok_or_else(|| fail("Imported chart has no retained source XML"))?;
    if retained.model != original.chart { return Err(fail("Chart properties changed; rebind the source before refreshing")); }
    let xml = &retained.xml;
    let root = parse(xml).ok_or_else(|| fail("Malformed retained chart XML"))?;
    let series_nodes=series_by_global_order(xml,&root).ok_or_else(||fail("Unsupported chart type or series order for source refresh"))?;
    if series_nodes.is_empty() || series_nodes.len() != original.chart.series.len() { return Err(fail("Chart series structure changed or contains unsupported series")); }
    let context = wb.sheet_names().iter().position(|name| name.eq_ignore_ascii_case(&original.sheet)).ok_or_else(|| fail("Chart worksheet was deleted"))? as u32;
    let mut total = 0usize;
    let mut edits = Vec::new();
    let mut chart = original.chart.clone();
    let mut shared_categories: Option<Vec<SourceCell>> = None;
    let mut display_categories: Option<Vec<String>> = None;
    for (index, series_node) in series_nodes.iter().enumerate() {
        let series = chart.series.get_mut(index).ok_or_else(|| fail("Chart series model is incomplete"))?;
        if let Some(tx) = series_node.child("tx") {
            if tx.children.iter().any(|n| n.name == "numRef") { return Err(fail("Chart series name must use a single-cell string reference or remain literal")); }
            if let Some(reference) = tx.children.iter().find(|n| n.name == "strRef") {
                if tx.children.len() != 1 { return Err(fail("Unsupported chart series name structure")); }
                let formula=formula(reference)?;
                if let Some(name)=literal_chart_name(formula) {
                    if name!=series.name{return Err(fail("Literal chart series name does not match its cached name"));}
                } else {
                    let cells = source_cells(wb, formula, context, &mut total)?;
                    if cells.len() != 1 { return Err(fail("Chart series name must reference a single cell")); }
                    let name = cached_text(wb, cells[0])?;
                    let values = [Some(esc(&name))];
                    edits.push(cache_edit(xml, reference, CacheKind::String, &values)?);
                    series.name = name;
                }
            }
        }
        let cat = series_node.child("cat").ok_or_else(|| fail("Chart series has no category reference"))?;
        let (cat_ref, cat_kind) = direct_reference(cat, &["strRef", "numRef"], "Chart categories must use a single strRef or numRef")?;
        let cat_cells = source_cells(wb, formula(cat_ref)?, context, &mut total)?;
        if let Some(expected) = &shared_categories { if expected != &cat_cells { return Err(fail("Chart series category references do not point to the same ordered cells")); } }
        else { shared_categories = Some(cat_cells.clone()); }
        let (categories,cat_points):(Vec<String>,Vec<Option<String>>) = match cat_kind {
            CacheKind::String => {
                let categories=cat_cells.iter().map(|cell|cached_text(wb,*cell)).collect::<Result<Vec<_>,_>>()?;
                let points=categories.iter().map(|value|if value.is_empty(){None}else{Some(esc(value))}).collect();
                (categories,points)
            }
            CacheKind::Number => {
                let numbers=cat_cells.iter().map(|cell|cached_number(wb,*cell,true)).collect::<Result<Vec<_>,_>>()?;
                let categories=format_numeric_categories(wb,&numbers,&numeric_category_format(cat_ref))?;
                let points=numbers.iter().map(|number|number.map(|value|value.to_string())).collect();
                (categories,points)
            }
        };
        if display_categories.is_none() { display_categories = Some(categories); }
        edits.push(cache_edit(xml, cat_ref, cat_kind, &cat_points)?);
        let val = series_node.child("val").ok_or_else(|| fail("Chart series has no value reference"))?;
        let (val_ref, val_kind) = direct_reference(val, &["numRef"], "Chart values must use a numeric reference")?;
        if val_kind != CacheKind::Number { return Err(fail("Chart values must use numRef")); }
        let value_cells = source_cells(wb, formula(val_ref)?, context, &mut total)?;
        if value_cells.len() != cat_cells.len() { return Err(fail("Chart value and category ranges have different lengths")); }
        let numbers = value_cells.iter().map(|cell| cached_number(wb, *cell, false)).collect::<Result<Vec<_>, _>>()?;
        let value_points = numbers.iter().map(|n| n.map(|v| v.to_string())).collect::<Vec<_>>();
        edits.push(cache_edit(xml, val_ref, CacheKind::Number, &value_points)?);
        series.values = numbers;
    }
    chart.categories = display_categories.unwrap_or_default();
    validate_chart_kind(&chart)?;
    edits.sort_by_key(|edit| std::cmp::Reverse(edit.start));
    let mut refreshed = xml.clone();
    for edit in edits { refreshed.replace_range(edit.start..edit.end, &edit.replacement); }
    Ok((chart, refreshed))
}

pub(crate) fn format_loaded_categories(wb:&mut Workbook) {
    for index in 0..wb.charts.len() {
        let original=wb.charts[index].clone();
        if original.range.is_some() {continue;}
        let Some(retained)=&original.retained else {continue};
        let Ok(root)=parse(&retained.xml).ok_or(()) else {continue};
        let Some(series)=series_by_global_order(&retained.xml,&root) else {continue};
        let Some(first)=series.first().and_then(|s|s.child("cat")) else {continue};
        let Ok((reference,CacheKind::Number))=direct_reference(first,&["numRef"],"") else {continue};
        let Some(categories)=format_cached_numeric_categories(wb,&original.chart.categories,reference) else {continue};
        wb.charts[index].chart.categories=categories;let model=wb.charts[index].chart.clone();
        if let Some(retained)=&mut wb.charts[index].retained {retained.model=model;}
    }
}

fn namespace_scope(node:&Node,target:(usize,usize),inherited:&BTreeMap<String,String>)->Option<BTreeMap<String,String>> {
    let mut scope=inherited.clone();
    for (name,value) in &node.attrs {
        if name=="xmlns" {scope.insert(String::new(),value.clone());}
        else if let Some(prefix)=name.strip_prefix("xmlns:") {scope.insert(prefix.to_string(),value.clone());}
    }
    if node.span==target {return Some(scope);}
    node.children.iter().find_map(|child|if child.span.0<=target.0 && child.span.1>=target.1 {namespace_scope(child,target,&scope)}else{None})
}

fn reference_fragment(source:&str,root:&Node,node:&Node)->Option<String> {
    let scope=namespace_scope(root,node.span,&BTreeMap::new())?;
    let raw=source.get(node.span.0..node.span.1)?;
    let end=opening_tag_end(raw)?;
    let mut declarations=String::new();
    for (prefix,uri) in scope {
        if prefix=="xml" || node.attrs.iter().any(|(name,_)|if prefix.is_empty(){name=="xmlns"}else{name==&format!("xmlns:{prefix}")}) {continue;}
        declarations.push_str(" xmlns");if !prefix.is_empty(){declarations.push(':');declarations.push_str(&prefix);}
        declarations.push_str("=\"");declarations.push_str(&esc(&uri).replace('"',"&quot;"));declarations.push('"');
    }
    if declarations.is_empty(){return Some(raw.to_string());}
    let insert_at=if raw.as_bytes().get(end.wrapping_sub(1))==Some(&b'/'){end-1}else{end};
    let mut fragment=String::with_capacity(raw.len()+declarations.len());fragment.push_str(&raw[..insert_at]);fragment.push_str(&declarations);fragment.push_str(&raw[insert_at..]);Some(fragment)
}

fn preserve_source_references(source:&str,canonical:&str)->Option<String> {
    let source_root=parse(source)?;let canonical_root=parse(canonical)?;
    let source_series=series_by_global_order(source,&source_root)?;
    let target_series=series_by_global_order(canonical,&canonical_root)?;
    if source_series.len()!=target_series.len(){return None;}
    let mut edits=vec![];
    for (src,dst) in source_series.iter().zip(target_series) {
        for name in ["tx","cat","val"] {
            if let Some(src_node)=src.child(name) {
                let dst_node=dst.child(name)?;
                edits.push((dst_node.span,reference_fragment(source,&source_root,src_node)?));
            }
        }
    }
    let mut out=canonical.to_string();edits.sort_by_key(|(span,_)|std::cmp::Reverse(span.0));
    for ((start,end),value) in edits {out.replace_range(start..end,&value);}Some(out)
}

fn retained_after_property_change(original:&ChartObject,chart:&Chart)->Result<Option<RetainedChartXml>,Error> {
    if let Some(retained)=&original.retained {
        if retained.model!=original.chart {return Err(fail("Chart properties changed outside chart mutation APIs"));}
        if chart!=&original.chart {
            if pureoffice_opc::chart::has_opaque_combo_styles(&retained.xml) {
                let mut source_projection=chart.clone();
                if chart.categories==original.chart.categories {
                    source_projection.categories=supported_chart(&retained.xml).ok_or_else(||fail("Imported chart XML is no longer supported"))?.categories;
                }
                let xml=pureoffice_opc::chart::preserve_combo_properties(&retained.xml,&source_projection).ok_or_else(||Error::EditRejected("外来图表结构或图型修改无法安全保留原始样式 / This imported chart edit would change its series structure or plot assignment and cannot safely preserve the original styles".into()))?;
                return Ok(Some(RetainedChartXml{xml,model:chart.clone()}));
            }
            let canonical=chart.to_xml();
            let xml=preserve_source_references(&retained.xml,&canonical).ok_or_else(||Error::EditRejected("Could not preserve imported chart references while changing properties".into()))?;
            let parsed=supported_chart(&xml).ok_or_else(||Error::EditRejected("Preserved chart XML is not supported by the editable chart parser".into()))?;
            if parsed.kind!=chart.kind {return Err(Error::EditRejected("Preserved chart XML does not match the requested chart type".into()));}
            return Ok(Some(RetainedChartXml{xml,model:chart.clone()}));
        }
    }
    Ok(original.retained.clone())
}

fn renamed_sheet_formula(formula:&str,old_name:&str,new_name:&str)->Option<String> {
    let mut start=formula.len()-formula.trim_start().len();
    if formula[start..].starts_with('=') {start+=1;while formula[start..].chars().next().is_some_and(char::is_whitespace){start+=formula[start..].chars().next()?.len_utf8();}}
    let mut quoted=false;let mut bang=None;let mut chars=formula[start..].char_indices().peekable();
    while let Some((offset,ch))=chars.next() {
        let index=start+offset;
        if ch=='\'' {
            if quoted&&chars.peek().is_some_and(|(_,next)|*next=='\'') {chars.next();continue;}
            quoted = !quoted;
        } else if ch=='!'&&!quoted {
            match bang {None=>bang=Some(index),Some(_)=>return None}
        }
    }
    if quoted {return None;}
    let bang=bang?;let prefix=&formula[start..bang];let sheet=prefix.trim();
    let decoded=if let Some(inner)=sheet.strip_prefix('\'') {
        let inner=inner.strip_suffix('\'')?;let mut out=String::new();let mut chars=inner.chars().peekable();
        while let Some(ch)=chars.next() {if ch=='\'' {if chars.next()!=Some('\''){return None;}out.push('\'');}else{out.push(ch);}}
        out
    } else {if sheet.contains('\''){return None;}sheet.to_string()};
    if !decoded.eq_ignore_ascii_case(old_name){return None;}
    let leading=prefix.len()-prefix.trim_start().len();let trailing=prefix.len()-prefix.trim_end().len();
    let replacement=format!("{}'{}'{}",&prefix[..leading],new_name.replace('\'',"''"),&prefix[prefix.len()-trailing..]);
    Some(format!("{}{}{}",&formula[..start],replacement,&formula[bang..]))
}

/// What a chart formula becomes (`None`: it stays as it is).
type Rewrite<'a>=&'a dyn Fn(&str)->Option<String>;

fn rewritten_formula_fragment(xml:&str,node:&Node,rewrite:Rewrite)->Result<Option<String>,Error> {
    let Some(formula)=rewrite(&node.texts()) else {return Ok(None)};
    if !node.children.is_empty(){return Err(fail("Cannot safely rewrite a structured chart formula"));}
    let raw=xml.get(node.span.0..node.span.1).ok_or_else(||fail("Invalid chart formula span"))?;
    let end=opening_tag_end(raw).ok_or_else(||fail("Invalid chart formula tag"))?;
    let close=raw.rfind("</").ok_or_else(||fail("Invalid chart formula closing tag"))?;
    if close<=end{return Err(fail("Invalid chart formula content span"));}
    Ok(Some(format!("{}{}{}",&raw[..=end],esc(&formula),&raw[close..])))
}

fn rewritten_chart_xml(xml:&str,rewrite:Rewrite)->Result<String,Error> {
    let root=parse(xml).ok_or_else(||fail("Malformed retained chart XML while updating its references"))?;
    let plot=root.find("plotArea").ok_or_else(||fail("Retained chart has no plot area while updating its references"))?;
    let mut edits=vec![];
    for kind in plot.children.iter().filter(|node|node.name.ends_with("Chart")) {
        for series in kind.children.iter().filter(|node|node.name=="ser") {
            for slot in ["tx","cat","val","xVal","yVal"] {
                let Some(slot)=series.child(slot) else {continue};
                for reference in slot.children.iter().filter(|node|matches!(node.name.as_str(),"strRef"|"numRef"|"multiLvlStrRef")) {
                    for formula in reference.children.iter().filter(|node|node.name=="f") {
                        if let Some(replacement)=rewritten_formula_fragment(xml,formula,rewrite)? {edits.push((formula.span,replacement));}
                    }
                }
            }
        }
    }
    let mut rewritten=xml.to_string();edits.sort_by_key(|(span,_)|std::cmp::Reverse(span.0));
    for ((start,end),replacement) in edits {rewritten.replace_range(start..end,&replacement);}
    Ok(rewritten)
}

/// Every reference of `chart` through `rewrite`, its source XML kept in step.
fn rewrite_references(chart:&mut ChartObject,rewrite:Rewrite)->Result<(),Error> {
    if let Some(retained)=&chart.retained && retained.model!=chart.chart {return Err(fail("Chart properties changed outside chart mutation APIs"));}
    let original_model=chart.chart.clone();let original_xml=chart.retained.as_ref().map(|retained|retained.xml.clone());
    let rewritten_xml=original_xml.as_deref().map(|xml|rewritten_chart_xml(xml,rewrite)).transpose()?;
    for series in &mut chart.chart.series {
        for formula in [&mut series.category_formula,&mut series.value_formula].into_iter().flatten() {if let Some(next)=rewrite(formula) {*formula=next;}}
    }
    validate_chart_kind(&chart.chart)?;
    if let Some(retained)=&mut chart.retained {
        let xml_changed=rewritten_xml.as_ref().is_some_and(|xml|original_xml.as_deref()!=Some(xml.as_str()));
        if chart.chart!=original_model&&!xml_changed{return Err(fail("Could not reconcile imported chart references"));}
        if let Some(xml)=rewritten_xml {retained.xml=xml;}
        if chart.chart!=original_model||xml_changed {retained.model=chart.chart.clone();}
    }
    Ok(())
}

pub(crate) fn renamed_charts(charts:&[ChartObject],old_name:&str,new_name:&str)->Result<Vec<ChartObject>,Error> {
    let mut renamed=charts.to_vec();
    for chart in &mut renamed {
        rewrite_references(chart,&|formula|renamed_sheet_formula(formula,old_name,new_name))?;
        if chart.sheet.eq_ignore_ascii_case(old_name){chart.sheet=new_name.to_string();}
    }
    Ok(renamed)
}


pub(crate) fn max_id(node: &Node) -> u32 {
    let own = if node.name == "cNvPr" { node.attr("id").and_then(|x| x.parse().ok()).unwrap_or(0) } else { 0 };
    node.children.iter().map(max_id).max().unwrap_or(0).max(own)
}

pub(crate) fn marker_xml(tag: &str, marker: ChartMarker) -> String {
    format!("<xdr:{tag}><xdr:col>{}</xdr:col><xdr:colOff>{}</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>{}</xdr:rowOff></xdr:{tag}>", marker.col, marker.col_off, marker.row, marker.row_off)
}

fn anchor(id: u32, rel: &str, geometry: ChartAnchor) -> String {
    let (tag, position) = match geometry {
        ChartAnchor::TwoCell { from, to } => ("twoCellAnchor", format!("{}{}", marker_xml("from", from), marker_xml("to", to))),
        ChartAnchor::OneCell { from, width, height } => ("oneCellAnchor", format!("{}<xdr:ext cx=\"{width}\" cy=\"{height}\"/>", marker_xml("from", from))),
        ChartAnchor::Absolute { x, y, width, height } => ("absoluteAnchor", format!("<xdr:pos x=\"{x}\" y=\"{y}\"/><xdr:ext cx=\"{width}\" cy=\"{height}\"/>")),
    };
    format!(
        r#"<xdr:{tag} xmlns:xdr="{XDR}" xmlns:a="{A}" xmlns:c="{C}" xmlns:r="{R}">{position}<xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="{id}" name="Chart {id}"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="{C}"><c:chart r:id="{rel}"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:{tag}>"#
    )
}

fn element_text_span(xml: &str, node: &Node) -> Option<std::ops::Range<usize>> {
    let raw = xml.get(node.span.0..node.span.1)?;
    let start = raw.find('>')? + 1;
    if raw.as_bytes().get(start - 2) == Some(&b'/') { return None; }
    let end = raw.rfind("</")?;
    (end >= start).then_some(node.span.0 + start..node.span.0 + end)
}

/// Where the value of `node`'s attribute `wanted` (a local name, or one with its prefix) is.
pub(crate) fn attribute_value_span(xml: &str, node: &Node, wanted: &str) -> Option<std::ops::Range<usize>> {
    let raw = xml.get(node.span.0..node.span.1)?;
    let tag_end = raw.find('>')?;
    let bytes = raw.as_bytes();
    let mut at = 1;
    while at < tag_end && !bytes[at].is_ascii_whitespace() && bytes[at] != b'/' { at += 1; }
    while at < tag_end {
        while at < tag_end && (bytes[at].is_ascii_whitespace() || bytes[at] == b'/') { at += 1; }
        if at >= tag_end { break; }
        let name_start = at;
        while at < tag_end && !bytes[at].is_ascii_whitespace() && !matches!(bytes[at], b'=' | b'>' | b'/') { at += 1; }
        let name = std::str::from_utf8(&bytes[name_start..at]).ok()?;
        while at < tag_end && bytes[at].is_ascii_whitespace() { at += 1; }
        if bytes.get(at) != Some(&b'=') { return None; }
        at += 1;
        while at < tag_end && bytes[at].is_ascii_whitespace() { at += 1; }
        let quote = *bytes.get(at)?;
        if !matches!(quote, b'\'' | b'"') { return None; }
        at += 1;
        let value_start = at;
        while at < tag_end && bytes[at] != quote { at += 1; }
        if at >= tag_end { return None; }
        if name == wanted || name.rsplit(':').next() == Some(wanted) {
            return Some(node.span.0 + value_start..node.span.0 + at);
        }
        at += 1;
    }
    None
}

fn push_text_edit(xml: &str, parent: &Node, child_name: &str, value: i64, edits: &mut Vec<(std::ops::Range<usize>, String)>) -> Option<()> {
    edits.push((element_text_span(xml, parent.child(child_name)?)?, value.to_string()));
    Some(())
}

fn push_attr_edit(xml: &str, node: &Node, name: &str, value: i64, edits: &mut Vec<(std::ops::Range<usize>, String)>) -> Option<()> {
    edits.push((attribute_value_span(xml, node, name)?, value.to_string()));
    Some(())
}

fn push_marker_edits(xml: &str, parent: &Node, name: &str, marker: ChartMarker, edits: &mut Vec<(std::ops::Range<usize>, String)>) -> Option<()> {
    let node = parent.child(name)?;
    push_text_edit(xml, node, "col", i64::from(marker.col), edits)?;
    push_text_edit(xml, node, "colOff", marker.col_off, edits)?;
    push_text_edit(xml, node, "row", i64::from(marker.row), edits)?;
    push_text_edit(xml, node, "rowOff", marker.row_off, edits)?;
    Some(())
}

pub(crate) fn updated_anchor(xml: &str, node: &Node, geometry: ChartAnchor) -> Option<String> {
    let mut edits = Vec::new();
    match (node.name.as_str(), geometry) {
        ("twoCellAnchor", ChartAnchor::TwoCell { from, to }) => {
            push_marker_edits(xml, node, "from", from, &mut edits)?;
            push_marker_edits(xml, node, "to", to, &mut edits)?;
        }
        ("oneCellAnchor", ChartAnchor::OneCell { from, width, height }) => {
            push_marker_edits(xml, node, "from", from, &mut edits)?;
            let ext = node.child("ext")?;
            push_attr_edit(xml, ext, "cx", width, &mut edits)?;
            push_attr_edit(xml, ext, "cy", height, &mut edits)?;
        }
        ("absoluteAnchor", ChartAnchor::Absolute { x, y, width, height }) => {
            let pos = node.child("pos")?;
            let ext = node.child("ext")?;
            push_attr_edit(xml, pos, "x", x, &mut edits)?;
            push_attr_edit(xml, pos, "y", y, &mut edits)?;
            push_attr_edit(xml, ext, "cx", width, &mut edits)?;
            push_attr_edit(xml, ext, "cy", height, &mut edits)?;
        }
        _ => return None,
    }
    let mut fragment = xml.get(node.span.0..node.span.1)?.to_string();
    edits.sort_by_key(|(range, _)| range.start);
    for (range, value) in edits.into_iter().rev() {
        fragment.replace_range(range.start - node.span.0..range.end - node.span.0, &value);
    }
    Some(fragment)
}

pub(crate) fn append(xml: &str, fragment: &str) -> String {
    if let Some(at) = xml.rfind("</") {
        return format!("{}{fragment}{}", &xml[..at], &xml[at..]);
    }
    if let Some(at) = xml.rfind("/>") {
        let tag = xml[..at].trim_start_matches('<').split_whitespace().next().unwrap_or("xdr:wsDr");
        return format!("{}>{fragment}</{tag}>", &xml[..at]);
    }
    xml.to_string()
}

pub(crate) fn ensure_drawing(pkg: &mut Package, sheet: &str) -> String {
    if let Some(part) = drawing(pkg, sheet) {
        return part;
    }
    let part = pkg.free_name("xl/drawings", "drawing", "xml");
    pkg.put(&part, format!(r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{A}"/>"#), Some(DRAWING_CT));
    let mut rels = pkg.rels(sheet);
    let id = next_rel_id(&rels);
    rels.push(Rel { id: id.clone(), kind: format!("{REL}/drawing"), target: part.clone(), external: false });
    pkg.set_rels(sheet, &rels);
    if let Some(mut xml) = pkg.text(sheet) {
        if let Some(root) = parse(&xml) {
            let tag_end = xml[root.span.0..].find('>').map(|i| root.span.0 + i).unwrap_or(0);
            if !xml[root.span.0..tag_end].contains("xmlns:r=") {
                xml.insert_str(tag_end, &format!(r#" xmlns:r="{R}""#));
            }
        }
        xml = crate::preserve::set_child(&xml, "drawing", crate::preserve::SHEET_ORDER, Some(&format!(r#"<drawing r:id="{id}"/>"#)));
        pkg.put(sheet, xml, None);
    }
    part
}

pub fn apply(pkg: &mut Package, wb: &Workbook) -> Result<(), Error> {
    for chart in &wb.charts { validate_chart_kind(&chart.chart)?; }
    let Some(main) = pkg.main_part() else { return Ok(()) };
    let sheets = crate::preserve::sheet_parts(pkg, &main);
    let mut removed = HashSet::new();
    for (name, sheet) in &sheets {
        let wanted: Vec<&ChartObject> = wb.charts.iter().filter(|ch| ch.sheet == *name).collect();
        if drawing(pkg, sheet).is_none() && pkg.text(sheet).and_then(|x| parse(&x)).is_some_and(|root| root.children.iter().any(|n| n.name == "drawing")) {
            continue;
        }
        let Some(draw) = drawing(pkg, sheet).or_else(|| (!wanted.is_empty()).then(|| ensure_drawing(pkg, sheet))) else { continue };
        let Some(mut xml) = pkg.text(&draw) else { continue };
        let Some(root) = parse(&xml) else { continue };
        let mut rels = pkg.rels(&draw);
        let mut edits = vec![];
        let mut drop_ids = HashSet::new();
        for a in &root.children {
            if !matches!(a.name.as_str(), "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor") {
                continue;
            }
            let Some(rel) = chart_ref(a, &rels) else { continue };
            if let Some(chart) = wanted.iter().find(|ch| ch.part == rel.target) {
                if let Some(anchor) = chart.anchor
                    && parse_anchor(a).as_ref() != Some(&anchor)
                    && let Some(updated) = updated_anchor(&xml, a, anchor)
                {
                    edits.push((a.span, updated));
                }
            } else if pkg.text(&rel.target).and_then(|x| supported_chart(&x)).is_some() {
                edits.push((a.span, String::new()));
                drop_ids.insert(rel.id.clone());
                removed.insert(rel.target.clone());
            }
        }
        edits.sort_by_key(|(span, _)| span.0);
        for ((start, end), replacement) in edits.into_iter().rev() {
            xml.replace_range(start..end, &replacement);
        }
        let Some(root) = parse(&xml) else { continue };
        let used: HashSet<String> = root.children.iter().filter_map(|a| chart_ref(a, &rels).map(|rel| rel.id.clone())).collect();
        rels.retain(|r| !drop_ids.contains(&r.id) || used.contains(&r.id));
        let mut id = max_id(&root);
        for ch in wanted {
            let existing = rels.iter().find(|r| r.target == ch.part && !r.external && r.short_kind() == "chart").cloned();
            if existing.as_ref().is_some_and(|r| used.contains(&r.id)) {
                continue;
            }
            let Some(geometry) = ch.anchor else { continue };
            id += 1;
            let rid = if let Some(rel) = existing {
                rel.id
            } else {
                let rid = next_rel_id(&rels);
                rels.push(Rel { id: rid.clone(), kind: format!("{REL}/chart"), target: ch.part.clone(), external: false });
                rid
            };
            xml = append(&xml, &anchor(id, &rid, geometry));
        }
        pkg.put(&draw, xml, None);
        pkg.set_rels(&draw, &rels);
    }
    for ch in &wb.charts {
        let old = match &wb.source { Source::Ooxml(src) => src.text(&ch.part).and_then(|xml| supported_chart(&xml)), _ => None };
        if let Some(retained) = &ch.retained && retained.model == ch.chart {
            let source_xml = match &wb.source { Source::Ooxml(src) => src.text(&ch.part), _ => None };
            if source_xml.as_deref() != Some(retained.xml.as_str()) {
                pkg.put(&ch.part, retained.xml.clone(), Some(CHART_CT));
            }
        } else if old.as_ref() != Some(&ch.chart) {
            pkg.put(&ch.part, ch.chart.to_xml(), Some(CHART_CT));
        }
    }
    let mut referenced = HashSet::new();
    for (part, _) in pkg.parts.iter().filter(|(n, _)| n.starts_with("xl/drawings/") && n.ends_with(".xml")) {
        if let Some(root) = pkg.text(part).and_then(|xml| parse(&xml)) {
            let rels = pkg.rels(part);
            for anchor in &root.children {
                if let Some(rel) = chart_ref(anchor, &rels) {
                    referenced.insert(rel.target.clone());
                }
            }
        }
    }
    for part in removed {
        if !referenced.contains(&part) {
            pkg.remove(&part);
        }
    }
    let ranges: HashMap<&str, [i32; 4]> = wb.charts.iter().filter_map(|ch| ch.range.map(|(r1, c1, r2, c2)| (ch.part.as_str(), [r1, c1, r2, c2]))).collect();
    if ranges.is_empty() {
        pkg.remove(MANIFEST);
    } else if let Ok(json) = serde_json::to_vec(&ranges) {
        pkg.put(MANIFEST, json, Some("application/json"));
    }
    Ok(())
}

impl Workbook {
    fn row_origin(&self, sheet: u32, row: i32) -> Option<f64> {
        let worksheet = self.model.get_model().workbook.worksheet(sheet).ok()?;
        let default_height = 25.;
        let mut y = (row - 1) as f64 * default_height;
        let mut seen = HashSet::new();
        for item in &worksheet.rows {
            if (1..row).contains(&item.r) && seen.insert(item.r) {
                let height = if item.hidden { 0. } else { item.height * calc::ROW_HEIGHT_FACTOR };
                if !height.is_finite() || height < 0. { return None; }
                y += height - default_height;
            }
        }
        y.is_finite().then_some(y)
    }

    fn column_origin(&self, sheet: u32, column: i32) -> Option<f64> {
        let worksheet = self.model.get_model().workbook.worksheet(sheet).ok()?;
        let mut events: BTreeMap<i32, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
        events.entry(1).or_default();
        events.entry(column).or_default();
        for (index, band) in worksheet.cols.iter().enumerate() {
            let start = band.min.max(1);
            let end = band.max.saturating_add(1).min(column);
            if start < end {
                events.entry(start).or_default().0.push(index);
                events.entry(end).or_default().1.push(index);
            }
        }
        let boundaries: Vec<i32> = events.keys().copied().collect();
        let mut active = BTreeSet::new();
        let mut x = 0.;
        for pair in boundaries.windows(2) {
            let start = pair[0];
            let end = pair[1];
            if let Some((add, remove)) = events.get(&start) {
                for index in remove { active.remove(index); }
                for index in add { active.insert(*index); }
            }
            let width = active.first().map(|index| {
                let band = &worksheet.cols[*index];
                if band.hidden { 0. } else if band.custom_width { band.width * calc::COLUMN_WIDTH_FACTOR } else { 90. }
            }).unwrap_or(90.);
            if !width.is_finite() || width < 0. { return None; }
            x += f64::from(end - start) * width;
        }
        x.is_finite().then_some(x)
    }

    fn axis_origin(&self, sheet: u32, horizontal: bool, index: i32) -> Option<f64> {
        if horizontal { self.column_origin(sheet, index) } else { self.row_origin(sheet, index) }
    }

    fn axis_size(&self, sheet: u32, horizontal: bool, index: i32) -> Option<f64> {
        let size = if horizontal {
            self.model.get_column_width(sheet, index).ok()?
        } else {
            self.model.get_row_height(sheet, index).ok()?
        };
        (size.is_finite() && size >= 0.).then_some(size)
    }

    pub(crate) fn axis_extent(&self, sheet: u32, horizontal: bool) -> Option<f64> {
        let limit = (if horizontal { MAX_COLUMNS } else { MAX_ROWS }) as i32;
        let extent = self.axis_origin(sheet, horizontal, limit)? + self.axis_size(sheet, horizontal, limit)?;
        extent.is_finite().then_some(extent)
    }

    fn axis_marker(&self, sheet: u32, horizontal: bool, position: f64) -> Option<(u32, i64)> {
        if !position.is_finite() || position < 0. { return None; }
        let limit = (if horizontal { MAX_COLUMNS } else { MAX_ROWS }) as i32;
        let (mut low, mut high) = (1, limit);
        while low < high {
            let middle = low + (high - low + 1) / 2;
            if self.axis_origin(sheet, horizontal, middle)? <= position { low = middle; }
            else { high = middle - 1; }
        }
        let origin = self.axis_origin(sheet, horizontal, low)?;
        let offset = to_emu(position - origin)?;
        Some((low as u32 - 1, offset))
    }

    pub(crate) fn marker_at(&self, sheet: u32, x: f64, y: f64) -> Option<ChartMarker> {
        let (col, col_off) = self.axis_marker(sheet, true, x)?;
        let (row, row_off) = self.axis_marker(sheet, false, y)?;
        Some(ChartMarker { row, col, row_off, col_off })
    }

    pub(crate) fn marker_position(&self, sheet: u32, marker: ChartMarker) -> Option<(f64, f64)> {
        if marker.row >= MAX_ROWS || marker.col >= MAX_COLUMNS { return None; }
        let row = i32::try_from(marker.row.checked_add(1)?).ok()?;
        let col = i32::try_from(marker.col.checked_add(1)?).ok()?;
        let (x, y) = self.cell_origin(sheet, row, col)?;
        Some((x + marker.col_off as f64 / EMU_PER_PIXEL, y + marker.row_off as f64 / EMU_PER_PIXEL))
    }

    /// Return a cell's top-left origin in unzoomed logical pixels.
    pub fn cell_origin(&self, sheet: u32, row: i32, col: i32) -> Option<(f64, f64)> {
        if !(1..=MAX_ROWS as i32).contains(&row) || !(1..=MAX_COLUMNS as i32).contains(&col) { return None; }
        Some((self.column_origin(sheet, col)?, self.row_origin(sheet, row)?))
    }

    /// Resolve a chart's native anchor to unzoomed logical sheet pixels.
    pub fn chart_rect(&self, chart: &ChartObject) -> Option<ChartRect> {
        let sheet = self.sheet_names().iter().position(|name| name == &chart.sheet)? as u32;
        let rect = match chart.anchor? {
            ChartAnchor::Absolute { x, y, width, height } => ChartRect {
                x: x as f64 / EMU_PER_PIXEL, y: y as f64 / EMU_PER_PIXEL,
                width: width as f64 / EMU_PER_PIXEL, height: height as f64 / EMU_PER_PIXEL,
            },
            ChartAnchor::OneCell { from, width, height } => {
                let (x, y) = self.marker_position(sheet, from)?;
                ChartRect { x, y, width: width as f64 / EMU_PER_PIXEL, height: height as f64 / EMU_PER_PIXEL }
            }
            ChartAnchor::TwoCell { from, to } => {
                let (x, y) = self.marker_position(sheet, from)?;
                let (right, bottom) = self.marker_position(sheet, to)?;
                ChartRect { x, y, width: right - x, height: bottom - y }
            }
        };
        valid_rect(rect).then_some(rect)
    }

    /// Update chart geometry while retaining its original native anchor variant.
    pub fn set_chart_rect(&mut self, part: &str, rect: ChartRect) -> Result<(), Error> {
        if !valid_rect(rect) || !(rect.x + rect.width).is_finite() || !(rect.y + rect.height).is_finite() {
            return Err(Error::Corrupt("Chart rectangle must have finite nonnegative coordinates and positive size".into()));
        }
        let index = self.charts.iter().position(|chart| chart.part == part)
            .ok_or_else(|| Error::Corrupt("Chart was not found".into()))?;
        let chart = &self.charts[index];
        validate_chart_kind(&chart.chart)?;
        let sheet = self.sheet_names().iter().position(|name| name == &chart.sheet)
            .ok_or_else(|| Error::Corrupt("Chart worksheet was not found".into()))? as u32;
        let right = rect.x + rect.width;
        let bottom = rect.y + rect.height;
        if right > self.axis_extent(sheet, true).ok_or_else(|| Error::Corrupt("Worksheet column geometry is invalid".into()))?
            || bottom > self.axis_extent(sheet, false).ok_or_else(|| Error::Corrupt("Worksheet row geometry is invalid".into()))?
        {
            return Err(Error::Corrupt("Chart rectangle is outside the worksheet bounds".into()));
        }
        let anchor = match chart.anchor.ok_or_else(|| Error::Corrupt("Chart has no editable native anchor geometry".into()))? {
            ChartAnchor::Absolute { .. } => ChartAnchor::Absolute {
                x: to_emu(rect.x).ok_or_else(|| Error::Corrupt("Chart position is outside the supported range".into()))?,
                y: to_emu(rect.y).ok_or_else(|| Error::Corrupt("Chart position is outside the supported range".into()))?,
                width: positive_emu(rect.width).ok_or_else(|| Error::Corrupt("Chart width is outside the supported range".into()))?,
                height: positive_emu(rect.height).ok_or_else(|| Error::Corrupt("Chart height is outside the supported range".into()))?,
            },
            ChartAnchor::OneCell { .. } => ChartAnchor::OneCell {
                from: self.marker_at(sheet, rect.x, rect.y).ok_or_else(|| Error::Corrupt("Chart position is outside the worksheet grid".into()))?,
                width: positive_emu(rect.width).ok_or_else(|| Error::Corrupt("Chart width is outside the supported range".into()))?,
                height: positive_emu(rect.height).ok_or_else(|| Error::Corrupt("Chart height is outside the supported range".into()))?,
            },
            ChartAnchor::TwoCell { .. } => ChartAnchor::TwoCell {
                from: self.marker_at(sheet, rect.x, rect.y).ok_or_else(|| Error::Corrupt("Chart position is outside the worksheet grid".into()))?,
                to: self.marker_at(sheet, rect.x + rect.width, rect.y + rect.height)
                    .ok_or_else(|| Error::Corrupt("Chart extent is outside the worksheet grid".into()))?,
            },
        };
        self.charts[index].anchor = Some(anchor);
        Ok(())
    }

    pub fn chart_source_snapshot(&self, part:&str) -> Result<Chart,Error> {
        let original=self.charts.iter().find(|chart|chart.part==part).ok_or_else(||Error::Corrupt("Chart was not found".into()))?;
        validate_chart_kind(&original.chart)?;
        if let Some(range)=original.range {
            let sheet=self.sheet_names().iter().position(|name|name==&original.sheet).ok_or_else(||Error::Corrupt("Chart worksheet was not found".into()))? as u32;
            return self.chart_from_range(sheet,range,original.chart.kind);
        }
        Ok(original.chart.clone())
    }

    /// Reconfigure chart properties and optionally replace its source data.
    pub fn configure_chart(&mut self, part: &str, title: String, kind: pureoffice_opc::chart::ChartKind, range: Option<(i32, i32, i32, i32)>) -> Result<(), Error> {
        self.configure_chart_with_plots(part,title,kind,range,None)
    }

    /// Reconfigure chart properties and optionally assign one plot to each Combo series.
    pub fn configure_chart_with_plots(&mut self, part: &str, title: String, kind: ChartKind, range: Option<(i32, i32, i32, i32)>, plots: Option<Vec<SeriesPlot>>) -> Result<(), Error> {
        let index = self.charts.iter().position(|chart| chart.part == part)
            .ok_or_else(|| Error::Corrupt("Chart was not found".into()))?;
        let original = self.charts[index].clone();
        if original.retained.as_ref().is_some_and(|retained|pureoffice_opc::chart::has_opaque_combo_styles(&retained.xml)) {
            let plot_change=plots.as_ref().is_some_and(|plots|plots.len()!=original.chart.series.len()||plots.iter().zip(&original.chart.series).any(|(plot,series)|Some(*plot)!=series.plot));
            if range.is_some()||kind!=original.chart.kind||plot_change{return Err(Error::EditRejected("外来图表结构或图型修改无法安全保留原始样式 / This imported chart edit would change its series structure or plot assignment and cannot safely preserve the original styles".into()));}
        }
        let sheet = self.sheet_names().iter().position(|name| name == &original.sheet)
            .ok_or_else(|| Error::Corrupt("Chart worksheet was not found".into()))? as u32;
        let mut next_chart = match range {
            Some(range) => self.chart_from_range(sheet, range, kind)?,
            None => {
                let mut chart = original.chart.clone();
                chart.set_kind(kind).map_err(|error|Error::Corrupt(error.into()))?;
                chart
            }
        };
        if range.is_some() && plots.is_none() && kind==ChartKind::Combo && original.chart.kind==ChartKind::Combo && next_chart.series.len()==original.chart.series.len() {
            for (next,previous) in next_chart.series.iter_mut().zip(&original.chart.series) { next.plot=previous.plot; }
        }
        if let Some(plots)=plots {
            if kind!=ChartKind::Combo {return Err(fail("Explicit series plots are only available for Combo charts"));}
            if plots.len()!=next_chart.series.len() {return Err(fail("Combo plot assignments must match the series count"));}
            for (series,plot) in next_chart.series.iter_mut().zip(plots) {series.plot=Some(plot);}
        }
        validate_chart_kind(&next_chart)?;
        next_chart.title = title;
        next_chart.colors = original.chart.colors.clone();
        if kind==ChartKind::Combo && next_chart.series.len()!=original.chart.series.len() {
            next_chart.colors.truncate(next_chart.series.len());
            if !next_chart.colors.iter().any(Option::is_some) {next_chart.colors.clear();}
        }
        validate_chart_kind(&next_chart)?;
        let mut updated = original;
        updated.chart = next_chart;
        if let Some(range) = range { updated.range = Some(range);updated.retained=None; }
        else {updated.retained=retained_after_property_change(&self.charts[index],&updated.chart)?;}
        self.charts[index] = updated;
        Ok(())
    }

    /// Set an explicit series or point palette while keeping imported source references.
    pub fn set_chart_colors(&mut self,part:&str,colors:Vec<Option<u32>>)->Result<(),Error> {
        let index=self.charts.iter().position(|chart|chart.part==part).ok_or_else(||Error::Corrupt("Chart was not found".into()))?;
        if colors.iter().flatten().any(|color|*color>0xFF_FFFF){return Err(fail("Chart colors must be 24-bit RGB values"));}
        let original=self.charts[index].clone();
        let limit=if original.chart.kind.point_colors() {10000}else{original.chart.series.len()};
        if colors.len()>limit{return Err(fail("Chart palette has more entries than the chart supports"));}
        let mut updated=original.clone();updated.chart.colors=colors;
        if !updated.chart.colors.iter().any(Option::is_some) {updated.chart.colors.clear();}
        validate_chart_kind(&updated.chart)?;
        updated.retained=retained_after_property_change(&original,&updated.chart)?;
        if updated.chart.colors==original.chart.colors{return Ok(());}
        self.charts[index]=updated;Ok(())
    }

    /// Rebuild chart data from its stored source range while retaining user properties.
    pub fn refresh_chart(&mut self, part: &str) -> Result<(), Error> {
        let index = self.charts.iter().position(|chart| chart.part == part)
            .ok_or_else(|| Error::Corrupt("Chart was not found".into()))?;
        self.charts[index] = self.refreshed_chart(index)?;
        Ok(())
    }

    /// Every chart reads its cells again after they changed; one whose source
    /// can't be read keeps what it shows. Whether any chart is different now.
    pub fn refresh_charts(&mut self) -> bool {
        let mut any = false;
        for index in 0..self.charts.len() {
            if self.charts.iter().filter(|c| c.part == self.charts[index].part).count() > 1 { continue; }
            let Ok(next) = self.refreshed_chart(index) else { continue };
            // An unchanged chart keeps its source XML too.
            if next.chart != self.charts[index].chart { self.charts[index] = next; any = true; }
        }
        any
    }

    /// Rows/columns inserted or deleted on `sheet`: the charts on it move with
    /// their cells, and every chart's source follows, whatever sheet it is on.
    pub(crate) fn charts_shift(&mut self, sheet: &str, shift: Shift) {
        let n = if shift.insert { shift.count } else { -shift.count };
        for chart in &mut self.charts {
            let on = chart.sheet == sheet;
            if on && let Some(anchor) = &mut chart.anchor { crate::drawings::shift_anchor(anchor, shift.rows, shift.at, n); }
            if on && let Some(range @ (r1, c1, ..)) = chart.range {
                let head = if shift.rows { r1 } else { c1 };
                chart.range = shift.range(range).filter(|(r1, c1, r2, c2)| r2 > r1 && c2 > c1);
                // Without its row of names (or column of categories) the range
                // would take data for them: the series' own references go on.
                if !shift.insert && (shift.at..shift.at + shift.count).contains(&head) { chart.range = None; }
                if chart.range.is_none() && chart.retained.is_none() { chart.retained = Some(RetainedChartXml { xml: chart.chart.to_xml(), model: chart.chart.clone() }); }
            }
            let _ = rewrite_references(chart, &|formula| {
                let next = adjust_formula_references(formula, shift, &|name| name.map_or(on, |name| name.eq_ignore_ascii_case(sheet)));
                (next != formula.trim().trim_start_matches('=')).then_some(next)
            });
        }
    }

    fn refreshed_chart(&self, index: usize) -> Result<ChartObject, Error> {
        let mut updated = self.charts[index].clone();
        validate_chart_kind(&updated.chart)?;
        if let Some(range) = updated.range {
            let sheet = self.sheet_names().iter().position(|name| name == &updated.sheet)
                .ok_or_else(|| Error::Corrupt("Chart worksheet was deleted".into()))? as u32;
            let mut chart = self.chart_from_range(sheet, range, updated.chart.kind)?;
            if chart.kind==ChartKind::Combo && chart.series.len()==updated.chart.series.len() {
                for (next,previous) in chart.series.iter_mut().zip(&updated.chart.series) {next.plot=previous.plot;}
            }
            chart.title = updated.chart.title.clone();
            chart.colors = updated.chart.colors.clone();
            if chart.kind==ChartKind::Combo && chart.series.len()!=updated.chart.series.len() {
                chart.colors.truncate(chart.series.len());
                if !chart.colors.iter().any(Option::is_some) {chart.colors.clear();}
            }
            validate_chart_kind(&chart)?;
            updated.chart = chart;
            updated.retained = None;
        } else {
            if self.charts.iter().filter(|chart| chart.part == updated.part).count() > 1 {
                return Err(Error::Corrupt("Chart part is shared by multiple owners; source refresh is disabled".into()));
            }
            let (chart, xml) = refresh_foreign_chart(self, &updated)?;
            updated.chart = chart.clone();
            updated.retained = Some(RetainedChartXml { xml, model: chart });
        }
        Ok(updated)
    }

    /// Add a chart already populated with numeric series; returns its stable part path.
    pub fn add_chart(&mut self, sheet: u32, chart: Chart, range: Option<(i32, i32, i32, i32)>) -> Option<String> {
        validate_chart_kind(&chart).ok()?;
        let name = self.sheet_name(sheet)?;
        let source = match &self.source { Source::Ooxml(pkg) => Some(pkg), _ => None };
        let part = (1..).map(|i| format!("xl/charts/chart{i}.xml"))
            .find(|part| !source.is_some_and(|pkg| pkg.has(part)) && !self.charts.iter().any(|ch| ch.part == *part))?;
        let from = range.map(|(_, c1, r2, _)| ChartMarker {
            row: r2.clamp(0, MAX_ROWS as i32 - 1) as u32,
            col: c1.saturating_sub(1).clamp(0, MAX_COLUMNS as i32 - 1) as u32,
            row_off: 0,
            col_off: 0,
        }).unwrap_or(ChartMarker { row: 0, col: 0, row_off: 0, col_off: 0 });
        let anchor = ChartAnchor::OneCell { from, width: 480 * 9525, height: 280 * 9525 };
        self.charts.push(ChartObject { part: part.clone(), sheet: name, chart, range, anchor: Some(anchor), retained: None });
        Some(part)
    }

    pub fn remove_chart(&mut self, part: &str) -> bool {
        let before = self.charts.len();
        self.charts.retain(|ch| ch.part != part);
        before != self.charts.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::chart::{ChartKind, Series};
    use pureoffice_opc::FileKind;
    use crate::history::WorkbookHistory;

    fn sample() -> Chart {
        Chart {
            title: "Quarterly".into(),
            kind: ChartKind::Column,
            categories: vec!["Q1".into(), "Q2".into()],
            series: vec![Series { name: "Sales".into(), values: vec![Some(2.), Some(3.)], category_formula: None, value_formula: None, plot: None, x: None }],
            colors: vec![],
        }
    }

    fn hand_authored_chart(horizontal: bool, pie: bool) -> String {
        let category = if horizontal { "$B$1:$D$1" } else { "$A$2:$A$4" };
        let definitions = if horizontal { [("$A$2", "$B$2:$D$2", "Sales"), ("$A$3", "$B$3:$D$3", "Profit")] }
            else { [("$B$1", "$B$2:$B$4", "Sales"), ("$C$1", "$C$2:$C$4", "Profit")] };
        let series = definitions.iter().take(if pie {1}else{2}).enumerate().map(|(i,(name_ref,value_ref,name))| format!(
            "<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/><c:tx><c:strRef><c:f>'O''Brien Data'!{name_ref}</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>{name}</c:v></c:pt></c:strCache></c:strRef></c:tx><c:spPr markerSentinel=\"style-{i}\"><a:solidFill><a:srgbClr val=\"112233\"/></a:solidFill></c:spPr><c:cat><c:strRef><c:f>'O''Brien Data'!{category}</c:f><c:strCache><c:ptCount val=\"3\"/><c:pt idx=\"0\"><c:v>old-0</c:v></c:pt><c:pt idx=\"2\"><c:v>old-2</c:v></c:pt></c:strCache></c:strRef></c:cat><c:val><c:numRef><c:f>'O''Brien Data'!{value_ref}</c:f><c:numCache><c:formatCode>0.00</c:formatCode><c:ptCount val=\"3\"/><c:pt idx=\"0\"><c:v>1</c:v></c:pt><c:pt idx=\"2\"><c:v>3</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser>")).collect::<String>();
        let tag = if pie { "pieChart" } else { "barChart" };
        let options = if pie { "<c:varyColors val=\"1\"/>" } else { "<c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>" };
        let (ids,axes)=if pie {("",String::new())} else {("<c:axId val=\"100\"/><c:axId val=\"200\"/>","<c:catAx><c:axId val=\"100\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"b\"/><c:crossAx val=\"200\"/><c:crosses val=\"autoZero\"/></c:catAx><c:valAx><c:axId val=\"200\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling><c:axPos val=\"l\"/><c:crossAx val=\"100\"/><c:crosses val=\"autoZero\"/><c:crossBetween val=\"between\"/></c:valAx>".into())};
        format!(r#"<?xml version="1.0" encoding="UTF-8"?><c:chartSpace xmlns:c="{C}" xmlns:a="{A}"><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Imported title</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:layout/><c:{tag}>{options}{series}{ids}<c:extLst><c:ext uri="refresh-sentinel"><c:keep val="yes"/></c:ext></c:extLst></c:{tag}>{axes}</c:plotArea><c:legend><c:legendPos val="b"/></c:legend><c:extLst><c:ext uri="chart-sentinel"><c:keep val="yes"/></c:ext></c:extLst></c:chart></c:chartSpace>"#)
    }

    fn foreign_fixture(horizontal: bool, pie: bool) -> (Vec<u8>, String) {
        let mut wb=Workbook::new("foreign chart");
        wb.model.rename_sheet(0,"O'Brien Data").unwrap();
        wb.model.new_sheet().unwrap();
        wb.model.rename_sheet(1,"Display").unwrap();
        let cells=if horizontal {
            vec![(0,1,2,"Q1"),(0,1,3,"Q2"),(0,1,4,"Q3"),(0,2,1,"Sales"),(0,2,2,"10"),(0,2,3,"20"),(0,2,4,"30"),(0,3,1,"Profit"),(0,3,2,"5"),(0,3,4,"15")]
        } else {
            vec![(0,1,1,"Month"),(0,1,2,"Sales"),(0,1,3,"Profit"),(0,2,1,"Jan"),(0,3,1,"Feb"),(0,4,1,"Mar"),(0,2,2,"10"),(0,3,2,"20"),(0,4,2,"30"),(0,2,3,"5"),(0,4,3,"15")]
        };
        for (sheet,row,col,value) in cells { wb.model.set_user_input(sheet,row,col,value).unwrap(); }
        wb.model.evaluate();
        let cat=if horizontal {"'O''Brien Data'!$B$1:$D$1"} else {"'O''Brien Data'!$A$2:$A$4"};
        let defs=if horizontal {[("Sales","'O''Brien Data'!$A$2","'O''Brien Data'!$B$2:$D$2"),("Profit","'O''Brien Data'!$A$3","'O''Brien Data'!$B$3:$D$3")]} else {[("Sales","'O''Brien Data'!$B$1","'O''Brien Data'!$B$2:$B$4"),("Profit","'O''Brien Data'!$C$1","'O''Brien Data'!$C$2:$C$4")]};
        let count=if pie {1} else {2};
        let series=defs.iter().take(count).map(|(name,_,value)|Series{name:(*name).into(),values:vec![Some(1.),Some(2.),Some(3.)],category_formula:Some(cat.into()),value_formula:Some((*value).into()),plot:None,x:None}).collect();
        let chart=Chart{title:"Imported title".into(),kind:if pie {ChartKind::Pie}else{ChartKind::Column},categories:vec!["old-0".into(),"old-1".into(),"old-2".into()],series,colors:vec![Some(0x112233)]};
        let part=wb.add_chart(1,chart,None).unwrap();
        let bytes=wb.save(FileKind::Xlsx).unwrap();
        let mut pkg=Package::read(&bytes).unwrap();
        pkg.put(&part,hand_authored_chart(horizontal,pie),Some(CHART_CT));
        (pkg.write(),part)
    }

    fn xlsx(wb:&Workbook)->Workbook {Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"again").unwrap()}
    fn set(wb:&mut Workbook,cells:&[(i32,i32,&str)]) {for (r,c,v) in cells {wb.model.set_user_input(0,*r,*c,v).unwrap();}wb.model.evaluate();}

    /// Own and imported charts read their cells again after an edit, also after a save and reopen.
    #[test]
    fn charts_follow_their_cells_after_reopening() {
        let mut wb=Workbook::new("live");
        set(&mut wb,&[(1,1,"月"),(1,2,"量"),(2,1,"一"),(2,2,"3"),(3,1,"二"),(3,2,"1")]);
        let chart=wb.chart_from_range(0,(1,1,3,2),ChartKind::Column).unwrap();
        wb.add_chart(0,chart,Some((1,1,3,2))).unwrap();
        let mut back=xlsx(&wb);
        let untouched=back.charts.clone();
        assert!(!back.refresh_charts());assert_eq!(back.charts,untouched);
        set(&mut back,&[(2,1,"二"),(2,2,"1"),(3,1,"一"),(3,2,"3")]);
        assert!(back.refresh_charts());
        assert_eq!((back.charts[0].chart.categories.clone(),back.charts[0].chart.series[0].values.clone()),(vec!["二".to_string(),"一".into()],vec![Some(1.),Some(3.)]));
        assert_eq!(xlsx(&back).charts[0].chart,back.charts[0].chart);
        // No numbers left: the chart keeps what it shows.
        let kept=back.charts.clone();set(&mut back,&[(2,2,""),(3,2,"")]);
        assert!(!back.refresh_charts());assert_eq!(back.charts,kept);

        let (bytes,part)=foreign_fixture(false,false);
        let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"foreign").unwrap();
        wb.refresh_charts();set(&mut wb,&[(2,2,"77"),(4,1,"Dec")]);
        assert!(wb.refresh_charts());
        let shown=|wb:&Workbook|{let c=&wb.charts.iter().find(|c|c.part==part).unwrap().chart;(c.series[0].values.clone(),c.categories.clone())};
        assert_eq!(shown(&wb),(vec![Some(77.),Some(20.),Some(30.)],vec!["Jan".to_string(),"Feb".into(),"Dec".into()]));
        let again=xlsx(&wb);assert_eq!(shown(&again),shown(&wb));
        assert!(wb.charts[0].retained.as_ref().unwrap().xml.contains("markerSentinel"));
    }

    /// Rows and columns inserted and deleted: the source, the anchor and the file's references follow.
    #[test]
    fn charts_follow_inserted_and_deleted_rows_and_columns() {
        let mut wb=Workbook::new("shift");
        set(&mut wb,&[(1,1,"月"),(1,2,"量"),(1,3,"利"),(2,1,"一"),(2,2,"3"),(2,3,"5"),(3,1,"二"),(3,2,"1"),(3,3,"6")]);
        let chart=wb.chart_from_range(0,(1,1,3,3),ChartKind::Column).unwrap();
        wb.add_chart(0,chart,Some((1,1,3,3))).unwrap();
        for reopen in [false,true] {
            let mut wb=if reopen {xlsx(&wb)}else{xlsx(&wb).tap_unretained()};
            let row=|wb:&Workbook|match wb.charts[0].anchor.unwrap() {ChartAnchor::OneCell{from,..}=>from.row,_=>panic!()};
            let before=row(&wb);
            wb.insert_rows_at(0,1,2).unwrap();
            assert_eq!((wb.charts[0].range,row(&wb)),(Some((3,1,5,3)),before+2));
            wb.model.insert_columns(0,1,1).unwrap();wb.x_adjust(0,false,1,1,true);
            assert_eq!(wb.charts[0].range,Some((3,2,5,4)));
            assert_eq!(wb.charts[0].chart.series[1].value_formula.as_deref(),Some("'Sheet1'!$D$4:$D$5"));
            set(&mut wb,&[(4,3,"30")]);assert!(wb.refresh_charts());
            let saved=xlsx(&wb);
            assert_eq!((saved.charts[0].range,&saved.charts[0].chart),(wb.charts[0].range,&wb.charts[0].chart));
            assert_eq!(saved.charts[0].chart.series[0].values,vec![Some(30.),Some(1.)]);
            // A series goes with its column.
            wb.model.delete_columns(0,3,1).unwrap();wb.x_adjust(0,false,3,1,false);wb.refresh_charts();
            assert_eq!(wb.charts[0].chart.series.iter().map(|s|s.name.as_str()).collect::<Vec<_>>(),["利"]);
            // Without the row of names the data doesn't become the names.
            wb.delete_rows_at(0,3,1).unwrap();wb.refresh_charts();
            assert_eq!((wb.charts[0].range,wb.charts[0].chart.series[0].name.as_str(),wb.charts[0].chart.series[0].values.clone()),(None,"利",vec![Some(5.),Some(6.)]));
            set(&mut wb,&[(3,3,"55")]);assert!(wb.refresh_charts());
            assert_eq!(xlsx(&wb).charts[0].chart.series[0].values,vec![Some(55.),Some(6.)]);
        }
        // An imported chart on another sheet: its references move, its own place doesn't.
        let (bytes,_)=foreign_fixture(false,false);
        let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"foreign").unwrap();
        let anchor=wb.charts[0].anchor;
        wb.insert_rows_at(0,1,1).unwrap();
        assert_eq!(wb.charts[0].anchor,anchor);
        set(&mut wb,&[(3,2,"77")]);assert!(wb.refresh_charts());
        let xml=wb.charts[0].retained.as_ref().unwrap().xml.replace("&apos;","'");
        assert!(xml.contains("'O''Brien Data'!$B$3:$B$5")&&xml.contains("'O''Brien Data'!$B$2<")&&xml.contains("'O''Brien Data'!$A$3:$A$5"),"{xml}");
        let again=xlsx(&wb);
        assert_eq!(again.charts[0].chart,wb.charts[0].chart);assert_eq!(again.charts[0].chart.series[0].values[0],Some(77.));
    }

    impl Workbook {
        /// As if the charts had just been made here.
        fn tap_unretained(mut self)->Self {for c in &mut self.charts {c.retained=None;}self}
    }

    /// An imported scatter chart: each series' X values survive a new title,
    /// and a renamed sheet is renamed in its references.
    #[test]
    fn imported_scatter_keeps_each_series_x_values_and_follows_a_sheet_name() {
        let mut wb=Workbook::new("scatter");
        for (r,row) in [["X1","A","X2","B"],["1","3","100","5"],["2","4","200","6"]].iter().enumerate() {for (c,v) in row.iter().enumerate() {wb.model.set_user_input(0,r as i32+1,c as i32+1,v).unwrap();}}
        wb.rename_sheet(0,"Data").unwrap();
        let at=|col:char|Some(format!("'Data'!${col}$2:${col}$3"));
        let chart=Chart{title:"Trials".into(),kind:ChartKind::Scatter,categories:vec!["1".into(),"2".into()],series:vec![
            Series{name:"A".into(),values:vec![Some(3.),Some(4.)],category_formula:at('A'),value_formula:at('B'),plot:None,x:None},
            Series{name:"B".into(),values:vec![Some(5.),Some(6.)],category_formula:at('C'),value_formula:at('D'),plot:None,x:Some(vec!["100".into(),"200".into()])}],colors:vec![]};
        let part=wb.add_chart(0,chart.clone(),None).unwrap();
        let mut wb=Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"scatter").unwrap();
        assert_eq!(wb.charts[0].chart,chart);
        wb.rename_sheet(0,"New Data").unwrap();
        wb.configure_chart(&part,"Edited".into(),ChartKind::Scatter,None).unwrap();
        let saved=wb.save(FileKind::Xlsx).unwrap();let back=Workbook::open(&saved,FileKind::Xlsx,"scatter").unwrap();
        let mut want=chart;want.title="Edited".into();
        for s in &mut want.series {for f in [&mut s.category_formula,&mut s.value_formula] {*f=f.as_ref().map(|f|f.replace("Data","New Data"));}}
        assert_eq!(back.charts[0].chart,want);
        assert!(!Package::read(&saved).unwrap().text(&part).unwrap().contains("'Data'!"));
    }

    /// Every kind of chart takes a new title and colors after the file is opened again.
    #[test]
    fn reopened_charts_of_every_kind_take_a_new_title_and_colors() {
        for kind in ChartKind::ALL.into_iter().filter(|kind|*kind!=ChartKind::Combo) {
            let mut chart=sample();chart.categories=vec!["1".into(),"2".into()];chart.set_kind(kind).unwrap();
            let mut wb=Workbook::new("kinds");let part=wb.add_chart(0,chart.clone(),None).unwrap();
            let mut wb=Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"kinds").unwrap();
            wb.configure_chart(&part,"Edited".into(),kind,None).unwrap_or_else(|e|panic!("{kind:?}: {e}"));
            wb.set_chart_colors(&part,vec![Some(0x123456)]).unwrap_or_else(|e|panic!("{kind:?}: {e}"));
            chart.title="Edited".into();chart.colors=vec![Some(0x123456)];
            assert_eq!(Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"kinds").unwrap().charts[0].chart,chart,"{kind:?}");
        }
    }

    fn without_series_name_cache(xml:&str)->String {
        let mut xml=xml.to_string();
        for name in ["Sales","Profit"] {
            let cache=format!("<c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>{name}</c:v></c:pt></c:strCache>");
            assert_eq!(xml.matches(&cache).count(),1);
            xml=xml.replace(&cache,"");
        }
        xml
    }

    fn numeric_category_fixture(format:&str,source_format:&str,values:[&str;2])->(Vec<u8>,String) {
        let (bytes,part)=foreign_fixture(false,false);let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"numeric").unwrap();
        wb.model.set_user_input(0,2,1,values[0]).unwrap();wb.model.set_user_input(0,3,1,values[1]).unwrap();wb.model.set_user_input(0,4,1,"").unwrap();
        wb.model.update_range_style(&calc::expressions::types::Area{sheet:0,row:2,column:1,width:1,height:3},"num_fmt",source_format).unwrap();wb.model.evaluate();
        let bytes=wb.save(FileKind::Xlsx).unwrap();let mut pkg=Package::read(&bytes).unwrap();let xml=pkg.text(&part).unwrap();let mut out=String::new();let mut rest=xml.as_str();
        while let Some(start)=rest.find("<c:cat>") { out.push_str(&rest[..start]);let tail=&rest[start..];let end=tail.find("</c:cat>").unwrap()+"</c:cat>".len();let section=tail[..end].replace("<c:strRef>","<c:numRef>").replace("</c:strRef>","</c:numRef>").replace("<c:strCache>",&format!("<c:numCache><c:formatCode>{format}</c:formatCode>")).replace("</c:strCache>","</c:numCache>").replace("old-0",values[0]).replace("old-2",values[1]);out.push_str(&section);rest=&tail[end..]; }
        out.push_str(rest);pkg.put(&part,out,Some(CHART_CT));(pkg.write(),part)
    }

    fn foreign_combo_fixture()->(Vec<u8>,String) {
        let mut wb=Workbook::new("foreign combo");
        wb.fill(0,&[
            vec!["Month".into(),"Sales".into(),"Profit".into(),"Cost".into(),"Margin".into()],
            vec!["1.25".into(),"10".into(),"2".into(),"3".into(),"5".into()],
            vec!["2.50".into(),"20".into(),"4".into(),"6".into(),"8".into()],
        ]).unwrap();
        wb.model.update_range_style(&calc::expressions::types::Area{sheet:0,row:2,column:1,width:1,height:2},"num_fmt","0.00").unwrap();
        wb.model.evaluate();
        let mut chart=wb.chart_from_range(0,(1,1,3,5),ChartKind::Combo).unwrap();
        for (series,plot) in chart.series.iter_mut().zip([SeriesPlot::Column,SeriesPlot::Line,SeriesPlot::Column,SeriesPlot::Line]) {series.plot=Some(plot);}
        chart.colors=vec![Some(0x112233),Some(0x223344),Some(0x334455),Some(0x445566)];
        let part=wb.add_chart(0,chart.clone(),None).unwrap();
        let mut pkg=Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap();
        let mut xml=pkg.text(&part).unwrap();
        let root=parse(&xml).unwrap();
        let series=series_by_global_order(&xml,&root).unwrap();
        let mut edits=vec![];
        for (index,node) in series.into_iter().enumerate() {
            let column=["B","C","D","E"][index];
            let name=chart.series[index].name.as_str();
            let tx=format!("<c:tx><c:strRef><c:f>'Sheet1'!${column}$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>{}</c:v></c:pt></c:strCache></c:strRef></c:tx>",esc(name));
            let cat=format!("<c:cat><c:numRef><c:f>{}</c:f><c:numCache><c:formatCode>0.00</c:formatCode><c:ptCount val=\"2\"/><c:pt idx=\"0\"><c:v>1.25</c:v></c:pt><c:pt idx=\"1\"><c:v>2.5</c:v></c:pt></c:numCache></c:numRef></c:cat>",esc(chart.series[index].category_formula.as_deref().unwrap()));
            edits.push((node.child("tx").unwrap().span,tx));
            edits.push((node.child("cat").unwrap().span,cat));
        }
        edits.sort_by_key(|(span,_)|std::cmp::Reverse(span.0));
        for ((start,end),replacement) in edits {xml.replace_range(start..end,&replacement);}
        xml=xml.replace("<c:formatCode>General</c:formatCode>","<c:formatCode>$#,##0.00</c:formatCode>");
        for (index,(id,order)) in [(11,100),(23,300),(37,500),(49,700)].into_iter().enumerate() {
            let original=format!("<c:idx val=\"{index}\"/><c:order val=\"{index}\"/>");
            let replacement=format!("<c:idx val=\"{id}\"/><c:order val=\"{order}\"/>");
            assert!(xml.contains(&original));
            xml=xml.replacen(&original,&replacement,1);
        }
        let root=parse(&xml).unwrap();let plot=root.find("plotArea").unwrap();
        let bar=plot.child("barChart").unwrap();let line=plot.child("lineChart").unwrap();
        let gap=&xml[bar.span.1..line.span.0];
        xml=format!("{}{}{}{}{}",&xml[..bar.span.0],&xml[line.span.0..line.span.1],gap,&xml[bar.span.0..bar.span.1],&xml[line.span.1..]);
        xml=xml.replace(&format!("xmlns:c=\"{C}\""),&format!("xmlns:z=\"{C}\"")).replace("<c:","<z:").replace("</c:","</z:");
        xml=xml.replacen("<z:ser>",&format!("<q:ser xmlns:q=\"{C}\">"),1).replacen("</z:ser>","</q:ser>",1);
        pkg.put(&part,xml,Some(CHART_CT));
        (pkg.write(),part)
    }

    fn opaque_numeric_combo_fixture()->(Vec<u8>,String) {
        let bytes=include_bytes!("../tests/fixtures/libreoffice-four-series-combo.xlsx");let part="xl/charts/chart1.xml".to_string();let mut pkg=Package::read(bytes).unwrap();
        let mut xml=pkg.text(&part).unwrap();let root=parse(&xml).unwrap();let series=series_by_global_order(&xml,&root).unwrap();let mut edits=vec![];
        for node in series {
            let category=node.child("cat").unwrap();let raw=&xml[category.span.0..category.span.1];
            let formatted=raw.replace("<c:strRef>","<c:numRef>").replace("</c:strRef>","</c:numRef>").replace("<c:strCache>","<c:numCache><c:formatCode>0.00</c:formatCode>").replace("</c:strCache>","</c:numCache>").replace("<c:v>Jan</c:v>","<c:v>1.25</c:v>").replace("<c:v>Feb</c:v>","<c:v>2.5</c:v>").replace("<c:v>Mar</c:v>","<c:v>3.0</c:v>").replace("<c:v>Apr</c:v>","<c:v>4.0</c:v>").replace("<c:v>May</c:v>","<c:v>5.0</c:v>");
            assert_ne!(formatted,raw);edits.push((category.span,formatted));
        }
        edits.sort_by_key(|(span,_)|std::cmp::Reverse(span.0));for ((start,end),replacement) in edits {xml.replace_range(start..end,&replacement);}
        pkg.put(&part,xml,Some(CHART_CT));(pkg.write(),part)
    }

    fn combo_reference_details(xml:&str)->Vec<[String;5]> {
        let root=parse(xml).unwrap();
        series_by_global_order(xml,&root).unwrap().into_iter().map(|series| {
            let tx=series.child("tx").unwrap().find("strRef").unwrap();
            let cat=series.child("cat").unwrap();
            let cat=cat.find("strRef").or_else(||cat.find("numRef")).unwrap();
            let val=series.child("val").unwrap().find("numRef").unwrap();
            [
                tx.find("f").map(Node::texts).unwrap_or_default(),
                cat.find("f").map(Node::texts).unwrap_or_default(),
                val.find("f").map(Node::texts).unwrap_or_default(),
                cat.find("numCache").and_then(|cache|cache.child("formatCode")).map(Node::texts).unwrap_or_default(),
                val.find("numCache").and_then(|cache|cache.child("formatCode")).map(Node::texts).unwrap_or_default(),
            ]
        }).collect()
    }

    fn cache_mask(xml:&str)->String {
        fn walk(node:&Node,out:&mut Vec<(usize,usize)>) { if matches!(node.name.as_str(),"strCache"|"numCache") {out.push(node.span);} else {for child in &node.children {walk(child,out);}} }
        let root=parse(xml).unwrap_or_else(||panic!("invalid chart XML: {xml}"));let mut spans=vec![];walk(&root,&mut spans);spans.sort_by_key(|(start,_)|std::cmp::Reverse(*start));let mut masked=xml.to_string();for (start,end) in spans {masked.replace_range(start..end,"<CACHE/>");}masked
    }

    fn multi_paragraph_combo_xml(source:&str,title:bool,paragraphs:&[&str])->String {
        let paragraphs=paragraphs.iter().map(|text|if text.is_empty(){"<a:p/>".to_string()}else{format!("<a:p><a:r><a:t>{}</a:t></a:r></a:p>",esc(text))}).collect::<String>();
        let mut xml=source.to_string();
        if title {
            let scope=xml.find("<c:title>").unwrap();let start=scope+xml[scope..].find("<a:p>").unwrap();let end=start+xml[start..].find("</a:p>").unwrap()+"</a:p>".len();
            xml.replace_range(start..end,&paragraphs);
        } else {
            let scope=xml.find("<c:barChart>").unwrap();let start=scope+xml[scope..].find("<c:tx>").unwrap();let end=start+xml[start..].find("</c:tx>").unwrap()+"</c:tx>".len();
            xml.replace_range(start..end,&format!("<c:tx><c:rich><a:bodyPr/><a:lstStyle/>{paragraphs}</c:rich></c:tx>"));
        }
        xml
    }

    fn set_source(wb:&mut Workbook,horizontal:bool) {
        if horizontal { wb.model.set_user_input(0,1,2,"Q1 updated").unwrap();wb.model.set_user_input(0,2,3,"22").unwrap();wb.model.set_user_input(0,3,3,"8").unwrap(); }
        else { wb.model.set_user_input(0,3,1,"Feb updated").unwrap();wb.model.set_user_input(0,1,2,"Updated sales").unwrap();wb.model.set_user_input(0,3,2,"27").unwrap();wb.model.set_user_input(0,3,3,"8").unwrap(); }
        wb.model.evaluate();
    }

    #[test]
    fn foreign_chart_refresh_preserves_noncache_xml_and_history() {
        for horizontal in [false,true] {
            let (bytes,part)=foreign_fixture(horizontal,false);let original=Package::read(&bytes).unwrap().text(&part).unwrap();
            let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"foreign").unwrap();assert_eq!(wb.charts[0].sheet,"Display");assert!(wb.charts[0].range.is_none());
            let no_op=wb.save(FileKind::Xlsx).unwrap();assert_eq!(Package::read(&no_op).unwrap().text(&part).unwrap(),original);
            let mut history=WorkbookHistory::new(&wb);set_source(&mut wb,horizontal);wb.refresh_chart(&part).unwrap();assert!(history.record(&wb));
            if horizontal { assert_eq!(wb.charts[0].chart.categories,vec!["Q1 updated","Q2","Q3"]);assert_eq!(wb.charts[0].chart.series[0].values,vec![Some(10.),Some(22.),Some(30.)]); }
            else { assert_eq!(wb.charts[0].chart.categories,vec!["Jan","Feb updated","Mar"]);assert_eq!(wb.charts[0].chart.series[0].name,"Updated sales");assert_eq!(wb.charts[0].chart.series[0].values,vec![Some(10.),Some(27.),Some(30.)]);assert_eq!(wb.charts[0].chart.series[1].values,vec![Some(5.),Some(8.),Some(15.)]); }
            let saved=wb.save(FileKind::Xlsx).unwrap();let refreshed=Package::read(&saved).unwrap().text(&part).unwrap();assert_eq!(cache_mask(&original),cache_mask(&refreshed));assert!(refreshed.contains("refresh-sentinel")&&refreshed.contains("style-0"));assert!(refreshed.contains("'O''Brien Data'!"));
            let reopened=Workbook::open(&saved,FileKind::Xlsx,"foreign").unwrap();assert_eq!(reopened.charts[0].chart.categories,wb.charts[0].chart.categories);
            assert!(history.undo(&mut wb).unwrap());assert!(!history.undo(&mut wb).unwrap());assert_ne!(wb.charts[0].chart.categories,reopened.charts[0].chart.categories);let undo=wb.save(FileKind::Xlsx).unwrap();assert_ne!(Workbook::open(&undo,FileKind::Xlsx,"undo").unwrap().charts[0].chart.categories,reopened.charts[0].chart.categories);
            assert!(history.redo(&mut wb).unwrap());assert_eq!(Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"redo").unwrap().charts[0].chart.categories,reopened.charts[0].chart.categories);
        }
        if let Ok(dir)=std::env::var("PUREOFFICE_FOREIGN_CHART_FIXTURE_DIR") { let dir=std::path::Path::new(&dir);std::fs::create_dir_all(dir).unwrap();for (h,n) in [(false,"vertical"),(true,"horizontal")] {let (bytes,_)=foreign_fixture(h,false);std::fs::write(dir.join(format!("foreign-chart-v2-{n}.xlsx")),bytes).unwrap();} }
    }

    #[test]
    fn combo_foreign_refresh_maps_reversed_sparse_groups_by_global_order() {
        let (bytes,part)=foreign_combo_fixture();
        let source_xml=Package::read(&bytes).unwrap().text(&part).unwrap();
        assert_eq!(global_series_order(&source_xml),Some(vec![2,0,3,1]));
        let original_references=combo_reference_details(&source_xml);
        assert_eq!(original_references.iter().map(|references|references[0].as_str()).collect::<Vec<_>>(),vec!["'Sheet1'!$B$1","'Sheet1'!$C$1","'Sheet1'!$D$1","'Sheet1'!$E$1"]);
        let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"foreign Combo").unwrap();
        assert_eq!(wb.charts.len(),1);
        assert_eq!(wb.charts[0].chart.kind,ChartKind::Combo);
        assert_eq!(wb.charts[0].chart.categories,vec!["1.25","2.50"]);
        assert_eq!(wb.charts[0].chart.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Profit","Cost","Margin"]);
        assert_eq!(wb.charts[0].chart.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Column),Some(SeriesPlot::Line)]);
        let colors=wb.charts[0].chart.colors.clone();
        let mut history=WorkbookHistory::new(&wb);
        for (row,col,value) in [(1,2,"Sales updated"),(1,3,"Profit updated"),(1,4,"Cost updated"),(1,5,"Margin updated"),(2,1,"1.5"),(2,2,"11"),(2,3,"3"),(2,4,"4"),(2,5,"6")] {wb.model.set_user_input(0,row,col,value).unwrap();}
        wb.model.evaluate();
        wb.refresh_chart(&part).unwrap();
        assert!(history.record(&wb));
        assert_eq!(wb.charts[0].chart.categories,vec!["1.50","2.50"]);
        assert_eq!(wb.charts[0].chart.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales updated","Profit updated","Cost updated","Margin updated"]);
        assert_eq!(wb.charts[0].chart.series.iter().map(|series|series.values[0]).collect::<Vec<_>>(),vec![Some(11.),Some(3.),Some(4.),Some(6.)]);
        assert_eq!(wb.charts[0].chart.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Column),Some(SeriesPlot::Line)]);
        assert_eq!(wb.charts[0].chart.colors,colors);
        let refreshed_xml=wb.charts[0].retained.as_ref().unwrap().xml.clone();
        assert_eq!(cache_mask(&source_xml),cache_mask(&refreshed_xml));
        assert_eq!(combo_reference_details(&refreshed_xml),original_references);
        let parsed=supported_chart(&refreshed_xml).unwrap();
        assert_eq!(parsed.categories,vec!["1.5","2.5"]);
        assert_eq!(parsed.series.iter().map(|series|series.values[0]).collect::<Vec<_>>(),vec![Some(11.),Some(3.),Some(4.),Some(6.)]);
        let saved=wb.save(FileKind::Xlsx).unwrap();
        let reopened=Workbook::open(&saved,FileKind::Xlsx,"Combo refreshed").unwrap();
        assert_eq!(reopened.charts[0].chart.categories,wb.charts[0].chart.categories);
        assert_eq!(reopened.charts[0].chart.series,wb.charts[0].chart.series);
        assert_eq!(reopened.charts[0].chart.colors,colors);
        assert!(history.undo(&mut wb).unwrap());
        assert_eq!(wb.charts[0].chart.series[0].name,"Sales");
        assert!(history.redo(&mut wb).unwrap());
        assert_eq!(wb.charts[0].chart.series[0].name,"Sales updated");
    }

    #[test]
    fn libreoffice_combo_import_edit_and_round_trip_preserve_foreign_styles() {
        let bytes=include_bytes!("../tests/fixtures/libreoffice-four-series-combo.xlsx");
        let mut wb=Workbook::open(bytes,FileKind::Xlsx,"LibreOffice combo").unwrap();
        assert_eq!(wb.charts.len(),1);
        let part=wb.charts[0].part.clone();
        let source=Package::read(bytes).unwrap().text(&part).unwrap();
        let original=wb.charts[0].chart.clone();
        let root=parse(&source).unwrap();
        let line=root.find("lineChart").unwrap();
        let axis=line.children.iter().find(|node|node.name=="axId").unwrap();
        let raw_axis=&source[axis.span.0..axis.span.1];
        let changed_axis=raw_axis.replace(&format!("val=\"{}\"",axis.attr("val").unwrap()),"val=\"999999999\"");
        let secondary_axis=source.replacen(raw_axis,&changed_axis,1);
        assert!(supported_chart(&secondary_axis).is_none());
        let unsupported_plot=source.replace("<c:lineChart>","<c:areaChart>").replace("</c:lineChart>","</c:areaChart>");
        assert!(supported_chart(&unsupported_plot).is_none());
        let unsupported_effect=source.replacen("<c:spPr><a:solidFill>","<c:spPr><a:effectLst><a:outerShdw/></a:effectLst><a:solidFill>",1);
        assert_ne!(unsupported_effect,source);
        assert!(supported_chart(&unsupported_effect).is_none());
        let spoofed_chart_namespace=source.replacen("xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"","xmlns:c=\"urn:spoofed-chart\"",1);
        assert_ne!(spoofed_chart_namespace,source);
        assert!(supported_chart(&spoofed_chart_namespace).is_none());
        let spoofed_drawing_namespace=source.replacen("xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"","xmlns:a=\"urn:spoofed-drawing\"",1);
        assert_ne!(spoofed_drawing_namespace,source);
        assert!(supported_chart(&spoofed_drawing_namespace).is_none());
        let spoofed_extension_namespace=source.replace("xmlns:c15=\"http://schemas.microsoft.com/office/drawing/2012/chart\"","xmlns:c15=\"urn:spoofed-extension\"");
        assert_ne!(spoofed_extension_namespace,source);
        assert!(supported_chart(&spoofed_extension_namespace).is_none());
        let misplaced_marker=source.replacen("<c:roundedCorners val=\"0\"/>","<c:roundedCorners val=\"0\"/><c:marker val=\"1\"/>",1);
        assert_ne!(misplaced_marker,source);
        assert!(supported_chart(&misplaced_marker).is_none());
        let duplicate_language=source.replacen("<c:lang val=\"en-US\"/>","<c:lang val=\"en-US\"/><c:lang val=\"en-US\"/>",1);
        assert_ne!(duplicate_language,source);
        assert!(supported_chart(&duplicate_language).is_none());
        let malformed_marker=source.replacen("<c:marker val=\"1\"/>","<c:marker val=\"1\">unexpected</c:marker>",1);
        assert_ne!(malformed_marker,source);
        assert!(supported_chart(&malformed_marker).is_none());
        let missing_label_flag=source.replacen("<c:showSerName val=\"0\"/>","",1);
        assert_ne!(missing_label_flag,source);
        assert!(supported_chart(&missing_label_flag).is_none());
        let duplicate_label_flag=source.replacen("<c:showVal val=\"0\"/>","<c:showVal val=\"0\"/><c:showVal val=\"0\"/>",1);
        assert_ne!(duplicate_label_flag,source);
        assert!(supported_chart(&duplicate_label_flag).is_none());
        assert_eq!(original.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Units","Profit","Margin"]);
        assert_eq!(original.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Line)]);
        assert_eq!(global_series_order(&source),Some(vec![0,1,2,3]));
        assert_eq!(original.categories,vec!["Jan","Feb","Mar","Apr","May"]);
        assert_eq!(original.series.iter().map(|series|series.values.clone()).collect::<Vec<_>>(),vec![vec![Some(120.),Some(150.),Some(142.),Some(188.),Some(210.)],vec![Some(85.),Some(92.),Some(88.),Some(108.),Some(119.)],vec![Some(18.),Some(25.),Some(22.),Some(34.),Some(41.)],vec![Some(15.),Some(17.),Some(16.),Some(18.),Some(19.)]]);
        assert_eq!(original.colors,vec![Some(0xD94F70),Some(0x65A765),Some(0x2878B5),Some(0xED8A22)]);
        let identities=|xml:&str| {
            let root=parse(xml).unwrap();let plot=root.find("plotArea").unwrap();
            let mut values=plot.children.iter().filter(|group|group.name.ends_with("Chart")).flat_map(|group|group.children.iter().filter(|series|series.name=="ser")).map(|series| {
                (series.child("order").unwrap().attr("val").unwrap().to_string(),series.child("idx").unwrap().attr("val").unwrap().to_string())
            }).collect::<Vec<_>>();
            values.sort_by_key(|(order,_)|order.parse::<u32>().unwrap());values
        };
        let original_identities=identities(&source);
        let no_op=wb.save(FileKind::Xlsx).unwrap();
        assert_eq!(Package::read(&no_op).unwrap().text(&part).as_deref(),Some(source.as_str()));

        wb.model.set_user_input(0,2,2,"999").unwrap();
        wb.model.evaluate();
        wb.refresh_chart(&part).unwrap();
        assert_eq!(wb.charts[0].chart.series[0].values[0],Some(999.));
        let refreshed=wb.charts[0].retained.as_ref().unwrap().xml.clone();
        assert_eq!(identities(&refreshed),original_identities);
        assert_eq!(combo_reference_details(&refreshed),combo_reference_details(&source));

        wb.configure_chart(&part,"LibreOffice title edit".into(),ChartKind::Combo,None).unwrap();
        let colors=vec![Some(0x123456),Some(0x234567),Some(0x345678),Some(0x456789)];
        wb.set_chart_colors(&part,colors.clone()).unwrap();
        let saved=wb.save(FileKind::Xlsx).unwrap();
        let edited=Package::read(&saved).unwrap().text(&part).unwrap();
        assert_eq!(global_series_order(&edited),Some(vec![0,1,2,3]));
        assert_eq!(identities(&edited),original_identities);
        assert_eq!(combo_reference_details(&edited),combo_reference_details(&source));
        for marker in ["<c:lang","<c:roundedCorners","<c:dLbls","<c:marker val=\"1\"","<c:smooth val=\"1\"","w=\"38160\"","<c:txPr"] {assert!(edited.contains(marker),"missing preserved LibreOffice style {marker}");}
        let parsed=supported_chart(&edited).unwrap();
        assert_eq!(parsed.title,"LibreOffice title edit");
        let mut expected=original.clone();expected.series[0].values[0]=Some(999.);
        assert_eq!(parsed.series,expected.series);
        assert_eq!(parsed.categories,original.categories);
        assert_eq!(parsed.colors,colors);
        let reopened=Workbook::open(&saved,FileKind::Xlsx,"LibreOffice combo reopened").unwrap();
        assert_eq!(reopened.charts[0].chart,parsed);

        let before=wb.charts[0].chart.clone();
        let mut plots=before.series.iter().map(|series|series.plot.unwrap()).collect::<Vec<_>>();
        plots[0]=SeriesPlot::Line;
        assert!(wb.configure_chart_with_plots(&part,"Rejected edit".into(),ChartKind::Combo,None,Some(plots)).is_err());
        assert_eq!(wb.charts[0].chart,before);
        assert!(wb.configure_chart(&part,"Rejected kind edit".into(),ChartKind::Line,None).is_err());
        assert_eq!(wb.charts[0].chart,before);
        assert!(wb.configure_chart_with_plots(&part,"Rejected range edit".into(),ChartKind::Combo,Some((1,1,6,5)),None).is_err());
        assert_eq!(wb.charts[0].chart,before);
    }

    #[test]
    fn calc_resaved_combo_import_and_safe_edit_preserve_hidden_label_positions() {
        let bytes=include_bytes!("../tests/fixtures/calc-resaved-four-series-combo.xlsx");
        let part="xl/charts/chart1.xml";
        let source=Package::read(bytes).unwrap().text(part).unwrap().to_string();
        assert_eq!(source.matches("<c:dLblPos").count(),4);
        let original=supported_chart(&source).expect("Calc's hidden data labels are safe to normalize");
        assert_eq!(original.title,"calc round trip 3dd8087");
        assert_eq!(original.categories,vec!["Jan","Feb","Mar","Apr","May"]);
        assert_eq!(original.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Units","Profit","Margin"]);
        assert_eq!(original.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Line)]);
        assert_eq!(original.series[0].values[0],Some(240.));
        assert_eq!(original.colors,vec![Some(0xD94F70),Some(0x65A765),Some(0x2878B5),Some(0xED8A22)]);
        let unsupported=source.replacen("<c:dLblPos val=\"outEnd\"/>","<c:dLblPos val=\"unsupported\"/>",1);
        assert_ne!(unsupported,source);
        assert!(supported_chart(&unsupported).is_none());

        let mut wb=Workbook::open(bytes,FileKind::Xlsx,"Calc resaved combo").unwrap();
        assert_eq!(wb.charts.len(),1);
        assert_eq!(wb.charts[0].chart,original);
        let original_references=combo_reference_details(&source);
        let no_op=wb.save(FileKind::Xlsx).unwrap();
        assert_eq!(Package::read(&no_op).unwrap().text(part).as_deref(),Some(source.as_str()));
        wb.configure_chart(part,"Calc title edit".into(),ChartKind::Combo,None).unwrap();
        let saved=wb.save(FileKind::Xlsx).unwrap();
        let edited=Package::read(&saved).unwrap().text(part).unwrap();
        assert_eq!(edited.matches("<c:dLblPos").count(),4);
        assert_eq!(combo_reference_details(&edited),original_references);
        assert_eq!(supported_chart(&edited).unwrap().title,"Calc title edit");
        let reopened=Workbook::open(&saved,FileKind::Xlsx,"Calc resaved combo reopened").unwrap();
        assert_eq!(reopened.charts.len(),1);
        assert_eq!(reopened.charts[0].chart.title,"Calc title edit");
        assert_eq!(reopened.charts[0].chart.series,original.series);
        assert_eq!(reopened.charts[0].chart.colors,original.colors);
    }

    #[test]
    fn combo_property_edits_keep_references_and_colors_on_logical_series() {
        let (bytes,part)=foreign_combo_fixture();
        let original_xml=Package::read(&bytes).unwrap().text(&part).unwrap();
        let original_references=combo_reference_details(&original_xml);
        let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"Combo properties").unwrap();
        wb.configure_chart(&part,"Edited Combo title".into(),ChartKind::Combo,None).unwrap();
        let colors=vec![Some(0xA10203),Some(0xB20405),Some(0xC30607),Some(0xD40809)];
        wb.set_chart_colors(&part,colors.clone()).unwrap();
        let saved=wb.save(FileKind::Xlsx).unwrap();
        let xml=Package::read(&saved).unwrap().text(&part).unwrap();
        assert_eq!(combo_reference_details(&xml),original_references);
        let parsed=supported_chart(&xml).unwrap();
        assert_eq!(parsed.title,"Edited Combo title");
        assert_eq!(parsed.kind,ChartKind::Combo);
        assert_eq!(parsed.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Profit","Cost","Margin"]);
        assert_eq!(parsed.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Column),Some(SeriesPlot::Line)]);
        assert_eq!(parsed.colors,colors);
        let reopened=Workbook::open(&saved,FileKind::Xlsx,"Combo property reopen").unwrap();
        assert_eq!(reopened.charts[0].chart.title,"Edited Combo title");
        assert_eq!(reopened.charts[0].chart.series.iter().map(|series|series.value_formula.as_deref()).collect::<Vec<_>>(),vec![Some("'Sheet1'!$B$2:$B$3"),Some("'Sheet1'!$C$2:$C$3"),Some("'Sheet1'!$D$2:$D$3"),Some("'Sheet1'!$E$2:$E$3")]);
        assert_eq!(reopened.charts[0].chart.colors,colors);
        wb.configure_chart_with_plots(&part,"Edited plot types".into(),ChartKind::Combo,None,Some(vec![SeriesPlot::Column,SeriesPlot::Column,SeriesPlot::Line,SeriesPlot::Line])).unwrap();
        let changed=wb.save(FileKind::Xlsx).unwrap();
        let changed_xml=Package::read(&changed).unwrap().text(&part).unwrap();
        assert_eq!(combo_reference_details(&changed_xml),original_references);
        let changed_chart=supported_chart(&changed_xml).unwrap();
        assert_eq!(changed_chart.title,"Edited plot types");
        assert_eq!(changed_chart.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Profit","Cost","Margin"]);
        assert_eq!(changed_chart.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Line)]);
        assert_eq!(changed_chart.colors,colors);
        let changed_reopened=Workbook::open(&changed,FileKind::Xlsx,"Changed plot types").unwrap();
        assert_eq!(changed_reopened.charts[0].chart.series.iter().map(|series|series.value_formula.as_deref()).collect::<Vec<_>>(),vec![Some("'Sheet1'!$B$2:$B$3"),Some("'Sheet1'!$C$2:$C$3"),Some("'Sheet1'!$D$2:$D$3"),Some("'Sheet1'!$E$2:$E$3")]);
        assert_eq!(changed_reopened.charts[0].chart.colors,colors);
    }

    #[test]
    fn foreign_chart_rejects_bad_references_atomically() {
        let (base,part)=foreign_fixture(false,false);let original="'O''Brien Data'!$A$2:$A$4";
        for replacement in ["[Book.xlsx]Sheet1!A1:A3","'Data:Other'!A1:A3","NamedCategories","'O''Brien Data'!$A$2,$A$3","'O''Brien Data'!$A$2:$B$4","'O''Brien Data'!$A$2:$A$10001","'O''Brien Data'!$A$0:$A$2","'O''Brien Data'!$XFE$1:$XFE$3","'O''Brien Data'!$A$2147483647"] {
            let mut pkg=Package::read(&base).unwrap();let xml=pkg.text(&part).unwrap().replacen(original,replacement,1);pkg.put(&part,xml,Some(CHART_CT));let bytes=pkg.write();let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"bad").unwrap();let before=wb.charts.clone();assert!(wb.refresh_chart(&part).is_err(),"{replacement}");assert_eq!(wb.charts,before,"{replacement}");
        }
        let (bytes,part)=foreign_fixture(false,true);let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"pie").unwrap();wb.model.set_user_input(0,2,2,"-1").unwrap();wb.model.evaluate();let before=wb.charts.clone();assert!(wb.refresh_chart(&part).is_err());assert_eq!(wb.charts,before);
        let mut wb=Workbook::open(&base,FileKind::Xlsx,"shared").unwrap();wb.charts.push(wb.charts[0].clone());assert!(wb.refresh_chart(&part).unwrap_err().to_string().contains("shared"));
    }

    #[test]
    fn opaque_combo_property_edits_keep_formatted_numeric_category_cache() {
        let (bytes,part)=opaque_numeric_combo_fixture();let source=Package::read(&bytes).unwrap().text(&part).unwrap();
        let raw=supported_chart(&source).unwrap();assert!(pureoffice_opc::chart::has_opaque_combo_styles(&source));assert_eq!(raw.categories,vec!["1.25","2.5","3.0","4.0","5.0"]);
        let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"formatted numeric combo").unwrap();
        let displayed=wb.charts[0].chart.clone();assert_eq!(displayed.categories,vec!["1.25","2.50","3.00","4.00","5.00"]);
        let references=combo_reference_details(&source);
        wb.configure_chart(&part,"Numeric category title".into(),ChartKind::Combo,None).unwrap();
        let colors=vec![Some(0xABCDEF),Some(0x123456),Some(0x234567),Some(0x345678)];wb.set_chart_colors(&part,colors.clone()).unwrap();
        let saved=wb.save(FileKind::Xlsx).unwrap();let edited=Package::read(&saved).unwrap().text(&part).unwrap();
        assert_eq!(supported_chart(&edited).unwrap().categories,raw.categories);
        assert_eq!(combo_reference_details(&edited),references);
        let reopened=Workbook::open(&saved,FileKind::Xlsx,"formatted numeric combo reopened").unwrap();
        assert_eq!(reopened.charts.len(),1);assert_eq!(reopened.charts[0].chart.title,"Numeric category title");
        assert_eq!(reopened.charts[0].chart.categories,displayed.categories);assert_eq!(reopened.charts[0].chart.colors,colors);
    }

    #[test]
    fn numeric_category_refresh_and_reopen_use_sheet_number_formats() {
        for (format,values) in [("0.00",["1.25","2.5"]),("yyyy-mm-dd",["45292","45293"])] {
            let (bytes,part)=numeric_category_fixture(format,"General",values);let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"numeric").unwrap();
            let locale_name=wb.model.get_locale();let locale=calc::locale::get_locale(&locale_name).unwrap();let expected=values.map(|value|calc::formatter::format::format_number(value.parse().unwrap(),format,locale).text);
            assert_eq!(wb.charts[0].chart.categories,vec![expected[0].clone(),String::new(),expected[1].clone()]);wb.refresh_chart(&part).unwrap();assert_eq!(wb.charts[0].chart.categories,vec![expected[0].clone(),expected[1].clone(),String::new()]);
            let saved=wb.save(FileKind::Xlsx).unwrap();let xml=Package::read(&saved).unwrap().text(&part).unwrap();assert!(xml.contains(&format!("<c:formatCode>{format}</c:formatCode>")));let cat=xml.split("<c:cat>").nth(1).unwrap().split("</c:cat>").next().unwrap();assert!(cat.contains("<c:numRef>")&&!cat.contains("<c:strRef>"));
            let reopened=Workbook::open(&saved,FileKind::Xlsx,"numeric reopened").unwrap();assert_eq!(reopened.charts[0].chart.categories,wb.charts[0].chart.categories);
        }
    }

    #[test]
    fn numeric_category_open_uses_stale_cache_until_explicit_refresh() {
        let (bytes,part)=numeric_category_fixture("yyyy-mm-dd","General",["45292","45293"]);let mut pkg=Package::read(&bytes).unwrap();let xml=pkg.text(&part).unwrap().replace("<c:v>45292</c:v>","<c:v>45000</c:v>").replace("<c:v>45293</c:v>","<c:v>45001</c:v>");pkg.put(&part,xml,Some(CHART_CT));let bytes=pkg.write();let source_xml=Package::read(&bytes).unwrap().text(&part).unwrap();let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"stale cache").unwrap();
        let locale_name=wb.model.get_locale();let locale=calc::locale::get_locale(&locale_name).unwrap();let stale=[45000.,45001.].map(|value|calc::formatter::format::format_number(value,"yyyy-mm-dd",locale).text);
        assert_eq!(wb.charts[0].chart.categories,vec![stale[0].clone(),String::new(),stale[1].clone()]);assert_eq!(wb.charts[0].chart.series[0].values,vec![Some(1.),None,Some(3.)]);assert_eq!(Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap().text(&part).unwrap(),source_xml);
        wb.model.set_user_input(0,3,2,"27").unwrap();wb.model.evaluate();wb.refresh_chart(&part).unwrap();let fresh=calc::formatter::format::format_number(45292.,"yyyy-mm-dd",locale).text;assert_eq!(wb.charts[0].chart.categories[0],fresh);assert_eq!(wb.charts[0].chart.series[0].values,vec![Some(10.),Some(27.),Some(30.)]);
        let saved=wb.save(FileKind::Xlsx).unwrap();let reopened=Workbook::open(&saved,FileKind::Xlsx,"refreshed cache").unwrap();assert_eq!(reopened.charts[0].chart.categories,wb.charts[0].chart.categories);assert_eq!(reopened.charts[0].chart.series[0].values,wb.charts[0].chart.series[0].values);
    }

    #[test]
    fn missing_numeric_cache_format_uses_general_not_source_cell_format() {
        let (bytes,part)=numeric_category_fixture("yyyy-mm-dd","yyyy-mm-dd",["45292","45293"]);let mut pkg=Package::read(&bytes).unwrap();let xml=pkg.text(&part).unwrap().replace("<c:formatCode>yyyy-mm-dd</c:formatCode>","");pkg.put(&part,xml,Some(CHART_CT));let bytes=pkg.write();let source_xml=Package::read(&bytes).unwrap().text(&part).unwrap();let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"general category format").unwrap();
        assert_eq!(wb.charts[0].chart.categories,vec!["45292","","45293"]);assert_ne!(wb.model.get_formatted_cell_value(0,2,1).unwrap(),wb.charts[0].chart.categories[0]);assert_eq!(Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap().text(&part).unwrap(),source_xml);
        wb.refresh_chart(&part).unwrap();assert_eq!(&wb.charts[0].chart.categories[..2], &["45292","45293"]);let reopened=Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"general reopened").unwrap();assert_eq!(reopened.charts[0].chart.categories,wb.charts[0].chart.categories);
    }

    #[test]
    fn foreign_property_edit_keeps_links_and_rebind_replaces_them() {
        let (bytes,part)=foreign_fixture(false,false);let original=Package::read(&bytes).unwrap().text(&part).unwrap();let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"properties").unwrap();
        wb.configure_chart(&part,"Imported title".into(),ChartKind::Column,None).unwrap();assert_eq!(Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap().text(&part).unwrap(),original);
        let cat=wb.charts[0].chart.series[0].category_formula.clone();let val=wb.charts[0].chart.series[0].value_formula.clone();let colors=wb.charts[0].chart.colors.clone();
        wb.configure_chart(&part,"Edited title".into(),ChartKind::Line,None).unwrap();assert_eq!(wb.charts[0].chart.title,"Edited title");assert_eq!(wb.charts[0].chart.colors,colors);assert_eq!(wb.charts[0].chart.series[0].name,"Sales");
        set_source(&mut wb,false);wb.refresh_chart(&part).unwrap();let saved=wb.save(FileKind::Xlsx).unwrap();let mut reopened=Workbook::open(&saved,FileKind::Xlsx,"props reopened").unwrap();
        assert_eq!(reopened.charts.len(),1,"{}",Package::read(&saved).unwrap().text(&part).unwrap());assert_eq!(reopened.charts[0].chart.title,"Edited title");assert_eq!(reopened.charts[0].chart.series[0].category_formula,cat);assert_eq!(reopened.charts[0].chart.series[0].value_formula,val);assert!(Package::read(&saved).unwrap().text(&part).unwrap().contains("'O''Brien Data'!$B$1"));
        reopened.model.set_user_input(0,2,1,"Jan updated").unwrap();reopened.refresh_chart(&part).unwrap();assert_eq!(reopened.charts[0].chart.categories[0],"Jan updated");
        for (row,col,value) in [(1,1,"Category"),(2,1,"A"),(3,1,"B"),(4,1,"C"),(1,2,"Sales"),(2,2,"1"),(3,2,"2"),(4,2,"3"),(1,3,"Profit"),(2,3,"4"),(3,3,"5"),(4,3,"6")] {reopened.model.set_user_input(1,row,col,value).unwrap();}
        reopened.configure_chart(&part,"Rebound".into(),ChartKind::Column,Some((1,1,4,3))).unwrap();assert!(reopened.charts[0].range.is_some());assert!(!reopened.charts[0].chart.series[0].value_formula.as_deref().unwrap_or("").contains("O''Brien Data"));
    }

    #[test]
    fn unrefreshable_foreign_references_still_allow_property_apply() {
        let (bytes,part)=foreign_fixture(false,false);let mut package=Package::read(&bytes).unwrap();let xml=package.text(&part).unwrap().replace("'O''Brien Data'!$A$2:$A$4","UnresolvedCategoryName");package.put(&part,xml,Some(CHART_CT));let bytes=package.write();let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"unrefreshable foreign properties").unwrap();let stored=wb.charts[0].chart.clone();
        assert!(wb.refresh_chart(&part).is_err());assert_eq!(wb.chart_source_snapshot(&part).unwrap(),stored);
        wb.configure_chart(&part,"Property edit succeeds".into(),ChartKind::Column,None).unwrap();assert_eq!(wb.charts[0].chart.title,"Property edit succeeds");
        let saved=wb.save(FileKind::Xlsx).unwrap();let reopened=Workbook::open(&saved,FileKind::Xlsx,"unrefreshable properties reopened").unwrap();assert_eq!(reopened.charts[0].chart.title,"Property edit succeeds");let formulas=chart_reference_formulas(&Package::read(&saved).unwrap().text(&part).unwrap());assert!(formulas.iter().all(|series|series[1]=="UnresolvedCategoryName"));assert!(formulas.iter().all(|series|series[2].contains("O''Brien Data")));
    }

    #[test]
    fn foreign_combo_edit_rejections_do_not_report_corruption_or_mutate_document() {
        let bytes=include_bytes!("../tests/fixtures/calc-resaved-four-series-combo.xlsx");
        let mut wb=Workbook::open(bytes,FileKind::Xlsx,"Foreign combo rejected edits").unwrap();
        assert_eq!(wb.charts.len(),1);
        assert!(wb.charts[0].chart.colors.iter().any(Option::is_some));
        let part=wb.charts[0].part.clone();let before=wb.charts.clone();let model_before=wb.model.to_bytes();
        let Source::Ooxml(package)=&wb.source else {panic!("expected XLSX source")};let package_before=package.write();
        let rejected=|wb:&Workbook,error:Error| {
            assert!(matches!(&error,Error::EditRejected(_)));
            assert_eq!(error.to_string(),"外来图表结构或图型修改无法安全保留原始样式 / This imported chart edit would change its series structure or plot assignment and cannot safely preserve the original styles");
            assert_eq!(wb.charts,before);
            assert_eq!(wb.model.to_bytes(),model_before);
            let Source::Ooxml(package)=&wb.source else {panic!("expected XLSX source")};assert_eq!(package.write(),package_before);
        };
        let mut plots=before[0].chart.series.iter().map(|series|series.plot.unwrap()).collect::<Vec<_>>();plots[0]=SeriesPlot::Line;
        let error=wb.configure_chart_with_plots(&part,"Rejected plot".into(),ChartKind::Combo,None,Some(plots)).unwrap_err();rejected(&wb,error);
        let error=wb.configure_chart(&part,"Rejected kind".into(),ChartKind::Line,None).unwrap_err();rejected(&wb,error);
        let error=wb.configure_chart_with_plots(&part,"Rejected range".into(),ChartKind::Combo,Some((1,1,6,5)),None).unwrap_err();rejected(&wb,error);
        let error=wb.set_chart_colors(&part,vec![]).unwrap_err();rejected(&wb,error);
    }

    #[test]
    fn combo_conversion_with_uncached_series_name_reference_is_rejected_atomically() {
        let (bytes,part)=foreign_fixture(false,false);let mut package=Package::read(&bytes).unwrap();let xml=without_series_name_cache(&package.text(&part).unwrap());
        let series=xml.split("<c:ser>").nth(1).unwrap().split("</c:ser>").next().unwrap();let tx=series.split("<c:tx>").nth(1).unwrap().split("</c:tx>").next().unwrap();assert!(tx.contains("<c:strRef>"));assert!(!tx.contains("<c:strCache>"));assert!(series.contains("<c:cat><c:strRef>"));assert!(series.contains("<c:strCache>"));assert!(series.contains("<c:numCache>"));
        package.put(&part,xml.clone(),Some(CHART_CT));let source=package.write();let source_package=Package::read(&source).unwrap();let source_chart=source_package.get(&part).unwrap().to_vec();let drawing=source_package.parts.iter().find(|(name,_)|name.starts_with("xl/drawings/drawing")&&name.ends_with(".xml")&&source_package.rels(name).iter().any(|rel|rel.target==part)).map(|(name,_)|name.clone()).unwrap();let source_anchor=source_package.get(&drawing).unwrap().to_vec();let source_rels=source_package.rels(&drawing);
        assert_eq!(supported_chart(&xml).unwrap().kind,ChartKind::Column);let mut wb=Workbook::open(&source,FileKind::Xlsx,"missing name cache source").unwrap();assert_eq!(wb.charts.len(),1);assert_eq!(wb.charts[0].chart.kind,ChartKind::Column);let before=wb.charts[0].clone();
        let error=wb.configure_chart(&part,"Converted to Combo".into(),ChartKind::Combo,None).unwrap_err();assert!(matches!(&error,Error::EditRejected(_)));assert!(!error.to_string().contains("damaged"));assert_eq!(wb.charts[0],before);
        let error=wb.configure_chart_with_plots(&part,"Converted with plots".into(),ChartKind::Combo,None,Some(vec![SeriesPlot::Column,SeriesPlot::Line])).unwrap_err();assert!(matches!(&error,Error::EditRejected(_)));assert!(!error.to_string().contains("damaged"));assert_eq!(wb.charts[0],before);
        let first=wb.save(FileKind::Xlsx).unwrap();let first_package=Package::read(&first).unwrap();assert_eq!(first_package.get(&part),Some(source_chart.as_slice()));assert_eq!(first_package.get(&drawing),Some(source_anchor.as_slice()));assert_eq!(first_package.rels(&drawing),source_rels);
        let reopened=Workbook::open(&first,FileKind::Xlsx,"uncached name reference after rejected Combo edit").unwrap();assert_eq!(reopened.charts.len(),1);assert_eq!(reopened.charts[0].chart,before.chart);let second=reopened.save(FileKind::Xlsx).unwrap();let second_package=Package::read(&second).unwrap();assert_eq!(second_package.get(&part),Some(source_chart.as_slice()));assert_eq!(second_package.get(&drawing),Some(source_anchor.as_slice()));assert_eq!(second_package.rels(&drawing),source_rels);assert!(supported_chart(&second_package.text(&part).unwrap()).is_some_and(|chart|chart.kind==ChartKind::Column));
    }

    #[test]
    fn imported_palette_setter_keeps_links_through_refresh_and_reopen() {
        let (bytes,part)=numeric_category_fixture("0.00","General",["1.25","2.5"]);let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"palette API").unwrap();
        wb.configure_chart(&part,"Palette title".into(),ChartKind::Line,None).unwrap();let before=wb.charts[0].clone();assert!(wb.set_chart_colors(&part,vec![Some(0x1_000000)]).is_err());assert_eq!(wb.charts[0],before);
        let colors=vec![Some(0x123456),Some(0xABCDEF)];wb.set_chart_colors(&part,colors.clone()).unwrap();wb.model.set_user_input(0,1,2,"Net Sales").unwrap();wb.model.set_user_input(0,2,1,"7.5").unwrap();wb.model.set_user_input(0,2,2,"12").unwrap();wb.model.evaluate();
        wb.refresh_chart(&part).unwrap();assert_eq!(wb.charts[0].chart.title,"Palette title");assert_eq!(wb.charts[0].chart.colors,colors);assert_eq!(wb.charts[0].chart.series[0].name,"Net Sales");assert_eq!(wb.charts[0].chart.categories[0],"7.50");
        let saved=wb.save(FileKind::Xlsx).unwrap();let mut reopened=Workbook::open(&saved,FileKind::Xlsx,"palette reopened").unwrap();assert_eq!(reopened.charts[0].chart.title,"Palette title");assert_eq!(reopened.charts[0].chart.colors,colors);assert_eq!(reopened.charts[0].chart.series[0].category_formula,wb.charts[0].chart.series[0].category_formula);assert_eq!(reopened.charts[0].chart.series[0].value_formula,wb.charts[0].chart.series[0].value_formula);
        let xml=Package::read(&saved).unwrap().text(&part).unwrap();let root=parse(&xml).unwrap();let series=root.find("lineChart").unwrap().child("ser").unwrap();assert_eq!(series.child("tx").and_then(|n|n.find("f")).map(Node::texts).as_deref(),Some("'O''Brien Data'!$B$1"));let category=series.child("cat").unwrap();assert!(category.find("numRef").is_some());assert_eq!(category.find("formatCode").map(Node::texts).as_deref(),Some("0.00"));
        reopened.model.set_user_input(0,1,2,"Renamed Again").unwrap();reopened.model.evaluate();reopened.refresh_chart(&part).unwrap();assert_eq!(reopened.charts[0].chart.title,"Palette title");assert_eq!(reopened.charts[0].chart.series[0].name,"Renamed Again");assert_eq!(reopened.charts[0].chart.categories[0],"7.50");assert_eq!(reopened.charts[0].chart.colors,colors);
    }

    fn chart_reference_formulas(xml:&str)->Vec<[String;3]> {
        let root=parse(xml).unwrap();let plot=root.find("plotArea").unwrap();let kind=plot.children.iter().find(|node|node.name.ends_with("Chart")).unwrap();
        kind.children.iter().filter(|node|node.name=="ser").map(|series|["tx","cat","val"].map(|slot|series.child(slot).and_then(|node|node.find("f")).map(Node::texts).unwrap_or_default())).collect()
    }

    fn mask_chart_formula_elements(xml:&str)->String {
        fn walk(node:&Node,spans:&mut Vec<(usize,usize)>) {if node.name=="f" {spans.push(node.span);}else{for child in &node.children {walk(child,spans);}}}
        let root=parse(xml).unwrap();let mut spans=vec![];walk(&root,&mut spans);spans.sort_by_key(|span|std::cmp::Reverse(span.0));let mut masked=xml.to_string();for (start,end) in spans {masked.replace_range(start..end,"<FORMULA/>");}masked
    }

    #[test]
    fn source_sheet_rename_rewrites_tx_cat_val_without_changing_other_chart_xml() {
        let (bytes,part)=numeric_category_fixture("0.00","General",["1.25","2.5"]);let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"source rename").unwrap();let kind=wb.charts[0].chart.kind;
        wb.configure_chart(&part,"Renamed sales chart".into(),kind,None).unwrap();let colors=vec![Some(0x123456),Some(0x654321)];wb.set_chart_colors(&part,colors.clone()).unwrap();let original=Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap().text(&part).unwrap();
        wb.model.set_user_input(0,1,2,"Net Sales").unwrap();wb.model.set_user_input(0,2,1,"7.5").unwrap();wb.model.set_user_input(0,2,2,"17").unwrap();wb.model.evaluate();wb.rename_sheet(0,"New O'Brien, Data").unwrap();
        assert_eq!(wb.charts[0].chart.title,"Renamed sales chart");assert_eq!(wb.charts[0].chart.colors,colors);
        let saved=wb.save(FileKind::Xlsx).unwrap();let xml=Package::read(&saved).unwrap().text(&part).unwrap();assert_eq!(mask_chart_formula_elements(&original),mask_chart_formula_elements(&xml));
        let prefix="'New O''Brien, Data'!";assert_eq!(chart_reference_formulas(&xml),vec![
            [format!("{prefix}$B$1"),format!("{prefix}$A$2:$A$4"),format!("{prefix}$B$2:$B$4")],
            [format!("{prefix}$C$1"),format!("{prefix}$A$2:$A$4"),format!("{prefix}$C$2:$C$4")],
        ]);
        let root=parse(&xml).unwrap();let category=root.find("barChart").unwrap().child("ser").unwrap().child("cat").unwrap();assert!(category.find("numRef").is_some());assert_eq!(category.find("formatCode").map(Node::texts).as_deref(),Some("0.00"));
        let mut reopened=Workbook::open(&saved,FileKind::Xlsx,"renamed source reopened").unwrap();assert_eq!(reopened.charts[0].chart.title,"Renamed sales chart");assert_eq!(reopened.charts[0].chart.colors,colors);assert_eq!(reopened.charts[0].chart.series[0].category_formula.as_deref(),Some("'New O''Brien, Data'!$A$2:$A$4"));assert_eq!(reopened.charts[0].chart.series[0].value_formula.as_deref(),Some("'New O''Brien, Data'!$B$2:$B$4"));
        reopened.refresh_chart(&part).unwrap();assert_eq!(reopened.charts[0].chart.title,"Renamed sales chart");assert_eq!(reopened.charts[0].chart.colors,colors);assert_eq!(reopened.charts[0].chart.series[0].name,"Net Sales");assert_eq!(reopened.charts[0].chart.categories[0],"7.50");assert_eq!(reopened.charts[0].chart.series[0].values[0],Some(17.));
    }

    #[test]
    fn invalid_sheet_rename_keeps_imported_chart_state_atomic() {
        let (bytes,part)=numeric_category_fixture("0.00","General",["1.25","2.5"]);let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"invalid rename").unwrap();
        let names=wb.sheet_names();let charts=wb.charts.clone();let model=wb.model.to_bytes();let xml=Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap().text(&part).unwrap();let too_long="X".repeat(32);
        for invalid in ["","Display","Bad/Name",too_long.as_str()] {
            assert!(wb.rename_sheet(0,invalid).is_err(),"{invalid:?}");assert_eq!(wb.sheet_names(),names);assert_eq!(wb.charts,charts);assert_eq!(wb.model.to_bytes(),model);
            assert_eq!(Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap().text(&part).unwrap(),xml);
        }
    }

    #[test]
    fn display_sheet_rename_keeps_imported_chart_owner_and_source_binding() {
        let (bytes,part)=foreign_fixture(false,false);let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"display rename").unwrap();assert_eq!(wb.charts[0].sheet,"Display");let original=Package::read(&bytes).unwrap().text(&part).unwrap();
        wb.rename_sheet(1,"Visible, Display").unwrap();assert_eq!(wb.charts[0].sheet,"Visible, Display");let saved=wb.save(FileKind::Xlsx).unwrap();assert_eq!(Package::read(&saved).unwrap().text(&part).unwrap(),original);
        let mut reopened=Workbook::open(&saved,FileKind::Xlsx,"display reopened").unwrap();assert_eq!(reopened.charts[0].sheet,"Visible, Display");reopened.model.set_user_input(0,3,2,"27").unwrap();reopened.model.evaluate();reopened.refresh_chart(&part).unwrap();assert_eq!(reopened.charts[0].chart.series[0].values,vec![Some(10.),Some(27.),Some(30.)]);
    }

    fn assert_chart_xml_namespaces_bound(xml:&str) {
        use quick_xml::{NsReader,events::Event,name::ResolveResult};
        let mut reader=NsReader::from_str(xml);
        loop {let (namespace,event)=reader.read_resolved_event().unwrap();match event {Event::Start(_) | Event::Empty(_)=>assert!(!matches!(namespace,ResolveResult::Unknown(_))),Event::Eof=>break,_=>()}}
    }

    #[test]
    fn property_edit_preserves_scoped_reference_namespaces_and_numeric_categories() {
        let (bytes,part)=numeric_category_fixture("0.00","General",["1.25","2.5"]);let mut pkg=Package::read(&bytes).unwrap();let xml=pkg.text(&part).unwrap();let xml=xml.replace(&format!("xmlns:c=\"{C}\""),&format!("xmlns:z=\"{C}\"")).replace("<c:","<z:").replace("</c:","</z:");
        let mut out=String::new();let mut rest=xml.as_str();while let Some(start)=rest.find("<z:ser>"){out.push_str(&rest[..start]);let end=start+rest[start..].find("</z:ser>").unwrap()+"</z:ser>".len();let series=rest[start..end].replacen("<z:ser>",&format!("<z:ser xmlns:q=\"{C}\">"),1).replace("<z:tx>","<q:tx>").replace("</z:tx>","</q:tx>").replace("<z:cat>","<q:cat>").replace("</z:cat>","</q:cat>").replace("<z:val>","<q:val>").replace("</z:val>","</q:val>");out.push_str(&series);rest=&rest[end..];}out.push_str(rest);pkg.put(&part,out,Some(CHART_CT));
        let mut wb=Workbook::open(&pkg.write(),FileKind::Xlsx,"scoped chart namespaces").unwrap();let name_formula=wb.charts[0].chart.series[0].name.clone();let category_formula=wb.charts[0].chart.series[0].category_formula.clone();let value_formula=wb.charts[0].chart.series[0].value_formula.clone();
        wb.configure_chart(&part,"Scoped title".into(),ChartKind::Line,None).unwrap();let edited=wb.save(FileKind::Xlsx).unwrap();let edited_xml=Package::read(&edited).unwrap().text(&part).unwrap();assert_chart_xml_namespaces_bound(&edited_xml);assert!(edited_xml.contains("xmlns:q="));
        wb.model.set_user_input(0,3,1,"7.5").unwrap();wb.model.set_user_input(0,3,2,"27").unwrap();wb.model.evaluate();wb.refresh_chart(&part).unwrap();let saved=wb.save(FileKind::Xlsx).unwrap();let xml=Package::read(&saved).unwrap().text(&part).unwrap();assert_chart_xml_namespaces_bound(&xml);let root=parse(&xml).unwrap();let series=root.find("lineChart").unwrap().child("ser").unwrap();let category=series.child("cat").unwrap();assert!(category.find("numRef").is_some());assert!(category.find("strRef").is_none());assert_eq!(category.find("formatCode").map(Node::texts).as_deref(),Some("0.00"));
        let reopened=Workbook::open(&saved,FileKind::Xlsx,"scoped references reopened").unwrap();assert_eq!(reopened.charts[0].chart.title,"Scoped title");assert_eq!(reopened.charts[0].chart.kind,ChartKind::Line);assert_eq!(reopened.charts[0].chart.series[0].name,name_formula);assert_eq!(reopened.charts[0].chart.series[0].category_formula,category_formula);assert_eq!(reopened.charts[0].chart.series[0].value_formula,value_formula);assert_eq!(reopened.charts[0].chart.series[0].values,vec![Some(10.),Some(27.),Some(30.)]);
    }

    #[test]
    fn foreign_refresh_rejects_deleted_sheet_bad_series_and_inconsistent_categories() {
        let (base,part)=foreign_fixture(false,false);
        let mut deleted=Workbook::open(&base,FileKind::Xlsx,"deleted").unwrap();deleted.model.delete_sheet(0).unwrap();let before=deleted.charts.clone();assert!(deleted.refresh_chart(&part).is_err());assert_eq!(deleted.charts,before);
        for bad in ["'O''Brien Data'!$A$3:$A$5","'O''Brien Data'!$A$2:$A$4"] {
            let mut pkg=Package::read(&base).unwrap();let mut xml=pkg.text(&part).unwrap();
            if bad.contains("A$2:$A$4") {let old="'O''Brien Data'!$B$2:$B$4";xml=xml.replacen(old,"'O''Brien Data'!$B$2:$B$3",1);}
            else {xml=xml.replacen("'O''Brien Data'!$A$2:$A$4",bad,1);}
            pkg.put(&part,xml,Some(CHART_CT));let mut wb=Workbook::open(&pkg.write(),FileKind::Xlsx,"invalid range").unwrap();let before=wb.charts.clone();assert!(wb.refresh_chart(&part).is_err());assert_eq!(wb.charts,before);
        }
        let mut pkg=Package::read(&base).unwrap();let mut xml=pkg.text(&part).unwrap();let start=xml.find("<c:ser>").unwrap();let end=start+xml[start..].find("</c:ser>").unwrap()+"</c:ser>".len();let third=xml[start..end].replace("$B$2:$B$4","$B$2:$B$3");let at=xml.find("</c:barChart>").unwrap();xml.insert_str(at,&third);pkg.put(&part,xml,Some(CHART_CT));let mut wb=Workbook::open(&pkg.write(),FileKind::Xlsx,"extra series").unwrap();let before=wb.charts.clone();assert!(wb.refresh_chart(&part).is_err());assert_eq!(wb.charts,before);
    }

    #[test]
    fn cache_insertions_and_local_namespace_declarations_survive_refresh() {
        let (base,part)=foreign_fixture(false,false);let mut pkg=Package::read(&base).unwrap();let mut xml=pkg.text(&part).unwrap();
        let start=xml.find("<c:numCache>").unwrap();let close=xml[start..].find("</c:numCache>").unwrap()+start+"</c:numCache>".len();let fragment=xml[start..close].replace("<c:numCache>","<x:numCache xmlns:x=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"\n keep=\"local\" marker='a>b'>").replace("</c:numCache>","</x:numCache>");xml.replace_range(start..close,&fragment);pkg.put(&part,xml,Some(CHART_CT));let mut wb=Workbook::open(&pkg.write(),FileKind::Xlsx,"alias").unwrap();wb.refresh_chart(&part).unwrap();let saved=wb.save(FileKind::Xlsx).unwrap();let output=Package::read(&saved).unwrap().text(&part).unwrap();assert!(output.contains("xmlns:x=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"\n keep=\"local\" marker='a>b'"));assert!(output.contains("<x:ptCount"));
        let mut pkg=Package::read(&base).unwrap();let mut xml=pkg.text(&part).unwrap();let root=parse(&xml).unwrap();let mut spans=vec![];fn walk(n:&Node,o:&mut Vec<(usize,usize)>){if matches!(n.name.as_str(),"strCache"|"numCache"){o.push(n.span);}else{for c in &n.children{walk(c,o);}}}walk(&root,&mut spans);spans.sort_by_key(|s|std::cmp::Reverse(s.0));for (a,b) in spans{xml.replace_range(a..b,"");}pkg.put(&part,xml,Some(CHART_CT));let mut wb=Workbook::open(&pkg.write(),FileKind::Xlsx,"absent caches").unwrap();wb.refresh_chart(&part).unwrap();let saved=wb.save(FileKind::Xlsx).unwrap();assert!(Package::read(&saved).unwrap().text(&part).unwrap().contains("<c:numCache>"));
    }

    #[test]
    fn quoted_comma_sheet_and_source_value_gaps_are_supported() {
        let (bytes,part)=foreign_fixture(false,false);let mut wb=Workbook::open(&bytes,FileKind::Xlsx,"quoted").unwrap();wb.rename_sheet(0,"O'Brien, Data").unwrap();let saved=wb.save(FileKind::Xlsx).unwrap();let mut pkg=Package::read(&saved).unwrap();let xml=pkg.text(&part).unwrap();let lowered=xml.replace("O&apos;&apos;Brien, Data","o&apos;&apos;brien, data").replace("O''Brien, Data","o''brien, data");assert_ne!(xml,lowered);pkg.put(&part,lowered,Some(CHART_CT));let mut wb=Workbook::open(&pkg.write(),FileKind::Xlsx,"quoted").unwrap();
        wb.model.set_user_input(0,2,2,"text gap").unwrap();wb.model.set_user_input(0,3,2,"=1/0").unwrap();wb.model.evaluate();wb.refresh_chart(&part).unwrap();assert_eq!(wb.charts[0].chart.series[0].values,vec![None,None,Some(30.)]);
    }

    fn opaque_anchor() -> String {
        format!(r#"<xdr:oneCellAnchor xmlns:xdr="{XDR}" customAnchor="opaque"><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>0</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="9525" cy="9525"/><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="900" name="Opaque"/></xdr:nvSpPr></xdr:sp><xdr:clientData/></xdr:oneCellAnchor>"#)
    }

    fn special_anchor(rel: &str, geometry: ChartAnchor) -> String {
        let (tag, position) = match geometry {
            ChartAnchor::TwoCell { from, to } => ("twoCellAnchor", format!("{}{}", marker_xml("from", from), marker_xml("to", to))),
            ChartAnchor::OneCell { from, width, height } => ("oneCellAnchor", format!("{}<xdr:ext cx=\"{width}\" cy=\"{height}\"/>", marker_xml("from", from))),
            ChartAnchor::Absolute { x, y, width, height } => ("absoluteAnchor", format!("<xdr:pos x=\"{x}\" y=\"{y}\"/><xdr:ext cx=\"{width}\" cy=\"{height}\"/>")),
        };
        format!(r#"<xdr:{tag} xmlns:xdr="{XDR}" xmlns:a="{A}" xmlns:c="{C}" xmlns:r="{R}" customAnchor="preserved" {}>{position}<xdr:graphicFrame macro="" customFrame="preserved"><xdr:nvGraphicFramePr><xdr:cNvPr id="42" name="Native" descr="preserved"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="{C}"><c:chart r:id="{rel}"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/><xdr:extLst><xdr:ext uri="opaque"/></xdr:extLst></xdr:{tag}>"#, if tag == "twoCellAnchor" { "editAs=\"oneCell\"" } else { "" })
    }

    #[test]
    fn chart_new_reopen_edit_delete_keeps_other_drawing_anchors() {
        let mut w = Workbook::new("charts");
        w.model.set_user_input(0, 1, 1, "2").unwrap();
        let part = w.add_chart(0, sample(), Some((1, 1, 2, 2))).unwrap();
        assert_eq!(w.add_chart(99, sample(), None), None);
        let bytes = w.save(FileKind::Xlsx).unwrap();
        let mut p = Package::read(&bytes).unwrap();
        let main = p.main_part().unwrap();
        let sheet = crate::preserve::sheet_parts(&p, &main)[0].1.clone();
        let draw = drawing(&p, &sheet).unwrap();
        assert_eq!(p.content_type(&part), Some(CHART_CT));
        let other = format!(r#"<xdr:oneCellAnchor xmlns:xdr="{XDR}"><xdr:from><xdr:col>0</xdr:col><xdr:row>0</xdr:row></xdr:from><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="99" name="other"/><xdr:cNvSpPr/></xdr:nvSpPr></xdr:sp><xdr:clientData/></xdr:oneCellAnchor>"#);
        p.put(&draw, append(&p.text(&draw).unwrap(), &other), None);
        let unsupported = "xl/charts/chart99.xml";
        p.put(unsupported, sample().to_xml().replace("barChart", "bubbleChart"), Some(CHART_CT));
        let mut rels = p.rels(&draw);
        let original_id = rels.iter().find(|r| r.target == part).unwrap().id.clone();
        let unknown_id = next_rel_id(&rels);
        rels.push(Rel { id: unknown_id.clone(), kind: format!("{REL}/chart"), target: unsupported.into(), external: false });
        p.set_rels(&draw, &rels);
        p.put(&draw, append(&p.text(&draw).unwrap(), &anchor(100, &unknown_id, ChartAnchor::OneCell {
            from: ChartMarker { row: 0, col: 0, row_off: 0, col_off: 0 },
            width: 480 * 9525,
            height: 280 * 9525,
        })), None);
        let mut r = Workbook::open(&p.write(), FileKind::Xlsx, "charts").unwrap();
        assert_eq!(r.charts.len(), 1);
        assert_eq!(r.charts[0].part, part);
        assert_eq!(r.charts[0].range, Some((1, 1, 2, 2)));
        r.charts[0].chart.title = "Updated".into();
        let updated = Package::read(&r.save(FileKind::Xlsx).unwrap()).unwrap();
        assert!(updated.text(&draw).unwrap().contains("name=\"other\""));
        assert_eq!(updated.text(unsupported), p.text(unsupported));
        assert_eq!(updated.rels(&draw).len(), rels.len());
        let mut r = Workbook::open(&updated.write(), FileKind::Xlsx, "charts").unwrap();
        assert_eq!(r.charts[0].chart.title, "Updated");
        assert!(r.remove_chart(&part));
        let deleted = Package::read(&r.save(FileKind::Xlsx).unwrap()).unwrap();
        let xml = deleted.text(&draw).unwrap();
        assert!(xml.contains("name=\"other\"") && xml.contains(&format!("r:id=\"{unknown_id}\"")));
        assert!(!xml.contains(&format!("r:id=\"{original_id}\"")));
        assert!(!deleted.has(&part));
        assert_eq!(deleted.text(unsupported), p.text(unsupported));
        assert_eq!(deleted.rels(&draw).iter().filter(|r| r.short_kind() == "chart").count(), 1);
        assert!(Workbook::open(&deleted.write(), FileKind::Xlsx, "charts").unwrap().charts.is_empty());
    }

    #[test]
    fn chart_part_names_are_stable_and_free_against_source() {
        let mut w = Workbook::new("charts");
        let first = w.add_chart(0, sample(), None).unwrap();
        let second = w.add_chart(0, sample(), None).unwrap();
        assert_ne!(first, second);
        let mut r = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "charts").unwrap();
        assert!(r.remove_chart(&first));
        let third = r.add_chart(0, sample(), None).unwrap();
        assert_ne!(third, first);
        assert_ne!(third, second);
        let reopened = Workbook::open(&r.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "charts").unwrap();
        assert_eq!(reopened.charts.len(), 2);
        assert!(reopened.charts.iter().any(|c| c.part == third));
    }

    #[test]
    fn chart_mixed_unsupported_type_stays_raw() {
        let mut w = Workbook::new("mixed");
        let part = w.add_chart(0, sample(), None).unwrap();
        let mut pkg = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let mixed = pkg.text(&part).unwrap().replace("</c:plotArea>", "<c:doughnutChart/></c:plotArea>");
        pkg.put(&part, mixed.clone(), None);
        let opened = Workbook::open(&pkg.write(), FileKind::Xlsx, "mixed").unwrap();
        assert!(opened.charts.is_empty());
        let saved = Package::read(&opened.save(FileKind::Xlsx).unwrap()).unwrap();
        assert_eq!(saved.text(&part).as_deref(), Some(mixed.as_str()));
    }

    #[test]
    fn chart_apply_rejects_invalid_combo_without_mutating_package() {
        let mut wb=Workbook::new("invalid apply");
        wb.fill(0,&[
            vec!["Month".into(),"Sales".into(),"Profit".into()],
            vec!["Jan".into(),"10".into(),"2".into()],
            vec!["Feb".into(),"20".into(),"4".into()],
        ]).unwrap();
        let chart=wb.chart_from_range(0,(1,1,3,3),ChartKind::Combo).unwrap();
        let part=wb.add_chart(0,chart,Some((1,1,3,3))).unwrap();
        let mut pkg=Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap();
        let main=pkg.main_part().unwrap();
        let sheet=crate::preserve::sheet_parts(&pkg,&main)[0].1.clone();
        let draw=drawing(&pkg,&sheet).unwrap();
        let chart_before=pkg.text(&part).unwrap();
        let drawing_before=pkg.text(&draw).unwrap();
        let rels_before=pkg.rels(&draw).iter().map(|rel|(rel.id.clone(),rel.kind.clone(),rel.target.clone(),rel.external)).collect::<Vec<_>>();
        wb.charts[0].chart.series[0].plot=None;
        assert!(apply(&mut pkg,&wb).is_err());
        assert_eq!(pkg.text(&part).as_deref(),Some(chart_before.as_str()));
        assert_eq!(pkg.text(&draw).as_deref(),Some(drawing_before.as_str()));
        assert_eq!(pkg.rels(&draw).iter().map(|rel|(rel.id.clone(),rel.kind.clone(),rel.target.clone(),rel.external)).collect::<Vec<_>>(),rels_before);
    }

    #[test]
    fn combo_two_roundtrips_stay_stable_and_unknown_chart_parts_stay_byte_exact() {
        let mut wb=Workbook::new("combo roundtrip");
        wb.fill(0,&[
            vec!["Month".into(),"Sales".into(),"Profit".into(),"Cost".into()],
            vec!["Jan".into(),"10".into(),"2".into(),"3".into()],
            vec!["Feb".into(),"20".into(),"4".into(),"6".into()],
        ]).unwrap();
        let mut chart=wb.chart_from_range(0,(1,1,3,4),ChartKind::Combo).unwrap();
        for (series,plot) in chart.series.iter_mut().zip([SeriesPlot::Column,SeriesPlot::Line,SeriesPlot::Column]) {series.plot=Some(plot);}
        chart.colors=vec![Some(0x123456),Some(0x654321),Some(0xABCDEF)];
        let part=wb.add_chart(0,chart,None).unwrap();
        let first=wb.save(FileKind::Xlsx).unwrap();
        let first_pkg=Package::read(&first).unwrap();
        let first_chart=first_pkg.text(&part).unwrap();
        let opened=Workbook::open(&first,FileKind::Xlsx,"Combo first roundtrip").unwrap();
        let second=opened.save(FileKind::Xlsx).unwrap();
        let second_pkg=Package::read(&second).unwrap();
        assert_eq!(second_pkg.text(&part).as_deref(),Some(first_chart.as_str()));
        let reopened=Workbook::open(&second,FileKind::Xlsx,"Combo second roundtrip").unwrap();
        let third=reopened.save(FileKind::Xlsx).unwrap();
        let third_pkg=Package::read(&third).unwrap();
        assert_eq!(third_pkg.text(&part).as_deref(),Some(first_chart.as_str()));

        let unknown="xl/charts/chart99.xml";
        let raw=first_chart.replace("barChart","bubbleChart");
        let mut pkg=Package::read(&first).unwrap();
        pkg.put(unknown,raw.as_bytes().to_vec(),Some(CHART_CT));
        let main=pkg.main_part().unwrap();
        let sheet=crate::preserve::sheet_parts(&pkg,&main)[0].1.clone();
        let draw=drawing(&pkg,&sheet).unwrap();
        let mut rels=pkg.rels(&draw);let unknown_id=next_rel_id(&rels);
        rels.push(Rel{id:unknown_id.clone(),kind:format!("{REL}/chart"),target:unknown.into(),external:false});pkg.set_rels(&draw,&rels);
        let unknown_anchor=anchor(999,&unknown_id,ChartAnchor::OneCell{from:ChartMarker{row:0,col:0,row_off:0,col_off:0},width:480*9525,height:280*9525});
        pkg.put(&draw,append(&pkg.text(&draw).unwrap(),&unknown_anchor),None);
        let unknown_bytes=pkg.get(unknown).unwrap().to_vec();
        let first_drawing=pkg.text(&draw).unwrap();
        let opened=Workbook::open(&pkg.write(),FileKind::Xlsx,"unknown Combo group").unwrap();
        assert_eq!(opened.charts.len(),1);
        let saved=opened.save(FileKind::Xlsx).unwrap();
        let saved_pkg=Package::read(&saved).unwrap();
        assert_eq!(saved_pkg.get(unknown).unwrap(),unknown_bytes);
        assert_eq!(saved_pkg.text(&draw).as_deref(),Some(first_drawing.as_str()));
        assert_eq!(saved_pkg.rels(&draw).iter().find(|rel|rel.id==unknown_id).map(|rel|rel.target.as_str()),Some(unknown));
        let reopened=Workbook::open(&saved,FileKind::Xlsx,"unknown Combo second roundtrip").unwrap();
        let saved_again=Package::read(&reopened.save(FileKind::Xlsx).unwrap()).unwrap();
        assert_eq!(saved_again.get(unknown).unwrap(),unknown_bytes.as_slice());
        assert_eq!(saved_again.text(&draw).as_deref(),Some(first_drawing.as_str()));
        assert_eq!(saved_again.rels(&draw).iter().find(|rel|rel.id==unknown_id).map(|rel|rel.target.as_str()),Some(unknown));
        assert!(saved_again.text(&draw).unwrap().contains(&unknown_anchor));
    }

    #[test]
    fn multi_paragraph_combo_text_stays_uneditable_and_package_parts_roundtrip_raw() {
        let mut workbook=Workbook::new("multi paragraph Combo");
        workbook.fill(0,&[vec!["Month".into(),"Sales".into(),"Profit".into()],vec!["Jan".into(),"10".into(),"2".into()],vec!["Feb".into(),"20".into(),"4".into()]]).unwrap();
        let chart=workbook.chart_from_range(0,(1,1,3,3),ChartKind::Combo).unwrap();let part=workbook.add_chart(0,chart,None).unwrap();
        let original=Package::read(&workbook.save(FileKind::Xlsx).unwrap()).unwrap();let source_xml=original.text(&part).unwrap();
        let main=original.main_part().unwrap();let sheet=crate::preserve::sheet_parts(&original,&main)[0].1.clone();let draw=drawing(&original,&sheet).unwrap();let rel_part=pureoffice_opc::rels_name(&draw);
        for title in [true,false] {
            for paragraphs in [&["first","second"][..],&["first",""][..],&["first","","second"][..]] {
                let xml=multi_paragraph_combo_xml(&source_xml,title,paragraphs);assert!(supported_chart(&xml).is_none());
                let mut package=original.clone();package.put(&part,xml.as_bytes().to_vec(),Some(CHART_CT));
                let chart_bytes=package.get(&part).unwrap().to_vec();let draw_bytes=package.get(&draw).unwrap().to_vec();let rel_bytes=package.get(&rel_part).unwrap().to_vec();
                let opened=Workbook::open(&package.write(),FileKind::Xlsx,"unsupported rich Combo").unwrap();assert!(opened.charts.iter().all(|chart|chart.part!=part));
                let first=Package::read(&opened.save(FileKind::Xlsx).unwrap()).unwrap();
                assert_eq!(first.get(&part),Some(chart_bytes.as_slice()));assert_eq!(first.get(&draw),Some(draw_bytes.as_slice()));assert_eq!(first.get(&rel_part),Some(rel_bytes.as_slice()));
                let reopened=Workbook::open(&first.write(),FileKind::Xlsx,"unsupported rich Combo first save").unwrap();assert!(reopened.charts.iter().all(|chart|chart.part!=part));
                let second=Package::read(&reopened.save(FileKind::Xlsx).unwrap()).unwrap();
                assert_eq!(second.get(&part),Some(chart_bytes.as_slice()));assert_eq!(second.get(&draw),Some(draw_bytes.as_slice()));assert_eq!(second.get(&rel_part),Some(rel_bytes.as_slice()));
            }
        }
    }

    #[test]
    fn new_charts_have_bounded_native_one_cell_anchors() {
        let mut workbook = Workbook::new("anchors");
        let ranged = workbook.add_chart(0, sample(), Some((1, 2, 5, 3))).unwrap();
        assert_eq!(workbook.charts[0].part, ranged);
        assert_eq!(workbook.charts[0].anchor, Some(ChartAnchor::OneCell {
            from: ChartMarker { row: 5, col: 1, row_off: 0, col_off: 0 },
            width: 480 * 9525,
            height: 280 * 9525,
        }));
        workbook.add_chart(0, sample(), None).unwrap();
        assert_eq!(workbook.charts[1].anchor, Some(ChartAnchor::OneCell {
            from: ChartMarker { row: 0, col: 0, row_off: 0, col_off: 0 },
            width: 480 * 9525,
            height: 280 * 9525,
        }));
        workbook.add_chart(0, sample(), Some((1, MAX_COLUMNS as i32, MAX_ROWS as i32, MAX_COLUMNS as i32))).unwrap();
        assert_eq!(workbook.charts[2].anchor, Some(ChartAnchor::OneCell {
            from: ChartMarker { row: MAX_ROWS - 1, col: MAX_COLUMNS - 1, row_off: 0, col_off: 0 },
            width: 480 * 9525,
            height: 280 * 9525,
        }));
    }

    #[test]
    fn chart_colors_roundtrip_as_native_package_xml_for_every_kind() {
        for kind in [ChartKind::Column, ChartKind::Bar, ChartKind::Line, ChartKind::Pie] {
            let pie = kind == ChartKind::Pie;
            let series = if pie {
                vec![Series { name: "Slices".into(), values: vec![Some(1.), Some(2.), Some(3.), Some(4.)], category_formula: None, value_formula: None, plot: None, x: None }]
            } else {
                vec![
                    Series { name: "Default".into(), values: vec![Some(1.), Some(2.), Some(3.), Some(4.)], category_formula: None, value_formula: None, plot: None, x: None },
                    Series { name: "Colored".into(), values: vec![Some(4.), Some(3.), Some(2.), Some(1.)], category_formula: None, value_formula: None, plot: None, x: None },
                ]
            };
            let colors = if pie { vec![None, Some(0x123456), None, Some(0xABCDEF)] } else { vec![None, Some(0x123456)] };
            let chart = Chart { title: "Native colors".into(), kind, categories: vec!["A".into(), "B".into(), "C".into(), "D".into()], series, colors: colors.clone() };
            let mut workbook = Workbook::new("colors");
            let part = workbook.add_chart(0, chart, None).unwrap();
            let package = Package::read(&workbook.save(FileKind::Xlsx).unwrap()).unwrap();
            let xml = package.text(&part).unwrap();
            assert!(xml.contains("123456"));
            if pie {
                assert!(xml.contains("<c:dPt><c:idx val=\"1\"/>"));
                assert!(xml.contains("<c:dPt><c:idx val=\"3\"/>"));
                assert!(!xml.contains("<c:dPt><c:idx val=\"0\"/>"));
            } else {
                assert_eq!(xml.matches("<c:spPr>").count(), 1);
            }
            let reopened = Workbook::open(&package.write(), FileKind::Xlsx, "colors").unwrap();
            assert_eq!(reopened.charts[0].chart.kind, kind);
            assert_eq!(reopened.charts[0].chart.colors, colors);
            let saved_again = Package::read(&reopened.save(FileKind::Xlsx).unwrap()).unwrap();
            assert_eq!(Chart::parse(&saved_again.text(&part).unwrap()).unwrap().colors, colors);
        }
    }

    #[test]
    fn chart_cell_origin_uses_sparse_custom_and_hidden_dimensions() {
        let mut workbook = Workbook::new("sizes");
        workbook.model.set_columns_width(0, 2, 2, 180.).unwrap();
        workbook.model.set_columns_hidden(0, 3, 4, true).unwrap();
        workbook.model.set_rows_height(0, 2, 2, 40.).unwrap();
        workbook.model.set_rows_hidden(0, 3, 4, true).unwrap();
        workbook.model.set_rows_height(0, 1_000_000, 1_000_000, 37.).unwrap();
        let selection = (workbook.model.get_selected_sheet(), workbook.model.get_selected_cell());
        assert_eq!(workbook.cell_origin(0, 5, 5), Some((270., 65.)));
        assert_eq!(workbook.cell_origin(0, 1_000_001, 1), Some((0., 24_999_977.)));
        assert_eq!((workbook.model.get_selected_sheet(), workbook.model.get_selected_cell()), selection);
        assert_eq!(workbook.cell_origin(0, 0, 1), None);
        assert_eq!(workbook.cell_origin(0, 1, MAX_COLUMNS as i32 + 1), None);
        assert_eq!(workbook.cell_origin(5, 1, 1), None);
        let part = workbook.add_chart(0, sample(), None).unwrap();
        workbook.charts[0].anchor = Some(ChartAnchor::TwoCell {
            from: ChartMarker { row: 0, col: 0, row_off: 0, col_off: 0 },
            to: ChartMarker { row: 1, col: 1, row_off: 0, col_off: 0 },
        });
        let rect = ChartRect { x: 270., y: 65., width: 90., height: 25. };
        workbook.set_chart_rect(&part, rect).unwrap();
        assert_eq!(workbook.charts[0].anchor, Some(ChartAnchor::TwoCell {
            from: ChartMarker { row: 4, col: 4, row_off: 0, col_off: 0 },
            to: ChartMarker { row: 5, col: 5, row_off: 0, col_off: 0 },
        }));
        assert_eq!(workbook.chart_rect(&workbook.charts[0]), Some(rect));
    }

    #[test]
    fn native_chart_anchor_geometry_edits_preserve_other_drawing_content() {
        let geometries = [
            ChartAnchor::TwoCell {
                from: ChartMarker { row: 1, col: 2, row_off: 5 * 9525, col_off: 8 * 9525 },
                to: ChartMarker { row: 8, col: 9, row_off: 12 * 9525, col_off: 15 * 9525 },
            },
            ChartAnchor::OneCell {
                from: ChartMarker { row: 3, col: 4, row_off: 7 * 9525, col_off: 11 * 9525 },
                width: 350 * 9525,
                height: 210 * 9525,
            },
            ChartAnchor::Absolute { x: 85 * 9525, y: 45 * 9525, width: 360 * 9525, height: 240 * 9525 },
        ];
        let target = ChartRect { x: 118.25, y: 73.5, width: 410.75, height: 222.25 };
        for geometry in geometries {
            let mut workbook = Workbook::new("native anchors");
            let part = workbook.add_chart(0, sample(), None).unwrap();
            let mut package = Package::read(&workbook.save(FileKind::Xlsx).unwrap()).unwrap();
            let main = package.main_part().unwrap();
            let sheet = crate::preserve::sheet_parts(&package, &main)[0].1.clone();
            let draw = drawing(&package, &sheet).unwrap();
            let rels = package.rels(&draw);
            let rel = rels.iter().find(|rel| rel.target == part).unwrap().id.clone();
            let original = package.text(&draw).unwrap();
            let root = parse(&original).unwrap();
            let chart_anchor = root.children.iter().find(|node| chart_ref(node, &rels).is_some()).unwrap();
            let native = special_anchor(&rel, geometry);
            let mut xml = original.clone();
            xml.replace_range(chart_anchor.span.0..chart_anchor.span.1, &native);
            xml = append(&xml, &opaque_anchor());
            package.put(&draw, xml.clone(), None);

            let mut opened = Workbook::open(&package.write(), FileKind::Xlsx, "native anchors").unwrap();
            assert_eq!(opened.charts[0].anchor, Some(geometry));
            let unchanged = Package::read(&opened.save(FileKind::Xlsx).unwrap()).unwrap();
            assert_eq!(unchanged.text(&draw).as_deref(), Some(xml.as_str()));

            opened.set_chart_rect(&part, target).unwrap();
            let saved = Package::read(&opened.save(FileKind::Xlsx).unwrap()).unwrap();
            let drawing_xml = saved.text(&draw).unwrap();
            assert!(drawing_xml.contains("customAnchor=\"preserved\""));
            assert!(drawing_xml.contains("customFrame=\"preserved\""));
            assert!(drawing_xml.contains("descr=\"preserved\""));
            assert!(drawing_xml.contains("id=\"42\""));
            assert!(drawing_xml.contains("name=\"Native\""));
            assert!(drawing_xml.contains("uri=\"opaque\""));
            assert!(drawing_xml.contains("name=\"Opaque\""));
            if matches!(geometry, ChartAnchor::TwoCell { .. }) {
                assert!(drawing_xml.contains("editAs=\"oneCell\""));
            }
            assert_eq!(drawing_xml.matches("<c:chart ").count(), 1);
            assert_eq!(saved.rels(&draw).iter().filter(|rel| rel.short_kind() == "chart").count(), 1);
            let reopened = Workbook::open(&saved.write(), FileKind::Xlsx, "native anchors").unwrap();
            let actual = reopened.chart_rect(&reopened.charts[0]).unwrap();
            assert!((actual.x - target.x).abs() < 0.001);
            assert!((actual.y - target.y).abs() < 0.001);
            assert!((actual.width - target.width).abs() < 0.001);
            assert!((actual.height - target.height).abs() < 0.001);
        }
    }

    #[test]
    fn malformed_chart_anchor_geometry_is_not_fabricated_or_rewritten() {
        let mut workbook = Workbook::new("malformed anchor");
        let part = workbook.add_chart(0, sample(), None).unwrap();
        let mut package = Package::read(&workbook.save(FileKind::Xlsx).unwrap()).unwrap();
        let main = package.main_part().unwrap();
        let sheet = crate::preserve::sheet_parts(&package, &main)[0].1.clone();
        let draw = drawing(&package, &sheet).unwrap();
        let rels = package.rels(&draw);
        let rel = rels.iter().find(|rel| rel.target == part).unwrap().id.clone();
        let original = package.text(&draw).unwrap();
        let root = parse(&original).unwrap();
        let chart_anchor = root.children.iter().find(|node| chart_ref(node, &rels).is_some()).unwrap();
        let malformed = special_anchor(&rel, ChartAnchor::OneCell {
            from: ChartMarker { row: 0, col: 0, row_off: 0, col_off: 0 },
            width: 480 * 9525,
            height: 280 * 9525,
        }).replace("<xdr:rowOff>0</xdr:rowOff>", "");
        let mut xml = original;
        xml.replace_range(chart_anchor.span.0..chart_anchor.span.1, &malformed);
        package.put(&draw, xml.clone(), None);
        let mut opened = Workbook::open(&package.write(), FileKind::Xlsx, "malformed anchor").unwrap();
        assert_eq!(opened.charts[0].anchor, None);
        assert!(opened.set_chart_rect(&part, ChartRect { x: 0., y: 0., width: 100., height: 100. }).is_err());
        opened.configure_chart(&part, "Changed title".into(), ChartKind::Line, None).unwrap();
        let saved = Package::read(&opened.save(FileKind::Xlsx).unwrap()).unwrap();
        assert_eq!(saved.text(&draw).as_deref(), Some(xml.as_str()));
        assert_eq!(Workbook::open(&saved.write(), FileKind::Xlsx, "malformed anchor").unwrap().charts[0].anchor, None);
    }

    #[test]
    fn chart_configure_refresh_save_and_history_preserve_properties() {
        let mut workbook = Workbook::new("configure");
        workbook.fill(0, &[
            vec!["Month".into(), "Sales".into(), "Profit".into()],
            vec!["Jan".into(), "10".into(), "4".into()],
            vec!["Feb".into(), "20".into(), "8".into()],
            vec!["Mar".into(), "30".into(), "12".into()],
        ]).unwrap();
        let mut chart = workbook.chart_from_range(0, (1, 1, 3, 3), ChartKind::Column).unwrap();
        chart.title = "Original title".into();
        chart.colors = vec![Some(0x123456), Some(0xABCDEF)];
        let part = workbook.add_chart(0, chart, Some((1, 1, 3, 3))).unwrap();
        workbook.set_chart_rect(&part, ChartRect { x: 90., y: 25., width: 420., height: 240. }).unwrap();
        let original = workbook.charts[0].clone();
        let mut history = WorkbookHistory::new(&workbook);
        workbook.model.set_selected_cell(6, 4).unwrap();
        let navigation = (workbook.model.get_selected_sheet(), workbook.model.get_selected_cell());

        workbook.configure_chart(&part, "Edited title".into(), ChartKind::Line, Some((1, 1, 4, 3))).unwrap();
        let configured = workbook.charts[0].clone();
        assert_eq!(configured.part, original.part);
        assert_eq!(configured.anchor, original.anchor);
        assert_eq!(configured.chart.title, "Edited title");
        assert_eq!(configured.chart.kind, ChartKind::Line);
        assert_eq!(configured.chart.colors, original.chart.colors);
        assert_eq!(configured.range, Some((1, 1, 4, 3)));
        assert_eq!((workbook.model.get_selected_sheet(), workbook.model.get_selected_cell()), navigation);
        assert!(history.record(&workbook));

        workbook.model.set_user_input(0, 4, 2, "50").unwrap();
        workbook.model.set_user_input(0, 4, 3, "18").unwrap();
        workbook.model.evaluate();
        workbook.refresh_chart(&part).unwrap();
        assert_eq!(workbook.charts[0].chart.title, "Edited title");
        assert_eq!(workbook.charts[0].chart.colors, original.chart.colors);
        assert_eq!(workbook.charts[0].anchor, original.anchor);
        assert_eq!(workbook.charts[0].chart.series[0].values[2], Some(50.));
        assert_eq!((workbook.model.get_selected_sheet(), workbook.model.get_selected_cell()), navigation);
        assert!(history.record(&workbook));
        let refreshed = workbook.charts[0].clone();

        let saved = Package::read(&workbook.save(FileKind::Xlsx).unwrap()).unwrap();
        let reopened = Workbook::open(&saved.write(), FileKind::Xlsx, "configure").unwrap();
        let loaded = &reopened.charts[0];
        assert_eq!(loaded.chart.title, "Edited title");
        assert_eq!(loaded.chart.kind, ChartKind::Line);
        assert_eq!(loaded.chart.colors, original.chart.colors);
        assert_eq!(loaded.chart.series[0].values[2], Some(50.));
        assert!(loaded.chart.series[0].category_formula.as_deref().unwrap().contains("$A$2:$A$4"));
        assert_eq!(loaded.anchor, original.anchor);
        assert!(reopened.chart_rect(loaded).is_some());

        assert!(history.undo(&mut workbook).unwrap());
        assert_eq!(workbook.charts[0], configured);
        assert_eq!(workbook.model.get_formatted_cell_value(0, 4, 2).unwrap(), "30");
        assert!(history.undo(&mut workbook).unwrap());
        assert_eq!(workbook.charts[0], original);
        assert!(history.redo(&mut workbook).unwrap());
        assert_eq!(workbook.charts[0], configured);
        assert!(history.redo(&mut workbook).unwrap());
        assert_eq!(workbook.charts[0], refreshed);

        let before = workbook.charts.clone();
        let navigation = (workbook.model.get_selected_sheet(), workbook.model.get_selected_cell());
        assert!(workbook.configure_chart(&part, "Invalid pie".into(), ChartKind::Pie, None).is_err());
        assert!(workbook.configure_chart(&part, "Invalid range".into(), ChartKind::Column, Some((0, 1, 4, 3))).is_err());
        assert!(workbook.configure_chart(&part, "Invalid pie range".into(), ChartKind::Pie, Some((1, 1, 4, 3))).is_err());
        assert!(workbook.set_chart_rect(&part, ChartRect { x: f64::NAN, y: 0., width: 10., height: 10. }).is_err());
        assert!(workbook.set_chart_rect(&part, ChartRect { x: 0., y: 0., width: f64::MAX / 2., height: 10. }).is_err());
        assert_eq!(workbook.charts, before);
        assert_eq!((workbook.model.get_selected_sheet(), workbook.model.get_selected_cell()), navigation);

        let cached = workbook.chart_from_range(0, (1, 1, 4, 3), ChartKind::Column).unwrap();
        let no_range = workbook.add_chart(0, cached, None).unwrap();
        let before = workbook.charts[1].clone();
        workbook.configure_chart(&no_range, "Cached data".into(), ChartKind::Bar, None).unwrap();
        assert_eq!(workbook.charts[1].chart.kind, ChartKind::Bar);
        assert_eq!(workbook.charts[1].chart.title, "Cached data");
        assert_eq!(workbook.charts[1].chart.series, before.chart.series);
        assert_eq!(workbook.charts[1].chart.categories, before.chart.categories);
        assert_eq!(workbook.charts[1].range, None);
        assert_eq!(workbook.charts[1].anchor, before.anchor);
        let configured_no_range = workbook.charts[1].clone();
        assert!(workbook.refresh_chart(&no_range).is_err());
        assert_eq!(workbook.charts[1], configured_no_range);
    }

    #[test]
    fn combo_configuration_refresh_and_invalid_candidates_are_transactional() {
        let mut workbook=Workbook::new("Combo transactions");
        workbook.fill(0,&[
            vec!["Month".into(),"Sales".into(),"Profit".into(),"Cost".into()],
            vec!["Jan".into(),"10".into(),"2".into(),"3".into()],
            vec!["Feb".into(),"20".into(),"4".into(),"6".into()],
            vec!["Mar".into(),"30".into(),"6".into(),"9".into()],
        ]).unwrap();
        let mut invalid=workbook.chart_from_range(0,(1,1,3,3),ChartKind::Combo).unwrap();
        invalid.series[1].plot=Some(SeriesPlot::Column);
        let mut add_history=WorkbookHistory::new(&workbook);
        assert_eq!(workbook.add_chart(0,invalid,None),None);
        assert!(workbook.charts.is_empty());
        assert!(!add_history.record(&workbook));

        let chart=workbook.chart_from_range(0,(1,1,3,3),ChartKind::Combo).unwrap();
        let part=workbook.add_chart(0,chart,Some((1,1,3,3))).unwrap();
        let initial=workbook.charts[0].clone();
        let mut history=WorkbookHistory::new(&workbook);
        assert!(workbook.configure_chart_with_plots(&part,"Invalid plots".into(),ChartKind::Combo,None,Some(vec![SeriesPlot::Column,SeriesPlot::Column])).is_err());
        assert_eq!(workbook.charts[0],initial);
        assert!(!history.record(&workbook));
        assert!(workbook.configure_chart(&part,"Invalid range".into(),ChartKind::Combo,Some((1,1,4,2))).is_err());
        assert_eq!(workbook.charts[0],initial);
        assert!(workbook.set_chart_colors(&part,vec![Some(0x1_000000)]).is_err());
        assert_eq!(workbook.charts[0],initial);
        assert!(workbook.set_chart_rect(&part,ChartRect{x:f64::NAN,y:0.,width:10.,height:10.}).is_err());
        assert_eq!(workbook.charts[0],initial);

        let custom_plots=vec![SeriesPlot::Line,SeriesPlot::Column];
        workbook.configure_chart_with_plots(&part,"Custom plots".into(),ChartKind::Combo,None,Some(custom_plots.clone())).unwrap();
        assert!(history.record(&workbook));
        assert!(history.undo(&mut workbook).unwrap());
        assert_eq!(workbook.charts[0],initial);
        assert!(history.redo(&mut workbook).unwrap());
        assert_eq!(workbook.charts[0].chart.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Line),Some(SeriesPlot::Column)]);

        let colors=vec![Some(0x123456),Some(0x654321)];
        workbook.set_chart_colors(&part,colors.clone()).unwrap();
        let anchor_before=workbook.charts[0].anchor;
        workbook.configure_chart(&part,"Same count".into(),ChartKind::Combo,Some((1,1,4,3))).unwrap();
        assert_eq!(workbook.charts[0].chart.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Line),Some(SeriesPlot::Column)]);
        assert_eq!(workbook.charts[0].chart.colors,colors);
        assert_eq!(workbook.charts[0].anchor,anchor_before);
        let formulas=workbook.charts[0].chart.series.iter().map(|series|(series.category_formula.clone(),series.value_formula.clone())).collect::<Vec<_>>();
        workbook.refresh_chart(&part).unwrap();
        assert_eq!(workbook.charts[0].chart.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Line),Some(SeriesPlot::Column)]);
        assert_eq!(workbook.charts[0].chart.colors,colors);
        assert_eq!(workbook.charts[0].anchor,anchor_before);
        assert_eq!(workbook.charts[0].chart.series.iter().map(|series|(series.category_formula.clone(),series.value_formula.clone())).collect::<Vec<_>>(),formulas);

        workbook.configure_chart(&part,"Count changed".into(),ChartKind::Combo,Some((1,1,4,4))).unwrap();
        assert_eq!(workbook.charts[0].chart.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Column),Some(SeriesPlot::Line)]);
        let custom_three=vec![SeriesPlot::Line,SeriesPlot::Column,SeriesPlot::Line];
        workbook.configure_chart_with_plots(&part,"Three explicit plots".into(),ChartKind::Combo,None,Some(custom_three.clone())).unwrap();
        let colors_three=vec![Some(0x111111),Some(0x222222),Some(0x333333)];
        workbook.set_chart_colors(&part,colors_three.clone()).unwrap();
        workbook.refresh_chart(&part).unwrap();
        assert_eq!(workbook.charts[0].chart.series.iter().map(|series|series.plot).collect::<Vec<_>>(),custom_three.iter().copied().map(Some).collect::<Vec<_>>());
        assert_eq!(workbook.charts[0].chart.colors,colors_three);
        workbook.charts[0].range=Some((0,1,4,3));
        let before_invalid_refresh=workbook.charts.clone();
        assert!(workbook.refresh_chart(&part).is_err());
        assert_eq!(workbook.charts,before_invalid_refresh);
        workbook.charts[0].range=Some((1,1,4,3));
        workbook.refresh_chart(&part).unwrap();
        assert_eq!(workbook.charts[0].chart.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Line)]);
        assert_eq!(workbook.charts[0].chart.colors,colors_three[..2].to_vec());
        assert!(workbook.charts[0].chart.validate().is_ok());

        workbook.charts[0].chart.series[0].plot=None;
        let invalid_save_chart=workbook.charts.clone();
        let invalid_save_model=workbook.model.to_bytes();
        let mut save_history=WorkbookHistory::new(&workbook);
        assert!(workbook.save(FileKind::Xlsx).is_err());
        assert_eq!(workbook.charts,invalid_save_chart);
        assert_eq!(workbook.model.to_bytes(),invalid_save_model);
        assert!(!save_history.record(&workbook));
    }
}
