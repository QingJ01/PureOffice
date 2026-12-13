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

mod ocr;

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
    /// Best-effort OCR results for pages that have no text layer, shared by clones.
    ocr: Arc<Vec<OnceLock<Vec<Char>>>>,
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
        let pages: Vec<_> = doc.pages().iter().map(|p| p.render_dimensions()).collect();
        let ocr = Arc::new((0..pages.len()).map(|_| OnceLock::new()).collect());
        Ok(Pdf { bytes, pages, ocr })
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

    /// Serialize edits and page order together; never fall back to stale bytes.
    pub fn edited_bytes(&self, edits: &[(usize, PageEdit)], deleted: &std::collections::HashSet<usize>, order: &[usize]) -> Option<Vec<u8>> {
        let n = self.len();
        if order.len() != n || deleted.iter().any(|&i| i >= n) || edits.iter().any(|(i, _)| *i >= n) { return None; }
        let mut seen = vec![false; n];
        for &i in order { if i >= n || std::mem::replace(&mut seen[i], true) { return None; } }
        let bytes = if edits.is_empty() && deleted.is_empty() { self.bytes().to_vec() } else { self.update(edits, deleted)? };
        let fresh = Self::open(bytes).ok()?;
        if fresh.len() != n - deleted.len() { return None; }
        let rank = |i: usize| (0..i).filter(|p| !deleted.contains(p)).count();
        let remaining: Vec<usize> = order.iter().filter(|i| !deleted.contains(i)).map(|&i| rank(i)).collect();
        let out = fresh.reorder(&remaining)?;
        Self::open(out.clone()).ok()?;
        Some(out)
    }

    /// Page `ix` at `scale` px per point, on white.
    pub fn render(&self, ix: usize, scale: f32) -> Option<Bitmap> {
        self.render_background(ix,scale,false)
    }

    /// Transparent page layer with straight-alpha RGBA, for embedded previews.
    pub fn render_transparent(&self,ix:usize,scale:f32) -> Option<Bitmap> {
        self.render_background(ix,scale,true)
    }

    fn render_background(&self,ix:usize,scale:f32,transparent:bool) -> Option<Bitmap> {
        let doc = Doc::new(self.bytes.clone()).ok()?;
        let page = doc.pages().get(ix)?;
        let (w,h)=page.render_dimensions();
        if !scale.is_finite() || scale<=0. || w*scale>16384. || h*scale>16384. || w*h*scale*scale>64_000_000. {return None;}
        let cache = RenderCache::new();
        let px = hayro::render(page, &cache, &settings(), &RenderSettings::default(), &PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE.with_alpha(if transparent {0.} else {1.}) });
        let (width, height) = (px.width() as u32, px.height() as u32);
        // Opaque backgrounds need no alpha conversion.
        let mut rgba = px.data_as_u8_slice().to_vec();
        if transparent {for p in rgba.as_chunks_mut::<4>().0 {let a=p[3] as u32;if a!=0 {for c in &mut p[..3] {*c=((*c as u32*255+a/2).checked_div(a).unwrap_or(0)).min(255) as u8;}}}}
        Some(Bitmap { width, height, rgba })
    }

    /// The editor paints managed annotations itself; retain other native appearances.
    pub fn render_editor(&self, ix:usize, scale:f32) -> Option<Bitmap> {
        let removed:Vec<_>=self.annots(ix).iter().filter_map(|a|a.source).collect();
        if removed.is_empty() {return self.render(ix,scale);}
        let doc=Doc::new(self.bytes.clone()).ok()?;
        let page=doc.pages().get(ix)?;let id=page.raw().obj_id()?;
        let body=Self::page_dict(page,&[],&removed,None)?;
        let bytes=Self::extend(self.bytes(),&doc,Self::size(&doc),&[(id.obj_number,id.gen_number,body)]);
        Self::open(bytes).ok()?.render(ix,scale)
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
    pub quad: Quad,
}

pub type Quad = [(f32,f32);4];

/// A search hit: the page and the boxes (points, page top-left origin),
/// one per line the match spans.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub page: usize,
    pub rects: Vec<(f32, f32, f32, f32)>,
}

/// Collects glyphs as the interpreter shows them, ignoring all painting.
#[derive(Default)]
struct Collect {
    out: Vec<Char>,
    marked_depth: usize,
    actual_text: Option<(usize,usize,String)>,
    /// Largest image's native pixels per displayed point, for scan OCR scale.
    scan_scale: f32,
    scan_area: f32,
}

/// An image's native pixels per displayed point and displayed area. hayro
/// normalizes image space by the pixel dimensions, so invert that here.
fn scan_geometry(image_w: u32, image_h: u32, x: (f64, f64), y: (f64, f64)) -> (f32, f32) {
    let xw = x.0.hypot(x.1);
    let yh = y.0.hypot(y.1);
    let area = (x.0 * y.1 - x.1 * y.0).abs() * image_w as f64 * image_h as f64;
    let scale = if xw > 0. && yh > 0. { (1. / xw).min(1. / yh) as f32 } else { 0. };
    (scale, area as f32)
}

impl<'a> Device<'a> for Collect {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let o = props.transform * Point::new(0., 0.);
        let x = props.transform * Point::new(1., 0.) - o;
        let y = props.transform * Point::new(0., 1.) - o;
        let (scale, area) = scan_geometry(image.width(), image.height(), (x.x, x.y), (y.x, y.y));
        if scale > 0. && area > self.scan_area {
            self.scan_scale = scale;
            self.scan_area = area;
        }
    }
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
    fn begin_marked_content(&mut self,_tag:&[u8],properties:Option<&Dict<'_>>) {
        self.marked_depth=self.marked_depth.saturating_add(1);
        // ActualText overrides shared-glyph ToUnicode mappings without normalizing source text.
        if self.actual_text.is_none()&&self.marked_depth<=128
            && let Some(text)=properties.and_then(|p|p.get::<hayro::hayro_syntax::object::String>(b"ActualText"))
            && text.as_bytes().len()<=MAX_PDF_STRING {
            self.actual_text=Some((self.marked_depth,self.out.len(),decode_pdf_string(text.as_bytes())));
        }
    }
    fn end_marked_content(&mut self) {
        if self.actual_text.as_ref().is_some_and(|(depth,_,_)|*depth==self.marked_depth)
            && let Some((_,start,text))=self.actual_text.take() {
            let replacement:Vec<_>=text.chars().collect();
            let glyphs=&mut self.out[start..];
            let count=glyphs.iter().map(|g|g.text.chars().count()).sum::<usize>();
            let (mut offset,mut used)=(0,0);
            for glyph in glyphs {
                offset+=glyph.text.chars().count();
                let end=offset.saturating_mul(replacement.len())/count.max(1);
                glyph.text=replacement[used..end].iter().collect();used=end;
            }
            let mut tail=self.out.split_off(start);tail.retain(|g|!g.text.is_empty());self.out.extend(tail);
        }
        self.marked_depth=self.marked_depth.saturating_sub(1);
    }
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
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
            let o=at(t,0.,0.);let up=at(t,0.,em)-o;let right=at(t,em,0.)-o;
            let (size,width)=(up.hypot(),right.hypot());
            if !size.is_finite() || !width.is_finite() || size<=0. || width<=0. {continue;}
            let u=right/width;
            let adv=glyphs.get(i+1).map(|n|at(props.transform*n.transform(),0.,0.)-o)
                .filter(|d|(d.x*u.y-d.y*u.x).abs()<size*0.5 && d.dot(u)>0.).map(|d|d.dot(u))
                .unwrap_or(width*if text.chars().next().is_some_and(|c|c as u32>=0x2E80) {1.} else {0.55});
            let quad=[o+up*0.88,o+up*0.88+u*adv,o-up*0.22,o-up*0.22+u*adv].map(|p|(p.x as f32,p.y as f32));
            if let Some((x,y,w,h))=mapped_rect(Affine::IDENTITY,&quad) {self.out.push(Char {text,x,y,w,h,quad});}
        }
    }
}

impl Pdf {
    /// Every character of page `ix` in drawing order, with its box. Pages
    /// without a text layer are recognized locally on first use and cached.
    pub fn chars(&self, ix: usize) -> Vec<Char> {
        let Ok(doc) = Doc::new(self.bytes.clone()) else { return vec![] };
        let Some(page) = doc.pages().get(ix) else { return vec![] };
        let (w, h) = page.render_dimensions();
        let cache = InterpreterCache::new();
        let mut ctx = Context::new(page.initial_transform(true).to_kurbo(), Rect::new(0., 0., w as f64, h as f64), &cache, page.xref(), settings());
        let mut dev = Collect::default();
        interpret_page(page, &mut ctx, &mut dev);
        if !dev.out.is_empty() {
            return dev.out;
        }
        let Some(cell) = self.ocr.get(ix) else { return vec![] };
        let scan_scale = dev.scan_scale;
        cell.get_or_init(|| {
            let Some(&(w, h)) = self.pages.get(ix) else { return vec![] };
            // Render scans close to their source resolution, without upscaling
            // low-resolution fixtures or exceeding the practical OCR scale.
            let scale = if scan_scale > 0. { scan_scale.clamp(2., 4.) } else { ocr::SCALE };
            self.render(ix, scale).map(|bitmap| ocr::recognize(&bitmap, w, h)).unwrap_or_default()
        }).clone()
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
    line_quads(chars).iter().filter_map(|q|mapped_rect(Affine::IDENTITY,q)).collect()
}

fn line_gap(a:&Char,b:&Char)->Option<f32> {
    let (ux,uy)=(a.quad[3].0-a.quad[2].0,a.quad[3].1-a.quad[2].1);let len=ux.hypot(uy);
    let (vx,vy)=(b.quad[3].0-b.quad[2].0,b.quad[3].1-b.quad[2].1);let other=vx.hypot(vy);
    if len<=0. || other<=0. {return None;}
    let (ux,uy)=(ux/len,uy/len);
    let height=|c:&Char|(c.quad[2].0-c.quad[0].0).hypot(c.quad[2].1-c.quad[0].1);
    let (dx,dy)=(b.quad[2].0-a.quad[2].0,b.quad[2].1-a.quad[2].1);
    ((ux*vx+uy*vy)/other>0.999 && (dx*uy-dy*ux).abs()<height(a).min(height(b))*0.5 && dx*ux+dy*uy>=-1.).then_some(dx*ux+dy*uy-len)
}

fn merge_quad(a:Quad,b:Quad)->Quad {
    let (ox,oy)=a[0];let (ux,uy)=(a[1].0-ox,a[1].1-oy);let (vx,vy)=(a[2].0-ox,a[2].1-oy);
    let det=ux*vy-uy*vx;if det.abs()<f32::EPSILON {return a;}
    let (mut s0,mut s1,mut t0,mut t1)=(0_f32,1_f32,0_f32,1_f32);
    for (x,y) in b {let (x,y)=(x-ox,y-oy);let s=(x*vy-y*vx)/det;let t=(ux*y-uy*x)/det;s0=s0.min(s);s1=s1.max(s);t0=t0.min(t);t1=t1.max(t);}
    [(s0,t0),(s1,t0),(s0,t1),(s1,t1)].map(|(s,t)|(ox+s*ux+t*vx,oy+s*uy+t*vy))
}

/// Native glyph orientation, including page and text-matrix rotation.
pub fn line_quads(chars:&[Char])->Vec<Quad> {
    let mut out=vec![];let mut prev=None;
    for c in chars {
        if let Some(p)=prev && line_gap(p,c).is_some() && let Some(q)=out.last_mut() {*q=merge_quad(*q,c.quad);}
        else {out.push(c.quad);}
        prev=Some(c);
    }out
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
        let (ux,uy)=(c.quad[1].0-c.quad[0].0,c.quad[1].1-c.quad[0].1);let len2=(ux*ux+uy*uy).max(f32::EPSILON);
        dx*dx*(1.+3.*uy*uy/len2)+dy*dy*(1.+3.*ux*ux/len2)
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
    let cls = class(chars.get(ix)?)?;
    // The word's line: same baseline, no gap wider than a point.
    let mut lo = ix;
    while lo > 0 && line_gap(&chars[lo-1],&chars[lo]).is_some_and(|gap|gap<=1.) {
        lo -= 1;
    }
    let mut hi = ix;
    while hi + 1 < chars.len() && line_gap(&chars[hi],&chars[hi+1]).is_some_and(|gap|gap<=1.) {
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
            && line_gap(p,c).is_none()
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

#[derive(Clone, Debug, Default, PartialEq)]
pub enum AnnoKind { #[default] Highlight, Underline, Text(String), Ink(Vec<Vec<(f32, f32)>>) }

/// An annotation in rendered (top-left origin) page points.
#[derive(Clone, Debug, PartialEq)]
pub struct Anno {
    /// One bounding rect per line / ink object.
    pub rects: Vec<(f32, f32, f32, f32)>,
    /// Full native quadrilaterals, in rendered page space and original point order.
    pub quads: Vec<[(f32, f32); 4]>,
    pub kind: AnnoKind,
    pub color: [f32; 3],
    /// Raw index in the page's /Annots array. None means a new annotation.
    pub source: Option<usize>,
}

impl Default for Anno {
    fn default() -> Self { Self { rects: vec![], quads: vec![], kind: AnnoKind::Highlight, color: [1., 0.9, 0.2], source: None } }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark { pub title: String, pub page: Option<usize>, pub children: Vec<Bookmark> }

const MAX_ANNOTS: usize = 4096;
const MAX_INK_STROKES: usize = 256;
const MAX_INK_POINTS: usize = 4096;
const MAX_TOTAL_INK_POINTS: usize = 65536;
const MAX_PDF_STRING: usize = 65536;

fn mapped_rect(t: Affine, points: &[(f32, f32)]) -> Option<(f32, f32, f32, f32)> {
    if points.is_empty() { return None; }
    let mut r = Rect::new(f64::MAX, f64::MAX, -f64::MAX, -f64::MAX);
    for &(x, y) in points {
        if !x.is_finite() || !y.is_finite() { return None; }
        let p = t * Point::new(x as f64, y as f64);
        if !p.x.is_finite() || !p.y.is_finite() { return None; }
        r = r.union_pt(p);
    }
    let bounds=(r.x0 as f32,r.y0 as f32,(r.x1-r.x0) as f32,(r.y1-r.y0) as f32);
    (r.x1 > r.x0 && r.y1 > r.y0 && [bounds.0,bounds.1,bounds.2,bounds.3].iter().all(|v|v.is_finite())).then_some(bounds)
}

fn decode_pdf_string(bytes: &[u8]) -> String {
    let bytes = &bytes[..bytes.len().min(MAX_PDF_STRING)];
    if let Some(u) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return char::decode_utf16(u.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)))
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
    }
    if let Some(u) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) { return String::from_utf8_lossy(u).into_owned(); }
    bytes.iter().map(|b| match *b {
        0x18=>'˘',0x19=>'ˇ',0x1A=>'ˆ',0x1B=>'˙',0x1C=>'˝',0x1D=>'˛',0x1E=>'˚',0x1F=>'˜',
        0x80=>'•',0x81=>'†',0x82=>'‡',0x83=>'…',0x84=>'—',0x85=>'–',0x86=>'ƒ',0x87=>'⁄',
        0x88=>'‹',0x89=>'›',0x8A=>'−',0x8B=>'‰',0x8C=>'„',0x8D=>'“',0x8E=>'”',0x8F=>'‘',
        0x90=>'’',0x91=>'‚',0x92=>'™',0x93=>'ﬁ',0x94=>'ﬂ',0x95=>'Ł',0x96=>'Œ',0x97=>'Š',
        0x98=>'Ÿ',0x99=>'Ž',0x9A=>'ı',0x9B=>'ł',0x9C=>'œ',0x9D=>'š',0x9E=>'ž',0xA0=>'€',
        0x7F|0x9F|0xAD=>char::REPLACEMENT_CHARACTER,
        b=>char::from_u32(b as u32).unwrap_or(char::REPLACEMENT_CHARACTER),
    }).collect()
}

/// The edits [`Pdf::update`] appends to a file, one entry per touched page.
/// `quads` are rendered-space rects (see [`Anno`]), `rotate` is the new
/// absolute /Rotate in degrees.
#[derive(Clone, Debug, Default)]
pub struct PageEdit {
    /// Highlight rects to add, in rendered page points (top-left origin).
    pub annots: Vec<(f32, f32, f32, f32)>,
    /// Typed annotations with `source: None` are appended; existing source
    /// entries remain byte-for-byte unchanged unless explicitly removed.
    pub annotations: Vec<Anno>,
    /// Raw /Annots array indices to remove.
    pub removed_annots: Vec<usize>,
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

    /// Supported editable annotations of page `ix`, in rendered page points.
    pub fn annots(&self, ix: usize) -> Vec<Anno> {
        let Ok(doc) = Doc::new(self.bytes.clone()) else { return vec![] };
        let Some(page) = doc.pages().get(ix) else { return vec![] };
        let t = page.initial_transform(true).to_kurbo();
        let mut out = vec![];
        let Some(arr) = page.raw().get::<Array>(keys::ANNOTS) else { return out };
        if arr.raw_iter().take(MAX_ANNOTS+1).count()>MAX_ANNOTS {return out;}
        'annotations: for (source, item) in arr.raw_iter().enumerate() {
            let entry = match item {
                MaybeRef::Ref(r) => doc.xref().get::<Dict>(ObjectIdentifier::from(r)),
                MaybeRef::NotRef(Object::Dict(d)) => Some(d),
                _ => None,
            };
            let Some(entry) = entry else { continue };
            let flags=entry.get::<f32>(b"F").filter(|v|v.is_finite()).unwrap_or(0.) as u32;
            if flags&(2|32)!=0 {continue;}
            let Some(subtype) = entry.get::<Name>(keys::SUBTYPE) else { continue };
            let kind = match subtype.as_ref() {
                b"Highlight" => AnnoKind::Highlight,
                b"Underline" => AnnoKind::Underline,
                b"Text" => {
                    let contents=entry.get::<hayro::hayro_syntax::object::String>(b"Contents");
                    if contents.as_ref().is_some_and(|s|s.as_bytes().len()>MAX_PDF_STRING) {continue 'annotations;}
                    AnnoKind::Text(contents.map(|s|decode_pdf_string(s.as_bytes())).unwrap_or_default())
                }
                b"Ink" => {
                    let Some(list) = entry.get::<Array>(b"InkList") else { continue };
                    if list.raw_iter().take(MAX_INK_STROKES+1).count()>MAX_INK_STROKES {continue;}
                    let mut strokes = vec![];
                    let mut total=0usize;
                    for stroke in list.raw_iter() {
                        let arr = match stroke { MaybeRef::NotRef(Object::Array(a)) => Some(a), MaybeRef::Ref(r) => doc.xref().get::<Array>(ObjectIdentifier::from(r)), _ => None };
                        let Some(arr) = arr else {continue 'annotations};
                        let raw_len=arr.raw_iter().take(MAX_INK_POINTS*2+1).count();
                        if raw_len>MAX_INK_POINTS*2 {continue 'annotations;}
                        let nums: Vec<f32> = arr.iter().take(MAX_INK_POINTS * 2).collect();
                        if nums.len()!=raw_len || !nums.len().is_multiple_of(2) || nums.len()<4 || nums.iter().any(|n|!n.is_finite()) {continue 'annotations;}
                        total+=nums.len()/2;if total>MAX_TOTAL_INK_POINTS {continue 'annotations;}
                        let stroke:Vec<_>=nums.as_chunks::<2>().0.iter().map(|p| { let q=t*Point::new(p[0] as f64,p[1] as f64); (q.x as f32,q.y as f32) }).collect();
                        if stroke.iter().any(|(x,y)|!x.is_finite()||!y.is_finite()){continue 'annotations;}
                        strokes.push(stroke);
                    }
                    if strokes.is_empty() { continue; }
                    AnnoKind::Ink(strokes)
                }
                _ => continue,
            };
            let color = entry.get::<Array>(keys::C).map(|a| {let v:Vec<f32>=a.iter().take(3).collect(); if v.len()==3 && v.iter().all(|x|x.is_finite()) {[v[0].clamp(0.,1.),v[1].clamp(0.,1.),v[2].clamp(0.,1.)]} else { [1.,0.9,0.2] }}).unwrap_or([1.,0.9,0.2]);
            let mut rects = vec![];
            let mut quads = vec![];
            if let AnnoKind::Ink(strokes) = &kind {
                for stroke in strokes {
                    let (mut x0,mut y0,mut x1,mut y1)=(f32::MAX,f32::MAX,f32::MIN,f32::MIN);
                    for &(x,y) in stroke {x0=x0.min(x);y0=y0.min(y);x1=x1.max(x);y1=y1.max(y);}
                    if stroke.windows(2).any(|p|(p[1].0-p[0].0).hypot(p[1].1-p[0].1)>0.) { rects.push((x0-1.,y0-1.,(x1-x0).max(0.)+2.,(y1-y0).max(0.)+2.)); }
                }
            } else if matches!(&kind,AnnoKind::Highlight|AnnoKind::Underline)
                && let Some(q) = entry.get::<Array>(keys::QUADPOINTS) {
                    let raw_len=q.raw_iter().take(MAX_ANNOTS*8+1).count();
                    if raw_len>MAX_ANNOTS*8 {continue 'annotations;}
                    let pts: Vec<f32> = q.iter().take(MAX_ANNOTS * 8).collect();
                    if pts.len()!=raw_len || !pts.len().is_multiple_of(8) {continue 'annotations;}
                    for quad in pts.as_chunks::<8>().0 {
                        let native=[(quad[0],quad[1]),(quad[2],quad[3]),(quad[4],quad[5]),(quad[6],quad[7])];
                        let Some(r)=mapped_rect(t,&native) else {continue 'annotations};
                        let mapped=native.map(|(x,y)| {let p=t*Point::new(x as f64,y as f64);(p.x as f32,p.y as f32)});
                        if mapped.iter().any(|(x,y)|!x.is_finite()||!y.is_finite()){continue 'annotations;}
                        rects.push(r); quads.push(mapped);
                    }
            }
            if rects.is_empty() && let Some(b)=entry.get::<PdfRect>(keys::RECT) && [b.x0,b.y0,b.x1,b.y1].iter().all(|v|v.is_finite())
                && let Some(r)=mapped_rect(t,&[(b.x0 as f32,b.y0 as f32),(b.x1 as f32,b.y0 as f32),(b.x0 as f32,b.y1 as f32),(b.x1 as f32,b.y1 as f32)]) { rects.push(r); }
            if !rects.is_empty() { out.push(Anno { rects, quads, kind, color, source: Some(source) }); }
        }
        out
    }

    /// Read the document outline for local navigation only.
    pub fn bookmarks(&self) -> Vec<Bookmark> {
        let Ok(doc)=Doc::new(self.bytes.clone()) else{return vec![]};
        let Some(catalog)=doc.xref().get::<Dict>(doc.xref().root_id()) else{return vec![]};
        let Some(outlines)=catalog.get::<Dict>(b"Outlines") else{return vec![]};
        let Some(first)=outlines.get_ref(b"First") else{return vec![]};
        let pages:std::collections::HashMap<_,_>=doc.pages().iter().enumerate().filter_map(|(i,p)|p.raw().obj_id().map(|id|(id,i))).collect();
        let mut seen=std::collections::HashSet::new();
        let mut count=0;
        outline_siblings(&doc,first,0,&mut seen,&mut count,&catalog,&pages)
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

    fn pdf_text(s:&str) -> Vec<u8> {
        let mut out=b"<FEFF".to_vec();
        for u in s.encode_utf16() { out.extend_from_slice(format!("{u:04X}").as_bytes()); }
        out.push(b'>'); out
    }

    fn pdf_num(v:f64) -> Option<String> {
        if !v.is_finite() { return None; }
        Some(format!("{:.4}", if v.abs()<0.00005 {0.} else {v}))
    }

    fn new_annotation(page:&Page<'_>, page_ref:ObjectIdentifier, anno:&Anno, ap:u32) -> Option<(Vec<u8>,Vec<u8>)> {
        if anno.rects.is_empty() || anno.rects.len()>MAX_ANNOTS || anno.color.iter().any(|v|!v.is_finite() || !(0. ..=1.).contains(v)) { return None; }
        if anno.rects.iter().any(|&(x,y,w,h)|![x,y,w,h].iter().all(|v|v.is_finite()) || w<=0. || h<=0.) {return None;}
        if (!anno.quads.is_empty() && anno.quads.len()!=anno.rects.len()) || anno.quads.iter().flatten().any(|(x,y)|!x.is_finite()||!y.is_finite()) {return None;}
        if matches!(&anno.kind,AnnoKind::Text(_)) && anno.rects.len()!=1 {return None;}
        if let AnnoKind::Text(text)=&anno.kind && text.encode_utf16().count()*2>MAX_PDF_STRING {return None;}
        let tr=page.initial_transform(true).to_kurbo(); let inv=tr.inverse();
        let mut quads=vec![];
        if matches!(&anno.kind,AnnoKind::Highlight|AnnoKind::Underline) {
            if !anno.quads.is_empty() && anno.quads.len()!=anno.rects.len() {return None;}
            for (i,&(x,y,w,h)) in anno.rects.iter().enumerate() {
                if ![x,y,w,h].iter().all(|v|v.is_finite()) || w<=0. || h<=0. {return None;}
                let q=if anno.quads.is_empty() {[(x,y),(x+w,y),(x,y+h),(x+w,y+h)]} else {anno.quads[i]};
                if q.iter().any(|(x,y)|!x.is_finite()||!y.is_finite()) {return None;}
                quads.push(q.map(|(x,y)| {let p=inv*Point::new(x as f64,y as f64);(p.x,p.y)}));
            }
        }
        let mut ink=vec![];
        if let AnnoKind::Ink(strokes)=&anno.kind {
            if strokes.is_empty() || strokes.len()>MAX_INK_STROKES {return None;}
            let mut total=0;
            for s in strokes { if s.len()<2 || s.len()>MAX_INK_POINTS || s.iter().any(|(x,y)|!x.is_finite()||!y.is_finite()) {return None;} total+=s.len();if total>MAX_TOTAL_INK_POINTS{return None;}ink.push(s.iter().map(|&(x,y)|{let p=inv*Point::new(x as f64,y as f64);(p.x,p.y)}).collect::<Vec<_>>()); }
        }
        let mut points:Vec<(f64,f64)>=quads.iter().flatten().copied().collect();
        if matches!(&anno.kind,AnnoKind::Ink(_)) { points.extend(ink.iter().flatten().copied()); }
        if points.is_empty() {
            for &(x,y,w,h) in &anno.rects { if ![x,y,w,h].iter().all(|v|v.is_finite()) || w<=0. || h<=0. {return None;}
                for p in [(x,y),(x+w,y),(x,y+h),(x+w,y+h)] {let p=inv*Point::new(p.0 as f64,p.1 as f64);points.push((p.x,p.y));}
            }
        }
        if points.iter().any(|(x,y)|!x.is_finite()||!y.is_finite()) {return None;}
        let (mut x0,mut y0,mut x1,mut y1)=(f64::MAX,f64::MAX,-f64::MAX,-f64::MAX);
        for &(x,y) in &points {x0=x0.min(x);y0=y0.min(y);x1=x1.max(x);y1=y1.max(y);}
        if matches!(&anno.kind,AnnoKind::Ink(_)) {
            if !ink.iter().any(|s|s.windows(2).any(|p|(p[1].0-p[0].0).hypot(p[1].1-p[0].1)>0.)) {return None;}
            x0-=1.;y0-=1.;x1+=1.;y1+=1.;
        }
        if matches!(&anno.kind,AnnoKind::Underline) {x0-=0.5;y0-=0.5;x1+=0.5;y1+=0.5;}
        if x1<=x0||y1<=y0 {return None;}
        let local=|p:(f64,f64)| (p.0-x0,p.1-y0);
        let mut content=String::from("q ");
        match &anno.kind {
            AnnoKind::Highlight=>{
                content.push_str(&format!("/GS1 gs {} {} {} rg ",anno.color[0],anno.color[1],anno.color[2]));
                for q in &quads {let p=[q[0],q[1],q[3],q[2]].map(local);content.push_str(&format!("{} {} m {} {} l {} {} l {} {} l h f ",p[0].0,p[0].1,p[1].0,p[1].1,p[2].0,p[2].1,p[3].0,p[3].1));}
            }
            AnnoKind::Underline=>{
                content.push_str(&format!("{} {} {} RG 1 w ",anno.color[0],anno.color[1],anno.color[2]));
                for q in &quads {let a=local(q[2]);let b=local(q[3]);content.push_str(&format!("{} {} m {} {} l S ",a.0,a.1,b.0,b.1));}
            }
            AnnoKind::Ink(_)=>{
                content.push_str(&format!("{} {} {} RG 2 w 1 J 1 j ",anno.color[0],anno.color[1],anno.color[2]));
                for s in &ink {if let Some((&first,rest))=s.split_first(){let p=local(first);content.push_str(&format!("{} {} m ",p.0,p.1));for &p in rest {let p=local(p);content.push_str(&format!("{} {} l ",p.0,p.1));}content.push_str("S ");}}
            }
            AnnoKind::Text(_)=>{
                let (w,h)=(x1-x0,y1-y0);let i=if w.min(h)>2. {1.} else {0.};let fold=if w.min(h)>8. {4.} else {0.};
                content.push_str(&format!("{} {} {} rg 0 0 {} {} re f {} {} {} {} re S {} {} m {} {} l S ",anno.color[0],anno.color[1],anno.color[2],w,h,i,i,w-2.*i,h-2.*i,w-fold,h,w,h-fold));
            }
        }
        content.push('Q');
        let alpha=if matches!(&anno.kind,AnnoKind::Highlight){0.45}else{1.};
        let resources=if alpha<1. {format!("/Resources << /ExtGState << /GS1 << /Type /ExtGState /ca {alpha} /CA {alpha} >> >> >> ")}else{String::new()};
        let ap_body=format!("<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 {} {}] {resources}/Length {} >>\nstream\n{}\nendstream",
            Self::pdf_num(x1-x0)?,Self::pdf_num(y1-y0)?,content.len(),content);
        let color=format!("[{} {} {}]",anno.color[0],anno.color[1],anno.color[2]);
        let subtype=match &anno.kind {AnnoKind::Highlight=>"Highlight",AnnoKind::Underline=>"Underline",AnnoKind::Text(_)=>"Text",AnnoKind::Ink(_)=>"Ink"};
        let mut body=format!("<< /Type /Annot /Subtype /{subtype} /P {} {} R /Rect [{} {} {} {}] /C {color} /CA {alpha} /AP << /N {ap} 0 R >>",
            page_ref.obj_number,page_ref.gen_number,Self::pdf_num(x0)?,Self::pdf_num(y0)?,Self::pdf_num(x1)?,Self::pdf_num(y1)?);
        match &anno.kind {
            AnnoKind::Highlight|AnnoKind::Underline=>{
                body.push_str(" /QuadPoints [");
                for q in &quads {for (x,y) in q {body.push_str(&format!("{} {} ",Self::pdf_num(*x)?,Self::pdf_num(*y)?));}}
                body.push(']');
            }
            AnnoKind::Ink(_)=>{
                body.push_str(" /BS << /W 2 >>");
                body.push_str(" /InkList [");
                for s in &ink {body.push('[');for &(x,y) in s {body.push_str(&format!("{} {} ",Self::pdf_num(x)?,Self::pdf_num(y)?));}body.push_str("] ");}
                body.push(']');
            }
            AnnoKind::Text(text)=>{body.push_str(" /Contents ");body.push_str(std::str::from_utf8(&Self::pdf_text(text)).ok()?);}
        }
        body.push_str(" /F 4 >>");
        Some((body.into_bytes(),ap_body.into_bytes()))
    }

    /// `bytes` plus one incremental update: new highlight annotations and
    /// page /Rotate from `edits`, and `deleted` pages removed from their
    /// parents' /Kids. Returns None when a page dict is inline (not an
    /// indirect object) or a value cannot be re-serialized — the caller
    /// keeps the file unchanged then.
    pub fn update(&self, edits: &[(usize, PageEdit)], deleted: &std::collections::HashSet<usize>) -> Option<Vec<u8>> {
        let doc = Doc::new(self.bytes.clone()).ok()?;
        let mut edit_pages=std::collections::HashSet::new();
        if deleted.iter().any(|&i|i>=doc.pages().len()) || edits.iter().any(|(i,_)|*i>=doc.pages().len() || !edit_pages.insert(*i)) {return None;}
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
        // Validate every requested raw index and geometry before writing anything.
        for (ix,e) in edits {
            let page=doc.pages().get(*ix)?;
            let arr=page.raw().get::<Array>(keys::ANNOTS);
            let n=arr.as_ref().map(|a|a.raw_iter().take(MAX_ANNOTS+1).count()).unwrap_or(0);
            let mut removed=e.removed_annots.clone();removed.sort_unstable();removed.dedup();
            if n>MAX_ANNOTS || removed.len()!=e.removed_annots.len() || e.removed_annots.iter().any(|i|*i>=n) || e.annotations.iter().any(|a|a.source.is_some_and(|i|i>=n)) || e.rotate.is_some_and(|r|![0,90,180,270].contains(&r)) {return None;}
            if e.removed_annots.len()>MAX_ANNOTS {return None;}
        }
        // 1. New annotation objects, rendered points → default user space.
        let mut new_annots: std::collections::HashMap<usize, Vec<u32>> = std::collections::HashMap::new();
        for (ix, edit) in edits {
            let page = doc.pages().get(*ix)?;
            let mut requested=edit.annotations.iter().filter(|a|a.source.is_none()).cloned().collect::<Vec<_>>();
            requested.extend(edit.annots.iter().map(|&(x,y,w,h)|Anno{rects:vec![(x,y,w,h)],..Anno::default()}));
            for anno in requested {
                let id=alloc(); let ap=alloc();
                let (body,appearance)=Self::new_annotation(page,page_id[*ix],&anno,ap)?;
                new_annots.entry(*ix).or_default().push(id);
                bodies.push((id,0,body)); bodies.push((ap,0,appearance));
            }
        }
        // 2. Rewritten page dicts: /Annots and /Rotate.
        for (ix, edit) in edits.iter().filter(|(_, e)| !e.annots.is_empty() || e.annotations.iter().any(|a|a.source.is_none()) || !e.removed_annots.is_empty() || e.rotate.is_some()) {
            let page = doc.pages().get(*ix)?;
            let add: Vec<u32> = new_annots.get(ix).cloned().unwrap_or_default();
            let dict = Self::page_dict(page, &add, &edit.removed_annots, edit.rotate)?;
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
    fn page_dict(page: &Page<'_>, add: &[u32], removed: &[usize], rotate: Option<i32>) -> Option<Vec<u8>> {
        let d = page.raw();
        let mut out: Vec<u8> = b"<< ".to_vec();
        for (key, value) in d.entries() {
            out.extend_from_slice(b"/");
            out.extend_from_slice(key.as_ref());
            out.push(b' ');
            if key.as_ref() == keys::ANNOTS {
                let arr=d.get::<Array>(keys::ANNOTS)?;
                if arr.raw_iter().take(MAX_ANNOTS+1).count()>MAX_ANNOTS {return None;}
                let mut annots: Vec<u8> = b"[".to_vec();
                for (index,item) in arr.raw_iter().enumerate() {
                    if removed.contains(&index) {continue;}
                    Self::maybe_ref(&mut annots,&item)?;
                    annots.push(b' ');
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

fn resolve_pdf_object<'a>(doc:&'a Doc,value:MaybeRef<Object<'a>>) -> Option<Object<'a>> {
    match value {MaybeRef::Ref(r)=>doc.xref().get::<Object>(ObjectIdentifier::from(r)),MaybeRef::NotRef(o)=>Some(o)}
}

fn find_named_destination<'a>(doc:&'a Doc,catalog:&Dict<'a>,name:&str) -> Option<Object<'a>> {
    if let Some(dests)=catalog.get::<Dict>(b"Dests") && let Some(v)=dests.get::<Object>(name.as_bytes()) {return Some(v);}
    fn scan<'a>(doc:&'a Doc,node:Dict<'a>,name:&str,seen:&mut std::collections::HashSet<ObjectIdentifier>,depth:usize,count:&mut usize)->Option<Object<'a>>{
        if depth>=64||*count>=4096{return None;} *count+=1;
        if let Some(id)=node.obj_id()&&!seen.insert(id){return None;}
        if let Some(names)=node.get::<Array>(b"Names"){
            let mut it=names.raw_iter().take(8192);
            loop {let Some(k)=it.next() else{break};let Some(v)=it.next() else{break};
                let key=match resolve_pdf_object(doc,k)? {Object::String(s)=>decode_pdf_string(s.as_bytes()),Object::Name(n)=>String::from_utf8_lossy(n.as_ref()).into_owned(),_=>continue};
                if key==name{return resolve_pdf_object(doc,v);}
            }
        }
        if let Some(kids)=node.get::<Array>(b"Kids"){
            for kid in kids.raw_iter().take(4096){if let Some(Object::Dict(d))=resolve_pdf_object(doc,kid)&&let Some(v)=scan(doc,d,name,seen,depth+1,count){return Some(v);}}
        }
        None
    }
    let names=catalog.get::<Dict>(b"Names")?;
    let tree=names.get::<Dict>(b"Dests")?;
    let mut count=0;
    scan(doc,tree,name,&mut std::collections::HashSet::new(),0,&mut count)
}

fn destination_page<'a>(doc:&'a Doc,dest:Object<'a>,catalog:&Dict<'a>,pages:&std::collections::HashMap<ObjectIdentifier,usize>)->Option<usize>{
    destination_page_inner(doc,dest,catalog,pages,0,&mut std::collections::HashSet::new(),&mut std::collections::HashSet::new())
}

fn destination_page_inner<'a>(doc:&'a Doc,dest:Object<'a>,catalog:&Dict<'a>,pages:&std::collections::HashMap<ObjectIdentifier,usize>,depth:usize,names:&mut std::collections::HashSet<String>,objects:&mut std::collections::HashSet<ObjectIdentifier>)->Option<usize>{
    if depth>=64 {return None;}
    match dest {
        Object::Array(a)=>match a.raw_iter().next()? {MaybeRef::Ref(r)=>pages.get(&ObjectIdentifier::from(r)).copied(),MaybeRef::NotRef(Object::Dict(d))=>d.obj_id().and_then(|id|pages.get(&id).copied()),_=>None},
        Object::Name(n)=>{
            let name=String::from_utf8_lossy(n.as_ref()).into_owned();
            if !names.insert(name.clone()){return None;}
            find_named_destination(doc,catalog,&name).and_then(|d|destination_page_inner(doc,d,catalog,pages,depth+1,names,objects))
        }
        Object::String(s)=>{
            let name=decode_pdf_string(s.as_bytes());
            if !names.insert(name.clone()){return None;}
            find_named_destination(doc,catalog,&name).and_then(|d|destination_page_inner(doc,d,catalog,pages,depth+1,names,objects))
        }
        Object::Dict(d)=>{
            if let Some(id)=d.obj_id() && !objects.insert(id){return None;}
            if let Some(a)=d.get::<Dict>(b"A") && a.get::<Name>(b"S").is_some_and(|s|s.as_ref()==b"GoTo") {
                return a.get::<Object>(b"D").and_then(|o|destination_page_inner(doc,o,catalog,pages,depth+1,names,objects));
            }
            d.get::<Object>(b"D").and_then(|o|destination_page_inner(doc,o,catalog,pages,depth+1,names,objects))
        }
        _=>None
    }
}

fn outline_siblings<'a>(doc:&'a Doc,first:hayro::hayro_syntax::object::ObjRef,depth:usize,seen:&mut std::collections::HashSet<ObjectIdentifier>,count:&mut usize,catalog:&Dict<'a>,pages:&std::collections::HashMap<ObjectIdentifier,usize>)->Vec<Bookmark>{
    let mut out=vec![]; let mut next=Some(first);
    while let Some(r)=next {
        if depth>=64||*count>=4096{break;}
        let id=ObjectIdentifier::from(r);if !seen.insert(id){break;}*count+=1;
        let Some(d)=doc.xref().get::<Dict>(id) else{break;};
        let title=d.get::<hayro::hayro_syntax::object::String>(b"Title").map(|s|decode_pdf_string(s.as_bytes())).unwrap_or_default();
        let page=d.get::<Object>(b"Dest").and_then(|o|destination_page(doc,o,catalog,pages))
            .or_else(||d.get::<Dict>(b"A").filter(|a|a.get::<Name>(b"S").is_some_and(|s|s.as_ref()==b"GoTo")).and_then(|a|a.get::<Object>(b"D")).and_then(|o|destination_page(doc,o,catalog,pages)));
        let children=d.get_ref(b"First").map(|f|outline_siblings(doc,f,depth+1,seen,count,catalog,pages)).unwrap_or_default();
        out.push(Bookmark{title,page,children});
        next=d.get_ref(b"Next");
    }
    out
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
    fn scan_geometry_uses_source_pixels_per_displayed_point() {
        // A 900×300 image painted over 450×150 points is 2 source pixels per point.
        let (scale, area) = scan_geometry(900, 300, (0.5, 0.), (0., 0.5));
        assert_eq!(scale, 2.);
        assert_eq!(area, 450. * 150.);
    }

    #[test]
    fn marked_actual_text_preserves_unicode_nested_spans_and_search_geometry() {
        let fixture=|body:&str| {
            let content=format!("BT /F1 14 Tf 10 100 Td {body} ET");
            Pdf::open(pdf_objects(&[
                "<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 150] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
                &format!("<< /Length {} >>\nstream\n{content}\nendstream",content.len()),
            ])).unwrap()
        };
        let plain=fixture("/Span BMC (W) Tj EMC (X) Tj");let before=plain.chars(0);
        let pdf=fixture("/Span << /ActualText <FEFF6587> >> BDC (W) Tj EMC (X) Tj");
        assert_eq!(pdf.text(0),"文X");assert_eq!(pdf.chars(0)[0].quad,before[0].quad);
        assert_eq!(pdf.search("文").len(),1);assert!(pdf.search("W").is_empty());
        for (body,expected) in [
            ("/Span << /ActualText <FEFF2F42> >> BDC (W) Tj EMC","⽂"),
            ("/Span << /ActualText (AB) >> BDC /Span << /ActualText (Z) >> BDC (W) Tj EMC /Artifact BMC (X) Tj EMC EMC","AB"),
            ("/Span << /ActualText (ffi) >> BDC (W) Tj EMC","ffi"),
            ("/Span << /ActualText () >> BDC (W) Tj EMC (X) Tj","X"),
            ("/Span << /ActualText /Invalid >> BDC (WX) Tj EMC","WX"),
            ("/Span BMC (WX) Tj EMC","WX"),
            ("EMC (WX) Tj","WX"),
        ] {assert_eq!(fixture(body).text(0),expected,"{body}");}
        let oversized=format!("/Span << /ActualText ({}) >> BDC (W) Tj EMC","A".repeat(MAX_PDF_STRING+1));
        assert_eq!(fixture(&oversized).text(0),"W");
    }

    #[test]
    fn text_geometry_and_markup_follow_page_and_text_rotation() {
        let source=Pdf::open(std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"),"/../../docs/artifacts/m2-sample.pdf")).unwrap()).unwrap();
        let chars=source.chars(0);let text=source.text(0);let hits=source.search("PDF").len();assert!(hits>0);
        let n=1+chars.windows(2).take_while(|c|line_gap(&c[0],&c[1]).is_some()).count();
        let base=line_quads(&chars[..n]);assert_eq!(base.len(),1);let (w,h)=source.pages[0];
        for deg in [90,180,270] {
            let pdf=Pdf::open(source.update(&[(0,PageEdit {rotate:Some(deg),..Default::default()})],&Default::default()).unwrap()).unwrap();
            let cs=pdf.chars(0);assert_eq!(pdf.text(0),text);assert_eq!(pdf.search("PDF").len(),hits);
            let qs=line_quads(&cs[..n]);assert_eq!(qs.len(),1);
            let expected=base[0].map(|(x,y)|match deg {90=>(h-y,x),180=>(w-x,h-y),_=>(y,w-x)});
            for (got,want) in qs[0].iter().zip(expected) {assert!((got.0-want.0).abs()<0.05&&(got.1-want.1).abs()<0.05,"rotation {deg}: {got:?} vs {want:?}");}
            let annotation=Anno {rects:line_rects(&cs[..n]),quads:qs.clone(),kind:AnnoKind::Underline,..Default::default()};
            let reopened=Pdf::open(pdf.update(&[(0,PageEdit {annotations:vec![annotation],..Default::default()})],&Default::default()).unwrap()).unwrap();
            for (got,want) in reopened.annots(0)[0].quads[0].iter().zip(qs[0]) {assert!((got.0-want.0).abs()<0.05&&(got.1-want.1).abs()<0.05);}
        }
        let stream="BT /F1 12 Tf 0 1 -1 0 70 20 Tm (Rotated text) Tj ET";
        let body=format!("<< /Length {} >>\nstream\n{stream}\nendstream",stream.len());
        let pdf=Pdf::open(pdf_objects(&["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 120 180] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>","<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",&body])).unwrap();
        let cs=pdf.chars(0);assert_eq!(pdf.text(0),"Rotated text");let qs=line_quads(&cs);assert_eq!(qs.len(),1);
        assert!((qs[0][2].0-qs[0][3].0).abs()<0.05);assert!((qs[0][2].1-qs[0][3].1).abs()>40.);
        let (a,b)=word_at(&cs,0).unwrap();assert_eq!(text_of(&cs[a..=b]),"Rotated");
    }

    fn pdf_objects(objects:&[&str])->Vec<u8>{
        let mut out=b"%PDF-1.7\n".to_vec();let mut offsets=vec![0usize];
        for (i,obj) in objects.iter().enumerate(){offsets.push(out.len());out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n",i+1,obj).as_bytes());}
        let xref=out.len();out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n",objects.len()+1).as_bytes());
        for o in offsets.iter().skip(1){out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());}
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",objects.len()+1).as_bytes());out
    }

    fn annotation_fixture()->Vec<u8>{
        let foreign="1 0 0 rg 0 0 20 20 re f";
        let foreign_ap=format!("<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 20 20] /Resources << >> /Length {} >>\nstream\n{}\nendstream",foreign.len(),foreign);
        pdf_objects(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] /CropBox [10 20 210 120] /Rotate 90 /Resources << >> /Annots 5 0 R >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] /Resources << >> >>",
            "[6 0 R << /Type /Annot /Subtype /Widget /Rect [1 2 3 4] /Opaque (retain) >> << /Type /Annot /Subtype /Text /Rect [60 60 80 80] /F 2 /Contents (hidden) /AP << /N 7 0 R >> >>]",
            "<< /Type /Annot /Subtype /Square /Rect [30 30 70 70] /AP << /N 7 0 R >> >>",
            &foreign_ap,
        ])
    }

    #[test]
    fn typed_annotations_preserve_unicode_ink_quads_and_indirect_annots(){
        let bytes=annotation_fixture();let pdf=Pdf::open(bytes).unwrap();
        let quad=[(20.,30.),(55.,32.),(21.,42.),(54.,44.)];
        let edit=PageEdit{annotations:vec![
            Anno{rects:vec![(20.,30.,35.,12.)],quads:vec![quad],kind:AnnoKind::Underline,color:[0.2,0.3,0.8],source:None},
            Anno{rects:vec![(60.,30.,27.,21.)],kind:AnnoKind::Text("注释🙂".into()),color:[0.3,0.4,0.5],..Anno::default()},
            Anno{rects:vec![(15.,30.,85.,55.)],kind:AnnoKind::Ink(vec![vec![(80.,30.),(91.,36.),(100.,45.)],vec![(15.,50.),(40.,50.)],vec![(30.,60.),(30.,85.)]]),color:[0.8,0.1,0.2],..Anno::default()},
            Anno{rects:vec![(20.,60.,30.,10.)],..Anno::default()},
        ],..PageEdit::default()};
        let out=pdf.update(&[(0,edit)],&Default::default()).unwrap();
        let mut reopened=Pdf::open(out).unwrap();let annots=reopened.annots(0);
        assert_eq!(annots.len(),4);
        assert_eq!(annots[0].kind,AnnoKind::Underline);
        assert_eq!(annots[0].quads.len(),1);
        for (got,want) in annots[0].quads[0].iter().zip(quad){assert!((got.0-want.0).abs()<0.02&&(got.1-want.1).abs()<0.02,"{got:?} vs {want:?}");}
        assert_eq!(annots[1].kind,AnnoKind::Text("注释🙂".into()));
        assert!(matches!(&annots[2].kind,AnnoKind::Ink(strokes) if strokes.len()==3 && strokes[0].len()==3));
        assert!(reopened.bytes().windows(b"/BBox [0 0 21.0000 27.0000]".len()).any(|w|w==b"/BBox [0 0 21.0000 27.0000]"));
        assert!(reopened.bytes().windows(b"0.3 0.4 0.5 rg 0 0 21 27 re f 1 1 19 25 re S".len()).any(|w|w==b"0.3 0.4 0.5 rg 0 0 21 27 re f 1 1 19 25 re S"));
        assert!(reopened.bytes().windows(b"/BS << /W 2 >>".len()).any(|w|w==b"/BS << /W 2 >>"));
        assert!(reopened.bytes().windows(b"/F 4".len()).any(|w|w==b"/F 4"));
        assert!(!reopened.bytes().windows(b"/M (D:20010101000000Z)".len()).any(|w|w==b"/M (D:20010101000000Z)"));
        let zero=Anno{rects:vec![(5.,5.,1.,1.)],kind:AnnoKind::Ink(vec![vec![(5.,5.),(5.,5.)]]),..Default::default()};
        assert!(reopened.update(&[(0,PageEdit{annotations:vec![zero],..Default::default()})],&Default::default()).is_none());
        for (rect,points) in [((10.,20.,20.,2.),vec![(10.,20.),(30.,20.)]),((10.,20.,2.,20.),vec![(10.,20.),(10.,40.)])] {
            let ink=Anno{rects:vec![rect],kind:AnnoKind::Ink(vec![points]),..Default::default()};
            let round_trip=Pdf::open(pdf.update(&[(0,PageEdit{annotations:vec![ink],..Default::default()})],&Default::default()).unwrap()).unwrap();
            assert!(matches!(&round_trip.annots(0)[0].kind,AnnoKind::Ink(strokes) if strokes.len()==1&&strokes[0].len()==2));
        }
        let doc=Doc::new(Arc::new(reopened.bytes().to_vec())).unwrap();
        let raw=doc.pages().first().unwrap().raw().get::<Array>(keys::ANNOTS).unwrap();
        assert_eq!(raw.raw_iter().count(),7,"unsupported reference, inline dict, and hidden note retained");
        assert!(matches!(doc.pages().first().unwrap().raw().get_raw::<Object>(keys::ANNOTS),Some(MaybeRef::NotRef(Object::Array(_)))));
        let remove=annots[0].source.unwrap();
        let out=reopened.update(&[(0,PageEdit{removed_annots:vec![remove],..Default::default()})],&Default::default()).unwrap();
        reopened=Pdf::open(out).unwrap();assert_eq!(reopened.annots(0).len(),3);
        let doc=Doc::new(Arc::new(reopened.bytes().to_vec())).unwrap();
        let raw=doc.pages().first().unwrap().raw().get::<Array>(keys::ANNOTS).unwrap();
        let mut items=raw.raw_iter();assert!(matches!(items.next(),Some(MaybeRef::Ref(r)) if r.obj_number==6));
        assert!(matches!(items.next(),Some(MaybeRef::NotRef(Object::Dict(d))) if d.get::<hayro::hayro_syntax::object::String>(b"Opaque").is_some_and(|s|s.as_bytes()==b"retain")));
        assert!(matches!(items.next(),Some(MaybeRef::NotRef(Object::Dict(d))) if d.get::<f32>(b"F")==Some(2.)&&d.get::<hayro::hayro_syntax::object::String>(b"Contents").is_some_and(|s|s.as_bytes()==b"hidden")));
        let reordered=Pdf::open(reopened.reorder(&[1,0]).unwrap()).unwrap();
        assert!(reordered.annots(0).is_empty());assert_eq!(reordered.annots(1).len(),3);
        let merged=Pdf::open(reordered.merge(reordered.bytes()).unwrap()).unwrap();
        assert_eq!(merged.len(),4);assert_eq!(merged.annots(1).len(),3);assert_eq!(merged.annots(3).len(),3);
        assert!(merged.render_editor(1,1.).unwrap().rgba.as_chunks::<4>().0.iter().any(|p|p[0]>220&&p[1]<70&&p[2]<70),"unsupported appearance remains rendered");
        let over_ink_points=std::iter::repeat_n("1",MAX_INK_POINTS*2+1).collect::<Vec<_>>().join(" ");
        let over_ink=format!("<< /Type /Annot /Subtype /Ink /Rect [0 0 10 10] /InkList [[{over_ink_points}]] >>");
        let over_ink_pdf=Pdf::open(pdf_objects(&["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [4 0 R] /Resources << >> >>",&over_ink])).unwrap();
        assert!(over_ink_pdf.annots(0).is_empty(),"oversized native ink remains unsupported rather than truncated");
        let over_quads=std::iter::repeat_n("1",MAX_ANNOTS*8+1).collect::<Vec<_>>().join(" ");
        let over_highlight=format!("<< /Type /Annot /Subtype /Highlight /Rect [0 0 10 10] /QuadPoints [{over_quads}] >>");
        let over_quad_pdf=Pdf::open(pdf_objects(&["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [4 0 R] /Resources << >> >>",&over_highlight])).unwrap();
        assert!(over_quad_pdf.annots(0).is_empty(),"oversized quads remain unsupported rather than truncated");
        let over_strokes=std::iter::repeat_n("[]",MAX_INK_STROKES+1).collect::<Vec<_>>().join(" ");
        let over_stroke_ink=format!("<< /Type /Annot /Subtype /Ink /Rect [0 0 10 10] /InkList [{over_strokes}] >>");
        let over_stroke_pdf=Pdf::open(pdf_objects(&["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [4 0 R] /Resources << >> >>",&over_stroke_ink])).unwrap();
        assert!(over_stroke_pdf.annots(0).is_empty(),"oversized native stroke list remains unsupported");
        let full_stroke=std::iter::repeat_n("1",MAX_INK_POINTS*2).collect::<Vec<_>>().join(" ");
        let many_strokes=std::iter::repeat_n(format!("[{full_stroke}]"),MAX_TOTAL_INK_POINTS/MAX_INK_POINTS+1).collect::<Vec<_>>().join(" ");
        let total_ink=format!("<< /Type /Annot /Subtype /Ink /Rect [0 0 10 10] /InkList [{many_strokes}] >>");
        let total_ink_pdf=Pdf::open(pdf_objects(&["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Annots [4 0 R] /Resources << >> >>",&total_ink])).unwrap();
        assert!(total_ink_pdf.annots(0).is_empty(),"excessive aggregate native ink points remain unsupported");
    }

    #[test]
    fn render_editor_removes_managed_annotation_appearance_without_mutating_source(){
        let blank=Pdf::open(pdf_objects(&["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>","<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> >>"])).unwrap();
        let out=blank.update(&[(0,PageEdit{annotations:vec![Anno{rects:vec![(20.,20.,40.,20.)],..Default::default()}],..Default::default()})],&Default::default()).unwrap();
        let managed=Pdf::open(out.clone()).unwrap();let native=managed.render(0,2.).unwrap();let editor=managed.render_editor(0,2.).unwrap();
        assert_eq!((native.width,native.height),(editor.width,editor.height));
        assert!(native.rgba.as_chunks::<4>().0.iter().zip(editor.rgba.as_chunks::<4>().0.iter()).any(|(a,_)|a[0]>a[1]&&a[1]>a[2]),"native AP appears in regular render");
        assert!(editor.rgba.as_chunks::<4>().0.iter().all(|p|p==&[255,255,255,255]),"managed AP is absent from editor backing render");
        assert_eq!(managed.bytes(),out.as_slice(),"editor rendering does not mutate the source PDF");
    }

    #[test]
    fn bookmarks_resolve_nested_named_and_cyclic_outlines(){
        let pdf=Pdf::open(pdf_objects(&[
            "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R /Dests << /old [3 0 R /Fit] /cycle /cycle /indirect 13 0 R >> /Names << /Dests 11 0 R >> >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << >> >>",
            "<< /Type /Outlines /First 5 0 R >>",
            "<< /Title <FEFF0041> /Dest [3 0 R /Fit] /First 6 0 R /Next 7 0 R >>",
            "<< /Title (Child) /A << /S /GoTo /D /old >> /Next 14 0 R >>",
            "<< /Title (Named) /Dest /new /First 8 0 R /Next 9 0 R >>",
            "<< /Title (Sub) /Dest /new >>",
            "<< /Title (External) /A << /S /URI /URI (https://example.invalid) >> /Next 5 0 R >>",
            "<< /Names [] >>",
            "<< /Kids [12 0 R] >>",
            "<< /Names [(new) [3 0 R /Fit]] /Kids [11 0 R] >>",
            "<< /D 13 0 R >>",
            "<< /Title (Name cycle) /Dest /cycle /Next 15 0 R >>",
            "<< /Title (Indirect cycle) /Dest /indirect >>",
        ])).unwrap();
        let marks=pdf.bookmarks();assert_eq!(marks.len(),3);assert_eq!(marks[0].title,"A");assert_eq!(marks[0].page,Some(0));
        assert_eq!(marks[0].children[0].page,Some(0));assert_eq!(marks[1].page,Some(0));assert_eq!(marks[1].children[0].page,Some(0));
        assert_eq!(marks[0].children.len(),3);assert_eq!(marks[0].children[1].page,None);assert_eq!(marks[0].children[2].page,None);
        assert_eq!(marks[2].title,"External");assert_eq!(marks[2].page,None);
    }

    #[test]
    fn finds_text_with_its_position() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/artifacts/m2-sample.pdf")).unwrap();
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
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/artifacts/m2-sample.pdf")).unwrap();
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
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/artifacts/m2-sample.pdf")).unwrap();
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
    fn edited_snapshot_round_trips_all_pending_edits() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/artifacts/m2-sample.pdf")).unwrap();
        let pdf = Pdf::open(bytes).unwrap();
        assert!(pdf.len() >= 2);
        let deleted = std::collections::HashSet::from([pdf.len()-1]);
        let order: Vec<_> = (0..pdf.len()).rev().collect();
        let edits = [(0, PageEdit { annots: vec![(50., 50., 120., 12.)], rotate: Some(90), ..Default::default() })];
        let out = pdf.edited_bytes(&edits, &deleted, &order).unwrap();
        let recovered = Pdf::open(out).unwrap();
        assert_eq!(recovered.len(), pdf.len()-1);
        let last = recovered.len()-1;
        assert_eq!(recovered.annots(last).len(), 1);
        assert_eq!(recovered.rotate(last), 90);
        assert!(!recovered.text(last).is_empty());
        let merged=Pdf::open(recovered.merge(recovered.bytes()).unwrap()).unwrap();
        assert_eq!(merged.len(),2*recovered.len());
        assert_eq!(merged.rotate(last),90); assert_eq!(merged.annots(last).len(),1);
        assert_eq!(merged.rotate(merged.len()-1),90); assert_eq!(merged.annots(merged.len()-1).len(),1);
        let extracted=Pdf::open(recovered.update(&[],&(0..last).collect()).unwrap()).unwrap();
        assert_eq!(extracted.len(),1); assert_eq!(extracted.rotate(0),90); assert_eq!(extracted.annots(0).len(),1);
    }

    #[test]
    fn edited_snapshot_preserves_untouched_bytes_and_rejects_invalid_state() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/artifacts/m2-sample.pdf")).unwrap();
        let pdf = Pdf::open(bytes.clone()).unwrap();
        let order: Vec<_> = (0..pdf.len()).collect();
        let empty = std::collections::HashSet::new();
        assert_eq!(pdf.edited_bytes(&[], &empty, &order), Some(bytes));
        assert!(pdf.edited_bytes(&[], &empty, &[]).is_none());
        assert!(pdf.edited_bytes(&[], &std::collections::HashSet::from([pdf.len()]), &order).is_none());
        assert!(pdf.edited_bytes(&[(pdf.len(), PageEdit { annots: vec![], rotate: Some(90), ..Default::default() })], &empty, &order).is_none());
    }

    #[test]
    fn word_and_span_helpers() {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/artifacts/m2-sample.pdf")).unwrap();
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
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/artifacts/m2-sample.pdf")).unwrap();
        let orig_len = bytes.len();
        let pdf = Pdf::open(bytes).unwrap();
        assert!(pdf.annots(0).is_empty());
        let n0 = pdf.len();
        // Highlight two rects on page 0, rotate page 1, delete the last page.
        let edits = vec![
            (0usize, PageEdit { annots: vec![(50., 50., 120., 12.), (60., 66., 80., 12.)], rotate: Some(90), ..Default::default() }),
            (1usize, PageEdit { annots: vec![], rotate: Some(90), ..Default::default() }),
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
        let more = again.update(&[(0, PageEdit { annots: vec![(10., 10., 20., 8.)], rotate: None, ..Default::default() })], &std::collections::HashSet::new()).unwrap();
        let final_pdf = Pdf::open(more).unwrap();
        assert_eq!(final_pdf.annots(0).len(), 3);
    }
}
