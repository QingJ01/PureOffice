//! The same paint ops as the Quartz exporter, rendered with krilla: the PDF
//! path on Windows and Linux (and usable on macOS too). Text uses a system
//! CJK font (regular and bold faces), which also covers Latin; spans are
//! measured with the font's advances for centring and right alignment.

use crate::pdf::{Item, PdfAlign, PdfDoc, Span};
use krilla::Document;
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Rect, Size};
use krilla::page::PageSettings;
use krilla::paint::{Fill, Stroke};
use krilla::text::{Font, TextDirection};
use std::sync::{Arc, OnceLock};

struct Face {
    data: Arc<Vec<u8>>,
    index: u32,
}

fn load(candidates: &[(&str, u32)]) -> Option<Face> {
    candidates.iter().find_map(|(p, i)| std::fs::read(p).ok().map(|d| Face { data: Arc::new(d), index: *i }))
}

fn regular() -> Option<&'static Face> {
    static F: OnceLock<Option<Face>> = OnceLock::new();
    F.get_or_init(|| {
        load(&[
            ("/System/Library/Fonts/STHeiti Light.ttc", 0),
            ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
            ("C:\\Windows\\Fonts\\msyh.ttc", 0),
            ("C:\\Windows\\Fonts\\simsun.ttc", 0),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
            ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2),
            ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
        ])
    })
    .as_ref()
}

fn bold() -> Option<&'static Face> {
    static F: OnceLock<Option<Face>> = OnceLock::new();
    F.get_or_init(|| {
        load(&[
            ("/System/Library/Fonts/STHeiti Medium.ttc", 0),
            ("/System/Library/Fonts/Hiragino Sans GB.ttc", 1),
            ("C:\\Windows\\Fonts\\msyhbd.ttc", 0),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 2),
            ("/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc", 2),
        ])
    })
    .as_ref()
    .or_else(regular)
}

fn face(span: &Span) -> Option<&'static Face> {
    if span.bold { bold() } else { regular() }
}

/// Advance width of `text` at `size` (pt).
fn width(f: &Face, text: &str, size: f32) -> f32 {
    let Ok(t) = ttf_parser::Face::parse(&f.data, f.index) else { return text.chars().count() as f32 * size * 0.6 };
    let upem = t.units_per_em() as f32;
    text.chars().map(|c| t.glyph_index(c).and_then(|g| t.glyph_hor_advance(g)).map(|a| a as f32 / upem * size).unwrap_or(size * 0.5)).sum()
}

fn color(c: crate::palette::Rgba) -> rgb::Color {
    rgb::Color::new(c.r, c.g, c.b)
}

fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Option<krilla::geom::Path> {
    let mut pb = PathBuilder::new();
    pb.push_rect(Rect::from_xywh(x, y, w.max(0.01), h.max(0.01))?);
    pb.finish()
}

pub fn render(doc: &PdfDoc) -> std::io::Result<Vec<u8>> {
    let mut out = Document::new();
    let s = doc.scale;
    for page in &doc.pages {
        let mut p = out.start_page_with(PageSettings::new(Size::from_wh(doc.w, doc.h).ok_or_else(|| std::io::Error::other("page size"))?));
        let mut sf = p.surface();
        for item in &page.items {
            match item {
                Item::Rect { x, y, w, h, fill, stroke } => {
                    if let Some(path) = rect_path(x * s, y * s, w * s, h * s) {
                        sf.set_fill(fill.map(|c| Fill { paint: color(c).into(), ..Default::default() }));
                        sf.set_stroke(stroke.map(|c| Stroke { paint: color(c).into(), width: 0.5, ..Default::default() }));
                        if fill.is_some() || stroke.is_some() {
                            sf.draw_path(&path);
                        }
                    }
                }
                Item::Line { x0, y0, x1, y1, color: c, width: w } => {
                    let mut pb = PathBuilder::new();
                    pb.move_to(x0 * s, y0 * s);
                    pb.line_to(x1 * s, y1 * s);
                    if let Some(path) = pb.finish() {
                        sf.set_fill(None);
                        sf.set_stroke(Some(Stroke { paint: color(*c).into(), width: (w * s).max(0.25), ..Default::default() }));
                        sf.draw_path(&path);
                    }
                }
                Item::Poly { pts, closed, fill, stroke, width } => {
                    let mut pb = PathBuilder::new();
                    for (i, &(x, y)) in pts.iter().enumerate() {
                        if i == 0 { pb.move_to(x * s, y * s) } else { pb.line_to(x * s, y * s) }
                    }
                    if *closed {
                        pb.close();
                    }
                    if let Some(path) = pb.finish() {
                        sf.set_fill(fill.filter(|_| *closed).map(|c| Fill { paint: color(c).into(), ..Default::default() }));
                        sf.set_stroke(stroke.map(|c| Stroke { paint: color(c).into(), width: (width * s).max(0.25), ..Default::default() }));
                        sf.draw_path(&path);
                    }
                }
                Item::Image { bytes, x, y, w, h, crop: _ } => {
                    let data: krilla::Data = bytes.clone().into();
                    let img = krilla::image::Image::from_png(data.clone(), true).or_else(|_| krilla::image::Image::from_jpeg(data, true));
                    if let (Ok(img), Some(size)) = (img, Size::from_wh((w * s).max(0.1), (h * s).max(0.1))) {
                        sf.push_transform(&krilla::geom::Transform::from_translate(x * s, y * s));
                        sf.draw_image(img, size);
                        sf.pop();
                    }
                }
                Item::Text { x, y, w, align, line, spans } => {
                    let total: f32 = spans.iter().filter_map(|sp| face(sp).map(|f| width(f, &sp.text, sp.size * s))).sum();
                    let mut cx = match align {
                        PdfAlign::Left => x * s,
                        PdfAlign::Center => x * s + (w * s - total).max(0.) / 2.,
                        PdfAlign::Right => x * s + (w * s - total).max(0.),
                    };
                    let tallest = spans.iter().map(|sp| sp.size * s).fold(0., f32::max);
                    // Baseline: centred line box, ascent ≈ 0.88 em.
                    let top = y * s + if *line > 0. { (line * s - tallest * 1.2).max(0.) / 2. } else { 0. };
                    let base = top + tallest * 0.95;
                    for sp in spans {
                        let Some(f) = face(sp) else { continue };
                        let size = sp.size * s;
                        let wsp = width(f, &sp.text, size);
                        if let Some(bg) = sp.bg
                            && let Some(path) = rect_path(cx, top, wsp, tallest * 1.2)
                        {
                            sf.set_stroke(None);
                            sf.set_fill(Some(Fill { paint: color(bg).into(), ..Default::default() }));
                            sf.draw_path(&path);
                        }
                        if let Some(font) = Font::new(krilla::Data::from(f.data.clone()), f.index) {
                            sf.set_stroke(None);
                            sf.set_fill(Some(Fill { paint: color(sp.color).into(), ..Default::default() }));
                            sf.draw_text(Point::from_xy(cx, base), font, size, &sp.text, false, TextDirection::Auto);
                        }
                        for (on, dy) in [(sp.underline, size * 0.12), (sp.strike, -size * 0.3)] {
                            if on {
                                let mut pb = PathBuilder::new();
                                pb.move_to(cx, base + dy);
                                pb.line_to(cx + wsp, base + dy);
                                if let Some(path) = pb.finish() {
                                    sf.set_fill(None);
                                    sf.set_stroke(Some(Stroke { paint: color(sp.color).into(), width: (size / 16.).max(0.4), ..Default::default() }));
                                    sf.draw_path(&path);
                                }
                            }
                        }
                        cx += wsp;
                    }
                }
            }
        }
        sf.finish();
        p.finish();
    }
    out.finish().map_err(|e| std::io::Error::other(format!("{e:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::Rgba;
    use crate::pdf::PagePaint;

    #[test]
    fn renders_text_shapes_and_lines() {
        if regular().is_none() {
            return; // no CJK system font on this machine
        }
        let ink = Rgba { r: 0x20, g: 0x20, b: 0x20, a: 1. };
        let span = |t: &str, bold| Span { text: t.into(), font: String::new(), size: 16., bold, italic: false, color: ink, bg: None, underline: true, strike: false };
        let page = PagePaint {
            items: vec![
                Item::Rect { x: 10., y: 10., w: 200., h: 40., fill: Some(Rgba { r: 0xEE, g: 0xEE, b: 0xEE, a: 1. }), stroke: Some(ink) },
                Item::Line { x0: 0., y0: 60., x1: 300., y1: 60., color: ink, width: 1. },
                Item::Poly { pts: vec![(300., 300.), (400., 300.), (350., 380.)], closed: true, fill: Some(ink), stroke: Some(ink), width: 1. },
                Item::Text { x: 10., y: 70., w: 400., align: PdfAlign::Center, line: 24., spans: vec![span("标题 Hello", true), span(" 正文", false)] },
            ],
        };
        let doc = PdfDoc { w: 595., h: 842., scale: 0.75, pages: vec![page.clone(), page] };
        let bytes = render(&doc).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        // Read it back with the app's PDF reader: two pages, text drawn.
        let pdf = pureoffice_pdf::Pdf::open(bytes).unwrap();
        assert_eq!(pdf.len(), 2);
        assert_eq!(pdf.pages[0], (595., 842.));
        let bm = pdf.render(0, 1.).unwrap();
        let w = bm.width as usize;
        let dark = |y0: usize, y1: usize| (y0..y1).flat_map(|y| (0..w).map(move |x| (y * w + x) * 4)).filter(|&i| bm.rgba[i] < 100).count();
        assert!(dark(50, 80) > 50, "the text line is inked");
        assert!(dark(230, 280) > 500, "the triangle is filled (scaled by 0.75)");
    }
}
