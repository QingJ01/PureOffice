//! 比较文档: the revised document with the differences from the original
//! as tracked changes (w:ins / w:del runs, inserted / deleted paragraph
//! marks), reviewed with the usual 接受 / 拒绝. Top-level paragraphs are
//! matched first; a changed paragraph is compared word by word (a CJK
//! character is a word). Objects that differ (tables, pictures, and in a
//! paragraph footnotes and equations, by their content) come from the
//! revised document untracked and are counted in `Compared::objects`.

use crate::model::*;
use std::borrow::Cow;

pub struct Compared {
    pub doc: Document,
    pub insertions: usize,
    pub deletions: usize,
    /// Changed non-text blocks and inline objects taken from the revised document as they are.
    pub objects: usize,
}

/// Above this many token pairs a paragraph is replaced whole.
const LCS_LIMIT: usize = 4_000_000;
/// What stands for an inline object in the text.
const OBJECT: &str = "\u{fffc}";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op { Same(usize, usize), Del(usize), Ins(usize) }

/// LCS edit script between `a` and `b` (common prefix / suffix trimmed).
fn diff<T: PartialEq>(a: &[T], b: &[T]) -> Vec<Op> {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..].iter().rev().zip(b[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (am, bm) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut ops: Vec<Op> = (0..pre).map(|i| Op::Same(i, i)).collect();
    let (n, m) = (am.len(), bm.len());
    if n * m > LCS_LIMIT {
        ops.extend((0..n).map(|i| Op::Del(pre + i)));
        ops.extend((0..m).map(|j| Op::Ins(pre + j)));
    } else {
        // len[i][j] = LCS of am[i..], bm[j..].
        let w = m + 1;
        let mut len = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() { for j in (0..m).rev() { len[i * w + j] = if am[i] == bm[j] { len[(i + 1) * w + j + 1] + 1 } else { len[(i + 1) * w + j].max(len[i * w + j + 1]) }; } }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && am[i] == bm[j] { ops.push(Op::Same(pre + i, pre + j)); i += 1; j += 1; }
            else if j < m && (i == n || len[i * w + j + 1] >= len[(i + 1) * w + j]) { ops.push(Op::Ins(pre + j)); j += 1; }
            else { ops.push(Op::Del(pre + i)); i += 1; }
        }
    }
    ops.extend((0..suf).map(|k| Op::Same(a.len() - suf + k, b.len() - suf + k)));
    // Deletions before insertions inside each changed stretch, like Word.
    let mut out = Vec::with_capacity(ops.len());
    let mut k = 0;
    while k < ops.len() {
        if matches!(ops[k], Op::Same(..)) { out.push(ops[k]); k += 1; continue; }
        let end = ops[k..].iter().position(|o| matches!(o, Op::Same(..))).map_or(ops.len(), |p| k + p);
        out.extend(ops[k..end].iter().filter(|o| matches!(o, Op::Del(_))));
        out.extend(ops[k..end].iter().filter(|o| matches!(o, Op::Ins(_))));
        k = end;
    }
    out
}

/// Word tokens as byte ranges: runs of letters / digits, single CJK (or
/// other) characters, runs of spaces.
fn tokens(s: &str) -> Vec<std::ops::Range<usize>> {
    let class = |c: char| if c.is_whitespace() { 1 } else if c.is_ascii_alphanumeric() || (c.is_alphanumeric() && (c as u32) < 0x2E80) { 2 } else { 0 };
    let mut out: Vec<std::ops::Range<usize>> = vec![];
    let mut last = None;
    for (i, c) in s.char_indices() {
        let k = class(c);
        match out.last_mut() { Some(r) if k != 0 && last == Some(k) => r.end = i + c.len_utf8(), _ => out.push(i..i + c.len_utf8()) }
        last = Some(k);
    }
    out
}

/// What an inline object says, without the note ids an import numbers. An
/// equation reads as its OMML: `x^2` comes back from DOCX as `{x}^{2}`.
fn payload(i: &Inline) -> String {
    match &i.kind {
        InlineKind::Equation(src) => format!("latex\u{1}{}", crate::docx::latex_to_omml(src).unwrap_or_else(|| src.clone())),
        InlineKind::Note(n) => format!("{}\u{1}{}", if n.end { "endnote" } else { "footnote" }, reading(&n.body)),
        InlineKind::Other { tag } if tag == "footnote" || tag == "endnote" => format!("{tag}\u{1}{}", i.xml.split_once('>').map_or("", |x| x.1)),
        _ => i.xml.clone(),
    }
}

/// The text with each inline object's content spelled out.
fn reading(t: &RichText) -> String {
    if !t.text.contains(OBJECT) { return t.text.clone(); }
    t.spans().map(|(r, m)| match &m.inline { Some(i) => t.text[r].replace(OBJECT, &format!("{OBJECT}{}\u{2}", payload(i))), None => t.text[r].to_string() }).collect()
}

/// The word tokens and what each reads as. A 域 result and a 拼音指南 are one
/// word each: half of one is no field, no reading.
fn words(t: &RichText) -> (Vec<std::ops::Range<usize>>, Vec<Cow<'_, str>>) {
    type Whole<'a> = (Option<(&'a str, Option<u32>)>, Option<(&'a str, Option<u32>)>);
    let mut parts: Vec<(std::ops::Range<usize>, Whole)> = vec![];
    for (r, m) in t.spans().filter(|(r, _)| !r.is_empty()) {
        let whole = (m.field(), m.ruby());
        match parts.last_mut() { Some((p, w)) if *w == whole => p.end = r.end, _ => parts.push((r, whole)) }
    }
    let mut at = vec![];
    for (r, whole) in parts {
        if whole == (None, None) || t.text[r.clone()].contains(OBJECT) { at.extend(tokens(&t.text[r.clone()]).into_iter().map(|w| r.start + w.start..r.start + w.end)); } else { at.push(r); }
    }
    let said = at.iter().map(|r| match &t.text[r.clone()] { OBJECT => reading(&t.slice(r.clone())).into(), w => w.into() }).collect();
    (at, said)
}

/// How a block reads for matching: its kind and text.
fn key(b: &Block) -> String {
    let kind = match &b.kind { BlockKind::Text => "p".to_string(), BlockKind::Heading { level, .. } => format!("h{level}"), k => format!("{:?}", std::mem::discriminant(k)) };
    if texty(b) { return format!("{kind}\u{1}{}", reading(&b.text)); }
    // Objects compare whole, ids aside.
    fn unid(b: &mut Block) {
        b.id = BlockId(0);
        b.children.iter_mut().for_each(unid);
        if let BlockKind::Table(t) = &mut b.kind { t.rows.iter_mut().flatten().flat_map(|c| c.blocks.iter_mut()).for_each(unid); }
    }
    let mut b = b.clone();
    unid(&mut b);
    each_text_mut(std::slice::from_mut(&mut b), &mut |t| for r in &mut t.runs {
        if r.marks.field().is_some() || r.marks.ruby().is_some() { r.marks.ext_mut(|e| { e.field_id = None; e.ruby_id = None; }); }
        if let Some(i) = &mut r.marks.inline { i.xml = payload(i); }
    });
    format!("{kind}\u{1}{b:?}")
}

/// Comparable as text: a paragraph-like block without children.
fn texty(b: &Block) -> bool { b.kind.has_text() && b.children.is_empty() && !matches!(b.kind, BlockKind::Code { .. }) }

/// `used`: revision ids the documents already have (kept revisions keep
/// theirs), which new ones skip: accepting one must not take another along.
struct Ctx { author: String, date: String, next: u64, used: std::collections::HashSet<String>, ins: usize, del: usize, objects: usize }

impl Ctx {
    fn mark(&mut self, kind: TrackKind) -> Tracked {
        self.next += 1;
        while self.used.contains(&self.next.to_string()) { self.next += 1; }
        if kind == TrackKind::Ins { self.ins += 1 } else { self.del += 1 }
        Tracked { kind, id: self.next.to_string(), author: self.author.clone(), date: self.date.clone() }
    }
}

/// `t` inserted / deleted. DOCX revisions hold only text here, so an inline
/// object stays as the revised document has it: there untracked, or gone.
fn tracked_text(t: &RichText, mark: &Tracked) -> RichText {
    let mut out = RichText::default();
    for (r, m) in t.spans() {
        // A pending format change goes: text new or gone as a whole has the format it has.
        if m.inline.is_none() { out.push(&t.text[r], Marks { tracked: Some(mark.clone()), format_revision: None, ..m.clone() }); }
        else if mark.kind == TrackKind::Ins { out.push(&t.text[r], m.clone()); }
    }
    out
}

/// A whole block inserted / deleted; None when that leaves nothing to show
/// (a deleted object, alone in its paragraph or a block).
fn whole(b: &Block, kind: TrackKind, cx: &mut Ctx) -> Option<Block> {
    let mut b = b.fresh_ids();
    let objects = if texty(&b) { b.text.text.matches(OBJECT).count() } else { 1 };
    cx.objects += objects;
    if !texty(&b) || kind == TrackKind::Del && objects > 0 && b.text.text.replace(OBJECT, "").is_empty() { return (kind == TrackKind::Ins).then_some(b); }
    let mark = cx.mark(kind);
    b.text = tracked_text(&b.text, &mark);
    b.paragraph_mark = Some(mark);
    Some(b)
}

/// One paragraph changed: the revised paragraph with the original's
/// removed words as deletions and its new words as insertions.
fn changed(a: &Block, b: &Block, cx: &mut Ctx) -> Block {
    let ((ta, sa), (tb, sb)) = (words(&a.text), words(&b.text));
    let mut out = RichText::default();
    let mut current: Option<(TrackKind, Tracked)> = None;
    // Inline objects gone and new in this changed stretch: one for one, a replaced object.
    let (mut gone, mut new) = (0, 0);
    for op in diff(&sa, &sb) {
        let (piece, kind) = match op { Op::Same(_, j) => (b.text.slice(tb[j].clone()), None), Op::Del(i) => (a.text.slice(ta[i].clone()), Some(TrackKind::Del)), Op::Ins(j) => (b.text.slice(tb[j].clone()), Some(TrackKind::Ins)) };
        let object = piece.text == OBJECT;
        match kind {
            None => { cx.objects += gone.max(new); (gone, new) = (0, 0); current = None; out.append(&piece); }
            Some(TrackKind::Del) if object => gone += 1,
            Some(TrackKind::Ins) if object => { new += 1; out.append(&piece); }
            Some(k) => {
                if current.as_ref().is_none_or(|(c, _)| *c != k) { current = Some((k, cx.mark(k))); }
                let mark = current.as_ref().map(|(_, m)| m.clone()).unwrap_or_else(|| cx.mark(k));
                out.append(&tracked_text(&piece, &mark));
            }
        }
    }
    cx.objects += gone.max(new);
    let mut nb = b.fresh_ids();
    nb.text = out;
    nb
}

/// How alike two paragraphs are (0..1, shared tokens), to pair a deleted
/// paragraph with an inserted one as a change. Inline objects count as alike.
fn similar(a: &Block, b: &Block) -> bool {
    if !(texty(a) && texty(b)) || std::mem::discriminant(&a.kind) != std::mem::discriminant(&b.kind) { return false; }
    let (ta, tb) = (tokens(&a.text.text), tokens(&b.text.text));
    if ta.is_empty() || tb.is_empty() { return ta.is_empty() && tb.is_empty(); }
    let sa: Vec<&str> = ta.iter().map(|r| &a.text.text[r.clone()]).collect();
    let sb: Vec<&str> = tb.iter().map(|r| &b.text.text[r.clone()]).collect();
    if sa.len() * sb.len() > LCS_LIMIT { return false; }
    let same = diff(&sa, &sb).iter().filter(|o| matches!(o, Op::Same(..))).count();
    same * 2 >= sa.len().max(sb.len())
}

/// A paragraph-mark revision joins its paragraph with the next one, so it
/// stays only between two plain paragraphs formatted alike, without notes, the
/// next one unmarked (what DOCX import accepts). A paragraph added or removed at the
/// end moves it to the paragraph before ("X¶Z" against "X"); otherwise the
/// mark is dropped and accepting / rejecting leaves an empty paragraph.
fn place_marks(blocks: &mut [Block]) {
    let noted = |b: &Block| b.text.runs.iter().any(|r| r.marks.inline.as_ref().is_some_and(|i| match &i.kind { InlineKind::Note(_) => true, InlineKind::Other { tag } => tag == "footnote" || tag == "endnote", _ => false }));
    let plain = |b: &Block| matches!(b.kind, BlockKind::Text) && b.children.is_empty() && b.ext.is_none() && b.paragraph_format_revision.is_none() && !noted(b);
    let alike = |a: &Block, b: &Block| plain(a) && plain(b) && a.align == b.align && a.bg == b.bg && a.para == b.para;
    let mut wanted: Vec<Option<Tracked>> = blocks.iter_mut().map(|b| b.paragraph_mark.take()).collect();
    let tail = wanted.last_mut().and_then(Option::take);
    for i in (0..blocks.len().saturating_sub(1)).rev() {
        let Some(mark) = wanted[i].clone() else { continue };
        if alike(&blocks[i], &blocks[i + 1]) && blocks[i + 1].paragraph_mark.is_none() { blocks[i].paragraph_mark = Some(mark); }
    }
    let n = blocks.len();
    if let Some(mark) = tail && n >= 2 && blocks[n - 2].paragraph_mark.is_none() && (n < 3 || blocks[n - 3].paragraph_mark.is_none()) && alike(&blocks[n - 2], &blocks[n - 1]) {
        blocks[n - 2].paragraph_mark = Some(mark);
    }
}

/// Compare `original` with `revised`; changes are attributed to `author`.
pub fn compare(original: &Document, revised: &Document, author: &str, date: &str) -> Compared {
    let original = &distinct_ids(original, revised);
    let mut cx = Ctx { author: if author.trim().is_empty() { "Local Author".into() } else { author.trim().into() }, date: date.into(), next: 0, used: crate::editor::core::tracked_ids(original).into_iter().chain(crate::editor::core::tracked_ids(revised)).collect(), ins: 0, del: 0, objects: 0 };
    let (ka, kb): (Vec<String>, Vec<String>) = (original.blocks.iter().map(key).collect(), revised.blocks.iter().map(key).collect());
    let ops = diff(&ka, &kb);
    let mut blocks = vec![];
    let mut k = 0;
    while k < ops.len() {
        if let Op::Same(_, j) = ops[k] { blocks.push(revised.blocks[j].fresh_ids()); k += 1; continue; }
        let end = ops[k..].iter().position(|o| matches!(o, Op::Same(..))).map_or(ops.len(), |p| k + p);
        let dels: Vec<usize> = ops[k..end].iter().filter_map(|o| if let Op::Del(i) = o { Some(*i) } else { None }).collect();
        let inss: Vec<usize> = ops[k..end].iter().filter_map(|o| if let Op::Ins(j) = o { Some(*j) } else { None }).collect();
        // Pair the stretch in order: alike paragraphs become a change.
        let (mut di, mut ii) = (0, 0);
        while di < dels.len() || ii < inss.len() {
            match (dels.get(di), inss.get(ii)) {
                (Some(&i), Some(&j)) if similar(&original.blocks[i], &revised.blocks[j]) => { blocks.push(changed(&original.blocks[i], &revised.blocks[j], &mut cx)); di += 1; ii += 1; }
                (Some(&i), Some(&j)) if !texty(&original.blocks[i]) && !texty(&revised.blocks[j]) => { cx.objects += 1; blocks.push(revised.blocks[j].fresh_ids()); di += 1; ii += 1; }
                (Some(&i), _) if di * inss.len().max(1) <= ii * dels.len().max(1) || ii >= inss.len() => { blocks.extend(whole(&original.blocks[i], TrackKind::Del, &mut cx)); di += 1; }
                (_, Some(&j)) => { blocks.extend(whole(&revised.blocks[j], TrackKind::Ins, &mut cx)); ii += 1; }
                _ => break,
            }
        }
        k = end;
    }
    place_marks(&mut blocks);
    // 批注: the revised document's, and the original's that deleted text still anchors.
    let mut anchored = std::collections::HashSet::new();
    each_text(&blocks, &mut |t| anchored.extend(t.runs.iter().filter_map(|r| r.marks.comment.clone())));
    let mut comments = revised.comments.clone();
    comments.extend(original.comments.iter().filter(|c| anchored.contains(&c.id) && !revised.comments.iter().any(|r| r.id == c.id)).cloned());
    let mut doc = Document { title: revised.title.clone(), styles: revised.styles.clone(), blocks, comments, ..Default::default() };
    if doc.blocks.is_empty() { doc.blocks.push(Block::text("")); }
    doc.tracking.author = cx.author.clone();
    Compared { doc, insertions: cx.ins, deletions: cx.del, objects: cx.objects }
}

/// The original with each comment whose id the revised document gives to a
/// different comment renamed, anchors included, so both can be kept. Its 域 and
/// 拼音指南 get ids the revised ones don't have: next to each other they stay two.
fn distinct_ids(original: &Document, revised: &Document) -> Document {
    let mut out = original.clone();
    let taken = |id: &str| revised.comments.iter().chain(&original.comments).any(|c| c.id == id);
    let mut renamed = std::collections::HashMap::new();
    for c in &mut out.comments {
        if !revised.comments.iter().any(|r| r.id == c.id && r != c) { continue }
        let id = (1..).map(|n| format!("{}-{n}", c.id)).find(|id| !taken(id) && !renamed.values().any(|v| v == id)).unwrap_or_default();
        renamed.insert(c.id.clone(), id.clone());
        c.id = id;
    }
    if !renamed.is_empty() {
        each_text_mut(&mut out.blocks, &mut |t| for r in &mut t.runs { if let Some(id) = r.marks.comment.as_ref().and_then(|c| renamed.get(c)) { r.marks.comment = Some(id.clone()); } });
    }
    crate::editor::fields::number_pasted(&mut out.blocks, revised);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::core::Core;

    fn doc(texts: &[&str]) -> Document { Document { blocks: texts.iter().map(|t| Block::text(t)).collect(), ..Default::default() } }

    /// A paragraph whose first `n` bytes carry comment `id`.
    fn noted(text: &str, n: usize, id: &str) -> Block {
        let mut b = Block::text(text);
        b.text.runs = vec![Run { len: n, marks: Marks { comment: Some(id.into()), ..Default::default() } }, Run { len: text.len() - n, marks: Marks::default() }];
        b
    }

    #[test]
    fn comments_survive_and_clashing_ids_are_kept_apart() {
        let note = |id: &str, text: &str| Comment::new(id, "Ann", "2026-12-21", text);
        let original = Document { blocks: vec![Block::text("Keep this."), noted("Old words stay here.", 3, "1")], comments: vec![note("1", "old note")], ..Default::default() };
        let revised = Document { blocks: vec![noted("Keep this.", 4, "1"), Block::text("New words stay here.")], comments: vec![note("1", "new note")], ..Default::default() };
        // The same document: every comment comes through.
        let same = compare(&revised, &revised, "Bo", "2026-12-21").doc;
        assert_eq!(same.comments, revised.comments);
        assert!(comment_anchor(&same.blocks, "1").is_some());
        // The deleted "Old" keeps its note under a new id beside the revised one.
        let both = compare(&original, &revised, "Bo", "2026-12-21").doc;
        let ids: Vec<(&str, &str)> = both.comments.iter().map(|c| (c.id.as_str(), c.text.as_str())).collect();
        assert_eq!(ids, [("1", "new note"), ("1-1", "old note")]);
        assert!(comment_anchor(&both.blocks, "1").is_some() && comment_anchor(&both.blocks, "1-1").is_some());
        // Saved as DOCX, both notes come back.
        let back = crate::docx::import(&crate::docx::export(&both, &Default::default()).bytes, &Default::default()).unwrap().doc;
        let mut texts: Vec<&str> = back.comments.iter().map(|c| c.text.as_str()).collect();
        texts.sort();
        assert_eq!(texts, ["new note", "old note"]);
        // Dropped text keeps its note as a deletion.
        let gone = Document { blocks: vec![Block::text("Keep this.")], ..Default::default() };
        let kept = compare(&original, &gone, "Bo", "2026-12-21").doc.comments;
        assert_eq!(kept.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["old note"]);
    }

    fn shown(d: &Document, kind: TrackKind) -> String {
        d.blocks.iter().map(|b| b.text.spans().filter(|(_, m)| m.tracked.as_ref().is_none_or(|t| t.kind != kind)).map(|(r, _)| b.text.text[r].to_string()).collect::<String>()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("|")
    }

    /// A pending revision the revised document already had keeps its id, and
    /// no change found here takes the same one.
    #[test]
    fn new_revisions_skip_the_ids_already_there() {
        let pending = |id: &str| { let mut b = Block::text("Kept words."); b.text.update_marks(0..4, |m| m.tracked = Some(Tracked { kind: TrackKind::Ins, id: id.into(), author: "Ann".into(), date: String::new() })); b };
        let original = Document { blocks: vec![pending("1"), Block::text("The quick brown fox jumps.")], ..Default::default() };
        let revised = Document { blocks: vec![pending("1"), Block::text("The quick red fox jumps.")], ..Default::default() };
        let r = compare(&original, &revised, "Bob", "");
        let ids = |b: &Block| b.text.runs.iter().filter_map(|r| r.marks.tracked.as_ref().map(|t| t.id.clone())).collect::<Vec<_>>();
        assert_eq!((ids(&r.doc.blocks[0]), ids(&r.doc.blocks[1])), (vec!["1".into()], vec!["2".into(), "3".into()]));
        // Rejecting the old one leaves the comparison's changes alone.
        let mut c = Core::new(r.doc);
        assert!(c.review_by_id(crate::editor::core::ReviewKind::Text, "1", false));
        assert_eq!((c.doc.blocks[0].text.text.as_str(), ids(&c.doc.blocks[1])), (" words.", vec!["2".into(), "3".into()]));
    }

    #[test]
    fn words_and_paragraphs_become_revisions_that_accept_and_reject() {
        let a = doc(&["第一段保持不变。", "The quick brown fox jumps.", "这一段会被删除。", "结尾"]);
        let b = doc(&["第一段保持不变。", "The quick red fox jumps high.", "结尾", "新增的段落。"]);
        let r = compare(&a, &b, "审阅者", "2026-01-02T03:04:05Z");
        // Rejecting every insertion shows the original, accepting every deletion the revision.
        assert_eq!(shown(&r.doc, TrackKind::Ins), "第一段保持不变。|The quick brown fox jumps.|这一段会被删除。|结尾");
        assert_eq!(shown(&r.doc, TrackKind::Del), "第一段保持不变。|The quick red fox jumps high.|结尾|新增的段落。");
        let p = &r.doc.blocks[1].text;
        let words: Vec<_> = p.spans().filter_map(|(rg, m)| m.tracked.as_ref().map(|t| (t.kind, p.text[rg].to_string()))).collect();
        assert_eq!(words, [(TrackKind::Del, "brown".into()), (TrackKind::Ins, "red".into()), (TrackKind::Ins, " high".into())]);
        assert_eq!(r.doc.blocks[2].paragraph_mark.as_ref().map(|t| (t.kind, t.author.as_str())), Some((TrackKind::Del, "审阅者")));
        assert!(r.doc.blocks[3].paragraph_mark.is_none() && r.doc.blocks[4].paragraph_mark.is_none(), "two marks in a row do not import");
        assert!(r.insertions >= 3 && r.deletions >= 2 && r.objects == 0);
        // The usual review commands accept / reject them all.
        let mut c = Core::new(r.doc.clone());
        c.review_all(true);
        let texts: Vec<_> = c.doc.blocks.iter().map(|b| b.text.text.clone()).filter(|t| !t.is_empty()).collect();
        assert_eq!(texts, ["第一段保持不变。", "The quick red fox jumps high.", "结尾", "新增的段落。"]);
        let mut c = Core::new(r.doc.clone());
        c.review_all(false);
        let texts: Vec<_> = c.doc.blocks.iter().map(|b| b.text.text.clone()).filter(|t| !t.is_empty()).collect();
        assert_eq!(texts, ["第一段保持不变。", "The quick brown fox jumps.", "这一段会被删除。", "结尾"]);
        // The revisions round-trip through DOCX.
        let back = crate::docx::import(&crate::docx::export(&r.doc, &Default::default()).bytes, &Default::default()).unwrap().doc;
        assert_eq!(shown(&back, TrackKind::Ins), shown(&r.doc, TrackKind::Ins));
        assert_eq!(shown(&back, TrackKind::Del), shown(&r.doc, TrackKind::Del));
        assert!(back.blocks.iter().any(|b| b.paragraph_mark.is_some()));
    }

    /// A reworded footnote or changed equation is a change too: the revised one
    /// stands and is counted, and the comparison saved as DOCX opens again.
    #[test]
    fn changed_inline_objects_are_counted() {
        let object = |kind: InlineKind| RichText { text: OBJECT.into(), runs: vec![Run { len: 3, marks: Marks { inline: Some(crate::docxml::to_inline(kind)), ..Default::default() } }] };
        let note = |t: &str| InlineKind::Note(NoteBody { end: false, body: RichText::plain(t) });
        let latex = |t: &str| InlineKind::Equation(t.into());
        let with = |kind: InlineKind, tail: &str| { let mut b = Block::text("The rate applies"); b.text.append(&object(kind)); b.text.append(&RichText::plain(tail)); b };
        let alone = |kind: InlineKind| Block::new(BlockKind::Text, object(kind));
        let doc = |b: Vec<Block>| Document { blocks: [vec![Block::text("Same.")], b, vec![Block::text("End.")]].concat(), ..Default::default() };
        let said = |d: &Document| d.blocks.iter().flat_map(|b| b.text.spans()).filter_map(|(_, m)| m.inline.as_ref().map(payload)).collect::<Vec<_>>();
        let run = |a: Vec<Block>, b: Vec<Block>| {
            let (a, b) = (doc(a), doc(b));
            let r = compare(&a, &b, "Bo", "2026-12-21T00:00:00Z");
            assert_eq!(said(&r.doc), said(&b));
            let back = crate::docx::import(&crate::docx::export(&r.doc, &Default::default()).bytes, &Default::default()).unwrap().doc;
            assert_eq!((said(&back), shown(&back, TrackKind::Del)), (said(&b), shown(&r.doc, TrackKind::Del)));
            (r.insertions, r.deletions, r.objects)
        };
        for (old, new) in [(note("old rate"), note("new rate")), (latex("x^2"), latex("x^3"))] {
            assert_eq!(run(vec![with(old.clone(), " from May.")], vec![with(old.clone(), " from May.")]), (0, 0, 0));
            assert_eq!(run(vec![with(old.clone(), " from May.")], vec![with(new.clone(), " from May.")]), (0, 0, 1));
            assert_eq!(run(vec![with(old.clone(), " from May.")], vec![with(new.clone(), " from June.")]), (1, 1, 1));
            assert_eq!(run(vec![alone(old.clone())], vec![alone(new.clone())]), (0, 0, 1));
            // Added or removed, alone or with its paragraph: a deleted one isn't left behind as if it were still there.
            assert_eq!(run(vec![Block::text("The rate applies from May.")], vec![with(new.clone(), " from May.")]), (0, 0, 1));
            assert_eq!(run(vec![with(old.clone(), " from May.")], vec![Block::text("The rate applies from May.")]), (0, 0, 1));
            assert_eq!(run(vec![with(old.clone(), " from May.")], vec![]), (0, 1, 1));
            assert_eq!(run(vec![], vec![with(new.clone(), " from May.")]), (1, 0, 1));
            assert_eq!(run(vec![alone(old)], vec![]), (0, 0, 1));
            assert_eq!(run(vec![with(latex("x^2"), "")], vec![with(latex("{x}^{2}"), "")]), (0, 0, 0));
        }
        // Renumbered on import, the same note is no change, in a table either.
        let raw = |id: u32| {
            let mut b = with(note("same"), "");
            b.text.update_marks(16..19, |m| if let Some(i) = &mut m.inline { i.xml = format!("<footnote id=\"{id}\"/>"); });
            let mut t = Block::text("cell"); t.children = vec![b.clone()];
            Document { blocks: vec![b, t], ..Default::default() }
        };
        let r = compare(&raw(2), &raw(3), "Bo", "");
        assert_eq!((r.insertions, r.deletions, r.objects), (0, 0, 0));
    }

    /// Fields, readings, rings, spacing and links: whatever changes into
    /// whatever, the comparison opens again as DOCX with every change on it.
    #[test]
    fn comparisons_with_fields_and_formats_open_again() {
        let part = |t: &str, f: &dyn Fn(&mut Marks)| { let mut r = RichText::plain(t); r.update_marks(0..t.len(), f); r };
        let field = |t: &str, code: &str, id: u32| part(t, &|m| m.ext_mut(|e| { e.field = Some(code.into()); e.field_id = Some(id); }));
        let ext = |t: &str, f: &dyn Fn(&mut MarkExt)| part(t, &|m| m.ext_mut(|e| f(e)));
        let (name, title) = ("MERGEFIELD 姓名", "MERGEFIELD 称呼");
        // No two say the same: text that differs in its format alone isn't compared.
        let middles: Vec<Vec<RichText>> = vec![
            vec![RichText::plain("客户")],
            vec![field("«姓名»", name, 1)],
            vec![field("«称呼»", title, 1)],
            vec![field("张三", name, 1)],
            vec![field("«姓名»", name, 1), field("«姓名»", name, 2)],
            vec![field("张三", name, 1), field("王五", name, 2)],
            vec![field("王五", name, 1)],
            vec![{ let mut f = field("«姓名», MD", name, 1); f.update_marks(0..3, |m| m.bold = true); f }],
            vec![{ let mut f = field("李四", name, 1); f.update_marks(0..6, |m| m.ext_mut(|e| e.index = Some("人名".into()))); f }],
            vec![ext("拼音", &|e| { e.ruby = Some("pīnyīn".into()); e.ruby_id = Some(1); })],
            vec![ext("圈", &|e| e.enclose = Some(Enclose::Circle))],
            vec![ext("疏排", &|e| e.spacing = Some(2.))],
            vec![ext("合一", &|e| e.combine = true)],
            vec![part("链接", &|m| m.link = Some("https://example.com/".into()))],
        ];
        let block = |parts: &[RichText]| { let mut b = Block::text("尊敬的"); for p in parts { b.text.append(p); } b.text.append(&RichText::plain("您好")); b };
        let doc = |b: Vec<Block>| Document { blocks: [vec![Block::text("开头")], b, vec![Block::text("结尾")]].concat(), ..Default::default() };
        let fields = |d: &Document| d.blocks.iter().flat_map(|b| b.text.spans().filter_map(|(r, m)| Some((b.text.text[r].to_string(), m.field()?.0.to_string(), m.tracked.as_ref().map(|t| t.kind))))).collect::<Vec<_>>();
        let look = |d: &Document| d.blocks.iter().map(|b| b.text.spans().map(|(r, m)| (b.text.text[r].to_string(), m.bold, m.link.clone(), { let mut e = m.ext(); (e.ruby_id, e.field_id) = (None, None); e }, m.tracked.is_some())).collect::<Vec<_>>()).filter(|b| !b.is_empty()).collect::<Vec<_>>();
        let check = |a: &Document, b: &Document| {
            let r = compare(a, b, "Bo", "2026-12-22T00:00:00Z").doc;
            let mut back = r.clone();
            // Saved twice: what was read back is written the same.
            for _ in 0..2 { back = crate::docx::import(&crate::docx::export(&back, &Default::default()).bytes, &Default::default()).unwrap_or_else(|e| panic!("{} → {}: {e:?}", a.blocks[1].text.text, b.blocks[1].text.text)).doc; }
            for (kind, side) in [(TrackKind::Ins, a), (TrackKind::Del, b)] { assert_eq!((shown(&back, kind), shown(&r, kind)), (shown(side, kind), shown(side, kind))); }
            assert_eq!(fields(&back), fields(&r));
            // Accepted it is the revised document, rejected the original, fields and all.
            for (accept, side) in [(true, b), (false, a)] {
                let mut c = Core::new(back.clone());
                c.review_all(accept);
                assert_eq!(c.fields().len(), Core::new(side.clone()).fields().len(), "{accept}: {} → {}", a.blocks[1].text.text, b.blocks[1].text.text);
                assert_eq!(look(&c.doc), look(side));
            }
        };
        for (i, a) in middles.iter().enumerate() {
            for (_, b) in middles.iter().enumerate().filter(|(j, _)| *j != i) { check(&doc(vec![block(a)]), &doc(vec![block(b)])); }
            // The whole paragraph, and one with nothing else in it.
            for b in [block(a), { let mut b = Block::text(""); for p in a { b.text.append(p); } b }] {
                check(&doc(vec![]), &doc(vec![b.clone()]));
                check(&doc(vec![b]), &doc(vec![]));
            }
        }
        // A format change still pending in text that is new, or gone.
        let mut pending = block(&middles[9]);
        let len = pending.text.len();
        pending.text.update_marks(0..len, |m| m.format_revision = Some(RunFormatRevision { metadata: RevisionMetadata { id: "3".into(), author: "Ann".into(), date: "2026-12-21T00:00:00Z".into() }, previous: Box::new(Marks { bold: true, ..Default::default() }) }));
        for (a, b) in [(vec![], vec![pending.clone()]), (vec![pending.clone()], vec![]), (vec![pending.clone()], vec![block(&middles[1])])] {
            let r = compare(&doc(a), &doc(b), "Bo", "").doc;
            assert!(crate::docx::import(&crate::docx::export(&r, &Default::default()).bytes, &Default::default()).is_ok());
        }
        // A changed field is one deletion and one insertion, its code with it.
        let r = compare(&doc(vec![block(&middles[1])]), &doc(vec![block(&middles[2])]), "Bo", "");
        assert_eq!((r.insertions, r.deletions), (1, 1));
        let bytes = crate::docx::export(&r.doc, &Default::default()).bytes;
        let xml = pureoffice_opc::Package::read(&bytes).unwrap().text("word/document.xml").unwrap();
        assert!(xml.contains("<w:delInstrText xml:space=\"preserve\"> MERGEFIELD 姓名 </w:delInstrText>") && xml.contains("<w:instrText xml:space=\"preserve\"> MERGEFIELD 称呼 </w:instrText>"), "{xml}");
    }

    /// 修订 on: a merge field deleted, and one typed into, still opens.
    #[test]
    fn merge_fields_edited_with_tracking_on_open_again() {
        use crate::editor::core::{Pos, Selection};
        let mut c = Core::new(doc(&["尊敬的您好"]));
        let id = c.doc.blocks[0].id;
        c.sel = Selection::caret(Pos::new(id, "尊敬的".len()));
        assert!(c.insert_field("MERGEFIELD 姓名", "«姓名»"));
        c.doc.tracking.enabled = true;
        let (from, to) = ("尊敬的".len(), "尊敬的«姓名»".len());
        let reopened = |c: &Core| crate::docx::import(&crate::docx::export(&c.doc, &Default::default()).bytes, &Default::default()).unwrap().doc;
        // Part of it, then all of it.
        for (a, b, left) in [(from + 2, from + 5, "尊敬的«名»您好"), (from, to, "尊敬的您好")] {
            c.sel = Selection { anchor: Pos::new(id, a), head: Pos::new(id, b) };
            c.delete_selection();
            let back = reopened(&c);
            assert_eq!((shown(&back, TrackKind::Del), shown(&back, TrackKind::Ins)), (left.into(), "尊敬的«姓名»您好".into()));
        }
        // Typed right after the field, the text is no part of it.
        c.sel = Selection::caret(Pos::new(id, to));
        c.insert_text("先生");
        let back = reopened(&c);
        let typed = back.blocks[0].text.spans().find(|(r, _)| &back.blocks[0].text.text[r.clone()] == "先生").unwrap().1;
        assert!(typed.field().is_none() && typed.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Ins));
    }

    /// 修订 on, the format of any text changed: it opens again with the change
    /// pending, and rejecting that gives back the old format and nothing less.
    #[test]
    fn format_changes_on_special_text_open_again_and_reject() {
        use crate::editor::core::{Pos, Selection};
        let kinds: [(&str, fn(&mut MarkExt)); 9] = [
            ("plain", |_| {}),
            ("spacing", |e| e.spacing = Some(2.)),
            ("narrow", |e| e.spacing = Some(-0.75)),
            ("combine", |e| e.combine = true),
            ("ruby", |e| { e.ruby = Some("pīnyīn".into()); e.ruby_id = Some(1); }),
            ("ring", |e| e.enclose = Some(Enclose::Square)),
            ("field", |e| { e.field = Some("MERGEFIELD 姓名".into()); e.field_id = Some(1); }),
            ("bookmark", |e| e.bookmark = Some("标记".into())),
            ("both", |e| { e.spacing = Some(1.); e.combine = true; e.ruby = Some("pīnyīn".into()); e.ruby_id = Some(1); }),
        ];
        for (name, set) in kinds {
            let mut b = Block::text("前字后");
            b.text.update_marks(3..6, |m| { m.italic = true; m.ext_mut(set); });
            let mut c = Core::new(Document { blocks: vec![b], ..Default::default() });
            let original = c.doc.blocks[0].text.clone();
            assert!(c.set_tracking(true, "Bo"));
            let select = |c: &mut Core| { let id = c.doc.blocks[0].id; c.sel = Selection { anchor: Pos::new(id, 3), head: Pos::new(id, 6) }; };
            select(&mut c);
            c.toggle_mark(|m| m.bold, |m, on| m.bold = on);
            let docx = |d: &Document| crate::docx::import(&crate::docx::export(d, &Default::default()).bytes, &Default::default()).unwrap_or_else(|e| panic!("{name}: {e:?}")).doc;
            let docxml = |d: &Document| crate::docxml::parse(&crate::docxml::serialize(d)).unwrap();
            for (way, back) in [("docx", docx(&docx(&c.doc))), ("docxml", docxml(&docxml(&c.doc))), ("as edited", c.doc.clone())] {
                assert!(back.blocks[0].text.spans().any(|(_, m)| m.bold && m.format_revision.is_some()), "{name} {way}");
                for accept in [true, false] {
                    let mut c = Core::new(back.clone());
                    assert_eq!(c.review_all(accept), 1, "{name} {way}");
                    let mut expected = original.clone();
                    if accept { expected.update_marks(3..6, |m| m.bold = true); }
                    assert_eq!(c.doc.blocks[0].text, expected, "{name} {way} {accept}");
                }
                // Changed back by hand, nothing is pending.
                let mut c = Core::new(back);
                c.set_tracking(true, "Bo");
                select(&mut c);
                c.toggle_mark(|m| m.bold, |m, on| m.bold = on);
                assert_eq!(c.doc.blocks[0].text, original, "{name} {way}");
            }
        }
    }

    #[test]
    fn cjk_characters_compare_one_by_one_and_identical_documents_have_no_changes() {
        let r = compare(&doc(&["今天天气很好"]), &doc(&["今天天气不好"]), "", "");
        let p = &r.doc.blocks[0].text;
        let words: Vec<_> = p.spans().filter_map(|(rg, m)| m.tracked.as_ref().map(|t| (t.kind, p.text[rg].to_string()))).collect();
        assert_eq!(words, [(TrackKind::Del, "很".into()), (TrackKind::Ins, "不".into())]);
        // A paragraph added at the end inserts the mark before it.
        let end = compare(&doc(&["甲"]), &doc(&["甲", "乙"]), "", "");
        assert_eq!(end.doc.blocks[0].paragraph_mark.as_ref().map(|t| t.kind), Some(TrackKind::Ins));
        let mut c = Core::new(end.doc.clone());
        c.review_all(false);
        assert_eq!(c.doc.blocks.iter().map(|b| b.text.text.as_str()).collect::<Vec<_>>(), ["甲"]);
        assert!(crate::docx::import(&crate::docx::export(&end.doc, &Default::default()).bytes, &Default::default()).is_ok());
        let same = compare(&doc(&["一", "二"]), &doc(&["一", "二"]), "", "");
        assert_eq!((same.insertions, same.deletions), (0, 0));
        assert_eq!(diff(&[1, 2, 3], &[1, 3, 4]), [Op::Same(0, 0), Op::Del(1), Op::Same(2, 1), Op::Ins(2)]);
    }
}
