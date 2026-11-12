//! Editable normalized DrawingML paths. Tessellation is shared by screen and PDF.
use crate::{geom::Outline,xml::El};

pub type Point=(f32,f32);
#[derive(Clone,Debug,PartialEq)]
pub enum Segment { Move(Point),Line(Point),Quad(Point,Point),Cubic(Point,Point,Point),Close }
impl Segment {
    fn points(&self)->Vec<Point> {match *self {Self::Move(p)|Self::Line(p)=>vec![p],Self::Quad(a,b)=>vec![a,b],Self::Cubic(a,b,c)=>vec![a,b,c],Self::Close=>vec![]}}
    fn end(&self)->Option<Point> {self.points().last().copied()}
}
#[derive(Clone,Debug,PartialEq)]
pub struct Path {pub segments:Vec<Segment>,pub fill:bool,pub stroke:bool}
#[derive(Clone,Debug,PartialEq)]
pub struct Geometry {pub paths:Vec<Path>}
#[derive(Clone,Copy,Debug,PartialEq)]
pub struct Handle {pub path:usize,pub segment:usize,pub point:usize,pub position:Point,pub control:bool}
pub struct PaintedOutline {pub outline:Outline,pub fill:bool,pub stroke:bool}
fn mid(a:Point,b:Point)->Point {((a.0+b.0)/2.,(a.1+b.1)/2.)}
fn valid(p:Point)->bool {p.0.is_finite()&&p.1.is_finite()&&p.0.abs()<=100.&&p.1.abs()<=100.}
fn distance(p:Point,a:Point,b:Point)->f32 {
    let (x,y)=(b.0-a.0,b.1-a.1);let d=x*x+y*y;
    let t=if d>1e-12 {((p.0-a.0)*x+(p.1-a.1)*y)/d} else {0.};let t=t.clamp(0.,1.);
    (p.0-a.0-t*x).hypot(p.1-a.1-t*y)
}
fn split(a:Point,b:Point,c:Point,d:Point)->([Point;4],[Point;4]) {
    let (ab,bc,cd)=(mid(a,b),mid(b,c),mid(c,d));let (abc,bcd)=(mid(ab,bc),mid(bc,cd));let m=mid(abc,bcd);
    ([a,ab,abc,m],[m,bcd,cd,d])
}
fn flatten(p:[Point;4],depth:u8,out:&mut Vec<Point>) {
    if depth==8 || distance(p[1],p[0],p[3]).max(distance(p[2],p[0],p[3]))<=0.25 {out.push(p[3]);return;}
    let (a,b)=split(p[0],p[1],p[2],p[3]);flatten(a,depth+1,out);flatten(b,depth+1,out);
}
impl Geometry {
    pub fn sample()->Self {Self {paths:vec![Path {segments:vec![Segment::Move((0.1,0.8)),Segment::Cubic((0.2,0.1),(0.8,0.1),(0.9,0.8))],fill:false,stroke:true}]}}
    pub(crate) fn read(e:&El,w:i64,h:i64)->Option<Self> {
        let mut paths=vec![];let mut count=0;
        for path in e.el("pathLst")?.els("path") {
            if paths.len()>=32 {return None;}
            let (w,h)=(path.int("w").unwrap_or(w) as f32,path.int("h").unwrap_or(h) as f32);
            if w<=0. || h<=0. {return None;}
            let mut segments=vec![];
            for el in &path.kids {
                count+=1;if count>512 {return None;}
                let pts:Option<Vec<_>>=el.els("pt").map(|p| {
                    let p=(p.attr("x")?.parse::<f32>().ok()?/w,p.attr("y")?.parse::<f32>().ok()?/h);valid(p).then_some(p)
                }).collect();let pts=pts?;
                let seg=match (el.local(),pts.as_slice()) {
                    ("moveTo",[p])=>Segment::Move(*p),("lnTo",[p])=>Segment::Line(*p),
                    ("quadBezTo",[a,b])=>Segment::Quad(*a,*b),("cubicBezTo",[a,b,c])=>Segment::Cubic(*a,*b,*c),
                    ("close",[])=>Segment::Close,_=>return None,
                };
                if segments.is_empty()&&!matches!(seg,Segment::Move(_)) {return None;}
                segments.push(seg);
            }
            if !matches!(path.attr("fill"),None|Some("norm"|"none")) {return None;}
            // Compound fills need winding-aware rendering; keep their source opaque.
            if path.attr("fill")!=Some("none")&&segments.iter().filter(|s|matches!(s,Segment::Move(_))).count()>1 {return None;}
            if segments.len()<2 {return None;}
            paths.push(Path {segments,fill:path.attr("fill")!=Some("none"),stroke:!matches!(path.attr("stroke"),Some("0"|"false"))});
        }
        (!paths.is_empty()).then_some(Self {paths})
    }
    pub fn xml(&self)->String {
        let pt=|p:Point|format!("<a:pt x=\"{}\" y=\"{}\"/>",(p.0*1_000_000.).round() as i64,(p.1*1_000_000.).round() as i64);
        let mut out=String::from("<a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l=\"l\" t=\"t\" r=\"r\" b=\"b\"/><a:pathLst>");
        for p in &self.paths {
            out.push_str(&format!("<a:path w=\"1000000\" h=\"1000000\" fill=\"{}\" stroke=\"{}\">",if p.fill {"norm"} else {"none"},u8::from(p.stroke)));
            for s in &p.segments {out.push_str(&match *s {
                Segment::Move(p)=>format!("<a:moveTo>{}</a:moveTo>",pt(p)),Segment::Line(p)=>format!("<a:lnTo>{}</a:lnTo>",pt(p)),
                Segment::Quad(a,b)=>format!("<a:quadBezTo>{}{}</a:quadBezTo>",pt(a),pt(b)),
                Segment::Cubic(a,b,c)=>format!("<a:cubicBezTo>{}{}{}</a:cubicBezTo>",pt(a),pt(b),pt(c)),Segment::Close=>"<a:close/>".into(),
            });}out.push_str("</a:path>");
        }out.push_str("</a:pathLst></a:custGeom>");out
    }
    pub fn handles(&self)->Vec<Handle> {
        self.paths.iter().enumerate().flat_map(|(path,p)|p.segments.iter().enumerate().flat_map(move|(segment,s)| {
            let pts=s.points();let n=pts.len();pts.into_iter().enumerate().map(move|(point,position)|Handle {path,segment,point,position,control:point+1<n})
        })).collect()
    }
    pub fn editable(&self)->bool {self.handles().len()<=256}
    pub fn move_handle(&mut self,h:Handle,p:Point)->bool {
        if !valid(p) {return false;}
        let Some(s)=self.paths.get_mut(h.path).and_then(|p|p.segments.get_mut(h.segment)) else {return false;};
        let target=match (s,h.point) {
            (Segment::Move(a)|Segment::Line(a)|Segment::Quad(a,_)|Segment::Cubic(a,_,_),0)=>a,
            (Segment::Quad(_,b)|Segment::Cubic(_,b,_),1)=>b,(Segment::Cubic(_,_,c),2)=>c,_=>return false,
        };
        if (target.0-p.0).hypot(target.1-p.1)<1e-6 {return false;}*target=p;true
    }
    pub fn split_segment(&mut self,path:usize,segment:usize)->bool {
        if self.handles().len()>250 {return false;}
        let Some(p)=self.paths.get_mut(path) else {return false;};
        let Some(a)=segment.checked_sub(1).and_then(|i|p.segments.get(i)).and_then(Segment::end) else {return false;};
        let Some(seg)=p.segments.get(segment).cloned() else {return false;};
        let (left,right)=match seg {
            Segment::Line(b)=>(Segment::Line(mid(a,b)),Segment::Line(b)),
            Segment::Quad(b,c)=>{let (ab,bc)=(mid(a,b),mid(b,c));let m=mid(ab,bc);(Segment::Quad(ab,m),Segment::Quad(bc,c))},
            Segment::Cubic(b,c,d)=>{let (l,r)=split(a,b,c,d);(Segment::Cubic(l[1],l[2],l[3]),Segment::Cubic(r[1],r[2],r[3]))},
            _=>return false,
        };
        p.segments.splice(segment..=segment,[left,right]);true
    }
    pub fn remove_anchor(&mut self,h:Handle)->bool {
        if h.control {return false;}
        let Some(p)=self.paths.get_mut(h.path) else {return false;};
        if p.segments.iter().any(|s|matches!(s,Segment::Move(_)))&&p.segments.iter().filter(|s|s.end().is_some()).count()<=2 {return false;}
        // Multiple subpaths remain drawable, but their topology is not edited together.
        if p.segments.iter().filter(|s|matches!(s,Segment::Move(_))).count()!=1 {return false;}
        if h.segment>=p.segments.len()||p.segments[h.segment].end().is_none() {return false;}
        if h.segment==0&&p.segments.get(1).and_then(Segment::end).is_none() {return false;}
        p.segments.remove(h.segment);
        if h.segment==0 {let Some(end)=p.segments.first().and_then(Segment::end) else {return false;};p.segments[0]=Segment::Move(end);}
        true
    }
    pub fn toggle_closed(&mut self,path:usize)->bool {
        let Some(p)=self.paths.get_mut(path) else {return false;};
        if p.segments.iter().filter(|s|matches!(s,Segment::Move(_))).count()!=1 {return false;}
        if matches!(p.segments.last(),Some(Segment::Close)) {p.segments.pop();p.fill=false;} else {p.segments.push(Segment::Close);p.fill=true;}
        true
    }
    pub fn outlines(&self,w:f32,h:f32)->Vec<PaintedOutline> {
        if !w.is_finite()||!h.is_finite()||w<=0.||h<=0. {return vec![];}
        let scale=|p:Point|(p.0*w,p.1*h);let mut out=vec![];
        for p in &self.paths {
            let (mut pts,mut at,mut first)=(vec![],(0.,0.),(0.,0.));
            let emit=|pts:&mut Vec<Point>,closed,out:&mut Vec<PaintedOutline>| {
                if pts.len()>1 {out.push(PaintedOutline {outline:Outline {pts:std::mem::take(pts),closed},fill:p.fill,stroke:p.stroke});} else {pts.clear();}
            };
            for seg in &p.segments {
                if !matches!(seg,Segment::Move(_))&&pts.is_empty() {pts.push(at);}
                match *seg {
                    Segment::Move(a)=>{emit(&mut pts,false,&mut out);at=scale(a);first=at;pts.push(at);},
                    Segment::Line(b)=>{at=scale(b);pts.push(at);},
                    Segment::Quad(b,c)=>{let (b,c)=(scale(b),scale(c));let a1=(at.0+(b.0-at.0)*2./3.,at.1+(b.1-at.1)*2./3.);let a2=(c.0+(b.0-c.0)*2./3.,c.1+(b.1-c.1)*2./3.);flatten([at,a1,a2,c],0,&mut pts);at=c;},
                    Segment::Cubic(b,c,d)=>{let d=scale(d);flatten([at,scale(b),scale(c),d],0,&mut pts);at=d;},
                    Segment::Close=>{emit(&mut pts,true,&mut out);at=first;},
                }
            }emit(&mut pts,false,&mut out);
        }out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn freeform_controls_tessellate_and_split_without_changing_curve() {
        let mut g=Geometry::sample();let first=g.outlines(400.,200.);let pts=&first[0].outline.pts;
        assert!(pts.len()>10);assert!(pts.iter().any(|p|p.1<60.));assert!(!first[0].outline.closed);assert!(!first[0].fill);
        assert!(g.split_segment(0,1));let second=g.outlines(400.,200.);assert_eq!(first[0].outline.pts.len(),second[0].outline.pts.len());
        assert!(first[0].outline.pts.iter().zip(&second[0].outline.pts).all(|(a,b)|(a.0-b.0).hypot(a.1-b.1)<0.001));
        let control=g.handles().into_iter().find(|h|h.control).unwrap();assert!(g.move_handle(control,(0.2,0.9)));
        assert_ne!(g.outlines(400.,200.)[0].outline.pts,second[0].outline.pts);
        assert!(!g.move_handle(control,(f32::NAN,0.)));assert!(!g.remove_anchor(control));
        let anchor=g.handles().into_iter().find(|h|h.segment==1&&!h.control).unwrap();assert!(g.remove_anchor(anchor));
        assert!(!g.remove_anchor(g.handles()[0]));assert!(g.toggle_closed(0));assert!(g.outlines(400.,200.)[0].outline.closed);
    }
    #[test]
    fn freeform_xml_preserves_quadratic_cubic_and_multiple_paths() {
        let mut g=Geometry::sample();g.paths.push(Path {segments:vec![Segment::Move((0.,0.)),Segment::Quad((0.5,1.),(1.,0.)),Segment::Line((0.,0.)),Segment::Close],fill:true,stroke:false});
        let xml=g.xml();let loaded=Geometry::read(&crate::xml::parse(&xml).unwrap(),100,100).unwrap();assert_eq!(loaded,g);
        let paths=g.outlines(400.,200.);assert_eq!(paths.len(),2);assert!(paths[1].outline.closed);assert!(!paths[1].stroke);assert!(paths[1].outline.pts.iter().any(|p|(p.1-100.).abs()<0.01));
        let invalid=xml.replace("<a:pt x=\"200000\"", "<a:pt x=\"unresolvedGuide\"");assert!(Geometry::read(&crate::xml::parse(&invalid).unwrap(),100,100).is_none());
        let mut compound=g.clone();compound.paths[1].segments.extend([Segment::Move((0.2,0.2)),Segment::Line((0.8,0.8)),Segment::Close]);
        assert!(Geometry::read(&crate::xml::parse(&compound.xml()).unwrap(),100,100).is_none());
    }
}
