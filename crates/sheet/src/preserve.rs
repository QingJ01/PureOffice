//! Saving an xlsx that came from a file: IronCalc rewrites the parts it
//! models (workbook, sheets' cell data and formatting, styles, shared
//! strings), and everything else of the original package is carried over:
//! drawings and charts, comments, tables, pivots, macros, custom XML, data
//! validation, print settings, extension lists.
//!
//! Sheet XML is merged at the element level: top-level `<worksheet>` children
//! IronCalc does not write are copied from the original sheet into IronCalc's,
//! in schema order, with their relationship ids renumbered.

use pureoffice_opc::{ContentTypes, FileKind, Package, Rel, next_rel_id};
use quick_xml::Reader;
use quick_xml::events::Event;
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
    "sheetCalcPr", "sheetProtection", "protectedRanges", "scenarios", "autoFilter", "sortState", "dataConsolidate", "customSheetViews",
    "phoneticPr", "dataValidations", "printOptions", "pageMargins", "pageSetup", "headerFooter", "rowBreaks", "colBreaks",
    "customProperties", "cellWatches", "ignoredErrors", "smartTags", "drawing", "legacyDrawing", "legacyDrawingHF", "drawingHF", "picture",
    "oleObjects", "controls", "webPublishItems", "tableParts", "extLst",
];
/// CT_Workbook child order (18.2.27).
const BOOK_ORDER: &[&str] = &[
    "fileVersion", "fileSharing", "workbookPr", "workbookProtection", "bookViews", "sheets", "functionGroups", "externalReferences",
    "definedNames", "calcPr", "oleSize", "customWorkbookViews", "pivotCaches", "smartTagPr", "smartTagTypes", "webPublishing",
    "fileRecoveryPr", "webPublishObjects", "extLst",
];
const BOOK_KEEP: &[&str] = &["fileSharing", "workbookProtection", "functionGroups", "externalReferences", "oleSize", "customWorkbookViews", "pivotCaches", "smartTagPr", "smartTagTypes", "webPublishing", "fileRecoveryPr", "webPublishObjects", "extLst"];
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
pub fn retype(fresh: &[u8], kind: FileKind) -> Package {
    let mut out = Package::read(fresh).unwrap_or_default();
    let main = out.main_part().unwrap_or_else(|| "xl/workbook.xml".into());
    out.content_types.overrides.insert(main, main_type(kind).into());
    out
}

pub fn merge(orig: &Package, fresh: &[u8], kind: FileKind) -> Package {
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
        let merged = splice(&ox, &nx, BOOK_ORDER, BOOK_KEEP, &book_map);
        out.put(&n_main, merged, None);
    }

    // 3. Sheets, matched by name (IronCalc may renumber sheet parts).
    let o_sheets = sheet_parts(orig, &o_main);
    let n_sheets: HashMap<String, String> = sheet_parts(&out, &n_main).into_iter().collect();
    for (name, o_part) in o_sheets {
        let Some(n_part) = n_sheets.get(&name) else { continue };
        let map = merge_rels(orig, &o_part, &mut out, n_part, &skip_kind);
        if let (Some(ox), Some(nx)) = (orig.text(&o_part), out.text(n_part)) {
            let merged = splice(&ox, &nx, SHEET_ORDER, SHEET_KEEP, &map);
            out.put(n_part, merged, None);
        }
    }
    out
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
    if inserts.is_empty() {
        return fresh.to_string();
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
    while let Some(i) = rest.find(" xmlns:").or_else(|| rest.find(" mc:Ignorable=")) {
        let s = &rest[i + 1..];
        let Some(q1) = s.find('"') else { break };
        let Some(q2) = s[q1 + 1..].find('"') else { break };
        v.push(s[..q1 + q2 + 2].to_string());
        rest = &s[q1 + q2 + 2..];
    }
    v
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
    use crate::Workbook;
    use pureoffice_opc::REL;

    /// An xlsx IronCalc can load, with a comment part, a drawing, data
    /// validation, a custom XML part and a vbaProject on top.
    fn rich() -> Vec<u8> {
        let mut w = Workbook::new("r");
        w.model.set_user_input(0, 1, 1, "42").unwrap();
        let mut p = retype(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsm);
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
    fn saving_as_xlsx_drops_macros() {
        let w = Workbook::open(&rich(), FileKind::Xlsm, "r").unwrap();
        let out = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        assert!(!out.has("xl/vbaProject.bin"));
        assert_eq!(pureoffice_opc::sniff(&out.write(), "xlsx"), FileKind::Xlsx);
    }
}
