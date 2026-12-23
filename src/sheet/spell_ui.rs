//! 拼写检查 in 表格: red squiggles under misspelled words of text cells (in
//! the grid and in the cell editor), corrections on right-click, and the
//! 审阅 › 拼写检查 dialog over the sheet's text cells. Formulas, and what
//! they return, are never checked.

use super::*;
use crate::spell::{MenuChoice, SpellDialog, SpellMenu, SpellSource};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

/// A cell's text line drawn with squiggles this frame: where a right-click
/// finds the word under the pointer.
pub(super) struct Drawn { pub cell: (i32, i32), pub start: usize, pub text: String, pub layout: TextLayout }

/// Where the right-clicked word is: a cell of the sheet (the word near byte
/// `near` of its content), or the cell editor's text.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target { Cell { sheet: u32, row: i32, col: i32, near: usize }, Editor }

#[derive(Default)]
pub(super) struct SpellUi {
    pub dialog: Option<Entity<SpellDialog>>,
    pub menu: Option<(Target, SpellMenu)>,
    pub drawn: Rc<RefCell<Vec<Drawn>>>,
}

/// The cell editor checks what is typed, not formulas.
pub(super) fn editor_checks(text: &str) -> bool { !text.starts_with('=') }

/// One line of a text cell (from about byte `start` of it): misspelled words
/// get a red wavy underline, and the line is kept for right-click.
pub(super) fn cell_line(text: String, cell: (i32, i32), start: usize, zoom: f32, drawn: &Rc<RefCell<Vec<Drawn>>>) -> AnyElement {
    let ranges = crate::spell::misspelled(&text);
    if ranges.is_empty() { return text.into_any_element() }
    let wavy = HighlightStyle { underline: Some(UnderlineStyle { thickness: px(zoom.clamp(1., 3.)), color: Some(crate::spell::color()), wavy: true }), ..Default::default() };
    let el = StyledText::new(text.clone()).with_highlights(ranges.iter().map(|r| (r.clone(), wavy)));
    drawn.borrow_mut().push(Drawn { cell, start, text, layout: el.layout().clone() });
    el.into_any_element()
}

impl SheetView {
    /// Whether the grid squiggles cell (r, c): a constant text cell.
    pub(super) fn spell_cell(&self, sheet: u32, r: i32, c: i32) -> bool {
        self.wb.model.get_model().workbook.worksheet(sheet).ok().and_then(|w| w.cell(r, c)).is_some_and(|cell| !cell.has_formula() && cell.get_type() == calc::types::CellType::Text)
    }

    /// Right-click on the grid at `cell`: corrections for the word under the
    /// pointer, in the cell editor or in a drawn text cell.
    pub(super) fn spell_right_click(&mut self, cell: Option<(i32, i32)>, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        self.x.spell.menu = None;
        let Some(cell) = cell.filter(|_| self.dlg.is_none() && crate::spell::enabled()) else { return };
        if self.mode != Mode::Ready {
            if cell != self.cursor() { return }
            let f = self.field.read(cx);
            if !editor_checks(&f.text) { return }
            self.x.spell.menu = SpellMenu::at(&f.text, f.offset_at(ev.position), ev.position).map(|m| (Target::Editor, m));
        } else {
            let found = self.x.spell.drawn.borrow().iter().filter(|d| d.cell == cell).find_map(|d| {
                let b = d.layout.bounds();
                if ev.position.y < b.top() || ev.position.y > b.bottom() { return None }
                let ix = d.layout.index_for_position(ev.position).unwrap_or_else(|i| i);
                SpellMenu::at(&d.text, ix, ev.position).map(|m| (d.start + m.range.start, m))
            });
            let Some((near, menu)) = found else { return };
            self.select(cell, cell, cx);
            self.x.spell.menu = Some((Target::Cell { sheet: self.sheet(), row: cell.0, col: cell.1, near }, menu));
        }
        cx.notify();
    }

    /// The open right-click menu, over a backdrop that closes it.
    pub(super) fn spell_menu_el(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((_, menu)) = &self.x.spell.menu else { return vec![] };
        let (pick, close) = (cx.entity().downgrade(), cx.entity().downgrade());
        menu.popup(window, move |choice, _, cx| { pick.update(cx, |v, cx| v.spell_pick(choice, cx)).ok(); },
            move |_, cx| { close.update(cx, |v, cx| { v.x.spell.menu = None; cx.notify() }).ok(); })
    }

    fn spell_pick(&mut self, choice: &MenuChoice, cx: &mut Context<Self>) {
        let Some((target, menu)) = self.x.spell.menu.take() else { return };
        if let MenuChoice::Replace(to) = choice {
            match target {
                Target::Editor => self.field.update(cx, |f, cx| f.replace_range(menu.range.clone(), to, cx)),
                Target::Cell { sheet, row, col, near } => {
                    // The word in the content now (the drawn line may be wrapped).
                    let content = self.wb.model.get_cell_content(sheet, row, col).unwrap_or_default();
                    let at = crate::spell::speller().misspelled(&content).into_iter().filter(|r| content[r.clone()] == menu.word).min_by_key(|r| r.start.abs_diff(near));
                    if let Some(r) = at { self.spell_write(sheet, row, col, r, to, cx); }
                }
            }
        }
        cx.notify();
    }

    /// Bytes `range` of a constant cell's content become `to`: one undo step.
    /// Where `to` ends, None when the cell can't change.
    fn spell_write(&mut self, sheet: u32, row: i32, col: i32, range: Range<usize>, to: &str, cx: &mut Context<Self>) -> Option<usize> {
        let content = self.wb.model.get_cell_content(sheet, row, col).unwrap_or_default();
        if content.starts_with('=') || content.get(range.clone()).is_none() { return None }
        if !self.wb.range_editable(sheet, (row, col, row, col)) { self.refuse(protect_ui::Guard::Locked, cx); return None }
        let end = range.start + to.len();
        let mut text = content;
        text.replace_range(range, to);
        match submit_cell_input(&mut self.wb, sheet, row, col, &text) {
            Ok(warning) => { self.wb.auto_evaluate(); self.changed(cx); if let Some(w) = warning { self.note = Some(w.into()) } cx.notify(); Some(end) }
            Err(e) => { self.note = Some(e.into()); cx.notify(); None }
        }
    }
}

impl SpellSource for SheetView {
    type Key = (u32, i32, i32);

    /// What is being typed goes in first, unless a rule asks about it.
    fn spell_prepare(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.dlg.is_some() { return false }
        self.commit(cx);
        self.x.spell.menu = None;
        self.dlg.is_none()
    }

    fn spell_segments(&self, _: &App) -> Vec<((u32, i32, i32), String)> {
        let sheet = self.sheet();
        let Ok(ws) = self.wb.model.get_model().workbook.worksheet(sheet) else { return vec![] };
        let mut cells: Vec<(i32, i32)> = ws.sheet_data.cells().filter(|(_, _, c)| !c.has_formula() && c.get_type() == calc::types::CellType::Text).map(|(r, c, _)| (r, c)).collect();
        cells.sort_unstable();
        cells.into_iter().filter_map(|(r, c)| Some(((sheet, r, c), self.wb.model.get_cell_content(sheet, r, c).ok().filter(|t| !t.starts_with('='))?))).collect()
    }

    fn spell_replace(&mut self, key: &(u32, i32, i32), range: Range<usize>, text: &str, _: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        self.spell_write(key.0, key.1, key.2, range, text, cx)
    }

    fn spell_reveal(&mut self, key: &(u32, i32, i32), _: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        if key.0 != self.sheet() { self.show_sheet(key.0); if key.0 != self.sheet() { return } }
        self.select((key.1, key.2), (key.1, key.2), cx);
    }

    /// From the selected cell on, row by row.
    fn spell_start(&self, cx: &App) -> Option<((u32, i32, i32), usize)> {
        let (r, c) = self.cursor();
        self.spell_segments(cx).into_iter().find(|(k, _)| (k.1, k.2) >= (r, c)).map(|(k, _)| (k, 0))
    }

    fn spell_family(&self) -> Family { Family::Sheet }

    fn spell_dialog(&mut self) -> &mut Option<Entity<SpellDialog>> { &mut self.x.spell.dialog }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spell::{set_enabled, take_painted, test_lock};
    // `gpui::*` brings GPUI's own `test` macro: `#[test]` must stay the built-in one.
    use std::prelude::v1::test;

    fn draw(cx: &mut VisualTestContext) { cx.run_until_parked(); cx.update(|window, app| window.draw(app).clear()) }

    fn content(view: &Entity<SheetView>, cx: &mut VisualTestContext, r: i32, c: i32) -> String { view.read_with(cx, |v, _| v.wb.model.get_cell_content(0, r, c).unwrap()) }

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

    /// Cells drawn with squiggles: (cell, line text, ranges).
    fn drawn(view: &Entity<SheetView>, cx: &mut VisualTestContext) -> Vec<((i32, i32), String, Vec<Range<usize>>)> {
        let mut out: Vec<_> = view.read_with(cx, |v, _| v.x.spell.drawn.borrow().iter().map(|d| (d.cell, d.text.clone(), crate::spell::misspelled(&d.text).to_vec())).collect());
        out.sort_by_key(|d| d.0);
        out
    }

    /// Window point inside byte `ix` of the drawn text of `cell`.
    fn point_in(view: &Entity<SheetView>, cx: &mut VisualTestContext, cell: (i32, i32), ix: usize) -> Point<Pixels> {
        view.read_with(cx, |v, _| {
            let all = v.x.spell.drawn.borrow();
            let d = all.iter().find(|d| d.cell == cell).expect("cell drawn with squiggles");
            let p = d.layout.position_for_index(ix).unwrap();
            point(p.x + px(2.), p.y + d.layout.line_height() / 2.)
        })
    }

    #[gpui::test]
    #[allow(clippy::single_range_in_vec_init)] // ranges compared as lists of ranges
    fn sheet_squiggles_suggestions_dialog_and_switch(cx: &mut TestAppContext) {
        let _lock = test_lock();
        cx.update(|cx| set_enabled(true, cx));
        let mut wb = Workbook::new("Spell");
        for (r, c, t) in [(1, 1, "We recieve mail"), (1, 2, "=\"wrongg \"&\"teh\""), (2, 1, "A lettr here"), (3, 1, "Teh end"), (4, 1, "42")] { wb.model.set_user_input(0, r, c, t).unwrap(); }
        wb.model.evaluate();
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "Spell".into(), window, cx));
        cx.simulate_resize(size(px(1200.), px(800.)));
        view.update_in(cx, |v, window, cx| window.focus(&v.field.focus_handle(cx)));
        draw(cx);

        // Squiggles in the text cells only: the formula's text result is not checked.
        assert_eq!(drawn(&view, cx), [((1, 1), "We recieve mail".into(), vec![3..10]), ((2, 1), "A lettr here".into(), vec![2..7]), ((3, 1), "Teh end".into(), vec![0..3])]);
        let at = point_in(&view, cx, (1, 1), 3);
        let end = point_in(&view, cx, (1, 1), 9);
        assert!(at.x < end.x, "the word is laid out where it is drawn");

        // Right-click lettr: the cell is selected, a correction replaces the word as one undo step.
        let at = point_in(&view, cx, (2, 1), 3);
        right_click(cx, at);
        let (target, word, first) = view.read_with(cx, |v, _| { let (t, m) = v.x.spell.menu.clone().expect("spell menu"); (t, m.word, m.suggestions[0].clone()) });
        assert_eq!((target, word.as_str()), (Target::Cell { sheet: 0, row: 2, col: 1, near: 2 }, "lettr"));
        assert_eq!(view.read_with(cx, |v, _| v.cursor()), (2, 1));
        click(cx, "spell-fix-0");
        assert_eq!(content(&view, cx, 2, 1), format!("A {first} here"));
        assert!(view.read_with(cx, |v, _| v.x.spell.menu.is_none()));
        view.update(cx, |v, cx| v.undo(cx));
        draw(cx);
        assert_eq!(content(&view, cx, 2, 1), "A lettr here");

        // The cell editor squiggles what is typed (not the word at the caret) and takes corrections too.
        view.update_in(cx, |v, window, cx| { v.select((3, 1), (3, 1), cx); v.begin_edit(window, cx) });
        draw(cx);
        take_painted();
        draw(cx);
        let painted = take_painted();
        assert_eq!(painted.len(), 1, "Teh in the editor: {painted:?}");
        assert!(!drawn(&view, cx).iter().any(|d| d.0 == (3, 1)), "the grid leaves the edited cell to the editor");
        let s = painted[0];
        right_click(cx, point(s.x + s.width / 2., s.baseline - px(4.)));
        assert!(view.read_with(cx, |v, _| v.x.spell.menu.as_ref().is_some_and(|m| m.0 == Target::Editor && m.1.word == "Teh")));
        click(cx, "spell-fix-0");
        let fixed = view.read_with(cx, |v, cx| v.field.read(cx).text.clone());
        assert!(fixed.ends_with(" end") && !fixed.starts_with("Teh"), "{fixed}");
        view.update(cx, |v, cx| v.cancel(cx));
        draw(cx);
        assert_eq!(content(&view, cx, 3, 1), "Teh end");

        // F7 from A1: recieve, then lettr, then Teh; the formula is skipped.
        view.update(cx, |v, cx| v.select((1, 1), (1, 1), cx));
        cx.simulate_keystrokes("f7");
        draw(cx);
        let dialog = view.read_with(cx, |v, _| v.x.spell.dialog.clone()).expect("F7 opens the dialog");
        assert!(view.read_with(cx, |v, cx| v.modal_open(cx)));
        assert_eq!(dialog.read_with(cx, |d, _| d.word().map(String::from)).as_deref(), Some("recieve"));
        let fix = dialog.read_with(cx, |d, _| d.suggestions()[0].clone());
        click(cx, "spell-change");
        assert_eq!(content(&view, cx, 1, 1), format!("We {fix} mail"));
        assert_eq!(dialog.read_with(cx, |d, _| d.word().map(String::from)).as_deref(), Some("lettr"));
        assert_eq!(view.read_with(cx, |v, _| v.cursor()), (2, 1), "the cell with the word is selected");
        click(cx, "spell-ignore");
        assert_eq!(dialog.read_with(cx, |d, _| d.word().map(String::from)).as_deref(), Some("Teh"));
        click(cx, "spell-change");
        assert!(dialog.read_with(cx, |d, _| d.is_done() && d.changes() == 2));
        assert_eq!(content(&view, cx, 1, 2), "=\"wrongg \"&\"teh\"");
        click(cx, "spell-close");
        assert!(view.read_with(cx, |v, _| v.x.spell.dialog.is_none()));
        view.update(cx, |v, cx| v.undo(cx));
        assert_eq!(content(&view, cx, 3, 1), "Teh end");
        view.update(cx, |v, cx| v.undo(cx));
        assert_eq!(content(&view, cx, 1, 1), "We recieve mail");

        // From the Ribbon while B4 is being typed: the text goes into B4, not where the first word is.
        view.update_in(cx, |v, window, cx| {
            v.select((4, 2), (4, 2), cx);
            v.begin_edit(window, cx);
            v.field.update(cx, |f, cx| f.set_text("Anothr note", cx));
            v.mode = Mode::Enter;
            let crate::ribbon::Ctl::Big(cmd) = crate::spell::ribbon_group::<SheetView>("check", "live").ctls.remove(0) else { panic!("拼写检查 comes first") };
            (cmd.run)(v, 1, window, cx);
        });
        draw(cx);
        assert_eq!(content(&view, cx, 4, 2), "Anothr note");
        let word = |cx: &mut VisualTestContext| view.read_with(cx, |v, cx| (v.cursor(), v.mode == Mode::Ready, v.x.spell.dialog.as_ref().unwrap().read(cx).word().map(String::from)));
        assert_eq!(word(cx), ((4, 2), true, Some("Anothr".into())));
        click(cx, "spell-ignore");
        assert_eq!(word(cx), ((1, 1), true, Some("recieve".into())));
        click(cx, "spell-close");
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert_eq!((content(&view, cx, 1, 1), content(&view, cx, 4, 2)), ("We recieve mail".into(), "Anothr note".into()));
        view.update(cx, |v, cx| v.undo(cx));

        // 输入时检查拼写 off: nothing drawn, no menu.
        draw(cx);
        let at = point_in(&view, cx, (1, 1), 4);
        cx.update(|_, cx| set_enabled(false, cx));
        draw(cx);
        assert!(drawn(&view, cx).is_empty());
        right_click(cx, at);
        assert!(view.read_with(cx, |v, _| v.x.spell.menu.is_none()));
        cx.update(|_, cx| set_enabled(true, cx));
    }
}
