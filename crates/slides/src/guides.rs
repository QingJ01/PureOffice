//! 参考线 and 网格 (`ppt/viewProps.xml`): the guides of the slide view
//! (`p:slideViewPr/p:cSldViewPr/p:guideLst`, positions in 1/8 pt), whether
//! objects snap to the grid, guide visibility and the grid spacing.

use crate::xml::{El, parse, start_tag};
use crate::{EMU_PER_PT, Presentation};
use pureoffice_opc::{REL, Rel, next_rel_id};

#[derive(Clone, Debug, PartialEq)]
pub struct Guide {
    /// A horizontal line (`orient="horz"`); else vertical.
    pub horz: bool,
    /// From the slide's top (horizontal) or left edge, EMU.
    pub pos: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub guides: Vec<Guide>,
    pub show_guides: bool,
    pub snap_grid: bool,
    pub snap_objects: bool,
    /// Grid spacing in EMU (`p:gridSpacing cx`).
    pub grid: i64,
    /// Changed since reading: written on save.
    pub dirty: bool,
}

impl Default for View {
    fn default() -> Self { View { guides: vec![], show_guides: false, snap_grid: true, snap_objects: false, grid: 72008, dirty: false } }
}

const VIEW_CT: &str = "application/vnd.openxmlformats-officedocument.presentationml.viewProps+xml";
const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
/// 1/8 pt to EMU.
fn emu(pos: i64) -> i64 { (pos as f64 * EMU_PER_PT / 8.).round() as i64 }
fn eighths(emu: i64) -> i64 { (emu as f64 * 8. / EMU_PER_PT).round() as i64 }
/// A guide position as it will be saved (1/8 pt steps).
pub fn quantize(pos: i64) -> i64 { emu(eighths(pos)) }
fn on(v: Option<&str>, default: bool) -> bool { v.map_or(default, |v| matches!(v, "1" | "true")) }

pub(crate) fn read(xml: &str) -> View {
    let Some(root) = parse(xml) else { return View::default() };
    let c = root.path(&["slideViewPr", "cSldViewPr"]);
    let guides = c.and_then(|c| c.el("guideLst")).map(|l| l.kids.iter().filter(|g| g.local() == "guide").map(|g| Guide { horz: g.attr("orient") == Some("horz"), pos: emu(g.int("pos").unwrap_or(0).clamp(-1_000_000, 1_000_000)) }).collect()).unwrap_or_default();
    let grid = root.el("gridSpacing").and_then(|g| g.int("cx")).filter(|v| (12_700..=5_080_000).contains(v)).unwrap_or(72008);
    View { guides, show_guides: on(c.and_then(|c| c.attr("showGuides")), false), snap_grid: on(c.and_then(|c| c.attr("snapToGrid")), true), snap_objects: on(c.and_then(|c| c.attr("snapToObjects")), false), grid, dirty: false }
}

fn slide_view_xml(v: &View, cview: &str) -> String {
    let guides: String = v.guides.iter().map(|g| format!(r#"<p:guide{} pos="{}"/>"#, if g.horz { r#" orient="horz""# } else { "" }, eighths(g.pos))).collect();
    format!(r#"<p:slideViewPr><p:cSldViewPr snapToGrid="{}" snapToObjects="{}" showGuides="{}">{cview}<p:guideLst>{guides}</p:guideLst></p:cSldViewPr></p:slideViewPr>"#, u8::from(v.snap_grid), u8::from(v.snap_objects), u8::from(v.show_guides))
}

/// `xml` with a root that can take our elements: an empty one (`<p:viewPr/>`)
/// is opened, and the prefixes they use are declared.
fn open_root(xml: &str, root: &El) -> String {
    let (end, empty) = start_tag(xml, root);
    let mut tag = xml[root.span.0..end - 1 - empty as usize].trim_end().to_string();
    for ns in NS.split(' ') {
        let prefix = ns.split('=').next().unwrap_or_default();
        if prefix != "xmlns:r" && !root.attrs.iter().any(|(k, _)| k == prefix) { tag.push(' '); tag.push_str(ns); }
    }
    let close = if empty { format!("</{}>", root.name) } else { String::new() };
    format!("{}{tag}>{close}{}", &xml[..root.span.0], &xml[end..])
}

/// `xml` with the slide view and grid of `v`; everything else is kept.
pub(crate) fn patch(xml: Option<&str>, v: &View) -> String {
    const CVIEW: &str = r#"<p:cViewPr varScale="1"><p:scale><a:sx n="100" d="100"/><a:sy n="100" d="100"/></p:scale><p:origin x="0" y="0"/></p:cViewPr>"#;
    let grid = format!(r#"<p:gridSpacing cx="{0}" cy="{0}"/>"#, v.grid);
    let opened = xml.and_then(|x| parse(x).filter(|r| r.local() == "viewPr").map(|r| open_root(x, &r)));
    let Some((xml, root)) = opened.as_deref().and_then(|x| parse(x).map(|r| (x, r))) else {
        return format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{}<p:viewPr {NS}>{}{grid}</p:viewPr>"#, "\n", slide_view_xml(v, CVIEW));
    };
    let raw = |e: &El| &xml[e.span.0..e.span.1];
    let old = root.el("slideViewPr");
    let cview = old.and_then(|s| s.path(&["cSldViewPr", "cViewPr"])).map(raw).unwrap_or(CVIEW);
    let mut edits: Vec<((usize, usize), String)> = vec![];
    let after_root = || start_tag(xml, &root).0;
    match old {
        Some(s) => edits.push((s.span, slide_view_xml(v, cview))),
        None => { let at = root.el("normalViewPr").map_or_else(after_root, |n| n.span.1); edits.push(((at, at), slide_view_xml(v, cview))); }
    }
    match root.el("gridSpacing") {
        Some(g) => edits.push((g.span, grid)),
        None => { let at = root.el("extLst").map_or_else(|| xml[..root.span.1].rfind("</").unwrap_or(root.span.1), |e| e.span.0); edits.push(((at, at), grid)); }
    }
    edits.sort_by_key(|e| e.0);
    let mut out = String::new();let mut pos = 0;
    for ((a, b), rep) in edits { out.push_str(&xml[pos..a]); out.push_str(&rep); pos = b; }
    out.push_str(&xml[pos..]);out
}

impl Presentation {
    fn view_part(&self) -> Option<String> { self.pkg.rels(&self.main).into_iter().find(|r| r.short_kind() == "viewProps").map(|r| r.target) }
    pub(crate) fn read_view(&mut self) { self.view = self.view_part().and_then(|p| self.pkg.text(&p)).map(|x| read(&x)).unwrap_or_default(); }
    pub(crate) fn write_view(&mut self) {
        let existing = self.view_part();
        let target = existing.clone().unwrap_or_else(|| "ppt/viewProps.xml".into());
        let xml = patch(self.pkg.text(&target).as_deref(), &self.view);
        self.pkg.put(&target, xml, Some(VIEW_CT));
        if existing.is_none() { let mut rels = self.pkg.rels(&self.main); rels.push(Rel { id: next_rel_id(&rels), kind: format!("{REL}/viewProps"), target, external: false }); self.pkg.set_rels(&self.main.clone(), &rels); }
        self.view.dirty = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guides_grid_and_snapping_round_trip() {
        let mut p = Presentation::new();
        assert_eq!(p.view.guides, vec![], "the blank deck has none");
        p.view.guides = vec![Guide { horz: true, pos: 3_429_000 }, Guide { horz: false, pos: 6_096_000 }];
        p.view.show_guides = true;p.view.snap_grid = false;p.view.grid = 180_000;p.view.dirty = true;
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(back.view.guides, p.view.guides);
        assert!(back.view.show_guides && !back.view.snap_grid);assert_eq!(back.view.grid, 180_000);
        // Other view settings are kept.
        let xml = back.pkg.text("ppt/viewProps.xml").unwrap();
        assert!(xml.contains("<p:normalViewPr>") && xml.contains(r#"<p:guide orient="horz" pos="2160"/>"#), "{xml}");
    }

    /// A file whose view settings are an empty element keeps an edit through
    /// save and reopen.
    #[test]
    fn an_empty_view_props_part_takes_guides_and_grid() {
        let mut p = Presentation::new();
        p.pkg.put("ppt/viewProps.xml", format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<p:viewPr {NS}/>"), Some(VIEW_CT));
        let mut p = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(p.pkg.text("ppt/viewProps.xml").unwrap().matches("viewPr").count(), 1);
        assert_eq!(p.view, View::default());
        p.view.guides = vec![Guide { horz: false, pos: 6_096_000 }];
        p.view.show_guides = true; p.view.grid = 180_000; p.view.dirty = true;
        let mut back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!((&back.view.guides, back.view.show_guides, back.view.grid), (&p.view.guides, true, 180_000));
        back.view.grid = 91_440; back.view.dirty = true;
        let again = Presentation::open(&back.save().unwrap()).unwrap();
        assert_eq!((again.view.guides, again.view.grid), (p.view.guides, 91_440));
    }

    #[test]
    fn foreign_view_props_keep_their_other_views() {
        let xml = format!(r#"<?xml version="1.0"?><p:viewPr {NS} lastView="sldView"><p:normalViewPr><p:restoredLeft sz="15620"/></p:normalViewPr><p:slideViewPr><p:cSldViewPr snapToGrid="0"><p:cViewPr><p:scale><a:sx n="75" d="100"/><a:sy n="75" d="100"/></p:scale><p:origin x="10" y="20"/></p:cViewPr><p:guideLst><p:guide orient="horz" pos="1620"/><p:guide pos="2880"/></p:guideLst></p:cSldViewPr></p:slideViewPr><p:notesTextViewPr><p:cViewPr><p:scale><a:sx n="1" d="1"/><a:sy n="1" d="1"/></p:scale><p:origin x="0" y="0"/></p:cViewPr></p:notesTextViewPr><p:extLst/></p:viewPr>"#);
        let v = read(&xml);
        assert_eq!(v.guides, vec![Guide { horz: true, pos: emu(1620) }, Guide { horz: false, pos: emu(2880) }]);
        assert!(!v.snap_grid && !v.show_guides);assert_eq!(v.grid, 72008);
        let mut w = v.clone();w.guides.pop();w.grid = 91440;
        let out = patch(Some(&xml), &w);
        assert!(out.contains(r#"<a:sx n="75" d="100"/>"#) && out.contains("<p:notesTextViewPr>") && out.contains(r#"<p:gridSpacing cx="91440" cy="91440"/><p:extLst/>"#), "{out}");
        assert_eq!(read(&out).guides, w.guides);
        // An empty root is opened, not followed by the settings, whatever it
        // declares; what it says itself stays.
        for (xml, keeps) in [
            (format!(r#"<?xml version="1.0"?><p:viewPr {NS} lastView="sldView"/>"#), r#" lastView="sldView">"#),
            ("<p:viewPr xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" />\n<!-- </x> -->".into(), "<!-- </x> -->"),
            (r#"<viewPr xmlns="http://schemas.openxmlformats.org/presentationml/2006/main" x='a>b/>'></viewPr>"#.into(), "x='a>b/>'"),
        ] {
            let out = patch(Some(&xml), &w);
            assert_eq!(read(&out), w, "{out}");
            let root = parse(&out).unwrap();
            assert!(out.contains(keeps) && out[root.span.0..root.span.1].contains("gridSpacing"), "{out}");
            assert!(out[root.span.1..].trim().is_empty() || out[root.span.1..].trim().starts_with("<!--"), "one top-level element: {out}");
            for ns in ["xmlns:a=", "xmlns:p="] { assert_eq!(out.matches(ns).count(), 1, "{out}"); }
            assert_eq!(patch(Some(&out), &w), out, "the same again");
        }
        // No part at all: a new one.
        assert_eq!(read(&patch(None, &w)), w);
    }
}
