//! 文字's Ribbon on the shared framework (`crate::ribbon`): 开始 / 插入 /
//! 页面布局 / 引用 / 审阅 / 视图, with the same commands as before.

use super::WriterView;
use crate::office::{DocCommand, DocViewEvent};
use super::format::{CN_SIZES, on_white};
use crate::ribbon::{Cmd, Ctl, Item, Items, Ribbon, fixed, group, palette, tab};
use crate::model::{Align, BlockKind, Marks, Vert};
use gpui::*;
use pureoffice_core::editor::case::CaseChange;
use pureoffice_opc::Family;
use std::rc::Rc;

type C = Cmd<WriterView>;

impl WriterView {
    /// The marks typing would use at the caret (Ribbon toggle state).
    pub fn caret_marks(&self) -> Marks {
        if let Some(m) = &self.core.pending_marks {
            return m.clone();
        }
        let h = self.core.sel.head;
        self.core.block(h.block).map(|b| b.text.marks_at(h.offset.saturating_sub(1))).unwrap_or_default()
    }
}

/// 字号: 中文字号 (Chinese UI) then the point sizes.
fn font_sizes() -> Items<WriterView> {
    let mut out: Vec<Item<WriterView>> = vec![];
    if !crate::settings::english() {
        out.extend(CN_SIZES.iter().map(|&(name, pt)| Item::text(name, None, move |v: &mut WriterView, _, cx| v.set_font_size(pt, cx))));
    }
    out.extend(crate::fonts::SIZES.iter().map(|&n| Item::text(n, None, move |v: &mut WriterView, _, cx| v.set_font_size(n.parse().unwrap_or(10.5), cx))));
    fixed(out)
}

/// 字体颜色: 自动, 其他颜色… (the font dialog's hex field), the grid.
fn font_colors() -> Items<WriterView> {
    let grid = palette(Some(("自动", "Automatic")), |v: &mut WriterView, c, _, cx| v.set_font_color(c, cx));
    let more = Item::new("其他颜色…", "More colors…", Some("color"), |v: &mut WriterView, w, cx| v.open_font_dialog(w, cx));
    Rc::new(move |v| {
        let mut out = grid(v);
        out.insert(1, more.clone());
        out
    })
}

/// A swatch menu over the palette's named colors (突出显示, 底纹): the
/// first entry (`None`) clears; `rgba` is how the color is drawn.
fn named_swatches(names: &'static [Option<&'static str>], rgba: fn(&str) -> Option<crate::palette::Rgba>, none: (&'static str, &'static str), set: fn(&mut WriterView, Option<&'static str>, &mut Context<WriterView>)) -> Items<WriterView> {
    let mut out = vec![Item::new(none.0, none.1, Some("dismiss"), move |v: &mut WriterView, _, cx| set(v, None, cx))];
    for &name in names.iter().flatten() {
        let Some(c) = rgba(name) else { continue };
        out.push(Item { label: SharedString::default(), icon: None, swatch: Some(on_white(c)), font: None, run: Rc::new(move |v: &mut WriterView, _, _, cx| set(v, Some(name), cx)) });
    }
    fixed(out)
}

/// 插入 › 形状 / 更改形状: the preset gallery.
fn shape_gallery(run: fn(&mut WriterView, crate::model::BoxShape, &mut Context<WriterView>)) -> Items<WriterView> {
    fixed(crate::model::BoxShape::GALLERY.iter().map(|&(shape, zh, en)| Item::new(zh, en, Some("shapes"), move |v: &mut WriterView, _, cx| run(v, shape, cx))).collect())
}

/// 页面布局 › 水印: presets, custom, picture, remove.
fn watermark_menu() -> Items<WriterView> {
    let mut items: Vec<Item<WriterView>> = super::page_ui::WATERMARKS.iter().enumerate().map(|(i, &(zh, en))| Item::new(zh, en, Some("text_t"), move |v: &mut WriterView, _, cx| v.set_watermark_preset(i, cx))).collect();
    items.push(Item::new("自定义水印…", "Custom watermark…", Some("edit"), |v: &mut WriterView, w, cx| v.open_watermark_dialog(w, cx)));
    items.push(Item::new("图片水印…", "Picture watermark…", Some("image"), |v: &mut WriterView, w, cx| v.pick_watermark_image(w, cx)));
    items.push(Item::new("删除水印", "Remove watermark", Some("delete"), |v: &mut WriterView, _, cx| v.set_watermark(None, cx)));
    fixed(items)
}

/// 页面布局 › 分栏: presets and 更多分栏….
fn column_menu() -> Items<WriterView> {
    let mut items: Vec<Item<WriterView>> = super::page_ui::COLUMN_PRESETS.iter().map(|&(preset, zh, en)| Item::new(zh, en, Some("panel_left"), move |v: &mut WriterView, _, cx| v.set_column_preset(preset, cx))).collect();
    items.push(Item::new("更多分栏…", "More columns…", Some("settings"), |v: &mut WriterView, w, cx| v.open_columns_dialog(w, cx)));
    fixed(items)
}

/// 插入 › 图表 / 更改图表类型.
fn chart_kinds(run: fn(&mut WriterView, pureoffice_opc::chart::ChartKind, &mut Context<WriterView>)) -> Items<WriterView> {
    fixed(super::chart_ui::kinds().map(|(kind, zh, en)| Item::new(zh, en, Some("chart_multiple"), move |v: &mut WriterView, _, cx| run(v, kind, cx))).collect())
}

/// 图表工具 (contextual): type and data.
fn chart_tab() -> crate::ribbon::Tab<WriterView> {
    crate::ribbon::contextual_tab("tab-chart", "图表工具", "Chart tools", |v: &WriterView| v.selected_chart().is_some(), vec![
        group("类型", "Type", "chart_multiple", vec![Ctl::Menu { cmd: C::new("rb-chart-type", "更改类型", "Change type", "chart_multiple", |v, _, cx| v.open_ribbon_menu("rb-chart-type", cx)), items: chart_kinds(|v, k, cx| v.change_chart_type(k, cx)), big: true }]),
        group("数据", "Data", "table", vec![Ctl::Big(C::new("rb-chart-data", "编辑数据…", "Edit data…", "table", |v, w, cx| v.open_chart_data(w, cx)))]),
    ])
}

/// 大纲 (contextual, while 大纲视图 is open).
fn outline_tab() -> crate::ribbon::Tab<WriterView> {
    let levels = fixed((0..=6u8).map(|l| Item::text(if l == 0 { crate::settings::tr("所有级别", "All levels").to_string() } else { format!("{} {l}", crate::settings::tr("级别", "Level")) }, None, move |v: &mut WriterView, _, cx| v.outline_set_level(l, cx))).collect());
    crate::ribbon::contextual_tab("tab-outline", "大纲", "Outline", |v: &WriterView| v.outline.open, vec![
        group("大纲工具", "Outline tools", "text_bullet_list_square", vec![
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-ol-promote", "升级", "Promote", "text_indent_decrease_ltr", |v, _, cx| v.outline_shift(-1, cx))),
                Ctl::Small(C::new("rb-ol-demote", "降级", "Demote", "text_indent_increase_ltr", |v, _, cx| v.outline_shift(1, cx))),
            ]),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-ol-up", "上移", "Move up", "arrow_up", |v, _, cx| v.outline_move(true, cx))),
                Ctl::Small(C::new("rb-ol-down", "下移", "Move down", "arrow_down", |v, _, cx| v.outline_move(false, cx))),
            ]),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-ol-expand", "全部展开", "Expand all", "chevron_down", |v, _, cx| v.outline_fold_all(false, cx))),
                Ctl::Small(C::new("rb-ol-collapse", "全部折叠", "Collapse all", "chevron_up", |v, _, cx| v.outline_fold_all(true, cx))),
            ]),
            Ctl::Menu { cmd: C::new("rb-ol-level", "显示级别", "Show level", "text_header_1", |v, _, cx| v.open_ribbon_menu("rb-ol-level", cx)), items: levels, big: true },
            Ctl::Big(C::new("rb-ol-body", "显示正文", "Show body text", "text_paragraph", |v, _, cx| v.outline_toggle_body(cx)).on(|v: &WriterView| v.outline.body)),
        ]),
        group("关闭", "Close", "dismiss", vec![Ctl::Big(C::new("rb-ol-close", "关闭大纲视图", "Close outline view", "dismiss", |v, _, cx| v.toggle_outline(cx)))]),
    ])
}

/// 表格设计 (contextual): 表格样式 gallery and its parts.
fn table_tab() -> crate::ribbon::Tab<WriterView> {
    use super::table_style_ui::LookPart as P;
    let part = |id: &'static str, zh: &'static str, en: &'static str, p: P| Ctl::Small(C::new(id, zh, en, "checkmark_square", move |v, _, cx| v.toggle_look_part(p, cx)).on(move |v: &WriterView| v.look_part_on(p)));
    crate::ribbon::contextual_tab("tab-table", "表格设计", "Table design", |v: &WriterView| v.design_table().is_some(), vec![
        group("表格样式选项", "Style options", "checkmark_square", vec![
            Ctl::Col(vec![part("rb-tbl-header", "标题行", "Header row", P::HeaderRow), part("rb-tbl-total", "汇总行", "Total row", P::TotalRow), part("rb-tbl-bands", "带状行", "Banded rows", P::BandedRows)]),
            Ctl::Col(vec![part("rb-tbl-first", "首列", "First column", P::FirstCol), part("rb-tbl-bandcols", "带状列", "Banded columns", P::BandedCols)]),
        ]),
        group("表格样式", "Table styles", "table", vec![Ctl::Menu { cmd: C::new("rb-tbl-style", "表格样式", "Table styles", "table", |v, _, cx| v.open_ribbon_menu("rb-tbl-style", cx)), items: super::table_style_ui::style_items(), big: true }]),
        group("文字方向", "Text direction", "text_t", vec![Ctl::Big(C::new("rb-tbl-vertical", "竖排文字", "Vertical text", "text_t", |v, _, cx| v.toggle_cell_vertical(cx)).on(|v: &WriterView| v.cell_vertical()))]),
    ])
}

/// 形状格式 (contextual): fill, outline, weight, wrap, size & position.
fn shape_tab() -> crate::ribbon::Tab<WriterView> {
    let wraps = fixed(super::shapes::WRAPS.iter().map(|&(wrap, zh, en)| Item::new(zh, en, Some("text_wrap"), move |v: &mut WriterView, _, cx| v.set_shape_wrap(wrap, cx))).collect());
    let weights = fixed([0.75f32, 1.5, 2.25, 3., 4.5, 6.].iter().map(|&pt| Item::text(format!("{pt} 磅"), None, move |v: &mut WriterView, _, cx| v.set_shape_weight(pt / 0.75, cx))).collect());
    crate::ribbon::contextual_tab("tab-shape", "形状格式", "Shape format", |v: &WriterView| v.selected_shape().is_some(), vec![
        group("插入形状", "Insert shapes", "shapes", vec![
            Ctl::Menu { cmd: C::new("rb-shape-change", "更改形状", "Change shape", "shapes", |v, _, cx| v.open_ribbon_menu("rb-shape-change", cx)), items: shape_gallery(|v, s, cx| v.change_shape(s, cx)), big: true },
            Ctl::Big(C::new("rb-shape-text", "编辑文字", "Edit text", "textbox", |v, w, cx| if let Some(id) = v.selected_shape() { v.open_textbox_edit(id, w, cx) })),
            Ctl::Big(C::new("rb-shape-vertical", "竖排文字", "Vertical text", "text_t", |v, _, cx| v.toggle_shape_vertical(cx)).on(|v: &WriterView| v.shape_vertical())),
        ]),
        group("形状样式", "Shape styles", "paint_brush", vec![
            Ctl::Menu { cmd: C::new("rb-shape-fill", "形状填充", "Shape fill", "paint_brush", |v, _, cx| v.open_ribbon_menu("rb-shape-fill", cx)), items: palette(Some(("无填充", "No fill")), |v: &mut WriterView, c, _, cx| v.set_shape_fill(c, cx)), big: true },
            Ctl::Menu { cmd: C::new("rb-shape-line", "形状轮廓", "Shape outline", "pen", |v, _, cx| v.open_ribbon_menu("rb-shape-line", cx)), items: palette(Some(("无轮廓", "No outline")), |v: &mut WriterView, c, _, cx| v.set_shape_outline(c, cx)), big: true },
            Ctl::Menu { cmd: C::new("rb-shape-weight", "轮廓粗细", "Weight", "line_thickness", |v, _, cx| v.open_ribbon_menu("rb-shape-weight", cx)), items: weights, big: false },
        ]),
        group("排列", "Arrange", "text_wrap", vec![
            Ctl::Menu { cmd: C::new("rb-shape-wrap", "环绕文字", "Wrap text", "text_wrap", |v, _, cx| v.open_ribbon_menu("rb-shape-wrap", cx)), items: wraps, big: true },
            Ctl::Big(C::new("rb-shape-format", "大小和位置…", "Size & position…", "settings", |v, w, cx| v.open_shape_format(w, cx))),
        ]),
    ])
}

fn line_spacings() -> Items<WriterView> {
    let mut out: Vec<Item<WriterView>> = [("1.0", 1.), ("1.15", 1.15), ("1.5", 1.5), ("2.0", 2.), ("2.5", 2.5), ("3.0", 3.)].iter().map(|&(l, m): &(&'static str, f32)| Item::text(l, None, move |v: &mut WriterView, _, cx| v.set_line_spacing(m, cx))).collect();
    out.push(Item::new("其他行距选项…", "Line spacing options…", Some("settings"), |v: &mut WriterView, w, cx| v.open_para_dialog(w, cx)));
    fixed(out)
}

/// 段落边框 presets, then the dialog.
fn para_borders() -> Items<WriterView> {
    let mut out: Vec<Item<WriterView>> = super::para_ui::BORDER_PRESETS.iter().map(|&(p, zh, en)| Item::new(zh, en, Some(if p == super::para_ui::BorderPreset::None { "dismiss" } else { "border_outside" }), move |v: &mut WriterView, _, cx| v.para_border_preset(p, cx))).collect();
    out.push(Item::new("边框和底纹…", "Borders…", Some("border_all"), |v: &mut WriterView, w, cx| v.open_para_border_dialog(w, cx)));
    fixed(out)
}

/// 样式 gallery: 正文, 标题 1–6, 引用, 代码.
fn styles() -> Items<WriterView> {
    let mut out = vec![Item::new("正文", "Normal", Some("text_paragraph"), |v: &mut WriterView, _, cx| v.set_heading(None, cx))];
    for level in 1..=6u8 {
        let label = if crate::settings::english() { format!("Heading {level}") } else { format!("标题 {level}") };
        out.push(Item::text(label, Some(crate::fluent::heading_icon(level)), move |v: &mut WriterView, _, cx| v.set_heading(Some(level), cx)));
    }
    out.push(Item::new("引用", "Quote", Some("text_quote"), |v: &mut WriterView, _, cx| v.set_block_style(BlockKind::Quote, cx)));
    out.push(Item::new("代码", "Code", Some("code"), |v: &mut WriterView, _, cx| v.set_block_style(BlockKind::Code { lang: "plaintext".into(), caption: None, wrap: false }, cx)));
    fixed(out)
}

fn heading(id: &'static str, zh: &'static str, en: &'static str, level: Option<u8>) -> C {
    C::new(id, zh, en, level.map_or("text_paragraph", crate::fluent::heading_icon), move |v, _, cx| v.set_heading(level, cx))
}

pub fn ribbon() -> Rc<Ribbon<WriterView>> { crate::ribbon::shared(build) }

fn build() -> Ribbon<WriterView> {
    let home = tab("tab-start", "开始", "Home", vec![
        group("剪贴板", "Clipboard", "clipboard_paste", vec![
            Ctl::Big(C::new("rb-paste", "粘贴", "Paste", "clipboard_paste", |v, _, cx| v.paste(cx)).keys("⌘V")),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-cut", "剪切", "Cut", "cut", |v, _, cx| v.cut(cx)).keys("⌘X")),
                Ctl::Small(C::new("rb-copy", "复制", "Copy", "copy", |v, _, cx| v.copy(cx)).keys("⌘C")),
                // M9: lit while the brush holds copied format — clearer
                // affordance for the sticky (double-click) state.
                Ctl::Small(C::click("rb-brush", "格式刷", "Format painter", "paint_brush", |v, n, _, cx| v.copy_format(n >= 2, cx)).on(|v| v.brush_active())),
            ]),
        ]),
        group("字体", "Font", "text_font", vec![Ctl::Col(vec![
            Ctl::Row(vec![
                Ctl::Combo { id: "rb-font-name", width: 110., value: Rc::new(|v: &WriterView| v.font_value()), items: fixed(crate::fonts::NAMES.iter().map(|&n| Item::text(n, None, move |v: &mut WriterView, _, cx| v.set_font_name(n, cx)).font(crate::fonts::family(n).unwrap_or(n))).collect()) },
                Ctl::Combo { id: "rb-font-size", width: 52., value: Rc::new(|v: &WriterView| v.size_value()), items: font_sizes() },
                Ctl::Icon(C::new("rb-grow", "增大字号", "Grow font", "font_increase", |v, _, cx| v.grow_font(2., cx))),
                Ctl::Icon(C::new("rb-shrink", "减小字号", "Shrink font", "font_decrease", |v, _, cx| v.grow_font(-2., cx))),
                Ctl::Icon(C::new("rb-clear", "清除格式", "Clear formatting", "text_clear_formatting", |v, _, cx| v.clear_format(cx))),
                Ctl::Menu { cmd: C::new("rb-case", "更改大小写", "Change case", "text_case_title", |v, _, cx| v.open_ribbon_menu("rb-case", cx)), items: fixed(vec![
                    Item::new("句首字母大写", "Sentence case", None, |v: &mut WriterView, _, cx| v.change_case(CaseChange::Sentence, cx)),
                    Item::new("全部小写", "lowercase", None, |v: &mut WriterView, _, cx| v.change_case(CaseChange::Lower, cx)),
                    Item::new("全部大写", "UPPERCASE", None, |v: &mut WriterView, _, cx| v.change_case(CaseChange::Upper, cx)),
                    Item::new("每个单词首字母大写", "Capitalize Each Word", None, |v: &mut WriterView, _, cx| v.change_case(CaseChange::Title, cx)),
                    Item::new("切换大小写", "tOGGLE cASE", None, |v: &mut WriterView, _, cx| v.change_case(CaseChange::Toggle, cx)),
                    Item::new("半角", "Half-width", None, |v: &mut WriterView, _, cx| v.change_case(CaseChange::HalfWidth, cx)),
                    Item::new("全角", "Full-width", None, |v: &mut WriterView, _, cx| v.change_case(CaseChange::FullWidth, cx)),
                ]), big: false },
                Ctl::Icon(C::new("rb-font", "字体…", "Font…", "text_font", |v, w, cx| v.open_font_dialog(w, cx))),
            ]),
            Ctl::Row(vec![
                Ctl::Icon(C::new("rb-b", "加粗", "Bold", "text_bold", |v, _, cx| v.bold(cx)).keys("⌘B").on(|v| v.caret_marks().bold)),
                Ctl::Icon(C::new("rb-i", "倾斜", "Italic", "text_italic", |v, _, cx| v.italic(cx)).keys("⌘I").on(|v| v.caret_marks().italic)),
                Ctl::Icon(C::new("rb-u", "下划线", "Underline", "text_underline", |v, _, cx| v.underline(cx)).keys("⌘U").on(|v| v.caret_marks().underline)),
                Ctl::Icon(C::new("rb-s", "删除线", "Strikethrough", "text_strikethrough", |v, _, cx| v.strike(cx)).on(|v| v.caret_marks().strike)),
                Ctl::Icon(C::new("rb-sup", "上标", "Superscript", "text_superscript", |v, _, cx| { v.set_vert(Some(Vert::Superscript), cx); v.apply_brush(cx) })),
                Ctl::Icon(C::new("rb-sub", "下标", "Subscript", "text_subscript", |v, _, cx| { v.set_vert(Some(Vert::Subscript), cx); v.apply_brush(cx) })),
                Ctl::Menu { cmd: C::new("rb-color", "字体颜色", "Font color", "text_color", |v, _, cx| { let c = v.fmt.font_color; v.set_font_color(Some(c), cx) }), items: font_colors(), big: false },
                Ctl::Menu { cmd: C::new("rb-hl", "突出显示", "Highlight", "highlight", |v, _, cx| { let c = v.fmt.highlight; v.set_highlight(Some(c), cx) }), items: named_swatches(&crate::palette::BG_COLORS, crate::palette::bg_color, ("无颜色", "No color"), |v, c, cx| v.set_highlight(c, cx)), big: false },
                Ctl::Menu { cmd: C::new("rb-char-spacing", "字符间距", "Character spacing", "text_t", |v, _, cx| v.open_ribbon_menu("rb-char-spacing", cx)), items: fixed(vec![
                    Item::new("标准", "Normal", None, |v: &mut WriterView, _, cx| v.set_char_spacing(None, cx)),
                    Item::new("加宽 1 磅", "Expanded 1 pt", None, |v: &mut WriterView, _, cx| v.set_char_spacing(Some(1.), cx)),
                    Item::new("加宽 2 磅", "Expanded 2 pt", None, |v: &mut WriterView, _, cx| v.set_char_spacing(Some(2.), cx)),
                    Item::new("紧缩 0.5 磅", "Condensed 0.5 pt", None, |v: &mut WriterView, _, cx| v.set_char_spacing(Some(-0.5), cx)),
                    Item::new("紧缩 1 磅", "Condensed 1 pt", None, |v: &mut WriterView, _, cx| v.set_char_spacing(Some(-1.), cx)),
                    Item::new("其他间距…", "More spacing…", Some("settings"), |v: &mut WriterView, w, cx| v.open_char_spacing_dialog(w, cx)),
                ]), big: false },
                Ctl::Menu { cmd: C::new("rb-cjk", "中文版式", "Asian layout", "text_case_title", |v, _, cx| v.open_ribbon_menu("rb-cjk", cx)), items: fixed(vec![
                    Item::new("拼音指南…", "Phonetic guide…", None, |v: &mut WriterView, w, cx| v.open_ruby_dialog(w, cx)),
                    Item::new("带圈字符…", "Enclose characters…", None, |v: &mut WriterView, w, cx| v.open_enclose_dialog(w, cx)),
                    Item::new("双行合一", "Two lines in one", None, |v: &mut WriterView, _, cx| v.toggle_combine(cx)),
                    Item::new("清除中文版式", "Clear Asian layout", Some("text_clear_formatting"), |v: &mut WriterView, _, cx| v.clear_east_asian(cx)),
                ]), big: false },
            ]),
        ])]),
        group("段落", "Paragraph", "text_paragraph", vec![Ctl::Col(vec![
            Ctl::Row(vec![
                Ctl::Icon(C::new("rb-bullet", "项目符号", "Bullets", "text_bullet_list_ltr", |v, _, cx| v.set_list(0, cx))),
                Ctl::Menu { cmd: C::new("rb-num", "编号", "Numbering", "text_number_list_ltr", |v, _, cx| v.set_list(1, cx)), items: fixed(vec![
                    Item::new("继续编号", "Continue numbering", Some("text_number_list_ltr"), |v: &mut WriterView, _, cx| v.continue_numbering(cx)),
                    Item::new("重新开始编号", "Restart numbering", Some("text_number_format"), |v: &mut WriterView, _, cx| v.restart_numbering(cx)),
                ]), big: false },
                Ctl::Icon(C::new("rb-multi", "多级列表", "Multilevel list", "text_bullet_list_square", |v, _, cx| v.set_list(3, cx))),
                Ctl::Icon(C::new("rb-todo", "待办", "Checklist", "checkmark_square", |v, _, cx| v.set_list(2, cx))),
                Ctl::Icon(C::new("rb-out", "减少缩进", "Decrease indent", "text_indent_decrease_ltr", |v, _, cx| v.indent(true, cx))),
                Ctl::Icon(C::new("rb-in", "增加缩进", "Increase indent", "text_indent_increase_ltr", |v, _, cx| v.indent(false, cx))),
                Ctl::Menu { cmd: C::new("rb-para-border", "段落边框", "Paragraph borders", "border_outside", |v, _, cx| v.open_ribbon_menu("rb-para-border", cx)), items: para_borders(), big: false },
                Ctl::Icon(C::new("rb-tabs", "制表位…", "Tabs…", "arrow_right", |v, w, cx| v.open_tabs_dialog(w, cx))),
            ]),
            Ctl::Row(vec![
                Ctl::Icon(C::new("rb-al", "左对齐", "Align left", "text_align_left", |v, _, cx| v.align_selection(Align::Left, cx))),
                Ctl::Icon(C::new("rb-ac", "居中", "Center", "text_align_center", |v, _, cx| v.align_selection(Align::Center, cx))),
                Ctl::Icon(C::new("rb-ar", "右对齐", "Align right", "text_align_right", |v, _, cx| v.align_selection(Align::Right, cx))),
                Ctl::Icon(C::new("rb-aj", "两端对齐", "Justify", "text_align_justify", |v, _, cx| v.align_selection(Align::Justify, cx))),
                Ctl::Menu { cmd: C::new("rb-spacing", "行距", "Line spacing", "text_wrap", |v, _, cx| v.open_ribbon_menu("rb-spacing", cx)), items: line_spacings(), big: false },
                Ctl::Menu { cmd: C::new("rb-shade", "底纹", "Shading", "color", |v, _, cx| { let c = v.fmt.shading; v.set_shading(Some(c), cx) }), items: named_swatches(&crate::palette::CELL_BG_COLORS, crate::palette::bg_swatch, ("无填充", "No fill"), |v, c, cx| v.set_shading(c, cx)), big: false },
                Ctl::Icon(C::new("rb-para", "段落设置", "Paragraph settings", "settings", |v, w, cx| v.open_para_dialog(w, cx))),
            ]),
        ])]),
        group("样式", "Styles", "text_header_1", vec![
            Ctl::Big(heading("rb-p", "正文", "Normal", None)),
            Ctl::Big(heading("rb-h1", "标题 1", "Heading 1", Some(1))),
            Ctl::Big(heading("rb-h2", "标题 2", "Heading 2", Some(2))),
            Ctl::Big(heading("rb-h3", "标题 3", "Heading 3", Some(3))),
            Ctl::Menu { cmd: C::new("rb-styles", "更多样式", "More styles", "text_paragraph", |v, _, cx| v.open_ribbon_menu("rb-styles", cx)), items: styles(), big: true },
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-styles-pane", "样式窗格", "Styles pane", "panel_left", |v, _, cx| v.toggle_styles_pane(cx))),
                Ctl::Small(C::new("rb-style-new", "新建样式…", "New style…", "add", |v, w, cx| v.open_style_dialog(None, w, cx))),
                Ctl::Small(C::new("rb-style-modify", "修改样式…", "Modify style…", "edit", |v, w, cx| { let id = v.current_style().unwrap_or_else(|| "Normal".into()); v.open_style_dialog(Some(id), w, cx) })),
            ]),
        ]),
        group("编辑", "Editing", "search", vec![
            Ctl::Big(C::new("rb-find", "查找替换", "Find & replace", "search", |v, w, cx| v.open_find(w, cx)).keys("⌘F")),
            Ctl::Col(vec![Ctl::Small(C::new("rb-all", "全选", "Select all", "select_all_on", |v, _, cx| v.select_all(cx)))]),
        ]),
    ]);
    let insert = tab("tab-insert", "插入", "Insert", vec![
        group("表格", "Tables", "table", vec![Ctl::Big(C::new("rb-table", "表格", "Table", "table", |v, w, cx| v.open_table_dialog(w, cx)))]),
        group("插图", "Illustrations", "image", vec![
            Ctl::Big(C::new("rb-img", "图片", "Picture", "image", |v, w, cx| v.pick_image(w, cx))),
            Ctl::Big(C::new("rb-eq", "公式", "Equation", "math_formula", |v, w, cx| v.open_equation_dialog(w, cx))),
            Ctl::Menu { cmd: C::new("rb-shapes", "形状", "Shapes", "shapes", |v, _, cx| v.open_ribbon_menu("rb-shapes", cx)), items: shape_gallery(|v, s, cx| v.insert_shape(s, cx)), big: true },
            Ctl::Menu { cmd: C::new("rb-chart", "图表", "Chart", "chart_multiple", |v, _, cx| v.open_ribbon_menu("rb-chart", cx)), items: chart_kinds(|v, k, cx| v.insert_chart(k, cx)), big: true },
            Ctl::Big(C::new("rb-tbox", "文本框", "Text box", "text_box_settings", |v, _, cx| v.insert_textbox(cx))),
            Ctl::Menu { cmd: C::new("rb-drop-cap", "首字下沉", "Drop cap", "text_case_title", |v, _, cx| v.open_ribbon_menu("rb-drop-cap", cx)), items: fixed(vec![
                Item::new("无", "None", Some("dismiss"), |v: &mut WriterView, _, cx| v.set_drop_cap(None, cx)),
                Item::new("下沉", "Dropped", Some("text_case_title"), |v: &mut WriterView, _, cx| v.set_drop_cap(Some(crate::model::DropCap { lines: 3, margin: false, font: None, distance: 0. }), cx)),
                Item::new("悬挂", "In margin", Some("text_case_title"), |v: &mut WriterView, _, cx| v.set_drop_cap(Some(crate::model::DropCap { lines: 3, margin: true, font: None, distance: 0. }), cx)),
                Item::new("首字下沉选项…", "Drop cap options…", Some("settings"), |v: &mut WriterView, w, cx| v.open_drop_cap_dialog(w, cx)),
            ]), big: true },
            Ctl::Menu { cmd: C::new("rb-word-art", "艺术字", "Word art", "text_font", |v, w, cx| v.word_art(0, w, cx)), items: fixed(vec![
                Item::new("蓝色阴影", "Blue shadow", None, |v: &mut WriterView, w, cx| v.word_art(0, w, cx)),
                Item::new("蓝色轮廓", "Blue outline", None, |v: &mut WriterView, w, cx| v.word_art(1, w, cx)),
                Item::new("橙色描边阴影", "Orange outline & shadow", None, |v: &mut WriterView, w, cx| v.word_art(2, w, cx)),
                Item::new("增大艺术字", "Larger art text", None, |v: &mut WriterView, _, cx| v.word_art_size(4., cx)),
                Item::new("缩小艺术字", "Smaller art text", None, |v: &mut WriterView, _, cx| v.word_art_size(-4., cx)),
            ]), big: true },
            Ctl::Menu {cmd:C::new("rb-word-art-effects","艺术字效果","Text effects","text_font",|v,_,cx|v.word_art_warp(crate::model::WordArtWarp::Wave,cx)),items:fixed(vec![
                Item::new("无变形","No warp",None,|v:&mut WriterView,_,cx|v.word_art_warp(crate::model::WordArtWarp::None,cx)),
                Item::new("上弯文字","Curve up",None,|v:&mut WriterView,_,cx|v.word_art_warp(crate::model::WordArtWarp::CurveUp,cx)),
                Item::new("下弯文字","Curve down",None,|v:&mut WriterView,_,cx|v.word_art_warp(crate::model::WordArtWarp::CurveDown,cx)),
                Item::new("波浪文字","Wave",None,|v:&mut WriterView,_,cx|v.word_art_warp(crate::model::WordArtWarp::Wave,cx)),
                Item::new("膨胀文字","Inflate",None,|v:&mut WriterView,_,cx|v.word_art_warp(crate::model::WordArtWarp::Inflate,cx)),
                Item::new("收缩文字","Deflate",None,|v:&mut WriterView,_,cx|v.word_art_warp(crate::model::WordArtWarp::Deflate,cx)),
                Item::new("增加变形","More warp",None,|v:&mut WriterView,_,cx|v.word_art_bend(0.025,cx)),
                Item::new("减少变形","Less warp",None,|v:&mut WriterView,_,cx|v.word_art_bend(-0.025,cx)),
                Item::new("切换渐变","Toggle gradient",None,|v:&mut WriterView,_,cx|v.word_art_effect(0,cx)),
                Item::new("切换辉光","Toggle glow",None,|v:&mut WriterView,_,cx|v.word_art_effect(1,cx)),
                Item::new("切换倒影","Toggle reflection",None,|v:&mut WriterView,_,cx|v.word_art_effect(2,cx)),
            ]),big:true},
        ]),
        group("页", "Pages", "document_page_break", vec![
            Ctl::Big(C::new("rb-break", "分页", "Page break", "document_page_break", |v, w, cx| v.send_command(DocCommand::InsertPageBreak, w, cx))),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-div", "分隔线", "Divider", "line_horizontal_1", |v, _, cx| v.insert_divider(cx))),
                Ctl::Small(C::new("rb-toc", "目录", "Table of contents", "text_bullet_list_square", |v, w, cx| v.open_toc_level(w, cx))),
            ]),
        ]),
        group("页眉和页脚", "Header & footer", "document_header", vec![
            Ctl::Big(C::new("rb-header", "页眉", "Header", "document_header", |v, w, cx| v.open_header_footer(w, cx))),
            Ctl::Big(C::new("rb-footer", "页脚", "Footer", "document_footer", |v, w, cx| v.open_header_footer(w, cx))),
            Ctl::Big(C::new("rb-page-no", "页码", "Page number", "number_symbol", |v, _, cx| v.toggle_page_number(cx))),
        ]),
        group("链接与批注", "Links & comments", "link", vec![
            Ctl::Big(C::new("rb-link", "超链接", "Link", "link", |v, w, cx| v.open_link_dialog(w, cx))),
            Ctl::Big(C::new("rb-bookmark", "书签", "Bookmark", "book_open", |v, w, cx| v.open_bookmark_dialog(w, cx))),
            Ctl::Big(C::new("rb-comment", "批注", "Comment", "comment", |v, w, cx| v.open_comment_dialog(w, cx))),
            Ctl::Big(C::new("rb-date", "日期", "Date", "calendar_ltr", |v, _, cx| v.insert_date(cx))),
        ]),
        group("符号", "Symbols", "number_symbol", vec![
            Ctl::Big(C::new("rb-symbol", "符号", "Symbol", "number_symbol", |v, w, cx| v.open_symbol_dialog(w, cx))),
        ]),
    ]);
    let layout = tab("tab-layout", "页面布局", "Layout", vec![
        group("页面设置", "Page setup", "document_margins", vec![
            Ctl::Big(C::new("rb-margins", "页边距", "Margins", "document_margins", |v, w, cx| v.open_page_setup(w, cx))),
            Ctl::Big(C::new("rb-orient", "纸张方向", "Orientation", "orientation", |v, _, cx| v.toggle_orientation(cx))),
            Ctl::Big(C::new("rb-paper", "纸张大小", "Size", "document", |v, w, cx| v.open_page_setup(w, cx))),
            Ctl::Col(vec![Ctl::Small(C::new("rb-page-setup", "页面设置…", "Page setup…", "settings", |v, w, cx| v.open_page_setup(w, cx)))]),
        ]),
        group("分隔符", "Breaks", "document_page_break", vec![
            Ctl::Big(C::new("rb-lay-break", "分页符", "Page break", "document_page_break", |v, w, cx| v.send_command(DocCommand::InsertPageBreak, w, cx))),
            Ctl::Big(C::new("rb-section", "分节符（下一页）", "Section break (next page)", "document_page_break", |v, _, cx| v.insert_section_break(cx))),
        ]),
        group("分栏", "Columns", "panel_left", vec![
            Ctl::Menu { cmd: C::new("rb-columns", "分栏", "Columns", "panel_left", |v, _, cx| v.open_ribbon_menu("rb-columns", cx)), items: column_menu(), big: true },
        ]),
        group("页面背景", "Page background", "paint_brush", vec![
            Ctl::Menu { cmd: C::new("rb-page-color", "页面颜色", "Page color", "paint_brush", |v, _, cx| v.open_ribbon_menu("rb-page-color", cx)), items: palette(Some(("无颜色", "No color")), |v: &mut WriterView, c, _, cx| v.set_page_color(c, cx)), big: true },
            Ctl::Menu { cmd: C::new("rb-watermark", "水印", "Watermark", "text_t", |v, _, cx| v.open_ribbon_menu("rb-watermark", cx)), items: watermark_menu(), big: true },
            Ctl::Big(C::new("rb-page-borders", "页面边框", "Page borders", "border_outside", |v, w, cx| v.open_page_borders(w, cx))),
        ]),
        group("当前", "Current", "document", vec![Ctl::Custom { width: 160., shows: Rc::new(|v: &WriterView| v.page_setup().summary()), render: Rc::new(|v: &WriterView, _, _| div().w(px(160.)).text_size(px(11.)).line_height(px(15.)).text_color(crate::fluent::text_secondary()).child(v.page_setup().summary()).into_any_element()) }]),
    ]);
    let refs = tab("tab-references", "引用", "References", vec![
        group("目录", "Table of contents", "text_bullet_list_square", vec![
            Ctl::Big(C::new("rb-ref-toc", "插入目录", "Insert TOC", "text_bullet_list_square", |v, w, cx| v.open_toc_level(w, cx))),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-ref-update", "更新目录", "Update TOC", "arrow_rotate_clockwise", |v, _, cx| v.update_toc(cx))),
                Ctl::Small(C::new("rb-ref-nav", "目录窗格", "Navigation pane", "navigation", |v, _, cx| v.toggle_nav(cx))),
            ]),
        ]),
        group("标题级别", "Heading level", "text_header_1", vec![Ctl::Col(vec![
            Ctl::Row(vec![Ctl::Small(heading("rb-lv1", "1 级", "Level 1", Some(1))), Ctl::Small(heading("rb-lv2", "2 级", "Level 2", Some(2)))]),
            Ctl::Row(vec![Ctl::Small(heading("rb-lv3", "3 级", "Level 3", Some(3))), Ctl::Small(heading("rb-lv0", "正文", "Body", None))]),
        ])]),
        group("脚注", "Footnotes", "text_superscript", vec![
            Ctl::Big(C::new("rb-footnote", "插入脚注", "Insert footnote", "text_superscript", |v, _, cx| v.insert_note(false, cx))),
            Ctl::Big(C::new("rb-endnote", "插入尾注", "Insert endnote", "document_footer", |v, _, cx| v.insert_note(true, cx))),
        ]),
        group("题注", "Captions", "image", vec![
            Ctl::Big(C::new("rb-caption-ins", "插入题注", "Insert caption", "text_number_format", |v, w, cx| v.open_caption_x_dialog(w, cx))),
            Ctl::Big(C::new("rb-caption", "图片题注", "Picture caption", "image", |v, w, cx| v.open_caption_dialog(w, cx))),
        ]),
        group("交叉引用", "Cross-reference", "link", vec![
            Ctl::Big(C::new("rb-crossref", "交叉引用", "Cross-reference", "link", |v, w, cx| v.open_crossref_dialog(w, cx))),
            Ctl::Big(C::new("rb-update-fields", "更新域", "Update fields", "arrow_sync", |v, w, cx| v.update_all_fields(w, cx))),
        ]),
        group("索引", "Index", "text_bullet_list_ltr", vec![
            Ctl::Big(C::new("rb-index-mark", "标记索引项", "Mark entry", "highlight", |v, w, cx| v.open_mark_index_dialog(w, cx))),
            Ctl::Big(C::new("rb-index-insert", "插入索引", "Insert index", "text_bullet_list_ltr", |v, w, cx| v.open_insert_index_dialog(w, cx))),
        ]),
    ]);
    let fields: crate::ribbon::Items<WriterView> = std::rc::Rc::new(|v: &WriterView| v.merge.as_ref().map(|m| m.data.headers.iter().map(|h| { let h = h.clone(); Item::text(h.clone(), None, move |v: &mut WriterView, _, cx| v.insert_merge_field(&h, cx)) }).collect()).unwrap_or_default());
    let mail = tab("tab-mailings", "邮件", "Mailings", vec![
        group("开始邮件合并", "Start mail merge", "folder_open", vec![Ctl::Big(C::new("rb-mm-source", "选择数据源…", "Select recipients…", "folder_open", |v, w, cx| v.pick_merge_source(w, cx)))]),
        group("编写和插入域", "Write & insert fields", "code", vec![Ctl::Menu { cmd: C::new("rb-mm-field", "插入合并域", "Insert merge field", "code", |v, _, cx| if v.merge.is_some() { v.open_ribbon_menu("rb-mm-field", cx) } else { v.toast(crate::settings::tr("请先选择数据源", "Choose a data source first")); cx.notify(); }), items: fields, big: true }]),
        group("预览结果", "Preview results", "eye", vec![
            Ctl::Big(C::new("rb-mm-preview", "预览结果", "Preview results", "eye", |v, _, cx| v.toggle_merge_preview(cx)).on(|v: &WriterView| v.merge.as_ref().is_some_and(|m| m.preview))),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-mm-prev", "上一条", "Previous record", "position_backward", |v, _, cx| v.merge_step(-1, cx))),
                Ctl::Small(C::new("rb-mm-next", "下一条", "Next record", "position_forward", |v, _, cx| v.merge_step(1, cx))),
                Ctl::Custom { width: 72., shows: Rc::new(|v: &WriterView| v.merge_label()), render: std::rc::Rc::new(|v: &WriterView, _, _| div().h(px(22.)).px(px(6.)).flex().items_center().text_size(px(11.)).text_color(crate::fluent::text_secondary()).child(v.merge_label()).into_any_element()) },
            ]),
        ]),
        group("完成", "Finish", "document_text", vec![Ctl::Big(C::new("rb-mm-finish", "合并到新文档…", "Merge to new document…", "document_text", |v, w, cx| v.finish_merge(w, cx)))]),
    ]);
    let review = tab("tab-review", "审阅", "Review", vec![
        group("批注", "Comments", "comment", vec![
            Ctl::Big(C::new("rb-rv-new", "新建批注", "New comment", "comment", |v, w, cx| v.open_comment_dialog(w, cx))),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-rv-del", "删除批注", "Delete", "delete", |v, _, cx| v.delete_comment_at_caret(cx))),
                Ctl::Small(C::new("rb-rv-prev", "上一条", "Previous", "chevron_up", |v, _, cx| v.step_comment(false, cx))),
                Ctl::Small(C::new("rb-rv-next", "下一条", "Next", "chevron_down", |v, _, cx| v.step_comment(true, cx))),
            ]),
            Ctl::Big(C::new("rb-rv-show", "显示批注", "Show comments", "eye", |v, _, cx| v.toggle_comments(cx))),
        ]),
        group("修订", "Changes", "edit", vec![
            Ctl::Big(C::new("rb-rv-pane", "修订窗格", "Review pane", "panel_left", |v, _, cx| { v.review_visible = !v.review_visible; cx.notify(); }).on(|v| v.review_visible)),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-rv-acc", "接受修订", "Accept change", "checkmark", |v, window, cx| { v.review_at_caret(true, cx); window.focus(&v.focus); })),
                Ctl::Small(C::new("rb-rv-rej", "拒绝修订", "Reject change", "dismiss", |v, window, cx| { v.review_at_caret(false, cx); window.focus(&v.focus); })),
            ]),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-rv-accall", "全部接受", "Accept all", "checkmark_square", |v, window, cx| { v.review_all(true, cx); window.focus(&v.focus); })),
                Ctl::Small(C::new("rb-rv-rejall", "全部拒绝", "Reject all", "dismiss", |v, window, cx| { v.review_all(false, cx); window.focus(&v.focus); })),
            ]),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-rv-accsel", "接受所选", "Accept selection", "checkmark", |v, window, cx| { v.review_selection(true, cx); window.focus(&v.focus); })),
                Ctl::Small(C::new("rb-rv-rejsel", "拒绝所选", "Reject selection", "dismiss", |v, window, cx| { v.review_selection(false, cx); window.focus(&v.focus); })),
            ]),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-rv-tprev", "上一条修订", "Previous change", "chevron_up", |v, window, cx| { v.step_tracked(false, cx); window.focus(&v.focus); })),
                Ctl::Small(C::new("rb-rv-tnext", "下一条修订", "Next change", "chevron_down", |v, window, cx| { v.step_tracked(true, cx); window.focus(&v.focus); })),
            ]),
        ]),
        group("修订设置", "Tracking", "edit", vec![
            Ctl::Big(C::new("rb-rv-track", "跟踪修订", "Track changes", "edit", |v, w, cx| v.toggle_tracking(w, cx)).on(|v| v.core.doc.tracking.enabled)),
            Ctl::Small(C::new("rb-rv-author", "修订作者…", "Review author…", "text_font", |v, w, cx| v.open_tracking_author(w, cx))),
        ]),
        // 拼写检查 (F7) and 输入时检查拼写 first, as in the other components.
        group("校对", "Proofing", "text_t", crate::spell::ribbon_group::<WriterView>("rb-rv-spell", "rb-rv-spell-live").ctls.into_iter().chain([
            Ctl::Big(C::new("rb-word-count", "字数统计", "Word count", "text_t", |v, w, cx| v.open_word_count(w, cx))),
            Ctl::Big(C::new("rb-autocorrect", "自动更正选项", "AutoCorrect options", "checkmark", |v, w, cx| v.open_autocorrect_dialog(w, cx))),
        ]).collect()),
        group("比较", "Compare", "copy", vec![Ctl::Big(C::new("rb-compare", "比较文档…", "Compare documents…", "copy", |v, w, cx| v.pick_compare(w, cx)))]),
    ]);
    let view = tab("tab-view", "视图", "View", vec![
        group("显示", "Show", "eye", vec![
            Ctl::Big(C::new("rb-vw-nav", "导航窗格", "Navigation", "panel_left", |v, _, cx| v.toggle_nav(cx))),
            Ctl::Big(C::new("rb-vw-marks", "编辑标记", "Formatting marks", "text_paragraph", |v, _, cx| v.toggle_format_marks(cx))),
            Ctl::Big(C::new("rb-vw-ruler", "标尺", "Ruler", "document_margins", |v, _, cx| v.toggle_ruler(cx))),
            Ctl::Big(C::new("rb-vw-outline", "大纲视图", "Outline", "text_bullet_list_square", |v, _, cx| v.toggle_outline(cx)).on(|v: &WriterView| v.outline.open)),
            Ctl::Big(C::new("rb-vw-comments", "批注", "Comments", "comment", |v, _, cx| v.toggle_comments(cx))),
        ]),
        group("缩放", "Zoom", "zoom_in", vec![
            Ctl::Big(C::new("rb-zoom-100", "100%", "100%", "page_fit", |v, _, cx| v.set_zoom(1.0, cx))),
            Ctl::Big(C::new("rb-zoom-width", "页宽", "Page width", "document_one_page", |v, _, cx| v.set_zoom(0., cx))),
            Ctl::Col(vec![
                Ctl::Small(C::new("rb-zoom-in", "放大", "Zoom in", "zoom_in", |v, _, cx| v.step_zoom(0.1, cx))),
                Ctl::Small(C::new("rb-zoom-out", "缩小", "Zoom out", "zoom_out", |v, _, cx| v.step_zoom(-0.1, cx))),
            ]),
        ]),
        group("打印", "Print", "print", vec![
            Ctl::Big(C::new("rb-print-preview", "打印预览", "Print preview", "print", |_, _, cx| cx.emit(crate::office::DocViewEvent::PrintPreview)).keys("⌘P")),
        ]),
    ]);
    Ribbon {
        family: Family::Writer,
        tabs: vec![home, insert, layout, refs, review, view, mail, outline_tab(), table_tab(), shape_tab(), chart_tab()],
        file: Rc::new(|_v: &mut WriterView, _, _, cx| cx.emit(DocViewEvent::Backstage)),
        state: |v| &mut v.ribbon,
    }
}

pub fn render_ribbon(view: &mut WriterView, window: &mut Window, cx: &mut Context<WriterView>) -> AnyElement {
    let r = ribbon();
    crate::ribbon::render(&r, view, window, cx)
}
