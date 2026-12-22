//! 拼写检查 in 演示: red squiggles over the shown slide's text (text boxes
//! and shapes, table cells, the text being edited; turned frames and 艺术字
//! aside), corrections on right-click, and the 审阅 › 拼写检查 dialog over
//! every slide and its notes. Replacements are presentation undo steps.

use super::SlidesView;
use super::text::{self, CENTRE_TO_BASELINE};
use super::textedit::Frame;
use crate::spell::{MenuChoice, SpellDialog, SpellMenu, SpellSource, Squiggle};
use gpui::*;
use pureoffice_core::pdf::{self, Item, PdfAlign, Span};
use pureoffice_opc::Family;
use pureoffice_slides::find::{self, Hit, Place};
use pureoffice_slides::{EMU_PER_PT, Kind, Shape, TextBody, rich};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ops::Range;
use std::rc::Rc;

/// A squiggle in its text frame (pt): the flat range it marks, x0, x1, baseline.
type Mark = (Range<usize>, f32, f32, f32);

/// Where the right-clicked word is: a slide's text, or the field a table
/// cell (or diagram) is being typed into.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target { Text(usize, Place), Field }

#[derive(Default)]
pub(super) struct SpellUi {
    pub dialog: Option<Entity<SpellDialog>>,
    pub menu: Option<(Target, SpellMenu)>,
}

fn turned(s: &Shape) -> bool { s.rot.rem_euclid(360.).abs() > 0.01 }

/// 艺术字 is drawn as outlines: no squiggles.
fn word_art(t: &TextBody) -> bool {
    use pureoffice_core::model::WordArtWarp;
    t.art.is_some() || t.warp.as_deref().and_then(WordArtWarp::of).is_some_and(|w| w != WordArtWarp::None)
}

#[derive(Clone, PartialEq)]
struct Key { body: TextBody, w: f32, h: f32, insets: Option<[f32; 4]>, generation: u64 }

/// `f` cached by text and frame: layout and measuring run once per change,
/// not every frame.
fn cached(key: Key, f: impl FnOnce() -> Vec<Mark>) -> Rc<[Mark]> {
    thread_local! { static CACHE: RefCell<VecDeque<(Key, Rc<[Mark]>)>> = RefCell::default(); }
    if let Some(hit) = CACHE.with(|c| c.borrow().iter().find(|(k, _)| *k == key).map(|e| e.1.clone())) { return hit }
    let marks: Rc<[Mark]> = f().into();
    CACHE.with(|c| { let mut c = c.borrow_mut(); c.push_back((key, marks.clone())); if c.len() > 128 { c.pop_front(); } });
    marks
}

/// A text box's squiggles in its frame, from the layout the canvas draws.
fn body_marks(t: &TextBody, w: f32, h: f32, insets: [f32; 4]) -> Rc<[Mark]> {
    cached(Key { body: t.clone(), w, h, insets: Some(insets), generation: crate::spell::speller().generation() }, || {
        let flat = rich::flat(t);
        let ranges = crate::spell::misspelled(&flat);
        if ranges.is_empty() || word_art(t) { return vec![] }
        let l = text::layout(t, w, h, insets);
        if l.matrix.is_some() { return vec![] }
        let mut out = vec![];
        for ln in &l.lines {
            let size = ln.pieces.iter().map(|p| p.span.size).chain(ln.marker.iter().map(|m| m.size)).fold(0f32, f32::max);
            let base = ln.y + ln.height / 2. + size * CENTRE_TO_BASELINE;
            for r in ranges.iter() {
                let (a, b) = (r.start.max(ln.start), r.end.min(ln.end));
                if a < b { out.push((r.clone(), ln.caret_x(a), ln.caret_x(b), base)) }
            }
        }
        out
    })
}

/// Width of `spans` up to byte `off` of their joined text.
fn prefix_width(spans: &[Span], off: usize) -> f32 {
    let (mut cut, mut at) = (vec![], 0);
    for s in spans {
        if at >= off { break }
        let mut n = (off - at).min(s.text.len());
        while !s.text.is_char_boundary(n) { n -= 1 }
        cut.push(Span { text: s.text[..n].into(), ..s.clone() });
        at += s.text.len();
    }
    pdf::text_width(&cut)
}

/// A table cell's squiggles in its frame, line by line from the items the
/// cell preview draws (ranges are per line).
fn cell_marks(t: &TextBody, w: f32, h: f32) -> Rc<[Mark]> {
    fn walk(items: &[Item], dx: f32, dy: f32, out: &mut Vec<Mark>) {
        for it in items {
            match it {
                Item::Transform { matrix, items } => walk(items, dx + matrix[4], dy + matrix[5], out),
                Item::Clip { items, .. } | Item::Opacity { items, .. } => walk(items, dx, dy, out),
                Item::Text { x, y, w, align, line, spans } => {
                    let joined: String = spans.iter().map(|s| s.text.as_str()).collect();
                    let ranges = crate::spell::misspelled(&joined);
                    if ranges.is_empty() { continue }
                    let total = pdf::text_width(spans);
                    let x0 = dx + x + match align { PdfAlign::Center => (w - total).max(0.) / 2., PdfAlign::Right => (w - total).max(0.), _ => 0. };
                    let size = spans.iter().map(|s| s.size).fold(0f32, f32::max);
                    let base = dy + y + line / 2. + size * CENTRE_TO_BASELINE;
                    out.extend(ranges.iter().map(|r| (r.clone(), x0 + prefix_width(spans, r.start), x0 + prefix_width(spans, r.end), base)));
                }
                _ => {}
            }
        }
    }
    cached(Key { body: t.clone(), w, h, insets: None, generation: crate::spell::speller().generation() }, || {
        if crate::spell::misspelled(&rich::flat(t)).is_empty() { return vec![] }
        let mut out = vec![];
        walk(&text::table_items(t, 0., 0., w, h), 0., 0., &mut out);
        out
    })
}

/// Every text of `shapes` (groups opened) with its place, in z order.
fn texts<'a>(shapes: &'a [Shape], path: &mut Vec<usize>, out: &mut Vec<(Place, &'a Shape, Option<(usize, usize)>)>) {
    for (i, s) in shapes.iter().enumerate() {
        path.push(i);
        match s.kind {
            Kind::Group if s.diagram_parts.is_none() => texts(&s.children, path, out),
            Kind::Table => for (r, row) in s.table.iter().enumerate() { for c in 0..row.len() {
                if s.cell_anchor(r, c) == Some((r, c)) { out.push((Place::Cell(path.clone(), r, c), s, Some((r, c)))); }
            } },
            Kind::Shape if s.diagram_parts.is_none() && s.text.is_some() => out.push((Place::Shape(path.clone()), s, None)),
            _ => {}
        }
        path.pop();
    }
}

impl SlidesView {
    /// The shown slide's squiggles, over the canvas (slide px).
    pub(super) fn spell_layer(&self) -> Option<AnyElement> {
        if !crate::spell::enabled() || self.master_mode || self.show.is_some() { return None }
        let slide = self.pres.slides.get(self.current)?;
        let (pt, k) = (EMU_PER_PT as f32, self.scale * EMU_PER_PT as f32);
        // The word at the caret of the text being edited is left alone.
        let caret = self.rich.as_ref().map(|s| (s.id, if s.reversed { s.sel.start } else { s.sel.end }));
        // A text typed into the field is drawn by the field.
        let field = if self.editing && self.rich.is_none() { self.selected.and_then(|i| self.active_shape(i)).map(|s| (s.id, self.edit_cell.map(|e| (e.1, e.2)))) } else { None };
        let mut all = vec![];
        texts(&slide.shapes, &mut vec![], &mut all);
        let mut out: Vec<(f32, f32, f32)> = vec![];
        for (_, s, cell) in all {
            if s.hidden || turned(s) || field.is_some_and(|f| f.0 == s.id && (cell.is_none() || f.1 == cell)) { continue }
            let (marks, x, y) = match cell {
                None => {
                    let Some(t) = &s.text else { continue };
                    (body_marks(t, s.w as f32 / pt, s.h as f32 / pt, s.text_margins.map(|v| v as f32 / pt)), s.x as f32 / pt, s.y as f32 / pt)
                }
                Some((r, c)) => {
                    let (Some(t), Some((cx, cy, cw, ch))) = (s.table.get(r).and_then(|row| row.get(c)), s.cell_rect(r, c)) else { continue };
                    (cell_marks(t, cw as f32 / pt, ch as f32 / pt), cx as f32 / pt, cy as f32 / pt)
                }
            };
            let at = caret.filter(|c| c.0 == s.id && cell.is_none()).map(|c| c.1);
            out.extend(marks.iter().filter(|m| at.is_none_or(|a| a < m.0.start || a > m.0.end)).map(|m| ((x + m.1) * k, (m.2 - m.1) * k, (y + m.3) * k)));
        }
        if out.is_empty() { return None }
        Some(crate::spell::layer(k, move |b, _, _| out.iter().map(|&(x, w, y)| Squiggle { x: b.origin.x + px(x), width: px(w), baseline: b.origin.y + px(y) }).collect()).into_any_element())
    }

    /// Right-click on the canvas: corrections for the word under the pointer
    /// (a text box of the shown slide, or the field being typed into).
    pub(super) fn spell_right_click(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        self.ext.spell.menu = None;
        if !crate::spell::enabled() || self.master_mode || self.show.is_some() { return }
        if self.editing && self.rich.is_none() {
            let f = self.field.read(cx);
            self.ext.spell.menu = SpellMenu::at(&f.text, f.offset_at(ev.position), ev.position).map(|m| (Target::Field, m));
            return cx.notify();
        }
        let o = self.ext.canvas_origin.get();
        let (mx, my) = (f32::from(ev.position.x - o.x), f32::from(ev.position.y - o.y));
        let Some(slide) = self.pres.slides.get(self.current) else { return };
        let (s, ex, ey) = (self.scale, (mx / self.scale) as i64, (my / self.scale) as i64);
        let mut all = vec![];
        texts(&slide.shapes, &mut vec![], &mut all);
        let Some((place, sh)) = all.into_iter().rev().find(|(_, sh, cell)| cell.is_none() && !sh.hidden && !turned(sh) && ex >= sh.x && ex <= sh.x + sh.w && ey >= sh.y && ey <= sh.y + sh.h).map(|(p, sh, _)| (p, sh)) else { return };
        let Some(t) = &sh.text else { return };
        let (f, l) = Frame::of(sh, t, s * EMU_PER_PT as f32);
        if l.matrix.is_some() { return }
        let (u, v) = f.from_px((mx, my));
        let Some(ln) = l.lines.iter().find(|ln| v < ln.y + ln.height).or(l.lines.last()) else { return };
        let menu = SpellMenu::at(&rich::flat(t), ln.offset_at(u), ev.position);
        self.ext.spell.menu = menu.map(|m| (Target::Text(self.current, place), m));
        cx.notify();
    }

    /// The open right-click menu, over a backdrop that closes it.
    pub(super) fn spell_menu_el(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((_, menu)) = &self.ext.spell.menu else { return vec![] };
        let (pick, close) = (cx.entity().downgrade(), cx.entity().downgrade());
        menu.popup(window, move |choice, window, cx| { pick.update(cx, |v, cx| v.spell_pick(choice, window, cx)).ok(); },
            move |_, cx| { close.update(cx, |v, cx| { v.ext.spell.menu = None; cx.notify() }).ok(); })
    }

    fn spell_pick(&mut self, choice: &MenuChoice, window: &mut Window, cx: &mut Context<Self>) {
        let Some((target, menu)) = self.ext.spell.menu.take() else { return };
        if let MenuChoice::Replace(to) = choice {
            match target {
                Target::Field => self.field.update(cx, |f, cx| f.replace_range(menu.range.clone(), to, cx)),
                Target::Text(slide, place) => {
                    // Text being edited in place is put back first: the change is its own undo step.
                    self.end_edit(window, cx);
                    if !self.editing { self.spell_replace_at(slide, place, menu.range, to, cx); }
                }
            }
        }
        cx.notify();
    }

    /// `range` of the text at `place` becomes `to`, keeping its formatting: one
    /// undo step. Where `to` ends, None when it can't change.
    fn spell_replace_at(&mut self, slide: usize, place: Place, range: Range<usize>, to: &str, cx: &mut Context<Self>) -> Option<usize> {
        self.checkpoint();
        let notes = place == Place::Notes;
        let end = range.start + to.len();
        if !find::replace(&mut self.pres, &Hit { slide, place, range }, to) { self.undo.pop(); return None }
        if notes { self.notes_for = None }
        self.changed(cx);
        Some(end)
    }
}

impl SpellSource for SlidesView {
    type Key = (usize, Place);

    fn spell_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.show.is_some() { return false }
        self.end_edit(window, cx);
        if self.editing { return false }
        self.ext.spell.menu = None;
        true
    }

    /// Slide by slide in z order, notes last on each (like 查找).
    fn spell_segments(&self, _: &App) -> Vec<((usize, Place), String)> {
        let mut out = vec![];
        for (i, slide) in self.pres.slides.iter().enumerate() {
            let mut all = vec![];
            texts(&slide.shapes, &mut vec![], &mut all);
            for (place, s, cell) in all {
                let t = match cell { Some((r, c)) => s.table.get(r).and_then(|row| row.get(c)), None => s.text.as_ref() };
                if let Some(t) = t.filter(|t| !word_art(t)) { out.push(((i, place), rich::flat(t))) }
            }
            if !slide.notes.is_empty() { out.push(((i, Place::Notes), slide.notes.clone())) }
        }
        out
    }

    fn spell_replace(&mut self, key: &(usize, Place), range: Range<usize>, text: &str, _: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        self.spell_replace_at(key.0, key.1.clone(), range, text, cx)
    }

    /// The slide, with the shape (or cell) holding the word selected.
    fn spell_reveal(&mut self, key: &(usize, Place), _: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window, cx);
        if self.editing { return }
        if self.master_mode { self.close_master_view(window, cx); }
        if self.current != key.0 { self.current = key.0; self.clear_animation_selection(); }
        self.group_stack.clear();self.extra_sel.clear();self.cell_sel = None;self.selected = None;
        if let Place::Shape(path) | Place::Cell(path, ..) = &key.1 {
            let (last, groups) = path.split_last().map(|(l, g)| (*l, g.to_vec())).unwrap_or((0, vec![]));
            self.group_stack = groups;self.selected = Some(last);
            if let Place::Cell(_, r, c) = key.1 && let Some(id) = self.active_shape(last).map(|s| s.id) { self.tcell = (r, c); self.cell_sel = Some((id, r, c, r, c)); }
        }
        cx.notify();
    }

    /// From the shown slide on.
    fn spell_start(&self, cx: &App) -> Option<((usize, Place), usize)> {
        self.spell_segments(cx).into_iter().find(|(k, _)| k.0 >= self.current).map(|(k, _)| (k, 0))
    }

    fn spell_family(&self) -> Family { Family::Slides }

    fn spell_dialog(&mut self) -> &mut Option<Entity<SpellDialog>> { &mut self.ext.spell.dialog }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::DocView;
    use crate::spell::{set_enabled, take_painted, test_lock};
    use pureoffice_slides::{Para, Presentation, Run};
    // `gpui::*` brings GPUI's own `test` macro: `#[test]` must stay the built-in one.
    use std::prelude::v1::test;

    fn draw(cx: &mut VisualTestContext) { cx.run_until_parked(); cx.update(|window, app| window.draw(app).clear()) }

    fn body(text: &str) -> TextBody { TextBody { scale: 1., paras: vec![Para { def_size: 24., runs: vec![Run { text: text.into(), ..Default::default() }], ..Default::default() }], ..Default::default() } }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let b = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        cx.simulate_click(b.center(), Modifiers::default());
        draw(cx);
    }

    fn right_click(cx: &mut VisualTestContext, at: Point<Pixels>) {
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        draw(cx);
    }

    fn painted(cx: &mut VisualTestContext) -> Vec<Squiggle> { draw(cx); take_painted(); draw(cx); take_painted() }

    /// The slide's last two shapes: the text box and the table the test adds.
    fn ours(v: &SlidesView) -> (usize, usize) { let n = v.pres.slides[0].shapes.len(); (n - 2, n - 1) }
    fn box_text(view: &Entity<SlidesView>, cx: &mut VisualTestContext) -> String { view.read_with(cx, |v, _| rich::flat(v.pres.slides[0].shapes[ours(v).0].text.as_ref().unwrap())) }
    fn cell_text(view: &Entity<SlidesView>, cx: &mut VisualTestContext) -> String { view.read_with(cx, |v, _| rich::flat(&v.pres.slides[0].shapes[ours(v).1].table[0][0])) }

    /// The text box's squiggles in window px: (x0, x1, baseline).
    fn box_marks(view: &Entity<SlidesView>, cx: &mut VisualTestContext) -> Vec<(Pixels, Pixels, Pixels)> {
        view.read_with(cx, |v, _| {
            let (s, pt, k, o) = (&v.pres.slides[0].shapes[ours(v).0], EMU_PER_PT as f32, v.scale * EMU_PER_PT as f32, v.ext.canvas_origin.get());
            body_marks(s.text.as_ref().unwrap(), s.w as f32 / pt, s.h as f32 / pt, s.text_margins.map(|m| m as f32 / pt)).iter()
                .map(|m| (o.x + px((s.x as f32 / pt + m.1) * k), o.x + px((s.x as f32 / pt + m.2) * k), o.y + px((s.y as f32 / pt + m.3) * k))).collect()
        })
    }

    #[gpui::test]
    fn slides_squiggles_suggestions_dialog_and_switch(cx: &mut TestAppContext) {
        let _lock = test_lock();
        cx.update(|cx| set_enabled(true, cx));
        cx.update(crate::input::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(Presentation::new(), None, "Spell".into(), window, cx));
        cx.simulate_resize(size(px(1500.), px(1000.)));
        view.update(cx, |v, cx| {
            v.insert_shape("rect", true, cx);
            let h = v.pres.size.1;
            let s = v.shape_mut().unwrap();
            s.text = Some(body("We recieve mail today"));
            s.y = h / 10;
            v.insert_table(1, 2, cx);
            let t = v.shape_mut().unwrap();
            t.table[0][0] = body("A lettr here");
            t.table[0][1] = body("ok");
            v.pres.slides[0].notes = "Teh notes".into();
            v.notes_for = None;
            v.selected = None;
        });
        view.update_in(cx, |v, window, _| window.focus(&v.focus));

        // recieve in the text box, lettr in the table cell, Teh in the notes field below the slide.
        let p = painted(cx);
        assert_eq!(p.len(), 3, "{p:?}");
        let notes_top = view.read_with(cx, |v, _| v.ext.canvas_origin.get().y + px(v.pres.size.1 as f32 * v.scale));
        assert_eq!(p.iter().filter(|s| s.baseline > notes_top).count(), 1, "Teh in the notes");
        let marks = box_marks(&view, cx);
        assert_eq!(marks.len(), 1);
        let (x0, x1, base) = marks[0];
        assert!(p.iter().any(|s| (s.x - x0).abs() < px(0.5) && (s.x + s.width - x1).abs() < px(0.5) && (s.baseline - base).abs() < px(0.5)), "{p:?} vs {marks:?}");
        let cell = view.read_with(cx, |v, _| { let t = &v.pres.slides[0].shapes[ours(v).1]; let (x, y, w, h) = t.cell_rect(0, 0).unwrap(); let (o, s) = (v.ext.canvas_origin.get(), v.scale); Bounds::new(o + point(px(x as f32 * s), px(y as f32 * s)), size(px(w as f32 * s), px(h as f32 * s))) });
        assert!(p.iter().any(|s| cell.contains(&point(s.x, s.baseline)) && s.x > cell.left() + px(10.)), "lettr is squiggled in its cell: {p:?} {cell:?}");

        // Right-click recieve: a correction replaces it as one undo step.
        right_click(cx, point((x0 + x1) / 2., base - px(4.)));
        let (target, first) = view.read_with(cx, |v, _| { let (t, m) = v.ext.spell.menu.clone().expect("spell menu"); assert_eq!(m.word, "recieve"); (t, m.suggestions[0].clone()) });
        let (tb, tbl) = view.read_with(cx, |v, _| ours(v));
        assert_eq!(target, Target::Text(0, Place::Shape(vec![tb])));
        click(cx, "spell-fix-0");
        assert_eq!(box_text(&view, cx), format!("We {first} mail today"));
        view.update(cx, |v, cx| v.undo(cx));
        assert_eq!(box_text(&view, cx), "We recieve mail today");

        // Editing the text box in place: the word at the caret is left alone.
        view.update_in(cx, |v, window, cx| { v.selected = Some(tb); v.begin_edit(window, cx); v.rich.as_mut().unwrap().sel = 5..5; });
        assert_eq!(painted(cx).len(), 2, "lettr and Teh only while the caret is in recieve");
        view.update_in(cx, |v, window, cx| v.end_edit(window, cx));

        // Typing into a cell: the field squiggles and corrects; the cell's own squiggle steps aside.
        view.update_in(cx, |v, window, cx| v.begin_table_cell(tbl, 0, 0, window, cx));
        let p = painted(cx);
        assert_eq!(p.len(), 3, "recieve, lettr in the field, Teh: {p:?}");
        let field = p.iter().find(|s| cell.contains(&point(s.x, s.baseline))).copied().expect("field squiggle");
        right_click(cx, point(field.x + field.width / 2., field.baseline - px(4.)));
        assert!(view.read_with(cx, |v, _| v.ext.spell.menu.as_ref().is_some_and(|m| m.0 == Target::Field && m.1.word == "lettr")));
        click(cx, "spell-fix-0");
        view.update_in(cx, |v, window, cx| v.end_edit(window, cx));
        let fixed = cell_text(&view, cx);
        assert!(fixed.starts_with("A ") && fixed.ends_with(" here") && !fixed.contains("lettr"), "{fixed}");
        view.update(cx, |v, cx| v.undo(cx));
        assert_eq!(cell_text(&view, cx), "A lettr here");

        // F7: recieve, lettr, then Teh in the notes; each change one undo step.
        view.update_in(cx, |v, window, _| { v.selected = None; window.focus(&v.focus) });
        cx.simulate_keystrokes("f7");
        draw(cx);
        let dialog = view.read_with(cx, |v, _| v.ext.spell.dialog.clone()).expect("F7 opens the dialog");
        assert!(view.read_with(cx, |v, cx| v.modal_open(cx)));
        let word = |cx: &mut VisualTestContext| dialog.read_with(cx, |d, _| d.word().map(String::from));
        assert_eq!(word(cx).as_deref(), Some("recieve"));
        assert_eq!(view.read_with(cx, |v, _| v.selected), Some(tb), "the text box with the word is selected");
        click(cx, "spell-change");
        assert_eq!(word(cx).as_deref(), Some("lettr"));
        click(cx, "spell-change");
        assert_eq!(word(cx).as_deref(), Some("Teh"));
        click(cx, "spell-change");
        assert!(dialog.read_with(cx, |d, _| d.is_done() && d.changes() == 3));
        assert!(!box_text(&view, cx).contains("recieve") && !cell_text(&view, cx).contains("lettr"));
        assert!(!view.read_with(cx, |v, _| v.pres.slides[0].notes.starts_with("Teh ")));
        click(cx, "spell-close");
        assert!(view.read_with(cx, |v, _| v.ext.spell.dialog.is_none()));
        for _ in 0..3 { view.update(cx, |v, cx| v.undo(cx)); }
        assert_eq!((box_text(&view, cx), cell_text(&view, cx)), ("We recieve mail today".into(), "A lettr here".into()));
        assert_eq!(view.read_with(cx, |v, _| v.pres.slides[0].notes.clone()), "Teh notes");

        // 输入时检查拼写 off: no squiggles, no menu.
        cx.update(|_, cx| set_enabled(false, cx));
        assert!(painted(cx).is_empty());
        right_click(cx, point((x0 + x1) / 2., base - px(4.)));
        assert!(view.read_with(cx, |v, _| v.ext.spell.menu.is_none()));
        cx.update(|_, cx| set_enabled(true, cx));
    }
}
