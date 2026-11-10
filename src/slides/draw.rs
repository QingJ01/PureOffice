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
    let (w, h) = (v.pres.size.0 as f32 * scale, v.pres.size.1 as f32 * scale);
    let bg = v.pres.background(ix);
    let shapes = v.pres.slides.get(ix).map(|s| s.shapes.clone()).unwrap_or_default();
    let els: Vec<AnyElement> = shapes.iter().map(|s| shape(v, s, scale, chrome)).collect();
    div().relative().w(px(w)).h(px(h)).flex_none().overflow_hidden().bg(rgb_of(bg)).children(els).into_any_element()
}

fn shape(v: &mut SlidesView, s: &Shape, scale: f32, chrome: bool) -> AnyElement {
    let (x, y, w, h) = (s.x as f32 * scale, s.y as f32 * scale, s.w as f32 * scale, s.h as f32 * scale);
    let mut el = div().absolute().left(px(x)).top(px(y)).w(px(w.max(1.))).h(px(h.max(1.)));
    match s.kind {
        Kind::Group => return el.left(px(0.)).top(px(0.)).size_full().children(s.children.iter().map(|c| shape(v, c, scale, chrome)).collect::<Vec<_>>()).into_any_element(),
        Kind::Picture => {
            if let Some(img) = s.image.as_deref().and_then(|p| v.image(p)) {
                return el.child(gpui::img(ImageSource::Render(img)).size_full()).into_any_element();
            }
            return el.bg(rgb(0xEEEEEE)).border_1().border_color(rgb(0xBBBBBB)).into_any_element();
        }
        Kind::Table => {
            let rows = s.table.len().max(1) as f32;
            let rh = h / rows;
            let cols = s.table.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
            // `table_cols` (EMU) wins over even division; a short vec is padded.
            let mut widths: Vec<f32> = s.table_cols.iter().take(cols).map(|w| *w as f32 * scale).collect();
            if widths.len() < cols {
                widths.resize(cols, w / cols as f32);
            }
            let sel = v.cell_sel.filter(|c| c.0 == s.id);
            return el
                .flex()
                .flex_col()
                .children(s.table.iter().enumerate().map(|(ri, row)| {
                    div().h(px(rh)).flex().children(row.iter().enumerate().map(|(ci, cell)| {
                        let picked = sel.is_some_and(|(_, r0, c0, r1, c1)| ri >= r0 && ri <= r1 && ci >= c0 && ci <= c1);
                        div()
                            .flex_none()
                            .w(px(widths.get(ci).copied().unwrap_or(w / cols as f32).max(4.)))
                            .h_full()
                            .border_1()
                            .border_color(rgb(0x9E9E9E))
                            .when_bg(ri == 0, rgb(0xDCE6F5))
                            .when(picked, |d| d.bg(rgb(0xDCE8FB)))
                            .overflow_hidden()
                            .child(text(cell, scale, 0.05))
                    }))
                }))
                .into_any_element();
        }
        Kind::Other => return el.border_1().border_color(rgb(0xAAAAAA)).bg(rgb(0xF6F6F6)).into_any_element(),
        Kind::Shape => {}
    }
    let boxy = matches!(s.geom.as_str(), "rect" | "roundRect" | "ellipse" | "flowChartConnector" | "flowChartAlternateProcess" | "snipRoundRect" | "round2SameRect" | "round1Rect" | "custom");
    // 自由曲线: the model's normalized polyline, painted like a preset outline.
    let custom: Option<geom::Outline> = s.path.as_ref().map(|pts| geom::Outline {
        pts: pts.iter().map(|(x, y)| (x * w, y * h)).collect(),
        closed: true,
    });
    let path = custom.or_else(|| (!boxy || s.rot != 0. || s.flip_h || s.flip_v).then(|| geom::outline(if s.geom == "custom" { "rect" } else { &s.geom }, w, h)).flatten());
    if let Some(o) = path {
        // Preset outline (or a turned box): painted as a path in the frame.
        let o = geom::transform(&o, w, h, s.rot, s.flip_h, s.flip_v);
        let (fill, line, arrow) = (s.fill.filter(|_| o.closed), s.line.map(|(c, lw)| (c, (lw * EMU_PER_PT as f32 * scale).max(0.75))), s.arrow);
        el = el.child(canvas(|_, _, _| {}, move |b, _, window, _| paint_outline(&o, b.origin, fill, line, arrow, window)).absolute().top_0().left_0().size_full());
    } else {
        // 阴影 first (behind the fill), then 渐变/纯色 fill.
        if let Some(sh) = s.shadow {
            let d = sh.dist as f32 * scale;
            let r = sh.dir.to_radians();
            el = el.shadow(vec![BoxShadow {
                color: rgb_of(sh.color).opacity(0.55),
                offset: point(px(d * r.cos()), px(d * r.sin())),
                blur_radius: px((sh.blur as f32 * scale).max(1.)),
                spread_radius: px(0.),
            }]);
        }
        match (&s.fill_grad, s.fill) {
            (Some(g), _) if g.stops.len() >= 2 => {
                // DrawingML: 0° points east; GPUI's 0° points up.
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
    let empty = s.text.as_ref().is_none_or(|t| t.plain().trim().is_empty());
    if let (true, true, Some((ty, _))) = (chrome, empty, &s.ph) {
        // An empty placeholder: dashed outline and the prompt PowerPoint shows.
        let prompt = match ty.as_str() {
            "title" | "ctrTitle" => crate::settings::tr("单击此处添加标题", "Click to add title"),
            "subTitle" => crate::settings::tr("单击此处添加副标题", "Click to add subtitle"),
            _ => crate::settings::tr("单击此处添加文本", "Click to add text"),
        };
        let mut t = s.text.clone().unwrap_or_default();
        let p = t.paras.first().cloned().unwrap_or_default();
        t.paras = vec![pureoffice_slides::Para { runs: vec![pureoffice_slides::Run { text: prompt.into(), color: Some(0x8C8C8C), ..Default::default() }], bullet: false, ..p }];
        if t.scale == 0. {
            t.scale = 1.;
        }
        return el.border_1().border_dashed().border_color(rgb(0xA6A6A6)).child(text(&t, scale, 0.1)).into_any_element();
    }
    if let Some(t) = &s.text {
        el = el.child(text(t, scale, 0.1));
    }
    el.into_any_element()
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

trait WhenBg {
    fn when_bg(self, on: bool, c: Rgba) -> Self;
}

impl WhenBg for Div {
    fn when_bg(self, on: bool, c: Rgba) -> Self {
        if on { self.bg(c) } else { self }
    }
}

/// A text body in its frame: insets (0.1in / 0.05in by default), vertical
/// anchor, per-paragraph alignment, size and bullets.
fn text(t: &TextBody, scale: f32, inset_in: f32) -> AnyElement {
    let pt = EMU_PER_PT as f32 * scale;
    let (ix, iy) = (inset_in * 72. * pt, inset_in * 36. * pt);
    let paras = t.paras.iter().map(|p| {
        let first = p.runs.iter().find(|r| !r.text.is_empty());
        let size = first.and_then(|r| r.size).unwrap_or(p.def_size) * t.scale.max(0.3) * pt;
        let color = first.and_then(|r| r.color).unwrap_or(t.color);
        let mut s: String = p.runs.iter().map(|r| r.text.as_str()).collect();
        if p.bullet && !s.is_empty() {
            s = format!("•  {s}");
        }
        let mut d = div().w_full().pl(px(p.level as f32 * 0.375 * 72. * pt)).text_size(px(size.max(1.))).line_height(px((size * 1.2).max(1.))).text_color(rgb_of(color)).whitespace_normal();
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
    let col = div().size_full().px(px(ix)).py(px(iy)).flex().flex_col().overflow_hidden().children(paras.collect::<Vec<_>>());
    match t.anchor {
        Anchor::Middle => col.justify_center(),
        Anchor::Bottom => col.justify_end(),
        Anchor::Top => col,
    }
    .into_any_element()
}
