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
    let arg = match rest.strip_prefix('"') { Some(q) => unquote(q).0, None => rest.split_whitespace().next().unwrap_or_default().to_string() };
    (kind.to_uppercase(), arg)
}

/// The text up to the closing quote and what follows it; `\"` and `\\` are
/// the characters themselves.
fn unquote(q: &str) -> (String, &str) {
    let mut out = String::new();
    let mut it = q.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => break,
            '\\' if it.as_str().starts_with(['"', '\\']) => out.extend(it.next()),
            c => out.push(c),
        }
    }
    (out, it.as_str())
}

/// Which number a `SEQ` field takes.
#[derive(Debug, PartialEq)]
enum SeqStep {
    /// The next one (`\n`, or nothing said), from 1 again after a heading of
    /// this level or above (`\s 1`).
    Next(Option<u8>),
    /// The last one again (`\c`).
    Repeat,
    /// This one (`\r 10`).
    Reset(i64),
    /// That of the field in this bookmark.
    At(String),
}

/// A `SEQ` code: `SEQ label [bookmark] [switches]`.
#[derive(Debug)]
struct Seq {
    /// Lowercase: `Figure` and `figure` count together.
    label: String,
    /// `None`: something here isn't understood, and the field keeps its result.
    step: Option<SeqStep>,
    hidden: bool,
    /// `\* ROMAN` and the like.
    format: Option<String>,
    /// `\# 00`.
    picture: Option<String>,
}

impl Seq {
    fn read(code: &str) -> Seq {
        /// The next argument, up to a space or a switch.
        fn word(s: &mut &str) -> Option<String> {
            let t = s.trim_start();
            if let Some(q) = t.strip_prefix('"') { let (w, rest) = unquote(q); *s = rest; return Some(w); }
            let (w, rest) = t.split_at(t.find(|c: char| c.is_whitespace() || c == '\\').unwrap_or(t.len()));
            *s = rest;
            (!w.is_empty()).then(|| w.to_string())
        }
        let mut s = code.trim();
        word(&mut s);
        let label = word(&mut s).unwrap_or_default().to_lowercase();
        let (mut known, mut steps, mut within) = (!label.is_empty(), vec![], None);
        let (mut hidden, mut format, mut picture) = (false, None, None);
        loop {
            s = s.trim_start();
            let Some(rest) = s.strip_prefix('\\') else {
                match word(&mut s) { Some(name) => steps.push(SeqStep::At(name)), None => break }
                continue;
            };
            let mut it = rest.chars();
            let switch = it.next().map(|c| c.to_ascii_lowercase());
            s = it.as_str();
            match switch {
                Some('n') => steps.push(SeqStep::Next(None)),
                Some('c') => steps.push(SeqStep::Repeat),
                Some('h') => hidden = true,
                // On its own it starts over: the next number is 1.
                Some('r') => match word(&mut s).map_or(Ok(0), |n| n.parse()) { Ok(n) => steps.push(SeqStep::Reset(n)), Err(_) => known = false },
                Some('s') => match word(&mut s).and_then(|n| n.parse().ok()) { Some(n @ 1..=9) if within.is_none() => within = Some(n), _ => known = false },
                Some('*') => match word(&mut s) {
                    // How the result looks, not which number format it has.
                    Some(f) if f.eq_ignore_ascii_case("MERGEFORMAT") || f.eq_ignore_ascii_case("CHARFORMAT") => {}
                    Some(f) if format.is_none() => format = Some(f),
                    _ => known = false,
                },
                Some('#') => match word(&mut s) { Some(p) if picture.is_none() => picture = Some(p), _ => known = false },
                _ => known = false,
            }
        }
        // One way to count: `\c \r 3` says two things.
        let step = match (steps.pop(), within) {
            _ if !steps.is_empty() => None,
            (None | Some(SeqStep::Next(_)), w) => Some(SeqStep::Next(w)),
            (step, None) => step,
            _ => None,
        };
        Seq { label, step: step.filter(|_| known), hidden, format, picture }
    }

    /// What it shows for `n`; `None` for a format that isn't known.
    fn show(&self, n: i64) -> Option<String> {
        let small = |max: i64| (1..=max).contains(&n).then_some(n as u32);
        let upper = |f: &str| f.starts_with(char::is_uppercase);
        match (self.format.as_deref(), self.picture.as_deref()) {
            // Hidden, unless a number format asks to see it.
            (None, None) if self.hidden => Some(String::new()),
            (None, None) => Some(n.to_string()),
            (Some(f), None) => match f.to_uppercase().as_str() {
                "ARABIC" => Some(n.to_string()),
                "ROMAN" => small(9999).map(|n| crate::docx::import::to_roman(n, upper(f))),
                // … Y Z AA BB CC …
                "ALPHABETIC" => small(26 * 30).map(|n| char::from(if upper(f) { b'A' } else { b'a' } + ((n - 1) % 26) as u8).to_string().repeat((n as usize - 1) / 26 + 1)),
                "CHINESENUM3" => small(9999).map(crate::docx::import::chinese),
                _ => None,
            },
            (f, Some(p)) => (n >= 0 && f.is_none_or(|f| f.eq_ignore_ascii_case("ARABIC")) && (1..=20).contains(&p.len()) && p.bytes().all(|b| b == b'0')).then(|| format!("{n:0>w$}", w = p.len())),
        }
    }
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

/// `names` without those in `taken`.
pub(super) fn without_bookmarks(names: &str, taken: &rustc_hash::FxHashSet<String>) -> Option<String> {
    let v: Vec<&str> = names.split(' ').filter(|n| !n.is_empty() && !taken.contains(*n)).collect();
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
/// (And for the text a comparison brings back.)
pub(crate) fn number_pasted(blocks: &mut [Block], doc: &Document) { renumber(blocks, (next_id(doc, Marks::field), next_id(doc, Marks::ruby))); }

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
        // A label with a quote or a backslash would read as something else.
        let arg = if label.contains(['"', '\\']) { quote_arg(label) } else { label.to_string() };
        m.ext_mut(|e| { e.field = Some(format!("SEQ {arg} \\* ARABIC")); e.field_id = Some(fid); });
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

    /// What each of `fields` (all of them) shows as a `SEQ`, counted per label
    /// in document order the way its switches say. `None` for other fields, and
    /// for one with a switch or format that isn't known: it keeps its result,
    /// and what follows counts on from there.
    fn seq_results(&self, fields: &[(BlockId, Range<usize>, String)]) -> Vec<Option<String>> {
        let mut out = vec![None; fields.len()];
        // A label's last number, and the highest heading level since it.
        let mut last: std::collections::HashMap<String, (i64, u8)> = Default::default();
        let mut numbers: Vec<Option<(String, i64)>> = vec![None; fields.len()];
        let mut at_bookmark = vec![];
        let mut next = 0;
        self.doc.for_each_block(|b| {
            if let BlockKind::Heading { level, .. } = b.kind { for (_, since) in last.values_mut() { *since = level.min(*since); } }
            while let Some((_, r, code)) = fields.get(next).filter(|f| f.0 == b.id) {
                let i = next;
                next += 1;
                if field_parts(code).0 != "SEQ" { continue; }
                let seq = Seq::read(code);
                let before = last.get(&seq.label).copied();
                let (n, since) = before.unwrap_or((0, u8::MAX));
                let n = match &seq.step {
                    Some(SeqStep::Next(Some(level))) if since <= *level => 1,
                    Some(SeqStep::Next(_)) => n.saturating_add(1),
                    Some(SeqStep::Reset(n)) => *n,
                    Some(SeqStep::Repeat) => {
                        if before.is_some() { out[i] = seq.show(n); numbers[i] = Some((seq.label, n)); }
                        continue;
                    }
                    Some(SeqStep::At(_)) => { at_bookmark.push((i, seq)); continue; }
                    None => { last.insert(seq.label, (b.text.text.get(r.clone()).and_then(|t| t.trim().parse().ok()).unwrap_or(n.saturating_add(1)), u8::MAX)); continue; }
                };
                out[i] = seq.show(n);
                last.insert(seq.label.clone(), (n, u8::MAX));
                numbers[i] = Some((seq.label, n));
            }
        });
        for (i, seq) in at_bookmark {
            let Some(SeqStep::At(name)) = &seq.step else { continue };
            let Some((id, r)) = self.bookmark(name) else { continue };
            let n = fields.iter().zip(&numbers).find_map(|(f, n)| n.as_ref().filter(|n| f.0 == id && f.1.start < r.end && r.start < f.1.end && n.0 == seq.label));
            out[i] = n.and_then(|n| seq.show(n.1));
        }
        out
    }

    /// 更新域: `SEQ` fields renumber in document order per label (as their
    /// switches say, see `seq_results`), `REF` shows its bookmark's text,
    /// everything else what `eval` answers (one undo step); returns how many
    /// changed.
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
        let fields = self.fields();
        let seq = if refs { vec![None; fields.len()] } else { self.seq_results(&fields) };
        let plans: Vec<(BlockId, Range<usize>, String)> = fields.into_iter().zip(seq).filter_map(|((id, r, code), seq)| {
            let (kind, arg) = field_parts(&code);
            if matches!(kind.as_str(), "REF" | "PAGEREF") != refs { return None; }
            let new = match kind.as_str() {
                "SEQ" => seq,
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
        let Selection { mut anchor, mut head } = self.sel;
        for (id, r, new) in plans.into_iter().rev() {
            let Some(t) = self.text_mut(id) else { continue };
            let mut m = t.marks_at(r.start + t.text[r.start..].chars().next().map_or(0, char::len_utf8));
            m.inline = None;
            let mut rt = RichText::default();
            rt.push(&new, m);
            t.replace(r.clone(), &rt);
            // The caret stays beside the text it was beside: what follows the
            // field moves with it, inside the result the end is the limit.
            for p in [&mut anchor, &mut head] {
                if p.block != id || p.offset <= r.start { continue; }
                p.offset = if p.offset >= r.end { p.offset - r.len() + new.len() } else { r.start + new.floor_char_boundary(p.offset - r.start) };
            }
        }
        self.sel = Selection { anchor, head };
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

    /// The caret and a selection keep their place in the text while the
    /// results before them get longer and shorter.
    #[test]
    fn the_selection_moves_with_results_that_change_length() {
        let mut c = core(&["", "别段"]);
        let (a, b) = (c.doc.blocks[0].id, c.doc.blocks[1].id);
        c.sel = Selection::caret(Pos::new(a, 0));
        c.insert_text("Dear ");
        assert!(c.insert_field("MERGEFIELD name", "Ann"));
        assert!(c.insert_field("MERGEFIELD title", "博士"));
        c.insert_text(", welcome");
        let fill = |c: &mut Core, name: &str, title: &str| { c.update_fields(|_, code| Some(if code.contains("name") { name } else { title }.to_string())); };
        let around = |c: &Core| { let t = &c.text_of(a).unwrap().text; let (x, y) = (c.sel.anchor.offset, c.sel.head.offset); (t[..x.min(y)].to_string(), t[x.min(y)..x.max(y)].to_string(), x <= y) };
        // Right after both, right between them, and right before.
        for (at, long, short) in [("Dear Ann博士".len(), "Dear Alexander教授先生", "Dear Al师"), ("Dear Ann".len(), "Dear Alexander", "Dear Al"), ("Dear ".len(), "Dear ", "Dear ")] {
            fill(&mut c, "Ann", "博士");
            c.sel = Selection::caret(Pos::new(a, at));
            fill(&mut c, "Alexander", "教授先生");
            assert_eq!(around(&c).0, long);
            fill(&mut c, "Al", "师");
            assert_eq!(around(&c).0, short);
        }
        // A selection, either way round: the text after, and a whole result.
        fill(&mut c, "Ann", "博士");
        let end = c.text_of(a).unwrap().text.len();
        c.sel = Selection { anchor: Pos::new(a, end), head: Pos::new(a, end - "welcome".len()) };
        fill(&mut c, "Alexander", "教授先生");
        assert_eq!(around(&c), ("Dear Alexander教授先生, ".into(), "welcome".into(), false));
        c.sel = Selection { anchor: Pos::new(a, 5), head: Pos::new(a, "Dear Alexander".len()) };
        fill(&mut c, "Bo", "");
        assert_eq!(around(&c), ("Dear ".into(), "Bo".into(), true));
        // Inside a result: within the new one, never inside a character.
        fill(&mut c, "Ann", "abcd");
        c.sel = Selection::caret(Pos::new(a, "Dear Annabcd".len() - 2));
        fill(&mut c, "Ann", "博士");
        assert_eq!(around(&c).0, "Dear Ann");
        // Typing goes on where it was; another paragraph's caret doesn't move; undo.
        c.sel = Selection::caret(Pos::new(a, "Dear Ann博士".len()));
        fill(&mut c, "Alexander", "教授");
        c.insert_text("!");
        assert_eq!(c.text_of(a).unwrap().text, "Dear Alexander教授!, welcome");
        c.sel = Selection::caret(Pos::new(b, 3));
        fill(&mut c, "Al", "师");
        assert_eq!(c.sel, Selection::caret(Pos::new(b, 3)));
        assert!(c.undo());
        assert_eq!(c.text_of(a).unwrap().text, "Dear Alexander教授!, welcome");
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

    /// What each field of a document shows after an update.
    fn updated(paras: &[(u8, &[(&str, &str)])]) -> Vec<String> {
        let blocks = paras.iter().map(|(level, fields)| {
            let mut t = RichText::plain("图 ");
            for (i, (code, result)) in fields.iter().enumerate() {
                let mut m = Marks::default();
                m.ext_mut(|e| { e.field = Some(code.to_string()); e.field_id = Some(i as u32 + 1); if code.contains("Pic2") && !code.contains(" Pic2") { e.bookmark = Some("Pic2".into()); } });
                t.push(result, m);
            }
            Block::new(if *level > 0 { BlockKind::Heading { level: *level, seq_auto: false } } else { BlockKind::Text }, t)
        }).collect();
        let mut c = Core::new(Document { blocks, ..Default::default() });
        c.update_fields(|_, _| None);
        let shown = |c: &Core| c.fields().into_iter().map(|(id, r, _)| c.text_of(id).unwrap().text[r].to_string()).collect::<Vec<_>>();
        let out = shown(&c);
        assert_eq!(c.update_fields(|_, _| None), 0, "{out:?} is up to date");
        out
    }

    #[test]
    fn seq_switches_restart_repeat_hide_and_format() {
        let one = |codes: &[(&str, &str)]| updated(&[(0, codes)]);
        // Restarts, however it is spaced; the label's case doesn't matter.
        assert_eq!(one(&[("SEQ Figure \\r 10", "10"), ("SEQ figure \\* ARABIC", "11"), ("SEQ Figure\\r3", "?"), ("seq Figure \\n", "?"), ("SEQ 表", "?")]), ["10", "11", "3", "4", "1"]);
        // Repeats, but nothing before the first; hidden ones count and stay blank unless they have a format.
        assert_eq!(one(&[("SEQ a \\c", "7"), ("SEQ a", "?"), ("SEQ a \\c", "?"), ("SEQ a \\h \\* MERGEFORMAT", " "), ("SEQ a \\h \\* Arabic", "?"), ("SEQ a", "?")]), ["7", "1", "1", " ", "3", "4"]);
        // Formula numbers as MathType writes them.
        assert_eq!(one(&[("SEQ MTEqn \\r \\h \\* MERGEFORMAT", " "), ("SEQ MTSec \\r 2 \\h \\* MERGEFORMAT", " "), ("SEQ MTEqn \\h \\* MERGEFORMAT", " "), ("SEQ MTSec \\c \\* Arabic \\* MERGEFORMAT", "?"), ("SEQ MTEqn \\c \\* Arabic \\* MERGEFORMAT", "?")]), [" ", " ", " ", "2", "1"]);
        // Number formats.
        assert_eq!(one(&[("SEQ a \\r 9 \\* ROMAN", "?"), ("SEQ a \\c \\* roman", "?"), ("SEQ a \\r 28 \\* ALPHABETIC", "?"), ("SEQ a \\r 3 \\* alphabetic", "?"), ("SEQ a \\r 21 \\* CHINESENUM3", "?"), ("SEQ a \\r 7 \\# \"00\"", "?")]), ["IX", "ix", "BB", "c", "二十一", "07"]);
        // The number of the field in a bookmark, before or after it, takes none itself.
        assert_eq!(one(&[("SEQ a Pic2", "?"), ("SEQ a", "?"), ("SEQ \"a\" \\* Pic2", "x"), ("SEQ a \\n \\* MERGEFORMAT", "?")]), ["?", "1", "x", "3"]);
    }

    #[test]
    fn seq_restarts_after_headings() {
        let fig: &[(&str, &str)] = &[("SEQ 图 \\* ARABIC \\s 2", "?"), ("SEQ 总", "?")];
        assert_eq!(updated(&[(1, &[]), (0, fig), (0, fig), (2, &[]), (0, fig), (3, &[]), (0, fig), (1, &[]), (0, &[("SEQ 图 \\c", "?")]), (0, fig)]),
            ["1", "1", "2", "2", "1", "3", "2", "4", "2", "1", "5"]);
    }

    /// What isn't understood keeps its result, and the next one counts on.
    #[test]
    fn seq_fields_not_understood_keep_their_results() {
        for (code, result, next) in [
            ("SEQ a \\x", "8", "9"), ("SEQ a \\r Start", "12", "13"), ("SEQ a \\c \\r 3", "5", "6"), ("SEQ a \\s", "4", "5"), ("SEQ a \\r 3 \\s 1", "3", "4"),
            ("SEQ a \\* Ordinal", "9th", "2"), ("SEQ a \\r 0 \\* ROMAN", "零", "1"), ("SEQ a \\# \"0.0\"", "1.0", "2"), ("SEQ a one two", "A-1", "2"), ("SEQ a \\r 4000000000 \\* roman", "x", "4000000001"),
        ] { assert_eq!(updated(&[(0, &[(code, result), ("SEQ a", "?")])]), [result, next], "{code}"); }
        assert_eq!(updated(&[(0, &[("SEQ", "5"), ("SEQ a missing", "6"), ("SEQ a", "?")])]), ["5", "6", "1"]);
    }

    #[test]
    fn a_field_that_refers_to_a_numbered_bookmark_follows_it() {
        let mut c = core(&["甲", "见图"]);
        let ids: Vec<BlockId> = c.doc.blocks.iter().map(|b| b.id).collect();
        let cap = c.insert_caption(ids[1], false, "图", "").unwrap();
        c.sel = Selection { anchor: Pos::new(cap, "图 ".len()), head: Pos::new(cap, "图 1".len()) };
        assert!(c.add_bookmark("Pic2"));
        c.sel = Selection::caret(Pos::new(ids[1], "见图".len()));
        assert!(c.insert_field("SEQ 图 Pic2", "?"));
        c.insert_caption(ids[0], true, "图", "").unwrap();
        assert_eq!((c.text_of(ids[1]).unwrap().text.as_str(), c.text_of(cap).unwrap().text.as_str()), ("见图2", "图 2"));
    }

    /// Numbers Word gave captions stay when another one is inserted, and a new
    /// one of the same label counts on from them.
    #[test]
    fn imported_caption_numbers_survive_an_unrelated_caption() {
        let field = |code: &str, n: &str| format!("<w:p><w:pPr><w:pStyle w:val=\"Caption\"/></w:pPr><w:r><w:t xml:space=\"preserve\">Figure </w:t></w:r><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> {code} </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>{n}</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>");
        let xml = format!("<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{}{}<w:p><w:r><w:t>正文</w:t></w:r></w:p></w:body></w:document>", field("SEQ Figure \\r 10", "10"), field("SEQ Figure", "11"));
        let doc = crate::docx::import(&crate::docx::tests::mk_docx(&[("word/document.xml", &xml)]), &Default::default()).unwrap().doc;
        let mut c = Core::new(doc);
        let texts = |c: &Core| c.doc.blocks.iter().map(|b| b.text.text.clone()).collect::<Vec<_>>();
        let (first, last) = (c.doc.blocks[0].id, c.doc.blocks[2].id);
        let name = c.ref_bookmark(first, 0.."Figure 10".len()).unwrap();
        c.sel = Selection::caret(Pos::new(last, 0));
        assert!(c.insert_field(&format!("REF {name} \\h"), "Figure 10"));
        c.insert_caption(last, true, "表", "").unwrap();
        assert_eq!(texts(&c), ["Figure 10", "Figure 11", "表 1", "Figure 10正文"]);
        c.insert_caption(last, false, "Figure", "").unwrap();
        assert_eq!(texts(&c)[4], "Figure 12");
        // Saved and read back, the switches are still there.
        let bytes = crate::docx::export(&c.doc, &Default::default()).bytes;
        let mut back = Core::new(crate::docx::import(&bytes, &Default::default()).unwrap().doc);
        assert!(back.fields().iter().any(|f| f.2 == "SEQ Figure \\r 10"));
        back.update_fields(|_, _| None);
        assert_eq!(texts(&back), texts(&c));
    }

    #[test]
    fn labels_with_quotes_and_backslashes_still_number() {
        let mut c = core(&["甲"]);
        let a = c.doc.blocks[0].id;
        for label in ["A\\r", "\"引\""] {
            let one = c.insert_caption(a, false, label, "").unwrap();
            c.insert_caption(a, true, label, "").unwrap();
            assert_eq!(c.text_of(one).unwrap().text, format!("{label} 2"));
        }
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
