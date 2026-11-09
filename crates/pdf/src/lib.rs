//! PDF pages as pixels. A [`Pdf`] is cheap to clone (shared bytes) and is
//! `Send`, so views render pages on background threads: every render parses
//! the file's cross-reference table afresh, which keeps hayro's non-`Send`
//! types inside one call.

use hayro::hayro_interpret::font::{Glyph as PdfGlyph, GlyphRun};
use hayro::hayro_interpret::{BlendMode, ClipPath, TransformExt, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask, interpret_page};
use hayro::kurbo::{Affine, BezPath, Point, Rect};
use hayro::hayro_interpret::font::FontQuery;
use hayro::hayro_interpret::hayro_cmap::CidFamily;
use hayro::hayro_syntax::Pdf as Doc;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use std::sync::{Arc, OnceLock};

#[derive(Debug)]
pub enum Error {
    Invalid,
    Encrypted,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Invalid => write!(f, "not a readable PDF"),
            Error::Encrypted => write!(f, "the PDF is password protected"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Clone)]
pub struct Pdf {
    bytes: Arc<Vec<u8>>,
    /// Page sizes in points (after /Rotate), in order.
    pub pages: Vec<(f32, f32)>,
}

/// One rendered page: straight-alpha RGBA8, `width` × `height` px.
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pdf {
    pub fn open(bytes: Vec<u8>) -> Result<Pdf, Error> {
        let bytes = Arc::new(bytes);
        let doc = Doc::new(bytes.clone()).map_err(|e| if format!("{e:?}").contains("ncrypt") { Error::Encrypted } else { Error::Invalid })?;
        let pages = doc.pages().iter().map(|p| p.render_dimensions()).collect();
        Ok(Pdf { bytes, pages })
    }

    pub fn len(&self) -> usize {
        self.pages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    /// Page `ix` at `scale` px per point, on white.
    pub fn render(&self, ix: usize, scale: f32) -> Option<Bitmap> {
        let doc = Doc::new(self.bytes.clone()).ok()?;
        let page = doc.pages().get(ix)?;
        let cache = RenderCache::new();
        let px = hayro::render(page, &cache, &settings(), &RenderSettings::default(), &PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE });
        let (width, height) = (px.width() as u32, px.height() as u32);
        // Drawn on opaque white, so premultiplied and straight alpha agree.
        let rgba = px.data_as_u8_slice().to_vec();
        Some(Bitmap { width, height, rgba })
    }
}

/// One character of a page's text, in points from the page's top-left.
#[derive(Clone, Debug, PartialEq)]
pub struct Char {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A search hit: the page and the boxes (points, page top-left origin),
/// one per line the match spans.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub page: usize,
    pub rects: Vec<(f32, f32, f32, f32)>,
}

/// Collects glyphs as the interpreter shows them, ignoring all painting.
struct Collect {
    out: Vec<Char>,
}

impl<'a> Device<'a> for Collect {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        if matches!(mode, DrawMode::Invisible) {
            return; // OCR layers: still searchable, so keep them below
        }
        self.run(run, &props);
    }
}

impl Collect {
    fn run(&mut self, run: &GlyphRun<'_, '_>, props: &DrawProps<'_>) {
        let glyphs = run.glyphs();
        // Glyph space is 1000 units per em, origin on the baseline.
        let em = 1000.;
        let at = |t: Affine, x: f64, y: f64| t * Point::new(x, y);
        for (i, g) in glyphs.iter().enumerate() {
            let PdfGlyph::Outline(_) = &**g else { continue };
            let Some(u) = g.as_unicode() else { continue };
            let text = match u {
                hayro::hayro_interpret::hayro_cmap::BfString::Char(c) => c.to_string(),
                hayro::hayro_interpret::hayro_cmap::BfString::String(s) => s,
            };
            if text.is_empty() {
                continue;
            }
            let t = props.transform * g.transform();
            let (o, up) = (at(t, 0., 0.), at(t, 0., em));
            // The font's size in points, and the glyph's width: up to the
            // next glyph's origin on the same line, else a full em for
            // CJK and about half for other scripts.
            let size = ((up.x - o.x).powi(2) + (up.y - o.y).powi(2)).sqrt();
            let adv = glyphs.get(i + 1).map(|n| at(props.transform * n.transform(), 0., 0.)).filter(|n| (n.y - o.y).abs() < size * 0.5 && n.x > o.x).map(|n| n.x - o.x).unwrap_or(if text.chars().next().is_some_and(|c| c as u32 >= 0x2E80) { size } else { size * 0.55 });
            // Text is upright in y-down page space: the box spans the em above the baseline.
            self.out.push(Char { text, x: o.x as f32, y: (o.y - size * 0.88) as f32, w: adv as f32, h: (size * 1.1) as f32 });
        }
    }
}

impl Pdf {
    /// Every character of page `ix` in drawing order, with its box.
    pub fn chars(&self, ix: usize) -> Vec<Char> {
        let Ok(doc) = Doc::new(self.bytes.clone()) else { return vec![] };
        let Some(page) = doc.pages().get(ix) else { return vec![] };
        let (w, h) = page.render_dimensions();
        let cache = InterpreterCache::new();
        let mut ctx = Context::new(page.initial_transform(true).to_kurbo(), Rect::new(0., 0., w as f64, h as f64), &cache, page.xref(), settings());
        let mut dev = Collect { out: vec![] };
        interpret_page(page, &mut ctx, &mut dev);
        dev.out
    }

    /// The plain text of page `ix`: characters in drawing order, a newline
    /// where the baseline changes.
    pub fn text(&self, ix: usize) -> String {
        join(&self.chars(ix)).0
    }

    /// Every case-insensitive occurrence of `query`, page by page.
    pub fn search(&self, query: &str) -> Vec<Hit> {
        let q: Vec<char> = query.to_lowercase().chars().collect();
        if q.is_empty() {
            return vec![];
        }
        let mut hits = vec![];
        for page in 0..self.len() {
            let chars = self.chars(page);
            let (text, owner) = join(&chars);
            let hay: Vec<char> = text.to_lowercase().chars().collect();
            // `to_lowercase` can change lengths (rare); fall back to exact chars then.
            let hay = if hay.len() == owner.len() { hay } else { text.chars().collect() };
            let mut i = 0;
            while i + q.len() <= hay.len() {
                if hay[i..i + q.len()] == q[..] {
                    let used: Vec<Char> = owner[i..i + q.len()].iter().flatten().map(|&c| chars[c].clone()).collect();
                    let rects = line_rects(&used);
                    if !rects.is_empty() {
                        hits.push(Hit { page, rects });
                    }
                    i += q.len();
                } else {
                    i += 1;
                }
            }
        }
        hits
    }
}

/// One box per line for a run of characters (a selection or a match).
pub fn line_rects(chars: &[Char]) -> Vec<(f32, f32, f32, f32)> {
    let mut rects: Vec<(f32, f32, f32, f32)> = vec![];
    for ch in chars {
        match rects.last_mut() {
            Some(r) if (r.1 - ch.y).abs() < ch.h * 0.5 && ch.x >= r.0 - 1. => {
                let right = (ch.x + ch.w).max(r.0 + r.2);
                r.2 = right - r.0;
            }
            _ => rects.push((ch.x, ch.y, ch.w, ch.h)),
        }
    }
    rects
}

/// The text of `chars` as one string, with a newline where the line changes.
pub fn text_of(chars: &[Char]) -> String {
    join(chars).0
}

/// The character nearest to the point (x, y) in page points.
pub fn nearest(chars: &[Char], x: f32, y: f32) -> Option<usize> {
    let dist = |c: &Char| {
        let dx = (c.x - x).max(0.).max(x - (c.x + c.w));
        let dy = (c.y - y).max(0.).max(y - (c.y + c.h));
        // Weigh the vertical miss more: picking the right line matters most.
        dx * dx + 4. * dy * dy
    };
    chars.iter().enumerate().min_by(|a, b| dist(a.1).total_cmp(&dist(b.1))).map(|(i, _)| i)
}

/// The text of `chars` with line breaks, and for every character of it the
/// index of the `Char` it came from (None for inserted breaks).
fn join(chars: &[Char]) -> (String, Vec<Option<usize>>) {
    let mut text = String::new();
    let mut owner = vec![];
    let mut prev: Option<&Char> = None;
    for (i, c) in chars.iter().enumerate() {
        if let Some(p) = prev
            && ((p.y - c.y).abs() > p.h.min(c.h) * 0.5 || c.x < p.x - 1.)
        {
            text.push('\n');
            owner.push(None);
        }
        for ch in c.text.chars() {
            text.push(ch);
            owner.push(Some(i));
        }
        prev = Some(c);
    }
    (text, owner)
}

/// Standard fonts from hayro's embedded set; CJK fonts the file does not
/// embed fall back to a system font.
fn settings() -> InterpreterSettings {
    let base = InterpreterSettings::default();
    let standard = base.font_resolver.clone();
    InterpreterSettings {
        font_resolver: Arc::new(move |q| match q {
            FontQuery::Fallback(f) if f.character_collection.as_ref().is_some_and(|c| matches!(c.family, CidFamily::AdobeGB1 | CidFamily::AdobeCNS1 | CidFamily::AdobeJapan1 | CidFamily::AdobeKorea1)) => cjk_font().map(|d| (d, 0)).or_else(|| standard(q)),
            _ => standard(q),
        }),
        ..base
    }
}

fn cjk_font() -> Option<hayro::hayro_interpret::font::FontData> {
    static FONT: OnceLock<Option<Arc<Vec<u8>>>> = OnceLock::new();
    FONT.get_or_init(|| {
        const CANDIDATES: &[&str] = &[
            "/System/Library/Fonts/Supplemental/Songti.ttc",
            "/System/Library/Fonts/STHeiti Light.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "C:\\Windows\\Fonts\\simsun.ttc",
            "C:\\Windows\\Fonts\\msyh.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        ];
        CANDIDATES.iter().find_map(|p| std::fs::read(p).ok()).map(Arc::new)
    })
    .clone()
    .map(|d| d as hayro::hayro_interpret::font::FontData)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_text_with_its_position() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/artifacts/m2-sample.pdf")).unwrap();
        let pdf = Pdf::open(bytes).unwrap();
        let text = pdf.text(0);
        assert!(text.chars().filter(|c| !c.is_whitespace()).count() > 20, "the sample has text: {text:?}");
        // Search for a word the page actually contains.
        let word: String = text.split_whitespace().find(|w| w.chars().count() >= 3).unwrap().chars().take(3).collect();
        let hits = pdf.search(&word);
        assert!(!hits.is_empty(), "{word:?} found");
        let (w, h) = pdf.pages[hits[0].page];
        let r = hits[0].rects[0];
        assert!(r.0 >= 0. && r.0 < w && r.1 >= -5. && r.1 < h && r.2 > 1. && r.3 > 3., "{r:?} on {w}×{h}");
        assert!(pdf.search("zzqx\u{1F600}nope").is_empty());
    }

    #[test]
    fn selects_a_span_of_text() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/artifacts/m2-sample.pdf")).unwrap();
        let pdf = Pdf::open(bytes).unwrap();
        let chars = pdf.chars(0);
        let hit = pdf.search("列表项").into_iter().next().unwrap();
        let (x, y, w, h) = hit.rects[0];
        // The nearest character to the match's first point is its first char.
        let a = nearest(&chars, x + 1., y + h / 2.).unwrap();
        let b = nearest(&chars, x + w - 1., y + h / 2.).unwrap();
        assert_eq!(text_of(&chars[a..=b]), "列表项");
        assert_eq!(line_rects(&chars[a..=b]).len(), 1);
        // Far below all text still lands on the last line, not nowhere.
        assert!(nearest(&chars, 10., 5000.).is_some());
    }

    #[test]
    fn renders_the_sample() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/artifacts/m2-sample.pdf")).unwrap();
        let pdf = Pdf::open(bytes).unwrap();
        assert!(!pdf.is_empty());
        let (w, h) = pdf.pages[0];
        assert!(w > 500. && h > 800., "A4 in points: {w}×{h}");
        let bm = pdf.render(0, 0.5).unwrap();
        assert_eq!(bm.rgba.len(), (bm.width * bm.height * 4) as usize);
        // Something besides the white background got drawn.
        assert!(bm.rgba.chunks(4).any(|p| p[0] < 200));
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(Pdf::open(b"not a pdf".to_vec()).is_err());
    }
}
