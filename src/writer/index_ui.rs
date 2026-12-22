//! 引用 › 索引: 标记索引项 (XE) and 插入索引 (INDEX). The index block lists
//! the entries with the pages the layout put them on, in its columns.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use super::layout;
use crate::model::{BlockId, BlockKind, Document};
use crate::settings::tr;
use gpui::*;
use pureoffice_core::index::{self, IndexLine};

/// Every entry with the page its block (or the top-level block holding it)
/// starts on.
pub fn index_lines(doc: &Document, pages: &layout::Pages) -> Vec<IndexLine> {
    let entries = index::entries(doc);
    if entries.is_empty() { return vec![]; }
    let mut first: std::collections::HashMap<BlockId, usize> = Default::default();
    for (page_ix, page) in pages.pages.iter().enumerate() {
        for band in &page.bands { for placed in &band.placements { first.entry(placed.id).or_insert(page_ix + 1); } }
    }
    let mut top: std::collections::HashMap<BlockId, BlockId> = Default::default();
    fn walk(b: &crate::model::Block, t: BlockId, top: &mut std::collections::HashMap<BlockId, BlockId>) {
        top.insert(b.id, t);
        b.children.iter().for_each(|c| walk(c, t, top));
        if let BlockKind::Table(tb) = &b.kind { tb.rows.iter().flatten().flat_map(|c| c.blocks.iter()).for_each(|c| walk(c, t, top)); }
    }
    for b in &doc.blocks { walk(b, b.id, &mut top); }
    let page_of = |id: BlockId| first.get(&id).or_else(|| top.get(&id).and_then(|t| first.get(t))).copied().unwrap_or(0);
    index::build(entries.into_iter().map(|(e, id)| (e, page_of(id))))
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
