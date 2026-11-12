//! Alpha-mask shadows; text masks are supplied by the embedding application.
use crate::{Gradient,Shape,ShadowSpec,paint,xml};
use std::{collections::VecDeque,sync::{Arc,Mutex,OnceLock}};

#[derive(Clone,PartialEq)]
pub struct AlphaLayer {pub alpha:Arc<Vec<u8>>,pub width:u32,pub height:u32,pub x:f32,pub y:f32,pub w:f32,pub h:f32}

pub fn has_effect_dag(s:&Shape) -> bool {xml::parse(&s.raw).and_then(|e|e.el("spPr").cloned()).is_some_and(|p|p.el("effectDag").is_some())}
pub fn editable(s:&Shape) -> bool {
    if has_effect_dag(s)||s.shadow.is_some_and(|sh|!sh.renderable()) {return false;}
    if s.shadow_changed {return true;}
    let root=xml::parse(&s.raw);let effects=root.as_ref().and_then(|e|e.path(&["spPr","effectLst"]));
    effects.is_none_or(|e|e.el("prstShdw").is_none()&&e.kids.iter().filter(|e|matches!(e.local(),"innerShdw"|"outerShdw")).count()<=1)
}
pub fn present(s:&Shape) -> bool {
    s.shadow.is_some()||(!s.shadow_changed&&xml::parse(&s.raw).is_some_and(|e|e.path(&["spPr","effectLst"]).is_some_and(|e|e.kids.iter().any(|e|matches!(e.local(),"innerShdw"|"outerShdw"|"prstShdw")))))
}

#[derive(Clone,PartialEq)]
struct Key {body:Arc<Vec<u8>>,bounds:[f32;4],text:Option<AlphaLayer>,spec:ShadowSpec,w:f32,h:f32,emu_width:i64,rot:f32}
type Cache=VecDeque<(Key,paint::Layer)>;

fn sample(a:&AlphaLayer,x:f32,y:f32) -> f32 {
    let u=(x-a.x)/a.w*a.width as f32-0.5;let v=(y-a.y)/a.h*a.height as f32-0.5;
    let (ix,iy)=(u.floor() as i64,v.floor() as i64);let (fx,fy)=(u-u.floor(),v-v.floor());
    let at=|x:i64,y:i64|if x>=0&&y>=0&&x<i64::from(a.width)&&y<i64::from(a.height) {a.alpha[y as usize*a.width as usize+x as usize] as f32/255.} else {0.};
    (at(ix,iy)*(1.-fx)+at(ix+1,iy)*fx)*(1.-fy)+(at(ix,iy+1)*(1.-fx)+at(ix+1,iy+1)*fx)*fy
}

fn affine(sh:ShadowSpec,rot:f32,w:f32,h:f32,unit:f32) -> [f32;6] {
    let (sn,cs)=if sh.inner||sh.rotate_with_shape {rot.to_radians().sin_cos()} else {(0.,1.)};
    let (sx,sy,kx,ky)=if sh.inner {(1.,1.,0.,0.)} else {(sh.scale[0],sh.scale[1],sh.skew[0].to_radians().tan(),sh.skew[1].to_radians().tan())};
    let (a,b,c,d)=(sx,sx*ky,sy*kx,sy);
    let (ra,rb,rc,rd)=(cs*a-sn*b,sn*a+cs*b,cs*c-sn*d,sn*c+cs*d);
    let (a,b,c,d)=(ra*cs-rc*sn,rb*cs-rd*sn,ra*sn+rc*cs,rb*sn+rd*cs);
    let ix=if sh.inner {1} else {sh.align%3};let iy=if sh.inner {1} else {sh.align/3};
    let (lx,ly)=((ix as f32/2.-0.5)*w,(iy as f32/2.-0.5)*h);let (ax,ay)=(w/2.+cs*lx-sn*ly,h/2.+sn*lx+cs*ly);
    let (ds,dc)=sh.dir.rem_euclid(360.).to_radians().sin_cos();let distance=sh.dist as f32*unit;
    [a,b,c,d,ax-a*ax-c*ay+distance*(dc*cs-ds*sn),ay-b*ax-d*ay+distance*(dc*sn+ds*cs)]
}

fn blur(mask:&mut [f32],w:usize,h:usize,sigma:f32) {
    if sigma<0.25 {return;}
    let mut low=(4.*sigma*sigma+1.).sqrt().floor() as usize;if low.is_multiple_of(2) {low=low.saturating_sub(1);}let low=low.max(1);
    let m=((12.*sigma*sigma-3.*(low*low) as f32-12.*low as f32-9.)/(-4.*low as f32-4.)).round().clamp(0.,3.) as usize;
    let mut tmp=vec![0.;mask.len()];
    for i in 0..3 {
        let radius=if i<m {low/2} else {(low+2)/2};let denom=(2*radius+1) as f32;
        for y in 0..h {let row=y*w;let mut sum=mask[row..row+(radius+1).min(w)].iter().sum::<f32>();for x in 0..w {
            tmp[row+x]=sum/denom;if x>=radius {sum-=mask[row+x-radius];}
            if x+radius+1<w {sum+=mask[row+x+radius+1];}
        }}
        for x in 0..w {let mut sum=(0..(radius+1).min(h)).map(|y|tmp[y*w+x]).sum::<f32>();for y in 0..h {
            mask[y*w+x]=sum/denom;if y>=radius {sum-=tmp[(y-radius)*w+x];}
            if y+radius+1<h {sum+=tmp[(y+radius+1)*w+x];}
        }}
    }
}

pub fn body(s:&Shape,w:f32,h:f32) -> Option<paint::Layer> {
    let mut shape=s.clone();if shape.fill_grad.as_ref().is_none_or(|g|!g.renderable()) {
        shape.fill_grad=Some(Gradient {stops:vec![(s.fill.unwrap_or(0),0.),(s.fill.unwrap_or(0),1.)],alpha:vec![if s.fill.is_some() {1.} else {0.};2],..Default::default()});
    }
    paint::gradient(&shape,w,h)
}

pub fn layer(s:&Shape,w:f32,h:f32,text:Option<&AlphaLayer>) -> Option<paint::Layer> {
    let sh=s.shadow?;if !sh.renderable()||sh.alpha==0.||s.w<=0||![w,h,s.rot].iter().all(|v|v.is_finite())||w<=0.||h<=0. {return None;}
    if text.is_some_and(|t|t.width==0||t.height==0||t.width as usize*t.height as usize!=t.alpha.len()||![t.x,t.y,t.w,t.h].iter().all(|x|x.is_finite())||t.w<=0.||t.h<=0.) {return None;}
    let body=body(s,w,h)?;
    let key=Key {body:body.png.clone(),bounds:[body.x,body.y,body.w,body.h],text:text.cloned(),spec:sh,w,h,emu_width:s.w,rot:s.rot};
    static CACHE:OnceLock<Mutex<Cache>>=OnceLock::new();let cache=CACHE.get_or_init(Default::default);
    if let Ok(mut c)=cache.lock()&&let Some(i)=c.iter().position(|(k,_)|k==&key) {let e=c.remove(i)?;let layer=e.1.clone();c.push_back(e);return Some(layer);}
    let bm=tiny_skia::Pixmap::decode_png(&body.png).ok()?;let body_alpha=AlphaLayer {alpha:Arc::new(bm.pixels().iter().map(|p|p.alpha()).collect()),width:bm.width(),height:bm.height(),x:body.x,y:body.y,w:body.w,h:body.h};
    let source=|x,y| {let a=sample(&body_alpha,x,y);a+text.map(|t|sample(t,x,y)).unwrap_or(0.)*(1.-a)};
    let unit=w/s.w as f32;let m=affine(sh,s.rot,w,h,unit);let [a,b,c,d,tx,ty]=m;let det=a*d-b*c;if det.abs()<1e-6 {return None;}
    let mut bounds=[body.x,body.y,body.x+body.w,body.y+body.h];if let Some(t)=text {bounds[0]=bounds[0].min(t.x);bounds[1]=bounds[1].min(t.y);bounds[2]=bounds[2].max(t.x+t.w);bounds[3]=bounds[3].max(t.y+t.h);}
    let original=bounds;for (x,y) in [(bounds[0],bounds[1]),(bounds[2],bounds[1]),(bounds[2],bounds[3]),(bounds[0],bounds[3])] {let (x,y)=(a*x+c*y+tx,b*x+d*y+ty);bounds[0]=bounds[0].min(x);bounds[1]=bounds[1].min(y);bounds[2]=bounds[2].max(x);bounds[3]=bounds[3].max(y);}
    if sh.inner {bounds=original;}
    let sigma=sh.blur as f32*unit/2.;let pad=3.*sigma+2.;let (x,y,bw,bh)=(bounds[0]-pad,bounds[1]-pad,bounds[2]-bounds[0]+2.*pad,bounds[3]-bounds[1]+2.*pad);
    if ![x,y,bw,bh].iter().all(|v|v.is_finite())||bw.max(bh)>65536. {return None;}
    let res=4_f32.min(4096./bw.max(bh)).min((4_000_000./(bw*bh)).sqrt());let (iw,ih)=((bw*res).ceil().max(1.) as u32,(bh*res).ceil().max(1.) as u32);
    let mut mask=vec![0.;iw as usize*ih as usize];let mut inside=sh.inner.then(||vec![0.;mask.len()]);
    for (i,v) in mask.iter_mut().enumerate() {
        let (px,py)=(x+((i%iw as usize) as f32+0.5)/res,y+((i/iw as usize) as f32+0.5)/res);
        *v=source((d*(px-tx)-c*(py-ty))/det,(-b*(px-tx)+a*(py-ty))/det);if let Some(mask)=&mut inside {mask[i]=source(px,py);}
    }
    blur(&mut mask,iw as usize,ih as usize,sigma*res);
    let mut image=tiny_skia::Pixmap::new(iw,ih)?;let color=[(sh.color>>16) as u8,(sh.color>>8) as u8,sh.color as u8];
    for (i,p) in image.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let a=(inside.as_ref().map(|v|v[i]*(1.-mask[i])).unwrap_or(mask[i])*sh.alpha).clamp(0.,1.);
        for c in 0..3 {p[c]=(color[c] as f32*a).round() as u8;}p[3]=(255.*a).round() as u8;
    }
    let layer=paint::Layer {png:Arc::new(image.encode_png().ok()?),x,y,w:bw,h:bh};
    if let Ok(mut c)=cache.lock() {c.push_back((key,layer.clone()));while c.len()>32||c.iter().map(|(k,l)|l.png.len()+k.body.len()+k.text.as_ref().map(|t|t.alpha.len()).unwrap_or(0)).sum::<usize>()>64_000_000 {c.pop_front();}}
    Some(layer)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shadow_masks_offset_inner_blur_and_text() {
        let mut s=Shape::new(1,"Shadow","rect",(0,0,1_270_000,635_000));s.fill=Some(0xFFFFFF);
        s.shadow=Some(ShadowSpec {dist:127000,alpha:0.5,color:0x0000FF,..Default::default()});
        let at=|l:&paint::Layer,x:f32,y:f32| {let p=tiny_skia::Pixmap::decode_png(&l.png).unwrap();let ix=((x-l.x)/l.w*p.width() as f32).floor() as u32;let iy=((y-l.y)/l.h*p.height() as f32).floor() as u32;p.pixel(ix,iy).unwrap().alpha()};
        let outer=layer(&s,100.,50.,None).unwrap();assert!(at(&outer,105.,25.)>120);assert_eq!(at(&outer,5.,25.),0);
        s.shadow.as_mut().unwrap().inner=true;let inner=layer(&s,100.,50.,None).unwrap();assert!(at(&inner,5.,25.)>120);assert_eq!(at(&inner,50.,25.),0);assert_eq!(at(&inner,101.5,25.),0);
        s.shadow.as_mut().unwrap().inner=false;s.shadow.as_mut().unwrap().blur=127000;let softened=layer(&s,100.,50.,None).unwrap();assert!(at(&softened,111.,25.)>0);assert!(at(&softened,111.,25.)<120);
        s.fill=None;s.shadow.as_mut().unwrap().blur=0;let text=AlphaLayer {alpha:Arc::new(vec![255;100]),width:10,height:10,x:20.,y:20.,w:10.,h:10.};let glyph=layer(&s,100.,50.,Some(&text)).unwrap();assert!(at(&glyph,35.,25.)>120);assert_eq!(at(&glyph,80.,25.),0);
    }
    #[test]
    fn shadow_affine_follows_rotation_and_alignment() {
        let sh=ShadowSpec {dist:10,scale:[2.,1.],align:4,..Default::default()};let m=affine(sh,90.,100.,50.,1.);
        let at=|x,y|(m[0]*x+m[2]*y+m[4],m[1]*x+m[3]*y+m[5]);let p=at(50.,25.);assert!((p.0-50.).abs()<0.001&&(p.1-35.).abs()<0.001);
        let p=at(50.,35.);assert!((p.1-55.).abs()<0.001);
    }
    #[test]
    fn shadow_round_trip_keeps_other_effects_in_schema_order() {
        let mut p=crate::Presentation::new();let mut s=Shape::new(1,"Shadow","rect",(0,0,1_270_000,635_000));
        let spec=ShadowSpec {color:0x234567,alpha:0.35,blur:63500,dist:38100,dir:315.,scale:[1.2,0.8],skew:[12.,0.],align:4,rotate_with_shape:false,..Default::default()};
        s.shadow=Some(spec);p.slides[0].shapes=vec![s];p.slides[0].dirty=true;
        let bytes=p.save().unwrap();let q=crate::Presentation::open(&bytes).unwrap();assert_eq!(q.slides[0].shapes[0].shadow,Some(spec));
        let mut pkg=pureoffice_opc::Package::read(&bytes).unwrap();let xml=pkg.text("ppt/slides/slide1.xml").unwrap().replace("<a:effectLst>","<a:effectLst><a:glow rad=\"1000\"><a:srgbClr val=\"ABCDEF\"/></a:glow>").replace("</a:effectLst>","<a:reflection blurRad=\"1000\"/></a:effectLst>");pkg.put("ppt/slides/slide1.xml",xml.into_bytes(),None);
        let mut q=crate::Presentation::open(&pkg.write()).unwrap();
        let mark=|p:&mut crate::Presentation| {p.slides[0].dirty=true;let s=&mut p.slides[0].shapes[0];s.dirty=true;s.restyled=true;s.shadow_changed=true;};
        q.slides[0].shapes[0].shadow=Some(ShadowSpec {inner:true,color:0x123456,alpha:0.7,blur:30000,dist:20000,dir:45.,..Default::default()});mark(&mut q);
        let pkg=pureoffice_opc::Package::read(&q.save().unwrap()).unwrap();let xml=pkg.text("ppt/slides/slide1.xml").unwrap();assert!(xml.find("a:glow").unwrap()<xml.find("a:innerShdw").unwrap());assert!(xml.find("a:innerShdw").unwrap()<xml.find("a:reflection").unwrap());assert!(!xml.contains("outerShdw"));
        let saved=crate::Presentation::open(&pkg.write()).unwrap();assert_eq!(saved.slides[0].shapes[0].shadow,q.slides[0].shapes[0].shadow);
        q.slides[0].shapes[0].shadow=None;mark(&mut q);let pkg=pureoffice_opc::Package::read(&q.save().unwrap()).unwrap();let xml=pkg.text("ppt/slides/slide1.xml").unwrap();assert!(xml.contains("a:glow")&&xml.contains("a:reflection")&&!xml.contains("Shdw"));
    }
}
