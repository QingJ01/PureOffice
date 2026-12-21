//! 水印: where a page watermark sits (shared by the canvas and PDF) and the
//! rotated text raster the canvas shows.
use crate::page::{Watermark, PX_PER_PT};
use std::sync::{Arc, Mutex, OnceLock};

/// A text watermark inside the text area: a `w` × `h` box centred at
/// (`cx`, `cy`), turned by `angle` radians (negative rises to the right,
/// Word's `rotation:315`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMark {
    /// Font size in px.
    pub size: f32,
    pub w: f32,
    pub h: f32,
    pub cx: f32,
    pub cy: f32,
    pub angle: f32,
    pub color: u32,
    pub alpha: f32,
}

impl TextMark {
    /// [a, b, c, d, tx, ty] taking the box's top-left-origin coordinates
    /// onto the text area (y down).
    pub fn matrix(&self) -> [f32; 6] {
        let (s, c) = self.angle.sin_cos();
        [c, s, -s, c, self.cx - (c * self.w / 2. - s * self.h / 2.), self.cy - (s * self.w / 2. + c * self.h / 2.)]
    }
}

/// Estimated advance of `text` in ems (CJK full width, Latin ~0.55).
fn ems(text: &str) -> f32 {
    text.chars().map(|c| if c.is_ascii() { 0.55 } else { 1. }).sum::<f32>().max(1.)
}

/// Text watermark geometry for a `content_w` × `content_h` text area.
pub fn text_mark(mark: &Watermark, content_w: f32, content_h: f32) -> Option<TextMark> {
    let Watermark::Text { text, color, semi, diagonal, .. } = mark else { return None };
    if text.trim().is_empty() { return None; }
    let angle = if *diagonal { -(content_h.max(1.)).atan2(content_w.max(1.)).min(std::f32::consts::FRAC_PI_4 * 1.2) } else { 0. };
    let reach = if *diagonal { (content_w * content_w + content_h * content_h).sqrt() * 0.8 } else { content_w * 0.9 };
    let mut size = mark.text_size(content_w) * PX_PER_PT;
    size = size.min(reach / ems(text)).max(8.);
    let lines = text.lines().count().max(1) as f32;
    let w = text.lines().map(ems).fold(1., f32::max) * size;
    Some(TextMark { size, w, h: size * 1.25 * lines, cx: content_w / 2., cy: content_h / 2., angle, color: *color & 0xFF_FFFF, alpha: if *semi { 0.5 } else { 1. } })
}

/// An image watermark's box in the text area: `scale` × natural size, or
/// fitted to the text area (auto), centred.
pub fn image_box(scale: f32, natural: (f32, f32), content_w: f32, content_h: f32) -> (f32, f32, f32, f32) {
    let (nw, nh) = (natural.0.max(1.), natural.1.max(1.));
    let k = if scale > 0. { scale } else { (content_w / nw).min(content_h / nh) };
    let (w, h) = (nw * k, nh * k);
    ((content_w - w) / 2., (content_h - h) / 2., w, h)
}

/// The washed-out picture's opacity (Word's 冲蚀 is ~gain .3 / brightness .7).
pub fn image_alpha(washout: bool) -> f32 { if washout { 0.3 } else { 1. } }

type Key = (String, String, u32, u32, u32, u32, u32);

/// PNG of the text watermark covering the whole text area, or Err when no
/// outline font has the glyphs (the canvas then falls back to plain text).
pub fn raster(text: &str, font: &str, mark: &TextMark, content_w: f32, content_h: f32) -> Result<Arc<Vec<u8>>, String> {
    if !(content_w > 0. && content_h > 0.) { return Err("empty page".into()); }
    static CACHE: OnceLock<Mutex<Vec<(Key, Arc<Vec<u8>>)>>> = OnceLock::new();
    let key: Key = (text.into(), font.into(), mark.size.to_bits(), mark.angle.to_bits(), mark.color, content_w.to_bits(), content_h.to_bits() ^ mark.alpha.to_bits());
    let cache = CACHE.get_or_init(Default::default);
    if let Some(png) = cache.lock().ok().and_then(|c| c.iter().find(|(k, _)| *k == key).map(|(_, p)| p.clone())) { return Ok(png); }
    // Outline at 100px, then scale onto the mark (the shaper clamps sizes).
    let art = crate::model::WordArt { font_size: 100., ..Default::default() };
    let rgba = |a: f32| crate::palette::Rgba { r: (mark.color >> 16) as u8, g: (mark.color >> 8) as u8, b: mark.color as u8, a };
    let colors = crate::wordart::Colors { fill: rgba(mark.alpha), gradient: None, outline: None, glow: None, shadow: rgba(0.) };
    let prepared = crate::wordart::prepare_with_font_checked(&art, text, 16000., 4000., &colors, font).map_err(|e| e.to_string())?;
    let Some([l, t, r, b]) = prepared.bounds else { return Err("empty watermark".into()) };
    let k = mark.w / (r - l).max(1.);
    let k = k.min(mark.h / (b - t).max(1.));
    let scale = crate::wordart::raster_scale(content_w, content_h).min(2.);
    let mut pixmap = tiny_skia::Pixmap::new((content_w * scale).ceil() as u32, (content_h * scale).ceil() as u32).ok_or("cannot allocate watermark")?;
    let [a, bb, c, d, tx, ty] = mark.matrix();
    // Box-local: centre the outline in the w × h box.
    let local = tiny_skia::Transform::from_row(k, 0., 0., k, mark.w / 2. - (l + r) / 2. * k, mark.h / 2. - (t + b) / 2. * k);
    let tr = tiny_skia::Transform::from_scale(scale, scale).pre_concat(tiny_skia::Transform::from_row(a, bb, c, d, tx, ty)).pre_concat(local);
    let mut paint = tiny_skia::Paint::default();
    paint.set_color(tiny_skia::Color::from_rgba8((mark.color >> 16) as u8, (mark.color >> 8) as u8, mark.color as u8, (mark.alpha * 255.).round() as u8));
    paint.anti_alias = true;
    for layer in &prepared.layers {
        if let crate::wordart::ArtPaint::Fill(_) = layer.paint { pixmap.fill_path(&layer.path, &paint, tiny_skia::FillRule::Winding, tr, None); }
    }
    let png = Arc::new(pixmap.encode_png().map_err(|e| e.to_string())?);
    if let Ok(mut c) = cache.lock() { c.push((key, png.clone())); if c.len() > 8 { c.remove(0); } }
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_mark_fits_the_diagonal_and_respects_explicit_sizes() {
        let auto = Watermark::text("机密");
        let m = text_mark(&auto, 600., 900.).unwrap();
        assert!(m.angle < -0.7 && m.angle > -1.2, "{m:?}");
        assert!(m.w <= (600f32.powi(2) + 900f32.powi(2)).sqrt() * 0.8 + 0.1);
        assert_eq!((m.cx, m.cy, m.alpha, m.color), (300., 450., 0.5, 0xC0C0C0));
        let Watermark::Text { text, font, color, .. } = auto else { unreachable!() };
        let flat = Watermark::Text { text, font, size: 36., color, semi: false, diagonal: false };
        let m = text_mark(&flat, 600., 900.).unwrap();
        assert_eq!((m.angle, m.alpha), (0., 1.));
        assert!((m.size - 48.).abs() < 0.01, "36pt = 48px: {m:?}");
        // The box's centre maps onto the text area's centre at any angle.
        let rotated = TextMark { angle: -0.9, ..m };
        let [a, b, c, d, tx, ty] = rotated.matrix();
        let (x, y) = (a * m.w / 2. + c * m.h / 2. + tx, b * m.w / 2. + d * m.h / 2. + ty);
        assert!((x - 300.).abs() < 0.01 && (y - 450.).abs() < 0.01);
        assert!(text_mark(&Watermark::text("  "), 600., 900.).is_none());
        assert_eq!(image_box(0., (200., 100.), 600., 900.), (0., 300., 600., 300.));
        assert_eq!(image_box(1., (200., 100.), 600., 900.), (200., 400., 200., 100.));
    }
}
