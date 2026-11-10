//! Per-sheet print settings (`sheetPr/pageSetUpPr`, `printOptions`,
//! `pageMargins`, `pageSetup`). IronCalc writes none of these, so the
//! package merge already passes a source file's values through untouched;
//! this module parses them for the 页面设置 dialog and re-injects edited
//! sheets the way [`crate::autofilter::apply`] does. Attributes we do not
//! model (dpi, pageOrder, firstPageNumber, …) are dropped once a sheet is
//! edited — acceptable, and noted in the docs.

use crate::Workbook;
use pureoffice_opc::Package;
use quick_xml::Reader;
use quick_xml::events::Event;

#[derive(Clone, Debug, PartialEq)]
pub struct PageSetup {
    /// pageSetup @paperSize: 1 = Letter, 5 = Legal, 8 = A3, 9 = A4.
    pub paper: i32,
    pub landscape: bool,
    /// Zoom percent when `fit` is off.
    pub scale: i32,
    /// sheetPr/pageSetUpPr @fitToPage.
    pub fit: bool,
    /// fitToWidth / fitToHeight in pages; 0 = as many as needed.
    pub fit_w: i32,
    pub fit_h: i32,
    /// left right top bottom header footer, inches.
    pub margins: [f64; 6],
    /// printOptions.
    pub grid: bool,
    pub headings: bool,
    pub h_center: bool,
    pub v_center: bool,
}

impl Default for PageSetup {
    /// Excel's 普通 defaults (A4 portrait, 100%, normal margins).
    fn default() -> Self {
        PageSetup {
            paper: 9,
            landscape: false,
            scale: 100,
            fit: false,
            fit_w: 1,
            fit_h: 1,
            margins: [0.7, 0.7, 0.75, 0.75, 0.3, 0.3],
            grid: false,
            headings: false,
            h_center: false,
            v_center: false,
        }
    }
}

/// Sheet XML → `PageSetup`, or `None` when none of the four elements is
/// present (the sheet then uses `PageSetup::default()`).
pub fn parse(xml: &str) -> Option<PageSetup> {
    let mut p = PageSetup::default();
    let mut seen = false;
    let mut r = Reader::from_str(xml);
    loop {
        match r.read_event() {
            Ok(Event::Empty(e)) | Ok(Event::Start(e)) => {
                let f = |name: &[u8]| {
                    let mut v = String::new();
                    for a in e.attributes().flatten() {
                        if a.key.local_name().as_ref() == name {
                            v = a.unescape_value().map(|v| v.into_owned()).unwrap_or_default();
                        }
                    }
                    v
                };
                let b = |n: &[u8]| f(n) == "1" || f(n) == "true";
                let i = |n: &[u8]| f(n).parse::<i32>().unwrap_or(0);
                let d = |n: &[u8]| f(n).parse::<f64>().unwrap_or(0.);
                match e.local_name().as_ref() {
                    b"pageSetUpPr" => {
                        seen = true;
                        p.fit = b(b"fitToPage");
                    }
                    b"printOptions" => {
                        seen = true;
                        p.grid = b(b"gridLines");
                        p.headings = b(b"headings");
                        p.h_center = b(b"horizontalCentered");
                        p.v_center = b(b"verticalCentered");
                    }
                    b"pageMargins" => {
                        seen = true;
                        p.margins = [d(b"left"), d(b"right"), d(b"top"), d(b"bottom"), d(b"header"), d(b"footer")];
                    }
                    b"pageSetup" => {
                        seen = true;
                        p.paper = i(b"paperSize").max(1);
                        p.landscape = f(b"orientation") == "landscape";
                        let s = i(b"scale");
                        p.scale = if s > 0 { s } else { 100 };
                        p.fit_w = i(b"fitToWidth");
                        p.fit_h = i(b"fitToHeight");
                        let _ = s;
                    }
                    _ => continue,
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    seen.then_some(p)
}

fn bool_attr(name: &str, v: bool) -> String {
    if v { format!(" {name}=\"1\"") } else { String::new() }
}

/// `None` when every flag is false — the element is then omitted.
fn opts_xml(p: &PageSetup) -> Option<String> {
    (p.grid || p.headings || p.h_center || p.v_center).then(|| {
        format!(
            "<printOptions{}{}{}{}/>",
            bool_attr("gridLines", p.grid),
            bool_attr("headings", p.headings),
            bool_attr("horizontalCentered", p.h_center),
            bool_attr("verticalCentered", p.v_center)
        )
    })
}

fn margins_xml(p: &PageSetup) -> String {
    let [l, r, t, b, h, f] = p.margins;
    format!("<pageMargins left=\"{l}\" right=\"{r}\" top=\"{t}\" bottom=\"{b}\" header=\"{h}\" footer=\"{f}\"/>")
}

fn setup_xml(p: &PageSetup) -> String {
    let mut s = format!("<pageSetup paperSize=\"{}\"", p.paper);
    if p.landscape {
        s += " orientation=\"landscape\"";
    }
    if p.fit {
        s += &format!(" fitToWidth=\"{}\" fitToHeight=\"{}\"", p.fit_w.max(0), p.fit_h.max(0));
    } else if p.scale != 100 {
        s += &format!(" scale=\"{}\"", p.scale.clamp(10, 400));
    }
    s + "/>"
}

/// Set `<pageSetUpPr>` inside `<sheetPr>` (creating the latter); `None`
/// removes just that child and leaves sheetPr's other children.
fn set_page_setup_pr(xml: &str, frag: Option<&str>) -> String {
    let Some(start) = xml.find("<sheetPr") else {
        return match frag {
            Some(f) => crate::preserve::set_child(xml, "sheetPr", crate::preserve::SHEET_ORDER, Some(&format!("<sheetPr>{f}</sheetPr>"))),
            None => xml.to_string(),
        };
    };
    let Some(gt) = xml[start..].find('>').map(|i| start + i) else { return xml.to_string() };
    if xml[..gt].ends_with('/') {
        // <sheetPr ../>
        let mut out = xml[..gt].trim_end_matches('/').to_string();
        out.push('>');
        out.push_str(frag.unwrap_or(""));
        out.push_str(&xml[gt..]);
        return out;
    }
    let Some(close) = xml[gt..].find("</sheetPr>").map(|i| gt + i) else { return xml.to_string() };
    let inner = &xml[gt + 1..close];
    // Drop any existing pageSetUpPr (empty-element or paired form).
    let mut inner_out = String::with_capacity(inner.len());
    let mut rest = inner;
    while let Some(i) = rest.find("<pageSetUpPr") {
        inner_out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(j) = rest.find("</pageSetUpPr>") {
            rest = &rest[j + "</pageSetUpPr>".len()..];
        } else if let Some(j) = rest.find("/>") {
            rest = &rest[j + 2..];
        } else {
            break;
        }
    }
    inner_out.push_str(rest);
    format!("{}{inner_out}{}{}", &xml[..gt + 1], frag.unwrap_or(""), &xml[close..])
}

/// After `preserve::merge` + `autofilter::apply`: rewrite the four print
/// elements on sheets the user edited (`wb.print_dirty`); untouched sheets
/// keep whatever merge already carried over.
pub fn apply(pkg: &mut Package, wb: &Workbook) {
    if wb.print_dirty.is_empty() {
        return;
    }
    let Some(main) = pkg.main_part() else { return };
    for (name, part) in crate::preserve::sheet_parts(pkg, &main) {
        let Some(ps) = wb.print.get(&name).filter(|_| wb.print_dirty.contains(&name)) else { continue };
        let Some(xml) = pkg.text(&part) else { continue };
        let xml = set_page_setup_pr(&xml, ps.fit.then_some("<pageSetUpPr fitToPage=\"1\"/>"));
        let xml = crate::preserve::set_child(&xml, "printOptions", crate::preserve::SHEET_ORDER, opts_xml(ps).as_deref());
        let xml = crate::preserve::set_child(&xml, "pageMargins", crate::preserve::SHEET_ORDER, Some(&margins_xml(ps)));
        let xml = crate::preserve::set_child(&xml, "pageSetup", crate::preserve::SHEET_ORDER, Some(&setup_xml(ps)));
        pkg.put(&part, xml, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Workbook;
    use pureoffice_opc::FileKind;

    #[test]
    fn page_setup_round_trip() {
        let mut w = Workbook::new("p");
        w.fill(0, &[vec!["a".into(), "b".into()], vec!["1".into(), "2".into()]]).unwrap();
        let mut ps = PageSetup::default();
        ps.landscape = true;
        ps.fit = true;
        ps.fit_w = 1;
        ps.fit_h = 0;
        ps.grid = true;
        ps.h_center = true;
        ps.margins = [1.0, 1.0, 1.0, 1.0, 0.5, 0.5];
        w.set_page_setup(0, ps.clone());
        let bytes = w.save(FileKind::Xlsx).unwrap();
        let pkg = Package::read(&bytes).unwrap();
        let main = pkg.main_part().unwrap();
        let (_, part) = crate::preserve::sheet_parts(&pkg, &main)[0].clone();
        let xml = pkg.text(&part).unwrap();
        for needle in ["<pageSetUpPr fitToPage=\"1\"/>", "orientation=\"landscape\"", "fitToWidth=\"1\"", "gridLines=\"1\"", "horizontalCentered=\"1\"", "left=\"1\""] {
            assert!(xml.contains(needle), "{needle} missing in {xml}");
        }
        let w2 = Workbook::open(&bytes, FileKind::Xlsx, "p").unwrap();
        let got = w2.page_setup(0);
        assert_eq!(got, ps);
    }

    #[test]
    fn passthrough_keeps_original() {
        let mut w = Workbook::new("p");
        w.fill(0, &[vec!["a".into()]]).unwrap();
        let bytes = w.save(FileKind::Xlsx).unwrap();
        // no edit → no print elements written at all
        let pkg = Package::read(&bytes).unwrap();
        let main = pkg.main_part().unwrap();
        let (_, part) = crate::preserve::sheet_parts(&pkg, &main)[0].clone();
        assert!(!pkg.text(&part).unwrap().contains("<pageSetup"));
    }
}
