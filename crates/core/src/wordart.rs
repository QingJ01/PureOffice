//! Shaped glyph outlines shared by WordArt preview and high-resolution PDF layers.
use crate::{model::{WordArt,WordArtWarp},palette::Rgba};
use std::{collections::VecDeque,sync::{Arc,Mutex,OnceLock}};
use tiny_skia::{Path,PathBuilder,PathSegment,Point,Transform,Paint,Shader,Color,FillRule,Stroke,Pixmap};

#[derive(Clone,Debug,PartialEq)]
pub struct Colors {pub fill:Rgba,pub gradient:Option<Rgba>,pub outline:Option<Rgba>,pub glow:Option<Rgba>,pub shadow:Rgba}
#[derive(Clone,PartialEq)]
struct Key {art:WordArt,text:String,w:f32,h:f32,colors:Colors}
type Cache=VecDeque<(Key,Arc<Vec<u8>>)>;

pub fn ink(name:&str) -> Rgba {
    let hex=name.strip_prefix('#').unwrap_or(name);
    if hex.len()==6 && hex.bytes().all(|b|b.is_ascii_hexdigit()) && let Ok(n)=u32::from_str_radix(hex,16) {return Rgba {r:(n>>16) as u8,g:(n>>8) as u8,b:n as u8,a:1.};}
    let mut c=crate::palette::bg_color(name).or_else(||crate::palette::text_color(name)).unwrap_or(Rgba {r:0,g:0,b:0,a:1.}); c.a=1.; c
}

fn color(c:Rgba) -> Color {Color::from_rgba8(c.r,c.g,c.b,(c.a.clamp(0.,1.)*255.).round() as u8)}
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

struct Outline<'a> {path:&'a mut PathBuilder,x:f32,y:f32,scale:f32}
impl ttf_parser::OutlineBuilder for Outline<'_> {
    fn move_to(&mut self,x:f32,y:f32) {self.path.move_to(self.x+x*self.scale,self.y-y*self.scale);}
    fn line_to(&mut self,x:f32,y:f32) {self.path.line_to(self.x+x*self.scale,self.y-y*self.scale);}
    fn quad_to(&mut self,x:f32,y:f32,xx:f32,yy:f32) {self.path.quad_to(self.x+x*self.scale,self.y-y*self.scale,self.x+xx*self.scale,self.y-yy*self.scale);}
    fn curve_to(&mut self,x:f32,y:f32,xx:f32,yy:f32,xxx:f32,yyy:f32) {self.path.cubic_to(self.x+x*self.scale,self.y-y*self.scale,self.x+xx*self.scale,self.y-yy*self.scale,self.x+xxx*self.scale,self.y-yyy*self.scale);}
    fn close(&mut self) {self.path.close();}
}

fn path(art:&WordArt,text:&str,w:f32,h:f32) -> Result<Option<Path>,String> {
    if text.trim().is_empty() {return Ok(None);}
    let (data,index)=crate::pdf_portable::outline_font().ok_or("No outline font installed / 缺少字体")?;
    let face=rustybuzz::Face::from_slice(data,index).ok_or("Invalid outline font / 字体不可用")?;
    let size=art.font_size.clamp(8.,144.); let scale=size/face.units_per_em() as f32; let mut path=PathBuilder::new(); let mut count=0;
    let lines=text.lines().map(|line| {let mut b=rustybuzz::UnicodeBuffer::new(); b.push_str(line); b.guess_segment_properties(); rustybuzz::shape(&face,&[],b)}).collect::<Vec<_>>();
    let widths=lines.iter().map(|line|line.glyph_positions().iter().map(|p|p.x_advance as f32*scale).sum::<f32>()).collect::<Vec<_>>(); let width=widths.iter().copied().fold(0.,f32::max);
    for (i,line) in lines.iter().enumerate() {let mut x=(width-widths[i])/2.; let y=i as f32*size*1.2;
        for (glyph,pos) in line.glyph_infos().iter().zip(line.glyph_positions()) {count+=1; if count>4096 {return Err("WordArt exceeds 4096 glyphs / 艺术字过长".into());} else if glyph.glyph_id==0 {return Err("Font lacks some characters / 字体缺少部分字符".into());}
            face.outline_glyph(ttf_parser::GlyphId(glyph.glyph_id as u16),&mut Outline {path:&mut path,x:x+pos.x_offset as f32*scale,y:y-pos.y_offset as f32*scale,scale}); x+=pos.x_advance as f32*scale;
        }
    }
    let Some(source)=path.finish() else {return Ok(None)}; let bounds=source.compute_tight_bounds().unwrap_or(source.bounds());
    let margin=2.+(art.outline_width.max(0.)/2.).max(if art.glow.is_some() {4.} else {0.}).max(if art.shadow {2.} else {0.});
    let room_w=(w-2.*margin).max(1.); let room_h=(h-2.*margin).max(1.)*if art.reflection {0.6} else {1.};
    let natural_h=bounds.height()*if art.warp==WordArtWarp::None {1.} else {1.6}; let fit=(room_w/bounds.width().max(0.01)).min(room_h/natural_h.max(0.01)).min(1.);
    let (dw,dh)=(bounds.width()*fit,natural_h*fit); let (left,top)=(margin+(room_w-dw)/2.,margin+(room_h-dh)/2.); let (upper,lower)=guides(art,dw,dh);
    let map=|p:Point| {let u=(p.x-bounds.left())/bounds.width().max(0.01); let v=(p.y-bounds.top())/bounds.height().max(0.01); let a=upper.at(u); let b=lower.at(u); Point::from_xy(left+a.x+(b.x-a.x)*v,top+a.y+(b.y-a.y)*v)};
    let mut out=PathBuilder::new(); for segment in source.segments() {match segment {
        PathSegment::MoveTo(p)=>{let p=map(p); out.move_to(p.x,p.y);}, PathSegment::LineTo(p)=>{let p=map(p); out.line_to(p.x,p.y);},
        PathSegment::QuadTo(p,q)=>{let p=map(p); let q=map(q); out.quad_to(p.x,p.y,q.x,q.y);},
        PathSegment::CubicTo(p,q,r)=>{let p=map(p); let q=map(q); let r=map(r); out.cubic_to(p.x,p.y,q.x,q.y,r.x,r.y);}, PathSegment::Close=>out.close(),
    }} Ok(out.finish())
}

pub fn render(art:&WordArt,text:&str,w:f32,h:f32,colors:&Colors) -> Result<Arc<Vec<u8>>,String> {
    if !w.is_finite() || !h.is_finite() || w<=0. || h<=0. || w>16384. || h>16384. || text.len()>32768 || !art.font_size.is_finite() || !art.outline_width.is_finite() || !art.warp_shift.is_finite() || art.warp_amount.is_some_and(|n|!n.is_finite()) {return Err("Invalid WordArt size / 艺术字尺寸无效".into());}
    static CACHE:OnceLock<Mutex<Cache>>=OnceLock::new(); let cache=CACHE.get_or_init(Default::default); let key=Key {art:art.clone(),text:text.into(),w,h,colors:colors.clone()};
    if let Ok(mut cached)=cache.lock() && let Some(i)=cached.iter().position(|(k,_)|k==&key) {let entry=cached.remove(i).unwrap(); let png=entry.1.clone(); cached.push_back(entry); return Ok(png);}
    let scale=4_f32.min(4096./w).min(4096./h).min((4_000_000./(w*h)).sqrt()); let mut image=Pixmap::new((w*scale).ceil().max(1.) as u32,(h*scale).ceil().max(1.) as u32).ok_or("Cannot allocate WordArt / 无法分配艺术字图像")?;
    if let Some(path)=path(art,text,w,h)? {
        let tr=Transform::from_scale(scale,scale); let bounds=path.compute_tight_bounds().unwrap_or(path.bounds());
        if art.shadow {let paint=Paint {shader:Shader::SolidColor(color(colors.shadow)),..Default::default()}; let shadow=path.clone().transform(Transform::from_translate(2.,2.)).unwrap(); image.fill_path(&shadow,&paint,FillRule::Winding,tr,None);}
        if let Some(mut glow)=colors.glow {glow.a*=0.04; let paint=Paint {shader:Shader::SolidColor(color(glow)),..Default::default()}; for width in (1..=8).rev() {image.stroke_path(&path,&paint,&Stroke {width:width as f32,..Default::default()},tr,None);}}
        if let Some(outline)=colors.outline {let paint=Paint {shader:Shader::SolidColor(color(outline)),..Default::default()}; image.stroke_path(&path,&paint,&Stroke {width:art.outline_width.clamp(0.,10.),..Default::default()},tr,None);}
        let mut paint=Paint {shader:Shader::SolidColor(color(colors.fill)),..Default::default()};
        if let Some(end)=colors.gradient {paint.shader=tiny_skia::LinearGradient::new(Point::from_xy(0.,bounds.top()),Point::from_xy(0.,bounds.bottom()),vec![tiny_skia::GradientStop::new(0.,color(colors.fill)),tiny_skia::GradientStop::new(1.,color(end))],tiny_skia::SpreadMode::Pad,Transform::identity()).unwrap_or(paint.shader);}
        image.fill_path(&path,&paint,FillRule::Winding,tr,None);
        if art.reflection {let source=image.data().to_vec(); let (iw,ih)=(image.width() as usize,image.height() as usize); let bottom=(bounds.bottom()*scale).ceil() as usize; let start=(bottom+(2.*scale).ceil() as usize).min(ih); let dest=image.data_mut();
            for y in start..ih {let Some(sy)=bottom.checked_sub(y-start+1) else {break}; let fade=0.35*(1.-(y-start) as f32/(ih-start).max(1) as f32); for x in 0..iw {let a=(sy*iw+x)*4; let b=(y*iw+x)*4; let alpha=source[a+3] as f32/255.*fade; for c in 0..4 {dest[b+c]=(source[a+c] as f32*fade+dest[b+c] as f32*(1.-alpha)).round().min(255.) as u8;}}}
        }
    }
    let png=Arc::new(image.encode_png().map_err(|e|e.to_string())?); if let Ok(mut cached)=cache.lock() {cached.push_back((key,png.clone())); while cached.len()>12 {cached.pop_front();}} Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
