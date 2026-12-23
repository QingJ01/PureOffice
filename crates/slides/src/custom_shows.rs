//! 自定义放映 (`p:custShowLst` in presentation.xml): named slide sequences,
//! each slide through its presentation relationship.

use crate::xml::{child_span, esc, parse};
use crate::Presentation;

#[derive(Clone, Debug, PartialEq)]
pub struct CustomShow {
    pub name: String,
    pub id: u32,
    /// Slide parts in showing order (a slide may appear more than once).
    pub slides: Vec<String>,
}

impl Presentation {
    pub(crate) fn read_custom_shows(&mut self) {
        let rels = self.pkg.rels(&self.main);
        let Some(root) = self.pkg.text(&self.main).and_then(|x| parse(&x)) else { return };
        self.custom_shows = root.el("custShowLst").map(|l| l.els("custShow").map(|c| CustomShow {
            name: c.attr("name").unwrap_or("").to_string(),
            id: c.int("id").and_then(|i| u32::try_from(i).ok()).unwrap_or(0),
            slides: c.el("sldLst").map(|s| s.els("sld").filter_map(|e| { let id = e.attr("r:id").or_else(|| e.attr("id"))?; rels.iter().find(|r| r.id == id).map(|r| r.target.clone()) }).collect()).unwrap_or_default(),
        }).collect()).unwrap_or_default();
    }

    /// Writes the list with the current slide relationships (after `write_order`
    /// renumbers them, or when the shows changed). Deleted slides drop out.
    pub(crate) fn write_custom_shows(&mut self) {
        let Some(x) = self.pkg.text(&self.main) else { return };
        let rels = self.pkg.rels(&self.main);
        let old = child_span(&x, "custShowLst");
        if self.custom_shows.is_empty() && old.is_none() { return; }
        let list = if self.custom_shows.is_empty() { String::new() } else {
            let shows: String = self.custom_shows.iter().map(|c| {
                let sld: String = c.slides.iter().filter_map(|p| rels.iter().find(|r| r.short_kind() == "slide" && &r.target == p)).map(|r| format!(r#"<p:sld r:id="{}"/>"#, r.id)).collect();
                format!(r#"<p:custShow name="{}" id="{}"><p:sldLst>{sld}</p:sldLst></p:custShow>"#, esc(&c.name), c.id)
            }).collect();
            format!("<p:custShowLst>{shows}</p:custShowLst>")
        };
        let out = match old {
            Some((a, b)) => format!("{}{list}{}", &x[..a], &x[b..]),
            None => {
                // Schema order: after the slide size and fonts, before photoAlbum … extLst.
                let at = ["<p:photoAlbum", "<p:custDataLst", "<p:kinsoku", "<p:defaultTextStyle", "<p:modifyVerifier", "<p:extLst", "</p:presentation>"].iter().find_map(|t| x.find(t)).unwrap_or(x.len());
                format!("{}{list}{}", &x[..at], &x[at..])
            }
        };
        self.pkg.put(&self.main.clone(), out, None);
        self.shows_dirty = false;
    }

    /// A new show's id: one past the largest in use.
    pub fn next_show_id(&self) -> u32 { self.custom_shows.iter().map(|c| c.id + 1).max().unwrap_or(0) }

    /// The slide indices of show `i`, in order (missing slides left out).
    pub fn custom_show_slides(&self, i: usize) -> Vec<usize> { self.custom_shows.get(i).map(|c| c.slides.iter().filter_map(|p| self.slide_of(p)).collect()).unwrap_or_default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_shows_round_trip_through_reorders_and_deletes() {
        let mut p = Presentation::new();
        p.add_slide(Some(0), None);p.add_slide(Some(1), None);p.add_slide(Some(2), None);
        let part = |p: &Presentation, i: usize| p.slides[i].part.clone();
        p.custom_shows = vec![CustomShow { name: "短版 & <A>".into(), id: 0, slides: vec![part(&p, 2), part(&p, 0), part(&p, 2)] }, CustomShow { name: "B".into(), id: p.next_show_id(), slides: vec![part(&p, 3)] }];
        p.shows_dirty = true;
        let mut back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(back.custom_shows, p.custom_shows);
        assert_eq!(back.custom_show_slides(0), vec![2, 0, 2]);
        // Moving slides renumbers the relationships: the shows still name the same slides.
        back.move_slide(0, 3);
        let third = back.save().unwrap();let moved = Presentation::open(&third).unwrap();
        assert_eq!(moved.custom_show_slides(0), vec![1, 3, 1]);
        // A deleted slide leaves the shows; an empty list leaves the file.
        let mut d = moved;d.delete_slide(1);
        let after = Presentation::open(&d.save().unwrap()).unwrap();
        assert_eq!(after.custom_shows[0].slides.len(), 1);
        let mut none = after;none.custom_shows.clear();none.shows_dirty = true;
        let x = Presentation::open(&none.save().unwrap()).unwrap();
        assert!(x.custom_shows.is_empty() && !x.pkg.text("ppt/presentation.xml").unwrap().contains("custShow"));
        assert!(p.compatibility_report(pureoffice_opc::FileKind::Ppt).issues.iter().any(|i| i.en.contains("Custom shows")));
    }

    /// Other programs write an empty list in more than one way: it is replaced, not joined by a second one.
    #[test]
    fn an_empty_list_from_a_file_is_replaced_however_it_is_written() {
        const MAIN: &str = "ppt/presentation.xml";
        for empty in ["<p:custShowLst/>", "<p:custShowLst />", "<p:custShowLst\n/>", "<p:custShowLst></p:custShowLst>", "<p:custShowLst> </p:custShowLst >"] {
            let mut p = Presentation::new();
            let xml = p.pkg.text(MAIN).unwrap();
            let at = ["<p:defaultTextStyle", "<p:extLst", "</p:presentation>"].iter().find_map(|t| xml.find(t)).unwrap();
            p.pkg.put(MAIN, format!("{}{empty}{}", &xml[..at], &xml[at..]), None);
            let mut p = Presentation::open(&p.pkg.write()).unwrap();
            assert!(p.custom_shows.is_empty());
            p.custom_shows = vec![CustomShow { name: "短版".into(), id: 0, slides: vec![p.slides[0].part.clone()] }];
            p.shows_dirty = true;
            let mut back = Presentation::open(&p.save().unwrap()).unwrap();
            assert_eq!((&back.custom_shows, back.pkg.text(MAIN).unwrap().matches("<p:custShowLst").count()), (&p.custom_shows, 1), "{empty:?}");
            back.custom_shows.clear();
            back.shows_dirty = true;
            assert!(!Presentation::open(&back.save().unwrap()).unwrap().pkg.text(MAIN).unwrap().contains("custShowLst"), "{empty:?}");
        }
    }
}
