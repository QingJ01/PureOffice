//! 书签 and 域. A bookmark is a mark on the characters it covers
//! (`MarkExt::bookmark`, one paragraph; overlapping bookmarks share a run as
//! space-separated names, which names can't contain); a field is the run(s) showing its
//! result, marked with the field code (`MarkExt::field`): 交叉引用 (`REF`,
//! `PAGEREF`), 题注编号 (`SEQ`), 邮件合并 (`MERGEFIELD`). Updating fields
//! rewrites those runs from the caller's evaluator.

use super::core::{Core, EditKind, Pos, Selection, TrackEditError};
use crate::model::*;
use std::ops::Range;

/// A field's kind and argument: `("REF", "b1")` for `REF b1 \h`. A quoted
/// argument is taken as it stands, every space included.
pub fn field_parts(code: &str) -> (String, String) {
    let code = code.trim_start();
    let (kind, rest) = code.split_at(code.find(char::is_whitespace).unwrap_or(code.len()));
    let rest = rest.trim_start();
    let arg = match rest.strip_prefix('"') { Some(q) => unquote(q), None => rest.split_whitespace().next().unwrap_or_default().to_string() };
    (kind.to_uppercase(), arg)
}

/// The text up to the closing quote; `\"` and `\\` are the characters themselves.
fn unquote(q: &str) -> String {
    let mut out = String::new();
    let mut it = q.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' => break,
            '\\' if matches!(it.peek(), Some('"' | '\\')) => out.extend(it.next()),
            c => out.push(c),
        }
    }
    out
}

/// `text` as a quoted field argument ([`field_parts`] reads it back).
pub fn quote_arg(text: &str) -> String { format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")) }

/// A field code as a file has it (split over runs, padded with spaces) on one
/// line: whitespace becomes single spaces, except inside quotes.
pub fn tidy_code(code: &str) -> String {
    let (mut out, mut quoted, mut escaped) = (String::new(), false, false);
    for c in code.trim().chars() {
        if !quoted && c.is_whitespace() { if !out.ends_with(' ') { out.push(' '); } escaped = false; continue; }
        if c == '"' && !escaped { quoted = !quoted; }
        escaped = c == '\\' && !escaped;
        out.push(c);
    }
    out
}

/// Bookmark names as Word takes them: a letter (or `_` for hidden ones)
/// first, then letters, digits and `_`, at most 40 characters.
pub fn valid_bookmark(name: &str) -> bool {
    let mut c = name.chars();
    c.next().is_some_and(|f| f.is_alphabetic() || f == '_') && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_') && name.chars().count() <= 40
}

/// The bookmark names on a run.
pub fn bookmark_names(m: &Marks) -> impl Iterator<Item = &str> { m.ext.as_deref().and_then(|e| e.bookmark.as_deref()).unwrap_or_default().split(' ').filter(|n| !n.is_empty()) }

/// `names` (a run's bookmark value) with `name` added or (`add` false) removed.
fn with_bookmark(names: Option<&str>, name: &str, add: bool) -> Option<String> {
    let mut v: Vec<&str> = names.unwrap_or_default().split(' ').filter(|n| !n.is_empty() && *n != name).collect();
    if add { v.push(name); }
    (!v.is_empty()).then(|| v.join(" "))
}

/// Each bookmark's runs, merged where contiguous: (block, range, name).
fn bookmark_instances(doc: &Document) -> Vec<(BlockId, Range<usize>, String)> {
    let mut out: Vec<(BlockId, Range<usize>, String)> = vec![];
    doc.for_each_block(|b| {
        if !b.kind.has_text() { return; }
        let first = out.len();
        for (r, m) in b.text.spans() {
            for n in bookmark_names(m) {
                if let Some(last) = out[first..].iter_mut().rev().find(|(_, _, v)| v == n).filter(|(_, lr, _)| lr.end == r.start) { last.1.end = r.end; continue; }
                out.push((b.id, r.clone(), n.to_string()));
            }
        }
    });
    out
}

/// Each field's runs, merged: (block, range, code).
fn field_instances(doc: &Document) -> Vec<(BlockId, Range<usize>, String)> {
    let mut out: Vec<(BlockId, Range<usize>, String)> = vec![];
    doc.for_each_block(|b| {
        if !b.kind.has_text() { return; }
        let mut open: Option<(usize, (&str, Option<u32>))> = None;
        for (r, m) in b.text.spans() {
            let Some(f) = m.field() else { open = None; continue };
            if open == Some((r.start, f)) && let Some(last) = out.last_mut() { last.1.end = r.end; } else { out.push((b.id, r.clone(), f.0.to_string())); }
            open = Some((r.end, f));
        }
    });
    out
}

/// A run's 域 or 拼音指南: what it says and which one it is.
type Occurrence = fn(&Marks) -> Option<(&str, Option<u32>)>;

/// The first id no `of` of `doc` has.
fn next_id(doc: &Document, of: Occurrence) -> u32 {
    let mut max = 0;
    doc.for_each_block(|b| for (_, m) in b.text.spans() { max = max.max(of(m).and_then(|f| f.1).unwrap_or(0)); });
    max.saturating_add(1)
}

/// Gives each field and each 拼音指南 in `blocks` an id of its own (imported text).
pub(crate) fn number_occurrences(blocks: &mut [Block]) { renumber(blocks, (1, 1)); }

/// The same for a paste into `doc`: it may land beside what it was copied from.
pub(super) fn number_pasted(blocks: &mut [Block], doc: &Document) { renumber(blocks, (next_id(doc, Marks::field), next_id(doc, Marks::ruby))); }

fn renumber(blocks: &mut [Block], (field, ruby): (u32, u32)) {
    fn number(blocks: &mut [Block], mut next: u32, of: Occurrence, set: fn(&mut MarkExt, u32)) {
        each_text_mut(blocks, &mut |t| {
            let mut open: Option<((String, Option<u32>), u32)> = None;
            for r in &mut t.runs {
                let Some(was) = of(&r.marks).map(|(c, i)| (c.to_string(), i)) else { open = None; continue };
                let id = match &open { Some((k, id)) if *k == was => *id, _ => { next = next.saturating_add(1); next - 1 } };
                r.marks.ext_mut(|e| set(e, id));
                open = Some((was, id));
            }
        });
    }
    number(blocks, field, Marks::field, |e, id| e.field_id = Some(id));
    number(blocks, ruby, Marks::ruby, |e, id| e.ruby_id = Some(id));
}

impl Core {
    /// The first id no 拼音指南 has.
    pub fn next_ruby_id(&self) -> u32 { next_id(&self.doc, Marks::ruby) }

    /// Every bookmark in document order: (name, block, range).
    pub fn bookmarks(&self) -> Vec<(String, BlockId, Range<usize>)> {
        let mut seen = std::collections::HashSet::new();
        bookmark_instances(&self.doc).into_iter().filter(|(_, _, n)| seen.insert(n.clone())).map(|(id, r, n)| (n, id, r)).collect()
    }

    pub fn bookmark(&self, name: &str) -> Option<(BlockId, Range<usize>)> {
        self.bookmarks().into_iter().find(|(n, ..)| n == name).map(|(_, id, r)| (id, r))
    }

    /// The bookmarked text (a REF field's result).
    pub fn bookmark_text(&self, name: &str) -> Option<String> {
        let (id, r) = self.bookmark(name)?;
        self.text_of(id).map(|t| t.text[r].replace('\u{fffc}', ""))
    }

    fn strip_bookmark(&mut self, name: &str) {
        let hits: Vec<(BlockId, Range<usize>)> = bookmark_instances(&self.doc).into_iter().filter(|(.., n)| n == name).map(|(id, r, _)| (id, r)).collect();
        for (id, r) in hits.into_iter().rev() {
            if let Some(t) = self.text_mut(id) { t.update_marks(r, |m| m.ext_mut(|e| e.bookmark = with_bookmark(e.bookmark.as_deref(), name, false))); }
        }
    }

    /// 插入书签 over the selection's first paragraph (a caret marks the
    /// character after it, or the one before at the paragraph end). A name
    /// already in use moves here.
    pub fn add_bookmark(&mut self, name: &str) -> bool {
        if !valid_bookmark(name) { return false; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        let (s, e) = self.ordered();
        if self.guard_pending_moves() || self.guard_move_text(&[s.block]) { return false; }
        let Some(text) = self.text_of(s.block) else { return false };
        if s.block == super::core::TITLE || self.is_code(s.block) || text.is_empty() { return false; }
        let end = if e.block == s.block { e.offset } else { text.len() };
        let range = if end > s.offset { s.offset..end }
            else if s.offset < text.len() { s.offset..super::core::next_grapheme(&text.text, s.offset) }
            else { super::core::prev_grapheme(&text.text, s.offset)..s.offset };
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.strip_bookmark(name);
        let n = name.to_string();
        // Other bookmarks over these characters keep their extent.
        if let Some(t) = self.text_mut(s.block) { t.update_marks(range, |m| m.ext_mut(|e| e.bookmark = with_bookmark(e.bookmark.as_deref(), &n, true))); }
        true
    }

    pub fn delete_bookmark(&mut self, name: &str) -> bool {
        if self.bookmark(name).is_none() { return false; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.strip_bookmark(name);
        true
    }

    /// 定位: select the bookmarked text.
    pub fn goto_bookmark(&mut self, name: &str) -> bool {
        let Some((id, r)) = self.bookmark(name) else { return false };
        self.sel = Selection { anchor: Pos::new(id, r.start), head: Pos::new(id, r.end) };
        true
    }

    /// Every field in document order: (block, result range, code).
    pub fn fields(&self) -> Vec<(BlockId, Range<usize>, String)> { field_instances(&self.doc) }

    /// A hidden `_Ref…` bookmark over `range` of `block` (an existing one
    /// covering exactly that is reused): the target of a 交叉引用.
    pub fn ref_bookmark(&mut self, block: BlockId, range: Range<usize>) -> Option<String> {
        if let Some((n, ..)) = self.bookmarks().into_iter().find(|(n, id, r)| n.starts_with("_Ref") && *id == block && *r == range) { return Some(n); }
        let t = self.text_of(block)?;
        if range.is_empty() || range.end > t.len() || !t.text.is_char_boundary(range.start) || !t.text.is_char_boundary(range.end) { return None; }
        let used: Vec<String> = self.bookmarks().into_iter().map(|(n, ..)| n).collect();
        let name = (1..).map(|i| format!("_Ref{}", block.0 * 100 + i)).find(|n| !used.contains(n))?;
        let sel = self.sel;
        self.sel = Selection { anchor: Pos::new(block, range.start), head: Pos::new(block, range.end) };
        let ok = self.add_bookmark(&name);
        self.sel = sel;
        ok.then_some(name)
    }

    /// 插入题注: a centred caption paragraph `label n text` (n a `SEQ label`
    /// field) above or below the top-level block holding `anchor`; fields
    /// renumber. Returns the caption block.
    pub fn insert_caption(&mut self, anchor: BlockId, above: bool, label: &str, text: &str) -> Option<BlockId> {
        let label = label.trim();
        if label.is_empty() || label.contains(char::is_whitespace) { return None; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Structure); return None; }
        if self.guard_pending_moves() { return None; }
        let top = match self.path(anchor)?.first()? { super::core::Seg::Child(i) | super::core::Seg::Cell(i, ..) => self.doc.blocks.get(*i)?.id };
        let mut rt = RichText::plain(format!("{label} "));
        let mut m = Marks::default();
        let fid = next_id(&self.doc, Marks::field);
        m.ext_mut(|e| { e.field = Some(format!("SEQ {label} \\* ARABIC")); e.field_id = Some(fid); });
        rt.push("1", m);
        if !text.trim().is_empty() { rt.push(&format!(" {}", text.trim()), Marks::default()); }
        let mut b = Block::new(BlockKind::Text, rt);
        b.align = Align::Center;
        b.ext_mut(|e| e.style = Some("Caption".into()));
        let id = b.id;
        let i = self.doc.blocks.iter().position(|x| x.id == top)?;
        self.begin_edit_batch();
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        self.doc.blocks.insert(if above { i } else { i + 1 }, b);
        self.generation += 1;
        self.update_fields(|_, _| None);
        self.end_edit_batch();
        self.sel = Selection::caret(Pos::new(id, self.len_of(id)));
        Some(id)
    }

    /// Insert a field showing `result` at the caret (replacing a selection).
    pub fn insert_field(&mut self, code: &str, result: &str) -> bool {
        if code.trim().is_empty() { return false; }
        let block = self.sel.head.block;
        if block == super::core::TITLE || self.is_code(block) || self.text_of(block).is_none() { return false; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return false; }
        let base = self.pending_marks.clone().unwrap_or_else(|| self.text_of(block).map(|t| t.marks_at(self.sel.head.offset)).unwrap_or_default());
        let mut marks = base.clone();
        let code = code.trim().to_string();
        let fid = next_id(&self.doc, Marks::field);
        marks.ext_mut(|e| { e.field = Some(code); e.field_id = Some(fid); e.bookmark = None; });
        self.pending_marks = Some(marks);
        self.insert_text(if result.is_empty() { " " } else { result });
        let mut after = base;
        after.clear_field();
        self.pending_marks = Some(after);
        true
    }

    /// 更新域: `SEQ` fields renumber in document order per label, `REF`
    /// shows its bookmark's text, everything else what `eval` answers
    /// (one undo step); returns how many changed.
    pub fn update_fields(&mut self, eval: impl Fn(&Core, &str) -> Option<String>) -> usize {
        // Sources first, then REF / PAGEREF read what they show now (a
        // renumbered caption, say); both passes are one undo step.
        let outer = self.in_edit_batch();
        let n = self.update_field_pass(&eval, false);
        if n > 0 && !outer { self.join_edit_batch(); }
        let m = self.update_field_pass(&eval, true);
        if n > 0 && !outer { self.end_edit_batch(); }
        n + m
    }

    /// One pass of [`Self::update_fields`]: the references (`refs`) or everything else.
    fn update_field_pass(&mut self, eval: &impl Fn(&Core, &str) -> Option<String>, refs: bool) -> usize {
        let mut seq: std::collections::HashMap<String, u32> = Default::default();
        let plans: Vec<(BlockId, Range<usize>, String)> = self.fields().into_iter().filter_map(|(id, r, code)| {
            let (kind, arg) = field_parts(&code);
            if matches!(kind.as_str(), "REF" | "PAGEREF") != refs { return None; }
            let new = match kind.as_str() {
                "SEQ" => { let n = seq.entry(arg).or_default(); *n += 1; Some(n.to_string()) }
                "REF" => eval(self, &code).or_else(|| self.bookmark_text(&arg)),
                _ => eval(self, &code),
            }?;
            let new = if new.is_empty() { " ".to_string() } else { new };
            (self.text_of(id)?.text.get(r.clone())? != new).then_some((id, r, new))
        }).collect();
        if plans.is_empty() { return 0; }
        if self.doc.tracking.enabled { self.reject_track_edit(TrackEditError::Formatting); return 0; }
        let ids: Vec<BlockId> = plans.iter().map(|(id, ..)| *id).collect();
        if self.guard_pending_moves() || self.guard_move_text(&ids) { return 0; }
        self.checkpoint(EditKind::Other);
        self.break_coalescing();
        let n = plans.len();
        let caret = self.sel;
        for (id, r, new) in plans.into_iter().rev() {
            let Some(t) = self.text_mut(id) else { continue };
            let mut m = t.marks_at(r.start + t.text[r.start..].chars().next().map_or(0, char::len_utf8));
            m.inline = None;
            let mut rt = RichText::default();
            rt.push(&new, m);
            t.replace(r, &rt);
        }
        // The caret stays in its paragraph, on a character boundary.
        let fix = |p: Pos, core: &Core| { let t = core.text_of(p.block).map(|t| t.text.as_str()).unwrap_or(""); let mut o = p.offset.min(t.len()); while !t.is_char_boundary(o) { o -= 1; } Pos::new(p.block, o) };
        self.sel = Selection { anchor: fix(caret.anchor, self), head: fix(caret.head, self) };
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core(texts: &[&str]) -> Core {
        Core::new(Document { blocks: texts.iter().map(|t| Block::text(t)).collect(), ..Default::default() })
    }

    #[test]
    fn bookmarks_mark_move_delete_and_select() {
        let mut c = core(&["第一章 总则", "见上文"]);
        let a = c.doc.blocks[0].id;
        c.sel = Selection { anchor: Pos::new(a, 0), head: Pos::new(a, "第一章".len()) };
        assert!(c.add_bookmark("总则"));
        assert_eq!(c.bookmark_text("总则").as_deref(), Some("第一章"));
        assert!(!c.add_bookmark("1bad"));
        // The same name moves; a caret marks the next character.
        c.sel = Selection::caret(Pos::new(a, "第一章 ".len()));
        assert!(c.add_bookmark("总则"));
        assert_eq!(c.bookmark_text("总则").as_deref(), Some("总"));
        assert_eq!(c.bookmarks().len(), 1);
        c.sel = Selection::caret(Pos::new(a, 0));
        assert!(c.goto_bookmark("总则"));
        assert_eq!((c.sel.anchor.offset, c.sel.head.offset), ("第一章 ".len(), "第一章 总".len()));
        assert!(c.delete_bookmark("总则"));
        assert!(c.bookmarks().is_empty());
        assert!(c.undo());
        assert_eq!(c.bookmarks().len(), 1);
    }

    #[test]
    fn identical_fields_in_a_row_stay_separate() {
        use crate::mail_merge::{MergeData, merge};
        let mut c = core(&["", ""]);
        let (a, b) = (c.doc.blocks[0].id, c.doc.blocks[1].id);
        c.sel = Selection::caret(Pos::new(a, 0));
        assert!(c.insert_field("MERGEFIELD 姓名", "«姓名»") && c.insert_field("MERGEFIELD 姓名", "«姓名»"));
        c.insert_text("！");
        let texts = |c: &Core, id| c.fields().into_iter().filter(|f| f.0 == id).map(|(id, r, _)| c.text_of(id).unwrap().text[r].to_string()).collect::<Vec<_>>();
        assert_eq!(texts(&c, a), ["«姓名»", "«姓名»"]);
        // Previewing a record fills each; typing after them is in neither.
        assert_eq!(c.update_fields(|_, _| Some("张三".into())), 2);
        assert_eq!(c.text_of(a).unwrap().text, "张三张三！");
        assert_eq!(texts(&c, a), ["张三", "张三"]);
        let data = MergeData { headers: vec!["姓名".into()], rows: vec![vec!["李四".into()]] };
        assert_eq!(merge(&c.doc, &data, 0..1).blocks[0].text.text, "李四李四！");
        // DocxXML and docx keep the two apart.
        let back = Core::new(crate::docxml::parse(&crate::docxml::serialize(&c.doc)).unwrap());
        assert_eq!(back.fields().len(), 2);
        let bytes = crate::docx::export(&c.doc, &Default::default()).bytes;
        let back = crate::docx::import::import(&bytes, &crate::docx::import::ImportOptions::default()).unwrap().doc;
        assert_eq!(Core::new(back.clone()).fields().len(), 2);
        assert_eq!(merge(&back, &data, 0..1).blocks[0].text.text, "李四李四！");
        // A copy pasted right beside its original is one more field.
        let copy = c.block(a).unwrap().clone();
        c.sel = Selection::caret(Pos::new(b, 0));
        c.paste_blocks(vec![copy.clone()]);
        c.sel = Selection::caret(Pos::new(b, 0));
        c.paste_blocks(vec![copy]);
        assert_eq!(c.fields().len(), 6);
    }

    #[test]
    fn fields_insert_and_update_from_the_evaluator() {
        let mut c = core(&["标题文字", "参见"]);
        let (a, b) = (c.doc.blocks[0].id, c.doc.blocks[1].id);
        c.sel = Selection { anchor: Pos::new(a, 0), head: Pos::new(a, "标题文字".len()) };
        c.add_bookmark("t1");
        c.sel = Selection::caret(Pos::new(b, "参见".len()));
        assert!(c.insert_field("REF t1 \\h", "标题文字"));
        c.insert_text("，第");
        assert!(c.insert_field("PAGEREF t1 \\h", "1"));
        c.insert_text("页");
        assert_eq!(c.text_of(b).unwrap().text, "参见标题文字，第1页");
        assert_eq!(c.fields().iter().map(|f| f.2.as_str()).collect::<Vec<_>>(), ["REF t1 \\h", "PAGEREF t1 \\h"]);
        // Rename the bookmarked text, then update: REF follows, PAGEREF asks the layout.
        c.text_mut(a).unwrap().replace(0.."标题文字".len(), &RichText::plain("新标题"));
        c.sel = Selection { anchor: Pos::new(a, 0), head: Pos::new(a, "新标题".len()) };
        c.add_bookmark("t1");
        let n = c.update_fields(|c, code| { let (k, arg) = field_parts(code); match k.as_str() { "REF" => c.bookmark_text(&arg), "PAGEREF" => Some("3".into()), _ => None } });
        assert_eq!(n, 2);
        assert_eq!(c.text_of(b).unwrap().text, "参见新标题，第3页");
        assert_eq!(c.fields().len(), 2);
        assert_eq!(field_parts("MERGEFIELD \"客户 姓名\" \\* MERGEFORMAT"), ("MERGEFIELD".into(), "客户 姓名".into()));
    }

    #[test]
    fn quoted_arguments_keep_their_spaces_quotes_and_backslashes() {
        for (code, kind, arg) in [
            ("MERGEFIELD \"Customer  Name\" \\* MERGEFORMAT", "MERGEFIELD", "Customer  Name"),
            ("  mergefield   \" a\tb \"  ", "MERGEFIELD", " a\tb "),
            ("REF  b1   \\h", "REF", "b1"), ("SEQ 图", "SEQ", "图"), ("PAGE", "PAGE", ""), ("", "", ""), ("XE \"未闭合  引号", "XE", "未闭合  引号"),
        ] { assert_eq!(field_parts(code), (kind.to_string(), arg.to_string()), "{code}"); }
        for arg in ["Customer  Name", "他说\"好\"", "C:\\表", "末尾\\", "\\\"", "a \\\\ b"] {
            let code = format!("XE {} \\h", quote_arg(arg));
            assert_eq!(field_parts(&code).1, arg, "{code}");
            assert_eq!(tidy_code(&format!("\n  XE   {}\t\\h ", quote_arg(arg))), code);
        }
    }

    #[test]
    fn captions_number_per_label_and_renumber_when_inserted_earlier() {
        let mut c = core(&["甲", "乙", "丙"]);
        let ids: Vec<BlockId> = c.doc.blocks.iter().map(|b| b.id).collect();
        let t2 = c.insert_caption(ids[2], false, "表", "第二张").unwrap();
        let e1 = c.insert_caption(ids[1], true, "公式", "").unwrap();
        let t1 = c.insert_caption(ids[0], true, "表", "第一张").unwrap();
        let text = |c: &Core, id| c.text_of(id).unwrap().text.clone();
        assert_eq!((text(&c, t1), text(&c, t2), text(&c, e1)), ("表 1 第一张".to_string(), "表 2 第二张".to_string(), "公式 1".to_string()));
        assert_eq!(c.block(t1).unwrap().ext().style.as_deref(), Some("Caption"));
        assert!(c.insert_caption(ids[0], true, "", "x").is_none());
        // A cross reference to 表 2 shows its label and number.
        let name = c.ref_bookmark(t2, 0.."表 2".len()).unwrap();
        assert!(name.starts_with("_Ref"));
        assert_eq!(c.ref_bookmark(t2, 0.."表 2".len()).as_deref(), Some(name.as_str()));
        c.sel = Selection::caret(Pos::new(ids[0], 0));
        c.insert_field(&format!("REF {name} \\h"), "?");
        c.update_fields(|_, _| None);
        assert!(text(&c, ids[0]).starts_with("表 2"));
        // One undo removes the whole caption.
        let before = c.doc.blocks.len();
        let t0 = c.insert_caption(ids[0], true, "表", "").unwrap();
        assert_eq!(text(&c, t2), "表 3 第二张");
        assert!(text(&c, ids[0]).starts_with("表 3"), "the reference follows the renumbered caption at once");
        assert!(c.undo());
        assert_eq!(c.doc.blocks.len(), before);
        assert!(c.block(t0).is_none());
        assert_eq!(text(&c, t2), "表 2 第二张");
        assert!(text(&c, ids[0]).starts_with("表 2"));
    }

    #[test]
    fn overlapping_reference_bookmarks_keep_their_own_ranges() {
        let mut c = core(&["正文"]);
        let body = c.doc.blocks[0].id;
        let cap = c.insert_caption(body, false, "表", "说明").unwrap();
        // 整项题注, then 仅标签和编号 over its start.
        let full = c.ref_bookmark(cap, 0.."表 1 说明".len()).unwrap();
        let label = c.ref_bookmark(cap, 0.."表 1".len()).unwrap();
        assert_ne!(full, label);
        assert_eq!(c.bookmark_text(&full).as_deref(), Some("表 1 说明"));
        assert_eq!(c.bookmark_text(&label).as_deref(), Some("表 1"));
        // A bookmark moved elsewhere leaves the other one whole.
        c.sel = Selection { anchor: Pos::new(body, 0), head: Pos::new(body, "正文".len()) };
        assert!(c.add_bookmark(&label));
        assert_eq!(c.bookmark_text(&full).as_deref(), Some("表 1 说明"));
        assert!(c.add_bookmark(&format!("{label}x")) && c.delete_bookmark(&format!("{label}x")));
        assert_eq!(c.bookmark_text(&label).as_deref(), Some("正文"));
        c.sel = Selection { anchor: Pos::new(cap, 0), head: Pos::new(cap, "表 1".len()) };
        assert!(c.add_bookmark(&label));
        // DOCX keeps both ranges.
        let bytes = crate::docx::export(&c.doc, &Default::default()).bytes;
        let back = Core::new(crate::docx::import(&bytes, &Default::default()).unwrap().doc);
        assert_eq!(back.bookmark_text(&full).as_deref(), Some("表 1 说明"));
        assert_eq!(back.bookmark_text(&label).as_deref(), Some("表 1"));
    }
}
