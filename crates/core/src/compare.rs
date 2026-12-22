//! 比较文档: the revised document with the differences from the original
//! as tracked changes (w:ins / w:del runs, inserted / deleted paragraph
//! marks), reviewed with the usual 接受 / 拒绝. Top-level paragraphs are
//! matched first; a changed paragraph is compared word by word (a CJK
//! character is a word). Objects that differ (tables, pictures) come from
//! the revised document untracked and are counted in `Compared::objects`.

use crate::model::*;

pub struct Compared {
    pub doc: Document,
    pub insertions: usize,
    pub deletions: usize,
    /// Changed non-text blocks taken from the revised document as they are.
    pub objects: usize,
}

/// Above this many token pairs a paragraph is replaced whole.
const LCS_LIMIT: usize = 4_000_000;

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

/// How a block reads for matching: its kind and text.
fn key(b: &Block) -> String {
    let kind = match &b.kind { BlockKind::Text => "p".to_string(), BlockKind::Heading { level, .. } => format!("h{level}"), k => format!("{:?}", std::mem::discriminant(k)) };
    if texty(b) { return format!("{kind}\u{1}{}", b.text.text); }
    // Objects compare whole, ids aside.
    fn unid(b: &mut Block) {
        b.id = BlockId(0);
        b.children.iter_mut().for_each(unid);
        if let BlockKind::Table(t) = &mut b.kind { t.rows.iter_mut().flatten().flat_map(|c| c.blocks.iter_mut()).for_each(unid); }
    }
    let mut b = b.clone();
    unid(&mut b);
    each_text_mut(std::slice::from_mut(&mut b), &mut |t| for r in &mut t.runs { if r.marks.field().is_some() { r.marks.ext_mut(|e| e.field_id = None); } });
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

fn tracked_text(t: &RichText, mark: &Tracked) -> RichText {
    let mut t = t.clone();
    t.update_marks(0..t.len(), |m| m.tracked = Some(mark.clone()));
    t
}

/// A whole paragraph inserted / deleted.
fn whole(b: &Block, kind: TrackKind, cx: &mut Ctx) -> Block {
    let mut b = b.fresh_ids();
    if !texty(&b) { cx.objects += 1; return b; }
    let mark = cx.mark(kind);
    b.text = tracked_text(&b.text, &mark);
    b.paragraph_mark = Some(mark);
    b
}

/// One paragraph changed: the revised paragraph with the original's
/// removed words as deletions and its new words as insertions.
fn changed(a: &Block, b: &Block, cx: &mut Ctx) -> Block {
    let (ta, tb) = (tokens(&a.text.text), tokens(&b.text.text));
    let sa: Vec<&str> = ta.iter().map(|r| &a.text.text[r.clone()]).collect();
    let sb: Vec<&str> = tb.iter().map(|r| &b.text.text[r.clone()]).collect();
    let mut out = RichText::default();
    let mut current: Option<(TrackKind, Tracked)> = None;
    for op in diff(&sa, &sb) {
        let (piece, kind) = match op { Op::Same(_, j) => (b.text.slice(tb[j].clone()), None), Op::Del(i) => (a.text.slice(ta[i].clone()), Some(TrackKind::Del)), Op::Ins(j) => (b.text.slice(tb[j].clone()), Some(TrackKind::Ins)) };
        match kind {
            None => { current = None; out.append(&piece); }
            Some(k) => {
                if current.as_ref().is_none_or(|(c, _)| *c != k) { current = Some((k, cx.mark(k))); }
                let mark = current.as_ref().map(|(_, m)| m.clone()).unwrap_or_else(|| cx.mark(k));
                out.append(&tracked_text(&piece, &mark));
            }
        }
    }
    let mut nb = b.fresh_ids();
    nb.text = out;
    nb
}

/// How alike two paragraphs are (0..1, shared tokens), to pair a deleted
/// paragraph with an inserted one as a change.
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
/// stays only between two plain paragraphs formatted alike, the next one
/// unmarked (what DOCX import accepts). A paragraph added or removed at the
/// end moves it to the paragraph before ("X¶Z" against "X"); otherwise the
/// mark is dropped and accepting / rejecting leaves an empty paragraph.
fn place_marks(blocks: &mut [Block]) {
    let plain = |b: &Block| matches!(b.kind, BlockKind::Text) && b.children.is_empty() && b.ext.is_none() && b.paragraph_format_revision.is_none();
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
    let original = &distinct_comments(original, revised);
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
                (Some(&i), _) if di * inss.len().max(1) <= ii * dels.len().max(1) || ii >= inss.len() => { let b = whole(&original.blocks[i], TrackKind::Del, &mut cx); if texty(&b) { blocks.push(b); } di += 1; }
                (_, Some(&j)) => { blocks.push(whole(&revised.blocks[j], TrackKind::Ins, &mut cx)); ii += 1; }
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
/// different comment renamed, anchors included, so both can be kept.
fn distinct_comments(original: &Document, revised: &Document) -> Document {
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
