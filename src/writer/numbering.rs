//! 继续编号 and 重新开始编号, in the menu of 编号 and of the right mouse button.

use super::WriterView;
use crate::editor::core::TrackEditError;
use crate::editor_theme::Theme;
use crate::model::BlockId;
use crate::settings::tr;
use gpui::*;

impl WriterView {
    /// 继续编号: the list with the caret goes on from the one before it.
    pub fn continue_numbering(&mut self, cx: &mut Context<Self>) {
        let to = self.core.numbering_to_continue(self.core.sel.head.block);
        self.number_item(to, true, tr("前面没有可以接着编号的列表", "There is no list before this one to continue"), cx);
    }

    /// 重新开始编号: the item with the caret is the first of a list.
    pub fn restart_numbering(&mut self, cx: &mut Context<Self>) {
        let to = self.restartable().map(|id| (id, 1));
        self.number_item(to, false, tr("这一段已经是列表的第一项，或者没有编号", "This paragraph is a list's first item already, or has no number"), cx);
    }

    fn restartable(&self) -> Option<BlockId> {
        let id = self.core.sel.head.block;
        self.core.ordered_number_options(id).filter(|o| o.0 != 1).map(|_| id)
    }

    fn number_item(&mut self, to: Option<(BlockId, u32)>, go_on: bool, otherwise: &str, cx: &mut Context<Self>) {
        (self.text_menu, self.table_menu, self.spell_menu) = (None, None, None);
        if self.reject_tracked_operation(TrackEditError::Formatting, cx) { return; }
        let Some((id, n)) = to else { self.toast(otherwise); return cx.notify() };
        self.core.set_ordered_number(id, n, go_on);
        self.core.dirty = false;
        self.changed(cx);
    }

    /// Their rows in the open text or table menu, as far as they can do something.
    pub(super) fn numbering_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let row = |id: &'static str, label: &'static str, run: fn(&mut Self, &mut Context<Self>)| {
            div().id(id).debug_selector(move || id.into()).h(px(27.)).mx(px(4.)).px(px(10.)).flex().items_center().rounded(px(4.)).text_size(px(12.)).text_color(Theme::text())
                .cursor_pointer().hover(|s| s.bg(Theme::fill_hover())).child(label).on_click(cx.listener(move |this, _, _, cx| run(this, cx))).into_any_element()
        };
        let mut out = vec![];
        if self.core.numbering_to_continue(self.core.sel.head.block).is_some() { out.push(row("tm-num-continue", tr("继续编号", "Continue numbering"), Self::continue_numbering)); }
        if self.restartable().is_some() { out.push(row("tm-num-restart", tr("重新开始编号", "Restart numbering"), Self::restart_numbering)); }
        if !out.is_empty() { out.push(div().h(px(1.)).mx(px(8.)).my(px(3.)).bg(Theme::line_border()).into_any_element()); }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::core::{Pos, Selection, ordered_number};
    use crate::model::{Block, BlockKind, Document, RichText};
    // `gpui::*` brings GPUI's own `test` macro: `#[test]` must stay the built-in one.
    use std::prelude::v1::test;

    fn draw(cx: &mut VisualTestContext) { cx.run_until_parked(); cx.update(|window, app| window.draw(app).clear()) }

    #[gpui::test]
    fn a_list_goes_on_from_the_one_before_or_begins_again(cx: &mut TestAppContext) {
        let item = |text: &str| Block::new(BlockKind::Ordered { seq: None }, RichText::plain(text));
        let table = pureoffice_core::legacy::table_block(vec![vec!["cell".into()]]);
        let mut doc = Document { blocks: vec![item("one"), item("two"), Block::text("between"), item("three"), item("four"), table], ..Default::default() };
        let BlockKind::Table(t) = &mut doc.blocks[5].kind else { unreachable!() };
        t.rows[0][0].blocks = vec![item("a"), Block::text("in between"), item("b"), item("c")];
        let c = t.rows[0][0].blocks[3].id;
        let ids: Vec<_> = doc.blocks.iter().map(|b| b.id).collect();
        cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.simulate_resize(size(px(1200.), px(900.)));
        draw(cx);
        let right_click = |cx: &mut VisualTestContext, id: BlockId| {
            let at = view.read_with(cx, |v, _| v.line_hits.borrow().iter().find(|h| h.block == id).unwrap().bounds.center());
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
            cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
            draw(cx);
        };
        let click = |cx: &mut VisualTestContext, id: &'static str| {
            let b = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
            cx.simulate_click(b.center(), Modifiers::default());
            draw(cx);
        };
        let numbers = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| [0, 1, 3, 4].map(|i| ordered_number(&v.core.doc.blocks, i)));

        // From its second item: the whole list goes on, as one undo step.
        right_click(cx, ids[4]);
        click(cx, "tm-num-continue");
        assert_eq!(numbers(cx), [1, 2, 3, 4]);
        assert!(view.read_with(cx, |v, _| v.text_menu.is_none() && v.core.doc.blocks[4].kind == BlockKind::Ordered { seq: None }));
        let marker = view.read_with(cx, |v, _| v.pages.pages[0].bands.iter().flat_map(|b| &b.placements).find(|p| p.id == ids[4]).unwrap().marker.clone());
        assert_eq!(marker.as_deref(), Some("4."));
        cx.simulate_keystrokes("cmd-z");
        assert_eq!(numbers(cx), [1, 2, 1, 2]);

        // Nothing to go on from in the first list, nothing to do in other text.
        let rows = |cx: &mut VisualTestContext| view.update(cx, |v, cx| (v.text_menu.is_some(), v.numbering_rows(cx).len()));
        right_click(cx, ids[1]);
        assert_eq!(rows(cx), (true, 2), "one and the line below it");
        click(cx, "tm-num-restart");
        assert_eq!(numbers(cx), [1, 1, 1, 2]);
        right_click(cx, ids[2]);
        assert_eq!(rows(cx), (true, 0));

        // In a cell the item that was clicked.
        cx.simulate_keystrokes("escape");
        right_click(cx, c);
        click(cx, "tm-num-continue");
        let in_cell = view.read_with(cx, |v, _| { let BlockKind::Table(t) = &v.core.doc.blocks[5].kind else { unreachable!() }; [0, 2, 3].map(|i| ordered_number(&t.rows[0][0].blocks, i)) });
        assert_eq!(in_cell, [1, 2, 3]);

        // From the ribbon where it can do nothing: only a message.
        view.update(cx, |v, cx| {
            v.core.sel = Selection::caret(Pos::new(ids[2], 0));
            let was = v.core.generation;
            v.continue_numbering(cx);
            v.restart_numbering(cx);
            assert_eq!(v.core.generation, was);
        });
    }

    /// 段落… and 字体… open over the page alone, and the menu does not come back with it.
    #[gpui::test]
    fn the_text_menu_is_gone_once_its_dialog_opens(cx: &mut TestAppContext) {
        let doc = Document { blocks: vec![Block::text("one two")], ..Default::default() };
        let id = doc.blocks[0].id;
        cx.update(super::super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        cx.simulate_resize(size(px(1200.), px(900.)));
        draw(cx);
        for command in ["tm-para", "tm-font"] {
            let at = view.read_with(cx, |v, _| v.line_hits.borrow().iter().find(|h| h.block == id).unwrap().bounds.center());
            cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
            cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
            draw(cx);
            let item = cx.debug_bounds(command).unwrap().center();
            cx.simulate_click(item, Modifiers::default());
            assert!(view.read_with(cx, |v, cx| v.text_menu.is_none() && crate::office::DocView::modal_open(v, cx)), "{command}");
            draw(cx);
            view.update(cx, |v, cx| v.dialogs.update(cx, |d, _| d.active = None));
            draw(cx);
            assert!(view.read_with(cx, |v, _| v.text_menu.is_none()), "{command}");
        }
    }
}
