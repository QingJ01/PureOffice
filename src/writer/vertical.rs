//! 竖排 (文字方向 tbRl) for text boxes and table cells: characters run top
//! to bottom, columns right to left, a paragraph starts a new column. The
//! canvas and the PDF share `place`.

use super::WriterView;
use crate::theme::Theme;
use gpui::{prelude::FluentBuilder, *};
use unicode_segmentation::UnicodeSegmentation;

/// Rows a cell column holds before it wraps.
pub const CELL_ROWS: usize = 12;

/// Each character's top-left in a `w`-wide box (px), `step` px per
/// character and column, at most `rows` per column.
pub fn place(text: &str, w: f32, step: f32, rows: usize) -> Vec<(String, f32, f32)> {
    let rows = rows.max(1);
    let (mut out, mut col, mut row) = (vec![], 0usize, 0usize);
    for para in text.split('\n') {
        for g in para.graphemes(true) {
            if row == rows { col += 1; row = 0; }
            out.push((g.to_string(), w - (col as f32 + 1.) * step, row as f32 * step));
            row += 1;
        }
        col += 1;
        row = 0;
    }
    out
}

/// Height a vertical cell asks for: its longest paragraph, up to `CELL_ROWS`.
pub fn cell_height(cell: &crate::model::TableCell, step: f32) -> f32 {
    let n = cell.blocks.iter().map(|b| b.text.text.graphemes(true).count()).max().unwrap_or(1).clamp(1, CELL_ROWS);
    n as f32 * step + 8.
}

pub fn cell_text(cell: &crate::model::TableCell) -> String {
    cell.blocks.iter().map(|b| b.text.text.as_str()).collect::<Vec<_>>().join("\n")
}

/// The canvas element: one absolutely placed character per grapheme.
pub fn element(text: &str, w: f32, h: f32, size: f32, color: Option<Hsla>, bold: bool, zoom: f32) -> AnyElement {
    let step = size * 1.2;
    let rows = ((h - 4.) / step).floor().max(1.) as usize;
    let mut el = div().relative().w(px(w * zoom)).h(px(h * zoom)).text_size(px(size * zoom)).line_height(px(step * zoom)).text_color(color.unwrap_or_else(Theme::text)).when(bold, |d| d.font_weight(FontWeight::BOLD));
    for (g, x, y) in place(text, w - 2., step, rows) {
        el = el.child(div().absolute().left(px(x * zoom)).top(px((y + 2.) * zoom)).w(px(step * zoom)).flex().justify_center().child(g));
    }
    el.into_any_element()
}

impl WriterView {
    /// 竖排文字 for the selected cells (or the caret's cell).
    pub fn toggle_cell_vertical(&mut self, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Formatting, cx) { return; }
        if self.core.cell_sel.is_none() && let Some((table, r, c)) = self.core.cell_of(self.core.sel.head.block) {
            self.core.select_cells(crate::editor::table_ops::CellSel { table, anchor: (r, c), head: (r, c), kind: crate::editor::table_ops::CellSelKind::Range });
        }
        let on = !self.cell_vertical();
        if self.core.table_set_vertical(on) { self.changed(cx); }
    }

    pub fn cell_vertical(&self) -> bool {
        let at = self.core.cell_sel.map(|s| (s.table, s.anchor.0, s.anchor.1)).or_else(|| self.core.cell_of(self.core.sel.head.block));
        at.and_then(|(t, r, c)| self.core.table(t).and_then(|t| t.rows.get(r)?.get(c).map(|c| c.vertical))).unwrap_or(false)
    }

    /// 形状格式 › 竖排文字.
    pub fn toggle_shape_vertical(&mut self, cx: &mut Context<Self>) {
        self.edit_shape(|t| t.vertical = !t.vertical, cx);
    }

    pub fn shape_vertical(&self) -> bool {
        self.selected_shape().and_then(|id| self.core.textbox(id)).is_some_and(|t| t.vertical)
    }
}

#[cfg(test)]
mod tests {
    use super::{WriterView, place};
    use crate::model::{Block, BlockKind, Document, RichText, TextBox};
    use gpui::{Context, TestAppContext, Window};

    #[test]
    fn characters_run_down_then_right_to_left() {
        let p = place("竖排文\n字", 100., 10., 2);
        let at: Vec<_> = p.iter().map(|(g, x, y)| (g.as_str(), *x, *y)).collect();
        assert_eq!(at, vec![("竖", 90., 0.), ("排", 90., 10.), ("文", 80., 0.), ("字", 70., 0.)]);
    }

    #[gpui::test]
    fn vertical_cells_and_text_boxes_reach_layout_and_pdf(cx: &mut TestAppContext) {
        let table = pureoffice_core::legacy::table_block(vec![vec!["竖排单元格文字".into(), "横".into()]]);
        let tb = Block::new(BlockKind::TextBox(TextBox { w: Some(80.), h: Some(160.), ..Default::default() }), RichText::plain("竖排框"));
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![table, Block::text("间"), tb], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let (table, tb) = (v.core.doc.blocks[0].id, v.core.doc.blocks[2].id);
        let BlockKind::Table(t) = &v.core.doc.blocks[0].kind else { unreachable!() };
        let cell = t.rows[0][0].blocks[0].id;
        v.repaginate(window);
        let flat = v.pages.table_rows[&table][0];
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(cell, 0));
        v.toggle_cell_vertical(cx);
        assert!(v.cell_vertical());
        v.repaginate(window);
        assert!(v.pages.table_rows[&table][0] > flat * 2., "a vertical cell is as tall as its characters");
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(tb, 0));
        assert_eq!(v.selected_shape(), Some(tb));
        v.toggle_shape_vertical(cx);
        assert!(v.shape_vertical());
        // The PDF draws one character per item for both.
        let pdf = super::super::pdf::build(&v.core.doc, v.page_setup(), &v.pages, &[]).unwrap();
        let singles: String = pdf.pages[0].items.iter().filter_map(|i| match i { pureoffice_core::pdf::Item::Text { spans, .. } if spans.len() == 1 && spans[0].text.chars().count() == 1 => Some(spans[0].text.clone()), _ => None }).collect();
        assert!(singles.contains("竖排单元格文字") && singles.contains("竖排框"), "{singles}");
        let ids: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        assert!(ids.contains(&"rb-tbl-vertical") && ids.contains(&"rb-shape-vertical"));
    }
}
