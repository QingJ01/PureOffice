//! 页面边框、分栏分隔线：画布和 PDF 共用的几何（页面 px 坐标）。
use crate::page::{BorderLine, LineStyle, PageBorders, PageSetup};

/// A polyline to stroke at `width` px.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub pts: Vec<(f32, f32)>,
    pub width: f32,
}

/// One straight side drawn in `style`: dashes/dots become short pieces,
/// 双线 two parallel lines, 波浪线 a zigzag.
fn side(out: &mut Vec<Stroke>, a: (f32, f32), b: (f32, f32), style: LineStyle, width: f32, inward: (f32, f32)) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt().max(0.01);
    let (ux, uy) = (dx / len, dy / len);
    let pieces = |out: &mut Vec<Stroke>, on: f32, off: f32, w: f32| {
        let mut t = 0.;
        while t < len {
            let e = (t + on).min(len);
            out.push(Stroke { pts: vec![(a.0 + ux * t, a.1 + uy * t), (a.0 + ux * e, a.1 + uy * e)], width: w });
            t += on + off;
        }
    };
    match style {
        LineStyle::Single => out.push(Stroke { pts: vec![a, b], width }),
        LineStyle::Thick => out.push(Stroke { pts: vec![a, b], width: width * 2. }),
        LineStyle::Dashed => pieces(out, width * 4. + 3., width * 2. + 2., width),
        LineStyle::Dotted => pieces(out, width.max(1.), width + 1.5, width),
        LineStyle::Double => {
            let w = (width / 3.).max(0.5);
            let gap = width / 2. + w;
            for k in [-0.5f32, 0.5] {
                let (ox, oy) = (inward.0 * gap * k * 2., inward.1 * gap * k * 2.);
                out.push(Stroke { pts: vec![(a.0 + ox, a.1 + oy), (b.0 + ox, b.1 + oy)], width: w });
            }
        }
        LineStyle::Wave => {
            let step = (width * 3.).max(3.);
            let amp = (width * 1.5).max(1.5);
            let n = (len / step).ceil().max(1.) as usize;
            let pts = (0..=n).map(|i| {
                let t = (i as f32 * step).min(len);
                let s = if i % 2 == 0 { -amp } else { amp };
                (a.0 + ux * t + inward.0 * s, a.1 + uy * t + inward.1 * s)
            }).collect();
            out.push(Stroke { pts, width });
        }
    }
}

/// 页面边框 strokes for a page with `setup`, or none when `section_first`
/// says this page is excluded (仅首页 / 除首页外).
pub fn border_strokes(b: &PageBorders, setup: &PageSetup, section_first: bool) -> Vec<Stroke> {
    if !b.apply.shows(section_first) { return vec![]; }
    let (pw, ph) = setup.size_px();
    box_strokes(&b.line, b.sides, b.rect(pw, ph, &setup.margins))
}

/// The sides (top, left, bottom, right) of the box `(x, y, w, h)`.
pub fn box_strokes(line: &BorderLine, sides: [bool; 4], (x, y, w, h): (f32, f32, f32, f32)) -> Vec<Stroke> {
    let width = (line.width * crate::page::PX_PER_PT).max(0.5);
    let (r, bt) = (x + w, y + h);
    let mut out = vec![];
    // top, left, bottom, right — with the inward normal for double/wave.
    let edges = [((x, y), (r, y), (0., 1.)), ((x, y), (x, bt), (1., 0.)), ((x, bt), (r, bt), (0., -1.)), ((r, y), (r, bt), (-1., 0.))];
    for (on, (a, e, n)) in sides.iter().zip(edges) {
        if *on { side(&mut out, a, e, line.style, width, n); }
    }
    out
}

/// The whole device pixels a horizontal or vertical line from `a` to `b`
/// (device px) fills, at least one across: `(x, y, w, h)`.
pub fn pixel_rect(a: (f32, f32), b: (f32, f32), width: f32) -> Option<(f32, f32, f32, f32)> {
    let across = width.round().max(1.);
    let along = |p: f32, q: f32| { let from = p.min(q).round(); (from, (p.max(q).round() - from).max(1.)) };
    if a.1 == b.1 {
        let (x, w) = along(a.0, b.0);
        Some((x, (a.1 - across / 2.).round(), w, across))
    } else if a.0 == b.0 {
        let (y, h) = along(a.1, b.1);
        Some(((a.0 - across / 2.).round(), y, across, h))
    } else { None }
}

/// Room a 段落边框 takes above and below the text (its space and line), px.
pub fn para_border_room(b: &crate::model::ParaBorders) -> (f32, f32) {
    let room = (b.line.space + b.line.width * if b.line.style == LineStyle::Double { 3. } else { 1. }) * crate::page::PX_PER_PT;
    (if b.sides[0] { room } else { 0. }, if b.sides[2] { room } else { 0. })
}

/// 段落边框 strokes around a placed paragraph, in page px: the text box
/// (`x, y` from the page corner, `w` wide, `h` tall) grown by the border's
/// space on each drawn side.
pub fn para_border_strokes(b: &crate::model::ParaBorders, (x, y, w, h): (f32, f32, f32, f32)) -> Vec<Stroke> {
    let sp = b.line.space * crate::page::PX_PER_PT;
    let (l, t, r, bt) = (if b.sides[1] { sp } else { 0. }, if b.sides[0] { sp } else { 0. }, if b.sides[3] { sp } else { 0. }, if b.sides[2] { sp } else { 0. });
    box_strokes(&b.line, b.sides, (x - l, y - t, w + l + r, h + t + bt))
}

/// 分隔线 between the columns of a page: (x, y0, y1) in page px, as tall
/// as the page's content.
pub fn column_rules(page: &super::layout::Page) -> Vec<(f32, f32, f32)> {
    let Some(cols) = page.setup.columns.as_ref().filter(|c| c.count > 1 && c.separator) else { return vec![] };
    if page.bands.is_empty() { return vec![]; }
    let m = page.setup.margins;
    let layout = cols.layout(page.content_w);
    let bottom = page.used.min(page.content_h).max(24.);
    layout.windows(2).map(|pair| {
        let x = m.left + (pair[0].0 + pair[0].1 + pair[1].0) / 2.;
        (x, m.top, m.top + bottom)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::{BorderApply, BorderLine};

    #[test]
    fn borders_follow_style_sides_and_apply_range() {
        let setup = PageSetup::default();
        let mut b = PageBorders { line: BorderLine { style: LineStyle::Single, color: 0, width: 1.5, space: 24. }, sides: [true, true, true, true], from_page: true, apply: BorderApply::All };
        let s = border_strokes(&b, &setup, true);
        assert_eq!(s.len(), 4);
        assert_eq!(s[0].pts[0], (32., 32.), "24pt from the page edge");
        assert!((s[0].width - 2.).abs() < 0.01);
        b.style_mut(LineStyle::Double);
        assert_eq!(border_strokes(&b, &setup, true).len(), 8);
        b.style_mut(LineStyle::Dashed);
        assert!(border_strokes(&b, &setup, true).len() > 40);
        b.style_mut(LineStyle::Wave);
        assert!(border_strokes(&b, &setup, true)[0].pts.len() > 50);
        b.sides = [false, true, false, false];
        b.from_page = false;
        b.style_mut(LineStyle::Single);
        let s = border_strokes(&b, &setup, true);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].pts[0].0, setup.margins.left - 32., "measured from the text");
        b.apply = BorderApply::NotFirst;
        assert!(border_strokes(&b, &setup, true).is_empty());
        assert_eq!(border_strokes(&b, &setup, false).len(), 1);
        b.apply = BorderApply::FirstOnly;
        assert!(border_strokes(&b, &setup, false).is_empty());
    }

    /// 0.5pt at 100% is half a pixel on a 1x screen: every side still fills a
    /// pixel wherever the page lies, as thick as the opposite one.
    #[test]
    fn thin_borders_fill_whole_pixels_on_every_side() {
        for (landscape, scale) in [(false, 1.), (true, 1.), (false, 2.), (true, 1.5)] {
            let mut setup = PageSetup::default();
            setup.portrait = !landscape;
            let b = PageBorders { line: BorderLine { style: LineStyle::Single, color: 0, width: 0.5, space: 24. }, sides: [true; 4], from_page: true, apply: BorderApply::All };
            for zoom in [0.375, 0.5625, 0.75, 1.5] {
                for offset in 0..40 {
                    let o = offset as f32 * 0.137;
                    let strokes = border_strokes(&b, &setup, true);
                    assert_eq!(strokes.len(), 4);
                    for s in &strokes {
                        let at = |(x, y): (f32, f32)| ((o + x * zoom) * scale, (o + y * zoom) * scale);
                        let (x, y, w, h) = pixel_rect(at(s.pts[0]), at(s.pts[1]), s.width * zoom * scale).unwrap();
                        assert!([x, y, w, h].iter().all(|v| v.fract() == 0.) && w >= 1. && h >= 1., "{x} {y} {w} {h}");
                        assert_eq!(w.min(h), (s.width * zoom * scale).round().max(1.));
                    }
                }
            }
        }
        assert_eq!(pixel_rect((0., 0.), (3., 4.), 1.), None, "a slanted one stays a path");
    }

    trait StyleMut { fn style_mut(&mut self, s: LineStyle); }
    impl StyleMut for PageBorders { fn style_mut(&mut self, s: LineStyle) { self.line.style = s; } }
}
