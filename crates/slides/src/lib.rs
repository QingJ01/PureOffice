//! 演示: presentations. [`Presentation::open`] reads a .pptx into slides of
//! shapes (position, geometry, fill, line, text, pictures, tables), with
//! placeholder positions and text sizes inherited from the slide layout and
//! master and theme colours resolved. Saving keeps the source package: an
//! unedited slide is copied byte for byte, and inside an edited slide every
//! shape that was not touched keeps its original XML.

pub mod geom;
pub mod ppt;
mod template;
pub mod xml;

use pureoffice_opc::{Package, REL, Rel, next_rel_id};
use std::collections::HashMap;
use xml::{El, esc, parse};

pub const EMU_PER_PT: f64 = 12700.;
const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
const SLIDE_CT: &str = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";

pub type Rgb = u32;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Anchor {
    #[default]
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub text: String,
    /// Points; None = the paragraph's default.
    pub size: Option<f32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub color: Option<Rgb>,
    /// Typeface (a:latin / a:ea); None = the theme font.
    pub font: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Para {
    pub runs: Vec<Run>,
    pub align: Align,
    pub level: u8,
    pub bullet: bool,
    /// Inherited size in points (layout / master text styles).
    pub def_size: f32,
}

impl Para {
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextBody {
    pub paras: Vec<Para>,
    pub anchor: Anchor,
    /// normAutofit font scale (1.0 = none).
    pub scale: f32,
    /// Default text colour (theme tx1 / placeholder style).
    pub color: Rgb,
}

impl TextBody {
    pub fn plain(&self) -> String {
        self.paras.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n")
    }
}

/// 渐变填充: two or more stops, an angle in degrees, linear (or radial).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gradient {
    /// (colour, position 0..1)
    pub stops: Vec<(Rgb, f32)>,
    pub angle: f32,
    pub radial: bool,
}

/// 阴影: `a:effectLst/a:outerShdw`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowSpec {
    pub color: Rgb,
    /// EMU
    pub blur: i64,
    pub dist: i64,
    /// Degrees.
    pub dir: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Shape,
    Picture,
    Table,
    Group,
    /// Charts, SmartArt, OLE, media: drawn as a frame, kept verbatim.
    Other,
}

#[derive(Clone, Debug)]
pub struct Shape {
    pub id: u32,
    pub name: String,
    pub kind: Kind,
    /// EMU.
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
    /// Degrees.
    pub rot: f32,
    pub geom: String,
    pub flip_h: bool,
    pub flip_v: bool,
    pub fill: Option<Rgb>,
    /// 渐变填充; takes precedence over `fill` when set.
    pub fill_grad: Option<Gradient>,
    /// 外阴影.
    pub shadow: Option<ShadowSpec>,
    /// 自由曲线 (`a:custGeom`): polyline in normalized frame coordinates
    /// (0..1 of the shape's box); cubic segments keep only their endpoints.
    pub path: Option<Vec<(f32, f32)>>,
    pub line: Option<(Rgb, f32)>,
    /// An arrowhead at the line's end (a:tailEnd).
    pub arrow: bool,
    pub text: Option<TextBody>,
    /// Placeholder (type, idx).
    pub ph: Option<(String, Option<u32>)>,
    /// Picture: the media part.
    pub image: Option<String>,
    /// Picture made here: its relationship id in the slide's rels.
    pub embed: Option<String>,
    pub table: Vec<Vec<TextBody>>,
    /// Column widths in EMU (`a:gridCol/@w`); empty = evenly divided.
    pub table_cols: Vec<i64>,
    pub children: Vec<Shape>,
    /// The original XML ("" for shapes made here).
    raw: String,
    pub dirty: bool,
    /// Fill, outline or geometry changed: `spPr` is written from the model.
    pub restyled: bool,
}

impl Shape {
    pub fn new(id: u32, name: &str, geom: &str, (x, y, w, h): (i64, i64, i64, i64)) -> Shape {
        Shape { id, name: name.into(), kind: Kind::Shape, x, y, w, h, rot: 0., geom: geom.into(), flip_h: false, flip_v: false, fill: None, fill_grad: None, shadow: None, path: None, line: None, arrow: false, text: None, ph: None, image: None, embed: None, table: vec![], table_cols: vec![], children: vec![], raw: String::new(), dirty: true, restyled: true }
    }

    /// A shape kept verbatim from `xml` (used for tests and for shapes the model
    /// only partly understands, e.g. 自由曲线).
    pub fn from_xml(id: u32, name: &str, xml: &str) -> Shape {
        let mut s = Shape::new(id, name, "rect", (0, 0, 1, 1));
        s.raw = xml.into();
        s.dirty = false;
        s.restyled = false;
        s
    }
}

/// 切换效果: how the next slide enters in 放映.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum TransitionKind {
    #[default]
    None,
    Fade,
    Wipe,
    Push,
}

/// 切换方向: `p:wipe/@dir` / `p:push/@dir`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Left => "l",
            Direction::Right => "r",
            Direction::Up => "u",
            Direction::Down => "d",
        }
    }
    fn parse(v: Option<&str>) -> Direction {
        match v {
            Some("r") => Direction::Right,
            Some("u") => Direction::Up,
            Some("d") => Direction::Down,
            _ => Direction::Left,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transition {
    pub kind: TransitionKind,
    /// Seconds (p:transition/@spd: slow 1.0, med 0.45, fast 0.25).
    pub speed: f32,
    pub dir: Direction,
}

impl Default for Transition {
    fn default() -> Self {
        Transition { kind: TransitionKind::None, speed: 0.45, dir: Direction::Left }
    }
}

#[derive(Clone, Debug)]
pub struct Slide {
    pub part: String,
    pub layout: Option<String>,
    pub shapes: Vec<Shape>,
    pub bg: Option<Rgb>,
    pub transition: Transition,
    pub dirty: bool,
    src: String,
    /// 备注: the notes page's body text, paragraphs joined by '\n'.
    pub notes: String,
    /// The notes changed (written on save, creating the page if needed).
    pub notes_dirty: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Theme {
    /// dk1 lt1 dk2 lt2 accent1-6 hlink folHlink.
    pub colors: HashMap<String, Rgb>,
    pub major_font: String,
    pub minor_font: String,
}

impl Theme {
    fn color(&self, name: &str) -> Option<Rgb> {
        let n = match name {
            "tx1" => "dk1",
            "bg1" => "lt1",
            "tx2" => "dk2",
            "bg2" => "lt2",
            n => n,
        };
        self.colors.get(n).copied()
    }
}

#[derive(Debug)]
pub enum Error {
    Corrupt(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Corrupt(e) => write!(f, "damaged presentation: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// What a layout or master contributes to a placeholder.
#[derive(Clone, Debug, Default)]
struct PhInfo {
    xfrm: Option<(i64, i64, i64, i64)>,
    sizes: Vec<f32>,
    aligns: Vec<Option<Align>>,
    anchor: Option<Anchor>,
}

pub struct Presentation {
    pub pkg: Package,
    pub size: (i64, i64),
    pub slides: Vec<Slide>,
    pub theme: Theme,
    main: String,
    /// Slides deleted since opening (parts to drop on save).
    removed: Vec<String>,
    order_dirty: bool,
    /// layout/master part → placeholders by key ("title", "body", "idx:3").
    phs: HashMap<String, HashMap<String, PhInfo>>,
    /// master part → (title sizes, body sizes, other sizes) by level.
    styles: HashMap<String, [Vec<f32>; 3]>,
}

fn ph_kind(t: &str) -> usize {
    match t {
        "title" | "ctrTitle" => 0,
        "body" | "subTitle" | "obj" | "" => 1,
        _ => 2,
    }
}

impl Presentation {
    /// A new 16:9 deck with one 标题幻灯片.
    pub fn new() -> Presentation {
        Presentation::open(&template::blank()).expect("built-in template")
    }

    pub fn open(bytes: &[u8]) -> Result<Presentation, Error> {
        let pkg = Package::read(bytes).map_err(|e| Error::Corrupt(e.to_string()))?;
        let main = pkg.main_part().unwrap_or_else(|| "ppt/presentation.xml".into());
        let pres = pkg.text(&main).and_then(|x| parse(&x)).ok_or_else(|| Error::Corrupt(main.clone()))?;
        let sz = pres.el("sldSz");
        let size = (sz.and_then(|s| s.int("cx")).unwrap_or(12192000), sz.and_then(|s| s.int("cy")).unwrap_or(6858000));
        let rels = pkg.rels(&main);
        let theme = rels.iter().find(|r| r.short_kind() == "theme").and_then(|r| pkg.text(&r.target)).and_then(|x| parse(&x)).map(|t| read_theme(&t)).unwrap_or_default();
        let mut p = Presentation { pkg, size, slides: vec![], theme, main, removed: vec![], order_dirty: false, phs: HashMap::new(), styles: HashMap::new() };
        let ids: Vec<String> = pres.el("sldIdLst").map(|l| l.els("sldId").filter_map(|s| s.attr("r:id").map(String::from)).collect()).unwrap_or_default();
        for id in ids {
            if let Some(r) = rels.iter().find(|r| r.id == id) {
                let slide = p.read_slide(&r.target)?;
                p.slides.push(slide);
            }
        }
        Ok(p)
    }

    fn layout_of(&self, part: &str) -> Option<String> {
        self.pkg.rels(part).into_iter().find(|r| r.short_kind() == "slideLayout").map(|r| r.target)
    }

    fn master_of(&self, layout: &str) -> Option<String> {
        self.pkg.rels(layout).into_iter().find(|r| r.short_kind() == "slideMaster").map(|r| r.target)
    }

    /// Placeholders and text styles of a layout or master, cached.
    fn load_phs(&mut self, part: &str) {
        if self.phs.contains_key(part) {
            return;
        }
        let mut map = HashMap::new();
        if let Some(root) = self.pkg.text(part).and_then(|x| parse(&x)) {
            if let Some(tree) = root.path(&["cSld", "spTree"]) {
                for sp in tree.els("sp") {
                    let Some(ph) = sp.path(&["nvSpPr", "nvPr", "ph"]) else { continue };
                    let info = PhInfo {
                        xfrm: sp.path(&["spPr", "xfrm"]).and_then(xfrm),
                        sizes: sp.path(&["txBody", "lstStyle"]).map(lvl_sizes).unwrap_or_default(),
                        aligns: sp.path(&["txBody", "lstStyle"]).map(lvl_aligns).unwrap_or_default(),
                        anchor: sp.path(&["txBody", "bodyPr"]).and_then(|b| b.attr("anchor")).map(anchor),
                    };
                    let t = ph.attr("type").unwrap_or("").to_string();
                    if let Some(idx) = ph.attr("idx") {
                        map.entry(format!("idx:{idx}")).or_insert(info.clone());
                    }
                    map.entry(if t.is_empty() { "body".into() } else { t }).or_insert(info);
                }
            }
            if let Some(tx) = root.el("txStyles") {
                let s = |n: &str| tx.el(n).map(lvl_sizes).unwrap_or_default();
                self.styles.insert(part.to_string(), [s("titleStyle"), s("bodyStyle"), s("otherStyle")]);
            }
        }
        self.phs.insert(part.to_string(), map);
    }

    fn read_slide(&mut self, part: &str) -> Result<Slide, Error> {
        let src = self.pkg.text(part).ok_or_else(|| Error::Corrupt(part.into()))?;
        let root = parse(&src).ok_or_else(|| Error::Corrupt(part.into()))?;
        let layout = self.layout_of(part);
        let master = layout.as_deref().and_then(|l| self.master_of(l));
        for p in [&layout, &master].into_iter().flatten() {
            self.load_phs(p);
        }
        let ctx = Ctx { theme: &self.theme, layout: layout.as_ref().and_then(|l| self.phs.get(l)), master: master.as_ref().and_then(|m| self.phs.get(m)), styles: master.as_ref().and_then(|m| self.styles.get(m)), rels: self.pkg.rels(part) };
        let bg = root.path(&["cSld", "bg", "bgPr"]).and_then(|b| fill(b, &self.theme));
        let shapes = root.path(&["cSld", "spTree"]).map(|t| t.kids.iter().filter_map(|k| read_shape(k, &src, &ctx)).collect()).unwrap_or_default();
        let transition = read_transition(&root);
        let notes = self.pkg.rels(part).into_iter().find(|r| r.short_kind() == "notesSlide").and_then(|r| self.pkg.text(&r.target)).and_then(|x| parse(&x).and_then(|n| notes_body(&n).map(|b| b.els("p").map(|p| p.find_all_text()).collect::<Vec<_>>().join("\n")))).unwrap_or_default();
        Ok(Slide { part: part.into(), layout, shapes, bg, transition, dirty: false, src, notes, notes_dirty: false })
    }

    /// Effective background of slide `ix` (slide, then layout and master, else white).
    pub fn background(&self, ix: usize) -> Rgb {
        let s = &self.slides[ix];
        if let Some(c) = s.bg {
            return c;
        }
        let from = |part: &str| self.pkg.text(part).and_then(|x| parse(&x)).and_then(|r| r.path(&["cSld", "bg", "bgPr"]).and_then(|b| fill(b, &self.theme)));
        let layout = s.layout.clone();
        let master = layout.as_deref().and_then(|l| self.master_of(l));
        layout.as_deref().and_then(from).or_else(|| master.as_deref().and_then(from)).unwrap_or(0xFFFFFF)
    }

    /// The bytes of an image part (pictures).
    pub fn media(&self, part: &str) -> Option<&[u8]> {
        self.pkg.get(part)
    }

    /// Layout parts available for new slides, with their names.
    /// Change the slide size (EMU), in the model and presentation.xml.
    pub fn set_size(&mut self, w: i64, h: i64) {
        self.size = (w, h);
        if let Some(x) = self.pkg.text(&self.main)
            && let (Some(a), Some(b)) = (x.find("<p:sldSz"), x.find("<p:sldSz").and_then(|a| x[a..].find("/>").map(|e| a + e + 2)))
        {
            let out = format!(r#"{}<p:sldSz cx="{w}" cy="{h}"/>{}"#, &x[..a], &x[b..]);
            self.pkg.put(&self.main, out, None);
        }
    }

    pub fn layouts(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        let masters: Vec<String> = self.pkg.rels(&self.main).into_iter().filter(|r| r.short_kind() == "slideMaster").map(|r| r.target).collect();
        for m in masters {
            for r in self.pkg.rels(&m).into_iter().filter(|r| r.short_kind() == "slideLayout") {
                let name = self.pkg.text(&r.target).and_then(|x| parse(&x)).and_then(|e| e.el("cSld").and_then(|c| c.attr("name")).map(String::from)).unwrap_or_default();
                out.push((r.target, name));
            }
        }
        out
    }

    /// Insert a slide after `after` (None = at the end) using `layout`: its
    /// title and body placeholders become empty text shapes.
    pub fn add_slide(&mut self, after: Option<usize>, layout: Option<&str>) -> usize {
        let layouts = self.layouts();
        let layout = layout.map(String::from).or_else(|| layouts.iter().find(|l| l.1.contains("Title and Content") || l.1.contains("标题和内容")).or(layouts.get(1)).or(layouts.first()).map(|l| l.0.clone()));
        let part = self.pkg.free_name("ppt/slides", "slide", "xml");
        let mut tree = String::new();
        if let Some(l) = layout.as_deref().and_then(|l| self.pkg.text(l)).and_then(|x| parse(&x)) {
            let mut id = 2;
            for sp in l.path(&["cSld", "spTree"]).map(|t| t.els("sp").collect::<Vec<_>>()).unwrap_or_default() {
                let Some(ph) = sp.path(&["nvSpPr", "nvPr", "ph"]) else { continue };
                let t = ph.attr("type").unwrap_or("body");
                if !matches!(t, "title" | "ctrTitle" | "body" | "subTitle" | "obj") {
                    continue;
                }
                let idx = ph.attr("idx").map(|i| format!(r#" idx="{i}""#)).unwrap_or_default();
                let ty = if t == "body" && idx.is_empty() { String::new() } else { format!(r#" type="{t}""#) };
                let ty = if t == "obj" || t == "body" { ty.replace(r#" type="obj""#, "").replace(r#" type="body""#, "") } else { ty };
                tree.push_str(&format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph{ty}{idx}/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="zh-CN"/></a:p></p:txBody></p:sp>"#, esc(sp.path(&["nvSpPr", "cNvPr"]).and_then(|c| c.attr("name")).unwrap_or("Placeholder"))));
                id += 1;
            }
        }
        let xml = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{}<p:sld {NS}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{tree}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#, "\n");
        self.pkg.put(&part, xml, Some(SLIDE_CT));
        if let Some(l) = &layout {
            self.pkg.set_rels(&part, &[Rel { id: "rId1".into(), kind: format!("{REL}/slideLayout"), target: l.clone(), external: false }]);
        }
        let slide = self.read_slide(&part).expect("generated slide");
        let at = after.map(|a| a + 1).unwrap_or(self.slides.len()).min(self.slides.len());
        self.slides.insert(at, slide);
        self.order_dirty = true;
        at
    }

    pub fn delete_slide(&mut self, ix: usize) {
        if ix < self.slides.len() && self.slides.len() > 1 {
            let s = self.slides.remove(ix);
            self.removed.push(s.part);
            self.order_dirty = true;
        }
    }

    pub fn move_slide(&mut self, from: usize, to: usize) {
        if from < self.slides.len() && to < self.slides.len() && from != to {
            let s = self.slides.remove(from);
            self.slides.insert(to, s);
            self.order_dirty = true;
        }
    }

    /// A copy of slide `ix` right after it.
    pub fn duplicate_slide(&mut self, ix: usize) -> usize {
        let Some(s) = self.slides.get(ix).cloned() else { return ix };
        let part = self.pkg.free_name("ppt/slides", "slide", "xml");
        let bytes = self.pkg.get(&s.part).map(|b| b.to_vec()).unwrap_or_default();
        self.pkg.put(&part, bytes, Some(SLIDE_CT));
        let rels = self.pkg.rels(&s.part);
        self.pkg.set_rels(&part, &rels.into_iter().filter(|r| r.short_kind() != "notesSlide").collect::<Vec<_>>());
        let mut copy = s;
        copy.part = part;
        copy.notes_dirty = !copy.notes.is_empty();
        self.slides.insert(ix + 1, copy);
        self.order_dirty = true;
        ix + 1
    }

    /// Add an image part for slide `ix`; returns its part name.
    pub fn add_image(&mut self, ix: usize, bytes: Vec<u8>, ext: &str) -> (String, String) {
        let ext = ext.to_ascii_lowercase();
        let ct = match ext.as_str() { "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "bmp" => "image/bmp", _ => "application/octet-stream" };
        self.pkg.default_type(&ext, ct);
        let part = self.pkg.free_name("ppt/media", "image", &ext);
        self.pkg.put(&part, bytes, None);
        let sp = self.slides[ix].part.clone();
        let mut rels = self.pkg.rels(&sp);
        let id = next_rel_id(&rels);
        rels.push(Rel { id: id.clone(), kind: format!("{REL}/image"), target: part.clone(), external: false });
        self.pkg.set_rels(&sp, &rels);
        (part, id)
    }

    pub fn next_shape_id(&self, ix: usize) -> u32 {
        fn max(v: &[Shape]) -> u32 {
            v.iter().map(|s| s.id.max(max(&s.children))).max().unwrap_or(1)
        }
        max(&self.slides[ix].shapes) + 1
    }

    pub fn save(&mut self) -> Vec<u8> {
        for i in 0..self.slides.len() {
            if self.slides[i].notes_dirty {
                self.write_notes(i);
                self.slides[i].notes_dirty = false;
            }
        }
        for s in &mut self.slides {
            if !s.dirty {
                continue;
            }
            let xml = write_slide(s, &self.pkg);
            self.pkg.put(&s.part, xml.clone(), Some(SLIDE_CT));
            s.src = xml;
            for sh in &mut s.shapes {
                sh.dirty = false;
            }
            s.dirty = false;
        }
        if self.order_dirty {
            self.write_order();
            self.order_dirty = false;
        }
        self.pkg.write()
    }

    /// Write slide `ix`'s notes: replace the body text of its notes page,
    /// or create the page (and a notes master when the deck has none).
    fn write_notes(&mut self, ix: usize) {
        let part = self.slides[ix].part.clone();
        let paras: String = self.slides[ix].notes.split('\n').map(|l| if l.is_empty() { r#"<a:p><a:endParaRPr lang="zh-CN"/></a:p>"#.to_string() } else { format!(r#"<a:p><a:r><a:rPr lang="zh-CN"/><a:t>{}</a:t></a:r></a:p>"#, esc(l)) }).collect();
        let body = format!(r#"<p:txBody><a:bodyPr/><a:lstStyle/>{paras}</p:txBody>"#);
        let mut rels = self.pkg.rels(&part);
        if let Some(np) = rels.iter().find(|r| r.short_kind() == "notesSlide").map(|r| r.target.clone())
            && let Some(x) = self.pkg.text(&np)
            && let Some(root) = parse(&x)
            && let Some(sp) = notes_body_sp(&root)
        {
            let new = match sp.el("txBody") {
                Some(tb) => format!("{}{body}{}", &x[..tb.span.0], &x[tb.span.1..]),
                None => {
                    let close = x[..sp.span.1].rfind("</").unwrap_or(sp.span.1);
                    format!("{}{body}{}", &x[..close], &x[close..])
                }
            };
            self.pkg.put(&np, new, None);
            return;
        }
        if self.slides[ix].notes.is_empty() {
            return;
        }
        let master = self.notes_master();
        let np = self.pkg.free_name("ppt/notesSlides", "notesSlide", "xml");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{}<p:notes {NS}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id="2" name="Slide Image Placeholder 1"/><p:cNvSpPr><a:spLocks noGrp="1" noRot="1" noChangeAspect="1"/></p:cNvSpPr><p:nvPr><p:ph type="sldImg"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp><p:sp><p:nvSpPr><p:cNvPr id="3" name="Notes Placeholder 2"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:spPr/>{body}</p:sp></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>"#,
            "\n"
        );
        self.pkg.put(&np, xml, Some("application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"));
        self.pkg.set_rels(&np, &[Rel { id: "rId1".into(), kind: format!("{REL}/notesMaster"), target: master, external: false }, Rel { id: "rId2".into(), kind: format!("{REL}/slide"), target: part.clone(), external: false }]);
        let id = next_rel_id(&rels);
        rels.push(Rel { id, kind: format!("{REL}/notesSlide"), target: np, external: false });
        self.pkg.set_rels(&part, &rels);
    }

    /// The deck's notes master, created (with its own theme copy) if missing.
    fn notes_master(&mut self) -> String {
        let mut rels = self.pkg.rels(&self.main);
        if let Some(r) = rels.iter().find(|r| r.short_kind() == "notesMaster") {
            return r.target.clone();
        }
        let part = self.pkg.free_name("ppt/notesMasters", "notesMaster", "xml");
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{}<p:notesMaster {NS}><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id="2" name="Slide Image Placeholder 1"/><p:cNvSpPr><a:spLocks noGrp="1" noRot="1" noChangeAspect="1"/></p:cNvSpPr><p:nvPr><p:ph type="sldImg" idx="2"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="685800" y="1143000"/><a:ext cx="5486400" cy="3086100"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln w="12700"><a:solidFill><a:prstClr val="black"/></a:solidFill></a:ln></p:spPr></p:sp><p:sp><p:nvSpPr><p:cNvPr id="3" name="Notes Placeholder 2"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="body" sz="quarter" idx="3"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="685800" y="4400550"/><a:ext cx="5486400" cy="3600450"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="zh-CN"/><a:t>单击此处编辑母版文本样式</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:notesStyle><a:lvl1pPr marL="0" algn="l" defTabSz="914400" rtl="0" eaLnBrk="1" latinLnBrk="0" hangingPunct="1"><a:defRPr sz="1200" kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/><a:cs typeface="+mn-cs"/></a:defRPr></a:lvl1pPr></p:notesStyle></p:notesMaster>"#,
            "\n"
        );
        self.pkg.put(&part, xml, Some("application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml"));
        // The notes master gets its own theme part (PowerPoint expects one per master).
        let theme_src = rels.iter().find(|r| r.short_kind() == "theme").and_then(|r| self.pkg.get(&r.target).map(|b| b.to_vec()));
        if let Some(t) = theme_src {
            let tp = self.pkg.free_name("ppt/theme", "theme", "xml");
            self.pkg.put(&tp, t, Some("application/vnd.openxmlformats-officedocument.theme+xml"));
            self.pkg.set_rels(&part, &[Rel { id: "rId1".into(), kind: format!("{REL}/theme"), target: tp, external: false }]);
        }
        let id = next_rel_id(&rels);
        rels.push(Rel { id: id.clone(), kind: format!("{REL}/notesMaster"), target: part.clone(), external: false });
        self.pkg.set_rels(&self.main, &rels);
        if let Some(x) = self.pkg.text(&self.main) {
            let list = format!(r#"<p:notesMasterIdLst><p:notesMasterId r:id="{id}"/></p:notesMasterIdLst>"#);
            let at = x.find("</p:sldMasterIdLst>").map(|i| i + "</p:sldMasterIdLst>".len()).unwrap_or_else(|| x.find("<p:sldIdLst").or_else(|| x.find("<p:sldSz")).unwrap_or(x.len()));
            self.pkg.put(&self.main, format!("{}{list}{}", &x[..at], &x[at..]), None);
        }
        part
    }

    /// presentation.xml's slide list and rels after adds, moves, deletes.
    fn write_order(&mut self) {
        for part in std::mem::take(&mut self.removed) {
            if self.slides.iter().any(|s| s.part == part) {
                continue;
            }
            // Its notes page points back at it: drop that too.
            for n in self.pkg.rels(&part).into_iter().filter(|r| r.short_kind() == "notesSlide") {
                self.pkg.remove(&n.target);
                self.pkg.remove(&pureoffice_opc::rels_name(&n.target));
            }
            self.pkg.remove(&part);
            self.pkg.remove(&pureoffice_opc::rels_name(&part));
        }
        let mut rels: Vec<Rel> = self.pkg.rels(&self.main).into_iter().filter(|r| r.short_kind() != "slide").collect();
        let mut list = String::from("<p:sldIdLst>");
        for (i, s) in self.slides.iter().enumerate() {
            let id = next_rel_id(&rels);
            rels.push(Rel { id: id.clone(), kind: format!("{REL}/slide"), target: s.part.clone(), external: false });
            list.push_str(&format!(r#"<p:sldId id="{}" r:id="{id}"/>"#, 256 + i));
        }
        list.push_str("</p:sldIdLst>");
        self.pkg.set_rels(&self.main, &rels);
        if let Some(x) = self.pkg.text(&self.main) {
            let out = match (x.find("<p:sldIdLst"), x.find("</p:sldIdLst>"), x.find("<p:sldIdLst/>")) {
                (_, _, Some(a)) => format!("{}{list}{}", &x[..a], &x[a + "<p:sldIdLst/>".len()..]),
                (Some(a), Some(b), _) => format!("{}{list}{}", &x[..a], &x[b + "</p:sldIdLst>".len()..]),
                _ => {
                    let at = x.find("<p:sldSz").unwrap_or(x.len());
                    format!("{}{list}{}", &x[..at], &x[at..])
                }
            };
            self.pkg.put(&self.main, out, None);
        }
    }
}

impl Default for Presentation {
    fn default() -> Self {
        Presentation::new()
    }
}

struct Ctx<'a> {
    theme: &'a Theme,
    layout: Option<&'a HashMap<String, PhInfo>>,
    master: Option<&'a HashMap<String, PhInfo>>,
    styles: Option<&'a [Vec<f32>; 3]>,
    rels: Vec<Rel>,
}

impl Ctx<'_> {
    fn ph(&self, t: &str, idx: Option<u32>) -> Vec<&PhInfo> {
        let keys: Vec<String> = idx.map(|i| format!("idx:{i}")).into_iter().chain([if t.is_empty() { "body".to_string() } else { t.to_string() }]).collect();
        let alt = match t { "ctrTitle" => Some("title"), "subTitle" | "obj" => Some("body"), _ => None };
        let mut out = vec![];
        for map in [self.layout, self.master].into_iter().flatten() {
            if let Some(i) = keys.iter().find_map(|k| map.get(k)).or_else(|| alt.and_then(|a| map.get(a))) {
                out.push(i);
            }
        }
        out
    }
}

/// A notes page's body placeholder (the speaker notes).
fn notes_body_sp(root: &El) -> Option<&El> {
    root.path(&["cSld", "spTree"])?.els("sp").find(|sp| sp.path(&["nvSpPr", "nvPr", "ph"]).is_some_and(|p| p.attr("type") == Some("body")))
}

fn notes_body(root: &El) -> Option<&El> {
    notes_body_sp(root)?.el("txBody")
}

fn xfrm(x: &El) -> Option<(i64, i64, i64, i64)> {
    let off = x.el("off")?;
    let ext = x.el("ext")?;
    Some((off.int("x")?, off.int("y")?, ext.int("cx")?, ext.int("cy")?))
}

fn anchor(v: &str) -> Anchor {
    match v {
        "ctr" => Anchor::Middle,
        "b" => Anchor::Bottom,
        _ => Anchor::Top,
    }
}

/// `a:lvl1pPr/a:defRPr@sz` … for levels 1–9 (points; 0 = unset).
fn lvl_sizes(e: &El) -> Vec<f32> {
    (1..=9).map(|l| e.el(&format!("lvl{l}pPr")).and_then(|p| p.el("defRPr")).and_then(|r| r.int("sz")).map(|s| s as f32 / 100.).unwrap_or(0.)).collect()
}

fn align_of(v: &str) -> Align {
    match v { "ctr" => Align::Center, "r" => Align::Right, "just" | "dist" => Align::Justify, _ => Align::Left }
}

/// `a:lvlNpPr@algn` for levels 1–9.
fn lvl_aligns(e: &El) -> Vec<Option<Align>> {
    (1..=9).map(|l| e.el(&format!("lvl{l}pPr")).and_then(|p| p.attr("algn")).map(align_of)).collect()
}

fn read_theme(t: &El) -> Theme {
    let mut th = Theme::default();
    if let Some(cs) = t.path(&["themeElements", "clrScheme"]) {
        for k in &cs.kids {
            let v = k.el("srgbClr").and_then(|c| c.attr("val")).or_else(|| k.el("sysClr").and_then(|c| c.attr("lastClr")));
            if let Some(v) = v.and_then(|v| u32::from_str_radix(v, 16).ok()) {
                th.colors.insert(k.local().to_string(), v);
            }
        }
    }
    if let Some(fs) = t.path(&["themeElements", "fontScheme"]) {
        let f = |n: &str| fs.el(n).and_then(|m| m.el("ea").and_then(|e| e.attr("typeface")).filter(|s| !s.is_empty()).or_else(|| m.el("latin").and_then(|e| e.attr("typeface")))).unwrap_or("").to_string();
        th.major_font = f("majorFont");
        th.minor_font = f("minorFont");
    }
    th
}

/// A colour element (`srgbClr`, `schemeClr`, `sysClr`, `prstClr`) with
/// lumMod/lumOff applied.
fn color(e: &El, th: &Theme) -> Option<Rgb> {
    let (base, mods) = if let Some(c) = e.el("srgbClr") {
        (u32::from_str_radix(c.attr("val")?, 16).ok()?, c)
    } else if let Some(c) = e.el("schemeClr") {
        (th.color(c.attr("val")?)?, c)
    } else if let Some(c) = e.el("sysClr") {
        (u32::from_str_radix(c.attr("lastClr").unwrap_or("000000"), 16).ok()?, c)
    } else {
        let c = e.el("prstClr")?;
        (match c.attr("val")? { "white" => 0xFFFFFF, "red" => 0xFF0000, "blue" => 0x0000FF, "green" => 0x00FF00, _ => 0 }, c)
    };
    let m = |n: &str| mods.el(n).and_then(|x| x.int("val")).map(|v| v as f32 / 100000.);
    let (lm, lo) = (m("lumMod"), m("lumOff"));
    if lm.is_none() && lo.is_none() {
        return Some(base);
    }
    let ch = |s: u32| ((base >> s) & 0xFF) as f32 / 255.;
    let (r, g, b) = (ch(16), ch(8), ch(0));
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let l = (l * lm.unwrap_or(1.) + lo.unwrap_or(0.)).clamp(0., 1.);
    let (r, g, b) = hsl_to_rgb(h, s, l);
    Some(((r * 255.).round() as u32) << 16 | ((g * 255.).round() as u32) << 8 | (b * 255.).round() as u32)
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let l = (mx + mn) / 2.;
    if mx == mn {
        return (0., 0., l);
    }
    let d = mx - mn;
    let s = if l > 0.5 { d / (2. - mx - mn) } else { d / (mx + mn) };
    let h = if mx == r { (g - b) / d + if g < b { 6. } else { 0. } } else if mx == g { (b - r) / d + 2. } else { (r - g) / d + 4. };
    (h / 6., s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s == 0. {
        return (l, l, l);
    }
    let q = if l < 0.5 { l * (1. + s) } else { l + s - l * s };
    let p = 2. * l - q;
    let f = |t: f32| {
        let t = t.rem_euclid(1.);
        if t < 1. / 6. { p + (q - p) * 6. * t } else if t < 0.5 { q } else if t < 2. / 3. { p + (q - p) * (2. / 3. - t) * 6. } else { p }
    };
    (f(h + 1. / 3.), f(h), f(h - 1. / 3.))
}

/// A `solidFill` under `e` (None for noFill / gradients we don't model).
fn fill(e: &El, th: &Theme) -> Option<Rgb> {
    e.el("solidFill").and_then(|f| color(f, th)).or_else(|| e.el("gradFill").and_then(|g| g.find("gs")).and_then(|gs| color(gs, th)))
}

fn read_text(tb: &El, ctx: &Ctx, ph: Option<(&str, Option<u32>)>, style_color: Option<Rgb>) -> TextBody {
    let infos = ph.map(|(t, i)| ctx.ph(t, i)).unwrap_or_default();
    let body = tb.el("bodyPr");
    let anchor = body.and_then(|b| b.attr("anchor")).map(anchor).or_else(|| infos.iter().find_map(|i| i.anchor)).unwrap_or(if ph.is_some_and(|p| ph_kind(p.0) == 0) { Anchor::Middle } else { Anchor::Top });
    let scale = body.and_then(|b| b.el("normAutofit")).and_then(|n| n.int("fontScale")).map(|v| v as f32 / 100000.).unwrap_or(1.);
    let kind = ph.map(|p| ph_kind(p.0)).unwrap_or(2);
    let own = tb.el("lstStyle").map(lvl_sizes).unwrap_or_default();
    let size_at = |lvl: usize| -> f32 {
        let from = |v: &Vec<f32>| v.get(lvl).copied().filter(|s| *s > 0.);
        from(&own).or_else(|| infos.iter().find_map(|i| from(&i.sizes))).or_else(|| ctx.styles.and_then(|s| from(&s[kind]))).unwrap_or(match (kind, ph.is_some()) { (0, _) => 44., (1, true) => [28., 24., 20., 18., 18.][lvl.min(4)], _ => 18. })
    };
    let paras = tb
        .els("p")
        .map(|p| {
            let ppr = p.el("pPr");
            let level = ppr.and_then(|x| x.int("lvl")).unwrap_or(0).clamp(0, 8) as u8;
            let own_align = tb.el("lstStyle").map(lvl_aligns).and_then(|v| v.get(level as usize).copied().flatten());
            let align = ppr.and_then(|x| x.attr("algn")).map(align_of).or(own_align).or_else(|| infos.iter().find_map(|i| i.aligns.get(level as usize).copied().flatten())).unwrap_or_default();
            let bullet = ppr.is_some_and(|x| x.el("buChar").is_some() || x.el("buAutoNum").is_some()) || (kind == 1 && ph.is_some_and(|p| p.0 == "body" || p.0.is_empty() || p.0 == "obj") && !ppr.is_some_and(|x| x.el("buNone").is_some()));
            let runs = p
                .kids
                .iter()
                .filter_map(|r| match r.local() {
                    "r" | "fld" => {
                        let rp = r.el("rPr");
                        Some(Run {
                            text: r.el("t").map(|t| t.text.clone()).unwrap_or_default(),
                            size: rp.and_then(|x| x.int("sz")).map(|s| s as f32 / 100.),
                            bold: rp.and_then(|x| x.attr("b")).is_some_and(|v| v == "1" || v == "true"),
                            italic: rp.and_then(|x| x.attr("i")).is_some_and(|v| v == "1" || v == "true"),
                            underline: rp.and_then(|x| x.attr("u")).is_some_and(|v| v != "none"),
                            color: rp.and_then(|x| fill(x, ctx.theme)),
                            font: rp.and_then(|x| x.el("ea").or_else(|| x.el("latin"))).and_then(|f| f.attr("typeface")).filter(|t| !t.starts_with('+')).map(str::to_string),
                        })
                    }
                    "br" => Some(Run { text: "\n".into(), ..Default::default() }),
                    _ => None,
                })
                .collect();
            Para { runs, align, level, bullet, def_size: size_at(level as usize) }
        })
        .collect();
    TextBody { paras, anchor, scale, color: style_color.or_else(|| ctx.theme.color("tx1")).unwrap_or(0) }
}

/// `a:custGeom` → polyline points normalized to the shape's frame.
fn read_cust_geom(sppr: Option<&El>) -> Option<Vec<(f32, f32)>> {
    let path = sppr?.el("custGeom")?.path(&["pathLst", "path"])?;
    let w = path.int("w").unwrap_or(1).max(1) as f32;
    let h = path.int("h").unwrap_or(1).max(1) as f32;
    let mut pts: Vec<(f32, f32)> = vec![];
    let push = |e: &El, pts: &mut Vec<(f32, f32)>| {
        if let Some(p) = e.el("pt") {
            let x = p.int("x").unwrap_or(0) as f32 / w;
            let y = p.int("y").unwrap_or(0) as f32 / h;
            pts.push((x, y));
        }
    };
    for k in &path.kids {
        match k.local() {
            "moveTo" | "lnTo" | "cubicBezTo" | "quadBezTo" => push(k, &mut pts),
            "close" => {
                if let Some(first) = pts.first().copied() {
                    pts.push(first);
                }
            }
            _ => {}
        }
    }
    (pts.len() >= 2).then_some(pts)
}

/// `a:gradFill` → Gradient (stops + linear angle / radial flag).
fn read_grad(sppr: Option<&El>, theme: &Theme) -> Option<Gradient> {
    let g = sppr?.el("gradFill")?;
    let stops: Vec<(Rgb, f32)> = g
        .el("gsLst")
        .map(|l| {
            l.els("gs")
                .filter_map(|gs| {
                    let pos = gs.int("pos").map(|p| p as f32 / 100000.).unwrap_or(0.);
                    color(gs, theme).map(|c| (c, pos))
                })
                .collect()
        })
        .unwrap_or_default();
    if stops.is_empty() {
        return None;
    }
    let angle = g.el("lin").and_then(|l| l.int("ang")).map(|a| a as f32 / 60000.).unwrap_or(0.);
    Some(Gradient { stops, angle, radial: g.el("path").is_some() })
}

/// `a:effectLst/a:outerShdw` → ShadowSpec.
fn read_shadow(sppr: Option<&El>, theme: &Theme) -> Option<ShadowSpec> {
    let sh = sppr?.el("effectLst")?.el("outerShdw")?;
    let color = sh.el("srgbClr").and_then(|c| c.attr("val")).and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(0);
    let _ = theme;
    Some(ShadowSpec {
        color,
        blur: sh.int("blurRad").unwrap_or(0),
        dist: sh.int("dist").unwrap_or(0),
        dir: sh.int("dir").map(|d| d as f32 / 60000.).unwrap_or(45.),
    })
}

fn read_shape(e: &El, src: &str, ctx: &Ctx) -> Option<Shape> {
    let raw = src.get(e.span.0..e.span.1).unwrap_or("").to_string();
    let nv = e.kids.iter().find(|k| k.local().starts_with("nv"));
    let c = nv.and_then(|n| n.el("cNvPr"));
    let id = c.and_then(|c| c.int("id")).unwrap_or(0) as u32;
    let name = c.and_then(|c| c.attr("name")).unwrap_or("").to_string();
    let ph = nv.and_then(|n| n.path(&["nvPr", "ph"])).map(|p| (p.attr("type").unwrap_or("").to_string(), p.attr("idx").and_then(|i| i.parse().ok())));
    let sppr = e.el("spPr").or_else(|| e.el("grpSpPr"));
    let own_xfrm = sppr.and_then(|s| s.el("xfrm")).or_else(|| e.el("xfrm"));
    let inherited = ph.as_ref().and_then(|(t, i)| ctx.ph(t, *i).into_iter().find_map(|p| p.xfrm));
    let (x, y, w, h) = own_xfrm.and_then(xfrm).or(inherited).unwrap_or((0, 0, 0, 0));
    let rot = own_xfrm.and_then(|x| x.int("rot")).map(|r| r as f32 / 60000.).unwrap_or(0.);
    let style = e.el("style");
    let style_fill = style.and_then(|s| s.el("fillRef")).and_then(|f| color(f, ctx.theme)).filter(|_| e.local() == "sp");
    let style_line = style.and_then(|s| s.el("lnRef")).filter(|l| l.int("idx").unwrap_or(0) > 0).and_then(|l| color(l, ctx.theme));
    let style_text = style.and_then(|s| s.el("fontRef")).and_then(|f| color(f, ctx.theme));
    let no_fill = sppr.is_some_and(|s| s.el("noFill").is_some());
    let fill_c = if no_fill { None } else { sppr.and_then(|s| fill(s, ctx.theme)).or(style_fill) };
    let ln = sppr.and_then(|s| s.el("ln"));
    let line = if ln.is_some_and(|l| l.el("noFill").is_some()) { None } else { ln.and_then(|l| fill(l, ctx.theme)).or(style_line).map(|c| (c, ln.and_then(|l| l.int("w")).map(|w| w as f32 / EMU_PER_PT as f32).unwrap_or(0.75))) };
    let geom = sppr.and_then(|s| s.el("prstGeom")).and_then(|g| g.attr("prst")).unwrap_or(if sppr.is_some_and(|s| s.el("custGeom").is_some()) { "custom" } else { "rect" }).to_string();
    let flag = |a: &str| own_xfrm.and_then(|x| x.attr(a)).is_some_and(|v| v == "1" || v == "true");
    let (flip_h, flip_v) = (flag("flipH"), flag("flipV"));
    let arrow = ln.and_then(|l| l.el("tailEnd")).and_then(|t| t.attr("type")).is_some_and(|t| t != "none");
    let mut s = Shape { id, name, kind: Kind::Shape, x, y, w, h, rot, geom, flip_h, flip_v, fill: fill_c, fill_grad: read_grad(sppr, ctx.theme), shadow: read_shadow(sppr, ctx.theme), path: None, line, arrow, text: None, ph: ph.clone(), image: None, embed: None, table: vec![], table_cols: vec![], children: vec![], raw, dirty: false, restyled: false };
    match e.local() {
        "sp" | "cxnSp" => {
            s.text = e.el("txBody").map(|t| read_text(t, ctx, ph.as_ref().map(|(a, b)| (a.as_str(), *b)), style_text));
            s.path = read_cust_geom(sppr);
        }
        "pic" => {
            s.kind = Kind::Picture;
            let rid = e.find("blip").and_then(|b| b.attr("r:embed"));
            s.image = rid.and_then(|r| ctx.rels.iter().find(|x| x.id == r)).map(|r| r.target.clone());
        }
        "graphicFrame" => {
            if let Some(tbl) = e.find("tbl") {
                s.kind = Kind::Table;
                s.table = tbl.els("tr").map(|tr| tr.els("tc").map(|tc| tc.el("txBody").map(|t| read_text(t, ctx, None, None)).unwrap_or_default()).collect()).collect();
                s.table_cols = tbl.el("tblGrid").map(|g| g.els("gridCol").filter_map(|c| c.int("w")).collect()).unwrap_or_default();
            } else {
                s.kind = Kind::Other;
            }
        }
        "grpSp" => {
            s.kind = Kind::Group;
            // Children are placed in the group's child frame; map them out.
            let g = e.path(&["grpSpPr", "xfrm"]);
            let (cx0, cy0) = g.and_then(|g| g.el("chOff")).map(|o| (o.int("x").unwrap_or(0), o.int("y").unwrap_or(0))).unwrap_or((x, y));
            let (cw, ch) = g.and_then(|g| g.el("chExt")).map(|o| (o.int("cx").unwrap_or(w), o.int("cy").unwrap_or(h))).unwrap_or((w, h));
            let (sx, sy) = (if cw > 0 { w as f64 / cw as f64 } else { 1. }, if ch > 0 { h as f64 / ch as f64 } else { 1. });
            s.children = e
                .kids
                .iter()
                .filter_map(|k| read_shape(k, src, ctx))
                .map(|mut c| {
                    c.x = x + ((c.x - cx0) as f64 * sx) as i64;
                    c.y = y + ((c.y - cy0) as f64 * sy) as i64;
                    c.w = (c.w as f64 * sx) as i64;
                    c.h = (c.h as f64 * sy) as i64;
                    c
                })
                .collect();
        }
        "AlternateContent" => {
            let inner = e.find("Choice").or_else(|| e.find("Fallback"))?.kids.first()?;
            let mut s2 = read_shape(inner, src, ctx)?;
            s2.raw = s.raw;
            return Some(s2);
        }
        _ => return None,
    }
    Some(s)
}

// ---- writing

fn write_slide(s: &Slide, _pkg: &Package) -> String {
    let src = &s.src;
    let Some(root) = parse(src) else { return src.clone() };
    let Some(tree) = root.path(&["cSld", "spTree"]) else { return src.clone() };
    let mut out = String::new();
    // Up to and including the `<p:spTree>` start tag.
    let open_end = tree.span.0 + src[tree.span.0..].find('>').map(|i| i + 1).unwrap_or(0);
    out.push_str(&src[..open_end]);
    // nvGrpSpPr / grpSpPr / extLst stay; shapes come from the model.
    for k in &tree.kids {
        if matches!(k.local(), "nvGrpSpPr" | "grpSpPr") {
            out.push_str(&src[k.span.0..k.span.1]);
        }
    }
    for sh in &s.shapes {
        out.push_str(&shape_xml(sh));
    }
    for k in tree.kids.iter().filter(|k| k.local() == "extLst") {
        out.push_str(&src[k.span.0..k.span.1]);
    }
    let close = src[..tree.span.1].rfind("</").unwrap_or(tree.span.1);
    out.push_str(&src[close..]);
    apply_transition(&mut out, s.transition);
    out
}

fn read_transition(root: &El) -> Transition {
    let Some(t) = root.el("transition") else { return Transition::default() };
    let speed = match t.attr("spd") {
        Some("slow") => 1.0,
        Some("fast") => 0.25,
        _ => 0.45,
    };
    let (kind, dir) = if t.el("fade").is_some() {
        (TransitionKind::Fade, Direction::Left)
    } else if let Some(w) = t.el("wipe") {
        (TransitionKind::Wipe, Direction::parse(w.attr("dir")))
    } else if let Some(p) = t.el("push") {
        (TransitionKind::Push, Direction::parse(p.attr("dir")))
    } else {
        (TransitionKind::None, Direction::Left)
    };
    Transition { kind, speed, dir }
}

fn transition_xml(t: Transition) -> String {
    let spd = if t.speed >= 0.8 { "slow" } else if t.speed <= 0.3 { "fast" } else { "med" };
    match t.kind {
        TransitionKind::None => String::new(),
        TransitionKind::Fade => format!(r#"<p:transition spd="{spd}"><p:fade/></p:transition>"#),
        TransitionKind::Wipe => format!(r#"<p:transition spd="{spd}"><p:wipe dir="{}"/></p:transition>"#, t.dir.as_str()),
        TransitionKind::Push => format!(r#"<p:transition spd="{spd}"><p:push dir="{}"/></p:transition>"#, t.dir.as_str()),
    }
}

/// Replace (or drop, or insert) the slide's `<p:transition>`; the schema wants it
/// after `p:clrMapOvr` and before `p:timing`.
fn apply_transition(xml: &mut String, t: Transition) {
    let Some(root) = parse(xml) else { return };
    let new = transition_xml(t);
    match (root.el("transition"), new.is_empty()) {
        (Some(e), true) => {
            xml.replace_range(e.span.0..e.span.1, "");
        }
        (Some(e), false) => {
            xml.replace_range(e.span.0..e.span.1, &new);
        }
        (None, false) => {
            let pos = xml
                .find("</p:clrMapOvr>")
                .map(|i| i + "</p:clrMapOvr>".len())
                .or_else(|| xml.find("</p:sld>"))
                .unwrap_or(xml.len());
            xml.insert_str(pos, &new);
        }
        (None, true) => {}
    }
}

fn xfrm_xml(s: &Shape) -> String {
    let mut rot = if s.rot != 0. { format!(r#" rot="{}""#, (s.rot.rem_euclid(360.) * 60000.) as i64) } else { String::new() };
    if s.flip_h {
        rot.push_str(r#" flipH="1""#);
    }
    if s.flip_v {
        rot.push_str(r#" flipV="1""#);
    }
    format!(r#"<a:xfrm{rot}><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm>"#, s.x, s.y, s.w.max(0), s.h.max(0))
}

fn hex(c: Rgb) -> String {
    format!("{:06X}", c & 0xFFFFFF)
}

fn txbody_xml(t: &TextBody, tag: &str) -> String {
    let anchor = match t.anchor { Anchor::Top => "t", Anchor::Middle => "ctr", Anchor::Bottom => "b" };
    let mut s = format!(r#"<{tag}><a:bodyPr anchor="{anchor}"><a:normAutofit/></a:bodyPr><a:lstStyle/>"#);
    for p in &t.paras {
        let algn = match p.align { Align::Left => "l", Align::Center => "ctr", Align::Right => "r", Align::Justify => "just" };
        s.push_str(&format!(r#"<a:p><a:pPr algn="{algn}"{}>{}</a:pPr>"#, if p.level > 0 { format!(r#" lvl="{}""#, p.level) } else { String::new() }, if p.bullet { "" } else { "<a:buNone/>" }));
        for r in &p.runs {
            if r.text == "\n" {
                s.push_str("<a:br/>");
                continue;
            }
            let mut attrs = String::from(r#" lang="zh-CN""#);
            if let Some(z) = r.size {
                attrs.push_str(&format!(r#" sz="{}""#, (z * 100.) as i64));
            }
            if r.bold {
                attrs.push_str(r#" b="1""#);
            }
            if r.italic {
                attrs.push_str(r#" i="1""#);
            }
            if r.underline {
                attrs.push_str(r#" u="sng""#);
            }
            let mut fill = r.color.map(|c| format!(r#"<a:solidFill><a:srgbClr val="{}"/></a:solidFill>"#, hex(c))).unwrap_or_default();
            if let Some(f) = &r.font {
                fill.push_str(&format!(r#"<a:latin typeface="{0}"/><a:ea typeface="{0}"/>"#, esc(f)));
            }
            s.push_str(&format!(r#"<a:r><a:rPr{attrs}>{fill}</a:rPr><a:t>{}</a:t></a:r>"#, esc(&r.text)));
        }
        s.push_str(r#"<a:endParaRPr lang="zh-CN"/></a:p>"#);
    }
    if t.paras.is_empty() {
        s.push_str(r#"<a:p><a:endParaRPr lang="zh-CN"/></a:p>"#);
    }
    s.push_str(&format!("</{tag}>"));
    s
}

fn grad_xml(g: &Gradient) -> String {
    if g.stops.is_empty() {
        return String::new();
    }
    let gs: String = g.stops.iter().map(|(c, pos)| format!(r#"<a:gs pos="{}"><a:srgbClr val="{}"/></a:gs>"#, (*pos * 100000.).round() as i64, hex(*c))).collect();
    let tail = if g.radial {
        r#"<a:path path="circle"><a:fillToRect l="50000" t="50000" r="50000" b="50000"/></a:path>"#.to_string()
    } else {
        format!(r#"<a:lin ang="{}" scaled="1"/>"#, (g.angle.rem_euclid(360.) * 60000.) as i64)
    };
    format!(r#"<a:gradFill rotWithShape="1"><a:gsLst>{gs}</a:gsLst>{tail}</a:gradFill>"#)
}

fn shadow_xml(sh: &ShadowSpec) -> String {
    format!(
        r#"<a:effectLst><a:outerShdw blurRad="{}" dist="{}" dir="{}" algn="ctr" rotWithShape="0"><a:srgbClr val="{}"><a:alpha val="60000"/></a:srgbClr></a:outerShdw></a:effectLst>"#,
        sh.blur,
        sh.dist,
        (sh.dir.rem_euclid(360.) * 60000.) as i64,
        hex(sh.color)
    )
}

fn sppr_xml(s: &Shape) -> String {
    let fill = match (s.fill_grad.as_ref(), s.fill) {
        (Some(g), _) if !g.stops.is_empty() => grad_xml(g),
        (_, Some(c)) => format!(r#"<a:solidFill><a:srgbClr val="{}"/></a:solidFill>"#, hex(c)),
        _ if s.ph.is_none() && s.kind == Kind::Shape => "<a:noFill/>".into(),
        _ => String::new(),
    };
    let tail = if s.arrow { r#"<a:tailEnd type="triangle"/>"# } else { "" };
    let ln = match s.line { Some((c, w)) => format!(r#"<a:ln w="{}"><a:solidFill><a:srgbClr val="{}"/></a:solidFill>{tail}</a:ln>"#, (w * EMU_PER_PT as f32) as i64, hex(c)), None if s.restyled && s.kind == Kind::Shape => "<a:ln><a:noFill/></a:ln>".into(), None => String::new() };
    let geom = if s.geom == "custom" { String::new() } else { format!(r#"<a:prstGeom prst="{}"><a:avLst/></a:prstGeom>"#, esc(&s.geom)) };
    let eff = s.shadow.map(|sh| shadow_xml(&sh)).unwrap_or_default();
    format!("<p:spPr>{}{geom}{fill}{ln}{eff}</p:spPr>", xfrm_xml(s))
}

/// A shape's XML: the original when untouched; otherwise the original with
/// its frame and text replaced, or a fresh element for new shapes.
fn shape_xml(s: &Shape) -> String {
    if !s.dirty && !s.raw.is_empty() {
        return s.raw.clone();
    }
    if !s.raw.is_empty()
        && let Some(e) = parse(&s.raw)
    {
        let mut edits: Vec<((usize, usize), String)> = vec![];
        let base = e.span.0;
        let at = |x: &El| (x.span.0 - base, x.span.1 - base);
        let sppr = e.el("spPr");
        match sppr.and_then(|p| p.el("xfrm")) {
            // Restyled: the whole spPr from the model (drops effects and
            // gradients the user just replaced anyway).
            _ if s.restyled && s.kind == Kind::Shape && sppr.is_some() => edits.push((at(sppr.unwrap()), sppr_xml(s))),
            Some(x) => edits.push((at(x), xfrm_xml(s))),
            None => {
                if let Some(p) = sppr {
                    // `<p:spPr/>` or `<p:spPr>…`: put the frame first.
                    let (a, b) = at(p);
                    let open = &s.raw[a..b];
                    if open.ends_with("/>") {
                        edits.push(((a, b), format!("<p:spPr>{}</p:spPr>", xfrm_xml(s))));
                    } else if let Some(gt) = open.find('>') {
                        edits.push(((a + gt + 1, a + gt + 1), xfrm_xml(s)));
                    }
                } else if let Some(x) = e.el("xfrm") {
                    edits.push((at(x), xfrm_xml(s).replace("a:xfrm", "p:xfrm")));
                }
            }
        }
        if let (Some(t), Some(tb)) = (&s.text, e.el("txBody")) {
            edits.push((at(tb), txbody_xml(t, "p:txBody")));
        }
        edits.sort_by_key(|e| e.0.0);
        let mut out = String::new();
        let mut pos = 0;
        for ((a, b), rep) in edits {
            out.push_str(&s.raw[pos..a]);
            out.push_str(&rep);
            pos = b;
        }
        out.push_str(&s.raw[pos..]);
        return out;
    }
    match s.kind {
        Kind::Group => {
            // Children live in absolute coordinates; with chOff = the group's
            // origin and chExt = its size the mapping is the identity.
            let kids: String = s.children.iter().map(shape_xml).collect();
            format!(
                r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="{}" name="{}"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/><a:chOff x="{}" y="{}"/><a:chExt cx="{}" cy="{}"/></a:xfrm></p:grpSpPr>{kids}</p:grpSp>"#,
                s.id,
                esc(&s.name),
                s.x,
                s.y,
                s.w.max(0),
                s.h.max(0),
                s.x,
                s.y,
                s.w.max(1),
                s.h.max(1)
            )
        }
        Kind::Table => {
            let rows = s.table.len().max(1);
            let cols = s.table.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
            let rh = s.h / rows as i64;
            let mut widths: Vec<i64> = s.table_cols.iter().copied().take(cols).collect();
            if widths.len() < cols {
                let cw = s.w / cols as i64;
                widths.resize(cols, cw);
            }
            let grid: String = widths.iter().map(|w| format!(r#"<a:gridCol w="{w}"/>"#)).collect();
            let trs: String = s
                .table
                .iter()
                .map(|row| {
                    let tcs: String = row.iter().map(|cell| format!("<a:tc>{}</a:tcPr>", txbody_xml(cell, "a:txBody"))).map(|t| t.replace("</a:tcPr>", "<a:tcPr/></a:tc>")).collect();
                    format!(r#"<a:tr h="{rh}">{tcs}</a:tr>"#)
                })
                .collect();
            format!(
                r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{}" name="{}"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr firstRow="1"/><a:tblGrid>{grid}</a:tblGrid>{trs}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
                s.id,
                esc(&s.name),
                s.x,
                s.y,
                s.w.max(0),
                s.h.max(0)
            )
        }
        Kind::Picture => format!(
            r#"<p:pic><p:nvPicPr><p:cNvPr id="{}" name="{}"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="{}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#,
            s.id,
            esc(&s.name),
            esc(s.embed.as_deref().unwrap_or("")),
            xfrm_xml(s)
        ),
        _ => {
            let tx = if s.name.starts_with("TextBox") { r#" txBox="1""# } else { "" };
            let text = s.text.as_ref().map(|t| txbody_xml(t, "p:txBody")).unwrap_or_default();
            format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name="{}"/><p:cNvSpPr{tx}/><p:nvPr/></p:nvSpPr>{}{text}</p:sp>"#, s.id, esc(&s.name), sppr_xml(s))
        }
    }
}

#[cfg(test)]
mod tests;
