use pureoffice_sheet::calc::types::BorderStyle as B;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BorderSide { Top, Bottom, Left, Right }
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BorderRect { pub left:f32, pub top:f32, pub width:f32, pub height:f32 }
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Segment { pub from:(f32,f32), pub to:(f32,f32), pub width:f32, pub color:u32 }

pub(crate) fn merged_rect(bounds:(i32,i32,i32,i32),rows:&[(i32,f32,f32)],cols:&[(i32,f32,f32)],column_width:impl Fn(i32)->f32,row_height:impl Fn(i32)->f32) -> Option<BorderRect> {
    let (r0,c0,r1,c1)=bounds;
    let &(r,y,_)=rows.iter().find(|e|e.0>=r0 && e.0<=r1)?;
    let &(c,x,_)=cols.iter().find(|e|e.0>=c0 && e.0<=c1)?;
    Some(BorderRect {left:x-(c0..c).map(&column_width).sum::<f32>(),top:y-(r0..r).map(&row_height).sum::<f32>(),width:(c0..=c1).map(column_width).sum(),height:(r0..=r1).map(row_height).sum()})
}

pub(crate) fn color(value:&str) -> Option<u32> {
    let h=value.trim_start_matches('#'); let h=if h.len()==8 { h.get(2..)? } else { h };
    (h.len()==6).then(||u32::from_str_radix(h,16).ok()).flatten()
}
pub(crate) fn width(style:&B) -> f32 {
    match style { B::Medium|B::MediumDashed|B::MediumDashDot|B::MediumDashDotDot|B::SlantDashDot=>2.,B::Thick|B::Double=>3.,_=>1. }
}
fn border_stroke_start(edge:f32,stroke:f32,extent:f32) -> f32 {
    let half=stroke/2.;
    if edge>=0. && edge<=extent {
        if edge<half {0.} else if extent-edge<half {extent-stroke} else {edge-half}
    } else {edge-half}
}
pub(crate) fn cell_border_rect(side:BorderSide,x:f32,y:f32,width:f32,height:f32,stroke:f32,viewport:(f32,f32)) -> BorderRect {
    match side {
        BorderSide::Top=>BorderRect {left:x-1.,top:border_stroke_start(y,stroke,viewport.1),width:width+1.,height:stroke},
        BorderSide::Bottom=>BorderRect {left:x-1.,top:border_stroke_start(y+height-0.5,stroke,viewport.1),width:width+1.,height:stroke},
        BorderSide::Left=>BorderRect {left:border_stroke_start(x,stroke,viewport.0),top:y-1.,width:stroke,height:height+1.},
        BorderSide::Right=>BorderRect {left:border_stroke_start(x+width-0.5,stroke,viewport.0),top:y-1.,width:stroke,height:height+1.},
    }
}
pub(crate) fn segments(style:&B,color:u32,from:(f32,f32),to:(f32,f32),zoom:f32,clip:Option<BorderRect>) -> Vec<Segment> {
    let (dx,dy)=(to.0-from.0,to.1-from.1); let len=dx.hypot(dy);
    if !len.is_finite() || len<=0. || !zoom.is_finite() || zoom<=0. || !from.0.is_finite() || !from.1.is_finite() {return vec![];}
    let (ux,uy)=(dx/len,dy/len);
    let at=|d:f32|(from.0+ux*d,from.1+uy*d);
    let (mut start,mut stop)=(0_f32,1_f32);
    if let Some(r)=clip {
        let pad=width(style);
        for (a,d,lo,hi) in [(from.0,dx,r.left-pad,r.left+r.width+pad),(from.1,dy,r.top-pad,r.top+r.height+pad)] {
            if d==0. {if a<lo || a>hi {return vec![];}}
            else {let (a,b)=((lo-a)/d,(hi-a)/d); start=start.max(a.min(b)); stop=stop.min(a.max(b));}
        }
        if start>=stop {return vec![];}
    }
    let (start,stop)=(start*len,stop*len);
    let (first,last)=(at(start),at(stop));
    if matches!(style,B::Double) {
        return [-1.,1.].map(|offset|Segment {from:(first.0-uy*offset,first.1+ux*offset),to:(last.0-uy*offset,last.1+ux*offset),width:1.,color}).to_vec();
    }
    let pattern:&[f32]=match style {
        B::Dotted=>&[1.,1.],B::MediumDashed=>&[6.,3.],
        B::MediumDashDot|B::SlantDashDot=>&[6.,3.,1.,3.],B::MediumDashDotDot=>&[6.,3.,1.,3.,1.,3.],_=>&[],
    };
    let width=width(style);
    if pattern.is_empty() {return vec![Segment {from:first,to:last,width,color}];}
    let step=|i:usize|(pattern[i%pattern.len()]*zoom).max(1.);
    let period=(0..pattern.len()).map(step).sum::<f32>();
    let mut out=vec![]; let mut d=(start/period).floor()*period; let mut i:usize=0;
    while d<stop {
        let end=d+step(i);
        if end<=d {break;}
        if i.is_multiple_of(2) && end>start {out.push(Segment {from:at(d.max(start)),to:at(end.min(stop)),width,color});}
        d=end; i+=1;
    }
    out
}
pub(crate) fn edge(side:BorderSide,rect:BorderRect,style:&B,color:u32,zoom:f32,viewport:(f32,f32)) -> Vec<Segment> {
    let r=cell_border_rect(side,rect.left,rect.top,rect.width,rect.height,width(style),viewport);
    let (a,b)=match side {
        BorderSide::Top|BorderSide::Bottom=>((r.left,r.top+r.height/2.),(r.left+r.width,r.top+r.height/2.)),
        _=>((r.left+r.width/2.,r.top),(r.left+r.width/2.,r.top+r.height)),
    };
    segments(style,color,a,b,zoom,Some(BorderRect {left:0.,top:0.,width:viewport.0,height:viewport.1}))
}
pub(crate) fn diagonal(rect:BorderRect,up:bool,style:&B,color:u32,zoom:f32,clip:Option<BorderRect>) -> Vec<Segment> {
    let (x,y,w,h)=(rect.left,rect.top,rect.width,rect.height);
    let (a,b)=if up {((x,y+h),(x+w,y))} else {((x,y),(x+w,y+h))};
    segments(style,color,a,b,zoom,clip)
}
pub(crate) fn polygon(s:Segment,clip:Option<BorderRect>) -> Vec<(f32,f32)> {
    let (dx,dy)=(s.to.0-s.from.0,s.to.1-s.from.1); let len=dx.hypot(dy);
    if len<=0. {return vec![];}
    let (nx,ny)=(-dy/len*s.width/2.,dx/len*s.width/2.);
    let mut pts=vec![(s.from.0+nx,s.from.1+ny),(s.to.0+nx,s.to.1+ny),(s.to.0-nx,s.to.1-ny),(s.from.0-nx,s.from.1-ny)];
    if let Some(r)=clip {
        for (axis,bound,sign) in [(0,r.left,1.),(0,r.left+r.width,-1.),(1,r.top,1.),(1,r.top+r.height,-1.)] {
            let coord=|p:(f32,f32)|if axis==0 {p.0} else {p.1};
            let old=std::mem::take(&mut pts);
            if old.is_empty() {break;}
            let mut a=*old.last().unwrap();
            for b in old {
                let (ca,cb)=(coord(a),coord(b)); let (ia,ib)=((ca-bound)*sign>=0.,(cb-bound)*sign>=0.);
                if ia!=ib {let t=(bound-ca)/(cb-ca); pts.push((a.0+(b.0-a.0)*t,a.1+(b.1-a.1)*t));}
                if ib {pts.push(b);} a=b;
            }
        }
    }
    pts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_nine_styles_have_expected_widths_periods_and_counts() {
        for (style,count,w) in [(B::Thin,1,1.),(B::Medium,1,2.),(B::Thick,1,3.),(B::Dotted,17,1.),(B::Double,2,1.),(B::MediumDashed,4,2.),(B::MediumDashDot,5,2.),(B::MediumDashDotDot,6,2.),(B::SlantDashDot,5,2.)] {
            let out=segments(&style,0x123456,(0.,0.),(34.,0.),1.,None);
            assert_eq!(out.len(),count,"{style:?}");
            assert!(out.iter().all(|s|s.width==w && s.color==0x123456));
            if matches!(style,B::MediumDashed|B::MediumDashDot|B::MediumDashDotDot|B::SlantDashDot) {
                assert_eq!(out[0].to.0,6.); assert_eq!(out[1].from.0,9.);
                assert_eq!(out[1].to.0,if matches!(style,B::MediumDashed) {15.} else {10.});
            }
        }
    }

    #[test]
    fn double_and_diagonal_offsets_and_cell_clipping() {
        let r=BorderRect {left:10.,top:20.,width:30.,height:40.};
        for up in [false,true] {
            let single=diagonal(r,up,&B::Thin,0,1.,None);
            assert_eq!(single[0].from,if up {(10.,60.)} else {(10.,20.)});
            assert_eq!(single[0].to,if up {(40.,20.)} else {(40.,60.)});
            let double=diagonal(r,up,&B::Double,0,1.,None);
            let a=double[0].from; let b=double[1].from;
            assert!(((b.0-a.0).hypot(b.1-a.1)-2.).abs()<0.001);
            for style in [B::Thin,B::Medium,B::Thick,B::Dotted,B::Double,B::MediumDashed,B::MediumDashDot,B::MediumDashDotDot,B::SlantDashDot] {
                for s in diagonal(r,up,&style,0,1.5,None) {
                    assert!(polygon(s,Some(r)).iter().all(|&(x,y)|x>=r.left-0.001 && x<=r.left+r.width+0.001 && y>=r.top-0.001 && y<=r.top+r.height+0.001));
                }
            }
        }
        let out=segments(&B::Double,0,(0.,0.),(20.,0.),1.,None);
        assert_eq!((out[0].from.1,out[1].from.1),(-1.,1.));
    }

    #[test]
    fn zoom_patterns_keep_phase_and_only_generate_visible_segments() {
        for zoom in [0.5,1.,1.5,2.,4.] {
            let out=segments(&B::Dotted,0,(0.,0.),(40.,0.),zoom,None);
            let unit=zoom.max(1.);
            assert_eq!(out[0].to.0,unit); assert_eq!(out[1].from.0,unit*2.);
            let dashed=segments(&B::MediumDashed,0,(0.,0.),(40.,0.),zoom,None);
            assert_eq!(dashed[0].to.0,6.*zoom); assert_eq!(dashed[1].from.0,9.*zoom);
        }
        let clip=BorderRect {left:20.,top:-2.,width:20.,height:4.};
        let out=segments(&B::Dotted,0,(0.,0.),(1_000_000.,0.),1.,Some(clip));
        assert_eq!(out[0].from.0,20.); assert!(out.len()<=12);
        let out=segments(&B::Dotted,0,(-1_000_000.,0.),(1_000_000.,0.),1.,Some(BorderRect {left:0.,top:0.,width:800.,height:600.}));
        assert!(out.len()<=402);
    }

    #[test]
    fn solid_edge_quads_keep_existing_thin_geometry_at_each_boundary_and_zoom() {
        let r=BorderRect {left:0.,top:0.,width:800.,height:600.};
        for zoom in [0.5,1.,1.5,3.] {
            for side in [BorderSide::Top,BorderSide::Bottom,BorderSide::Left,BorderSide::Right] {
                let expected=cell_border_rect(side,r.left,r.top,r.width,r.height,1.,(800.,600.));
                let s=edge(side,r,&B::Thin,0,zoom,(800.,600.));
                assert_eq!(s.len(),1);
                let p=polygon(s[0],None);
                assert_eq!(p.iter().map(|p|p.0).fold(f32::INFINITY,f32::min),expected.left);
                assert_eq!(p.iter().map(|p|p.1).fold(f32::INFINITY,f32::min),expected.top);
                assert_eq!(p.iter().map(|p|p.0).fold(f32::NEG_INFINITY,f32::max),expected.left+expected.width);
                assert_eq!(p.iter().map(|p|p.1).fold(f32::NEG_INFINITY,f32::max),expected.top+expected.height);
            }
        }
    }

    #[test]
    fn empty_invalid_and_offscreen_inputs_do_not_draw() {
        for (a,b,z) in [((0.,0.),(0.,0.),1.),((0.,0.),(10.,0.),0.),((f32::NAN,0.),(10.,0.),1.),((0.,0.),(f32::INFINITY,0.),1.)] {
            assert!(segments(&B::Dotted,0,a,b,z,None).is_empty());
        }
        assert!(segments(&B::Thin,0,(0.,0.),(10.,0.),1.,Some(BorderRect {left:20.,top:20.,width:10.,height:10.})).is_empty());
        assert_eq!(color("#001122"),Some(0x001122)); assert_eq!(color("FF001122"),Some(0x001122));
        for value in ["", "#wrong!", "€abcde"] {assert_eq!(color(value),None);}
    }

    #[test]
    fn merged_diagonals_use_the_whole_anchor_span_when_scrolled_or_hidden() {
        let rows=[(2,0.,20.),(3,20.,30.)]; let cols=[(2,0.,40.),(3,40.,60.)];
        let width=|c|[50.,40.,60.][c as usize-1]; let height=|r|[10.,20.,30.][r as usize-1];
        let r=merged_rect((1,1,3,3),&rows,&cols,width,height).unwrap();
        assert_eq!(r,BorderRect {left:-50.,top:-10.,width:150.,height:60.});
        let down=diagonal(r,false,&B::Thin,0,1.,None); assert_eq!(down[0].from,(-50.,-10.)); assert_eq!(down[0].to,(100.,50.));
        let up=diagonal(r,true,&B::Thin,0,1.,None); assert_eq!(up[0].from,(-50.,50.)); assert_eq!(up[0].to,(100.,-10.));
        let hidden=merged_rect((1,1,3,3),&rows,&cols,|c|if c==1 {0.} else {width(c)},|r|if r==1 {0.} else {height(r)}).unwrap();
        assert_eq!(hidden,BorderRect {left:0.,top:0.,width:100.,height:50.});
        assert!(merged_rect((4,4,5,5),&rows,&cols,width,height).is_none());
    }
}
