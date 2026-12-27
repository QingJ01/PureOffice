//! 索引: 索引项 are `XE` fields, kept as `MarkExt::index` on the text they
//! were marked on (the `XE` goes right after it in DOCX); the index itself
//! is a `Raw { tag: "index" }` block (`<index columns="2"/>`, DOCX `INDEX`)
//! the writer fills with entries and page numbers when it lays out.

use crate::editor::core::{Core, EditKind, TrackEditError};
use crate::model::*;

/// One printed line: a main entry (level 1) or a sub-entry (level 2).
#[derive(Clone, Debug, PartialEq)]
pub struct IndexLine {
    pub level: u8,
    pub text: String,
    pub pages: Vec<usize>,
}

pub const TAG: &str = "index";

pub fn block(columns: u8) -> Block { Block::new(BlockKind::Raw { tag: TAG.into(), xml: index_xml(columns) }, RichText::default()) }

pub fn index_xml(columns: u8) -> String { format!("<index columns=\"{}\"/>", columns.clamp(1, 4)) }

pub fn is_index(b: &Block) -> bool { matches!(&b.kind, BlockKind::Raw { tag, .. } if tag == TAG) }

/// The `columns` attribute (2 when missing).
pub fn columns(xml: &str) -> u8 {
    xml.split("columns=\"").nth(1).and_then(|s| s.split('"').next()).and_then(|v| v.parse().ok()).unwrap_or(2u8).clamp(1, 4)
}

/// The DOCX field code: tab before the page numbers, `\c` columns, Chinese sort.
pub fn instr(columns: u8) -> String { format!("INDEX \\e \"\t\" \\c \"{}\" \\z \"2052\"", columns.clamp(1, 4)) }

/// An `INDEX` field code's column count.
pub fn parse_instr(instr: &str) -> Option<u8> {
    let i = instr.trim();
    if !i.to_uppercase().starts_with("INDEX") { return None; }
    Some(i.split("\\c").nth(1).and_then(|s| s.trim().trim_start_matches('"').split('"').next()).and_then(|v| v.trim().parse().ok()).unwrap_or(1u8).clamp(1, 4))
}

/// `XE "主:次"` → the entry text.
pub fn xe_entry(instr: &str) -> Option<String> {
    let (kind, arg) = crate::editor::fields::field_parts(instr);
    (kind == "XE" && !arg.trim().is_empty()).then(|| arg.trim().to_string())
}

pub fn xe_instr(entry: &str) -> String { format!("XE {}", crate::editor::fields::quote_arg(entry)) }

fn index_of(m: &Marks) -> Option<&str> { m.ext.as_deref().and_then(|e| e.index.as_deref()) }

/// Every marked entry in document order with the block holding it and where
/// in its text it starts (one per marked range).
pub fn entries(doc: &Document) -> Vec<(String, BlockId, usize)> {
    let mut out = vec![];
    for b in &doc.blocks { entries_in(b, &mut out); }
    out
}

/// Those of a top-level block and the ones below it.
pub fn entries_in(top: &Block, out: &mut Vec<(String, BlockId, usize)>) {
    if top.kind.has_text() {
        let mut last: Option<(usize, String)> = None;
        for (r, m) in top.text.spans() {
            let Some(e) = index_of(m) else { last = None; continue };
            if last.as_ref().is_some_and(|(end, v)| *end == r.start && v == e) { last = Some((r.end, e.to_string())); continue; }
            out.push((e.to_string(), top.id, r.start));
            last = Some((r.end, e.to_string()));
        }
    }
    for b in &top.children { entries_in(b, out); }
    if let BlockKind::Table(t) = &top.kind { for b in t.rows.iter().flatten().flat_map(|c| &c.blocks) { entries_in(b, out); } }
}

/// Sort order: case-folded, Chinese by GB18030 bytes (pinyin order for the
/// common characters), Latin before Chinese.
fn sort_key(s: &str) -> Vec<u8> { encoding_rs::GB18030.encode(&s.to_lowercase()).0.into_owned() }

/// `主:次` → (main, sub).
pub fn split(entry: &str) -> (String, Option<String>) {
    match entry.split_once(':').or_else(|| entry.split_once('：')) {
        Some((a, b)) if !b.trim().is_empty() => (a.trim().to_string(), Some(b.trim().to_string())),
        _ => (entry.trim().trim_end_matches([':', '：']).to_string(), None),
    }
}

/// The index lines for entries on pages (sorted, pages merged and deduplicated).
pub fn build(found: impl IntoIterator<Item = (String, usize)>) -> Vec<IndexLine> {
    let mut map: std::collections::BTreeMap<(Vec<u8>, String), (Vec<usize>, std::collections::BTreeMap<(Vec<u8>, String), Vec<usize>>)> = Default::default();
    for (entry, page) in found {
        let (main, sub) = split(&entry);
        if main.is_empty() { continue; }
        let e = map.entry((sort_key(&main), main)).or_default();
        match sub { Some(s) => e.1.entry((sort_key(&s), s)).or_default().push(page), None => e.0.push(page) }
    }
    let tidy = |mut p: Vec<usize>| { p.sort_unstable(); p.dedup(); p.retain(|n| *n > 0); p };
    let mut out = vec![];
    for ((_, main), (pages, subs)) in map {
        out.push(IndexLine { level: 1, text: main, pages: tidy(pages) });
        for ((_, s), p) in subs { out.push(IndexLine { level: 2, text: s, pages: tidy(p) }); }
    }
    out
}

/// A line as printed: `text, 1, 3` (pages joined by commas).
pub fn line_text(l: &IndexLine) -> String {
    if l.pages.is_empty() { l.text.clone() } else { format!("{}, {}", l.text, l.pages.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", ")) }
}

impl Core {
    /// 标记索引项: `entry` on the selection's first paragraph (a caret marks
    /// the character next to it).
    pub fn mark_index_entry(&mut self, entry: &str) -> bool {
        let entry = entry.trim().replace('"', "");
        if entry.is_empty() { return false; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        let (s, e) = self.ordered();
        if self.guard_pending_moves() || self.guard_move_text(&[s.block]) { return false; }
        let Some(text) = self.text_of(s.block) else { return false };
        if s.block == crate::editor::core::TITLE || self.is_code(s.block) || text.is_empty() { return false; }
        let end = if e.block == s.block { e.offset } else { text.len() };
        let range = if end > s.offset { s.offset..end }
            else if s.offset < text.len() { s.offset..crate::editor::core::next_grapheme(&text.text, s.offset) }
            else { crate::editor::core::prev_grapheme(&text.text, s.offset)..s.offset };
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        if let Some(t) = self.text_mut(s.block) { t.update_marks(range, |m| m.ext_mut(|x| x.index = Some(entry.clone()))); }
        true
    }

    /// 全部标记: every occurrence of `text` (outside code) marked `entry`.
    pub fn mark_all_index(&mut self, text: &str, entry: &str) -> usize {
        let entry = entry.trim().replace('"', "");
        if text.is_empty() || entry.is_empty() { return 0; }
        let mut hits: Vec<(BlockId, Vec<std::ops::Range<usize>>)> = vec![];
        self.doc.for_each_block(|b| if b.kind.has_text() && !matches!(b.kind, BlockKind::Code { .. }) {
            let r: Vec<_> = b.text.text.match_indices(text).map(|(i, s)| i..i + s.len()).collect();
            if !r.is_empty() { hits.push((b.id, r)); }
        });
        if hits.is_empty() { return 0; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return 0; }
        let ids: Vec<BlockId> = hits.iter().map(|(id, _)| *id).collect();
        if self.guard_pending_moves() || self.guard_move_text(&ids) { return 0; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let mut n = 0;
        for (id, ranges) in hits {
            if let Some(t) = self.text_mut(id) { for r in ranges { n += 1; t.update_marks(r, |m| m.ext_mut(|x| x.index = Some(entry.clone()))); } }
        }
        n
    }

    /// Drop every 索引项 marked `entry` (all of them when None).
    pub fn clear_index_entries(&mut self, entry: Option<&str>) -> usize {
        let hit = |m: &Marks| index_of(m).is_some_and(|e| entry.is_none_or(|x| x == e));
        let mut ids = vec![];
        self.doc.for_each_block(|b| if b.kind.has_text() && b.text.spans().any(|(_, m)| hit(m)) { ids.push(b.id) });
        if ids.is_empty() { return 0; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return 0; }
        if self.guard_pending_moves() || self.guard_move_text(&ids) { return 0; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        for id in &ids {
            if let Some(t) = self.text_mut(*id) {
                let spans: Vec<_> = t.spans().filter(|(_, m)| hit(m)).map(|(r, _)| r).collect();
                for r in spans { t.update_marks(r, |m| m.ext_mut(|x| x.index = None)); }
            }
        }
        ids.len()
    }

    /// 插入索引: an index block after the top-level block holding the caret
    /// (never inside a table or a container).
    pub fn insert_index(&mut self, columns: u8) -> bool {
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Structure); return false; }
        let top = match self.path(self.sel.head.block).and_then(|p| p.first().copied()) {
            Some(crate::editor::core::Seg::Child(i) | crate::editor::core::Seg::Cell(i, ..)) => self.doc.blocks.get(i).map(|b| b.id),
            None => self.doc.blocks.last().map(|b| b.id),
        };
        let Some(top) = top else { return false };
        let b = block(columns);
        let id = b.id;
        self.insert_blocks_at(vec![b], top, crate::editor::core::DropPlace::After);
        self.block(id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::core::{Pos, Selection};

    #[test]
    fn entries_sort_by_pinyin_merge_pages_and_nest_sub_entries() {
        let lines = build([("北京".into(), 3), ("apple".into(), 2), ("安徽".into(), 1), ("北京:海淀".into(), 4), ("北京".into(), 3), ("北京".into(), 1), ("Zebra".into(), 5)]);
        let texts: Vec<_> = lines.iter().map(line_text).collect();
        assert_eq!(texts, ["apple, 2", "Zebra, 5", "安徽, 1", "北京, 1, 3", "海淀, 4"]);
        assert_eq!(lines[4].level, 2);
        assert_eq!(split("主：次"), ("主".into(), Some("次".into())));
        assert_eq!(parse_instr(&instr(3)), Some(3));
        assert_eq!(columns(&index_xml(2)), 2);
        assert_eq!(xe_entry("XE \"北京:海淀\""), Some("北京:海淀".into()));
        for e in ["北京:海淀", "\"引号\"  条目", "路径\\"] { assert_eq!(xe_entry(&xe_instr(e)), Some(e.into())); }
    }

    #[test]
    fn marking_entries_inserting_the_index_and_round_trips() {
        let mut c = Core::new(Document { blocks: vec![Block::text("北京是首都。"), Block::text("上海")], ..Default::default() });
        let (a, b) = (c.doc.blocks[0].id, c.doc.blocks[1].id);
        c.sel = Selection { anchor: Pos::new(a, 0), head: Pos::new(a, "北京".len()) };
        assert!(c.mark_index_entry("北京"));
        c.sel = Selection { anchor: Pos::new(b, 0), head: Pos::new(b, "上海".len()) };
        assert!(c.mark_index_entry("城市:上海"));
        assert!(c.insert_index(2));
        assert_eq!(entries(&c.doc), [("北京".to_string(), a, 0), ("城市:上海".to_string(), b, 0)]);
        assert!(c.doc.blocks.iter().any(is_index));
        // DOCX: XE after the marked text, INDEX around the index paragraphs.
        let bytes = crate::docx::export(&c.doc, &Default::default()).bytes;
        let pkg = pureoffice_opc::Package::read(&bytes).unwrap();
        let body = String::from_utf8(pkg.get("word/document.xml").unwrap().to_vec()).unwrap();
        assert!(body.contains("北京</w:t></w:r><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> XE \"北京\" </w:instrText>"), "{body}");
        assert!(body.contains("INDEX \\e"));
        let back = crate::docx::import(&bytes, &Default::default()).unwrap().doc;
        let found: Vec<_> = entries(&back).into_iter().map(|(e, ..)| e).collect();
        assert_eq!(found, ["北京", "城市:上海"]);
        assert_eq!(back.blocks[0].text.text, "北京是首都。", "XE leaves no text behind");
        let idx: Vec<_> = back.blocks.iter().filter(|b| is_index(b)).collect();
        assert_eq!(idx.len(), 1);
        assert!(matches!(&idx[0].kind, BlockKind::Raw { xml, .. } if columns(xml) == 2));
        // DocxXML keeps both.
        let x = crate::docxml::parse(&crate::docxml::serialize(&c.doc)).unwrap();
        assert_eq!(entries(&x).len(), 2);
        assert!(x.blocks.iter().any(is_index));
        assert_eq!(c.clear_index_entries(Some("北京")), 1);
        assert_eq!(entries(&c.doc).len(), 1);
        assert_eq!(c.mark_all_index("首都", "首都"), 1);
        assert_eq!(entries(&c.doc).len(), 2);
        c.undo();
        assert_eq!(entries(&c.doc).len(), 1);
    }
}
