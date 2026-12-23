//! 样式窗格 and 新建/修改样式 (开始 › 样式). The engine is
//! `editor::styles`; this file lists the styles, applies one to the
//! paragraphs under the caret and edits definitions.

use super::WriterView;
use super::dialogs::{FormSpec, FormValues, Row};
use super::shapes::{cm, px_of_cm};
use crate::model::StyleDef;
use crate::settings::tr;
use crate::theme::Theme;
use gpui::{prelude::FluentBuilder, *};

const ALIGNS: [(&str, &str, &str); 5] = [("", "不设置", "Not set"), ("left", "左对齐", "Left"), ("center", "居中", "Center"), ("right", "右对齐", "Right"), ("both", "两端对齐", "Justify")];
const PT: f32 = 96. / 72.;

fn num(v: Option<f32>) -> String { v.map(|v| format!("{}", (v * 100.).round() / 100.)).unwrap_or_default() }

impl WriterView {
    pub fn toggle_styles_pane(&mut self, cx: &mut Context<Self>) {
        self.styles_open = !self.styles_open;
        cx.notify();
    }

    /// The style of the paragraph under the caret.
    pub fn current_style(&self) -> Option<String> {
        self.core.block(self.core.sel.head.block).and_then(|b| self.core.style_of(b))
    }

    /// 应用样式 to the selected paragraphs.
    pub fn apply_named_style(&mut self, id: &str, cx: &mut Context<Self>) {
        let ids = self.para_targets();
        if self.core.apply_style(&ids, id) { self.changed(cx); }
        else if !self.show_track_error(cx) { self.toast(tr("样式只能用于正文和标题段落", "Styles apply to body and heading paragraphs")); }
    }

    pub fn delete_named_style(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.core.delete_style(id) { self.changed(cx); }
        else if !self.show_track_error(cx) { self.toast(tr("内置样式没有可删除的修改", "This built-in style has no changes to remove")); }
    }

    /// 新建样式… (`None`, seeded from the caret's paragraph style) or 修改样式….
    pub fn open_style_dialog(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let editing = id.is_some();
        let def = match &id {
            Some(id) => self.core.style_def(id).unwrap_or_default(),
            None => {
                let n = (1..).find(|n| self.core.style_def(&format!("Style{n}")).is_none()).unwrap_or(1);
                StyleDef { id: format!("Style{n}"), name: format!("{}{n}", tr("样式", "Style ")), ..self.style_seed() }
            }
        };
        let list = self.core.style_list();
        let mut bases: Vec<String> = vec![tr("（无）", "(none)").into()];
        bases.extend(list.iter().filter(|s| s.id != def.id).map(|s| s.name.clone()));
        let base_ix = def.based_on.as_ref().and_then(|b| list.iter().filter(|s| s.id != def.id).position(|s| s.id == *b)).map_or(0, |i| i + 1);
        let aligns: Vec<(&str, &str)> = ALIGNS.iter().map(|(_, zh, en)| (*zh, *en)).collect();
        // Checked when the text is bold / italic, a heading's own weight and 基于 included.
        let look = self.core.style_look(&def);
        let mut rows = vec![
            Row::field("name", "名称", "Name", def.name.clone()),
            Row::field("id", "样式 ID", "Style ID", def.id.clone()),
            Row::list("base", "基于", "Based on", bases, Some(base_ix)),
            Row::field("font", "字体", "Font", def.font.clone().unwrap_or_default()),
            Row::field("size", "字号（磅）", "Size (pt)", num(def.size)),
            Row::field("color", "颜色", "Color", def.color.map(|c| format!("#{c:06X}")).unwrap_or_default()),
            Row::check("bold", "加粗", "Bold", look.0),
            Row::check("italic", "倾斜", "Italic", look.1),
            Row::choice("align", "对齐", "Alignment", &aligns, ALIGNS.iter().position(|(v, ..)| Some(*v) == def.align.as_deref()).unwrap_or(0)),
            Row::field("before", "段前（磅）", "Before (pt)", num(def.space_before.map(|v| v / PT))),
            Row::field("after", "段后（磅）", "After (pt)", num(def.space_after.map(|v| v / PT))),
            Row::field("line", "行距（倍）", "Line spacing (×)", num(def.line_spacing)),
            Row::field("left", "左缩进（厘米）", "Left indent (cm)", def.indent_left.map(cm).unwrap_or_default()),
            Row::field("first", "首行缩进（厘米）", "First line (cm)", def.indent_first.map(cm).unwrap_or_default()),
        ];
        rows.push(Row::note("留空的项目沿用「基于」的样式；修改后，使用此样式的段落随之更新（手动设置过的格式保留）。", "Empty fields follow the base style; paragraphs using this style update (manual formatting is kept)."));
        let spec = FormSpec::new("dlg-style", if editing { "修改样式" } else { "新建样式" }, if editing { "Modify style" } else { "New style" }, rows).width(500.).validate(|v| {
            if v.text("name").trim().is_empty() { return Err(tr("请输入样式名称", "Enter a style name")); }
            if v.text("id").trim().is_empty() || !v.text("id").chars().all(|c| c.is_ascii_alphanumeric()) { return Err(tr("样式 ID 只能用英文字母和数字", "Style IDs use letters and digits only")); }
            for k in ["size", "before", "after", "line", "left", "first"] { if !v.text(k).trim().is_empty() && v.num(k).is_none() { return Err(tr("请输入有效的数字", "Enter valid numbers")); } }
            if v.num("size").is_some_and(|n| !(1. ..=400.).contains(&n)) { return Err(tr("字号须在 1–400 磅之间", "Size must be 1–400 pt")); }
            let c = v.text("color").trim().trim_start_matches('#');
            if !c.is_empty() && (c.len() != 6 || u32::from_str_radix(c, 16).is_err()) { return Err(tr("颜色请用 #RRGGBB", "Use #RRGGBB colors")); }
            Ok(())
        });
        self.dialogs.update(cx, |d, cx| d.open_form(spec, window, cx));
    }

    /// What a new style starts from: 基于 the caret's paragraph style.
    fn style_seed(&self) -> StyleDef { StyleDef { based_on: Some(self.current_style().unwrap_or_else(|| "Normal".into())), ..Default::default() } }

    pub(super) fn apply_style_form(&mut self, v: &FormValues, cx: &mut Context<Self>) {
        let id = v.text("id").trim().to_string();
        let list: Vec<StyleDef> = self.core.style_list().into_iter().filter(|s| s.id != id).collect();
        let opt = |k: &str| v.num(k).filter(|_| !v.text(k).trim().is_empty());
        let c = v.text("color").trim().trim_start_matches('#');
        let old = self.core.style_def(&id).unwrap_or_else(|| self.style_seed());
        let mut def = StyleDef {
            id: id.clone(), name: v.text("name").trim().to_string(),
            based_on: v.list("base").filter(|i| *i > 0).and_then(|i| list.get(i - 1)).map(|s| s.id.clone()),
            font: Some(v.text("font").trim().to_string()).filter(|f| !f.is_empty()),
            size: opt("size"), color: (!c.is_empty()).then(|| u32::from_str_radix(c, 16).ok()).flatten(),
            bold: old.bold, italic: old.italic,
            align: Some(ALIGNS[v.choice("align").min(ALIGNS.len() - 1)].0.to_string()).filter(|a| !a.is_empty()),
            space_before: opt("before").map(|p| p * PT), space_after: opt("after").map(|p| p * PT),
            line_spacing: opt("line"), indent_left: opt("left").map(px_of_cm), indent_first: opt("first").map(px_of_cm),
        };
        // A check box that agrees with what the style looks like anyway keeps "not set".
        let look = self.core.style_look(&def);
        if v.check("bold") != look.0 { def.bold = Some(v.check("bold")); }
        if v.check("italic") != look.1 { def.italic = Some(v.check("italic")); }
        let new = self.core.style_def(&id).is_none() || self.core.doc.styles.iter().all(|s| s.id != id) && pureoffice_core::editor::styles::builtin_level(&id).is_none();
        if self.core.define_style(def) {
            // A new style is applied to the paragraphs it was made from.
            if new { let ids = self.para_targets(); self.core.apply_style(&ids, &id); }
            self.changed(cx);
        } else if !self.show_track_error(cx) { self.toast(tr("样式没有变化，或「基于」形成了循环", "No change, or the base style loops")); }
    }

    /// 样式窗格: every style, the caret paragraph's highlighted; click
    /// applies, the buttons edit.
    pub(super) fn styles_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.current_style();
        let mut list = div().id("styles-list").flex_1().min_h_0().overflow_y_scroll().py(px(4.)).flex().flex_col().gap(px(1.));
        for (i, s) in self.core.style_list().into_iter().enumerate() {
            let on = current.as_deref() == Some(s.id.as_str());
            let id = s.id.clone();
            let mut name = div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(s.name.clone());
            let (bold, italic) = self.core.style_look(&s);
            if bold { name = name.font_weight(FontWeight::BOLD); }
            if italic { name = name.italic(); }
            if let Some(c) = s.color { name = name.text_color(crate::theme::c(c)); }
            list = list.child(div().id(("style-row", i)).h(px(26.)).mx(px(4.)).px(px(10.)).flex().items_center().gap(px(6.)).rounded(px(3.)).text_size(px(12.)).text_color(Theme::text()).cursor_pointer()
                .when(on, |d| d.bg(Theme::fill_turninto_active()))
                .hover(|d| d.bg(Theme::fill_hover()))
                .on_click(cx.listener(move |v, _, _, cx| v.apply_named_style(&id, cx)))
                .child(name)
                .when(self.core.doc.styles.iter().any(|d| d.id == s.id), |d| d.child(div().flex_none().text_size(px(10.)).text_color(Theme::text_caption()).child(tr("已修改", "Modified")))));
        }
        let button = |id: &'static str, label: &'static str| div().id(id).px(px(8.)).py(px(3.)).rounded(px(3.)).border_1().border_color(Theme::line_border()).text_size(px(11.)).cursor_pointer().hover(|d| d.bg(Theme::fill_hover())).child(label);
        let cur = current.clone();
        let cur2 = current.clone();
        div().w(px(208.)).h_full().flex_none().flex().flex_col().border_l_1().border_color(Theme::line_border()).bg(Theme::window())
            .child(div().h(px(28.)).px(px(12.)).flex().items_center().text_size(px(11.)).text_color(Theme::text_caption()).child(tr("样式", "Styles")))
            .child(list)
            .child(div().flex().flex_wrap().gap(px(6.)).p(px(8.)).border_t_1().border_color(Theme::line_border())
                .child(button("style-new", tr("新建…", "New…")).on_click(cx.listener(|v, _, w, cx| v.open_style_dialog(None, w, cx))))
                .child(button("style-modify", tr("修改…", "Modify…")).on_click(cx.listener(move |v, _, w, cx| v.open_style_dialog(Some(cur.clone().unwrap_or_else(|| "Normal".into())), w, cx))))
                .child(button("style-delete", tr("删除", "Delete")).on_click(cx.listener(move |v, _, _, cx| if let Some(id) = cur2.clone() { v.delete_named_style(&id, cx) }))))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::WriterView;
    use crate::model::{Block, BlockKind, Document};
    use gpui::{Context, TestAppContext, Window};

    #[gpui::test]
    fn style_pane_new_modify_apply_and_delete(cx: &mut TestAppContext) {
        let v = cx.add_window(|window, cx| WriterView::build(Document { blocks: vec![Block::text("第一段"), Block::text("第二段")], ..Default::default() }, None, Default::default(), window, cx));
        v.update(cx, run).unwrap();
    }

    fn run(v: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) {
        let (a, b) = (v.core.doc.blocks[0].id, v.core.doc.blocks[1].id);
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(a, 0));
        v.toggle_styles_pane(cx);
        assert!(v.styles_open);
        // 新建样式 from the first paragraph: it gets the style at once.
        v.open_style_dialog(None, window, cx);
        v.dialogs.update(cx, |d, cx| { d.set_form_text("name", "强调段", cx); d.set_form_text("font", "楷体", cx); d.set_form_text("size", "15", cx); d.set_form_text("color", "#C00000", cx); d.set_form_pick("align", 2, cx); d.set_form_text("before", "6", cx); });
        let values = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_form(&values, window, cx);
        let id = v.current_style().unwrap();
        assert_eq!(v.core.style_def(&id).unwrap().name, "强调段");
        let first = v.core.block(a).unwrap();
        assert_eq!((first.align, first.para.space_before), (crate::model::Align::Center, 8.));
        assert_eq!(first.text.spans().next().unwrap().1.font.as_deref(), Some("楷体"));
        // Apply it to the second paragraph from the pane, then modify the color.
        v.apply_named_style(&id, cx);
        v.core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(b, 0));
        v.apply_named_style(&id, cx);
        v.open_style_dialog(Some(id.clone()), window, cx);
        v.dialogs.update(cx, |d, cx| d.set_form_text("color", "#00B050", cx));
        let values = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_form(&values, window, cx);
        assert!([a, b].iter().all(|x| v.core.block(*x).unwrap().text.spans().next().unwrap().1.color_hex == Some(0x00B050)));
        // 标题 1 from the pane makes a heading; deleting the custom style frees the other.
        v.apply_named_style("Heading1", cx);
        assert!(matches!(v.core.block(b).unwrap().kind, BlockKind::Heading { level: 1, .. }));
        v.delete_named_style(&id, cx);
        assert!(v.core.doc.styles.is_empty());
        assert_eq!(v.core.block(a).unwrap().ext, None);
        // 标题 is bold of itself: its box starts checked, and only taking the check out makes it 不加粗.
        let look = |v: &WriterView| { let b = v.core.block(b).unwrap(); let m = b.text.spans().next().unwrap().1.clone(); (matches!(b.kind, BlockKind::Heading { .. }), m.bold, m.regular()) };
        v.open_style_dialog(None, window, cx);
        v.dialogs.update(cx, |d, cx| d.set_form_text("name", "章", cx));
        let values = v.dialogs.read(cx).form_values(cx).unwrap();
        assert!(values.check("bold") && !values.check("italic"));
        v.apply_form(&values, window, cx);
        let id = v.current_style().unwrap();
        assert_eq!((v.core.style_def(&id).unwrap().bold, look(v)), (None, (true, false, false)));
        for (on, want) in [(0, (true, false, true)), (1, (true, true, false))] {
            v.open_style_dialog(Some(id.clone()), window, cx);
            v.dialogs.update(cx, |d, cx| d.set_form_pick("bold", on, cx));
            let values = v.dialogs.read(cx).form_values(cx).unwrap();
            v.apply_form(&values, window, cx);
            assert_eq!((v.core.style_def(&id).unwrap().bold, look(v)), (Some(on == 1), want));
        }
        // 基于 changed to 正文 with the check left in: it is what the style then says.
        v.open_style_dialog(None, window, cx);
        v.dialogs.update(cx, |d, cx| { d.set_form_text("name", "段", cx); d.set_form_pick("base", 1, cx); });
        let values = v.dialogs.read(cx).form_values(cx).unwrap();
        v.apply_form(&values, window, cx);
        assert_eq!((v.core.style_def(&v.current_style().unwrap()).unwrap().bold, look(v)), (Some(true), (false, true, false)));
        // The ribbon exposes the pane and the dialogs.
        let ids: Vec<_> = super::super::ribbon::ribbon().commands().iter().map(|c| c.id).collect();
        for id in ["rb-styles-pane", "rb-style-new", "rb-style-modify"] { assert!(ids.contains(&id), "{id}"); }
    }
}
