//! 插入 › 形状 and the 形状格式 contextual tab: preset shapes (`TextBox`
//! blocks with a gallery `BoxShape`), floating or inline, with fill,
//! outline, size and position; the body is edited like a text box.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use crate::model::{BlockId, BoxShape, ColorName, ImageWrap, TextBox};
use gpui::*;

/// px ↔ 厘米 for the 大小和位置 fields.
pub(super) fn cm(px: f32) -> String { let v = (px / 96. * 2.54 * 100.).round() / 100.; if v.fract() == 0. { format!("{v:.0}") } else { format!("{v}") } }
pub(super) fn px_of_cm(cm: f32) -> f32 { cm / 2.54 * 96. }

/// 环绕 choices in the order the dialog and menu show them.
pub const WRAPS: [(Option<ImageWrap>, &str, &str); 5] = [(None, "嵌入型", "In line"), (Some(ImageWrap::Square), "四周型", "Square"), (Some(ImageWrap::TopBottom), "上下型", "Top and bottom"), (Some(ImageWrap::InFront), "浮于文字上方", "In front of text"), (Some(ImageWrap::Behind), "衬于文字下方", "Behind text")];

impl WriterView {
    /// The selected shape: a non-WordArt TextBox under the caret.
    pub fn selected_shape(&self) -> Option<BlockId> {
        let id = self.core.sel.head.block;
        self.core.textbox(id).filter(|t| t.word_art.is_none()).map(|_| id)
    }

    /// 插入 › 形状 › preset: a floating shape (lines and arrows keep no
    /// fill) at the caret's paragraph.
    pub fn insert_shape(&mut self, shape: BoxShape, cx: &mut Context<Self>) {
        if self.reject_tracked_operation(crate::editor::core::TrackEditError::Object, cx) { return; }
        let (w, h) = match shape { BoxShape::Line => (200., 4.), BoxShape::Arrow => (160., 60.), BoxShape::Callout => (180., 90.), BoxShape::Rect | BoxShape::RoundRect | BoxShape::Hexagon => (160., 100.), _ => (120., 110.) };
        let t = TextBox { shape, w: Some(w), h: Some(h), fill: (shape != BoxShape::Line).then(|| ColorName("#4472C4".into())), stroke: Some(ColorName("#2F5597".into())), stroke_w: if shape == BoxShape::Line { 2. } else { 1. }, wrap: Some(ImageWrap::InFront), ..Default::default() };
        match self.core.insert_textbox(t) {
            Some(id) => { self.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(id, 0)); self.changed(cx); }
            None => { if !self.show_track_error(cx) { self.toast(crate::settings::tr("形状只能插入在正文段落处", "Shapes can be inserted only at a body paragraph")); } }
        }
    }

    pub(super) fn edit_shape(&mut self, f: impl FnOnce(&mut TextBox), cx: &mut Context<Self>) {
        let Some(id) = self.selected_shape() else { self.toast(crate::settings::tr("请先选择一个形状", "Select a shape first")); return };
        let Some(mut t) = self.core.textbox(id) else { return };
        f(&mut t);
        if self.core.set_textbox(id, t) { self.changed(cx); } else { self.show_track_error(cx); }
    }

    pub fn change_shape(&mut self, shape: BoxShape, cx: &mut Context<Self>) { self.edit_shape(|t| t.shape = shape, cx); }
    pub fn set_shape_fill(&mut self, color: Option<u32>, cx: &mut Context<Self>) { self.edit_shape(|t| t.fill = color.map(|c| ColorName(format!("#{c:06X}"))), cx); }
    pub fn set_shape_outline(&mut self, color: Option<u32>, cx: &mut Context<Self>) { self.edit_shape(|t| { t.stroke = color.map(|c| ColorName(format!("#{c:06X}"))); if color.is_none() { t.stroke_w = 0.; } else if t.stroke_w == 0. { t.stroke_w = 1.; } }, cx); }
    pub fn set_shape_weight(&mut self, w: f32, cx: &mut Context<Self>) { self.edit_shape(|t| t.stroke_w = w, cx); }
    pub fn set_shape_wrap(&mut self, wrap: Option<ImageWrap>, cx: &mut Context<Self>) { self.edit_shape(|t| t.wrap = wrap, cx); }

    /// 形状格式 › 大小和位置…
    pub fn open_shape_format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected_shape() else { self.toast(crate::settings::tr("请先选择一个形状", "Select a shape first")); return };
        let Some(t) = self.core.textbox(id) else { return };
        let shapes: Vec<(&str, &str)> = BoxShape::GALLERY.iter().map(|(_, zh, en)| (*zh, *en)).collect();
        let wraps: Vec<(&str, &str)> = WRAPS.iter().map(|(_, zh, en)| (*zh, *en)).collect();
        let hex = |c: &Option<ColorName>| c.as_ref().map(|c| c.0.clone()).unwrap_or_default();
        let spec = FormSpec::new("dlg-shape", "设置形状格式", "Format shape", vec![
            Row::choice("shape", "形状", "Shape", &shapes, BoxShape::GALLERY.iter().position(|(s, ..)| *s == t.shape).unwrap_or(0)),
            Row::field("w", "宽度（厘米）", "Width (cm)", cm(t.w.unwrap_or(200.))),
            Row::field("h", "高度（厘米）", "Height (cm)", cm(t.h.unwrap_or(80.))),
            Row::field("fill", "填充颜色", "Fill color", hex(&t.fill)),
            Row::field("stroke", "轮廓颜色", "Outline color", hex(&t.stroke)),
            Row::field("weight", "轮廓粗细（磅）", "Outline weight (pt)", format!("{}", (t.stroke_w * 0.75 * 100.).round() / 100.)),
            Row::choice("wrap", "环绕方式", "Wrapping", &wraps, WRAPS.iter().position(|(w, ..)| *w == t.wrap).unwrap_or(0)),
            Row::field("x", "水平位置（厘米）", "Horizontal (cm)", cm(t.pos.0)),
            Row::field("y", "垂直位置（厘米）", "Vertical (cm)", cm(t.pos.1)),
            Row::note("颜色可填 #RRGGBB，留空为无填充/无轮廓；位置相对于栏和所在段落。", "Colors as #RRGGBB; empty = none. Position is relative to the column and anchor paragraph."),
        ]).target(id).width(520.).validate(|v| {
            for k in ["w", "h"] { if v.num(k).is_none_or(|n| !(0.1..=50.).contains(&n)) { return Err(crate::settings::tr("宽度和高度须在 0.1–50 厘米之间", "Width and height must be 0.1–50 cm")); } }
            for k in ["x", "y"] { if !v.text(k).is_empty() && v.num(k).is_none() { return Err(crate::settings::tr("请输入有效的位置", "Enter a valid position")); } }
            if v.num("weight").is_none_or(|n| !(0. ..=20.).contains(&n)) { return Err(crate::settings::tr("轮廓粗细须在 0–20 磅之间", "Outline weight must be 0–20 pt")); }
            for k in ["fill", "stroke"] { let s = v.text(k).trim_start_matches('#'); if !s.is_empty() && (s.len() != 6 || u32::from_str_radix(s, 16).is_err()) { return Err(crate::settings::tr("颜色请用 #RRGGBB", "Use #RRGGBB colors")); } }
            Ok(())
        });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_shape_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let Some(id) = v.target else { return };
        let Some(mut t) = self.core.textbox(id) else { return };
        let color = |s: &str| { let s = s.trim_start_matches('#'); (!s.is_empty()).then(|| ColorName(format!("#{}", s.to_ascii_uppercase()))) };
        t.shape = BoxShape::GALLERY[v.choice("shape").min(BoxShape::GALLERY.len() - 1)].0;
        t.w = v.num("w").map(px_of_cm); t.h = v.num("h").map(px_of_cm);
        t.fill = color(v.text("fill")); t.stroke = color(v.text("stroke"));
        t.stroke_w = v.num("weight").unwrap_or(0.) / 0.75;
        t.wrap = WRAPS[v.choice("wrap").min(WRAPS.len() - 1)].0;
        t.pos = (v.num("x").map_or(0., px_of_cm), v.num("y").map_or(0., px_of_cm));
        if self.core.set_textbox(id, t) { self.changed(cx); } else { self.show_track_error(cx); }
    }
}

#[cfg(test)]
mod tests {
    use super::{px_of_cm, BoxShape, FormValues, ImageWrap, WriterView};
    use crate::model::{Block, Document};
    use gpui::{Context, TestAppContext, Window};

    #[gpui::test]
    fn shape_gallery_inserts_formats_and_exports(cx: &mut TestAppContext) {
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![Block::text("正文")], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
            v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(v.core.doc.blocks[0].id, 0));
            v.insert_shape(BoxShape::Star, cx);
            let id = v.selected_shape().expect("the new shape is selected");
            let t = v.core.textbox(id).unwrap();
            assert_eq!((t.shape, t.wrap), (BoxShape::Star, Some(ImageWrap::InFront)));
            v.set_shape_fill(Some(0xFF0000), cx);
            v.change_shape(BoxShape::Callout, cx);
            v.open_shape_format(window, cx);
            v.dialogs.update(cx, |d, cx| { d.set_form_text("w", "5", cx); d.set_form_text("x", "2", cx); d.set_form_pick("wrap", 1, cx); });
            let values = v.dialogs.read(cx).form_values(cx).unwrap();
            v.apply_dialog_result(&crate::writer::dialogs::DialogResult::Form(FormValues { target: Some(id), ..values }), window, cx);
            let t = v.core.textbox(id).unwrap();
            assert_eq!((t.shape, t.wrap, t.fill.as_ref().map(|c| c.0.as_str())), (BoxShape::Callout, Some(ImageWrap::Square), Some("#FF0000")));
            assert!((t.w.unwrap() - px_of_cm(5.)).abs() < 0.01 && (t.pos.0 - px_of_cm(2.)).abs() < 0.01, "{t:?}");
            v.core.set_textbox_body(id, "说明文字");
            v.changed(cx);
            v.core.undo(); v.core.redo();
            let doc = v.core.doc.clone();
            let setup = v.page_setup().clone();
            let pages = crate::writer::layout::paginate(&doc, &setup, &mut |b, s, w| crate::writer::layout::para_lines(&b.text.text, s, w));
            let placed = pages.pages[0].bands.iter().flat_map(|b| &b.placements).find(|p| p.id == id).unwrap();
            assert!((placed.x - px_of_cm(2.)).abs() < 0.01 && placed.overlay, "floating offset feeds layout: {placed:?}");
            let pdf = crate::writer::pdf::build(&doc, &setup, &pages, &[]).unwrap();
            let poly = pdf.pages[0].items.iter().any(|i| matches!(i, pureoffice_core::pdf::Item::Poly { pts, closed: true, .. } if pts.len() == BoxShape::Callout.outline(1., 1.).len()));
            assert!(poly, "the callout outline is drawn as a PDF polygon");
            let text = format!("{:?}", pdf.pages[0].items);
            assert!(text.contains("说明文字"), "shape text exported to PDF");
    }
}
