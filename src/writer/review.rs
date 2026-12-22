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
        // Runs of one revision split by formatting are one entry.
        let (mut text_ix, mut format_ix) = (None::<usize>, None::<usize>);
        let add = |ix: &mut Option<usize>, change: Change, out: &mut Vec<Change>| {
            if let Some(last) = ix.and_then(|i| out.get_mut(i))
                && !change.id.is_empty() && last.end == change.start && (&last.id, &last.author, &last.label) == (&change.id, &change.author, &change.label)
            {
                last.end = change.end;
                last.text.push_str(&change.text);
            } else {
                *ix = Some(out.len());
                out.push(change);
            }
        };
        for (r, m) in b.text.spans() {
            if let Some(tracked) = &m.tracked {
                add(&mut text_ix, Change { start: Pos::new(b.id, r.start), end: Pos::new(b.id, r.end), kind: ReviewKind::Text, id: tracked.id.clone(), author: tracked.author.clone(), date: tracked.date.clone(), label: if tracked.kind == crate::model::TrackKind::Ins { crate::settings::tr("插入", "Insertion").into() } else { crate::settings::tr("删除", "Deletion").into() }, text: b.text.text[r.clone()].to_string() }, out);
            }
            if let Some(revision) = &m.format_revision {
                add(&mut format_ix, Change { start: Pos::new(b.id, r.start), end: Pos::new(b.id, r.end), kind: ReviewKind::RunFormat, id: revision.metadata.id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: crate::settings::tr("格式更改", "Formatting").into(), text: b.text.text[r].to_string() }, out);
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
            if let Some((col, revision)) = t.column_revisions.iter().enumerate().find_map(|(col, revision)| revision.as_ref().map(|revision| (col, revision)))
                && let Some(start) = t.rows.first().and_then(|row| row.get(col)).and_then(|cell| first_position(&cell.blocks))
            {
                let columns: Vec<_> = t.column_revisions.iter().enumerate().filter_map(|(col, revision)| revision.as_ref().map(|_| (col + 1).to_string())).collect();
                let text = if columns.len() == 1 { crate::localized_format!("第 {} 列", "Column {}", col + 1) } else { crate::localized_format!("第 {} 列", "Columns {}", columns.join(", ")) };
                out.push(Change { start, end: start, kind: ReviewKind::TableColumn, id: revision.metadata.id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: if revision.deleted { crate::settings::tr("删除表格列", "Table column deletion").into() } else { crate::settings::tr("插入表格列", "Table column insertion").into() }, text });
            }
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

#[cfg(test)]
mod tests {
    use super::{changes, WriterView};
    use crate::editor::core::ReviewKind;
    use crate::model::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn tracked_column_commands_and_review_entries(cx: &mut TestAppContext) {
        let table = Table { col_widths: vec![100.; 2], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None; 2], column_revisions: vec![None; 2], column_grid: None, rows: vec![vec![TableCell::empty(), TableCell::empty()], vec![TableCell::empty(), TableCell::empty()]] };
        let block = Block::new(BlockKind::Table(table), RichText::default()); let table = block.id;
        let doc = Document { blocks: vec![block], tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() };
        let view = cx.add_window(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        view.update(cx, |view, _, cx| {
            view.core.caret_in_cell(table, 0, 0); view.table_op(super::super::TableOp::InsertColRight, cx);
            let mut rows = vec![]; changes(&view.core.doc.blocks, &mut rows);
            assert_eq!(rows.len(), 1); assert_eq!(rows[0].kind, ReviewKind::TableColumn);
            assert_eq!(rows[0].label, crate::settings::tr("插入表格列", "Table column insertion")); assert!(view.dirty_flag.get());
            assert!(view.core.review_by_id(ReviewKind::TableColumn, &rows[0].id, false));
            view.core.caret_in_cell(table, 0, 1); view.table_op(super::super::TableOp::DeleteCol, cx);
            let mut rows = vec![]; changes(&view.core.doc.blocks, &mut rows);
            assert_eq!(rows.len(), 1); assert_eq!(rows[0].label, crate::settings::tr("删除表格列", "Table column deletion"));
            assert_eq!(view.core.table(table).unwrap().ncols(), 2);
            view.core.set_tracking(false, "Ada"); let before = view.core.doc.clone(); view.dirty_flag.set(false);
            view.table_op(super::super::TableOp::InsertRowBelow, cx); assert_eq!(view.core.doc, before); assert!(!view.dirty_flag.get());
        }).unwrap();
    }

    /// One revision whose runs differ in formatting is one 修订 entry.
    #[test]
    fn one_revision_split_by_formatting_is_one_entry() {
        let t = |id: &str| Some(Tracked { kind: TrackKind::Ins, id: id.into(), author: "Ada".into(), date: "2026-01-01T00:00:00Z".into() });
        let mut text = RichText::default();
        text.push("粗", Marks { bold: true, tracked: t("5"), ..Default::default() });
        text.push("细", Marks { tracked: t("5"), ..Default::default() });
        text.push(" ", Marks::default());
        text.push("另", Marks { tracked: t("6"), ..Default::default() });
        let mut rows = vec![]; changes(&[Block::new(BlockKind::Text, text)], &mut rows);
        assert_eq!(rows.iter().map(|r| (r.id.as_str(), r.text.as_str(), r.end.offset - r.start.offset)).collect::<Vec<_>>(), vec![("5", "粗细", 6), ("6", "另", 3)]);
    }
}
