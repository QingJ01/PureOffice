//! Review imported changes without losing the document position.
use super::WriterView;
use crate::editor::core::{Pos, ReviewKind, ReviewTarget, Selection};
use crate::model::{Block, BlockKind, TrackKind, Tracked};
use crate::fluent;
use gpui::{prelude::FluentBuilder, *};
use pureoffice_core::editor::revise::same_change;
use rustc_hash::FxHashMap as HashMap;
use std::borrow::Cow;

/// How a change is listed with the rest of its insertion: it isn't, with its text, or as the end of
/// a paragraph (the text it is listed with alone isn't part of the change).
#[derive(Clone, Copy, PartialEq)]
enum Part { No, Text, End }

#[derive(Clone)]
pub(super) struct Change { start: Pos, end: Pos, kind: ReviewKind, id: String, author: String, date: String, label: String, text: String, new: bool, part: Part, also: Vec<(Pos, Pos)> }

impl Change {
    fn own(&self) -> &str { if self.part == Part::End { "¶" } else { &self.text } }
    fn has(&self, p: Pos) -> bool {
        std::iter::once(&(self.start, self.end)).chain(&self.also).any(|(start, end)| p.block == start.block && (start.offset..=end.offset).contains(&p.offset))
    }
}

/// `all` with what is reviewed together as one: the text, paragraphs and tables of an insertion or a deletion.
pub(super) fn together<'a>(all: impl Iterator<Item = &'a Change>) -> Vec<Cow<'a, Change>> {
    const LONG: usize = 300;
    let mut out: Vec<Cow<Change>> = vec![];
    let mut seen = HashMap::default();
    for c in all {
        if c.part != Part::No && !c.id.is_empty() {
            if let Some(&i) = seen.get(&(&c.id, &c.author, &c.date, c.new)) {
                let first: &mut Change = Cow::to_mut(&mut out[i]);
                if first.also.is_empty() { first.text = first.own().to_string(); }
                if first.label != c.label { first.label = if c.new { crate::settings::tr("插入", "Insertion").into() } else { crate::settings::tr("删除", "Deletion").into() }; }
                if first.text.len() < LONG {
                    if first.also.last().map_or(first.end, |at| at.1).block != c.start.block { first.text.push('\n'); }
                    first.text.push_str(c.own());
                    if first.text.len() >= LONG { first.text.push('…'); }
                }
                first.also.push((c.start, c.end));
                continue;
            }
            seen.insert((&c.id, &c.author, &c.date, c.new), out.len());
        }
        out.push(Cow::Borrowed(c));
    }
    out
}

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

pub(super) fn changes(blocks: &[Block], out: &mut Vec<Change>) { changes_in(blocks, None, out); }

/// `row`: what the table row they are in is, new or deleted; what came or goes with it isn't listed.
fn changes_in(blocks: &[Block], row: Option<&Tracked>, out: &mut Vec<Change>) {
    let own = |t: &&Tracked| row.is_none_or(|row| !same_change(row, t));
    for b in blocks {
        if let Some(revision) = &b.move_revision && revision.source && revision.index == 0 {
            let start = Pos::new(b.id, 0);
            out.push(Change { start, end: Pos::new(b.id, b.text.len()), kind: ReviewKind::Move, id: revision.name.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: crate::settings::tr("移动", "Move").into(), text: b.text.text.clone(), new: false, part: Part::No, also: vec![] });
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
            if let Some(tracked) = m.tracked.as_ref().filter(own) {
                add(&mut text_ix, Change { start: Pos::new(b.id, r.start), end: Pos::new(b.id, r.end), kind: ReviewKind::Text, id: tracked.id.clone(), author: tracked.author.clone(), date: tracked.date.clone(), label: if tracked.kind == TrackKind::Ins { crate::settings::tr("插入", "Insertion").into() } else { crate::settings::tr("删除", "Deletion").into() }, text: b.text.text[r.clone()].to_string(), new: tracked.kind == TrackKind::Ins, part: Part::Text, also: vec![] }, out);
            }
            if let Some(revision) = &m.format_revision {
                add(&mut format_ix, Change { start: Pos::new(b.id, r.start), end: Pos::new(b.id, r.end), kind: ReviewKind::RunFormat, id: revision.metadata.id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: crate::settings::tr("格式更改", "Formatting").into(), text: b.text.text[r].to_string(), new: false, part: Part::No, also: vec![] }, out);
            }
        }
        if let Some(revision) = &b.paragraph_format_revision {
            out.push(Change { start: Pos::new(b.id, 0), end: Pos::new(b.id, b.text.len()), kind: ReviewKind::ParagraphFormat, id: revision.metadata.id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: crate::settings::tr("段落格式", "Paragraph formatting").into(), text: b.text.text.clone(), new: false, part: Part::No, also: vec![] });
        }
        if let Some(mark) = b.paragraph_mark.as_ref().filter(own) {
            // A picture or a line is new, or deleted, itself.
            let new = mark.kind == TrackKind::Ins;
            let (label, text, part) = match &b.kind {
                BlockKind::Image { .. } | BlockKind::Divider | BlockKind::PageBreak => (if new { crate::settings::tr("插入", "Insertion") } else { crate::settings::tr("删除", "Deletion") },
                    crate::settings::text(match b.kind { BlockKind::Divider => "分隔线", BlockKind::PageBreak => "分页符", _ => "图片" }).to_string(), Part::Text),
                _ => (if new { crate::settings::tr("插入段落", "Paragraph break insertion") } else { crate::settings::tr("删除段落", "Paragraph break deletion") },
                    if b.text.is_empty() { "¶".to_string() } else { b.text.text.clone() }, Part::End),
            };
            out.push(Change { start: Pos::new(b.id, 0), end: Pos::new(b.id, b.text.len()), kind: ReviewKind::ParagraphMark, id: mark.id.clone(), author: mark.author.clone(), date: mark.date.clone(), label: label.into(), text, new, part, also: vec![] });
        }
        if let Some(revision) = &b.section_revision {
            let start = Pos::new(b.id, 0);
            out.push(Change { start, end: start, kind: ReviewKind::Section, id: revision.metadata.id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: crate::settings::tr("分节更改", "Section change").into(), text: crate::settings::tr("分节更改", "Section change").into(), new: false, part: Part::No, also: vec![] });
        }
        changes_in(&b.children, row, out);
        if let BlockKind::Table(t) = &b.kind {
            if let Some((col, revision)) = t.column_revisions.iter().enumerate().find_map(|(col, revision)| revision.as_ref().map(|revision| (col, revision)))
                && let Some(start) = t.rows.first().and_then(|row| row.get(col)).and_then(|cell| first_position(&cell.blocks))
            {
                let columns: Vec<_> = t.column_revisions.iter().enumerate().filter_map(|(col, revision)| revision.as_ref().map(|_| (col + 1).to_string())).collect();
                let text = if columns.len() == 1 { crate::localized_format!("第 {} 列", "Column {}", col + 1) } else { crate::localized_format!("第 {} 列", "Columns {}", columns.join(", ")) };
                out.push(Change { start, end: start, kind: ReviewKind::TableColumn, id: revision.metadata.id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone(), label: if revision.deleted { crate::settings::tr("删除表格列", "Table column deletion").into() } else { crate::settings::tr("插入表格列", "Table column insertion").into() }, text, new: false, part: Part::No, also: vec![] });
            }
            // A whole table is one change.
            let whole = t.whole_revision();
            if let Some(revision) = whole.filter(own) && let Some(start) = t.rows.first().and_then(|row| row.first()).and_then(|cell| first_position(&cell.blocks)) {
                let new = revision.kind == TrackKind::Ins;
                let part = if t.row_revisions.iter().all(|r| r.as_ref() == Some(revision)) { Part::Text } else { Part::No };
                out.push(Change { start, end: start, kind: ReviewKind::TableRow, id: revision.id.clone(), author: revision.author.clone(), date: revision.date.clone(), label: if new { crate::settings::tr("插入表格", "Table insertion").into() } else { crate::settings::tr("删除表格", "Table deletion").into() }, text: crate::localized_format!("表格（{} 行 {} 列）", "Table ({} × {})", t.rows.len(), t.ncols()), new, part, also: vec![] });
            }
            for (row_index, cells) in t.rows.iter().enumerate() {
                let mark = t.row_revisions.get(row_index).and_then(Option::as_ref);
                if let Some(revision) = mark.filter(|_| whole.is_none()).filter(own)
                    && let Some(start) = cells.first().and_then(|cell| first_position(&cell.blocks))
                {
                    let text = crate::localized_format!("第 {} 行", "Row {}", row_index + 1);
                    out.push(Change { start, end: start, kind: ReviewKind::TableRow, id: revision.id.clone(), author: revision.author.clone(), date: revision.date.clone(), label: if revision.kind == TrackKind::Ins { crate::settings::tr("插入表格行", "Table row insertion").into() } else { crate::settings::tr("删除表格行", "Table row deletion").into() }, text, new: false, part: Part::No, also: vec![] });
                }
                for cell in cells { changes_in(&cell.blocks, row.or(mark), out); }
            }
        }
    }
}

impl WriterView {
    pub(super) fn review_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut facts = self.facts.borrow_mut();
        let rows = facts.revisions(&self.core.doc.blocks);
        let count = rows.len();
        let mut list = div().id("review-list").flex_1().min_h_0().overflow_y_scroll().p(px(12.)).flex().flex_col().gap(px(8.));
        if rows.is_empty() { list = list.child(crate::settings::tr("没有待处理修订", "No pending changes")); }
        for (ix, row) in rows.into_iter().enumerate() {
            let (start, end) = (row.start, row.end);
            let selected = row.has(self.core.sel.head);
            let kind = row.kind;
            let accept_target = ReviewTarget { position: start, kind, id: row.id.clone() };
            let locate_target = accept_target.clone();
            let reject_target = accept_target.clone();
            let label = &row.label;
            let button = |id: &'static str, label: &'static str| div().id((id, ix)).px(px(8.)).py(px(4.)).rounded(px(4.)).cursor_pointer().hover(|s| s.bg(fluent::surface())).child(label);
            list = list.child(div().id(("review-change", ix)).p(px(10.)).rounded(px(6.)).border_1().border_color(fluent::stroke())
                .when(selected, |d| d.bg(fluent::checked())).flex().flex_col().gap(px(6.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{label} · {}", row.author)))
                .child(div().text_size(px(11.)).child(row.date.clone()))
                .child(div().id(("review-locate", ix)).cursor_pointer().child(row.text.clone()).on_click(cx.listener(move |v, _, _, cx| {
                    v.core.sel = Selection { anchor: start, head: end };
                    v.review_cursor = Some(locate_target.clone());
                    v.core.reveal_caret(); v.autoscroll_pending = true; cx.notify();
                })))
                .child(div().flex().gap(px(8.))
                    .child(button("review-accept", crate::settings::tr("接受", "Accept")).on_click(cx.listener(move |v, _, _, cx| {
                        if v.core.review_target(&accept_target, true) { v.review_cursor = None; v.changed(cx); } else { v.show_track_error(cx); }
                    })))
                    .child(button("review-reject", crate::settings::tr("拒绝", "Reject")).on_click(cx.listener(move |v, _, _, cx| {
                        if v.core.review_target(&reject_target, false) { v.review_cursor = None; v.changed(cx); } else { v.show_track_error(cx); }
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
    use crate::editor::core::{Pos, ReviewKind, ReviewTarget, Selection};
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

    /// What is pasted or put in at once is one entry, whatever it is made up of, and is reviewed as one.
    #[gpui::test]
    fn an_insertion_is_one_entry(cx: &mut TestAppContext) {
        const PICTURE: &str = "<img src=\"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==\" width=\"1\" height=\"1\"/>";
        let doc = crate::docxml::parse("<tracking enabled=\"true\" author=\"Ada\"/><p>one</p><p>two</p>").unwrap();
        let view = cx.add_window(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        view.update(cx, |view, _, cx| {
            let start = crate::docxml::serialize(&view.core.doc);
            let entries = |view: &WriterView| view.facts.borrow_mut().revisions(&view.core.doc.blocks).into_iter()
                .map(|r| (r.label.clone(), r.text.clone(), ReviewTarget { position: r.start, kind: r.kind, id: r.id.clone() })).collect::<Vec<_>>();
            let end = |view: &mut WriterView| view.core.sel = Selection::caret(Pos::new(view.core.doc.blocks[0].id, 3));
            let pasted = format!("<p>X</p><table><tr><td><p>H</p></td><td><p>I</p></td></tr></table>{PICTURE}<p>Y</p>");
            let table = crate::localized_format!("表格（{} 行 {} 列）", "Table ({} × {})", 1, 2);
            let insertion = crate::settings::tr("插入", "Insertion");
            for (put, label, text) in [
                ((|v, cx| { v.core.paste_doc(crate::docxml::parse(&v.notice.take().unwrap()).unwrap(), false); v.changed(cx) }) as fn(&mut WriterView, &mut gpui::Context<WriterView>), insertion, format!("X¶\n{table}\n{}\nY", crate::settings::text("图片"))),
                (|v, cx| v.insert_table(1, 2, cx), crate::settings::tr("插入表格", "Table insertion"), table.clone()),
                (|v, cx| v.insert_divider(cx), insertion, crate::settings::text("分隔线").to_string()),
            ] {
                end(view); view.notice = Some(pasted.clone().into());
                put(view, cx);
                let all = entries(view);
                // One that goes between the paragraphs has the end of the first one with it.
                assert!(all.len() == 1 && (all[0].0 == label || all[0].0 == insertion) && all[0].1.contains(&text), "{:?}", all.iter().map(|e| (&e.0, &e.1)).collect::<Vec<_>>());
                assert!(view.core.review_target(&all[0].2, false));
                assert_eq!(crate::docxml::serialize(&view.core.doc), start);
            }
            // A table in a file, each piece of it with an id of its own; its rows and what is in them came with it.
            let row = |id: u32| format!("<tr row-change=\"ins\" row-id=\"{id}\" row-author=\"Bo\" row-date=\"2026-01-01T00:00:00Z\"><td><p><span track=\"ins\" track-id=\"{}\" track-author=\"Bo\" track-date=\"2026-01-01T00:00:00Z\">x</span></p></td><td><p></p></td></tr>", id + 1);
            view.core.doc = crate::docxml::parse(&format!("<p>one</p><table>{}{}</table>", row(5), row(7))).unwrap();
            let all = entries(view);
            assert_eq!(all.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), [crate::settings::tr("插入表格", "Table insertion")]);
            assert!(view.core.review_target(&all[0].2, true) && entries(view).is_empty() && view.core.doc.blocks.len() == 2);
        }).unwrap();
    }

    /// So is what is deleted at once, by ⌫, by typing or 输入法 over it, or by cutting; one ⌘Z takes it back.
    #[gpui::test]
    fn a_deletion_is_one_entry(cx: &mut TestAppContext) {
        const PICTURE: &str = "<img src=\"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==\" width=\"1\" height=\"1\"/>";
        use gpui::EntityInputHandler;
        let doc = format!("<tracking enabled=\"true\" author=\"Ada\"/><p>one</p><table><tr><td><p>H</p></td><td><p>I</p></td></tr></table>{PICTURE}<hr/><page-break/><p>two</p><p>three</p>");
        let view = cx.add_window(|window, cx| WriterView::build(crate::docxml::parse(&doc).unwrap(), None, Default::default(), window, cx));
        view.update(cx, |view, window, cx| {
            let start = crate::docxml::serialize(&view.core.doc);
            let entries = |view: &WriterView| view.facts.borrow_mut().revisions(&view.core.doc.blocks).into_iter()
                .map(|r| (r.label.clone(), r.text.clone(), ReviewTarget { position: r.start, kind: r.kind, id: r.id.clone() })).collect::<Vec<_>>();
            let (deletion, insertion) = (crate::settings::tr("删除", "Deletion"), crate::settings::tr("插入", "Insertion"));
            let t = |s| crate::settings::text(s);
            let whole = format!("ne¶\n{}\n{}\n{}\n{}\ntw", crate::localized_format!("表格（{} 行 {} 列）", "Table ({} × {})", 1, 2), t("图片"), t("分隔线"), t("分页符"));
            type Act = fn(&mut WriterView, &mut gpui::Window, &mut gpui::Context<WriterView>);
            for (act, typed) in [
                ((|v, _, cx| v.backspace(cx)) as Act, ""), (|v, _, cx| v.delete_forward(cx), ""), (|v, w, cx| v.replace_text_in_range(None, "", w, cx), ""),
                (|v, _, cx| v.insert_text("新", cx), "新"), (|v, w, cx| v.replace_text_in_range(None, "新", w, cx), "新"),
                (|v, w, cx| { for s in ["x", "xi", "xin"] { v.replace_and_mark_text_in_range(None, s, None, w, cx); } v.replace_text_in_range(None, "新", w, cx) }, "新"),
            ] {
                let (from, to) = (view.core.doc.blocks[0].id, view.core.doc.blocks[5].id);
                view.core.sel = Selection { anchor: Pos::new(from, 1), head: Pos::new(to, 2) };
                act(view, window, cx);
                assert!(view.notice.is_none() && view.dirty_flag.get(), "{:?}", view.notice);
                let all = entries(view);
                assert_eq!(all.iter().map(|e| (e.0.as_str(), e.1.as_str())).collect::<Vec<_>>(), [(deletion, whole.as_str()), (insertion, typed)][..1 + usize::from(!typed.is_empty())]);
                assert_eq!(view.core.sel, Selection::caret(Pos::new(to, 2 + typed.len())));
                let after = crate::docxml::serialize(&view.core.doc);
                assert!(view.core.review_target(&all[0].2, true) && view.core.doc.blocks.len() == 2 && view.core.doc.blocks[0].text.text == format!("o{typed}o"));
                assert!(view.core.undo() && crate::docxml::serialize(&view.core.doc) == after);
                assert!(view.core.review_all(false) > 0 && crate::docxml::serialize(&view.core.doc) == start && view.core.undo());
                assert!(view.core.undo());
                assert_eq!(crate::docxml::serialize(&view.core.doc), start, "one step");
            }
            // 输入法 given up: all is as it was.
            let (from, to) = (view.core.doc.blocks[0].id, view.core.doc.blocks[5].id);
            view.core.sel = Selection { anchor: Pos::new(from, 1), head: Pos::new(to, 2) };
            for s in ["x", "xi", ""] { view.replace_and_mark_text_in_range(None, s, None, window, cx); }
            assert_eq!(crate::docxml::serialize(&view.core.doc), start);
            // 删除表格, and ⌫ with cells or a picture selected.
            let (table, picture) = (view.core.doc.blocks[1].id, view.core.doc.blocks[2].id);
            for (act, label) in [
                ((|v, _, cx| v.table_op(super::super::TableOp::DeleteTable, cx)) as Act, crate::settings::tr("删除表格", "Table deletion")),
                (|v, _, cx| { v.core.select_cells(super::super::CellSel { table: v.core.doc.blocks[1].id, anchor: (0, 0), head: (0, 1), kind: super::super::CellSelKind::Range }); v.backspace(cx) }, deletion),
                (|v, _, cx| { v.core.select_block(v.core.doc.blocks[2].id); v.backspace(cx) }, deletion), (|v, _, cx| { v.core.select_block(v.core.doc.blocks[2].id); v.delete_forward(cx) }, deletion),
                (|v, _, cx| { v.core.select_block(v.core.doc.blocks[2].id); v.image_op(super::super::ImageOp::Delete, cx) }, deletion),
            ] {
                view.core.caret_in_cell(table, 0, 0);
                act(view, window, cx);
                assert!(view.notice.is_none(), "{:?}", view.notice);
                let all = entries(view);
                assert!(all.len() == 1 && all[0].0 == label, "{:?}", all.iter().map(|e| (&e.0, &e.1)).collect::<Vec<_>>());
                assert!(view.core.review_target(&all[0].2, false) && crate::docxml::serialize(&view.core.doc) == start);
            }
            // The same picture without 修订 is gone, not the character before the caret.
            view.core.set_tracking(false, "Ada");
            view.core.sel = Selection::caret(Pos::new(to, 2));
            view.core.select_block(picture);
            view.backspace(cx);
            assert!(view.core.block(picture).is_none() && view.core.text_of(to).unwrap().text == "two");
            // So it is with 删除图片; either is one step.
            assert!(view.core.undo() && view.core.block(picture).is_some());
            view.core.select_block(picture);
            view.image_op(super::super::ImageOp::Delete, cx);
            assert!(view.core.block(picture).is_none() && view.core.undo() && view.core.block(picture).is_some());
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
