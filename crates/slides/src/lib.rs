//! 演示: presentations. [`Presentation::open`] reads a .pptx into slides of
//! shapes (position, geometry, fill, line, text, pictures, tables), with
//! placeholder positions and text sizes inherited from the slide layout and
//! master and theme colours resolved. Saving keeps the source package: an
//! unedited slide is copied byte for byte, and inside an edited slide every
//! shape that was not touched keeps its original XML.

pub mod geom;
pub mod freeform;
pub mod paint;
pub mod shadow;
pub mod animation;
mod compatibility;
pub mod odp;
pub mod ppt;
pub mod tables;
mod inheritance;
mod liststyle;
mod shared;
pub use shared::Shared;
pub mod smartart;
mod template;
mod smartart_ooxml;
mod foreign_layout;
mod chart_xml;
pub mod xml;
pub mod rich;
pub mod find;
pub mod themes;
pub mod comments;
pub mod media;
pub mod art;
pub mod guides;
pub mod action;
pub mod custom_shows;

use pureoffice_opc::chart::{Chart, has_explicit_axes, supported_chart};
use pureoffice_opc::{FileKind, Package, REL, Rel, next_rel_id};
use std::collections::{HashMap,HashSet};
use xml::{El, esc, parse, start_tag, without_attr};

pub const EMU_PER_PT: f64 = 12700.;
pub const DEFAULT_TEXT_MARGINS:[i64;4]=[91_440,45_720,91_440,45_720];
const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
const SLIDE_CT: &str = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";
const CHART_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const DIAGRAM_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";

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
    /// 删除线 (`strike="sngStrike"`).
    pub strike: bool,
    /// 上标 / 下标 in thousandths of a percent (`baseline`: 30000 / -25000).
    pub baseline: i32,
    /// 突出显示 (`a:highlight`).
    pub highlight: Option<Rgb>,
    /// 超链接: (relationship id, URL); the slide's rels hold the target.
    pub link: Option<(String, String)>,
    /// `a:fld/@type` (slidenum, datetime1, …): `text` is the shown value,
    /// which [`Presentation::refresh_fields`] keeps current for slidenum.
    pub field: Option<String>,
    /// 字符间距 (`a:rPr/@spc`) in hundredths of a point; 0 = normal.
    pub spacing: i32,
    /// The colour as read and its scheme colour XML ("" when inherited):
    /// written back while `color` is unchanged, so 主题 changes reach it.
    pub scheme: Hint<Option<(Rgb, String)>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Para {
    pub runs: Vec<Run>,
    pub align: Align,
    pub level: u8,
    pub bullet: bool,
    /// With `bullet`: an automatic number (`a:buAutoNum type="arabicPeriod"`).
    pub numbered: bool,
    /// 行距 as a multiple (`a:lnSpc/a:spcPct`); None = inherited (single).
    pub line_spacing: Option<f32>,
    /// 段前 / 段后 in points (`a:spcBef` / `a:spcAft` `spcPts`).
    pub space_before: Option<f32>,
    pub space_after: Option<f32>,
    /// 文本之前缩进 and 首行缩进 (negative: hanging) in points (`marL` / `indent`).
    pub indent: Option<f32>,
    pub first_line: Option<f32>,
    /// Inherited size in points (layout / master text styles).
    pub def_size: f32,
    /// Placeholder text: what it inherits at its level. Only what differs is
    /// written, so edited text keeps following the layout. None = written in full.
    pub inherited: Option<Inherited>,
}

/// What a placeholder paragraph takes from its layout and master when it sets
/// nothing itself: the values `read_text` falls back to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inherited {
    pub level: u8,
    pub size: f32,
    pub align: Align,
    pub bullet: bool,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub color: Option<Rgb>,
    pub font: Option<String>,
}

impl Inherited {
    /// A run that sets nothing itself.
    pub fn run(&self) -> Run { Run { bold: self.bold, italic: self.italic, underline: self.underline, color: self.color, font: self.font.clone(), ..Default::default() } }
}

impl Para {
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }

    /// Moves to `next` wherever the paragraph still had what it inherited before,
    /// keeping the formatting it set itself.
    pub fn follow_inherited(&mut self, next: Inherited) {
        let Some(old) = self.inherited.clone().filter(|old| old.level == self.level && next.level == self.level) else { return };
        if self.align == old.align { self.align = next.align; }
        if self.bullet == old.bullet { self.bullet = next.bullet; }
        if (self.def_size - old.size).abs() < 0.005 { self.def_size = next.size; }
        for r in self.runs.iter_mut().filter(|r| r.text != "\n") {
            if r.bold == old.bold { r.bold = next.bold; }
            if r.italic == old.italic { r.italic = next.italic; }
            if r.underline == old.underline { r.underline = next.underline; }
            if r.color == old.color { r.color = next.color; }
            if r.font == old.font { r.font = next.font.clone(); }
        }
        self.inherited = Some(next);
    }
}

/// Read-time context riding along with the content (the theme font a body
/// falls back to, a colour's scheme reference) that isn't part of it: always
/// equal, so formatting comparisons and undo see only what the user edits.
#[derive(Clone, Debug, Default)]
pub struct Hint<T>(pub T);
impl<T> PartialEq for Hint<T> { fn eq(&self, _: &Self) -> bool { true } }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextBody {
    pub paras: Vec<Para>,
    pub anchor: Anchor,
    /// normAutofit font scale (1.0 = none).
    pub scale: f32,
    /// Default text colour (theme tx1 / placeholder style).
    pub color: Rgb,
    /// That colour is the shape's own (its style's), not just the theme's text colour.
    pub own_color: Hint<bool>,
    /// The theme font runs without a typeface draw in (标题: major, else minor).
    pub font: Hint<String>,
    /// 艺术字: `a:prstTxWarp@prst` (kept as read, drawn when known).
    pub warp: Option<String>,
    /// The body's own `a:lstStyle`, written back with it.
    pub list_style: Hint<liststyle::ListStyle>,
    /// 文字方向.
    pub vert: art::Vert,
    /// 艺术字 run effects (all runs share them).
    pub art: Option<art::TextArt>,
}

impl TextBody {
    pub fn plain(&self) -> String {
        self.paras.iter().map(|p| p.text()).collect::<Vec<_>>().join("\n")
    }

    /// The marker drawn before paragraph `i`: "•", or "3." for the third
    /// numbered paragraph in a run at its level (deeper levels don't break it).
    pub fn marker(&self, i: usize) -> Option<String> {
        let p = self.paras.get(i)?;
        if !p.bullet { return None; }
        if !p.numbered { return Some("•".into()); }
        let mut n = 1;
        for q in self.paras[..i].iter().rev() {
            if q.level > p.level { continue; }
            if q.level < p.level || !(q.bullet && q.numbered) { break; }
            n += 1;
        }
        Some(format!("{n}."))
    }
}

/// 渐变填充: two or more stops, an angle in degrees, linear (or radial).
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    /// (colour, position 0..1)
    pub stops: Vec<(Rgb, f32)>,
    pub angle: f32,
    pub radial: bool,
    pub alpha: Vec<f32>,
    pub path_kind: String,
    pub focus: [f32;4],
    pub scaled: bool,
    pub rotate_with_shape: bool,
    pub unsupported: bool,
}

impl Default for Gradient {
    fn default() -> Self {Self {stops:vec![],angle:0.,radial:false,alpha:vec![],path_kind:"circle".into(),focus:[0.5;4],scaled:true,rotate_with_shape:true,unsupported:false}}
}

impl Gradient {
    pub fn renderable(&self) -> bool {
        !self.unsupported&&!self.stops.is_empty()&&self.stops.len()<=256&&self.angle.is_finite()
            &&(!self.radial||matches!(self.path_kind.as_str(),"circle"|"rect"))
            &&self.stops.iter().all(|(_,p)|p.is_finite()&&(0. ..=1.).contains(p))
            &&(self.alpha.is_empty()||self.alpha.len()==self.stops.len())&&self.alpha.iter().all(|a|a.is_finite()&&(0. ..=1.).contains(a))
            &&self.focus.iter().all(|f|f.is_finite()&&f.abs()<=10.)
    }
}

/// A single inner or outer DrawingML shadow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowSpec {
    pub color: Rgb,
    /// EMU
    pub blur: i64,
    pub dist: i64,
    /// Degrees.
    pub dir: f32,
    pub alpha: f32,
    pub inner: bool,
    pub rotate_with_shape: bool,
    pub scale: [f32;2],
    pub skew: [f32;2],
    pub align: u8,
}

pub const SHADOW_ALIGN:[&str;9]=["tl","t","tr","l","ctr","r","bl","b","br"];
impl Default for ShadowSpec {
    fn default() -> Self {Self {color:0,blur:0,dist:0,dir:0.,alpha:1.,inner:false,rotate_with_shape:true,scale:[1.;2],skew:[0.;2],align:7}}
}
impl ShadowSpec {
    pub fn renderable(&self) -> bool {
        self.dir.is_finite()&&self.alpha.is_finite()&&(0. ..=1.).contains(&self.alpha)&&(0..=12_700_000).contains(&self.blur)&&(0..=127_000_000).contains(&self.dist)&&self.align<9
            &&self.scale.iter().all(|v|v.is_finite()&&v.abs()<=16.)&&self.skew.iter().all(|v|v.is_finite()&&v.abs()<=80.)
            &&(self.inner||(self.scale[0]*self.scale[1]*(1.-self.skew[0].to_radians().tan()*self.skew[1].to_radians().tan())).abs()>1e-5)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Shape,
    Picture,
    Table,
    Chart,
    SmartArt,
    Group,
    /// Unsupported charts, SmartArt, OLE, media: kept verbatim.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectorRefs {
    pub start_id:u32,
    pub start_site:u32,
    pub end_id:u32,
    pub end_site:u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagramPart {
    pub part: String,
    pub rel_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagramParts {
    pub data: DiagramPart,
    pub layout: DiagramPart,
    pub quick_style: DiagramPart,
    pub colors: DiagramPart,
    pub drawing: DiagramPart,
    pub foreign_text: Option<ForeignSmartArtText>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ForeignTextSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) self_closing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignSmartArtLabel {
    source_id: String,
    original: String,
    text: String,
    cache_child_id: u32,
    data_span: ForeignTextSpan,
    cache_span: ForeignTextSpan,
}

impl ForeignSmartArtLabel {
    pub fn source_id(&self) -> &str { &self.source_id }
    pub fn text(&self) -> &str { &self.text }
    pub fn cache_child_id(&self) -> u32 { self.cache_child_id }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignSmartArtText {
    labels: Vec<ForeignSmartArtLabel>,
    read_only_reason: Option<String>,
    original_data: String,
    original_cache: String,
}

impl ForeignSmartArtText {
    pub fn labels(&self) -> &[ForeignSmartArtLabel] { &self.labels }
    pub fn read_only_reason(&self) -> Option<&str> { self.read_only_reason.as_deref() }
    pub fn editable(&self) -> bool { self.read_only_reason.is_none() && !self.labels.is_empty() }
    pub fn text(&self) -> String { self.labels.iter().map(|label| label.text.as_str()).collect::<Vec<_>>().join("\n") }
    pub(crate) fn set_text(&mut self, text: &str) -> Result<(), String> {
        if let Some(reason) = &self.read_only_reason { return Err(reason.clone()); }
        let lines: Vec<_> = text.split('\n').collect();
        if lines.len() != self.labels.len() { return Err(format!("必须保留 {} 行文字，不可增删节点 / Keep exactly {} text lines; nodes cannot be added or removed", self.labels.len(), self.labels.len())); }
        if lines.iter().any(|line| line.contains('\r') || line.chars().any(|c| !xml_text_char(c))) { return Err("文字包含不支持的换行或 XML 控制字符 / Text contains an unsupported newline or XML control character".into()); }
        for (label, text) in self.labels.iter_mut().zip(lines) { label.text = text.into(); }
        Ok(())
    }
    pub(crate) fn readonly(reason: impl Into<String>) -> Self { Self { labels: vec![], read_only_reason: Some(reason.into()), original_data:String::new(), original_cache:String::new() } }
    pub(crate) fn new_editable(labels: Vec<ForeignSmartArtLabel>, original_data:String, original_cache:String) -> Self { Self { labels, read_only_reason: None, original_data, original_cache } }
    pub(crate) fn validate(&self) -> Result<(), String> {
        if let Some(reason) = &self.read_only_reason { return Err(reason.clone()); }
        if !(1..=32).contains(&self.labels.len()) { return Err("外来图示文字数量超出可编辑范围 / Foreign diagram text count is outside the editable range".into()); }
        if self.labels.iter().any(|label| label.text.contains('\n') || label.text.contains('\r') || label.text.chars().any(|c| !xml_text_char(c))) { return Err("外来图示文字包含无效 XML 字符 / Foreign diagram text contains invalid XML characters".into()); }
        Ok(())
    }
}

fn xml_text_char(c: char) -> bool { let n=c as u32;matches!(n,0x9|0xA|0xD|0x20..=0xD7FF|0xE000..=0xFFFD|0x10000..=0x10FFFF)&&!(n>=0x10000&&n&0xFFFF>=0xFFFE) }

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
    pub original_gradient: Option<Gradient>,
    pub original_shadow: Option<ShadowSpec>,
    pub shadow_changed: bool,
    /// 外阴影.
    pub shadow: Option<ShadowSpec>,
    /// 自由曲线 (`a:custGeom`): polyline in normalized frame coordinates
    /// (0..1 of the shape's box); cubic segments keep only their endpoints.
    pub path: Option<Vec<(f32, f32)>>,
    /// Editable DrawingML freeform geometry; `path` remains for compatibility.
    pub freeform: Option<freeform::Geometry>,
    pub line: Option<(Rgb, f32)>,
    /// An arrowhead at the line's end (a:tailEnd).
    pub arrow: bool,
    pub connector_refs: Option<ConnectorRefs>,
    pub text: Option<TextBody>,
    pub text_margins: [i64;4],
    pub text_margins_explicit: bool,
    /// Placeholder (type, idx).
    pub ph: Option<(String, Option<u32>)>,
    /// The frame a placeholder without an `xfrm` of its own takes from its layout
    /// or master. While the frame still equals it, it stays inherited.
    pub inherited_frame: Option<(i64, i64, i64, i64)>,
    /// Picture: the media part.
    pub image: Option<String>,
    /// 音频/视频: the picture is the poster of this media.
    pub media: Option<media::Media>,
    /// 选择窗格 › 隐藏 (`cNvPr hidden="1"`): kept, but drawn nowhere.
    pub hidden: bool,
    /// 动作设置 / 缩放定位: what a click on it does in 放映.
    pub action: Option<action::Action>,
    pub chart: Option<Chart>,
    /// Whether the chart part declares axes; empty charts without them draw no
    /// synthetic axes. After a chart edit, `refresh_chart_axes` brings it in step.
    pub chart_has_explicit_axes: bool,
    pub chart_part: Option<String>,
    pub smart_art: Option<smartart::SmartArt>,
    pub diagram_parts: Option<DiagramParts>,
    /// Picture made here: its relationship id in the slide's rels.
    pub embed: Option<String>,
    pub table: Vec<Vec<TextBody>>,
    /// Column widths in EMU (`a:gridCol/@w`); empty = evenly divided.
    pub table_cols: Vec<i64>,
    pub table_rows: Vec<i64>,
    pub table_cells: Vec<Vec<tables::CellStyle>>,
    pub table_losses: Vec<String>,
    pub children: Vec<Shape>,
    /// The original XML ("" for shapes made here).
    raw: String,
    pub dirty: bool,
    /// Fill, outline or geometry changed: `spPr` is written from the model.
    pub restyled: bool,
}

impl Shape {
    pub fn new(id: u32, name: &str, geom: &str, (x, y, w, h): (i64, i64, i64, i64)) -> Shape {
        Shape { id, name: name.into(), kind: Kind::Shape, x, y, w, h, rot: 0., geom: geom.into(), flip_h: false, flip_v: false, fill: None, fill_grad: None, original_gradient:None,original_shadow:None,shadow_changed:false,shadow: None, path: None, freeform: None, line: None, arrow: false, connector_refs:None,text: None,text_margins:DEFAULT_TEXT_MARGINS,text_margins_explicit:false, ph: None, inherited_frame: None, image: None, chart: None, chart_has_explicit_axes: true, chart_part: None, smart_art: None, diagram_parts: None, embed: None, table: vec![], table_cols: vec![], table_rows:vec![],table_cells:vec![],table_losses:vec![],children: vec![], raw: String::new(), dirty: true, restyled: true, media: None, hidden: false, action: None }
    }

    /// Sets `chart_has_explicit_axes` from the part a save writes for the chart
    /// model: the source part while the model matches it, else the regenerated one.
    pub fn refresh_chart_axes(&mut self,pkg:&Package){
        let (Some(chart),Some(source))=(self.chart.as_ref(),self.chart_part.as_deref().and_then(|part|pkg.text(part))) else {return};
        if supported_chart(&source).as_ref()==Some(chart){self.chart_has_explicit_axes=has_explicit_axes(&source);return;}
        if let Ok(xml)=chart_xml::prepare_changed_chart(&source,chart){self.chart_has_explicit_axes=has_explicit_axes(&xml);}
    }

    /// Whether the frame is still the one inherited from the layout or master:
    /// such a frame is not written, so the placeholder keeps following it.
    pub fn frame_inherited(&self) -> bool {
        self.inherited_frame == Some((self.x, self.y, self.w, self.h)) && self.rot == 0. && !self.flip_h && !self.flip_v
    }

    /// Moves or resizes the frame; a group's children (absolute coordinates) follow it.
    /// Foreign SmartArt children are only its cached preview: transforming them keeps
    /// that preview attached to the frame without rewriting the preserved diagram parts.
    pub fn set_frame(&mut self,(x,y,w,h):(i64,i64,i64,i64)){
        if self.kind==Kind::Group&&(x,y,w,h)!=(self.x,self.y,self.w,self.h){
            let sx=if self.w!=0{w as f64/self.w as f64}else{1.};let sy=if self.h!=0{h as f64/self.h as f64}else{1.};let(ox,oy)=(self.x,self.y);
            for c in &mut self.children{c.set_frame((x+((c.x-ox) as f64*sx).round() as i64,y+((c.y-oy) as f64*sy).round() as i64,(c.w as f64*sx).round() as i64,(c.h as f64*sy).round() as i64));}
        }
        (self.x,self.y,self.w,self.h)=(x,y,w,h);self.dirty=true;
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

    pub fn set_foreign_smartart_text(&mut self, text: &str) -> Result<bool, String> {
        let mut next=self.diagram_parts.as_ref().and_then(|p|p.foreign_text.as_ref()).cloned().ok_or_else(||"所选对象不是外来图示文字 / selection has no foreign diagram text model".to_string())?;
        next.set_text(text)?;
        if self.diagram_parts.as_ref().and_then(|p|p.foreign_text.as_ref())==Some(&next) { return Ok(false); }
        next.validate()?;
        let updates:Vec<_>=next.labels.iter().map(|label|(label.cache_child_id,label.text.clone())).collect();
        let mut indexes=Vec::new();
        for (id,_) in &updates {
            let Some(index)=self.children.iter().position(|child|child.id==*id&&child.text.as_ref().is_some_and(|t|t.paras.len()==1&&t.paras[0].runs.len()==1)) else { return Err("缓存文字形状已改变，拒绝部分编辑 / cached text mapping changed; edit rejected atomically".into()); };
            indexes.push(index);
        }
        for (index,(_,value)) in indexes.into_iter().zip(updates) { self.children[index].text.as_mut().unwrap().paras[0].runs[0].text=value;self.children[index].dirty=true; }
        self.diagram_parts.as_mut().unwrap().foreign_text=Some(next);
        self.dirty=true;
        Ok(true)
    }

    pub fn invalidate_group_xml(&mut self)->Result<(),String>{
        fn normalize(shape:&mut Shape,frame_changed:bool)->Result<(),String>{
            if shape.raw.is_empty(){shape.dirty=true;return Ok(());}
            let group=shape.kind==Kind::Group&&shape.diagram_parts.is_none();
            let root=parse(&shape.raw).ok_or_else(||"Cannot preserve malformed imported group XML".to_string())?;
            let xfrm=if group{root.path(&["grpSpPr","xfrm"])}else{root.path(&["spPr","xfrm"]).or_else(||root.el("xfrm"))};
            let identity=|x:&El|x.el("off").is_some_and(|e|e.int("x")==Some(shape.x)&&e.int("y")==Some(shape.y))&&x.el("ext").is_some_and(|e|e.int("cx")==Some(shape.w)&&e.int("cy")==Some(shape.h))&&x.el("chOff").is_some_and(|e|e.int("x")==Some(shape.x)&&e.int("y")==Some(shape.y))&&x.el("chExt").is_some_and(|e|e.int("cx")==Some(shape.w)&&e.int("cy")==Some(shape.h));
            let changed=if group{!xfrm.is_some_and(identity)}else{frame_changed};
            if changed{
                let x=xfrm.ok_or_else(||"Cannot preserve imported child without a transform".to_string())?;
                if x.attrs.iter().any(|(key,_)|!matches!(key.as_str(),"rot"|"flipH"|"flipV"))||x.kids.iter().any(|e|!matches!(e.local(),"off"|"ext"|"chOff"|"chExt")||e.attrs.iter().any(|(key,_)|!matches!(key.as_str(),"x"|"y"|"cx"|"cy"))){return Err("Cannot preserve unsupported imported group transform".into());}
                let mut frame=xfrm_xml(shape);if group{frame=frame.replace("</a:xfrm>",&format!(r#"<a:chOff x="{}" y="{}"/><a:chExt cx="{}" cy="{}"/></a:xfrm>"#,shape.x,shape.y,shape.w.max(1),shape.h.max(1)));}else if root.local()=="graphicFrame"{frame=frame.replace("a:xfrm",&x.name);}
                shape.raw.replace_range(x.span.0..x.span.1,&frame);
                if group{for child in &mut shape.children{normalize(child,true)?;}}
            }
            if group{shape.dirty=true;group_children_xml(shape)?;}Ok(())
        }
        let mut next=self.clone();normalize(&mut next,false)?;*self=next;Ok(())
    }

    /// Changes which children a group has or their order. One read from a file
    /// gets a place for each in its XML, everything else in it kept; one that
    /// can't be kept whole refuses and stays as it was.
    pub fn edit_children(&mut self,f:impl FnOnce(&mut Vec<Shape>)->Result<(),String>)->Result<(),String> {
        let mut next=self.clone();
        // In slide coordinates, as the children are: they may go to another group.
        next.invalidate_group_xml()?;
        f(&mut next.children)?;
        if !next.raw.is_empty() {
            let root=parse(&next.raw).ok_or("Cannot preserve malformed imported group XML")?;
            let old:Vec<_>=root.kids.iter().filter(|e|GROUP_CHILDREN.contains(&e.local())).map(|e|e.span).collect();
            let at=old.first().map(|s|s.0).or_else(||root.el("grpSpPr").map(|e|e.span.1)).ok_or("Cannot preserve empty imported group properties")?;
            let mut raw=next.raw[..at].to_string();
            for child in &next.children {raw.push_str(&shape_xml(child));}
            let mut pos=at;
            for (a,b) in old {raw.push_str(&next.raw[pos..a]);pos=b;}
            raw.push_str(&next.raw[pos..]);
            next.raw=raw;group_children_xml(&next)?;
        }
        *self=next;Ok(())
    }

    /// Brings the XML of the groups in this shape in step with changes inside.
    pub fn settle_groups(&mut self)->Result<(),String> {propagate_group_dirty(self).map(|_|())}

    pub fn picture_crop(&self)->Option<[f32;4]> {
        let root=parse(&self.raw)?;let rect=root.find("srcRect")?;
        let mut crop=[0.;4];
        for (i,key) in ["l","t","r","b"].iter().enumerate() {crop[i]=rect.attr(key).unwrap_or("0").parse::<f32>().ok()?/100000.;if !crop[i].is_finite()||!(0. ..=1.).contains(&crop[i]) {return None;}}
        (crop[0]+crop[2]<1.&&crop[1]+crop[3]<1.).then_some(crop)
    }

    /// 裁剪: sets (or with None removes) the picture's `a:srcRect`, as fractions
    /// [left, top, right, bottom] of the full image.
    pub fn set_picture_crop(&mut self,crop:Option<[f32;4]>)->Result<(),String> {
        if self.kind!=Kind::Picture {return Err("not a picture".into());}
        if let Some(c)=crop&&(c.iter().any(|v|!v.is_finite()||*v<0.)||c[0]+c[2]>=0.99||c[1]+c[3]>=0.99) {return Err("crop leaves no picture".into());}
        if self.raw.is_empty() {self.raw=shape_xml(self);}
        let root=parse(&self.raw).ok_or("picture XML is damaged")?;
        let fill=root.find("blipFill").ok_or("picture has no blipFill")?;
        let base=root.span.0;
        let rect=crop.filter(|c|c.iter().any(|v|*v>0.)).map(|c|{let [l,t,r,b]=c.map(|v|(v*100_000.).round() as i64);format!(r#"<a:srcRect l="{l}" t="{t}" r="{r}" b="{b}"/>"#)}).unwrap_or_default();
        let mut raw=self.raw.clone();
        if let Some(old)=fill.el("srcRect") {raw.replace_range(old.span.0-base..old.span.1-base,&rect);}
        else if let Some(blip)=fill.el("blip") {raw.insert_str(blip.span.1-base,&rect);}
        else {return Err("picture has no blip".into());}
        self.raw=raw;self.dirty=true;Ok(())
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
    /// 切出 `p:cut`: no motion.
    Cut,
    /// 覆盖 `p:cover dir`.
    Cover,
    /// 分割 `p:split orient dir="out"`: opens from the centre line.
    Split,
    /// 缩放 `p:zoom`: grows from the centre.
    Zoom,
}

impl TransitionKind {
    /// Effects that take a direction.
    pub fn directional(self) -> bool { matches!(self, TransitionKind::Wipe | TransitionKind::Push | TransitionKind::Cover | TransitionKind::Split) }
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
    /// 自动换片 seconds (`p:transition/@advTm`); None = on click only.
    pub advance: Option<f32>,
}

impl Default for Transition {
    fn default() -> Self {
        Transition { kind: TransitionKind::None, speed: 0.45, dir: Direction::Left, advance: None }
    }
}

#[derive(Clone, Debug)]
pub struct Slide {
    pub part: String,
    pub layout: Option<String>,
    pub shapes: Vec<Shape>,
    pub bg: Option<Rgb>,
    /// `bg` was changed in the editor: rewrite the slide's `p:bg` on save.
    pub bg_dirty: bool,
    /// 隐藏幻灯片 (`p:sld/@show="0"`): skipped in 放映.
    pub hidden: bool,
    /// 节: this slide starts a section (name, `p14:section/@id`); the section
    /// runs to the next slide that starts one.
    pub section: Option<(String, String)>,
    pub transition: Transition,
    pub animations: animation::Animations,
    pub dirty: bool,
    src: String,
    /// 备注: the notes page's body text, paragraphs joined by '\n'.
    pub notes: String,
    /// The notes changed (written on save, creating the page if needed).
    pub notes_dirty: bool,
    /// 批注 on this slide (see [`comments`]).
    pub comments: Vec<comments::Comment>,
    /// A comment changed: every comment part is rewritten on save.
    pub comments_dirty: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Theme {
    /// dk1 lt1 dk2 lt2 accent1-6 hlink folHlink.
    pub colors: HashMap<String, Rgb>,
    pub major_font: String,
    pub minor_font: String,
    /// The first slide master's `p:clrMap` (bg1 → lt1 …; dark themes swap them).
    pub map: HashMap<String, String>,
}

impl Theme {
    fn color(&self, name: &str) -> Option<Rgb> {
        if let Some(n) = self.map.get(name) && name != n { return self.colors.get(n).copied(); }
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
    bolds:Vec<Option<bool>>,
    colors:Vec<Option<Rgb>>,
    bullets:Vec<Option<bool>>,
    fonts:Vec<Option<String>>,
    italics:Vec<Option<bool>>,
    underlines:Vec<Option<bool>>,
}

#[derive(Clone, Debug)]
struct PartEdit {
    src: String,
    shapes: Vec<Shape>,
    bg: Option<Rgb>,
    bg_dirty: bool,
    dirty: bool,
    editable: bool,
}

#[derive(Clone)]
pub struct Presentation {
    pub pkg: Package,
    pub size: (i64, i64),
    pub slides: Vec<Shared<Slide>>,
    pub theme: Theme,
    main: String,
    /// Slides deleted since opening (parts to drop on save).
    removed: Vec<String>,
    order_dirty: bool,
    /// layout/master part → placeholders by key ("title", "body", "idx:3").
    phs: Shared<HashMap<String, HashMap<String, PhInfo>>>,
    /// master part → (title sizes, body sizes, other sizes) by level.
    styles: Shared<HashMap<String, [Vec<f32>; 3]>>,
    /// Editable slide master/layout parts, keyed by package part.
    master_parts: Shared<HashMap<String, PartEdit>>,
    /// 参考线 and 网格 of the slide view.
    pub view: guides::View,
    /// 自定义放映, written when `shows_dirty` or the slide order changes.
    pub custom_shows: Vec<custom_shows::CustomShow>,
    pub shows_dirty: bool,
    /// 幻灯片编号起始值 (`firstSlideNum`): the number of the first slide.
    pub first_number: i32,
}

fn ph_kind(t: &str) -> usize {
    match t {
        "title" | "ctrTitle" => 0,
        "body" | "subTitle" | "obj" | "" => 1,
        _ => 2,
    }
}

// Edits inside a group only dirty the edited child; its imported ancestors must be rewritten too.
/// Whether `f` is true of one of the shapes or of a shape inside one.
fn any_shape(shapes: &[Shape], f: &impl Fn(&Shape) -> bool) -> bool { shapes.iter().any(|s| f(s) || any_shape(&s.children, f)) }

fn propagate_group_dirty(shape: &mut Shape) -> Result<bool, String> {
    let mut dirty = shape.dirty;
    for child in &mut shape.children {
        dirty |= propagate_group_dirty(child)?;
    }
    if dirty && shape.kind == Kind::Group && shape.diagram_parts.is_none() {
        if shape.raw.is_empty() {
            shape.dirty = true;
        } else {
            shape.invalidate_group_xml()?;
        }
    }
    Ok(dirty)
}

fn settle_shape(sh: &mut Shape) {
    for child in &mut sh.children {
        settle_shape(child);
    }
    if sh.dirty && !sh.raw.is_empty() {
        sh.raw = shape_xml(sh);
        sh.original_gradient = sh.fill_grad.clone();
        sh.original_shadow = sh.shadow;
        sh.shadow_changed = false;
    }
    sh.dirty = false;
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
        let mut theme: Theme = rels.iter().find(|r| r.short_kind() == "theme").and_then(|r| pkg.text(&r.target)).and_then(|x| parse(&x)).map(|t| read_theme(&t)).unwrap_or_default();
        if let Some(map) = rels.iter().find(|r| r.short_kind() == "slideMaster").and_then(|r| pkg.text(&r.target)).and_then(|x| parse(&x)).and_then(|m| m.el("clrMap").map(|c| c.attrs.iter().map(|(k, v)| (k.rsplit(':').next().unwrap_or(k).to_string(), v.clone())).collect())) { theme.map = map; }
        let mut p = Presentation { pkg, size, slides: vec![], theme, main, removed: vec![], order_dirty: false, phs: Default::default(), styles: Default::default(), master_parts: Default::default(), view: Default::default(), custom_shows: vec![], shows_dirty: false, first_number: pres.int("firstSlideNum").and_then(|n| i32::try_from(n).ok()).unwrap_or(1) };
        p.read_view();
        let ids: Vec<(String, String)> = pres.el("sldIdLst").map(|l| l.els("sldId").filter_map(|s| Some((s.attr("r:id")?.to_string(), s.attr("id").unwrap_or("").to_string()))).collect()).unwrap_or_default();
        let mut slide_ids = vec![];
        for (rid, sid) in ids {
            if let Some(r) = rels.iter().find(|r| r.id == rid) {
                let slide = p.read_slide(&r.target)?;
                p.slides.push(slide.into());
                slide_ids.push(sid);
            }
        }
        // 节 (p14:sectionLst): each section marks the first of its slides.
        if let Some(list) = pres.el("extLst").and_then(|e| e.els("ext").find(|x| x.attr("uri") == Some(SECTION_EXT))).and_then(|x| x.el("sectionLst")) {
            for sec in list.els("section") {
                let first = sec.el("sldIdLst").and_then(|l| l.els("sldId").find_map(|i| slide_ids.iter().position(|s| Some(s.as_str()) == i.attr("id"))));
                if let Some(i) = first && p.slides[i].section.is_none() {
                    p.slides[i].section = Some((sec.attr("name").unwrap_or("").to_string(), sec.attr("id").unwrap_or("").to_string()));
                }
            }
        }
        p.mark_shared_foreign_diagrams();
        p.refresh_fields();
        p.read_custom_shows();
        Ok(p)
    }

    fn mark_shared_foreign_diagrams(&mut self) {
        let mut owners=HashMap::<String,usize>::new();
        for slide in &self.slides {
            let mut stack:Vec<_>=slide.shapes.iter().collect();
            while let Some(shape)=stack.pop() {
                if let Some(parts)=&shape.diagram_parts {
                    *owners.entry(parts.data.part.clone()).or_default()+=1;
                    *owners.entry(parts.drawing.part.clone()).or_default()+=1;
                }
                stack.extend(shape.children.iter());
            }
        }
        for slide in &mut self.slides {
            let mut stack:Vec<_>=slide.shapes.iter_mut().collect();
            while let Some(shape)=stack.pop() {
                if let Some(parts)=&mut shape.diagram_parts
                    && (owners.get(&parts.data.part).copied().unwrap_or(0)>1||owners.get(&parts.drawing.part).copied().unwrap_or(0)>1)
                    && let Some(model)=&mut parts.foreign_text
                {
                    model.read_only_reason=Some("图示数据或缓存绘图由多个图框共享，保持只读 / shared diagram data or cached drawing part; preserved read-only".into());
                }
                stack.extend(shape.children.iter_mut());
            }
        }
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
                    let t = ph.attr("type").unwrap_or("").to_string();let base=root.el("txStyles").and_then(|tx|tx.el(["titleStyle","bodyStyle","otherStyle"][ph_kind(&t)]));let own=sp.path(&["txBody","lstStyle"]);
                    let mut direct=HashMap::new();
                    if let Some(tx)=sp.el("txBody") {
                        for para in tx.els("p") {
                            let level=para.el("pPr").and_then(|p|p.int("lvl")).unwrap_or(0).clamp(0,8) as usize;
                            let def=para.el("pPr").and_then(|p|p.el("defRPr"));
                            let run=para.els("r").next().and_then(|r|r.el("rPr"));
                            direct.entry(level).or_insert((
                                run.and_then(|r|r.int("sz")).or_else(||def.and_then(|r|r.int("sz"))).map(|v|v as f32/100.),
                                para.el("pPr").and_then(|p|p.attr("algn")).map(align_of),
                                run.and_then(|r|r.attr("b")).or_else(||def.and_then(|r|r.attr("b"))).map(|v|matches!(v,"1"|"true")),
                                run.and_then(|r|fill(r,&self.theme)).or_else(||def.and_then(|r|fill(r,&self.theme))),
                                para.el("pPr").and_then(|p|if p.el("buNone").is_some() {Some(false)}else if p.el("buChar").is_some()||p.el("buAutoNum").is_some() {Some(true)}else {None}),
                                run.and_then(|r|r.el("ea").or_else(||r.el("latin"))).and_then(|f|f.attr("typeface")).or_else(||def.and_then(|r|r.el("ea").or_else(||r.el("latin"))).and_then(|f|f.attr("typeface"))).filter(|t|!t.starts_with('+')).map(str::to_string),
                                run.and_then(|r|r.attr("i")).or_else(||def.and_then(|r|r.attr("i"))).map(|v|matches!(v,"1"|"true")),
                                run.and_then(|r|r.attr("u")).or_else(||def.and_then(|r|r.attr("u"))).map(|v|v!="none"),
                            ));
                        }
                    }
                    let own_sizes=own.map(lvl_sizes).unwrap_or_default();let own_aligns=own.map(lvl_aligns).unwrap_or_default();
                    let at=|l:usize|direct.get(&(l-1)).cloned().unwrap_or_default();
                    let info = PhInfo {
                        xfrm: sp.path(&["spPr", "xfrm"]).and_then(xfrm),
                        sizes: (1..=9).map(|l|own_sizes.get(l-1).copied().filter(|v|*v>0.).or(at(l).0).unwrap_or(0.)).collect(),
                        aligns: (1..=9).map(|l|own_aligns.get(l-1).copied().flatten().or(at(l).1)).collect(),
                        anchor: sp.path(&["txBody", "bodyPr"]).and_then(|b| b.attr("anchor")).map(anchor),
                        bolds:(1..=9).map(|l|[own,base].into_iter().flatten().find_map(|x|x.el(&format!("lvl{l}pPr")).and_then(|p|p.el("defRPr")).and_then(|r|r.attr("b")).map(|v|matches!(v,"1"|"true"))).or(at(l).2)).collect(),
                        colors:(1..=9).map(|l|[own,base].into_iter().flatten().find_map(|x|x.el(&format!("lvl{l}pPr")).and_then(|p|p.el("defRPr")).and_then(|r|fill(r,&self.theme))).or(at(l).3)).collect(),
                        bullets:(1..=9).map(|l|[own,base].into_iter().flatten().find_map(|x|x.el(&format!("lvl{l}pPr")).and_then(|p|if p.el("buNone").is_some() {Some(false)}else if p.el("buChar").is_some()||p.el("buAutoNum").is_some() {Some(true)}else {None})).or(at(l).4)).collect(),
                        fonts:(1..=9).map(|l|[own,base].into_iter().flatten().find_map(|x|x.el(&format!("lvl{l}pPr")).and_then(|p|p.el("defRPr")).and_then(|r|r.el("ea").or_else(||r.el("latin"))).and_then(|f|f.attr("typeface")).filter(|t|!t.starts_with('+')).map(str::to_string)).or(at(l).5)).collect(),
                        italics:(1..=9).map(|l|[own,base].into_iter().flatten().find_map(|x|x.el(&format!("lvl{l}pPr")).and_then(|p|p.el("defRPr")).and_then(|r|r.attr("i")).map(|v|matches!(v,"1"|"true"))).or(at(l).6)).collect(),
                        underlines:(1..=9).map(|l|[own,base].into_iter().flatten().find_map(|x|x.el(&format!("lvl{l}pPr")).and_then(|p|p.el("defRPr")).and_then(|r|r.attr("u")).map(|v|v!="none")).or(at(l).7)).collect(),
                    };
                    if let Some(idx) = ph.attr("idx") {
                        map.entry(format!("idx:{idx}")).or_insert(info.clone());
                    }
                    map.entry(if t.is_empty() { "body".into() } else { t }).or_insert(info);
                }
            }
            if let Some(tx) = root.el("txStyles") {
                let s = |n: &str| tx.el(n).map(lvl_sizes).unwrap_or_default();
                self.styles.insert(part.to_string(), [s("titleStyle"), s("bodyStyle"), s("otherStyle")]);
                for (name,kind) in [("titleStyle","title"),("bodyStyle","body"),("otherStyle","other")] {if let Some(style)=tx.el(name) {map.entry(kind.into()).or_insert_with(||PhInfo {
                    sizes:lvl_sizes(style),aligns:lvl_aligns(style),
                    bolds:(1..=9).map(|l|style.el(&format!("lvl{l}pPr")).and_then(|p|p.el("defRPr")).and_then(|r|r.attr("b")).map(|v|matches!(v,"1"|"true"))).collect(),
                    colors:(1..=9).map(|l|style.el(&format!("lvl{l}pPr")).and_then(|p|p.el("defRPr")).and_then(|r|fill(r,&self.theme))).collect(),
                    bullets:(1..=9).map(|l|style.el(&format!("lvl{l}pPr")).and_then(|p|if p.el("buNone").is_some() {Some(false)} else if p.el("buChar").is_some()||p.el("buAutoNum").is_some() {Some(true)} else {None})).collect(),..Default::default()
                });}}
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
        let ctx = Ctx { theme: &self.theme, layout: layout.as_ref().and_then(|l| self.phs.get(l)), master: master.as_ref().and_then(|m| self.phs.get(m)), styles: master.as_ref().and_then(|m| self.styles.get(m)), rels: self.pkg.rels(part), pkg: &self.pkg };
        let bg = bg_color(&root, &self.theme);
        let shapes:Vec<Shape> = root.path(&["cSld", "spTree"]).map(|t| t.kids.iter().filter_map(|k| read_shape(k, &src, &ctx)).collect()).unwrap_or_default();
        let transition = read_transition(&root);
        let animations = animation::read(&root,&shapes);
        let notes = self.pkg.rels(part).into_iter().find(|r| r.short_kind() == "notesSlide").and_then(|r| self.pkg.text(&r.target)).and_then(|x| parse(&x).and_then(|n| notes_body(&n).map(|b| b.els("p").map(|p| p.find_all_text()).collect::<Vec<_>>().join("\n")))).unwrap_or_default();
        let comments = comments::read(self, part);
        Ok(Slide { part: part.into(), layout, shapes, bg, bg_dirty: false, hidden: matches!(root.attr("show"), Some("0" | "false")), section: None, transition, animations, dirty: false, src, notes, notes_dirty: false, comments, comments_dirty: false })
    }

    /// Effective background of slide `ix` (slide, then layout and master, else white).
    pub fn background(&self, ix: usize) -> Rgb {
        let s = &self.slides[ix];
        if let Some(c) = s.bg {
            return c;
        }
        let from = |part: &str| self.pkg.text(part).and_then(|x| parse(&x)).and_then(|r| bg_color(&r, &self.theme));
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

    /// 循环放映 (`p:presentationPr/p:showPr/@loop`): the show runs until Escape.
    pub fn loop_show(&self) -> bool {
        self.pres_props().and_then(|p| self.pkg.text(&p)).and_then(|x| parse(&x)).and_then(|r| r.el("showPr").and_then(|s| s.attr("loop")).map(|v| matches!(v, "1" | "true"))).unwrap_or(false)
    }

    pub fn set_loop_show(&mut self, on: bool) {
        let Some(part) = self.pres_props() else { return };
        let xml = self.pkg.text(&part).unwrap_or_default();
        let Some(root) = parse(&xml) else { return };
        let mut out = xml.clone();
        if let Some(show) = root.el("showPr") {
            let (end, closed) = start_tag(&xml, show);
            let tag = show.span.0..end - 1 - closed as usize;
            let mut cleaned = without_attr(&xml[tag.clone()], "loop");
            if on { cleaned.push_str(r#" loop="1""#); }
            out.replace_range(tag, &cleaned);
        } else if on {
            let new = r#"<p:showPr loop="1" showNarration="1"/>"#;
            let at = ["clrMru", "extLst"].iter().filter_map(|t| root.el(t).map(|e| e.span.0)).min();
            match at {
                Some(i) => out.insert_str(i, new),
                None if out.trim_end().ends_with("/>") && root.kids.is_empty() => { let i = out.rfind("/>").unwrap_or(out.len()); let name = root.name.clone(); out.replace_range(i..i + 2, &format!(">{new}</{name}>")); }
                None => { let i = out.rfind("</").unwrap_or(out.len()); out.insert_str(i, new); }
            }
        } else { return; }
        self.pkg.put(&part, out, None);
    }

    fn pres_props(&self) -> Option<String> { self.pkg.rels(&self.main).into_iter().find(|r| r.short_kind() == "presProps").map(|r| r.target) }

    /// 幻灯片大小: change the size and scale every slide's shapes (and the
    /// layouts and masters that can be edited) to the new frame. Slide shapes
    /// get explicit frames, so a read-only layout cannot leave them misplaced.
    pub fn resize(&mut self, w: i64, h: i64) {
        let (ow, oh) = self.size;
        if ow <= 0 || oh <= 0 || w <= 0 || h <= 0 || (ow, oh) == (w, h) { return; }
        let (sx, sy) = (w as f64 / ow as f64, h as f64 / oh as f64);
        fn scale(s: &mut Shape, sx: f64, sy: f64, keep_inherited: bool) {
            let f = |v: i64, k: f64| (v as f64 * k).round() as i64;
            (s.x, s.y, s.w, s.h) = (f(s.x, sx), f(s.y, sy), f(s.w, sx), f(s.h, sy));
            for c in &mut s.table_cols { *c = f(*c, sx); }
            for r in &mut s.table_rows { *r = f(*r, sy); }
            s.inherited_frame = if keep_inherited { s.inherited_frame.map(|(x, y, w, h)| (f(x, sx), f(y, sy), f(w, sx), f(h, sy))) } else { None };
            for c in &mut s.children { scale(c, sx, sy, keep_inherited); }
            s.dirty = true;
        }
        self.set_size(w, h);
        // Slides first: once dirty, re-reading placeholders after a master
        // change leaves them alone, so nothing is scaled twice.
        for slide in &mut self.slides {
            for sh in &mut slide.shapes { scale(sh, sx, sy, false); }
            slide.dirty = true;
        }
        for (part, _, _) in self.master_pages() {
            if !self.ensure_master_part(&part) { continue; }
            if let Some(m) = self.master_parts.get_mut(&part) { for sh in &mut m.shapes { scale(sh, sx, sy, true); } }
            let _ = self.master_changed(&part);
        }
    }

    /// Turn a template package opened for editing into a regular presentation.
    pub fn copy_from_template(&mut self) {
        self.pkg.content_types.overrides.insert(
            self.main.clone(),
            "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml".into(),
        );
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

    /// Masters and their layouts, in editing order: (part, name, is_master).
    pub fn master_pages(&self) -> Vec<(String, String, bool)> {
        let mut out = vec![];
        let masters: Vec<String> = self.pkg.rels(&self.main).into_iter().filter(|r| r.short_kind() == "slideMaster").map(|r| r.target).collect();
        for master in masters {
            out.push((master.clone(), String::new(), true));
            for rel in self.pkg.rels(&master).into_iter().filter(|r| r.short_kind() == "slideLayout") {
                let name = self.pkg.text(&rel.target).and_then(|x| parse(&x)).and_then(|e| e.el("cSld").and_then(|c| c.attr("name")).map(String::from)).unwrap_or_default();
                out.push((rel.target, name, false));
            }
        }
        out
    }

    /// The master a master/layout part belongs to.
    pub fn master_of_part(&self, part: &str) -> Option<String> {
        self.master_of(part).or_else(|| self.pkg.rels(&self.main).iter().any(|r| r.short_kind() == "slideMaster" && r.target == part).then(|| part.to_string()))
    }

    /// Add a blank editable master with one blank layout; returns (master, layout).
    pub fn add_master(&mut self, name: &str) -> Result<(String, String), String> {
        let key = (1..=u32::MAX).find(|key| self.pkg.get(&format!("ppt/slideMasters/legacyMaster{key}.xml")).is_none()).ok_or_else(|| "slide master ID space is exhausted".to_string())?;
        let styles = self.pkg.rels(&self.main).iter().find(|r| r.short_kind() == "slideMaster").and_then(|r| {
            let src = self.pkg.text(&r.target)?;
            let root = parse(&src)?;
            let styles = root.el("txStyles")?;
            src.get(styles.span.0..styles.span.1).map(str::to_string)
        }).unwrap_or_default();
        let layout = self.install_master(key, &[], "", &[], &styles);
        if let Some(src) = self.pkg.text(&layout) {
            self.pkg.put(&layout, src.replace(&format!("Legacy master {key}"), &esc(name)), None);
        }
        let master = format!("ppt/slideMasters/legacyMaster{key}.xml");
        self.phs.remove(&master);
        self.phs.remove(&layout);
        self.load_phs(&master);
        self.load_phs(&layout);
        Ok((master, layout))
    }

    /// Add a blank editable layout to `master`; returns its package part.
    pub fn add_master_layout(&mut self, master: &str, name: &str) -> Result<String, String> {
        if self.pkg.text(master).is_none() || !self.pkg.rels(&self.main).iter().any(|r| r.short_kind() == "slideMaster" && r.target == master) {
            return Err("slide master does not exist".into());
        }
        let layout = self.pkg.free_name("ppt/slideLayouts", "slideLayout", "xml");
        let group = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#;
        let xml = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout {NS} type="blank" preserve="1"><p:cSld name="{}"><p:spTree>{group}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#, esc(name));
        self.pkg.put(&layout, xml, Some("application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"));
        self.pkg.set_rels(&layout, &[Rel { id: "rId1".into(), kind: format!("{REL}/slideMaster"), target: master.into(), external: false }]);
        let rid = crate::inheritance::add_rel(&mut self.pkg, master, "slideLayout", &layout);
        let src = self.pkg.text(master).ok_or_else(|| "slide master does not exist".to_string())?;
        let root = parse(&src);
        let old = root.as_ref().and_then(|root| root.el("sldLayoutIdLst"));
        let next_id = old.map(|list| list.els("sldLayoutId").filter_map(|e| e.int("id")).max().unwrap_or(2147483648) + 1).unwrap_or(2147483649);
        let item = format!(r#"<p:sldLayoutId id="{next_id}" r:id="{rid}"/>"#);
        let out = if let Some(list) = old {
            let (a, b) = list.span;
            match src[a..b].rfind("</") {
                Some(end) => format!("{}{item}{}", &src[..a + end], &src[a + end..]),
                None => format!("{}<p:sldLayoutIdLst>{item}</p:sldLayoutIdLst>{}", &src[..a], &src[b..]),
            }
        } else {
            let at = ["<p:transition", "<p:timing", "<p:hf", "<p:txStyles", "</p:sldMaster>"].into_iter().filter_map(|tag| src.find(tag)).min().unwrap_or(src.len());
            format!("{}<p:sldLayoutIdLst>{item}</p:sldLayoutIdLst>{}", &src[..at], &src[at..])
        };
        self.pkg.put(master, out.clone(), None);
        if let Some(model) = self.master_parts.get_mut(master) {
            model.src = out;
        }
        self.phs.remove(master);
        self.styles.remove(master);
        self.load_phs(master);
        Ok(layout)
    }

    /// Delete an unused layout. The last layout of a master and layouts used
    /// by slides are refused.
    pub fn delete_master_layout(&mut self, layout: &str) -> Result<(), String> {
        let master = self.master_of(layout).ok_or_else(|| "slide layout does not exist".to_string())?;
        if self.slides.iter().any(|s| s.layout.as_deref() == Some(layout) || self.layout_of(&s.part).as_deref() == Some(layout)) {
            return Err("layout is used by slides".into());
        }
        let mut rels = self.pkg.rels(&master);
        let layout_rels = rels.iter().filter(|r| r.short_kind() == "slideLayout").count();
        if layout_rels <= 1 {
            return Err("a master needs at least one layout".into());
        }
        let Some(rel) = rels.iter().find(|r| r.short_kind() == "slideLayout" && r.target == layout).cloned() else {
            return Err("slide layout does not exist".into());
        };
        if let Some(src) = self.pkg.text(&master)
            && let Some(root) = parse(&src)
            && let Some(list) = root.el("sldLayoutIdLst")
        {
            for item in list.els("sldLayoutId") {
                if item.attr("r:id") == Some(rel.id.as_str()) {
                    let out = format!("{}{}", &src[..item.span.0], &src[item.span.1..]);
                    self.pkg.put(&master, out.clone(), None);
                    if let Some(model) = self.master_parts.get_mut(&master) {
                        model.src = out;
                    }
                    break;
                }
            }
        }
        rels.retain(|r| !(r.short_kind() == "slideLayout" && r.target == layout));
        self.pkg.set_rels(&master, &rels);
        self.pkg.remove(layout);
        self.pkg.remove(&pureoffice_opc::rels_name(layout));
        self.master_parts.remove(layout);
        self.phs.remove(layout);
        self.styles.remove(layout);
        Ok(())
    }

    /// Delete an unused master and its layouts. The last master and masters
    /// used by slides are refused.
    pub fn delete_master(&mut self, master: &str) -> Result<(), String> {
        let mut main_rels = self.pkg.rels(&self.main);
        let master_count = main_rels.iter().filter(|r| r.short_kind() == "slideMaster").count();
        if master_count <= 1 {
            return Err("a presentation needs at least one master".into());
        }
        let Some(rel) = main_rels.iter().find(|r| r.short_kind() == "slideMaster" && r.target == master).cloned() else {
            return Err("slide master does not exist".into());
        };
        let layouts: Vec<String> = self.pkg.rels(master).into_iter().filter(|r| r.short_kind() == "slideLayout").map(|r| r.target).collect();
        if self.slides.iter().any(|s| {
            let layout = s.layout.clone().or_else(|| self.layout_of(&s.part));
            layout.is_some_and(|layout| layouts.iter().any(|l| l == &layout))
        }) {
            return Err("master is used by slides".into());
        }
        if let Some(src) = self.pkg.text(&self.main)
            && let Some(root) = parse(&src)
            && let Some(list) = root.el("sldMasterIdLst")
        {
            for item in list.els("sldMasterId") {
                if item.attr("r:id") == Some(rel.id.as_str()) {
                    self.pkg.put(&self.main, format!("{}{}", &src[..item.span.0], &src[item.span.1..]), None);
                    break;
                }
            }
        }
        main_rels.retain(|r| !(r.short_kind() == "slideMaster" && r.target == master));
        self.pkg.set_rels(&self.main, &main_rels);
        for layout in layouts {
            self.pkg.remove(&layout);
            self.pkg.remove(&pureoffice_opc::rels_name(&layout));
            self.master_parts.remove(&layout);
            self.phs.remove(&layout);
            self.styles.remove(&layout);
        }
        self.pkg.remove(master);
        self.pkg.remove(&pureoffice_opc::rels_name(master));
        self.master_parts.remove(master);
        self.phs.remove(master);
        self.styles.remove(master);
        Ok(())
    }

    /// The master part governing slide `ix`.
    pub fn master_part_for_slide(&self, ix: usize) -> Option<String> {
        let layout = self.slides.get(ix)?.layout.clone().or_else(|| self.layout_of(&self.slides[ix].part));
        layout.as_deref().and_then(|l| self.master_of(l)).or_else(|| self.pkg.rels(&self.main).into_iter().find(|r| r.short_kind() == "slideMaster").map(|r| r.target))
    }

    /// Parse a master/layout into editable shapes. The result is false when
    /// the part exists but contains objects this editor would have to rewrite
    /// lossily; it can still be inspected read-only.
    pub fn ensure_master_part(&mut self, part: &str) -> bool {
        if let Some(model) = self.master_parts.get(part) {
            return model.editable;
        }
        let Some(src) = self.pkg.text(part) else { return false };
        let Some(root) = parse(&src) else { return false };
        let Some(tree) = root.path(&["cSld", "spTree"]) else { return false };
        let is_layout = root.local() == "sldLayout" || part.contains("/slideLayouts/");
        let master = if is_layout { self.master_of(part) } else { Some(part.to_string()) };
        let layout = is_layout.then(|| part.to_string());
        for p in [&layout, &master].into_iter().flatten() {
            self.load_phs(p);
        }
        let ctx = Ctx { theme: &self.theme, layout: layout.as_ref().and_then(|l| self.phs.get(l)), master: master.as_ref().and_then(|m| self.phs.get(m)), styles: master.as_ref().and_then(|m| self.styles.get(m)), rels: self.pkg.rels(part), pkg: &self.pkg };
        let mut shapes = vec![];
        let mut editable = true;
        for child in &tree.kids {
            if matches!(child.local(), "nvGrpSpPr" | "grpSpPr" | "extLst") {
                continue;
            }
            let Some(mut shape) = read_shape(child, &src, &ctx) else { editable = false; continue };
            if shape.ph.is_some() && let Some(t) = shape.text.as_mut() { t.record_list_style(); }
            fn unsupported(shape: &Shape) -> bool {
                matches!(shape.kind, Kind::Chart | Kind::SmartArt | Kind::Other) || shape.diagram_parts.is_some() || shape.children.iter().any(unsupported)
            }
            if unsupported(&shape) {
                editable = false;
            }
            shapes.push(shape);
        }
        let bg = bg_color(&root, &self.theme);
        self.master_parts.insert(part.to_string(), PartEdit { src, shapes, bg, bg_dirty: false, dirty: false, editable });
        editable
    }

    pub fn master_part_editable(&self, part: &str) -> bool {
        self.master_parts.get(part).is_some_and(|p| p.editable)
    }

    pub fn master_shapes(&self, part: &str) -> Option<&[Shape]> {
        self.master_parts.get(part).map(|p| p.shapes.as_slice())
    }

    /// Non-placeholder decorations a layout inherits from its master.
    pub fn master_backdrop_shapes(&mut self, part: &str) -> Vec<Shape> {
        let hide = self.pkg.text(part).and_then(|x| parse(&x)).is_some_and(|r| matches!(r.attr("showMasterSp"), Some("0" | "false")));
        if hide { return vec![]; }
        let Some(master) = self.master_of(part).filter(|m| m != part) else { return vec![] };
        self.ensure_master_part(&master);
        self.master_parts.get(&master).map(|p| p.shapes.iter().filter(|s| s.ph.is_none()).cloned().collect()).unwrap_or_default()
    }

    pub fn master_shapes_mut(&mut self, part: &str) -> Option<&mut Vec<Shape>> {
        self.master_parts.get_mut(part).filter(|p| p.editable).map(|p| &mut p.shapes)
    }

    pub fn master_next_shape_id(&self, part: &str) -> u32 {
        fn max(v: &[Shape]) -> u32 {
            v.iter().map(|s| s.id.max(max(&s.children))).max().unwrap_or(1)
        }
        self.master_parts.get(part).map(|p| max(&p.shapes) + 1).unwrap_or(2)
    }

    /// Effective background of a master or layout while editing it.
    pub fn master_background(&self, part: &str) -> Rgb {
        if let Some(c) = self.master_parts.get(part).and_then(|p| p.bg) {
            return c;
        }
        if let Some(master) = self.master_of(part)
            && master != part
        {
            return self.master_background(&master);
        }
        0xFFFFFF
    }

    pub fn set_master_background(&mut self, part: &str, bg: Option<Rgb>) {
        if let Some(model) = self.master_parts.get_mut(part).filter(|p| p.editable) {
            model.bg = bg;
            model.bg_dirty = true;
            model.dirty = true;
        }
    }

    /// Mark a master/layout edited, mirror its XML into the in-memory package
    /// and refresh clean placeholder shapes so inheritance follows immediately.
    pub fn master_changed(&mut self, part: &str) -> Result<(), String> {
        let placeholders_changed = {
            let Some(model) = self.master_parts.get_mut(part).filter(|p| p.editable) else { return Err("master part is read-only".into()) };
            for shape in &mut model.shapes {
                propagate_group_dirty(shape)?;
            }
            fn model_placeholders(shapes: &[Shape], out: &mut HashMap<u32, String>) {
                for shape in shapes {
                    if shape.ph.is_some() { out.insert(shape.id, shape_xml(shape)); }
                    model_placeholders(&shape.children, out);
                }
            }
            fn xml_placeholders(el: &El, src: &str, out: &mut HashMap<u32, String>) {
                for child in &el.kids {
                    if child.find("ph").is_some()
                        && let Some(id) = child.find("cNvPr").and_then(|e| e.int("id")).and_then(|id| u32::try_from(id).ok())
                        && let Some(xml) = src.get(child.span.0..child.span.1)
                    {
                        out.insert(id, xml.to_string());
                    }
                    xml_placeholders(child, src, out);
                }
            }
            let before = parse(&model.src).and_then(|root| root.path(&["cSld", "spTree"]).map(|tree| {
                let mut ids = HashMap::new();
                xml_placeholders(tree, &model.src, &mut ids);
                ids
            })).unwrap_or_default();
            let mut after = HashMap::new();
            model_placeholders(&model.shapes, &mut after);
            model.dirty = true;
            before != after
        };
        self.sync_master_part(part)?;
        if placeholders_changed {
            self.refresh_inherited_shapes();
        }
        Ok(())
    }

    fn sync_master_part(&mut self, part: &str) -> Result<(), String> {
        let Some(model) = self.master_parts.get(part) else { return Ok(()) };
        let xml = write_master_part(part, model);
        self.pkg.put(part, xml.clone(), None);
        if let Some(model) = self.master_parts.get_mut(part) {
            model.src = xml;
        }
        self.phs.remove(part);
        self.styles.remove(part);
        self.load_phs(part);
        Ok(())
    }

    fn write_master_parts(&mut self) -> Result<(), String> {
        let parts: Vec<String> = self.master_parts.iter().filter(|(_, p)| p.dirty).map(|(part, _)| part.clone()).collect();
        for part in parts {
            {
                let Some(model) = self.master_parts.get_mut(&part) else { continue };
                if !model.editable {
                    return Err(format!("{part} contains unsupported objects and cannot be saved after editing"));
                }
                for shape in &mut model.shapes {
                    propagate_group_dirty(shape)?;
                }
            }
            let Some(model) = self.master_parts.get(&part) else { continue };
            let xml = write_master_part(&part, model);
            self.pkg.put(&part, xml.clone(), None);
            if let Some(model) = self.master_parts.get_mut(&part) {
                model.src = xml;
                for shape in &mut model.shapes {
                    settle_shape(shape);
                }
                model.bg_dirty = false;
                model.dirty = false;
            }
            self.phs.remove(&part);
            self.styles.remove(&part);
            self.load_phs(&part);
        }
        Ok(())
    }

    /// Re-read clean placeholder shapes against current layout/master XML.
    /// Dirty shapes (including untouched shapes inside a dirty group) are left alone.
    fn refresh_inherited_shapes(&mut self) {
        let mut slides = std::mem::take(&mut self.slides);
        for slide in &mut slides {
            let layout = slide.layout.clone();
            let master = layout.as_deref().and_then(|l| self.master_of(l));
            for p in [&layout, &master].into_iter().flatten() {
                self.load_phs(p);
            }
            let ctx = Ctx { theme: &self.theme, layout: layout.as_ref().and_then(|l| self.phs.get(l)), master: master.as_ref().and_then(|m| self.phs.get(m)), styles: master.as_ref().and_then(|m| self.styles.get(m)), rels: self.pkg.rels(&slide.part), pkg: &self.pkg };
            fn refresh(shape: &mut Shape, ctx: &Ctx) -> bool {
                let mut child_dirty = false;
                for child in &mut shape.children {
                    child_dirty |= refresh(child, ctx);
                }
                if shape.dirty || child_dirty || shape.raw.is_empty() {
                    // Local edits (text) leave an inherited frame inherited: follow the
                    // layout. Once its placeholder is gone the frame becomes the shape's own.
                    if shape.frame_inherited() {
                        shape.inherited_frame = inherited_xfrm(&shape.ph, ctx);
                        if let Some((x, y, w, h)) = shape.inherited_frame { (shape.x, shape.y, shape.w, shape.h) = (x, y, w, h); }
                    }
                    // Likewise the formatting its text still inherits.
                    if let (Some((t, i)), Some(text)) = (shape.ph.clone(), shape.text.as_mut()) {
                        for p in &mut text.paras { p.follow_inherited(inherited_style(ctx, Some((&t, i)), p.level)); }
                    }
                    return true;
                }
                if let Some(el) = parse(&shape.raw)
                    && let Some(next) = read_shape(&el, &shape.raw, ctx)
                {
                    *shape = next;
                }
                false
            }
            for shape in &mut slide.shapes {
                refresh(shape, &ctx);
            }
        }
        self.slides = slides;
    }

    /// Insert a slide after `after` (None = at the end) using `layout`: its
    /// title and body placeholders become empty text shapes.
    pub fn add_slide(&mut self, after: Option<usize>, layout: Option<&str>) -> usize {
        let layouts = self.layouts();
        let layout = layout.map(String::from).or_else(||self.insertion_layout(after)).or_else(|| layouts.iter().find(|l| l.1.contains("Title and Content") || l.1.contains("标题和内容")).or(layouts.get(1)).or(layouts.first()).map(|l| l.0.clone()));
        let part = self.pkg.free_name("ppt/slides", "slide", "xml");
        let mut tree = String::new();
        let mut source=layout.as_deref().and_then(|l|self.pkg.text(l)).and_then(|x|parse(&x));
        if source.as_ref().and_then(|r|r.path(&["cSld","spTree"])).is_some_and(|t|!t.els("sp").any(|s|s.path(&["nvSpPr","nvPr","ph"]).is_some()))&&let Some(master)=layout.as_deref().and_then(|l|self.master_of(l))&&let Some(id)=master.strip_prefix("ppt/slideMasters/legacyMaster").and_then(|s|s.strip_suffix(".xml"))&&self.pkg.get(&format!("pureoffice/legacy-ppt-master-{id}.bin")).is_some() {source=self.pkg.text(&master).and_then(|x|parse(&x));}
        if let Some(l) = source {
            let mut id = 2;
            for sp in l.path(&["cSld", "spTree"]).map(|t| t.els("sp").collect::<Vec<_>>()).unwrap_or_default() {
                let Some(ph) = sp.path(&["nvSpPr", "nvPr", "ph"]) else { continue };
                let t = ph.attr("type").unwrap_or("obj");
                if !matches!(t, "title" | "ctrTitle" | "body" | "subTitle" | "obj") {
                    continue;
                }
                let idx = ph.attr("idx").map(|i| format!(r#" idx="{i}""#)).unwrap_or_default();
                let ty = format!(r#" type="{t}""#);
                tree.push_str(&format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph{ty}{idx}/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr/><a:t></a:t></a:r><a:endParaRPr lang="zh-CN"/></a:p></p:txBody></p:sp>"#, esc(sp.path(&["nvSpPr", "cNvPr"]).and_then(|c| c.attr("name")).unwrap_or("Placeholder"))));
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
        self.slides.insert(at, slide.into());
        self.order_dirty = true;
        self.refresh_fields();
        at
    }

    pub fn delete_slide(&mut self, ix: usize) {
        if ix < self.slides.len() && self.slides.len() > 1 {
            let s = self.slides.remove(ix);
            self.refresh_fields();
            // The section keeps going from the next slide, unless that one starts its own.
            if s.section.is_some() && let Some(next) = self.slides.get_mut(ix) && next.section.is_none() { next.section = s.section.clone(); }
            self.removed.push(s.into_inner().part);
            self.order_dirty = true;
        }
    }

    pub fn move_slide(&mut self, from: usize, to: usize) {
        if from < self.slides.len() && to < self.slides.len() && from != to {
            let mut s = self.slides.remove(from);
            // A section start stays where it was: the next slide takes it over,
            // and a slide moved to the front joins the first section. The only
            // slide of a section takes it along (there are no empty sections).
            if s.section.is_some() && let Some(next) = self.slides.get_mut(from) && next.section.is_none() { next.section = s.section.take(); }
            self.slides.insert(to, s);
            if to == 0 && self.slides.len() > 1 && self.slides[0].section.is_none() { self.slides[0].section = self.slides[1].section.take(); }
            self.order_dirty = true;
            self.refresh_fields();
        }
    }

    /// A copy of slide `ix` right after it.
    pub fn duplicate_slide(&mut self, ix: usize) -> usize {
        let Some(s) = self.slides.get(ix).cloned() else { return ix };
        let part = self.pkg.free_name("ppt/slides", "slide", "xml");
        let bytes = self.pkg.get(&s.part).map(|b| b.to_vec()).unwrap_or_default();
        self.pkg.put(&part, bytes, Some(SLIDE_CT));
        let mut rels = self.pkg.rels(&s.part);
        let mut copies=HashMap::new();
        for rel in &rels {
            if rel.external || !matches!(rel.short_kind(),"chart"|"diagramData"|"diagramLayout"|"diagramQuickStyle"|"diagramColors"|"diagramDrawing") || copies.contains_key(&rel.target) { continue; }
            let Some(bytes)=self.pkg.get(&rel.target).map(<[u8]>::to_vec) else {continue};
            let (dir,file)=rel.target.rsplit_once('/').unwrap_or(("",rel.target.as_str())); let (stem,ext)=file.rsplit_once('.').unwrap_or((file,"xml"));
            let target=self.pkg.free_name(dir,stem.trim_end_matches(|c:char|c.is_ascii_digit()),ext); let ct=self.pkg.content_type(&rel.target).map(str::to_string);
            self.pkg.put(&target,bytes,ct.as_deref()); copies.insert(rel.target.clone(),target);
        }
        for (old,new) in &copies {
            let mut nested=self.pkg.rels(old); for rel in &mut nested { if !rel.external && let Some(target)=copies.get(&rel.target) {rel.target=target.clone();} }
            self.pkg.set_rels(new,&nested);
        }
        for rel in &mut rels { if !rel.external && let Some(target)=copies.get(&rel.target) {rel.target=target.clone();} }
        self.pkg.set_rels(&part, &rels.into_iter().filter(|r| r.short_kind() != "notesSlide").collect::<Vec<_>>());
        let mut copy = s;
        copy.section = None;
        if copy.animations.editable()&&!copy.animations.effects.is_empty() {
            fn collect(shapes:&[Shape],ids:&mut Vec<u32>) {for s in shapes {ids.push(s.id);if s.diagram_parts.is_none(){collect(&s.children,ids);}}}
            let mut ids=vec![];collect(&copy.shapes,&mut ids);
            let base=ids.iter().copied().max().unwrap_or(1).saturating_add(1);
            let map:HashMap<_,_>=ids.iter().copied().enumerate().filter_map(|(i,id)|base.checked_add(i as u32).map(|new|(id,new))).collect();
            if map.len()==ids.len() {
                fn change(shapes:&mut [Shape],map:&HashMap<u32,u32>) {for s in shapes {if let Some(id)=map.get(&s.id){s.id = *id;}
                    if let Some(refs)=&mut s.connector_refs{refs.start_id=map.get(&refs.start_id).copied().unwrap_or(refs.start_id);refs.end_id=map.get(&refs.end_id).copied().unwrap_or(refs.end_id);}s.raw=animation::remap_xml(&s.raw,map);if s.diagram_parts.is_none(){change(&mut s.children,map);}}}
                change(&mut copy.shapes,&map);copy.src=animation::remap_xml(&copy.src,&map);
                for a in &mut copy.animations.effects {a.shape=map[&a.shape];}
                copy.animations.dirty=true;copy.dirty=true;
            }
        }
        fn remap(shapes:&mut [Shape],parts:&HashMap<String,String>) { for shape in shapes {
            if let Some(part)=&mut shape.chart_part && let Some(new)=parts.get(part) {*part=new.clone();}
            if let Some(p)=&mut shape.diagram_parts {for part in [&mut p.data,&mut p.layout,&mut p.quick_style,&mut p.colors,&mut p.drawing] {if let Some(new)=parts.get(&part.part) {part.part=new.clone();}}}
            remap(&mut shape.children,parts);
        } }
        remap(&mut copy.shapes,&copies);
        copy.part = part;
        copy.notes_dirty = !copy.notes.is_empty();
        copy.comments_dirty = !copy.comments.is_empty();
        self.slides.insert(ix + 1, copy);
        self.order_dirty = true;
        self.refresh_fields();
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

    /// 超链接: the relationship id of an external hyperlink to `url` from
    /// slide `ix` (reusing one that already points there).
    pub fn link_rel(&mut self, ix: usize, url: &str) -> String {
        let sp = self.slides[ix].part.clone();
        self.part_link_rel(&sp, url)
    }

    /// The same from any part with text (a slide, layout or master).
    pub fn part_link_rel(&mut self, part: &str, url: &str) -> String {
        let mut rels = self.pkg.rels(part);
        if let Some(r) = rels.iter().find(|r| r.external && r.kind.ends_with("/hyperlink") && r.target == url) { return r.id.clone(); }
        let id = next_rel_id(&rels);
        rels.push(Rel { id: id.clone(), kind: format!("{REL}/hyperlink"), target: url.into(), external: true });
        self.pkg.set_rels(part, &rels);
        id
    }

    /// Insert an editable native chart on slide `ix`; returns its shape id.
    pub fn add_chart(&mut self, ix: usize, chart: Chart) -> Result<u32,String> {
        chart.validate().map_err(str::to_string)?;
        let slide=self.slides.get(ix).ok_or_else(||"Chart target slide does not exist".to_string())?.part.clone();
        fn max_id(shapes:&[Shape])->u32{let mut max=1;let mut pending:Vec<_>=shapes.iter().collect();while let Some(shape)=pending.pop(){max=max.max(shape.id);pending.extend(shape.children.iter());}max}
        let id=max_id(&self.slides[ix].shapes).checked_add(1).ok_or_else(||"Slide shape ID space is exhausted".to_string())?;
        let part = self.pkg.free_name("ppt/charts", "chart", "xml");
        let xml=chart.to_xml();
        self.pkg.put(&part, xml, Some(CHART_CT));
        let mut rels = self.pkg.rels(&slide);
        let rid = next_rel_id(&rels);
        rels.push(Rel { id: rid.clone(), kind: format!("{REL}/chart"), target: part.clone(), external: false });
        self.pkg.set_rels(&slide, &rels);
        let mut shape = Shape::new(id, &format!("Chart {id}"), "rect", (1524000, 1524000, 6096000, 3657600));
        shape.kind = Kind::Chart;
        shape.chart = Some(chart);
        shape.chart_part = Some(part);
        shape.embed = Some(rid);
        self.slides[ix].shapes.push(shape);
        self.slides[ix].dirty = true;
        Ok(id)
    }

    /// Insert editable native SmartArt on slide `ix`; returns its shape id.
    pub fn add_smart_art(&mut self, ix: usize, art: smartart::SmartArt) -> Result<u32,String> {
        art.validate()?;
        let slide = self.slides.get(ix).ok_or_else(||"SmartArt target slide does not exist".to_string())?.part.clone();
        fn max_id(shapes:&[Shape])->u32{let mut max=1;let mut pending:Vec<_>=shapes.iter().collect();while let Some(shape)=pending.pop(){max=max.max(shape.id);pending.extend(shape.children.iter());}max}
        let id=max_id(&self.slides[ix].shapes).checked_add(1).ok_or_else(||"Slide shape ID space is exhausted".to_string())?;
        let (x, y, w, h) = (1524000, 1524000, 6096000, 3657600);
        let parts = smartart_ooxml::create(&mut self.pkg, &slide, &art, w, h)?;
        let mut shape = Shape::new(id, &format!("SmartArt {id}"), "rect", (x, y, w, h));
        shape.kind = Kind::SmartArt;
        shape.smart_art = Some(art);
        shape.diagram_parts = Some(parts);
        self.slides[ix].shapes.push(shape);
        self.slides[ix].dirty = true;
        Ok(id)
    }

    pub fn remove_chart(&mut self, ix: usize, id: u32) -> bool {
        let Some(slide) = self.slides.get_mut(ix) else { return false };
        let Some(at) = slide.shapes.iter().position(|s| s.id == id && s.kind == Kind::Chart) else { return false };
        let shape = slide.shapes.remove(at);
        slide.dirty = true;
        if let Some(rid) = shape.embed
            && !slide.shapes.iter().any(|s| s.embed.as_deref() == Some(&rid))
        {
            let mut rels = self.pkg.rels(&slide.part);
            rels.retain(|r| r.id != rid);
            self.pkg.set_rels(&slide.part, &rels);
        }
        if let Some(part) = shape.chart_part
            && !self.slides.iter().flat_map(|s| &s.shapes).any(|s| s.chart_part.as_deref() == Some(&part))
        {
            self.pkg.remove(&part);
        }
        true
    }

    pub fn next_shape_id(&self, ix: usize) -> u32 {
        fn max(v: &[Shape]) -> u32 {
            v.iter().map(|s| s.id.max(max(&s.children))).max().unwrap_or(1)
        }
        max(&self.slides[ix].shapes) + 1
    }
    fn checked_next_shape_id(&self,ix:usize)->Result<u32,String>{fn max(v:&[Shape])->u32{v.iter().map(|s|s.id.max(max(&s.children))).max().unwrap_or(1)}self.slides.get(ix).ok_or_else(||"slide index is out of range".to_string())?;max(&self.slides[ix].shapes).checked_add(1).ok_or_else(||"shape ID space is exhausted".into())}

    fn foreign_copy_package(&self,source:&Shape)->Result<Package,String>{
        let mut pkg=self.pkg.clone();
        if let Some(parts)=&source.diagram_parts
            && parts.foreign_text.as_ref().is_some_and(|model|model.labels.iter().any(|label|label.text!=label.original))
            && let Some((data_part,data,drawing_part,drawing))=smartart_ooxml::prepare_foreign_text(parts)?{
            pkg.put(&data_part,data,Some("application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml"));
            pkg.put(&drawing_part,drawing,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));
        }
        Ok(pkg)
    }

    pub fn editable_cache_copy(&self,ix:usize,source:&Shape)->Result<Shape,String>{
        if self.slides.get(ix).is_none(){return Err("slide index is out of range".into());}
        let parts=source.diagram_parts.as_ref().filter(|_|source.smart_art.is_none()).ok_or_else(||"selection has no foreign SmartArt cache".to_string())?;
        if !self.pkg.has(&parts.drawing.part){return Err("foreign cached drawing is missing".into());}
        let pkg=self.foreign_copy_package(source)?;let drawing=pkg.text(&parts.drawing.part).ok_or_else(||"foreign cached drawing is missing".to_string())?;let ctx=Ctx{theme:&self.theme,layout:None,master:None,styles:None,rels:pkg.rels(&parts.drawing.part),pkg:&pkg};
        let mut children=smartart_ooxml::cache_children_strict(&drawing,(source.x,source.y,source.w,source.h),&ctx)?;
        fn supported(shape:&Shape)->Result<(),String>{if !matches!(shape.kind,Kind::Shape|Kind::Group){return Err(format!("unsupported cached shape kind {:?}",shape.kind));}
        if shape.image.is_some()||shape.chart.is_some()||shape.smart_art.is_some()||shape.diagram_parts.is_some()||shape.embed.is_some()||!shape.table.is_empty(){return Err("cached shape contains unsupported linked or embedded content".into());}
        if shape.geom=="custom"&&shape.freeform.is_none(){return Err("cached custom geometry cannot be represented as an editable shape".into());}
        if shape.path.is_some()&&shape.freeform.is_none(){return Err("cached freeform path cannot be represented without loss".into());}
        if shape.connector_refs.is_some()&&shape.kind!=Kind::Shape{return Err("cached connector reference is attached to a non-shape".into());}for child in &shape.children{supported(child)?;}Ok(())}
        for child in &children{supported(child)?;}
        let mut ids=HashSet::new();fn gather(shape:&Shape,ids:&mut HashSet<u32>)->Result<(),String>{if shape.id==0||!ids.insert(shape.id){return Err("cached drawing has missing or duplicate shape IDs".into());}for c in &shape.children{gather(c,ids)?;}Ok(())}for child in &children{gather(child,&mut ids)?;}
        let base=self.checked_next_shape_id(ix)?;let mut next=base.checked_add(1).ok_or_else(||"shape ID space is exhausted".to_string())?;let mut remap=HashMap::new();fn allocate(shape:&mut Shape,next:&mut u32,remap:&mut HashMap<u32,u32>)->Result<(),String>{let old=shape.id;let id= *next;*next=next.checked_add(1).ok_or_else(||"shape ID space is exhausted".to_string())?;remap.insert(old,id);shape.id=id;shape.raw.clear();shape.dirty=true;shape.restyled=true;for child in &mut shape.children{allocate(child,next,remap)?;}Ok(())}for child in &mut children{allocate(child,&mut next,&mut remap)?;}
        fn reconnect(shape:&mut Shape,remap:&HashMap<u32,u32>)->Result<(),String>{if let Some(refs)=&mut shape.connector_refs{refs.start_id= *remap.get(&refs.start_id).ok_or_else(||format!("cached connector references missing shape {}",refs.start_id))?;refs.end_id= *remap.get(&refs.end_id).ok_or_else(||format!("cached connector references missing shape {}",refs.end_id))?;}for child in &mut shape.children{reconnect(child,remap)?;}Ok(())}for child in &mut children{reconnect(child,&remap)?;}
        let mut group=Shape::new(base,"Editable cache copy","rect",(source.x,source.y,source.w,source.h));group.kind=Kind::Group;group.rot=source.rot;group.flip_h=source.flip_h;group.flip_v=source.flip_v;group.children=children;group.dirty=true;group.raw.clear();Ok(group)
    }

    pub fn execute_foreign_layout_copy(&self,ix:usize,source:&Shape)->Result<Shape,String>{
        if self.slides.get(ix).is_none(){return Err("slide index is out of range".into());}
        let parts=source.diagram_parts.as_ref().filter(|_|source.smart_art.is_none()).ok_or_else(||"selection has no foreign SmartArt data/layout".to_string())?;if !self.pkg.has(&parts.data.part)||!self.pkg.has(&parts.layout.part){return Err("foreign SmartArt data or layout is missing".into());}
        let pkg=self.foreign_copy_package(source)?;let mut children=foreign_layout::execute(&pkg,parts,(source.x,source.y,source.w,source.h))?;let base=self.checked_next_shape_id(ix)?;let mut next=base.checked_add(1).ok_or_else(||"shape ID space is exhausted".to_string())?;fn assign(shape:&mut Shape,next:&mut u32)->Result<(),String>{shape.id= *next;*next=next.checked_add(1).ok_or_else(||"shape ID space is exhausted".to_string())?;shape.dirty=true;shape.raw.clear();for child in &mut shape.children{assign(child,next)?;}Ok(())}for child in &mut children{assign(child,&mut next)?;}
        let mut group=Shape::new(base,"Execute layout copy","rect",(source.x,source.y,source.w,source.h));group.kind=Kind::Group;group.rot=source.rot;group.flip_h=source.flip_h;group.flip_v=source.flip_v;group.children=children;Ok(group)
    }

    fn validate_chart_models(&self)->Result<HashMap<String,String>,String>{
        let mut chart_writes=HashMap::new();
        for slide in &self.slides {
            let mut pending:Vec<_>=slide.shapes.iter().collect();
            while let Some(shape)=pending.pop(){
                if shape.kind==Kind::Chart||shape.chart.is_some()||shape.chart_part.is_some(){
                    if shape.kind!=Kind::Chart{return Err("Chart model or part is attached to a non-chart shape".into());}
                    let chart=shape.chart.as_ref().ok_or_else(||"Editable chart shape is missing its model".to_string())?;
                    chart.validate().map_err(str::to_string)?;
                    let part=shape.chart_part.as_deref().ok_or_else(||"Editable chart shape is missing its part".to_string())?;
                    if !self.pkg.has(part){return Err("Editable chart part is missing from the package".into());}
                    if self.pkg.content_type(part)!=Some(CHART_CT){return Err("Editable chart part has an invalid content type".into());}
                    let rid=shape.embed.as_deref().ok_or_else(||"Editable chart shape is missing its relationship".to_string())?;
                    let rel=self.pkg.target(&slide.part,rid).ok_or_else(||"Editable chart relationship is missing".to_string())?;
                    if rel.external||rel.short_kind()!="chart"||rel.target!=part{return Err("Editable chart relationship does not match its chart part".into());}
                    let source=self.pkg.text(part).ok_or_else(||"Editable chart part is not valid XML text".to_string())?;
                    if supported_chart(&source).as_ref()!=Some(chart){chart_writes.insert(part.to_string(),chart_xml::prepare_changed_chart(&source,chart)?);}
                }
                pending.extend(shape.children.iter());
            }
        }
        Ok(chart_writes)
    }

    pub fn save(&mut self) -> Result<Vec<u8>, String> {
        self.drop_dangling_jumps();
        self.write_master_parts()?;
        let mut slides=self.slides.clone();for slide in &mut slides {if any_shape(&slide.shapes,&|s|s.dirty) {for shape in &mut slide.shapes {propagate_group_dirty(shape)?;}}}self.slides=slides;
        let chart_writes=self.validate_chart_models()?;
        fn validate_native(pkg:&Package,candidate:&mut Package,shapes:&[Shape])->Result<(),String>{
            let mut pending:Vec<_>=shapes.iter().collect();
            while let Some(shape)=pending.pop(){
                if shape.dirty&&shape.kind==Kind::Group&&shape.diagram_parts.is_none()&&!shape.raw.is_empty(){group_children_xml(shape)?;}
                if shape.kind==Kind::SmartArt&&shape.smart_art.is_none(){return Err("Native SmartArt is missing its model".into());}
                if let Some(art)=&shape.smart_art{if shape.kind!=Kind::SmartArt{return Err("SmartArt model is attached to a non-SmartArt shape".into());}art.validate()?;let parts=shape.diagram_parts.as_ref().ok_or_else(||"Native SmartArt is missing its diagram parts".to_string())?;if !smartart_ooxml::valid_parts(pkg,parts){return Err("Native SmartArt diagram parts are invalid or incomplete".into());}let existing=smartart_ooxml::model(pkg,parts).ok_or_else(||"Native SmartArt diagram parts are invalid or incomplete".to_string())?;if existing!=*art{smartart_ooxml::prepare_write(candidate,parts,art,shape.w,shape.h)?;}}
                pending.extend(shape.children.iter());
            }
            Ok(())
        }
        fn validate_native_candidate(pkg:&Package,shapes:&[Shape])->Result<(),String>{let mut pending:Vec<_>=shapes.iter().collect();while let Some(shape)=pending.pop(){if let Some(art)=&shape.smart_art{let parts=shape.diagram_parts.as_ref().ok_or_else(||"Native SmartArt is missing its diagram parts".to_string())?;if smartart_ooxml::model(pkg,parts).as_ref()!=Some(art){return Err("Native SmartArt candidate parts do not match their models".into());}}pending.extend(shape.children.iter());}Ok(())}
        let mut native_candidate=self.pkg.clone();for slide in &self.slides{validate_native(&self.pkg,&mut native_candidate,&slide.shapes)?;}
        for slide in &self.slides{validate_native_candidate(&native_candidate,&slide.shapes)?;}
        fn prepare(shapes: &[Shape], seen: &mut HashSet<String>, writes: &mut Vec<(String,Vec<u8>,String,Vec<u8>)>) -> Result<(),String> {
            for shape in shapes {
                if let Some(parts)=&shape.diagram_parts
                    && let Some((data_part,data,drawing_part,drawing))=smartart_ooxml::prepare_foreign_text(parts)?
                {
                    if !seen.insert(data_part.clone()) || !seen.insert(drawing_part.clone()) { return Err("外来图示数据或缓存部件由多个可编辑图框共享 / foreign diagram data or cache part is shared by editable frames".into()); }
                    writes.push((data_part,data,drawing_part,drawing));
                }
                prepare(&shape.children,seen,writes)?;
            }
            Ok(())
        }
        let prepared = (|| {
            let mut seen=HashSet::new();
            let mut writes=Vec::new();
            for slide in &self.slides { prepare(&slide.shapes,&mut seen,&mut writes)?; }
            Ok::<_,String>(writes)
        })();
        let foreign_writes=prepared?;
        self.pkg=native_candidate;
        for (data_part,data,drawing_part,drawing) in foreign_writes {
            self.pkg.put(&data_part,data,Some("application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml"));
            self.pkg.put(&drawing_part,drawing,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));
        }
        if self.view.dirty { self.write_view(); }
        if self.shows_dirty { self.write_custom_shows(); }
        if self.slides.iter().any(|s| s.comments_dirty) {
            self.write_comments();
            for s in &mut self.slides { if s.comments_dirty { s.comments_dirty = false; } }
        }
        for i in 0..self.slides.len() {
            if self.slides[i].notes_dirty {
                self.write_notes(i);
                self.slides[i].notes_dirty = false;
            }
        }
        fn write_charts(pkg: &mut Package, shapes: &[Shape],writes:&HashMap<String,String>) {
            for sh in shapes {
                if let Some(part)=&sh.chart_part
                    && let Some(xml)=writes.get(part)
                {
                    pkg.put(part,xml.clone(),Some(CHART_CT));
                }
                write_charts(pkg, &sh.children,writes);
            }
        }
        for s in &mut self.slides {
            if !s.animations.effects.is_empty() {let s=&mut **s;s.animations.reconcile(&s.shapes);}
            write_charts(&mut self.pkg, &s.shapes,&chart_writes);
            if !s.dirty&&!s.animations.dirty {
                continue;
            }
            let s=&mut **s;
            let xml = write_slide(s, &self.pkg);
            self.pkg.put(&s.part, xml.clone(), Some(SLIDE_CT));
            s.src = xml;
            s.animations.dirty=false;
            for sh in &mut s.shapes {settle_shape(sh);}
            s.dirty = false;
            s.bg_dirty = false;
        }
        if self.order_dirty {
            self.write_order();
            self.order_dirty = false;
        }
        self.pkg.write_checked().map_err(|error|error.to_string())
    }

    /// Save to a supported presentation format, normalizing the main content type.
    pub fn save_as(&mut self, kind: FileKind) -> Result<Vec<u8>, String> {
        let _chart_writes=self.validate_chart_models()?;
        if let Some(e)=self.compatibility_report(kind).error() {return Err(e);}
        let content_type = match kind {
            FileKind::Pptx => "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
            FileKind::Pptm => "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml",
            FileKind::Potx => "application/vnd.openxmlformats-officedocument.presentationml.template.main+xml",
            FileKind::Ppsx => "application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml",
            FileKind::Ppt => {let bytes=ppt::export(self);ppt::validate_export(&bytes)?;return Ok(bytes);}
            _ => return Err(format!("Unsupported presentation output format: .{}", kind.ext())),
        };
        let previous=self.pkg.content_types.overrides.insert(self.main.clone(),content_type.into());
        match self.save() {
            Ok(bytes)=>Ok(bytes),
            Err(error)=>{
                if let Some(previous)=previous { self.pkg.content_types.overrides.insert(self.main.clone(),previous); }
                else { self.pkg.content_types.overrides.remove(&self.main); }
                Err(error)
            }
        }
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
            // Its comments, unless a slide still uses the part (a copy not yet saved).
            for c in self.pkg.rels(&part).into_iter().filter(|r| r.short_kind() == "comments") {
                if !self.slides.iter().any(|s| self.pkg.rels(&s.part).iter().any(|r| r.target == c.target)) { self.pkg.remove(&c.target); }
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
        let sections = self.section_ext();
        self.pkg.set_rels(&self.main, &rels);
        if let Some(x) = self.pkg.text(&self.main) {
            let out = match xml::child_span(&x, "sldIdLst") {
                Some((a, b)) => format!("{}{list}{}", &x[..a], &x[b..]),
                None => {
                    let at = x.find("<p:sldSz").unwrap_or(x.len());
                    format!("{}{list}{}", &x[..at], &x[at..])
                }
            };
            self.pkg.put(&self.main, set_section_ext(&out, &sections), None);
        }
        // The relationship ids changed: the custom shows follow them.
        self.write_custom_shows();
    }

    /// The `p14:sectionLst` extension for the current order (ids 256 + i, as
    /// `write_order` numbers them); empty when there are no sections. Slides
    /// before the first section go into an unnamed one, as PowerPoint requires.
    fn section_ext(&self) -> String {
        if self.slides.iter().all(|s| s.section.is_none()) { return String::new(); }
        let mut out = format!(r#"<p:ext uri="{SECTION_EXT}"><p14:sectionLst xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main">"#);
        let mut open = false;
        for (i, s) in self.slides.iter().enumerate() {
            if i == 0 || s.section.is_some() {
                if open { out.push_str("</p14:sldIdLst></p14:section>"); }
                let (name, id) = s.section.clone().unwrap_or_else(|| ("默认节".into(), String::new()));
                let id = if id.is_empty() { section_guid(&name, i) } else { id };
                out.push_str(&format!(r#"<p14:section name="{}" id="{}"><p14:sldIdLst>"#, esc(&name), esc(&id)));
                open = true;
            }
            out.push_str(&format!(r#"<p14:sldId id="{}"/>"#, 256 + i));
        }
        out.push_str("</p14:sldIdLst></p14:section></p14:sectionLst></p:ext>");
        out
    }

    /// The number slide `ix` shows in its slidenum fields.
    pub fn slide_number(&self, ix: usize) -> i64 { i64::from(self.first_number) + ix as i64 }

    /// Puts each slide's number into its slidenum fields (on open and after
    /// adding, deleting or moving slides). Only the shown value changes:
    /// shapes are not marked dirty, so untouched imported XML stays as it was
    /// (its cached number is recomputed by every reader, this one included).
    pub fn refresh_fields(&mut self) {
        fn walk(shapes: &mut [Shape], n: &str) {
            for sh in shapes {
                walk(&mut sh.children, n);
                if let Some(t) = &mut sh.text {
                    for r in t.paras.iter_mut().flat_map(|p| p.runs.iter_mut()) {
                        if r.field.as_deref() == Some("slidenum") && r.text != n { r.text = n.to_string(); }
                    }
                }
            }
        }
        for i in 0..self.slides.len() {
            let n = self.slide_number(i).to_string();
            let old = |s: &Shape| s.text.as_ref().is_some_and(|t| t.paras.iter().flat_map(|p| &p.runs).any(|r| r.field.as_deref() == Some("slidenum") && r.text != n));
            if any_shape(&self.slides[i].shapes, &old) { walk(&mut self.slides[i].shapes, &n); }
        }
    }

    /// 页眉和页脚 on slide `ix`: `kind` is "sldNum", "dt" or "ftr"; `text`
    /// None removes it, otherwise the date or footer text (ignored for
    /// sldNum, which is a slide-number field). Frames follow the layout's or
    /// master's placeholder when there is one.
    pub fn set_footer(&mut self, ix: usize, kind: &str, text: Option<&str>) {
        if ix >= self.slides.len() || !matches!(kind, "sldNum" | "dt" | "ftr") { return; }
        let is = |s: &Shape| s.ph.as_ref().is_some_and(|p| p.0 == kind);
        let Some(text) = text else {
            let before = self.slides[ix].shapes.len();
            self.slides[ix].shapes.retain(|s| !is(s));
            if self.slides[ix].shapes.len() != before { self.slides[ix].dirty = true; }
            return;
        };
        let run = |t: &str| Run { text: t.into(), field: match kind { "sldNum" => Some("slidenum".into()), _ => None }, ..Default::default() };
        let body = |t: &str| TextBody { paras: vec![Para { runs: vec![run(t)], def_size: 12., align: match kind { "dt" => Align::Left, "ftr" => Align::Center, _ => Align::Right }, ..Default::default() }], scale: 1., anchor: Anchor::Middle, ..Default::default() };
        let shown = if kind == "sldNum" { self.slide_number(ix).to_string() } else { text.to_string() };
        if let Some(sh) = self.slides[ix].shapes.iter_mut().find(|s| is(s)) {
            if sh.text.as_ref().map(|t| t.plain()) != Some(shown.clone()) { sh.text = Some(body(&shown)); sh.dirty = true; self.slides[ix].dirty = true; }
            return;
        }
        let (w, h) = self.size;
        let inherited = self.inherited_parts(ix).iter().rev().find_map(|part| {
            let root = parse(&self.pkg.text(part)?)?;
            root.path(&["cSld", "spTree"])?.els("sp").find(|sp| sp.path(&["nvSpPr", "nvPr", "ph"]).and_then(|p| p.attr("type")) == Some(kind))
                .and_then(|sp| { let x = sp.path(&["spPr", "xfrm"])?; let (o, e) = (x.el("off")?, x.el("ext")?); Some((o.int("x")?, o.int("y")?, e.int("cx")?, e.int("cy")?)) })
        });
        let frame = inherited.unwrap_or(match kind {
            "dt" => (w / 20, h * 9 / 10, w / 4, h / 20),
            "ftr" => (w * 3 / 8, h * 9 / 10, w / 4, h / 20),
            _ => (w * 17 / 20, h * 9 / 10, w / 12, h / 20),
        });
        let id = self.next_shape_id(ix);
        let mut sh = Shape::new(id, &format!("{} {id}", match kind { "dt" => "Date Placeholder", "ftr" => "Footer Placeholder", _ => "Slide Number Placeholder" }), "rect", frame);
        sh.ph = Some((kind.into(), Some(match kind { "dt" => 10, "ftr" => 11, _ => 12 })));
        sh.inherited_frame = inherited;
        sh.text = Some(body(&shown));
        sh.text_margins_explicit = false;
        self.slides[ix].shapes.push(sh);
        self.slides[ix].dirty = true;
    }

    /// The footer text of `kind` on slide `ix`, if it has one.
    pub fn footer(&self, ix: usize, kind: &str) -> Option<String> {
        self.slides.get(ix)?.shapes.iter().find(|s| s.ph.as_ref().is_some_and(|p| p.0 == kind)).map(|s| s.text.as_ref().map(|t| t.plain()).unwrap_or_default())
    }

    /// 新增节 at slide `ix` (renames the section if it already starts there).
    pub fn set_section(&mut self, ix: usize, name: Option<&str>) {
        let Some(s) = self.slides.get_mut(ix) else { return };
        let id = s.section.as_ref().map(|x| x.1.clone()).unwrap_or_default();
        s.section = name.map(|n| (n.to_string(), id));
        self.order_dirty = true;
    }

    /// The section slide `ix` belongs to: (index of its first slide, name).
    pub fn section_of(&self, ix: usize) -> Option<(usize, String)> {
        (0..=ix.min(self.slides.len().saturating_sub(1))).rev().find_map(|i| self.slides[i].section.as_ref().map(|s| (i, s.0.clone())))
    }
}

const SECTION_EXT: &str = "{521415D9-36F7-43E2-AB2F-B90AF26B5E84}";

/// A stable GUID-shaped id for a section made here (FNV-1a of name and place).
fn section_guid(name: &str, at: usize) -> String {
    let mut h: u128 = 0x6c62272e07bb014262b821756295c58d;
    for b in name.bytes().chain(at.to_le_bytes()) { h ^= b as u128; h = h.wrapping_mul(0x0000000001000000000000000000013B); }
    let x = format!("{h:032X}");
    format!("{{{}-{}-{}-{}-{}}}", &x[0..8], &x[8..12], &x[12..16], &x[16..20], &x[20..32])
}

/// Replaces (or adds, or with empty `ext` drops) the section extension in
/// presentation.xml, keeping every other extension.
fn set_section_ext(xml: &str, ext: &str) -> String {
    let Some(root) = parse(xml) else { return xml.to_string() };
    let mut out = xml.to_string();
    let lst = root.el("extLst");
    if let Some(old) = lst.and_then(|l| l.els("ext").find(|x| x.attr("uri") == Some(SECTION_EXT))) {
        let only = lst.is_some_and(|l| l.kids.len() == 1);
        if ext.is_empty() && only { let (a, b) = lst.unwrap().span; out.replace_range(a..b, ""); } else { out.replace_range(old.span.0..old.span.1, ext); }
    } else if !ext.is_empty() {
        match lst {
            Some(l) if xml::start_tag(&out, l).1 => out.replace_range(l.span.0..l.span.1, &format!("<p:extLst>{ext}</p:extLst>")),
            Some(l) => { let close = out[..l.span.1].rfind("</").unwrap_or(l.span.1); out.insert_str(close, ext); }
            None => { let close = out.rfind("</").unwrap_or(out.len()); out.insert_str(close, &format!("<p:extLst>{ext}</p:extLst>")); }
        }
    }
    out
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
    pkg: &'a Package,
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

/// A part's `p:bg`: its own fill, or the theme background it refers to.
fn bg_color(root: &El, th: &Theme) -> Option<Rgb> {
    root.path(&["cSld", "bg", "bgPr"]).and_then(|b| fill(b, th)).or_else(|| root.path(&["cSld", "bg", "bgRef"]).and_then(|b| color(b, th)))
}

/// A `solidFill` under `e` (None for noFill / gradients we don't model).
fn fill(e: &El, th: &Theme) -> Option<Rgb> {
    e.el("solidFill").and_then(|f| color(f, th)).or_else(|| e.el("gradFill").and_then(|g| g.find("gs")).and_then(|gs| color(gs, th)))
}

/// The formatting a paragraph at `level` falls back to: layout and master
/// placeholders, then the master's text styles, then fixed defaults.
fn inherited_style(ctx: &Ctx, ph: Option<(&str, Option<u32>)>, level: u8) -> Inherited {
    let infos = ph.map(|(t, i)| ctx.ph(t, i)).unwrap_or_default();
    let kind = ph.map(|p| ph_kind(p.0)).unwrap_or(2);
    let lvl = level as usize;
    let from = |v: &Vec<f32>| v.get(lvl).copied().filter(|s| *s > 0.);
    let flag = |pick: fn(&PhInfo) -> &Vec<Option<bool>>| infos.iter().find_map(|i| pick(i).get(lvl).copied().flatten());
    Inherited {
        level,
        size: infos.iter().find_map(|i| from(&i.sizes)).or_else(|| ctx.styles.and_then(|s| from(&s[kind]))).unwrap_or(match (kind, ph.is_some()) { (0, _) => 44., (1, true) => [28., 24., 20., 18., 18.][lvl.min(4)], _ => 18. }),
        align: infos.iter().find_map(|i| i.aligns.get(lvl).copied().flatten()).unwrap_or_default(),
        bullet: flag(|i| &i.bullets).unwrap_or(kind == 1 && ph.is_some_and(|p| p.0 == "body" || p.0.is_empty() || p.0 == "obj")),
        bold: flag(|i| &i.bolds).unwrap_or(false),
        italic: flag(|i| &i.italics).unwrap_or(false),
        underline: flag(|i| &i.underlines).unwrap_or(false),
        color: infos.iter().find_map(|i| i.colors.get(lvl).copied().flatten()),
        font: infos.iter().find_map(|i| i.fonts.get(lvl).and_then(|f| f.clone())),
    }
}

fn read_text(tb: &El, ctx: &Ctx, ph: Option<(&str, Option<u32>)>, style_color: Option<Rgb>) -> TextBody {
    let infos = ph.map(|(t, i)| ctx.ph(t, i)).unwrap_or_default();
    let body = tb.el("bodyPr");
    let anchor = body.and_then(|b| b.attr("anchor")).map(anchor).or_else(|| infos.iter().find_map(|i| i.anchor)).unwrap_or(if ph.is_some_and(|p| ph_kind(p.0) == 0) { Anchor::Middle } else { Anchor::Top });
    let scale = body.and_then(|b| b.el("normAutofit")).and_then(|n| n.int("fontScale")).map(|v| v as f32 / 100000.).unwrap_or(1.);
    let own = tb.el("lstStyle").map(lvl_sizes).unwrap_or_default();
    let paras = tb
        .els("p")
        .map(|p| {
            let ppr = p.el("pPr");
            let level = ppr.and_then(|x| x.int("lvl")).unwrap_or(0).clamp(0, 8) as u8;
            let base = inherited_style(ctx, ph, level);
            let own_align = tb.el("lstStyle").map(lvl_aligns).and_then(|v| v.get(level as usize).copied().flatten());
            let align = ppr.and_then(|x| x.attr("algn")).map(align_of).or(own_align).unwrap_or(base.align);
            let bullet = if ppr.is_some_and(|x|x.el("buNone").is_some()) {false}else if ppr.is_some_and(|x|x.el("buChar").is_some()||x.el("buAutoNum").is_some()) {true}else {base.bullet};
            let runs = p
                .kids
                .iter()
                .filter_map(|r| match r.local() {
                    "r" | "fld" => {
                        let rp = r.el("rPr");
                        Some(Run {
                            text: r.el("t").map(|t| t.text.clone()).unwrap_or_default(),
                            size: rp.and_then(|x| x.int("sz")).map(|s| s as f32 / 100.),
                            bold: rp.and_then(|x| x.attr("b")).map(|v|v=="1"||v=="true").unwrap_or(base.bold),
                            italic: rp.and_then(|x| x.attr("i")).map(|v| v == "1" || v == "true").unwrap_or(base.italic),
                            underline: rp.and_then(|x| x.attr("u")).map(|v| v != "none").unwrap_or(base.underline),
                            color: rp.and_then(|x| fill(x, ctx.theme)).or(base.color),
                            scheme: Hint({
                                let c = rp.and_then(|x| fill(x, ctx.theme)).or(base.color);
                                let own = rp.and_then(|x| x.el("solidFill")).and_then(|f| f.kids.iter().find(|k| k.local() == "schemeClr"));
                                match (own, c) { (Some(e), Some(c)) => Some((c, xml::to_string(e))), (None, Some(c)) if rp.is_none_or(|x| x.el("solidFill").is_none() && x.el("gradFill").is_none()) => Some((c, String::new())), _ => None }
                            }),
                            font: rp.and_then(|x| x.el("ea").or_else(|| x.el("latin"))).and_then(|f| f.attr("typeface")).filter(|t| !t.starts_with('+')).map(str::to_string).or_else(||base.font.clone()),
                            strike: rp.and_then(|x| x.attr("strike")).is_some_and(|v| v != "noStrike"),
                            baseline: rp.and_then(|x| x.int("baseline")).unwrap_or(0).clamp(-100_000, 100_000) as i32,
                            highlight: rp.and_then(|x| x.el("highlight")).and_then(|h| color(h, ctx.theme)),
                            spacing: rp.and_then(|x| x.int("spc")).unwrap_or(0).clamp(-400_000, 400_000) as i32,
                            field: (r.local() == "fld").then(|| r.attr("type").unwrap_or("").to_string()),
                            link: rp.and_then(|x| x.el("hlinkClick")).and_then(|h| h.attr("r:id").or_else(|| h.attr("id"))).and_then(|id| ctx.rels.iter().find(|r| r.id == id && r.kind.ends_with("/hyperlink")).map(|r| (id.to_string(), r.target.clone()))),
                        })
                    }
                    "br" => Some(Run { text: "\n".into(), ..Default::default() }),
                    _ => None,
                })
                .collect();
            let def_size = ppr.and_then(|p|p.el("defRPr")).and_then(|r|r.int("sz")).filter(|s|*s>0).map(|s|s as f32/100.).or_else(||own.get(level as usize).copied().filter(|s|*s>0.)).unwrap_or(base.size);
            let numbered = bullet && ppr.is_some_and(|x| x.el("buAutoNum").is_some());
            let pct = |tag: &str| ppr.and_then(|x| x.path(&[tag, "spcPct"])).and_then(|e| e.int("val")).map(|v| v as f32 / 100_000.).filter(|v| v.is_finite() && *v > 0.);
            let pts = |tag: &str| ppr.and_then(|x| x.path(&[tag, "spcPts"])).and_then(|e| e.int("val")).map(|v| v as f32 / 100.).filter(|v| v.is_finite() && *v >= 0.);
            let emu = |k: &str| ppr.and_then(|x| x.int(k)).map(|v| v.clamp(-51_206_400, 51_206_400) as f32 / EMU_PER_PT as f32);
            Para { runs, align, level, bullet, numbered, line_spacing: pct("lnSpc"), space_before: pts("spcBef"), space_after: pts("spcAft"), indent: emu("marL"), first_line: emu("indent"), def_size, inherited: ph.is_some().then_some(base) }
        })
        .collect();
    let font = if ph.is_some_and(|p| matches!(p.0, "title" | "ctrTitle")) { &ctx.theme.major_font } else { &ctx.theme.minor_font };
    let warp = body.and_then(|b| b.el("prstTxWarp")).and_then(|w| w.attr("prst")).map(str::to_string);
    let vert = body.and_then(|b| b.attr("vert")).map(art::Vert::of).unwrap_or_default();
    let effects = tb.els("p").flat_map(|p| p.els("r")).find_map(|r| r.el("rPr")).and_then(|r| art::read(r, ctx.theme));
    TextBody { paras, anchor, scale, color: style_color.or_else(|| ctx.theme.color("tx1")).unwrap_or(0), own_color: Hint(style_color.is_some()), font: Hint(font.clone()), warp, list_style: Hint(liststyle::ListStyle::read(tb)), vert, art: effects }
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
    let mut alpha=Vec::new();
    let stops: Vec<(Rgb, f32)> = g
        .el("gsLst")
        .map(|l| {
            l.els("gs")
                .filter_map(|gs| {
                    let pos = gs.int("pos").map(|p| p as f32 / 100000.).unwrap_or(0.);
                    color(gs, theme).map(|c| {alpha.push(color_alpha(gs));(c,pos)})
                })
                .collect()
        })
        .unwrap_or_default();
    if stops.is_empty() {
        return None;
    }
    let angle = g.el("lin").and_then(|l| l.int("ang")).map(|a| a as f32 / 60000.).unwrap_or(0.);
    let path=g.el("path");let focus=path.and_then(|p|p.el("fillToRect"));
    Some(Gradient { stops,alpha,angle,radial:path.is_some(),path_kind:path.and_then(|p|p.attr("path")).unwrap_or("circle").into(),
        focus:if path.is_none() {[0.5;4]} else {["l","t","r","b"].map(|k|focus.and_then(|e|e.int(k)).unwrap_or(0) as f32/100000.)},
        scaled:g.el("lin").and_then(|l|l.attr("scaled")).is_some_and(|v|matches!(v,"1"|"true")),rotate_with_shape:!matches!(g.attr("rotWithShape"),Some("0"|"false")),
        unsupported:g.el("tileRect").is_some()||g.attr("flip").is_some_and(|v|v!="none") })
}

fn color_alpha(e:&El) -> f32 {
    let Some(c)=e.kids.iter().find(|c|matches!(c.local(),"srgbClr"|"schemeClr"|"sysClr"|"prstClr")) else {return 1.};
    let mut alpha=1.;for m in &c.kids {let v=m.int("val").unwrap_or(0) as f32/100000.;match m.local() {"alpha"=>alpha=v,"alphaMod"=>alpha*=v,"alphaOff"=>alpha+=v,_=>{}}}alpha.clamp(0.,1.)
}

fn read_shadow(sppr: Option<&El>, theme: &Theme) -> Option<ShadowSpec> {
    let effects=sppr?.el("effectLst")?;
    let sh=effects.el("innerShdw").or_else(||effects.el("outerShdw"))?;
    Some(ShadowSpec {
        color:color(sh,theme).unwrap_or(0),alpha:color_alpha(sh),inner:sh.local()=="innerShdw",
        blur: sh.int("blurRad").unwrap_or(0),
        dist: sh.int("dist").unwrap_or(0),
        dir: sh.int("dir").map(|d| d as f32 / 60000.).unwrap_or(0.),
        rotate_with_shape:!matches!(sh.attr("rotWithShape"),Some("0"|"false")),
        scale:["sx","sy"].map(|k|sh.int(k).unwrap_or(100000) as f32/100000.),
        skew:["kx","ky"].map(|k|sh.int(k).unwrap_or(0) as f32/60000.),
        align:SHADOW_ALIGN.iter().position(|v|Some(*v)==sh.attr("algn")).unwrap_or(7) as u8,
    })
}

fn inherited_xfrm(ph: &Option<(String, Option<u32>)>, ctx: &Ctx) -> Option<(i64, i64, i64, i64)> {
    ph.as_ref().and_then(|(t, i)| ctx.ph(t, *i).into_iter().find_map(|p| p.xfrm))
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
    let inherited = inherited_xfrm(&ph, ctx);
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
    let fill_grad=read_grad(sppr,ctx.theme);let shadow=read_shadow(sppr,ctx.theme);
    let connector_refs=e.path(&["nvCxnSpPr","cNvCxnSpPr"]).and_then(|cxn|Some(ConnectorRefs {start_id:cxn.el("stCxn")?.int("id")?.try_into().ok()?,start_site:cxn.el("stCxn")?.int("idx").unwrap_or(0).try_into().ok()?,end_id:cxn.el("endCxn")?.int("id")?.try_into().ok()?,end_site:cxn.el("endCxn")?.int("idx").unwrap_or(0).try_into().ok()?}));
    let margins_body=e.el("txBody").and_then(|body|body.el("bodyPr"));let text_margins=margins_body.map(|body|[body.int("lIns").unwrap_or(DEFAULT_TEXT_MARGINS[0]),body.int("tIns").unwrap_or(DEFAULT_TEXT_MARGINS[1]),body.int("rIns").unwrap_or(DEFAULT_TEXT_MARGINS[2]),body.int("bIns").unwrap_or(DEFAULT_TEXT_MARGINS[3])]).unwrap_or(DEFAULT_TEXT_MARGINS);let text_margins_explicit=margins_body.is_some_and(|body|["lIns","tIns","rIns","bIns"].iter().any(|name|body.attr(name).is_some()));
    let mut s = Shape { id, name, kind: Kind::Shape, x, y, w, h, rot, geom, flip_h, flip_v, fill: fill_c, original_gradient:fill_grad.clone(),original_shadow:shadow,shadow_changed:false,fill_grad,shadow,path: None, freeform: None, line, arrow,connector_refs,text: None,text_margins,text_margins_explicit, ph: ph.clone(), inherited_frame: if own_xfrm.is_none() { inherited } else { None }, image: None, chart: None, chart_has_explicit_axes: true, chart_part: None, smart_art: None, diagram_parts: None, embed: None, table: vec![], table_cols: vec![],table_rows:vec![],table_cells:vec![],table_losses:vec![], children: vec![], raw, dirty: false, restyled: false, media: None, hidden: matches!(c.and_then(|c| c.attr("hidden")), Some("1" | "true")), action: c.and_then(|c| action::read(c, &ctx.rels)) };
    match e.local() {
        "sp" | "cxnSp" => {
            s.text = e.el("txBody").map(|t| read_text(t, ctx, ph.as_ref().map(|(a, b)| (a.as_str(), *b)), style_text));
            s.path = read_cust_geom(sppr);
            s.freeform = sppr.and_then(|p| p.el("custGeom")).and_then(|g| {
                if g.el("gdLst").is_some_and(|list| list.els("gd").next().is_some()) { None } else { freeform::Geometry::read(g, s.w, s.h) }
            });
        }
        "pic" => {
            s.kind = Kind::Picture;
            let rid = e.find("blip").and_then(|b| b.attr("r:embed"));
            s.image = rid.and_then(|r| ctx.rels.iter().find(|x| x.id == r)).map(|r| r.target.clone());
            s.media = media::read(e, &ctx.rels);
        }
        "graphicFrame" => {
            if let Some(tbl) = e.find("tbl") {
                s.kind = Kind::Table;
                s.table = tbl.els("tr").map(|tr| tr.els("tc").map(|tc| tc.el("txBody").map(|t| read_text(t, ctx, None, None)).unwrap_or_default()).collect()).collect();
                s.table_cols = tbl.el("tblGrid").map(|g| g.els("gridCol").filter_map(|c| c.int("w")).collect()).unwrap_or_default();
                tables::read(&mut s,tbl,ctx);
            } else {
                s.kind = Kind::Other;
                if e.find("graphicData").is_some_and(|g| g.attr("uri") == Some(DIAGRAM_NS))
                    && let Some(mut parts) = smartart_ooxml::resolve_parts(ctx.pkg, &ctx.rels, e)
                {
                    if let Some(model) = smartart_ooxml::model(ctx.pkg, &parts)
                    {
                        s.kind = Kind::SmartArt;
                        s.smart_art = Some(model);
                        s.diagram_parts = Some(parts);
                    } else {
                        let drawing=ctx.pkg.text(&parts.drawing.part).unwrap_or_default();
                        let children=smartart_ooxml::cache_children(&drawing,(s.x,s.y,s.w,s.h),ctx).unwrap_or_default();
                        s.kind=Kind::Group;
                        parts.foreign_text=Some(if let Some(reason)=smartart_ooxml::opaque_v2_reason(ctx.pkg,&parts){ForeignSmartArtText::readonly(reason)}else if smartart_ooxml::layout(ctx.pkg,&parts).is_none(){smartart_ooxml::foreign_text_model(ctx.pkg,&parts,&children)}else{ForeignSmartArtText::readonly("已知布局的数据模型无效，保留为只读 / supported layout data model is invalid; preserved read-only")});
                        s.children=children;s.diagram_parts=Some(parts);
                    }
                }
                if let Some(rid) = e.find("chart").and_then(|c| c.attr("r:id"))
                    && let Some(rel) = ctx.rels.iter().find(|r| r.id == rid && !r.external && r.short_kind() == "chart")
                    && let Some(xml) = ctx.pkg.text(&rel.target)
                    && let Some(chart) = supported_chart(&xml)
                {
                    s.kind = Kind::Chart;
                    s.chart_has_explicit_axes = has_explicit_axes(&xml);
                    s.chart = Some(chart);
                    s.chart_part = Some(rel.target.clone());
                    s.embed = Some(rid.to_string());
                }
            }
        }
        "grpSp" => {
            s.kind = Kind::Group;
            // Children are placed in the group's child frame; map them out.
            let g = e.path(&["grpSpPr", "xfrm"]);
            let (cx0, cy0) = g.and_then(|g| g.el("chOff")).map(|o| (o.int("x").unwrap_or(0), o.int("y").unwrap_or(0))).unwrap_or((x, y));
            let (cw, ch) = g.and_then(|g| g.el("chExt")).map(|o| (o.int("cx").unwrap_or(w), o.int("cy").unwrap_or(h))).unwrap_or((w, h));
            let (sx, sy) = (if cw > 0 { w as f64 / cw as f64 } else { 1. }, if ch > 0 { h as f64 / ch as f64 } else { 1. });
            fn map_child(c:&mut Shape,origin:(i64,i64),child_origin:(i64,i64),scale:(f64,f64))->Option<()>{
                fn scaled(value:i128,factor:f64)->Option<i64>{let value=value as f64*factor;(value.is_finite()&&value>=i64::MIN as f64&&value<i64::MAX as f64).then_some(value as i64)}
                c.x=origin.0.checked_add(scaled(c.x as i128-child_origin.0 as i128,scale.0)?)?;c.y=origin.1.checked_add(scaled(c.y as i128-child_origin.1 as i128,scale.1)?)?;
                c.w=scaled(c.w as i128,scale.0)?;c.h=scaled(c.h as i128,scale.1)?;
                for child in &mut c.children{map_child(child,origin,child_origin,scale)?;}Some(())
            }
            s.children = e
                .kids
                .iter()
                .filter_map(|k| read_shape(k, src, ctx))
                .map(|mut c| {
                    map_child(&mut c,(x,y),(cx0,cy0),(sx,sy))?;
                    Some(c)
                })
                .collect::<Option<Vec<_>>>()?;
        }
        "AlternateContent" => {
            let choice = e.find("Choice").or_else(|| e.find("Fallback"))?.kids.first().and_then(|k| read_shape(k, src, ctx));
            let mut s2 = match choice {
                Some(c) if c.kind != Kind::Other => c,
                // 缩放定位 of other apps: the fallback picture and its jump.
                other => match e.find("Fallback").and_then(|f| f.kids.first()).and_then(|k| read_shape(k, src, ctx)) {
                    Some(mut f) => { if let Some(action::Action::Slide { back, .. }) = &mut f.action { *back = e.find("zmPr").is_some_and(|z| matches!(z.attr("returnToParent"), Some("1" | "true"))); } f }
                    None => other?,
                },
            };
            s2.raw = s.raw;
            return Some(s2);
        }
        _ => return None,
    }
    if let Some(losses)=e.el("extLst").and_then(|e|e.els("ext").find(|e|e.attr("uri")==Some("urn:pureoffice:table-losses"))).and_then(|e|e.el("tableLosses")) {
        s.table_losses.extend(losses.els("loss").filter_map(|e|e.attr("value")).map(str::to_string));s.table_losses.sort();s.table_losses.dedup();if s.kind==Kind::Group {s.table_rows=losses.attr("rows").unwrap_or("").split_whitespace().take(256).filter_map(|v|v.parse::<i64>().ok().filter(|v|*v>0)).collect();}
    }
    Some(s)
}

// ---- writing

fn apply_part_background(xml: &mut String, bg: Option<Rgb>) {
    let Some(root) = parse(xml) else { return };
    let Some(csld) = root.el("cSld") else { return };
    let existing = csld.el("bg").map(|b| b.span);
    let new = bg.map(|c| format!(r#"<p:bg><p:bgPr><a:solidFill><a:srgbClr val="{c:06X}"/></a:solidFill></p:bgPr></p:bg>"#));
    match (existing, new) {
        (Some((a, b)), Some(new)) => xml.replace_range(a..b, &new),
        (Some((a, b)), None) => xml.replace_range(a..b, ""),
        (None, Some(new)) => {
            if let Some(tree) = csld.el("spTree") {
                xml.insert_str(tree.span.0, &new);
            } else {
                let close = xml[..csld.span.1].rfind("</").unwrap_or(csld.span.1);
                xml.insert_str(close, &new);
            }
        }
        (None, None) => {}
    }
}

fn write_master_part(_part: &str, model: &PartEdit) -> String {
    let src = &model.src;
    let Some(root) = parse(src) else { return src.clone() };
    let Some(tree) = root.path(&["cSld", "spTree"]) else { return src.clone() };
    let mut out = String::new();
    let open_end = tree.span.0 + src[tree.span.0..].find('>').map(|i| i + 1).unwrap_or(0);
    out.push_str(&src[..open_end]);
    for k in &tree.kids {
        if matches!(k.local(), "nvGrpSpPr" | "grpSpPr") {
            out.push_str(&src[k.span.0..k.span.1]);
        }
    }
    for sh in &model.shapes {
        out.push_str(&shape_xml(sh));
    }
    for k in tree.kids.iter().filter(|k| k.local() == "extLst") {
        out.push_str(&src[k.span.0..k.span.1]);
    }
    let close = src[..tree.span.1].rfind("</").unwrap_or(tree.span.1);
    out.push_str(&src[close..]);
    if model.bg_dirty {
        apply_part_background(&mut out, model.bg);
    }
    out
}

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
    animation::apply(&mut out,&s.animations);
    if s.bg_dirty {apply_part_background(&mut out, s.bg);}
    else if let Some(c)=s.bg&&root.path(&["cSld","bg"]).is_none() {let bg=format!("<p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"{c:06X}\"/></a:solidFill></p:bgPr></p:bg>");out.insert_str(tree.span.0,&bg);}
    set_show_attr(&mut out, s.hidden);
    out
}

/// `show="0"` on the slide root for 隐藏幻灯片; dropped again when shown.
fn set_show_attr(xml: &mut String, hidden: bool) {
    let Some(root) = parse(xml) else { return };
    let (end, closed) = start_tag(xml, &root);
    let tag = root.span.0..end - 1 - closed as usize;
    let mut new = without_attr(&xml[tag.clone()], "show");
    if hidden { new.push_str(r#" show="0""#); }
    xml.replace_range(tag, &new);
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
    } else if let Some(c) = t.el("cover") {
        (TransitionKind::Cover, Direction::parse(c.attr("dir")))
    } else if let Some(p) = t.el("split") {
        (TransitionKind::Split, if p.attr("orient") == Some("vert") { Direction::Left } else { Direction::Up })
    } else if t.el("zoom").is_some() {
        (TransitionKind::Zoom, Direction::Left)
    } else if t.el("cut").is_some() {
        (TransitionKind::Cut, Direction::Left)
    } else {
        (TransitionKind::None, Direction::Left)
    };
    let advance = t.attr("advTm").and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite() && *v >= 0.).map(|ms| ms / 1000.);
    Transition { kind, speed, dir, advance }
}

fn transition_xml(t: Transition) -> String {
    let spd = if t.speed >= 0.8 { "slow" } else if t.speed <= 0.3 { "fast" } else { "med" };
    let adv = t.advance.map(|s| format!(r#" advTm="{}""#, (s * 1000.).round() as i64)).unwrap_or_default();
    let body = match t.kind {
        TransitionKind::None if t.advance.is_none() => return String::new(),
        TransitionKind::None => String::new(),
        TransitionKind::Fade => "<p:fade/>".into(),
        TransitionKind::Wipe => format!(r#"<p:wipe dir="{}"/>"#, t.dir.as_str()),
        TransitionKind::Push => format!(r#"<p:push dir="{}"/>"#, t.dir.as_str()),
        TransitionKind::Cover => format!(r#"<p:cover dir="{}"/>"#, t.dir.as_str()),
        TransitionKind::Split => format!(r#"<p:split orient="{}" dir="out"/>"#, if matches!(t.dir, Direction::Left | Direction::Right) { "vert" } else { "horz" }),
        TransitionKind::Zoom => "<p:zoom/>".into(),
        TransitionKind::Cut => "<p:cut/>".into(),
    };
    format!(r#"<p:transition spd="{spd}"{adv}>{body}</p:transition>"#)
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
    txbody_xml_margins(t,tag,DEFAULT_TEXT_MARGINS,false)
}

fn txbody_xml_margins(t:&TextBody,tag:&str,margins:[i64;4],explicit:bool)->String {
    let anchor = match t.anchor { Anchor::Top => "t", Anchor::Middle => "ctr", Anchor::Bottom => "b" };
    let insets=if !explicit&&margins==DEFAULT_TEXT_MARGINS{String::new()}else{format!(r#" lIns="{}" tIns="{}" rIns="{}" bIns="{}""#,margins[0],margins[1],margins[2],margins[3])};let vert=if t.vert==art::Vert::Horz {String::new()}else{format!(r#" vert="{}""#,t.vert.name())};let warp=t.warp.as_ref().map(|w|format!(r#"<a:prstTxWarp prst="{}"><a:avLst/></a:prstTxWarp>"#,esc(w))).unwrap_or_default();let mut s = format!(r#"<{tag}><a:bodyPr{vert} anchor="{anchor}"{insets}>{warp}<a:normAutofit/></a:bodyPr>{}"#, t.list_style_xml());
    for p in &t.paras {
        let algn = match p.align { Align::Left => "l", Align::Center => "ctr", Align::Right => "r", Align::Justify => "just" };
        let emu = |v: f32| (v * EMU_PER_PT as f32).round() as i64;
        let lvl = format!("{}{}{}", p.indent.map(|v| format!(r#" marL="{}""#, emu(v))).unwrap_or_default(), p.first_line.map(|v| format!(r#" indent="{}""#, emu(v))).unwrap_or_default(), if p.level > 0 { format!(r#" lvl="{}""#, p.level) } else { String::new() });
        let bullet = if p.bullet && p.numbered { "<a:buFont typeface=\"+mj-lt\"/><a:buAutoNum type=\"arabicPeriod\"/>" } else if p.bullet { "<a:buChar char=\"•\"/>" } else { "<a:buNone/>" };
        let spacing = format!("{}{}{}", p.line_spacing.map(|v| format!(r#"<a:lnSpc><a:spcPct val="{}"/></a:lnSpc>"#, (v * 100_000.).round() as i64)).unwrap_or_default(), p.space_before.map(|v| format!(r#"<a:spcBef><a:spcPts val="{}"/></a:spcBef>"#, (v * 100.).round() as i64)).unwrap_or_default(), p.space_after.map(|v| format!(r#"<a:spcAft><a:spcPts val="{}"/></a:spcAft>"#, (v * 100.).round() as i64)).unwrap_or_default());
        // Placeholder text writes only what differs from what it inherits.
        let inh = p.inherited.as_ref().filter(|i| i.level == p.level);
        if let Some(i) = inh {
            let algn = if p.align != i.align { format!(r#" algn="{algn}""#) } else { String::new() };
            let inner = format!("{spacing}{}{}", if p.bullet != i.bullet || p.numbered { bullet } else { "" }, if (p.def_size - i.size).abs() >= 0.005 { format!(r#"<a:defRPr sz="{}"/>"#, (p.def_size*100.) as i64) } else { String::new() });
            s.push_str(&if inner.is_empty() { format!("<a:p><a:pPr{algn}{lvl}/>") } else { format!("<a:p><a:pPr{algn}{lvl}>{inner}</a:pPr>") });
        } else {
            s.push_str(&format!(r#"<a:p><a:pPr algn="{algn}"{lvl}>{spacing}{bullet}<a:defRPr sz="{}"/></a:pPr>"#, (p.def_size*100.) as i64));
        }
        for r in &p.runs {
            if r.text == "\n" {
                s.push_str("<a:br/>");
                continue;
            }
            let mut attrs = String::from(r#" lang="zh-CN""#);
            if inh.is_none_or(|i| r.bold != i.bold) {
                attrs.push_str(&format!(r#" b="{}""#, u8::from(r.bold)));
            }
            if let Some(z) = r.size {
                attrs.push_str(&format!(r#" sz="{}""#, (z * 100.) as i64));
            }
            match inh {
                Some(i) => {
                    if r.italic != i.italic { attrs.push_str(&format!(r#" i="{}""#, u8::from(r.italic))); }
                    if r.underline != i.underline { attrs.push_str(if r.underline { r#" u="sng""# } else { r#" u="none""# }); }
                }
                None => {
                    if r.italic { attrs.push_str(r#" i="1""#); }
                    if r.underline { attrs.push_str(r#" u="sng""#); }
                }
            }
            if r.strike { attrs.push_str(r#" strike="sngStrike""#); }
            if r.baseline != 0 { attrs.push_str(&format!(r#" baseline="{}""#, r.baseline)); }
            if r.spacing != 0 { attrs.push_str(&format!(r#" spc="{}""#, r.spacing)); }
            // A colour unchanged since it was read keeps its scheme reference (or stays inherited).
            let own = |c: Rgb| match &r.scheme.0 { Some((was, x)) if *was == c => (!x.is_empty()).then(|| format!("<a:solidFill>{x}</a:solidFill>")), _ => Some(format!(r#"<a:solidFill><a:srgbClr val="{}"/></a:solidFill>"#, hex(c))) };
            let mut fill = r.color.filter(|_| inh.is_none_or(|i| r.color != i.color)).and_then(own).unwrap_or_default();
            if let Some(a) = &t.art { fill = format!("{}{}{}", art::ln_xml(a), art::fill_xml(a).unwrap_or(fill), art::effects_xml(a)); }
            if let Some(h) = r.highlight { fill.push_str(&format!(r#"<a:highlight><a:srgbClr val="{}"/></a:highlight>"#, hex(h))); }
            if let Some(f) = r.font.as_ref().filter(|_| inh.is_none_or(|i| r.font != i.font)) {
                fill.push_str(&format!(r#"<a:latin typeface="{0}"/><a:ea typeface="{0}"/>"#, esc(f)));
            }
            if let Some((id, _)) = &r.link { fill.push_str(&format!(r#"<a:hlinkClick r:id="{}"/>"#, esc(id))); }
            match &r.field {
                Some(ty) => s.push_str(&format!(r#"<a:fld id="{}" type="{}"><a:rPr{attrs}>{fill}</a:rPr><a:t>{}</a:t></a:fld>"#, section_guid(ty, s.len()), esc(ty), esc(&r.text))),
                None => s.push_str(&format!(r#"<a:r><a:rPr{attrs}>{fill}</a:rPr><a:t>{}</a:t></a:r>"#, esc(&r.text))),
            }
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
    let gs: String = g.stops.iter().enumerate().map(|(i,(c,pos))|format!(r#"<a:gs pos="{}"><a:srgbClr val="{}"><a:alpha val="{}"/></a:srgbClr></a:gs>"#,(*pos*100000.).round() as i64,hex(*c),(g.alpha.get(i).copied().unwrap_or(1.)*100000.).round() as i64)).collect();
    let tail = if g.radial {
        let [l,t,r,b]=g.focus.map(|p|(p*100000.).round() as i64);format!(r#"<a:path path="{}"><a:fillToRect l="{l}" t="{t}" r="{r}" b="{b}"/></a:path>"#,esc(&g.path_kind))
    } else {
        format!(r#"<a:lin ang="{}" scaled="{}"/>"#, (g.angle.rem_euclid(360.) * 60000.) as i64,u8::from(g.scaled))
    };
    format!(r#"<a:gradFill rotWithShape="{}"><a:gsLst>{gs}</a:gsLst>{tail}</a:gradFill>"#,u8::from(g.rotate_with_shape))
}

fn effects_xml(s:&Shape) -> String {
    let source=parse(&s.raw);let sp=source.as_ref().and_then(|e|e.el("spPr"));let effects=sp.and_then(|p|p.el("effectLst"));
    let raw=|e:&El|s.raw.get(e.span.0..e.span.1).unwrap_or("");
    if let Some(dag)=sp.and_then(|p|p.el("effectDag")) {return raw(dag).into();}
    if !s.shadow_changed&&s.shadow==s.original_shadow&&let Some(e)=effects {return raw(e).into();}
    let shadow=s.shadow.map(|sh| {
        let name=if sh.inner {"innerShdw"} else {"outerShdw"};
        let prior=effects.and_then(|e|e.el("innerShdw").or_else(||e.el("outerShdw")));
        let same_color=s.original_shadow.is_some_and(|old|old.color==sh.color&&old.alpha==sh.alpha);
        let color=if same_color {prior.and_then(|p|p.kids.iter().find(|c|matches!(c.local(),"srgbClr"|"schemeClr"|"sysClr"|"prstClr"|"hslClr"|"scrgbClr"))).map(raw).map(str::to_string)} else {None}
            .unwrap_or_else(||format!(r#"<a:srgbClr val="{}"><a:alpha val="{}"/></a:srgbClr>"#,hex(sh.color),(sh.alpha*100000.).round() as i64));
        let attrs=if sh.inner {String::new()} else {format!(r#" sx="{}" sy="{}" kx="{}" ky="{}" algn="{}" rotWithShape="{}""#,(sh.scale[0]*100000.).round() as i64,(sh.scale[1]*100000.).round() as i64,(sh.skew[0]*60000.).round() as i64,(sh.skew[1]*60000.).round() as i64,SHADOW_ALIGN.get(sh.align as usize).unwrap_or(&"b"),u8::from(sh.rotate_with_shape))};
        format!(r#"<a:{name} blurRad="{}" dist="{}" dir="{}"{attrs}>{color}</a:{name}>"#,sh.blur,sh.dist,(sh.dir.rem_euclid(360.)*60000.).round() as i64)
    }).unwrap_or_default();
    let mut content=String::new();let mut inserted=false;
    if let Some(e)=effects {for child in &e.kids {
        if matches!(child.local(),"innerShdw"|"outerShdw"|"prstShdw") {continue;}
        if !inserted&&matches!(child.local(),"reflection"|"softEdge") {content.push_str(&shadow);inserted=true;}
        content.push_str(raw(child));
    }}
    if !inserted {content.push_str(&shadow);}
    if content.is_empty() {return String::new();}
    let attrs=effects.map(|e|e.attrs.iter().map(|(k,v)|format!(" {}=\"{}\"",k,esc(v))).collect::<String>()).unwrap_or_default();
    format!("<a:effectLst{attrs}>{content}</a:effectLst>")
}

fn sppr_xml(s: &Shape) -> String {
    let original=parse(&s.raw);
    let source=|name:&str|original.as_ref().and_then(|e|e.el("spPr")).and_then(|p|p.el(name)).and_then(|e|s.raw.get(e.span.0..e.span.1)).map(str::to_string);
    let fill = match (s.fill_grad.as_ref(), s.fill) {
        (Some(g),_) if s.original_gradient.as_ref()==Some(g)&&source("gradFill").is_some()=>source("gradFill").unwrap(),
        (Some(g), _) if !g.stops.is_empty() => grad_xml(g),
        (_, Some(c)) => format!(r#"<a:solidFill><a:srgbClr val="{}"/></a:solidFill>"#, hex(c)),
        _ if s.ph.is_none() && s.kind == Kind::Shape => "<a:noFill/>".into(),
        _ => String::new(),
    };
    let tail = if s.arrow { r#"<a:tailEnd type="triangle"/>"# } else { "" };
    let ln = match s.line { Some((c, w)) => format!(r#"<a:ln w="{}"><a:solidFill><a:srgbClr val="{}"/></a:solidFill>{tail}</a:ln>"#, (w * EMU_PER_PT as f32) as i64, hex(c)), None if s.restyled && s.kind == Kind::Shape => "<a:ln><a:noFill/></a:ln>".into(), None => String::new() };
    let geom = if let Some(g) = &s.freeform {
        g.xml()
    } else if s.geom == "custom" {
        parse(&s.raw)
            .and_then(|e| e.el("spPr").and_then(|p| p.el("custGeom")).map(|g| s.raw.get(g.span.0..g.span.1).unwrap_or("").to_string()))
            .unwrap_or_default()
    } else {
        format!(r#"<a:prstGeom prst="{}"><a:avLst/></a:prstGeom>"#, esc(&s.geom))
    };
    let eff=effects_xml(s);
    format!("<p:spPr>{}{geom}{fill}{ln}{eff}</p:spPr>", if s.frame_inherited() { String::new() } else { xfrm_xml(s) })
}

/// The objects a `grpSp` can hold.
const GROUP_CHILDREN:[&str;7]=["sp","grpSp","graphicFrame","pic","cxnSp","AlternateContent","contentPart"];

fn group_children_xml(s:&Shape)->Result<String,String>{
    let root=parse(&s.raw).filter(|e|e.local()=="grpSp").ok_or_else(||"Cannot preserve imported group wrapper".to_string())?;
    let mut slots=Vec::new();let mut ids=HashSet::new();
    for child in &root.kids{if GROUP_CHILDREN.contains(&child.local()){
        let id=child.find("cNvPr").and_then(|e|e.int("id")).and_then(|id|u32::try_from(id).ok()).ok_or_else(||"Cannot preserve imported group child identity".to_string())?;
        if !ids.insert(id){return Err("Cannot preserve duplicate imported group child IDs".into());}slots.push((id,child.span));
    }}
    let mut edits=Vec::new();let mut pending=String::new();let mut seen=HashSet::new();let mut previous=None;
    for child in &s.children{
        if !seen.insert(child.id){return Err("Cannot preserve duplicate group child IDs".into());}
        if let Some(index)=slots.iter().position(|(id,_)|*id==child.id){
            if previous.is_some_and(|old|old>=index){return Err("Cannot preserve reordered imported group children".into());}previous=Some(index);let span=slots[index].1;
            if !pending.is_empty(){edits.push(((span.0,span.0),std::mem::take(&mut pending)));}edits.push((span,shape_xml(child)));
        }else{if !child.raw.is_empty(){return Err("Cannot preserve unmapped imported group child".into());}pending.push_str(&shape_xml(child));}
    }
    if slots.iter().any(|(id,_)|!seen.contains(id)){return Err("Cannot preserve an unrepresented imported group child".into());}
    if !pending.is_empty(){let end=slots.last().map(|(_,span)|span.1).or_else(||root.el("grpSpPr").map(|e|e.span.1)).ok_or_else(||"Cannot preserve empty imported group properties".to_string())?;edits.push(((end,end),pending));}
    edits.sort_by_key(|(span,_)|*span);let mut out=String::new();let mut pos=0;for ((a,b),xml) in edits{out.push_str(&s.raw[pos..a]);out.push_str(&xml);pos=b;}out.push_str(&s.raw[pos..]);Ok(out)
}

/// A shape's XML: the original when untouched; otherwise the original with
/// its frame and text replaced, or a fresh element for new shapes.
fn shape_xml(s: &Shape) -> String {
    if !s.dirty && !s.raw.is_empty() {
        return s.raw.clone();
    }
    nv_patch(shape_body_xml(s), s)
}

/// 选择窗格 and 动作设置: the shape's own `cNvPr` takes its name, 隐藏 and
/// click action, rewritten only when they differ from what is written.
fn nv_patch(xml: String, s: &Shape) -> String {
    let Some(root) = parse(&xml) else { return xml };
    let Some(c) = root.kids.iter().find(|k| k.local().starts_with("nv")).and_then(|n| n.el("cNvPr")) else { return xml };
    let link = c.el("hlinkClick");
    let have = link.map(|h| &xml[h.span.0..h.span.1]);
    // Media clips and actions kept as read leave the link alone.
    let want = if s.media.is_some() || matches!(s.action, Some(action::Action::Other)) { have.map(str::to_string) } else { s.action.as_ref().map(action::Action::xml) };
    if c.attr("name").unwrap_or("") == s.name && matches!(c.attr("hidden"), Some("1" | "true")) == s.hidden && want.as_deref() == have { return xml; }
    let (a, b) = c.span;
    let mut quote = None;
    let Some(end) = xml.get(a..b).and_then(|open| open.char_indices().find(|&(_, ch)| match quote { Some(q) => { if ch == q { quote = None; } false } None if ch == '"' || ch == '\'' => { quote = Some(ch); false } None => ch == '>' })).map(|(i, _)| a + i) else { return xml };
    let closed = xml[..end].ends_with('/');
    let mut inner = if closed { String::new() } else { xml[end + 1..b].rsplit_once("</").map_or(String::new(), |(i, _)| i.to_string()) };
    if let Some(h) = link && !closed { inner.replace_range(h.span.0 - end - 1..h.span.1 - end - 1, ""); }
    if let Some(w) = &want { inner.insert_str(0, w); }
    let mut attrs: Vec<(String, String)> = c.attrs.iter().filter(|(k, _)| k != "name" && k != "hidden").cloned().collect();
    attrs.insert(attrs.iter().position(|(k, _)| k == "id").map_or(0, |i| i + 1), ("name".into(), s.name.clone()));
    if s.hidden { attrs.push(("hidden".into(), "1".into())); }
    let open = format!("<{}{}", c.name, attrs.iter().map(|(k, v)| format!(r#" {k}="{}""#, esc(v))).collect::<String>());
    let el = if inner.is_empty() { format!("{open}/>") } else { format!("{open}>{inner}</{}>", c.name) };
    format!("{}{el}{}", &xml[..a], &xml[b..])
}

/// The style of a new shape whose text has a colour of its own, as
/// PowerPoint's shapes have one: what is typed later, or while the shape is
/// still empty, takes it too. Its other parts refer to nothing.
fn style_xml(s: &Shape) -> String {
    let Some(t) = s.text.as_ref().filter(|t| t.own_color.0) else { return String::new() };
    let none = |tag: &str| format!(r#"<a:{tag} idx="0"><a:scrgbClr r="0" g="0" b="0"/></a:{tag}>"#);
    format!(r#"<p:style>{}{}{}<a:fontRef idx="minor"><a:srgbClr val="{}"/></a:fontRef></p:style>"#, none("lnRef"), none("fillRef"), none("effectRef"), hex(t.color))
}

fn shape_body_xml(s: &Shape) -> String {
    if s.kind==Kind::Group&&s.diagram_parts.is_none()&&!s.raw.is_empty()
        && let Ok(xml)=group_children_xml(s){return xml;}
    if !s.raw.is_empty() && s.kind!=Kind::Table
        && let Some(e) = parse(&s.raw)
    {
        let mut edits: Vec<((usize, usize), String)> = vec![];
        let base = e.span.0;
        let at = |x: &El| (x.span.0 - base, x.span.1 - base);
        let sppr = e.el("spPr");
        match sppr.and_then(|p| p.el("xfrm")) {
            _ if s.restyled && s.kind == Kind::Shape && sppr.is_some() => edits.push((at(sppr.unwrap()), sppr_xml(s))),
            Some(x) => edits.push((at(x), xfrm_xml(s))),
            None if s.frame_inherited() => {}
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
        if let Some(t) = &s.text {
            // A shape read without text gets its first after its style.
            let place = e.el("txBody").map(at).or_else(|| { let end = at(e.el("style").or(sppr).filter(|_| e.local() == "sp")?).1; Some((end, end)) });
            if let Some(place) = place { edits.push((place, txbody_xml_margins(t, "p:txBody",s.text_margins,s.text_margins_explicit||s.text_margins!=DEFAULT_TEXT_MARGINS))); }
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
            let losses=tables::losses_xml(s);
            let rot=if s.rot.abs()>0.0001{format!(r#" rot="{}""#,(s.rot*60000.) as i64)}else{String::new()};let flips=format!("{}{}",if s.flip_h{r#" flipH="1""#}else{""},if s.flip_v{r#" flipV="1""#}else{""});
            format!(
                r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="{}" name="{}"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm{rot}{flips}><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/><a:chOff x="{}" y="{}"/><a:chExt cx="{}" cy="{}"/></a:xfrm></p:grpSpPr>{kids}{losses}</p:grpSp>"#,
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
            tables::xml(s)
        }
        Kind::Chart => format!(
            r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{}" name="{}"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></p:xfrm><a:graphic><a:graphicData uri="{CHART_NS}"><c:chart xmlns:c="{CHART_NS}" r:id="{}"/></a:graphicData></a:graphic></p:graphicFrame>"#,
            s.id,
            esc(&s.name),
            s.x,
            s.y,
            s.w.max(0),
            s.h.max(0),
            esc(s.embed.as_deref().unwrap_or(""))
        ),
        Kind::SmartArt => smartart_ooxml::frame_xml(s, s.diagram_parts.as_ref().expect("native SmartArt has diagram parts")),
        Kind::Picture => format!(
            r#"<p:pic><p:nvPicPr><p:cNvPr id="{}" name="{}"{}<p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr>{}</p:nvPr></p:nvPicPr><p:blipFill><a:blip r:embed="{}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#,
            s.id,
            esc(&s.name),
            if s.media.is_some() { r#"><a:hlinkClick r:id="" action="ppaction://media"/></p:cNvPr>"# } else { "/>" },
            s.media.as_ref().map(media::nv_xml).unwrap_or_default(),
            esc(s.embed.as_deref().unwrap_or("")),
            xfrm_xml(s)
        ),
        _ => {
            let tx = if s.name.starts_with("TextBox") { r#" txBox="1""# } else { "" };
            let text = s.text.as_ref().map(|t| txbody_xml_margins(t, "p:txBody",s.text_margins,s.text_margins_explicit||s.text_margins!=DEFAULT_TEXT_MARGINS)).unwrap_or_default();
            let ph=s.ph.as_ref().map(|(t,i)|format!("<p:ph type=\"{}\"{}/>",esc(t),i.map(|i|format!(" idx=\"{i}\"")).unwrap_or_default())).unwrap_or_default();
            if let Some(refs)=s.connector_refs{format!(r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="{}" name="{}"/><p:cNvCxnSpPr><a:stCxn id="{}" idx="{}"/><a:endCxn id="{}" idx="{}"/></p:cNvCxnSpPr><p:nvPr/></p:nvCxnSpPr>{}{text}</p:cxnSp>"#,s.id,esc(&s.name),refs.start_id,refs.start_site,refs.end_id,refs.end_site,sppr_xml(s))}else{format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name="{}"/><p:cNvSpPr{tx}/><p:nvPr>{ph}</p:nvPr></p:nvSpPr>{}{}{text}</p:sp>"#, s.id, esc(&s.name), sppr_xml(s), style_xml(s))}
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod animation_fixtures;
#[cfg(test)]
mod foreign_smartart_fixtures;
