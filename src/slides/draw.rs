//! Drawing a slide as GPUI elements at a given px-per-EMU scale: the
//! background, then each shape (fill, outline, preset geometry approximated
//! by corner radius, text, picture, table). Thumbnails, the canvas and the
//! slideshow all use this.

use super::{SlidesView, rgb_of};
use gpui::prelude::FluentBuilder;
use gpui::*;
use pureoffice_slides::{Align, Anchor, EMU_PER_PT, Kind, Shape, TextBody, geom};

/// `chrome`: draw editing aids (empty placeholder outlines and prompts).
pub fn slide(v: &mut SlidesView, ix: usize, scale: f32, chrome: bool) -> AnyElement {
    scene(v,ix,scale,chrome,false)
}
pub(super) fn playback(v:&mut SlidesView,ix:usize,scale:f32)->AnyElement {scene(v,ix,scale,false,true)}

/// A slide master or layout in master-editing view. Layouts also show the
/// master's non-placeholder decorations as their backdrop.
pub fn master(v: &mut SlidesView, part: &str, scale: f32, chrome: bool) -> AnyElement {
    let (w, h) = (v.pres.size.0 as f32 * scale, v.pres.size.1 as f32 * scale);
    let mut shapes = v.pres.master_backdrop_shapes(part);
    let bg = v.pres.master_background(part);
    shapes.extend(v.pres.master_shapes(part).unwrap_or(&[]).iter().cloned());
    let els: Vec<AnyElement> = shapes.iter().map(|s| shape(v, s, scale, chrome, false)).collect();
    div().relative().w(px(w)).h(px(h)).flex_none().overflow_hidden().bg(rgb_of(bg)).children(els).into_any_element()
}
fn scene(v:&mut SlidesView,ix:usize,scale:f32,chrome:bool,animate:bool)->AnyElement {
    let (w, h) = (v.pres.size.0 as f32 * scale, v.pres.size.1 as f32 * scale);
    let bg = v.pres.background(ix);
    let inherited=v.pres.background_picture(ix).into_iter().chain(v.pres.inherited_shapes(ix)).collect::<Vec<_>>();let mut els:Vec<AnyElement>=inherited.iter().map(|s|shape(v,s,scale,false,false)).collect();
    let shapes = v.pres.slides.get(ix).map(|s| s.shapes.clone()).unwrap_or_default();els.extend(shapes.iter().map(|s|shape(v,s,scale,chrome,animate)));
    div().relative().w(px(w)).h(px(h)).flex_none().overflow_hidden().bg(rgb_of(bg)).children(els).into_any_element()
}

fn shape(v:&mut SlidesView,s:&Shape,scale:f32,chrome:bool,animate:bool)->AnyElement {
    if !animate {return shape_body(v,s,scale,chrome,false);}
    let state=v.show.and_then(|i|v.pres.slides.get(i)).map(|slide|slide.animations.frame(s.id,v.animation.build,v.build_elapsed())).unwrap_or_default();
    if !state.visible||state.opacity<=0.||state.clip<=0.||state.scale<=0. {return div().into_any_element();}
    let (sw,sh)=(v.pres.size.0 as f32*scale,v.pres.size.1 as f32*scale);
    let dx=state.dx*(sw+s.w as f32*scale)+(s.x as f32+s.w as f32/2.)*scale*(1.-state.scale)+state.mx*sw;
    let dy=state.dy*(sh+s.h as f32*scale)+(s.y as f32+s.h as f32/2.)*scale*(1.-state.scale)+state.my*sh;
    // 陀螺旋 and 填充颜色 draw a changed copy of the shape.
    let changed;let s=if state.rot!=0.||state.tint.is_some() {
        let mut c=s.clone();c.rot+=state.rot;
        if let Some((to,p))=state.tint {let from=c.fill.unwrap_or(to);c.fill=Some(blend(from,to,p));c.fill_grad=None;}
        changed=c;&changed
    } else {s};
    let body=shape_body(v,s,scale*state.scale,chrome,true);
    let moved=div().absolute().left(px(dx)).top(px(dy)).w(px(sw)).h(px(sh)).opacity(state.opacity).child(body);
    if state.clip<1. {
        let (x,y,w,h)=(s.x as f32*scale,s.y as f32*scale,s.w as f32*scale,s.h as f32*scale);
        let (cx,cy,cw,ch)=match state.direction {pureoffice_slides::Direction::Left=>(x,y,w*state.clip,h),pureoffice_slides::Direction::Right=>(x+w*(1.-state.clip),y,w*state.clip,h),pureoffice_slides::Direction::Up=>(x,y,w,h*state.clip),pureoffice_slides::Direction::Down=>(x,y+h*(1.-state.clip),w,h*state.clip)};
        return div().absolute().left(px(cx)).top(px(cy)).w(px(cw)).h(px(ch)).overflow_hidden().child(div().absolute().left(px(-cx)).top(px(-cy)).w(px(sw)).h(px(sh)).child(moved)).into_any_element();
    }
    moved.into_any_element()
}
fn blend(a:u32,b:u32,t:f32)->u32 {let ch=|s:u32|{let (x,y)=(((a>>s)&0xFF) as f32,((b>>s)&0xFF) as f32);((x+(y-x)*t).round() as u32)<<s};ch(16)|ch(8)|ch(0)}
fn shape_body(v: &mut SlidesView, s: &Shape, scale: f32, chrome: bool,animate:bool) -> AnyElement {
    if s.hidden { return div().into_any_element(); }
    let (x, y, w, h) = (s.x as f32 * scale, s.y as f32 * scale, s.w as f32 * scale, s.h as f32 * scale);
    let mut el = div().absolute().left(px(x)).top(px(y)).w(px(w.max(1.))).h(px(h.max(1.)));
    match s.kind {
        Kind::Chart => return el.children(s.chart.as_ref().map(|c| crate::charts::view_with_axes(c,(w/600.).clamp(0.15,2.),s.chart_has_explicit_axes))).into_any_element(),
        Kind::SmartArt => return el.children(s.smart_art.as_ref().map(|d| super::diagrams::smartart_view(d,w,h))).into_any_element(),
        Kind::Group => return el.left(px(0.)).top(px(0.)).size_full().children(s.children.iter().map(|c| shape(v, c, scale, chrome,animate)).collect::<Vec<_>>()).into_any_element(),
        Kind::Picture => {
            if let Some(img) = s.image.as_deref().and_then(|p| v.image(p)) {
                // A playing video's frames cover its poster, cropped alike; not in thumbnails.
                let badge=v.media_badge(s,scale);let live=chrome||animate;
                if let Some([dx,dy,iw,ih])=pureoffice_core::pdf::picture_bounds(w,h,s.picture_crop()) {
                    let frame=if live {v.media_frame(s,Some([dx,dy,iw,ih]))} else {None};
                    return el.overflow_hidden().child(gpui::img(ImageSource::Render(img)).object_fit(ObjectFit::Fill).absolute().left(px(dx)).top(px(dy)).w(px(iw)).h(px(ih))).children(frame).children(badge).into_any_element();
                }
                let frame=if live {v.media_frame(s,None)} else {None};
                return el.child(gpui::img(ImageSource::Render(img)).object_fit(ObjectFit::Fill).size_full()).children(frame).children(badge).into_any_element();
            }
            return el.bg(rgb(0xEEEEEE)).border_1().border_color(rgb(0xBBBBBB)).into_any_element();
        }
        Kind::Table => {
            let sel = v.cell_sel.filter(|c| c.0 == s.id);
            let selected_range=sel.and_then(|(_,r0,c0,r1,c1)|s.table_selection(r0,c0,r1,c1));
            return el
                .children(s.table.iter().enumerate().flat_map(|(ri, row)| {
                    row.iter().enumerate().filter_map(move |(ci, cell)| {
                        let (cx,cy,cw,ch)=s.cell_rect(ri,ci)?;let style=s.cell_style(ri,ci);
                        let picked = selected_range.is_some_and(|[r0,c0,r1,c1]| ri >= r0 && ri <= r1 && ci >= c0 && ci <= c1);
                        let mut cell_el=div().absolute().left(px((cx-s.x) as f32*scale)).top(px((cy-s.y) as f32*scale)).w(px(cw as f32*scale)).h(px(ch as f32*scale))
                            .when(style.fill.is_some(),|d|d.bg(rgb(style.fill.unwrap())))
                            .when(picked, |d| d.bg(rgb(0xDCE8FB)))
                            .overflow_hidden();
                        cell_el=if let Some(layer)=super::text::table_preview(cell,cw as f32/EMU_PER_PT as f32,ch as f32/EMU_PER_PT as f32,scale*EMU_PER_PT as f32) {cell_el.child(gpui::img(ImageSource::Render(layer.image)).object_fit(ObjectFit::Fill).absolute().left(px(layer.x)).top(px(layer.y)).w(px(layer.w)).h(px(layer.h)))} else {cell_el.child(text(cell,scale,0.05))};
                        for (side,b) in style.borders.into_iter().enumerate() {if let Some(b)=b {let thickness=(b.width*EMU_PER_PT as f32*scale).max(0.);let (cw,ch)=(cw as f32*scale,ch as f32*scale);let (x,y,bw,bh)=match side {0=>(0.,0.,thickness,ch),1=>(0.,0.,cw,thickness),2=>((cw-thickness).max(0.),0.,thickness,ch),_=>(0.,(ch-thickness).max(0.),cw,thickness)};cell_el=cell_el.child(div().absolute().left(px(x)).top(px(y)).w(px(bw)).h(px(bh)).bg(rgb(b.color)));}}Some(cell_el)
                    })
                }))
                .into_any_element();
        }
        Kind::Other => return el.border_1().border_color(rgb(0xAAAAAA)).bg(rgb(0xF6F6F6)).into_any_element(),
        Kind::Shape => {}
    }
    let hidden=chrome&&v.editing&&v.rich.is_none()&&v.selected.and_then(|i|v.active_shape(i)).is_some_and(|selected|selected.id==s.id);
    let insets=s.text_margins.map(|v|v as f32/EMU_PER_PT as f32);let text_layer=if !hidden {s.text.as_ref().and_then(|t|super::text::preview_with_insets(t,s.w as f32/EMU_PER_PT as f32,s.h as f32/EMU_PER_PT as f32,s.rot,scale*EMU_PER_PT as f32,insets))} else {None};
    let shadow_layer=pureoffice_slides::shadow::layer(s,w,h,text_layer.as_ref().map(|t|&t.alpha));
    let inner=s.shadow.is_some_and(|s|s.inner);
    if !inner&&let Some(layer)=&shadow_layer {el=el.child(super::appearance::layer_image(layer));}
    let body=if s.shadow.is_some() {pureoffice_slides::shadow::body(s,w,h)} else {pureoffice_slides::paint::gradient(s,w,h)};
    if let Some(layer)=body {
        if let Some(image)=super::appearance::image(&layer.png) {
            el=el.child(gpui::img(ImageSource::Render(image)).absolute().left(px(layer.x)).top(px(layer.y)).w(px(layer.w)).h(px(layer.h)));
        }
    } else if let Some(g) = &s.freeform {
        let outlines = g.outlines(w, h);
        let arrow_at = outlines.iter().rposition(|p| p.stroke);
        for (i, p) in outlines.into_iter().enumerate() {
            let o = geom::transform(&p.outline, w, h, s.rot, s.flip_h, s.flip_v);
            let fill = p.fill.then_some(s.fill).flatten();
            let line = p.stroke.then_some(s.line).flatten().map(|(c, lw)| (c, (lw * EMU_PER_PT as f32 * scale).max(0.75)));
            let arrow = s.arrow && Some(i) == arrow_at;
            el = el.child(canvas(|_, _, _| {}, move |b, _, window, _| paint_outline(&o, b.origin, fill, line, arrow, window)).absolute().top_0().left_0().size_full());
        }
    } else {
        let boxy = matches!(s.geom.as_str(), "rect" | "roundRect" | "ellipse" | "flowChartConnector" | "flowChartAlternateProcess" | "snipRoundRect" | "round2SameRect" | "round1Rect" | "custom");
        let custom: Option<geom::Outline> = s.path.as_ref().map(|pts| geom::Outline {
            pts: pts.iter().map(|(x, y)| (x * w, y * h)).collect(),
            closed: true,
        });
        let path = custom.or_else(|| (!boxy || s.rot != 0. || s.flip_h || s.flip_v).then(|| geom::outline(if s.geom == "custom" { "rect" } else { &s.geom }, w, h)).flatten());
        if let Some(o) = path {
            let o = geom::transform(&o, w, h, s.rot, s.flip_h, s.flip_v);
            let (fill, line, arrow) = (s.fill.filter(|_| o.closed), s.line.map(|(c, lw)| (c, (lw * EMU_PER_PT as f32 * scale).max(0.75))), s.arrow);
            el = el.child(canvas(|_, _, _| {}, move |b, _, window, _| paint_outline(&o, b.origin, fill, line, arrow, window)).absolute().top_0().left_0().size_full());
        } else {
            if let Some(sh) = s.shadow.filter(|_|shadow_layer.is_none()) {
                let d = sh.dist as f32 * scale;
                let r = sh.dir.to_radians();
                el = el.shadow(vec![BoxShadow {
                    color: rgb_of(sh.color).opacity(sh.alpha),
                    offset: point(px(d * r.cos()), px(d * r.sin())),
                    blur_radius: px((sh.blur as f32 * scale).max(1.)),
                    spread_radius: px(0.),
                }]);
            }
            match (&s.fill_grad, s.fill) {
                (Some(g), _) if g.stops.len() >= 2 => {
                    let a = g.stops[0];
                    let b = *g.stops.last().unwrap();
                    el = el.bg(linear_gradient(
                        g.angle + 90.,
                        linear_color_stop(rgb_of(a.0), a.1),
                        linear_color_stop(rgb_of(b.0), b.1),
                    ));
                }
                (Some(g), _) if !g.stops.is_empty() => el = el.bg(rgb_of(g.stops[0].0)),
                (_, Some(f)) => el = el.bg(rgb_of(f)),
                _ => {}
            }
            if let Some((c, lw)) = s.line {
                let px_w = (lw * EMU_PER_PT as f32 * scale).max(0.5);
                el = el.border(px(px_w)).border_color(rgb_of(c));
            }
            let r = w.min(h);
            el = match s.geom.as_str() {
                "ellipse" | "flowChartConnector" => el.rounded(px(r / 2.)),
                "roundRect" | "flowChartAlternateProcess" => el.rounded(px(r * 0.1667)),
                "snipRoundRect" | "round2SameRect" | "round1Rect" => el.rounded(px(r * 0.1)),
                _ => el,
            };
        }
    }
    let empty = s.text.as_ref().is_none_or(|t| t.plain().trim().is_empty());
    if chrome && empty && s.ph.is_some() {
        // An empty placeholder: dashed outline and the prompt PowerPoint shows;
        // while it is typed into, the caret instead.
        el = el.border_1().border_dashed().border_color(rgb(0xA6A6A6));
        let Some(prompt) = prompt(v, s) else { return el.into_any_element() };
        let mut t = s.text.clone().unwrap_or_default();
        let p = t.paras.first().cloned().unwrap_or_default();
        t.paras = vec![pureoffice_slides::Para { runs: vec![pureoffice_slides::Run { text: prompt.into(), color: Some(0x8C8C8C), ..Default::default() }], bullet: false, ..p }];
        if t.scale == 0. {
            t.scale = 1.;
        }
        if inner&&let Some(layer)=&shadow_layer {el=el.child(super::appearance::layer_image(layer));}
        return el.child(text(&t, scale, 0.1)).into_any_element();
    }
    if let Some(t) = &s.text {
        if let Some(layer)=text_layer {
            el=el.child(gpui::img(ImageSource::Render(layer.image)).absolute().left(px(layer.x)).top(px(layer.y)).w(px(layer.w)).h(px(layer.h)));
        } else if !hidden {el=el.child(text_with_insets(t,scale,s.text_margins.map(|v|v as f32)));}
    }
    if inner&&let Some(layer)=&shadow_layer {el=el.child(super::appearance::layer_image(layer));}
    el.into_any_element()
}

/// What an empty placeholder says on the canvas. Nothing once it has text,
/// nor while it is typed into (in place, or in the field over it).
pub(super) fn prompt(v: &SlidesView, s: &Shape) -> Option<&'static str> {
    let (ty, _) = s.ph.as_ref()?;
    let typing = v.rich.as_ref().is_some_and(|r| r.id == s.id) || (v.editing && v.selected.and_then(|i| v.active_shape(i)).is_some_and(|sel| sel.id == s.id));
    if typing || s.text.as_ref().is_some_and(|t| !t.plain().trim().is_empty()) { return None; }
    Some(match ty.as_str() {
        "title" | "ctrTitle" => crate::settings::tr("单击此处添加标题", "Click to add title"),
        "subTitle" => crate::settings::tr("单击此处添加副标题", "Click to add subtitle"),
        _ => crate::settings::tr("单击此处添加文本", "Click to add text"),
    })
}

/// Fill and stroke an outline whose frame starts at `o`; lines get a
/// triangular head at their end when `arrow`.
fn paint_outline(ol: &geom::Outline, o: Point<Pixels>, fill: Option<u32>, line: Option<(u32, f32)>, arrow: bool, window: &mut Window) {
    let at = |(x, y): (f32, f32)| point(o.x + px(x), o.y + px(y));
    let trace = |mut b: PathBuilder| {
        for (i, &p) in ol.pts.iter().enumerate() {
            if i == 0 { b.move_to(at(p)) } else { b.line_to(at(p)) }
        }
        if ol.closed {
            b.close();
        }
        b
    };
    if let Some(c) = fill
        && let Ok(p) = trace(PathBuilder::fill()).build()
    {
        window.paint_path(p, rgb_of(c));
    }
    let Some((c, w)) = line else { return };
    if let Ok(p) = trace(PathBuilder::stroke(px(w))).build() {
        window.paint_path(p, rgb_of(c));
    }
    if arrow && ol.pts.len() >= 2 {
        let (a, b) = (ol.pts[ol.pts.len() - 2], ol.pts[ol.pts.len() - 1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt().max(0.01);
        let (ux, uy) = (dx / len, dy / len);
        let size = (w * 3.).max(6.);
        let base = (b.0 - ux * size, b.1 - uy * size);
        let mut h = PathBuilder::fill();
        h.move_to(at(b));
        h.line_to(at((base.0 - uy * size / 2., base.1 + ux * size / 2.)));
        h.line_to(at((base.0 + uy * size / 2., base.1 - ux * size / 2.)));
        h.close();
        if let Ok(p) = h.build() {
            window.paint_path(p, rgb_of(c));
        }
    }
}

/// A text body in its frame: insets (0.1in / 0.05in by default), vertical
/// anchor, per-paragraph alignment, size and bullets.
fn text(t: &TextBody, scale: f32, inset_in: f32) -> AnyElement {
    let emu=EMU_PER_PT as f32;text_with_insets(t,scale,[inset_in*72.*emu,inset_in*36.*emu,inset_in*72.*emu,inset_in*36.*emu])
}
fn text_with_insets(t:&TextBody,scale:f32,insets:[f32;4])->AnyElement {
    let pt=EMU_PER_PT as f32*scale;let [ix,iy,rx,by]=insets.map(|v|v*scale);
    let paras = t.paras.iter().enumerate().map(|(pi, p)| {
        let first = p.runs.iter().find(|r| !r.text.is_empty());
        let size = first.and_then(|r| r.size).unwrap_or(p.def_size) * t.scale.max(0.3) * pt;
        let color = first.and_then(|r| r.color).unwrap_or(t.color);
        let mut s: String = p.runs.iter().map(|r| r.text.as_str()).collect();
        if let Some(m) = t.marker(pi).filter(|_| !s.is_empty()) {
            s = format!("{m}  {s}");
        }
        let mut d = div().w_full().pl(px(p.level as f32 * 0.375 * 72. * pt)).pt(px(p.space_before.unwrap_or(0.) * pt)).pb(px(p.space_after.unwrap_or(0.) * pt)).text_size(px(size.max(1.))).line_height(px((size * 1.2 * p.line_spacing.unwrap_or(1.).clamp(0.5, 10.)).max(1.))).text_color(rgb_of(color)).whitespace_normal();
        if first.is_some_and(|r| r.strike) {
            d = d.line_through();
        }
        d = match p.align {
            Align::Center => d.text_center(),
            Align::Right => d.text_right(),
            _ => d,
        };
        if let Some(f) = first.and_then(|r| r.font.as_deref()).and_then(crate::fonts::family) {
            d = d.font_family(f);
        }
        if first.is_some_and(|r| r.bold) {
            d = d.font_weight(FontWeight::BOLD);
        }
        if first.is_some_and(|r| r.italic) {
            d = d.italic();
        }
        if first.is_some_and(|r| r.underline) {
            d = d.underline();
        }
        // An empty paragraph keeps its line.
        d.child(if s.is_empty() { " ".to_string() } else { s })
    });
    let col = div().size_full().pl(px(ix)).pt(px(iy)).pr(px(rx)).pb(px(by)).flex().flex_col().overflow_hidden().children(paras.collect::<Vec<_>>());
    match t.anchor {
        Anchor::Middle => col.justify_center(),
        Anchor::Bottom => col.justify_end(),
        Anchor::Top => col,
    }
    .into_any_element()
}
