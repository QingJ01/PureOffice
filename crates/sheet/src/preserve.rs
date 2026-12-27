//! Saving an xlsx that came from a file: IronCalc rewrites the parts it
//! models (workbook, sheets' cell data and formatting, styles, shared
//! strings), and everything else of the original package is carried over:
//! drawings and charts, comments, tables, pivots, macros, custom XML, data
//! validation, print settings, extension lists.
//!
//! Sheet XML is merged at the element level: top-level `<worksheet>` children
//! IronCalc does not write are copied from the original sheet into IronCalc's,
//! in schema order, with their relationship ids renumbered.

use crate::Error;
use crate::calc::types::{Border, BorderItem, BorderStyle, Color, DxfFont, Workbook as ModelWorkbook};
use pureoffice_opc::{ContentTypes, FileKind, Package, Rel, next_rel_id};
use quick_xml::{Reader, Writer};
use quick_xml::events::{BytesStart, Event};
use std::collections::{HashMap, HashSet};

/// CT_Worksheet child order (ECMA-376 Part 1, 18.3.1.99).
pub(crate) const SHEET_ORDER: &[&str] = &[
    "sheetPr", "dimension", "sheetViews", "sheetFormatPr", "cols", "sheetData", "sheetCalcPr", "sheetProtection", "protectedRanges", "scenarios",
    "autoFilter", "sortState", "dataConsolidate", "customSheetViews", "mergeCells", "phoneticPr", "conditionalFormatting", "dataValidations",
    "hyperlinks", "printOptions", "pageMargins", "pageSetup", "headerFooter", "rowBreaks", "colBreaks", "customProperties", "cellWatches",
    "ignoredErrors", "smartTags", "drawing", "legacyDrawing", "legacyDrawingHF", "drawingHF", "picture", "oleObjects", "controls",
    "webPublishItems", "tableParts", "extLst",
];
/// Children IronCalc never writes, so the original's are kept.
const SHEET_KEEP: &[&str] = &[
    "sheetPr", "sheetCalcPr", "sheetProtection", "protectedRanges", "scenarios", "autoFilter", "sortState", "dataConsolidate", "customSheetViews",
    "phoneticPr", "dataValidations", "printOptions", "pageMargins", "pageSetup", "headerFooter", "rowBreaks", "colBreaks",
    "customProperties", "cellWatches", "ignoredErrors", "smartTags", "drawing", "legacyDrawing", "legacyDrawingHF", "drawingHF", "picture",
    "oleObjects", "controls", "webPublishItems", "tableParts", "extLst",
];
/// CT_Workbook child order (18.2.27).
pub(crate) const BOOK_ORDER: &[&str] = &[
    "fileVersion", "fileSharing", "workbookPr", "workbookProtection", "bookViews", "sheets", "functionGroups", "externalReferences",
    "definedNames", "calcPr", "oleSize", "customWorkbookViews", "pivotCaches", "smartTagPr", "smartTagTypes", "webPublishing",
    "fileRecoveryPr", "webPublishObjects", "extLst",
];
const BOOK_KEEP: &[&str] = &["fileSharing", "workbookPr", "workbookProtection", "functionGroups", "externalReferences", "oleSize", "customWorkbookViews", "pivotCaches", "smartTagPr", "smartTagTypes", "webPublishing", "fileRecoveryPr", "webPublishObjects", "extLst"];
/// Relationship types IronCalc writes itself (never copied from the source).
const OWNED: &[&str] = &["worksheet", "styles", "sharedStrings", "theme", "sheetMetadata", "calcChain", "officeDocument", "core-properties", "extended-properties", "hyperlink"];

const MAIN_XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";

fn main_type(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Xlsm => "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
        FileKind::Xltx => "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml",
        _ => MAIN_XLSX,
    }
}

/// A fresh IronCalc package with the main part typed for `kind`.
pub fn retype(mut out: Package, kind: FileKind) -> Package {
    let main = out.main_part().unwrap_or_else(|| "xl/workbook.xml".into());
    out.content_types.overrides.insert(main, main_type(kind).into());
    out
}

pub fn merge(orig: &Package, fresh: Package, kind: FileKind) -> Package {
    let mut out = retype(fresh, kind);
    let o_main = orig.main_part().unwrap_or_else(|| "xl/workbook.xml".into());
    let n_main = out.main_part().unwrap_or_else(|| "xl/workbook.xml".into());
    let macros = kind.macros();
    let skip_kind = |r: &Rel| OWNED.contains(&r.short_kind()) || (!macros && r.short_kind() == "vbaProject");

    // Parts IronCalc produced or that the merge rewrites: never copied as-is.
    let mut owned: HashSet<String> = HashSet::new();
    owned.insert(o_main.clone());
    owned.insert(pureoffice_opc::rels_name(&o_main));
    owned.insert("_rels/.rels".into());
    for r in orig.rels(&o_main) {
        if OWNED.contains(&r.short_kind()) {
            owned.insert(pureoffice_opc::rels_name(&r.target));
            owned.insert(r.target);
        }
    }
    for r in orig.rels("") {
        if OWNED.contains(&r.short_kind()) {
            owned.insert(r.target);
        }
    }
    if !macros {
        for r in orig.rels(&o_main).iter().filter(|r| r.short_kind() == "vbaProject") {
            owned.insert(r.target.clone());
            owned.insert(pureoffice_opc::rels_name(&r.target));
        }
    }

    // 1. Copy every other part, with its content type.
    let fresh_ct = out.content_types.clone();
    for (name, bytes) in &orig.parts {
        if owned.contains(name) || out.has(name) {
            continue;
        }
        out.parts.push((name.clone(), bytes.clone()));
        if let Some(t) = orig.content_types.overrides.get(name) {
            out.content_types.overrides.insert(name.clone(), t.clone());
        }
    }
    merge_defaults(&mut out.content_types, &fresh_ct, &orig.content_types);

    // 2. Root and workbook relationships to the copied parts.
    merge_rels(orig, "", &mut out, "", &skip_kind);
    let book_map = merge_rels(orig, &o_main, &mut out, &n_main, &skip_kind);
    if let (Some(ox), Some(nx)) = (orig.text(&o_main), out.text(&n_main)) {
        let fresh = merge_workbook_pr(&ox, &nx);
        let merged = splice(&ox, &fresh, BOOK_ORDER, BOOK_KEEP, &book_map);
        out.put(&n_main, merged, None);
    }

    // 3. Sheets, matched by name (IronCalc may renumber sheet parts).
    let o_sheets = sheet_parts(orig, &o_main);
    let n_sheets: HashMap<String, String> = sheet_parts(&out, &n_main).into_iter().collect();
    for (name, o_part) in o_sheets {
        let Some(n_part) = n_sheets.get(&name) else { continue };
        let map = merge_rels(orig, &o_part, &mut out, n_part, &skip_kind);
        if let (Some(ox), Some(nx)) = (orig.text(&o_part), out.text(n_part)) {
            // Its own cells are never kept
            let ox = crate::cells::without(&ox).unwrap_or(ox);
            let merged = splice(&ox, &nx, SHEET_ORDER, SHEET_KEEP, &map);
            out.put(n_part, merged, None);
        }
    }
    out
}

struct BorderTag {
    start: usize,
    end: usize,
    element: BytesStart<'static>,
    empty: bool,
    up: Option<bool>,
    down: Option<bool>,
    edges: Vec<EdgeTag>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BorderEdge {
    Left,
    Right,
    Top,
    Bottom,
    Diagonal,
}

impl BorderEdge {
    fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"left" => Some(Self::Left),
            b"right" => Some(Self::Right),
            b"top" => Some(Self::Top),
            b"bottom" => Some(Self::Bottom),
            b"diagonal" => Some(Self::Diagonal),
            _ => None,
        }
    }

    fn item(self, border: &Border) -> Option<&BorderItem> {
        match self {
            Self::Left => border.left.as_ref(),
            Self::Right => border.right.as_ref(),
            Self::Top => border.top.as_ref(),
            Self::Bottom => border.bottom.as_ref(),
            Self::Diagonal => border.diagonal.as_ref(),
        }
    }

    fn item_mut(self, border: &mut Border) -> &mut Option<BorderItem> {
        match self {
            Self::Left => &mut border.left,
            Self::Right => &mut border.right,
            Self::Top => &mut border.top,
            Self::Bottom => &mut border.bottom,
            Self::Diagonal => &mut border.diagonal,
        }
    }
}

struct EdgeTag {
    start: usize,
    end: usize,
    element: BytesStart<'static>,
    empty: bool,
    edge: BorderEdge,
    style: Option<Option<BorderStyle>>,
}

pub(crate) fn restore_print_name_unions(pkg:&Package,wb:&mut ModelWorkbook) -> Result<(),Error> {
    let Some(part)=pkg.main_part() else {return Ok(());};let Some(xml)=pkg.text(&part) else {return Ok(());};
    let mut reader=Reader::from_str(&xml);let mut stack:Vec<Vec<u8>>=vec![];
    fn error(e:impl std::fmt::Display) -> Error {Error::Corrupt(format!("XLSX print-name unions: {e}"))}
    loop {
        match reader.read_event().map_err(error)? {
            Event::Start(e)=>{
                if stack.len()==2 && stack[0]==b"workbook" && stack[1]==b"definedNames" && e.local_name().as_ref()==b"definedName" {
                    let mut name=String::new();let mut scope=None;
                    for a in e.attributes() {let a=a.map_err(error)?;let v=a.unescape_value().map_err(error)?;match a.key.as_ref() {b"name"=>name=v.to_string(),b"localSheetId"=>scope=Some(v.parse::<usize>().map_err(error)?),_=>{}}}
                    let text=reader.read_text(e.name()).map_err(error)?;let formula=quick_xml::escape::unescape(&text).map_err(error)?;
                    if matches!(name.to_ascii_lowercase().as_str(),"_xlnm.print_area"|"_xlnm.print_titles") && formula.contains(',') {
                        let id=scope.map(|i|wb.worksheets.get(i).map(|s|s.sheet_id).ok_or_else(||error("Invalid print-name scope"))).transpose()?;
                        if let Some(n)=wb.defined_names.iter_mut().find(|n|n.name.eq_ignore_ascii_case(&name)&&n.sheet_id==id) {n.formula=formula.into_owned();}
                    }
                    continue;
                }
                stack.push(e.local_name().as_ref().to_vec());
            }
            Event::End(_)=>{stack.pop();},
            Event::Eof=>break,
            _=>{},
        }
    }
    Ok(())
}

pub(crate) fn write_print_name_unions(pkg:&mut Package,wb:&ModelWorkbook) -> Result<(),Error> {
    let mut values=HashMap::new();
    for n in &wb.defined_names {
        if !matches!(n.name.to_ascii_lowercase().as_str(),"_xlnm.print_area"|"_xlnm.print_titles") || !n.formula.contains(',') {continue;}
        let scope=n.sheet_id.and_then(|id|wb.worksheets.iter().position(|s|s.sheet_id==id)).map(|i|i as u32);
        values.insert((n.name.to_ascii_lowercase(),scope),quick_xml::escape::escape(n.formula.strip_prefix('=').unwrap_or(&n.formula)).into_owned());
    }
    if values.is_empty() {return Ok(());}
    fn error(e:impl std::fmt::Display) -> Error {Error::Corrupt(format!("XLSX print-name unions: {e}"))}
    let part=pkg.main_part().ok_or_else(||error("missing workbook"))?;
    let xml=pkg.text(&part).ok_or_else(||error("missing workbook XML"))?;
    let mut reader=Reader::from_str(&xml);let mut stack:Vec<Vec<u8>>=vec![];let mut active=None;let mut edits=vec![];
    loop {
        let pos=reader.buffer_position() as usize;
        match reader.read_event().map_err(|e|error(e.to_string()))? {
            Event::Start(e)=>{
                if stack.len()==2 && stack[0]==b"workbook" && stack[1]==b"definedNames" && e.local_name().as_ref()==b"definedName" {
                    let mut name=None;let mut scope=None;
                    for a in e.attributes() {let a=a.map_err(|e|error(e.to_string()))?;let v=a.unescape_value().map_err(|e|error(e.to_string()))?;match a.key.as_ref() {b"name"=>name=Some(v.to_ascii_lowercase()),b"localSheetId"=>scope=Some(v.parse::<u32>().map_err(|e|error(e.to_string()))?),_=>{}}}
                    if let Some(text)=name.and_then(|name|values.get(&(name,scope))) {active=Some((reader.buffer_position() as usize,text.clone()));}
                }
                stack.push(e.local_name().as_ref().to_vec());
            }
            Event::End(_)=>{if stack.len()==3 && stack[2]==b"definedName" && let Some((start,text))=active.take() {edits.push((start,pos,text));}stack.pop();}
            Event::Eof=>break,
            _=>{},
        }
    }
    if edits.len()!=values.len() || !stack.is_empty() {return Err(error("missing or ambiguous print names"));}
    let mut xml=xml.to_string();for (start,end,text) in edits.into_iter().rev() {xml.replace_range(start..end,&text);}
    pkg.put(&part,xml.into_bytes(),None);Ok(())
}

fn border_error(message: impl std::fmt::Display) -> Error {
    Error::Corrupt(format!("XLSX styles borders: {message}"))
}

fn border_attribute(element: &BytesStart<'_>, name: &[u8]) -> Result<Option<bool>, Error> {
    for attribute in element.attributes() {
        let attribute = attribute.map_err(border_error)?;
        if attribute.key.as_ref() == name {
            let value = attribute.unescape_value().map_err(border_error)?;
            return match value.as_ref() {
                "1" | "true" => Ok(Some(true)),
                "0" | "false" => Ok(Some(false)),
                _ => Err(border_error(format!("invalid {} value {value:?}", String::from_utf8_lossy(name)))),
            };
        }
    }
    Ok(None)
}

fn border_count(element: &BytesStart<'_>) -> Result<Option<usize>, Error> {
    for attribute in element.attributes() {
        let attribute = attribute.map_err(border_error)?;
        if attribute.key.as_ref() == b"count" {
            return attribute.unescape_value().map_err(border_error)?.parse::<usize>()
                .map(Some).map_err(border_error);
        }
    }
    Ok(None)
}

fn model_border_style(name: &str) -> Option<BorderStyle> {
    use BorderStyle as B;
    Some(match name {
        "thin" => B::Thin,
        "medium" => B::Medium,
        "dotted" => B::Dotted,
        "thick" => B::Thick,
        "double" => B::Double,
        "mediumDashed" | "mediumdashed" => B::MediumDashed,
        "mediumDashDot" | "mediumdashdot" => B::MediumDashDot,
        "mediumDashDotDot" | "mediumdashdotdot" => B::MediumDashDotDot,
        "slantDashDot" | "slantdashdot" => B::SlantDashDot,
        _ => return None,
    })
}

fn border_style_name(style: &BorderStyle) -> &'static str {
    use BorderStyle as B;
    match style {
        B::Thin => "thin",
        B::Medium => "medium",
        B::Dotted => "dotted",
        B::Thick => "thick",
        B::Double => "double",
        B::MediumDashed => "mediumDashed",
        B::MediumDashDot => "mediumDashDot",
        B::MediumDashDotDot => "mediumDashDotDot",
        B::SlantDashDot => "slantDashDot",
    }
}

fn border_edge_style(element: &BytesStart<'_>) -> Result<Option<Option<BorderStyle>>, Error> {
    for attribute in element.attributes() {
        let attribute = attribute.map_err(border_error)?;
        if attribute.key.as_ref() == b"style" {
            let value = attribute.unescape_value().map_err(border_error)?;
            return Ok(if value == "none" { Some(None) } else { model_border_style(&value).map(Some) });
        }
    }
    Ok(None)
}

fn record_border_tag(element: BytesStart<'_>, empty: bool, depth: usize, start: usize, end: usize,
    root: &mut bool, table: &mut bool, in_table: &mut bool, active: &mut Option<usize>, declared: &mut Option<usize>, tags: &mut Vec<BorderTag>) -> Result<(), Error> {
    if depth == 0 {
        if *root || element.local_name().as_ref() != b"styleSheet" {
            return Err(border_error("expected a single styleSheet root"));
        }
        *root = true;
    } else if depth == 1 && element.local_name().as_ref() == b"borders" {
        if *table { return Err(border_error("duplicate borders table")); }
        *table = true;
        *declared = border_count(&element)?;
        *in_table = !empty;
    } else if depth == 2 && *in_table {
        if element.local_name().as_ref() != b"border" {
            return Err(border_error("unexpected direct child of borders table"));
        }
        let up = border_attribute(&element, b"diagonalUp")?;
        let down = border_attribute(&element, b"diagonalDown")?;
        tags.push(BorderTag { start, end, element: element.into_owned(), empty, up, down, edges: vec![] });
        if !empty { *active = Some(tags.len() - 1); }
    } else if depth == 3 && let Some(index) = *active && let Some(edge) = BorderEdge::from_name(element.local_name().as_ref()) {
        let style = border_edge_style(&element)?;
        tags[index].edges.push(EdgeTag { start, end, element: element.into_owned(), empty, edge, style });
    }
    Ok(())
}

fn border_tags(xml: &str) -> Result<Vec<BorderTag>, Error> {
    let mut reader = Reader::from_str(xml);
    let (mut depth, mut root, mut table, mut in_table) = (0usize, false, false, false);
    let mut active = None;
    let mut declared = None;
    let mut tags = vec![];
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(border_error)?;
        let end = reader.buffer_position() as usize;
        match event {
            Event::Start(element) => {
                record_border_tag(element, false, depth, start, end, &mut root, &mut table, &mut in_table, &mut active, &mut declared, &mut tags)?;
                depth += 1;
            }
            Event::Empty(element) => {
                record_border_tag(element, true, depth, start, end, &mut root, &mut table, &mut in_table, &mut active, &mut declared, &mut tags)?;
            }
            Event::End(element) => {
                if depth == 0 { return Err(border_error("unexpected closing element")); }
                if depth == 3 && active.is_some() && element.local_name().as_ref() == b"border" { active = None; }
                if depth == 2 && in_table && element.local_name().as_ref() == b"borders" { in_table = false; }
                depth -= 1;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if depth != 0 || !root || !table || in_table {
        return Err(border_error("missing or incomplete styles borders table"));
    }
    if let Some(count) = declared && count != tags.len() {
        return Err(border_error(format!("declared {count} borders but found {}", tags.len())));
    }
    Ok(tags)
}

fn styles_part(pkg: &Package) -> Result<Option<String>, Error> {
    let main = pkg.main_part().ok_or_else(|| border_error("missing workbook relationship"))?;
    let mut styles = pkg.rels(&main).into_iter().filter(|rel| rel.short_kind() == "styles");
    let Some(rel) = styles.next() else { return Ok(None) };
    if styles.next().is_some() || rel.external || !pkg.has(&rel.target) {
        return Err(border_error("ambiguous or missing styles relationship target"));
    }
    Ok(Some(rel.target))
}

fn styles_xml<'a>(pkg: &'a Package, part: &str) -> Result<&'a str, Error> {
    std::str::from_utf8(pkg.get(part).ok_or_else(|| border_error("missing styles part"))?).map_err(border_error)
}

pub(crate) fn restore_border_styles(pkg: &Package, wb: &mut ModelWorkbook) -> Result<(), Error> {
    let Some(part) = styles_part(pkg)? else { return Ok(()) };
    let tags = border_tags(styles_xml(pkg, &part)?)?;
    if tags.len() != wb.styles.borders.len() {
        return Err(border_error(format!("source has {} borders but imported model has {}", tags.len(), wb.styles.borders.len())));
    }
    for (tag, border) in tags.into_iter().zip(&mut wb.styles.borders) {
        if let Some(up) = tag.up { border.diagonal_up = up; }
        if let Some(down) = tag.down { border.diagonal_down = down; }
        for edge in tag.edges {
            match edge.style {
                Some(None) => *edge.edge.item_mut(border) = None,
                Some(Some(style)) => {
                    let item = edge.edge.item_mut(border).as_mut().ok_or_else(|| border_error(format!("missing imported {:?} edge", edge.edge)))?;
                    item.style = style;
                }
                None => {}
            }
        }
    }
    Ok(())
}

fn xml_start_tag(element: BytesStart<'_>, empty: bool) -> Result<String, Error> {
    let mut writer = Writer::new(Vec::new());
    writer.write_event(if empty { Event::Empty(element) } else { Event::Start(element) }).map_err(border_error)?;
    String::from_utf8(writer.into_inner()).map_err(border_error)
}

fn border_start_tag(tag: &BorderTag, border: &Border) -> Result<String, Error> {
    let mut element = tag.element.clone();
    element.clear_attributes();
    for attribute in tag.element.attributes() {
        let attribute = attribute.map_err(border_error)?;
        if !matches!(attribute.key.as_ref(), b"diagonalUp" | b"diagonalDown" | b"diagonal_up" | b"diagonal_down") {
            element.push_attribute(attribute);
        }
    }
    element.push_attribute(("diagonalUp", if border.diagonal_up { "1" } else { "0" }));
    element.push_attribute(("diagonalDown", if border.diagonal_down { "1" } else { "0" }));
    xml_start_tag(element, tag.empty)
}

fn border_edge_tag(tag: &EdgeTag, border: &Border) -> Result<String, Error> {
    let mut element = tag.element.clone();
    element.clear_attributes();
    for attribute in tag.element.attributes() {
        let attribute = attribute.map_err(border_error)?;
        if attribute.key.as_ref() != b"style" { element.push_attribute(attribute); }
    }
    if let Some(item) = tag.edge.item(border) {
        element.push_attribute(("style", border_style_name(&item.style)));
    }
    xml_start_tag(element, tag.empty)
}

fn write_border_styles_xml(xml: &str, borders: &[Border]) -> Result<String, Error> {
    let tags = border_tags(xml)?;
    if tags.len() != borders.len() {
        return Err(border_error(format!("styles part has {} borders but model has {}", tags.len(), borders.len())));
    }
    let mut edits = vec![];
    for (tag, border) in tags.iter().zip(borders) {
        edits.push((tag.start, tag.end, border_start_tag(tag, border)?));
        for edge in [BorderEdge::Left, BorderEdge::Right, BorderEdge::Top, BorderEdge::Bottom, BorderEdge::Diagonal] {
            if edge.item(border).is_some() && !tag.edges.iter().any(|candidate| candidate.edge == edge) {
                return Err(border_error(format!("missing {:?} element for model border", edge)));
            }
        }
        for edge in &tag.edges {
            edits.push((edge.start, edge.end, border_edge_tag(edge, border)?));
        }
    }
    edits.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut out = xml.to_string();
    for (start, end, replacement) in edits {
        out.replace_range(start..end, &replacement);
    }
    Ok(out)
}

pub(crate) fn write_border_styles(pkg: &mut Package, wb: &ModelWorkbook) -> Result<(), Error> {
    let part = styles_part(pkg)?.ok_or_else(|| border_error("missing styles relationship"))?;
    let xml = write_border_styles_xml(styles_xml(pkg, &part)?, &wb.styles.borders)?;
    pkg.put(&part, xml, None);
    Ok(())
}

fn dxf_spans(xml:&str) -> Result<Vec<(usize,usize)>,Error> {
    let (_,children,_)=outline(xml).ok_or_else(||border_error("invalid styles root"))?;
    let Some(table)=children.iter().find(|c|c.name=="dxfs") else {return Ok(vec![]);};
    let Some((_,children,_))=outline(&xml[table.start..table.end]) else {return Ok(vec![]);};
    children.into_iter().map(|c|if c.name=="dxf" {Ok((table.start+c.start,table.start+c.end))} else {Err(border_error("invalid dxf child"))}).collect()
}

fn dxf_border_xml(xml:&str) -> String {format!("<styleSheet><borders count=\"1\">{xml}</borders></styleSheet>")}

pub(crate) fn restore_cf_styles(pkg:&Package,wb:&mut ModelWorkbook) -> Result<(),Error> {
    let Some(part)=styles_part(pkg)? else {return Ok(());};let xml=styles_xml(pkg,&part)?;let spans=dxf_spans(xml)?;
    if spans.len()>wb.styles.dxfs.len() {return Err(border_error("missing imported differential formats"));}
    for ((start,end),dxf) in spans.into_iter().zip(&mut wb.styles.dxfs) {
        let body=&xml[start..end];let Some((_,children,_))=outline(body) else {continue;};
        for child in children {
            let fragment=&body[child.start..child.end];
            if child.name=="border" && let Some(border)=&mut dxf.border {
                for tag in border_tags(&dxf_border_xml(fragment))? {
                    if let Some(up)=tag.up {border.diagonal_up=up;}
                    if let Some(down)=tag.down {border.diagonal_down=down;}
                    for edge in tag.edges {match edge.style {Some(None)=>*edge.edge.item_mut(border)=None,Some(Some(style))=>{if let Some(item)=edge.edge.item_mut(border) {item.style=style;}},None=>{}}}
                }
            }
            if child.name=="font" && let Some(font)=&mut dxf.font && let Some((_,features,_))=outline(fragment) {
                for f in features {
                    let target=match f.name.as_str() {"b"=>&mut font.b,"i"=>&mut font.i,"u"=>&mut font.u,"strike"=>&mut font.strike,_=>continue};
                    if let Ok(Event::Start(e)|Event::Empty(e))=Reader::from_str(&fragment[f.start..f.end]).read_event() {
                        let mut enabled=true;for a in e.attributes() {let a=a.map_err(border_error)?;if a.key.as_ref()==b"val" {let value=a.unescape_value().map_err(border_error)?;enabled= !matches!(value.as_ref(),"0"|"false"|"none");}}*target=Some(enabled);
                    }
                }
            }
        }
    }Ok(())
}

fn dxf_font_xml(font:&DxfFont) -> String {
    let mut xml=String::from("<font>");
    for (name,value) in [("b",font.b),("i",font.i),("u",font.u),("strike",font.strike)] {if let Some(value)=value {if value {xml.push_str(&format!("<{name}/>"));} else {xml.push_str(&format!("<{name} val=\"{}\"/>",if name=="u" {"none"} else {"0"}));}}}
    if let Some(size)=font.sz {xml.push_str(&format!("<sz val=\"{size}\"/>"));}
    match &font.color {Color::Rgb(rgb)=>xml.push_str(&format!("<color rgb=\"FF{}\"/>",pureoffice_opc::esc(rgb.trim_start_matches('#')))),Color::Theme(theme,tint)=>xml.push_str(&format!("<color theme=\"{theme}\" tint=\"{tint}\"/>")),Color::None=>{}}
    xml.push_str("</font>");xml
}

pub(crate) fn write_cf_styles(pkg:&mut Package,wb:&ModelWorkbook) -> Result<(),Error> {
    let part=styles_part(pkg)?.ok_or_else(||border_error("missing styles relationship"))?;let xml=styles_xml(pkg,&part)?;let spans=dxf_spans(xml)?;
    if spans.len()!=wb.styles.dxfs.len() {return Err(border_error("differential format count mismatch"));}let mut edits=vec![];
    for ((start,end),dxf) in spans.into_iter().zip(&wb.styles.dxfs) {
        let body=&xml[start..end];let ((_,root_end),children,_)=outline(body).ok_or_else(||border_error("invalid generated dxf"))?;
        if let Some(font)=&dxf.font {let (a,b)=children.iter().find(|c|c.name=="font").map(|c|(c.start,c.end)).unwrap_or((root_end,root_end));edits.push((start+a,start+b,dxf_font_xml(font)));}
        if let Some(border)=&dxf.border {
            let c=children.iter().find(|c|c.name=="border").ok_or_else(||border_error("missing generated differential border"))?;
            let wrapped=write_border_styles_xml(&dxf_border_xml(&body[c.start..c.end]),std::slice::from_ref(border))?;
            let fixed=wrapped.strip_prefix("<styleSheet><borders count=\"1\">").and_then(|s|s.strip_suffix("</borders></styleSheet>")).ok_or_else(||border_error("invalid differential border wrapper"))?;
            edits.push((start+c.start,start+c.end,fixed.to_string()));
        }
    }
    edits.sort_by_key(|e|std::cmp::Reverse(e.0));let mut out=xml.to_string();for (a,b,value) in edits {out.replace_range(a..b,&value);}pkg.put(&part,out,None);Ok(())
}

fn merge_defaults(ct: &mut ContentTypes, fresh: &ContentTypes, orig: &ContentTypes) {
    for (e, t) in &orig.defaults {
        if !fresh.defaults.contains_key(e) {
            ct.defaults.insert(e.clone(), t.clone());
        }
    }
}

/// Add `src_part`'s non-owned relationships to `dst_part` under fresh ids;
/// returns old id → new id.
fn merge_rels(orig: &Package, src_part: &str, out: &mut Package, dst_part: &str, skip: &dyn Fn(&Rel) -> bool) -> HashMap<String, String> {
    let mut rels = out.rels(dst_part);
    let mut map = HashMap::new();
    for r in orig.rels(src_part) {
        if skip(&r) || (!r.external && !out.has(&r.target)) {
            continue;
        }
        let id = next_rel_id(&rels);
        map.insert(r.id.clone(), id.clone());
        rels.push(Rel { id, ..r });
    }
    out.set_rels(dst_part, &rels);
    map
}

/// (sheet name, part) in workbook order.
pub(crate) fn sheet_parts(p: &Package, main: &str) -> Vec<(String, String)> {
    let Some(xml) = p.text(main) else { return vec![] };
    let rels = p.rels(main);
    let mut r = Reader::from_str(&xml);
    let mut out = vec![];
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.local_name().as_ref() == b"sheet" => {
                let mut name = String::new();
                let mut id = String::new();
                for a in e.attributes().flatten() {
                    let v = a.unescape_value().map(|v| v.into_owned()).unwrap_or_default();
                    match (a.key.as_ref(), a.key.local_name().as_ref()) {
                        (b"name", _) => name = v,
                        (k, b"id") if k != b"sheetId" => id = v,
                        _ => {}
                    }
                }
                if let Some(rel) = rels.iter().find(|x| x.id == id) {
                    out.push((name, rel.target.clone()));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

pub(crate) struct Child {
    name: String,
    start: usize,
    end: usize,
}

/// The root element's start tag span and its direct children's spans.
pub(crate) fn outline(xml: &str) -> Option<((usize, usize), Vec<Child>, usize)> {
    let mut r = Reader::from_str(xml);
    let mut depth = 0usize;
    let mut root = None;
    let mut kids = vec![];
    let mut open: Option<(String, usize)> = None;
    loop {
        let before = r.buffer_position() as usize;
        let ev = r.read_event().ok()?;
        let after = r.buffer_position() as usize;
        match ev {
            Event::Start(e) => {
                if depth == 0 {
                    root = Some((before, after));
                } else if depth == 1 {
                    open = Some((String::from_utf8_lossy(e.local_name().as_ref()).into_owned(), before));
                }
                depth += 1;
            }
            Event::Empty(e) => {
                if depth == 1 {
                    kids.push(Child { name: String::from_utf8_lossy(e.local_name().as_ref()).into_owned(), start: before, end: after });
                }
            }
            Event::End(_) => {
                depth -= 1;
                if depth == 1 && let Some((name, start)) = open.take() {
                    kids.push(Child { name, start, end: after });
                }
                if depth == 0 {
                    return Some((root?, kids, before));
                }
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

/// Where the root's children called `name` start.
pub(crate) fn child_starts(xml: &str, name: &str) -> Vec<usize> { outline(xml).map(|o| o.1.iter().filter(|c| c.name == name).map(|c| c.start).collect()).unwrap_or_default() }

/// Copy `keep` children of `orig` missing from `fresh` into it at their
/// schema position, renumbering relationship ids, and carry over the
/// original root's namespace declarations the fresh root lacks.
fn splice(orig: &str, fresh: &str, order: &[&str], keep: &[&str], ids: &HashMap<String, String>) -> String {
    let (Some((o_root, o_kids, _)), Some((n_root, n_kids, n_close))) = (outline(orig), outline(fresh)) else { return fresh.to_string() };
    let have: HashSet<&str> = n_kids.iter().map(|k| k.name.as_str()).collect();
    let rank = |n: &str| order.iter().position(|o| *o == n).unwrap_or(order.len());
    let mut inserts: Vec<(usize, String)> = vec![];
    for k in &o_kids {
        if !keep.contains(&k.name.as_str()) || have.contains(k.name.as_str()) {
            continue;
        }
        let frag = renumber(&orig[k.start..k.end], ids);
        let at = n_kids.iter().find(|n| rank(&n.name) > rank(&k.name)).map(|n| n.start).unwrap_or(n_close);
        inserts.push((at, frag));
    }
    // Namespace declarations on the original root that the fresh one lacks.
    let o_tag = &orig[o_root.0..o_root.1];
    let n_tag = &fresh[n_root.0..n_root.1];
    let mut extra = String::new();
    for decl in ns_decls(o_tag) {
        let key = decl.split('=').next().unwrap_or("");
        if !n_tag.contains(&format!("{key}=")) {
            extra.push(' ');
            extra.push_str(&decl);
        }
    }
    if inserts.is_empty() && extra.is_empty() {
        return fresh.to_string();
    }
    let mut out = String::with_capacity(fresh.len() + 1024);
    let tag_end = n_root.1 - if n_tag.ends_with("/>") { 2 } else { 1 };
    out.push_str(&fresh[..tag_end]);
    out.push_str(&extra);
    let mut pos = tag_end;
    inserts.sort_by_key(|i| i.0);
    for (at, frag) in inserts {
        out.push_str(&fresh[pos..at]);
        out.push_str(&frag);
        pos = at;
    }
    out.push_str(&fresh[pos..]);
    out
}

/// `xmlns:x="…"` declarations (and `mc:Ignorable`) of a start tag.
fn ns_decls(tag: &str) -> Vec<String> {
    let mut v = vec![];
    let mut rest = tag;
    while let Some(i) = [" xmlns=", " xmlns:", " mc:Ignorable="].iter().filter_map(|needle| rest.find(needle)).min() {
        let s = &rest[i + 1..];
        let Some(q1) = s.find('"') else { break };
        let Some(q2) = s[q1 + 1..].find('"') else { break };
        v.push(s[..q1 + q2 + 2].to_string());
        rest = &s[q1 + q2 + 2..];
    }
    v
}

fn merge_workbook_pr(orig: &str, fresh: &str) -> String {
    let (Some((_, original, _)), Some((_, generated, _))) = (outline(orig), outline(fresh)) else { return fresh.to_string() };
    let Some(original) = original.iter().find(|child| child.name == "workbookPr") else { return fresh.to_string() };
    let Some(generated) = generated.iter().find(|child| child.name == "workbookPr") else { return fresh.to_string() };
    let original_xml = &orig[original.start..original.end];
    let generated_xml = &fresh[generated.start..generated.end];
    let (Some((_, original_attrs)), Some((name, mut attrs))) = (start_tag_attrs(original_xml), start_tag_attrs(generated_xml)) else {
        let mut out = fresh.to_string();
        out.replace_range(generated.start..generated.end, original_xml);
        return out;
    };
    for (key, value) in original_attrs {
        if let Some((_, current)) = attrs.iter_mut().find(|(name, _)| *name == key) {
            *current = value;
        } else {
            attrs.push((key, value));
        }
    }
    let mut tag = BytesStart::new(name.as_str());
    for (key, value) in &attrs {
        tag.push_attribute((key.as_str(), value.as_str()));
    }
    let mut writer = Writer::new(Vec::new());
    if writer.write_event(Event::Empty(tag)).is_err() {
        let mut out = fresh.to_string();
        out.replace_range(generated.start..generated.end, original_xml);
        return out;
    }
    let Ok(tag) = String::from_utf8(writer.into_inner()) else {
        let mut out = fresh.to_string();
        out.replace_range(generated.start..generated.end, original_xml);
        return out;
    };
    let mut out = fresh.to_string();
    out.replace_range(generated.start..generated.end, &tag);
    out
}

fn start_tag_attrs(xml: &str) -> Option<(String, Vec<(String, String)>)> {
    let mut reader = Reader::from_str(xml);
    let event = reader.read_event().ok()?;
    let element = match event {
        Event::Start(element) | Event::Empty(element) => element,
        _ => return None,
    };
    let name = String::from_utf8_lossy(element.name().as_ref()).into_owned();
    let attrs = element.attributes().map(|attr| {
        let attr = attr.ok()?;
        Some((String::from_utf8_lossy(attr.key.as_ref()).into_owned(), attr.unescape_value().ok()?.into_owned()))
    }).collect::<Option<Vec<_>>>()?;
    Some((name, attrs))
}

fn renumber(frag: &str, ids: &HashMap<String, String>) -> String {
    let mut s = frag.to_string();
    // Two passes through placeholders so rId2→rId3 and rId3→rId4 don't chain.
    for (i, old) in ids.keys().enumerate() {
        s = s.replace(&format!("\"{old}\""), &format!("\"\u{1}{i}\u{1}\""));
    }
    for (i, old) in ids.keys().enumerate() {
        s = s.replace(&format!("\"\u{1}{i}\u{1}\""), &format!("\"{}\"", ids[old]));
    }
    s
}

/// Set the root's `name` child to `frag`: any existing `name` children are
/// removed first, then `frag` is inserted after the last child that ranks
/// no higher in `order` (`None` just removes).
pub(crate) fn set_child(xml: &str, name: &str, order: &[&str], frag: Option<&str>) -> String {
    let Some((_, kids, close)) = outline(xml) else { return xml.to_string() };
    let rank = |n: &str| order.iter().position(|o| *o == n).unwrap_or(order.len());
    let target = rank(name);
    let at = kids.iter().rev().find(|k| rank(&k.name) <= target).map(|k| k.end).or_else(|| kids.first().map(|k| k.start)).unwrap_or(close);
    let mut edits: Vec<(usize, usize, Option<&str>)> = kids.iter().filter(|k| k.name == name).map(|k| (k.start, k.end, None)).collect();
    if let Some(f) = frag {
        edits.push((at, at, Some(f)));
    }
    if edits.is_empty() {
        return xml.to_string();
    }
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(xml.len() + frag.map_or(0, str::len));
    let mut pos = 0;
    for (s, e, rep) in edits {
        out.push_str(&xml[pos..s]);
        if let Some(f) = rep {
            out.push_str(f);
        }
        pos = e;
    }
    out.push_str(&xml[pos..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xlsx_print_name_unions_preserve_scopes_attributes_and_namespaces() {
        let mut w=crate::Workbook::new("print union");w.model.rename_sheet(0,"A&B").unwrap();
        let mut pkg=Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();let part=pkg.main_part().unwrap();let mut wb=w.model.get_model().workbook.clone();
        wb.defined_names.push(crate::calc::types::DefinedName {name:"_xlnm.Print_Titles".into(),sheet_id:Some(wb.worksheets[0].sheet_id),formula:"'A&B'!$A:$B,'A&B'!$1:$2".into()});
        let xml=r#"<w:workbook xmlns:w="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><w:definedNames><w:definedName name="_xlnm.Print_Titles" localSheetId="0" hidden="1" description="keep">OLD</w:definedName><w:definedName name="Other">KEEP</w:definedName></w:definedNames><w:extLst><definedName name="_xlnm.Print_Titles" localSheetId="0">IGNORE</definedName></w:extLst></w:workbook>"#;
        pkg.put(&part,xml.as_bytes().to_vec(),None);write_print_name_unions(&mut pkg,&wb).unwrap();
        assert_eq!(pkg.text(&part).unwrap(),xml.replace(">OLD</",">&apos;A&amp;B&apos;!$A:$B,&apos;A&amp;B&apos;!$1:$2</"));
        wb.defined_names[0].formula="OLD".into();restore_print_name_unions(&pkg,&mut wb).unwrap();assert_eq!(wb.defined_names[0].formula,"'A&B'!$A:$B,'A&B'!$1:$2");
        pkg.put(&part,xml.replace("localSheetId=\"0\"","localSheetId=\"bad\"").into_bytes(),None);assert!(write_print_name_unions(&mut pkg,&wb).is_err());
        pkg.put(&part,b"<workbook/>".to_vec(),None);assert!(write_print_name_unions(&mut pkg,&wb).is_err());
        wb.defined_names.clear();write_print_name_unions(&mut pkg,&wb).unwrap();
    }
    use crate::Workbook;
    use crate::calc::types::{BorderItem, BorderStyle, Color, Style};
    use pureoffice_opc::REL;

    #[test]
    fn prefixed_border_xml_changes_only_direct_borders_and_rejects_mismatched_counts() {
        let xml = r#"<s:styleSheet xmlns:s="urn:sheet" xmlns:keep="urn:other"><s:borders count="3"><s:border diagonalUp="true" diagonalDown="0" keep:flag="yes"/><s:border keep:flag="second"><s:left style="mediumdashed" keep:edge="yes"/><s:right style="mediumdashdot"><s:color rgb="FF112233"/></s:right><s:top style="mediumdashdotdot"/><s:bottom style="slantdashdot"/><s:diagonal style="dotted"/></s:border><s:border diagonal_up="1" diagonalUp="false"/></s:borders><s:dxfs count="1"><s:dxf><s:border diagonalUp="1" diagonalDown="1"><s:left style="dotted"/></s:border></s:dxf></s:dxfs><s:extLst><keep:data/></s:extLst></s:styleSheet>"#;
        let tags = border_tags(xml).unwrap();
        assert_eq!(tags.len(), 3);
        assert_eq!((tags[0].up, tags[0].down), (Some(true), Some(false)));
        assert_eq!((tags[1].up, tags[1].down), (None, None));
        assert_eq!((tags[2].up, tags[2].down), (Some(false), None));
        let borders = [
            Border { diagonal_up: false, diagonal_down: true, ..Border::default() },
            Border { diagonal_up: true, diagonal_down: false, left: Some(BorderItem { style: BorderStyle::MediumDashed, color: Color::None }),
                right: Some(BorderItem { style: BorderStyle::MediumDashDot, color: Color::None }), top: Some(BorderItem { style: BorderStyle::MediumDashDotDot, color: Color::None }),
                bottom: Some(BorderItem { style: BorderStyle::SlantDashDot, color: Color::None }), diagonal: Some(BorderItem { style: BorderStyle::Dotted, color: Color::None }) },
            Border::default(),
        ];
        let written = write_border_styles_xml(xml, &borders).unwrap();
        let flags = border_tags(&written).unwrap();
        assert_eq!(flags.iter().map(|tag| (tag.up, tag.down)).collect::<Vec<_>>(), [(Some(false), Some(true)), (Some(true), Some(false)), (Some(false), Some(false))]);
        assert!(written.contains(r#"<s:border diagonalUp="0" diagonalDown="1" keep:flag="yes"/>"#) || written.contains(r#"<s:border keep:flag="yes" diagonalUp="0" diagonalDown="1"/>"#));
        assert!(written.contains(r#"<s:left keep:edge="yes" style="mediumDashed"/>"#));
        assert!(written.contains(r#"<s:right style="mediumDashDot"><s:color rgb="FF112233"/></s:right>"#));
        assert!(written.contains(r#"<s:top style="mediumDashDotDot"/>"#));
        assert!(written.contains(r#"<s:bottom style="slantDashDot"/>"#));
        assert!(written.contains(r#"<s:diagonal style="dotted"/>"#));
        assert!(written.contains(r#"<s:dxfs count="1"><s:dxf><s:border diagonalUp="1" diagonalDown="1"><s:left style="dotted"/></s:border></s:dxf></s:dxfs>"#));
        assert!(written.contains(r#"xmlns:s="urn:sheet" xmlns:keep="urn:other""#));
        assert!(written.contains("<keep:data/>"));
        assert!(!written.contains("diagonal_up="));
        assert!(write_border_styles_xml(xml, &borders[..2]).unwrap_err().to_string().contains("model has 2"));
        assert!(border_tags(r#"<styleSheet><borders count="2"><border/></borders></styleSheet>"#).is_err());
        assert!(border_tags(r#"<styleSheet><borders count="1"><border diagonalUp="maybe"/></borders></styleSheet>"#).is_err());
    }

    #[test]
    fn xlsx_handcrafted_standard_border_directions_survive_open_and_resave() {
        let mut w = Workbook::new("handcrafted borders");
        w.model.set_user_input(0, 1, 1, "3").unwrap();
        w.model.set_user_input(0, 1, 2, "=A1*2").unwrap();
        for i in 0..4 {
            let mut style = Style::default();
            let color = Color::Rgb(format!("#{:06X}", 0x112233 + i));
            style.border.left = Some(BorderItem { style: BorderStyle::Thin, color: color.clone() });
            style.border.diagonal = Some(BorderItem { style: BorderStyle::Double, color });
            w.model.set_selected_cell(3, i + 1).unwrap();
            w.model.on_paste_styles(&[vec![style]]).unwrap();
        }
        assert_eq!(w.model.get_model().workbook.styles.borders.len(), 5);
        let mut pkg = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let part = styles_part(&pkg).unwrap().unwrap();
        let xml = styles_xml(&pkg, &part).unwrap();
        let (_, children, _) = outline(xml).unwrap();
        let border = children.iter().find(|child| child.name == "borders").unwrap();
        let handmade = r#"<borders count="5"><border><left/><right/><top/><bottom/><diagonal/></border><border diagonalUp="1" diagonalDown="true"><left style="thin"><color rgb="FF112233"/></left><right/><top/><bottom/><diagonal style="double"><color rgb="FF112233"/></diagonal></border><border diagonalUp="true"><left style="thin"><color rgb="FF112234"/></left><right/><top/><bottom/><diagonal style="double"><color rgb="FF112234"/></diagonal></border><border diagonalDown="1"><left style="thin"><color rgb="FF112235"/></left><right/><top/><bottom/><diagonal style="double"><color rgb="FF112235"/></diagonal></border><border diagonalUp="false" diagonalDown="0"><left style="thin"><color rgb="FF112236"/></left><right/><top/><bottom/><diagonal style="double"><color rgb="FF112236"/></diagonal></border></borders>"#;
        let mut changed = xml.to_string();
        changed.replace_range(border.start..border.end, handmade);
        pkg.put(&part, changed, None);
        pkg.put("customXml/keep.xml", "<keep/>", Some("application/xml"));
        let source = Workbook::open(&pkg.write(), FileKind::Xlsx, "handcrafted").unwrap();
        let expected = [(false, false), (true, true), (true, false), (false, true), (false, false)];
        for (border, expected) in source.model.get_model().workbook.styles.borders.iter().zip(expected) {
            assert_eq!((border.diagonal_up, border.diagonal_down), expected);
        }
        assert_eq!(source.model.get_cell_style(0, 3, 1).unwrap().border.left.unwrap().color, Color::Rgb("#112233".into()));
        assert_eq!(source.model.get_cell_content(0, 1, 2).unwrap(), "=A1*2");
        assert_eq!(source.model.get_formatted_cell_value(0, 1, 2).unwrap(), "6");
        let saved = Package::read(&source.save(FileKind::Xlsx).unwrap()).unwrap();
        assert_eq!(saved.get("customXml/keep.xml"), Some(&b"<keep/>"[..]));
        let saved_xml = styles_xml(&saved, &styles_part(&saved).unwrap().unwrap()).unwrap();
        assert!(!saved_xml.contains("diagonal_up=") && !saved_xml.contains("diagonal_down="));
        assert_eq!(border_tags(saved_xml).unwrap().iter().map(|tag| (tag.up, tag.down)).collect::<Vec<_>>(), expected.map(|(up, down)| (Some(up), Some(down))));
        let reopened = Workbook::open(&saved.write(), FileKind::Xlsx, "reopened").unwrap();
        for (border, expected) in reopened.model.get_model().workbook.styles.borders.iter().zip(expected) {
            assert_eq!((border.diagonal_up, border.diagonal_down), expected);
        }
        assert_eq!(reopened.model.get_cell_content(0, 1, 2).unwrap(), "=A1*2");
        assert_eq!(reopened.model.get_formatted_cell_value(0, 1, 2).unwrap(), "6");
    }

    #[test]
    fn xlsx_handcrafted_canonical_and_legacy_border_styles_survive_xls_and_xlsx() {
        use BorderStyle as B;
        let canonical = [(B::Thin, "thin"), (B::Medium, "medium"), (B::Dotted, "dotted"), (B::Thick, "thick"), (B::Double, "double"),
            (B::MediumDashed, "mediumDashed"), (B::MediumDashDot, "mediumDashDot"), (B::MediumDashDotDot, "mediumDashDotDot"), (B::SlantDashDot, "slantDashDot")];
        let legacy = [(B::MediumDashed, "mediumdashed"), (B::MediumDashDot, "mediumdashdot"),
            (B::MediumDashDotDot, "mediumdashdotdot"), (B::SlantDashDot, "slantdashdot")];
        let mut w = Workbook::new("border names");
        w.model.set_user_input(0, 1, 1, "4").unwrap();
        w.model.set_user_input(0, 1, 2, "=A1+3").unwrap();
        for (i, (style, _)) in canonical.iter().chain(legacy.iter()).enumerate() {
            let row = 5 + i as i32 * 2;
            w.model.set_user_input(0, row, 1, "x").unwrap();
            let mut cell = Style::default();
            cell.border.left = Some(BorderItem { style: style.clone(), color: Color::Rgb(format!("#{:06X}", 0x334400 + i)) });
            w.model.set_selected_cell(row, 1).unwrap();
            w.model.on_paste_styles(&[vec![cell]]).unwrap();
        }
        let none_row = 5 + (canonical.len() + legacy.len()) as i32 * 2;
        w.model.set_user_input(0, none_row, 1, "none").unwrap();
        let mut none_cell = Style::default();
        none_cell.border.right = Some(BorderItem { style: B::Medium, color: Color::Rgb("#ABCDEF".into()) });
        w.model.set_selected_cell(none_row, 1).unwrap();
        w.model.on_paste_styles(&[vec![none_cell]]).unwrap();
        let count = 1 + canonical.len() + legacy.len() + 1;
        assert_eq!(w.model.get_model().workbook.styles.borders.len(), count);
        let mut pkg = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let part = styles_part(&pkg).unwrap().unwrap();
        let xml = styles_xml(&pkg, &part).unwrap();
        let (_, children, _) = outline(xml).unwrap();
        let table = children.iter().find(|child| child.name == "borders").unwrap();
        let mut handmade = format!("<borders count=\"{count}\"><border><left/><right/><top/><bottom/><diagonal/></border>");
        for (i, (_, name)) in canonical.iter().chain(legacy.iter()).enumerate() {
            let rgb = format!("FF{:06X}", 0x334400 + i);
            handmade.push_str(&format!("<border><left style=\"{name}\"><color rgb=\"{rgb}\"/></left><right/><top/><bottom/><diagonal/></border>"));
        }
        handmade.push_str("<border><left style=\"none\"/><right style=\"medium\"><color rgb=\"FFABCDEF\"/></right><top/><bottom/><diagonal/></border></borders>");
        let mut changed = xml.to_string();
        changed.replace_range(table.start..table.end, &handmade);
        pkg.put(&part, changed, None);
        let check = |book: &Workbook| {
            for (i, (style, _)) in canonical.iter().chain(legacy.iter()).enumerate() {
                let edge = book.model.get_cell_style(0, 5 + i as i32 * 2, 1).unwrap().border.left.unwrap();
                assert_eq!(edge.style, *style, "edge {i}");
                assert_eq!(edge.color, Color::Rgb(format!("#{:06X}", 0x334400 + i)), "color {i}");
            }
            let border = book.model.get_cell_style(0, none_row, 1).unwrap().border;
            assert!(border.left.is_none());
            assert_eq!(border.right.unwrap().color, Color::Rgb("#ABCDEF".into()));
            assert_eq!(book.model.get_cell_content(0, 1, 2).unwrap(), "=A1+3");
            assert_eq!(book.model.get_formatted_cell_value(0, 1, 2).unwrap(), "7");
        };
        let source = Workbook::open(&pkg.write(), FileKind::Xlsx, "handcrafted names").unwrap();
        check(&source);
        let xls = Workbook::open(&source.save(FileKind::Xls).unwrap(), FileKind::Xls, "xls borders").unwrap();
        check(&xls);
        let saved = Package::read(&xls.save(FileKind::Xlsx).unwrap()).unwrap();
        let saved_xml = styles_xml(&saved, &styles_part(&saved).unwrap().unwrap()).unwrap();
        for (_, name) in &canonical { assert!(saved_xml.contains(&format!("style=\"{name}\"")), "missing {name}"); }
        for (_, name) in &legacy { assert!(!saved_xml.contains(&format!("style=\"{name}\"")), "nonstandard {name}"); }
        assert!(!saved_xml.contains("style=\"none\""));
        check(&Workbook::open(&saved.write(), FileKind::Xlsx, "final borders").unwrap());
    }

    #[test]
    fn border_adapter_resolves_actual_styles_relationship_and_distinguishes_missing_from_false() {
        let w = Workbook::new("style relationship");
        let mut pkg = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let main = pkg.main_part().unwrap();
        let original = styles_part(&pkg).unwrap().unwrap();
        let renamed = "xl/custom/style-data.xml";
        let bytes = pkg.remove(&original).unwrap();
        pkg.put(renamed, bytes, Some("application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"));
        let mut rels = pkg.rels(&main);
        rels.iter_mut().find(|r| r.short_kind() == "styles").unwrap().target = renamed.into();
        pkg.set_rels(&main, &rels);
        assert_eq!(styles_part(&pkg).unwrap().as_deref(), Some(renamed));
        let xml = styles_xml(&pkg, renamed).unwrap().to_string();
        let (_, children, _) = outline(&xml).unwrap();
        let table = children.iter().find(|child| child.name == "borders").unwrap();
        let mut absent = xml.clone();
        absent.replace_range(table.start..table.end, "<borders count=\"1\"><border/></borders>");
        pkg.put(renamed, absent, None);
        let mut model = w.model.get_model().workbook.clone();
        model.styles.borders[0].diagonal_up = true;
        restore_border_styles(&pkg, &mut model).unwrap();
        assert!(model.styles.borders[0].diagonal_up);
        let mut explicit = xml;
        explicit.replace_range(table.start..table.end, "<borders count=\"1\"><border diagonalUp=\"false\" diagonalDown=\"1\"/></borders>");
        pkg.put(renamed, explicit, None);
        restore_border_styles(&pkg, &mut model).unwrap();
        assert!(!model.styles.borders[0].diagonal_up && model.styles.borders[0].diagonal_down);
        write_border_styles(&mut pkg, &model).unwrap();
        assert!(styles_xml(&pkg, renamed).unwrap().contains("diagonalUp=\"0\" diagonalDown=\"1\""));
        assert!(!pkg.has(&original));
        model.styles.borders.push(Border::default());
        assert!(restore_border_styles(&pkg, &mut model).unwrap_err().to_string().contains("imported model has 2"));
        assert!(write_border_styles(&mut pkg, &model).unwrap_err().to_string().contains("model has 2"));
    }

    /// An xlsx IronCalc can load, with a comment part, a drawing, data
    /// validation, a custom XML part and a vbaProject on top.
    fn rich() -> Vec<u8> {
        let mut w = Workbook::new("r");
        w.model.set_user_input(0, 1, 1, "42").unwrap();
        let mut p = retype(Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap(), FileKind::Xlsm);
        let main = p.main_part().unwrap();
        let sheet = sheet_parts(&p, &main)[0].1.clone();
        let xml = p.text(&sheet).unwrap();
        let xml = xml.replacen("<worksheet ", "<worksheet xmlns:x14=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\" ", 1);
        let xml = xml.replace("</worksheet>", r#"<dataValidations count="1"><dataValidation type="list" sqref="B1"><formula1>"a,b"</formula1></dataValidation></dataValidations><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/><drawing r:id="rId7"/><legacyDrawing r:id="rId8"/><extLst><ext uri="{X}"><x14:id>keep</x14:id></ext></extLst></worksheet>"#);
        p.put(&sheet, xml, None);
        p.put("xl/drawings/drawing1.xml", "<xdr:wsDr/>", Some("application/vnd.openxmlformats-officedocument.drawing+xml"));
        p.put("xl/drawings/vmlDrawing1.vml", "<xml/>", None);
        p.default_type("vml", "application/vnd.openxmlformats-officedocument.vmlDrawing");
        p.put("xl/comments1.xml", "<comments/>", Some("application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"));
        let mut rels = p.rels(&sheet);
        rels.push(Rel { id: "rId7".into(), kind: format!("{REL}/drawing"), target: "xl/drawings/drawing1.xml".into(), external: false });
        rels.push(Rel { id: "rId8".into(), kind: format!("{REL}/vmlDrawing"), target: "xl/drawings/vmlDrawing1.vml".into(), external: false });
        rels.push(Rel { id: "rId9".into(), kind: format!("{REL}/comments"), target: "xl/comments1.xml".into(), external: false });
        p.set_rels(&sheet, &rels);
        p.put("xl/vbaProject.bin", vec![1, 2, 3], Some("application/vnd.ms-office.vbaProject"));
        let mut br = p.rels(&main);
        br.push(Rel { id: next_rel_id(&br), kind: "http://schemas.microsoft.com/office/2006/relationships/vbaProject".into(), target: "xl/vbaProject.bin".into(), external: false });
        p.set_rels(&main, &br);
        p.put("customXml/item1.xml", "<keep/>", None);
        p.write()
    }

    #[test]
    fn edits_keep_unmodelled_parts() {
        let bytes = rich();
        let mut w = Workbook::open(&bytes, FileKind::Xlsm, "r").unwrap();
        w.model.set_user_input(0, 2, 1, "=A1*2").unwrap();
        w.model.evaluate();
        let out = Package::read(&w.save(FileKind::Xlsm).unwrap()).unwrap();
        let main = out.main_part().unwrap();
        let sheet = sheet_parts(&out, &main)[0].1.clone();
        let xml = out.text(&sheet).unwrap();
        for needle in ["<dataValidations", "<pageMargins", "<drawing r:id=", "<legacyDrawing r:id=", "<x14:id>keep</x14:id>", "xmlns:x14="] {
            assert!(xml.contains(needle), "{needle} missing in {xml}");
        }
        // Schema order: dataValidations before pageMargins before drawing before extLst.
        let at = |n: &str| xml.find(n).unwrap();
        assert!(at("<dataValidations") < at("<pageMargins") && at("<pageMargins") < at("<drawing ") && at("<legacyDrawing") < at("<extLst"));
        // The drawing rel id in the sheet resolves to the copied drawing.
        let id = xml.split("<drawing r:id=\"").nth(1).unwrap().split('"').next().unwrap();
        assert_eq!(out.target(&sheet, id).unwrap().target, "xl/drawings/drawing1.xml");
        assert!(out.rels(&sheet).iter().any(|r| r.short_kind() == "comments"));
        assert_eq!(out.text("xl/drawings/drawing1.xml").as_deref(), Some("<xdr:wsDr/>"));
        assert_eq!(out.text("customXml/item1.xml").as_deref(), Some("<keep/>"));
        assert_eq!(out.get("xl/vbaProject.bin"), Some(&[1u8, 2, 3][..]));
        assert_eq!(out.content_type("xl/drawings/vmlDrawing1.vml"), Some("application/vnd.openxmlformats-officedocument.vmlDrawing"));
        // And IronCalc still reads it, with the edit.
        let back = Workbook::open(&out.write(), FileKind::Xlsm, "r").unwrap();
        assert_eq!(back.model.get_formatted_cell_value(0, 2, 1).unwrap(), "84");
    }

    #[test]
    fn saving_as_xlsx_rejects_macro_removal() {
        let w = Workbook::open(&rich(), FileKind::Xlsm, "r").unwrap();
        assert!(w.save(FileKind::Xlsx).is_err());
        let out = Package::read(&w.save(FileKind::Xlsm).unwrap()).unwrap();
        assert_eq!(out.get("xl/vbaProject.bin"),Some(&[1u8,2,3][..]));
        assert_eq!(pureoffice_opc::sniff(&out.write(), "xlsm"), FileKind::Xlsm);
    }

    #[test]
    fn workbook_pr_epoch_and_unrelated_metadata_survive_merge() {
        let mut wb=Workbook::new("workbook properties");
        for (row,col,value) in [(1,1,"Date"),(2,1,"0"),(3,1,"1"),(4,1,"1462")] {
            wb.model.set_user_input(0,row,col,value).unwrap();
        }
        let fresh=wb.save(FileKind::Xlsx).unwrap();
        let mut original=Package::read(&fresh).unwrap();
        let main=original.main_part().unwrap();
        let workbook=original.text(&main).unwrap();
        let workbook=workbook.replacen(
            "<workbook ",
            "<w:workbook xmlns:w=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" xmlns:x15=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\" mc:Ignorable=\"x15\" ",
            1,
        ).replacen("</workbook>","</w:workbook>",1);
        let workbook=set_child(&workbook,"workbookPr",BOOK_ORDER,Some(
            "<w:workbookPr date1904=\"1\" codeName=\"DateBook\" filterPrivacy=\"1\"/>",
        ));
        original.put(&main,workbook,None);

        let mut generated=Package::read(&fresh).unwrap();
        let generated_xml=generated.text(&main).unwrap();
        let generated_xml=set_child(&generated_xml,"workbookPr",BOOK_ORDER,Some(
            "<workbookPr defaultThemeVersion=\"999\"/>",
        ));
        generated.put(&main,generated_xml,None);
        let merged=merge(&original,Package::read(&generated.write()).unwrap(),FileKind::Xlsx);
        let workbook=merged.text(&main).unwrap();
        for attribute in ["date1904=\"1\"","codeName=\"DateBook\"","filterPrivacy=\"1\"","defaultThemeVersion=\"999\""] {
            assert!(workbook.contains(attribute),"{attribute} missing from {workbook}");
        }
        for declaration in ["xmlns:w=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"","xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"","xmlns:x15=\"http://schemas.microsoft.com/office/spreadsheetml/2009/9/main\"","mc:Ignorable=\"x15\""] {
            assert!(workbook.contains(declaration),"{declaration} missing from {workbook}");
        }
        let sheet=merged.text("xl/worksheets/sheet1.xml").unwrap();
        for serial in ["<v>0</v>","<v>1</v>","<v>1462</v>"] {
            assert!(sheet.contains(serial),"{serial} missing from {sheet}");
        }
    }

    #[test]
    fn workbook_pr_is_restored_when_fresh_ironcalc_output_omits_it() {
        let mut wb=Workbook::new("workbook properties");
        for (row,col,value) in [(1,1,"Date"),(2,1,"0"),(3,1,"1"),(4,1,"1462")] {
            wb.model.set_user_input(0,row,col,value).unwrap();
        }
        let fresh=wb.save(FileKind::Xlsx).unwrap();
        let generated=Package::read(&fresh).unwrap();
        let main=generated.main_part().unwrap();
        let generated_xml=generated.text(&main).unwrap();
        assert!(!generated_xml.contains("<workbookPr"),"fixture requires fresh IronCalc output without workbookPr");

        let mut original=Package::read(&fresh).unwrap();
        let original_xml=original.text(&main).unwrap();
        let original_xml=set_child(&original_xml,"workbookPr",BOOK_ORDER,Some(
            "<workbookPr date1904=\"1\" codeName=\"NativeDateBook\" filterPrivacy=\"1\"/>",
        ));
        original.put(&main,original_xml,None);

        let merged=merge(&original,Package::read(&fresh).unwrap(),FileKind::Xlsx);
        let workbook=merged.text(&main).unwrap();
        for attribute in ["date1904=\"1\"","codeName=\"NativeDateBook\"","filterPrivacy=\"1\""] {
            assert!(workbook.contains(attribute),"{attribute} missing from {workbook}");
        }
        let sheet=merged.text("xl/worksheets/sheet1.xml").unwrap();
        for serial in ["<v>0</v>","<v>1</v>","<v>1462</v>"] {
            assert!(sheet.contains(serial),"{serial} missing from {sheet}");
        }
    }
}
