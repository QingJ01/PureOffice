//! 表格设计 (contextual tab): the built-in 表格样式 gallery and the 标题行 /
//! 首列 / 带状行 / 带状列 / 汇总行 switches, through `Core::set_table_look`.

use super::WriterView;
use crate::model::{BlockId, TableLook};
use gpui::*;
use pureoffice_core::table_style::TABLE_STYLES;

/// One 表格样式选项 switch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LookPart { HeaderRow, FirstCol, BandedRows, BandedCols, TotalRow }

impl WriterView {
    /// The table the caret or the cell selection is in.
    pub fn design_table(&self) -> Option<BlockId> {
        self.core.cell_sel.map(|s| s.table).or_else(|| self.core.cell_of(self.core.sel.head.block).map(|(t, ..)| t))
    }

    pub fn design_look(&self) -> Option<TableLook> {
        self.design_table().and_then(|t| self.core.block(t)).and_then(|b| b.ext().table)
    }

    fn set_look(&mut self, f: impl FnOnce(&mut Option<TableLook>, &mut usize, &mut bool), cx: &mut Context<Self>) {
        let Some(table) = self.design_table() else { return };
        if self.core.set_table_look(table, f) { self.changed(cx); } else { self.show_track_error(cx); }
    }

    /// 一键套用: the style with its current parts; a first styling turns on
    /// 标题行 and 带状行 the way new tables come.
    pub fn apply_table_style(&mut self, id: Option<&'static str>, cx: &mut Context<Self>) {
        self.set_look(|l, rows, _| match id {
            None => *l = None,
            Some(id) => {
                if l.is_none() { *l = Some(TableLook { banded_rows: true, ..Default::default() }); if *rows == 0 { *rows = 1; } }
                if let Some(l) = l { l.style = id.into(); }
            }
        }, cx);
    }

    pub fn toggle_look_part(&mut self, part: LookPart, cx: &mut Context<Self>) {
        self.set_look(|l, rows, col| match part {
            LookPart::HeaderRow => *rows = if *rows > 0 { 0 } else { 1 },
            LookPart::FirstCol => *col = !*col,
            _ => if let Some(l) = l { match part { LookPart::BandedRows => l.banded_rows ^= true, LookPart::BandedCols => l.banded_cols ^= true, _ => l.last_row ^= true } },
        }, cx);
    }

    pub fn look_part_on(&self, part: LookPart) -> bool {
        let t = self.design_table().and_then(|t| self.core.table(t));
        let look = self.design_look();
        match part {
            LookPart::HeaderRow => t.is_some_and(|t| t.header_rows > 0),
            LookPart::FirstCol => t.is_some_and(|t| t.header_col),
            LookPart::BandedRows => look.is_some_and(|l| l.banded_rows),
            LookPart::BandedCols => look.is_some_and(|l| l.banded_cols),
            LookPart::TotalRow => look.is_some_and(|l| l.last_row),
        }
    }
}

/// The gallery: every built-in style, then 清除.
pub fn style_items() -> crate::ribbon::Items<WriterView> {
    let mut out: Vec<crate::ribbon::Item<WriterView>> = TABLE_STYLES.iter().map(|d| { let id = d.id; crate::ribbon::Item::new(d.zh, d.en, Some("table"), move |v: &mut WriterView, _, cx| v.apply_table_style(Some(id), cx)) }).collect();
    out.push(crate::ribbon::Item::new("清除表格样式", "Clear table style", Some("dismiss"), |v: &mut WriterView, _, cx| v.apply_table_style(None, cx)));
    crate::ribbon::fixed(out)
}

#[cfg(test)]
mod tests {
    use super::{LookPart, WriterView};
    use crate::model::{Block, BlockKind, Document, RichText};
    use gpui::{Context, TestAppContext, Window};

    #[gpui::test]
    fn table_design_applies_styles_and_parts_to_canvas_and_pdf(cx: &mut TestAppContext) {
        let table = pureoffice_core::legacy::table_block(vec![vec!["甲".into(), "乙".into()], vec!["1".into(), "2".into()], vec!["3".into(), "4".into()]]);
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![table, Block::new(BlockKind::Text, RichText::plain("后"))], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let table = v.core.doc.blocks[0].id;
        let BlockKind::Table(t) = &v.core.doc.blocks[0].kind else { unreachable!() };
        let cell = t.rows[1][0].blocks[0].id;
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(cell, 0));
        assert_eq!(v.design_table(), Some(table));
        // The tab only shows inside a table.
        let tabs = super::super::ribbon::ribbon();
        assert!(tabs.commands().iter().any(|c| c.id == "rb-tbl-style"));
        v.apply_table_style(Some("GridTable4-Accent1"), cx);
        let look = v.design_look().unwrap();
        assert_eq!((look.style.as_str(), look.banded_rows, v.look_part_on(LookPart::HeaderRow)), ("GridTable4-Accent1", true, true));
        v.toggle_look_part(LookPart::TotalRow, cx);
        v.toggle_look_part(LookPart::FirstCol, cx);
        assert!(v.look_part_on(LookPart::TotalRow) && v.look_part_on(LookPart::FirstCol));
        // PDF: the header fill and the banded first body row.
        v.repaginate(window);
        let pdf = super::super::pdf::build(&v.core.doc, v.page_setup(), &v.pages, &[]).unwrap();
        let fills: Vec<_> = pdf.pages[0].items.iter().filter_map(|i| match i { pureoffice_core::pdf::Item::Rect { fill: Some(f), .. } => Some(*f), _ => None }).collect();
        assert!(fills.contains(&pureoffice_core::palette::hex(0x4472C4)) && fills.contains(&pureoffice_core::palette::hex(0xD9E2F3)), "{fills:?}");
        // One undo step per click; clearing drops the extension.
        v.core.undo();
        assert!(!v.look_part_on(LookPart::FirstCol));
        v.apply_table_style(None, cx);
        assert!(v.core.doc.blocks[0].ext.is_none());
    }
}
