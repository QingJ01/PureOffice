//! 文本框内编辑: typing, selecting and formatting part of a text box in
//! place. The shape's own text is edited live (one undo step per editing
//! session), drawn by the same layout as the canvas, thumbnails and PDF, with
//! the caret and selection painted over it.

use super::SlidesView;
use super::text::Layout;
use crate::input::{Backspace, Cancel, Copy, Cut, Delete, DocumentEnd, DocumentHome, Down, End, Home, Left, Paste, Redo, Right, SelectAll, SelectLeft, SelectRight, ShiftSubmit, ShiftTab, Submit, Tab, Undo, Up};
use gpui::*;
use pureoffice_slides::{EMU_PER_PT, Kind, Para, Run, TextBody, rich};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

/// Formatted text last copied here: pasting the same plain text brings the runs back.
static CLIP: Mutex<Option<(String, TextBody)>> = Mutex::new(None);

pub(super) struct Session {
    pub id: u32,
    pub sel: Range<usize>,
    pub reversed: bool,
    pub marked: Option<Range<usize>>,
    /// What typing at a collapsed caret takes after B / I / 字号… with nothing selected.
    pub pending: Option<Run>,
    undo: Vec<(TextBody, Range<usize>)>,
    redo: Vec<(TextBody, Range<usize>)>,
    last: Option<(&'static str, Instant)>,
    /// The presentation history got its step for this session.
    checkpointed: bool,
    selecting: bool,
    /// A Ribbon command ran: give the caret its focus back.
    refocus: bool,
    pub focus: FocusHandle,
    /// The slide's top-left in the window, from the last paint.
    origin: Rc<Cell<Point<Pixels>>>,
    cache: Option<(TextBody, [f32; 7], Frame, Layout)>,
    goal: Option<f32>,
}

/// Text frame ↔ slide px for the edited shape.
#[derive(Clone, Copy)]
pub(super) struct Frame { x: f32, y: f32, w: f32, h: f32, rot: f32, k: f32, matrix: Option<[f32; 6]> }

fn apply(m: [f32; 6], (x, y): (f32, f32)) -> (f32, f32) { (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]) }
fn invert(m: [f32; 6]) -> [f32; 6] {
    let det = m[0] * m[3] - m[1] * m[2];if det.abs() < 1e-9 { return [1., 0., 0., 1., 0., 0.]; }
    let (a, b, c, d) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    [a, b, c, d, -(a * m[4] + c * m[5]), -(b * m[4] + d * m[5])]
}

impl Frame {
    /// `sh`'s text frame at `k` px per pt, with its layout.
    pub fn of(sh: &pureoffice_slides::Shape, body: &TextBody, k: f32) -> (Frame, Layout) {
        let pt = EMU_PER_PT as f32;let (w, h) = (sh.w as f32 / pt, sh.h as f32 / pt);
        let l = super::text::layout(body, w, h, sh.text_margins.map(|v| v as f32 / pt));
        (Frame { x: sh.x as f32 / pt, y: sh.y as f32 / pt, w, h, rot: sh.rot, k, matrix: l.matrix }, l)
    }
    /// The four corners (slide px) of a text-frame rectangle.
    pub fn quad(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> [(f32, f32); 4] { [self.to_px((x0, y0)), self.to_px((x1, y0)), self.to_px((x1, y1)), self.to_px((x0, y1))] }
    /// Shading over flat text `range`, line by line.
    pub fn shade(&self, l: &Layout, range: Range<usize>) -> Vec<[(f32, f32); 4]> {
        let mut out = vec![];
        for ln in l.lines.iter().filter(|ln| ln.end >= range.start && ln.start <= range.end) {
            let (a, b) = (range.start.max(ln.start), range.end.min(ln.end));
            let x0 = ln.caret_x(a);let x1 = if range.end > ln.end { ln.caret_x(ln.end) + 4. } else { ln.caret_x(b) };
            if x1 > x0 { out.push(self.quad(x0, ln.y, x1, ln.y + ln.height)); }
        }
        out
    }
    /// Text frame (pt) → slide px.
    pub fn to_px(&self, p: (f32, f32)) -> (f32, f32) {
        let p = self.matrix.map(|m| apply(m, p)).unwrap_or(p);
        let p = apply(super::text::rotation(self.rot, self.w / 2., self.h / 2.), p);
        ((self.x + p.0) * self.k, (self.y + p.1) * self.k)
    }
    pub fn from_px(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let p = (x / self.k - self.x, y / self.k - self.y);
        let p = apply(invert(super::text::rotation(self.rot, self.w / 2., self.h / 2.)), p);
        self.matrix.map(|m| apply(invert(m), p)).unwrap_or(p)
    }
}

fn utf16_len(s: &str) -> usize { s.encode_utf16().count() }

/// A filled quad (slide px from `origin`).
pub(super) fn poly(origin: Point<Pixels>, q: &[(f32, f32); 4]) -> Option<Path<Pixels>> {
    let mut p = PathBuilder::fill();
    for (i, &(x, y)) in q.iter().enumerate() { let at = point(origin.x + px(x), origin.y + px(y)); if i == 0 { p.move_to(at) } else { p.line_to(at) } }
    p.close();p.build().ok()
}

impl SlidesView {
    /// Starts editing the selected shape's text in place; `at` (slide px)
    /// puts the caret there, otherwise all the text is selected.
    pub(super) fn rich_begin(&mut self, at: Option<(f32, f32)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.shape_mut() else { return };
        if s.kind != Kind::Shape { return; }
        let id = s.id;
        let len = s.text.as_ref().map(|t| rich::flat(t).len()).unwrap_or(0);
        let focus = cx.focus_handle();
        self.rich = Some(Session { id, sel: 0..len, reversed: false, marked: None, pending: None, undo: vec![], redo: vec![], last: None, checkpointed: false, selecting: false, refocus: false, focus: focus.clone(), origin: Rc::new(Cell::new(point(px(0.), px(0.)))), cache: None, goal: None });
        self.editing = true;
        if let Some(p) = at && let Some(off) = self.rich_offset_at(p) { self.rich_move(off, false); }
        window.defer(cx, move |window, _| window.focus(&focus));
        cx.notify();
    }

    /// Ends the session: the text was edited live, so nothing is left to apply.
    pub(super) fn rich_end(&mut self) -> bool { if self.rich.take().is_some() { self.editing = false; true } else { false } }

    pub(super) fn rich_focus(&self) -> Option<FocusHandle> { self.rich.as_ref().map(|s| s.focus.clone()) }

    /// The edited text (an empty paragraph when the shape has none yet).
    pub(super) fn rich_body(&self) -> Option<TextBody> {
        let s = self.rich.as_ref()?;
        let sh = self.selected.and_then(|i| self.active_shape(i)).filter(|sh| sh.id == s.id)?;
        let mut t = sh.text.clone().unwrap_or_default();rich::ensure_para(&mut t);Some(t)
    }

    pub(super) fn rich_frame(&mut self) -> Option<(Frame, Layout)> {
        let s = self.rich.as_ref()?;
        let sh = self.selected.and_then(|i| self.active_shape(i)).filter(|sh| sh.id == s.id)?;
        let pt = EMU_PER_PT as f32;
        let key = [sh.x as f32, sh.y as f32, sh.w as f32, sh.h as f32, sh.rot, self.scale, sh.text_margins.iter().sum::<i64>() as f32];
        let sh = sh.clone();let body = self.rich_body()?;let k = self.scale * pt;
        let s = self.rich.as_mut()?;
        match &s.cache {
            Some((b, kk, f, l)) if *b == body && *kk == key => Some((*f, l.clone())),
            _ => { let (f, l) = Frame::of(&sh, &body, k); s.cache = Some((body, key, f, l.clone())); Some((f, l)) }
        }
    }

    #[cfg(test)]
    fn rich_layout_for_test(&self) -> (Frame, Layout) {
        let sh = self.selected.and_then(|i| self.active_shape(i)).unwrap();
        Frame::of(sh, &self.rich_body().unwrap(), self.scale * EMU_PER_PT as f32)
    }

    fn rich_offset_at(&mut self, p: (f32, f32)) -> Option<usize> {
        let (f, l) = self.rich_frame()?;
        let (u, v) = f.from_px(p);
        let line = l.lines.iter().position(|ln| v < ln.y + ln.height).unwrap_or(l.lines.len().saturating_sub(1));
        l.lines.get(line).map(|ln| ln.offset_at(u)).or(Some(0))
    }

    fn rich_cursor(&self) -> usize { self.rich.as_ref().map(|s| if s.reversed { s.sel.start } else { s.sel.end }).unwrap_or(0) }

    /// Moves the caret (or, `extend`, the selection's moving end) to `off`.
    fn rich_move(&mut self, off: usize, extend: bool) {
        let Some(s) = self.rich.as_mut() else { return };
        if extend {
            let anchor = if s.reversed { s.sel.end } else { s.sel.start };
            s.reversed = off < anchor;
            s.sel = off.min(anchor)..off.max(anchor);
        } else { s.sel = off..off; s.reversed = false; }
        s.pending = None;s.marked = None;
    }

    fn rich_text(&self) -> String { self.rich_body().map(|t| rich::flat(&t)).unwrap_or_default() }

    /// Applies an edit to the live text; `coalesce` merges quick repeats of the
    /// same kind (typing) into one in-session undo step.
    fn rich_apply(&mut self, coalesce: Option<&'static str>, cx: &mut Context<Self>, f: impl FnOnce(&mut TextBody, &mut Session)) -> bool {
        let Some(mut s) = self.rich.take() else { return false };
        if !self.shape_mut().is_some_and(|sh| sh.id == s.id) { self.rich = Some(s); return false; }
        if !s.checkpointed { self.checkpoint(); s.checkpointed = true; }
        let Some(sh) = self.shape_mut() else { self.rich = Some(s); return false };
        let body = sh.text.get_or_insert_with(|| TextBody { scale: 1., ..Default::default() });
        rich::ensure_para(body);
        let now = Instant::now();
        let merge = coalesce.is_some() && s.last.is_some_and(|(k, t)| Some(k) == coalesce && now.duration_since(t) < Duration::from_secs(2));
        if !merge { s.undo.push((body.clone(), s.sel.clone())); s.redo.clear(); if s.undo.len() > 200 { s.undo.remove(0); } }
        s.last = coalesce.map(|k| (k, now));
        f(body, &mut s);
        sh.dirty = true;
        self.rich = Some(s);
        self.changed(cx);
        true
    }

    /// Types `text` over the selection (or the IME's marked range).
    pub(super) fn rich_insert(&mut self, text: &str, range: Option<Range<usize>>, cx: &mut Context<Self>) {
        let kind = if text.contains(['\n', rich::BREAK]) { None } else { Some("type") };
        self.rich_apply(kind, cx, |t, s| {
            let r = range.or(s.marked.take()).unwrap_or(s.sel.clone());
            let style = s.pending.take().unwrap_or_else(|| rich::style_at(t, r.start));
            let at = rich::replace(t, r, text, &style);
            s.sel = at..at;s.reversed = false;s.goal = None;
        });
    }

    fn rich_delete(&mut self, forward: bool, cx: &mut Context<Self>) {
        let text = self.rich_text();
        let Some(s) = self.rich.as_ref() else { return };
        let mut r = s.sel.clone();
        if r.is_empty() {
            let c = r.start;
            r = if forward { c..text[c..].grapheme_indices(true).nth(1).map(|(i, _)| c + i).unwrap_or(text.len()) } else { text[..c].grapheme_indices(true).next_back().map(|(i, _)| i).unwrap_or(0)..c };
            if r.is_empty() { return; }
        }
        self.rich_apply(Some("delete"), cx, |t, s| { rich::replace(t, r.clone(), "", &Run::default()); s.sel = r.start..r.start; s.reversed = false; s.goal = None; });
    }

    fn rich_step(&mut self, dir: i32, extend: bool, word: bool, cx: &mut Context<Self>) {
        let text = self.rich_text();let c = self.rich_cursor();
        let Some(s) = self.rich.as_ref() else { return };
        let off = if !extend && !s.sel.is_empty() { if dir < 0 { s.sel.start } else { s.sel.end } }
            else if word && dir < 0 { text[..c].unicode_word_indices().next_back().map(|(i, _)| i).unwrap_or(0) }
            else if word { text[c..].unicode_word_indices().find(|(i, w)| *i + w.len() > 0).map(|(i, w)| c + i + w.len()).unwrap_or(text.len()) }
            else if dir < 0 { text[..c].grapheme_indices(true).next_back().map(|(i, _)| i).unwrap_or(0) }
            else { text[c..].grapheme_indices(true).nth(1).map(|(i, _)| c + i).unwrap_or(text.len()) };
        self.rich_move(off, extend);
        if let Some(s) = self.rich.as_mut() { s.goal = None; }
        cx.notify();
    }

    /// Up / Down by line, keeping the column the move started from.
    fn rich_line(&mut self, dir: i32, extend: bool, cx: &mut Context<Self>) {
        let c = self.rich_cursor();
        let Some((_, l)) = self.rich_frame() else { return };
        let Some(i) = l.line_of(c, true) else { return };
        let goal = self.rich.as_ref().and_then(|s| s.goal).unwrap_or_else(|| l.lines[i].caret_x(c));
        let off = match i as i32 + dir { j if j < 0 => 0, j if j as usize >= l.lines.len() => self.rich_text().len(), j => l.lines[j as usize].offset_at(goal) };
        self.rich_move(off, extend);
        if let Some(s) = self.rich.as_mut() { s.goal = Some(goal); }
        cx.notify();
    }

    fn rich_line_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        let c = self.rich_cursor();
        let Some((_, l)) = self.rich_frame() else { return };
        let off = l.line_of(c, !end).map(|i| if end { l.lines[i].end } else { l.lines[i].start }).unwrap_or(c);
        self.rich_move(off, extend);cx.notify();
    }

    fn rich_selected(&self) -> Option<(String, TextBody)> {
        let s = self.rich.as_ref()?;if s.sel.is_empty() { return None; }
        let t = self.rich_body()?;let text = rich::flat(&t)[s.sel.clone()].to_string();
        let span = rich::paras_in(&t, s.sel.clone());let starts = rich::starts(&t);
        let paras = span.map(|pi| {
            let a = s.sel.start.max(starts[pi]) - starts[pi];let b = s.sel.end.min(starts[pi] + rich::para_text(&t.paras[pi]).len()).saturating_sub(starts[pi]);
            let mut p = t.paras[pi].clone();let mut one = TextBody { paras: vec![p.clone()], scale: 1., ..Default::default() };
            // Shift+Enter breaks travel too ("\n" runs; pasting turns them back).
            p.runs = rich::copied_runs(&one, a..b.max(a));one.paras.clear();
            p
        }).collect();
        Some((text.replace(rich::BREAK, "\n"), TextBody { paras, ..t }))
    }

    fn rich_copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        let Some((text, body)) = self.rich_selected() else { return };
        crate::clipboard::write_text(text.clone(), cx);
        *CLIP.lock().unwrap_or_else(|e| e.into_inner()) = Some((text, body));
        if cut { self.rich_delete(false, cx); }
    }

    fn rich_paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = crate::clipboard::read_text(cx) else { return };
        let rich_clip = CLIP.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|c| c.0 == text);
        match rich_clip {
            Some((_, mut from)) => {
                // A link's relationship id is only good on the slide (or in the file) it came from.
                let part = self.active_master_part().map(str::to_string).or_else(|| self.pres.slides.get(self.current).map(|s| s.part.clone()));
                if let Some(part) = part.filter(|_| self.rich.is_some()) {
                    // A slide number is this slide's from now on.
                    let number = if self.master_mode { "‹#›".into() } else { self.pres.slide_number(self.current).to_string() };
                    for r in from.paras.iter_mut().flat_map(|p| &mut p.runs) {
                        if let Some((id, url)) = &mut r.link { *id = self.pres.part_link_rel(&part, url); }
                        if r.field.as_deref() == Some("slidenum") { r.text.clone_from(&number); }
                    }
                }
                self.rich_apply(None, cx, |t, s| { let at = rich::paste(t, s.sel.clone(), &from);s.sel = at..at;s.reversed = false; });
            }
            None => self.rich_insert(&text, None, cx),
        }
    }

    pub(super) fn rich_history(&mut self, redo: bool, cx: &mut Context<Self>) {
        let Some(mut s) = self.rich.take() else { return };
        let Some(sh) = self.shape_mut().filter(|sh| sh.id == s.id) else { self.rich = Some(s); return };
        let current = (sh.text.clone().unwrap_or_default(), s.sel.clone());
        let next = if redo { s.redo.pop() } else { s.undo.pop() };
        if let Some((body, sel)) = next {
            if redo { s.undo.push(current); } else { s.redo.push(current); }
            sh.text = Some(body);sh.dirty = true;s.sel = sel;s.reversed = false;s.pending = None;s.last = None;
            self.rich = Some(s);self.changed(cx);
        } else { self.rich = Some(s); }
    }

    /// B / I / 字号… while editing: the selection's runs, or what typing at the
    /// caret takes next.
    pub(super) fn rich_style(&mut self, f: impl Fn(&mut Run, f32), cx: &mut Context<Self>) {
        let Some(body) = self.rich_body() else { return };
        let Some(s) = self.rich.as_mut() else { return };
        if s.sel.is_empty() {
            let mut r = s.pending.clone().unwrap_or_else(|| rich::style_at(&body, s.sel.start));
            let d = body.paras.get(rich::locate(&body, s.sel.start).0).map(|p| p.def_size).unwrap_or(18.);
            f(&mut r, d);s.pending = Some(r);s.refocus = true;cx.notify();return;
        }
        let range = s.sel.clone();s.refocus = true;
        self.rich_apply(None, cx, |t, _| rich::format(t, range.clone(), &f));
    }

    /// 格式刷 over the selected text.
    pub(super) fn rich_paint(&mut self, look: &rich::RunLook, cx: &mut Context<Self>) {
        let Some(s) = self.rich.as_mut() else { return };let range = s.sel.clone();s.refocus = true;
        self.rich_apply(None, cx, |t, _| rich::paint(t, range, look));
    }

    /// How the selection's first text looks, or what the caret would type.
    pub(super) fn rich_look(&self) -> Option<rich::RunLook> {
        let s = self.rich.as_ref()?;let t = self.rich_body()?;
        rich::look_in(&t, s.sel.clone()).or_else(|| Some(rich::look(&t, t.paras.get(rich::locate(&t, s.sel.start).0)?, self.rich_runs()?.first()?)))
    }

    /// Paragraph commands while editing: the paragraphs the selection touches.
    pub(super) fn rich_paras(&mut self, f: impl Fn(&mut Para), cx: &mut Context<Self>) {
        let Some(s) = self.rich.as_mut() else { return };let range = s.sel.clone();s.refocus = true;
        self.rich_apply(None, cx, |t, _| { for i in rich::paras_in(t, range.clone()) { f(&mut t.paras[i]); } });
    }

    /// The runs the Ribbon reflects: the selection's, else the caret's style.
    pub(super) fn rich_runs(&self) -> Option<Vec<Run>> {
        let s = self.rich.as_ref()?;let t = self.rich_body()?;
        if s.sel.is_empty() { return Some(vec![s.pending.clone().unwrap_or_else(|| rich::style_at(&t, s.sel.start))]); }
        let runs = rich::runs_in(&t, s.sel.clone());
        Some(if runs.is_empty() { vec![rich::style_at(&t, s.sel.start)] } else { runs })
    }

    pub(super) fn rich_para_list(&self) -> Option<Vec<Para>> {
        let s = self.rich.as_ref()?;let t = self.rich_body()?;
        Some(rich::paras_in(&t, s.sel.clone()).map(|i| t.paras[i].clone()).collect())
    }

    /// The default size of the caret's paragraph.
    pub(super) fn rich_def_size(&self) -> Option<f32> {
        let s = self.rich.as_ref()?;let t = self.rich_body()?;t.paras.get(rich::locate(&t, s.sel.start).0).map(|p| p.def_size)
    }

    fn rich_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;let cmd = k.modifiers.platform || (cfg!(not(target_os = "macos")) && k.modifiers.control);
        let handled = match (k.key.as_str(), cmd, k.modifiers.shift, k.modifiers.alt) {
            ("b", true, false, _) => { let on = !self.runs_all(|r| r.bold); self.style_runs(move |r, _| r.bold = on, cx); true }
            ("i", true, false, _) => { let on = !self.runs_all(|r| r.italic); self.style_runs(move |r, _| r.italic = on, cx); true }
            ("u", true, false, _) => { let on = !self.runs_all(|r| r.underline); self.style_runs(move |r, _| r.underline = on, cx); true }
            ("." | ">", true, true, _) => { self.style_runs(|r, d| r.size = Some(r.size.unwrap_or(d) + 2.), cx); true }
            ("," | "<", true, true, _) => { self.style_runs(|r, d| r.size = Some((r.size.unwrap_or(d) - 2.).max(1.)), cx); true }
            ("up", false, shift, _) if shift => { self.rich_line(-1, true, cx); true }
            ("down", false, shift, _) if shift => { self.rich_line(1, true, cx); true }
            ("left", false, shift, true) => { self.rich_step(-1, shift, true, cx); true }
            ("right", false, shift, true) => { self.rich_step(1, shift, true, cx); true }
            ("left", true, true, _) => { self.rich_line_edge(false, true, cx); true }
            ("right", true, true, _) => { self.rich_line_edge(true, true, cx); true }
            ("home", false, true, _) => { self.rich_line_edge(false, true, cx); true }
            ("end", false, true, _) => { self.rich_line_edge(true, true, cx); true }
            _ => false,
        };
        let _ = window;
        if handled { cx.stop_propagation(); }
    }

    fn rich_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.rich.as_ref() else { return };
        window.focus(&s.focus);
        let o = s.origin.get();let p = (f32::from(ev.position.x - o.x), f32::from(ev.position.y - o.y));
        let Some(off) = self.rich_offset_at(p) else { return };
        let text = self.rich_text();
        match ev.click_count {
            2 => { let (a, b) = text.split_word_bound_indices().map(|(i, w)| (i, i + w.len())).find(|(a, b)| *a <= off && off < *b).unwrap_or((off, off)); self.rich_move(a, false); self.rich_move(b, true); }
            n if n >= 3 => { let t = self.rich_body().unwrap_or_default(); let pi = rich::locate(&t, off).0; let a = rich::starts(&t)[pi]; self.rich_move(a, false); self.rich_move(a + rich::para_text(&t.paras[pi]).len(), true); }
            _ => { self.rich_move(off, ev.modifiers.shift); if let Some(s) = self.rich.as_mut() { s.selecting = true; } }
        }
        cx.stop_propagation();cx.notify();
    }

    fn rich_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.rich.as_ref() else { return };
        if !s.selecting { return; }
        if ev.pressed_button != Some(MouseButton::Left) { if let Some(s) = self.rich.as_mut() { s.selecting = false; } return; }
        let o = s.origin.get();
        if let Some(off) = self.rich_offset_at((f32::from(ev.position.x - o.x), f32::from(ev.position.y - o.y))) { self.rich_move(off, true); cx.notify(); }
    }

    /// The caret, selection and input layer over the slide canvas (slide px).
    pub(super) fn rich_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(s) = self.rich.as_mut() && std::mem::take(&mut s.refocus) && !s.focus.is_focused(window) { let f = s.focus.clone(); window.defer(cx, move |w, _| w.focus(&f)); }
        let (f, l) = self.rich_frame()?;
        let s = self.rich.as_ref()?;
        let (sel, cursor, marked, origin, focus) = (s.sel.clone(), self.rich_cursor(), s.marked.clone(), s.origin.clone(), s.focus.clone());
        let quad = |x0: f32, y0: f32, x1: f32, y1: f32| f.quad(x0, y0, x1, y1);
        let shades = if sel.is_empty() { vec![] } else { f.shade(&l, sel.clone()) };
        let mut lines = vec![];
        if let Some(m) = marked { for ln in l.lines.iter().filter(|ln| ln.end >= m.start && ln.start <= m.end) { let y = ln.y + ln.height * 0.9; lines.push(quad(ln.caret_x(m.start.max(ln.start)), y, ln.caret_x(m.end.min(ln.end)), y + 0.75)); } }
        let caret = l.line_of(cursor, true).map(|i| { let ln = &l.lines[i]; let x = ln.caret_x(cursor); quad(x, ln.y, x + 1.5 / f.k.max(0.01), ln.y + ln.height) })
            .or_else(|| Some(quad(f.w / 2., f.h / 2. - 9., f.w / 2. + 1.5 / f.k.max(0.01), f.h / 2. + 9.)));
        let entity = cx.entity();
        let focused = focus.clone();
        let paint = canvas(|_, _, _| {}, move |b, _, window, cx| {
            origin.set(b.origin);
            window.handle_input(&focused, ElementInputHandler::new(b, entity.clone()), cx);
            let poly = |q: &[(f32, f32); 4]| poly(b.origin, q);
            for q in &shades { if let Some(p) = poly(q) { window.paint_path(p, crate::theme::Theme::selection()); } }
            for q in &lines { if let Some(p) = poly(q) { window.paint_path(p, gpui::black()); } }
            if sel.is_empty() && let Some(q) = &caret && let Some(p) = poly(q) { window.paint_path(p, gpui::black()); }
        }).absolute().top_0().left_0().size_full();
        // The shape's box (axis-aligned around a turned frame) takes the mouse and keys.
        let corners = [f.to_px((0., 0.)), f.to_px((f.w, 0.)), f.to_px((f.w, f.h)), f.to_px((0., f.h))];
        let (x0, y0) = corners.iter().fold((f32::MAX, f32::MAX), |a, p| (a.0.min(p.0), a.1.min(p.1)));
        let (x1, y1) = corners.iter().fold((f32::MIN, f32::MIN), |a, p| (a.0.max(p.0), a.1.max(p.1)));
        let input = div().id("slide-text-edit").debug_selector(|| "slide-text-edit".into()).absolute().left(px(x0)).top(px(y0)).w(px((x1 - x0).max(4.))).h(px((y1 - y0).max(4.)))
            .track_focus(&focus).key_context("TextField").cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|v, _: &Backspace, _, cx| v.rich_delete(false, cx)))
            .on_action(cx.listener(|v, _: &Delete, _, cx| v.rich_delete(true, cx)))
            .on_action(cx.listener(|v, _: &Left, _, cx| v.rich_step(-1, false, false, cx)))
            .on_action(cx.listener(|v, _: &Right, _, cx| v.rich_step(1, false, false, cx)))
            .on_action(cx.listener(|v, _: &SelectLeft, _, cx| v.rich_step(-1, true, false, cx)))
            .on_action(cx.listener(|v, _: &SelectRight, _, cx| v.rich_step(1, true, false, cx)))
            .on_action(cx.listener(|v, _: &Home, _, cx| v.rich_line_edge(false, false, cx)))
            .on_action(cx.listener(|v, _: &End, _, cx| v.rich_line_edge(true, false, cx)))
            .on_action(cx.listener(|v, _: &DocumentHome, _, cx| { v.rich_move(0, false); cx.notify(); }))
            .on_action(cx.listener(|v, _: &DocumentEnd, _, cx| { let n = v.rich_text().len(); v.rich_move(n, false); cx.notify(); }))
            .on_action(cx.listener(|v, _: &SelectAll, _, cx| { let n = v.rich_text().len(); v.rich_move(0, false); v.rich_move(n, true); cx.notify(); }))
            .on_action(cx.listener(|v, _: &Copy, _, cx| v.rich_copy(false, cx)))
            .on_action(cx.listener(|v, _: &Cut, _, cx| v.rich_copy(true, cx)))
            .on_action(cx.listener(|v, _: &Paste, _, cx| v.rich_paste(cx)))
            .on_action(cx.listener(|v, _: &Submit, _, cx| v.rich_insert("\n", None, cx)))
            .on_action(cx.listener(|v, _: &ShiftSubmit, _, cx| v.rich_insert("\u{b}", None, cx)))
            .on_action(cx.listener(|v, _: &Cancel, w, cx| if v.painter_on() { v.ext.painter = None; cx.notify(); } else { v.end_edit(w, cx) }))
            .on_action(cx.listener(|v, _: &Up, _, cx| v.rich_line(-1, false, cx)))
            .on_action(cx.listener(|v, _: &Down, _, cx| v.rich_line(1, false, cx)))
            .on_action(cx.listener(|v, _: &Undo, _, cx| v.rich_history(false, cx)))
            .on_action(cx.listener(|v, _: &Redo, _, cx| v.rich_history(true, cx)))
            .on_action(cx.listener(|v, _: &Tab, _, cx| v.rich_paras(|p| p.level = (p.level + 1).min(8), cx)))
            .on_action(cx.listener(|v, _: &ShiftTab, _, cx| v.rich_paras(|p| p.level = p.level.saturating_sub(1), cx)))
            .on_key_down(cx.listener(Self::rich_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::rich_mouse_down))
            .on_mouse_move(cx.listener(Self::rich_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, cx| { if let Some(s) = v.rich.as_mut() { s.selecting = false; }
            if v.painter_on() { v.paint_selection(cx); } }));
        Some(div().absolute().top_0().left_0().size_full().child(paint).child(input).into_any_element())
    }

    fn to16(text: &str, o: usize) -> usize { utf16_len(&text[..o.min(text.len())]) }
    fn from16(text: &str, o16: usize) -> usize { let mut n = 0; for (i, ch) in text.char_indices() { if n >= o16 { return i; } n += ch.len_utf16(); } text.len() }
}

impl EntityInputHandler for SlidesView {
    fn text_for_range(&mut self, range: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        self.rich.as_ref()?;let text = self.rich_text();
        let r = Self::from16(&text, range.start)..Self::from16(&text, range.end);
        actual.replace(Self::to16(&text, r.start)..Self::to16(&text, r.end));
        Some(text[r].to_string())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let s = self.rich.as_ref()?;let text = self.rich_text();
        Some(UTF16Selection { range: Self::to16(&text, s.sel.start)..Self::to16(&text, s.sel.end), reversed: s.reversed })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let s = self.rich.as_ref()?;let m = s.marked.clone()?;let text = self.rich_text();
        Some(Self::to16(&text, m.start)..Self::to16(&text, m.end))
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) { if let Some(s) = self.rich.as_mut() { s.marked = None; } }
    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.rich.is_none() { return; }
        let flat = self.rich_text();
        let r = range.map(|r| Self::from16(&flat, r.start)..Self::from16(&flat, r.end));
        self.rich_insert(text, r, cx);
        if let Some(s) = self.rich.as_mut() { s.marked = None; }
    }
    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, new_sel: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        if self.rich.is_none() { return; }
        let flat = self.rich_text();
        let r = range.map(|r| Self::from16(&flat, r.start)..Self::from16(&flat, r.end)).or_else(|| self.rich.as_ref().and_then(|s| s.marked.clone())).unwrap_or_else(|| self.rich.as_ref().map(|s| s.sel.clone()).unwrap_or(0..0));
        self.rich_apply(Some("type"), cx, |t, s| {
            let style = s.pending.clone().unwrap_or_else(|| rich::style_at(t, r.start));
            rich::replace(t, r.clone(), text, &style);
            s.marked = (!text.is_empty()).then(|| r.start..r.start + text.len());
            let flat = rich::flat(t);
            s.sel = new_sel.map(|ns| { let base = SlidesView::to16(&flat, r.start); SlidesView::from16(&flat, base + ns.start)..SlidesView::from16(&flat, base + ns.end) }).unwrap_or(r.start + text.len()..r.start + text.len());
            s.reversed = false;
        });
    }
    fn bounds_for_range(&mut self, range: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let text = self.rich_text();let off = Self::from16(&text, range.start);
        let (f, l) = self.rich_frame()?;let i = l.line_of(off, true)?;let ln = &l.lines[i];
        let (x, y) = f.to_px((ln.caret_x(off), ln.y));let (_, y1) = f.to_px((ln.caret_x(off), ln.y + ln.height));
        Some(Bounds::from_corners(bounds.origin + point(px(x), px(y.min(y1))), bounds.origin + point(px(x + 1.), px(y.max(y1)))))
    }
    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let o = self.rich.as_ref()?.origin.get();
        let off = self.rich_offset_at((f32::from(p.x - o.x), f32::from(p.y - o.y)))?;
        Some(Self::to16(&self.rich_text(), off))
    }
}

#[cfg(test)]
mod tests {
    /// What was copied is one for the whole app: tests that copy take turns.
    static CLIP_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    use super::super::SlidesView;
    use crate::office::DocView;
    use gpui::{AppContext, Context, Entity, IntoElement, Modifiers, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window, div, px, size};
    use pureoffice_slides::Run;

    struct Host { slides: Entity<SlidesView> }
    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let ribbon = self.slides.update(cx, |v, cx| v.ribbon(window, cx).expect("Slides ribbon"));
            div().size_full().flex().flex_col().child(ribbon).child(div().flex_1().child(self.slides.clone()))
        }
    }
    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }
    fn runs(v: &SlidesView) -> Vec<Run> { v.selected.and_then(|i| v.active_shape(i)).and_then(|s| s.text.clone()).map(|t| t.paras.into_iter().flat_map(|p| p.runs).collect()).unwrap_or_default() }

    fn setup(cx: &mut TestAppContext) -> (Entity<SlidesView>, &mut VisualTestContext) {
        cx.update(crate::input::bind_keys);
        let (host, cx) = cx.add_window_view(|window, cx| Host { slides: cx.new(|cx| SlidesView::build(pureoffice_slides::Presentation::new(), None, "Rich".into(), window, cx)) });
        let view = host.update(cx, |h, _| h.slides.clone());
        cx.simulate_resize(size(px(1500.), px(1000.)));
        view.update(cx, |v, cx| v.insert_shape("rect", true, cx));
        draw(cx);
        view.update_in(cx, |v, window, cx| v.begin_edit(window, cx));
        cx.run_until_parked();
        draw(cx);
        (view, cx)
    }

    #[gpui::test]
    fn ribbon_formats_only_the_selected_words_and_reflects_the_caret(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx);
        view.update(cx, |v, _| assert!(v.rich.as_ref().is_some_and(|s| !s.sel.is_empty()), "editing starts with the text selected"));
        cx.simulate_input("hello world");
        draw(cx);
        view.update(cx, |v, _| assert_eq!(runs(v).iter().map(|r| r.text.as_str()).collect::<String>(), "hello world"));
        cx.simulate_keystrokes("shift-left shift-left shift-left shift-left shift-left");
        draw(cx);
        let bold = cx.debug_bounds("sl-b").expect("加粗 on the Ribbon");
        cx.simulate_click(bold.center(), Modifiers::default());
        draw(cx);
        view.update(cx, |v, _| {
            assert_eq!(runs(v).iter().map(|r| (r.text.as_str(), r.bold)).collect::<Vec<_>>(), [("hello ", false), ("world", true)]);
            assert!(v.runs_all(|r| r.bold), "加粗 shows on for the selection");
            assert!(v.rich_focus().is_some_and(|_| v.editing), "still editing after the Ribbon click");
        });
        // The caret in the plain word (← first collapses to the selection's start): the Ribbon follows it.
        cx.simulate_keystrokes("left left left");
        view.update(cx, |v, _| assert!(!v.runs_all(|r| r.bold)));
        // Size and colour for the next characters typed at the caret.
        view.update(cx, |v, cx| { v.style_runs(|r, _| r.size = Some(32.), cx); v.style_runs(|r, _| r.color = Some(0xC00000), cx); });
        view.update(cx, |v, _| assert_eq!(v.font_value().1, "32"));
        cx.simulate_input("X");
        draw(cx);
        view.update(cx, |v, _| {
            let r = runs(v);
            assert_eq!(r.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["hell", "X", "o ", "world"]);
            assert_eq!((r[1].size, r[1].color), (Some(32.), Some(0xC00000)));
            assert_eq!(r[0].size, Some(18.), "the neighbours keep their size");
        });
        // ⌘B / ⌘I on a selection made with the keyboard.
        cx.simulate_keystrokes("shift-right shift-right cmd-i");
        view.update(cx, |v, _| assert_eq!(runs(v).iter().filter(|r| r.italic).map(|r| r.text.as_str()).collect::<String>(), "o "));
        // Esc ends editing; one undo step takes the whole session back.
        cx.simulate_keystrokes("escape");
        draw(cx);
        view.update(cx, |v, cx| {
            assert!(!v.editing && v.rich.is_none());
            let at = v.selected;
            v.undo(cx);
            v.selected = at;
            assert_eq!(runs(v).iter().map(|r| r.text.as_str()).collect::<String>(), crate::settings::tr("单击编辑文本", "Click to edit text"));
        });
    }

    #[gpui::test]
    fn enter_breaks_and_in_session_undo_keep_run_formats(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx);
        cx.simulate_input("ab");
        view.update(cx, |v, cx| v.style_runs(|r, _| r.underline = true, cx));
        cx.simulate_input("cd");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("ef");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("g");
        draw(cx);
        view.update(cx, |v, _| {
            let t = v.rich_body().unwrap();
            assert_eq!(pureoffice_slides::rich::flat(&t), "abcd\nef\u{b}g");
            assert!(t.paras[0].runs[1].underline && !t.paras[0].runs[0].underline);
            assert!(t.paras[1].runs.iter().filter(|r| r.text != "\n").all(|r| r.underline), "the new paragraph types on in the caret's format");
        });
        // ⌘Z inside the box undoes the last edits only, keeping the session.
        cx.simulate_keystrokes("cmd-z");
        view.update(cx, |v, _| assert!(v.rich.is_some() && pureoffice_slides::rich::flat(&v.rich_body().unwrap()).starts_with("abcd")));
        cx.simulate_keystrokes("cmd-shift-z");
        view.update(cx, |v, _| assert_eq!(pureoffice_slides::rich::flat(&v.rich_body().unwrap()), "abcd\nef\u{b}g"));
        // Backspace at a paragraph start joins it to the previous one.
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_keystrokes("backspace");
        view.update(cx, |v, _| assert_eq!(pureoffice_slides::rich::flat(&v.rich_body().unwrap()), ""));
    }

    #[gpui::test]
    fn cut_and_paste_keep_shift_enter_breaks(cx: &mut TestAppContext) {
        let _clip = CLIP_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let (view, cx) = setup(cx);
        cx.simulate_input("one");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("two");
        cx.simulate_keystrokes("cmd-a");
        let flat = |v: &SlidesView| pureoffice_slides::rich::flat(&v.rich_body().unwrap());
        view.update(cx, |v, cx| { v.rich_copy(true, cx); assert_eq!(flat(v), ""); });
        view.update(cx, |v, cx| { v.rich_paste(cx); assert_eq!(flat(v), "one\u{b}two"); v.rich_paste(cx); assert_eq!(flat(v), "one\u{b}twoone\u{b}two"); });
    }

    /// The copied text's links work on the slide pasted into, and a second paragraph keeps its own alignment and number.
    #[gpui::test]
    fn pasting_on_another_slide_keeps_links_and_paragraph_formatting(cx: &mut TestAppContext) {
        let _clip = CLIP_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let (view, cx) = setup(cx);
        cx.simulate_input("site");
        cx.simulate_keystrokes("cmd-a");
        view.update(cx, |v, cx| { let id = v.pres.link_rel(0, "https://example.com/a"); v.style_runs(move |r, _| r.link = Some((id.clone(), "https://example.com/a".into())), cx); });
        cx.simulate_keystrokes("right enter");
        cx.simulate_input("next");
        view.update(cx, |v, cx| v.rich_paras(|p| { p.align = pureoffice_slides::Align::Center; p.bullet = true; p.numbered = true; }, cx));
        cx.simulate_keystrokes("cmd-a");
        view.update_in(cx, |v, window, cx| {
            v.rich_copy(false, cx);
            v.end_edit(window, cx);
            v.new_slide(cx);
            // The same id already goes somewhere else here.
            v.pres.link_rel(1, "https://example.org/other");
            v.insert_shape("rect", true, cx);
        });
        draw(cx);
        view.update_in(cx, |v, window, cx| { v.begin_edit(window, cx); v.rich_paste(cx); v.end_edit(window, cx); });
        view.update(cx, |v, _| {
            let id = v.selected.and_then(|i| v.active_shape(i)).unwrap().id;
            let back = pureoffice_slides::Presentation::open(&v.pres.clone().save().unwrap()).unwrap();
            let t = back.slides[1].shapes.iter().find(|s| s.id == id).unwrap().text.clone().unwrap();
            assert_eq!(pureoffice_slides::rich::flat(&t), "site\nnext");
            assert_eq!(t.paras[0].runs[0].link.as_ref().map(|l| l.1.as_str()), Some("https://example.com/a"));
            assert_eq!(t.paras.iter().map(|p| (p.align, p.numbered)).collect::<Vec<_>>(), [(t.paras[0].align, false), (pureoffice_slides::Align::Center, true)]);
        });
    }

    /// 插入 › 形状, typed into, saved and opened: white on the fill, as on screen.
    #[gpui::test]
    fn a_new_shapes_text_is_white_after_saving(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx);
        view.update_in(cx, |v, window, cx| { v.end_edit(window, cx);v.insert_shape("rect", false, cx);v.begin_edit(window, cx); });
        cx.run_until_parked();
        draw(cx);
        cx.simulate_input("white");
        view.update_in(cx, |v, window, cx| {
            v.end_edit(window, cx);
            let back = pureoffice_slides::Presentation::open(&v.pres.clone().save().unwrap()).unwrap();
            for p in [&v.pres, &back] {
                let t = p.slides[0].shapes.last().unwrap().text.as_ref().unwrap();
                assert_eq!((t.plain().as_str(), t.paras[0].runs[0].color.unwrap_or(t.color)), ("white", 0xFFFFFF));
            }
        });
    }

    /// A slide number copied from one slide shows the number of the slide it
    /// is pasted into and goes on following it; part of one is only digits.
    #[gpui::test]
    fn a_pasted_slide_number_follows_its_new_slide(cx: &mut TestAppContext) {
        let _clip = CLIP_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let (view, cx) = setup(cx);
        view.update_in(cx, |v, window, cx| {
            let text = |v: &SlidesView, slide: usize| pureoffice_slides::rich::flat(v.pres.slides[slide].shapes.last().unwrap().text.as_ref().unwrap());
            v.end_edit(window, cx);
            for _ in 0..11 { v.new_slide(cx); }
            assert_eq!((v.current, v.pres.slides.len()), (11, 12));
            v.insert_shape("rect", true, cx);
            let i = v.selected.unwrap();
            let run = |t: &str, field: Option<&str>| Run { text: t.into(), field: field.map(Into::into), ..Default::default() };
            v.active_vec_mut().unwrap()[i].text.as_mut().unwrap().paras[0].runs = vec![run("第", None), run("12", Some("slidenum")), run("页", None)];
            v.begin_edit(window, cx);
            v.rich_apply(None, cx, |_, s| s.sel = 0.."第12页".len());
            v.rich_copy(false, cx);
            v.end_edit(window, cx);
            v.current = 1;
            v.insert_shape("rect", true, cx);v.begin_edit(window, cx);
            let all = |v: &SlidesView| 0..pureoffice_slides::rich::flat(&v.rich_body().unwrap()).len();
            let r = all(v);v.rich_apply(None, cx, |_, s| s.sel = r);
            v.rich_paste(cx);
            assert_eq!(v.rich.as_ref().unwrap().sel, "第2页".len().."第2页".len(), "the caret is after it");
            v.end_edit(window, cx);
            assert_eq!(text(v, 1), "第2页");
            v.pres.move_slide(1, 4);
            assert_eq!(text(v, 4), "第5页");
            // Numbered from 10 on, the same paste shows 11.
            v.pres.first_number = 10;v.current = 1;
            v.insert_shape("rect", true, cx);v.begin_edit(window, cx);
            let r = all(v);v.rich_apply(None, cx, |_, s| s.sel = r);
            v.rich_paste(cx);v.end_edit(window, cx);
            assert_eq!(text(v, 1), "第11页");
            v.delete_shape(cx);v.pres.first_number = 1;
            let back = pureoffice_slides::Presentation::open(&v.pres.clone().save().unwrap()).unwrap();
            assert_eq!(back.slides[4].shapes.last().unwrap().text.as_ref().unwrap().paras[0].runs[1].field.as_deref(), Some("slidenum"));
            // Only the "1" of "12".
            v.current = 11;v.selected = Some(i);v.begin_edit(window, cx);
            v.rich_apply(None, cx, |_, s| s.sel = 0.."第1".len());
            v.rich_copy(false, cx);
            v.end_edit(window, cx);
            v.current = 2;
            v.insert_shape("rect", true, cx);v.begin_edit(window, cx);
            let r = all(v);v.rich_apply(None, cx, |_, s| s.sel = r);
            v.rich_paste(cx);v.end_edit(window, cx);
            v.pres.refresh_fields();
            assert_eq!(text(v, 2), "第1");
        });
    }

    /// 「单击此处添加标题」 and the like go as soon as the placeholder is typed
    /// into, and stay gone once it has text.
    #[gpui::test]
    fn placeholders_drop_their_prompt_while_and_after_typing(cx: &mut TestAppContext) {
        use gpui::EntityInputHandler;
        cx.update(crate::input::bind_keys);
        let (host, cx) = cx.add_window_view(|window, cx| Host { slides: cx.new(|cx| SlidesView::build(pureoffice_slides::Presentation::new(), None, "Prompt".into(), window, cx)) });
        let view = host.update(cx, |h, _| h.slides.clone());
        cx.simulate_resize(size(px(1500.), px(1000.)));
        // Slide 1: title and subtitle; slide 2 (新建幻灯片): title and body.
        view.update(cx, |v, cx| v.new_slide(cx));
        draw(cx);
        let prompt = |v: &SlidesView, slide: usize, i: usize| super::super::draw::prompt(v, &v.pres.slides[slide].shapes[i]);
        for slide in [0, 1] {
            let n = view.update(cx, |v, cx| { v.current = slide; v.selected = None; cx.notify(); v.pres.slides[slide].shapes.len() });
            draw(cx);
            for i in 0..n {
                let kind = view.update(cx, |v, _| v.pres.slides[slide].shapes[i].ph.clone().unwrap().0);
                view.update(cx, |v, _| assert!(prompt(v, slide, i).is_some(), "{kind}: prompts while empty"));
                view.update_in(cx, |v, w, cx| { v.selected = Some(i); v.begin_edit(w, cx); });
                cx.run_until_parked();
                draw(cx);
                view.update(cx, |v, _| assert_eq!(prompt(v, slide, i), None, "{kind}: the caret, not the prompt"));
                // An input method's marked text, then the committed words.
                view.update_in(cx, |v, w, cx| v.replace_and_mark_text_in_range(None, "nian", None, w, cx));
                view.update(cx, |v, _| assert_eq!(prompt(v, slide, i), None, "{kind}: none under marked text"));
                view.update_in(cx, |v, w, cx| v.replace_text_in_range(None, "年度", w, cx));
                cx.simulate_input(" Q4");
                draw(cx);
                view.update(cx, |v, _| { assert_eq!(v.pres.slides[slide].shapes[i].text.as_ref().unwrap().plain(), "年度 Q4"); assert_eq!(prompt(v, slide, i), None, "{kind}: none under the typed text"); });
                cx.simulate_keystrokes("escape");
                draw(cx);
                view.update(cx, |v, _| { assert!(!v.editing); assert_eq!(prompt(v, slide, i), None, "{kind}: none once typed"); });
            }
        }
        // The field over a placeholder (the editor before in-place editing) hides its prompt too.
        view.update(cx, |v, cx| { v.new_slide(cx); v.selected = Some(0); v.editing = true; });
        view.update(cx, |v, _| { let c = v.current; assert_eq!(prompt(v, c, 0), None); assert!(prompt(v, c, 1).is_some(), "the other placeholder still prompts"); });
    }

    #[gpui::test]
    fn clicking_places_the_caret_and_drag_selects(cx: &mut TestAppContext) {
        let (view, cx) = setup(cx);
        cx.simulate_input("abcdefgh");
        draw(cx);
        let edit = cx.debug_bounds("slide-text-edit").expect("the in-place editor");
        // The text box is left-aligned: its left edge goes before 'a'.
        let left = gpui::point(edit.origin.x + px(2.), edit.center().y);
        cx.simulate_click(left, Modifiers::default());
        view.update(cx, |v, _| assert_eq!(v.rich.as_ref().unwrap().sel, 0..0));
        cx.simulate_keystrokes("shift-right shift-right");
        view.update(cx, |v, _| {
            let s = v.rich.as_ref().unwrap();
            assert_eq!(s.sel, 0..2);
            let (f, l) = v.rich_layout_for_test();
            let x0 = l.lines[0].caret_x(0);let x2 = l.lines[0].caret_x(2);
            assert!(x2 > x0 && f.k > 0.);
        });
    }
}
