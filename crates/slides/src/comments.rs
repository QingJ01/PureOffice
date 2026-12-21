//! 批注: slide comments as PowerPoint 2010–2019 write them — `p:cmLst` parts
//! per slide, `p:cmAuthorLst` for the deck, replies threaded with
//! `p15:threadingInfo`. Positions are master units (1/8 pt) in the file.

use crate::xml::{El, esc, parse};
use crate::{Presentation, Slide};
use pureoffice_opc::{Rel, next_rel_id};
use std::collections::HashMap;

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const CM_CT: &str = "application/vnd.openxmlformats-officedocument.presentationml.comments+xml";
const AUTHORS_CT: &str = "application/vnd.openxmlformats-officedocument.presentationml.commentAuthors+xml";
const THREAD_EXT: &str = "{C676402C-5697-4E1C-873F-D02D1690AC5C}";
const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
/// EMU ↔ master units (576 per inch: 12700 EMU per 8 units).
fn to_master(emu: i64) -> i64 { (emu * 8 + 6350).div_euclid(12700) }
fn from_master(m: i64) -> i64 { m * 12700 / 8 }
/// `emu` on the file's grid, so a new marker reads back where it was put.
pub fn snap(emu: i64) -> i64 { from_master(to_master(emu)) }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comment {
    pub author: String,
    pub initials: String,
    /// ISO 8601 local time (`2024-05-01T09:30:00.000`).
    pub time: String,
    pub text: String,
    /// The marker's top-left on the slide, EMU.
    pub x: i64,
    pub y: i64,
    pub replies: Vec<Comment>,
}

/// Initials for a name: the first letters of its words, or its first character.
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    if words.len() > 1 { words.iter().filter_map(|w| w.chars().next()).take(3).collect::<String>().to_uppercase() } else { name.chars().take(if name.is_ascii() { 2 } else { 1 }).collect::<String>().to_uppercase() }
}

/// (author id → (name, initials)) of the deck.
fn authors(p: &Presentation) -> HashMap<String, (String, String)> {
    let Some(rel) = p.pkg.rels(&p.main).into_iter().find(|r| r.short_kind() == "commentAuthors") else { return HashMap::new() };
    let Some(root) = p.pkg.text(&rel.target).and_then(|x| parse(&x)) else { return HashMap::new() };
    root.els("cmAuthor").filter_map(|a| Some((a.attr("id")?.to_string(), (a.attr("name").unwrap_or("").to_string(), a.attr("initials").unwrap_or("").to_string())))).collect()
}

/// The comments of slide `part`, replies under the comments they answer.
pub(crate) fn read(p: &Presentation, part: &str) -> Vec<Comment> {
    let Some(rel) = p.pkg.rels(part).into_iter().find(|r| r.short_kind() == "comments") else { return vec![] };
    let Some(root) = p.pkg.text(&rel.target).and_then(|x| parse(&x)) else { return vec![] };
    let who = authors(p);
    let mut top: Vec<((String, String), Comment)> = vec![];let mut replies: Vec<((String, String), Comment)> = vec![];
    for cm in root.els("cm") {
        let id = cm.attr("authorId").unwrap_or("").to_string();
        let (author, initials) = who.get(&id).cloned().unwrap_or_default();
        let pos = cm.el("pos");
        let c = Comment { author, initials, time: cm.attr("dt").unwrap_or("").to_string(), text: cm.el("text").map(|t| t.text.clone()).unwrap_or_default(), x: from_master(pos.and_then(|p| p.int("x")).unwrap_or(0)), y: from_master(pos.and_then(|p| p.int("y")).unwrap_or(0)), replies: vec![] };
        let parent = cm.find("parentCm").map(|e: &El| (e.attr("authorId").unwrap_or("").to_string(), e.attr("idx").unwrap_or("").to_string()));
        match parent { Some(key) => replies.push((key, c)), None => top.push(((id, cm.attr("idx").unwrap_or("").to_string()), c)) }
    }
    for (key, r) in replies {
        match top.iter_mut().find(|(k, _)| *k == key) { Some((_, c)) => c.replies.push(r), None => top.push((key, r)) }
    }
    top.into_iter().map(|(_, c)| c).collect()
}

impl Presentation {
    /// Rewrites every slide's comment part and the author list (after any comment edit).
    pub(crate) fn write_comments(&mut self) {
        let mut names: Vec<(String, String)> = vec![];let mut last: Vec<u32> = vec![];
        let id_of = |c: &Comment, names: &mut Vec<(String, String)>, last: &mut Vec<u32>| -> (usize, u32) {
            let key = (c.author.clone(), c.initials.clone());
            let i = names.iter().position(|n| *n == key).unwrap_or_else(|| { names.push(key); last.push(0); names.len() - 1 });
            last[i] += 1;(i, last[i])
        };
        let cm = |c: &Comment, (a, i): (usize, u32), parent: Option<(usize, u32)>| {
            let ext = parent.map(|(pa, pi)| format!(r#"<p:extLst><p:ext uri="{THREAD_EXT}"><p15:threadingInfo xmlns:p15="http://schemas.microsoft.com/office/powerpoint/2012/main" timeZoneBias="0"><p15:parentCm authorId="{pa}" idx="{pi}"/></p15:threadingInfo></p:ext></p:extLst>"#)).unwrap_or_default();
            format!(r#"<p:cm authorId="{a}" dt="{}" idx="{i}"><p:pos x="{}" y="{}"/><p:text>{}</p:text>{ext}</p:cm>"#, esc(&c.time), to_master(c.x), to_master(c.y), esc(&c.text))
        };
        // Drop the old parts first: a duplicated slide may still share one.
        let mut all: Vec<Vec<Rel>> = vec![];
        for s in &self.slides { all.push(self.pkg.rels(&s.part)); }
        for r in all.iter().flatten().filter(|r| r.short_kind() == "comments") { self.pkg.remove(&r.target); }
        let mut n = 0;
        for (s, mut rels) in all.into_iter().enumerate() {
            let part = self.slides[s].part.clone();
            rels.retain(|r| r.short_kind() != "comments");
            let slide: &Slide = &self.slides[s];
            if !slide.comments.is_empty() {
                let mut body = String::new();
                for c in &slide.comments {
                    let me = id_of(c, &mut names, &mut last);body.push_str(&cm(c, me, None));
                    for r in &c.replies { let them = id_of(r, &mut names, &mut last); body.push_str(&cm(r, them, Some(me))); }
                }
                n += 1;
                let target = loop { let t = format!("ppt/comments/comment{n}.xml"); if !self.pkg.has(&t) { break t; } n += 1; };
                self.pkg.put(&target, format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{}<p:cmLst {NS}>{body}</p:cmLst>"#, "\n"), Some(CM_CT));
                rels.push(Rel { id: next_rel_id(&rels), kind: format!("{REL}/comments"), target, external: false });
            }
            self.pkg.set_rels(&part, &rels);
        }
        let mut main = self.pkg.rels(&self.main);
        let existing = main.iter().find(|r| r.short_kind() == "commentAuthors").map(|r| r.target.clone());
        if names.is_empty() {
            if let Some(t) = existing { self.pkg.remove(&t); main.retain(|r| r.short_kind() != "commentAuthors"); self.pkg.set_rels(&self.main.clone(), &main); }
            return;
        }
        let list: String = names.iter().zip(&last).enumerate().map(|(i, ((name, ini), last))| format!(r#"<p:cmAuthor id="{i}" name="{}" initials="{}" lastIdx="{last}" clrIdx="{}"/>"#, esc(name), esc(ini), i % 8)).collect();
        let target = existing.clone().unwrap_or_else(|| "ppt/commentAuthors.xml".into());
        self.pkg.put(&target, format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{}<p:cmAuthorLst {NS}>{list}</p:cmAuthorLst>"#, "\n"), Some(AUTHORS_CT));
        if existing.is_none() { main.push(Rel { id: next_rel_id(&main), kind: format!("{REL}/commentAuthors"), target, external: false }); self.pkg.set_rels(&self.main.clone(), &main); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(author: &str, text: &str, x: i64) -> Comment { Comment { author: author.into(), initials: initials(author), time: "2026-03-01T10:20:30.000".into(), text: text.into(), x, y: 2 * x, replies: vec![] } }

    #[test]
    fn comments_and_replies_round_trip() {
        let mut p = Presentation::new();
        p.add_slide(Some(0), None);
        let mut first = c("王小明", "标题再短一些 & <清楚>", 317_500);
        first.replies.push(c("Ada Lovelace", "Done.", 317_500));
        first.replies.push(c("王小明", "谢谢", 317_500));
        p.slides[0].comments = vec![first.clone(), c("Ada Lovelace", "Second point", 1_587_500)];
        p.slides[1].comments = vec![c("Grace", "On slide two", 0)];
        p.slides[0].comments_dirty = true;
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(back.slides[0].comments, p.slides[0].comments);
        assert_eq!(back.slides[1].comments, p.slides[1].comments);
        assert_eq!(back.slides[0].comments[0].replies.len(), 2);
        let authors = back.pkg.text("ppt/commentAuthors.xml").unwrap();
        assert!(authors.contains(r#"name="王小明" initials="王" lastIdx="2""#), "{authors}");
        assert!(back.pkg.rels(&back.slides[0].part).iter().any(|r| r.short_kind() == "comments"));
        // Removing them all drops the parts too.
        let mut q = back;
        for s in &mut q.slides { s.comments.clear(); s.comments_dirty = true; }
        let gone = Presentation::open(&q.save().unwrap()).unwrap();
        assert!(gone.slides.iter().all(|s| s.comments.is_empty()));
        assert!(gone.pkg.text("ppt/commentAuthors.xml").is_none() && !gone.pkg.rels(&gone.main).iter().any(|r| r.short_kind() == "commentAuthors"));
        assert!(!gone.pkg.rels(&gone.slides[0].part).iter().any(|r| r.short_kind() == "comments"));
    }

    #[test]
    fn legacy_ppt_save_reports_lost_comments() {
        let mut p = Presentation::new();
        let mut first = c("A", "one", 0);first.replies.push(c("B", "two", 0));
        p.slides[0].comments = vec![first];
        let r = p.compatibility_report(pureoffice_opc::FileKind::Ppt);
        assert!(format!("{r:?}").contains("2 comments cannot be written"), "{r:?}");
        assert!(!format!("{:?}", p.compatibility_report(pureoffice_opc::FileKind::Pptx)).contains("comments cannot"));
    }

    #[test]
    fn initials_from_names() {
        assert_eq!(initials("Ada Lovelace"), "AL");
        assert_eq!(initials("王小明"), "王");
        assert_eq!(initials("bob"), "BO");
    }

    #[test]
    fn duplicated_slides_get_their_own_comment_part() {
        let mut p = Presentation::new();
        p.slides[0].comments = vec![c("A", "one", 0)];p.slides[0].comments_dirty = true;
        let mut p = Presentation::open(&p.save().unwrap()).unwrap();
        p.duplicate_slide(0);
        p.slides[1].comments[0].text = "copy".into();
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!((back.slides[0].comments[0].text.as_str(), back.slides[1].comments[0].text.as_str()), ("one", "copy"));
        // Deleting a slide drops its comment part but not the other's.
        let mut q = back;q.delete_slide(0);
        let back = Presentation::open(&q.save().unwrap()).unwrap();
        assert_eq!(back.slides[0].comments[0].text, "copy");
        assert_eq!((1..4).filter(|n| back.pkg.has(&format!("ppt/comments/comment{n}.xml"))).count(), 1);
    }
}
