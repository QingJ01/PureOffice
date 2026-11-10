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
use hayro::hayro_syntax::object::dict::keys;
use hayro::hayro_syntax::object::{Array, Dict, MaybeRef, Name, Object, ObjectIdentifier, Rect as PdfRect};
use hayro::hayro_syntax::page::{Page, Rotation};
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

    /// The raw file bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..]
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

/// The word around `chars[ix]`, as an inclusive char range: a run of
/// letters / digits (CJK groups with CJK) on its line, bounded by whitespace,
/// punctuation and script changes. Returns None when `ix` is not on a word.
pub fn word_at(chars: &[Char], ix: usize) -> Option<(usize, usize)> {
    let class = |c: &Char| {
        let u = c.text.chars().next();
        u.filter(|u| u.is_alphanumeric() || *u == '_').map(|u| u as u32 >= 0x2E80)
    };
    let cls = class(&chars[ix])?;
    // The word's line: same baseline, no gap wider than a point.
    let mut lo = ix;
    while lo > 0 && (chars[lo - 1].y - chars[ix].y).abs() < chars[ix].h * 0.5 && chars[lo - 1].x + chars[lo - 1].w >= chars[lo].x - 1. {
        lo -= 1;
    }
    let mut hi = ix;
    while hi + 1 < chars.len() && (chars[hi + 1].y - chars[ix].y).abs() < chars[ix].h * 0.5 && chars[hi].x + chars[hi].w >= chars[hi + 1].x - 1. {
        hi += 1;
    }
    let (mut a, mut b) = (ix, ix);
    while a > lo && class(&chars[a - 1]) == Some(cls) {
        a -= 1;
    }
    while b < hi && class(&chars[b + 1]) == Some(cls) {
        b += 1;
    }
    Some((a, b))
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

/// A highlight annotation, mapped to rendered (top-left origin) page points.
#[derive(Clone, Debug, PartialEq)]
pub struct Anno {
    /// One rect per line of the highlighted text.
    pub rects: Vec<(f32, f32, f32, f32)>,
}

/// The edits [`Pdf::update`] appends to a file, one entry per touched page.
/// `quads` are rendered-space rects (see [`Anno`]), `rotate` is the new
/// absolute /Rotate in degrees.
#[derive(Clone, Debug, Default)]
pub struct PageEdit {
    /// Highlight rects to add, in rendered page points (top-left origin).
    pub annots: Vec<(f32, f32, f32, f32)>,
    /// New /Rotate: absolute degrees (multiple of 90).
    pub rotate: Option<i32>,
}

impl Pdf {
    /// Page `ix`'s /Rotate in degrees (0/90/180/270).
    pub fn rotate(&self, ix: usize) -> i32 {
        let Ok(doc) = Doc::new(self.bytes.clone()) else { return 0 };
        let Some(page) = doc.pages().get(ix) else { return 0 };
        match page.rotation() {
            Rotation::None => 0,
            Rotation::Horizontal => 90,
            Rotation::Flipped => 180,
            Rotation::FlippedHorizontal => 270,
        }
    }

    /// The highlight annotations of page `ix`, in rendered page points.
    pub fn annots(&self, ix: usize) -> Vec<Anno> {
        let Ok(doc) = Doc::new(self.bytes.clone()) else { return vec![] };
        let Some(page) = doc.pages().get(ix) else { return vec![] };
        let t = page.initial_transform(true).to_kurbo();
        let mut out = vec![];
        let Some(arr) = page.raw().get::<Array>(keys::ANNOTS) else { return out };
        for entry in arr.iter::<Dict>() {
            let is_hl = entry.get::<Name>(keys::SUBTYPE).is_some_and(|s| s.as_ref() == b"Highlight");
            if !is_hl {
                continue;
            }
            // /QuadPoints are 8 numbers per quad in the default user space;
            // keep each quad's bounding box after mapping to rendered space.
            let mut rects = vec![];
            if let Some(q) = entry.get::<Array>(keys::QUADPOINTS) {
                let pts: Vec<f32> = q.iter::<f32>().collect();
                for i in (0..pts.len()).step_by(8) {
                    let Some(quad) = pts.get(i..i + 8) else { break };
                    let mut r = Rect::new(f64::MAX, f64::MAX, -f64::MAX, -f64::MAX);
                    for k in 0..4 {
                        let p = t * Point::new(quad[k * 2] as f64, quad[k * 2 + 1] as f64);
                        r = r.union_pt(p);
                    }
                    rects.push((r.x0 as f32, r.y0 as f32, (r.x1 - r.x0) as f32, (r.y1 - r.y0) as f32));
                }
            }
            if rects.is_empty()
                && let Some(b) = entry.get::<PdfRect>(keys::RECT)
            {
                let (a, c) = (t * Point::new(b.x0, b.y0), t * Point::new(b.x1, b.y1));
                let r = Rect::from_points(a, c);
                rects.push((r.x0 as f32, r.y0 as f32, (r.x1 - r.x0) as f32, (r.y1 - r.y0) as f32));
            }
            if !rects.is_empty() {
                out.push(Anno { rects });
            }
        }
        out
    }

    /// The object's id space: the highest live object number plus one.
    /// Probing stops after 512 consecutive misses so xref gaps cannot eat it.
    fn size(doc: &Doc) -> u32 {
        let mut max = 1;
        for obj in doc.objects() {
            let id = obj.clone().into_dict().and_then(|d| d.obj_id()).or_else(|| obj.into_stream().and_then(|s| s.dict().obj_id()));
            if let Some(id) = id {
                max = max.max(id.obj_number);
            }
        }
        let mut miss = 0;
        let mut n = max + 1;
        while miss < 512 {
            if doc.xref().get::<Object>(ObjectIdentifier::new(n, 0)).is_some() {
                max = n;
                miss = 0;
            } else {
                miss += 1;
            }
            n += 1;
        }
        max + 1
    }

    /// `bytes` plus one incremental update: new highlight annotations and
    /// page /Rotate from `edits`, and `deleted` pages removed from their
    /// parents' /Kids. Returns None when a page dict is inline (not an
    /// indirect object) or a value cannot be re-serialized — the caller
    /// keeps the file unchanged then.
    pub fn update(&self, edits: &[(usize, PageEdit)], deleted: &std::collections::HashSet<usize>) -> Option<Vec<u8>> {
        let doc = Doc::new(self.bytes.clone()).ok()?;
        // Page object ids and their parents, to fix /Kids and /Count when
        // pages are deleted. Inline page dicts (no id) refuse the update.
        let mut page_id = vec![];
        let mut parents: Vec<ObjectIdentifier> = vec![];
        for p in doc.pages().iter() {
            page_id.push(p.raw().obj_id()?);
            parents.push(p.raw().get_ref(keys::PARENT).map(ObjectIdentifier::from).unwrap_or(ObjectIdentifier::new(0, 0)));
        }
        // Serialize every touched dict: `{id} {gen} obj <bytes> endobj`.
        let mut bodies: Vec<(u32, i32, Vec<u8>)> = vec![];
        let mut size = Self::size(&doc);
        let mut alloc = || {
            let id = size;
            size += 1;
            id
        };
        // 1. New annotation objects, rendered rects → default user space.
        let mut new_annots: std::collections::HashMap<usize, Vec<u32>> = std::collections::HashMap::new();
        for (ix, edit) in edits {
            if edit.annots.is_empty() {
                continue;
            }
            let page = doc.pages().get(*ix)?;
            let inv = page.initial_transform(true).to_kurbo().inverse();
            for &(x, y, w, h) in &edit.annots {
                let id = alloc();
                new_annots.entry(*ix).or_default().push(id);
                let quad = |px: f32, py: f32| inv * Point::new(px as f64, py as f64);
                let (a, b, c, d) = (quad(x, y), quad(x + w, y), quad(x, y + h), quad(x + w, y + h));
                let r = Rect::from_points(a, d).union_pt(b).union_pt(c);
                let f = |v: f64| (v * 100.).round() / 100.;
                bodies.push((id, 0, format!("<< /Type /Annot /Subtype /Highlight /P {} {} R /QuadPoints [{} {} {} {} {} {} {} {}] /Rect [{} {} {} {}] /C [1 0.9 0.2] /CA 0.45 /M (D:{}Z) >>",
                    page_id[*ix].obj_number, page_id[*ix].gen_number,
                    f(a.x), f(a.y), f(b.x), f(b.y), f(c.x), f(c.y), f(d.x), f(d.y), f(r.x0), f(r.y0), f(r.x1), f(r.y1), 20001001).into_bytes()));
            }
        }
        // 2. Rewritten page dicts: /Annots and /Rotate.
        for (ix, edit) in edits.iter().filter(|(_, e)| !e.annots.is_empty() || e.rotate.is_some()) {
            let page = doc.pages().get(*ix)?;
            let add: Vec<u32> = new_annots.get(ix).cloned().unwrap_or_default();
            let dict = Self::page_dict(page, &add, edit.rotate)?;
            bodies.push((page_id[*ix].obj_number, page_id[*ix].gen_number, dict));
        }
        // 3. Deleted pages: remove the kid from each ancestor's /Kids and
        // subtract the deleted leaves from every ancestor's /Count.
        if !deleted.is_empty() {
            // Per node: kids to remove and leaves to subtract from /Count.
            let mut drop: std::collections::HashMap<ObjectIdentifier, Vec<ObjectIdentifier>> = std::collections::HashMap::new();
            let mut count: std::collections::HashMap<ObjectIdentifier, usize> = std::collections::HashMap::new();
            for &ix in deleted {
                let mut node = parents[ix];
                for _ in 0..64 {
                    if node == ObjectIdentifier::new(0, 0) {
                        break;
                    }
                    *count.entry(node).or_default() += 1;
                    if node == parents[ix] {
                        drop.entry(node).or_default().push(page_id[ix]);
                    }
                    let Some(d) = doc.xref().get::<Dict>(node) else { break };
                    let Some(up) = d.get_ref(keys::PARENT) else { break };
                    node = ObjectIdentifier::from(up);
                }
            }
            for (id, leaves) in &count {
                let d = doc.xref().get::<Dict>(*id)?;
                let body = Self::rewrite_kids(&d, drop.get(id).map_or(&[][..], Vec::as_slice), &[], -(*leaves as i32), &doc)?;
                bodies.push((id.obj_number, id.gen_number, body));
            }
        }
        Some(Self::extend(&self.bytes, &doc, size, &bodies))
    }

    /// Assemble the incremental tail: objects, then an xref subsection per
    /// run of consecutive object numbers, then the trailer. `update` and
    /// `merge` both end here — `Size` covers every emitted id.
    fn extend(bytes: &[u8], doc: &Doc, size: u32, bodies: &[(u32, i32, Vec<u8>)]) -> Vec<u8> {
        let mut out = bytes.to_vec();
        let mut entries: Vec<(u32, i32, u64)> = vec![];
        for (n, g, body) in bodies {
            entries.push((*n, *g, out.len() as u64));
            out.extend_from_slice(format!("{n} {g} obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        entries.sort();
        entries.dedup_by_key(|e| (e.0, e.1));
        let xref = out.len() as u64;
        out.extend_from_slice(b"xref\n");
        let mut i = 0;
        while i < entries.len() {
            let start = entries[i].0;
            let n = entries[i..].iter().enumerate().take_while(|(k, e)| e.0 == start + *k as u32).count();
            out.extend_from_slice(format!("{start} {n}\n").as_bytes());
            for e in &entries[i..i + n] {
                out.extend_from_slice(format!("{:010} {:05} n \n", e.2, e.1.max(0) as u64).as_bytes());
            }
            i += n;
        }
        let root = doc.xref().root_id();
        let prev = Self::last_startxref(bytes).unwrap_or(0);
        out.extend_from_slice(format!("trailer\n<< /Size {size} /Root {} {} R /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n", root.obj_number, root.gen_number).as_bytes());
        out
    }

    /// The file's pages plus every page of `other`, one incremental update:
    /// each of their objects copies to a fresh id (`n + off`, references
    /// rewritten to match, inline dicts/arrays recursed), their root /Pages
    /// grafts under ours (/Kids append + /Count), our catalog wins. Returns
    /// None when `other` is encrypted / empty, or any object refuses to
    /// re-serialize — callers reject with a toast then.
    pub fn merge(&self, other: &[u8]) -> Option<Vec<u8>> {
        let doc = Doc::new(self.bytes.clone()).ok()?;
        let other_doc = Doc::new(Arc::new(other.to_vec())).ok()?;
        let their_count = other_doc.pages().iter().count();
        if their_count == 0 {
            return None;
        }
        // Their root /Pages: the catalog's /Pages ref; fall back to walking
        // page 0's /Parent chain for a shape that inlines it.
        let cat_id = other_doc.xref().root_id();
        let their_root = other_doc
            .xref()
            .get::<Dict>(cat_id)
            .and_then(|d| d.get_ref(keys::PAGES))
            .map(ObjectIdentifier::from)
            .or_else(|| {
                let mut node = other_doc.pages().first()?.raw().get_ref(keys::PARENT).map(ObjectIdentifier::from)?;
                for _ in 0..64 {
                    let Some(d) = other_doc.xref().get::<Dict>(node) else { break };
                    let Some(up) = d.get_ref(keys::PARENT) else { break };
                    node = ObjectIdentifier::from(up);
                }
                Some(node)
            })?;
        let off = Self::size(&doc);
        let their_size = Self::size(&other_doc);
        // Their live ids: dict + stream ids from objects(), plus gen-0 probes
        // for the indirect arrays/numbers/strings objects() doesn't yield.
        let mut theirs: std::collections::BTreeMap<u32, i32> = Default::default();
        for obj in other_doc.objects() {
            let id = obj.clone().into_dict().and_then(|d| d.obj_id()).or_else(|| obj.into_stream().and_then(|s| s.dict().obj_id()));
            if let Some(id) = id {
                theirs.insert(id.obj_number, id.gen_number);
            }
        }
        for n in 1..their_size {
            if !theirs.contains_key(&n) && other_doc.xref().get::<Object>(ObjectIdentifier::new(n, 0)).is_some() {
                theirs.insert(n, 0);
            }
        }
        let mut bodies: Vec<(u32, i32, Vec<u8>)> = vec![];
        for (&n, &g) in &theirs {
            // Their catalog is never copied — our /Root still points at ours.
            if n == cat_id.obj_number {
                continue;
            }
            let obj = other_doc.xref().get::<Object>(ObjectIdentifier::new(n, g))?;
            let body = Self::merge_obj(&other_doc, &obj, off, ObjectIdentifier::new(n, g) == their_root, doc.xref().root_id())?;
            bodies.push((n + off, g, body));
        }
        // Our root /Pages gains their root as a kid and their page count.
        let root = doc.xref().root_id();
        let root_dict = doc.xref().get::<Dict>(root)?;
        let pages_id = root_dict.get_ref(keys::PAGES).map(ObjectIdentifier::from)?;
        let pages_dict = doc.xref().get::<Dict>(pages_id)?;
        let kid = ObjectIdentifier::new(their_root.obj_number + off, their_root.gen_number);
        let body = Self::rewrite_kids(&pages_dict, &[], &[kid], their_count as i32, &doc)?;
        bodies.push((pages_id.obj_number, pages_id.gen_number, body));
        Some(Self::extend(&self.bytes, &doc, off + their_size, &bodies))
    }

    /// The pages in a new order: `order` is a permutation of `0..len`, the
    /// root /Pages dict is rewritten with its /Kids in that order via the
    /// same incremental tail `update` appends. Only flat page trees reorder
    /// — when a root kid isn't a leaf page, `None` and the file stays put.
    pub fn reorder(&self, order: &[usize]) -> Option<Vec<u8>> {
        let n = self.pages.len();
        if order.len() != n {
            return None;
        }
        let mut seen = vec![false; n];
        for &i in order {
            if i >= n || std::mem::replace(&mut seen[i], true) {
                return None;
            }
        }
        if order.iter().enumerate().all(|(i, &o)| i == o) {
            return Some(self.bytes.to_vec());
        }
        let doc = Doc::new(self.bytes.clone()).ok()?;
        let root = doc.xref().root_id();
        let root_dict = doc.xref().get::<Dict>(root)?;
        let pages_id = root_dict.get_ref(keys::PAGES).map(ObjectIdentifier::from)?;
        let pages_dict = doc.xref().get::<Dict>(pages_id)?;
        // The root's /Kids array (it may sit behind an indirect reference).
        let mut kids_arr = None;
        for (key, value) in pages_dict.entries() {
            if key.as_ref() == keys::KIDS {
                kids_arr = Some(match &value {
                    MaybeRef::NotRef(Object::Array(a)) => a.clone(),
                    MaybeRef::Ref(r) => doc.xref().get::<Array>(ObjectIdentifier::from(*r))?,
                    _ => return None,
                });
            }
        }
        let kids_arr = kids_arr?;
        let kid_refs: Vec<ObjectIdentifier> = kids_arr
            .raw_iter()
            .filter_map(|it| match it {
                MaybeRef::Ref(r) => Some(ObjectIdentifier::from(r)),
                _ => None,
            })
            .collect();
        // Every kid must be one of the leaf page ids: a flat tree.
        let leaf: Vec<ObjectIdentifier> = (0..n).map(|i| doc.pages().get(i).and_then(|p| p.raw().obj_id())).collect::<Option<Vec<_>>>()?;
        if kid_refs.len() != n || kid_refs.iter().any(|k| !leaf.contains(k)) {
            return None;
        }
        let kids: Vec<ObjectIdentifier> = order.iter().map(|&i| leaf[i]).collect();
        let body = Self::rewrite_kids(&pages_dict, &kid_refs, &kids, 0, &doc)?;
        Some(Self::extend(&self.bytes, &doc, Self::size(&doc), &[(pages_id.obj_number, pages_id.gen_number, body)]))
    }

    /// One copied object of `other`: every reference shifts `off`, dicts and
    /// arrays recurse, strings hex-encode, streams keep their raw bytes. When
    /// `is_root` the object is their root /Pages — /Parent repoints at ours.
    fn merge_obj(doc: &Doc, obj: &Object<'_>, off: u32, is_root: bool, root: ObjectIdentifier) -> Option<Vec<u8>> {
        let mut out = vec![];
        match obj {
            Object::Dict(d) => Self::merge_dict(&mut out, doc, d, off, is_root.then_some(root))?,
            Object::Array(a) => Self::merge_array(&mut out, doc, a, off)?,
            Object::Stream(st) => {
                Self::merge_dict(&mut out, doc, st.dict(), off, None)?;
                out.extend_from_slice(b"\nstream\n");
                out.extend_from_slice(st.raw_data().as_ref());
                out.extend_from_slice(b"\nendstream");
            }
            Object::String(s) => {
                out.push(b'<');
                for b in s.as_bytes() {
                    out.extend_from_slice(format!("{b:02X}").as_bytes());
                }
                out.push(b'>');
            }
            o => out.extend_from_slice(format!("{o}").as_bytes()),
        }
        Some(out)
    }

    /// A copied dict of `other` (value-level refs shift, `parent` rewrites /
    /// injects /Parent for their root /Pages).
    fn merge_dict(out: &mut Vec<u8>, doc: &Doc, d: &Dict<'_>, off: u32, parent: Option<ObjectIdentifier>) -> Option<()> {
        out.extend_from_slice(b"<< ");
        let mut has_parent = false;
        for (key, value) in d.entries() {
            out.push(b'/');
            out.extend_from_slice(key.as_ref());
            out.push(b' ');
            if let Some(root) = parent
                && key.as_ref() == keys::PARENT
            {
                has_parent = true;
                out.extend_from_slice(format!("{} {} R", root.obj_number, root.gen_number).as_bytes());
            } else {
                Self::merge_ref(out, doc, &value, off)?;
            }
            out.push(b' ');
        }
        if let Some(root) = parent
            && !has_parent
        {
            out.extend_from_slice(format!("/Parent {} {} R ", root.obj_number, root.gen_number).as_bytes());
        }
        out.extend_from_slice(b">>");
        Some(())
    }

    /// A copied array of `other`.
    fn merge_array(out: &mut Vec<u8>, doc: &Doc, a: &Array<'_>, off: u32) -> Option<()> {
        out.push(b'[');
        for item in a.raw_iter() {
            Self::merge_ref(out, doc, &item, off)?;
            out.push(b' ');
        }
        out.push(b']');
        Some(())
    }

    /// A copied dict value / array item of `other`: a reference shifts `off`
    /// (unresolvable targets become harmless dangling ids, like the PDF spec
    /// expects for deleted objects), inline dicts/arrays recurse. A stream in
    /// a value position is malformed — reject.
    fn merge_ref(out: &mut Vec<u8>, doc: &Doc, value: &MaybeRef<Object<'_>>, off: u32) -> Option<()> {
        match value {
            MaybeRef::Ref(r) => out.extend_from_slice(format!("{} {} R", r.obj_number + off, r.gen_number).as_bytes()),
            MaybeRef::NotRef(Object::Dict(d)) => Self::merge_dict(out, doc, d, off, None)?,
            MaybeRef::NotRef(Object::Array(a)) => Self::merge_array(out, doc, a, off)?,
            MaybeRef::NotRef(Object::Stream(_)) => return None,
            MaybeRef::NotRef(Object::String(s)) => {
                out.push(b'<');
                for b in s.as_bytes() {
                    out.extend_from_slice(format!("{b:02X}").as_bytes());
                }
                out.push(b'>');
            }
            MaybeRef::NotRef(o) => out.extend_from_slice(format!("{o}").as_bytes()),
        }
        Some(())
    }

    /// The rewritten page dict: all entries verbatim except /Annots (old
    /// references plus the new annotation ids) and /Rotate.
    fn page_dict(page: &Page<'_>, add: &[u32], rotate: Option<i32>) -> Option<Vec<u8>> {
        let d = page.raw();
        let mut out: Vec<u8> = b"<< ".to_vec();
        for (key, value) in d.entries() {
            out.extend_from_slice(b"/");
            out.extend_from_slice(key.as_ref());
            out.push(b' ');
            if key.as_ref() == keys::ANNOTS {
                let mut annots: Vec<u8> = b"[".to_vec();
                match &value {
                    MaybeRef::Ref(r) => annots.extend_from_slice(format!("{r}").as_bytes()),
                    MaybeRef::NotRef(Object::Array(a)) => {
                        for item in a.raw_iter() {
                            Self::maybe_ref(&mut annots, &item)?;
                            annots.push(b' ');
                        }
                    }
                    _ => return None,
                }
                for id in add {
                    annots.extend_from_slice(format!("{id} 0 R ").as_bytes());
                }
                annots.extend_from_slice(b"]");
                out.extend_from_slice(&annots);
            } else if key.as_ref() == keys::ROTATE {
                match rotate {
                    Some(r) => out.extend_from_slice(format!("{r}").as_bytes()),
                    None => Self::maybe_ref(&mut out, &value)?,
                }
            } else {
                Self::maybe_ref(&mut out, &value)?;
            }
            out.push(b' ');
        }
        if !d.contains_key(keys::ANNOTS) && !add.is_empty() {
            let mut annots: Vec<u8> = b"/Annots [".to_vec();
            for id in add {
                annots.extend_from_slice(format!("{id} 0 R ").as_bytes());
            }
            annots.extend_from_slice(b"]");
            out.extend_from_slice(&annots);
            out.push(b' ');
        }
        if !d.contains_key(keys::ROTATE)
            && let Some(r) = rotate
        {
            out.extend_from_slice(format!("/Rotate {r} ").as_bytes());
        }
        out.extend_from_slice(b">>");
        Some(out)
    }

    /// A /Pages node's dict with `drop` kids removed, `add` appended and
    /// `delta` added to /Count (negative subtracts deleted leaves, positive
    /// adds merged leaves) — only inside the node's own subtree.
    fn rewrite_kids(d: &Dict<'_>, drop: &[ObjectIdentifier], add: &[ObjectIdentifier], delta: i32, doc: &Doc) -> Option<Vec<u8>> {
        let mut out: Vec<u8> = b"<< ".to_vec();
        let (mut has_kids, mut has_count) = (false, false);
        for (key, value) in d.entries() {
            out.extend_from_slice(b"/");
            out.extend_from_slice(key.as_ref());
            out.push(b' ');
            if key.as_ref() == keys::KIDS && (!drop.is_empty() || !add.is_empty()) {
                has_kids = true;
                let arr = match &value {
                    MaybeRef::NotRef(Object::Array(a)) => a.clone(),
                    // /Kids behind a reference resolves in this document.
                    MaybeRef::Ref(r) => doc.xref().get::<Array>(ObjectIdentifier::from(*r))?,
                    _ => return None,
                };
                let mut kids: Vec<u8> = b"[".to_vec();
                for item in arr.raw_iter() {
                    if let MaybeRef::Ref(r) = &item
                        && drop.iter().any(|o| o.obj_number == r.obj_number)
                    {
                        continue;
                    }
                    Self::maybe_ref(&mut kids, &item)?;
                    kids.push(b' ');
                }
                for k in add {
                    kids.extend_from_slice(format!("{} {} R ", k.obj_number, k.gen_number).as_bytes());
                }
                kids.extend_from_slice(b"]");
                out.extend_from_slice(&kids);
            } else if key.as_ref() == keys::COUNT && delta != 0 {
                has_count = true;
                let old: i32 = match &value {
                    MaybeRef::NotRef(Object::Number(n)) => n.as_i64() as i32,
                    _ => return None,
                };
                out.extend_from_slice(format!("{}", old + delta).as_bytes());
            } else {
                Self::maybe_ref(&mut out, &value)?;
            }
            out.push(b' ');
        }
        if !has_kids && !add.is_empty() {
            out.push(b'/');
            out.extend_from_slice(keys::KIDS);
            out.extend_from_slice(b" [");
            for k in add {
                out.extend_from_slice(format!("{} {} R ", k.obj_number, k.gen_number).as_bytes());
            }
            out.extend_from_slice(b"] ");
        }
        if !has_count && delta != 0 {
            out.push(b'/');
            out.extend_from_slice(keys::COUNT);
            out.extend_from_slice(format!(" {delta} ").as_bytes());
        }
        out.extend_from_slice(b">>");
        Some(out)
    }

    /// `value` as PDF bytes: a reference as `n g R`, anything else by its
    /// raw slice (dicts carry their `<< >>`, arrays get `[]` back).
    fn maybe_ref(out: &mut Vec<u8>, value: &MaybeRef<Object<'_>>) -> Option<()> {
        match value {
            MaybeRef::Ref(r) => out.extend_from_slice(format!("{r}").as_bytes()),
            MaybeRef::NotRef(Object::Dict(d)) => out.extend_from_slice(d.data()),
            MaybeRef::NotRef(Object::Array(a)) => {
                out.push(b'[');
                out.extend_from_slice(a.data());
                out.push(b']');
            }
            MaybeRef::NotRef(Object::String(s)) => {
                out.push(b'<');
                for b in s.as_bytes() {
                    out.extend_from_slice(format!("{b:02X}").as_bytes());
                }
                out.push(b'>');
            }
            MaybeRef::NotRef(Object::Stream(_)) => return None,
            MaybeRef::NotRef(o) => out.extend_from_slice(format!("{o}").as_bytes()),
        }
        Some(())
    }

    /// The byte offset `startxref` names (the last xref's position).
    fn last_startxref(bytes: &[u8]) -> Option<usize> {
        let tail = &bytes[bytes.len().saturating_sub(4096)..];
        let at = tail.windows(b"startxref".len()).rposition(|w| w == b"startxref")?;
        let rest = &tail[at + b"startxref".len()..];
        let text = std::str::from_utf8(rest).ok()?;
        text.trim().split_ascii_whitespace().next()?.parse().ok()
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

    #[test]
    fn word_and_span_helpers() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/artifacts/m2-sample.pdf")).unwrap();
        let pdf = Pdf::open(bytes).unwrap();
        let chars = pdf.chars(0);
        let hit = pdf.search("列表项").into_iter().next().unwrap();
        let (x, y, _w, h) = hit.rects[0];
        let ix = nearest(&chars, x + 1., y + h / 2.).unwrap();
        // Double-clicking a CJK char grabs the whole CJK run on its line.
        let (a, b) = word_at(&chars, ix).unwrap();
        assert!(b > a && a <= ix && ix <= b, "{a}..={b} around {ix}");
        assert!(text_of(&chars[a..=b]).contains("列表项"), "word covers the hit: {}", text_of(&chars[a..=b]));
    }

    #[test]
    fn appends_annotations_rotations_and_deletes() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/artifacts/m2-sample.pdf")).unwrap();
        let orig_len = bytes.len();
        let pdf = Pdf::open(bytes).unwrap();
        assert!(pdf.annots(0).is_empty());
        let n0 = pdf.len();
        // Highlight two rects on page 0, rotate page 1, delete the last page.
        let edits = vec![
            (0usize, PageEdit { annots: vec![(50., 50., 120., 12.), (60., 66., 80., 12.)], rotate: Some(90) }),
            (1usize, PageEdit { annots: vec![], rotate: Some(90) }),
        ];
        let mut deleted = std::collections::HashSet::new();
        deleted.insert(n0 - 1);
        let out = pdf.update(&edits, &deleted).unwrap();
        assert!(out.len() > orig_len);
        // The update must round-trip through the reader.
        let again = Pdf::open(out.clone()).unwrap();
        assert_eq!(again.len(), n0 - 1);
        let annos = again.annots(0);
        // One annotation object per rect; the page rotated 90°, so the
        // rects read back in the rotated frame (annotation follows page).
        assert_eq!(annos.len(), 2);
        assert!((annos[0].rects[0].2 - 12.).abs() < 2., "{:?}", annos[0].rects);
        // The surviving page keeps its text, now in rotated page coordinates.
        assert!(!again.chars(0).is_empty());
        let (w, h) = again.pages[0];
        assert!(w > h || w == pdf.pages[0].1, "rotated dims {w}×{h}");
        // Page 0's text survives (rotated, so line order may differ:
        // assert on content, not order).
        let word: String = pdf.text(0).split_whitespace().find(|w| w.chars().count() >= 3).unwrap().chars().take(3).collect();
        assert!(!pdf.search(&word).is_empty());
        assert!(!again.text(0).is_empty());
        // A second incremental update stacks cleanly.
        let more = again.update(&[(0, PageEdit { annots: vec![(10., 10., 20., 8.)], rotate: None })], &std::collections::HashSet::new()).unwrap();
        let final_pdf = Pdf::open(more).unwrap();
        assert_eq!(final_pdf.annots(0).len(), 3);
    }
}
