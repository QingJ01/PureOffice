//! Bounded shape-gradient layers shared by the canvas and PDF exporter.
use crate::{Gradient,Shape,EMU_PER_PT,geom};
use std::{collections::VecDeque,sync::{Arc,Mutex,OnceLock}};
use tiny_skia::{Color,FillRule,Mask,Paint,PathBuilder,Pixmap,Stroke,Transform};

type Outline=(Vec<(f32,f32)>,bool,bool,bool);
#[derive(Clone,PartialEq)]
struct Key {w:f32,h:f32,rot:f32,flip_h:bool,flip_v:bool,gradient:Gradient,paths:Vec<Outline>,line:Option<(u32,f32)>,arrow:bool}
#[derive(Clone)]
pub struct Layer {pub png:Arc<Vec<u8>>,pub x:f32,pub y:f32,pub w:f32,pub h:f32}
type Cache=VecDeque<(Key,Layer)>;

struct Sampler {g:Gradient,stops:Vec<(f32,[f32;4])>,w:f32,h:f32}
impl Sampler {
    fn new(g:&Gradient,w:f32,h:f32) -> Self {
        let mut stops=g.stops.iter().enumerate().map(|(i,(c,p))| {
            let a=g.alpha.get(i).copied().unwrap_or(1.);(*p,[((c>>16)&255) as f32*a,((c>>8)&255) as f32*a,(c&255) as f32*a,255.*a])
        }).collect::<Vec<_>>();stops.sort_by(|a,b|a.0.total_cmp(&b.0));Self {g:g.clone(),stops,w,h}
    }
    fn color(&self,t:f32) -> [f32;4] {
        let i=self.stops.partition_point(|(p,_)|*p<=t);
        if i==0 {return self.stops[0].1;}
        if i==self.stops.len() {return self.stops[i-1].1;}
        let (a,ca)=self.stops[i-1];let (b,cb)=self.stops[i];let v=((t-a)/(b-a).max(f32::EPSILON)).clamp(0.,1.);
        std::array::from_fn(|j|ca[j]+(cb[j]-ca[j])*v)
    }
    fn at(&self,x:f32,y:f32) -> [f32;4] {
        let t=if self.g.radial {
            let [l,t,r,b]=self.g.focus;let (cx,cy)=((l+1.-r)/2.,(t+1.-b)/2.);
            let (dx,dy)=(((x/self.w-cx).abs()-(1.-r-l).max(0.)/2.).max(0.),((y/self.h-cy).abs()-(1.-b-t).max(0.)/2.).max(0.));
            let dx=dx/if x/self.w<cx {l.max(1e-6)} else {r.max(1e-6)};let dy=dy/if y/self.h<cy {t.max(1e-6)} else {b.max(1e-6)};
            if self.g.path_kind=="rect" {dx.max(dy)} else {dx.hypot(dy)}
        } else {
            let (sy,cx)=self.g.angle.to_radians().sin_cos();
            // Scaling the colour bands uses the inverse-transpose normal.
            let (dx,dy)=if self.g.scaled {(cx/self.w,sy/self.h)} else {(cx,sy)};
            0.5+((x-self.w/2.)*dx+(y-self.h/2.)*dy)/(self.w*dx.abs()+self.h*dy.abs()).max(1e-6)
        };self.color(t.clamp(0.,1.))
    }
}

pub fn gradient(s:&Shape,w:f32,h:f32) -> Option<Layer> {
    let g=s.fill_grad.as_ref()?;
    if !g.renderable()||![w,h,s.rot].iter().all(|v|v.is_finite())||w<=0.||h<=0.||w.max(h)>16384.||s.w<=0 {return None;}
    let paths=if let Some(f)=&s.freeform {f.outlines(w,h).into_iter().map(|p|(p.outline.pts,p.outline.closed,p.fill,p.stroke)).collect()}
    else {let o=s.path.as_ref().map(|p|geom::Outline {pts:p.iter().map(|&(x,y)|(x*w,y*h)).collect(),closed:true}).or_else(||geom::outline(&s.geom,w,h)).unwrap_or(geom::Outline {pts:vec![(0.,0.),(w,0.),(w,h),(0.,h)],closed:true});vec![(o.pts,o.closed,true,true)]};
    let line=s.line.map(|(c,z)|(c,(z*EMU_PER_PT as f32*w/s.w as f32).clamp(0.,2048.)));
    let key=Key {w,h,rot:s.rot,flip_h:s.flip_h,flip_v:s.flip_v,gradient:g.clone(),paths,line,arrow:s.arrow};
    static CACHE:OnceLock<Mutex<Cache>>=OnceLock::new();let cache=CACHE.get_or_init(Default::default);
    if let Ok(mut c)=cache.lock()&&let Some(i)=c.iter().position(|(k,_)|k==&key) {let entry=c.remove(i)?;let layer=entry.1.clone();c.push_back(entry);return Some(layer);}
    let transformed=key.paths.iter().map(|(pts,closed,fill,stroke)| {
        let o=geom::transform(&geom::Outline {pts:pts.clone(),closed:*closed},w,h,s.rot,s.flip_h,s.flip_v);(o.pts,*closed,*fill,*stroke)
    }).collect::<Vec<_>>();
    let mut bounds=[f32::INFINITY,f32::INFINITY,f32::NEG_INFINITY,f32::NEG_INFINITY];let mut count=0;
    for (pts,_,_,_) in &transformed {for &(x,y) in pts {if !x.is_finite()||!y.is_finite() {return None;}bounds[0]=bounds[0].min(x);bounds[1]=bounds[1].min(y);bounds[2]=bounds[2].max(x);bounds[3]=bounds[3].max(y);count+=1;}}
    if !(2..=65536).contains(&count) {return None;}
    let pad=2.+line.map(|(_,w)|if s.arrow {(w*3.).max(5.)} else {w/2.}).unwrap_or(0.);
    let (x,y,bw,bh)=(bounds[0]-pad,bounds[1]-pad,bounds[2]-bounds[0]+2.*pad,bounds[3]-bounds[1]+2.*pad);
    if bw.max(bh)>65536. {return None;}
    let res=4_f32.min(4096./bw.max(bh)).min((4_000_000./(bw*bh)).sqrt());
    let (iw,ih)=((bw*res).ceil().max(1.) as u32,(bh*res).ceil().max(1.) as u32);let mut image=Pixmap::new(iw,ih)?;
    let transform=Transform::from_row(res,0.,0.,res,-x*res,-y*res);let sampler=Sampler::new(g,w,h);let (sn,cs)=s.rot.to_radians().sin_cos();
    let arrow_at=transformed.iter().rposition(|(p,closed,_,stroke)|*stroke&&!*closed&&p.len()>1);
    for (i,(pts,closed,fill,stroke)) in transformed.iter().enumerate() {
        let mut builder=PathBuilder::new();for (j,&(px,py)) in pts.iter().enumerate() {if j==0 {builder.move_to(px,py);} else {builder.line_to(px,py);}}
        if *closed {builder.close();}let Some(path)=builder.finish() else {continue};
        if *fill {
            let mut mask=Mask::new(iw,ih)?;mask.fill_path(&path,FillRule::Winding,true,transform);
            for (i,(pixel,&a)) in image.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(mask.data()).enumerate() {
                if a==0 {continue;}
                let (mut px,mut py)=(x+((i%iw as usize) as f32+0.5)/res,y+((i/iw as usize) as f32+0.5)/res);
                if g.rotate_with_shape {
                    let (dx,dy)=(px-w/2.,py-h/2.);px=w/2.+dx*cs+dy*sn;py=h/2.-dx*sn+dy*cs;
                    if s.flip_h {px=w-px;}
                    if s.flip_v {py=h-py;}
                }
                let c=sampler.at(px,py).map(|c|c*a as f32/255.);let inv=1.-c[3]/255.;
                for j in 0..4 {pixel[j]=(c[j]+pixel[j] as f32*inv).round().clamp(0.,255.) as u8;}
            }
        }
        if *stroke&&let Some((color,width))=line {
            let paint=Paint {shader:tiny_skia::Shader::SolidColor(Color::from_rgba8((color>>16) as u8,(color>>8) as u8,color as u8,255)),..Default::default()};
            image.stroke_path(&path,&paint,&Stroke {width,..Default::default()},transform,None);
            if s.arrow&&Some(i)==arrow_at {
                let (a,b)=(pts[pts.len()-2],pts[pts.len()-1]);let len=(b.0-a.0).hypot(b.1-a.1).max(1e-6);let (ux,uy)=((b.0-a.0)/len,(b.1-a.1)/len);let z=(width*3.).max(5.);let base=(b.0-ux*z,b.1-uy*z);
                let mut p=PathBuilder::new();p.move_to(b.0,b.1);p.line_to(base.0-uy*z/2.,base.1+ux*z/2.);p.line_to(base.0+uy*z/2.,base.1-ux*z/2.);p.close();if let Some(p)=p.finish() {image.fill_path(&p,&paint,FillRule::Winding,transform,None);}
            }
        }
    }
    let layer=Layer {png:Arc::new(image.encode_png().ok()?),x,y,w:bw,h:bh};
    if let Ok(mut c)=cache.lock() {c.push_back((key,layer.clone()));while c.len()>64||c.iter().map(|(_,l)|l.png.len()).sum::<usize>()>64_000_000 {c.pop_front();}}
    Some(layer)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gradient_stops_alpha_radial_and_scaled_bands() {
        let mut g=Gradient {stops:vec![(0xFF0000,0.),(0x00FF00,0.5),(0x0000FF,1.)],..Default::default()};
        let s=Sampler::new(&g,200.,100.);assert_eq!(s.at(100.,50.),[0.,255.,0.,255.]);assert_eq!(s.at(0.,50.),[255.,0.,0.,255.]);
        g.alpha=vec![0.,0.5,1.];assert_eq!(Sampler::new(&g,200.,100.).color(0.5),[0.,127.5,0.,127.5]);
        g.alpha.clear();g.radial=true;let s=Sampler::new(&g,200.,100.);assert_eq!(s.at(100.,50.),[255.,0.,0.,255.]);assert_eq!(s.at(0.,50.),[0.,0.,255.,255.]);
        g.path_kind="rect".into();assert_eq!(Sampler::new(&g,200.,100.).at(150.,75.),[0.,255.,0.,255.]);
        g.radial=false;g.angle=45.;let s=Sampler::new(&g,200.,100.);assert_eq!(s.at(200.,0.),[0.,255.,0.,255.]);
        g.stops=vec![(0xFF0000,0.),(0xFF0000,0.5),(0x0000FF,0.5),(0x0000FF,1.)];assert_eq!(Sampler::new(&g,100.,100.).color(0.5),[0.,0.,255.,255.]);
    }
    #[test]
    fn gradient_layers_mask_shapes_transform_and_cache() {
        let mut s=Shape::new(1,"Gradient","ellipse",(0,0,2_540_000,1_270_000));s.fill_grad=Some(Gradient {stops:vec![(0xFF0000,0.),(0x00FF00,0.5),(0x0000FF,1.)],..Default::default()});
        for rot in [0.,90.,37.] {s.rot=rot;let a=gradient(&s,200.,100.).unwrap();let b=gradient(&s,200.,100.).unwrap();assert!(Arc::ptr_eq(&a.png,&b.png));let image=Pixmap::decode_png(&a.png).unwrap();assert_eq!(image.pixel(0,0).unwrap().alpha(),0);assert!(image.pixels().iter().any(|p|p.green()>240&&p.red()<20&&p.blue()<20));}
        s.fill_grad.as_mut().unwrap().stops[0].1=f32::NAN;assert!(gradient(&s,200.,100.).is_none());
    }

    #[test]
    fn gradient_properties_round_trip_and_opaque_parts_survive_restyle() {
        let mut p=crate::Presentation::new();let mut s=Shape::new(40,"Gradient","ellipse",(1_000_000,1_000_000,2_540_000,1_270_000));
        let g=Gradient {stops:vec![(0xFF0000,0.),(0x00FF00,0.35),(0x0000FF,1.)],alpha:vec![0.25,0.6,1.],radial:true,path_kind:"rect".into(),focus:[0.2,0.3,0.8,0.7],rotate_with_shape:false,..Default::default()};
        s.fill_grad=Some(g.clone());p.slides[0].shapes=vec![s];p.slides[0].dirty=true;
        let mut q=crate::Presentation::open(&p.save().unwrap()).unwrap();let saved=q.slides[0].shapes[0].fill_grad.as_ref().unwrap();
        assert_eq!(saved.stops,g.stops);assert_eq!(saved.alpha,g.alpha);assert_eq!(saved.focus,g.focus);assert_eq!(saved.path_kind,"rect");assert!(!saved.rotate_with_shape);
        q.slides[0].shapes[0].fill_grad.as_mut().unwrap().stops[1].0=0xFFFFFF;q.slides[0].shapes[0].restyled=true;q.slides[0].shapes[0].dirty=true;q.slides[0].dirty=true;
        let mut pkg=pureoffice_opc::Package::read(&q.save().unwrap()).unwrap();let slide=pkg.text("ppt/slides/slide1.xml").unwrap();
        let slide=slide.replace("<a:gradFill ","<a:gradFill flip=\"xy\" ").replace("</a:gradFill>","<a:tileRect l=\"10000\"/></a:gradFill><a:effectDag name=\"preserve-me\"><a:blur rad=\"1000\"/></a:effectDag>");
        pkg.put("ppt/slides/slide1.xml",slide.into_bytes(),None);let mut q=crate::Presentation::open(&pkg.write()).unwrap();assert!(!q.slides[0].shapes[0].fill_grad.as_ref().unwrap().renderable());
        q.slides[0].shapes[0].rot=45.;q.slides[0].shapes[0].restyled=true;q.slides[0].shapes[0].dirty=true;q.slides[0].dirty=true;
        let pkg=pureoffice_opc::Package::read(&q.save().unwrap()).unwrap();let xml=pkg.text("ppt/slides/slide1.xml").unwrap();assert!(xml.contains("flip=\"xy\"")&&xml.contains("tileRect l=\"10000\"")&&xml.contains("effectDag name=\"preserve-me\""));
        let q=crate::Presentation::open(&q.save().unwrap()).unwrap();assert_eq!(q.slides[0].shapes[0].fill_grad.as_ref().unwrap().stops[1].0,0xFFFFFF);
        p.slides[0].shapes[0].fill_grad=Some(Gradient {stops:g.stops,..Default::default()});
        p.slides[0].shapes[0].dirty=true;p.slides[0].shapes[0].restyled=true;p.slides[0].dirty=true;
        let q=crate::Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(q.slides[0].shapes[0].fill_grad.as_ref().unwrap().focus,[0.5;4]);
    }
}
