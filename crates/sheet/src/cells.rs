//! A sheet's XML without its cells. `sheetData` is nearly all of it, and most
//! of what is read from a sheet or written to it is around the cells: they are
//! set aside meanwhile, and what is parsed (many times over) is a few KB.

use pureoffice_opc::{ContentTypes, Package};
use quick_xml::{Reader, escape::unescape, events::Event};
use std::{collections::HashMap, ops::Range, sync::Arc};

/// Elements a `sheetData` is made of. Anything else in it (`extLst`,
/// `mc:AlternateContent`) could be something a reader looks for.
fn known(name: &[u8]) -> bool {
    matches!(name, b"row" | b"c" | b"v" | b"f" | b"is" | b"t" | b"r" | b"rPr" | b"rPh" | b"phoneticPr" | b"b" | b"i" | b"u" | b"strike" | b"outline" | b"shadow"
        | b"condense" | b"extend" | b"sz" | b"color" | b"rFont" | b"family" | b"charset" | b"scheme" | b"vertAlign")
}

fn name_byte(b: u8) -> bool { b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':') }

/// The content of the root's `sheetData`, and the start tags in it of the rows
/// with outline marks: the only thing in it read by more than the cells' own
/// readers. None when there is none, or when leaving it out could make a
/// difference: XML a parser would stop at, elements out of the ordinary, rows
/// numbered by where they are, data tables.
fn content(xml: &str) -> Option<(Range<usize>, Vec<Range<usize>>)> {
    let mut r = Reader::from_str(xml);
    let mut depth = 0usize;
    let data = loop {
        match r.read_event().ok()? {
            Event::Start(e) if depth == 1 && e.local_name().as_ref() == b"sheetData" => break String::from_utf8_lossy(e.name().as_ref()).into_owned(),
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.checked_sub(1).filter(|d| *d > 0)?,
            Event::Eof => return None,
            _ => {}
        }
    };
    let start = r.buffer_position() as usize;
    let b = xml.as_bytes();
    let (mut i, mut open, mut marked): (usize, Vec<&str>, _) = (start, vec![], vec![]);
    // Attribute names of the tag at hand.
    let mut names: Vec<&str> = vec![];
    loop {
        let (text, mut entity) = (i, false);
        while *b.get(i)? != b'<' { entity |= b[i] == b'&'; i += 1; }
        if entity && unescape(&xml[text..i]).is_err() { return None }
        let tag = i;
        i += 1;
        let end = *b.get(i)? == b'/';
        if end { i += 1; }
        let from = i;
        while name_byte(*b.get(i)?) { i += 1; }
        let name = &xml[from..i];
        if end {
            if b[i] != b'>' { return None }
            i += 1;
            match open.pop() { Some(n) if n == name => continue, None if data == name => return Some((start..tag, marked)), _ => return None }
        }
        let local = match name.split_once(':') { Some((p, l)) if !p.is_empty() && !l.contains(':') => l, Some(_) => return None, None => name };
        if !known(local.as_bytes()) { return None }
        let row = open.is_empty() && local == "row";
        let (mut numbered, mut mark) = (false, false);
        names.clear();
        loop {
            let gap = i;
            while matches!(*b.get(i)?, b' ' | b'\t' | b'\r' | b'\n') { i += 1; }
            if matches!(b[i], b'/' | b'>') { break }
            let from = i;
            while name_byte(*b.get(i)?) { i += 1; }
            let key = &xml[from..i];
            if gap == from || key.is_empty() || b[i] != b'=' || names.contains(&key) { return None }
            names.push(key);
            let quote = *b.get(i + 1).filter(|q| matches!(q, b'"' | b'\''))?;
            i += 2;
            let (from, mut entity) = (i, false);
            while *b.get(i)? != quote { match b[i] { b'<' | b'>' => return None, b'&' => entity = true, _ => {} } i += 1; }
            let value = &xml[from..i];
            i += 1;
            if entity && unescape(value).is_err() { return None }
            if local == "f" && value == "dataTable" { return None }
            if row {
                match key {
                    "r" => numbered = matches!(value.len(), 1..=7) && value.bytes().all(|b| b.is_ascii_digit()),
                    "outlineLevel" | "collapsed" => mark = true,
                    k if k.contains(':') && matches!(k.rsplit(':').next(), Some("r" | "outlineLevel" | "collapsed" | "hidden")) => return None,
                    _ => {}
                }
            }
        }
        if row && !numbered { return None }
        if row && mark { marked.push(tag..i); }
        if b[i] == b'/' { i += 1; if *b.get(i)? != b'>' { return None } } else if open.len() < 16 { open.push(name); } else { return None }
        i += 1;
    }
}

/// `xml` without its cells: the rows with outline marks stay, empty.
pub(crate) fn without(xml: &str) -> Option<String> {
    let (data, rows) = content(xml)?;
    let mut s = String::with_capacity(xml.len() - data.len() + rows.iter().map(|r| r.len() + 2).sum::<usize>());
    s.push_str(&xml[..data.start]);
    for r in rows { s.push_str(&xml[r]); s.push_str("/>"); }
    s.push_str(&xml[data.end..]);
    Some(s)
}

/// The sheets of a package while they stand in it without their cells: the
/// place of each part and its own bytes.
#[derive(Default)]
pub(crate) struct Aside(Vec<(usize, Arc<Vec<u8>>)>);

impl Aside {
    /// Takes the cells out of every sheet that can be read without them.
    pub(crate) fn take(pkg: &mut Package, parts: &[(String, String)]) -> Aside {
        let mut out = vec![];
        for (i, (name, bytes)) in pkg.parts.iter_mut().enumerate() {
            if !parts.iter().any(|(_, p)| p == name) { continue }
            let xml = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
            let Some(rest) = std::str::from_utf8(xml).ok().and_then(without) else { continue };
            out.push((i, std::mem::replace(bytes, rest.into_bytes().into())));
        }
        Aside(out)
    }

    /// The whole text of a sheet, cells and all.
    pub(crate) fn text(&self, pkg: &Package, part: &str) -> Option<String> {
        match self.0.iter().find(|(i, _)| pkg.parts[*i].0 == part) {
            Some((_, b)) => Some(String::from_utf8_lossy(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b)).into_owned()),
            None => pkg.text(part),
        }
    }

    /// Puts every sheet back as it was.
    pub(crate) fn restore(self, pkg: &mut Package) { for (i, bytes) in self.0 { pkg.parts[i].1 = bytes; } }
}

/// The rows of the sheets being saved, by part: in the package their
/// `sheetData` is empty until something needs the cells there, or it is written.
pub(crate) struct Rows(HashMap<String, String>);

const EMPTY: &str = "<sheetData></sheetData>";

impl Rows {
    /// IronCalc's parts as a package without rows, and the rows.
    pub(crate) fn of(parts: Vec<ironcalc::export::Part>) -> Result<(Package, Rows), pureoffice_opc::Error> {
        let (mut pkg, mut rows) = (Package::default(), HashMap::new());
        for p in parts {
            if p.name == "[Content_Types].xml" { pkg.content_types = ContentTypes::parse(&p.xml)?; continue }
            if let Some(r) = p.rows { rows.insert(p.name.clone(), r); }
            pkg.parts.push((p.name, p.xml.into_bytes().into()));
        }
        Ok((pkg, Rows(rows)))
    }

    /// Puts the rows of a sheet into its XML. They stay here if they have no
    /// place there, for [`Rows::finish`] to say so.
    pub(crate) fn put(&mut self, pkg: &mut Package, part: &str) {
        if !self.0.contains_key(part) { return }
        let Some((_, xml)) = pkg.parts.iter_mut().find(|(n, _)| n == part) else { return };
        let Some(at) = std::str::from_utf8(xml).ok().and_then(place) else { return };
        let Some(rows) = self.0.remove(part) else { return };
        *xml = [&xml[..at], rows.as_bytes(), &xml[at..]].concat().into();
    }

    pub(crate) fn put_all(&mut self, pkg: &mut Package) { for part in self.0.keys().cloned().collect::<Vec<_>>() { self.put(pkg, &part); } }

    /// Puts in what is left. An error rather than a sheet without its cells.
    pub(crate) fn finish(mut self, pkg: &mut Package) -> Result<(), crate::Error> {
        self.put_all(pkg);
        match self.0.keys().next() { Some(part) => Err(crate::Error::Corrupt(format!("no place for the cells of {part}"))), None => Ok(()) }
    }
}

/// Where the rows go in a sheet's XML. The same text can be in a comment of
/// something kept from the original file.
fn place(xml: &str) -> Option<usize> {
    let mut found = xml.match_indices(EMPTY).map(|(i, _)| i);
    let first = found.next()?;
    let at = if found.next().is_none() { first } else { crate::preserve::child_starts(xml, "sheetData").into_iter().find(|&i| xml[i..].starts_with(EMPTY))? };
    Some(at + "<sheetData>".len())
}

/// Two packages of the same workbook, but for when they were made.
#[cfg(test)]
pub(crate) fn assert_same(a: &Package, b: &Package) {
    assert_eq!(a.content_types, b.content_types);
    let names = |p: &Package| p.parts.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(a), names(b));
    // The chart ranges are written in no order.
    let json = |b: &[u8]| serde_json::from_slice::<serde_json::Value>(b).ok();
    for ((name, x), (_, y)) in a.parts.iter().zip(&b.parts) { assert!(x == y || name == "docProps/core.xml" || name.ends_with(".json") && json(x) == json(y), "{name}:\n{}\n{}", String::from_utf8_lossy(x), String::from_utf8_lossy(y)); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Around, Workbook};
    use pureoffice_opc::{FileKind, xml::{Node, parse}};

    const MARKS: [&str; 4] = ["r", "outlineLevel", "collapsed", "hidden"];

    fn marks(row: &Node) -> Vec<Option<&str>> { MARKS.iter().map(|k| row.attr(k)).collect() }

    /// The same element, spans aside.
    fn same(a: &Node, b: &Node) -> bool { a.name == b.name && a.attrs == b.attrs && a.text == b.text && a.children.len() == b.children.len() && a.children.iter().zip(&b.children).all(|(a, b)| same(a, b)) }

    /// Leaving the cells out of `xml` changes nothing for a parser but the
    /// cells: true if they could be.
    fn check(xml: &str) -> bool {
        let Some(light) = without(xml) else { return false };
        let (a, b) = match (parse(xml), parse(&light)) {
            (Some(a), Some(b)) => (a, b),
            // Damaged around the cells
            (None, None) => return true,
            _ => panic!("{xml}\n{light}"),
        };
        assert!(a.attrs == b.attrs && a.children.len() == b.children.len(), "{xml}\n{light}");
        let mut first = true;
        for (x, y) in a.children.iter().zip(&b.children) {
            if x.name != "sheetData" || !std::mem::take(&mut first) { assert!(same(x, y) && xml[x.span.0..x.span.1] == light[y.span.0..y.span.1], "{xml}\n{light}"); continue }
            assert_eq!(x.attrs, y.attrs);
            let marked: Vec<_> = x.children.iter().filter(|r| r.name == "row" && (r.attr("outlineLevel").is_some() || r.attr("collapsed").is_some())).map(marks).collect();
            assert_eq!(marked, y.children.iter().map(marks).collect::<Vec<_>>(), "{xml}\n{light}");
            assert!(y.children.iter().all(|r| r.children.is_empty()));
        }
        true
    }

    fn sheet(data: &str) -> String { format!("<worksheet xmlns=\"m\" xmlns:x=\"m\"><cols><col min=\"1\" max=\"2\"/></cols>{data}<pageMargins left=\"1\"/></worksheet>") }

    #[test]
    fn the_cells_are_left_out_and_the_outline_stays() {
        let rows = "<row r=\"1\" spans=\"1:2\"><c r=\"A1\" t=\"s\"><v>0</v></c></row><row r=\"2\" outlineLevel='1' hidden=\"1\"><c r=\"A2\"><f t=\"shared\" si=\"0\">A1&amp;\"&lt;sheetData>\"</f><v/></c></row>\n<row r=\"3\" collapsed=\"1\" />";
        assert_eq!(without(&sheet(&format!("<sheetData>{rows}</sheetData>"))).unwrap(), sheet("<sheetData><row r=\"2\" outlineLevel='1' hidden=\"1\"/><row r=\"3\" collapsed=\"1\" /></sheetData>"));
        // Around it anything goes, in it a prefix does.
        for xml in ["<x:sheetData><x:row r=\"1\"><x:c r=\"A1\"/></x:row></x:sheetData>", "<!-- <sheetData> --><sheetData ></sheetData>", "<a><sheetData><odd/></sheetData></a><sheetData><row r=\"7\"/></sheetData>",
            "<sheetData><row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><r><rPr><b/><sz val=\"9\"/></rPr><t xml:space=\"preserve\"> a</t></r></is></c></row></sheetData><mc:AlternateContent><mc:Choice/></mc:AlternateContent>"] { assert!(check(&sheet(xml)), "{xml}"); }
    }

    #[test]
    fn anything_unusual_among_the_cells_keeps_them() {
        for data in ["", "<sheetData/>", "<sheetData><row><c r=\"A1\"/></row></sheetData>", "<sheetData><row r=\"\"/></sheetData>", "<sheetData><row r=\"&#49;\"/></sheetData>", "<sheetData><!-- a --></sheetData>",
            "<sheetData><row r=\"1\"><c r=\"A1\"><v><![CDATA[1]]></v></c></row></sheetData>", "<sheetData><?a b?></sheetData>", "<sheetData><mc:AlternateContent/></sheetData>", "<sheetData><row r=\"1\"><extLst/></row></sheetData>",
            "<sheetData><row r=\"1\"><c r=\"A1\"><f t=\"dataTable\" ref=\"A1:A2\"/></c></row></sheetData>", "<sheetData><row r=\"1\" r=\"2\"/></sheetData>", "<sheetData><row r=\"1\" x:outlineLevel=\"1\"/></sheetData>",
            "<sheetData><row r=\"1\"><c r=\"A1\"><v>&nope;</v></c></row></sheetData>", "<sheetData><row r=\"1\"><c r=\"A1\"></row></sheetData>", "<sheetData><row r=\"1\"><c r=A1/></row></sheetData>", "<sheetData><row r=\"1\">", "<sheetData></x:sheetData>"] { assert_eq!(without(&sheet(data)), None, "{data}"); }
        assert_eq!(without("<sheetData><row r=\"1\"/></sheetData>"), None);
    }

    struct Random(u64);
    impl Random {
        fn below(&mut self, n: usize) -> usize { self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (self.0 >> 33) as usize % n }
        fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str { of[self.below(of.len())] }
        fn some(&mut self, of: &[&str], most: usize) -> String { (0..self.below(most + 1)).map(|_| self.pick(of)).collect() }
    }

    /// A sheet of random pieces: mostly the usual, one in `odd` out of the ordinary.
    fn random_sheet(r: &mut Random, odd: usize) -> String {
        let p = if r.below(6) == 0 { "x:" } else { "" };
        let mut data = String::new();
        for n in 1..=r.below(6) {
            let level = r.pick(&["", "", " outlineLevel=\"1\"", " outlineLevel=\"2\" hidden=\"1\"", " collapsed=\"1\"", " ht=\"20\" customHeight=\"1\"", " outlineLevel=\"0\""]);
            let at = if r.below(odd) == 0 { String::new() } else { format!(" r=\"{n}\"") };
            let mut cells = String::new();
            for c in ["A", "B", "C"] {
                let body = r.pick(&["", "<v>1.5</v>", "<f>A1+1</f><v>2</v>", "<v>&lt;sheetData&gt;</v>", "<is><t>pageSetup</t></is>", "<f t=\"shared\" ref=\"A1:A3\" si=\"0\">$B$1</f>", "<is><r><rPr><b/></rPr><t> x </t></r></is>"]);
                let body = if r.below(odd) == 0 { r.pick(&["<!--a-->", "<v><![CDATA[<row>]]></v>", "<f t=\"dataTable\" ref=\"A1:B2\" dt2D=\"1\" r1=\"C1\" r2=\"C2\"/><v>1</v>", "<extLst><ext uri=\"u\"/></extLst>", "<v>&bad;</v>", "<v>1</w>", "<mc:AlternateContent><mc:Choice><v>1</v></mc:Choice></mc:AlternateContent>"]) } else { body };
                let body = if p.is_empty() { body.to_string() } else { body.replace("</", "</x:").replace('<', "<x:").replace("<x:/x:", "</x:").replace("<x:!", "<!") };
                cells += &format!("<{p}c r=\"{c}{n}\"{}>{body}</{p}c>", r.pick(&["", " s=\"1\"", " t=\"str\"", " t='inlineStr'"]));
            }
            data += &if r.below(5) == 0 { format!("<{p}row{at}{level}/>") } else { format!("<{p}row{at}{level}>{cells}</{p}row>{}", r.pick(&["", "\n  "])) };
        }
        let data = match r.below(12) { 0 => String::new(), 1 => format!("<{p}sheetData/>"), 2 => format!("<!--<sheetData>--><{p}sheetData>{data}</{p}sheetData>"), _ => format!("<{p}sheetData>{data}</{p}sheetData>") };
        let before = r.some(&["<sheetPr><outlinePr summaryBelow=\"0\"/><tabColor rgb=\"FF00B050\"/><pageSetUpPr fitToPage=\"1\"/></sheetPr>", "<dimension ref=\"A1:C5\"/>", "<sheetViews><sheetView showFormulas=\"1\" view=\"pageBreakPreview\" workbookViewId=\"0\"><pane xSplit=\"900\" ySplit=\"600\" topLeftCell=\"B2\"/></sheetView></sheetViews>",
            "<sheetFormatPr defaultRowHeight=\"15\" outlineLevelRow=\"2\"/>", "<cols><col min=\"2\" max=\"3\" width=\"9\" outlineLevel=\"1\"/><col min=\"4\" max=\"4\" collapsed=\"1\"/></cols>"], 4);
        let after = r.some(&["<sheetProtection sheet=\"1\" objects=\"1\"/>", "<autoFilter ref=\"A1:B5\"><filterColumn colId=\"0\"><filters><filter val=\"a\"/></filters></filterColumn></autoFilter>", "<dataValidations count=\"1\"><dataValidation type=\"list\" sqref=\"B1\"><formula1>\"a,b\"</formula1></dataValidation></dataValidations>",
            "<printOptions gridLines=\"1\"/><pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/><pageSetup orientation=\"landscape\"/>", "<headerFooter><oddHeader>&amp;Ca</oddHeader></headerFooter>", "<rowBreaks count=\"1\"><brk id=\"3\" man=\"1\"/></rowBreaks>",
            "<mc:AlternateContent xmlns:mc=\"c\"><mc:Choice Requires=\"x\"><sheetData><row r=\"9\" outlineLevel=\"3\"/></sheetData></mc:Choice></mc:AlternateContent>", "<extLst><ext uri=\"{05C60535-1F16-4fd2-B633-F4F36F0B64E0}\"><x14:sparklineGroups xmlns:x14=\"y\" xmlns:xm=\"z\"><x14:sparklineGroup><x14:sparklines><x14:sparkline><xm:f>Sheet1!A1:C1</xm:f><xm:sqref>D1</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup></x14:sparklineGroups></ext></extLst>"], 5);
        format!("<?xml version=\"1.0\"?>\n<worksheet xmlns=\"m\" xmlns:x=\"m\">{before}{data}{after}</worksheet>")
    }

    /// Random sheets, whole and damaged: every reader finds the same in them
    /// with the cells set aside.
    #[test]
    fn readers_find_the_same_without_the_cells() {
        let wb = Workbook::new("w");
        let base = Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap();
        let sheets = crate::preserve::sheet_parts(&base, &base.main_part().unwrap());
        let mut r = Random(3);
        let (mut left_out, mut damaged) = (0, 0);
        for i in 0..3000 {
            let mut xml = random_sheet(&mut r, 40);
            // One in three has a piece dropped, repeated or put elsewhere.
            if i % 3 == 0 {
                let mut cut = || { let mut i = r.below(xml.len()); while !xml.is_char_boundary(i) { i -= 1; } i };
                let (a, b, c) = (cut(), cut(), cut());
                let piece = xml[a.min(b)..a.max(b).min(a.min(b) + 12)].to_string();
                if i % 2 == 0 { xml.replace_range(a.min(b)..a.min(b) + piece.len(), ""); } else { xml.insert_str(c, &piece); }
            }
            if check(&xml) { left_out += 1; damaged += usize::from(i % 3 == 0); }
            let mut pkg = base.clone();
            pkg.put(&sheets[0].1, xml, None);
            let whole = Around::read(&pkg, &wb.model, &sheets, &Aside::default());
            let aside = Aside::take(&mut pkg, &sheets);
            Around::read(&pkg, &wb.model, &sheets, &aside).assert_same(&whole);
        }
        assert!(left_out > 1500 && damaged > 100, "{left_out} {damaged}");
    }

    #[test]
    fn sheets_are_put_back_as_they_were() {
        let wb = Workbook::new("w");
        let mut pkg = Package::read(&wb.save(FileKind::Xlsx).unwrap()).unwrap();
        let sheets = crate::preserve::sheet_parts(&pkg, &pkg.main_part().unwrap());
        let part = sheets[0].1.clone();
        let xml = format!("\u{feff}{}", sheet("<sheetData><row r=\"1\"><c r=\"A1\"><v>1</v></c></row></sheetData>"));
        pkg.put(&part, xml.clone(), None);
        let before = pkg.clone();
        let aside = Aside::take(&mut pkg, &sheets);
        assert!(!pkg.text(&part).unwrap().contains("<row") && aside.text(&pkg, &part) == before.text(&part));
        aside.restore(&mut pkg);
        assert!(pkg.parts == before.parts && pkg.get(&part) == Some(xml.as_bytes()));
    }

    #[test]
    fn rows_go_into_the_sheet_or_saving_fails() {
        let rows = |xml: &str| {
            let mut pkg = Package::new();
            pkg.put("s.xml", xml, None);
            let done = Rows(HashMap::from([("s.xml".to_string(), "<row r=\"1\"/>".to_string())])).finish(&mut pkg);
            done.map(|_| pkg.text("s.xml").unwrap())
        };
        assert_eq!(rows("<w><cols/><sheetData></sheetData><a/></w>").unwrap(), "<w><cols/><sheetData><row r=\"1\"/></sheetData><a/></w>");
        // The place in a comment is not the place.
        assert_eq!(rows("<w><a><!--<sheetData></sheetData>--></a><sheetData></sheetData></w>").unwrap(), "<w><a><!--<sheetData></sheetData>--></a><sheetData><row r=\"1\"/></sheetData></w>");
        for xml in ["<w/>", "<w><sheetData/></w>", "<w><a><sheetData></sheetData></a><b><sheetData></sheetData></b></w>"] { assert!(rows(xml).unwrap_err().to_string().contains("s.xml"), "{xml}"); }
    }
}
