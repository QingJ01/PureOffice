//! M2 批注 / 题注: the margin comment strip the feature map (§7.9/7.11) draws
//! beside each page, plus 题注 numbering for images.
//!
//! Data lives on the document (`Document::comments` + `Marks::comment`
//! anchors, written as `<comments>` + `<comment id="…">` in DocxXML), so this
//! file only wires dialogs → model edits → a rail next to the page stack.
//! `render::render_pages` stays untouched: `page_area` mounts the rail beside
//! the sheets and `comment_chip`s position themselves from `layout::Placed`
//! geometry — the "sidebar comment strip" the spec accepts as the in-page
//! marker.

use super::{render, WriterView};
use crate::editor::core::{EditKind, Pos, Selection};
use crate::model::{BlockId, BlockKind, Comment, comment_anchor, each_text_mut};
use crate::theme::{self, Theme};
use gpui::prelude::FluentBuilder;
use gpui::*;

/// Width of the rail + chips; the sheets sit to its left.
const RAIL_W: f32 = 236.;
/// Chips hang level with their anchor's first placed line, cascading downward
/// when several land on one page.
const CHIP_H: f32 = 96.;

impl WriterView {
    /// `c1`, `c2`, … — never reuse an id a deleted comment had.
    fn next_comment_id(&self) -> String {
        let max = self
            .core
            .doc
            .comments
            .iter()
            .filter_map(|c| c.id.strip_prefix('c').and_then(|n| n.parse::<u64>().ok()))
            .max()
            .unwrap_or(0);
        format!("c{}", max + 1)
    }

    /// 新建批注 / ⌥⌘M result: wrap the current selection in a comment anchor
    /// and append the note. `apply_marks` covers a multi-block selection;
    /// `target` already filtered out code blocks.
    pub fn add_comment(&mut self, text: &str, date: &str, cx: &mut Context<Self>) {
        let id = self.next_comment_id();
        let note = Comment::new(id.clone(), crate::settings::text("我"), date, text);
        // `apply_marks` takes a Copy closure; capture a &str.
        let anchor = id.as_str();
        self.core.apply_marks(move |m| m.comment = Some(anchor.to_string()));
        if comment_anchor(&self.core.doc.blocks, &id).is_some() {
            self.core.doc.comments.push(note);
            self.changed(cx);
        }
    }

    /// 编辑 (rail ✎): update the note, keep its anchor.
    pub fn edit_comment(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        if self.core.doc.comments.iter().any(|c| c.id == id) {
            self.core.checkpoint(EditKind::Other);
            let c = self.core.doc.comments.iter_mut().find(|c| c.id == id).unwrap();
            c.text = text.to_string();
            self.changed(cx);
        }
    }

    /// 删除: drop the note and unwrap its anchor (text keeps its other marks).
    pub fn delete_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        self.core.checkpoint(EditKind::Other);
        self.core.doc.comments.retain(|c| c.id != id);
        each_text_mut(&mut self.core.doc.blocks, &mut |t| {
            t.update_marks(0..t.len(), |m| {
                if m.comment.as_deref() == Some(id.as_str()) {
                    m.comment = None;
                }
            })
        });
        self.changed(cx);
    }

    /// 解决/重新打开: resolved chips dim and stay listed until 删除.
    pub fn toggle_resolve_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.core.doc.comments.iter().any(|c| c.id == id) {
            self.core.checkpoint(EditKind::Other);
            let c = self.core.doc.comments.iter_mut().find(|c| c.id == id).unwrap();
            c.resolved = !c.resolved;
            self.changed(cx);
        }
    }

    /// Select the anchored text and bring it into view (chip click, 上/下一条).
    fn goto_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some((block, r)) = comment_anchor(&self.core.doc.blocks, id) {
            self.core.sel = Selection { anchor: Pos::new(block, r.start), head: Pos::new(block, r.end) };
            self.core.reveal_caret();
            self.autoscroll_pending = true;
            cx.notify();
        }
    }

    /// 上一条 / 下一条 in document order, wrapping at both ends.
    /// (Ribbon `rv-prev`/`rv-next` — wired when office-plan lands them.)
    #[allow(dead_code)]
    pub fn step_comment(&mut self, forward: bool, cx: &mut Context<Self>) {
        let order: Vec<String> = self
            .core
            .doc
            .comments
            .iter()
            .filter(|c| comment_anchor(&self.core.doc.blocks, &c.id).is_some())
            .map(|c| c.id.clone())
            .collect();
        if order.is_empty() {
            return;
        }
        let cur = order
            .iter()
            .position(|id| comment_anchor(&self.core.doc.blocks, id).map(|(b, _)| b) == Some(self.core.sel.head.block));
        let next = match (cur, forward) {
            (Some(i), true) => (i + 1) % order.len(),
            (Some(i), false) => (i + order.len() - 1) % order.len(),
            (None, true) => 0,
            (None, false) => order.len() - 1,
        };
        self.goto_comment(&order[next], cx);
    }

    /// 视图 ribbon's 批注开关 (`vw-comments`).
    #[allow(dead_code)]
    pub fn toggle_comments(&mut self, cx: &mut Context<Self>) {
        self.comments_visible = !self.comments_visible;
        cx.notify();
    }

    /// Rail 编辑: reopen the 编辑批注 dialog seeded with the note.
    pub fn open_comment_edit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = self.core.doc.comments.iter().find(|c| c.id == id) {
            let (id, text) = (c.id.clone(), c.text.clone());
            self.dialogs.update(cx, |d, cx| d.open_comment_edit(id, &text, window, cx));
        }
    }

    /// First image block under the caret/block selection, for 插入题注.
    pub fn selected_image(&self) -> Option<BlockId> {
        let pick = |id: BlockId| match self.core.block(id).map(|b| &b.kind) {
            Some(BlockKind::Image { .. }) => Some(id),
            _ => None,
        };
        for id in self.core.block_sel_ids() {
            if let Some(hit) = pick(id) {
                return Some(hit);
            }
        }
        pick(self.core.sel.head.block)
    }

    /// 题注 result: `图 {n} {text}` on the selected image, n counting images
    /// with a non-empty caption before it (Word's auto-numbered caption).
    pub fn insert_caption(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(id) = self.selected_image() else { return };
        let mut n = 0usize;
        count_numbered(&self.core.doc.blocks, &mut n, Some(id));
        self.core.checkpoint(EditKind::Other);
        if let Some(b) = self.core.block_mut(id)
            && let BlockKind::Image { caption, .. } = &mut b.kind
        {
            let caption_text = if text.trim().is_empty() {
                format!("{} {}", crate::settings::text("图"), n + 1)
            } else {
                format!("{} {} {}", crate::settings::text("图"), n + 1, text.trim())
            };
            *caption = Some(caption_text);
            self.changed(cx);
        }
    }

    /// The strip rendered beside `render_pages`: one chip per 批注 that still
    /// has an anchor, level with the block it is on. Mounted by `page_area`
    /// (`mod.rs`), inside the same theme::light scope as the sheets.
    pub fn comment_rail(&self, zoom: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.comments_visible || self.core.doc.comments.is_empty() {
            return None;
        }
        // Anchor block → (page index, y inside the page).
        let mut place = rustc_hash::FxHashMap::default();
        for (i, page) in self.pages.pages.iter().enumerate() {
            for band in &page.bands {
                for p in &band.placements {
                    place.entry(p.id).or_insert((i, p.y));
                }
            }
        }
        let (_, ph) = self.setup.size_px();
        let slot = ph + render::PAGE_GAP;
        let mut chips: Vec<(&Comment, usize, f32)> = vec![];
        for c in &self.core.doc.comments {
            if let Some((block, _)) = comment_anchor(&self.core.doc.blocks, &c.id)
                && let Some(&(page, y)) = place.get(&block)
            {
                chips.push((c, page, y));
            }
        }
        chips.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.total_cmp(&b.2)));
        // Cascade chips that would overlap on one page.
        let mut rail = div().absolute().right_0().top_0().w(px(RAIL_W));
        let mut ends: rustc_hash::FxHashMap<usize, f32> = rustc_hash::FxHashMap::default();
        for (c, page, y) in chips {
            let natural = 22. + (page as f32 * slot + self.setup.margins.top + y) * zoom;
            let top = natural.max(*ends.get(&page).unwrap_or(&0.));
            ends.insert(page, top + CHIP_H);
            rail = rail.child(self.comment_chip(c, top, cx));
        }
        Some(rail.into_any_element())
    }

    fn comment_chip(&self, c: &Comment, top: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let id = SharedString::from(c.id.clone());
        let (eid, did, rid) = (
            SharedString::from(format!("c-edit-{}", c.id)),
            SharedString::from(format!("c-del-{}", c.id)),
            SharedString::from(format!("c-res-{}", c.id)),
        );
        let (for_edit, for_del, for_res, for_jump) = (c.id.clone(), c.id.clone(), c.id.clone(), c.id.clone());
        div()
            .id(id)
            .absolute()
            .top(px(top))
            .right(px(8.))
            .w(px(RAIL_W - 16.))
            .p(px(8.))
            .rounded(px(6.))
            .bg(white())
            .shadow(theme::shadow_panel())
            .border_1()
            .border_color(Theme::line_border())
            .cursor_pointer()
            .when(c.resolved, |d| d.opacity(0.6))
            .on_click(cx.listener(move |this, _, _, cx| this.goto_comment(&for_jump, cx)))
            .child(
                div().flex().items_center().gap(px(4.)).text_size(px(10.5)).text_color(Theme::text_caption()).child(
                    div().w(px(6.)).h(px(6.)).rounded_full().flex_none().bg(theme::c(theme::craft::O500)),
                )
                .child(if c.author.is_empty() { crate::settings::text("我").to_string() } else { c.author.clone() })
                .child(if c.date.is_empty() { String::new() } else { c.date.clone() })
                .when(c.resolved, |d| d.child(crate::settings::text("已解决").to_string())),
            )
            .child(
                div()
                    .mt(px(4.))
                    .w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(Theme::text())
                    .child(c.text.clone()),
            )
            .child(
                div()
                    .mt(px(4.))
                    .flex()
                    .gap(px(8.))
                    .text_size(px(10.5))
                    .text_color(Theme::link())
                    .child(
                        div()
                            .id(eid)
                            .cursor_pointer()
                            .hover(|s| s.text_color(Theme::link_hover()))
                            .on_click(cx.listener(move |this, _, window, cx| this.open_comment_edit(&for_edit, window, cx)))
                            .child(crate::settings::text("编辑").to_string()),
                    )
                    .child(
                        div()
                            .id(rid)
                            .cursor_pointer()
                            .hover(|s| s.text_color(Theme::link_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_resolve_comment(&for_res, cx)))
                            .child(crate::settings::text(if c.resolved { "重新打开" } else { "解决" }).to_string()),
                    )
                    .child(
                        div()
                            .id(did)
                            .cursor_pointer()
                            .hover(|s| s.text_color(Theme::link_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| this.delete_comment(&for_del, cx)))
                            .child(crate::settings::text("删除").to_string()),
                    ),
            )
    }
}

/// Count captioned images in document order, stopping before `before`
/// (`None` counts all): the n of `图 n` the next caption gets.
fn count_numbered(blocks: &[crate::model::Block], n: &mut usize, before: Option<BlockId>) -> bool {
    for b in blocks {
        if Some(b.id) == before {
            return true;
        }
        if let BlockKind::Image { caption, .. } = &b.kind
            && caption.as_deref().is_some_and(|c| !c.is_empty())
        {
            *n += 1;
        }
        if let BlockKind::Table(t) = &b.kind {
            for row in &t.rows {
                for cell in row {
                    if count_numbered(&cell.blocks, n, before) {
                        return true;
                    }
                }
            }
        }
        if count_numbered(&b.children, n, before) {
            return true;
        }
    }
    false
}
