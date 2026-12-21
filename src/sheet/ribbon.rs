//! 表格's Ribbon: 开始 / 插入 / 公式 / 数据 / 审阅 / 视图.

use super::SheetView;
use crate::ribbon::{Cmd, Ctl, Item, Items, Ribbon, fixed, group, palette, tab};
use pureoffice_sheet::Edges;
use pureoffice_opc::Family;
use pureoffice_opc::chart::ChartKind;
use std::rc::Rc;

type C = Cmd<SheetView>;

fn style(id: &'static str, zh: &'static str, en: &'static str, icon: &'static str, path: &'static str, value: &'static str) -> C {
    C::new(id, zh, en, icon, move |v, _, cx| v.set_style(path, value, cx))
}

fn valign(id: &'static str, zh: &'static str, en: &'static str, icon: &'static str, value: &'static str) -> C {
    style(id, zh, en, icon, "alignment.vertical", value).on(move |v| v.active_style().alignment.unwrap_or_default().vertical.to_string() == value)
}

fn quick(id: &'static str, zh: &'static str, en: &'static str, icon: &'static str, f: &'static str) -> C {
    C::new(id, zh, en, icon, move |v, _, cx| v.quick_function(f, cx))
}

pub fn ribbon() -> Ribbon<SheetView> {
    let bold = C::new("sh-b", "加粗", "Bold", "text_bold", |v, _, cx| v.toggle_style("font.b", |s| s.font.b, cx)).keys("⌘B").on(|v| v.active_style().font.b);
    let italic = C::new("sh-i", "倾斜", "Italic", "text_italic", |v, _, cx| v.toggle_style("font.i", |s| s.font.i, cx)).keys("⌘I").on(|v| v.active_style().font.i);
    let under = C::new("sh-u", "下划线", "Underline", "text_underline", |v, _, cx| v.toggle_style("font.u", |s| s.font.u, cx)).keys("⌘U").on(|v| v.active_style().font.u);
    let strike = C::new("sh-s", "删除线", "Strikethrough", "text_strikethrough", |v, _, cx| v.toggle_style("font.strike", |s| s.font.strike, cx)).on(|v| v.active_style().font.strike);
    let home = tab(
        "sh-tab-home",
        "开始",
        "Home",
        vec![
            group("剪贴板", "Clipboard", "clipboard_paste", vec![
                Ctl::Menu { cmd: C::new("sh-paste", "粘贴", "Paste", "clipboard_paste", |v, _, cx| v.paste(cx)).keys("⌘V"), items: fixed(vec![
                    Item::new("粘贴", "Paste", Some("clipboard_paste"), |v: &mut SheetView, _, cx| v.paste(cx)),
                    Item::new("仅公式", "Formulas only", Some("math_formula"), |v: &mut SheetView, _, cx| v.paste_part(false, true, false, cx)),
                    Item::new("仅数值", "Values only", Some("text_number_format"), |v: &mut SheetView, _, cx| v.paste_part(true, false, false, cx)),
                    Item::new("仅格式", "Formats only", Some("paint_brush"), |v: &mut SheetView, _, cx| v.paste_part(false, false, true, cx)),
                ]), big: true },
                Ctl::Col(vec![Ctl::Small(C::new("sh-cut", "剪切", "Cut", "cut", |v, _, cx| v.copy(true, cx)).keys("⌘X")), Ctl::Small(C::new("sh-copy", "复制", "Copy", "copy", |v, _, cx| v.copy(false, cx)).keys("⌘C"))]),
            ]),
            group("字体", "Font", "text_font", vec![Ctl::Col(vec![
                Ctl::Row(vec![
                    Ctl::Combo { id: "sh-font", width: 110., value: Rc::new(|v: &SheetView| v.active_font()), items: fixed(crate::fonts::NAMES.iter().map(|&n| Item::new(n, n, None, move |v: &mut SheetView, _, cx| v.set_font_name(n, cx)).font(crate::fonts::family(n).unwrap_or(n))).collect()) },
                    Ctl::Combo { id: "sh-size", width: 48., value: Rc::new(|v: &SheetView| { let s = v.active_style().font.sz; if s > 0 { s.to_string() } else { "11".into() } }), items: fixed(crate::fonts::SIZES.iter().map(|&l| Item::new(l, l, None, move |v: &mut SheetView, _, cx| v.set_style("font.size", l, cx))).collect()) },
                    Ctl::Icon(C::new("sh-grow", "增大字号", "Increase font size", "font_increase", |v, _, cx| v.set_style("font.size_delta", "1", cx))),
                    Ctl::Icon(C::new("sh-shrink", "减小字号", "Decrease font size", "font_decrease", |v, _, cx| v.set_style("font.size_delta", "-1", cx))),
                ]),
                Ctl::Row(vec![
                    Ctl::Icon(bold), Ctl::Icon(italic), Ctl::Icon(under), Ctl::Icon(strike),
                    Ctl::Menu { cmd: C::new("sh-border", "边框", "Borders", "border_all", |v, _, cx| v.border(Edges::All, "thin", cx)), items: borders(), big: false },
                    Ctl::Menu { cmd: C::new("sh-fill", "填充颜色", "Fill color", "highlight", |v, _, cx| { let c = v.fill_color; v.set_color(true, Some(c), cx) }), items: palette(Some(("无填充", "No fill")), |v: &mut SheetView, c, _, cx| v.set_color(true, c, cx)), big: false },
                    Ctl::Menu { cmd: C::new("sh-color", "字体颜色", "Font color", "text_color", |v, _, cx| { let c = v.font_color; v.set_color(false, Some(c), cx) }), items: palette(Some(("自动", "Automatic")), |v: &mut SheetView, c, _, cx| v.set_color(false, c, cx)), big: false },
                ]),
            ])]),
            group("对齐方式", "Alignment", "text_align_center", vec![Ctl::Col(vec![
                Ctl::Row(vec![
                    Ctl::Icon(valign("sh-vt", "顶端对齐", "Top align", "align_top", "top")),
                    Ctl::Icon(valign("sh-vm", "垂直居中", "Middle align", "align_center_horizontal", "center")),
                    Ctl::Icon(valign("sh-vb", "底端对齐", "Bottom align", "align_bottom", "bottom")),
                ]),
                Ctl::Row(vec![
                    Ctl::Icon(style("sh-al", "左对齐", "Align left", "text_align_left", "alignment.horizontal", "left")),
                    Ctl::Icon(style("sh-ac", "居中", "Center", "text_align_center", "alignment.horizontal", "center")),
                    Ctl::Icon(style("sh-ar", "右对齐", "Align right", "text_align_right", "alignment.horizontal", "right")),
                ]),
                Ctl::Row(vec![
                    Ctl::Small(C::new("sh-wrap", "自动换行", "Wrap text", "text_wrap", |v, _, cx| {
                        let on = v.active_style().alignment.is_some_and(|a| a.wrap_text);
                        v.set_style("alignment.wrap_text", if on { "false" } else { "true" }, cx)
                    }).on(|v| v.active_style().alignment.is_some_and(|a| a.wrap_text))),
                ]),
            ]), Ctl::Col(vec![
                Ctl::Small(C::new("sh-merge", "合并居中", "Merge & center", "table_cells_merge", |v, _, cx| v.merge_center(cx))),
                Ctl::Small(C::new("sh-align-more", "对齐设置…", "Alignment settings…", "text_box_settings", |v, w, cx| v.open_format_cells(1, w, cx))),
            ])]),
            group("数字", "Number", "number_symbol", vec![Ctl::Col(vec![
                Ctl::Combo { id: "sh-numfmt", width: 110., value: Rc::new(|v: &SheetView| format_name(&v.active_style().num_fmt).into()), items: fixed(FORMATS.iter().map(|&(zh, en, f)| Item::new(zh, en, None, move |v: &mut SheetView, _, cx| v.set_style("num_fmt", f, cx))).collect()) },
                Ctl::Row(vec![
                    Ctl::Icon(style("sh-cny", "货币", "Currency", "money", "num_fmt", "\"¥\"#,##0.00")),
                    Ctl::Icon(style("sh-pct", "百分比", "Percent", "percent", "num_fmt", "0%")),
                    Ctl::Icon(style("sh-thou", "千位分隔", "Comma style", "text_number_format", "num_fmt", "#,##0.00")),
                ]),
                Ctl::Small(C::new("sh-format-cells", "设置单元格格式…", "Format cells…", "text_number_format", |v, w, cx| v.open_format_cells(0, w, cx)).keys("⌘1")),
            ])]),
            group("样式", "Styles", "table_simple", vec![Ctl::Col(vec![
                Ctl::Menu { cmd: C::new("sh-cf", "条件格式", "Conditional formatting", "table_simple", |v, w, cx| v.open_cf(0, 0, w, cx)), items: cf_items(), big: false },
                Ctl::Small(C::new("sh-cf-manager", "管理规则…", "Manage Rules…", "table_simple", |v, w, cx| v.open_cf_manager(w, cx))),
                Ctl::Small(C::new("sh-cf-clear", "清除规则", "Clear rules", "dismiss", |v, _, cx| v.cf_clear(cx))),
            ])]),
            group("单元格", "Cells", "table", vec![
                Ctl::Col(vec![
                    Ctl::Small(C::new("sh-ins-row", "插入行", "Insert rows", "table_insert_row", |v, _, cx| v.insert_rows(cx))),
                    Ctl::Small(C::new("sh-ins-col", "插入列", "Insert columns", "table_insert_column", |v, _, cx| v.insert_cols(cx))),
                ]),
                Ctl::Col(vec![
                    Ctl::Small(C::new("sh-del-row", "删除行", "Delete rows", "table_delete_row", |v, _, cx| v.delete_rows(cx))),
                    Ctl::Small(C::new("sh-del-col", "删除列", "Delete columns", "table_delete_column", |v, _, cx| v.delete_cols(cx))),
                ]),
                Ctl::Col(vec![
                    Ctl::Menu { cmd: C::new("sh-hide", "隐藏行", "Hide rows", "eye", |v, _, cx| v.hide(true, true, cx)), items: fixed(vec![
                        Item::new("隐藏行", "Hide rows", None, |v: &mut SheetView, _, cx| v.hide(true, true, cx)),
                        Item::new("取消隐藏行", "Unhide rows", None, |v: &mut SheetView, _, cx| v.hide(true, false, cx)),
                        Item::new("隐藏列", "Hide columns", None, |v: &mut SheetView, _, cx| v.hide(false, true, cx)),
                        Item::new("取消隐藏列", "Unhide columns", None, |v: &mut SheetView, _, cx| v.hide(false, false, cx)),
                        Item::new("隐藏工作表", "Hide sheet", None, |v: &mut SheetView, _, cx| { let s = v.sheet(); v.hide_sheet(s, cx) }),
                        Item::new("取消隐藏工作表…", "Unhide sheet…", None, |v: &mut SheetView, w, cx| v.open_unhide(w, cx)),
                    ]), big: false },
                    Ctl::Menu { cmd: C::new("sh-format-menu", "格式", "Format", "table_simple", |v, w, cx| v.open_format_cells(0, w, cx)), items: fixed(vec![
                        Item::new("行高…", "Row height…", None, |v: &mut SheetView, w, cx| v.open_size(true, w, cx)),
                        Item::new("最适合的行高", "AutoFit row height", None, |v: &mut SheetView, w, cx| v.autofit(true, w, cx)),
                        Item::new("列宽…", "Column width…", None, |v: &mut SheetView, w, cx| v.open_size(false, w, cx)),
                        Item::new("最适合的列宽", "AutoFit column width", None, |v: &mut SheetView, w, cx| v.autofit(false, w, cx)),
                        Item::new("重命名工作表", "Rename sheet", None, |v: &mut SheetView, w, cx| { let s = v.sheet(); v.open_rename_sheet(s, w, cx) }),
                        Item::new("移动或复制工作表…", "Move or copy sheet…", None, |v: &mut SheetView, w, cx| { let s = v.sheet(); v.open_move_sheet(s, w, cx) }),
                        Item::new("设置单元格格式…", "Format cells…", Some("text_number_format"), |v: &mut SheetView, w, cx| v.open_format_cells(0, w, cx)),
                    ]), big: false },
                ]),
            ]),
            group("编辑", "Editing", "autosum", vec![
                Ctl::Big(quick("sh-sum", "自动求和", "AutoSum", "autosum", "SUM")),
                Ctl::Col(vec![
                    Ctl::Small(C::new("sh-sort-asc", "升序", "Sort A→Z", "arrow_sort", |v, _, cx| v.sort(false, cx))),
                    Ctl::Small(C::new("sh-clear", "清除格式", "Clear formats", "text_clear_formatting", |v, _, cx| v.clear_format(cx))),
                    Ctl::Small(C::new("sh-find", "查找替换", "Find & replace", "search", |v, w, cx| v.open_find(w, cx)).keys("⌘F")),
                ]),
            ]),
        ],
    );
    let insert = tab("sh-tab-insert", "插入", "Insert", vec![
        group("工作表", "Sheets", "add", vec![
            Ctl::Big(C::new("sh-new-sheet", "新建工作表", "New sheet", "add", |v, _, cx| if v.dlg.is_none(){v.add_sheet(cx)}).enabled(|v|v.dlg.is_none())),
            Ctl::Big(C::new("sh-rename-sheet", "重命名工作表", "Rename sheet", "text_edit_style", |v,w,cx| {let sheet=v.sheet();v.open_rename_sheet(sheet,w,cx)}).enabled(|v|v.dlg.is_none())),
            Ctl::Big(C::new("sh-del-sheet", "删除工作表", "Delete sheet", "delete", |v, _, cx| if v.dlg.is_none(){v.delete_sheet(cx)}).enabled(|v|v.dlg.is_none()&&v.wb.visible_sheets().len() > 1)),
            Ctl::Col(vec![
                Ctl::Small(C::new("sh-move-sheet", "移动或复制…", "Move or copy…", "copy", |v, w, cx| { let s = v.sheet(); v.open_move_sheet(s, w, cx) }).enabled(|v| v.dlg.is_none())),
                Ctl::Small(C::new("sh-hide-sheet", "隐藏工作表", "Hide sheet", "eye", |v, _, cx| { let s = v.sheet(); v.hide_sheet(s, cx) }).enabled(|v| v.dlg.is_none() && v.wb.visible_sheets().len() > 1)),
                Ctl::Small(C::new("sh-unhide-sheet", "取消隐藏…", "Unhide…", "eye", |v, w, cx| v.open_unhide(w, cx)).enabled(|v| v.dlg.is_none() && !v.wb.hidden_sheets().is_empty())),
            ]),
            Ctl::Menu { cmd: C::new("sh-tab-color", "标签颜色", "Tab color", "color", |v, _, cx| { let s = v.sheet(); let c = v.fill_color; v.set_tab_color(s, Some(c), cx) }), items: palette(Some(("无颜色", "No color")), |v: &mut SheetView, c, _, cx| { let s = v.sheet(); v.set_tab_color(s, c, cx) }), big: false },
        ]),
        group("批注", "Comments", "comment", vec![
            Ctl::Big(C::new("sh-comment-insert", "批注", "Comment", "comment", |v, w, cx| v.open_comment(w, cx)).enabled(|v| v.dlg.is_none())),
        ]),
        group("链接", "Links", "link", vec![
            Ctl::Big(C::new("sh-link", "超链接", "Link", "link", |v, w, cx| v.open_link(w, cx)).keys("⌘K").enabled(|v| v.dlg.is_none())),
            Ctl::Col(vec![
                Ctl::Small(C::new("sh-link-open", "打开超链接", "Open link", "share", |v, _, cx| v.open_active_link(cx)).enabled(|v| { let (r, c) = v.cursor(); v.wb.link_at(v.sheet(), r, c).is_some() })),
                Ctl::Small(C::new("sh-link-remove", "取消超链接", "Remove link", "dismiss", |v, _, cx| v.remove_links(cx)).enabled(|v| v.dlg.is_none())),
            ]),
        ]),
        group("分析", "Analysis", "table", vec![
            Ctl::Menu { cmd:C::new("sh-chart", "图表", "Chart", "table", |v,_,cx| v.insert_chart(ChartKind::Column,cx)), items:fixed(vec![
                Item::new("柱形图", "Column", None, |v:&mut SheetView,_,cx| v.insert_chart(ChartKind::Column,cx)),
                Item::new("条形图", "Bar", None, |v:&mut SheetView,_,cx| v.insert_chart(ChartKind::Bar,cx)),
                Item::new("折线图", "Line", None, |v:&mut SheetView,_,cx| v.insert_chart(ChartKind::Line,cx)),
                Item::new("饼图", "Pie", None, |v:&mut SheetView,_,cx| v.insert_chart(ChartKind::Pie,cx)),
                Item::new("组合图", "Combo", None, |v:&mut SheetView,_,cx| v.insert_chart(ChartKind::Combo,cx)),
                Item::new("查看图表", "Show charts", None, |v:&mut SheetView,_,cx| v.show_chart(cx)),
            ]),big:true },
            Ctl::Big(C::new("sh-pivot", "数据透视表", "Pivot table", "table", |v,w,cx|v.open_pivot(w,cx))),
            Ctl::Small(C::new("sh-pivot-edit","编辑透视表","Edit pivot","text_edit_style",|v,w,cx|v.edit_pivot(w,cx)).enabled(|v|v.current_pivot().is_some())),
            Ctl::Small(C::new("sh-chart-edit","图表属性","Chart properties","text_edit_style",|v,w,cx|v.edit_chart(w,cx)).enabled(|v|v.chart_index.is_some())),
        ]),
        group("行和列", "Rows & columns", "table_insert_row", vec![
            Ctl::Big(C::new("sh-ins-row2", "插入行", "Insert rows", "table_insert_row", |v, _, cx| v.insert_rows(cx))),
            Ctl::Big(C::new("sh-ins-col2", "插入列", "Insert columns", "table_insert_column", |v, _, cx| v.insert_cols(cx))),
            Ctl::Col(vec![
                Ctl::Small(C::new("sh-row-height", "行高…", "Row height…", "line_horizontal_1", |v, w, cx| v.open_size(true, w, cx)).enabled(|v| v.dlg.is_none())),
                Ctl::Small(C::new("sh-col-width", "列宽…", "Column width…", "line_thickness", |v, w, cx| v.open_size(false, w, cx)).enabled(|v| v.dlg.is_none())),
            ]),
            Ctl::Col(vec![
                Ctl::Small(C::new("sh-fit-rows", "最适合的行高", "AutoFit row height", "page_fit", |v, w, cx| v.autofit(true, w, cx))),
                Ctl::Small(C::new("sh-fit-cols", "最适合的列宽", "AutoFit column width", "page_fit", |v, w, cx| v.autofit(false, w, cx))),
            ]),
        ]),
    ]);
    let formulas = tab("sh-tab-formulas", "公式", "Formulas", vec![group("函数库", "Function library", "math_formula", vec![
        Ctl::Big(C::new("sh-insert-function", "插入函数", "Insert function", "math_formula", |v, w, cx| v.open_insert_function(w, cx)).keys("⇧F3").enabled(|v| v.dlg.is_none())),
        Ctl::Big(quick("sh-f-sum", "求和", "Sum", "autosum", "SUM")),
        Ctl::Big(quick("sh-f-avg", "平均值", "Average", "calculator", "AVERAGE")),
        Ctl::Big(quick("sh-f-count", "计数", "Count", "number_symbol", "COUNT")),
        Ctl::Big(quick("sh-f-max", "最大值", "Max", "arrow_sort", "MAX")),
        Ctl::Big(quick("sh-f-min", "最小值", "Min", "arrow_sort", "MIN")),
    ]),group("定义名称","Defined names","table",vec![Ctl::Big(C::new("sh-name-manager","名称管理器","Name Manager","table",|v,w,cx|v.open_names(w,cx)))])]);
    let data = tab("sh-tab-data", "数据", "Data", vec![
        group("数据透视表", "Pivot table", "table", vec![Ctl::Big(C::new("sh-pivot-refresh", "刷新透视表", "Refresh pivots", "arrow_sync", |v,w,cx|v.refresh_pivots(w,cx)))]),
        group("排序", "Sort", "arrow_sort", vec![
            Ctl::Big(C::new("sh-asc", "升序", "Sort A→Z", "arrow_sort", |v, _, cx| v.sort(false, cx))),
            Ctl::Big(C::new("sh-desc", "降序", "Sort Z→A", "arrow_sort", |v, _, cx| v.sort(true, cx))),
            Ctl::Big(C::new("sh-sort-custom", "自定义排序", "Custom sort", "arrow_sort", |v, w, cx| v.open_sort(w, cx)).enabled(|v| v.dlg.is_none())),
        ]),
        group("筛选", "Filter", "filter", vec![
            Ctl::Big(C::new("sh-autofilter", "自动筛选", "AutoFilter", "filter", |v, _, cx| v.toggle_filter(cx)).on(|v| v.wb.auto_filter(v.sheet()).is_some())),
            Ctl::Col(vec![
                Ctl::Small(C::new("sh-filter", "按所选值筛选", "Filter by selection", "filter", |v, _, cx| v.filter(cx))),
                Ctl::Small(C::new("sh-filter-clear", "清除筛选", "Clear filter", "dismiss", |v, _, cx| v.clear_filter(cx))),
            ]),
        ]),
        group("数据验证", "Data Validation", "checkmark_square", vec![
            Ctl::Big(C::new("sh-data-validation", "数据验证", "Data Validation", "checkmark_square", |v, w, cx| v.open_data_validation(w, cx))),
            Ctl::Small(C::new("sh-data-validation-clear", "清除验证", "Clear validation", "dismiss", |v, _, cx| v.clear_data_validation(cx))),
        ]),
        group("数据工具", "Data tools", "table", vec![
            Ctl::Big(C::new("sh-split", "分列", "Text to columns", "table_insert_column", |v, w, cx| v.open_split(w, cx)).enabled(|v| v.dlg.is_none())),
            Ctl::Big(C::new("sh-dedupe", "删除重复项", "Remove duplicates", "table_delete_row", |v, w, cx| v.open_dedupe(w, cx)).enabled(|v| v.dlg.is_none())),
        ]),
        group("查找", "Find", "search", vec![Ctl::Big(C::new("sh-find2", "查找替换", "Find & replace", "search", |v, w, cx| v.open_find(w, cx)))]),
    ]);
    let review = tab("sh-tab-review", "审阅", "Review", vec![
        group("批注", "Comments", "comment", vec![
            Ctl::Big(C::new("sh-comment", "新建批注", "New comment", "comment", |v, w, cx| v.open_comment(w, cx)).keys("⇧F2").enabled(|v| v.dlg.is_none())),
            Ctl::Big(C::new("sh-comment-delete", "删除批注", "Delete comment", "delete", |v, _, cx| v.delete_comments(cx)).enabled(|v| v.dlg.is_none())),
            Ctl::Col(vec![
                Ctl::Small(C::new("sh-comment-prev", "上一条批注", "Previous comment", "arrow_up", |v, _, cx| v.next_comment(true, cx))),
                Ctl::Small(C::new("sh-comment-next", "下一条批注", "Next comment", "arrow_down", |v, _, cx| v.next_comment(false, cx))),
                Ctl::Small(C::new("sh-comment-show", "显示所有批注", "Show all comments", "eye", |v, _, cx| { v.show_comments = !v.show_comments; cx.notify() }).on(|v| v.show_comments)),
            ]),
        ]),
    ]);
    let view = tab("sh-tab-view", "视图", "View", vec![
        group("冻结窗格", "Freeze panes", "table_freeze_row", vec![
            Ctl::Big(C::new("sh-freeze-pane", "冻结窗格", "Freeze panes", "table_freeze_row", |v, _, cx| {
                let (r, c) = v.cursor();
                v.freeze(r - 1, c - 1, cx)
            })),
            Ctl::Col(vec![
                Ctl::Small(C::new("sh-freeze-row", "冻结首行", "Freeze top row", "table_freeze_row", |v, _, cx| v.freeze(1, 0, cx))),
                Ctl::Small(C::new("sh-freeze-col", "冻结首列", "Freeze first column", "table_freeze_row", |v, _, cx| v.freeze(0, 1, cx))),
                Ctl::Small(C::new("sh-unfreeze", "取消冻结", "Unfreeze", "dismiss", |v, _, cx| v.freeze(0, 0, cx))),
            ]),
        ]),
        group("显示", "Show", "grid", vec![Ctl::Big(C::new("sh-grid", "网格线", "Gridlines", "grid", |v, _, cx| v.toggle_grid(cx)).on(|v| v.wb.model.get_show_grid_lines(v.sheet()).unwrap_or(true)))]),
        group("缩放", "Zoom", "zoom_in", vec![
            Ctl::Big(C::new("sh-zoom-in", "放大", "Zoom in", "zoom_in", |v, _, cx| v.set_zoom(v.zoom + 0.1, cx))),
            Ctl::Big(C::new("sh-zoom-out", "缩小", "Zoom out", "zoom_out", |v, _, cx| v.set_zoom(v.zoom - 0.1, cx))),
            Ctl::Big(C::new("sh-zoom-100", "100%", "100%", "page_fit", |v, _, cx| v.set_zoom(1., cx))),
        ]),
        group("打印", "Print", "print", vec![
            Ctl::Big(C::new("sh-page-setup", "页面设置", "Page setup", "document_margins", |v, w, cx| v.open_page_setup(w, cx))),
            Ctl::Big(C::new("sh-print-preview", "打印预览", "Print preview", "print", |_, _, cx| cx.emit(crate::office::DocViewEvent::PrintPreview)).keys("⌘P")),
        ]),
    ]);
    Ribbon {
        family: Family::Sheet,
        tabs: vec![home, insert, formulas, data, review, view],
        file: Rc::new(|_v: &mut SheetView, _, _, cx| cx.emit(crate::office::DocViewEvent::Backstage)),
        state: |v| &mut v.ribbon,
    }
}

fn borders() -> Items<SheetView> {
    let b = |zh, en, e: Edges, st: &'static str| Item::new(zh, en, Some("border_all"), move |v: &mut SheetView, _, cx| v.border(e, st, cx));
    fixed(vec![
        b("所有框线", "All borders", Edges::All, "thin"),
        b("外侧框线", "Outside borders", Edges::Outer, "thin"),
        b("粗外侧框线", "Thick outside borders", Edges::Outer, "thick"),
        b("内部框线", "Inside borders", Edges::Inner, "thin"),
        b("上框线", "Top border", Edges::Top, "thin"),
        b("下框线", "Bottom border", Edges::Bottom, "thin"),
        b("粗下框线", "Thick bottom border", Edges::Bottom, "thick"),
        b("双下框线", "Double bottom border", Edges::Bottom, "double"),
        b("左框线", "Left border", Edges::Left, "thin"),
        b("右框线", "Right border", Edges::Right, "thin"),
        b("无框线", "No border", Edges::None, "thin"),
    ])
}

/// 条件格式 menu: highlight presets open the cellIs dialog; color scale and
/// data bar write their rules straight onto the selection.
fn cf_items() -> Items<SheetView> {
    use pureoffice_sheet::calc::cf_types::{CfRuleInput, Cfvo, ColorScaleThreshold, IconThreshold, icon_set_icons};
    use pureoffice_sheet::calc::types::Color;
    let th = |cfvo: Cfvo, c: u32| ColorScaleThreshold { cfvo, color: Color::Rgb(format!("#{c:06X}")) };
    let scale = move |mid: Option<u32>, lo: u32, hi: u32| {
        let mut t = vec![th(Cfvo::Min, lo)];
        if let Some(m) = mid {
            t.push(th(Cfvo::Percent(50.), m));
        }
        t.push(th(Cfvo::Max, hi));
        CfRuleInput::ColorScale { thresholds: t }
    };
    let bar = |c: u32, g: bool| CfRuleInput::DataBar { min: None, max: None, positive_color: Color::Rgb(format!("#{c:06X}")), negative_color: Color::Rgb("#FF0000".into()), is_gradient: g, show_value: true };
    // A built-in icon set at percent stops 0/33/67 (Excel's thirds).
    let icons = |name: &'static str| CfRuleInput::IconSet {
        thresholds: icon_set_icons(name).unwrap_or_default().into_iter().enumerate().map(|(i, (icon, color))| IconThreshold { icon, cfvo: Cfvo::Percent(i as f64 * 33.), color, is_strict: true }).collect(),
        show_value: true,
    };
    fixed(vec![
        Item::new("管理规则…", "Manage Rules…", Some("table_simple"), |v: &mut SheetView, w, cx| v.open_cf_manager(w, cx)),
        Item::new("突出显示单元格规则…", "Highlight Cells Rules…", Some("table_simple"), |v: &mut SheetView, w, cx| v.open_cf(0, 0, w, cx)),
        Item::new("介于…", "Between…", None, |v: &mut SheetView, w, cx| v.open_cf(3, 0, w, cx)),
        Item::new("使用公式…", "Use a formula…", Some("math_formula"), |v: &mut SheetView, w, cx| v.open_cf(6, 0, w, cx)),
        Item::new("绿 - 白 - 红色阶", "Green-white-red scale", None, move |v: &mut SheetView, _, cx| v.cf_add(scale(Some(0xFFEB84), 0x63BE7B, 0xF8696B), cx)),
        Item::new("红 - 白 - 绿色阶", "Red-white-green scale", None, move |v: &mut SheetView, _, cx| v.cf_add(scale(Some(0xFFEB84), 0xF8696B, 0x63BE7B), cx)),
        Item::new("绿 - 黄色阶", "Green-yellow scale", None, move |v: &mut SheetView, _, cx| v.cf_add(scale(None, 0x63BE7B, 0xFFEB84), cx)),
        Item::new("蓝色数据条", "Blue data bars", Some("data_bar_vertical"), move |v: &mut SheetView, _, cx| v.cf_add(bar(0x638EC6, true), cx)),
        Item::new("绿色数据条", "Green data bars", Some("data_bar_vertical"), move |v: &mut SheetView, _, cx| v.cf_add(bar(0x63BE7B, true), cx)),
        Item::new("三色交通灯", "3 traffic lights", None, move |v: &mut SheetView, _, cx| v.cf_add(icons("3TrafficLights1"), cx)),
        Item::new("三色箭头", "3 arrows", Some("arrow_right"), move |v: &mut SheetView, _, cx| v.cf_add(icons("3Arrows"), cx)),
        Item::new("三色旗帜", "3 flags", None, move |v: &mut SheetView, _, cx| v.cf_add(icons("3Flags"), cx)),
        Item::new("三色符号", "3 symbols", None, move |v: &mut SheetView, _, cx| v.cf_add(icons("3Symbols"), cx)),
        Item::new("清除所选规则", "Clear rules on selection", Some("dismiss"), |v: &mut SheetView, _, cx| v.cf_clear(cx)),
    ])
}

/// 数字格式 list: (zh, en, format code).
const FORMATS: [(&str, &str, &str); 12] = [
    ("常规", "General", "general"),
    ("数值", "Number", "0.00"),
    ("货币", "Currency", "\"¥\"#,##0.00"),
    ("会计专用", "Accounting", "_ \"¥\"* #,##0.00_ ;_ \"¥\"* -#,##0.00_ ;_ \"¥\"* \"-\"??_ ;_ @_ "),
    ("短日期", "Short date", "yyyy/m/d"),
    ("长日期", "Long date", "yyyy\"年\"m\"月\"d\"日\""),
    ("时间", "Time", "h:mm:ss"),
    ("百分比", "Percentage", "0.00%"),
    ("分数", "Fraction", "# ?/?"),
    ("科学记数", "Scientific", "0.00E+00"),
    ("文本", "Text", "@"),
    ("千位分隔", "Comma", "#,##0.00"),
];

fn format_name(code: &str) -> &'static str {
    FORMATS.iter().find(|f| f.2 == code).map(|f| crate::settings::tr(f.0, f.1)).unwrap_or(if code.is_empty() || code == "general" { crate::settings::tr("常规", "General") } else { crate::settings::tr("自定义", "Custom") })
}
