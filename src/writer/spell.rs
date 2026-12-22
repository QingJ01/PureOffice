//! 拼写检查 in 文字: what a paragraph offers the speller ([`prose`]), the
//! right-click suggestions on top of the text and table menus, and the
//! 审阅 › 拼写检查 dialog over the body (title, code blocks and text boxes
//! aside). The squiggles are painted per line in `render::paint_line`.

use super::WriterView;
use crate::editor::core::{Pos, Selection, TITLE};
use crate::model::{BlockId, BlockKind, Marks, RichText, TrackKind};
use crate::spell::{MenuChoice, SpellDialog, SpellMenu, SpellSource};
use crate::theme::Theme;
use gpui::prelude::FluentBuilder;
use gpui::*;
use pureoffice_opc::Family;
use std::borrow::Cow;
use std::ops::Range;

/// `rt`'s text with what is not prose blanked byte for byte (offsets stay
/// valid): inline code, links and tracked deletions.
pub(super) fn prose(rt: &RichText) -> Cow<'_, str> {
    let skip = |m: &Marks| m.code || m.link.is_some() || m.tracked.as_ref().is_some_and(|t| t.kind == TrackKind::Del);
    if !rt.spans().any(|(_, m)| skip(m)) { return Cow::Borrowed(&rt.text) }
    let mut s = String::with_capacity(rt.text.len());
    for (r, m) in rt.spans() {
        let Some(part) = rt.text.get(r.clone()) else { continue };
        if skip(m) { s.extend(std::iter::repeat_n(' ', part.len())) } else { s.push_str(part) }
    }
    // Runs short of the text leave its tail as it is.
    if let Some(rest) = rt.text.get(s.len()..) { s.push_str(rest) }
    Cow::Owned(s)
}

/// What `paint_line` needs to squiggle one line: the paragraph and the caret
/// in it (that word is left alone while it is being typed). None while
/// checking is off and for code blocks.
pub(super) fn for_block(view: &WriterView, id: BlockId, kind: &BlockKind, text: &RichText) -> Option<(RichText, Option<usize>)> {
    if !crate::spell::enabled() || matches!(kind, BlockKind::Code { .. }) || id == TITLE { return None }
    let head = view.core.sel.head;
    Some((text.clone(), (head.block == id).then_some(head.offset)))
}

/// Squiggles of one painted line (`start..end` of the paragraph) whose
/// bytes sit at `x_for` and whose baseline is `baseline` (window coordinates).
pub(super) fn paint_line(window: &mut Window, spell: &(RichText, Option<usize>), line: Range<usize>, bounds: Bounds<Pixels>, baseline: Pixels, zoom: f32, x_for: impl Fn(usize) -> Pixels) {
    // Lines scrolled out of view cost nothing.
    if !window.content_mask().bounds.intersects(&bounds) { return }
    let ranges = crate::spell::misspelled(&prose(&spell.0));
    if ranges.is_empty() { return }
    let ranges = crate::spell::without_caret(&ranges, spell.1);
    let s = crate::spell::squiggles(&ranges, line, baseline, x_for);
    crate::spell::paint(window, &s, zoom);
}

impl WriterView {
    /// The suggestions for a right-click at `p`: Some on a misspelled word
    /// of a paragraph or table cell.
    pub(super) fn spell_menu_at(&self, p: Point<Pixels>, window: &mut Window) -> Option<(BlockId, SpellMenu)> {
        let pos = self.pos_at(p, window)?;
        if pos.block == TITLE || self.core.is_code(pos.block) { return None }
        let menu = SpellMenu::at(&prose(self.core.text_of(pos.block)?), pos.offset, p)?;
        Some((pos.block, menu))
    }

    /// The suggestion rows over the open text or table menu (writer menu style).
    pub(super) fn spell_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((_, menu)) = &self.spell_menu else { return vec![] };
        let row = |id: &'static str, ix: usize, label: SharedString, bold: bool, choice: MenuChoice| {
            div().id((id, ix)).debug_selector(move || format!("{id}-{ix}")).h(px(27.)).mx(px(4.)).px(px(10.)).flex().items_center().rounded(px(4.)).text_size(px(12.)).text_color(Theme::text())
                .when(bold, |d| d.font_weight(FontWeight::SEMIBOLD)).cursor_pointer().hover(|s| s.bg(Theme::fill_hover())).child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.spell_pick(&choice, cx))).into_any_element()
        };
        let tr = crate::settings::tr;
        let mut out: Vec<AnyElement> = menu.suggestions.iter().enumerate().map(|(i, s)| row("tm-spell", i, s.clone().into(), true, MenuChoice::Replace(s.clone()))).collect();
        if out.is_empty() {
            out.push(div().id("tm-spell-none").h(px(27.)).mx(px(4.)).px(px(10.)).flex().items_center().text_size(px(12.)).text_color(Theme::text_caption()).child(tr("无拼写建议", "No suggestions")).into_any_element());
        }
        out.push(row("tm-spell-ignore", 0, tr("忽略全部", "Ignore All").into(), false, MenuChoice::IgnoreAll));
        out.push(row("tm-spell-add", 0, tr("添加到词典", "Add to Dictionary").into(), false, MenuChoice::AddToDictionary));
        out.push(div().h(px(1.)).mx(px(8.)).my(px(3.)).bg(Theme::line_border()).into_any_element());
        out
    }

    /// A suggestion row was clicked: the speller remembers 忽略全部 /
    /// 添加到词典, a correction replaces the word as one undo step.
    pub(super) fn spell_pick(&mut self, choice: &MenuChoice, cx: &mut Context<Self>) {
        self.text_menu = None;
        self.table_menu = None;
        let Some((id, menu)) = self.spell_menu.take() else { return cx.notify() };
        menu.apply(choice);
        match choice {
            MenuChoice::Replace(to) => { self.spell_replace_in(id, menu.range, to, cx); }
            MenuChoice::IgnoreAll | MenuChoice::AddToDictionary => cx.refresh_windows(),
        }
        cx.notify();
    }

    /// `range` of paragraph `id` becomes `to`, as an undo step of its own
    /// (tracked when 修订 is on: the old word stays, marked deleted). Where
    /// `to` ends, None when nothing changed (a protected or moved paragraph).
    fn spell_replace_in(&mut self, id: BlockId, range: Range<usize>, to: &str, cx: &mut Context<Self>) -> Option<usize> {
        let text = &self.core.text_of(id)?.text;
        text.get(range.clone())?;
        let after = text.len() - range.end;
        self.core.cell_sel = None;
        self.core.break_coalescing();
        let generation = self.core.generation;
        self.core.replace_in_block(id, range, to);
        self.core.break_coalescing();
        let end = (self.core.generation != generation).then(|| self.core.len_of(id).saturating_sub(after));
        self.changed(cx);
        end
    }
}

impl SpellSource for WriterView {
    type Key = BlockId;

    fn spell_prepare(&mut self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.text_menu = None;
        self.table_menu = None;
        true
    }

    fn spell_segments(&self, _: &App) -> Vec<(BlockId, String)> {
        self.core.units().into_iter().filter(|u| u.text && u.id != TITLE && !self.core.is_code(u.id))
            .filter_map(|u| Some((u.id, prose(self.core.text_of(u.id)?).into_owned()))).collect()
    }

    fn spell_replace(&mut self, key: &BlockId, range: Range<usize>, text: &str, _: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        self.spell_replace_in(*key, range, text, cx)
    }

    fn spell_reveal(&mut self, key: &BlockId, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        self.core.cell_sel = None;
        self.core.sel = Selection { anchor: Pos::new(*key, range.start), head: Pos::new(*key, range.end) };
        self.autoscroll_pending = true;
        cx.notify();
    }

    fn spell_start(&self, _: &App) -> Option<(BlockId, usize)> {
        let (a, h) = (self.core.sel.anchor, self.core.sel.head);
        Some(if a.block == h.block { (h.block, a.offset.min(h.offset)) } else { (h.block, h.offset) })
    }

    fn spell_family(&self) -> Family { Family::Writer }

    fn spell_dialog(&mut self) -> &mut Option<Entity<SpellDialog>> { &mut self.spell_dialog }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, Document, Table, TableCell};
    use crate::office::DocView;
    use crate::spell::{set_enabled, take_painted, test_lock, unique_word};
    // `gpui::*` brings GPUI's own `test` macro: `#[test]` must stay the built-in one.
    use std::prelude::v1::test;

    fn draw(cx: &mut VisualTestContext) { cx.run_until_parked(); cx.update(|window, app| window.draw(app).clear()) }

    /// Window x range of bytes `range` of paragraph `id` (its first line).
    fn span_x(view: &Entity<WriterView>, cx: &mut VisualTestContext, id: BlockId, range: Range<usize>) -> (Pixels, Pixels, Bounds<Pixels>) {
        view.read_with(cx, |v, _| {
            let hits = v.line_hits.borrow();
            let h = hits.iter().find(|h| h.block == id && h.start <= range.start && range.end <= h.end).unwrap_or_else(|| panic!("no line for {id:?}"));
            (h.bounds.left() + h.x_at(range.start), h.bounds.left() + h.x_at(range.end), h.bounds)
        })
    }

    fn text(view: &Entity<WriterView>, cx: &mut VisualTestContext, id: BlockId) -> String { view.read_with(cx, |v, _| v.core.text_of(id).unwrap().text.clone()) }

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

    #[gpui::test]
    fn writer_squiggles_suggestions_dialog_and_switch(cx: &mut TestAppContext) {
        let _lock = test_lock();
        cx.update(|cx| set_enabled(true, cx));
        let odd = unique_word("qz");
        let p1 = Block::text("We recieve mail today.");
        let code = Block::new(BlockKind::Code { lang: "rust".into(), caption: None, wrap: false }, RichText::plain("let recieve = 1;"));
        let cell = Block::text("A lettr here");
        let p3 = Block::text(&format!("Teh end {odd}."));
        let (p1_id, code_id, cell_id, p3_id) = (p1.id, code.id, cell.id, p3.id);
        let blank = || TableCell { blocks: vec![Block::text("ok")], bg: None, border: None, valign: None, colspan: 1, rowspan: 1, vertical: false };
        let table = Table { column_grid: None, column_revisions: vec![None; 2], col_widths: vec![50., 50.], col_aligns: vec![None, None], header_rows: 0, header_col: false, row_revisions: vec![None],
            rows: vec![vec![TableCell { blocks: vec![cell], ..blank() }, blank()]] };
        let doc = Document { blocks: vec![p1, code, Block::new(BlockKind::Table(table), RichText::default()), p3], ..Default::default() };
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.simulate_resize(size(px(1200.), px(900.)));
        let end = format!("Teh end {odd}.").len();
        view.update_in(cx, |v, window, _| { v.core.sel = Selection::caret(Pos::new(p3_id, end)); window.focus(&v.focus) });
        draw(cx);
        take_painted();
        draw(cx);

        // Squiggles under recieve, lettr (in the cell), Teh and the made-up word; none in the code block.
        let painted = take_painted();
        let expect = [(p1_id, 3..10), (cell_id, 2..7), (p3_id, 0..3), (p3_id, 8..8 + odd.len())];
        assert_eq!(painted.len(), expect.len(), "{painted:?}");
        for (id, r) in expect {
            let (x0, x1, line) = span_x(&view, cx, id, r);
            assert!(painted.iter().any(|s| (s.x - x0).abs() < px(0.5) && (s.x + s.width - x1).abs() < px(0.5) && s.baseline > line.top() && s.baseline < line.bottom()), "no squiggle at {x0:?}..{x1:?} in {painted:?}");
        }
        let (_, _, code_line) = span_x(&view, cx, code_id, 4..11);
        assert!(!painted.iter().any(|s| s.baseline > code_line.top() && s.baseline < code_line.bottom()), "code is not checked");
        // The word with the caret in it is left alone.
        view.update(cx, |v, _| v.core.sel = Selection::caret(Pos::new(p1_id, 6)));
        draw(cx);
        take_painted();
        draw(cx);
        assert_eq!(take_painted().len(), 3);

        // Right-click lettr in the cell: its corrections head the table menu and replace it as one undo step.
        let (x0, x1, line) = span_x(&view, cx, cell_id, 2..7);
        right_click(cx, point((x0 + x1) / 2., line.center().y));
        let (word, first) = view.read_with(cx, |v, _| { let m = &v.spell_menu.as_ref().expect("spell menu").1; (m.word.clone(), m.suggestions[0].clone()) });
        assert_eq!(word, "lettr");
        assert!(view.read_with(cx, |v, _| v.table_menu.is_some()));
        click(cx, "tm-spell-0");
        assert_eq!(text(&view, cx, cell_id), format!("A {first} here"));
        assert!(view.read_with(cx, |v, _| v.table_menu.is_none() && v.spell_menu.is_none()));
        cx.simulate_keystrokes("cmd-z");
        draw(cx);
        assert_eq!(text(&view, cx, cell_id), "A lettr here");

        // 添加到词典 from the text menu: the made-up word loses its squiggle.
        let (x0, x1, line) = span_x(&view, cx, p3_id, 8..8 + odd.len());
        right_click(cx, point((x0 + x1) / 2., line.center().y));
        assert!(view.read_with(cx, |v, _| v.text_menu.is_some() && v.spell_menu.as_ref().is_some_and(|m| m.1.word == odd)));
        click(cx, "tm-spell-add-0");
        assert!(crate::spell::speller().is_correct(&odd));
        assert_eq!(text(&view, cx, p3_id), format!("Teh end {odd}."), "adding a word leaves the text alone");

        // F7 from the start: recieve, then lettr (the code block skipped), then Teh.
        view.update(cx, |v, _| v.core.sel = Selection::caret(Pos::new(p1_id, 0)));
        cx.simulate_keystrokes("f7");
        draw(cx);
        let dialog = view.read_with(cx, |v, _| v.spell_dialog.clone()).expect("F7 opens the dialog");
        assert!(view.read_with(cx, |v, cx| v.modal_open(cx)));
        assert_eq!(dialog.read_with(cx, |d, _| d.word().map(String::from)).as_deref(), Some("recieve"));
        assert_eq!(view.read_with(cx, |v, _| (v.core.sel.anchor, v.core.sel.head)), (Pos::new(p1_id, 3), Pos::new(p1_id, 10)), "the word is selected");
        let fix = dialog.read_with(cx, |d, _| d.suggestions()[0].clone());
        click(cx, "spell-change");
        assert_eq!(text(&view, cx, p1_id), format!("We {fix} mail today."));
        assert_eq!(dialog.read_with(cx, |d, _| d.word().map(String::from)).as_deref(), Some("lettr"));
        click(cx, "spell-ignore");
        assert_eq!(dialog.read_with(cx, |d, _| d.word().map(String::from)).as_deref(), Some("Teh"));
        let fix3 = dialog.read_with(cx, |d, _| d.suggestions()[0].clone());
        click(cx, "spell-change");
        assert!(dialog.read_with(cx, |d, _| d.is_done() && d.changes() == 2));
        assert_eq!(text(&view, cx, code_id), "let recieve = 1;");
        click(cx, "spell-close");
        assert!(view.read_with(cx, |v, _| v.spell_dialog.is_none()));
        // Each change is its own undo step.
        cx.simulate_keystrokes("cmd-z");
        draw(cx);
        assert_eq!(text(&view, cx, p3_id), format!("Teh end {odd}."));
        assert_ne!(fix3, "Teh");
        cx.simulate_keystrokes("cmd-z");
        draw(cx);
        assert_eq!(text(&view, cx, p1_id), "We recieve mail today.");

        // 修订 on: the old words stay, and checking still finds what is between
        // them and stops where it began; a word can be marked deleted outright.
        const TRACKED: &str = "recieve mispelled recieve";
        view.update(cx, |v, _| {
            v.core.replace_in_block(p1_id, 0.."We recieve mail today.".len(), TRACKED);
            v.core.doc.tracking.enabled = true;
            v.core.sel = Selection::caret(Pos::new(p1_id, "recieve mispelled ".len()));
        });
        draw(cx);
        cx.simulate_keystrokes("f7");
        draw(cx);
        let dialog = view.read_with(cx, |v, _| v.spell_dialog.clone()).unwrap();
        let word = |cx: &mut VisualTestContext| dialog.read_with(cx, |d, _| d.word().map(String::from));
        assert_eq!(word(cx).as_deref(), Some("recieve"));
        click(cx, "spell-change-all");
        assert_eq!(text(&view, cx, p1_id), "recievereceive mispelled recievereceive");
        while word(cx).is_some_and(|w| w != "mispelled") { click(cx, "spell-ignore") }
        assert_eq!(word(cx).as_deref(), Some("mispelled"), "the word between the two is still checked");
        assert_eq!(view.read_with(cx, |v, _| (v.core.sel.anchor.offset, v.core.sel.head.offset)), (15, 24));
        cx.simulate_keystrokes("backspace enter");
        draw(cx);
        assert!(dialog.read_with(cx, |d, _| d.is_done() && d.changes() == 3), "marking it deleted is a change");
        assert_eq!(text(&view, cx, p1_id), "recievereceive mispelled recievereceive");
        click(cx, "spell-close");
        // Each is an undo step.
        for left in ["receive receive", "receive mispelled receive", "recieve mispelled receive", TRACKED] {
            assert_eq!(view.read_with(cx, |v, _| prose(v.core.text_of(p1_id).unwrap()).split_whitespace().collect::<Vec<_>>().join(" ")), left);
            if left != TRACKED { cx.simulate_keystrokes("cmd-z"); draw(cx); }
        }
        view.update(cx, |v, _| {
            v.core.doc.tracking.enabled = false;
            v.core.replace_in_block(p1_id, 0..TRACKED.len(), "We recieve mail today.");
        });
        draw(cx);

        // 输入时检查拼写 off: no squiggles, no suggestions on right-click.
        cx.update(|_, cx| set_enabled(false, cx));
        view.update(cx, |v, _| v.core.sel = Selection::caret(Pos::new(p3_id, 0)));
        draw(cx);
        take_painted();
        draw(cx);
        assert!(take_painted().is_empty());
        let (x0, x1, line) = span_x(&view, cx, p1_id, 3..10);
        right_click(cx, point((x0 + x1) / 2., line.center().y));
        assert!(view.read_with(cx, |v, _| v.text_menu.is_some() && v.spell_menu.is_none()));
        cx.update(|_, cx| set_enabled(true, cx));
    }
}
