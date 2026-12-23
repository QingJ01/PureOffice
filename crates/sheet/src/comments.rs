//! 批注 (legacy cell notes). IronCalc reads comment text but never writes
//! comments, so the editable copy lives on the [`Workbook`] keyed by sheet
//! name like filters and validations. Unedited sheets keep the source
//! package's comments and VML parts through the preservation merge; sheets
//! in `comments_dirty` are rewritten by [`apply`]. Sheets that also carry
//! threaded comments stay read-only (`comments_locked`): their legacy notes
//! are placeholders Excel regenerates from the threads.
//!
//! On disk a note is two things: an entry in the sheet's comments part (cell,
//! author, rich text) and a hidden text-box shape in the sheet's legacy VML
//! drawing (`<legacyDrawing>`), which also holds form controls we keep.

use crate::preserve::{SHEET_ORDER, set_child};
use crate::{Error, Source, Workbook};
use pureoffice_opc::{Package, REL, Rel, esc, next_rel_id, rels_name};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::collections::{HashMap, HashSet, hash_map::Entry};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const COMMENTS_CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml";
const VML_CT: &str = "application/vnd.openxmlformats-officedocument.vmlDrawing";
const VML_NS: [(&str, &str); 3] = [("v", "urn:schemas-microsoft-com:vml"), ("o", "urn:schemas-microsoft-com:office:office"), ("x", "urn:schemas-microsoft-com:office:excel")];
/// Excel's note box (text box shape type 202), declared once per drawing.
const SHAPETYPE: &str = r#"<v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"><v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype>"#;

#[derive(Clone, Debug, PartialEq)]
pub struct CellComment {
    pub row: i32,
    pub column: i32,
    pub author: String,
    pub text: String,
    /// The source `<text>` element's inner XML (rich runs), kept verbatim
    /// until the text is edited.
    pub raw: Option<String>,
}

/// Comments per sheet name, and the sheets whose notes are read-only: those
/// with threaded comments, and those whose comments part breaks off (it is
/// kept as it is rather than rewritten from what could be read).
pub(crate) fn read(pkg: &Package) -> (HashMap<String, Vec<CellComment>>, HashSet<String>) {
    let (mut all, mut locked) = (HashMap::new(), HashSet::new());
    let Some(main) = pkg.main_part() else { return (all, locked) };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let rels = pkg.rels(&part);
        if rels.iter().any(|r| r.short_kind() == "threadedComment") { locked.insert(name.clone()); }
        let Some(xml) = rels.iter().find(|r| is_comments(r)).and_then(|r| pkg.text(&r.target)) else { continue };
        let (list, complete) = parse(&xml);
        if !complete { locked.insert(name.clone()); }
        if !list.is_empty() { all.insert(name, list); }
    }
    (all, locked)
}

/// After the preservation merge: rewrite the comments and VML parts of the
/// sheets in `wb.comments_dirty` (creating or removing them as needed).
/// Sheets with threaded comments are never touched.
pub(crate) fn apply(pkg: &mut Package, wb: &Workbook) -> Result<(), Error> {
    let Some(main) = pkg.main_part() else { return Ok(()) };
    // Without a source package nothing was merged: every sheet's notes are new.
    let all = !matches!(wb.source, Source::Ooxml(_));
    for (name, sheet) in crate::preserve::sheet_parts(pkg, &main) {
        if wb.comments_locked.contains(&name) || !(wb.comments_dirty.contains(&name) || all && wb.comments.contains_key(&name)) { continue }
        if pkg.rels(&sheet).iter().any(|r| r.short_kind() == "threadedComment") { continue }
        let list = wb.comments.get(&name).map(Vec::as_slice).unwrap_or_default();
        write_sheet(pkg, &sheet, list).map_err(|e| Error::Corrupt(format!("notes on sheet {name}: {e}")))?;
    }
    Ok(())
}

fn is_comments(r: &Rel) -> bool { !r.external && r.short_kind() == "comments" }

/// The notes of a comments part, sorted by cell, and false when the XML
/// breaks off (the notes read before that are returned). Entries without a
/// usable cell, and second notes on a cell, are skipped.
fn parse(xml: &str) -> (Vec<CellComment>, bool) {
    #[derive(Default)]
    struct Note { cell: Option<(i32, i32)>, author: Option<usize>, text: String, raw: Option<String> }
    let open = |e: &BytesStart| {
        let mut n = Note::default();
        for a in e.attributes().flatten() {
            let v = a.unescape_value().map(|v| v.into_owned()).unwrap_or_default();
            match a.key.local_name().as_ref() { b"ref" => n.cell = cell(&v), b"authorId" => n.author = v.trim().parse().ok(), _ => {} }
        }
        n
    };
    let mut r = Reader::from_str(xml);
    let (mut authors, mut found) = (vec![], vec![]);
    let (mut author, mut note): (Option<String>, Option<Note>) = (None, None);
    // Inside <text>: where its content starts and whether it uses prefixed
    // names (then it would not read the same under our root, so it is not
    // kept verbatim); <t> inside phonetic runs is not part of the text.
    let mut text: Option<(usize, bool)> = None;
    let (mut phonetic, mut in_t, mut depth) = (0u32, false, 0usize);
    let complete = loop {
        let before = r.buffer_position() as usize;
        let Ok(ev) = r.read_event() else { break false };
        let after = r.buffer_position() as usize;
        match ev {
            Event::Start(e) => {
                depth += 1;
                let name = e.local_name();
                if let Some((_, foreign)) = &mut text {
                    *foreign |= prefixed(&e);
                    match name.as_ref() { b"rPh" => phonetic += 1, b"t" => in_t = phonetic == 0, _ => {} }
                } else {
                    match name.as_ref() {
                        b"author" if note.is_none() => author = Some(String::new()),
                        b"comment" => note = Some(open(&e)),
                        b"text" if note.is_some() => { text = Some((after, false)); (phonetic, in_t) = (0, false); }
                        _ => {}
                    }
                }
            }
            Event::Empty(e) => {
                if let Some((_, foreign)) = &mut text { *foreign |= prefixed(&e); continue }
                match e.local_name().as_ref() {
                    b"author" if note.is_none() => authors.push(String::new()),
                    b"comment" => found.push(open(&e)),
                    b"text" => if let Some(n) = &mut note { n.raw = Some(String::new()); },
                    _ => {}
                }
            }
            Event::Text(t) => {
                let s = t.unescape().map(|s| s.into_owned()).unwrap_or_else(|_| String::from_utf8_lossy(&t).into_owned());
                if let Some(a) = &mut author { a.push_str(&s) } else if text.is_some() && in_t && let Some(n) = &mut note { n.text.push_str(&s) }
            }
            Event::CData(t) => {
                let s = String::from_utf8_lossy(&t);
                if let Some(a) = &mut author { a.push_str(&s) } else if text.is_some() && in_t && let Some(n) = &mut note { n.text.push_str(&s) }
            }
            Event::End(e) => {
                let Some(d) = depth.checked_sub(1) else { break false };
                depth = d;
                match (e.local_name().as_ref(), text) {
                    (b"text", Some((start, foreign))) => {
                        if let Some(n) = &mut note { n.raw = (!foreign).then(|| xml[start..before].to_string()); }
                        text = None;
                    }
                    (b"t", Some(_)) => in_t = false,
                    (b"rPh", Some(_)) => phonetic = phonetic.saturating_sub(1),
                    (b"author", None) => if let Some(a) = author.take() { authors.push(a) },
                    (b"comment", None) => if let Some(n) = note.take() { found.push(n) },
                    _ => {}
                }
            }
            // An unclosed element at the end: the part was cut off.
            Event::Eof => break depth == 0,
            _ => {}
        }
    };
    let mut seen = HashSet::new();
    let mut list: Vec<CellComment> = found.into_iter().filter_map(|n| {
        let (row, column) = n.cell.filter(|c| seen.insert(*c))?;
        let author = n.author.and_then(|i| authors.get(i)).map(|a| unxstr(a)).unwrap_or_default();
        Some(CellComment { row, column, author, text: unxstr(&n.text).replace("\r\n", "\n").replace('\r', "\n"), raw: n.raw })
    }).collect();
    list.sort_by_key(|c| (c.row, c.column));
    (list, complete)
}

/// Markup that depends on namespace declarations outside the `<text>` element.
fn prefixed(e: &BytesStart) -> bool {
    e.name().as_ref().contains(&b':') || e.attributes().with_checks(false).flatten().any(|a| { let k = a.key.as_ref(); k == b"xmlns" || k.contains(&b':') && !k.starts_with(b"xml:") })
}

/// `B2` (or the first cell of `B2:C3`, `$` ok) → (row, column), 1-based, on the grid.
fn cell(s: &str) -> Option<(i32, i32)> {
    let s = s.split(':').next()?.trim().replace('$', "");
    let (letters, digits) = s.split_at(s.find(|ch: char| ch.is_ascii_digit())?);
    if !(1..=3).contains(&letters.len()) || !letters.bytes().all(|b| b.is_ascii_alphabetic()) || digits.len() > 7 || !digits.bytes().all(|b| b.is_ascii_digit()) { return None }
    let column = letters.bytes().fold(0, |c, b| c * 26 + (b.to_ascii_uppercase() - b'A' + 1) as i32);
    let row = digits.parse().ok()?;
    ((1..=1_048_576).contains(&row) && (1..=16_384).contains(&column)).then_some((row, column))
}

/// ST_Xstring: `_xHHHH_` stands for a character (how Excel writes control
/// characters; a literal `_x` sequence is written with its `_` as `_x005F_`).
fn unxstr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("_x") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match escape_at(tail).and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32) {
            Some(ch) => { out.push(ch); rest = &tail[7..]; }
            None => { out.push('_'); rest = &tail[1..]; }
        }
    }
    out.push_str(rest);
    out
}

/// The hex digits when `s` starts with an `_xHHHH_` escape.
fn escape_at(s: &str) -> Option<&str> {
    (s.starts_with("_x") && s.as_bytes().get(6) == Some(&b'_')).then(|| s.get(2..6)).flatten().filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The inverse of [`unxstr`] for text going into a `<t>` or `<author>`.
fn xstr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, ch) in s.char_indices() {
        if ch == '_' && escape_at(&s[i..]).is_some() || ch < ' ' && ch != '\t' && ch != '\n' || matches!(ch, '\u{FFFE}' | '\u{FFFF}') {
            out.push_str(&format!("_x{:04X}_", ch as u32));
        } else {
            out.push(ch);
        }
    }
    out
}

fn comments_xml(list: &[CellComment]) -> String {
    let (mut ids, mut authors) = (HashMap::new(), String::new());
    for c in list {
        let n = ids.len();
        if let Entry::Vacant(v) = ids.entry(c.author.as_str()) { v.insert(n); authors.push_str(&format!("<author>{}</author>", esc(&xstr(&c.author)))); }
    }
    let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<comments xmlns=\"{MAIN}\"><authors>{authors}</authors><commentList>");
    for c in list {
        // IronCalc's reader takes every <t> to have text, so an empty note has none.
        let text = match &c.raw { Some(raw) => raw.clone(), None if c.text.is_empty() => String::new(), None => format!("<t xml:space=\"preserve\">{}</t>", esc(&xstr(&c.text))) };
        s.push_str(&format!("<comment ref=\"{}{}\" authorId=\"{}\"><text>{text}</text></comment>", crate::column_name(c.column), c.row, ids[c.author.as_str()]));
    }
    s.push_str("</commentList></comments>");
    s
}

/// Rewrite one sheet's comments part and the notes in its legacy drawing.
fn write_sheet(pkg: &mut Package, sheet: &str, list: &[CellComment]) -> Result<(), String> {
    let Some(source) = pkg.text(sheet) else { return Ok(()) };
    let (mut xml, before) = (source.clone(), pkg.rels(sheet));
    let mut rels = before.clone();
    // The drawing `<legacyDrawing>` names (`<legacyDrawingHF>` uses the same relationship type).
    let legacy = legacy_drawing(&xml);
    let vml = legacy.as_ref().and_then(|id| rels.iter().find(|r| r.id == *id && !r.external && r.short_kind() == "vmlDrawing")).map(|r| r.target.clone());
    if list.is_empty() {
        for r in rels.iter().filter(|r| is_comments(r)) { pkg.remove(&r.target); pkg.remove(&rels_name(&r.target)); }
        rels.retain(|r| !is_comments(r));
    } else {
        let part = match rels.iter().find(|r| is_comments(r)) {
            Some(r) => r.target.clone(),
            None => {
                // Under xl/ like Excel's: IronCalc resolves the target as `../…`.
                let part = pkg.free_name("xl", "comments", "xml");
                rels.push(Rel { id: next_rel_id(&rels), kind: format!("{REL}/comments"), target: part.clone(), external: false });
                part
            }
        };
        pkg.put(&part, comments_xml(list), Some(COMMENTS_CT));
    }
    match vml {
        Some(part) if pkg.has(&part) => {
            let bytes = pkg.get(&part).unwrap_or_default().to_vec();
            let (out, drawn) = notes_vml(&bytes, list, &others(pkg, &part)).ok_or("unreadable VML drawing")?;
            if drawn {
                if out != bytes { pkg.put(&part, out, None); }
            } else {
                // Nothing left to draw: the drawing goes, with its reference.
                pkg.remove(&part);
                pkg.remove(&rels_name(&part));
                rels.retain(|r| Some(&r.id) != legacy.as_ref());
                xml = set_child(&xml, "legacyDrawing", SHEET_ORDER, None);
            }
        }
        part if !list.is_empty() => {
            let referenced = part.is_some();
            let part = part.unwrap_or_else(|| pkg.free_name("xl/drawings", "vmlDrawing", "vml"));
            pkg.default_type("vml", VML_CT);
            let ct = (pkg.content_type(&part) != Some(VML_CT)).then_some(VML_CT);
            let vml = fresh_vml(list, &others(pkg, &part));
            pkg.put(&part, vml, ct);
            if !referenced {
                let id = next_rel_id(&rels);
                rels.push(Rel { id: id.clone(), kind: format!("{REL}/vmlDrawing"), target: part, external: false });
                xml = set_child(&with_r_ns(&xml), "legacyDrawing", SHEET_ORDER, Some(&format!(r#"<legacyDrawing r:id="{id}"/>"#)));
            }
        }
        _ => {}
    }
    if rels != before { pkg.set_rels(sheet, &rels); }
    if xml != source { pkg.put(sheet, xml, None); }
    Ok(())
}

/// The relationship id of the sheet's `<legacyDrawing>` (its notes' VML).
fn legacy_drawing(xml: &str) -> Option<String> {
    if !xml.contains("legacyDrawing") { return None }
    let mut r = Reader::from_str(xml);
    let mut depth = 0usize;
    loop {
        let (e, empty) = match r.read_event().ok()? {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::End(_) => { depth = depth.checked_sub(1)?; continue }
            Event::Eof => return None,
            _ => continue,
        };
        if depth == 1 && e.local_name().as_ref() == b"legacyDrawing" {
            return e.attributes().flatten().find(|a| a.key.local_name().as_ref() == b"id").and_then(|a| a.unescape_value().ok()).map(|v| v.into_owned());
        }
        if !empty { depth += 1; }
    }
}

/// `xml` with the relationships namespace declared on its root.
fn with_r_ns(xml: &str) -> String {
    let mut r = Reader::from_str(xml);
    loop {
        let before = r.buffer_position() as usize;
        match r.read_event() {
            Ok(Event::Start(_)) => {
                let end = r.buffer_position() as usize - 1;
                if xml[before..end].contains("xmlns:r=") { return xml.to_string() }
                let mut out = xml.to_string();
                out.insert_str(end, &format!(r#" xmlns:r="{REL}""#));
                return out;
            }
            Ok(Event::Eof) | Err(_) => return xml.to_string(),
            _ => {}
        }
    }
}

/// A direct child of a VML drawing's root.
#[derive(Default)]
struct Top { start: usize, end: usize, kind: Vec<u8>, note: bool, row: Option<i64>, column: Option<i64>, ids: Vec<u64>, type_id: Option<Vec<u8>> }

impl Top {
    fn cell(&self) -> Option<(i64, i64)> { Some((self.row?, self.column?)) }
    fn drawn(&self) -> bool { !matches!(self.kind.as_slice(), b"shapelayout" | b"shapetype" | b"shapedefaults") }
}

/// Outline of a VML drawing: the root's start tag and where its end tag
/// starts (None for `<xml/>` or an empty part), its direct children, and the
/// `<o:idmap data>` blocks with the span of that value.
struct Vml { tag: (usize, usize), close: Option<usize>, tops: Vec<Top>, idmap: Option<(usize, usize)>, blocks: Vec<u64> }

/// Office writes VML as loose HTML-like markup (`<br>` without an end tag),
/// so an end tag closes the nearest open element of its name and stray ones
/// are ignored. Works on bytes: kept shapes stay in their encoding.
fn scan(b: &[u8]) -> Option<Vml> {
    let mut r = Reader::from_reader(b);
    let cfg = r.config_mut();
    (cfg.check_end_names, cfg.allow_unmatched_ends) = (false, true);
    let (mut buf, mut stack, mut tops): (Vec<u8>, Vec<Vec<u8>>, Vec<Top>) = (vec![], vec![], vec![]);
    let (mut tag, mut idmap, mut blocks, mut field) = (None, None, vec![], None);
    loop {
        buf.clear();
        let before = r.buffer_position() as usize;
        let ev = r.read_event_into(&mut buf).ok()?;
        let after = r.buffer_position() as usize;
        let (e, empty) = match ev {
            Event::Start(e) => (e, false),
            Event::Empty(e) => (e, true),
            Event::Text(t) => {
                if let (Some(row), Some(top)) = (field, tops.last_mut()) {
                    let n = std::str::from_utf8(&t).ok().and_then(|s| s.trim().parse().ok());
                    if row { top.row = n } else { top.column = n }
                }
                continue;
            }
            Event::End(e) => {
                field = None;
                let Some(i) = stack.iter().rposition(|n| n.as_slice() == e.name().as_ref()) else { continue };
                let open = stack.len();
                stack.truncate(i);
                if let Some(top) = tops.last_mut() && (i == 1 || i == 0 && open > 1) { top.end = if i == 1 { after } else { before }; }
                if i == 0 { return Some(Vml { tag: tag?, close: Some(before), tops, idmap, blocks }) }
                continue;
            }
            Event::Eof => return if tag.is_none() { Some(Vml { tag: (0, 0), close: None, tops, idmap, blocks }) } else { None },
            _ => continue,
        };
        if stack.is_empty() {
            if tag.is_some() { return None }
            tag = Some((before, after));
            if empty { return Some(Vml { tag: (before, after), close: None, tops, idmap, blocks }) }
            stack.push(e.name().as_ref().to_vec());
            continue;
        }
        let local = e.local_name();
        if stack.len() == 1 { tops.push(Top { start: before, end: after, kind: local.as_ref().to_vec(), ..Top::default() }); }
        let Some(top) = tops.last_mut() else { continue };
        for a in e.attributes().with_checks(false).flatten() {
            match (local.as_ref(), a.key.local_name().as_ref()) {
                (b"shapetype", b"id") => top.type_id = Some(a.value.to_vec()),
                (_, b"id" | b"spid") => if let Some(id) = a.value.strip_prefix(b"_x0000_s").and_then(|n| std::str::from_utf8(n).ok()?.parse().ok()) { top.ids.push(id) },
                (b"ClientData", b"ObjectType") => top.note |= a.value.as_ref() == b"Note",
                (b"idmap", b"data") => {
                    blocks = std::str::from_utf8(&a.value).map(|s| s.split(|ch: char| ch == ',' || ch.is_whitespace()).filter_map(|n| n.parse().ok()).filter(|n| *n < 1 << 20).collect()).unwrap_or_default();
                    idmap = attr_span(&b[before..after], b"data").map(|(s, e)| (before + s, before + e));
                }
                _ => {}
            }
        }
        field = match local.as_ref() { b"Row" if !empty => Some(true), b"Column" if !empty => Some(false), _ => None };
        if !empty { stack.push(e.name().as_ref().to_vec()); }
    }
}

/// Where the value of attribute `name` sits in a start tag.
fn attr_span(tag: &[u8], name: &[u8]) -> Option<(usize, usize)> {
    let skip = |mut j: usize| { while tag.get(j).is_some_and(u8::is_ascii_whitespace) { j += 1 } j };
    let mut from = 0;
    while let Some(p) = tag.get(from..)?.windows(name.len()).position(|w| w == name) {
        let at = from + p;
        from = at + 1;
        if !at.checked_sub(1).and_then(|i| tag.get(i)).is_some_and(u8::is_ascii_whitespace) { continue }
        let j = skip(at + name.len());
        if tag.get(j) != Some(&b'=') { continue }
        let j = skip(j + 1);
        let Some(&q) = tag.get(j).filter(|q| matches!(q, b'"' | b'\'')) else { continue };
        let end = j + 1 + tag.get(j + 1..)?.iter().position(|&c| c == q)?;
        return Some((j + 1, end));
    }
    None
}

/// Idmap blocks and shape ids of the package's other VML drawings.
fn others(pkg: &Package, except: &str) -> (HashSet<u64>, HashSet<u64>) {
    let (mut blocks, mut ids) = (HashSet::new(), HashSet::new());
    for (name, bytes) in &pkg.parts {
        if name == except || !name.to_ascii_lowercase().ends_with(".vml") { continue }
        if let Some(v) = scan(bytes) {
            blocks.extend(v.blocks);
            ids.extend(v.tops.into_iter().flat_map(|t| t.ids));
        }
    }
    (blocks, ids)
}

/// `n` shape ids from a drawing's idmap blocks (1024 ids each; Excel starts
/// at block·1024 + 1), adding blocks no other drawing uses when they run out.
fn allocate(blocks: &mut Vec<u64>, used: &HashSet<u64>, taken: &HashSet<u64>, n: usize) -> Vec<u64> {
    let mut ids = vec![];
    let mut i = 0;
    while ids.len() < n {
        if i == blocks.len() {
            let b = (1..).find(|b| !blocks.contains(b) && !taken.contains(b)).unwrap_or(1);
            blocks.push(b);
        }
        let b = blocks[i] * 1024;
        ids.extend((b + 1..b + 1024).filter(|id| !used.contains(id)).take(n - ids.len()));
        i += 1;
    }
    ids
}

fn idmap_data(blocks: &[u64]) -> String { blocks.iter().map(u64::to_string).collect::<Vec<_>>().join(",") }

fn layout(blocks: &[u64]) -> String { format!(r#"<o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="{}"/></o:shapelayout>"#, idmap_data(blocks)) }

fn fresh_vml(list: &[CellComment], others: &(HashSet<u64>, HashSet<u64>)) -> Vec<u8> {
    let mut blocks = vec![];
    let ids = allocate(&mut blocks, &others.1, &others.0, list.len());
    let ns: String = VML_NS.iter().map(|(p, ns)| format!(r#" xmlns:{p}="{ns}""#)).collect();
    let mut s = format!("<xml{ns}>{}{SHAPETYPE}", layout(&blocks));
    for (i, (c, id)) in list.iter().zip(ids).enumerate() { s.push_str(&note_shape(id, i + 1, c.row, c.column)); }
    s.push_str("</xml>");
    s.into_bytes()
}

/// `bytes` (a sheet's legacy drawing) with one note shape per comment: the
/// shapes of notes whose cell still has one are kept as they are (size,
/// position, shown or hidden), other note shapes are dropped and the missing
/// ones added; everything else (form controls, …) stays. Also says whether
/// anything is left to draw. None when the drawing cannot be read.
fn notes_vml(bytes: &[u8], list: &[CellComment], others: &(HashSet<u64>, HashSet<u64>)) -> Option<(Vec<u8>, bool)> {
    let v = scan(bytes)?;
    let Some(close) = v.close else { return Some(if list.is_empty() { (bytes.to_vec(), false) } else { (fresh_vml(list, others), true) }) };
    let at = |c: &CellComment| (c.row as i64 - 1, c.column as i64 - 1);
    let wanted: HashSet<(i64, i64)> = list.iter().map(at).collect();
    let (mut kept, mut used, mut drawn) = (HashSet::new(), others.1.clone(), 0);
    let mut edits: Vec<(usize, usize, Vec<u8>)> = vec![];
    for t in &v.tops {
        if t.note && !t.cell().is_some_and(|c| wanted.contains(&c) && kept.insert(c)) {
            edits.push((t.start, t.end, vec![]));
            continue;
        }
        used.extend(&t.ids);
        drawn += t.drawn() as usize;
    }
    let missing: Vec<&CellComment> = list.iter().filter(|c| !kept.contains(&at(c))).collect();
    if !missing.is_empty() {
        let mut blocks = v.blocks.clone();
        let ids = allocate(&mut blocks, &used, &others.0, missing.len());
        // The id blocks, then Excel's note shape type, ahead of every shape.
        let layout_top = v.tops.iter().find(|t| t.kind == b"shapelayout");
        let mut head = String::new();
        let mut pos = layout_top.map_or(v.tag.1, |t| t.end);
        match (v.idmap, layout_top) {
            (Some((s, e)), _) => if blocks != v.blocks { edits.push((s, e, idmap_data(&blocks).into_bytes())); },
            (None, Some(t)) => { edits.push((t.start, t.end, vec![])); pos = t.start; head = layout(&blocks); }
            (None, None) => head = layout(&blocks),
        }
        if !v.tops.iter().any(|t| t.type_id.as_deref() == Some(b"_x0000_t202".as_slice())) { head.push_str(SHAPETYPE); }
        if !head.is_empty() { edits.push((pos, pos, head.into_bytes())); }
        let tag = &bytes[v.tag.0..v.tag.1];
        let ns: String = VML_NS.iter().filter(|(p, _)| { let d = format!("xmlns:{p}="); !tag.windows(d.len()).any(|w| w == d.as_bytes()) }).map(|(p, ns)| format!(r#" xmlns:{p}="{ns}""#)).collect();
        if !ns.is_empty() { edits.push((v.tag.1 - 1, v.tag.1 - 1, ns.into_bytes())); }
        let shapes: String = missing.iter().zip(ids).enumerate().map(|(i, (c, id))| note_shape(id, drawn + i + 1, c.row, c.column)).collect();
        edits.push((close, close, shapes.into_bytes()));
        drawn += missing.len();
    }
    edits.sort_by_key(|e| (e.0, e.1));
    let mut out = bytes.to_vec();
    for (s, e, b) in edits.into_iter().rev() { out.splice(s..e, b); }
    Some((out, drawn > 0))
}

/// Excel's default hidden note box for the cell (row, column), 1-based: from
/// a column right of and a row above the cell, 128 × 74 px over default
/// 64 px columns and 20 px rows (shifted back inside the grid at its edges,
/// as Excel does). Excel places a hidden note by its `Anchor`.
fn note_shape(id: u64, z: usize, row: i32, column: i32) -> String {
    let (r, c) = (row as i64 - 1, column as i64 - 1);
    let (sr, dy) = match r { 0 => (0, 2), 1_048_573 => (1_048_569, 16), 1_048_574 => (1_048_570, 16), 1_048_575 => (1_048_571, 14), _ => (r - 1, 10) };
    let (sc, dx) = match c { 16_381 => (16_378, 49), 16_382 => (16_379, 49), 16_383 => (16_380, 49), _ => (c + 1, 15) };
    let (ec, ex, er, ey) = (sc + (dx + 128) / 64, (dx + 128) % 64, sr + (dy + 74) / 20, (dy + 74) % 20);
    let (left, top) = ((sc * 64 + dx) as f64 * 0.75, (sr * 20 + dy) as f64 * 0.75);
    format!(concat!(
        r##"<v:shape id="_x0000_s{}" type="#_x0000_t202" style='position:absolute;margin-left:{}pt;margin-top:{}pt;width:96pt;height:55.5pt;z-index:{};visibility:hidden' fillcolor="#ffffe1" o:insetmode="auto">"##,
        r##"<v:fill color2="#ffffe1"/><v:shadow on="t" color="black" obscured="t"/><v:path o:connecttype="none"/><v:textbox style='mso-direction-alt:auto'><div style='text-align:left'></div></v:textbox>"##,
        r#"<x:ClientData ObjectType="Note"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>{}, {}, {}, {}, {}, {}, {}, {}</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>{}</x:Row><x:Column>{}</x:Column></x:ClientData></v:shape>"#,
    ), id, left, top, z, sc, dx, sr, dy, ec, ex, er, ey, r, c)
}

impl Workbook {
    pub fn comment_at(&self, sheet: u32, row: i32, column: i32) -> Option<&CellComment> {
        let name = self.sheet_name(sheet)?;
        self.comments.get(&name)?.iter().find(|c| c.row == row && c.column == column)
    }

    pub fn comment_cells(&self, sheet: u32) -> Vec<(i32, i32)> {
        self.sheet_name(sheet).and_then(|n| self.comments.get(&n)).map(|list| list.iter().map(|c| (c.row, c.column)).collect()).unwrap_or_default()
    }

    pub fn comments_locked(&self, sheet: u32) -> bool {
        self.sheet_name(sheet).is_some_and(|n| self.comments_locked.contains(&n))
    }

    /// Add or replace the note on a cell; empty text is rejected (delete instead).
    pub fn set_comment(&mut self, sheet: u32, row: i32, column: i32, author: &str, text: &str) -> Result<(), String> {
        let Some(name) = self.sheet_name(sheet) else { return Err(format!("Invalid worksheet index {sheet}")) };
        if self.comments_locked.contains(&name) { return Err("This sheet has threaded comments; its notes are read-only".into()) }
        if !(1..=1_048_576).contains(&row) || !(1..=16_384).contains(&column) { return Err("Invalid cell".into()) }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if text.trim().is_empty() { return Err("A comment needs text".into()) }
        let list = self.comments.entry(name.clone()).or_default();
        match list.iter_mut().find(|c| c.row == row && c.column == column) {
            Some(c) => {
                if c.text == text && c.author == author { return Ok(()) }
                if c.text != text { c.raw = None; }
                c.text = text;
                c.author = author.to_string();
            }
            None => {
                list.push(CellComment { row, column, author: author.to_string(), text, raw: None });
                list.sort_by_key(|c| (c.row, c.column));
            }
        }
        self.comments_dirty.insert(name);
        Ok(())
    }

    /// Remove the note on a cell; `Ok(false)` when there was none.
    pub fn delete_comment(&mut self, sheet: u32, row: i32, column: i32) -> Result<bool, String> {
        let Some(name) = self.sheet_name(sheet) else { return Err(format!("Invalid worksheet index {sheet}")) };
        if self.comments_locked.contains(&name) { return Err("This sheet has threaded comments; its notes are read-only".into()) }
        let Some(list) = self.comments.get_mut(&name) else { return Ok(false) };
        let before = list.len();
        list.retain(|c| (c.row, c.column) != (row, column));
        if list.len() == before { return Ok(false) }
        if list.is_empty() { self.comments.remove(&name); }
        self.comments_dirty.insert(name);
        Ok(true)
    }

    /// Delete every note inside a rectangle; returns how many.
    pub fn delete_comments_in(&mut self, sheet: u32, (r1, c1, r2, c2): (i32, i32, i32, i32)) -> Result<usize, String> {
        let cells: Vec<_> = self.comment_cells(sheet).into_iter().filter(|&(r, c)| r >= r1 && r <= r2 && c >= c1 && c <= c2).collect();
        for &(r, c) in &cells { self.delete_comment(sheet, r, c)?; }
        Ok(cells.len())
    }

    /// Shift notes after inserting / deleting rows or columns (like Excel,
    /// notes on deleted cells go with them).
    pub fn comments_adjust(&mut self, sheet: u32, rows: bool, at: i32, count: i32, insert: bool) {
        let Some(name) = self.sheet_name(sheet) else { return };
        if self.comments_locked.contains(&name) { return }
        let Some(list) = self.comments.get_mut(&name) else { return };
        let before = list.clone();
        list.retain_mut(|c| {
            let pos = if rows { &mut c.row } else { &mut c.column };
            if insert {
                if *pos >= at { *pos += count; }
                true
            } else if *pos >= at + count {
                *pos -= count;
                true
            } else {
                *pos < at
            }
        });
        let limit = if rows { 1_048_576 } else { 16_384 };
        list.retain(|c| (if rows { c.row } else { c.column }) <= limit);
        if *list != before {
            if list.is_empty() { self.comments.remove(&name); }
            self.comments_dirty.insert(name);
        }
    }

    /// Keep notes keyed to a sheet across rename (called by `rename_sheet`).
    /// Saving matches preserved sheet parts by name: the renamed sheet's notes
    /// are written afresh, and a sheet that later takes the old name must not
    /// inherit the original ones, so both names are rewritten.
    pub(crate) fn comments_renamed(&mut self, old: &str, new: &str) {
        if let Some(list) = self.comments.remove(old) { self.comments.insert(new.to_string(), list); }
        if self.comments_locked.remove(old) { self.comments_locked.insert(new.to_string()); }
        self.comments_dirty.insert(old.to_string());
        self.comments_dirty.insert(new.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_set_edit_delete_and_shift_with_rows() {
        let mut w = Workbook::new("notes");
        w.set_comment(0, 2, 2, "Ann", "first").unwrap();
        w.set_comment(0, 5, 1, "Ann", "second").unwrap();
        assert!(w.set_comment(0, 3, 3, "Ann", "  ").is_err());
        assert_eq!(w.comment_at(0, 2, 2).unwrap().text, "first");
        w.set_comment(0, 2, 2, "Bo", "edited\r\nline").unwrap();
        assert_eq!(w.comment_at(0, 2, 2).unwrap().text, "edited\nline");
        w.comments_adjust(0, true, 1, 2, true);
        assert_eq!(w.comment_cells(0), vec![(4, 2), (7, 1)]);
        w.comments_adjust(0, true, 4, 1, false);
        assert_eq!(w.comment_cells(0), vec![(6, 1)]);
        w.comments_adjust(0, false, 1, 1, false);
        assert!(w.comment_cells(0).is_empty());
        w.set_comment(0, 1, 1, "Ann", "x").unwrap();
        assert!(w.delete_comment(0, 1, 1).unwrap());
        assert!(!w.delete_comment(0, 1, 1).unwrap());
        assert!(w.comments_dirty.contains("Sheet1"));
    }

    use crate::preserve::sheet_parts;
    use pureoffice_opc::FileKind;

    type Plain = Vec<(i32, i32, String, String)>;
    const TRICKY: &str = "批注：<b>&\"' _x0041_ \u{1}\n第二行";

    fn sheet_part(p: &Package, i: usize) -> String { sheet_parts(p, &p.main_part().unwrap())[i].1.clone() }
    fn rel(p: &Package, sheet: &str, kind: &str) -> Option<Rel> { p.rels(sheet).into_iter().find(|r| r.short_kind() == kind) }
    fn plain(list: &[CellComment]) -> Plain { list.iter().map(|c| (c.row, c.column, c.author.clone(), c.text.clone())).collect() }
    fn notes(w: &Workbook, sheet: u32) -> Plain { w.sheet_name(sheet).and_then(|n| w.comments.get(&n)).map(|l| plain(l)).unwrap_or_default() }
    fn p(row: i32, column: i32, author: &str, text: &str) -> (i32, i32, String, String) { (row, column, author.into(), text.into()) }
    /// The bytes of the part a sheet's `kind` relationship points at.
    fn part_of(bytes: &[u8], sheet: usize, kind: &str) -> (String, Vec<u8>) {
        let p = Package::read(bytes).unwrap();
        let target = rel(&p, &sheet_part(&p, sheet), kind).unwrap().target;
        let data = p.get(&target).unwrap().to_vec();
        (target, data)
    }
    /// The `<v:shape …>…</v:shape>` starting with `start`.
    fn shape<'a>(vml: &'a str, start: &str) -> &'a str {
        let i = vml.find(start).unwrap();
        &vml[i..i + vml[i..].find("</v:shape>").unwrap() + 10]
    }
    fn shape_ids(vml: &str) -> Vec<u64> { scan(vml.as_bytes()).unwrap().tops.into_iter().flat_map(|t| t.ids).collect() }

    /// Two sheets with notes, saved by us.
    fn sample() -> Vec<u8> {
        let mut w = Workbook::new("notes");
        w.model.set_user_input(0, 1, 1, "1").unwrap();
        w.model.new_sheet().unwrap();
        w.set_comment(0, 2, 2, "Ann", TRICKY).unwrap();
        w.set_comment(0, 1, 1, "张三", "plain").unwrap();
        w.set_comment(1, 10, 3, "", "only note").unwrap();
        w.save(FileKind::Xlsx).unwrap()
    }

    #[test]
    fn new_workbook_notes_round_trip_through_xlsx() {
        let bytes = sample();
        let pkg = Package::read(&bytes).unwrap();
        let mut blocks = vec![];
        for (i, count) in [(0, 2), (1, 1)] {
            let sheet = sheet_part(&pkg, i);
            let comments = rel(&pkg, &sheet, "comments").unwrap();
            assert_eq!(pkg.content_type(&comments.target), Some(COMMENTS_CT));
            let vml = rel(&pkg, &sheet, "vmlDrawing").unwrap();
            assert_eq!(pkg.content_type(&vml.target), Some(VML_CT));
            assert!(pkg.text(&sheet).unwrap().contains(&format!(r#"<legacyDrawing r:id="{}"/>"#, vml.id)));
            let drawing = pkg.text(&vml.target).unwrap();
            assert_eq!(drawing.matches(r#"ObjectType="Note""#).count(), count);
            assert!(drawing.contains(SHAPETYPE) && drawing.starts_with("<xml xmlns:v="));
            blocks.push(scan(drawing.as_bytes()).unwrap().blocks);
        }
        assert_eq!(blocks, [vec![1], vec![2]]);
        let xml = pkg.text(&rel(&pkg, &sheet_part(&pkg, 0), "comments").unwrap().target).unwrap();
        assert!(xml.contains("<authors><author>张三</author><author>Ann</author></authors>"), "{xml}");
        assert!(xml.contains("_x005F_x0041_ _x0001_\n第二行</t>") && xml.contains("&lt;b&gt;&amp;&quot;&apos;"), "{xml}");
        let w = Workbook::open(&bytes, FileKind::Xlsx, "notes").unwrap();
        assert_eq!(notes(&w, 0), [p(1, 1, "张三", "plain"), p(2, 2, "Ann", TRICKY)]);
        assert_eq!(notes(&w, 1), [p(10, 3, "", "only note")]);
        assert!(w.comments_dirty.is_empty() && w.comments_locked.is_empty());
        // IronCalc reads the part too.
        assert_eq!(w.model.get_model().workbook.worksheets[0].comments.len(), 2);
    }

    #[test]
    fn reopened_notes_edit_add_delete_and_save_stably() {
        let mut w = Workbook::open(&sample(), FileKind::Xlsx, "notes").unwrap();
        let (_, old) = part_of(&sample(), 0, "vmlDrawing");
        let b2 = shape(std::str::from_utf8(&old).unwrap(), r#"<v:shape id="_x0000_s1026""#).to_string();
        assert!(b2.contains("<x:Row>1</x:Row><x:Column>1</x:Column>"));
        w.set_comment(0, 2, 2, "Ann", "edited").unwrap();
        w.set_comment(0, 7, 4, "Bo", "added").unwrap();
        assert!(w.delete_comment(0, 1, 1).unwrap());
        let first = w.save(FileKind::Xlsx).unwrap();
        let back = Workbook::open(&first, FileKind::Xlsx, "notes").unwrap();
        assert_eq!(notes(&back, 0), [p(2, 2, "Ann", "edited"), p(7, 4, "Bo", "added")]);
        assert_eq!(notes(&back, 1), [p(10, 3, "", "only note")]);
        // B2 keeps its shape, A1's goes, D7 gets a fresh id.
        let (_, vml) = part_of(&first, 0, "vmlDrawing");
        let vml = String::from_utf8(vml).unwrap();
        assert!(vml.contains(&b2) && !vml.contains("<x:Row>0</x:Row><x:Column>0</x:Column>"));
        assert!(vml.contains("<x:Row>6</x:Row><x:Column>3</x:Column>"));
        assert_eq!(shape_ids(&vml), [1026, 1025]);
        // The same workbook saved again, and the reopened one saved unedited.
        let second = w.save(FileKind::Xlsx).unwrap();
        let third = back.save(FileKind::Xlsx).unwrap();
        for kind in ["comments", "vmlDrawing"] {
            assert_eq!(part_of(&first, 0, kind), part_of(&second, 0, kind));
            assert_eq!(part_of(&first, 0, kind), part_of(&third, 0, kind));
        }
    }

    const RICH_COMMENTS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" mc:Ignorable="xr" xmlns:xr="http://schemas.microsoft.com/office/spreadsheetml/2014/revision"><authors><author>Ann</author><author>Bo &amp; Co</author></authors><commentList><comment ref="B2" authorId="0" shapeId="0" xr:uid="{00000000-0006-0000-0000-000001000000}"><text><r><rPr><b/><sz val="9"/><color indexed="81"/><rFont val="Tahoma"/><family val="2"/></rPr><t>Ann:</t></r><r><rPr><sz val="9"/><color indexed="81"/><rFont val="Tahoma"/><family val="2"/></rPr><t xml:space="preserve">
hello &lt;world&gt;</t></r></text></comment><comment ref="D5" authorId="1" shapeId="0"><text><t>plain</t></text></comment></commentList></comments>"#;

    const RICH_VML: &str = r##"<xml xmlns:v="urn:schemas-microsoft-com:vml"
 xmlns:o="urn:schemas-microsoft-com:office:office"
 xmlns:x="urn:schemas-microsoft-com:office:excel">
 <o:shapelayout v:ext="edit">
  <o:idmap v:ext="edit" data="1"/>
 </o:shapelayout><v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202"
  path="m,l,21600r21600,l21600,xe">
  <v:stroke joinstyle="miter"/>
  <v:path gradientshapeok="t" o:connecttype="rect"/>
 </v:shapetype><v:shapetype id="_x0000_t201" coordsize="21600,21600" o:spt="201"
  path="m,l,21600r21600,l21600,xe">
  <v:stroke joinstyle="miter"/>
  <v:path shadowok="f" o:extrusionok="f" strokeok="f" fillok="f" o:connecttype="rect"/>
  <o:lock v:ext="edit" shapetype="t"/>
 </v:shapetype><v:shape id="_x0000_s1025" type="#_x0000_t202" style='position:absolute;
  margin-left:107.25pt;margin-top:1.5pt;width:108pt;height:59.25pt;z-index:1;
  visibility:visible' fillcolor="#ffffe1" o:insetmode="auto">
  <v:fill color2="#ffffe1"/>
  <v:shadow on="t" color="black" obscured="t"/>
  <v:path o:connecttype="none"/>
  <v:textbox style='mso-direction-alt:auto'>
   <div style='text-align:left'></div>
  </v:textbox>
  <x:ClientData ObjectType="Note">
   <x:MoveWithCells/>
   <x:SizeWithCells/>
   <x:Anchor>
    2, 15, 0, 2, 4, 15, 4, 4</x:Anchor>
   <x:AutoFill>False</x:AutoFill>
   <x:Row>1</x:Row>
   <x:Column>1</x:Column>
   <x:Visible/>
  </x:ClientData>
 </v:shape><v:shape id="Check_x0020_Box_x0020_1" o:spid="_x0000_s1026" type="#_x0000_t201"
  style='position:absolute;margin-left:200pt;margin-top:30pt;width:80pt;height:20pt;z-index:2'
  filled="f" stroked="f" o:insetmode="auto">
  <v:textbox style='mso-direction-alt:auto' o:singleclick="f">
   <div style='text-align:left'><font face="Segoe UI" size="160" color="#000000">Check<br>Box 1</font></div>
  </v:textbox>
  <x:ClientData ObjectType="Checkbox">
   <x:Anchor>
    5, 0, 2, 0, 6, 0, 3, 0</x:Anchor>
   <x:AutoFill>False</x:AutoFill>
   <x:AutoLine>False</x:AutoLine>
   <x:TextVAlign>Center</x:TextVAlign>
   <x:NoThreeD/>
  </x:ClientData>
 </v:shape></xml>"##;

    /// Notes as Excel writes them: rich runs, two authors, a shown note and
    /// a check box in the same drawing.
    fn excel_style() -> Vec<u8> {
        let mut w = Workbook::new("rich");
        w.model.set_user_input(0, 1, 1, "x").unwrap();
        let mut p = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let sheet = sheet_part(&p, 0);
        p.put("xl/comments1.xml", RICH_COMMENTS, Some(COMMENTS_CT));
        p.put("xl/drawings/vmlDrawing1.vml", RICH_VML, None);
        p.default_type("vml", VML_CT);
        let mut rels = p.rels(&sheet);
        rels.push(Rel { id: "rId90".into(), kind: format!("{REL}/vmlDrawing"), target: "xl/drawings/vmlDrawing1.vml".into(), external: false });
        rels.push(Rel { id: "rId91".into(), kind: format!("{REL}/comments"), target: "xl/comments1.xml".into(), external: false });
        p.set_rels(&sheet, &rels);
        let xml = set_child(&with_r_ns(&p.text(&sheet).unwrap()), "legacyDrawing", SHEET_ORDER, Some(r#"<legacyDrawing r:id="rId90"/>"#));
        p.put(&sheet, xml, None);
        p.write()
    }

    #[test]
    fn excel_notes_keep_rich_text_and_form_controls() {
        let mut w = Workbook::open(&excel_style(), FileKind::Xlsx, "rich").unwrap();
        let b2 = w.comment_at(0, 2, 2).unwrap().clone();
        assert_eq!((b2.author.as_str(), b2.text.as_str()), ("Ann", "Ann:\nhello <world>"));
        let raw = b2.raw.clone().unwrap();
        assert!(raw.starts_with("<r><rPr><b/><sz val=\"9\"/>") && raw.ends_with("hello &lt;world&gt;</t></r>"), "{raw}");
        let d5 = w.comment_at(0, 5, 4).unwrap();
        assert_eq!((d5.author.as_str(), d5.text.as_str(), d5.raw.as_deref()), ("Bo & Co", "plain", Some("<t>plain</t>")));
        // Editing the other note keeps this one's runs, its shown box and the check box.
        w.set_comment(0, 5, 4, "Bo & Co", "plain, edited").unwrap();
        let saved = w.save(FileKind::Xlsx).unwrap();
        let (target, xml) = part_of(&saved, 0, "comments");
        assert_eq!(target, "xl/comments1.xml");
        let xml = String::from_utf8(xml).unwrap();
        assert!(xml.contains(&format!(r#"<comment ref="B2" authorId="0"><text>{raw}</text></comment>"#)), "{xml}");
        assert!(xml.contains("<author>Bo &amp; Co</author>"));
        let (target, vml) = part_of(&saved, 0, "vmlDrawing");
        assert_eq!(target, "xl/drawings/vmlDrawing1.vml");
        let vml = String::from_utf8(vml).unwrap();
        let note = shape(RICH_VML, r#"<v:shape id="_x0000_s1025""#);
        let check = shape(RICH_VML, r#"<v:shape id="Check_x0020_Box_x0020_1""#);
        assert!(vml.starts_with(&RICH_VML[..RICH_VML.find("<v:shape id=").unwrap()]) && vml.contains(note) && vml.contains(check));
        assert!(vml.contains(r##"<v:shape id="_x0000_s1027" type="#_x0000_t202""##) && vml.contains("<x:Row>4</x:Row><x:Column>3</x:Column>"));
        assert_eq!(vml.matches("_x0000_t202\" coordsize").count(), 1);
        let back = Workbook::open(&saved, FileKind::Xlsx, "rich").unwrap();
        assert_eq!(back.comment_at(0, 2, 2), Some(&b2));
        assert_eq!(notes(&back, 0), [p(2, 2, "Ann", "Ann:\nhello <world>"), p(5, 4, "Bo & Co", "plain, edited")]);
        // Deleting every note leaves the drawing with its check box.
        assert_eq!(w.delete_comments_in(0, (1, 1, 10, 10)).unwrap(), 2);
        let out = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let sheet = sheet_part(&out, 0);
        assert!(rel(&out, &sheet, "comments").is_none() && !out.has("xl/comments1.xml"));
        assert!(!out.content_types.overrides.contains_key("xl/comments1.xml"));
        let vml_rel = rel(&out, &sheet, "vmlDrawing").unwrap();
        let vml = out.text(&vml_rel.target).unwrap();
        assert!(vml.contains(check) && !vml.contains(r#"ObjectType="Note""#));
        assert!(out.text(&sheet).unwrap().contains(&format!(r#"<legacyDrawing r:id="{}"/>"#, vml_rel.id)));
        assert!(Workbook::open(&out.write(), FileKind::Xlsx, "rich").unwrap().comments.is_empty());
    }

    #[test]
    fn deleting_every_note_drops_comments_and_drawing() {
        let src = Package::read(&sample()).unwrap();
        let mut w = Workbook::open(&sample(), FileKind::Xlsx, "notes").unwrap();
        assert_eq!(w.delete_comments_in(0, (1, 1, 100, 100)).unwrap(), 2);
        let out = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
        let sheet = sheet_part(&out, 0);
        assert!(rel(&out, &sheet, "comments").is_none() && rel(&out, &sheet, "vmlDrawing").is_none());
        assert!(!out.text(&sheet).unwrap().contains("legacyDrawing"));
        for kind in ["comments", "vmlDrawing"] {
            let gone = rel(&src, &sheet_part(&src, 0), kind).unwrap().target;
            assert!(!out.has(&gone) && !out.content_types.overrides.contains_key(&gone), "{gone}");
            let kept = rel(&src, &sheet_part(&src, 1), kind).unwrap().target;
            assert_eq!(out.get(&kept), src.get(&kept));
        }
        let back = Workbook::open(&out.write(), FileKind::Xlsx, "notes").unwrap();
        assert!(notes(&back, 0).is_empty());
        assert_eq!(notes(&back, 1), [p(10, 3, "", "only note")]);
    }

    #[test]
    fn threaded_comments_lock_the_sheet_notes() {
        let mut src = Package::read(&sample()).unwrap();
        let sheet = sheet_part(&src, 0);
        src.put("xl/threadedComments/threadedComment1.xml", r#"<ThreadedComments xmlns="http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments"/>"#, Some("application/vnd.ms-excel.threadedcomments+xml"));
        let mut rels = src.rels(&sheet);
        rels.push(Rel { id: next_rel_id(&rels), kind: "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment".into(), target: "xl/threadedComments/threadedComment1.xml".into(), external: false });
        src.set_rels(&sheet, &rels);
        let mut w = Workbook::open(&src.write(), FileKind::Xlsx, "notes").unwrap();
        assert!(w.comments_locked(0) && !w.comments_locked(1));
        assert_eq!(notes(&w, 0).len(), 2);
        assert!(w.set_comment(0, 3, 3, "Ann", "x").is_err() && w.delete_comment(0, 2, 2).is_err());
        w.comments_adjust(0, true, 1, 1, true);
        assert_eq!(w.comment_cells(0), [(1, 1), (2, 2)]);
        // Even marked dirty with its notes gone, the sheet's parts are left alone,
        // first by the lock and then by the threaded relationship itself.
        w.comments.clear();
        w.comments_dirty.insert("Sheet1".into());
        for unlock in [false, true] {
            if unlock { w.comments_locked.clear(); }
            let out = Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap();
            let sheet = sheet_part(&out, 0);
            for kind in ["comments", "vmlDrawing", "threadedComment"] {
                let target = rel(&out, &sheet, kind).unwrap().target;
                assert_eq!(out.get(&target), src.get(&rel(&src, &sheet_part(&src, 0), kind).unwrap().target), "{kind}");
            }
            assert!(out.text(&sheet).unwrap().contains("<legacyDrawing r:id="));
        }
    }

    #[test]
    fn undoing_a_rename_keeps_threaded_notes_read_only() {
        let mut src = Package::read(&sample()).unwrap();
        let sheet = sheet_part(&src, 0);
        src.put("xl/threadedComments/threadedComment1.xml", r#"<ThreadedComments xmlns="http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments"/>"#, Some("application/vnd.ms-excel.threadedcomments+xml"));
        let mut rels = src.rels(&sheet);
        rels.push(Rel { id: next_rel_id(&rels), kind: "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment".into(), target: "xl/threadedComments/threadedComment1.xml".into(), external: false });
        src.set_rels(&sheet, &rels);
        let mut w = Workbook::open(&src.write(), FileKind::Xlsx, "notes").unwrap();
        let mut h = crate::history::WorkbookHistory::new(&w);
        w.rename_sheet(0, "Renamed").unwrap();
        h.record(&w);
        assert!(w.comments_locked(0));
        h.undo(&mut w).unwrap();
        assert_eq!(w.sheet_name(0).as_deref(), Some("Sheet1"));
        assert!(w.comments_locked(0) && w.set_comment(0, 3, 3, "Ann", "x").is_err());
        h.redo(&mut w).unwrap();
        assert!(w.comments_locked(0));
    }

    #[test]
    fn renamed_sheet_keeps_its_notes_and_the_old_name_does_not_inherit_them() {
        let mut w = Workbook::open(&sample(), FileKind::Xlsx, "notes").unwrap();
        w.rename_sheet(0, "数据").unwrap();
        w.model.new_sheet().unwrap();
        w.rename_sheet(2, "Sheet1").unwrap();
        let bytes = w.save(FileKind::Xlsx).unwrap();
        let back = Workbook::open(&bytes, FileKind::Xlsx, "notes").unwrap();
        assert_eq!(back.sheet_names(), ["数据", "Sheet2", "Sheet1"]);
        assert_eq!(notes(&back, 0), [p(1, 1, "张三", "plain"), p(2, 2, "Ann", TRICKY)]);
        assert_eq!(notes(&back, 1), [p(10, 3, "", "only note")]);
        assert!(notes(&back, 2).is_empty());
        let out = Package::read(&bytes).unwrap();
        let fresh = sheet_part(&out, 2);
        assert!(rel(&out, &fresh, "comments").is_none() && rel(&out, &fresh, "vmlDrawing").is_none() && !out.text(&fresh).unwrap().contains("legacyDrawing"));
        // The drawings' shape ids stay apart.
        let ids: Vec<u64> = (0..2).flat_map(|i| shape_ids(&String::from_utf8(part_of(&bytes, i, "vmlDrawing").1).unwrap())).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
    }

    #[test]
    fn notes_undo_and_redo_with_history() {
        let mut w = Workbook::new("undo");
        let mut h = crate::history::WorkbookHistory::new(&w);
        w.set_comment(0, 3, 2, "Ann", "note").unwrap();
        assert!(h.record(&w));
        w.set_comment(0, 3, 2, "Ann", "changed").unwrap();
        assert!(h.record(&w));
        assert!(h.undo(&mut w).unwrap());
        assert_eq!(notes(&w, 0), [p(3, 2, "Ann", "note")]);
        assert!(h.undo(&mut w).unwrap());
        assert!(w.comment_at(0, 3, 2).is_none() && w.comments_dirty.is_empty());
        assert!(Package::read(&w.save(FileKind::Xlsx).unwrap()).unwrap().parts.iter().all(|(n, _)| !n.contains("comments") && !n.ends_with(".vml")));
        assert!(h.redo(&mut w).unwrap() && h.redo(&mut w).unwrap());
        assert_eq!(notes(&w, 0), [p(3, 2, "Ann", "changed")]);
        let back = Workbook::open(&w.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "undo").unwrap();
        assert_eq!(notes(&back, 0), [p(3, 2, "Ann", "changed")]);
    }

    #[test]
    fn loose_input_is_read_without_panicking() {
        let (list, complete) = parse(r#"<x:comments xmlns:x="urn:x"><x:authors><x:author>A</x:author></x:authors><x:commentList><x:comment ref="bad" authorId="0"><x:text><x:t>skip</x:t></x:text></x:comment><x:comment ref="C3" authorId="9"><x:text><x:r><x:t>a</x:t></x:r><x:rPh sb="0" eb="1"><x:t>phonetic</x:t></x:rPh><x:t>b_x000D_&#10;c</x:t></x:text></x:comment><x:comment ref="C3" authorId="0"><x:text><x:t>dup</x:t></x:text></x:comment><x:comment ref="$A$1:B2" authorId="0"/><x:comment ref="XFE1" authorId="0"/><x:comment ref="AAAAAAAAAAAAAAA1" authorId="0"/></x:commentList></x:comments>"#);
        assert!(complete);
        assert_eq!(plain(&list), [p(1, 1, "A", ""), p(3, 3, "", "ab\nc")]);
        assert!(list.iter().all(|c| c.raw.is_none()));
        let (list, complete) = parse(r#"<comments><authors><author>A</author></authors><commentList><comment ref="A2" authorId="0"><text><t>ok</t></text></comment><comment ref="A3" authorId="0"><text><t>cut"#);
        assert!(!complete);
        assert_eq!(plain(&list), [p(2, 1, "A", "ok")]);
        assert_eq!(xstr("a_x0041_\u{1}\r\t\n"), "a_x005F_x0041__x0001__x000D_\t\n");
        assert_eq!(unxstr(&xstr("_x0041_ \u{1}_x_ _xZZZZ_ 中")), "_x0041_ \u{1}_x_ _xZZZZ_ 中");
        assert_eq!(cell("xfd1048576"), Some((1_048_576, 16_384)));
        // VML: unclosed <br>, stray end tags, an empty root, a broken one.
        let v = scan(b"<xml><v:shape id=\"_x0000_s1030\"><div>a<br>b</div></p><x:ClientData ObjectType=\"Note\"><x:Row>2</x:Row><x:Column>0</x:Column></x:ClientData></v:shape><o:shapelayout><o:idmap data=' 3, 4'/></o:shapelayout></xml>").unwrap();
        assert_eq!(v.tops.len(), 2);
        assert!(v.tops[0].note && v.tops[0].cell() == Some((2, 0)) && v.tops[0].ids == [1030] && !v.tops[1].drawn());
        assert_eq!((v.blocks.clone(), v.idmap.map(|(s, e)| e - s)), (vec![3, 4], Some(5)));
        assert!(scan(b"<xml/>").unwrap().close.is_none() && scan(b"").unwrap().close.is_none());
        assert!(scan(b"<xml><v:shape>").is_none());
        let mut blocks = vec![1];
        assert_eq!(allocate(&mut blocks, &(1025..2048).collect(), &[2].into(), 2), [3073, 3074]);
        assert_eq!(blocks, [1, 3]);
    }
}
