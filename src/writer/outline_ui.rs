//! 大纲视图 (视图 › 大纲视图): the document as a heading tree in place of the
//! pages. Folding is the view's own; promote / demote and moving a whole
//! section go through `Core::shift_heading` / `Core::move_section`.

use super::WriterView;
use crate::model::{BlockId, BlockKind};
use crate::settings::tr;
use crate::theme::Theme;
use gpui::{prelude::FluentBuilder, *};

/// The outline's view state.
#[derive(Clone, Debug, Default)]
pub struct Outline {
    pub open: bool,
    pub folded: std::collections::HashSet<BlockId>,
    /// 显示级别: headings down to this level (0 = all, with body text).
    pub level: u8,
    pub body: bool,
    scroll: ScrollHandle,
}

/// One visible outline row.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: BlockId,
    /// Its place among the top-level blocks.
    ix: usize,
    /// None for body text.
    pub level: Option<u8>,
    /// Indent steps (a body row sits under its heading).
    pub depth: u8,
    pub has_children: bool,
}

impl WriterView {
    pub fn toggle_outline(&mut self, cx: &mut Context<Self>) {
        self.outline.open = !self.outline.open;
        self.outline.scroll = ScrollHandle::new();
        if !self.outline.open { self.autoscroll_pending = true; }
        cx.notify();
    }

    /// The rows the outline shows, folding and the level filter applied.
    pub fn outline_rows(&self) -> Vec<Row> {
        let blocks = &self.core.doc.blocks;
        let mut out = vec![];
        let mut hide_below: Option<u8> = None;
        let mut cur = 0u8;
        for (i, b) in blocks.iter().enumerate() {
            let level = match b.kind { BlockKind::Heading { level, .. } => Some(level), BlockKind::Section { .. } => continue, _ => None };
            if let Some(l) = level {
                if hide_below.is_some_and(|h| l <= h) { hide_below = None; }
                cur = l;
            }
            if hide_below.is_some() { continue; }
            let has_children = level.is_some_and(|l| blocks.get(i + 1).is_some_and(|n| !matches!(n.kind, BlockKind::Heading { level: x, .. } if x <= l)));
            let shown = match level { Some(l) => self.outline.level == 0 || l <= self.outline.level, None => self.outline.level == 0 && self.outline.body };
            if shown {
                out.push(Row { id: b.id, ix: i, level, depth: level.unwrap_or(cur + 1).saturating_sub(1), has_children });
            }
            if let Some(l) = level && self.outline.folded.contains(&b.id) { hide_below = Some(l); }
        }
        out
    }

    fn outline_text(&self, row: &Row) -> String {
        let text: String = self.core.doc.blocks[row.ix].text.plain_text().chars().take(if row.level.is_some() { 120 } else { 80 }).collect();
        if text.trim().is_empty() { tr("（空）", "(empty)").to_string() } else { text }
    }

    /// The heading the outline commands act on: the caret's, or the one
    /// whose section holds the caret.
    pub fn outline_target(&self) -> Option<BlockId> {
        let at = self.caret_top()?;
        self.core.doc.blocks[..=at].iter().rev().find(|b| matches!(b.kind, BlockKind::Heading { .. })).map(|b| b.id)
    }

    /// The top-level index of the block holding the caret.
    fn caret_top(&self) -> Option<usize> {
        match self.core.path(self.core.sel.head.block)?.first()? { crate::editor::core::Seg::Child(i) | crate::editor::core::Seg::Cell(i, ..) => Some(*i) }
    }

    pub fn outline_shift(&mut self, delta: i8, cx: &mut Context<Self>) {
        let Some(id) = self.outline_target() else { self.toast(tr("请先把光标放在标题上", "Put the caret on a heading first")); cx.notify(); return };
        if self.core.shift_heading(id, delta) { self.changed(cx); } else { self.show_track_error(cx); }
    }

    pub fn outline_move(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(id) = self.outline_target() else { self.toast(tr("请先把光标放在标题上", "Put the caret on a heading first")); cx.notify(); return };
        if self.core.move_section(id, up) { self.changed(cx); } else if !self.show_track_error(cx) { self.toast(tr("已经到头了", "Nothing to move past")); cx.notify(); }
    }

    pub fn outline_fold(&mut self, id: BlockId, cx: &mut Context<Self>) {
        if !self.outline.folded.remove(&id) { self.outline.folded.insert(id); }
        cx.notify();
    }

    /// 全部展开 / 全部折叠.
    pub fn outline_fold_all(&mut self, fold: bool, cx: &mut Context<Self>) {
        self.outline.folded = if fold { self.outline_rows().into_iter().filter(|r| r.has_children).map(|r| r.id).collect() } else { Default::default() };
        cx.notify();
    }

    pub fn outline_set_level(&mut self, level: u8, cx: &mut Context<Self>) {
        self.outline.level = level;
        cx.notify();
    }

    pub fn outline_toggle_body(&mut self, cx: &mut Context<Self>) {
        self.outline.body = !self.outline.body;
        cx.notify();
    }

    /// Click: caret to the row; double click: back to the pages there.
    fn outline_pick(&mut self, id: BlockId, open: bool, cx: &mut Context<Self>) {
        self.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(id, 0));
        if open { self.outline.open = false; self.autoscroll_pending = true; }
        cx.notify();
    }

    pub(super) fn outline_el(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        const ROW: f32 = 26.;
        const GAP: f32 = 2.;
        const PAD: f32 = 12.;
        let target = self.outline_target();
        let caret = self.caret_top();
        let rows = self.outline_rows();
        let size = |row: &Row| match row.level { Some(1) => 16., Some(2) => 14., Some(_) => 13., None => 12. };
        // Rows that do not all fit shrink to their line of text. When even that
        // is not enough, only the ones in sight are drawn, with room for the others.
        let lines = [16., 14., 13., 12.].map(|size| crate::ui::line_h(size, window).min(ROW));
        let heights: Vec<f32> = rows.iter().map(|row| lines[row.level.map_or(3, |l| l.clamp(1, 3) as usize - 1)]).collect();
        let view = f32::from(window.viewport_size().height);
        let long = heights.iter().map(|h| h + GAP).sum::<f32>() > view;
        let near = if long { crate::ui::in_sight(&heights, PAD, GAP, -f32::from(self.outline.scroll.offset().y), view) } else { 0..rows.len() };
        let room = |h: &[f32]| (!h.is_empty()).then(|| div().flex_none().h(px(h.iter().map(|h| h + GAP).sum::<f32>() - GAP)));
        let mut list = div().id("writer-outline").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.outline.scroll).py(px(PAD)).px(px(24.)).flex().flex_col().gap(px(GAP)).bg(Theme::window())
            .children(room(&heights[..near.start]));
        for (i, row) in rows.iter().enumerate().take(near.end).skip(near.start) {
            let id = row.id;
            let on = Some(id) == target && row.level.is_some() || caret.is_some_and(|c| self.core.doc.blocks.get(c).is_some_and(|b| b.id == id));
            let folded = self.outline.folded.contains(&id);
            let toggle = div().id(("outline-fold", i)).w(px(16.)).flex_none().text_size(px(10.)).text_color(Theme::text_caption()).cursor_pointer()
                .when(row.has_children, |d| d.child(if folded { "▶" } else { "▼" }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| { cx.stop_propagation(); v.outline_fold(id, cx); }));
            let mut label = div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(self.outline_text(row));
            label = match row.level {
                Some(l) => label.font_weight(if l <= 2 { FontWeight::BOLD } else { FontWeight::SEMIBOLD }).text_size(px(size(row))),
                None => label.text_size(px(size(row))).text_color(Theme::text_caption()),
            };
            list = list.child(div().id(("outline-row", i)).flex().items_center().gap(px(4.)).map(|d| if long { d.flex_none().h(px(heights[i])) } else { d.h(px(ROW)) }).pl(px(row.depth as f32 * 22.)).pr(px(8.)).rounded(px(3.)).cursor_pointer()
                .text_color(Theme::text())
                .when(on, |d| d.bg(Theme::fill_turninto_active()))
                .hover(|d| d.bg(Theme::fill_hover()))
                .on_click(cx.listener(move |v, e: &ClickEvent, _, cx| v.outline_pick(id, e.click_count() > 1, cx)))
                .child(toggle)
                .child(div().w(px(6.)).h(px(6.)).flex_none().rounded_full().bg(if row.level.is_some() { Theme::text() } else { Theme::line_border() }))
                .child(label)
                .when_some(row.level, |d, l| d.child(div().flex_none().text_size(px(10.)).text_color(Theme::text_caption()).child(format!("{} {l}", tr("级别", "Level"))))));
        }
        list = list.children(room(&heights[near.end..]));
        if rows.is_empty() {
            list = list.child(div().p(px(16.)).text_size(px(12.)).text_color(Theme::text_caption()).child(tr("文档里还没有标题。用「开始 › 样式」把段落设成标题 1、标题 2…", "No headings yet. Use Home › Styles to make paragraphs Heading 1, Heading 2…")));
        }
        list.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::WriterView;
    use crate::model::{Block, BlockKind, Document, RichText};
    use gpui::{Context, TestAppContext, Window};

    fn h(level: u8, text: &str) -> Block { Block::new(BlockKind::Heading { level, seq_auto: false }, RichText::plain(text)) }

    #[gpui::test]
    fn outline_folds_filters_promotes_and_moves_sections(cx: &mut TestAppContext) {
        let doc = Document { blocks: vec![h(1, "第一章"), Block::text("正文一"), h(2, "第一节"), Block::text("节正文"), h(1, "第二章"), Block::text("正文二")], ..Default::default() };
        let v = cx.add_window(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let ids: Vec<_> = v.core.doc.blocks.iter().map(|b| b.id).collect();
        v.toggle_outline(cx);
        assert!(v.outline.open);
        let texts = |v: &WriterView| v.outline_rows().iter().map(|r| v.outline_text(r)).collect::<Vec<_>>();
        assert_eq!(texts(v), ["第一章", "第一节", "第二章"], "headings only by default");
        v.outline_toggle_body(cx);
        assert_eq!(texts(v).len(), 6);
        v.outline_fold(ids[0], cx);
        assert_eq!(texts(v), ["第一章", "第二章", "正文二"]);
        v.outline_fold_all(false, cx);
        v.outline_set_level(1, cx);
        assert_eq!(texts(v), ["第一章", "第二章"]);
        v.outline_set_level(0, cx);
        // 第二章 moves above 第一章 with its body; the caret's heading is the target.
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(ids[5], 0));
        assert_eq!(v.outline_target(), Some(ids[4]));
        v.outline_move(true, cx);
        let order: Vec<_> = v.core.doc.blocks.iter().map(|b| b.text.text.clone()).collect();
        assert_eq!(order, ["第二章", "正文二", "第一章", "正文一", "第一节", "节正文"]);
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(ids[2], 0));
        v.outline_shift(-1, cx);
        assert_eq!(v.core.block(ids[2]).unwrap().kind, BlockKind::Heading { level: 1, seq_auto: false });
        // The outline renders in place of the pages; double click returns to them.
        let _ = v.outline_el(window, cx);
        v.outline_pick(ids[1], true, cx);
        assert!(!v.outline.open && v.core.sel.head.block == ids[1]);
        v.repaginate(window);
        let ribbon: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        for id in ["rb-vw-outline", "rb-ol-up", "rb-ol-down", "rb-ol-promote", "rb-ol-demote"] { assert!(ribbon.contains(&id), "{id}"); }
    }
}
