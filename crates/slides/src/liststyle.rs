//! A text body's own `a:lstStyle`, kept when the body is written again. A
//! layout's or master's placeholder hands it down to the slides, so what is
//! edited there goes into it, as PowerPoint does.

use crate::xml::{self, El};
use crate::{Align, Para, Rgb, TextBody, hex};

#[derive(Clone, Debug, Default)]
pub struct ListStyle {
    /// As read; empty when there is none.
    pub(crate) xml: String,
    /// The first paragraph of each level as read: what differs from it now was
    /// edited. Only layout and master placeholders record it.
    was: Vec<Para>,
}

const PPR: [&str; 17] = ["lnSpc", "spcBef", "spcAft", "buClrTx", "buClr", "buSzTx", "buSzPct", "buSzPts", "buFontTx", "buFont", "buNone", "buAutoNum", "buChar", "buBlip", "tabLst", "defRPr", "extLst"];
const RPR: [&str; 20] = ["ln", "noFill", "solidFill", "gradFill", "blipFill", "pattFill", "grpFill", "effectLst", "effectDag", "highlight", "uLnTx", "uLn", "uFillTx", "uFill", "latin", "ea", "cs", "sym", "hlinkClick", "hlinkMouseOver"];

/// The formatting a placeholder's paragraph hands down: its own and its first run's.
#[derive(PartialEq)]
struct Look { size: f32, bold: bool, italic: bool, underline: bool, color: Option<Rgb>, font: Option<String> }

fn look(p: &Para) -> Look {
    let i = p.inherited.clone().unwrap_or_default();
    match p.runs.iter().find(|r| r.text != "\n") {
        Some(r) => Look { size: r.size.unwrap_or(p.def_size), bold: r.bold, italic: r.italic, underline: r.underline, color: r.color, font: r.font.clone() },
        None => Look { size: p.def_size, bold: i.bold, italic: i.italic, underline: i.underline, color: i.color, font: i.font },
    }
}

fn firsts(paras: &[Para]) -> Vec<&Para> {
    let mut out: Vec<&Para> = vec![];
    for p in paras { if out.iter().all(|q| q.level != p.level) { out.push(p); } }
    out
}

fn set(e: &mut El, k: &str, v: &str) {
    match e.attrs.iter_mut().find(|a| a.0 == k) { Some(a) => a.1 = v.into(), None => e.attrs.push((k.into(), v.into())) }
}

/// The child `local` of `e`, added where the schema's `order` has it.
fn child<'a>(e: &'a mut El, local: &str, order: &[&str]) -> &'a mut El {
    let at = e.kids.iter().position(|k| k.local() == local).unwrap_or_else(|| {
        let rank = |l: &str| order.iter().position(|o| *o == l).unwrap_or(order.len());
        let at = e.kids.iter().position(|k| rank(k.local()) > rank(local)).unwrap_or(e.kids.len());
        e.kids.insert(at, El { name: format!("a:{local}"), ..Default::default() });
        at
    });
    &mut e.kids[at]
}

impl ListStyle {
    pub(crate) fn read(body: &El) -> ListStyle {
        ListStyle { xml: body.el("lstStyle").filter(|l| !l.kids.is_empty()).map(xml::to_string).unwrap_or_default(), was: vec![] }
    }
}

impl TextBody {
    /// Edits from here on belong to the placeholder's list style.
    pub(crate) fn record_list_style(&mut self) { self.list_style.0.was = firsts(&self.paras).into_iter().cloned().collect(); }

    /// The `a:lstStyle` to write: the one read, with what was edited in a
    /// layout's or master's placeholder.
    pub(crate) fn list_style_xml(&self) -> String {
        let l = &self.list_style.0;
        let kept = || if l.xml.is_empty() { "<a:lstStyle/>".into() } else { l.xml.clone() };
        let now = firsts(&self.paras);
        let edits: Vec<(&Para, &Para)> = l.was.iter().filter_map(|w| now.iter().find(|p| p.level == w.level).map(|p| (w, *p))).filter(|(w, p)| w.align != p.align || w.bullet != p.bullet || w.numbered != p.numbered || look(w) != look(p)).collect();
        if edits.is_empty() { return kept(); }
        let Some(mut root) = xml::parse(&kept()) else { return kept() };
        let names: Vec<String> = std::iter::once("defPPr".to_string()).chain((1..=9).map(|n| format!("lvl{n}pPr"))).collect();
        let order: Vec<&str> = names.iter().map(String::as_str).collect();
        for (w, p) in edits {
            let level = child(&mut root, order[(p.level as usize + 1).min(9)], &order);
            if w.align != p.align { set(level, "algn", match p.align { Align::Left => "l", Align::Center => "ctr", Align::Right => "r", Align::Justify => "just" }); }
            if (w.bullet, w.numbered) != (p.bullet, p.numbered) {
                level.kids.retain(|k| !matches!(k.local(), "buNone" | "buAutoNum" | "buChar" | "buBlip"));
                match (p.bullet, p.numbered) {
                    (true, true) => set(child(level, "buAutoNum", &PPR), "type", "arabicPeriod"),
                    (true, false) => set(child(level, "buChar", &PPR), "char", "•"),
                    _ => { child(level, "buNone", &PPR); }
                }
            }
            let (was, is) = (look(w), look(p));
            if was == is { continue; }
            let run = child(level, "defRPr", &PPR);
            if was.size != is.size { set(run, "sz", &((is.size * 100.).round() as i64).to_string()); }
            if was.bold != is.bold { set(run, "b", if is.bold { "1" } else { "0" }); }
            if was.italic != is.italic { set(run, "i", if is.italic { "1" } else { "0" }); }
            if was.underline != is.underline { set(run, "u", if is.underline { "sng" } else { "none" }); }
            if was.color != is.color {
                run.kids.retain(|k| !k.local().ends_with("Fill") || k.local() == "uFill");
                if let Some(c) = is.color {
                    let scheme = p.runs.iter().find(|r| r.text != "\n").and_then(|r| r.scheme.0.clone()).filter(|(s, x)| *s == c && !x.is_empty()).and_then(|(_, x)| xml::parse(&x));
                    child(run, "solidFill", &RPR).kids = vec![scheme.unwrap_or_else(|| El { name: "a:srgbClr".into(), attrs: vec![("val".into(), hex(c))], ..Default::default() })];
                }
            }
            if was.font != is.font {
                run.kids.retain(|k| !matches!(k.local(), "latin" | "ea"));
                if let Some(f) = &is.font { for tag in ["latin", "ea"] { set(child(run, tag, &RPR), "typeface", f); } }
            }
        }
        xml::to_string(&root)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Align, Presentation, Run, Shape};

    fn title(shapes: &[Shape]) -> &Shape { shapes.iter().find(|s| s.ph.as_ref().is_some_and(|p| p.0 == "ctrTitle")).unwrap() }
    fn subtitle(shapes: &[Shape]) -> &Shape { shapes.iter().find(|s| s.ph.as_ref().is_some_and(|p| p.0 == "subTitle")).unwrap() }
    fn look(s: &Shape) -> (Align, f32, bool, (i64, i64, i64, i64)) { let p = &s.text.as_ref().unwrap().paras[0]; (p.align, p.def_size, p.bullet, (s.x, s.y, s.w, s.h)) }

    #[test]
    fn changing_the_slide_size_keeps_placeholder_formatting() {
        let mut p = Presentation::new();
        let was = [look(title(&p.slides[0].shapes)), look(subtitle(&p.slides[0].shapes))];
        assert_eq!((was[0].0, was[0].1, was[1].0, was[1].1, was[1].2), (Align::Center, 60., Align::Center, 24., false));
        let check = |p: &Presentation, when: &str| for (s, w) in [title(&p.slides[0].shapes), subtitle(&p.slides[0].shapes)].into_iter().zip(&was) { let now = look(s); assert_eq!((now.0, now.1, now.2), (w.0, w.1, w.2), "{when}: {}", s.name); };
        p.resize(9_144_000, 6_858_000);
        check(&p, "4:3");
        check(&Presentation::open(&p.save().unwrap()).unwrap(), "4:3, reopened");
        p.resize(12_192_000, 6_858_000);
        check(&p, "back to 16:9");
        assert_eq!([look(title(&p.slides[0].shapes)), look(subtitle(&p.slides[0].shapes))], was, "and in the same place");
        // A slide added afterwards takes the layout's formatting too.
        let mut q = Presentation::open(&p.save().unwrap()).unwrap();
        check(&q, "back to 16:9, reopened");
        let layout = q.slides[0].layout.clone();
        let at = q.add_slide(Some(0), layout.as_deref());
        assert_eq!(look(title(&q.slides[at].shapes)), was[0]);
    }

    #[test]
    fn a_layout_edit_goes_into_its_list_style() {
        let mut p = Presentation::new();
        let layout = p.slides[0].layout.clone().unwrap();
        assert!(p.ensure_master_part(&layout));
        let edit = |p: &mut Presentation, f: &dyn Fn(&mut crate::Para)| {
            let s = p.master_shapes_mut(&layout).unwrap().iter_mut().find(|s| s.ph.as_ref().is_some_and(|p| p.0 == "ctrTitle")).unwrap();
            f(&mut s.text.as_mut().unwrap().paras[0]);
            s.dirty = true;
            p.master_changed(&layout).unwrap();
        };
        // One thing at a time: what isn't edited stays as the layout had it.
        edit(&mut p, &|q| q.align = Align::Right);
        assert_eq!(look(title(&p.slides[0].shapes)).0, Align::Right);
        assert_eq!(look(title(&p.slides[0].shapes)).1, 60.);
        edit(&mut p, &|q| { let r: &mut Run = &mut q.runs[0]; r.size = Some(48.); r.bold = true; r.color = Some(0xAA3366); r.font = Some("Arial".into()); });
        let check = |p: &Presentation, when: &str| {
            let t = title(&p.slides[0].shapes).text.as_ref().unwrap();
            let i = t.paras[0].inherited.clone().unwrap();
            assert_eq!((i.align, i.size, i.bold, i.color, i.font.as_deref()), (Align::Right, 48., true, Some(0xAA3366), Some("Arial")), "{when}");
            assert_eq!(look(subtitle(&p.slides[0].shapes)).0, Align::Center, "{when}: the subtitle keeps its own");
        };
        check(&p, "edited");
        let bytes = p.save().unwrap();
        let xml = pureoffice_opc::Package::read(&bytes).unwrap().text(&layout).unwrap();
        assert!(xml.contains(r#"<a:lstStyle><a:lvl1pPr algn="r"><a:defRPr sz="4800" b="1"><a:solidFill><a:srgbClr val="AA3366"/></a:solidFill><a:latin typeface="Arial"/><a:ea typeface="Arial"/></a:defRPr></a:lvl1pPr></a:lstStyle>"#), "{xml}");
        check(&Presentation::open(&bytes).unwrap(), "reopened");
        // Taking an edit back gives the layout's own formatting again.
        edit(&mut p, &|q| { q.align = Align::Center; let r = &mut q.runs[0]; r.size = None; r.bold = false; });
        assert_eq!((look(title(&p.slides[0].shapes)).0, look(title(&p.slides[0].shapes)).1), (Align::Center, 60.));
    }

    #[test]
    fn a_text_box_keeps_its_own_list_style() {
        let mut p = Presentation::new();
        let part = p.slides[0].part.clone();
        let own = r#"<a:lstStyle><a:lvl1pPr algn="r"><a:defRPr sz="3200" i="1"/></a:lvl1pPr></a:lstStyle>"#;
        let sp = format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="77" name="Box"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/>{own}<a:p><a:r><a:rPr lang="zh-CN"/><a:t>Own</a:t></a:r></a:p></p:txBody></p:sp></p:spTree>"#);
        let mut pkg = pureoffice_opc::Package::read(&p.save().unwrap()).unwrap();
        let xml = pkg.text(&part).unwrap().replace("</p:spTree>", &sp);
        pkg.put(&part, xml, None);
        p = Presentation::open(&pkg.write()).unwrap();
        let s = p.slides[0].shapes.iter_mut().find(|s| s.id == 77).unwrap();
        s.text.as_mut().unwrap().paras[0].runs[0].text = "Typed".into();
        s.dirty = true;
        p.slides[0].dirty = true;
        let out = pureoffice_opc::Package::read(&p.save().unwrap()).unwrap().text(&part).unwrap();
        assert!(out.contains(own) && out.contains("Typed"), "{out}");
    }
}
