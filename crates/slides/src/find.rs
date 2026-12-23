//! 查找和替换 across a presentation: text boxes and shapes (groups included),
//! table cells and, optionally, speaker notes. Offsets are into the flat text
//! of [`crate::rich`], so a replacement keeps the formatting of the text it
//! replaces.

use crate::{Kind, Presentation, Shape, TextBody, rich};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Options { pub case: bool, pub whole: bool, pub notes: bool }

/// Where a match is.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// A shape's text: indices from the slide's shape list down through groups.
    Shape(Vec<usize>),
    /// A table cell (path, row, column).
    Cell(Vec<usize>, usize, usize),
    Notes,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit { pub slide: usize, pub place: Place, pub range: Range<usize> }

fn word_char(c: char) -> bool { c.is_alphanumeric() || c == '_' }

/// Byte ranges of `needle` in `hay`.
pub fn matches(hay: &str, needle: &str, o: Options) -> Vec<Range<usize>> {
    let mut out = vec![];
    if needle.is_empty() { return out; }
    let fold = |c: char| -> char { if o.case { c } else { c.to_lowercase().next().unwrap_or(c) } };
    let pat: Vec<char> = needle.chars().map(fold).collect();
    let mut i = 0;
    while i < hay.len() {
        let mut chars = hay[i..].char_indices();let mut end = Some(i);
        for p in &pat { match chars.next() { Some((j, c)) if fold(c) == *p => end = Some(i + j + c.len_utf8()), _ => { end = None; break; } } }
        if let Some(e) = end {
            let ok = !o.whole || (!hay[..i].chars().next_back().is_some_and(word_char) && !hay[e..].chars().next().is_some_and(word_char));
            if ok { out.push(i..e); i = e; continue; }
        }
        i += hay[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    out
}

fn shape_hits(shapes: &[Shape], path: &mut Vec<usize>, slide: usize, needle: &str, o: Options, out: &mut Vec<Hit>) {
    for (i, s) in shapes.iter().enumerate() {
        path.push(i);
        match s.kind {
            Kind::Group if s.diagram_parts.is_none() => shape_hits(&s.children, path, slide, needle, o, out),
            Kind::Table => for (r, row) in s.table.iter().enumerate() { for (c, cell) in row.iter().enumerate() {
                if s.cell_anchor(r, c) != Some((r, c)) { continue; }
                for range in matches(&rich::flat(cell), needle, o) { out.push(Hit { slide, place: Place::Cell(path.clone(), r, c), range }); }
            } },
            Kind::Shape if s.diagram_parts.is_none() => if let Some(t) = &s.text { for range in matches(&rich::flat(t), needle, o) { out.push(Hit { slide, place: Place::Shape(path.clone()), range }); } },
            _ => {}
        }
        path.pop();
    }
}

/// Every match, slide by slide in reading (z) order, notes last on each slide.
pub fn find_all(p: &Presentation, needle: &str, o: Options) -> Vec<Hit> {
    let mut out = vec![];
    for (i, s) in p.slides.iter().enumerate() {
        shape_hits(&s.shapes, &mut vec![], i, needle, o, &mut out);
        if o.notes { for range in matches(&s.notes, needle, o) { out.push(Hit { slide: i, place: Place::Notes, range }); } }
    }
    out
}

pub fn shape_at<'a>(shapes: &'a mut [Shape], path: &[usize]) -> Option<&'a mut Shape> {
    let (first, rest) = path.split_first()?;let mut s = shapes.get_mut(*first)?;
    for i in rest { s = s.children.get_mut(*i)?; }
    Some(s)
}

/// Marks every shape along `path` dirty: a clean group saves its original
/// XML, which would drop the edit inside it.
fn dirty_path(shapes: &mut [Shape], path: &[usize]) {
    for n in 1..=path.len() { if let Some(s) = shape_at(shapes, &path[..n]) { s.dirty = true; } }
}

/// Replaces `range` of `t` keeping the formatting of the text replaced.
fn replace_in(t: &mut TextBody, range: Range<usize>, with: &str) {
    let style = rich::runs_in(t, range.clone()).into_iter().next().unwrap_or_else(|| rich::style_at(t, range.start));
    rich::replace(t, range, with, &style);
}

/// Replaces one match (still valid for the current text). False if it isn't there any more.
pub fn replace(p: &mut Presentation, hit: &Hit, with: &str) -> bool {
    let Some(slide) = p.slides.get_mut(hit.slide) else { return false };
    match &hit.place {
        Place::Notes => {
            if slide.notes.get(hit.range.clone()).is_none() { return false; }
            slide.notes.replace_range(hit.range.clone(), with);slide.notes_dirty = true;
        }
        Place::Shape(path) => {
            let Some(s) = shape_at(&mut slide.shapes, path) else { return false };
            let Some(t) = s.text.as_mut() else { return false };
            if rich::flat(t).get(hit.range.clone()).is_none() { return false; }
            replace_in(t, hit.range.clone(), with);dirty_path(&mut slide.shapes, path);
        }
        Place::Cell(path, r, c) => {
            let Some(s) = shape_at(&mut slide.shapes, path) else { return false };
            let Some(t) = s.table.get_mut(*r).and_then(|row| row.get_mut(*c)) else { return false };
            if rich::flat(t).get(hit.range.clone()).is_none() { return false; }
            replace_in(t, hit.range.clone(), with);dirty_path(&mut slide.shapes, path);
        }
    }
    slide.dirty = true;
    true
}

/// 全部替换: the number of replacements.
pub fn replace_all(p: &mut Presentation, needle: &str, with: &str, o: Options) -> usize {
    // Back to front, so earlier offsets in the same text stay valid.
    let hits = find_all(p, needle, o);
    for h in hits.iter().rev() { replace(p, h, with); }
    hits.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Para, Run};

    fn body(runs: Vec<Run>) -> TextBody { TextBody { scale: 1., paras: vec![Para { runs, def_size: 18., ..Default::default() }], ..Default::default() } }
    fn run(t: &str) -> Run { Run { text: t.into(), ..Default::default() } }

    #[test]
    fn matching_honours_case_and_whole_words() {
        let o = Options::default();
        assert_eq!(matches("Cat cat catalog", "cat", o), vec![0..3, 4..7, 8..11]);
        assert_eq!(matches("Cat cat catalog", "cat", Options { case: true, ..o }), vec![4..7, 8..11]);
        assert_eq!(matches("Cat cat catalog", "cat", Options { whole: true, ..o }), vec![0..3, 4..7]);
        assert_eq!(matches("ÄÖ äö", "äö", o), vec![0..4, 5..9], "non-ASCII folds by char");
        assert_eq!(matches("演示文稿演示", "演示", o), vec![0..6, 12..18]);
        assert_eq!(matches("aaa", "aa", o), vec![0..2], "matches don't overlap");
    }

    fn deck() -> Presentation {
        let mut p = Presentation::new();
        let mut a = Shape::new(10, "A", "rect", (0, 0, 100, 100));
        a.text = Some(body(vec![run("Hello "), Run { text: "World".into(), bold: true, ..Default::default() }]));
        let mut g = Shape::new(11, "G", "rect", (0, 0, 100, 100));g.kind = Kind::Group;
        let mut inner = Shape::new(12, "In", "rect", (0, 0, 10, 10));inner.text = Some(body(vec![run("world inside")]));g.children.push(inner);
        let mut t = Shape::new(13, "T", "rect", (0, 0, 100, 100));t.kind = Kind::Table;t.table = vec![vec![body(vec![run("cell world")]), body(vec![run("x")])]];
        p.slides[0].shapes = vec![a, g, t];
        p.slides[0].notes = "say world".into();
        p
    }

    #[test]
    fn finds_in_shapes_groups_tables_and_notes() {
        let p = deck();
        let hits = find_all(&p, "world", Options::default());
        assert_eq!(hits.iter().map(|h| h.place.clone()).collect::<Vec<_>>(), [Place::Shape(vec![0]), Place::Shape(vec![1, 0]), Place::Cell(vec![2], 0, 0)]);
        assert_eq!(find_all(&p, "world", Options { notes: true, ..Default::default() }).last().unwrap().place, Place::Notes);
    }

    #[test]
    fn replacing_keeps_formats_and_round_trips() {
        let mut p = deck();
        let o = Options { notes: true, ..Default::default() };
        let first = find_all(&p, "world", o).remove(0);
        assert!(replace(&mut p, &first, "Earth"));
        let runs = &p.slides[0].shapes[0].text.as_ref().unwrap().paras[0].runs;
        assert_eq!(runs.iter().map(|r| (r.text.as_str(), r.bold)).collect::<Vec<_>>(), [("Hello ", false), ("Earth", true)], "the replacement takes the replaced text's format");
        assert_eq!(replace_all(&mut p, "WORLD", "globe", o), 3);
        assert!(find_all(&p, "world", o).is_empty());
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(find_all(&back, "globe", o).len(), 3);
        assert_eq!(back.slides[0].notes.trim(), "say globe");
        assert_eq!(back.slides[0].shapes[2].table[0][0].plain(), "cell globe");
    }

    #[test]
    fn replacing_inside_a_loaded_group_survives_saving() {
        // Opened from a file, the group is clean and would save its old XML.
        let mut fresh = deck();
        fresh.slides[0].dirty = true;
        let mut p = Presentation::open(&fresh.save().unwrap()).unwrap();
        assert!(!p.slides[0].shapes[1].dirty && !p.slides[0].shapes[1].children[0].dirty);
        let hit = find_all(&p, "inside", Options::default()).remove(0);
        assert_eq!(hit.place, Place::Shape(vec![1, 0]));
        assert!(replace(&mut p, &hit, "within"));
        assert!(p.slides[0].shapes[1].dirty && !p.slides[0].shapes[0].dirty);
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(back.slides[0].shapes[1].children[0].text.as_ref().map(rich::flat).as_deref(), Some("world within"));
    }
}
