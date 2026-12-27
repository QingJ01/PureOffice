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
use std::sync::{Arc, OnceLock, atomic::{AtomicUsize, Ordering}};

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

    /// Serialize edits and page order together; never fall back to stale bytes.
    pub fn edited_bytes(&self, edits: &[(usize, PageEdit)], deleted: &std::collections::HashSet<usize>, order: &[usize]) -> Option<Vec<u8>> {
        self.edited_bytes_with_forms(edits,deleted,order,&[])
    }

    /// `edited_bytes` plus pending form values.
    pub fn edited_bytes_with_forms(&self, edits: &[(usize, PageEdit)], deleted: &std::collections::HashSet<usize>, order: &[usize], form_edits:&[FormEdit]) -> Option<Vec<u8>> {
        let n = self.len();
        if order.len() != n || deleted.iter().any(|&i| i >= n) || edits.iter().any(|(i, _)| *i >= n) { return None; }
        let mut seen = vec![false; n];
        for &i in order { if i >= n || std::mem::replace(&mut seen[i], true) { return None; } }
        let bytes = if edits.is_empty() && deleted.is_empty() && form_edits.is_empty() { self.bytes().to_vec() } else { self.update_with_forms(edits, deleted, form_edits)? };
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
        let doc=Doc::new(self.bytes.clone()).ok()?;
        let mut removed:Vec<_>=self.annots(ix).iter().filter_map(|a|a.source).collect();
        // Fillable widgets are interactive controls in the editor, so their
        // static native appearances are hidden there too; saved bytes still
        // carry generated appearances for other viewers. Only this page's
        // widgets matter here, so the whole-document radio analysis is skipped.
        removed.extend(parse_form_page(&doc,ix).iter().filter(|f|!f.hidden).map(|f|f.public.annot));
        removed.sort_unstable();removed.dedup();
        if removed.is_empty() {return self.render(ix,scale);}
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
}

impl<'a> Device<'a> for Collect {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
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
    /// Every character of page `ix` in drawing order, with its box.
    pub fn chars(&self, ix: usize) -> Vec<Char> {
        let Ok(doc) = Doc::new(self.bytes.clone()) else { return vec![] };
        page_chars(&doc, ix, &InterpreterCache::new())
    }

    /// The plain text of page `ix`: characters in drawing order, a newline
    /// where the baseline changes.
    pub fn text(&self, ix: usize) -> String {
        join(&self.chars(ix)).0
    }

    /// Every case-insensitive occurrence of `query`, page by page.
    pub fn search(&self, query: &str) -> Vec<Hit> {
        self.text_index(1).search(query)
    }

    /// The text of every page for searching. `threads` read pages side by
    /// side, each parsing the file once.
    pub fn text_index(&self, threads: usize) -> TextIndex {
        let next = AtomicUsize::new(0);
        let read = || {
            let Ok(doc) = Doc::new(self.bytes.clone()) else { return vec![] };
            let cache = InterpreterCache::new();
            let mut out = vec![];
            loop {
                let page = next.fetch_add(1, Ordering::Relaxed);
                if page >= self.len() { return out }
                out.push((page, PageText::new(&page_chars(&doc, page, &cache))));
            }
        };
        let threads = threads.min(self.len());
        let mut pages: Vec<(usize, PageText)> = if threads < 2 { read() } else {
            std::thread::scope(|s| {
                let workers: Vec<_> = (0..threads).map(|_| s.spawn(read)).collect();
                workers.into_iter().flat_map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
            })
        };
        pages.sort_unstable_by_key(|p| p.0);
        TextIndex { pages }
    }
}

fn page_chars<'a>(doc: &'a Doc, ix: usize, cache: &InterpreterCache<'a>) -> Vec<Char> {
    let Some(page) = doc.pages().get(ix) else { return vec![] };
    let (w, h) = page.render_dimensions();
    let mut ctx = Context::new(page.initial_transform(true).to_kurbo(), Rect::new(0., 0., w as f64, h as f64), cache, page.xref(), settings());
    let mut dev = Collect::default();
    interpret_page(page, &mut ctx, &mut dev);
    dev.out
}

/// What searching a file needs of its text (`Pdf::text_index`).
pub struct TextIndex { pages: Vec<(usize, PageText)> }

struct PageText {
    /// The page's text in lower case.
    hay: String,
    /// For every character of `hay` the glyph it came from; `BREAK` for
    /// inserted line breaks.
    owner: Vec<u32>,
    boxes: Boxes,
}

const BREAK: u32 = u32::MAX;

/// The glyphs' boxes. A long file has millions: upright ones take a quarter
/// of the room, as left and right edges, and the top and bottom of each row
/// with its first glyph.
enum Boxes { Upright(Vec<(f32, f32)>, Vec<(u32, f32, f32)>), Any(Vec<Quad>) }

impl Boxes {
    fn new(chars: &[Char]) -> Boxes {
        if chars.iter().any(|c| { let [a, b, c, d] = c.quad; (a.0, a.1, b.0, c.1) != (c.0, b.1, d.0, d.1) }) {
            return Boxes::Any(chars.iter().map(|c| c.quad).collect());
        }
        let mut rows: Vec<(u32, f32, f32)> = vec![];
        for (i, c) in chars.iter().enumerate() {
            let (top, bottom) = (c.quad[0].1, c.quad[2].1);
            if rows.last().is_none_or(|r| (r.1, r.2) != (top, bottom)) { rows.push((i as u32, top, bottom)); }
        }
        Boxes::Upright(chars.iter().map(|c| (c.quad[0].0, c.quad[1].0)).collect(), rows)
    }

    fn quad(&self, i: u32) -> Quad {
        match self {
            Boxes::Any(quads) => quads[i as usize],
            Boxes::Upright(x, rows) => {
                let ((left, right), (_, top, bottom)) = (x[i as usize], rows[rows.partition_point(|r| r.0 <= i) - 1]);
                [(left, top), (right, top), (left, bottom), (right, bottom)]
            }
        }
    }
}

impl PageText {
    fn new(chars: &[Char]) -> PageText {
        let (text, owner) = join(chars);
        let hay = text.to_lowercase();
        // `to_lowercase` can change lengths (rare); fall back to exact chars then.
        let hay = if hay.chars().count() == owner.len() { hay } else { text };
        PageText { hay, owner: owner.into_iter().map(|c| c.map_or(BREAK, |c| c as u32)).collect(), boxes: Boxes::new(chars) }
    }
}

impl TextIndex {
    /// Every case-insensitive occurrence of `query`, page by page.
    pub fn search(&self, query: &str) -> Vec<Hit> {
        let q = query.to_lowercase();
        let n = q.chars().count();
        let mut hits = vec![];
        if n == 0 { return hits }
        for (page, text) in &self.pages {
            // The match's place in bytes, and in characters.
            let (mut byte, mut i) = (0, 0);
            for (at, _) in text.hay.match_indices(&q) {
                i += text.hay[byte..at].chars().count();
                byte = at;
                let used = text.owner[i..i + n].iter().filter(|&&c| c != BREAK).map(|&c| text.boxes.quad(c));
                let rects = quad_rects(&merge_quads(used));
                if !rects.is_empty() { hits.push(Hit { page: *page, rects }); }
            }
        }
        hits
    }
}

/// One box per line for a run of characters (a selection or a match).
pub fn line_rects(chars: &[Char]) -> Vec<(f32, f32, f32, f32)> {
    quad_rects(&line_quads(chars))
}

fn quad_rects(quads:&[Quad])->Vec<(f32,f32,f32,f32)> {quads.iter().filter_map(|q|mapped_rect(Affine::IDENTITY,q)).collect()}

fn line_gap(a:&Char,b:&Char)->Option<f32> {quad_gap(&a.quad,&b.quad)}

fn quad_gap(a:&Quad,b:&Quad)->Option<f32> {
    let (ux,uy)=(a[3].0-a[2].0,a[3].1-a[2].1);let len=ux.hypot(uy);
    let (vx,vy)=(b[3].0-b[2].0,b[3].1-b[2].1);let other=vx.hypot(vy);
    if len<=0. || other<=0. {return None;}
    let (ux,uy)=(ux/len,uy/len);
    let height=|c:&Quad|(c[2].0-c[0].0).hypot(c[2].1-c[0].1);
    let (dx,dy)=(b[2].0-a[2].0,b[2].1-a[2].1);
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
pub fn line_quads(chars:&[Char])->Vec<Quad> {merge_quads(chars.iter().map(|c|c.quad))}

fn merge_quads(quads:impl Iterator<Item=Quad>)->Vec<Quad> {
    let mut out=vec![];let mut prev=None;
    for c in quads {
        if let Some(p)=prev && quad_gap(&p,&c).is_some() && let Some(q)=out.last_mut() {*q=merge_quad(*q,c);}
        else {out.push(c);}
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

/// An indirect form field / widget object id. `(0, 0)` marks a direct object,
/// which cannot be rewritten incrementally and is therefore read-only here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FormId {
    pub obj: u32,
    pub generation: i32,
}

impl FormId {
    fn new(id: ObjectIdentifier) -> Self { Self { obj: id.obj_number, generation: id.gen_number } }
    fn valid(self) -> bool { self.obj != 0 }
}

/// Interactive form field kinds PureOffice can fill. Push buttons, signatures,
/// multi-select list boxes and direct (non-indirect) objects stay read-only or
/// unsupported rather than being partially written.
#[derive(Clone, Debug, PartialEq)]
pub enum FormKind {
    Text { multiline: bool, password: bool, max_len: Option<usize> },
    Checkbox { export: String },
    Radio { export: String },
    Choice { options: Vec<FormOption>, combo: bool, editable: bool },
}

/// One choice option: the value written to /V and the label shown to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormOption {
    pub export: String,
    pub label: String,
}

/// The current value of a form field. `Selected` is the radio/checkbox export
/// name; `Choice` is the selected option's export or display string.
#[derive(Clone, Debug, PartialEq)]
pub enum FormValue {
    Text(String),
    Checked(bool),
    Selected(String),
    Choice(String),
}

/// One widget of a form field on a page. `rect` uses the same rendered page
/// points as annotations (top-left origin, after the page's own /Rotate).
#[derive(Clone, Debug, PartialEq)]
pub struct FormField {
    pub field: FormId,
    pub widget: FormId,
    /// Raw index in the page's /Annots array.
    pub annot: usize,
    pub page: usize,
    pub rect: (f32, f32, f32, f32),
    pub name: String,
    pub kind: FormKind,
    pub value: FormValue,
    pub readonly: bool,
    /// False when the field or widget is a direct object or uses a name/value
    /// shape this implementation cannot safely rewrite.
    pub editable: bool,
}

/// One pending form edit, keyed by the field object and the widget the user
/// acted on. Radio edits update every widget of the group on save.
#[derive(Clone, Debug, PartialEq)]
pub struct FormEdit {
    pub field: FormId,
    pub widget: FormId,
    pub value: FormValue,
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

fn object_text(o: Object<'_>) -> Option<String> {
    match o {
        Object::String(s) => Some(decode_pdf_string(s.as_bytes())),
        Object::Name(n) => std::str::from_utf8(n.as_ref()).ok().map(str::to_string),
        _ => None,
    }
}

fn object_name(o: Object<'_>) -> Option<String> {
    match o {
        Object::Name(n) => std::str::from_utf8(n.as_ref()).ok().map(str::to_string),
        Object::String(s) => Some(decode_pdf_string(s.as_bytes())),
        _ => None,
    }
}

/// Choice options with their raw /Opt index (unreadable items are skipped).
fn choice_options<'a>(doc: &'a Doc, arr: &Array<'a>) -> Vec<(usize,FormOption)> {
    let mut out = vec![];
    for (ix,item) in arr.raw_iter().take(4096).enumerate() {
        let Some(o)=resolve_pdf_object(doc,item) else {continue};
        match o {
            Object::String(s) => {
                let v=decode_pdf_string(s.as_bytes());
                out.push((ix,FormOption {export:v.clone(),label:v}));
            }
            Object::Array(pair) => {
                let mut values=vec![];
                for part in pair.raw_iter().take(2) {
                    if let Some(o)=resolve_pdf_object(doc,part) && let Some(text)=object_text(o) {values.push(text);}
                }
                if values.len()==2 {
                    out.push((ix,FormOption {export:values[0].clone(),label:values[1].clone()}));
                }
            }
            _=>{}
        }
    }
    out
}

fn ap_export_states(d:&Dict<'_>) -> Vec<String> {
    let mut out=vec![];
    if let Some(ap)=d.get::<Dict>(keys::AP) && let Some(n)=ap.get::<Dict>(keys::N) {
        for key in n.keys() {
            if key.as_ref()!=b"Off" && let Ok(v)=std::str::from_utf8(key.as_ref()) && !out.iter().any(|x|x==v) {out.push(v.to_string());}
        }
    }
    out
}

struct ParsedForm<'a> {
    public: FormField,
    widget_dict: Dict<'a>,
    raw_rect: (f32,f32,f32,f32),
    radios_in_unison: bool,
    /// /F Hidden or NoView: never shown or edited, but kept in step with
    /// its field's value on save.
    hidden: bool,
    /// Raw /Opt index of each choice option.
    opt_index: Vec<usize>,
}

/// Every supported widget of the document in one pass; radio groups may span pages.
fn parse_forms(doc:&Doc) -> Vec<ParsedForm<'_>> {
    let mut all=vec![];
    for page in 0..doc.pages().len() {all.extend(parse_form_page(doc,page));}
    mark_duplicate_radio_groups_read_only(&mut all);
    all
}

fn mark_duplicate_radio_groups_read_only(forms:&mut [ParsedForm<'_>]) {
    let mut groups:std::collections::HashMap<FormId,Vec<usize>>=Default::default();
    for (ix,f) in forms.iter().enumerate() {
        if matches!(f.public.kind,FormKind::Radio {..}) {groups.entry(f.public.field).or_default().push(ix);}
    }
    for indices in groups.values() {
        if indices.iter().any(|&ix|forms[ix].radios_in_unison) {continue;}
        let mut exports:std::collections::HashMap<String,usize>=std::collections::HashMap::new();
        for &ix in indices {
            let FormKind::Radio {export}=&forms[ix].public.kind else {continue};
            *exports.entry(export.clone()).or_default()+=1;
        }
        if exports.values().any(|n|*n>1) {
            for &ix in indices {forms[ix].public.editable=false;}
        }
    }
}

fn parse_form_page<'a>(doc: &'a Doc,page_index:usize) -> Vec<ParsedForm<'a>> {
    let mut out=vec![];
    let Some(page)=doc.pages().get(page_index) else {return out};
    let t=page.initial_transform(true).to_kurbo();
    let Some(arr)=page.raw().get::<Array>(keys::ANNOTS) else {return out};
    if arr.raw_iter().take(MAX_ANNOTS+1).count()>MAX_ANNOTS {return out;}
    for (annot,item) in arr.raw_iter().enumerate() {
        let (widget_id,widget)=match item {
            MaybeRef::Ref(r)=>{let id=ObjectIdentifier::from(r);let Some(d)=doc.xref().get::<Dict>(id) else {continue};(Some(id),d)},
            MaybeRef::NotRef(Object::Dict(d))=>(d.obj_id(),d),
            _=>continue,
        };
        if widget.get::<Name>(keys::SUBTYPE).is_none_or(|s|s.as_ref()!=keys::WIDGET) {continue;}
        let Some(rect)=widget.get::<PdfRect>(keys::RECT) else {continue};
        if ![rect.x0,rect.y0,rect.x1,rect.y1].iter().all(|v|v.is_finite()) {continue;}
        let Some(mapped)=mapped_rect(t,&[(rect.x0 as f32,rect.y0 as f32),(rect.x1 as f32,rect.y0 as f32),(rect.x0 as f32,rect.y1 as f32),(rect.x1 as f32,rect.y1 as f32)]) else {continue};
        let mut chain=vec![(widget.clone(),widget_id)];
        let mut seen=std::collections::HashSet::new();
        if let Some(id)=widget_id {seen.insert(id);}
        for _ in 0..64 {
            let Some(parent)=chain.last().and_then(|(d,_)|d.get_ref(b"Parent")).map(ObjectIdentifier::from) else {break};
            if !seen.insert(parent) {break;}
            let Some(d)=doc.xref().get::<Dict>(parent) else {break};
            chain.push((d,Some(parent)));
        }
        // The terminal field node normally carries the name, value or kids;
        // finding it by /FT alone mistakes generated radio widgets (which copy
        // their parent's /FT) for separate fields.
        let Some(field_pos)=chain.iter().position(|(d,_)|d.contains_key(b"T")||d.contains_key(b"V")||d.contains_key(b"Kids")).or_else(||chain.iter().position(|(d,_)|d.contains_key(b"FT"))) else {continue};
        let (_,field_id)=chain[field_pos].clone();
        let ft=chain.iter().find_map(|(d,_)|d.get::<Name>(b"FT"));
        let flags=chain.iter().find_map(|(d,_)|d.get::<f32>(b"Ff")).unwrap_or(0.) as u32;
        let readonly=flags&1!=0;
        let mut names=vec![];
        for (d,_) in chain.iter().rev() {
            if let Some(s)=d.get::<hayro::hayro_syntax::object::String>(b"T") {
                let part=decode_pdf_string(s.as_bytes());
                if !part.is_empty() {names.push(part);}
            }
        }
        let name=names.join(".");
        let value_object=chain.iter().find_map(|(d,_)|d.get::<Object>(b"V"));
        let object=|id:Option<ObjectIdentifier>|id.map(FormId::new).unwrap_or_default();
        let mut opt_index=vec![];
        let (kind,value)=match ft.as_ref().map(|n|n.as_ref()) {
            Some(b"Tx")=>{
                let max_len=chain.iter().find_map(|(d,_)|d.get::<f32>(b"MaxLen")).filter(|v|v.is_finite()&&*v>=0.).map(|v|v as usize);
                let text=value_object.and_then(object_text).unwrap_or_default();
                (FormKind::Text {multiline:flags&4096!=0,password:flags&8192!=0,max_len},FormValue::Text(text))
            }
            Some(b"Btn")=>{
                if flags&(1<<16)!=0 {continue;}
                let mut states=ap_export_states(&widget);
                if states.is_empty() {states.push("Yes".into());}
                let export=states[0].clone();
                let selected=value_object.and_then(object_name);
                if flags&(1<<15)!=0 {
                    (FormKind::Radio {export:export.clone()},FormValue::Selected(selected.unwrap_or_else(||"Off".into())))
                } else {
                    let checked=selected.as_deref().is_some_and(|v|v!="Off");
                    (FormKind::Checkbox {export},FormValue::Checked(checked))
                }
            }
            Some(b"Ch")=>{
                if flags&(1<<21)!=0 {continue;} // multi-select list boxes are not rewritten.
                let options:Vec<FormOption>;
                (opt_index,options)=chain.iter().find_map(|(d,_)|d.get::<Array>(b"Opt")).map(|a|choice_options(doc,&a)).unwrap_or_default().into_iter().unzip();
                if options.is_empty() {continue;}
                let value=value_object.and_then(|o|match o {
                    Object::Array(a)=>a.raw_iter().next().and_then(|v|resolve_pdf_object(doc,v)).and_then(object_text),
                    o=>object_text(o),
                }).unwrap_or_default();
                (FormKind::Choice {options,combo:flags&(1<<17)!=0,editable:flags&(1<<18)!=0},FormValue::Choice(value))
            }
            _=>continue,
        };
        let editable=field_id.is_some()&&widget_id.is_some();
        let hidden=widget.get::<f32>(b"F").filter(|v|v.is_finite()).unwrap_or(0.) as u32&(2|32)!=0;
        out.push(ParsedForm {
            public:FormField {field:object(field_id),widget:object(widget_id),annot,page:page_index,rect:mapped,name,kind,value,readonly,editable},
            widget_dict:widget,raw_rect:(rect.x0 as f32,rect.y0 as f32,rect.x1 as f32,rect.y1 as f32),radios_in_unison:flags&(1<<25)!=0,hidden,opt_index,
        });
    }
    out
}

fn pdf_name(s:&str)->Vec<u8> {
    let mut out=vec![b'/'];
    for &b in s.as_bytes() {
        let regular=b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'*');
        if regular {out.push(b);} else {out.extend_from_slice(format!("#{b:02X}").as_bytes());}
    }
    out
}

fn latin1_char(c:char)->Option<u8> {
    Some(match c {
        '\u{20AC}'=>0x80,'\u{201A}'=>0x82,'\u{0192}'=>0x83,'\u{201E}'=>0x84,'\u{2026}'=>0x85,
        '\u{2020}'=>0x86,'\u{2021}'=>0x87,'\u{02C6}'=>0x88,'\u{2030}'=>0x89,'\u{0160}'=>0x8A,
        '\u{2039}'=>0x8B,'\u{0152}'=>0x8C,'\u{017D}'=>0x8E,'\u{2018}'=>0x91,'\u{2019}'=>0x92,
        '\u{201C}'=>0x93,'\u{201D}'=>0x94,'\u{2022}'=>0x95,'\u{2013}'=>0x96,'\u{2014}'=>0x97,
        '\u{02DC}'=>0x98,'\u{2122}'=>0x99,'\u{0161}'=>0x9A,'\u{203A}'=>0x9B,'\u{0153}'=>0x9C,
        '\u{017E}'=>0x9E,'\u{0178}'=>0x9F,
        c if (c as u32)>=0x20&&(c as u32)<=0x7e||(c as u32)>=0xa0&&(c as u32)<=0xff=>c as u8,
        _=>return None,
    })
}

fn latin1_text(s:&str)->Vec<u8> {
    s.chars().map(|c|latin1_char(c).unwrap_or(b'?')).collect()
}

fn utf16_hex(s:&str)->Vec<u8> {
    let mut out=vec![b'<'];
    for u in s.encode_utf16() {out.extend_from_slice(format!("{u:04X}").as_bytes());}
    out.push(b'>');out
}

fn latin1_runs(s:&str)->Vec<(bool,String)> {
    let mut out:Vec<(bool,String)>=vec![];
    for c in s.chars() {
        let unicode=latin1_char(c).is_none();
        if out.last_mut().is_some_and(|(u,_)|*u==unicode) {out.last_mut().unwrap().1.push(c);}
        else {out.push((unicode,c.to_string()));}
    }
    out
}

fn pdf_literal(bytes:&[u8])->Vec<u8> {
    let mut out=vec![b'('];
    for &b in bytes {
        match b {
            b'\\'|b'('|b')'=>{out.push(b'\\');out.push(b);}
            b'\r'=>out.extend_from_slice(b"\\r"),
            b'\n'=>out.extend_from_slice(b"\\n"),
            0..=7|8|11|12|14..=31|127..=255=>out.extend_from_slice(format!("\\{b:03o}").as_bytes()),
            _=>out.push(b),
        }
    }
    out.push(b')');out
}

fn form_stream(width:f32,height:f32,content:String)->Option<Vec<u8>> {
    let body=format!("<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 {} {}] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> /F2 << /Type /Font /Subtype /Type0 /BaseFont /STSong-Light /Encoding /UniGB-UCS2-H /DescendantFonts [<< /Type /Font /Subtype /CIDFontType0 /BaseFont /STSong-Light /CIDSystemInfo << /Registry (Adobe) /Ordering (GB1) /Supplement 5 >> /DW 1000 >>] >> >> >> /Length {} >>\nstream\n{}\nendstream",
        Pdf::pdf_num(width as f64)?,Pdf::pdf_num(height as f64)?,content.len(),content);
    Some(body.into_bytes())
}

fn wrap_form_text(text:&str,password:bool,multiline:bool,width:f32,size:f32)->Vec<String> {
    let shown=if password {text.chars().map(|_|'*').collect::<String>()} else {text.replace('\r',"\n")};
    if !multiline {return vec![shown.lines().next().unwrap_or(&shown).to_string()];}
    let chars_per_line=((width-5.)/(size*0.5)).floor().max(1.) as usize;
    let mut out=vec![];
    for line in shown.lines().chain(std::iter::once("")) {
        if line.is_empty() {out.push(String::new());continue;}
        let mut rest=line;
        while rest.chars().count()>chars_per_line {
            let at=rest.char_indices().nth(chars_per_line).map(|(i,_)|i).unwrap_or(rest.len());
            out.push(rest[..at].to_string());rest=&rest[at..];
        }
        out.push(rest.to_string());
    }
    out
}

fn text_form_appearance(width:f32,height:f32,text:&str,multiline:bool,password:bool,choice:bool)->Option<Vec<u8>> {
    if !width.is_finite()||!height.is_finite()||width<4.||height<4. {return None;}
    let size=(height-5.).clamp(6.,12.);
    let leading=size*1.2;
    let mut content=format!("q 1 1 1 rg 0 0 {} {} re f 0.55 0.55 0.55 RG 0.8 w 0.4 0.4 {} {} re S 0 0 {} {} re W n ",
        Pdf::pdf_num(width as f64)?,Pdf::pdf_num(height as f64)?,Pdf::pdf_num(width as f64-0.8)?,Pdf::pdf_num(height as f64-0.8)?,Pdf::pdf_num(width as f64)?,Pdf::pdf_num(height as f64)?);
    content.push_str(&format!("BT /F1 {} Tf 0 0 0 rg {} TL ",Pdf::pdf_num(size as f64)?,Pdf::pdf_num(leading as f64)?));
    let lines=wrap_form_text(text,password,multiline,width,size);
    let max_lines=((height-4.)/leading).floor().max(1.) as usize;
    let lines:Vec<_>=lines.into_iter().take(if multiline {max_lines} else {1}).collect();
    let start=if multiline {height-size-2.} else {(height-size)/2.+size*0.25};
    for (i,line) in lines.iter().enumerate() {
        if i==0 {content.push_str(&format!("2 {} Td ",Pdf::pdf_num(start as f64)?));} else {content.push_str("T* ");}
        for (unicode,run) in latin1_runs(line) {
            content.push_str(&format!("/{} {} Tf ",if unicode {"F2"} else {"F1"},Pdf::pdf_num(size as f64)?));
            let encoded=if unicode {utf16_hex(&run)} else {pdf_literal(&latin1_text(&run))};
            content.push_str(std::str::from_utf8(&encoded).ok()?);
            content.push_str(" Tj ");
        }
    }
    content.push_str("ET ");
    if choice {
        let x=width-11.;
        content.push_str(&format!("0.25 0.25 0.25 rg {} {} m {} {} l {} {} l h f ",Pdf::pdf_num(x as f64)?,Pdf::pdf_num((height/2.+3.) as f64)?,Pdf::pdf_num((x+6.) as f64)?,Pdf::pdf_num((height/2.+3.) as f64)?,Pdf::pdf_num((x+3.) as f64)?,Pdf::pdf_num((height/2.-3.) as f64)?));
    }
    content.push('Q');
    form_stream(width,height,content)
}

fn button_form_appearance(width:f32,height:f32,radio:bool,on:bool)->Option<Vec<u8>> {
    if !width.is_finite()||!height.is_finite()||width<4.||height<4. {return None;}
    let mut content=String::from("q 1 1 1 rg 0.35 0.35 0.35 RG 0.8 w ");
    if radio {
        let r=(width.min(height)/2.-1.).max(1.);
        let cx=width/2.;let cy=height/2.;
        content.push_str(&format!("{} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c h S ",Pdf::pdf_num((cx+r) as f64)?,Pdf::pdf_num(cy as f64)?,Pdf::pdf_num((cx+r) as f64)?,Pdf::pdf_num((cy+r*0.552) as f64)?,Pdf::pdf_num((cx+r*0.552) as f64)?,Pdf::pdf_num((cy+r) as f64)?,Pdf::pdf_num(cx as f64)?,Pdf::pdf_num((cy+r) as f64)?,Pdf::pdf_num((cx-r*0.552) as f64)?,Pdf::pdf_num((cy+r) as f64)?,Pdf::pdf_num((cx-r) as f64)?,Pdf::pdf_num((cy+r*0.552) as f64)?,Pdf::pdf_num((cx-r) as f64)?,Pdf::pdf_num(cy as f64)?));
        // The Bezier above is a semicircle approximation; close the circle with a second curve.
        content.push_str(&format!("{} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c h S ",Pdf::pdf_num((cx-r) as f64)?,Pdf::pdf_num(cy as f64)?,Pdf::pdf_num((cx-r) as f64)?,Pdf::pdf_num((cy-r*0.552) as f64)?,Pdf::pdf_num((cx-r*0.552) as f64)?,Pdf::pdf_num((cy-r) as f64)?,Pdf::pdf_num(cx as f64)?,Pdf::pdf_num((cy-r) as f64)?,Pdf::pdf_num((cx+r*0.552) as f64)?,Pdf::pdf_num((cy-r) as f64)?,Pdf::pdf_num((cx+r) as f64)?,Pdf::pdf_num((cy-r*0.552) as f64)?,Pdf::pdf_num((cx+r) as f64)?,Pdf::pdf_num(cy as f64)?));
        if on {
            let ir=(r*0.55).max(1.);
            content.push_str(&format!("0 0 0 rg {} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c h f ",Pdf::pdf_num((cx+ir) as f64)?,Pdf::pdf_num(cy as f64)?,Pdf::pdf_num((cx+ir) as f64)?,Pdf::pdf_num((cy+ir*0.552) as f64)?,Pdf::pdf_num((cx+ir*0.552) as f64)?,Pdf::pdf_num((cy+ir) as f64)?,Pdf::pdf_num(cx as f64)?,Pdf::pdf_num((cy+ir) as f64)?,Pdf::pdf_num((cx-ir*0.552) as f64)?,Pdf::pdf_num((cy+ir) as f64)?,Pdf::pdf_num((cx-ir) as f64)?,Pdf::pdf_num((cy+ir*0.552) as f64)?,Pdf::pdf_num((cx-ir) as f64)?,Pdf::pdf_num(cy as f64)?,Pdf::pdf_num((cx-ir) as f64)?,Pdf::pdf_num((cy-ir*0.552) as f64)?,Pdf::pdf_num((cx-ir*0.552) as f64)?,Pdf::pdf_num((cy-ir) as f64)?,Pdf::pdf_num(cx as f64)?,Pdf::pdf_num((cy-ir) as f64)?,Pdf::pdf_num((cx+ir*0.552) as f64)?,Pdf::pdf_num((cy-ir) as f64)?,Pdf::pdf_num((cx+ir) as f64)?,Pdf::pdf_num((cy-ir*0.552) as f64)?,Pdf::pdf_num((cx+ir) as f64)?,Pdf::pdf_num(cy as f64)?));
        }
    } else {
        content.push_str(&format!("1 1 {} {} re S ",Pdf::pdf_num((width-2.) as f64)?,Pdf::pdf_num((height-2.) as f64)?));
        if on {content.push_str(&format!("0 0 0 RG 1.4 w {} {} m {} {} l {} {} m {} {} l S ",Pdf::pdf_num((width*0.22) as f64)?,Pdf::pdf_num((height*0.52) as f64)?,Pdf::pdf_num((width*0.43) as f64)?,Pdf::pdf_num((height*0.28) as f64)?,Pdf::pdf_num((width*0.43) as f64)?,Pdf::pdf_num((height*0.28) as f64)?,Pdf::pdf_num((width*0.80) as f64)?,Pdf::pdf_num((height*0.74) as f64)?));}
    }
    content.push('Q');
    form_stream(width,height,content)
}

fn ap_has_states(d:&Dict<'_>,export:&str)->bool {
    d.get::<Dict>(keys::AP)
        .and_then(|ap|ap.get::<Dict>(keys::N))
        .is_some_and(|n|n.contains_key(export.as_bytes())&&n.contains_key(b"Off"))
}

fn rewrite_dict(d:&Dict<'_>,changes:&std::collections::BTreeMap<Vec<u8>,Option<Vec<u8>>>)->Option<Vec<u8>> {
    let mut out:Vec<u8>=b"<< ".to_vec();
    let mut written=std::collections::HashSet::new();
    for (key,value) in d.entries() {
        let kb=key.as_ref().to_vec();
        if let Some(change)=changes.get(&kb) {
            written.insert(kb.clone());
            if let Some(new)=change {
                out.push(b'/');out.extend_from_slice(key.as_ref());out.push(b' ');
                out.extend_from_slice(new);out.push(b' ');
            }
        } else {
            out.push(b'/');out.extend_from_slice(key.as_ref());out.push(b' ');
            Pdf::maybe_ref(&mut out,&value)?;out.push(b' ');
        }
    }
    for (key,value) in changes {
        if written.contains(key) {continue;}
        if let Some(new)=value {
            out.push(b'/');out.extend_from_slice(key);out.push(b' ');
            out.extend_from_slice(new);out.push(b' ');
        }
    }
    out.extend_from_slice(b">>");Some(out)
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

    /// Every supported, visible fillable widget of the document in page
    /// order, in rendered page points, parsed in one pass. Unsupported field
    /// types keep their static native appearance; Hidden / NoView widgets
    /// are left out like the renderer leaves them out.
    pub fn all_forms(&self) -> Vec<FormField> {
        let Ok(doc)=Doc::new(self.bytes.clone()) else {return vec![]};
        parse_forms(&doc).into_iter().filter(|f|!f.hidden).map(|f|f.public).collect()
    }

    /// [`Pdf::all_forms`] of page `ix`. Radio groups can span pages, so this
    /// still parses the whole document: collect many pages with `all_forms`.
    pub fn forms(&self, ix: usize) -> Vec<FormField> {
        self.all_forms().into_iter().filter(|f|f.page==ix).collect()
    }

    /// Supported editable annotations of page `ix`, in rendered page points.
    pub fn annots(&self, ix: usize) -> Vec<Anno> { Doc::new(self.bytes.clone()).map(|doc| Self::annots_in(&doc, ix)).unwrap_or_default() }

    /// Those of every page that has any. Reads the file once, which asking
    /// page by page does each time.
    pub fn all_annots(&self) -> Vec<(usize, Vec<Anno>)> {
        let Ok(doc) = Doc::new(self.bytes.clone()) else { return vec![] };
        (0..doc.pages().len()).map(|ix| (ix, Self::annots_in(&doc, ix))).filter(|(_, a)| !a.is_empty()).collect()
    }

    fn annots_in(doc: &Doc, ix: usize) -> Vec<Anno> {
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
        self.update_with_forms(edits,deleted,&[])
    }

    /// `update` plus pending interactive-form values. Form objects are
    /// rewritten as incremental overrides; unsupported direct objects or a
    /// value outside the field's shape reject the whole write.
    pub fn update_with_forms(&self, edits: &[(usize, PageEdit)], deleted: &std::collections::HashSet<usize>, form_edits:&[FormEdit]) -> Option<Vec<u8>> {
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
        if !form_edits.is_empty() {
            let all=parse_forms(&doc);
            let mut once=std::collections::HashSet::new();
            let mut rewrites:std::collections::BTreeMap<(u32,i32),std::collections::BTreeMap<Vec<u8>,Option<Vec<u8>>>>=Default::default();
            for edit in form_edits {
                if !once.insert(edit.field) {return None;}
                let target=all.iter().find(|f|f.public.field==edit.field&&f.public.widget==edit.widget)?;
                if target.hidden||target.public.readonly||!target.public.editable||!edit.field.valid()||!edit.widget.valid() {return None;}
                let group:Vec<_>=all.iter().filter(|f|f.public.field==edit.field).collect();
                let mut queue=|id:FormId,key:&[u8],value:Vec<u8>| {
                    rewrites.entry((id.obj,id.generation)).or_default().insert(key.to_vec(),Some(value));
                };
                match (&target.public.kind,&edit.value) {
                    (FormKind::Text {multiline,password,max_len},FormValue::Text(value))=>{
                        if max_len.is_some_and(|n|value.chars().count()>n)||value.encode_utf16().count()*2>MAX_PDF_STRING {return None;}
                        queue(edit.field,b"V",Self::pdf_text(value));
                        for f in group {
                            if !f.public.widget.valid() {return None;}
                            let w=(f.raw_rect.2-f.raw_rect.0).abs();let h=(f.raw_rect.3-f.raw_rect.1).abs();
                            let ap=alloc();
                            bodies.push((ap,0,text_form_appearance(w,h,value,*multiline,*password,false)?));
                            queue(f.public.widget,b"AP",format!("<< /N {ap} 0 R >>").into_bytes());
                        }
                    }
                    (FormKind::Choice {options,combo,editable},FormValue::Choice(value))=>{
                        if !editable&&!options.iter().any(|o|o.export==*value)&&!value.is_empty() {return None;}
                        if value.encode_utf16().count()*2>MAX_PDF_STRING {return None;}
                        queue(edit.field,b"V",Self::pdf_text(value));
                        let label=options.iter().find(|o|o.export==*value).map(|o|o.label.as_str()).unwrap_or(value);
                        for f in group {
                            if !f.public.widget.valid() {return None;}
                            let w=(f.raw_rect.2-f.raw_rect.0).abs();let h=(f.raw_rect.3-f.raw_rect.1).abs();
                            let ap=alloc();
                            bodies.push((ap,0,text_form_appearance(w,h,label,false,false,*combo)?));
                            queue(f.public.widget,b"AP",format!("<< /N {ap} 0 R >>").into_bytes());
                        }
                        // An existing /I (selected /Opt indices) follows /V, and goes
                        // away for a custom value, so other viewers don't keep the old pick.
                        if doc.xref().get::<Dict>(ObjectIdentifier::new(edit.field.obj,edit.field.generation)).is_some_and(|d|d.contains_key(b"I")) {
                            let picked=options.iter().position(|o|o.export==*value).and_then(|k|target.opt_index.get(k));
                            rewrites.entry((edit.field.obj,edit.field.generation)).or_default().insert(b"I".to_vec(),picked.map(|i|format!("[{i}]").into_bytes()));
                        }
                    }
                    (FormKind::Checkbox {export},FormValue::Checked(checked))=>{
                        let state=if *checked {export.as_str()} else {"Off"};
                        queue(edit.field,b"V",pdf_name(state));
                        for f in group {
                            if !f.public.widget.valid() {return None;}
                            queue(f.public.widget,b"AS",pdf_name(state));
                            if !ap_has_states(&f.widget_dict,export) {
                                let w=(f.raw_rect.2-f.raw_rect.0).abs();let h=(f.raw_rect.3-f.raw_rect.1).abs();
                                let on=alloc();let off=alloc();
                                bodies.push((on,0,button_form_appearance(w,h,false,true)?));
                                bodies.push((off,0,button_form_appearance(w,h,false,false)?));
                                let name=String::from_utf8(pdf_name(export)).ok()?;
                                queue(f.public.widget,b"AP",format!("<< /N << {name} {on} 0 R /Off {off} 0 R >> >>").into_bytes());
                            }
                        }
                    }
                    (FormKind::Radio {export},FormValue::Selected(selected))=>{
                        if selected!=export||!group.iter().any(|f|matches!(&f.public.kind,FormKind::Radio {export} if export==selected)) {return None;}
                        queue(edit.field,b"V",pdf_name(selected));
                        for f in group {
                            let FormKind::Radio {export:widget_export}=&f.public.kind else {return None};
                            if !f.public.widget.valid() {return None;}
                            let on=widget_export==selected;
                            queue(f.public.widget,b"AS",pdf_name(if on {widget_export} else {"Off"}));
                            if !ap_has_states(&f.widget_dict,widget_export) {
                                let w=(f.raw_rect.2-f.raw_rect.0).abs();let h=(f.raw_rect.3-f.raw_rect.1).abs();
                                let yes=alloc();let off=alloc();
                                bodies.push((yes,0,button_form_appearance(w,h,true,true)?));
                                bodies.push((off,0,button_form_appearance(w,h,true,false)?));
                                let name=String::from_utf8(pdf_name(widget_export)).ok()?;
                                queue(f.public.widget,b"AP",format!("<< /N << {name} {yes} 0 R /Off {off} 0 R >> >>").into_bytes());
                            }
                        }
                    }
                    _=>return None,
                }
            }
            // conforming viewers may regenerate richer Unicode appearances;
            // the generated streams above keep the file visually usable even
            // when they do not.
            let root=doc.xref().root_id();
            if let Some(catalog)=doc.xref().get::<Dict>(root) && let Some(r)=catalog.get_ref(keys::ACRO_FORM) {
                let id=ObjectIdentifier::from(r);
                rewrites.entry((id.obj_number,id.gen_number)).or_default().insert(b"NeedAppearances".to_vec(),Some(b"true".to_vec()));
            }
            for ((obj,generation),changes) in rewrites {
                let id=ObjectIdentifier::new(obj,generation);
                let d=doc.xref().get::<Dict>(id)?;
                bodies.push((obj,generation,rewrite_dict(&d,&changes)?));
            }
        }
        Some(Self::extend(&self.bytes, &doc, size, &bodies))
    }

    /// Assemble the incremental tail: objects, then an xref subsection per
    /// run of consecutive object numbers, then the trailer. `update` and
    /// `merge` both end here — `Size` covers every emitted id.
    fn extend(bytes: &[u8], doc: &Doc, size: u32, bodies: &[(u32, i32, Vec<u8>)]) -> Vec<u8> {
        let mut out = bytes.to_vec();
        // Many files end right after `%%EOF`: readers that go by lines need
        // the first object to start a new one.
        if !matches!(out.last(), Some(b'\n' | b'\r')) { out.push(b'\n'); }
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
        // Object zero is always free; starting the incremental table there
        // keeps zero-indexed readers from warning while the following
        // subsections carry only the objects this update touches.
        out.extend_from_slice(b"0 1\n0000000000 65535 f \n");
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

    /// The index finds what looking through `chars` page by page finds,
    /// however many threads read the pages.
    #[test]
    fn text_index_finds_what_reading_each_page_finds() {
        let by_page=|pdf:&Pdf,query:&str| {
            let q:Vec<char>=query.to_lowercase().chars().collect();let mut hits=vec![];
            for page in 0..pdf.len() {
                let chars=pdf.chars(page);let (text,owner)=join(&chars);
                let hay:Vec<char>=text.to_lowercase().chars().collect();
                let hay=if hay.len()==owner.len() {hay} else {text.chars().collect()};
                let mut i=0;
                while i+q.len()<=hay.len() {
                    if hay[i..i+q.len()]!=q[..] {i+=1;continue;}
                    let used:Vec<Char>=owner[i..i+q.len()].iter().flatten().map(|&c|chars[c].clone()).collect();
                    let rects=line_rects(&used);if !rects.is_empty() {hits.push(Hit {page,rects});}
                    i+=q.len();
                }
            }
            hits
        };
        let sample=std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"),"/../../docs/artifacts/m2-sample.pdf")).unwrap();
        let mut long=Pdf::open(sample.clone()).unwrap();
        while long.len()<40 {long=Pdf::open(long.merge(&sample).unwrap()).unwrap();}
        // Turned pages, a ligature glyph, and `İ`, longer in lower case.
        long=Pdf::open(long.update(&[(1,PageEdit {rotate:Some(90),..Default::default()}),(3,PageEdit {rotate:Some(180),..Default::default()})],&Default::default()).unwrap()).unwrap();
        let odd=|text:&str| {
            let content=format!("BT /F1 14 Tf 10 100 Td /Span << /ActualText <{text}> >> BDC (W) Tj EMC (X) Tj 0 -40 Td (Xx x) Tj ET");
            Pdf::open(pdf_objects(&[
                "<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 150] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
                &format!("<< /Length {} >>\nstream\n{content}\nendstream",content.len()),
            ])).unwrap()
        };
        let mut found=0;
        for pdf in [long,odd("FEFF006600660069"),odd("FEFF0130")] {
            let indexes=[1,3,64].map(|threads|pdf.text_index(threads));
            for query in ["PDF","pdf","的","列表项","e","x","ffix","fi","X\nX","İ","i","\n"," ","","zzqx"] {
                let want=if query.is_empty() {vec![]} else {by_page(&pdf,query)};found+=want.len();
                for index in &indexes {assert_eq!(index.search(query),want,"{query:?}");}
                assert_eq!(pdf.search(query),want);
            }
        }
        assert!(found>300,"{found}");
    }

    #[test]
    fn boxes_give_back_every_glyphs_quad() {
        let sample=Pdf::open(std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"),"/../../docs/artifacts/m2-sample.pdf")).unwrap()).unwrap();
        let chars=sample.chars(0);let upright=Boxes::new(&chars);
        assert!(matches!(&upright,Boxes::Upright(x,rows) if x.len()==chars.len()&&rows.len()*4<x.len()));
        let mut turned=chars.clone();turned.last_mut().unwrap().quad=[(1.,2.),(3.,4.),(5.,6.),(7.,8.)];
        let any=Boxes::new(&turned);assert!(matches!(any,Boxes::Any(_)));
        for i in 0..chars.len() {assert_eq!((upright.quad(i as u32),any.quad(i as u32)),(chars[i].quad,turned[i].quad),"{i}");}
        assert!(matches!(Boxes::new(&[]),Boxes::Upright(..)));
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
        assert_eq!(format!("{:?}",merged.all_annots()),format!("{:?}",[1,3].map(|i|(i,merged.annots(i)))),"all at once, page by page");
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

    fn form_objects()->Vec<String> {
        let stream="<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 10 10] /Length 2 >>\nstream\nq\n\nendstream";
        [
            "<< /Type /Catalog /Pages 2 0 R /AcroForm 6 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Annots [7 0 R 8 0 R 9 0 R 10 0 R 11 0 R] >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            "<< /Length 0 >>\nstream\n\nendstream",
            "<< /Fields [12 0 R 13 0 R 14 0 R 15 0 R] >>",
            "<< /Type /Annot /Subtype /Widget /Rect [20 150 150 170] /Parent 12 0 R >>",
            "<< /Type /Annot /Subtype /Widget /Rect [20 120 34 134] /Parent 13 0 R >>",
            "<< /Type /Annot /Subtype /Widget /Rect [20 90 34 104] /Parent 14 0 R /AP << /N << /A 16 0 R /Off 17 0 R >> >> >>",
            "<< /Type /Annot /Subtype /Widget /Rect [50 90 64 104] /Parent 14 0 R /AP << /N << /B 18 0 R /Off 17 0 R >> >> >>",
            "<< /Type /Annot /Subtype /Widget /Rect [20 40 150 62] /Parent 15 0 R >>",
            "<< /FT /Tx /T (name) /V (Alice) /MaxLen 20 >>",
            "<< /FT /Btn /T (agree) /V /Off >>",
            "<< /FT /Btn /Ff 49152 /T (choose) /V /A >>",
            "<< /FT /Ch /Ff 131072 /T (city) /V (bj) /Opt [[(bj) (Beijing)] [(sh) (Shanghai)]] >>",
            stream,stream,stream,
        ].map(String::from).to_vec()
    }

    fn form_fixture()->Vec<u8> {
        objects_pdf(&form_objects())
    }

    fn objects_pdf(objects:&[String])->Vec<u8> {
        pdf_objects(&objects.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Run `f` on indirect object `obj` (generation 0) of the newest revision.
    fn with_dict<R>(bytes:&[u8],obj:u32,f:impl FnOnce(&Dict<'_>)->R)->R {
        let doc=Doc::new(Arc::new(bytes.to_vec())).unwrap();
        f(&doc.xref().get::<Dict>(ObjectIdentifier::new(obj,0)).unwrap())
    }

    #[test]
    fn form_fields_parse_and_round_trip_values() {
        let pdf=Pdf::open(form_fixture()).unwrap();
        let forms=pdf.forms(0);
        assert_eq!(forms.len(),5);
        let text=forms.iter().find(|f|f.name=="name").unwrap();
        assert!(matches!(&text.kind,FormKind::Text {multiline:false,password:false,max_len:Some(20)}));
        assert_eq!(text.value,FormValue::Text("Alice".into()));
        assert!(text.editable&&!text.readonly);
        let check=forms.iter().find(|f|f.name=="agree").unwrap();
        assert_eq!(check.value,FormValue::Checked(false));
        let radios:Vec<_>=forms.iter().filter(|f|f.name=="choose").collect();
        assert_eq!(radios.len(),2);
        assert!(radios.iter().any(|f|matches!(&f.kind,FormKind::Radio {export} if export=="A")));
        assert!(radios.iter().any(|f|matches!(&f.kind,FormKind::Radio {export} if export=="B")));
        let choice=forms.iter().find(|f|f.name=="city").unwrap();
        assert_eq!(choice.value,FormValue::Choice("bj".into()));
        let empty=Default::default();
        let edits=[
            FormEdit {field:text.field,widget:text.widget,value:FormValue::Text("Bob é张三".into())},
            FormEdit {field:check.field,widget:check.widget,value:FormValue::Checked(true)},
            FormEdit {field:radios[1].field,widget:radios[1].widget,value:FormValue::Selected("B".into())},
            FormEdit {field:choice.field,widget:choice.widget,value:FormValue::Choice("sh".into())},
        ];
        let out=pdf.update_with_forms(&[],&empty,&edits).unwrap();
        let again=Pdf::open(out).unwrap();
        let forms=again.forms(0);
        assert_eq!(forms.iter().find(|f|f.name=="name").unwrap().value,FormValue::Text("Bob é张三".into()));
        assert_eq!(forms.iter().find(|f|f.name=="agree").unwrap().value,FormValue::Checked(true));
        assert!(forms.iter().filter(|f|f.name=="choose").all(|f|f.value==FormValue::Selected("B".into())));
        assert_eq!(forms.iter().find(|f|f.name=="city").unwrap().value,FormValue::Choice("sh".into()));
        assert!(again.render(0,1.).is_some());
        let raw=again.bytes();
        assert!(raw.windows(b"/NeedAppearances true".len()).any(|w|w==b"/NeedAppearances true"));
        assert!(raw.windows(b"/AS /B".len()).any(|w|w==b"/AS /B"));
        assert!(raw.windows(b"<5F204E09>".len()).any(|w|w==b"<5F204E09>"));
        assert!(raw.windows(b"/Encoding /WinAnsiEncoding".len()).any(|w|w==b"/Encoding /WinAnsiEncoding"));
        assert!(!raw.windows(b"(??".len()).any(|w|w==b"(??"));
    }

    #[test]
    fn duplicate_radio_exports_without_unison_are_read_only() {
        let mut bytes=form_fixture();
        let needle=b"/B 18 0 R";
        let at=bytes.windows(needle.len()).position(|w|w==needle).expect("radio export state");
        bytes[at+1]=b'A';
        let pdf=Pdf::open(bytes).unwrap();
        let radios:Vec<_>=pdf.forms(0).into_iter().filter(|f|f.name=="choose").collect();
        assert_eq!(radios.len(),2);
        assert!(radios.iter().all(|f|matches!(&f.kind,FormKind::Radio {export} if export=="A")));
        assert!(radios.iter().all(|f|!f.editable));
        assert!(pdf.update_with_forms(&[],&Default::default(),&[FormEdit {field:radios[0].field,widget:radios[0].widget,value:FormValue::Selected("A".into())}]).is_none());
    }

    #[test]
    fn form_edits_reject_invalid_values_and_direct_objects() {
        let pdf=Pdf::open(form_fixture()).unwrap();
        let forms=pdf.forms(0);
        let text=forms.iter().find(|f|f.name=="name").unwrap();
        assert!(pdf.update_with_forms(&[],&Default::default(),&[FormEdit {field:text.field,widget:text.widget,value:FormValue::Checked(true)}]).is_none());
        assert!(pdf.update_with_forms(&[],&Default::default(),&[FormEdit {field:text.field,widget:text.widget,value:FormValue::Text("this is definitely far too long".into())}]).is_none());
        let choice=forms.iter().find(|f|f.name=="city").unwrap();
        assert!(pdf.update_with_forms(&[],&Default::default(),&[FormEdit {field:choice.field,widget:choice.widget,value:FormValue::Choice("missing".into())}]).is_none());
    }

    #[test]
    fn all_forms_parse_once_and_see_radio_groups_across_pages() {
        let ap="<< /Type /XObject /Subtype /Form /FormType 1 /BBox [0 0 10 10] /Length 2 >>\nstream\nq\n\nendstream";
        let pdf=Pdf::open(pdf_objects(&[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm 5 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Annots [6 0 R] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Annots [7 0 R 8 0 R] >>",
            "<< /Fields [9 0 R 10 0 R] >>",
            "<< /Type /Annot /Subtype /Widget /Rect [20 90 34 104] /Parent 9 0 R /AP << /N << /A 11 0 R /Off 11 0 R >> >> >>",
            "<< /Type /Annot /Subtype /Widget /Rect [20 90 34 104] /Parent 9 0 R /AP << /N << /A 11 0 R /Off 11 0 R >> >> >>",
            "<< /Type /Annot /Subtype /Widget /Rect [20 150 150 170] /Parent 10 0 R >>",
            "<< /FT /Btn /Ff 49152 /T (pick) /V /Off /Kids [6 0 R 7 0 R] >>",
            "<< /FT /Tx /T (note) /V (x) >>",
            ap,
        ])).unwrap();
        let all=pdf.all_forms();
        assert_eq!(all.iter().map(|f|(f.page,f.name.as_str())).collect::<Vec<_>>(),[(0,"pick"),(1,"pick"),(1,"note")]);
        // The duplicate export spans both pages, so the single pass must still see the whole group.
        assert!(all.iter().filter(|f|f.name=="pick").all(|f|!f.editable));
        assert!(all.iter().find(|f|f.name=="note").unwrap().editable);
        for page in 0..2 {assert_eq!(pdf.forms(page),all.iter().filter(|f|f.page==page).cloned().collect::<Vec<_>>());}
    }

    #[test]
    fn hidden_widgets_are_not_offered_but_follow_saved_values() {
        let mut objects=form_objects();
        objects[9]=objects[9].replace("/Parent 14 0 R","/Parent 14 0 R /F 2 /AS /B");
        objects[8]=objects[8].replace("/Parent 14 0 R","/Parent 14 0 R /AS /Off");
        objects[13]=objects[13].replace("/V /A","/V /B");
        objects[10]=objects[10].replace("/Parent 15 0 R","/Parent 15 0 R /F 32");
        let pdf=Pdf::open(objects_pdf(&objects)).unwrap();
        let forms=pdf.forms(0);
        assert_eq!(forms,pdf.all_forms());
        assert!(forms.iter().all(|f|f.widget.obj!=10&&f.name!="city"),"Hidden and NoView widgets get no overlay: {forms:?}");
        let radio=forms.iter().find(|f|f.name=="choose").unwrap();
        assert_eq!((radio.widget.obj,&radio.value),(9,&FormValue::Selected("B".into())));
        assert!(pdf.render_editor(0,1.).is_some());
        let hidden=FormEdit {field:radio.field,widget:FormId {obj:10,generation:0},value:FormValue::Selected("B".into())};
        assert!(pdf.update_with_forms(&[],&Default::default(),&[hidden]).is_none(),"a hidden widget is not an edit target");
        let out=pdf.update_with_forms(&[],&Default::default(),&[FormEdit {field:radio.field,widget:radio.widget,value:FormValue::Selected("A".into())}]).unwrap();
        let state=|obj|with_dict(&out,obj,|d|d.get::<Name>(b"AS").map(|n|n.as_ref().to_vec()));
        assert_eq!(state(9).as_deref(),Some(&b"A"[..]));
        assert_eq!(state(10).as_deref(),Some(&b"Off"[..]),"the hidden widget of the group is switched off too");
        assert!(Pdf::open(out).unwrap().forms(0).iter().any(|f|f.widget.obj==9&&f.value==FormValue::Selected("A".into())));
    }

    #[test]
    fn choice_selection_indices_follow_the_new_value() {
        let mut objects=form_objects();
        // Raw /Opt indices count the unreadable leading item, so (bj) is 1 and (sh) 2.
        objects[14]="<< /FT /Ch /Ff 393216 /T (city) /V (bj) /I [1] /Opt [7 [(bj) (Beijing)] [(sh) (Shanghai)]] >>".into();
        let pdf=Pdf::open(objects_pdf(&objects)).unwrap();
        let choice=pdf.forms(0).into_iter().find(|f|f.name=="city").unwrap();
        let pick=|value:&str|pdf.update_with_forms(&[],&Default::default(),&[FormEdit {field:choice.field,widget:choice.widget,value:FormValue::Choice(value.into())}]).unwrap();
        let indices=|bytes:&[u8]|with_dict(bytes,15,|d|d.get::<Array>(b"I").map(|a|a.iter::<f32>().collect::<Vec<_>>()));
        let out=pick("sh");
        assert_eq!(indices(&out),Some(vec![2.]));
        assert_eq!(Pdf::open(out).unwrap().forms(0).into_iter().find(|f|f.name=="city").unwrap().value,FormValue::Choice("sh".into()));
        assert_eq!(indices(&pick("Shenzhen")),None,"a custom value selects no option");
        // Fields without /I don't gain one.
        let plain=Pdf::open(form_fixture()).unwrap();
        let choice=plain.forms(0).into_iter().find(|f|f.name=="city").unwrap();
        let out=plain.update_with_forms(&[],&Default::default(),&[FormEdit {field:choice.field,widget:choice.widget,value:FormValue::Choice("sh".into())}]).unwrap();
        assert_eq!(indices(&out),None);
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

    /// Whatever the file ended with, `%%EOF` stays alone on its line, and the
    /// update is one newline longer at most.
    #[test]
    fn an_update_starts_on_a_new_line() {
        let sample = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/artifacts/m2-sample.pdf")).unwrap();
        let bare = sample.trim_ascii_end().to_vec();
        assert!(bare.ends_with(b"%%EOF"));
        for (end, glue) in [("", "\n"), ("\n", ""), ("\r\n", ""), ("\r", ""), (" ", "\n")] {
            let bytes = [&bare, end.as_bytes()].concat();
            let ink = Anno { kind: AnnoKind::Ink(vec![vec![(20., 20.), (60., 40.), (90., 30.)]]), rects: vec![(20., 20., 70., 20.)], color: [1., 0., 0.], ..Default::default() };
            let mut out = bytes.clone();
            for round in 1..=2 {
                out = Pdf::open(out).unwrap().update(&[(0, PageEdit { annotations: vec![ink.clone()], ..Default::default() })], &Default::default()).unwrap();
                assert_eq!(Pdf::open(out.clone()).unwrap().annots(0).len(), round, "{end:?}");
            }
            assert!(out.starts_with(&bytes));
            let tail = &out[bytes.len()..];
            assert!(tail.starts_with(glue.as_bytes()) && tail[glue.len()].is_ascii_digit(), "{end:?}");
            let line_end = |b: Option<&u8>| matches!(b, None | Some(b'\n' | b'\r'));
            for at in (0..out.len() - 4).filter(|&i| i >= bare.len() && out[i..].starts_with(b"%%EOF")) {
                assert!(line_end(out.get(at - 1)) && line_end(out.get(at + 5)), "{end:?} at {at}");
            }
        }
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
