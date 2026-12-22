//! 切片器 for 表格: a panel of a table column's values; picking values
//! filters the table (the selection lives in the table's own autoFilter, as
//! in the spreadsheet apps). Saved as slicer + slicerCache parts, the
//! workbook / sheet extension lists, a `Slicer_…` name and a drawing anchor.
//! Pivot-table slicers and anything not recognized stay as they were.

use crate::{Workbook, charts::{self, ChartAnchor, ChartMarker, ChartRect}, preserve};
use pureoffice_opc::{Package, Rel, next_rel_id, xml::{Node, esc, parse}};

const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const X15: &str = "http://schemas.microsoft.com/office/spreadsheetml/2010/11/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const SLICER_REL: &str = "http://schemas.microsoft.com/office/2007/relationships/slicer";
const CACHE_REL: &str = "http://schemas.microsoft.com/office/2007/relationships/slicerCache";
const SLICER_CT: &str = "application/vnd.ms-excel.slicer+xml";
const CACHE_CT: &str = "application/vnd.ms-excel.slicerCache+xml";
/// Table slicers' sheet extension and workbook cache list.
const SHEET_EXT: &str = "{3A4CF648-6AED-40f4-86FF-DC5316D8AED3}";
const BOOK_EXT: &str = "{46BE6895-7355-4a93-B00E-2C351335B9C9}";
const EMU: f64 = 9525.;

#[derive(Clone, Debug, PartialEq)]
pub struct Slicer {
    pub sheet: String,
    /// Workbook-unique; also the drawing's `sle:slicer name`.
    pub name: String,
    pub caption: String,
    /// The `slicerCacheDefinition` name (also a defined name).
    pub cache: String,
    pub table: String,
    /// The column's name when the slicer was made or read; renaming the
    /// header doesn't change which column it is.
    pub column: String,
    /// The table column's id (`tableColumn id`, as the cache part keeps it):
    /// what the slicer follows through header renames and column moves.
    pub column_id: u32,
    pub anchor: ChartAnchor,
    /// The slicer part and the cache part it was read from.
    pub origin: Option<(String, String)>,
}

fn table_id_of(pkg: &Package, table: &str) -> Option<(u32, Vec<(u32, String)>)> {
    pkg.parts.iter().map(|p| p.0.as_str()).filter(|p| p.starts_with("xl/tables/")).filter_map(|p| pkg.text(p)).filter_map(|x| parse(&x)).find(|r| r.attr("name") == Some(table) || r.attr("displayName") == Some(table)).map(|r| {
        let cols = r.child("tableColumns").map(|c| c.children.iter().filter_map(|c| Some((c.attr("id")?.parse().ok()?, c.attr("name")?.to_string()))).collect()).unwrap_or_default();
        (r.attr("id").and_then(|v| v.parse().ok()).unwrap_or(0), cols)
    })
}

/// Reading: table slicer caches, the slicers that use them, their anchors.
pub(crate) fn read(pkg: &Package, x: &mut crate::ext::Ext) {
    let Some(main) = pkg.main_part() else { return };
    // cache name → (cache part, table, column)
    let mut caches = vec![];
    for rel in pkg.rels(&main).into_iter().filter(|r| r.short_kind() == "slicerCache" && !r.external) {
        let Some(root) = pkg.text(&rel.target).and_then(|t| parse(&t)) else { continue };
        let Some(tc) = root.find("tableSlicerCache") else { continue };
        let (Some(tid), Some(cid)) = (tc.attr("tableId").and_then(|v| v.parse::<u32>().ok()), tc.attr("column").and_then(|v| v.parse::<u32>().ok())) else { continue };
        let Some(t) = x.tables.iter().find(|t| t.id == tid) else { continue };
        let Some(col) = t.columns.iter().find(|c| c.id == cid) else { continue };
        caches.push((root.attr("name").unwrap_or_default().to_string(), rel.target.clone(), t.name.clone(), col.name.clone(), cid));
    }
    if caches.is_empty() { return }
    for (sheet, part) in preserve::sheet_parts(pkg, &main) {
        let drawing = charts::drawing(pkg, &part).and_then(|d| pkg.text(&d)).and_then(|t| parse(&t));
        for rel in pkg.rels(&part).into_iter().filter(|r| r.short_kind() == "slicer" && !r.external) {
            let Some(root) = pkg.text(&rel.target).and_then(|t| parse(&t)) else { continue };
            for s in root.children.iter().filter(|s| s.name == "slicer") {
                let (Some(name), Some(cache)) = (s.attr("name"), s.attr("cache")) else { continue };
                let Some(c) = caches.iter().find(|c| c.0 == cache) else { continue };
                let anchor = drawing.as_ref().and_then(|d| d.children.iter().find(|a| a.find("slicer").is_some_and(|n| n.attr("name") == Some(name)))).and_then(charts::parse_anchor);
                let Some(anchor) = anchor else { continue };
                x.slicers.push(Slicer { sheet: sheet.clone(), name: name.into(), caption: s.attr("caption").unwrap_or(name).into(), cache: cache.into(), table: c.2.clone(), column: c.3.clone(), column_id: c.4, anchor, origin: Some((rel.target.clone(), c.1.clone())) });
            }
        }
    }
}

fn anchor_xml(s: &Slicer, id: u32, rect: ChartRect) -> String {
    let e = |v: f64| (v * EMU).round().max(0.) as i64;
    let position = match s.anchor {
        ChartAnchor::TwoCell { from, to } => format!("{}{}", charts::marker_xml("from", from), charts::marker_xml("to", to)),
        _ => String::new(),
    };
    let name = esc(&s.name);
    format!(r#"<xdr:twoCellAnchor editAs="oneCell" xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">{position}<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:sle15="http://schemas.microsoft.com/office/drawing/2012/slicer" Requires="sle15"><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="{id}" name="{name}"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/drawing/2010/slicer"><sle:slicer xmlns:sle="http://schemas.microsoft.com/office/drawing/2010/slicer" name="{name}"/></a:graphicData></a:graphic></xdr:graphicFrame></mc:Choice><mc:Fallback><xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="0" name=""/><xdr:cNvSpPr><a:spLocks noTextEdit="1"/></xdr:cNvSpPr></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:prstClr val="white"/></a:solidFill><a:ln w="1"><a:solidFill><a:prstClr val="green"/></a:solidFill></a:ln></xdr:spPr><xdr:txBody><a:bodyPr vertOverflow="clip" horzOverflow="clip"/><a:lstStyle/><a:p><a:r><a:rPr lang="zh-CN" sz="1100"/><a:t>This shape represents a table slicer. 此形状代表表切片器。</a:t></a:r></a:p></xdr:txBody></xdr:sp></mc:Fallback></mc:AlternateContent><xdr:clientData/></xdr:twoCellAnchor>"#, e(rect.x), e(rect.y), e(rect.width), e(rect.height))
}

/// `<extLst>` of `xml` with the extension `uri` replaced by `ext` (or removed).
fn set_ext(xml: &str, uri: &str, ext: Option<&str>, order: &[&str]) -> String {
    let mut inner = String::new();
    if let Some(root) = parse(xml) && let Some(l) = root.child("extLst") {
        for e in &l.children { if e.attr("uri") == Some(uri) { if let Some(x) = ext { inner += x; } } else { inner += &xml[e.span.0..e.span.1]; } }
        if !l.children.iter().any(|e| e.attr("uri") == Some(uri)) && let Some(x) = ext { inner += x; }
    } else if let Some(x) = ext { inner += x; }
    preserve::set_child(xml, "extLst", order, (!inner.is_empty()).then(|| format!("<extLst>{inner}</extLst>")).as_deref())
}

/// The `r:id`s an extension's list refers to.
fn ext_ids(xml: &str, uri: &str) -> Vec<String> {
    parse(xml).and_then(|r| r.child("extLst").and_then(|l| l.children.iter().find(|e| e.attr("uri") == Some(uri)).map(ids))).unwrap_or_default()
}
fn ids(n: &Node) -> Vec<String> { let mut out: Vec<String> = n.attr("id").map(|v| vec![v.to_string()]).unwrap_or_default(); for c in &n.children { out.extend(ids(c)); } out }

fn with_r_ns(mut xml: String) -> String {
    if let Some(root) = parse(&xml) {
        let end = xml[root.span.0..].find('>').map(|i| root.span.0 + i).unwrap_or(0);
        let end = if xml[..end].ends_with('/') { end - 1 } else { end };
        if !xml[root.span.0..end].contains("xmlns:r=") { xml.insert_str(end, &format!(" xmlns:r=\"{R}\"")); }
    }
    xml
}

/// Saving: when the slicers changed, the table slicers are rewritten (pivot
/// slicers and foreign extensions are kept).
pub(crate) fn apply(pkg: &mut Package, wb: &Workbook) {
    if wb.x.slicers == wb.x_orig.slicers { return }
    let Some(main) = pkg.main_part() else { return };
    let gone: Vec<&Slicer> = wb.x_orig.slicers.iter().filter(|o| !wb.x.slicers.iter().any(|s| s.origin == o.origin && s.name == o.name && s.cache == o.cache)).collect();
    let mut book_rels = pkg.rels(&main);
    let mut book = pkg.text(&main).unwrap_or_default();
    let mut cache_ids = ext_ids(&book, BOOK_EXT);
    // Removed: their slicer elements, caches, cache relationships and names.
    for o in &gone {
        let Some((slicer_part, cache_part)) = &o.origin else { continue };
        if let Some(xml) = pkg.text(slicer_part) && let Some(root) = parse(&xml) {
            let mut x = xml.clone();
            if let Some(s) = root.children.iter().find(|s| s.name == "slicer" && s.attr("name") == Some(&o.name)) { x.replace_range(s.span.0..s.span.1, ""); }
            pkg.put(slicer_part, x, None);
        }
        if !wb.x.slicers.iter().any(|s| s.origin.as_ref().is_some_and(|x| x.1 == *cache_part)) {
            pkg.remove(cache_part);
            if let Some(r) = book_rels.iter().position(|r| r.target == *cache_part) { let id = book_rels.remove(r).id; cache_ids.retain(|i| *i != id); }
            book = remove_name(&book, &o.cache);
        }
    }
    for (sheet, part) in preserve::sheet_parts(pkg, &main) {
        let Some(mut sx) = pkg.text(&part) else { continue };
        let mut srels = pkg.rels(&part);
        let mut slicer_ids = ext_ids(&sx, SHEET_EXT);
        // Slicer parts left empty go.
        let listed: Vec<Rel> = srels.iter().filter(|r| r.short_kind() == "slicer" && slicer_ids.contains(&r.id)).cloned().collect();
        for r in &listed {
            if pkg.text(&r.target).and_then(|t| parse(&t)).is_some_and(|root| !root.children.iter().any(|s| s.name == "slicer")) {
                pkg.remove(&r.target);
                srels.retain(|x| x.id != r.id);
                slicer_ids.retain(|i| *i != r.id);
            }
        }
        let mine: Vec<&Slicer> = wb.x.slicers.iter().filter(|s| s.sheet == sheet).collect();
        let sheet_index = wb.sheet_names().iter().position(|n| *n == sheet).map(|i| i as u32);
        let draw = charts::drawing(pkg, &part);
        // Drawing anchors: drop the removed, move the moved, add the new.
        let needs_drawing = mine.iter().any(|s| s.origin.is_none()) || gone.iter().any(|g| g.sheet == sheet) || mine.iter().any(|s| wb.x_orig.slicers.iter().any(|o| o.name == s.name && o.origin == s.origin && o.anchor != s.anchor));
        if needs_drawing {
            let draw = match draw { Some(d) => d, None => { let d = charts::ensure_drawing(pkg, &part); sx = pkg.text(&part).unwrap_or(sx); srels = pkg.rels(&part); d } };
            let mut dx = pkg.text(&draw).unwrap_or_default();
            if let Some(root) = parse(&dx) {
                let mut edits = vec![];
                for a in root.children.iter().filter(|a| a.name.ends_with("Anchor")) {
                    let Some(name) = a.find("slicer").and_then(|n| n.attr("name")) else { continue };
                    if gone.iter().any(|g| g.sheet == sheet && g.name == name) { edits.push((a.span, String::new())); continue }
                    if let Some(s) = mine.iter().find(|s| s.name == name && s.origin.is_some()) && let Some(u) = charts::updated_anchor(&dx, a, s.anchor) { edits.push((a.span, u)); }
                }
                edits.sort_by_key(|e| e.0.0);
                for ((a, b), rep) in edits.into_iter().rev() { dx.replace_range(a..b, &rep); }
            }
            let mut id = parse(&dx).map(|r| charts::max_id(&r)).unwrap_or(0);
            for s in mine.iter().filter(|s| s.origin.is_none()) {
                id += 1;
                let rect = sheet_index.and_then(|i| wb.anchor_rect(i, s.anchor)).unwrap_or(ChartRect { x: 0., y: 0., width: 160., height: 200. });
                dx = charts::append(&dx, &anchor_xml(s, id, rect));
            }
            pkg.put(&draw, dx, None);
        }
        // Captions edited on recognized slicers.
        for s in mine.iter().filter(|s| s.origin.is_some()) {
            let Some(o) = wb.x_orig.slicers.iter().find(|o| o.name == s.name && o.origin == s.origin) else { continue };
            if o.caption == s.caption { continue }
            let part = &s.origin.as_ref().expect("origin").0;
            if let Some(mut xml) = pkg.text(part) && let Some(root) = parse(&xml) && let Some(el) = root.children.iter().find(|x| x.name == "slicer" && x.attr("name") == Some(&s.name)) {
                let tag_end = el.span.0 + xml[el.span.0..].find('>').unwrap_or(0);
                let tag = &xml[el.span.0..tag_end];
                let closed = tag.ends_with('/');
                let tag = crate::outline::set_attr(tag.trim_end_matches('/'), "caption", Some(esc(&s.caption)));
                xml.replace_range(el.span.0..tag_end, &format!("{tag}{}", if closed { "/" } else { "" }));
                pkg.put(part, xml, None);
            }
        }
        // New slicers: one new slicer part for the sheet, a cache each.
        let fresh: Vec<&&Slicer> = mine.iter().filter(|s| s.origin.is_none()).collect();
        if !fresh.is_empty() {
            let spart = pkg.free_name("xl/slicers", "slicer", "xml");
            let body: String = fresh.iter().map(|s| format!("<slicer name=\"{}\" cache=\"{}\" caption=\"{}\" rowHeight=\"241300\"/>", esc(&s.name), esc(&s.cache), esc(&s.caption))).collect();
            pkg.put(&spart, format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<slicers xmlns=\"{X14}\" xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" mc:Ignorable=\"x xr10\" xmlns:x=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:xr10=\"http://schemas.microsoft.com/office/spreadsheetml/2016/revision10\">{body}</slicers>"), Some(SLICER_CT));
            let rid = next_rel_id(&srels);
            srels.push(Rel { id: rid.clone(), kind: SLICER_REL.into(), target: spart, external: false });
            slicer_ids.push(rid);
            for s in fresh {
                let (tid, cols) = table_id_of(pkg, &s.table).unwrap_or((0, vec![]));
                // By id: the header may have been renamed since (the table part has the new name).
                let (cid, source) = cols.iter().find(|c| c.0 == s.column_id).or_else(|| cols.iter().find(|c| c.1 == s.column)).map_or((s.column_id, s.column.as_str()), |c| (c.0, c.1.as_str()));
                let cpart = pkg.free_name("xl/slicerCaches", "slicerCache", "xml");
                pkg.put(&cpart, format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<slicerCacheDefinition xmlns=\"{X14}\" xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" mc:Ignorable=\"x\" xmlns:x=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" name=\"{}\" sourceName=\"{}\"><extLst><x:ext uri=\"{{2F2917AC-EB37-4324-AD4E-5DD8C200BD13}}\" xmlns:x15=\"{X15}\"><x15:tableSlicerCache tableId=\"{tid}\" column=\"{cid}\"/></x:ext></extLst></slicerCacheDefinition>", esc(&s.cache), esc(source)), Some(CACHE_CT));
                let bid = next_rel_id(&book_rels);
                book_rels.push(Rel { id: bid.clone(), kind: CACHE_REL.into(), target: cpart, external: false });
                cache_ids.push(bid);
                book = add_name(&book, &s.cache);
            }
        }
        let ext = (!slicer_ids.is_empty()).then(|| format!("<ext uri=\"{SHEET_EXT}\" xmlns:x15=\"{X15}\"><x14:slicerList xmlns:x14=\"{X14}\">{}</x14:slicerList></ext>", slicer_ids.iter().map(|i| format!("<x14:slicer r:id=\"{i}\"/>")).collect::<String>()));
        if ext.is_some() || sx.contains(SHEET_EXT) { sx = with_r_ns(set_ext(&sx, SHEET_EXT, ext.as_deref(), preserve::SHEET_ORDER)); }
        pkg.put(&part, sx, None);
        pkg.set_rels(&part, &srels);
    }
    let ext = (!cache_ids.is_empty()).then(|| format!("<ext uri=\"{BOOK_EXT}\" xmlns:x15=\"{X15}\"><x15:slicerCaches xmlns:x14=\"{X14}\">{}</x15:slicerCaches></ext>", cache_ids.iter().map(|i| format!("<x14:slicerCache r:id=\"{i}\"/>")).collect::<String>()));
    if ext.is_some() || book.contains(BOOK_EXT) { book = with_r_ns(set_ext(&book, BOOK_EXT, ext.as_deref(), preserve::BOOK_ORDER)); }
    pkg.put(&main, book, None);
    pkg.set_rels(&main, &book_rels);
}

fn add_name(book: &str, name: &str) -> String {
    if book.contains(&format!("<definedName name=\"{}\"", esc(name))) { return book.to_string() }
    let el = format!("<definedName name=\"{}\">#N/A</definedName>", esc(name));
    match book.find("</definedNames>") {
        Some(i) => format!("{}{el}{}", &book[..i], &book[i..]),
        None => preserve::set_child(book, "definedNames", preserve::BOOK_ORDER, Some(&format!("<definedNames>{el}</definedNames>"))),
    }
}

fn remove_name(book: &str, name: &str) -> String {
    let Some(root) = parse(book) else { return book.to_string() };
    let Some(names) = root.child("definedNames") else { return book.to_string() };
    let Some(n) = names.children.iter().find(|n| n.attr("name") == Some(name)) else { return book.to_string() };
    let mut out = book.to_string();
    out.replace_range(n.span.0..n.span.1, "");
    if names.children.len() == 1 && let Some(r) = parse(&out) && let Some(d) = r.child("definedNames") { out.replace_range(d.span.0..d.span.1, ""); }
    out
}

/// Numbers by value, then text, then blanks: one order for a column that mixes
/// them (sorting by an order that isn't one can panic).
fn slicer_order(x: &str, y: &str) -> std::cmp::Ordering {
    let rank = |s: &str| match s.parse::<f64>() { Ok(n) => (0, n), _ => (1 + s.is_empty() as u8, 0.) };
    let (a, b) = (rank(x), rank(y));
    a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then_with(|| x.cmp(y))
}

impl Workbook {
    pub fn slicers_on(&self, sheet: u32) -> Vec<(usize, &Slicer)> {
        let Some(name) = self.sheet_name(sheet) else { return vec![] };
        self.x.slicers.iter().enumerate().filter(|(_, s)| s.sheet == name).collect()
    }

    /// 插入切片器 for a table column, beside the table.
    pub fn add_slicer(&mut self, sheet: u32, table: usize, column: &str, nth: usize) -> Result<usize, String> {
        let t = self.x.tables.get(table).ok_or("no table")?.clone();
        let column_id = t.columns.iter().find(|c| c.name == column).ok_or("no column")?.id;
        let names: Vec<String> = self.x.slicers.iter().map(|s| s.name.clone()).chain(self.defined_names().into_iter().map(|d| d.0)).collect();
        let base: String = column.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
        let name = (1..).map(|i| if i == 1 { base.clone() } else { format!("{base} {i}") }).find(|n| !self.x.slicers.iter().any(|s| s.name == *n)).unwrap_or_default();
        let cache = (1..).map(|i| if i == 1 { format!("Slicer_{base}") } else { format!("Slicer_{base}{i}") }).find(|n| !names.iter().any(|x| x.eq_ignore_ascii_case(n))).unwrap_or_default();
        let (x, y) = self.cell_origin(sheet, t.range.0, t.range.3 + 2).ok_or("no position")?;
        let rect = ChartRect { x: x + nth as f64 * 24., y: y + nth as f64 * 24., width: 180., height: 240. };
        let zero = ChartMarker { row: 0, col: 0, row_off: 0, col_off: 0 };
        let anchor = self.rect_anchor(sheet, ChartAnchor::TwoCell { from: zero, to: zero }, rect).ok_or("no position")?;
        self.x.slicers.push(Slicer { sheet: t.sheet.clone(), name: name.clone(), caption: column.to_string(), cache, table: t.name, column: column.to_string(), column_id, anchor, origin: None });
        Ok(self.x.slicers.len() - 1)
    }

    /// Slicers go with their table column (deleted, or the table converted to a range).
    pub(crate) fn drop_orphan_slicers(&mut self) {
        let tables = &self.x.tables;
        self.x.slicers.retain(|s| tables.iter().any(|t| t.name == s.table && t.columns.iter().any(|c| c.id == s.column_id)));
    }

    pub fn remove_slicer(&mut self, i: usize) -> bool { if i < self.x.slicers.len() { self.x.slicers.remove(i); true } else { false } }

    pub fn slicer_rect(&self, i: usize) -> Option<ChartRect> { let s = self.x.slicers.get(i)?; let sheet = self.sheet_names().iter().position(|n| *n == s.sheet)? as u32; self.anchor_rect(sheet, s.anchor) }

    pub fn set_slicer_rect(&mut self, i: usize, rect: ChartRect) -> bool {
        let Some(s) = self.x.slicers.get(i) else { return false };
        let Some(sheet) = self.sheet_names().iter().position(|n| *n == s.sheet) else { return false };
        match self.rect_anchor(sheet as u32, s.anchor, rect) { Some(a) => { self.x.slicers[i].anchor = a; true } None => false }
    }

    /// The table, sheet column and the (value, picked) buttons of a slicer.
    pub fn slicer_items(&self, i: usize) -> Option<(usize, i32, Vec<(String, bool)>)> {
        let s = self.x.slicers.get(i)?;
        let (ti, t) = self.x.tables.iter().enumerate().find(|(_, t)| t.name == s.table)?;
        let sheet = self.sheet_names().iter().position(|n| *n == t.sheet)? as u32;
        let k = t.columns.iter().position(|c| c.id == s.column_id)?;
        let col = t.range.1 + k as i32;
        let (a, b) = t.data_rows();
        let mut values: Vec<String> = (a..=b).map(|r| self.model.get_formatted_cell_value(sheet, r, col).unwrap_or_default()).collect();
        values.sort_by(|x, y| slicer_order(x, y));
        values.dedup();
        let picked = t.filter.as_ref().and_then(|f| f.cols.iter().find_map(|c| match c { crate::FilterCol::Values { col: id, values } if *id == k as u32 => Some(values.clone()), _ => None }));
        Some((ti, col, values.into_iter().map(|v| { let on = picked.as_ref().is_none_or(|p| p.contains(&v)); (v, on) }).collect()))
    }

    /// Picks `value` on a slicer: alone, or toggled with the others (`add`);
    /// `None` clears the filter.
    pub fn slicer_pick(&mut self, i: usize, value: Option<&str>, add: bool) -> Result<(), String> {
        let (ti, col, items) = self.slicer_items(i).ok_or("no slicer")?;
        let t = &self.x.tables[ti];
        let sheet = self.sheet_names().iter().position(|n| *n == t.sheet).ok_or("no sheet")? as u32;
        if t.filter.is_none() { self.set_table_flag(ti, crate::tables::TableFlag::Filter, true, "")?; }
        let mut set: std::collections::HashSet<String> = match value {
            None => Default::default(),
            Some(v) if add => { let mut s: std::collections::HashSet<String> = items.iter().filter(|x| x.1).map(|x| x.0.clone()).collect(); if !s.remove(v) { s.insert(v.to_string()); } s }
            Some(v) => [v.to_string()].into_iter().collect(),
        };
        if set.len() == items.len() { set.clear(); }
        let keep_sheet = self.model.get_selected_sheet();
        let _ = self.model.set_selected_sheet(sheet);
        let prev = self.filter_table.replace(self.x.tables[ti].name.clone());
        let r = self.filter_values(col, (!set.is_empty()).then_some(set));
        self.filter_table = prev;
        let _ = self.model.set_selected_sheet(keep_sheet);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::FileKind;

    fn book() -> Workbook {
        let mut wb = Workbook::new("slicers");
        for (r, row) in [["地区", "金额"], ["东", "10"], ["西", "20"], ["东", "30"], ["北", "5"]].iter().enumerate() { for (c, v) in row.iter().enumerate() { wb.model.set_user_input(0, r as i32 + 1, c as i32 + 1, v).unwrap(); } }
        wb.model.evaluate();
        wb.create_table(0, (1, 1, 5, 2), true, "TableStyleMedium2", "表", "列").unwrap();
        wb
    }

    #[test]
    fn table_slicers_filter_and_round_trip() {
        let mut wb = book();
        let i = wb.add_slicer(0, 0, "地区", 0).unwrap();
        assert_eq!(wb.slicer_items(i).unwrap().2, [("东".into(), true), ("北".into(), true), ("西".into(), true)]);
        wb.slicer_pick(i, Some("东"), false).unwrap();
        assert_eq!((2..=5).map(|r| wb.model.get_model().is_row_hidden(0, r).unwrap()).collect::<Vec<_>>(), [false, true, false, true]);
        wb.slicer_pick(i, Some("北"), true).unwrap();
        assert_eq!(wb.slicer_items(i).unwrap().2.iter().filter(|x| x.1).count(), 2);
        let bytes = wb.save(FileKind::Xlsx).unwrap();
        let pkg = Package::read(&bytes).unwrap();
        let book_xml = pkg.text("xl/workbook.xml").unwrap();
        assert!(book_xml.contains(BOOK_EXT) && book_xml.contains("<definedName name=\"Slicer_地区\">#N/A</definedName>"), "{book_xml}");
        let cache = pkg.text("xl/slicerCaches/slicerCache1.xml").unwrap();
        assert!(cache.contains("<x15:tableSlicerCache tableId=\"1\" column=\"1\"/>") && cache.contains("sourceName=\"地区\""), "{cache}");
        assert!(pkg.text("xl/slicers/slicer1.xml").unwrap().contains("<slicer name=\"地区\" cache=\"Slicer_地区\" caption=\"地区\""));
        let sheet = pkg.text("xl/worksheets/sheet1.xml").unwrap();
        assert!(sheet.contains(SHEET_EXT) && sheet.contains("<x14:slicer r:id="), "{sheet}");
        assert!(pkg.text("xl/drawings/drawing1.xml").unwrap().contains("<sle:slicer xmlns:sle=\"http://schemas.microsoft.com/office/drawing/2010/slicer\" name=\"地区\"/>"));
        assert_eq!(pkg.content_type("xl/slicerCaches/slicerCache1.xml"), Some(CACHE_CT));
        let mut back = Workbook::open(&bytes, FileKind::Xlsx, "slicers").unwrap();
        assert_eq!(back.x.slicers.len(), 1);
        let s = &back.x.slicers[0];
        assert_eq!((s.name.as_str(), s.cache.as_str(), s.table.as_str(), s.column.as_str(), s.anchor), ("地区", "Slicer_地区", "表1", "地区", wb.x.slicers[0].anchor));
        assert_eq!(back.slicer_items(0).unwrap().2.iter().filter(|x| x.1).map(|x| x.0.as_str()).collect::<Vec<_>>(), ["东", "北"]);
        // Unchanged: byte for byte; moved: the anchor only; removed: every piece.
        let again = Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap();
        assert_eq!(again.text("xl/slicers/slicer1.xml"), pkg.text("xl/slicers/slicer1.xml"));
        assert!(again.text("xl/workbook.xml").unwrap().contains("Slicer_地区"), "the cache's defined name survives a plain save");
        let r = back.slicer_rect(0).unwrap();
        assert!(back.set_slicer_rect(0, ChartRect { x: r.x + 90., ..r }));
        let moved = Workbook::open(&back.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "slicers").unwrap();
        assert!((moved.slicer_rect(0).unwrap().x - r.x - 90.).abs() < 1.);
        back.remove_slicer(0);
        let gone = Package::read(&back.save(FileKind::Xlsx).unwrap()).unwrap();
        assert!(!gone.has("xl/slicerCaches/slicerCache1.xml") && !gone.has("xl/slicers/slicer1.xml"));
        let book_xml = gone.text("xl/workbook.xml").unwrap();
        assert!(!book_xml.contains(BOOK_EXT) && !book_xml.contains("Slicer_"), "{book_xml}");
        assert!(!gone.text("xl/worksheets/sheet1.xml").unwrap().contains(SHEET_EXT));
        assert!(!gone.text("xl/drawings/drawing1.xml").unwrap().contains("sle:slicer"));
        assert!(wb.compatibility_report(FileKind::Xls).issues.iter().any(|i| i.code == "sheet.slicers"));
    }

    #[test]
    fn slicers_share_the_drawing_with_pictures_and_move_with_rows() {
        let mut wb = book();
        let pic = wb.add_shape(0, crate::drawings::ShapeKind::Rect).unwrap();
        wb.add_slicer(0, 0, "地区", 0).unwrap();
        let before = wb.slicer_rect(0).unwrap();
        wb.insert_rows_at(0, 1, 2).unwrap();
        let after = wb.slicer_rect(0).unwrap();
        assert!(after.y > before.y, "{before:?} → {after:?}");
        let back = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "slicers").unwrap();
        assert_eq!((back.x.slicers.len(), back.x.drawings.len()), (1, 1));
        assert_eq!(back.x.slicers[0].anchor, wb.x.slicers[0].anchor);
        // Editing the picture keeps the slicer's anchor in the shared drawing.
        let mut back = back;
        let r = back.drawing_rect(&back.x.drawings[pic].clone()).unwrap();
        back.set_drawing_rect(pic, ChartRect { x: r.x + 40., ..r }).unwrap();
        let again = Workbook::open(&back.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "slicers").unwrap();
        assert_eq!((again.x.slicers.len(), again.x.drawings.len()), (1, 1));
        assert!(again.slicer_items(0).is_some());
    }

    /// Numbers and text in one column have one order (sorting used to panic).
    #[test]
    fn slicer_values_that_mix_numbers_and_text_sort() {
        let mut wb = Workbook::new("mixed");
        wb.model.set_user_input(0, 1, 1, "编号").unwrap();
        for r in 0..120i32 {
            let v = match r % 6 { 0 => format!("{r}a"), 1 => r.to_string(), 2 => format!("'{}", r % 7), 3 => String::new(), 4 => format!("-{r}"), _ => format!("甲{r}") };
            wb.model.set_user_input(0, r + 2, 1, &v).unwrap();
        }
        wb.model.set_user_input(0, 122, 1, "完").unwrap();
        wb.create_table(0, (1, 1, 122, 1), true, "TableStyleMedium2", "表", "列").unwrap();
        let i = wb.add_slicer(0, 0, "编号", 0).unwrap();
        let got: Vec<String> = wb.slicer_items(i).unwrap().2.into_iter().map(|x| x.0).collect();
        let numbers: Vec<f64> = got.iter().map_while(|v| v.parse().ok()).collect();
        assert!(numbers.len() > 40 && numbers.is_sorted() && got[numbers.len()..].iter().all(|v| v.parse::<f64>().is_err()), "{got:?}");
        assert!(got.iter().collect::<std::collections::HashSet<_>>().len() == got.len());
        let sort = |v: &[&str]| { let mut v: Vec<String> = v.iter().map(|s| s.to_string()).collect(); v.sort_by(|x, y| slicer_order(x, y)); v };
        assert_eq!(sort(&["1a", "", "10", "2", "1.0", "b", "1", "-3"]), ["-3", "1", "1.0", "2", "10", "1a", "b", ""]);
        // Whatever the three values are, their order is an order.
        let v = ["2", "10", "1a", "", "inf", "NaN", "-0", "0", "甲"];
        for a in v { for b in v { for c in v {
            assert_eq!(slicer_order(a, b), slicer_order(b, a).reverse());
            if slicer_order(a, b).is_le() && slicer_order(b, c).is_le() { assert!(slicer_order(a, c).is_le(), "{a} {b} {c}"); }
        } } }
    }

    #[test]
    fn a_slicer_keeps_its_column_through_header_renames_and_column_moves() {
        let mut wb = book();
        wb.add_slicer(0, 0, "金额", 0).unwrap();
        let values = |wb: &Workbook| wb.slicer_items(0).map(|x| x.2.into_iter().map(|v| v.0).collect::<Vec<_>>());
        // Rename the header, then insert a table column before it (which refreshes the names).
        wb.model.set_user_input(0, 1, 2, "收入").unwrap();
        wb.model.insert_columns(0, 2, 1).unwrap();
        wb.x_adjust(0, false, 2, 1, true);
        assert_eq!(wb.x.tables[0].columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["地区", "Column2", "收入"]);
        assert_eq!(values(&wb).unwrap(), ["5", "10", "20", "30"]);
        let pkg = Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap();
        let cache = pkg.text("xl/slicerCaches/slicerCache1.xml").unwrap();
        let table = pkg.text("xl/tables/table1.xml").unwrap();
        assert!(table.contains("<tableColumn id=\"2\" name=\"收入\""), "{table}");
        assert!(cache.contains("column=\"2\"") && cache.contains("sourceName=\"收入\""), "{cache}");
        let back = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "slicers").unwrap();
        assert_eq!(values(&back).unwrap(), ["5", "10", "20", "30"], "still 金额's values, not the first column's");
        // Deleting its column takes the slicer with it; an unrelated one stays.
        wb.add_slicer(0, 0, "地区", 1).unwrap();
        wb.model.delete_columns(0, 3, 1).unwrap();
        wb.x_adjust(0, false, 3, 1, false);
        assert_eq!(wb.x.slicers.iter().map(|s| s.column.as_str()).collect::<Vec<_>>(), ["地区"]);
    }
}
