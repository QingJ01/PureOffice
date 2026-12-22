//! Shaped glyph outlines shared by WordArt preview and high-resolution PDF layers.
use crate::{model::{WordArt,WordArtWarp},palette::Rgba};
use std::{collections::VecDeque,sync::{Arc,Mutex,OnceLock}};
use tiny_skia::{Path,PathBuilder,PathSegment,Point,Transform,Paint,Shader,Color,FillRule,Stroke,Pixmap};

const MAX_PATH_VERBS:usize=262_144;

#[derive(Debug,PartialEq)]
pub enum PrepareError {MissingFont,MissingGlyph,Invalid(String)}
impl From<String> for PrepareError {fn from(value:String)->Self {Self::Invalid(value)}}
impl From<&str> for PrepareError {fn from(value:&str)->Self {Self::Invalid(value.into())}}
impl std::fmt::Display for PrepareError {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {match self {Self::MissingFont=>f.write_str("No outline font installed / 缺少字体"),Self::MissingGlyph=>f.write_str("Font lacks some characters / 字体缺少部分字符"),Self::Invalid(message)=>f.write_str(message)}}
}
pub const PDF_FONT_WARNING:&str="艺术字缺少字体或字形：已用红色 U+ 编码诊断替代外观，原文仍可搜索 / WordArt font/glyph unavailable: red U+ diagnostics replace appearance; original text remains searchable";

#[derive(Clone,Debug,PartialEq)]
pub struct Colors {pub fill:Rgba,pub gradient:Option<Rgba>,pub outline:Option<Rgba>,pub glow:Option<Rgba>,pub shadow:Rgba}
pub fn raster_scale(w:f32,h:f32)->f32 {4_f32.min(4096./w).min(4096./h).min((4_000_000./(w*h)).sqrt())}
pub fn reflection_geometry(bounds:[f32;4],h:f32,scale:f32)->[f32;4] {
    let source_bottom=(bounds[3]*scale).ceil()/scale;
    let gap=(2.*scale).ceil()/scale;
    [source_bottom,source_bottom+gap,(h*scale).ceil()/scale,2.*source_bottom+gap]
}
#[derive(Clone,Debug)]
pub struct PreparedArt {pub layers:Vec<ArtLayer>,pub bounds:Option<[f32;4]>,pub frame:[f32;2],pub reflection:bool}
#[derive(Clone,Debug)]
pub struct ArtLayer {pub path:Arc<Path>,pub transform:[f32;6],pub paint:ArtPaint}
#[derive(Clone,Debug)]
pub enum ArtPaint {Fill(ArtFill),Stroke{color:Rgba,width:f32}}
#[derive(Clone,Debug)]
pub enum ArtFill {Solid(Rgba),/// Render-only vertical PDF gradient; endpoint alpha must match after 8-bit quantization.
    Vertical{top:f32,bottom:f32,start:Rgba,end:Rgba}}
#[derive(Clone,PartialEq)]
struct Key {art:WordArt,text:String,w:f32,h:f32,colors:Colors}
type Cache=VecDeque<(Key,Arc<Vec<u8>>)>;

pub fn ink(name:&str) -> Rgba {
    let hex=name.strip_prefix('#').unwrap_or(name);
    if hex.len()==6 && hex.bytes().all(|b|b.is_ascii_hexdigit()) && let Ok(n)=u32::from_str_radix(hex,16) {return Rgba {r:(n>>16) as u8,g:(n>>8) as u8,b:n as u8,a:1.};}
    let mut c=crate::palette::bg_color(name).or_else(||crate::palette::text_color(name)).unwrap_or(Rgba {r:0,g:0,b:0,a:1.}); c.a=1.; c
}

fn alpha(c:f32) -> u8 {(c.clamp(0.,1.)*255.).round() as u8}
fn color(c:Rgba) -> Color {Color::from_rgba8(c.r,c.g,c.b,alpha(c.a))}
fn valid_colors(c:&Colors)->bool {c.fill.a.is_finite()&&c.shadow.a.is_finite()&&c.gradient.is_none_or(|v|v.a.is_finite())&&c.outline.is_none_or(|v|v.a.is_finite())&&c.glow.is_none_or(|v|v.a.is_finite())}
fn validate_request(art:&WordArt,text:&str,w:f32,h:f32,colors:&Colors)->Result<(),String> {
    if !w.is_finite()||!h.is_finite()||w<=0.||h<=0.||w>16384.||h>16384.||text.len()>32768||!art.font_size.is_finite()||!art.outline_width.is_finite()||!art.warp_shift.is_finite()||art.warp_amount.is_some_and(|n|!n.is_finite())||!valid_colors(colors) {return Err("Invalid WordArt size or color / 艺术字尺寸或颜色无效".into());}
    Ok(())
}

pub(crate) fn valid_layer(layer:&ArtLayer)->bool {
    if !layer.transform.iter().all(|v|v.is_finite())||layer.path.segments().any(|s|match s {PathSegment::MoveTo(p)|PathSegment::LineTo(p)=>!p.x.is_finite()||!p.y.is_finite(),PathSegment::QuadTo(p,q)=>[p.x,p.y,q.x,q.y].iter().any(|v|!v.is_finite()),PathSegment::CubicTo(p,q,r)=>[p.x,p.y,q.x,q.y,r.x,r.y].iter().any(|v|!v.is_finite()),PathSegment::Close=>false}) {return false;}
    match &layer.paint {ArtPaint::Fill(ArtFill::Solid(c))=>c.a.is_finite(),ArtPaint::Fill(ArtFill::Vertical {top,bottom,start,end})=>top.is_finite()&&bottom.is_finite()&&bottom>top&&start.a.is_finite()&&end.a.is_finite(),ArtPaint::Stroke {color,width}=>color.a.is_finite()&&width.is_finite()&&*width>=0.}
}
fn cubic(p:[Point;4],t:f32) -> Point {let u=1.-t; Point::from_xy(u*u*u*p[0].x+3.*u*u*t*p[1].x+3.*u*t*t*p[2].x+t*t*t*p[3].x,u*u*u*p[0].y+3.*u*u*t*p[1].y+3.*u*t*t*p[2].y+t*t*t*p[3].y)}

struct Guide {samples:Vec<(f32,Point)>}
impl Guide {
    fn new(points:[Point;4]) -> Self {let mut samples=vec![(0.,points[0])]; for i in 1..=256 {let p=cubic(points,i as f32/256.); let (d,prev)=samples[i-1]; samples.push((d+(p.x-prev.x).hypot(p.y-prev.y),p));} Self {samples}}
    fn at(&self,u:f32) -> Point {let distance=u*self.samples.last().unwrap().0; let i=self.samples.partition_point(|(d,_)|*d<distance).clamp(1,self.samples.len()-1); let (a,p)=self.samples[i-1]; let (b,q)=self.samples[i]; let t=(distance-a)/(b-a).max(f32::EPSILON); Point::from_xy(p.x+(q.x-p.x)*t,p.y+(q.y-p.y)*t)}
}

// ECMA-376 presetTextWarpDefinitions: endpoints/control points, mapped by arc length.
fn guides(art:&WordArt,w:f32,h:f32) -> (Guide,Guide) {
    let (default,max)=art.warp.adjustment(); let a=art.warp_amount.unwrap_or(default).clamp(0.,max); let dy=a*h;
    let ys=match art.warp {
        WordArtWarp::CurveUp=>([dy,dy*1.25,dy*0.75,0.],[h-dy*0.375,h+dy*0.125,h+dy*0.125,h-dy*0.375]),
        WordArtWarp::CurveDown=>([0.,dy*0.75,dy*1.25,dy],[h-dy*0.375,h+dy*0.125,h+dy*0.125,h-dy*0.375]),
        WordArtWarp::Wave=>([dy,dy-dy*10./3.,dy+dy*10./3.,dy],[h-dy,h-dy-dy*10./3.,h-dy+dy*10./3.,h-dy]),
        WordArtWarp::Inflate=>([dy,-dy/3.,-dy/3.,dy],[h-dy,h+dy/3.,h+dy/3.,h-dy]),
        WordArtWarp::Deflate=>{let d=a*w.min(h)*4./3.; ([0.,d,d,0.],[h,h-d,h-d,h])},
        WordArtWarp::None=>([0.;4],[h;4]),
    };
    let (top,bottom)=if art.warp==WordArtWarp::Wave {let of=2.*w*art.warp_shift.clamp(-0.1,0.1); let left=of.min(0.); let right=of.max(0.); let dx=(left+w-right)/3.; ([-left,-left+dx,(-left+dx+w-right)/2.,w-right],[right,right+dx,(right+dx+w+left)/2.,w+left])} else {([0.,w/3.,w*2./3.,w],[0.,w/3.,w*2./3.,w])};
    (Guide::new(std::array::from_fn(|i|Point::from_xy(top[i],ys.0[i]))),Guide::new(std::array::from_fn(|i|Point::from_xy(bottom[i],ys.1[i]))))
}

struct Outline<'a> {path:&'a mut PathBuilder,x:f32,y:f32,scale:f32,verbs:&'a mut usize,overflow:&'a mut bool,limit:usize}
impl Outline<'_> {
    fn push(&mut self,draw:impl FnOnce(&mut PathBuilder)) {
        if *self.overflow {return;}
        if *self.verbs>=self.limit {*self.overflow=true;return;}
        *self.verbs+=1;draw(self.path);
    }
    fn check_budget(&self)->Result<(),String> {if *self.overflow {Err("WordArt exceeds 262144 path verbs / 艺术字路径过于复杂".into())} else {Ok(())}}
}
impl ttf_parser::OutlineBuilder for Outline<'_> {
    fn move_to(&mut self,x:f32,y:f32) {let (x,y)=(self.x+x*self.scale,self.y-y*self.scale);self.push(|p|p.move_to(x,y));}
    fn line_to(&mut self,x:f32,y:f32) {let (x,y)=(self.x+x*self.scale,self.y-y*self.scale);self.push(|p|p.line_to(x,y));}
    fn quad_to(&mut self,x:f32,y:f32,xx:f32,yy:f32) {let (x,y,xx,yy)=(self.x+x*self.scale,self.y-y*self.scale,self.x+xx*self.scale,self.y-yy*self.scale);self.push(|p|p.quad_to(x,y,xx,yy));}
    fn curve_to(&mut self,x:f32,y:f32,xx:f32,yy:f32,xxx:f32,yyy:f32) {let (x,y,xx,yy,xxx,yyy)=(self.x+x*self.scale,self.y-y*self.scale,self.x+xx*self.scale,self.y-yy*self.scale,self.x+xxx*self.scale,self.y-yyy*self.scale);self.push(|p|p.cubic_to(x,y,xx,yy,xxx,yyy));}
    fn close(&mut self) {self.push(|p|p.close());}
}

struct OutlineGlyph {id:u16,x_advance:f32,x_offset:f32,y_offset:f32}
struct OutlineRun {data:Arc<Vec<u8>>,index:u32,scale:f32,advance:f32,glyphs:Vec<OutlineGlyph>}

fn outline_runs(text:&str,font:&str,size:f32)->Result<Vec<OutlineRun>,PrepareError> {
    let selected=crate::pdf_portable::outline_runs(font,text);
    if selected.is_empty()&&!text.is_empty(){return Err(PrepareError::MissingFont);}
    selected.into_iter().map(|(data,index,text)| {
        let face=rustybuzz::Face::from_slice(&data,index).ok_or("Invalid outline font / 字体不可用")?;
        let scale=size/face.units_per_em() as f32;
        let mut buffer=rustybuzz::UnicodeBuffer::new();buffer.push_str(&text);buffer.guess_segment_properties();
        let shaped=rustybuzz::shape(&face,&[],buffer);
        let mut advance=0.;let mut glyphs=Vec::new();
        for (glyph,pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
            advance+=pos.x_advance as f32*scale;
            glyphs.push(OutlineGlyph {id:glyph.glyph_id as u16,x_advance:pos.x_advance as f32,x_offset:pos.x_offset as f32,y_offset:pos.y_offset as f32});
        }
        Ok(OutlineRun {data,index,scale,advance,glyphs})
    }).collect()
}

/// Pre-positioned glyphs (character, pen x, baseline y in px) of one face at
/// `size` px as a single path — an equation's KaTeX run in a PDF. Also the
/// indices of characters the face does not map, for the caller to draw as
/// text in a fallback font. `None` path: nothing had an outline.
pub fn glyph_outlines(data:&[u8],glyphs:&[(char,f32,f32)],size:f32)->(Option<Path>,Vec<usize>) {
    let Ok(face)=ttf_parser::Face::parse(data,0) else {return (None,(0..glyphs.len()).collect())};
    let scale=size/face.units_per_em() as f32;let mut path=PathBuilder::new();let (mut verbs,mut overflow,mut missing)=(0,false,vec![]);
    for (i,&(ch,x,y)) in glyphs.iter().enumerate() {
        let Some(id)=face.glyph_index(ch).filter(|g|g.0!=0) else {missing.push(i);continue};
        face.outline_glyph(id,&mut Outline {path:&mut path,x,y,scale,verbs:&mut verbs,overflow:&mut overflow,limit:MAX_PATH_VERBS});
    }
    (if overflow {None} else {path.finish()},missing)
}

fn path(art:&WordArt,text:&str,w:f32,h:f32,font:&str) -> Result<Option<(Path,[f32;4])>,PrepareError> {
    if text.trim().is_empty() {return Ok(None);}
    let size=art.font_size.clamp(8.,144.); let mut path=PathBuilder::new(); let mut count=0; let mut verbs=0; let mut overflow=false;let mut missing=false;
    let lines=text.lines().map(|line|outline_runs(line,font,size)).collect::<Result<Vec<_>,_>>()?;
    let widths=lines.iter().map(|line|line.iter().map(|run|run.advance).sum::<f32>()).collect::<Vec<_>>(); let width=widths.iter().copied().fold(0.,f32::max);
    for (i,line) in lines.iter().enumerate() {let mut x=(width-widths[i])/2.; let y=i as f32*size*1.2;
        for run in line {
            let face=rustybuzz::Face::from_slice(&run.data,run.index).ok_or("Invalid outline font / 字体不可用")?;
            for glyph in &run.glyphs {count+=1; if count>4096 {return Err("WordArt exceeds 4096 glyphs / 艺术字过长".into());}
                if glyph.id==0 {missing=true;x+=glyph.x_advance*run.scale;continue;}
                let budget={let mut outline=Outline {path:&mut path,x:x+glyph.x_offset*run.scale,y:y-glyph.y_offset*run.scale,scale:run.scale,verbs:&mut verbs,overflow:&mut overflow,limit:MAX_PATH_VERBS};face.outline_glyph(ttf_parser::GlyphId(glyph.id),&mut outline);outline.check_budget()};budget?;x+=glyph.x_advance*run.scale;
            }
        }
    }
    if missing {return Err(PrepareError::MissingGlyph);}
    let Some(source)=path.finish() else {return Ok(None)}; let bounds=source.compute_tight_bounds().unwrap_or(source.bounds());
    if ![bounds.left(),bounds.top(),bounds.right(),bounds.bottom()].iter().all(|v|v.is_finite()) {return Err("Invalid WordArt outline bounds / 艺术字轮廓范围无效".into());}
    let margin=2.+(art.outline_width.max(0.)/2.).max(if art.glow.is_some() {4.} else {0.}).max(if art.shadow {2.} else {0.});
    let room_w=(w-2.*margin).max(1.); let room_h=(h-2.*margin).max(1.)*if art.reflection {0.6} else {1.};
    let natural_h=bounds.height()*if art.warp==WordArtWarp::None {1.} else {1.6}; let fit=(room_w/bounds.width().max(0.01)).min(room_h/natural_h.max(0.01)).min(1.);
    let (dw,dh)=(bounds.width()*fit,natural_h*fit); let (left,top)=(margin+(room_w-dw)/2.,margin+(room_h-dh)/2.); let (upper,lower)=guides(art,dw,dh);
    if ![dw,dh,left,top].iter().all(|v|v.is_finite()) {return Err("Invalid WordArt geometry / 艺术字几何无效".into());}
    let map=|p:Point| {let u=(p.x-bounds.left())/bounds.width().max(0.01); let v=(p.y-bounds.top())/bounds.height().max(0.01); let a=upper.at(u); let b=lower.at(u); Point::from_xy(left+a.x+(b.x-a.x)*v,top+a.y+(b.y-a.y)*v)};
    let mut out=PathBuilder::new(); for segment in source.segments() {match segment {
        PathSegment::MoveTo(p)=>{let p=map(p); if !p.x.is_finite()||!p.y.is_finite(){return Err("Invalid WordArt geometry / 艺术字几何无效".into());} out.move_to(p.x,p.y);}, PathSegment::LineTo(p)=>{let p=map(p); if !p.x.is_finite()||!p.y.is_finite(){return Err("Invalid WordArt geometry / 艺术字几何无效".into());} out.line_to(p.x,p.y);},
        PathSegment::QuadTo(p,q)=>{let p=map(p); let q=map(q); if ![p.x,p.y,q.x,q.y].iter().all(|v|v.is_finite()){return Err("Invalid WordArt geometry / 艺术字几何无效".into());} out.quad_to(p.x,p.y,q.x,q.y);},
        PathSegment::CubicTo(p,q,r)=>{let p=map(p); let q=map(q); let r=map(r); if ![p.x,p.y,q.x,q.y,r.x,r.y].iter().all(|v|v.is_finite()){return Err("Invalid WordArt geometry / 艺术字几何无效".into());} out.cubic_to(p.x,p.y,q.x,q.y,r.x,r.y);}, PathSegment::Close=>out.close(),
    }}
    let Some(out)=out.finish() else {return Ok(None)};let b=out.compute_tight_bounds().unwrap_or(out.bounds());let bounds=[b.left(),b.top(),b.right(),b.bottom()];
    if !bounds.iter().all(|v|v.is_finite()) {return Err("Invalid WordArt outline bounds / 艺术字轮廓范围无效".into());} Ok(Some((out,bounds)))
}

pub fn prepare(art:&WordArt,text:&str,w:f32,h:f32,colors:&Colors)->Result<PreparedArt,String> {
    prepare_with_font(art,text,w,h,colors,"")
}

pub fn prepare_with_font(art:&WordArt,text:&str,w:f32,h:f32,colors:&Colors,font:&str)->Result<PreparedArt,String> {
    prepare_with_font_checked(art,text,w,h,colors,font).map_err(|e|e.to_string())
}

pub fn prepare_with_font_checked(art:&WordArt,text:&str,w:f32,h:f32,colors:&Colors,font:&str)->Result<PreparedArt,PrepareError> {
    validate_request(art,text,w,h,colors)?;
    let Some((path,bounds))=path(art,text,w,h,font)? else {return Ok(PreparedArt {layers:vec![],bounds:None,frame:[w,h],reflection:art.reflection})};
    let path=Arc::new(path);let mut layers=Vec::with_capacity(11);
    let mut add=|transform,paint|layers.push(ArtLayer {path:path.clone(),transform,paint});
    if art.shadow {add([1.,0.,0.,1.,2.,2.],ArtPaint::Fill(ArtFill::Solid(colors.shadow)));}
    if let Some(mut glow)=colors.glow {glow.a*=0.04;for width in (1..=8).rev(){add([1.,0.,0.,1.,0.,0.],ArtPaint::Stroke {color:glow,width:width as f32});}}
    if let Some(outline)=colors.outline {let width=art.outline_width.clamp(0.,10.);if width>0. {add([1.,0.,0.,1.,0.,0.],ArtPaint::Stroke {color:outline,width});}}
    let fill=if let Some(end)=colors.gradient.filter(|_|bounds[3]>bounds[1]) {ArtFill::Vertical {top:bounds[1],bottom:bounds[3],start:colors.fill,end}} else {ArtFill::Solid(colors.fill)};
    add([1.,0.,0.,1.,0.,0.],ArtPaint::Fill(fill));
    Ok(PreparedArt {layers,bounds:Some(bounds),frame:[w,h],reflection:art.reflection})
}

pub fn prepare_pdf(art:&WordArt,text:&str,w:f32,h:f32,colors:&Colors,font:&str)->Result<(PreparedArt,Option<&'static str>),String> {
    match prepare_with_font_checked(art,text,w,h,colors,font) {
        Ok(prepared)=>Ok((prepared,None)),
        Err(PrepareError::MissingFont|PrepareError::MissingGlyph)=>Ok((font_diagnostic(text,w,h)?,Some(PDF_FONT_WARNING))),
        Err(error)=>Err(error.to_string()),
    }
}

fn font_diagnostic(text:&str,w:f32,h:f32)->Result<PreparedArt,String> {
    if text.chars().count()>4096 {return Err("WordArt exceeds 4096 glyphs / 艺术字过长".into());}
    // Escape every scalar to avoid ambiguity; stroke hex needs no installed font.
    let tokens:Vec<_>=text.chars().map(|ch|format!("U+{:04X}",ch as u32)).collect();
    let columns=((w/60.).floor() as usize).max(1).min(tokens.len().max(1));let rows=tokens.len().div_ceil(columns).max(1);
    let scale=((w-4.).max(0.1)/(columns as f32*50.)).min((h-4.).max(0.1)/(rows as f32*12.));
    let segments=[(0.,0.,4.,0.),(4.,0.,4.,4.),(4.,4.,4.,8.),(0.,8.,4.,8.),(0.,4.,0.,8.),(0.,0.,0.,4.),(0.,4.,4.,4.)];
    let masks=[0x3f,0x06,0x5b,0x4f,0x66,0x6d,0x7d,0x07,0x7f,0x6f,0x77,0x7c,0x39,0x5e,0x79,0x71];
    let mut path=PathBuilder::new();let mut verbs=0;
    for (i,token) in tokens.iter().enumerate() {
        for (j,ch) in token.chars().enumerate() {
            let x=2.+((i%columns) as f32*50.+j as f32*6.)*scale;let y=2.+(i/columns) as f32*12.*scale;
            let mask=if ch=='U' {0x3e} else {ch.to_digit(16).map(|n|masks[n as usize]).unwrap_or(0)};
            let strokes:Vec<_>=if ch=='+' {vec![(0.,4.,4.,4.),(2.,2.,2.,6.)]} else {segments.iter().enumerate().filter(|(k,_)|mask&(1<<k)!=0).map(|(_,s)|*s).collect()};
            for (a,b,c,d) in strokes {verbs+=2;if verbs+5>MAX_PATH_VERBS {return Err("WordArt exceeds 262144 path verbs / 艺术字路径过于复杂".into());}path.move_to(x+a*scale,y+b*scale);path.line_to(x+c*scale,y+d*scale);}
        }
    }
    path.move_to(0.5,0.5);path.line_to(w-0.5,0.5);path.line_to(w-0.5,h-0.5);path.line_to(0.5,h-0.5);path.close();
    let path=Arc::new(path.finish().ok_or("Invalid WordArt diagnostic geometry")?);
    Ok(PreparedArt {layers:vec![ArtLayer {path,transform:[1.,0.,0.,1.,0.,0.],paint:ArtPaint::Stroke {color:Rgba {r:190,g:0,b:0,a:1.},width:scale.clamp(0.1,1.)}}],bounds:Some([0.,0.,w,h]),frame:[w,h],reflection:false})
}

pub fn render(art:&WordArt,text:&str,w:f32,h:f32,colors:&Colors) -> Result<Arc<Vec<u8>>,String> {
    validate_request(art,text,w,h,colors)?;
    static CACHE:OnceLock<Mutex<Cache>>=OnceLock::new(); let cache=CACHE.get_or_init(Default::default); let key=Key {art:art.clone(),text:text.into(),w,h,colors:colors.clone()};
    if let Ok(mut cached)=cache.lock() && let Some(i)=cached.iter().position(|(k,_)|k==&key) {let entry=cached.remove(i).unwrap(); let png=entry.1.clone(); cached.push_back(entry); return Ok(png);}
    let prepared=prepare(art,text,w,h,colors)?;
    let scale=raster_scale(w,h); let mut image=Pixmap::new((w*scale).ceil().max(1.) as u32,(h*scale).ceil().max(1.) as u32).ok_or("Cannot allocate WordArt / 无法分配艺术字图像")?;
    if let Some(bounds)=prepared.bounds {
        let tr=Transform::from_scale(scale,scale);
        for layer in &prepared.layers {
            if !valid_layer(layer) {return Err("Invalid WordArt layer / 艺术字图层无效".into());}
            let [a,b,c,d,x,y]=layer.transform;let Some(path)=layer.path.as_ref().clone().transform(Transform::from_row(a,b,c,d,x,y)) else {return Err("Invalid WordArt transform / 艺术字变换无效".into());};
            match &layer.paint {
                ArtPaint::Fill(ArtFill::Solid(c))=>image.fill_path(&path,&Paint {shader:Shader::SolidColor(color(*c)),..Default::default()},FillRule::Winding,tr,None),
                ArtPaint::Fill(ArtFill::Vertical {top,bottom,start,end})=>{let shader=tiny_skia::LinearGradient::new(Point::from_xy(0.,*top),Point::from_xy(0.,*bottom),vec![tiny_skia::GradientStop::new(0.,color(*start)),tiny_skia::GradientStop::new(1.,color(*end))],tiny_skia::SpreadMode::Pad,Transform::identity()).ok_or("Invalid WordArt gradient / 艺术字渐变无效")?;image.fill_path(&path,&Paint {shader,..Default::default()},FillRule::Winding,tr,None);}
                ArtPaint::Stroke {color:c,width}=>image.stroke_path(&path,&Paint {shader:Shader::SolidColor(color(*c)),..Default::default()},&Stroke {width:*width,..Default::default()},tr,None),
            }
        }
        if prepared.reflection {let source=image.data().to_vec(); let (iw,ih)=(image.width() as usize,image.height() as usize); let [source_bottom,reflection_start,_,_]=reflection_geometry(bounds,h,scale);let bottom=(source_bottom*scale).round() as usize;let start=(reflection_start*scale).round() as usize;let start=start.min(ih); let dest=image.data_mut();
            for y in start..ih {let Some(sy)=bottom.checked_sub(y-start+1) else {break}; let fade=0.35*(1.-(y-start) as f32/(ih-start).max(1) as f32); for x in 0..iw {let a=(sy*iw+x)*4; let b=(y*iw+x)*4; let alpha=source[a+3] as f32/255.*fade; for c in 0..4 {dest[b+c]=(source[a+c] as f32*fade+dest[b+c] as f32*(1.-alpha)).round().min(255.) as u8;}}}
        }
    }
    let png=Arc::new(image.encode_png().map_err(|e|e.to_string())?); if let Ok(mut cached)=cache.lock() {cached.push_back((key,png.clone())); while cached.len()>12 {cached.pop_front();}} Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttf_parser::OutlineBuilder;
    #[test]
    fn wordart_preset_guides_follow_endpoints_and_arc_length() {
        let mut a=WordArt {warp:WordArtWarp::CurveUp,..Default::default()}; let (top,bottom)=guides(&a,300.,100.); assert!((top.at(0.).y-45.977).abs()<0.001); assert!(top.at(1.).y.abs()<0.001); assert!((bottom.at(0.5).y-100.).abs()<0.001);
        a.warp=WordArtWarp::Inflate; let (top,bottom)=guides(&a,300.,100.); assert!(top.at(0.5).y.abs()<0.001); assert!((bottom.at(0.5).y-100.).abs()<0.001);
        a.warp=WordArtWarp::Deflate; let (top,_)=guides(&a,300.,100.); assert!((top.at(0.5).y-18.75).abs()<0.001);
        a.warp=WordArtWarp::Wave; let (top,bottom)=guides(&a,300.,100.); assert!((top.at(0.).y-12.5).abs()<0.001); assert!((bottom.at(1.).y-87.5).abs()<0.001);
    }
    #[test]
    fn wordart_glyph_effects_are_visible_and_cached() {
        let colors=Colors {fill:Rgba {r:20,g:70,b:160,a:1.},gradient:Some(Rgba {r:210,g:40,b:80,a:1.}),outline:None,glow:None,shadow:Rgba {r:0,g:0,b:0,a:0.4}};
        let mut art=WordArt {warp:WordArtWarp::Wave,..Default::default()}; let base=render(&art,"Office 办公",320.,90.,&colors).unwrap(); let again=render(&art,"Office 办公",320.,90.,&colors).unwrap(); assert!(Arc::ptr_eq(&base,&again));
        let img=image::load_from_memory(&base).unwrap().into_rgba8(); assert_eq!(img.dimensions(),(1280,360)); assert!(img.pixels().any(|p|p[3]>200 && p[2]>p[0])); assert!(img.pixels().any(|p|p[3]>200 && p[0]>p[2]));
        art.reflection=true; let reflected=render(&art,"Office 办公",320.,90.,&colors).unwrap(); assert_ne!(base,reflected); let img=image::load_from_memory(&reflected).unwrap().into_rgba8(); assert!(img.enumerate_pixels().any(|(_,y,p)|y>240 && p[3]>0 && p[3]<100));
    }

    #[test]
    fn prepared_layers_share_warp_geometry_and_effect_order() {
        let colors=Colors {fill:Rgba {r:20,g:70,b:160,a:0.75},gradient:Some(Rgba {r:210,g:40,b:80,a:1.}),outline:Some(Rgba {r:0,g:0,b:0,a:0.5}),glow:Some(Rgba {r:40,g:90,b:210,a:0.8}),shadow:Rgba {r:0,g:0,b:0,a:0.4}};
        let art=WordArt {warp:WordArtWarp::Wave,warp_shift:0.1,outline_width:15.,shadow:true,..Default::default()};
        let prepared=prepare(&art,"Office\n办公",320.,90.,&colors).unwrap();
        assert_eq!(prepared.frame,[320.,90.]);assert!(!prepared.reflection);assert_eq!(prepared.layers.len(),11);
        let bounds=prepared.bounds.unwrap();assert!(bounds.iter().all(|v|v.is_finite()));assert!(prepared.layers.iter().all(|l|Arc::ptr_eq(&l.path,&prepared.layers[0].path)));
        assert_eq!(prepared.layers[0].transform,[1.,0.,0.,1.,2.,2.]);
        for (layer,width) in prepared.layers[1..9].iter().zip((1..=8).rev()) {assert!(matches!(layer.paint,ArtPaint::Stroke {width:w,..} if w==width as f32));}
        assert!(matches!(prepared.layers[9].paint,ArtPaint::Stroke {width:10.,..}));
        assert!(matches!(prepared.layers[10].paint,ArtPaint::Fill(ArtFill::Vertical {top,bottom,..}) if top==bounds[1]&&bottom==bounds[3]));
        for warp in [WordArtWarp::None,WordArtWarp::CurveUp,WordArtWarp::CurveDown,WordArtWarp::Wave,WordArtWarp::Inflate,WordArtWarp::Deflate] {
            let art=WordArt {warp,..art.clone()};assert!(prepare(&art,"A\n中",320.,90.,&colors).is_ok());
        }
    }

    #[test]
    fn requested_system_font_supplies_missing_outline_glyphs() {
        let colors=Colors {fill:Rgba {r:20,g:70,b:160,a:1.},gradient:None,outline:None,glow:None,shadow:Rgba {r:0,g:0,b:0,a:0.4}};
        let art=WordArt::default();
        assert!(prepare_with_font(&art,"مرحبا",240.,80.,&colors,"Noto Sans CJK SC").is_ok());
    }

    #[test]
    fn glyph_outlines_place_glyphs_and_report_unmapped_characters() {
        let data=include_bytes!("../../../assets/fonts/katex/KaTeX_Main-Regular.ttf");
        let (path,missing)=glyph_outlines(data,&[('E',0.,20.),(' ',12.,20.),('中',20.,20.),('m',30.,20.)],18.);
        let b=path.unwrap().bounds();assert_eq!(missing,vec![2]);
        assert!(b.left()>=0.&&b.left()<2.&&b.right()>40.&&b.bottom()<=20.5&&b.top()>5.,"{b:?}");
    }

    #[test]
    fn system_ui_font_requests_still_yield_outlines() {
        // Recent macOS ships SFNS.ttf with outlines ttf-parser cannot read:
        // the document's system font must fall back to a face that has paths.
        let colors=Colors {fill:Rgba {r:20,g:70,b:160,a:1.},gradient:None,outline:None,glow:None,shadow:Rgba {r:0,g:0,b:0,a:0.4}};
        for font in ["",".SystemUIFont"] {
            let prepared=prepare_with_font_checked(&WordArt::default(),"ArtWord",240.,90.,&colors,font).unwrap();
            assert!(!prepared.layers.is_empty()&&prepared.bounds.is_some_and(|b|b[2]-b[0]>50.),"{font:?} drew nothing");
        }
    }

    #[test]
    fn prepared_art_keeps_empty_text_and_rejects_nonfinite_color() {
        let colors=Colors {fill:Rgba {r:20,g:70,b:160,a:1.},gradient:None,outline:None,glow:None,shadow:Rgba {r:0,g:0,b:0,a:0.4}};
        let prepared=prepare(&WordArt::default()," \n\t",320.,90.,&colors).unwrap();assert!(prepared.layers.is_empty());assert_eq!(prepared.bounds,None);
        let mut invalid=colors;invalid.fill.a=f32::NAN;assert!(prepare(&WordArt::default(),"A",320.,90.,&invalid).is_err());
    }

    #[test]
    fn wordart_whitespace_controls_and_size_limits_keep_existing_behavior() {
        let colors=Colors {fill:Rgba {r:20,g:70,b:160,a:1.},gradient:None,outline:None,glow:None,shadow:Rgba {r:0,g:0,b:0,a:0.4}};
        for text in [" \n\t","A\u{200d}B","A\u{fe0f}B"] {assert!(prepare(&WordArt::default(),text,320.,90.,&colors).is_ok(),"rejected {text:?}");}
        let blank=render(&WordArt::default()," \n\t",320.,90.,&colors).unwrap();let blank=image::load_from_memory(&blank).unwrap().into_rgba8();assert!(blank.pixels().all(|p|p[3]==0));
        assert!(prepare(&WordArt::default(),"A",0.,90.,&colors).is_err());assert!(prepare(&WordArt::default(),"A",16385.,90.,&colors).is_err());
        assert!(prepare(&WordArt::default(),&"A".repeat(32769),320.,90.,&colors).is_err());assert!(prepare(&WordArt::default(),&"A".repeat(4097),320.,90.,&colors).is_err());
    }

    #[test]
    fn outline_verb_budget_stops_collection_at_the_limit() {
        let mut path=PathBuilder::new();let mut verbs=0;let mut overflow=false;
        let result={let mut outline=Outline {path:&mut path,x:0.,y:0.,scale:1.,verbs:&mut verbs,overflow:&mut overflow,limit:MAX_PATH_VERBS};outline.move_to(0.,0.);for i in 1..=MAX_PATH_VERBS {outline.line_to(i as f32,1.);}outline.line_to(0.,0.);outline.check_budget()};
        assert_eq!(result.unwrap_err(),"WordArt exceeds 262144 path verbs / 艺术字路径过于复杂");
        assert_eq!(MAX_PATH_VERBS,262_144);assert!(overflow);assert_eq!(verbs,MAX_PATH_VERBS);assert_eq!(path.finish().unwrap().segments().count(),MAX_PATH_VERBS);
    }

    #[test]
    fn wave_shift_moves_endpoints_in_opposite_directions() {
        let mut art=WordArt {warp:WordArtWarp::Wave,warp_shift:0.1,..Default::default()};let (top,bottom)=guides(&art,300.,100.);assert!((top.at(0.).x).abs()<0.001);assert!((bottom.at(0.).x-60.).abs()<0.001);
        art.warp_shift= -0.1;let (top,bottom)=guides(&art,300.,100.);assert!((top.at(0.).x-60.).abs()<0.001);assert!((bottom.at(0.).x).abs()<0.001);
    }
}
