//! 文字编辑: a text body as one flat string for in-place rich editing. The
//! paragraphs are joined by '\n' and a line break (`a:br`, a run whose text is
//! "\n") is U+000B, as PowerPoint's own clipboard writes it. Offsets are UTF-8
//! byte offsets into that string; every edit keeps each run's formatting.

use crate::{Hint, Inherited, Para, Rgb, Run, TextBody};
use std::ops::Range;

/// 换行 (Shift+Enter) inside a paragraph.
pub const BREAK: char = '\u{b}';

fn run_text(r: &Run) -> &str { if r.text == "\n" { "\u{b}" } else { &r.text } }

/// A paragraph's text with its line breaks as [`BREAK`].
pub fn para_text(p: &Para) -> String { p.runs.iter().map(run_text).collect() }

pub fn flat(t: &TextBody) -> String { t.paras.iter().map(para_text).collect::<Vec<_>>().join("\n") }

/// The flat offset each paragraph starts at.
pub fn starts(t: &TextBody) -> Vec<usize> {
    let mut out = Vec::with_capacity(t.paras.len());let mut at = 0;
    for p in &t.paras { out.push(at); at += para_text(p).len() + 1; }
    out
}

/// (paragraph, offset in its text) of flat offset `off`, clamped to the end.
pub fn locate(t: &TextBody, off: usize) -> (usize, usize) {
    let mut at = 0;
    for (i, p) in t.paras.iter().enumerate() { let n = para_text(p).len(); if off <= at + n { return (i, off - at); } at += n + 1; }
    (t.paras.len().saturating_sub(1), t.paras.last().map(|p| para_text(p).len()).unwrap_or(0))
}

/// The paragraphs `range` touches (the caret's own for an empty range).
pub fn paras_in(t: &TextBody, range: Range<usize>) -> Range<usize> {
    let a = locate(t, range.start).0;let b = locate(t, range.end.max(range.start)).0;
    a..(b + 1).min(t.paras.len()).max(a)
}

/// A body always has a paragraph to put the caret in.
pub fn ensure_para(t: &mut TextBody) {
    if t.paras.is_empty() { t.paras.push(Para { def_size: 18., ..Default::default() }); }
    if t.scale == 0. { t.scale = 1.; }
}

/// Same formatting (text aside): such neighbours merge into one run.
pub fn same_format(a: &Run, b: &Run) -> bool {
    a.field.is_none() && b.field.is_none() && a.text != "\n" && b.text != "\n" && Run { text: String::new(), ..a.clone() } == Run { text: String::new(), ..b.clone() }
}

/// Merges neighbours of the same formatting and drops empty runs.
pub fn normalize(p: &mut Para) {
    p.runs.retain(|r| !r.text.is_empty());
    let mut out: Vec<Run> = Vec::with_capacity(p.runs.len());
    for r in p.runs.drain(..) {
        if let Some(last) = out.last_mut() && same_format(last, &r) { last.text.push_str(&r.text); continue; }
        out.push(r);
    }
    p.runs = out;
}

/// Splits `p`'s runs so one starts at `at` (a char boundary of its text) and
/// returns its index. A field cut in two becomes plain text.
fn split(p: &mut Para, at: usize) -> usize {
    let mut pos = 0;
    for i in 0..p.runs.len() {
        let n = run_text(&p.runs[i]).len();
        if at == pos { return i; }
        if at < pos + n && p.runs[i].text != "\n" {
            let mut tail = p.runs[i].clone();
            tail.text = p.runs[i].text[at - pos..].to_string();
            p.runs[i].text.truncate(at - pos);
            if tail.field.is_some() { tail.field = None; p.runs[i].field = None; }
            p.runs.insert(i + 1, tail);
            return i + 1;
        }
        pos += n;
    }
    p.runs.len()
}

/// Replaces `range` of the flat text with `text` in `style` (its text and
/// field ignored). '\n' starts a paragraph that keeps the first one's
/// paragraph formatting, [`BREAK`] a line break. Returns the caret after it.
pub fn replace(t: &mut TextBody, range: Range<usize>, text: &str, style: &Run) -> usize { put(t, range, text, &Run { field: None, ..style.clone() }) }

/// [`replace`], the text being the field of `style` when it has one.
fn put(t: &mut TextBody, range: Range<usize>, text: &str, style: &Run) -> usize {
    ensure_para(t);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let (pa, oa) = locate(t, range.start);let (pb, ob) = locate(t, range.end.max(range.start));
    let mut right = t.paras[pb].clone();let at = split(&mut right, ob);right.runs.drain(..at);
    let mut cur = t.paras[pa].clone();let at = split(&mut cur, oa);cur.runs.truncate(at);
    let template = Run { text: String::new(), field: style.field.clone().filter(|_| !text.contains(['\n', BREAK])), ..style.clone() };
    let proto = Para { runs: vec![], ..t.paras[pa].clone() };
    let mut out = vec![];
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 { out.push(std::mem::replace(&mut cur, proto.clone())); }
        for (j, seg) in line.split(BREAK).enumerate() {
            if j > 0 { cur.runs.push(Run { text: "\n".into(), ..Default::default() }); }
            if !seg.is_empty() { cur.runs.push(Run { text: seg.into(), ..template.clone() }); }
        }
    }
    cur.runs.extend(right.runs);
    out.push(cur);
    for p in &mut out { normalize(p); }
    t.paras.splice(pa..=pb, out);
    range.start + text.len()
}

/// Pastes the copied paragraphs of `from` over `range`; returns the caret
/// after them. Copying several carries their paragraph formatting to every
/// paragraph made of pasted text alone; one that joins text already there
/// keeps its own. The size, typeface and colour the copy inherited are
/// written out where this body would give others (the text colours of two
/// themes count as the same). A field copied whole stays one.
pub fn paste(t: &mut TextBody, range: Range<usize>, from: &TextBody) -> usize {
    let mut at = replace(t, range, "", &Run::default());
    let (first, o) = locate(t, at);
    let (before, after) = (o > 0, o < para_text(&t.paras[first]).len());
    let last = from.paras.len().saturating_sub(1);
    for (i, p) in from.paras.iter().enumerate() {
        if i > 0 { let style = style_at(t, at); at = replace(t, at..at, "\n", &style); }
        let own = last > 0 && (i > 0 || !before) && (i < last || !after);
        let q = &mut t.paras[first + i];
        if own { *q = Para { runs: std::mem::take(&mut q.runs), def_size: q.def_size, inherited: q.inherited.take(), ..p.clone() }; }
        let size = (p.def_size > 0. && (p.def_size - q.def_size).abs() >= 0.005).then_some(p.def_size);
        let given = q.inherited.clone().unwrap_or_default();
        let font = (!from.font.0.is_empty() && (given.font.is_some() || from.font.0 != t.font.0)).then(|| from.font.0.clone());
        let own = from.own_color.0 || t.own_color.0 || given.color.is_some();
        let color = if own && from.color != given.color.unwrap_or(t.color) { Some(from.color) } else { given.color };
        for r in &p.runs {
            if r.text == "\n" { at = replace(t, at..at, "\u{b}", r); continue; }
            let mut r = r.clone();
            r.size = r.size.or(size);
            r.font = r.font.or_else(|| font.clone());
            // An inherited colour the new place doesn't give: its own now.
            if r.color.is_none() && r.link.is_none() { r.color = color; }
            if r.color != given.color && r.scheme.0.as_ref().is_some_and(|s| s.1.is_empty()) { r.scheme = Hint(None); }
            let text = r.text.clone();
            at = put(t, at..at, &text, &r);
        }
    }
    at
}

/// Applies `f` (run, its paragraph's default size) to the formatting of
/// `range`, splitting runs at its ends.
pub fn format(t: &mut TextBody, range: Range<usize>, f: &dyn Fn(&mut Run, f32)) { format_in(t, range, &|r, d, _| f(r, d)); }

fn format_in(t: &mut TextBody, range: Range<usize>, f: &dyn Fn(&mut Run, f32, &Inherited)) {
    if range.start >= range.end || t.paras.is_empty() { return; }
    let (pa, oa) = locate(t, range.start);let (pb, ob) = locate(t, range.end);
    for pi in pa..=pb {
        let p = &mut t.paras[pi];
        let a = if pi == pa { oa } else { 0 };let b = if pi == pb { ob } else { para_text(p).len() };
        if a >= b { continue; }
        let i = split(p, a);let j = split(p, b);
        let d = p.def_size;
        let given = p.inherited.clone().filter(|i| i.level == p.level).unwrap_or_default();
        for r in &mut p.runs[i..j] { if r.text != "\n" { f(r, d, &given); } }
        normalize(p);
    }
}

/// 格式刷: a run's format and the size, typeface and colour it shows where it
/// sets none itself.
#[derive(Clone, Debug)]
pub struct RunLook { run: Run, size: f32, font: String, color: Rgb }

/// How `run`, in paragraph `p` of `t`, looks.
pub fn look(t: &TextBody, p: &Para, run: &Run) -> RunLook {
    RunLook { run: Run { text: String::new(), link: None, field: None, ..run.clone() }, size: p.def_size, font: t.font.0.clone(), color: t.color }
}

/// How the first text of `range` looks.
pub fn look_in(t: &TextBody, range: Range<usize>) -> Option<RunLook> {
    starts(t).into_iter().zip(&t.paras).find_map(|(at, p)| {
        let part = at.max(range.start)..(at + para_text(p).len()).min(range.end);
        runs_in(t, part).first().map(|r| look(t, p, r))
    })
}

/// Gives the text of `range` that look; its words, links and fields stay.
/// What the copied run inherited is written out where this body would show
/// something else.
pub fn paint(t: &mut TextBody, range: Range<usize>, look: &RunLook) {
    let (font, color) = (t.font.0.clone(), t.color);
    format_in(t, range, &|r, size, given| {
        *r = Run { text: std::mem::take(&mut r.text), link: r.link.take(), field: r.field.take(), ..look.run.clone() };
        if r.size.is_none() && look.size > 0. && (look.size - size).abs() >= 0.005 { r.size = Some(look.size); }
        if r.font.is_none() && !look.font.is_empty() && (given.font.is_some() || look.font != font) { r.font = Some(look.font.clone()); }
        if r.color.is_none() && (given.color.is_some() || look.color != color) { r.color = Some(look.color); }
        if r.color != given.color && r.scheme.0.as_ref().is_some_and(|s| s.1.is_empty()) { r.scheme = Hint(None); }
    });
}

/// The runs (or parts of runs) `range` covers, line breaks left out. Part of
/// a field is plain text.
pub fn runs_in(t: &TextBody, range: Range<usize>) -> Vec<Run> { covered(t, range, false) }

/// The runs `range` covers with its line breaks (`"\n"` runs): what copying
/// carries.
pub fn copied_runs(t: &TextBody, range: Range<usize>) -> Vec<Run> { covered(t, range, true) }

fn covered(t: &TextBody, range: Range<usize>, breaks: bool) -> Vec<Run> {
    let mut out = vec![];
    if range.start >= range.end { return out; }
    for (pi, start) in starts(t).into_iter().enumerate() {
        let mut pos = start;
        for r in &t.paras[pi].runs {
            let n = run_text(r).len();
            let (a, b) = (pos.max(range.start), (pos + n).min(range.end));
            if a < b && r.text == "\n" { if breaks { out.push(r.clone()); } }
            else if a < b { out.push(Run { text: r.text[a - pos..b - pos].to_string(), field: r.field.clone().filter(|_| b - a == n), ..r.clone() }); }
            pos += n;
        }
    }
    out
}

/// The formatting typing at `off` takes: the run before the caret, else the
/// one after it, else what an empty paragraph inherits or its neighbours'.
pub fn style_at(t: &TextBody, off: usize) -> Run {
    let (pi, o) = locate(t, off);
    let Some(p) = t.paras.get(pi) else { return Run::default() };
    let (mut pos, mut before, mut after) = (0, None, None);
    for r in &p.runs {
        let n = run_text(r).len();
        if r.text != "\n" {
            if pos < o && o <= pos + n { before = Some(r); }
            if after.is_none() && pos >= o { after = Some(r); }
        }
        pos += n;
    }
    let near = || t.paras[..pi].iter().rev().chain(t.paras[pi + 1..].iter()).find_map(|q| q.runs.iter().rev().find(|r| r.text != "\n"));
    let r = before.or(after).cloned().or_else(|| p.inherited.as_ref().map(|i| i.run())).or_else(|| near().cloned()).unwrap_or_default();
    Run { text: String::new(), field: None, ..r }
}

/// The previous / next grapheme-free char boundary helpers for callers without
/// a segmenter: the char boundary before / after `off` in `s`.
pub fn prev_char(s: &str, off: usize) -> usize { s[..off.min(s.len())].char_indices().next_back().map(|(i, _)| i).unwrap_or(0) }
pub fn next_char(s: &str, off: usize) -> usize { let off = off.min(s.len()); s[off..].chars().next().map(|c| off + c.len_utf8()).unwrap_or(s.len()) }

#[cfg(test)]
mod tests {
    use super::*;
    fn run(text: &str) -> Run { Run { text: text.into(), ..Default::default() } }
    fn body(paras: &[&[Run]]) -> TextBody { TextBody { scale: 1., paras: paras.iter().map(|rs| Para { runs: rs.to_vec(), def_size: 18., ..Default::default() }).collect(), ..Default::default() } }

    #[test]
    fn flat_text_joins_paragraphs_and_marks_breaks() {
        let t = body(&[&[run("ab"), Run { text: "\n".into(), ..Default::default() }, run("c")], &[run("d")]]);
        assert_eq!(flat(&t), "ab\u{b}c\nd");
        assert_eq!(starts(&t), vec![0, 5]);
        assert_eq!(locate(&t, 4), (0, 4));
        assert_eq!(locate(&t, 5), (1, 0));
        assert_eq!(locate(&t, 99), (1, 1));
    }

    #[test]
    fn formatting_part_of_a_paragraph_mixes_runs_and_merges_back() {
        let mut t = body(&[&[run("hello world")]]);
        format(&mut t, 6..11, &|r, _| r.bold = true);
        assert_eq!(t.paras[0].runs.iter().map(|r| (r.text.as_str(), r.bold)).collect::<Vec<_>>(), [("hello ", false), ("world", true)]);
        format(&mut t, 0..3, &|r, _| r.size = Some(30.));
        assert_eq!(t.paras[0].runs.len(), 3);
        format(&mut t, 0..3, &|r, _| r.size = None);
        format(&mut t, 6..11, &|r, _| r.bold = false);
        assert_eq!(t.paras[0].runs, vec![run("hello world")], "back to one run");
    }

    #[test]
    fn typing_keeps_neighbouring_formats_and_takes_the_caret_style() {
        let mut t = body(&[&[run("ab"), Run { text: "cd".into(), italic: true, ..Default::default() }]]);
        let style = style_at(&t, 3);
        assert!(style.italic && style.text.is_empty());
        let at = replace(&mut t, 3..3, "X", &style);
        assert_eq!(at, 4);
        assert_eq!(flat(&t), "abcXd");
        assert_eq!(t.paras[0].runs.len(), 2, "same format merges");
        assert!(!style_at(&t, 2).italic && !style_at(&t, 0).italic && style_at(&t, 5).italic);
        replace(&mut t, 2..2, "Z", &Run { bold: true, ..Default::default() });
        assert_eq!(t.paras[0].runs.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["ab", "Z", "cXd"]);
    }

    #[test]
    fn enter_splits_and_delete_joins_paragraphs() {
        let mut t = body(&[&[run("one"), Run { text: "two".into(), bold: true, ..Default::default() }]]);
        t.paras[0].align = crate::Align::Center;
        let style = style_at(&t, 4);
        let at = replace(&mut t, 4..4, "\n", &style);
        assert_eq!((flat(&t).as_str(), at), ("onet\nwo", 5));
        assert_eq!(t.paras.len(), 2);
        assert_eq!(t.paras[1].align, crate::Align::Center, "the new paragraph keeps the paragraph format");
        assert!(t.paras[1].runs[0].bold && t.paras[0].runs[1].bold);
        replace(&mut t, 4..5, "", &Run::default());
        assert_eq!(flat(&t), "onetwo");
        assert_eq!(t.paras[0].runs.iter().map(|r| (r.text.as_str(), r.bold)).collect::<Vec<_>>(), [("one", false), ("two", true)]);
        replace(&mut t, 2..2, "x\u{b}y", &Run::default());
        assert_eq!(flat(&t), "onx\u{b}yetwo");
        assert!(t.paras[0].runs.iter().any(|r| r.text == "\n"));
        let n = flat(&t).len();
        replace(&mut t, 0..n, "", &Run::default());
        assert_eq!((t.paras.len(), t.paras[0].runs.len()), (1, 0));
    }

    #[test]
    fn empty_paragraphs_type_in_their_inherited_or_neighbouring_style() {
        let mut t = body(&[&[Run { text: "big".into(), size: Some(40.), ..Default::default() }], &[]]);
        assert_eq!(style_at(&t, 4).size, Some(40.));
        t.paras[1].inherited = Some(crate::Inherited { bold: true, ..Default::default() });
        assert!(style_at(&t, 4).bold);
        assert_eq!(runs_in(&t, 1..4).len(), 1);
        assert_eq!(paras_in(&t, 1..4), 0..2);
        assert_eq!(paras_in(&t, 1..1), 0..1);
    }

    /// A left paragraph and a centred, numbered one at 24 pt, copied whole.
    fn copied() -> TextBody {
        let mut from = body(&[&[run("one")], &[run("two")]]);
        for p in &mut from.paras { p.def_size = 24.; }
        (from.paras[1].align, from.paras[1].bullet, from.paras[1].numbered, from.paras[1].level) = (crate::Align::Center, true, true, 1);
        from
    }

    #[test]
    fn pasted_paragraphs_keep_their_formatting_and_inherited_size() {
        let mut t = body(&[&[]]);t.paras[0].align = crate::Align::Right;
        assert_eq!(paste(&mut t, 0..0, &copied()), 7);
        let look = |t: &TextBody| t.paras.iter().map(|p| (p.text(), p.align, p.numbered, p.level, p.runs.first().and_then(|r| r.size))).collect::<Vec<_>>();
        assert_eq!(look(&t), [("one".into(), crate::Align::Left, false, 0, Some(24.)), ("two".into(), crate::Align::Center, true, 1, Some(24.))]);
        assert!(t.paras.iter().all(|p| p.def_size == 18.), "typing on elsewhere keeps this box's own size");
        // Between existing words the ends join the paragraph that was there.
        let mut t = body(&[&[run("ab")]]);t.paras[0].align = crate::Align::Right;t.paras[0].def_size = 24.;
        assert_eq!(paste(&mut t, 1..1, &copied()), 8);
        assert_eq!(look(&t), [("aone".into(), crate::Align::Right, false, 0, None), ("twob".into(), crate::Align::Right, false, 0, None)]);
        // Part of one paragraph is only text.
        let mut t = body(&[&[]]);let mut from = copied();from.paras.remove(0);
        paste(&mut t, 0..0, &from);
        assert_eq!(look(&t), [("two".into(), crate::Align::Left, false, 0, Some(24.))]);
    }

    /// 幻灯片编号 and the like: whole they stay fields wherever they are pasted, in part they are text.
    #[test]
    fn fields_copied_whole_are_pasted_as_fields() {
        let num = |t: &str| Run { text: t.into(), field: Some("slidenum".into()), bold: true, ..Default::default() };
        let from = body(&[&[run("p. "), num("12"), num("12"), run(" of")]]);
        let copy = |r: Range<usize>| { let mut c = from.clone();c.paras[0].runs = copied_runs(&from, r);c };
        let look = |t: &TextBody| t.paras.iter().map(|p| p.runs.iter().map(|r| (r.text.clone(), r.field.is_some(), r.bold)).collect::<Vec<_>>()).collect::<Vec<_>>();
        let f = |t: &str, field: bool, bold: bool| (t.to_string(), field, bold);
        // Between words of its own format, and beside another field.
        let mut t = body(&[&[Run { bold: true, ..run("ab") }]]);
        assert_eq!(paste(&mut t, 1..1, &copy(3..5)), 3);
        assert_eq!(look(&t), [[f("a", false, true), f("12", true, true), f("b", false, true)]]);
        assert_eq!(paste(&mut t, 3..3, &copy(3..7)), 7);
        assert_eq!(look(&t)[0].iter().filter(|r| r.1).count(), 3);
        // The end of one and the whole of the next.
        let mut t = body(&[&[]]);
        paste(&mut t, 0..0, &copy(4..8));
        assert_eq!(look(&t), [[f("2", false, true), f("12", true, true), f(" ", false, false)]]);
        // Pasted into the middle of a field: that one is text now.
        let mut t = body(&[&[num("34")]]);
        paste(&mut t, 1..1, &copy(3..5));
        assert_eq!(look(&t), [[f("3", false, true), f("12", true, true), f("4", false, true)]]);
        // Typing over or beside it is text, and so is replacing it.
        let mut t = copy(3..5);let style = Run { field: Some("slidenum".into()), ..style_at(&t, 2) };
        replace(&mut t, 2..2, "x", &style);
        assert_eq!(look(&t), [[f("12", true, true), f("x", false, true)]]);
        // Saved as a field, and it follows the slide.
        let mut p = crate::Presentation::new();let mut s = crate::Shape::new(9, "Box", "rect", (0, 0, 3_000_000, 1_000_000));
        let mut t = body(&[&[run("No. ")]]);paste(&mut t, 4..4, &copy(3..5));s.text = Some(t);p.slides[0].shapes = vec![s];p.slides[0].dirty = true;
        let mut back = crate::Presentation::open(&p.save().unwrap()).unwrap();
        let shown = |p: &crate::Presentation, i: usize| flat(p.slides[i].shapes.iter().find(|s| s.id == 9).unwrap().text.as_ref().unwrap());
        assert_eq!(shown(&back, 0), "No. 1");
        back.add_slide(Some(0), None);back.move_slide(0, 1);
        assert_eq!(shown(&back, 1), "No. 2");
    }

    /// 格式刷 carries the look a run inherits, and leaves it inherited where the target gives the same.
    #[test]
    fn painting_writes_out_what_the_copied_run_inherited() {
        let given = crate::Inherited { color: Some(0x2244AA), font: Some("Georgia".into()), size: 44., ..Default::default() };
        let heading = |given: &crate::Inherited| {
            let mut t = body(&[&[Run { text: "Title".into(), scheme: Hint(given.color.map(|c| (c, String::new()))), ..given.run() }]]);
            t.paras[0].def_size = given.size;t.paras[0].inherited = Some(given.clone());t
        };
        let title = heading(&given);
        let mut plain = body(&[&[run("one ")], &[run("two")]]);
        paint(&mut plain, 4..8, &look_in(&title, 0..5).unwrap());
        let mut p = crate::Presentation::new();let mut s = crate::Shape::new(9, "Box", "rect", (0, 0, 3_000_000, 1_000_000));
        s.text = Some(plain);p.slides[0].shapes = vec![s];p.slides[0].dirty = true;
        let back = crate::Presentation::open(&p.save().unwrap()).unwrap();
        let t = back.slides[0].shapes[0].text.as_ref().unwrap();
        let of = |r: &Run| (r.text.clone(), r.size, r.color, r.font.clone());
        assert_eq!(of(&t.paras[0].runs[0]), ("one ".into(), None, None, None));
        assert_eq!(of(&t.paras[1].runs[0]), ("two".into(), Some(44.), Some(0x2244AA), Some("Georgia".into())));
        // Another title of the same kind goes on inheriting.
        let mut same = heading(&given);
        paint(&mut same, 0..5, &look_in(&title, 0..5).unwrap());
        assert!(same == title && same.paras[0].runs[0].scheme.0.is_some());
        // A plain box's own look, theme typeface and default colour included, over a title's.
        let mut t = heading(&given);t.font = Hint("Heading".into());
        let mut from = body(&[&[run("x")]]);from.font = Hint("Body".into());from.color = 0x111111;
        paint(&mut t, 0..5, &look_in(&from, 0..1).unwrap());
        assert_eq!(of(&t.paras[0].runs[0]), ("Title".into(), Some(18.), Some(0x111111), Some("Body".into())));
        // From a selection that starts at a paragraph's end: the next one's text.
        let mut two = body(&[&[run("ab")], &[run("cd")]]);two.paras[1].def_size = 30.;
        assert_eq!(look_in(&two, 2..4).unwrap().size, 30.);
        assert!(look_in(&two, 2..3).is_none());
    }

    /// Placeholder text: what its layout gave it is written out in a text box, and stays inherited in the same placeholder.
    #[test]
    fn pasted_text_keeps_the_typeface_and_colour_it_inherited() {
        let given = crate::Inherited { color: Some(0x2244AA), font: Some("Georgia".into()), size: 40., ..Default::default() };
        let mut from = body(&[&[Run { scheme: Hint(Some((0x2244AA, String::new()))), ..given.run() }]]);
        from.paras[0].runs[0].text = "Title".into();from.paras[0].def_size = 40.;from.paras[0].inherited = Some(given.clone());
        let mut p = crate::Presentation::new();let mut s = crate::Shape::new(9, "Box", "rect", (0, 0, 3_000_000, 1_000_000));
        let mut t = body(&[&[]]);paste(&mut t, 0..0, &from);s.text = Some(t);p.slides[0].shapes = vec![s];p.slides[0].dirty = true;
        let back = crate::Presentation::open(&p.save().unwrap()).unwrap();
        let r = &back.slides[0].shapes[0].text.as_ref().unwrap().paras[0].runs[0];
        assert_eq!((r.text.as_str(), r.size, r.color, r.font.as_deref()), ("Title", Some(40.), Some(0x2244AA), Some("Georgia")));
        let mut t = body(&[&[]]);t.paras[0].def_size = 40.;t.paras[0].inherited = Some(given);
        paste(&mut t, 0..0, &from);
        assert!(t.paras[0].runs[0].size.is_none() && t.paras[0].runs[0].scheme.0.is_some());
        // The heading typeface comes along to a box in the body one.
        let mut title = body(&[&[run("T")]]);title.font = Hint("Heading".into());
        let mut t = body(&[&[]]);t.font = Hint("Body".into());paste(&mut t, 0..0, &title);
        assert_eq!(t.paras[0].runs[0].font.as_deref(), Some("Heading"));
    }

    /// A shape's style colours its text without a word in the runs: the text takes that along.
    #[test]
    fn pasted_text_keeps_the_colour_of_its_shapes_style() {
        let mut p = crate::Presentation::new();let mut s = crate::Shape::new(9, "Box", "rect", (0, 0, 3_000_000, 1_000_000));
        s.text = Some(body(&[&[run("red")]]));p.slides[0].shapes = vec![s];p.slides[0].dirty = true;
        let mut pkg = pureoffice_opc::Package::read(&p.save().unwrap()).unwrap();let part = p.slides[0].part.clone();
        let style = r#"</p:spPr><p:style><a:lnRef idx="0"><a:srgbClr val="000000"/></a:lnRef><a:fillRef idx="0"><a:srgbClr val="000000"/></a:fillRef><a:effectRef idx="0"><a:srgbClr val="000000"/></a:effectRef><a:fontRef idx="minor"><a:srgbClr val="C00000"/></a:fontRef></p:style>"#;
        let xml = pkg.text(&part).unwrap().replacen("</p:spPr>", style, 1);pkg.put(&part, xml, None);
        let from = crate::Presentation::open(&pkg.write()).unwrap().slides[0].shapes[0].text.clone().unwrap();
        assert_eq!((from.color, from.own_color.0, from.paras[0].runs[0].color), (0xC00000, true, None));
        let color = |t: &mut TextBody, from: &TextBody| { let at = flat(t).len();paste(t, at..at, from);t.paras[0].runs.last().unwrap().color };
        // Into a plain box, saved and read back.
        let mut t = body(&[&[run("x ")]]);
        assert_eq!(color(&mut t, &from), Some(0xC00000));
        p.slides[0].shapes[0].text = Some(t);p.slides[0].dirty = true;
        let back = crate::Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(back.slides[0].shapes[0].text.as_ref().unwrap().paras[0].runs.iter().map(|r| r.color).collect::<Vec<_>>(), [None, Some(0xC00000)]);
        // Into the same kind of shape it goes on following the style.
        let mut same = from.clone();
        assert_eq!(color(&mut same, &from), None);
        // Plain text stays black in it, and in a placeholder of another colour.
        let plain = body(&[&[run("black")]]);
        assert_eq!(color(&mut from.clone(), &plain), Some(0));
        let mut title = body(&[&[]]);title.paras[0].inherited = Some(crate::Inherited { color: Some(0x2244AA), ..Default::default() });
        assert_eq!((color(&mut title.clone(), &plain), color(&mut title, &from)), (Some(0), Some(0xC00000)));
        // Between themes plain text takes the new one's; a link its own colour.
        let mut dark = body(&[&[]]);dark.color = 0xFFFFFF;
        assert_eq!(color(&mut dark, &plain), None);
        let mut link = from.clone();link.paras[0].runs[0].link = Some(("rId1".into(), "https://example.com/".into()));
        assert_eq!(color(&mut body(&[&[]]), &link), None);
    }

    /// A new filled shape's white text is still white when the file is opened again, typed before or after.
    #[test]
    fn a_shapes_own_text_colour_round_trips() {
        let again = |p: &mut crate::Presentation| { p.slides[0].dirty = true;crate::Presentation::open(&p.save().unwrap()).unwrap() };
        let xml = |p: &crate::Presentation| p.pkg.text(&p.slides[0].part).unwrap();
        let shape = |id: u32, name: &str, runs: &[Run], own: bool| {
            let mut s = crate::Shape::new(id, name, "rect", (0, 0, 3_000_000, 1_000_000));let mut t = body(&[runs]);
            if own { s.fill = Some(0x2B6CD8);t.color = 0xFFFFFF;t.own_color = Hint(true); }
            s.text = Some(t);s
        };
        let look = |p: &crate::Presentation| p.slides[0].shapes.iter().map(|s| { let t = s.text.as_ref().unwrap();(flat(t), t.color, t.own_color.0, t.paras[0].runs.first().and_then(|r| r.color), s.fill, s.line) }).collect::<Vec<_>>();
        let mut p = crate::Presentation::new();
        p.slides[0].shapes = vec![shape(5, "Shape 5", &[run("typed")], true), shape(6, "Shape 6", &[], true), shape(7, "TextBox 7", &[run("plain")], false)];
        let mut back = again(&mut p);
        let (white, plain) = (|t: &str| (t.to_string(), 0xFFFFFF, true, None, Some(0x2B6CD8), None), |t: &str| (t.to_string(), 0, false, None, None, None));
        assert_eq!(look(&back), [white("typed"), white(""), plain("plain")]);
        assert_eq!(xml(&back).matches("<p:style>").count(), 2, "a text box goes on following the theme");
        // Edited after that, with the fill gone: the style stays one, and gives no fill or line of its own.
        for s in &mut back.slides[0].shapes { let t = s.text.as_mut().unwrap();let n = flat(t).len();replace(t, n..n, "!", &Run::default());s.dirty = true; }
        let s = &mut back.slides[0].shapes[0];s.fill = None;s.restyled = true;
        let last = again(&mut back);
        assert_eq!(look(&last), [("typed!".into(), 0xFFFFFF, true, None, None, None), white("!"), plain("plain!")]);
        assert_eq!(xml(&last).matches("<p:style>").count(), 2);
    }

    /// Another program's shape keeps the style it came with, and one read
    /// without any text body keeps what is typed into it.
    #[test]
    fn typing_into_opened_shapes_keeps_their_style_and_the_text() {
        let style = r#"<p:style><a:lnRef idx="2"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></p:style>"#;
        let sp = |id: u32, rest: &str| format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Shape {id}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="3000000" cy="1000000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr>{rest}</p:sp>"#);
        let mut p = crate::Presentation::new();p.slides[0].shapes.clear();p.slides[0].dirty = true;
        let mut pkg = pureoffice_opc::Package::read(&p.save().unwrap()).unwrap();let part = p.slides[0].part.clone();
        let words = "<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>words</a:t></a:r></a:p></p:txBody>";
        let shapes = [sp(5, &format!("{style}{words}")), sp(6, style), sp(7, "")].concat();
        let xml = pkg.text(&part).unwrap().replacen("</p:spTree>", &format!("{shapes}</p:spTree>"), 1);pkg.put(&part, xml, None);
        let mut p = crate::Presentation::open(&pkg.write()).unwrap();
        assert_eq!(p.slides[0].shapes.iter().map(|s| s.text.as_ref().map(flat)).collect::<Vec<_>>(), [Some("words".into()), None, None]);
        for s in &mut p.slides[0].shapes {
            let t = s.text.get_or_insert_with(|| body(&[&[]]));let n = flat(t).len();replace(t, n..n, " typed", &Run::default());s.dirty = true;
        }
        // One of them restyled at the same time.
        p.slides[0].shapes[1].fill = Some(0x00FF00);p.slides[0].shapes[1].restyled = true;p.slides[0].dirty = true;
        let back = crate::Presentation::open(&p.save().unwrap()).unwrap();
        let xml = back.pkg.text(&part).unwrap();
        assert_eq!((xml.matches(style).count(), xml.matches("<p:style>").count(), xml.matches("<p:txBody>").count()), (2, 2, 3), "{xml}");
        assert!(xml.contains(&format!("{style}<p:txBody>")) && !xml.contains("FFFFFF"), "{xml}");
        let look: Vec<_> = back.slides[0].shapes.iter().map(|s| { let t = s.text.as_ref().unwrap();(flat(t), t.color, t.own_color.0) }).collect();
        assert_eq!(look, [("words typed".into(), 0xFFFFFF, true), (" typed".into(), 0xFFFFFF, true), (" typed".into(), 0, false)]);
        assert_eq!(back.slides[0].shapes[1].fill, Some(0x00FF00));
    }

    #[test]
    fn paragraph_indents_round_trip() {
        let mut t = body(&[&[run("one")]]);
        t.paras[0].indent = Some(36.);t.paras[0].first_line = Some(-18.);t.paras[0].line_spacing = Some(1.5);t.paras[0].space_before = Some(6.);t.paras[0].space_after = Some(12.);t.paras[0].align = crate::Align::Right;
        let mut p = crate::Presentation::new();let mut s = crate::Shape::new(9, "Box", "rect", (0, 0, 3_000_000, 1_000_000));s.text = Some(t.clone());p.slides[0].shapes = vec![s];p.slides[0].dirty = true;
        let back = crate::Presentation::open(&p.save().unwrap()).unwrap();
        let q = &back.slides[0].shapes[0].text.as_ref().unwrap().paras[0];
        assert_eq!((q.indent, q.first_line, q.line_spacing, q.space_before, q.space_after, q.align), (Some(36.), Some(-18.), Some(1.5), Some(6.), Some(12.), crate::Align::Right));
        assert!(p.compatibility_report(pureoffice_opc::FileKind::Ppt).issues.iter().any(|i| i.en.contains("paragraph indents")));
    }

    #[test]
    fn mixed_runs_round_trip_through_pptx() {
        let mut p = crate::Presentation::new();
        let mut s = crate::Shape::new(77, "TextBox 77", "rect", (0, 0, 3_000_000, 1_000_000));
        let mut t = body(&[&[run("plain bold red")]]);
        format(&mut t, 6..10, &|r, _| r.bold = true);
        format(&mut t, 11..14, &|r, _| { r.color = Some(0xC00000); r.size = Some(28.); r.highlight = Some(0xFFFF00); });
        format(&mut t, 0..5, &|r, _| { r.strike = true; r.baseline = 30000; r.font = Some("Arial".into()); r.spacing = 300; });
        s.text = Some(t.clone());
        p.slides[0].shapes.push(s);p.slides[0].dirty = true;
        let back = crate::Presentation::open(&p.save().unwrap()).unwrap();
        let got = back.slides[0].shapes.iter().find(|s| s.id == 77).unwrap().text.clone().unwrap();
        let fmt = |t: &TextBody| t.paras[0].runs.iter().map(|r| (r.text.clone(), r.bold, r.color, r.size, r.highlight, r.strike, r.baseline, r.font.clone(), r.spacing)).collect::<Vec<_>>();
        assert_eq!(fmt(&got), fmt(&t));
        let report = p.compatibility_report(pureoffice_opc::FileKind::Ppt);
        assert!(format!("{report:?}").contains("character spacing"), "PPT lists the 字符间距 loss");
    }
}
