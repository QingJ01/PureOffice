//! Preset geometries as outlines: each `prst` the Ribbon offers (and the
//! common ones decks carry) as polygons in the shape's frame, curves
//! flattened. The canvas, PDF export and hit tests all draw from these;
//! rectangles, rounded rectangles and ellipses without rotation keep their
//! cheaper box rendering in the app.

use std::f32::consts::PI;

/// One outline in frame px (0..w, 0..h); `closed` false for lines.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub pts: Vec<(f32, f32)>,
    pub closed: bool,
}

/// (prst, 中文名, English) for the 形状 gallery, in gallery order.
pub const GALLERY: [(&str, &str, &str); 22] = [
    ("line", "直线", "Line"),
    ("arrow", "箭头", "Arrow"),
    ("rect", "矩形", "Rectangle"),
    ("roundRect", "圆角矩形", "Rounded rectangle"),
    ("ellipse", "椭圆", "Oval"),
    ("triangle", "等腰三角形", "Triangle"),
    ("rtTriangle", "直角三角形", "Right triangle"),
    ("diamond", "菱形", "Diamond"),
    ("parallelogram", "平行四边形", "Parallelogram"),
    ("trapezoid", "梯形", "Trapezoid"),
    ("pentagon", "五边形", "Pentagon"),
    ("hexagon", "六边形", "Hexagon"),
    ("octagon", "八边形", "Octagon"),
    ("star5", "五角星", "5-point star"),
    ("plus", "十字形", "Cross"),
    ("rightArrow", "右箭头", "Right arrow"),
    ("leftArrow", "左箭头", "Left arrow"),
    ("upArrow", "上箭头", "Up arrow"),
    ("downArrow", "下箭头", "Down arrow"),
    ("leftRightArrow", "左右箭头", "Left-right arrow"),
    ("chevron", "燕尾形", "Chevron"),
    ("homePlate", "箭头总汇", "Pentagon arrow"),
];

fn ellipse(w: f32, h: f32, n: usize) -> Vec<(f32, f32)> {
    (0..n).map(|i| {
        let a = i as f32 / n as f32 * 2. * PI;
        (w / 2. + w / 2. * a.cos(), h / 2. + h / 2. * a.sin())
    }).collect()
}

fn regular(w: f32, h: f32, n: usize, start: f32) -> Vec<(f32, f32)> {
    (0..n).map(|i| {
        let a = start + i as f32 / n as f32 * 2. * PI;
        (w / 2. + w / 2. * a.cos(), h / 2. + h / 2. * a.sin())
    }).collect()
}

/// The outline of `geom` in a `w`×`h` frame, before rotation; None for an
/// unknown preset (drawn as its frame).
pub fn outline(geom: &str, w: f32, h: f32) -> Option<Outline> {
    let ss = w.min(h);
    let closed = |pts: Vec<(f32, f32)>| Some(Outline { pts, closed: true });
    match geom {
        "line" | "straightConnector1" => Some(Outline { pts: vec![(0., 0.), (w, h)], closed: false }),
        "rect" => closed(vec![(0., 0.), (w, 0.), (w, h), (0., h)]),
        "roundRect" => {
            let r = ss * 0.1667;
            let mut pts = vec![];
            for (cx, cy, a0) in [(w - r, r, -PI / 2.), (w - r, h - r, 0.), (r, h - r, PI / 2.), (r, r, PI)] {
                for i in 0..=6 {
                    let a = a0 + i as f32 / 6. * PI / 2.;
                    pts.push((cx + r * a.cos(), cy + r * a.sin()));
                }
            }
            closed(pts)
        }
        "ellipse" | "flowChartConnector" => closed(ellipse(w, h, 48)),
        "triangle" => closed(vec![(w / 2., 0.), (w, h), (0., h)]),
        "rtTriangle" => closed(vec![(0., 0.), (w, h), (0., h)]),
        "diamond" => closed(vec![(w / 2., 0.), (w, h / 2.), (w / 2., h), (0., h / 2.)]),
        "parallelogram" => {
            let d = ss * 0.25;
            closed(vec![(d, 0.), (w, 0.), (w - d, h), (0., h)])
        }
        "trapezoid" => {
            let d = ss * 0.25;
            closed(vec![(d, 0.), (w - d, 0.), (w, h), (0., h)])
        }
        "pentagon" => closed(regular(w, h * 1.1, 5, -PI / 2.).into_iter().map(|(x, y)| (x, y.min(h))).collect()),
        "hexagon" => {
            let d = ss * 0.25;
            closed(vec![(d, 0.), (w - d, 0.), (w, h / 2.), (w - d, h), (d, h), (0., h / 2.)])
        }
        "octagon" => {
            let d = ss * 0.2929;
            closed(vec![(d, 0.), (w - d, 0.), (w, d), (w, h - d), (w - d, h), (d, h), (0., h - d), (0., d)])
        }
        "star5" => {
            let mut pts = vec![];
            for i in 0..10 {
                let a = -PI / 2. + i as f32 * PI / 5.;
                let r = if i % 2 == 0 { 1. } else { 0.382 };
                pts.push((w / 2. + w / 2. * r * a.cos(), h * 0.53 + h * 0.53 * r * a.sin()));
            }
            closed(pts)
        }
        "plus" => {
            let d = ss * 0.25;
            closed(vec![(d, 0.), (w - d, 0.), (w - d, d), (w, d), (w, h - d), (w - d, h - d), (w - d, h), (d, h), (d, h - d), (0., h - d), (0., d), (d, d)])
        }
        "rightArrow" => {
            let (t, hd) = (h * 0.25, (ss * 0.5).min(w));
            closed(vec![(0., t), (w - hd, t), (w - hd, 0.), (w, h / 2.), (w - hd, h), (w - hd, h - t), (0., h - t)])
        }
        "leftArrow" => outline("rightArrow", w, h).map(|o| Outline { pts: o.pts.into_iter().map(|(x, y)| (w - x, y)).collect(), closed: true }),
        "downArrow" => outline("rightArrow", h, w).map(|o| Outline { pts: o.pts.into_iter().map(|(x, y)| (y, x)).collect(), closed: true }),
        "upArrow" => outline("downArrow", w, h).map(|o| Outline { pts: o.pts.into_iter().map(|(x, y)| (x, h - y)).collect(), closed: true }),
        "leftRightArrow" => {
            let (t, hd) = (h * 0.25, (ss * 0.5).min(w / 2.));
            closed(vec![(0., h / 2.), (hd, 0.), (hd, t), (w - hd, t), (w - hd, 0.), (w, h / 2.), (w - hd, h), (w - hd, h - t), (hd, h - t), (hd, h)])
        }
        "chevron" => {
            let d = (ss * 0.5).min(w / 2.);
            closed(vec![(0., 0.), (w - d, 0.), (w, h / 2.), (w - d, h), (0., h), (d, h / 2.)])
        }
        "homePlate" => {
            let d = (ss * 0.5).min(w);
            closed(vec![(0., 0.), (w - d, 0.), (w, h / 2.), (w - d, h), (0., h)])
        }
        _ => None,
    }
}

/// Rotate an outline `deg` clockwise about the frame's centre, with
/// optional flips applied first (OOXML's order).
pub fn transform(o: &Outline, w: f32, h: f32, deg: f32, flip_h: bool, flip_v: bool) -> Outline {
    let (s, c) = (deg.to_radians().sin(), deg.to_radians().cos());
    let (cx, cy) = (w / 2., h / 2.);
    Outline {
        pts: o
            .pts
            .iter()
            .map(|&(x, y)| {
                let x = if flip_h { w - x } else { x } - cx;
                let y = if flip_v { h - y } else { y } - cy;
                (cx + x * c - y * s, cy + x * s + y * c)
            })
            .collect(),
        closed: o.closed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_gallery_shape_has_an_outline_in_its_frame() {
        for (g, _, _) in GALLERY {
            let g = if g == "arrow" { "line" } else { g };
            let o = outline(g, 200., 100.).unwrap_or_else(|| panic!("{g}"));
            assert!(o.pts.len() >= 2, "{g}");
            assert!(o.pts.iter().all(|&(x, y)| (-0.01..=200.01).contains(&x) && (-0.01..=100.01).contains(&y)), "{g}: {:?}", o.pts);
        }
    }

    #[test]
    fn rotation_turns_about_the_centre() {
        let o = outline("line", 100., 0.).unwrap();
        let r = transform(&o, 100., 0., 90., false, false);
        assert!((r.pts[0].0 - 50.).abs() < 0.01 && (r.pts[0].1 + 50.).abs() < 0.01, "{:?}", r.pts);
    }
}
