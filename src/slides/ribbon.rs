//! 演示's Ribbon: 开始 / 插入 / 形状格式 / 放映.

use super::SlidesView;
use crate::office::DocViewEvent;
use crate::ribbon::{Cmd, Ctl, Item, Items, Ribbon, fixed, group, palette, tab};
use pureoffice_opc::Family;
use pureoffice_opc::chart::ChartKind;
use pureoffice_slides::smartart::{Layout,Style};
use pureoffice_slides::{Align,Kind,geom::GALLERY};
use pureoffice_slides::animation::{Effect,Trigger};
use std::rc::Rc;

type C = Cmd<SlidesView>;

fn is_table(v: &SlidesView) -> bool { v.is_table() }

fn has_sel(v: &SlidesView) -> bool {
    v.selected.is_some()
}
fn animation_selected(v:&SlidesView)->bool {v.animation_editable()&&v.animation_index().is_some()}
fn animation_effects(add:bool)->Items<SlidesView> {
    let mut items=vec![];
    for exit in [false,true] {for effect in [Effect::Appear,Effect::Fade,Effect::Fly,Effect::Wipe,Effect::Zoom] {
        items.push(Item::text(super::animation::effect_name(effect,exit),Some("play"),move |v:&mut SlidesView,w,cx| {if add {v.add_animation(effect,exit,w,cx);}else{v.change_animation(|a| {a.effect=effect;a.exit=exit;a.direction=pureoffice_slides::Direction::Left;},cx);}}));
    }}fixed(items)
}
fn animation_directions()->Items<SlidesView> {
    fixed([(pureoffice_slides::Direction::Left,"从左 / Left"),(pureoffice_slides::Direction::Right,"从右 / Right"),(pureoffice_slides::Direction::Up,"从上 / Up"),(pureoffice_slides::Direction::Down,"从下 / Down")].into_iter().map(|(dir,label)|Item::text(crate::fd::bi(label),Some("arrow_right"),move |v:&mut SlidesView,_,cx|v.change_animation(|a| {if matches!(a.effect,Effect::Fly|Effect::Wipe) {a.direction=dir;}},cx))).collect())
}
fn animation_triggers()->Items<SlidesView> {
    fixed([(Trigger::Click,"单击时 / On click"),(Trigger::WithPrevious,"与上一动画同时 / With previous"),(Trigger::AfterPrevious,"上一动画之后 / After previous")].into_iter().map(|(trigger,label)|Item::text(crate::fd::bi(label),Some("play"),move |v:&mut SlidesView,_,cx|v.change_animation(|a|a.trigger=trigger,cx))).collect())
}
fn has_smartart(v:&SlidesView) -> bool { v.selected.and_then(|i|v.active_shape(i)).is_some_and(|s|s.smart_art.is_some()) }
fn has_foreign_smartart(v:&SlidesView)->bool{v.selected.and_then(|i|v.active_shape(i)).is_some_and(|s|s.smart_art.is_none()&&s.diagram_parts.is_some())}

/// 新建幻灯片's list: this deck's own layouts.
fn layouts() -> Items<SlidesView> {
    Rc::new(|v: &SlidesView| v.pres.layouts().into_iter().map(|(part, name)| Item::text(if name.is_empty() { part.rsplit('/').next().unwrap_or("").to_string() } else { name }, Some("slide_layout"), move |v: &mut SlidesView, _, cx| v.new_slide_layout(Some(part.clone()), cx))).collect())
}

fn shapes() -> Items<SlidesView> {
    let mut items: Vec<_> = GALLERY.iter().map(|&(g, zh, en)| Item::new(zh, en, Some(if matches!(g, "line" | "arrow") { "line" } else { "shapes" }), move |v: &mut SlidesView, _, cx| v.insert_shape(g, false, cx))).collect();
    items.push(Item::new("贝塞尔曲线", "Bezier curve", Some("shapes"), |v: &mut SlidesView, _, cx| v.insert_freeform(cx)));
    fixed(items)
}

fn arrange() -> Items<SlidesView> {
    let a = |zh, en, icon, to: &'static str| Item::new(zh, en, Some(icon), move |v: &mut SlidesView, _, cx| v.arrange(to, cx));
    fixed(vec![
        a("置于顶层", "Bring to front", "position_to_front", "front"),
        a("上移一层", "Bring forward", "position_forward", "forward"),
        a("下移一层", "Send backward", "position_backward", "backward"),
        a("置于底层", "Send to back", "position_to_back", "back"),
    ])
}

fn aligns() -> Items<SlidesView> {
    let a = |zh, en, icon, how: &'static str| Item::new(zh, en, Some(icon), move |v: &mut SlidesView, _, cx| v.align_shape(how, cx));
    fixed(vec![
        a("左对齐", "Align left", "align_left", "left"),
        a("水平居中", "Align center", "align_center_horizontal", "center"),
        a("右对齐", "Align right", "align_right", "right"),
        a("顶端对齐", "Align top", "align_top", "top"),
        a("垂直居中", "Align middle", "align_center_horizontal", "middle"),
        a("底端对齐", "Align bottom", "align_bottom", "bottom"),
    ])
}

fn rotations() -> Items<SlidesView> {
    fixed(vec![
        Item::new("向右旋转 90°", "Rotate right 90°", Some("arrow_rotate_clockwise"), |v: &mut SlidesView, _, cx| v.rotate(90., cx)),
        Item::new("向左旋转 90°", "Rotate left 90°", Some("arrow_rotate_counterclockwise"), |v: &mut SlidesView, _, cx| v.rotate(-90., cx)),
        Item::new("向右旋转 15°", "Rotate right 15°", Some("arrow_rotate_clockwise"), |v: &mut SlidesView, _, cx| v.rotate(15., cx)),
        Item::new("水平翻转", "Flip horizontal", Some("flip_horizontal"), |v: &mut SlidesView, _, cx| v.flip(true, cx)),
        Item::new("垂直翻转", "Flip vertical", Some("flip_vertical"), |v: &mut SlidesView, _, cx| v.flip(false, cx)),
        Item::new("取消旋转", "Reset rotation", Some("dismiss"), |v: &mut SlidesView, _, cx| v.restyle(|s| { s.rot = 0.; s.flip_h = false; s.flip_v = false }, cx)),
    ])
}

fn outline() -> Items<SlidesView> {
    let pal = palette(Some(("无轮廓", "No outline")), |v: &mut SlidesView, c, _, cx| v.set_line(c, cx));
    Rc::new(move |v: &SlidesView| {
        let mut out = pal(v);
        for (l, w) in [("0.75 磅", 0.75), ("1.5 磅", 1.5), ("2.25 磅", 2.25), ("3 磅", 3.), ("6 磅", 6.)] {
            out.push(Item::text(l, Some("line_thickness"), move |v: &mut SlidesView, _, cx| v.set_line_width(w, cx)));
        }
        out.push(Item::new("箭头", "Arrowhead", Some("arrow_right"), |v: &mut SlidesView, _, cx| v.restyle(|s| s.arrow = !s.arrow, cx)));
        out
    })
}

fn font_group() -> crate::ribbon::Group<SlidesView> {
    group("字体", "Font", "text_font", vec![Ctl::Col(vec![
        Ctl::Row(vec![
            Ctl::Combo { id: "sl-font", width: 110., value: Rc::new(|v: &SlidesView| v.font_value().0), items: fixed(crate::fonts::NAMES.iter().map(|&n| Item::text(n, None, move |v: &mut SlidesView, _, cx| v.style_runs(move |r, _| r.font = Some(n.into()), cx)).font(crate::fonts::family(n).unwrap_or(n))).collect()) },
            Ctl::Combo { id: "sl-size", width: 48., value: Rc::new(|v: &SlidesView| v.font_value().1), items: fixed(crate::fonts::SIZES.iter().map(|&n| Item::text(n, None, move |v: &mut SlidesView, _, cx| { let z: f32 = n.parse().unwrap_or(18.); v.style_runs(move |r, _| r.size = Some(z), cx) })).collect()) },
            Ctl::Icon(C::new("sl-grow", "增大字号", "Grow font", "font_increase", |v, _, cx| v.style_runs(|r, d| r.size = Some(r.size.unwrap_or(d) + 2.), cx)).enabled(has_sel)),
            Ctl::Icon(C::new("sl-shrink", "减小字号", "Shrink font", "font_decrease", |v, _, cx| v.style_runs(|r, d| r.size = Some((r.size.unwrap_or(d) - 2.).max(6.)), cx)).enabled(has_sel)),
        ]),
        Ctl::Row(vec![
            Ctl::Icon(C::new("sl-b", "加粗", "Bold", "text_bold", |v, _, cx| { let on = !v.runs_all(|r| r.bold); v.style_runs(move |r, _| r.bold = on, cx) }).on(|v| v.runs_all(|r| r.bold)).enabled(has_sel)),
            Ctl::Icon(C::new("sl-i", "倾斜", "Italic", "text_italic", |v, _, cx| { let on = !v.runs_all(|r| r.italic); v.style_runs(move |r, _| r.italic = on, cx) }).on(|v| v.runs_all(|r| r.italic)).enabled(has_sel)),
            Ctl::Icon(C::new("sl-u", "下划线", "Underline", "text_underline", |v, _, cx| { let on = !v.runs_all(|r| r.underline); v.style_runs(move |r, _| r.underline = on, cx) }).on(|v| v.runs_all(|r| r.underline)).enabled(has_sel)),
            Ctl::Menu {
                cmd: C::new("sl-color", "字体颜色", "Font color", "text_color", |v, _, cx| { let c = v.last_font_color; v.style_runs(move |r, _| r.color = Some(c), cx) }).enabled(has_sel),
                items: palette(Some(("自动", "Automatic")), |v: &mut SlidesView, c, _, cx| { if let Some(c) = c { v.last_font_color = c } v.style_runs(move |r, _| r.color = c, cx) }),
                big: false,
            },
        ]),
    ])])
}

fn drawing_group() -> crate::ribbon::Group<SlidesView> {
    group("绘图", "Drawing", "shapes", vec![
        Ctl::Menu { cmd: C::new("sl-shapes", "形状", "Shapes", "shapes", |v, _, cx| v.insert_shape("rect", false, cx)), items: shapes(), big: true },
        Ctl::Menu { cmd: C::new("sl-arrange", "排列", "Arrange", "position_to_front", |v, _, cx| v.arrange("front", cx)).enabled(has_sel), items: arrange(), big: true },
        Ctl::Row(vec![
            Ctl::Col(vec![
                Ctl::Row(vec![
                    Ctl::Menu { cmd: C::new("sl-fill", "形状填充", "Shape fill", "paint_brush", |v, _, cx| { let c = v.last_fill; v.set_fill(Some(c), cx) }).enabled(has_sel), items: palette(Some(("无填充", "No fill")), |v: &mut SlidesView, c, _, cx| v.set_fill(c, cx)), big: false },
                    Ctl::Menu { cmd: C::new("sl-line", "形状轮廓", "Shape outline", "pen", |v, _, cx| { let c = v.last_line; v.set_line(Some(c), cx) }).enabled(has_sel), items: outline(), big: false },
                ]),
                Ctl::Row(vec![
                    Ctl::Menu { cmd: C::new("sl-align", "对齐", "Align", "align_left", |v, _, cx| v.align_shape("center", cx)).enabled(has_sel), items: aligns(), big: false },
                    Ctl::Menu { cmd: C::new("sl-rotate", "旋转", "Rotate", "arrow_rotate_clockwise", |v, _, cx| v.rotate(90., cx)).enabled(has_sel), items: rotations(), big: false },
                ]),
                Ctl::Small(C::new("sl-del-shape", "删除对象", "Delete object", "delete", |v, _, cx| v.delete_shape(cx)).enabled(has_sel)),
            ]),
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-curve-edit", "编辑顶点", "Edit points", "shapes", |v, _, cx| v.toggle_curve_mode(cx)).on(|v| v.curve_mode).enabled(has_sel)),
                Ctl::Row(vec![
                    Ctl::Icon(C::new("sl-curve-add-node", "添加节点", "Add node", "shapes", |v, _, cx| v.add_curve_node(cx)).enabled(|v| v.curve_mode)),
                    Ctl::Icon(C::new("sl-curve-delete-node", "删除节点", "Delete node", "delete", |v, _, cx| v.delete_curve_node(cx)).enabled(|v| v.curve_mode)),
                ]),
                Ctl::Small(C::new("sl-curve-close", "开放 / 闭合路径", "Open / close path", "shapes", |v, _, cx| v.toggle_curve_closed(cx)).enabled(|v| v.curve_mode)),
            ]),
        ]),
    ])
}

pub fn ribbon() -> Ribbon<SlidesView> {
    let home = tab("sl-home", "开始", "Home", vec![
        group("幻灯片", "Slides", "slide_add", vec![
            Ctl::Menu { cmd: C::new("sl-new", "新建幻灯片", "New slide", "slide_add", |v, _, cx| v.new_slide(cx)).keys("⌘M"), items: layouts(), big: true },
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-dup", "复制幻灯片", "Duplicate slide", "copy", |v, _, cx| v.duplicate_slide(cx)).keys("⌘D")),
                Ctl::Small(C::new("sl-del", "删除幻灯片", "Delete slide", "delete", |v, _, cx| v.delete_slide(cx)).enabled(|v| v.pres.slides.len() > 1)),
                Ctl::Row(vec![
                    Ctl::Icon(C::new("sl-up", "上移", "Move up", "chevron_up", |v, _, cx| v.move_slide(true, cx))),
                    Ctl::Icon(C::new("sl-down", "下移", "Move down", "chevron_down", |v, _, cx| v.move_slide(false, cx))),
                ]),
            ]),
        ]),
        font_group(),
        group("段落", "Paragraph", "text_align_center", vec![Ctl::Col(vec![
            Ctl::Row(vec![
                Ctl::Icon(C::new("sl-al", "左对齐", "Align left", "text_align_left", |v, _, cx| v.align(Align::Left, cx)).enabled(has_sel)),
                Ctl::Icon(C::new("sl-ac", "居中", "Center", "text_align_center", |v, _, cx| v.align(Align::Center, cx)).enabled(has_sel)),
                Ctl::Icon(C::new("sl-ar", "右对齐", "Align right", "text_align_right", |v, _, cx| v.align(Align::Right, cx)).enabled(has_sel)),
                Ctl::Icon(C::new("sl-aj", "两端对齐", "Justify", "text_align_justify", |v, _, cx| v.align(Align::Justify, cx)).enabled(has_sel)),
            ]),
            Ctl::Row(vec![Ctl::Icon(C::new("sl-bullets", "项目符号", "Bullets", "text_bullet_list_ltr", |v, _, cx| v.toggle_bullets(cx)).enabled(has_sel))]),
        ])]),
        drawing_group(),
        group("编辑", "Editing", "arrow_undo", vec![Ctl::Col(vec![
            Ctl::Small(C::new("sl-undo", "撤销", "Undo", "arrow_undo", |v, _, cx| v.undo(cx)).keys("⌘Z")),
            Ctl::Small(C::new("sl-redo", "重做", "Redo", "arrow_redo", |v, _, cx| v.redo(cx)).keys("⇧⌘Z")),
        ])]),
    ]);
    let insert = tab("sl-insert", "插入", "Insert", vec![
        group("幻灯片", "Slides", "slide_add", vec![Ctl::Menu { cmd: C::new("sl-new2", "新建幻灯片", "New slide", "slide_add", |v, _, cx| v.new_slide(cx)), items: layouts(), big: true }]),
        group("文本", "Text", "textbox", vec![Ctl::Big(C::new("sl-textbox", "文本框", "Text box", "textbox", |v, _, cx| v.insert_shape("rect", true, cx)))]),
        group("图像", "Images", "image", vec![Ctl::Big(C::new("sl-picture", "图片", "Picture", "image", |v, w, cx| v.insert_picture(w, cx)))]),
        group("表格行与列", "Table rows & columns", "table", vec![
            Ctl::Small(C::new("sl-trow", "插入行", "Insert row", "row_insert", |v, w, cx| v.table_insert(true, w, cx)).enabled(is_table)),
            Ctl::Small(C::new("sl-tcol", "插入列", "Insert column", "column_insert", |v, w, cx| v.table_insert(false, w, cx)).enabled(is_table)),
            Ctl::Small(C::new("sl-trowdel", "删除行", "Delete row", "row_delete", |v, w, cx| v.table_delete(true, w, cx)).enabled(is_table)),
            Ctl::Small(C::new("sl-tcoldel", "删除列", "Delete column", "column_delete", |v, w, cx| v.table_delete(false, w, cx)).enabled(is_table)),
            Ctl::Small(C::new("sl-tmerge", "合并单元格", "Merge cells", "table", |v, w, cx| v.table_merge(false, w, cx)).enabled(is_table)),
            Ctl::Small(C::new("sl-tunmerge", "取消合并", "Unmerge cells", "table", |v, w, cx| v.table_merge(true, w, cx)).enabled(is_table)),
        ]),
        group("插图", "Illustrations", "shapes", vec![
            Ctl::Menu { cmd: C::new("sl-shapes2", "形状", "Shapes", "shapes", |v, _, cx| v.insert_shape("rect", false, cx)), items: shapes(), big: true },
            Ctl::Big(C::new("sl-line-ins", "直线", "Line", "line", |v, _, cx| v.insert_shape("line", false, cx))),
            Ctl::Big(C::new("sl-arrow-ins", "箭头", "Arrow", "arrow_right", |v, _, cx| v.insert_shape("arrow", false, cx))),
        ]),
    ]);
    let format = tab("sl-format", "形状格式", "Shape Format", vec![
        group("图表与图示", "Charts & diagrams", "table", vec![
            Ctl::Menu { cmd:C::new("sl-chart","图表","Chart","table",|v,w,cx|v.insert_chart(ChartKind::Column,w,cx)),items:fixed(vec![
                Item::new("柱形图","Column",None,|v:&mut SlidesView,w,cx|v.insert_chart(ChartKind::Column,w,cx)),
                Item::new("条形图","Bar",None,|v:&mut SlidesView,w,cx|v.insert_chart(ChartKind::Bar,w,cx)),
                Item::new("折线图","Line",None,|v:&mut SlidesView,w,cx|v.insert_chart(ChartKind::Line,w,cx)),
                Item::new("饼图","Pie",None,|v:&mut SlidesView,w,cx|v.insert_chart(ChartKind::Pie,w,cx)),
                Item::new("组合图","Combo",None,|v:&mut SlidesView,w,cx|v.insert_chart(ChartKind::Combo,w,cx)),
            ]),big:true },
            Ctl::Menu { cmd:C::new("sl-smartart","SmartArt","SmartArt","shapes",|v,w,cx|v.insert_smartart(Layout::Process,w,cx)),items:fixed(vec![
                Item::new("流程图","Process",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Process,w,cx)),
                Item::new("层级图","Hierarchy",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Hierarchy,w,cx)),
                Item::new("循环图","Cycle",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Cycle,w,cx)),
                Item::new("列表","List",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::List,w,cx)),
                Item::new("网格","Grid",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Grid,w,cx)),
                Item::new("放射图","Radial",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Radial,w,cx)),
                Item::new("金字塔","Pyramid",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Pyramid,w,cx)),
            ]),big:true },
            Ctl::Small(C::new("sl-smartart-nodes","节点","Nodes","edit",|v,w,cx|v.edit_smartart(false,w,cx)).enabled(has_smartart)),
            Ctl::Small(C::new("sl-smartart-connections","连接","Connections","link",|v,w,cx|v.edit_smartart(true,w,cx)).enabled(has_smartart)),
            Ctl::Big(C::new("sl-diagram-edit","编辑数据","Edit data","text_edit_style",|v,w,cx|v.edit_diagram(w,cx)).enabled(has_sel)),
            Ctl::Small(C::new("sl-chart-series-settings","系列设置","Series settings","table",|v,w,cx|v.edit_chart_series(w,cx)).enabled(|v|v.selected.and_then(|i|v.active_shape(i)).is_some_and(|s|s.chart.is_some()))),
            Ctl::Small(C::new("sl-chart-palette","图表配色","Chart colors","paint_brush",|v,w,cx|v.cycle_chart_colors(w,cx)).enabled(has_sel)),
            Ctl::Small(C::new("sl-smartart-palette","图示配色","Diagram colors","paint_brush",|v,w,cx|v.cycle_smartart_colors(w,cx)).enabled(has_smartart)),
            Ctl::Menu { cmd:C::new("sl-smartart-style","图示样式","Diagram style","shapes",|v,w,cx|v.smartart_style(Style::Flat,w,cx)).enabled(has_smartart),items:fixed(vec![
                Item::new("彩色填充","Solid",None,|v:&mut SlidesView,w,cx|v.smartart_style(Style::Flat,w,cx)),
                Item::new("彩色轮廓","Outline",None,|v:&mut SlidesView,w,cx|v.smartart_style(Style::Outline,w,cx)),
                Item::new("阴影","Shadow",None,|v:&mut SlidesView,w,cx|v.smartart_style(Style::Shadow,w,cx)),
            ]),big:false },
        ]),
        group("形状样式", "Shape styles", "paint_brush", vec![
            Ctl::Col(vec![
            Ctl::Small(C::new("sl-gradient","渐变设置","Gradient settings","paint_brush",|v,w,cx|v.edit_gradient(w,cx)).enabled(|v|v.selected.and_then(|i|v.active_shape(i)).is_some_and(|s|s.kind==pureoffice_slides::Kind::Shape))),
            Ctl::Small(C::new("sl-shadow","阴影设置","Shadow settings","paint_brush",|v,w,cx|v.edit_shadow(w,cx)).enabled(|v|v.selected.and_then(|i|v.active_shape(i)).is_some_and(|s|s.kind==pureoffice_slides::Kind::Shape))),
            Ctl::Small(C::new("sl-shadow-remove","移除阴影","Remove shadow","dismiss",|v,w,cx|v.remove_shadow(w,cx)).enabled(|v|v.selected.and_then(|i|v.active_shape(i)).is_some_and(pureoffice_slides::shadow::present))),
            ]),
            Ctl::Menu { cmd: C::new("sl-fill2", "形状填充", "Shape fill", "paint_brush", |v, _, cx| { let c = v.last_fill; v.set_fill(Some(c), cx) }).enabled(has_sel), items: palette(Some(("无填充", "No fill")), |v: &mut SlidesView, c, _, cx| v.set_fill(c, cx)), big: true },
            Ctl::Menu { cmd: C::new("sl-line2", "形状轮廓", "Shape outline", "pen", |v, _, cx| { let c = v.last_line; v.set_line(Some(c), cx) }).enabled(has_sel), items: outline(), big: true },
        ]),
        group("排列", "Arrange", "position_to_front", vec![
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-front", "置于顶层", "Bring to front", "position_to_front", |v, _, cx| v.arrange("front", cx)).enabled(has_sel)),
                Ctl::Small(C::new("sl-back", "置于底层", "Send to back", "position_to_back", |v, _, cx| v.arrange("back", cx)).enabled(has_sel)),
            ]),
            Ctl::Menu { cmd: C::new("sl-align2", "对齐", "Align", "align_left", |v, _, cx| v.align_shape("center", cx)).enabled(has_sel), items: aligns(), big: true },
            Ctl::Menu { cmd: C::new("sl-rotate2", "旋转", "Rotate", "arrow_rotate_clockwise", |v, _, cx| v.rotate(90., cx)).enabled(has_sel), items: rotations(), big: true },
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-group", "组合", "Group", "group", |v, _, cx| v.group_selected(cx)).enabled(has_sel).keys("⌘G")),
                Ctl::Small(C::new("sl-ungroup", "取消组合", "Ungroup", "ungroup", |v, _, cx| v.ungroup_selected(cx)).enabled(|v|has_sel(v)&&v.sel_ixs().iter().any(|&i|v.active_shape(i).is_some_and(|s|s.kind==Kind::Group&&s.diagram_parts.is_none())))),
            ]),
        ]),
        group("外来图示", "Foreign diagrams", "shapes", vec![
            Ctl::Small(C::new("sl-smartart-cache-copy","可编辑缓存副本","Editable cache copy","copy",|v,w,cx|v.editable_cache_copy(w,cx)).enabled(has_foreign_smartart)),
            Ctl::Small(C::new("sl-smartart-layout-copy","执行布局副本","Execute layout copy","shapes",|v,w,cx|v.execute_layout_copy(w,cx)).enabled(has_foreign_smartart)),
        ]),
    ]);
    let view = tab("sl-view", "视图", "View", vec![
        group("母版", "Master", "slide_layout", vec![
            Ctl::Big(C::new("sl-master-view", "幻灯片母版", "Slide Master", "slide_layout", |v, w, cx| v.toggle_master_view(w, cx)).on(|v| v.in_master_mode())),
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-master-insert", "插入母版", "Insert master", "slide_layout", |v, _, cx| v.insert_master(cx)).enabled(|v| v.in_master_mode())),
                Ctl::Small(C::new("sl-master-layout", "插入版式", "Insert layout", "slide_layout", |v, _, cx| v.insert_master_layout(cx)).enabled(|v| v.in_master_mode())),
                Ctl::Small(C::new("sl-master-delete", "删除", "Delete", "delete", |v, _, cx| v.delete_master_page(cx)).enabled(|v| v.in_master_mode())),
            ]),
            Ctl::Menu { cmd: C::new("sl-master-ph", "插入占位符", "Insert placeholder", "textbox", |v, _, cx| v.insert_master_placeholder("body", cx)).enabled(|v| v.in_master_mode()), items: fixed(vec![
                Item::new("标题", "Title", Some("textbox"), |v: &mut SlidesView, _, cx| v.insert_master_placeholder("title", cx)),
                Item::new("副标题", "Subtitle", Some("textbox"), |v: &mut SlidesView, _, cx| v.insert_master_placeholder("subTitle", cx)),
                Item::new("正文", "Body", Some("textbox"), |v: &mut SlidesView, _, cx| v.insert_master_placeholder("body", cx)),
                Item::new("日期", "Date", Some("textbox"), |v: &mut SlidesView, _, cx| v.insert_master_placeholder("dt", cx)),
                Item::new("页脚", "Footer", Some("textbox"), |v: &mut SlidesView, _, cx| v.insert_master_placeholder("ftr", cx)),
                Item::new("幻灯片编号", "Slide number", Some("textbox"), |v: &mut SlidesView, _, cx| v.insert_master_placeholder("sldNum", cx)),
            ]), big: false },
            Ctl::Menu { cmd: C::new("sl-master-bg", "母版背景", "Master background", "paint_brush", |v, _, cx| { let c = v.last_fill; v.set_master_background(Some(c), cx) }).enabled(|v| v.in_master_mode()), items: palette(Some(("自动", "Automatic")), |v: &mut SlidesView, c, _, cx| v.set_master_background(c, cx)), big: false },
        ]),
    ]);
    let show = tab("sl-show", "放映", "Slide Show", vec![
        group("开始放映", "Start", "play", vec![
            Ctl::Big(C::new("sl-play", "从头开始", "From beginning", "play", |v, w, cx| v.start_show(0, w, cx)).keys("F5")),
            Ctl::Big(C::new("sl-play-here", "从当前开始", "From current", "play", |v, w, cx| { let c = v.current; v.start_show(c, w, cx) })),
            Ctl::Big(C::new("sl-presenter", "演讲者视图", "Presenter view", "play", |v,w,cx|v.start_presenter(w,cx))),
        ]),
        group("打印", "Print", "print", vec![
            Ctl::Big(C::new("sl-print-preview", "打印预览", "Print preview", "print", |_, _, cx| cx.emit(crate::office::DocViewEvent::PrintPreview)).keys("⌘P")),
        ]),
    ]);
    let animations=tab("sl-animation","动画","Animations",vec![
        group("对象动画","Object animation","play",vec![
            Ctl::Menu {cmd:C::new("sl-animation-add","添加动画","Add animation","play",|v,w,cx|v.add_animation(Effect::Appear,false,w,cx)).enabled(|v|v.animation_editable()&&has_sel(v)),items:animation_effects(true),big:true},
            Ctl::Menu {cmd:C::new("sl-animation-effect","效果","Effect","play",|v,_,cx|v.change_animation(|a| {a.effect=Effect::Fade;a.direction=pureoffice_slides::Direction::Left;},cx)).enabled(animation_selected),items:animation_effects(false),big:false},
            Ctl::Menu {cmd:C::new("sl-animation-direction","方向","Direction","arrow_right",|v,_,cx|v.change_animation(|a|a.direction=pureoffice_slides::Direction::Left,cx)).enabled(|v|animation_selected(v)&&v.animation_index().is_some_and(|i|matches!(v.pres.slides[v.current].animations.effects[i].effect,Effect::Fly|Effect::Wipe))),items:animation_directions(),big:false},
            Ctl::Menu {cmd:C::new("sl-animation-trigger","开始","Start","play",|v,_,cx|v.change_animation(|a|a.trigger=Trigger::Click,cx)).enabled(animation_selected),items:animation_triggers(),big:false},
        ]),
        group("管理","Manage","play",vec![
            Ctl::Big(C::new("sl-animation-pane","动画窗格","Animation pane","play",|v,_,cx|v.toggle_animation_pane(cx)).on(|v|v.animation.pane).enabled(|v|!v.in_master_mode())),
            Ctl::Small(C::new("sl-animation-up","提前","Move earlier","arrow_up",|v,_,cx|v.move_animation(-1,cx)).enabled(animation_selected)),
            Ctl::Small(C::new("sl-animation-down","推后","Move later","arrow_down",|v,_,cx|v.move_animation(1,cx)).enabled(animation_selected)),
            Ctl::Small(C::new("sl-animation-delete","删除动画","Delete animation","dismiss",|v,_,cx|v.delete_animation(cx)).enabled(animation_selected)),
            Ctl::Big(C::new("sl-animation-preview","预览","Preview","play",|v,w,cx|v.start_show(v.current,w,cx))),
        ]),
    ]);
    Ribbon { family: Family::Slides, tabs: vec![home, insert, format, view, animations, show], file: Rc::new(|_v: &mut SlidesView, _, _, cx| cx.emit(DocViewEvent::Backstage)), state: |v| &mut v.ribbon }
}
