//! 引用 › 索引: 标记索引项 (XE) and 插入索引 (INDEX). The index block lists
//! the entries with the pages the layout put them on, in its columns.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use super::layout;
use crate::model::{BlockId, BlockKind};
use crate::settings::tr;
use gpui::*;
use pureoffice_core::index::{self, IndexLine};

/// Every entry with the page its marked text starts on (inside a block laid
/// out whole, that block's page).
pub fn index_lines(pages: &layout::Pages) -> Vec<IndexLine> {
    let mut lines = vec![];
    for (top, b) in pages.with_entries() {
        // Each part of a block with its page and the offset its lines start at, or what it has of a table.
        type Part = (usize, usize, Option<layout::TablePart>);
        let mut parts: std::collections::HashMap<BlockId, Vec<Part>> = Default::default();
        for page_ix in pages.with_top(top, b.id) {
            for band in &pages.pages[page_ix].bands { for placed in band.placements.iter().filter(|p| !p.again) { parts.entry(placed.id).or_default().push((page_ix + 1, placed.lines.first().map_or(0, |l| l.start), placed.part)); } }
        }
        // What each block is in, and in which cell of it.
        type Parent<'a> = std::collections::HashMap<BlockId, (BlockId, Option<(&'a crate::model::Table, usize, usize)>)>;
        let mut parent: Parent = Default::default();
        fn walk<'a>(b: &'a crate::model::Block, parent: &mut Parent<'a>) {
            for c in &b.children { parent.insert(c.id, (b.id, None)); walk(c, parent); }
            let BlockKind::Table(t) = &b.kind else { return };
            for (r, row) in t.rows.iter().enumerate() { for (c, cell) in row.iter().enumerate() { for inner in &cell.blocks { parent.insert(inner.id, (b.id, Some((t, r, c)))); walk(inner, parent); } } }
        }
        walk(b, &mut parent);
        let page_of = |mut id: BlockId, at: usize| {
            // How far down the table around it is, whose rows can be on several pages.
            let (mut y, mut line) = (0., at);
            loop {
                if let Some(own) = parts.get(&id) { return own.iter().rev().find(|p| p.2.map_or(p.1 <= line, |t| t.at(y).is_some())).unwrap_or(&own[0]).0; }
                let Some(&(outer, cell)) = parent.get(&id) else { return 0 };
                if let Some((t, r, c)) = cell { y += super::render::table_row_top(t, r, pages.table_rows.get(&outer)) + pages.in_cell(outer, t, (r, c), id, line); }
                (id, line) = (outer, 0);
            }
        };
        let mut entries = vec![];
        index::entries_in(b, &mut entries);
        lines.extend(entries.into_iter().map(|(e, id, at)| (e, page_of(id, at))));
    }
    index::build(lines)
}

/// The lines in reading order per column: column-major, `per` lines each.
pub fn columns_of(lines: &[IndexLine], xml: &str) -> Vec<Vec<IndexLine>> {
    let cols = index::columns(xml) as usize;
    let per = lines.len().max(1).div_ceil(cols);
    lines.chunks(per).map(|c| c.to_vec()).collect()
}

impl WriterView {
    /// 标记索引项…: the selected text as the main entry.
    pub fn open_mark_index_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (s, e) = self.core.ordered();
        let picked = if s.block == e.block && e.offset > s.offset { self.core.text_of(s.block).and_then(|t| t.text.get(s.offset..e.offset)).unwrap_or("").to_string() } else { String::new() };
        let spec = FormSpec::new("dlg-index-mark", "标记索引项", "Mark index entry", vec![
            Row::field("main", "主索引项", "Main entry", picked.trim().to_string()),
            Row::field("sub", "次索引项", "Subentry", String::new()),
            Row::note("「标记」只标记选中的文字；「全部标记」标记文档中每一处相同的文字。", "Mark marks the selection; Mark All marks every occurrence of the same text."),
        ]).button("mark", "标记", "Mark").button("all", "全部标记", "Mark All").validate(|v| if v.text("main").trim().is_empty() { Err(tr("请输入主索引项", "Enter a main entry")) } else { Ok(()) });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_mark_index_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let (main, sub) = (v.text("main").trim().to_string(), v.text("sub").trim().to_string());
        let entry = if sub.is_empty() { main.clone() } else { format!("{main}:{sub}") };
        let n = if v.action == Some("all") {
            let (s, e) = self.core.ordered();
            let text = if s.block == e.block && e.offset > s.offset { self.core.text_of(s.block).and_then(|t| t.text.get(s.offset..e.offset)).unwrap_or("").to_string() } else { main.clone() };
            self.core.mark_all_index(&text, &entry)
        } else { usize::from(self.core.mark_index_entry(&entry)) };
        if n > 0 { self.changed(cx); self.toast(&crate::localized_format!("已标记 {} 处索引项", "Marked {} index entries", n)); } else if !self.show_track_error(cx) { self.toast(tr("没有可标记的文字", "Nothing to mark")); }
        cx.notify();
    }

    /// 插入索引…: how many columns.
    pub fn open_insert_index_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let spec = FormSpec::new("dlg-index", "插入索引", "Insert index", vec![
            Row::choice("cols", "栏数", "Columns", &[("1", "1"), ("2", "2"), ("3", "3"), ("4", "4")], 1),
            Row::note("索引按拼音（英文按字母）排序，页码随排版自动更新。", "Entries sort by pinyin (Latin alphabetically); page numbers follow the layout."),
        ]);
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_insert_index_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        if self.core.insert_index(v.choice("cols") as u8 + 1) { self.changed(cx); } else { self.show_track_error(cx); cx.notify(); }
    }

    /// The index block on the canvas.
    pub(super) fn index_el(&self, xml: &str, w: f32, zoom: f32) -> AnyElement {
        let mut row = div().w(px(w * zoom)).flex().gap(px(16. * zoom)).py(px(4. * zoom));
        if self.index.is_empty() {
            return row.child(div().h(px(layout::INDEX_LINE * zoom)).text_size(px(11. * zoom)).text_color(crate::theme::Theme::text_caption()).child(tr("未找到索引项。", "No index entries found."))).into_any_element();
        }
        for col in columns_of(&self.index, xml) {
            let mut c = div().flex_1().min_w_0().flex().flex_col();
            for l in col {
                c = c.child(div().h(px(layout::INDEX_LINE * zoom)).pl(px((l.level as f32 - 1.) * 16. * zoom)).flex().items_center().overflow_hidden().whitespace_nowrap().text_size(px(12. * zoom)).text_color(crate::theme::Theme::text()).child(index::line_text(&l)));
            }
            row = row.child(c);
        }
        row.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::WriterView;
    use crate::model::{Block, Document};
    use gpui::{Context, TestAppContext, Window};

    #[gpui::test]
    fn index_entries_mark_insert_and_list_pages(cx: &mut TestAppContext) {
        let doc = Document { blocks: vec![Block::text("北京是首都。"), Block::text("上海是城市。北京也是城市。")], ..Default::default() };
        let v = cx.add_window(|window, cx| WriterView::build(doc, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    /// Marks in a paragraph (a list item, a quote) running over pages, and in tables.
    #[test]
    fn index_pages_are_where_the_marked_text_is() {
        use crate::model::{BlockKind, RichText};
        let mark = |b: &mut Block, r: std::ops::Range<usize>, e: &str| b.text.update_marks(r, |m| m.ext_mut(|x| x.index = Some(e.into())));
        let mut long = Block::text(&"字".repeat(6000));
        let end = long.text.len();
        mark(&mut long, 0..3, "甲");
        mark(&mut long, end - 3..end, "甲");
        mark(&mut long, end - 9..end - 6, "乙");
        let cell = |e: &str| {
            let mut t = pureoffice_core::legacy::table_block(vec![vec!["表".into()]]);
            if let BlockKind::Table(tb) = &mut t.kind { mark(&mut tb.rows[0][0].blocks[0], 0..3, e); }
            t
        };
        let mut quote = Block::new(BlockKind::Quote, RichText::default());
        quote.children = vec![long.clone(), cell("丁")];
        fn fresh(b: &mut Block) { b.id = crate::model::BlockId::new(); b.children.iter_mut().for_each(fresh); }
        fresh(&mut quote);
        let doc = Document { blocks: vec![long, cell("丙"), Block::new(BlockKind::PageBreak, RichText::default()), quote], ..Default::default() };
        let pages = super::layout::paginate(&doc, &crate::page::PageSetup::default(), &mut |b, s, w| super::layout::para_lines(&b.text.text, s, w));
        let of = |id| pages.pages.iter().enumerate().filter(|(_, p)| p.bands.iter().flat_map(|b| &b.placements).any(|p| p.id == id)).map(|(i, _)| i + 1).collect::<Vec<_>>();
        let (first, second) = (of(doc.blocks[0].id), of(doc.blocks[3].children[0].id));
        assert!(first.len() > 1 && second.len() > 1, "{first:?} {second:?}");
        let (a, b) = (*first.last().unwrap(), *second.last().unwrap());
        let lines = super::index_lines(&pages);
        let page = |e: &str| lines.iter().find(|l| l.text == e).unwrap().pages.clone();
        assert_eq!(page("甲"), [first[0], a, second[0], b]);
        assert_eq!(page("乙"), [a, b]);
        assert_eq!((page("丙"), page("丁")), (of(doc.blocks[1].id), of(doc.blocks[3].children[1].id)));

        // In a table over several pages: the page of the row, or of the line in a long cell.
        let mut table = pureoffice_core::legacy::table_block((0..90).map(|r| vec![format!("{r}")]).collect());
        let BlockKind::Table(t) = &mut table.kind else { unreachable!() };
        t.header_rows = 1;
        mark(&mut t.rows[0][0].blocks[0], 0..1, "头");
        mark(&mut t.rows[80][0].blocks[0], 0..1, "行");
        t.rows[85][0].blocks = (0..80).map(|i| Block::text(&format!("{i}"))).collect();
        mark(&mut t.rows[85][0].blocks[70], 0..1, "段");
        let doc = Document { blocks: vec![table], ..Default::default() };
        let pages = super::layout::paginate(&doc, &crate::page::PageSetup::default(), &mut |b, s, w| super::layout::para_lines(&b.text.text, s, w));
        let lines = super::index_lines(&pages);
        let page = |e: &str| lines.iter().find(|l| l.text == e).unwrap().pages.clone();
        assert!(page("头") == [1] && page("行")[0] > 1 && page("段")[0] > page("行")[0] && page("段")[0] <= pages.len(), "{lines:?}");
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let (a, b) = (v.core.doc.blocks[0].id, v.core.doc.blocks[1].id);
        v.core.sel = crate::editor::core::Selection { anchor: crate::editor::core::Pos::new(a, 0), head: crate::editor::core::Pos::new(a, "北京".len()) };
        v.open_mark_index_dialog(window, cx);
        let mut vals = v.dialogs.read(cx).form_values(cx).unwrap();
        assert_eq!(vals.text("main"), "北京");
        // 全部标记 marks both 北京.
        vals.action = Some("all");
        v.apply_form(&vals, window, cx);
        assert_eq!(pureoffice_core::index::entries(&v.core.doc).len(), 2);
        v.core.sel = crate::editor::core::Selection { anchor: crate::editor::core::Pos::new(b, 0), head: crate::editor::core::Pos::new(b, "上海".len()) };
        v.core.mark_index_entry("城市:上海");
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(b, 0));
        v.open_insert_index_dialog(window, cx);
        let vals = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_form(&vals, window, cx);
        v.repaginate(window);
        let lines: Vec<_> = v.index.iter().map(pureoffice_core::index::line_text).collect();
        assert_eq!(lines, ["北京, 1", "城市", "上海, 1"]);
        // The layout gives the block room for its rows; the PDF prints them.
        let idx = v.core.doc.blocks.iter().find(|b| pureoffice_core::index::is_index(b)).unwrap().id;
        let placed = v.pages.pages[0].bands.iter().flat_map(|b| b.placements.iter()).find(|p| p.id == idx).unwrap();
        assert!(placed.h >= 8. + 2. * super::layout::INDEX_LINE, "{}", placed.h);
        let _ = v.index_el("<index columns=\"2\"/>", 400., 1.);
        let pdf = super::super::pdf::to_pdf_doc_with_warnings(v, window).unwrap().0;
        let text: String = pdf.pages[0].items.iter().filter_map(|i| match i { pureoffice_core::pdf::Item::Text { spans, .. } => Some(spans.iter().map(|s| s.text.as_str()).collect::<String>()), _ => None }).collect();
        assert!(text.contains("北京, 1") && text.contains("上海, 1"), "{text}");
        let ribbon: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        assert!(ribbon.contains(&"rb-index-mark") && ribbon.contains(&"rb-index-insert"));
    }
}
