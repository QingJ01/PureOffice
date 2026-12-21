//! 段落边框 (开始 › 段落 › 边框), 首字下沉 (插入 › 首字下沉) and 字符间距
//! (字体 › 字符间距): paragraph and character extensions edited through
//! `Core::update_para_ext` / `Core::apply_marks`.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use super::page_ui::parse_color;
use crate::model::{DropCap, ParaBorders};
use crate::page::{BorderLine, LineStyle};
use crate::settings::tr;
use gpui::*;

/// 边框 menu entries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BorderPreset { None, Box, Top, Bottom, Left, Right }

pub const BORDER_PRESETS: [(BorderPreset, &str, &str); 6] = [(BorderPreset::Box, "方框", "Box"), (BorderPreset::Top, "上框线", "Top border"), (BorderPreset::Bottom, "下框线", "Bottom border"), (BorderPreset::Left, "左框线", "Left border"), (BorderPreset::Right, "右框线", "Right border"), (BorderPreset::None, "无框线", "No border")];

impl WriterView {
    fn caret_para_borders(&self) -> Option<ParaBorders> {
        self.core.block(self.core.sel.head.block).and_then(|b| b.ext().borders)
    }

    pub fn set_para_borders(&mut self, borders: Option<ParaBorders>, cx: &mut Context<Self>) {
        let ids = self.para_targets();
        if self.core.update_para_ext(&ids, |e| e.borders = borders.clone()) { self.changed(cx); } else { self.show_track_error(cx); }
    }

    /// 方框 sets all four sides; a side preset toggles that side.
    pub fn para_border_preset(&mut self, p: BorderPreset, cx: &mut Context<Self>) {
        let cur = self.caret_para_borders();
        let line = cur.as_ref().map(|b| b.line).unwrap_or(BorderLine { style: LineStyle::Single, color: 0, width: 0.5, space: 1. });
        let mut sides = cur.map(|b| b.sides).unwrap_or([false; 4]);
        match p {
            BorderPreset::None => sides = [false; 4],
            BorderPreset::Box => sides = [true; 4],
            BorderPreset::Top => sides[0] = !sides[0],
            BorderPreset::Left => sides[1] = !sides[1],
            BorderPreset::Bottom => sides[2] = !sides[2],
            BorderPreset::Right => sides[3] = !sides[3],
        }
        self.set_para_borders(sides.iter().any(|s| *s).then_some(ParaBorders { line, sides }), cx);
    }

    /// 边框和底纹…
    pub fn open_para_border_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let b = self.caret_para_borders().unwrap_or(ParaBorders { line: BorderLine { style: LineStyle::Single, color: 0, width: 0.5, space: 1. }, sides: [false; 4] });
        let styles: Vec<(&str, &str)> = LineStyle::ALL.iter().map(|(_, zh, en)| (*zh, *en)).collect();
        let spec = FormSpec::new("dlg-para-border", "段落边框", "Paragraph borders", vec![
            Row::check("top", "上框线", "Top", b.sides[0]),
            Row::check("bottom", "下框线", "Bottom", b.sides[2]),
            Row::check("left", "左框线", "Left", b.sides[1]),
            Row::check("right", "右框线", "Right", b.sides[3]),
            Row::choice("style", "线型", "Style", &styles, LineStyle::ALL.iter().position(|(s, ..)| *s == b.line.style).unwrap_or(0)),
            Row::field("color", "颜色", "Color", format!("#{:06X}", b.line.color)),
            Row::field("width", "宽度（磅）", "Width (pt)", format!("{}", b.line.width)),
            Row::field("space", "距正文（磅）", "From text (pt)", format!("{}", b.line.space)),
            Row::note("四边都不选即删除段落边框。", "Clear every side to remove the border."),
        ]).button("box", "方框", "Box").validate(|v| {
            if v.num("width").is_none_or(|n| !(0.25..=6.).contains(&n)) { return Err(tr("宽度须在 0.25–6 磅之间", "Width must be 0.25–6 pt")); }
            if v.num("space").is_none_or(|n| !(0. ..=31.).contains(&n)) { return Err(tr("距离须在 0–31 磅之间", "Spacing must be 0–31 pt")); }
            if parse_color(v.text("color")).is_none() { return Err(tr("颜色请用 #RRGGBB", "Use #RRGGBB colors")); }
            Ok(())
        });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    /// 首字下沉 on the caret paragraph(s): `None` removes it.
    pub fn set_drop_cap(&mut self, cap: Option<DropCap>, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.para_targets().into_iter().filter(|id| self.core.block(*id).is_some_and(|b| matches!(b.kind, crate::model::BlockKind::Text))).collect();
        if ids.is_empty() { self.toast(tr("首字下沉只用于正文段落", "Drop caps apply to body paragraphs")); cx.notify(); return; }
        if self.core.update_para_ext(&ids, |e| e.drop_cap = cap.clone()) { self.changed(cx); } else { self.show_track_error(cx); }
    }

    /// 首字下沉选项…
    pub fn open_drop_cap_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.core.block(self.core.sel.head.block).and_then(|b| b.ext().drop_cap);
        let pos = cur.as_ref().map_or(1, |d| if d.margin { 2 } else { 1 });
        let spec = FormSpec::new("dlg-drop-cap", "首字下沉", "Drop cap", vec![
            Row::choice("pos", "位置", "Position", &[("无", "None"), ("下沉", "Dropped"), ("悬挂", "In margin")], pos),
            Row::field("font", "字体", "Font", cur.as_ref().and_then(|d| d.font.clone()).unwrap_or_default()),
            Row::field("lines", "下沉行数", "Lines to drop", cur.as_ref().map_or(3, |d| d.lines).to_string()),
            Row::field("dist", "距正文（厘米）", "Distance from text (cm)", format!("{:.2}", cur.as_ref().map_or(0., |d| d.distance) / super::shapes::px_of_cm(1.))),
        ]).validate(|v| {
            if v.num("lines").is_none_or(|n| !(1. ..=10.).contains(&n) || n.fract() != 0.) { return Err(tr("下沉行数须是 1–10 的整数", "Lines must be a whole number from 1 to 10")); }
            if v.num("dist").is_none_or(|n| !(0. ..=5.).contains(&n)) { return Err(tr("距离须在 0–5 厘米之间", "Distance must be 0–5 cm")); }
            Ok(())
        });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_drop_cap_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let font = v.text("font").trim();
        let cap = (v.choice("pos") != 0).then(|| DropCap { lines: v.num("lines").unwrap_or(3.) as u8, margin: v.choice("pos") == 2, font: (!font.is_empty()).then(|| font.to_string()), distance: super::shapes::px_of_cm(v.num("dist").unwrap_or(0.)) });
        self.set_drop_cap(cap, cx);
    }

    /// 字符间距 of the selection, in pt (`None` / 0 is 标准).
    pub fn set_char_spacing(&mut self, pt: Option<f32>, cx: &mut Context<Self>) {
        let pt = pt.filter(|p| *p != 0.).map(|p| p.clamp(-10., 50.));
        self.style_runs(move |m| m.ext_mut(|e| e.spacing = pt), cx);
    }

    /// 字符间距…: 标准 / 加宽 / 紧缩 by so many points.
    pub fn open_char_spacing_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.caret_marks().ext().spacing.unwrap_or(0.);
        let spec = FormSpec::new("dlg-char-spacing", "字符间距", "Character spacing", vec![
            Row::choice("kind", "间距", "Spacing", &[("标准", "Normal"), ("加宽", "Expanded"), ("紧缩", "Condensed")], if cur > 0. { 1 } else if cur < 0. { 2 } else { 0 }),
            Row::field("pt", "磅值", "By (pt)", format!("{}", cur.abs())),
        ]).validate(|v| if v.num("pt").is_none_or(|n| !(0. ..=50.).contains(&n)) { Err(tr("磅值须在 0–50 之间", "Use 0–50 pt")) } else { Ok(()) });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    pub(super) fn apply_char_spacing_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let pt = v.num("pt").unwrap_or(0.);
        self.set_char_spacing(match v.choice("kind") { 1 => Some(pt), 2 => Some(-pt), _ => None }, cx);
    }

    pub(super) fn apply_para_border_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let sides = if v.action == Some("box") { [true; 4] } else { [v.check("top"), v.check("left"), v.check("bottom"), v.check("right")] };
        let line = BorderLine { style: LineStyle::ALL[v.choice("style").min(LineStyle::ALL.len() - 1)].0, color: parse_color(v.text("color")).unwrap_or(0), width: v.num("width").unwrap_or(0.5), space: v.num("space").unwrap_or(1.) };
        self.set_para_borders(sides.iter().any(|s| *s).then_some(ParaBorders { line, sides }), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{BorderPreset, WriterView};
    use crate::model::{Block, Document};
    use crate::page::LineStyle;
    use gpui::{Context, TestAppContext, Window};

    #[gpui::test]
    fn paragraph_borders_from_menu_and_dialog_reach_layout_and_pdf(cx: &mut TestAppContext) {
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![Block::text("带框的段落"), Block::text("下一段")], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    #[gpui::test]
    fn drop_cap_narrows_the_first_rows_and_paints_the_letter(cx: &mut TestAppContext) {
        let text = "春眠不觉晓，处处闻啼鸟。夜来风雨声，花落知多少。".repeat(8);
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![Block::text(&text), Block::text("下一段")], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, drop_cap_run).unwrap();
    }

    fn drop_cap_run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let a = v.core.doc.blocks[0].id;
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(a, 0));
        v.repaginate(window);
        let plain = v.pages.pages[0].bands.iter().flat_map(|b| &b.placements).find(|p| p.id == a).unwrap().lines.clone();
        v.open_drop_cap_dialog(window, cx);
        v.dialogs.update(cx, |d, cx| { d.set_form_text("lines", "2", cx); d.set_form_text("dist", "0.2", cx); });
        let values = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_form(&values, window, cx);
        let cap = v.core.doc.blocks[0].ext().drop_cap.unwrap();
        assert_eq!((cap.lines, cap.margin), (2, false));
        v.repaginate(window);
        let lines = v.pages.pages[0].bands.iter().flat_map(|b| &b.placements).find(|p| p.id == a).unwrap().lines.clone();
        // The letter leaves the rows; the first two are narrower, so the
        // second row ends before the undropped one did.
        assert_eq!(lines[0].start, "春".len());
        assert!(lines[1].end < plain[1].end, "{} < {}", lines[1].end, plain[1].end);
        assert_eq!(v.caret_in(a, &lines[0]), Some(0), "caret before the letter shows after it");
        let pdf = super::super::pdf::build(&v.core.doc, v.page_setup(), &v.pages, &[]).unwrap();
        let big = pdf.pages[0].items.iter().any(|i| matches!(i, pureoffice_core::pdf::Item::Text { spans, .. } if spans.first().is_some_and(|s| s.text == "春" && s.size > 30.)));
        assert!(big, "the PDF draws the dropped letter large");
        v.set_drop_cap(None, cx);
        assert!(v.core.doc.blocks[0].ext.is_none());
        let ids: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        assert!(ids.contains(&"rb-drop-cap"));
    }

    #[gpui::test]
    fn character_spacing_widens_lines_on_canvas_and_pdf(cx: &mut TestAppContext) {
        let text = "字符间距让文字更疏朗或更紧凑。".repeat(6);
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![Block::text(&text)], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, spacing_run).unwrap();
    }

    fn spacing_run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let a = v.core.doc.blocks[0].id;
        let len = v.core.len_of(a);
        v.repaginate(window);
        let rows = |v: &WriterView| v.pages.pages[0].bands.iter().flat_map(|b| &b.placements).find(|p| p.id == a).unwrap().lines.len();
        let before = rows(v);
        v.core.sel = crate::editor::core::Selection { anchor: crate::editor::core::Pos::new(a, 0), head: crate::editor::core::Pos::new(a, len) };
        v.open_char_spacing_dialog(window, cx);
        v.dialogs.update(cx, |d, cx| { d.set_form_pick("kind", 1, cx); d.set_form_text("pt", "6", cx); });
        let values = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_form(&values, window, cx);
        assert!(v.core.doc.blocks[0].text.spans().all(|(_, m)| m.ext().spacing == Some(6.)));
        v.repaginate(window);
        assert!(rows(v) > before, "{} > {before}", rows(v));
        // The PDF places each spaced character on its own.
        let pdf = super::super::pdf::build(&v.core.doc, v.page_setup(), &v.pages, &[]).unwrap();
        let singles = pdf.pages[0].items.iter().filter(|i| matches!(i, pureoffice_core::pdf::Item::Text { spans, .. } if spans.len() == 1 && spans[0].text.chars().count() == 1)).count();
        assert!(singles >= len / 3 / 2, "{singles}");
        v.set_char_spacing(None, cx);
        assert!(v.core.doc.blocks[0].text.spans().all(|(_, m)| m.ext.is_none()));
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let a = v.core.doc.blocks[0].id;
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(a, 0));
        v.repaginate(window);
        let y0 = v.pages.pages[0].bands.iter().flat_map(|b| &b.placements).find(|p| p.id == a).unwrap().y;
        v.para_border_preset(BorderPreset::Bottom, cx);
        assert_eq!(v.core.doc.blocks[0].ext().borders.unwrap().sides, [false, false, true, false]);
        v.para_border_preset(BorderPreset::Box, cx);
        assert_eq!(v.core.doc.blocks[0].ext().borders.unwrap().sides, [true; 4]);
        // The dialog: a red double line, top and bottom only.
        v.open_para_border_dialog(window, cx);
        v.dialogs.update(cx, |d, cx| { d.set_form_pick("left", 0, cx); d.set_form_pick("right", 0, cx); d.set_form_pick("style", 1, cx); d.set_form_text("color", "#C00000", cx); d.set_form_text("width", "1.5", cx); });
        let values = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_form(&values, window, cx);
        let b = v.core.doc.blocks[0].ext().borders.unwrap();
        assert_eq!((b.sides, b.line.style, b.line.color, b.line.width), ([true, false, true, false], LineStyle::Double, 0xC00000, 1.5));
        // Layout makes room above the text; the PDF draws the two sides.
        v.repaginate(window);
        let placed = v.pages.pages[0].bands.iter().flat_map(|b| &b.placements).find(|p| p.id == a).unwrap().clone();
        assert!(placed.y > y0, "{} > {y0}", placed.y);
        let pdf = super::super::pdf::build(&v.core.doc, v.page_setup(), &v.pages, &[]).unwrap();
        let red = pureoffice_core::palette::hex(0xC00000);
        let strokes = pdf.pages[0].items.iter().filter(|i| matches!(i, pureoffice_core::pdf::Item::Poly { stroke: Some(c), .. } if *c == red)).count();
        assert_eq!(strokes, 4, "double top + double bottom");
        v.para_border_preset(BorderPreset::None, cx);
        assert!(v.core.doc.blocks[0].ext.is_none());
        let ids: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        assert!(ids.contains(&"rb-para-border"));
    }
}
