//! PDF pages as pixels. A [`Pdf`] is cheap to clone (shared bytes) and is
//! `Send`, so views render pages on background threads: every render parses
//! the file's cross-reference table afresh, which keeps hayro's non-`Send`
//! types inside one call.

use hayro::hayro_interpret::InterpreterSettings;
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
