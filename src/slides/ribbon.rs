//! 演示's Ribbon: 开始 / 插入 / 设计 / 切换 / 形状格式 / 视图 / 动画 / 放映.

use super::SlidesView;
use crate::office::DocViewEvent;
use crate::ribbon::{Cmd, Ctl, Item, Items, Ribbon, contextual_tab, fixed, group, palette, tab};
use pureoffice_opc::Family;
use pureoffice_opc::chart::ChartKind;
use pureoffice_slides::smartart::{Layout,Style};
use pureoffice_slides::{Align,Kind,geom::GALLERY};
use pureoffice_slides::animation::{Effect,Trigger};
use pureoffice_slides::{Direction,TransitionKind};
use std::rc::Rc;

type C = Cmd<SlidesView>;

fn is_table(v: &SlidesView) -> bool { v.is_table() }
/// Rows × columns of the selected table.
fn table_dims(v: &SlidesView) -> (usize, usize) { v.table_shape().map_or((0, 0), |s| (s.table.len(), s.table.first().map_or(0, Vec::len))) }
/// (can merge, can split): several cells picked that are not one merged
/// cell already; a merged cell among them.
fn merge_state(v: &SlidesView) -> (bool, bool) {
    let (Some(s), Some([r0, c0, r1, c1])) = (v.table_shape(), v.cell_range()) else { return (false, false) };
    let st = s.cell_style(r0, c0);
    let whole = st.row_span == r1 - r0 + 1 && st.grid_span == c1 - c0 + 1;
    let merged = (r0..=r1).any(|r| (c0..=c1).any(|c| { let st = s.cell_style(r, c); st.row_span > 1 || st.grid_span > 1 }));
    ((r0 != r1 || c0 != c1) && !whole, merged)
}

fn table_sizes() -> Items<SlidesView> {
    let size = |zh, en, r, c| Item::new(zh, en, Some("table"), move |v: &mut SlidesView, _, cx| v.insert_table(r, c, cx));
    fixed(vec![
        size("2 行 × 2 列", "2 × 2", 2, 2),
        size("3 行 × 3 列", "3 × 3", 3, 3),
        size("4 行 × 3 列", "4 × 3", 4, 3),
        size("4 行 × 4 列", "4 × 4", 4, 4),
        size("5 行 × 4 列", "5 × 4", 5, 4),
        size("6 行 × 5 列", "6 × 5", 6, 5),
    ])
}

fn text_directions() -> Items<SlidesView> {
    use pureoffice_slides::art::Vert;
    fixed([(Vert::Horz, "横排", "Horizontal"), (Vert::EaVert, "竖排", "Stacked (vertical)"), (Vert::Vert, "所有文字旋转 90°", "Rotate all text 90°"), (Vert::Vert270, "所有文字旋转 270°", "Rotate all text 270°")].into_iter().map(|(d, zh, en)| Item::new(zh, en, Some("orientation"), move |v: &mut SlidesView, _, cx| v.set_vert(d, cx))).collect())
}
/// 文本效果: shadow and reflection switch, glow colours, back to plain text.
fn text_effects() -> Items<SlidesView> {
    Rc::new(|v: &SlidesView| {
        let a = v.text_art().and_then(|t| t.art).unwrap_or_default();
        let mark = |on: bool, zh: &'static str, en: &'static str| format!("{}{}", if on { "✓ " } else { "" }, crate::settings::tr(zh, en));
        let mut out = vec![
            Item::text(mark(a.shadow, "阴影", "Shadow"), Some("highlight"), |v: &mut SlidesView, _, cx| v.set_text_art(|a| a.shadow = !a.shadow, cx)),
            Item::text(mark(a.reflection, "映像", "Reflection"), Some("flip_vertical"), |v: &mut SlidesView, _, cx| v.set_text_art(|a| a.reflection = !a.reflection, cx)),
            Item::text(mark(a.glow.is_none(), "无发光", "No glow"), Some("dismiss"), |v: &mut SlidesView, _, cx| v.set_text_art(|a| a.glow = None, cx)),
        ];
        for (c, zh, en) in [(0xFFC000, "发光：金色", "Glow: gold"), (0x5B9BD5, "发光：蓝色", "Glow: blue"), (0x70AD47, "发光：绿色", "Glow: green"), (0xC00000, "发光：红色", "Glow: red")] {
            let mut item = Item::text(mark(a.glow == Some(c), zh, en), None, move |v: &mut SlidesView, _, cx| v.set_text_art(move |a| a.glow = Some(c), cx));item.swatch = Some(c);out.push(item);
        }
        out.push(Item::new("清除艺术字", "Clear WordArt", Some("text_clear_formatting"), |v: &mut SlidesView, _, cx| v.clear_wordart(cx)));
        out
    })
}
fn has_sel(v: &SlidesView) -> bool {
    v.selected.is_some()
}
fn animation_selected(v:&SlidesView)->bool {v.animation_editable()&&v.animation_index().is_some()}
const ENTRANCES:[Effect;5]=[Effect::Appear,Effect::Fade,Effect::Fly,Effect::Wipe,Effect::Zoom];
const EMPHASES:[Effect;5]=[Effect::Pulse,Effect::Grow,Effect::Spin,Effect::Transparency,Effect::Color];
/// 进入、强调、退出 and 动作路径, each row prefixed by its kind.
fn animation_effects(add:bool)->Items<SlidesView> {
    let mut items=vec![];
    let kinds=ENTRANCES.map(|e|(e,false,"进入","Entrance","play")).into_iter().chain(EMPHASES.map(|e|(e,false,"强调","Emphasis","highlight"))).chain(ENTRANCES.map(|e|(e,true,"退出","Exit","subtract")));
    for (effect,exit,zh,en,icon) in kinds {
        let label=format!("{} · {}",crate::settings::tr(zh,en),crate::fd::bi(super::animation::effect_name(effect,exit)));
        items.push(Item::text(label,Some(icon),move |v:&mut SlidesView,w,cx| {if add {v.add_animation(effect,exit,w,cx);}else{v.set_animation_effect(effect,exit,cx);}}));
    }
    for (i,(zh,en,..)) in pureoffice_slides::animation::motion_presets().into_iter().enumerate() {
        let label=format!("{} · {}",crate::settings::tr("路径","Path"),crate::settings::tr(zh,en));
        items.push(Item::text(label,Some("line"),move |v:&mut SlidesView,w,cx| {if add {v.add_motion(i,w,cx);}else{v.change_animation(|a| {let m=pureoffice_slides::animation::Animation::motion(a.shape,i);if a.effect!=Effect::Path {a.duration_ms=m.duration_ms;}a.effect=Effect::Path;a.exit=false;a.direction=Direction::Left;a.amount=m.amount;a.path=m.path;a.curve=m.curve;a.preset=m.preset;},cx);}}));
    }
    items.push(Item::text(format!("{} · {}",crate::settings::tr("路径","Path"),crate::settings::tr("自定义路径…","Custom path…")),Some("pen"),move |v:&mut SlidesView,w,cx|v.start_path_draw(!add,w,cx)));
    fixed(items)
}
/// 效果选项: what the selected effect can change.
fn animation_options()->Items<SlidesView> {
    Rc::new(|v:&SlidesView| {
        let Some(a)=v.animation_index().and_then(|i|v.pres.slides.get(v.current)?.animations.effects.get(i).cloned()) else {return vec![]};
        let amount=|zh:&'static str,en:&'static str,x:f32|Item::new(zh,en,Some("settings"),move |v:&mut SlidesView,_,cx|v.change_animation(|a|a.amount=x,cx));
        let mut out=match a.effect {
            Effect::Pulse=>vec![amount("轻微 (105%)","Subtle (105%)",1.05),amount("中等 (110%)","Medium (110%)",1.1),amount("强烈 (120%)","Strong (120%)",1.2)],
            Effect::Grow=>vec![amount("放大 125%","Grow 125%",1.25),amount("放大 150%","Grow 150%",1.5),amount("放大 200%","Grow 200%",2.),amount("缩小 75%","Shrink 75%",0.75),amount("缩小 50%","Shrink 50%",0.5)],
            Effect::Spin=>vec![amount("顺时针 1/4 圈","Quarter spin clockwise",90.),amount("顺时针半圈","Half spin clockwise",180.),amount("顺时针一圈","Full spin clockwise",360.),amount("顺时针两圈","Two spins clockwise",720.),amount("逆时针一圈","Full spin counterclockwise",-360.)],
            Effect::Transparency=>vec![amount("透明度 25%","25% transparent",0.75),amount("透明度 50%","50% transparent",0.5),amount("透明度 75%","75% transparent",0.25),amount("完全透明","Fully transparent",0.)],
            Effect::Path=>vec![Item::new("反转路径方向","Reverse path direction",Some("arrow_sync"),|v:&mut SlidesView,_,cx|v.reverse_path(cx)),Item::new("重新绘制路径…","Redraw path…",Some("pen"),|v:&mut SlidesView,w,cx|v.start_path_draw(true,w,cx))],
            _=>vec![],
        };
        out.push(Item::new("平滑开始和结束","Smooth start and end",Some("line"),|v:&mut SlidesView,_,cx|v.change_animation(|a| {a.accel=50_000;a.decel=50_000;},cx)));
        out.push(Item::new("匀速","Constant speed",Some("line"),|v:&mut SlidesView,_,cx|v.change_animation(|a| {a.accel=0;a.decel=0;},cx)));
        out
    })
}
fn selected_effect(v:&SlidesView)->Option<Effect> {v.animation_index().and_then(|i|v.pres.slides.get(v.current)?.animations.effects.get(i)).map(|a|a.effect)}
fn animation_directions()->Items<SlidesView> {
    fixed([(pureoffice_slides::Direction::Left,"从左 / Left"),(pureoffice_slides::Direction::Right,"从右 / Right"),(pureoffice_slides::Direction::Up,"从上 / Up"),(pureoffice_slides::Direction::Down,"从下 / Down")].into_iter().map(|(dir,label)|Item::text(crate::fd::bi(label),Some("arrow_right"),move |v:&mut SlidesView,_,cx|v.change_animation(|a| {if matches!(a.effect,Effect::Fly|Effect::Wipe) {a.direction=dir;}},cx))).collect())
}
fn animation_triggers()->Items<SlidesView> {
    fixed([(Trigger::Click,"单击时 / On click"),(Trigger::WithPrevious,"与上一动画同时 / With previous"),(Trigger::AfterPrevious,"上一动画之后 / After previous")].into_iter().map(|(trigger,label)|Item::text(crate::fd::bi(label),Some("play"),move |v:&mut SlidesView,_,cx|v.change_animation(|a|a.trigger=trigger,cx))).collect())
}
fn has_smartart(v:&SlidesView) -> bool { v.selected.and_then(|i|v.active_shape(i)).is_some_and(|s|s.smart_art.is_some()) }
fn has_foreign_smartart(v:&SlidesView)->bool{v.selected.and_then(|i|v.active_shape(i)).is_some_and(|s|s.smart_art.is_none()&&s.diagram_parts.is_some())}

fn not_master(v:&SlidesView)->bool {!v.in_master_mode()}
fn transition_kind(id:&'static str,kind:TransitionKind)->Ctl<SlidesView> {
    let (zh,en)=super::design::kind_name(kind);
    let icon=match kind {TransitionKind::None=>"dismiss",TransitionKind::Cut=>"cut",TransitionKind::Fade=>"eye",TransitionKind::Wipe=>"highlight",TransitionKind::Push=>"arrow_right",TransitionKind::Cover=>"position_to_front",TransitionKind::Split=>"flip_horizontal",TransitionKind::Zoom=>"zoom_in"};
    Ctl::Big(C::new(id,zh,en,icon,move |v,_,cx|v.set_transition(|t|{t.kind=kind;},cx)).on(move |v|v.transition().kind==kind).enabled(not_master))
}
fn transition_directions()->Items<SlidesView> {
    Rc::new(|v:&SlidesView| {
        let split=v.transition().kind==TransitionKind::Split;
        let opts:Vec<(Direction,&'static str,&'static str)>=if split {vec![(Direction::Left,"垂直向外","Vertical out"),(Direction::Up,"水平向外","Horizontal out")]} else {vec![(Direction::Left,"自右侧","From right"),(Direction::Right,"自左侧","From left"),(Direction::Up,"自底部","From bottom"),(Direction::Down,"自顶部","From top")]};
        opts.into_iter().map(|(d,zh,en)|Item::new(zh,en,Some("arrow_right"),move |v:&mut SlidesView,_,cx|v.set_transition(|t|t.dir=d,cx))).collect()
    })
}
fn transition_speeds()->Items<SlidesView> {
    fixed([("快速（0.25 秒）","Fast (0.25 s)",0.25),("中速（0.45 秒）","Medium (0.45 s)",0.45),("慢速（1 秒）","Slow (1 s)",1.0)].into_iter().map(|(zh,en,sp)|Item::new(zh,en,Some("play"),move |v:&mut SlidesView,_,cx|v.set_transition(|t|t.speed=sp,cx))).collect())
}
fn advance_times()->Items<SlidesView> {
    let mut items=vec![Item::new("单击鼠标时","On mouse click",Some("play"),|v:&mut SlidesView,_,cx|v.set_transition(|t|t.advance=None,cx))];
    for (zh,en,s) in [("2 秒后","After 2 s",2.),("3 秒后","After 3 s",3.),("5 秒后","After 5 s",5.),("10 秒后","After 10 s",10.),("30 秒后","After 30 s",30.)] {
        items.push(Item::new(zh,en,Some("play"),move |v:&mut SlidesView,_,cx|v.set_transition(|t|t.advance=Some(s),cx)));
    }
    fixed(items)
}
fn line_spacings()->Items<SlidesView> {
    let mut items:Vec<Item<SlidesView>>=[1.0f32,1.15,1.5,2.0,2.5,3.0].into_iter().map(|v|Item::text(format!("{v}"),Some("text_paragraph"),move |v2:&mut SlidesView,_,cx|v2.style_paras(move |p|p.line_spacing=(v!=1.0).then_some(v),cx))).collect();
    for (zh,en,b,a) in [("段前 0 磅 / 段后 0 磅","Before 0 pt / After 0 pt",None,None),("段前 6 磅","Before 6 pt",Some(6.),None),("段后 6 磅","After 6 pt",None,Some(6.)),("段前段后各 12 磅","12 pt before and after",Some(12.),Some(12.))] {
        items.push(Item::new(zh,en,Some("text_paragraph"),move |v:&mut SlidesView,_,cx|v.style_paras(move |p| {p.space_before=b;p.space_after=a;},cx)));
    }
    fixed(items)
}
fn slide_sizes()->Items<SlidesView> {
    fixed(super::design::SIZES.iter().map(|&(zh,en,w,h)|Item::new(zh,en,Some("slide_layout"),move |v:&mut SlidesView,_,cx|v.resize_slides(w,h,cx))).collect())
}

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
    let a = |zh, en, icon, to: &'static str| Item::new(zh, en, Some(icon), move |v: &mut SlidesView, w, cx| v.arrange(to, w, cx));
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
            Ctl::Icon(C::new("sl-font-dialog", "字体…", "Font…", "text_font", |v, w, cx| v.open_text_dlg(false, w, cx)).enabled(|v| v.text_dlg_enabled())),
        ]),
        Ctl::Row(vec![
            Ctl::Icon(C::new("sl-b", "加粗", "Bold", "text_bold", |v, _, cx| { let on = !v.runs_all(|r| r.bold); v.style_runs(move |r, _| r.bold = on, cx) }).on(|v| v.runs_all(|r| r.bold)).enabled(has_sel)),
            Ctl::Icon(C::new("sl-i", "倾斜", "Italic", "text_italic", |v, _, cx| { let on = !v.runs_all(|r| r.italic); v.style_runs(move |r, _| r.italic = on, cx) }).on(|v| v.runs_all(|r| r.italic)).enabled(has_sel)),
            Ctl::Icon(C::new("sl-u", "下划线", "Underline", "text_underline", |v, _, cx| { let on = !v.runs_all(|r| r.underline); v.style_runs(move |r, _| r.underline = on, cx) }).on(|v| v.runs_all(|r| r.underline)).enabled(has_sel)),
            Ctl::Icon(C::new("sl-s", "删除线", "Strikethrough", "text_strikethrough", |v, _, cx| { let on = !v.runs_all(|r| r.strike); v.style_runs(move |r, _| r.strike = on, cx) }).on(|v| v.runs_all(|r| r.strike)).enabled(has_sel)),
            Ctl::Icon(C::new("sl-sup", "上标", "Superscript", "text_superscript", |v, _, cx| { let on = !v.runs_all(|r| r.baseline > 0); v.style_runs(move |r, _| r.baseline = if on { 30000 } else { 0 }, cx) }).on(|v| v.runs_all(|r| r.baseline > 0)).enabled(has_sel)),
            Ctl::Icon(C::new("sl-sub", "下标", "Subscript", "text_subscript", |v, _, cx| { let on = !v.runs_all(|r| r.baseline < 0); v.style_runs(move |r, _| r.baseline = if on { -25000 } else { 0 }, cx) }).on(|v| v.runs_all(|r| r.baseline < 0)).enabled(has_sel)),
            Ctl::Menu {
                cmd: C::new("sl-highlight", "突出显示", "Highlight", "highlight", |v, _, cx| { let on = !v.runs_all(|r| r.highlight.is_some()); v.style_runs(move |r, _| r.highlight = on.then_some(0xFFFF00), cx) }).enabled(has_sel),
                items: palette(Some(("无颜色", "No color")), |v: &mut SlidesView, c, _, cx| v.style_runs(move |r, _| r.highlight = c, cx)),
                big: false,
            },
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
        Ctl::Menu { cmd: C::new("sl-arrange", "排列", "Arrange", "position_to_front", |v, w, cx| v.arrange("front", w, cx)).enabled(has_sel), items: arrange(), big: true },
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

pub fn ribbon() -> Rc<Ribbon<SlidesView>> { crate::ribbon::shared(build) }

fn build() -> Ribbon<SlidesView> {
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
            Ctl::Menu { cmd: C::new("sl-section", "节", "Section", "text_paragraph", |v, w, cx| v.open_section_dialog(w, cx)).enabled(not_master), items: fixed(vec![
                Item::new("新增节", "Add section", Some("add"), |v: &mut SlidesView, w, cx| v.open_section_dialog(w, cx)),
                Item::new("重命名节", "Rename section", Some("edit"), |v: &mut SlidesView, w, cx| { v.end_edit(w, cx); if let Some((at, _)) = v.pres.section_of(v.current).filter(|_| !v.editing) { v.go_to_slide(at); } v.open_section_dialog(w, cx) }),
                Item::new("删除节", "Remove section", Some("delete"), |v: &mut SlidesView, _, cx| v.remove_section(cx)),
            ]), big: false },
        ]),
        font_group(),
        group("段落", "Paragraph", "text_align_center", vec![Ctl::Col(vec![
            Ctl::Row(vec![
                Ctl::Icon(C::new("sl-al", "左对齐", "Align left", "text_align_left", |v, _, cx| v.align(Align::Left, cx)).enabled(has_sel)),
                Ctl::Icon(C::new("sl-ac", "居中", "Center", "text_align_center", |v, _, cx| v.align(Align::Center, cx)).enabled(has_sel)),
                Ctl::Icon(C::new("sl-ar", "右对齐", "Align right", "text_align_right", |v, _, cx| v.align(Align::Right, cx)).enabled(has_sel)),
                Ctl::Icon(C::new("sl-aj", "两端对齐", "Justify", "text_align_justify", |v, _, cx| v.align(Align::Justify, cx)).enabled(has_sel)),
            ]),
            Ctl::Row(vec![
                Ctl::Icon(C::new("sl-bullets", "项目符号", "Bullets", "text_bullet_list_ltr", |v, _, cx| v.toggle_bullet_marks(cx)).on(|v| v.paras_all(|p| p.bullet && !p.numbered)).enabled(has_sel)),
                Ctl::Icon(C::new("sl-numbering", "编号", "Numbering", "text_number_list_ltr", |v, _, cx| v.toggle_numbering(cx)).on(|v| v.paras_all(|p| p.bullet && p.numbered)).enabled(has_sel)),
                Ctl::Icon(C::new("sl-outdent", "降低列表级别", "Decrease list level", "text_indent_decrease_ltr", |v, _, cx| v.indent_paras(false, cx)).enabled(has_sel)),
                Ctl::Icon(C::new("sl-indent", "提高列表级别", "Increase list level", "text_indent_increase_ltr", |v, _, cx| v.indent_paras(true, cx)).enabled(has_sel)),
                Ctl::Icon(C::new("sl-para-dialog", "段落…", "Paragraph…", "text_paragraph", |v, w, cx| v.open_text_dlg(true, w, cx)).enabled(|v| v.text_dlg_enabled())),
                Ctl::Menu { cmd: C::new("sl-line-spacing", "行距", "Line spacing", "text_paragraph", |v, _, cx| { let next = if v.line_spacing().unwrap_or(1.) < 1.4 { Some(1.5) } else { None }; v.style_paras(move |p| p.line_spacing = next, cx) }).enabled(has_sel), items: line_spacings(), big: false },
                Ctl::Menu { cmd: C::new("sl-text-dir", "文字方向", "Text direction", "orientation", |v, _, cx| { let next = if v.text_vert() == Some(pureoffice_slides::art::Vert::Horz) { pureoffice_slides::art::Vert::EaVert } else { pureoffice_slides::art::Vert::Horz }; v.set_vert(next, cx) }).enabled(|v| v.has_text_selected()), items: text_directions(), big: false },
            ]),
        ])]),
        drawing_group(),
        group("编辑", "Editing", "arrow_undo", vec![Ctl::Col(vec![
            Ctl::Small(C::new("sl-undo", "撤销", "Undo", "arrow_undo", |v, _, cx| v.undo(cx)).keys("⌘Z")),
            Ctl::Small(C::new("sl-redo", "重做", "Redo", "arrow_redo", |v, _, cx| v.redo(cx)).keys("⇧⌘Z")),
        ]), Ctl::Col(vec![
            Ctl::Small(C::new("sl-painter", "格式刷", "Format Painter", "paint_brush", |v, _, cx| v.toggle_painter(cx)).on(|v| v.painter_on()).enabled(|v| v.selected.is_some())),
            Ctl::Small(C::new("sl-find", "查找", "Find", "search", |v, w, cx| v.open_find(false, w, cx)).keys("⌘F")),
            Ctl::Small(C::new("sl-replace", "替换", "Replace", "edit", |v, w, cx| v.open_find(true, w, cx)).keys("⌘H")),
        ])]),
    ]);
    let insert = tab("sl-insert", "插入", "Insert", vec![
        group("幻灯片", "Slides", "slide_add", vec![Ctl::Menu { cmd: C::new("sl-new2", "新建幻灯片", "New slide", "slide_add", |v, _, cx| v.new_slide(cx)), items: layouts(), big: true }]),
        group("表格", "Tables", "table", vec![Ctl::Menu { cmd: C::new("sl-table-insert", "表格", "Table", "table", |v, _, cx| v.insert_table(3, 3, cx)), items: table_sizes(), big: true }]),
        group("文本", "Text", "textbox", vec![
            Ctl::Big(C::new("sl-textbox", "文本框", "Text box", "textbox", |v, _, cx| v.insert_shape("rect", true, cx))),
            Ctl::Menu { cmd: C::new("sl-wordart", "艺术字", "WordArt", "text_t", |v, w, cx| v.insert_wordart(0, w, cx)).enabled(not_master), items: fixed(super::wordart::wordart_items(true)), big: true },
            Ctl::Big(C::new("sl-header-footer", "页眉和页脚", "Header & Footer", "document_footer", |v, w, cx| v.open_footer_dialog(w, cx)).enabled(not_master)),
        ]),
        group("图像", "Images", "image", vec![Ctl::Big(C::new("sl-picture", "图片", "Picture", "image", |v, w, cx| v.insert_picture(w, cx)))]),
        group("媒体", "Media", "play", vec![
            Ctl::Big(C::new("sl-media", "音频/视频", "Audio/Video", "play", |v, w, cx| v.insert_media(w, cx)).enabled(not_master)),
            Ctl::Small(C::new("sl-media-play", "播放/停止", "Play/Stop", "play", |v, _, cx| v.toggle_selected_media(cx)).enabled(|v| v.has_media_selected()).on(|v| v.media_playing().is_some())),
        ]),
        group("链接", "Links", "link", vec![
            Ctl::Big(C::new("sl-link", "超链接", "Link", "link", |v, w, cx| v.open_link_dialog(w, cx)).keys("⌘K").enabled(has_sel)),
            Ctl::Menu { cmd: C::new("sl-action", "动作", "Action", "arrow_right", |v, _, cx| v.set_click_action(super::actions::Pick::Next, cx)).enabled(|v| v.action_enabled()), items: Rc::new(super::actions::action_items), big: true },
            Ctl::Menu { cmd: C::new("sl-zoom", "缩放定位", "Zoom", "zoom_in", |v, w, cx| { let t = (v.current + 1) % v.pres.slides.len().max(1); v.insert_zoom(t, w, cx) }).enabled(|v| !v.in_master_mode() && v.pres.slides.len() > 1), items: Rc::new(super::actions::zoom_items), big: true },
        ]),
        group("插图", "Illustrations", "shapes", vec![
            Ctl::Menu { cmd: C::new("sl-shapes2", "形状", "Shapes", "shapes", |v, _, cx| v.insert_shape("rect", false, cx)), items: shapes(), big: true },
            Ctl::Big(C::new("sl-line-ins", "直线", "Line", "line", |v, _, cx| v.insert_shape("line", false, cx))),
            Ctl::Big(C::new("sl-arrow-ins", "箭头", "Arrow", "arrow_right", |v, _, cx| v.insert_shape("arrow", false, cx))),
            Ctl::Menu { cmd:C::new("sl-chart","图表","Chart","chart_multiple",|v,w,cx|v.insert_chart(ChartKind::Column,w,cx)),items:fixed(ChartKind::ALL.into_iter().map(|k|{let (zh,en)=k.label();Item::new(zh,en,Some("chart_multiple"),move |v:&mut SlidesView,w,cx|v.insert_chart(k,w,cx))}).collect()),big:true },
            Ctl::Menu { cmd:C::new("sl-smartart","SmartArt","SmartArt","shapes",|v,w,cx|v.insert_smartart(Layout::Process,w,cx)),items:fixed(vec![
                Item::new("流程图","Process",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Process,w,cx)),
                Item::new("层级图","Hierarchy",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Hierarchy,w,cx)),
                Item::new("循环图","Cycle",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Cycle,w,cx)),
                Item::new("列表","List",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::List,w,cx)),
                Item::new("网格","Grid",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Grid,w,cx)),
                Item::new("放射图","Radial",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Radial,w,cx)),
                Item::new("金字塔","Pyramid",None,|v:&mut SlidesView,w,cx|v.insert_smartart(Layout::Pyramid,w,cx)),
            ]),big:true },
        ]),
    ]);
    let design = tab("sl-design", "设计", "Design", vec![
        group("主题", "Themes", "color", vec![
            Ctl::Custom { width: 8. * 62., shows: Rc::new(|v: &SlidesView| format!("{:?}", v.current_theme())), render: Rc::new(|v: &SlidesView, _, cx| v.theme_gallery(cx)) },
            Ctl::Col(vec![
                Ctl::Menu { cmd: C::new("sl-theme", "主题", "Themes", "color", |v, w, cx| { let next = v.current_theme().map_or(0, |i| (i + 1) % pureoffice_slides::themes::THEMES.len()); v.apply_theme(next, w, cx) }).enabled(not_master), items: super::scheme::theme_items(), big: false },
                Ctl::Menu { cmd: C::new("sl-colors", "颜色", "Colors", "paint_brush", |v, w, cx| v.set_color_scheme(0, w, cx)).enabled(not_master), items: super::scheme::color_items(), big: false },
                Ctl::Menu { cmd: C::new("sl-fonts", "字体", "Fonts", "text_font", |v, w, cx| v.set_font_scheme(0, w, cx)).enabled(not_master), items: super::scheme::font_items(), big: false },
            ]),
        ]),
        group("自定义", "Customize", "slide_layout", vec![
            Ctl::Menu { cmd: C::new("sl-size", "幻灯片大小", "Slide size", "slide_layout", |v, _, cx| { let (_, _, w, h) = super::design::SIZES[if v.size_is(12_192_000, 6_858_000) { 1 } else { 0 }]; v.resize_slides(w, h, cx) }).enabled(not_master), items: slide_sizes(), big: true },
            Ctl::Menu { cmd: C::new("sl-bg", "背景颜色", "Background color", "paint_brush", |v, _, cx| { let c = v.last_fill; v.set_slide_background(Some(c), false, cx) }).enabled(not_master), items: palette(Some(("重置背景", "Reset background")), |v: &mut SlidesView, c, _, cx| { if let Some(c) = c { v.last_fill = c } v.set_slide_background(c, false, cx) }), big: true },
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-bg-all", "背景应用到全部", "Apply background to all", "paint_brush", |v, _, cx| v.background_to_all(cx)).enabled(not_master)),
                Ctl::Small(C::new("sl-bg-reset", "重置背景", "Reset background", "dismiss", |v, _, cx| v.set_slide_background(None, false, cx)).enabled(not_master)),
            ]),
        ]),
    ]);
    let transitions = tab("sl-transitions", "切换", "Transitions", vec![
        group("切换到此幻灯片", "Transition to this slide", "slide_layout", vec![
            transition_kind("sl-tr-none", TransitionKind::None),
            transition_kind("sl-tr-cut", TransitionKind::Cut),
            transition_kind("sl-tr-fade", TransitionKind::Fade),
            transition_kind("sl-tr-wipe", TransitionKind::Wipe),
            transition_kind("sl-tr-push", TransitionKind::Push),
            transition_kind("sl-tr-cover", TransitionKind::Cover),
            transition_kind("sl-tr-split", TransitionKind::Split),
            transition_kind("sl-tr-zoom", TransitionKind::Zoom),
        ]),
        group("效果选项", "Effect options", "arrow_right", vec![
            Ctl::Menu { cmd: C::new("sl-tr-dir", "方向", "Direction", "arrow_right", |v, _, cx| v.set_transition(|t| t.dir = Direction::Left, cx)).enabled(|v| not_master(v) && v.transition().kind.directional()), items: transition_directions(), big: true },
            Ctl::Menu { cmd: C::new("sl-tr-speed", "速度", "Duration", "play", |v, _, cx| v.set_transition(|t| t.speed = 0.45, cx)).enabled(|v| not_master(v) && !matches!(v.transition().kind, TransitionKind::None | TransitionKind::Cut)), items: transition_speeds(), big: true },
        ]),
        group("计时", "Timing", "history", vec![
            Ctl::Menu { cmd: C::new("sl-tr-advance", "自动换片", "Advance slide", "history", |v, _, cx| v.set_transition(|t| t.advance = if t.advance.is_some() { None } else { Some(5.) }, cx)).on(|v| v.transition().advance.is_some()).enabled(not_master), items: advance_times(), big: true },
            Ctl::Small(C::new("sl-tr-all", "应用到全部", "Apply to all", "copy", |v, _, cx| v.transition_to_all(cx)).enabled(not_master)),
        ]),
        group("预览", "Preview", "play", vec![Ctl::Big(C::new("sl-tr-preview", "预览", "Preview", "play", |v, w, cx| { let c = v.current; v.start_show(c, w, cx) }).enabled(not_master))]),
    ]);
    let format = tab("sl-format", "形状格式", "Shape Format", vec![
        group("图表与图示", "Charts & diagrams", "table", vec![
            Ctl::Small(C::new("sl-smartart-nodes","节点","Nodes","edit",|v,w,cx|v.edit_smartart(false,w,cx)).enabled(has_smartart)),
            Ctl::Small(C::new("sl-smartart-connections","连接","Connections","link",|v,w,cx|v.edit_smartart(true,w,cx)).enabled(has_smartart)),
            Ctl::Big(C::new("sl-diagram-edit","编辑数据","Edit data","edit",|v,w,cx|v.edit_diagram(w,cx)).enabled(has_sel)),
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
        group("艺术字样式", "WordArt styles", "text_t", vec![
            Ctl::Menu { cmd: C::new("sl-wordart-style", "快速样式", "Quick styles", "text_t", |v, _, cx| v.apply_wordart(0, cx)).enabled(|v| v.has_text_selected()), items: fixed(super::wordart::wordart_items(false)), big: true },
            Ctl::Col(vec![
                Ctl::Menu { cmd: C::new("sl-text-outline", "文本轮廓", "Text outline", "pen", |v, _, cx| v.set_text_art(|a| a.outline = Some((0x000000, 0.75)), cx)).enabled(|v| v.has_text_selected()), items: palette(Some(("无轮廓", "No outline")), |v: &mut SlidesView, c, _, cx| v.set_text_art(move |a| a.outline = c.map(|c| (c, a.outline.map_or(0.75, |o| o.1))), cx)), big: false },
                Ctl::Menu { cmd: C::new("sl-text-effects", "文本效果", "Text effects", "highlight", |v, _, cx| v.set_text_art(|a| a.shadow = !a.shadow, cx)).enabled(|v| v.has_text_selected()), items: text_effects(), big: false },
                Ctl::Menu { cmd: C::new("sl-text-warp", "转换", "Transform", "text_t", |v, _, cx| v.set_warp("textCurveUp", cx)).enabled(|v| v.has_text_selected()), items: fixed(super::wordart::warp_items()), big: false },
            ]),
        ]),
        group("排列", "Arrange", "position_to_front", vec![
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-front", "置于顶层", "Bring to front", "position_to_front", |v, w, cx| v.arrange("front", w, cx)).enabled(has_sel)),
                Ctl::Small(C::new("sl-back", "置于底层", "Send to back", "position_to_back", |v, w, cx| v.arrange("back", w, cx)).enabled(has_sel)),
                Ctl::Small(C::new("sl-selpane", "选择窗格", "Selection Pane", "select_all_on", |v, _, cx| v.toggle_selpane(cx)).on(|v| v.selpane_on())),
            ]),
            Ctl::Menu { cmd: C::new("sl-align2", "对齐", "Align", "align_left", |v, _, cx| v.align_shape("center", cx)).enabled(has_sel), items: aligns(), big: true },
            Ctl::Menu { cmd: C::new("sl-rotate2", "旋转", "Rotate", "arrow_rotate_clockwise", |v, _, cx| v.rotate(90., cx)).enabled(has_sel), items: rotations(), big: true },
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-group", "组合", "Group", "apps", |v, _, cx| v.group_selected(cx)).enabled(has_sel).keys("⌘G")),
                Ctl::Small(C::new("sl-ungroup", "取消组合", "Ungroup", "grid", |v, _, cx| v.ungroup_selected(cx)).enabled(|v|has_sel(v)&&v.sel_ixs().iter().any(|&i|v.active_shape(i).is_some_and(|s|s.kind==Kind::Group&&s.diagram_parts.is_none())))),
            ]),
        ]),
        group("图片", "Picture", "image", vec![
            Ctl::Menu { cmd: C::new("sl-crop", "裁剪", "Crop", "image", |v, _, cx| v.crop_picture(Some(1.), cx)).enabled(|v| v.picture_selected()), items: fixed(vec![
                Item::new("裁剪为 1:1", "Crop to 1:1", Some("image"), |v: &mut SlidesView, _, cx| v.crop_picture(Some(1.), cx)),
                Item::new("裁剪为 4:3", "Crop to 4:3", Some("image"), |v: &mut SlidesView, _, cx| v.crop_picture(Some(4. / 3.), cx)),
                Item::new("裁剪为 3:4", "Crop to 3:4", Some("image"), |v: &mut SlidesView, _, cx| v.crop_picture(Some(3. / 4.), cx)),
                Item::new("裁剪为 16:9", "Crop to 16:9", Some("image"), |v: &mut SlidesView, _, cx| v.crop_picture(Some(16. / 9.), cx)),
                Item::new("裁剪为 9:16", "Crop to 9:16", Some("image"), |v: &mut SlidesView, _, cx| v.crop_picture(Some(9. / 16.), cx)),
                Item::new("重置裁剪", "Reset crop", Some("dismiss"), |v: &mut SlidesView, _, cx| v.crop_picture(None, cx)),
            ]), big: true },
        ]),
        group("外来图示", "Foreign diagrams", "shapes", vec![
            Ctl::Small(C::new("sl-smartart-cache-copy","可编辑缓存副本","Editable cache copy","copy",|v,w,cx|v.editable_cache_copy(w,cx)).enabled(has_foreign_smartart)),
            Ctl::Small(C::new("sl-smartart-layout-copy","执行布局副本","Execute layout copy","shapes",|v,w,cx|v.execute_layout_copy(w,cx)).enabled(has_foreign_smartart)),
        ]),
    ]);
    let view = tab("sl-view", "视图", "View", vec![
        group("演示文稿视图", "Presentation views", "slide_layout", vec![
            Ctl::Big(C::new("sl-normal-view", "普通", "Normal", "slide_text", |v, w, cx| if v.sorter { v.toggle_sorter(w, cx) }).on(|v| !v.sorter && !v.in_master_mode())),
            Ctl::Big(C::new("sl-sorter-view", "幻灯片浏览", "Slide sorter", "grid", |v, w, cx| v.toggle_sorter(w, cx)).on(|v| v.sorter).enabled(not_master)),
        ]),
        group("显示", "Show", "grid", vec![
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-ruler", "标尺", "Ruler", "line_horizontal_1", |v, _, cx| v.toggle_ruler(cx)).on(|v| v.ext.guides.ruler)),
                Ctl::Small(C::new("sl-gridlines", "网格线", "Gridlines", "grid", |v, _, cx| v.toggle_gridlines(cx)).on(|v| v.ext.guides.gridlines)),
                Ctl::Small(C::new("sl-guides", "参考线", "Guides", "border_outside", |v, _, cx| v.toggle_guides(cx)).on(|v| v.pres.view.show_guides)),
            ]),
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-snap-grid", "对象与网格对齐", "Snap to grid", "align_left", |v, _, cx| v.toggle_snap_grid(cx)).on(|v| v.pres.view.snap_grid)),
            ]),
            Ctl::Menu { cmd: C::new("sl-guide-add", "添加参考线", "Add guide", "border_outside", |v, _, cx| v.add_guide(false, None, cx)), items: fixed(vec![
                    Item::new("添加垂直参考线", "Add vertical guide", Some("border_outside"), |v: &mut SlidesView, _, cx| v.add_guide(false, None, cx)),
                    Item::new("添加水平参考线", "Add horizontal guide", Some("line_horizontal_1"), |v: &mut SlidesView, _, cx| v.add_guide(true, None, cx)),
                    Item::new("删除全部参考线", "Delete all guides", Some("delete"), |v: &mut SlidesView, _, cx| v.clear_guides(cx)),
                ]), big: true },
            Ctl::Menu { cmd: C::new("sl-grid-spacing", "网格间距", "Grid spacing", "grid", |v, _, cx| v.set_grid_spacing(72008, cx)), items: fixed([("0.1 厘米", "0.1 cm", 36_000i64), ("0.2 厘米", "0.2 cm", 72_008), ("0.5 厘米", "0.5 cm", 180_000), ("1 厘米", "1 cm", 360_000), ("2 厘米", "2 cm", 720_000)].into_iter().map(|(zh, en, e)| Item::new(zh, en, Some("grid"), move |v: &mut SlidesView, _, cx| v.set_grid_spacing(e, cx))).collect()), big: true },
        ]),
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
            Ctl::Big(C::new("sl-presenter", "演讲者视图", "Presenter view", "panel_left", |v,w,cx|v.start_presenter(w,cx))),
            Ctl::Menu { cmd: C::new("sl-custom-show", "自定义放映", "Custom show", "navigation", |v, w, cx| if v.pres.custom_shows.is_empty() { v.open_custom_show(None, w, cx) } else { v.play_custom_show(0, w, cx) }).enabled(not_master), items: Rc::new(super::actions::custom_show_items), big: true },
        ]),
        group("设置", "Set up", "eye", vec![
            Ctl::Big(C::new("sl-hide-slide", "隐藏幻灯片", "Hide slide", "eye", |v, _, cx| v.toggle_hidden(cx)).on(|v| v.current_hidden()).enabled(not_master)),
            Ctl::Big(C::new("sl-rehearse", "排练计时", "Rehearse timings", "history", |v, w, cx| v.rehearse(w, cx)).enabled(|v| not_master(v) && v.show.is_none())),
            Ctl::Big(C::new("sl-loop-show", "循环放映", "Loop until Esc", "arrow_sync", |v, _, cx| v.toggle_loop_show(cx)).on(|v| v.pres.loop_show()).enabled(not_master)),
        ]),
        group("导出", "Export", "image", vec![
            Ctl::Big(C::new("sl-export-image", "导出为图片", "Export as picture", "image", |v, w, cx| v.export_slide_image(w, cx)).enabled(not_master)),
        ]),
        group("打印", "Print", "print", vec![
            Ctl::Big(C::new("sl-print-preview", "打印预览", "Print preview", "print", |_, _, cx| cx.emit(crate::office::DocViewEvent::PrintPreview)).keys("⌘P")),
            Ctl::Menu { cmd: C::new("sl-handout", "讲义", "Handouts", "document_one_page", |v, w, cx| v.export_handout(super::handout::Handout::Slides(3), w, cx)), items: fixed(super::handout::handout_items()), big: true },
        ]),
    ]);
    let animations=tab("sl-animation","动画","Animations",vec![
        group("对象动画","Object animation","play",vec![
            Ctl::Menu {cmd:C::new("sl-animation-add","添加动画","Add animation","play",|v,w,cx|v.add_animation(Effect::Appear,false,w,cx)).enabled(|v|v.animation_editable()&&has_sel(v)),items:animation_effects(true),big:true},
            Ctl::Menu {cmd:C::new("sl-animation-effect","效果","Effect","shapes",|v,_,cx|v.set_animation_effect(Effect::Fade,false,cx)).enabled(animation_selected),items:animation_effects(false),big:true},
            Ctl::Menu {cmd:C::new("sl-animation-options","效果选项","Effect options","settings",|_,_,_|{}).enabled(animation_selected),items:animation_options(),big:true},
            Ctl::Menu {cmd:C::new("sl-animation-color","强调颜色","Emphasis color","paint_brush",|v,_,cx|v.change_animation(|a|a.color=0xC00000,cx)).enabled(|v|animation_selected(v)&&selected_effect(v)==Some(Effect::Color)),items:palette(None,|v:&mut SlidesView,c,_,cx|if let Some(c)=c {v.change_animation(|a|a.color=c,cx)}),big:true},
            Ctl::Menu {cmd:C::new("sl-animation-direction","方向","Direction","arrow_right",|v,_,cx|v.change_animation(|a|a.direction=pureoffice_slides::Direction::Left,cx)).enabled(|v|animation_selected(v)&&v.animation_index().is_some_and(|i|matches!(v.pres.slides[v.current].animations.effects[i].effect,Effect::Fly|Effect::Wipe))),items:animation_directions(),big:true},
            Ctl::Menu {cmd:C::new("sl-animation-trigger","开始","Start","history",|v,_,cx|v.change_animation(|a|a.trigger=Trigger::Click,cx)).enabled(animation_selected),items:animation_triggers(),big:true},
        ]),
        group("管理","Manage","play",vec![
            Ctl::Big(C::new("sl-animation-pane","动画窗格","Animation pane","text_bullet_list_square",|v,_,cx|v.toggle_animation_pane(cx)).on(|v|v.animation.pane).enabled(|v|!v.in_master_mode())),
            Ctl::Small(C::new("sl-animation-up","提前","Move earlier","arrow_up",|v,_,cx|v.move_animation(-1,cx)).enabled(animation_selected)),
            Ctl::Small(C::new("sl-animation-down","推后","Move later","arrow_down",|v,_,cx|v.move_animation(1,cx)).enabled(animation_selected)),
            Ctl::Small(C::new("sl-animation-delete","删除动画","Delete animation","dismiss",|v,_,cx|v.delete_animation(cx)).enabled(animation_selected)),
            Ctl::Big(C::new("sl-animation-preview","预览","Preview","eye",|v,w,cx|v.start_show(v.current,w,cx))),
        ]),
    ]);
    // 表格工具: only while a table is selected; 插入 › 表格 opens it.
    let table = contextual_tab("sl-table", "表格工具", "Table", is_table, vec![
        group("行和列", "Rows & Columns", "table_insert_row", vec![
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-trow", "在下方插入行", "Insert row below", "table_insert_row", |v, w, cx| v.table_insert(true, w, cx))),
                Ctl::Small(C::new("sl-tcol", "在右侧插入列", "Insert column right", "table_insert_column", |v, w, cx| v.table_insert(false, w, cx))),
            ]),
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-trowdel", "删除行", "Delete row", "table_delete_row", |v, w, cx| v.table_delete(true, w, cx)).enabled(|v| table_dims(v).0 > 1)),
                Ctl::Small(C::new("sl-tcoldel", "删除列", "Delete column", "table_delete_column", |v, w, cx| v.table_delete(false, w, cx)).enabled(|v| table_dims(v).1 > 1)),
            ]),
        ]),
        group("合并", "Merge", "table_cells_merge", vec![
            Ctl::Big(C::new("sl-tmerge", "合并单元格", "Merge cells", "table_cells_merge", |v, w, cx| v.table_merge(false, w, cx)).enabled(|v| merge_state(v).0)),
            Ctl::Big(C::new("sl-tunmerge", "拆分单元格", "Split cells", "grid", |v, w, cx| v.table_merge(true, w, cx)).enabled(|v| merge_state(v).1)),
        ]),
        group("单元格", "Cells", "paint_brush", vec![
            Ctl::Menu { cmd: C::new("sl-tfill", "底纹", "Shading", "paint_brush", |v, _, cx| { let c = v.last_fill; v.set_fill(Some(c), cx) }), items: palette(Some(("无填充", "No fill")), |v: &mut SlidesView, c, _, cx| v.set_fill(c, cx)), big: true },
            Ctl::Big(C::new("sl-tdel", "删除表格", "Delete table", "delete", |v, _, cx| v.delete_shape(cx))),
        ]),
    ]);
    let review = tab("sl-review", "审阅", "Review", vec![
        crate::spell::ribbon_group::<SlidesView>("sl-rv-spell", "sl-rv-spell-live"),
        group("批注", "Comments", "comment", vec![
            Ctl::Big(C::new("sl-comment-new", "新建批注", "New comment", "comment", |v, w, cx| v.new_comment(w, cx)).enabled(not_master)),
            Ctl::Col(vec![
                Ctl::Small(C::new("sl-comment-prev", "上一条", "Previous", "arrow_up", |v, w, cx| v.step_comment(false, w, cx))),
                Ctl::Small(C::new("sl-comment-next", "下一条", "Next", "arrow_down", |v, w, cx| v.step_comment(true, w, cx))),
                Ctl::Small(C::new("sl-comment-delete", "删除批注", "Delete comment", "delete", |v, _, cx| if let Some(i) = v.ext.comments.selected { v.delete_comment(i, None, cx) }).enabled(|v| v.ext.comments.show && v.ext.comments.selected.is_some_and(|i| v.pres.slides.get(v.current).is_some_and(|s| i < s.comments.len())))),
            ]),
            Ctl::Big(C::new("sl-comment-show", "显示批注", "Show comments", "eye", |v, _, cx| v.toggle_comments(cx)).on(|v| v.ext.comments.show).enabled(not_master)),
        ]),
    ]);
    Ribbon { family: Family::Slides, tabs: vec![home, insert, design, transitions, animations, format, show, review, view, table], file: Rc::new(|_v: &mut SlidesView, _, _, cx| cx.emit(DocViewEvent::Backstage)), state: |v| &mut v.ribbon }
}

#[cfg(test)]
mod tests {
    use super::SlidesView;
    use crate::office::DocView;
    use gpui::{AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, Modifiers, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window, div, px, size};

    /// The office window's part: the view hands its ribbon up.
    struct Host { slides: Entity<SlidesView> }
    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let ribbon = self.slides.update(cx, |v, cx| v.ribbon(window, cx).expect("Slides ribbon"));
            div().size_full().flex().flex_col().child(ribbon).child(div().flex_1().child(self.slides.clone()))
        }
    }

    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }

    /// The office window around the view: its root takes the focus of clicks
    /// that nothing inside keeps.
    struct Shell { slides: Entity<SlidesView>, focus: FocusHandle }
    impl Render for Shell {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let ribbon = self.slides.update(cx, |v, cx| v.ribbon(window, cx).expect("Slides ribbon"));
            div().size_full().flex().flex_col().track_focus(&self.focus).key_context("Office").child(ribbon).child(div().flex_1().child(self.slides.clone()))
        }
    }

    #[gpui::test]
    fn cmd_m_adds_a_slide_after_ribbon_clicks_but_not_while_typing(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        // ⌘M is also the window's 最小化 binding.
        cx.update(crate::app::bind_keys);
        let (shell, cx) = cx.add_window_view(|window, cx| Shell { slides: cx.new(|cx| SlidesView::build(pureoffice_slides::Presentation::new(), None, "New slide".into(), window, cx)), focus: cx.focus_handle() });
        let view = shell.update(cx, |h, _| h.slides.clone());
        cx.simulate_resize(size(px(1500.), px(1000.)));
        draw(cx);
        let state = |cx: &mut VisualTestContext| view.update(cx, |v, _| (v.pres.slides.len(), v.current));
        // A shape selected on the canvas: the new slide goes after the current one.
        view.update_in(cx, |v, window, cx| { v.selected = Some(0); window.focus(&v.focus); cx.notify(); });
        draw(cx);
        cx.simulate_keystrokes("cmd-m");
        assert_eq!(state(cx), (2, 1));
        view.update(cx, |v, _| assert_eq!(v.selected, None));
        // After Ribbon commands (复制幻灯片, 上移) and with a shape selected, ⌘M still reaches the slides.
        for id in ["sl-dup", "sl-up"] {
            draw(cx);
            let at = cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} on the Ribbon")).center();
            let before = state(cx);
            cx.simulate_click(at, Modifiers::default());
            view.update(cx, |v, cx| { v.selected = Some(0); cx.notify(); });
            draw(cx);
            let shell_focus = shell.update(cx, |s, _| s.focus.clone());
            assert!(!cx.update(|window, _| shell_focus.is_focused(window)), "{id}: the shell does not take the keys");
            let mid = state(cx);
            cx.simulate_keystrokes("cmd-m");
            assert_eq!(state(cx), (mid.0 + 1, mid.1 + 1), "{id} (from {before:?}): ⌘M adds after the current slide");
        }
        // Typing in a text box: ⌘M adds nothing and the caret stays.
        view.update_in(cx, |v, window, cx| { v.selected = Some(0); v.begin_edit(window, cx); });
        cx.run_until_parked();
        draw(cx);
        let before = state(cx);
        cx.simulate_keystrokes("cmd-m");
        assert_eq!(state(cx), before);
        cx.simulate_input("abc");
        view.update(cx, |v, _| { assert!(v.rich.is_some()); assert_eq!(pureoffice_slides::rich::flat(&v.rich_body().unwrap()), "abc"); });
        // A Ribbon click while typing keeps the caret.
        let bold = cx.debug_bounds("sl-b").expect("加粗").center();
        cx.simulate_click(bold, Modifiers::default());
        draw(cx);
        view.update_in(cx, |v, window, _| assert!(v.rich_focus().is_some_and(|f| f.is_focused(window)), "still typing after the Ribbon click"));
        cx.simulate_keystrokes("escape");
        // Typing notes: ⌘M adds nothing either.
        view.update_in(cx, |v, window, cx| window.focus(&v.notes.focus_handle(cx)));
        let before = state(cx);
        cx.simulate_keystrokes("cmd-m");
        assert_eq!(state(cx), before);
    }

    #[gpui::test]
    fn table_tools_show_only_while_a_table_is_selected(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let (host, cx) = cx.add_window_view(|window, cx| Host { slides: cx.new(|cx| SlidesView::build(pureoffice_slides::Presentation::new(), None, "Table tools".into(), window, cx)) });
        let view = host.update(cx, |h, _| h.slides.clone());
        let tab_id = |cx: &mut VisualTestContext| view.update(cx, |v, _| super::ribbon().tabs[v.ribbon.tab].id);
        cx.simulate_resize(size(px(1500.), px(1000.)));
        draw(cx);
        assert!(cx.debug_bounds("sl-trow").is_none(), "no 表格工具 without a table");
        view.update(cx, |v, cx| v.insert_table(4, 3, cx));
        draw(cx);
        assert_eq!(tab_id(cx), "sl-table", "插入 › 表格 opens 表格工具");
        view.update(cx, |v, _| { let s = v.table_shape().unwrap(); assert_eq!((s.table.len(), s.table[0].len()), (4, 3)); });
        assert!(cx.debug_bounds("sl-trow").is_some());
        view.update(cx, |v, cx| { v.selected = None; cx.notify(); });
        draw(cx);
        // (debug_bounds keeps earlier frames' entries, so the tab is the check.)
        assert_eq!(tab_id(cx), "sl-home", "deselecting leaves for 开始");
    }
}
