//! 动作设置 and 缩放定位: what clicking a shape does in 放映, written as the
//! `a:hlinkClick` of its `cNvPr` (`ppaction://hlinkshowjump?jump=…`,
//! `ppaction://hlinksldjump` with a slide relationship, or an external link).

use crate::xml::El;
use crate::{Kind, Presentation, Shape};
use pureoffice_opc::{REL, Rel, next_rel_id};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Next,
    Prev,
    First,
    Last,
    End,
    /// 跳转到幻灯片 `part` through relationship `rid`. `back`: a 缩放定位 that
    /// returns to its slide after showing the target.
    Slide { rid: String, part: String, back: bool },
    Url { rid: String, url: String },
    /// Another action (program, macro, custom show…): kept as written.
    Other,
}

/// The `a:ext` marking a 缩放定位 jump that comes back (`urn:pureoffice:slides`).
pub const ZOOM_EXT: &str = "{6F1C3D52-8E4B-4A5E-9B57-3C1A0E2D7B64}";
const JUMPS: [(&str, Action); 5] = [("nextslide", Action::Next), ("previousslide", Action::Prev), ("firstslide", Action::First), ("lastslide", Action::Last), ("endshow", Action::End)];

/// The action of a `cNvPr` (None: no click action, or a media clip's).
pub(crate) fn read(c: &El, rels: &[Rel]) -> Option<Action> {
    let h = c.el("hlinkClick")?;
    let act = h.attr("action").unwrap_or("");
    let rid = h.attr("r:id").or_else(|| h.attr("id")).unwrap_or("");
    let rel = rels.iter().find(|r| !rid.is_empty() && r.id == rid);
    Some(match act {
        "ppaction://media" => return None,
        a if a.starts_with("ppaction://hlinkshowjump") => { let jump = a.split("jump=").nth(1).unwrap_or(""); JUMPS.iter().find(|j| j.0 == jump).map_or(Action::Other, |j| j.1.clone()) }
        "ppaction://hlinksldjump" => match rel {
            Some(r) if !r.external && r.kind.ends_with("/slide") => Action::Slide { rid: rid.into(), part: r.target.clone(), back: h.find("ext").is_some_and(|e| e.attr("uri") == Some(ZOOM_EXT)) },
            _ => Action::Other,
        },
        "" => match rel { Some(r) if r.external => Action::Url { rid: rid.into(), url: r.target.clone() }, None if rid.is_empty() => return None, _ => Action::Other },
        _ => Action::Other,
    })
}

impl Action {
    /// The `a:hlinkClick` written for it ("" for [`Action::Other`], kept as read).
    pub fn xml(&self) -> String {
        match self {
            Action::Slide { rid, back: true, .. } => format!(r#"<a:hlinkClick r:id="{rid}" action="ppaction://hlinksldjump"><a:extLst><a:ext uri="{ZOOM_EXT}"><po:zoom xmlns:po="urn:pureoffice:slides" return="1"/></a:ext></a:extLst></a:hlinkClick>"#),
            Action::Slide { rid, .. } => format!(r#"<a:hlinkClick r:id="{rid}" action="ppaction://hlinksldjump"/>"#),
            Action::Url { rid, .. } => format!(r#"<a:hlinkClick r:id="{rid}"/>"#),
            Action::Other => String::new(),
            a => format!(r#"<a:hlinkClick r:id="" action="ppaction://hlinkshowjump?jump={}"/>"#, JUMPS.iter().find(|j| &j.1 == a).map_or("", |j| j.0)),
        }
    }
}

impl Presentation {
    /// The relationship from slide `ix` to slide part `target` (reused when present).
    pub fn slide_rel(&mut self, ix: usize, target: &str) -> String {
        let sp = self.slides[ix].part.clone();
        let mut rels = self.pkg.rels(&sp);
        if let Some(r) = rels.iter().find(|r| !r.external && r.kind.ends_with("/slide") && r.target == target) { return r.id.clone(); }
        let id = next_rel_id(&rels);
        rels.push(Rel { id: id.clone(), kind: format!("{REL}/slide"), target: target.into(), external: false });
        self.pkg.set_rels(&sp, &rels);
        id
    }

    /// The slide index a jump goes to.
    pub fn slide_of(&self, part: &str) -> Option<usize> { self.slides.iter().position(|s| s.part == part) }

    /// Before saving: jumps to deleted slides are dropped, with their relationships.
    pub(crate) fn drop_dangling_jumps(&mut self) {
        let parts: std::collections::HashSet<String> = self.slides.iter().map(|s| s.part.clone()).collect();
        fn clear(shapes: &mut [Shape], parts: &std::collections::HashSet<String>) -> bool {
            let mut hit = false;
            for s in shapes {
                if matches!(&s.action, Some(Action::Slide { part, .. }) if !parts.contains(part)) { s.action = None; s.dirty = true; hit = true; }
                if s.kind == Kind::Group && clear(&mut s.children, parts) { s.dirty = true; hit = true; }
            }
            hit
        }
        for i in 0..self.slides.len() {
            let dangling = |s: &Shape| matches!(&s.action, Some(Action::Slide { part, .. }) if !parts.contains(part));
            if crate::any_shape(&self.slides[i].shapes, &dangling) && clear(&mut self.slides[i].shapes, &parts) { self.slides[i].dirty = true; }
            let sp = self.slides[i].part.clone();let mut rels = self.pkg.rels(&sp);let n = rels.len();
            rels.retain(|r| r.external || !r.kind.ends_with("/slide") || parts.contains(&r.target));
            if rels.len() != n { self.pkg.set_rels(&sp, &rels); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_actions_round_trip_and_follow_deleted_slides() {
        let mut p = Presentation::new();
        p.add_slide(Some(0), None);p.add_slide(Some(1), None);
        let target = p.slides[2].part.clone();
        let rid = p.slide_rel(0, &target);let url = p.link_rel(0, "https://example.com/a?b=1&c=2");
        let actions = [Action::Next, Action::Prev, Action::First, Action::Last, Action::End, Action::Slide { rid: rid.clone(), part: target.clone(), back: false }, Action::Slide { rid, part: target.clone(), back: true }, Action::Url { rid: url, url: "https://example.com/a?b=1&c=2".into() }];
        p.slides[0].shapes = actions.iter().enumerate().map(|(i, a)| { let mut s = Shape::new(10 + i as u32, "Button", "rect", (0, 0, 914400, 457200)); s.action = Some(a.clone()); s }).collect();
        p.slides[0].dirty = true;
        let mut back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(back.slides[0].shapes.iter().map(|s| s.action.clone().unwrap()).collect::<Vec<_>>(), actions);
        assert_eq!(back.slide_of(&target), Some(2));
        // A read shape takes a new action without losing the rest of its XML.
        back.slides[0].shapes[0].action = Some(Action::End);back.slides[0].shapes[0].dirty = true;
        back.slides[0].shapes[1].action = None;back.slides[0].shapes[1].dirty = true;back.slides[0].dirty = true;
        // Deleting the target drops the jumps to it and their relationships.
        back.delete_slide(2);
        let again = Presentation::open(&back.save().unwrap()).unwrap();
        let got: Vec<_> = again.slides[0].shapes.iter().map(|s| s.action.clone()).collect();
        assert_eq!(&got[..2], &[Some(Action::End), None]);
        assert_eq!((got[5].clone(), got[6].clone()), (None, None));
        assert!(matches!(&got[7], Some(Action::Url { url, .. }) if url == "https://example.com/a?b=1&c=2"));
        assert!(!again.pkg.rels(&again.slides[0].part).iter().any(|r| r.kind.ends_with("/slide")));
        assert!(p.compatibility_report(pureoffice_opc::FileKind::Ppt).issues.iter().any(|i| i.en.contains("actions")));
    }

    #[test]
    fn foreign_slide_zooms_read_their_fallback_picture() {
        let mut p = Presentation::new();p.add_slide(Some(0), None);
        let target = p.slides[1].part.clone();let jump = p.slide_rel(0, &target);
        let (_, img) = p.add_image(0, crate::media::poster_png(false), "png");
        let zoom = format!(r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:pslz="http://schemas.microsoft.com/office/powerpoint/2016/slidezoom" Requires="pslz"><p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="9" name="Slide Zoom 8"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="100" y="200"/><a:ext cx="3000000" cy="1687500"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/powerpoint/2016/slidezoom"><pslz:sldZm><pslz:sldZmObj sldId="257" cId="0"><pslz:zmPr returnToParent="1" transitionDur="1000"><p166:blipFill xmlns:p166="http://schemas.microsoft.com/office/powerpoint/2016/6/main"><a:blip r:embed="{img}"/></p166:blipFill><p166:spPr xmlns:p166="http://schemas.microsoft.com/office/powerpoint/2016/6/main"><a:xfrm><a:off x="100" y="200"/><a:ext cx="3000000" cy="1687500"/></a:xfrm></p166:spPr></pslz:zmPr></pslz:sldZmObj></pslz:sldZm></a:graphicData></a:graphic></p:graphicFrame></mc:Choice><mc:Fallback><p:pic><p:nvPicPr><p:cNvPr id="9" name="Slide Zoom 8"><a:hlinkClick r:id="{jump}" action="ppaction://hlinksldjump"/></p:cNvPr><p:cNvPicPr><a:picLocks noGrp="1" noRot="1" noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="{img}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="100" y="200"/><a:ext cx="3000000" cy="1687500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic></mc:Fallback></mc:AlternateContent>"#);
        let part = p.slides[0].part.clone();let x = p.pkg.text(&part).unwrap().replace("</p:spTree>", &format!("{zoom}</p:spTree>"));p.pkg.put(&part, x, None);
        let back = Presentation::open(&p.pkg.write()).unwrap();
        let s = back.slides[0].shapes.iter().find(|s| s.id == 9).expect("the zoom is read");
        assert_eq!(s.kind, Kind::Picture);assert!(s.image.is_some());
        assert_eq!(s.action, Some(Action::Slide { rid: jump, part: target, back: true }));
        // Untouched, it is written back as PowerPoint wrote it.
        let mut again = back;again.slides[0].dirty = true;let saved = Presentation::open(&again.save().unwrap()).unwrap();
        assert!(saved.pkg.text(&part).unwrap().contains("pslz:sldZm"));
    }

    #[test]
    fn foreign_actions_and_zoom_fallbacks_are_read() {
        let rels = vec![Rel { id: "rId3".into(), kind: format!("{REL}/slide"), target: "ppt/slides/slide3.xml".into(), external: false }];
        let el = |x: &str| crate::xml::parse(x).unwrap();
        assert_eq!(read(&el(r#"<p:cNvPr id="4" name="Zoom"><a:hlinkClick r:id="rId3" action="ppaction://hlinksldjump"/></p:cNvPr>"#), &rels), Some(Action::Slide { rid: "rId3".into(), part: "ppt/slides/slide3.xml".into(), back: false }));
        assert_eq!(read(&el(r#"<p:cNvPr id="4" name="Run"><a:hlinkClick r:id="" action="ppaction://program"/></p:cNvPr>"#), &rels), Some(Action::Other));
        assert_eq!(read(&el(r#"<p:cNvPr id="4" name="Media"><a:hlinkClick r:id="" action="ppaction://media"/></p:cNvPr>"#), &rels), None);
        assert_eq!(read(&el(r#"<p:cNvPr id="4" name="Plain"><a:hlinkClick r:id=""/></p:cNvPr>"#), &rels), None);
    }
}
