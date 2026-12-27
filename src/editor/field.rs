//! The text of a multiline field (the Markdown source, comments, notes): one
//! font and colour, any length. Its lines stay laid out from frame to frame,
//! an edit lays out only the lines it touched, and only those on screen are
//! painted. Paragraphs with styles and objects are `text::RichTextElement`.

use super::text::{LayoutCache, Row, TextLayout, TextSpec, build_runs, faces};
use crate::editor_theme::Theme;
use crate::model::{Align, BlockId, RichText};
use gpui::*;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

/// What is different between two texts: the bytes of `old` that `new` has
/// other bytes for. Both ranges start and end between characters.
pub fn difference(old: &str, new: &str) -> (Range<usize>, Range<usize>) {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let least = a.len().min(b.len());
    let step = 4096;
    let mut head = 0;
    while head + step <= least && a[head..head + step] == b[head..head + step] { head += step; }
    while head < least && a[head] == b[head] { head += 1; }
    while !old.is_char_boundary(head) || !new.is_char_boundary(head) { head -= 1; }
    let (mut tail, most) = (0, least - head);
    while tail + step <= most && a[a.len() - tail - step..a.len() - tail] == b[b.len() - tail - step..b.len() - tail] { tail += step; }
    while tail < most && a[a.len() - tail - 1] == b[b.len() - tail - 1] { tail += 1; }
    while !old.is_char_boundary(a.len() - tail) || !new.is_char_boundary(b.len() - tail) { tail -= 1; }
    (head..a.len() - tail, head..b.len() - tail)
}

/// The text and the look that a field's layout in its [`LayoutCache`] is of.
struct Shaped { text: String, marked: Option<Range<usize>>, spec: TextSpec, faces: (&'static str, &'static str, f32) }

#[derive(Default)]
pub struct FieldLines {
    shaped: Option<Shaped>,
    /// The width the lines are wrapped at.
    wrap: Rc<Cell<Option<Pixels>>>,
    /// Lines laid out so far.
    #[cfg(test)]
    pub laid_out: usize,
}

impl FieldLines {
    /// Something else put its layout in the cache.
    pub fn forget(&mut self) { self.shaped = None; }

    /// Bring the layout of field `id` up to date. `text` is not empty.
    pub fn sync(&mut self, id: BlockId, cache: &LayoutCache, text: &str, marked: Option<&Range<usize>>, spec: &TextSpec, window: &Window) {
        let mut cache = cache.borrow_mut();
        let same_look = |s: &Shaped| s.faces == faces() && s.spec.size == spec.size && s.spec.line_height == spec.line_height && s.spec.color == spec.color && s.spec.mono == spec.mono;
        if !(self.shaped.as_ref().is_some_and(same_look) && cache.contains_key(&id)) {
            self.shaped = Some(Shaped { text: String::new(), marked: None, spec: spec.clone(), faces: faces() });
            cache.insert(id, TextLayout { bounds: Bounds::default(), lines: vec![(0, WrappedLine::default())], rows: vec![], line_height: px(spec.line_height), mono: spec.mono, eqs: vec![], buttons: vec![] });
        }
        let (s, l) = (self.shaped.as_mut().unwrap(), cache.get_mut(&id).unwrap());
        if s.text == text && s.marked.as_ref() == marked && !l.rows.is_empty() { return }
        let (old, new) = match s.marked.as_ref().or(marked) {
            Some(r) if s.text == text => (r.start..r.start, r.start..r.start),
            _ => difference(&s.text, text),
        };
        // The first and the last line to lay out again, by the old text: what
        // changed, and what is or was being composed (underlined).
        let line_at = |at: usize| l.lines.partition_point(|(start, _)| *start <= at) - 1;
        let (mut a, mut b) = (line_at(old.start), line_at(old.end));
        if s.marked.as_ref() != marked {
            let before = |at: usize| if at <= new.start { at } else { (at + old.end).saturating_sub(new.end).max(old.start) };
            for r in s.marked.iter().cloned().chain(marked.map(|r| before(r.start)..before(r.end))) {
                a = a.min(line_at(r.start));
                b = b.max(line_at(r.end));
            }
        }
        let from = l.lines[a].0;
        let to = l.lines[b].0 + l.lines[b].1.len() + new.len() - old.len();
        let mut start = from;
        let mut lines = vec![];
        for part in text[from..to].split('\n') {
            let line = RichText::plain(part.to_string());
            let inside = marked.map(|r| r.start.clamp(start, start + part.len()) - start..r.end.clamp(start, start + part.len()) - start);
            let runs = build_runs(&line, spec, inside.as_ref(), None);
            let shaped = window.text_system().shape_text(line.text.into(), px(spec.size), &runs, self.wrap.get(), None).unwrap_or_default().into_iter().next().unwrap_or_default();
            lines.push((start, shaped));
            start += part.len() + 1;
        }
        #[cfg(test)]
        { self.laid_out += lines.len(); }
        let rows: Vec<Row> = lines.iter().enumerate().flat_map(|(i, (start, line))| rows_of(a + i, *start, line)).collect();
        let (old_rows, more) = (l.rows.partition_point(|r| r.hard < a)..l.rows.partition_point(|r| r.hard <= b), lines.len());
        let (row, line) = (old_rows.start + rows.len(), a + more);
        l.lines.splice(a..=b, lines);
        l.rows.splice(old_rows, rows);
        for (start, _) in &mut l.lines[line..] { *start = *start + new.len() - old.len(); }
        for r in &mut l.rows[row..] {
            r.hard = r.hard + more - (b + 1 - a);
            r.range = r.range.start + new.len() - old.len()..r.range.end + new.len() - old.len();
        }
        place(l);
        s.text.replace_range(old, &text[new]);
        s.marked = marked.cloned();
    }

    pub fn element(&self, id: BlockId, cache: &LayoutCache, spec: &TextSpec, align: Align, selection: Option<Range<usize>>, caret: Option<usize>) -> FieldText {
        FieldText { id, cache: cache.clone(), wrap: self.wrap.clone(), wraps: spec.wrap, size: spec.size, align, selection, caret }
    }
}

/// The rows of hard line `hard`; [`place`] puts them where they belong.
fn rows_of(hard: usize, start: usize, line: &WrappedLine) -> Vec<Row> {
    let layout = &line.unwrapped_layout;
    let mut cuts = vec![(0, px(0.))];
    cuts.extend(line.wrap_boundaries().iter().map(|b| { let g = &layout.runs[b.run_ix].glyphs[b.glyph_ix]; (g.index, g.position.x) }));
    cuts.push((line.len(), layout.width));
    cuts.windows(2).map(|w| Row { range: start + w[0].0..start + w[1].0, hard, y: px(0.), h: px(0.), base_dy: px(0.), x0: w[0].1, align_dx: px(0.) }).collect()
}

fn place(l: &mut TextLayout) {
    let h = l.line_height;
    for (i, r) in l.rows.iter_mut().enumerate() { (r.y, r.h) = (h * i as f32, h); }
}

fn rewrap(l: &mut TextLayout, width: Option<Pixels>) {
    for (_, line) in &mut l.lines { line.rewrap(width); }
    l.rows = l.lines.iter().enumerate().flat_map(|(i, (start, line))| rows_of(i, *start, line)).collect();
    place(l);
}

/// Draws the layout that [`FieldLines::sync`] made.
pub struct FieldText {
    id: BlockId,
    cache: LayoutCache,
    wrap: Rc<Cell<Option<Pixels>>>,
    wraps: bool,
    size: f32,
    align: Align,
    selection: Option<Range<usize>>,
    caret: Option<usize>,
}

impl IntoElement for FieldText {
    type Element = Self;
    fn into_element(self) -> Self { self }
}

impl Element for FieldText {
    /// The width it was last measured for.
    type RequestLayoutState = Rc<Cell<Option<Pixels>>>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> { None }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, Self::RequestLayoutState) {
        let (id, cache, wrap, wraps, asked) = (self.id, self.cache.clone(), self.wrap.clone(), self.wraps, Rc::new(Cell::new(None)));
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let last = asked.clone();
        let layout_id = window.request_measured_layout(style, move |known, available, _, _| {
            let width = known.width.or(match available.width { AvailableSpace::Definite(x) => Some(x), _ => None }).filter(|_| wraps);
            if width.is_some() { last.set(width); }
            let mut cache = cache.borrow_mut();
            let Some(l) = cache.get_mut(&id) else { return Size::default() };
            // How wide it would like to be needs no wrapping, which `prepaint`
            // does if this turns out to be the width.
            let rows = if width.is_none() { l.lines.len() } else {
                if wrap.replace(width) != width { rewrap(l, width); }
                l.rows.len()
            };
            let widest = || l.lines.iter().fold(px(0.), |w, (_, line)| w.max(line.unwrapped_layout.width)).min(width.unwrap_or(Pixels::MAX));
            size(known.width.unwrap_or_else(widest), l.line_height * rows as f32)
        });
        (layout_id, asked)
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, asked: &mut Self::RequestLayoutState, _: &mut Window, _: &mut App) {
        let mut cache = self.cache.borrow_mut();
        let Some(l) = cache.get_mut(&self.id) else { return };
        if self.wrap.replace(asked.get()) != asked.get() { rewrap(l, asked.get()); }
        l.bounds = bounds;
        if matches!(self.align, Align::Center | Align::Right) {
            let half = if self.align == Align::Center { 0.5 } else { 1. };
            for r in 0..l.rows.len() {
                let next = l.rows.get(r + 1).filter(|n| n.hard == l.rows[r].hard).map(|n| n.x0);
                let width = next.unwrap_or_else(|| l.lines[l.rows[r].hard].1.unwrapped_layout.width) - l.rows[r].x0;
                l.rows[r].align_dx = ((bounds.size.width - width) * half).max(px(0.));
            }
        } else { for r in &mut l.rows { r.align_dx = px(0.); } }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut Self::RequestLayoutState, _: &mut (), window: &mut Window, cx: &mut App) {
        let cache = self.cache.borrow();
        let Some(l) = cache.get(&self.id) else { return };
        if let Some(sel) = &self.selection {
            let mask = window.content_mask().bounds;
            let on_screen = l.rows.partition_point(|r| r.y + r.h < mask.top() - bounds.top())..l.rows.partition_point(|r| r.y <= mask.bottom() - bounds.top());
            for r in l.rects_in(sel.clone(), on_screen) { window.paint_quad(fill(r, Theme::selection())); }
        }
        l.paint_lines(bounds, px(0.), &self.align, window, cx);
        if let Some(c) = self.caret { super::text::paint_caret(l.position_for(c), self.size, l.line_height, window); }
    }
}

#[cfg(test)]
mod tests {
    // Not `*`: that brings GPUI's `test` along.
    use super::super::text::{LayoutCache, RichTextElement, Row, TextSpec};
    use super::{FieldLines, difference};
    use crate::model::{Align, BlockId, RichText};
    use gpui::{AvailableSpace, IntoElement as _, TestAppContext, VisualTestContext, point, px, size};
    use std::ops::Range;
    use ::core::prelude::v1::test;

    fn next(seed: &mut u64) -> usize {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (*seed >> 33) as usize
    }

    const PIECES: [&str; 14] = ["a", "字", "\n", "\n\n", "，", "“引号”", "一段比较长的文字，用来换行。", "word and more words ", "👍🏽", "\t", "é", "**b**", "", "- \n"];

    fn edit(text: &mut String, seed: &mut u64) -> Range<usize> {
        let mut at = |text: &str| text.floor_char_boundary(next(seed) % (text.len() + 1));
        let (a, b) = (at(text), at(text));
        let from = a.min(b);
        // Mostly small edits, now and then a large one.
        let to = if a % 7 == 0 { a.max(b) } else { text.floor_char_boundary((from + a % 9).min(text.len())) };
        let new = PIECES[next(seed) % PIECES.len()];
        text.replace_range(from..to, new);
        from..from + new.len()
    }

    #[test]
    fn a_difference_turns_one_text_into_the_other() {
        let mut seed = 7;
        // Longer than the blocks that are compared at once.
        let mut old = "从一段很长的中文开始 with words\n".repeat(400);
        for _ in 0..500 {
            let mut new = old.clone();
            for _ in 0..next(&mut seed) % 3 { edit(&mut new, &mut seed); }
            let (a, b) = difference(&old, &new);
            let mut made = old.clone();
            made.replace_range(a.clone(), &new[b.clone()]);
            assert_eq!(made, new);
            if old == new { assert!(a.is_empty() && b.is_empty()); }
            old = new;
        }
        assert_eq!(difference("ab", "aab"), (1..1, 1..2));
        // Characters that share their first bytes, or their last one.
        assert_eq!(difference("字", "孖"), (0..3, 0..3));
        assert_eq!(difference("xéy", "xĩy"), (1..3, 1..3));
    }

    type Shape = (Vec<(usize, String, Vec<gpui::WrapBoundary>)>, Vec<Row>);

    fn shape(cache: &LayoutCache, id: BlockId) -> Shape {
        let cache = cache.borrow();
        let l = &cache[&id];
        (l.lines.iter().map(|(at, line)| (*at, line.text.to_string(), line.wrap_boundaries().to_vec())).collect(), l.rows.clone())
    }

    /// The reference: the paragraph element, which lays out everything.
    fn whole(text: &str, marked: Option<Range<usize>>, spec: &TextSpec, align: Align, width: f32, cx: &mut VisualTestContext) -> Shape {
        let (cache, id) = (LayoutCache::default(), BlockId(1));
        let el = RichTextElement {
            id, text: RichText::plain(text.to_string()), spec: spec.clone(), align, placeholder: None, placeholder_color: None, placeholder_dx: 0., selection: None, caret: None, marked,
            cache: cache.clone(), show_caret: false, highlight: None, found: vec![], eq_counter: 0, button_edit: None,
        };
        cx.draw(point(px(0.), px(0.)), size(AvailableSpace::Definite(px(width)), AvailableSpace::MinContent), |_, _| el.into_any_element());
        shape(&cache, id)
    }

    #[gpui::test]
    fn edited_lines_are_laid_out_like_the_whole_text(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let (cache, id, mut lines, mut seed) = (LayoutCache::default(), BlockId(1), FieldLines::default(), 11);
        let mut spec = TextSpec::body();
        (spec.doc_font, spec.size, spec.line_height) = (false, 14., 21.);
        let mut text = "第一行 with words that wrap\n\n第三行\n".repeat(6);
        let (mut align, mut wrapped) = (Align::Left, 0);
        for step in 0..600 {
            let mut marked = None;
            if step % 5 != 0 {
                let new = edit(&mut text, &mut seed);
                // Composing: the new text, or something else altogether.
                if step % 3 == 0 { marked = Some(if step % 2 == 0 { new } else { 0..text.floor_char_boundary(text.len() / 2) }); }
            }
            if text.is_empty() { text.push('x'); marked = None; }
            if step % 40 == 0 { spec.mono = !spec.mono; }
            if step % 60 == 0 { align = [Align::Left, Align::Center, Align::Right][step / 60 % 3]; }
            let width = [300., 300., 90., 180.][step / 11 % 4];
            cx.update(|window, _| lines.sync(id, &cache, &text, marked.as_ref(), &spec, window));
            let el = lines.element(id, &cache, &spec, align, None, None);
            cx.draw(point(px(0.), px(0.)), size(AvailableSpace::Definite(px(width)), AvailableSpace::MinContent), |_, _| el.into_any_element());
            let (got, want) = (shape(&cache, id), whole(&text, marked, &spec, align, width, cx));
            assert_eq!(got.0, want.0, "step {step}");
            let rows = |s: &Shape| format!("{:?}", s.1).replace("-0px", "0px");
            assert_eq!(rows(&got), rows(&want), "step {step}");
            wrapped += (got.1.len() > got.0.len()) as usize;
        }
        assert!(wrapped > 200, "{wrapped} with lines that wrap");
    }

    #[gpui::test]
    fn an_edit_lays_out_one_line_of_a_long_text(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let (cache, id, mut lines, spec) = (LayoutCache::default(), BlockId(1), FieldLines::default(), TextSpec::body());
        let mut text = "一行文字\n".repeat(3000);
        let mut sync = |text: &str, marked: Option<Range<usize>>| {
            let before = lines.laid_out;
            cx.update(|window, _| lines.sync(id, &cache, text, marked.as_ref(), &spec, window));
            lines.laid_out - before
        };
        assert_eq!(sync(&text, None), 3001);
        assert_eq!(sync(&text, None), 0);
        text.insert(13 * 1500, '字');
        assert_eq!(sync(&text, None), 1);
        // Composed text is underlined, and then it is not.
        assert_eq!(sync(&text, Some(13 * 1500..13 * 1500 + 3)), 1);
        assert_eq!(sync(&text, None), 1);
        text.insert(13 * 1500, '\n');
        assert_eq!(sync(&text, None), 2);
        text.clear();
        text.push('x');
        assert_eq!(sync(&text, None), 1);
    }
}
