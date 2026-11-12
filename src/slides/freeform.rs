use pureoffice_slides::freeform::{Geometry, Handle, Segment};
use pureoffice_slides::{Presentation, Shape, geom};

pub(super) struct Drag {
    pub before: Presentation,
    pub was_dirty: bool,
    pub handle: Handle,
}

pub fn point(s: &Shape, p: (f32, f32), scale: f32) -> (f32, f32) {
    let (w, h) = (s.w as f32 * scale, s.h as f32 * scale);
    let o = geom::Outline { pts: vec![(p.0 * w, p.1 * h)], closed: false };
    let p = geom::transform(&o, w, h, s.rot, s.flip_h, s.flip_v).pts[0];
    (s.x as f32 * scale + p.0, s.y as f32 * scale + p.1)
}

pub fn inverse_point(s: &Shape, p: (f32, f32), scale: f32) -> (f32, f32) {
    let (w, h) = ((s.w as f32 * scale).max(1e-6), (s.h as f32 * scale).max(1e-6));
    let (cx, cy) = (w / 2., h / 2.);
    let (dx, dy) = (p.0 - s.x as f32 * scale - cx, p.1 - s.y as f32 * scale - cy);
    let (sn, cs) = (s.rot.to_radians().sin(), s.rot.to_radians().cos());
    let (fx, fy) = (cx + dx * cs + dy * sn, cy - dx * sn + dy * cs);
    let (x, y) = (if s.flip_h { w - fx } else { fx }, if s.flip_v { h - fy } else { fy });
    (x / w, y / h)
}

pub fn handles(g: &Geometry, s: &Shape, scale: f32) -> Vec<(Handle, (f32, f32))> {
    g.handles().into_iter().map(|h| (h, point(s, h.position, scale))).collect()
}

pub fn hit(g: &Geometry, s: &Shape, scale: f32, p: (f32, f32), radius: f32) -> Option<Handle> {
    handles(g, s, scale).into_iter()
        .filter_map(|(h, q)| {
            let d = (q.0 - p.0).hypot(q.1 - p.1);
            (d <= radius).then_some((h, d))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(h, _)| h)
}

pub fn guides(g: &Geometry, s: &Shape, scale: f32) -> Vec<((f32, f32), (f32, f32))> {
    let mut out = vec![];
    for path in &g.paths {
        let (mut at, mut start) = ((0., 0.), (0., 0.));
        for segment in &path.segments {
            match segment {
                Segment::Move(p) => { at = *p; start = *p; }
                Segment::Line(p) => at = *p,
                Segment::Quad(c, end) => {
                    let (c, end) = (*c, *end);
                    out.push((point(s, at, scale), point(s, c, scale)));
                    out.push((point(s, end, scale), point(s, c, scale)));
                    at = end;
                }
                Segment::Cubic(a, b, end) => {
                    let (a, b, end) = (*a, *b, *end);
                    out.push((point(s, at, scale), point(s, a, scale)));
                    out.push((point(s, end, scale), point(s, b, scale)));
                    at = end;
                }
                Segment::Close => at = start,
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_transform_inverts_rotation_and_both_flips() {
        let mut s = Shape::new(1, "curve", "custom", (700_000, 400_000, 3_000_000, 2_000_000));
        s.rot = 90.;
        s.flip_h = true;
        s.flip_v = true;
        for p in [(0.2, 0.7), (0.8, 0.1), (0.5, 0.5)] {
            let screen = point(&s, p, 0.0002);
            let back = inverse_point(&s, screen, 0.0002);
            assert!((p.0 - back.0).abs() < 1e-5 && (p.1 - back.1).abs() < 1e-5, "{p:?} -> {screen:?} -> {back:?}");
        }
    }
}
