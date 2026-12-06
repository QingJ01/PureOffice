//! Review imported changes without losing the document position.
use super::WriterView;
use crate::editor::core::{Pos, ReviewKind, ReviewTarget, Selection};
use crate::model::{Block, BlockKind};
use crate::fluent;
use gpui::{prelude::FluentBuilder, *};

struct Change { start: Pos, end: Pos, kind: ReviewKind, id: String, author: String, date: String, label: String, text: String }

pub(super) fn selection_contains_target(selection: &Selection, target: &ReviewTarget) -> bool {
    selection.anchor.block == target.position.block && selection.head.block == target.position.block
        && (selection.anchor.offset.min(selection.head.offset)..=selection.anchor.offset.max(selection.head.offset)).contains(&target.position.offset)
}

fn first_position(blocks: &[Block]) -> Option<Pos> {
    let block = blocks.first()?;
    if block.kind.has_text() { Some(Pos::new(block.id, 0)) }
    else if let BlockKind::Table(table) = &block.kind { first_position(&table.rows.first()?.first()?.blocks) }
    else if block.kind.is_container() { first_position(&block.children).or(Some(Pos::new(block.id, 0))) }
    else { Some(Pos::new(block.id, 0)) }
}

fn changes(blocks: &[Block], out: &mut Vec<Change>) {
    for b in blocks {
        if let Some(revision) = &b.move_revision && revision.source && revision.index == 0 {
            let start = Pos::new(b.id, 0);
            out.push(Change { start, end: Pos::new(b.id, b.text.len()), kind: ReviewKind::Move, id: revision.name.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: crate::settings::tr("移动", "Move").into(), text: b.text.text.clone() });
        }
        for (r, m) in b.text.spans() {
            if let Some(tracked) = &m.tracked {
                out.push(Change { start: Pos::new(b.id, r.start), end: Pos::new(b.id, r.end), kind: ReviewKind::Text, id: tracked.id.clone(), author: tracked.author.clone(), date: tracked.date.clone(), label: if tracked.kind == crate::model::TrackKind::Ins { crate::settings::tr("插入", "Insertion").into() } else { crate::settings::tr("删除", "Deletion").into() }, text: b.text.text[r.clone()].to_string() });
            }
            if let Some(revision) = &m.format_revision {
                out.push(Change { start: Pos::new(b.id, r.start), end: Pos::new(b.id, r.end), kind: ReviewKind::RunFormat, id: revision.metadata.id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: crate::settings::tr("格式更改", "Formatting").into(), text: b.text.text[r].to_string() });
            }
        }
        if let Some(revision) = &b.paragraph_format_revision {
            out.push(Change { start: Pos::new(b.id, 0), end: Pos::new(b.id, b.text.len()), kind: ReviewKind::ParagraphFormat, id: revision.metadata.id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: crate::settings::tr("段落格式", "Paragraph formatting").into(), text: b.text.text.clone() });
        }
        if let Some(mark) = &b.paragraph_mark {
            out.push(Change { start: Pos::new(b.id, 0), end: Pos::new(b.id, b.text.len()), kind: ReviewKind::ParagraphMark, id: mark.id.clone(), author: mark.author.clone(), date: mark.date.clone(), label: if mark.kind == crate::model::TrackKind::Ins { crate::settings::tr("插入段落", "Paragraph break insertion").into() } else { crate::settings::tr("删除段落", "Paragraph break deletion").into() }, text: b.text.text.clone() });
        }
        if let Some(revision) = &b.section_revision {
            let start = Pos::new(b.id, 0);
            out.push(Change { start, end: start, kind: ReviewKind::Section, id: revision.metadata.id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: crate::settings::tr("分节更改", "Section change").into(), text: crate::settings::tr("分节更改", "Section change").into() });
        }
        changes(&b.children, out);
        if let BlockKind::Table(t) = &b.kind {
            for (row_index, row) in t.rows.iter().enumerate() {
                if let Some(revision) = t.row_revisions.get(row_index).and_then(Option::as_ref)
                    && let Some(start) = row.first().and_then(|cell| first_position(&cell.blocks))
                {
                    let text = crate::localized_format!("第 {} 行", "Row {}", row_index + 1);
                    out.push(Change { start, end: start, kind: ReviewKind::TableRow, id: revision.id.clone(), author: revision.author.clone(), date: revision.date.clone(), label: if revision.kind == crate::model::TrackKind::Ins { crate::settings::tr("插入表格行", "Table row insertion").into() } else { crate::settings::tr("删除表格行", "Table row deletion").into() }, text });
                }
                for cell in row { changes(&cell.blocks, out); }
            }
        }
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
            let kind = row.kind;
            let accept_target = ReviewTarget { position: start, kind, id: row.id.clone() };
            let locate_target = accept_target.clone();
            let reject_target = accept_target.clone();
            let label = row.label;
            let button = |id: &'static str, label: &'static str| div().id((id, ix)).px(px(8.)).py(px(4.)).rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::surface())).child(label);
            list = list.child(div().id(("review-change", ix)).p(px(10.)).rounded(px(6.)).border_1().border_color(fluent::stroke())
                .when(selected, |d| d.bg(fluent::checked())).flex().flex_col().gap(px(6.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{label} · {}", row.author)))
                .child(div().text_size(px(11.)).child(row.date))
                .child(div().id(("review-locate", ix)).cursor_pointer().child(row.text).on_click(cx.listener(move |v, _, _, cx| {
                    v.core.sel = Selection { anchor: start, head: end };
                    v.review_cursor = Some(locate_target.clone());
                    v.core.reveal_caret(); v.autoscroll_pending = true; cx.notify();
                })))
                .child(div().flex().gap(px(8.))
                    .child(button("review-accept", crate::settings::tr("接受", "Accept")).on_click(cx.listener(move |v, _, _, cx| {
                        if v.core.review_target(&accept_target, true) { v.review_cursor = None; v.changed(cx); }
                    })))
                    .child(button("review-reject", crate::settings::tr("拒绝", "Reject")).on_click(cx.listener(move |v, _, _, cx| {
                        if v.core.review_target(&reject_target, false) { v.review_cursor = None; v.changed(cx); }
                    })))));
        }
        div().w(px(268.)).flex_none().h_full().flex().flex_col().bg(fluent::surface()).text_color(fluent::text()).text_size(px(12.))
            .border_l_1().border_color(fluent::stroke())
            .child(div().p(px(12.)).font_weight(FontWeight::SEMIBOLD).child(crate::localized_format!("修订（{}）", "Changes ({})", count)))
            .child(list).into_any_element()
    }
}
