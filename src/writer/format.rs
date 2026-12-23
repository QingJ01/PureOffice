//! 开始 › 字体 / 段落 / 样式 commands beyond the dialogs: the font name and
//! size boxes, the font color, highlight and shading menus, 更改大小写, the
//! style gallery, quick 行距 and 插入 › 符号.

use super::WriterView;
use crate::model::{BlockKind, ColorName, Marks};
use crate::settings::tr;
use gpui::*;
use pureoffice_core::editor::case::CaseChange;

/// What the split buttons' faces apply again: the last pick.
#[derive(Clone)]
pub struct FormatState {
    pub font_color: u32,
    pub highlight: &'static str,
    pub shading: &'static str,
}

impl Default for FormatState {
    fn default() -> Self {
        FormatState { font_color: 0xFF0000, highlight: "yellow", shading: "light-gray" }
    }
}

/// 中文字号 and their points (WPS / Word order).
pub const CN_SIZES: [(&str, f32); 16] = [
    ("初号", 42.), ("小初", 36.), ("一号", 26.), ("小一", 24.), ("二号", 22.), ("小二", 18.), ("三号", 16.), ("小三", 15.),
    ("四号", 14.), ("小四", 12.), ("五号", 10.5), ("小五", 9.), ("六号", 7.5), ("小六", 6.5), ("七号", 5.5), ("八号", 5.),
];

/// A palette color drawn over the white page, as the swatch shows it.
pub fn on_white(c: crate::palette::Rgba) -> u32 {
    let ch = |v: u8| ((v as f32) * c.a + 255. * (1. - c.a)).round() as u32;
    (ch(c.r) << 16) | (ch(c.g) << 8) | ch(c.b)
}

fn fmt_pt(pt: f32) -> String {
    let s = format!("{pt:.1}");
    s.trim_end_matches(".0").to_string()
}

impl WriterView {
    /// A run-format edit: the selected runs, or with a bare caret the text
    /// typed next (like ⌘B).
    pub fn style_runs(&mut self, f: impl Fn(&mut Marks), cx: &mut Context<Self>) {
        if self.core.sel.is_collapsed() {
            let h = self.core.sel.head;
            let mut m = self.core.pending_marks.clone().unwrap_or_else(|| self.core.text_of(h.block).map(|t| t.marks_at(h.offset)).unwrap_or_default());
            f(&mut m);
            self.core.pending_marks = Some(m);
            cx.notify();
            return;
        }
        self.core.apply_marks(f);
        self.core.dirty = false;
        self.changed(cx);
    }

    pub fn set_font_name(&mut self, name: &'static str, cx: &mut Context<Self>) {
        self.style_runs(move |m| m.font = Some(name.into()), cx);
    }

    pub fn set_font_size(&mut self, pt: f32, cx: &mut Context<Self>) {
        let pt = pt.clamp(1., 400.);
        self.style_runs(move |m| m.size = Some(pt), cx);
    }

    /// 字体颜色: `None` is 自动 (the theme's text color).
    pub fn set_font_color(&mut self, color: Option<u32>, cx: &mut Context<Self>) {
        if let Some(c) = color {
            self.fmt.font_color = c;
        }
        self.style_runs(move |m| {
            m.color_hex = color;
            m.text_color = None;
        }, cx);
    }

    /// 突出显示 with one of the palette's highlight names; `None` removes it.
    pub fn set_highlight(&mut self, name: Option<&'static str>, cx: &mut Context<Self>) {
        if let Some(n) = name {
            self.fmt.highlight = n;
        }
        self.style_runs(move |m| m.bg_color = name.map(|n| ColorName(n.into())), cx);
    }

    /// The paragraphs a paragraph command acts on: the selected ones, or
    /// the caret's.
    pub(crate) fn para_targets(&self) -> Vec<crate::model::BlockId> {
        let ids = self.core.selected_blocks();
        if ids.is_empty() { vec![self.core.sel.head.block] } else { ids }
    }

    /// 段落 dialog seed: each value the target paragraphs share (mixed
    /// values stay blank, as in Word).
    pub(crate) fn paragraph_values(&self) -> crate::writer::dialogs::ParaResult {
        use crate::model::AbsoluteLineSpacing as A;
        use crate::writer::dialogs::{LineRule, ParaResult};
        let blocks: Vec<&crate::model::Block> = self.para_targets().iter().filter_map(|id| self.core.block(*id)).collect();
        let same = |f: &dyn Fn(&crate::model::Block) -> f32| -> Option<f32> {
            let first = f(blocks.first()?);
            blocks.iter().all(|b| (f(b) - first).abs() < 1e-3).then_some(first)
        };
        let ch = 14.;
        let first = blocks.first().map(|b| (b.align, b.para.absolute_line_spacing));
        let align = first.filter(|(a, _)| blocks.iter().all(|b| b.align == *a)).map(|(a, _)| match a {
            crate::model::Align::Center => "center",
            crate::model::Align::Right => "right",
            crate::model::Align::Justify => "justify",
            crate::model::Align::Left => "left",
        });
        let (line_rule, line_spacing) = match first.map(|(_, s)| s) {
            Some(abs) if blocks.iter().all(|b| b.para.absolute_line_spacing == abs) => match abs {
                Some(A::AtLeast(t)) => (Some(LineRule::AtLeast), Some(t as f32 / 20.)),
                Some(A::Exact(t)) => (Some(LineRule::Exact), Some(t as f32 / 20.)),
                None => (Some(LineRule::Multiple), same(&|b| b.para.line_spacing).filter(|v| *v > 0.)),
            },
            _ => (None, None),
        };
        ParaResult {
            align,
            indent_left_chars: same(&|b| b.para.indent_left / ch),
            indent_right_chars: same(&|b| b.para.indent_right / ch),
            first_line_chars: same(&|b| b.para.indent_first / ch),
            space_before_pt: same(&|b| crate::page::px_to_pt(b.para.space_before)),
            space_after_pt: same(&|b| crate::page::px_to_pt(b.para.space_after)),
            line_spacing,
            line_rule,
        }
    }

    /// 底纹: the paragraphs' background (`w:pPr/w:shd`, DocxXML
    /// `background-color`); `None` clears it.
    pub fn set_shading(&mut self, name: Option<&'static str>, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.para_targets().into_iter().filter(|id| self.core.block(*id).is_some_and(|b| b.kind.takes_bg())).collect();
        if ids.is_empty() {
            return;
        }
        if let Some(n) = name {
            self.fmt.shading = n;
        }
        self.core.update_paragraph_format(&ids, move |f| f.bg = name.map(|n| ColorName(n.into())));
        self.core.dirty = false;
        self.changed(cx);
    }

    /// 页面颜色 (页面布局 › 页面背景); `None` is 无颜色 (white paper).
    pub fn set_page_color(&mut self, color: Option<u32>, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        let mut setup = self.page_setup().clone();
        setup.page_color = color;
        if self.core.set_page_state(setup) { self.changed(cx); self.persist_library_page(cx); }
        else { self.show_track_error(cx); }
    }

    /// Quick 行距 (a multiple; clears 固定值 / 最小值).
    pub fn set_line_spacing(&mut self, multiple: f32, cx: &mut Context<Self>) {
        let ids = self.para_targets();
        self.core.update_paragraph_format(&ids, move |f| {
            f.para.line_spacing = multiple;
            f.para.absolute_line_spacing = None;
        });
        self.core.dirty = false;
        self.changed(cx);
    }

    /// The font box: the caret's run font, else the document default.
    pub fn font_value(&self) -> String {
        self.caret_marks().font.unwrap_or_else(|| tr("默认字体", "Default").into())
    }

    /// The size box: the run's size, else its paragraph style's, in points.
    pub fn size_value(&self) -> String {
        let pt = self.caret_marks().size.unwrap_or_else(|| {
            let kind = self.core.block(self.core.sel.head.block).map(|b| b.kind.clone()).unwrap_or(BlockKind::Text);
            crate::page::px_to_pt(super::layout::run_style(&kind, 0).size)
        });
        fmt_pt(pt)
    }

    /// 更改大小写 / 全角半角 over the selection.
    pub fn change_case(&mut self, mode: CaseChange, cx: &mut Context<Self>) {
        if self.core.sel.is_collapsed() {
            self.toast(tr("请先选择文字", "Select some text first"));
            cx.notify();
            return;
        }
        self.core.change_case(mode);
        self.core.dirty = false;
        self.changed(cx);
    }

    /// 样式 gallery entries beyond 正文 / 标题: 引用 toggles the quote
    /// container, 代码 turns the paragraphs into a code block.
    pub fn set_block_style(&mut self, kind: BlockKind, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Structure, cx) { return; }
        let ids = self.core.selected_blocks();
        if ids.is_empty() {
            return;
        }
        if matches!(kind, BlockKind::Quote) { self.core.toggle_turn_into(&ids, kind) } else { self.core.turn_into(&ids, kind) }
        self.core.dirty = false;
        self.changed(cx);
    }

    /// Open a Ribbon dropdown from its face (menus with no default action).
    pub fn open_ribbon_menu(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.ribbon.open_menu = Some(id);
        cx.notify();
    }

    /// 插入 › 符号.
    pub fn open_symbol_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs.update(cx, |d, cx| d.open_symbol_dialog(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::{CaseChange, WriterView};
    use crate::editor::core::{Pos, Selection};
    use crate::model::{Block, BlockKind, ColorName, Document};
    use gpui::{TestAppContext, WindowHandle};

    fn view(cx: &mut TestAppContext, blocks: Vec<Block>) -> WindowHandle<WriterView> {
        cx.add_window(|window, cx| WriterView::build(Document { blocks, ..Default::default() }, None, Default::default(), window, cx))
    }

    #[gpui::test]
    fn font_box_and_colors_style_the_selection_or_the_next_text(cx: &mut TestAppContext) {
        let b = Block::text("hello"); let id = b.id;
        let v = view(cx, vec![b]);
        v.update(cx, |v, _, cx| {
            v.core.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 5) };
            v.set_font_name("黑体", cx);
            v.set_font_size(16., cx);
            v.set_font_color(Some(0x00B050), cx);
            v.set_highlight(Some("light-green"), cx);
            let m = v.core.doc.blocks[0].text.marks_at(2);
            assert_eq!((m.font.as_deref(), m.size, m.color_hex), (Some("黑体"), Some(16.), Some(0x00B050)));
            assert_eq!(m.bg_color, Some(ColorName("light-green".into())));
            assert_eq!((v.font_value(), v.size_value()), ("黑体".to_string(), "16".to_string()));
            assert_eq!((v.fmt.font_color, v.fmt.highlight), (0x00B050, "light-green"));
            v.set_font_color(None, cx);
            v.set_highlight(None, cx);
            let m = v.core.doc.blocks[0].text.marks_at(2);
            assert_eq!((m.color_hex, m.text_color, m.bg_color), (None, None, None));
            assert!(v.core.undo());
            assert_eq!(v.core.doc.blocks[0].text.marks_at(2).bg_color, Some(ColorName("light-green".into())));
            // A caret only arms the next typed text.
            v.core.sel = Selection::caret(Pos::new(id, 5));
            let before = v.core.doc.clone();
            v.set_font_size(26., cx);
            assert_eq!(v.core.doc, before);
            v.insert_text("!", cx);
            assert_eq!(v.core.doc.blocks[0].text.marks_at(6).size, Some(26.));
            assert_eq!(v.core.doc.blocks[0].text.marks_at(6).font.as_deref(), Some("黑体"));
        }).unwrap();
    }

    #[gpui::test]
    fn default_size_box_follows_the_paragraph_style(cx: &mut TestAppContext) {
        let b = Block::text("body"); let id = b.id;
        let h = Block::new(BlockKind::Heading { level: 1, seq_auto: false }, crate::model::RichText::plain("head")); let hid = h.id;
        let v = view(cx, vec![b, h]);
        v.update(cx, |v, _, _| {
            v.core.sel = Selection::caret(Pos::new(id, 2));
            assert_eq!(v.size_value(), "10.5");
            v.core.sel = Selection::caret(Pos::new(hid, 2));
            assert_eq!(v.size_value(), "16.5");
        }).unwrap();
    }

    #[gpui::test]
    fn paragraph_dialog_seed_and_line_rules_apply(cx: &mut TestAppContext) {
        use crate::writer::dialogs::{DialogResult, LineRule, ParaResult};
        let a = Block::text("one"); let b = Block::text("two"); let (ia, ib) = (a.id, b.id);
        let v = view(cx, vec![a, b]);
        v.update(cx, |v, window, cx| {
            // A caret applies to its own paragraph.
            v.core.sel = Selection::caret(Pos::new(ia, 1));
            v.apply_dialog_result(&DialogResult::Paragraph(ParaResult { line_spacing: Some(24.), line_rule: Some(LineRule::Exact), indent_left_chars: Some(2.), ..Default::default() }), window, cx);
            let para = v.core.doc.blocks[0].para;
            assert_eq!((para.absolute_line_spacing, para.line_spacing, para.indent_left), (Some(crate::model::AbsoluteLineSpacing::Exact(480)), 0., 28.));
            assert!(v.core.doc.blocks[1].para.is_default());
            let seeded = v.paragraph_values();
            assert_eq!((seeded.line_rule, seeded.line_spacing, seeded.indent_left_chars, seeded.align), (Some(LineRule::Exact), Some(24.), Some(2.), Some("left")));
            // Mixed paragraphs leave the differing fields blank.
            v.core.sel = Selection { anchor: Pos::new(ia, 0), head: Pos::new(ib, 3) };
            let mixed = v.paragraph_values();
            assert_eq!((mixed.line_rule, mixed.line_spacing, mixed.indent_left_chars, mixed.space_before_pt), (None, None, None, Some(crate::page::px_to_pt(0.))));
            v.apply_dialog_result(&DialogResult::Paragraph(ParaResult { line_spacing: Some(12.), line_rule: Some(LineRule::AtLeast), ..Default::default() }), window, cx);
            assert!(v.core.doc.blocks.iter().all(|b| b.para.absolute_line_spacing == Some(crate::model::AbsoluteLineSpacing::AtLeast(240))));
            assert_eq!(v.core.doc.blocks[0].para.indent_left, 28.);
            v.apply_dialog_result(&DialogResult::Paragraph(ParaResult { line_spacing: Some(1.5), line_rule: Some(LineRule::Multiple), ..Default::default() }), window, cx);
            assert!(v.core.doc.blocks.iter().all(|b| b.para.absolute_line_spacing.is_none() && b.para.line_spacing == 1.5));
            v.core.sel = Selection::caret(Pos::new(ib, 3));
            v.apply_dialog_result(&DialogResult::InsertSymbol("※".into()), window, cx);
            assert_eq!(v.core.doc.blocks[1].text.text, "two※");
        }).unwrap();
    }

    #[gpui::test]
    fn page_color_is_undoable_and_reaches_pdf(cx: &mut TestAppContext) {
        let b = Block::text("page");
        let v = view(cx, vec![b]);
        v.update(cx, |v, _, cx| {
            v.set_page_color(Some(0xFFF2CC), cx);
            assert_eq!(v.page_setup().page_color, Some(0xFFF2CC));
            let pages = super::super::layout::paginate(&v.core.doc, v.page_setup(), &mut |b, s, w| super::super::layout::para_lines(&b.text.text, s, w));
            let pdf = super::super::pdf::build(&v.core.doc, v.page_setup(), &pages, &[]).unwrap();
            assert!(matches!(pdf.pages[0].items.first(), Some(pureoffice_core::pdf::Item::Rect { fill: Some(c), x, y, .. }) if *x == 0. && *y == 0. && (c.r, c.g, c.b) == (0xFF, 0xF2, 0xCC)));
            assert!(v.core.undo());
            assert_eq!(v.page_setup().page_color, None);
        }).unwrap();
    }

    #[gpui::test]
    fn shading_line_spacing_case_and_styles(cx: &mut TestAppContext) {
        let a = Block::text("abc def"); let b = Block::text("second"); let (ia, ib) = (a.id, b.id);
        let v = view(cx, vec![a, b]);
        v.update(cx, |v, _, cx| {
            v.core.sel = Selection::caret(Pos::new(ia, 1));
            v.set_shading(Some("light-blue"), cx);
            v.set_line_spacing(2., cx);
            assert_eq!(v.core.doc.blocks[0].bg, Some(ColorName("light-blue".into())));
            assert_eq!(v.core.doc.blocks[0].para.line_spacing, 2.);
            assert!(v.core.doc.blocks[1].bg.is_none());
            v.core.sel = Selection { anchor: Pos::new(ia, 0), head: Pos::new(ib, 3) };
            v.change_case(CaseChange::Title, cx);
            assert_eq!((v.core.doc.blocks[0].text.text.as_str(), v.core.doc.blocks[1].text.text.as_str()), ("Abc Def", "Second"));
            v.set_block_style(BlockKind::Heading { level: 5, seq_auto: false }, cx);
            assert!(v.core.doc.blocks.iter().all(|b| b.kind == BlockKind::Heading { level: 5, seq_auto: false }));
            v.set_block_style(BlockKind::Quote, cx);
            assert!(matches!(v.core.doc.blocks[0].kind, BlockKind::Quote));
            assert!(v.core.undo());
            assert!(v.core.undo());
            assert!(v.core.undo());
            assert_eq!(v.core.doc.blocks[0].text.text, "abc def");
        }).unwrap();
    }
}
