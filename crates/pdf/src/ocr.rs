//! OCR for pages without a text layer. The embedded Tesseract fast models are
//! loaded once per process and combined in one multi-language pass, matching
//! Tesseract's normal eng+chi_sim behavior without recognizing every page twice.
use crate::{Bitmap, Char};
use flate2::read::GzDecoder;
use std::io::Read;
use std::sync::OnceLock;
use tesseroxide::multilang::MultiEngine;
use tesseroxide::page::api::recognize_page_multi;
use tesseroxide::result::{BBox, Page};
use tesseroxide::{Engine, PageOptions, Pix};

pub(super) const SCALE: f32 = 3.;
// Below this, noise in photos and drawings is more likely than usable text.
const MIN_CONFIDENCE: f32 = 30.;
const ENG: &[u8] = include_bytes!("../models/eng.traineddata.gz");
const CHI_SIM: &[u8] = include_bytes!("../models/chi_sim.traineddata.gz");

static ENGINES: OnceLock<Option<MultiEngine>> = OnceLock::new();

fn inflate(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![];
    GzDecoder::new(bytes).read_to_end(&mut out).ok()?;
    Some(out)
}

fn model(bytes: &[u8]) -> Option<Engine> {
    Engine::from_bytes(&inflate(bytes)?, None).ok()
}

fn engines() -> Option<&'static MultiEngine> {
    ENGINES
        .get_or_init(|| {
            let eng = model(ENG)?;
            let eng_params = eng.params.clone();
            let eng_us = eng.us.clone();
            let chi_sim = model(CHI_SIM)?;
            let chi_params = chi_sim.params.clone();
            let chi_us = chi_sim.us.clone();
            Some(MultiEngine::from_engines(vec![("eng".into(), eng, eng_params, eng_us), ("chi_sim".into(), chi_sim, chi_params, chi_us)]))
        })
        .as_ref()
}

/// Whether the rendered page is entirely blank. Sparse pages still go through
/// OCR: even one small line of text is meant to be found.
fn blank(bitmap: &Bitmap) -> bool {
    !bitmap.rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 16 && px[..3].iter().any(|c| *c < 245))
}

struct Entry {
    text: String,
    bbox: BBox,
    spaces_before: i32,
}

fn clamp(v: i32, hi: i32) -> i32 {
    v.clamp(0, hi.max(0))
}

/// OCR boxes are occasionally much wider than their glyph (most visibly for
/// CJK words merged from several recognition units). Cap them at the line's
/// approximate glyph width, then at the next glyph's left edge.
fn correct(entries: &mut [Entry], line_h: f32, width: i32, height: i32) {
    let max_w = (line_h * 1.15).max(1.).round() as i32;
    for i in 0..entries.len() {
        let left = clamp(entries[i].bbox.left, width).min(width - 1);
        let mut right = clamp(entries[i].bbox.right, width).clamp(left + 1, width);
        if right - left > max_w {
            right = (left + max_w).min(width);
        }
        if let Some(next) = entries.get(i + 1) {
            let next_left = clamp(next.bbox.left, width);
            if next_left > left && right > next_left {
                right = next_left;
            }
        }
        entries[i].bbox.left = left;
        entries[i].bbox.right = right;
        let top = clamp(entries[i].bbox.top, height).min(height - 1);
        entries[i].bbox.top = top;
        entries[i].bbox.bottom = clamp(entries[i].bbox.bottom, height).clamp(top + 1, height);
    }
}

fn chars_of(page: &Page, bitmap: &Bitmap, page_w: f32, page_h: f32) -> Vec<Char> {
    let (iw, ih) = (bitmap.width as i32, bitmap.height as i32);
    if iw <= 0 || ih <= 0 || page_w <= 0. || page_h <= 0. {
        return vec![];
    }
    let (sx, sy) = (page_w / iw as f32, page_h / ih as f32);
    let mut out = vec![];
    for block in page.blocks.iter().filter(|b| b.kind.is_text()) {
        for paragraph in &block.paragraphs {
            for line in &paragraph.lines {
                let mut entries = vec![];
                for word in line.words.iter().filter(|w| w.confidence >= MIN_CONFIDENCE) {
                    for (ix, symbol) in word.symbols.iter().enumerate() {
                        if symbol.text.trim().is_empty() {
                            continue;
                        }
                        entries.push(Entry { text: symbol.text.clone(), bbox: symbol.bbox, spaces_before: if ix == 0 { word.blanks_before } else { 0 } });
                    }
                }
                let line_h = (line.bbox.bottom - line.bbox.top).max(1) as f32;
                correct(&mut entries, line_h, iw, ih);
                let mut prev_right = None;
                for entry in entries {
                    if entry.spaces_before > 0
                        && let Some(prev) = prev_right
                    {
                        let gap = entry.bbox.left - prev;
                        if gap > 0 {
                            let space_w = (gap as f32).min(line_h * 1.5).max(1.) * sx;
                            let x = (entry.bbox.left as f32 * sx - space_w).max(prev as f32 * sx);
                            let y = line.bbox.top as f32 * sy;
                            let h = line_h * sy;
                            out.push(Char { text: " ".into(), x, y, w: space_w, h, quad: [(x, y), (x + space_w, y), (x, y + h), (x + space_w, y + h)] });
                        }
                    }
                    let x = entry.bbox.left as f32 * sx;
                    let y = entry.bbox.top as f32 * sy;
                    let w = ((entry.bbox.right - entry.bbox.left) as f32 * sx).max(0.1);
                    let h = ((entry.bbox.bottom - entry.bbox.top) as f32 * sy).max(0.1);
                    out.push(Char { text: entry.text, x, y, w, h, quad: [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] });
                    prev_right = Some(entry.bbox.right);
                }
            }
        }
    }
    out
}

/// Recognize a rendered page. Returns no characters when the embedded models
/// cannot initialize or the page is blank; OCR is best-effort and never makes
/// an otherwise readable PDF fail to open.
pub(super) fn recognize(bitmap: &Bitmap, page_w: f32, page_h: f32) -> Vec<Char> {
    if blank(bitmap) {
        return vec![];
    }
    let Some(engines) = engines() else { return vec![] };
    let Ok(pix) = Pix::from_rgba(bitmap.width as usize, bitmap.height as usize, &bitmap.rgba) else { return vec![] };
    let dpi = (bitmap.width as f32 / page_w * 72.).round() as i32;
    let opt = PageOptions { psm: 3, source_dpi: dpi, user_dpi: dpi, ..Default::default() };
    let Ok(page) = recognize_page_multi(engines, (&pix).into(), &opt) else { return vec![] };
    chars_of(&page, bitmap, page_w, page_h)
}
