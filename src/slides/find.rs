//! 查找和替换 (⌘F / ⌘H): a floating bar over the canvas. Matches in text
//! boxes, shapes, table cells and (optionally) notes are found by
//! `pureoffice_slides::find`; the current one is selected and marked on the
//! slide, replacements are one undo step each.

use super::SlidesView;
use super::textedit::{Frame, poly};
use crate::{fd, input::{TextField, TextFieldEvent}};
use gpui::*;
use pureoffice_opc::Family;
use pureoffice_slides::find::{self, Hit, Options, Place};
use pureoffice_slides::{EMU_PER_PT, Kind, Shape};

pub(super) struct FindBar {
    pub query: Entity<TextField>,
    pub with: Entity<TextField>,
    pub replace: bool,
    pub opts: Options,
    pub hits: Vec<Hit>,
    pub at: Option<usize>,
    pub status: Option<SharedString>,
}

fn tr(zh: &'static str, en: &'static str) -> &'static str { crate::settings::tr(zh, en) }

fn shape_at<'a>(shapes: &'a [Shape], path: &[usize]) -> Option<&'a Shape> {
    let (first, rest) = path.split_first()?;let mut s = shapes.get(*first)?;
    for i in rest { s = s.children.get(*i)?; }
    Some(s)
}

impl SlidesView {
    /// Opens the bar (`replace`: with the 替换为 row), the selected words as the query.
    pub fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.show.is_some() { return; }
        let picked = self.rich.as_ref().filter(|s| !s.sel.is_empty()).and_then(|s| self.rich_body().map(|t| pureoffice_slides::rich::flat(&t)[s.sel.clone()].to_string())).filter(|t| !t.contains(['\n', '\u{b}']));
        self.end_edit(window, cx);if self.editing { return; }
        if self.ext.find.is_none() {
            let query = cx.new(|cx| TextField::new(tr("查找内容", "Find"), cx));
            let with = cx.new(|cx| TextField::new(tr("替换为", "Replace with"), cx));
            let a = cx.subscribe_in(&query, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.find_step(true, window, cx),
                TextFieldEvent::ShiftSubmit => v.find_step(false, window, cx),
                TextFieldEvent::Cancel => v.close_find(window, cx),
                TextFieldEvent::Changed => { if let Some(f) = v.ext.find.as_mut() { f.at = None; f.status = None; } v.find_refresh(cx); }
                _ => {}
            });
            let b = cx.subscribe_in(&with, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.find_replace(window, cx),
                TextFieldEvent::Cancel => v.close_find(window, cx),
                _ => {}
            });
            self._subs.extend([a, b]);
            self.ext.find = Some(FindBar { query, with, replace, opts: Options::default(), hits: vec![], at: None, status: None });
        }
        let Some(f) = self.ext.find.as_mut() else { return };
        f.replace = replace;
        let query = f.query.clone();
        if let Some(t) = picked { query.update(cx, |q, cx| q.set_text(&t, cx)); }
        query.update(cx, |q, cx| q.select_all_text(cx));
        self.find_refresh(cx);
        window.focus(&query.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ext.find = None;window.focus(&self.focus);cx.notify();
    }

    fn find_query(&self, cx: &App) -> String { self.ext.find.as_ref().map(|f| f.query.read(cx).text.clone()).unwrap_or_default() }

    /// Recomputes the matches (after an edit or a change of options), keeping the current one if it's still there.
    pub(super) fn find_refresh(&mut self, cx: &mut Context<Self>) {
        let q = self.find_query(cx);
        let Some(f) = self.ext.find.as_mut() else { return };
        let old = f.at.and_then(|i| f.hits.get(i).cloned());
        f.hits = find::find_all(&self.pres, &q, f.opts);
        f.at = old.and_then(|h| f.hits.iter().position(|x| *x == h));
        cx.notify();
    }

    /// Puts back the text being edited and finds the matches in it: those from
    /// before are not where they were. Typing in the bar goes on. False when the edit can't end.
    fn find_settle(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let typing = self.ext.find.as_ref().and_then(|f| [&f.query, &f.with].into_iter().map(|t| t.focus_handle(cx)).find(|h| h.is_focused(window)));
        self.end_edit(window, cx);
        if self.editing { return false; }
        if let Some(h) = typing { window.focus(&h); }
        self.find_refresh(cx);
        true
    }

    /// 查找下一个 / 上一个: from the current match, else from the current slide.
    pub fn find_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find_settle(window, cx) { return; }
        let current = self.current;
        let q = self.find_query(cx);
        let Some(f) = self.ext.find.as_mut() else { return };
        let n = f.hits.len();
        if n == 0 { f.at = None; f.status = Some(if q.is_empty() { tr("请输入要查找的内容", "Enter text to find").into() } else { crate::localized_format!("找不到“{}”", "No matches for “{}”", q).into() }); cx.notify(); return; }
        let next = match f.at {
            Some(i) => if forward { (i + 1) % n } else { (i + n - 1) % n },
            None if forward => f.hits.iter().position(|h| h.slide >= current).unwrap_or(0),
            None => f.hits.iter().rposition(|h| h.slide <= current).unwrap_or(n - 1),
        };
        self.show_hit(next, window, cx);
    }

    fn show_hit(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.ext.find.as_ref().and_then(|f| f.hits.get(i).cloned()) else { return };
        self.end_edit(window, cx);if self.editing { return; }
        if self.master_mode { self.close_master_view(window, cx); }
        self.clear_curve_mode();
        if self.current != hit.slide { self.current = hit.slide; self.clear_animation_selection(); }
        self.group_stack.clear();self.extra_sel.clear();self.cell_sel = None;self.selected = None;
        match &hit.place {
            Place::Shape(path) | Place::Cell(path, ..) => {
                let (last, groups) = path.split_last().map(|(l, g)| (*l, g.to_vec())).unwrap_or((0, vec![]));
                self.group_stack = groups;self.selected = Some(last);
                if let Place::Cell(_, r, c) = hit.place && let Some(id) = self.active_shape(last).map(|s| s.id) { self.tcell = (r, c); self.cell_sel = Some((id, r, c, r, c)); }
            }
            Place::Notes => {}
        }
        let n = self.ext.find.as_ref().map(|f| f.hits.len()).unwrap_or(0);
        if let Some(f) = self.ext.find.as_mut() {
            f.at = Some(i);
            let place = if hit.place == Place::Notes { tr("（备注）", " (notes)") } else { "" };
            f.status = Some(crate::localized_format!("第 {} 处，共 {} 处{}", "Match {} of {}{}", i + 1, n, place).into());
        }
        cx.notify();
    }

    /// 替换: the current match (finding one first), then on to the next.
    pub fn find_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find_settle(window, cx) { return; }
        let Some(f) = self.ext.find.as_ref() else { return };
        let Some(i) = f.at else { return self.find_step(true, window, cx) };
        let Some(hit) = f.hits.get(i).cloned() else { return };
        let with = f.with.read(cx).text.clone();
        self.checkpoint();
        if !find::replace(&mut self.pres, &hit, &with) { self.undo.pop(); return; }
        // The notes field still holds the old text, and writes it back when typed in.
        if hit.place == Place::Notes { self.notes_for = None; }
        self.changed(cx);
        let q = self.find_query(cx);
        let Some(f) = self.ext.find.as_mut() else { return };
        f.hits = find::find_all(&self.pres, &q, f.opts);
        // Matches before the replaced one are unchanged; skip any inside the new text.
        let next = (i..f.hits.len()).find(|&j| { let h = &f.hits[j]; !(h.slide == hit.slide && h.place == hit.place && h.range.start < hit.range.start + with.len()) });
        match next.or((!f.hits.is_empty()).then_some(0)) {
            Some(j) => self.show_hit(j, window, cx),
            None => { f.at = None; f.status = Some(tr("已全部替换", "All replaced").into()); cx.notify(); }
        }
    }

    /// 全部替换: one undo step.
    pub fn find_replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let q = self.find_query(cx);
        let Some(f) = self.ext.find.as_ref() else { return };
        let (with, opts) = (f.with.read(cx).text.clone(), f.opts);
        if q.is_empty() || !self.find_settle(window, cx) { return; }
        self.checkpoint();
        let n = find::replace_all(&mut self.pres, &q, &with, opts);
        if n == 0 { self.undo.pop(); } else { if opts.notes { self.notes_for = None; } self.changed(cx); }
        if let Some(f) = self.ext.find.as_mut() { f.at = None; f.status = Some(crate::localized_format!("已替换 {} 处", "Replaced {}", n).into()); }
        self.find_refresh(cx);
    }

    fn find_toggle(&mut self, which: u8, cx: &mut Context<Self>) {
        if let Some(f) = self.ext.find.as_mut() { match which { 0 => f.opts.case = !f.opts.case, 1 => f.opts.whole = !f.opts.whole, _ => f.opts.notes = !f.opts.notes } f.at = None; f.status = None; }
        self.find_refresh(cx);
    }

    /// The matches on the shown slide, the current one in orange (the writer's find colours).
    pub(super) fn find_highlight(&mut self, _cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.ext.find.as_ref()?;
        if self.master_mode || f.hits.is_empty() { return None; }
        let slide = self.pres.slides.get(self.current)?;
        let k = self.scale * EMU_PER_PT as f32;
        let mut quads: Vec<([(f32, f32); 4], bool)> = vec![];
        for (i, h) in f.hits.iter().enumerate().filter(|(_, h)| h.slide == self.current) {
            let Place::Shape(path) = &h.place else { continue };
            let Some(sh) = shape_at(&slide.shapes, path).filter(|s| s.kind == Kind::Shape) else { continue };
            let Some(t) = &sh.text else { continue };
            let (fr, l) = Frame::of(sh, t, k);
            quads.extend(fr.shade(&l, h.range.clone()).into_iter().map(|q| (q, f.at == Some(i))));
        }
        if quads.is_empty() { return None; }
        Some(canvas(|_, _, _| {}, move |b, _, window, _| {
            for (q, current) in &quads { if let Some(p) = poly(b.origin, q) { window.paint_path(p, if *current { crate::theme::ca(0xff9200, 0.45) } else { crate::theme::ca(0xfff100, 0.35) }); } }
        }).absolute().top_0().left_0().size_full().into_any_element())
    }

    pub(super) fn find_bar_el(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(f) = &self.ext.find else { return div().into_any_element() };
        const F: Family = Family::Slides;
        let row = || div().flex().items_center().gap(px(6.));
        let mut card = fd::card("slides-find").debug_selector(|| "slides-find".into()).w(px(380.)).p(px(12.)).gap(px(8.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(row().child(fd::input(&f.query).flex_1())
                .child(fd::icon_button("slides-find-prev", "arrow_up", "上一个").on_click(cx.listener(|v, _, w, cx| v.find_step(false, w, cx))))
                .child(fd::icon_button("slides-find-next", "arrow_down", "下一个").debug_selector(|| "slides-find-next".into()).on_click(cx.listener(|v, _, w, cx| v.find_step(true, w, cx))))
                .child(fd::icon_button("slides-find-close", "dismiss", "关闭").on_click(cx.listener(|v, _, w, cx| v.close_find(w, cx)))));
        if f.replace {
            card = card.child(row().child(fd::input(&f.with).flex_1())
                .child(fd::secondary("slides-find-replace", tr("替换", "Replace")).min_w(px(64.)).debug_selector(|| "slides-find-replace".into()).on_click(cx.listener(|v, _, w, cx| v.find_replace(w, cx))))
                .child(fd::secondary("slides-find-replace-all", tr("全部替换", "Replace All")).min_w(px(64.)).debug_selector(|| "slides-find-replace-all".into()).on_click(cx.listener(|v, _, w, cx| v.find_replace_all(w, cx)))));
        } else {
            card = card.child(row().child(fd::subtle("slides-find-show-replace", "edit", tr("替换…", "Replace…")).on_click(cx.listener(|v, _, w, cx| v.open_find(true, w, cx)))));
        }
        card = card.child(row().gap(px(14.))
            .child(fd::checkbox("slides-find-case", tr("区分大小写", "Match case"), f.opts.case, F).debug_selector(|| "slides-find-case".into()).on_click(cx.listener(|v, _, _, cx| v.find_toggle(0, cx))))
            .child(fd::checkbox("slides-find-whole", tr("全字匹配", "Whole words"), f.opts.whole, F).debug_selector(|| "slides-find-whole".into()).on_click(cx.listener(|v, _, _, cx| v.find_toggle(1, cx))))
            .child(fd::checkbox("slides-find-notes", tr("包括备注", "Include notes"), f.opts.notes, F).debug_selector(|| "slides-find-notes".into()).on_click(cx.listener(|v, _, _, cx| v.find_toggle(2, cx)))));
        if let Some(s) = &f.status { card = card.child(fd::hint(s.clone())); }
        div().absolute().top(px(8.)).right(px(16.)).child(card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::SlidesView;
    use gpui::{Focusable as _, Modifiers, TestAppContext, VisualTestContext};
    use pureoffice_slides::{Para, Presentation, Run, Shape, TextBody};

    fn deck() -> Presentation {
        let mut p = Presentation::new();
        p.add_slide(Some(0), None);
        let body = |t: &str| TextBody { scale: 1., paras: vec![Para { def_size: 18., runs: vec![Run { text: t.into(), ..Default::default() }], ..Default::default() }], ..Default::default() };
        for (i, t) in ["alpha Beta", "beta gamma beta"].into_iter().enumerate() {
            let mut s = Shape::new(100 + i as u32, "Box", "rect", (100_000, 100_000, 4_000_000, 800_000));s.text = Some(body(t));p.slides[i].shapes.push(s);p.slides[i].dirty = true;
        }
        p.slides[1].notes = "beta in notes".into();
        p
    }
    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }
    fn texts(v: &SlidesView) -> Vec<String> { v.pres.slides.iter().map(|s| s.shapes.iter().filter_map(|s| s.text.as_ref()).map(|t| t.plain()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("|")).collect() }

    #[gpui::test]
    fn find_walks_slides_and_replace_is_undoable(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(deck(), None, "Find".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(900.)));
        view.update_in(cx, |v, window, cx| v.open_find(true, window, cx));
        cx.run_until_parked();
        cx.simulate_input("beta");
        cx.simulate_keystrokes("enter");
        draw(cx);
        view.update(cx, |v, _| {
            let f = v.ext.find.as_ref().unwrap();
            assert_eq!(f.hits.len(), 3, "case-insensitive: Beta, beta, beta (notes off)");
            assert_eq!((v.current, v.selected, f.at), (0, Some(v.pres.slides[0].shapes.len() - 1), Some(0)), "the box after the layout's placeholders");
        });
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, _| assert_eq!((v.current, v.ext.find.as_ref().unwrap().at), (1, Some(1)), "on to the next slide"));
        let case = cx.debug_bounds("slides-find-case").expect("区分大小写");
        cx.simulate_click(case.center(), Modifiers::default());
        view.update(cx, |v, _| assert_eq!(v.ext.find.as_ref().unwrap().hits.len(), 2));
        // 替换 the current match, then 全部替换 the rest — each one undo step.
        view.update(cx, |v, cx| v.ext.find.as_ref().unwrap().with.update(cx, |f, cx| f.set_text("delta", cx)));
        view.update_in(cx, |v, w, cx| { v.find_step(true, w, cx); v.find_replace(w, cx); });
        view.update(cx, |v, _| assert_eq!(texts(v), ["alpha Beta", "delta gamma beta"]));
        draw(cx);
        let all = cx.debug_bounds("slides-find-replace-all").expect("全部替换");
        cx.simulate_click(all.center(), Modifiers::default());
        view.update(cx, |v, _| assert_eq!(texts(v), ["alpha Beta", "delta gamma delta"]));
        view.update(cx, |v, cx| { v.undo(cx); assert_eq!(texts(v), ["alpha Beta", "delta gamma beta"]); v.undo(cx); assert_eq!(texts(v), ["alpha Beta", "beta gamma beta"]); });
        // Notes join in when asked; Esc closes the bar.
        view.update(cx, |v, cx| { v.find_toggle(0, cx); v.find_toggle(2, cx); assert_eq!(v.ext.find.as_ref().unwrap().hits.len(), 4); });
        view.update_in(cx, |v, w, cx| v.open_find(false, w, cx));
        cx.simulate_keystrokes("escape");
        view.update(cx, |v, _| assert!(v.ext.find.is_none()));
    }

    #[gpui::test]
    fn replacing_in_notes_refreshes_the_notes_field(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let mut p = deck();
        p.slides[1].notes = "beta one, beta two, beta three".into();
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(p, None, "Notes".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(900.)));
        view.update_in(cx, |v, w, cx| {
            v.current = 1;v.pres.slides[1].shapes.clear();v.open_find(true, w, cx);
            let f = v.ext.find.as_ref().unwrap();let (query, with) = (f.query.clone(), f.with.clone());
            query.update(cx, |f, cx| f.set_text("beta", cx));with.update(cx, |f, cx| f.set_text("delta", cx));
            v.find_toggle(2, cx);
        });
        draw(cx);
        let field = |v: &SlidesView, cx: &gpui::App| v.notes.read(cx).text.clone();
        view.update(cx, |v, cx| assert_eq!(field(v, cx), "beta one, beta two, beta three"));
        // 替换 one, then 全部替换 the rest: the field follows both.
        view.update_in(cx, |v, w, cx| { let i = v.ext.find.as_ref().unwrap().hits.iter().position(|h| h.slide == 1).unwrap(); v.show_hit(i, w, cx); v.find_replace(w, cx); });
        draw(cx);
        view.update(cx, |v, cx| { assert_eq!(v.current, 1); assert_eq!(field(v, cx), "delta one, beta two, beta three"); });
        view.update_in(cx, |v, w, cx| v.find_replace_all(w, cx));
        draw(cx);
        view.update(cx, |v, cx| assert_eq!(field(v, cx), "delta one, delta two, delta three"));
        // Typing in the notes keeps the replacements.
        view.update_in(cx, |v, w, cx| w.focus(&v.notes.focus_handle(cx)));
        cx.simulate_input("!");
        view.update(cx, |v, _| { let n = &v.pres.slides[1].notes; assert!(n.contains('!') && !n.contains("beta") && n.matches("delta").count() == 3, "{n}"); });
    }

    /// A cell still being edited when 替换, 查找下一个 or 全部替换 is used: they work on what it says now.
    #[gpui::test]
    fn replacing_puts_back_the_cell_being_edited_first(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let mut p = Presentation::new();
        let cell = |s: &str| TextBody { scale: 1., paras: vec![Para { def_size: 14., runs: vec![Run { text: s.into(), ..Default::default() }], ..Default::default() }], ..Default::default() };
        let mut t = Shape::new(5, "Table", "rect", (0, 0, 2_000_000, 1_000_000));t.kind = pureoffice_slides::Kind::Table;
        t.table = vec![vec![cell("cat dog"), cell("a cat")]];p.slides[0].shapes = vec![t];
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(p, None, "Find".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(900.)));
        let cells = |v: &SlidesView| v.pres.slides[0].shapes[0].table[0].iter().map(|c| c.plain()).collect::<Vec<_>>();
        let at = |v: &SlidesView| { let f = v.ext.find.as_ref().unwrap();(f.at, f.at.map(|i| f.hits[i].range.clone())) };
        view.update_in(cx, |v, w, cx| {
            v.open_find(true, w, cx);
            let f = v.ext.find.as_ref().unwrap();let (query, with) = (f.query.clone(), f.with.clone());
            query.update(cx, |f, cx| f.set_text("cat", cx));with.update(cx, |f, cx| f.set_text("cow", cx));
            v.find_step(true, w, cx);
            assert_eq!(at(v), (Some(0), Some(0..3)));
        });
        let edit = |cx: &mut VisualTestContext, text: &str| {
            view.update_in(cx, |v, w, cx| { v.begin_table_cell(0, 0, 0, w, cx);v.field.update(cx, |f, cx| f.set_text(text, cx)); });
            draw(cx);
            // Back in the bar, the cell is still being edited.
            view.update_in(cx, |v, w, cx| { assert!(v.editing);w.focus(&v.ext.find.as_ref().unwrap().with.focus_handle(cx)); });
            draw(cx);
        };
        edit(cx, "big cat dog");
        let button = cx.debug_bounds("slides-find-replace").expect("替换");
        cx.simulate_click(button.center(), Modifiers::default());
        view.update(cx, |v, _| { assert_eq!(cells(v), ["big cat dog", "a cat"], "no match there any more: on to the next");assert_eq!(at(v), (Some(0), Some(4..7))); });
        cx.simulate_click(button.center(), Modifiers::default());
        view.update(cx, |v, _| { assert_eq!(cells(v), ["big cow dog", "a cat"]);assert_eq!(at(v), (Some(0), Some(2..5))); });
        // Enter in 替换为 does the same, and the bar keeps the caret.
        edit(cx, "cat, big cow dog");
        cx.simulate_keystrokes("enter");
        view.update_in(cx, |v, w, cx| { assert_eq!(cells(v), ["cat, big cow dog", "a cow"]);assert!(v.ext.find.as_ref().unwrap().with.focus_handle(cx).is_focused(w)); });
        view.update(cx, |v, cx| { v.undo(cx);assert_eq!(cells(v), ["cat, big cow dog", "a cat"]);v.undo(cx);assert_eq!(cells(v), ["big cow dog", "a cat"]); });
        // 查找下一个 finds what was just typed.
        edit(cx, "no match");
        view.update_in(cx, |v, w, cx| { v.find_step(true, w, cx);assert_eq!((v.tcell, at(v)), ((0, 1), (Some(0), Some(2..5)))); });
        edit(cx, "cat cat");
        view.update_in(cx, |v, w, cx| { v.find_replace_all(w, cx);assert_eq!(cells(v), ["cow cow", "a cow"]); });
    }

    #[gpui::test]
    fn find_selects_table_cells_and_group_members(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let mut p = Presentation::new();
        let mut t = Shape::new(5, "Table", "rect", (0, 0, 2_000_000, 1_000_000));t.kind = pureoffice_slides::Kind::Table;
        let cell = |s: &str| TextBody { scale: 1., paras: vec![Para { def_size: 14., runs: vec![Run { text: s.into(), ..Default::default() }], ..Default::default() }], ..Default::default() };
        t.table = vec![vec![cell("a"), cell("needle")]];
        let mut g = Shape::new(6, "Group", "rect", (0, 0, 2_000_000, 1_000_000));g.kind = pureoffice_slides::Kind::Group;
        let mut inner = Shape::new(7, "Inner", "rect", (0, 0, 100_000, 100_000));inner.text = Some(cell("needle too"));g.children.push(inner);
        p.slides[0].shapes = vec![t, g];
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(p, None, "Find".into(), window, cx));
        view.update_in(cx, |v, window, cx| v.open_find(false, window, cx));
        cx.simulate_input("needle");
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, _| { assert_eq!((v.selected, v.tcell), (Some(0), (0, 1))); assert_eq!(v.cell_sel, Some((5, 0, 1, 0, 1))); });
        cx.simulate_keystrokes("enter");
        view.update(cx, |v, _| assert_eq!((v.group_stack.clone(), v.selected), (vec![1], Some(0)), "inside the group"));
    }
}
