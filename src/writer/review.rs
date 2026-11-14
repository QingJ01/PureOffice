//! Review imported changes without losing the document position.
use super::WriterView;
use crate::editor::core::{Pos, Selection};
use crate::model::{Block, BlockKind, TrackKind, Tracked};
use crate::fluent;
use gpui::{prelude::FluentBuilder, *};

struct Change { start: Pos, end: Pos, tracked: Tracked, text: String }

fn changes(blocks: &[Block], out: &mut Vec<Change>) {
    for b in blocks {
        for (r, m) in b.text.spans() {
            if let Some(tracked) = &m.tracked {
                out.push(Change { start: Pos::new(b.id, r.start), end: Pos::new(b.id, r.end), tracked: tracked.clone(), text: b.text.text[r].to_string() });
            }
        }
        changes(&b.children, out);
        if let BlockKind::Table(t) = &b.kind { for cell in t.rows.iter().flatten() { changes(&cell.blocks, out); } }
    }
}

impl WriterView {
    pub(super) fn review_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = vec![];
        changes(&self.core.doc.blocks, &mut rows);
        let count = rows.len();
        let mut list = div().id("review-list").flex_1().min_h_0().overflow_y_scroll().p(px(12.)).flex().flex_col().gap(px(8.));
        if rows.is_empty() { list = list.child(crate::settings::tr("没有待处理修订", "No pending changes")); }
        for (ix, row) in rows.into_iter().enumerate() {
            let (start, end) = (row.start, row.end);
            let selected = self.core.sel.head.block == start.block && self.core.sel.head.offset >= start.offset && self.core.sel.head.offset <= end.offset;
            let label = if row.tracked.kind == TrackKind::Ins { crate::settings::tr("插入", "Insertion") } else { crate::settings::tr("删除", "Deletion") };
            let button = |id: &'static str, label: &'static str| div().id((id, ix)).px(px(8.)).py(px(4.)).rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::surface())).child(label);
            list = list.child(div().id(("review-change", ix)).p(px(10.)).rounded(px(6.)).border_1().border_color(fluent::stroke())
                .when(selected, |d| d.bg(fluent::checked())).flex().flex_col().gap(px(6.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{label} · {}", row.tracked.author)))
                .child(div().text_size(px(11.)).child(row.tracked.date))
                .child(div().id(("review-locate", ix)).cursor_pointer().child(row.text).on_click(cx.listener(move |v, _, _, cx| {
                    v.core.sel = Selection { anchor: start, head: end }; v.core.reveal_caret(); v.autoscroll_pending = true; cx.notify();
                })))
                .child(div().flex().gap(px(8.))
                    .child(button("review-accept", crate::settings::tr("接受", "Accept")).on_click(cx.listener(move |v, _, _, cx| {
                        if v.core.review_at(start, true) { v.changed(cx); }
                    })))
                    .child(button("review-reject", crate::settings::tr("拒绝", "Reject")).on_click(cx.listener(move |v, _, _, cx| {
                        if v.core.review_at(start, false) { v.changed(cx); }
                    })))));
        }
        div().w(px(268.)).flex_none().h_full().flex().flex_col().bg(fluent::surface()).text_color(fluent::text()).text_size(px(12.))
            .border_l_1().border_color(fluent::stroke())
            .child(div().p(px(12.)).font_weight(FontWeight::SEMIBOLD).child(crate::localized_format!("修订（{}）", "Changes ({})", count)))
            .child(list).into_any_element()
    }
}
