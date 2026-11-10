//! 演示's Ribbon: 开始 / 插入 / 形状格式 / 放映.

use super::SlidesView;
use crate::office::DocViewEvent;
use crate::ribbon::{Cmd, Ctl, Item, Items, Ribbon, fixed, group, palette, tab};
use pureoffice_opc::Family;
use pureoffice_slides::{Align, geom::GALLERY};
use std::rc::Rc;

type C = Cmd<SlidesView>;

fn is_table(v: &SlidesView) -> bool { v.is_table() }

fn has_sel(v: &SlidesView) -> bool {
    v.selected.is_some()
}

/// 新建幻灯片's list: this deck's own layouts.
fn layouts() -> Items<SlidesView> {
    Rc::new(|v: &SlidesView| v.pres.layouts().into_iter().map(|(part, name)| Item::text(if name.is_empty() { part.rsplit('/').next().unwrap_or("").to_string() } else { name }, Some("slide_layout"), move |v: &mut SlidesView, _, cx| v.new_slide_layout(Some(part.clone()), cx))).collect())
}

fn shapes() -> Items<SlidesView> {
    fixed(GALLERY.iter().map(|&(g, zh, en)| Item::new(zh, en, Some(if matches!(g, "line" | "arrow") { "line" } else { "shapes" }), move |v: &mut SlidesView, _, cx| v.insert_shape(g, false, cx))).collect())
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
            Ctl::Small(C::new("sl-trow", "插入行", "Insert row", "row_insert", |v, _, cx| v.table_insert(true, cx)).enabled(is_table)),
            Ctl::Small(C::new("sl-tcol", "插入列", "Insert column", "column_insert", |v, _, cx| v.table_insert(false, cx)).enabled(is_table)),
            Ctl::Small(C::new("sl-trowdel", "删除行", "Delete row", "row_delete", |v, _, cx| v.table_delete(true, cx)).enabled(is_table)),
            Ctl::Small(C::new("sl-tcoldel", "删除列", "Delete column", "column_delete", |v, _, cx| v.table_delete(false, cx)).enabled(is_table)),
        ]),
        group("插图", "Illustrations", "shapes", vec![
            Ctl::Menu { cmd: C::new("sl-shapes2", "形状", "Shapes", "shapes", |v, _, cx| v.insert_shape("rect", false, cx)), items: shapes(), big: true },
            Ctl::Big(C::new("sl-line-ins", "直线", "Line", "line", |v, _, cx| v.insert_shape("line", false, cx))),
            Ctl::Big(C::new("sl-arrow-ins", "箭头", "Arrow", "arrow_right", |v, _, cx| v.insert_shape("arrow", false, cx))),
        ]),
    ]);
    let format = tab("sl-format", "形状格式", "Shape Format", vec![
        group("形状样式", "Shape styles", "paint_brush", vec![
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
                Ctl::Small(C::new("sl-ungroup", "取消组合", "Ungroup", "ungroup", |v, _, cx| v.ungroup_selected(cx)).enabled(has_sel)),
            ]),
        ]),
    ]);
    let show = tab("sl-show", "放映", "Slide Show", vec![
        group("开始放映", "Start", "play", vec![
            Ctl::Big(C::new("sl-play", "从头开始", "From beginning", "play", |v, w, cx| v.start_show(0, w, cx)).keys("F5")),
            Ctl::Big(C::new("sl-play-here", "从当前开始", "From current", "play", |v, w, cx| { let c = v.current; v.start_show(c, w, cx) })),
        ]),
        group("打印", "Print", "print", vec![
            Ctl::Big(C::new("sl-print-preview", "打印预览", "Print preview", "print", |_, _, cx| cx.emit(crate::office::DocViewEvent::PrintPreview)).keys("⌘P")),
        ]),
    ]);
    Ribbon { family: Family::Slides, tabs: vec![home, insert, format, show], file: Rc::new(|_v: &mut SlidesView, _, _, cx| cx.emit(DocViewEvent::Backstage)), state: |v| &mut v.ribbon }
}
