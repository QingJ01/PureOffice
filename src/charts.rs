//! Chart painting shared by the sheet pane, slide canvas and slideshow.
use gpui::{prelude::FluentBuilder,*};
use pureoffice_opc::chart::{Chart,ChartKind};
use crate::theme::{Theme,craft,c};
use pureoffice_core::pdf::{Item, PdfAlign, Span};
use pureoffice_core::palette::Rgba;

pub const PALETTES: [[u32;6];3]=[
    [craft::B500,craft::O500,craft::old::G500,craft::R500,craft::B900,craft::N600],
    [craft::B900,craft::B500,craft::old::G500,craft::N600,craft::O500,craft::R500],
    [craft::O500,craft::R500,craft::N600,craft::B900,craft::old::G500,craft::B500],
];
fn color_hex(chart:&Chart,i: usize) -> u32 { chart.colors.get(i).copied().flatten().unwrap_or(PALETTES[0][i%6]) }
fn color(chart:&Chart,i: usize) -> Hsla { c(color_hex(chart,i)) }
fn rgba(hex: u32) -> Rgba { Rgba { r:(hex>>16) as u8,g:(hex>>8) as u8,b:hex as u8,a:1. } }
pub fn view(chart: &Chart, scale: f32) -> AnyElement {
    let chart = chart.clone(); let paint = chart.clone();
    let values: Vec<f64> = chart.series.iter().flat_map(|s| s.values.iter().flatten()).copied().filter(|v| v.is_finite()).collect();
    let lo = values.iter().copied().fold(0.,f64::min); let hi = values.iter().copied().fold(0.,f64::max);
    let legend: Vec<(String,Hsla)> = if chart.kind == ChartKind::Pie { chart.categories.iter().enumerate().map(|(i,s)| (s.clone(),color(&chart,i))).collect() } else { chart.series.iter().enumerate().map(|(i,s)| (s.name.clone(),color(&chart,i))).collect() };
    div().size_full().min_h_0().flex().flex_col().overflow_hidden().bg(Theme::bg_body()).text_color(Theme::text()).p(px(6.*scale)).gap(px(3.*scale))
        .child(div().text_size(px(15.*scale)).font_weight(FontWeight::SEMIBOLD).child(chart.title.clone()))
        .child(div().relative().flex_1().min_h(px(10.)).child(canvas(|_,_,_|{},move |b,_,w,_| paint_chart(&paint,b,w)).size_full())
            .child(div().absolute().top_0().left_0().text_size(px(9.*scale)).text_color(Theme::text_caption()).child(if matches!(chart.kind,ChartKind::Pie|ChartKind::Bar) { String::new() } else { format!("{hi:.1}") }))
            .child(div().absolute().bottom_0().left_0().text_size(px(9.*scale)).text_color(Theme::text_caption()).child(if matches!(chart.kind,ChartKind::Pie|ChartKind::Bar) { String::new() } else { format!("{lo:.1}") }))
            .when(chart.kind==ChartKind::Bar,|d| d.child(div().absolute().top(px(4.)).bottom(px(4.)).left_0().w(px(76.)).flex().flex_col().text_size(px(10.*scale)).children(chart.categories.iter().map(|s|div().flex_1().min_h_0().flex().items_center().overflow_hidden().child(s.clone()))))))
        .when(!matches!(chart.kind,ChartKind::Bar|ChartKind::Pie),|d| d.child(div().flex().pl(px(34.)).text_size(px(10.*scale)).children(chart.categories.iter().enumerate().map(|(i,s)| div().flex_1().min_w_0().overflow_hidden().child(if i.is_multiple_of((chart.categories.len()/20).max(1)) { s.clone() } else { String::new() })))))
        .when(chart.kind==ChartKind::Bar,|d|d.child(div().pl(px(80.)).flex().justify_between().text_size(px(9.*scale)).child(format!("{lo:.1}")).child(format!("{hi:.1}"))))
        .child(div().flex().flex_wrap().gap(px(8.*scale)).text_size(px(10.*scale)).children(legend.into_iter().map(|(name,color)| div().flex().items_center().gap(px(4.*scale)).child(div().size(px(8.*scale)).bg(color)).child(name))))
        .into_any_element()
}
fn paint_chart(c: &Chart, b: Bounds<Pixels>, window: &mut Window) {
    let width=f32::from(b.size.width).max(1.); let height=f32::from(b.size.height).max(1.);
    let at=|(x,y):(f32,f32)| point(b.left()+px(x),b.top()+px(y));
    let ink=|v:Rgba| gpui::Rgba { r:v.r as f32/255.,g:v.g as f32/255.,b:v.b as f32/255.,a:v.a };
    for item in plot(c,0.,0.,width,height) { match item {
        Item::Rect { x,y,w,h,fill:Some(fill_),.. } => window.paint_quad(fill(Bounds::new(at((x,y)),size(px(w),px(h))),ink(fill_))),
        Item::Poly { pts,closed,fill:fill_,stroke,width } => {
            let mut p=if fill_.is_some() { PathBuilder::fill() } else { PathBuilder::stroke(px(width)) };
            for (i,pt) in pts.into_iter().enumerate() { if i==0 { p.move_to(at(pt)); } else { p.line_to(at(pt)); } }
            if closed { p.close(); }
            if let (Ok(p),Some(col))=(p.build(),fill_.or(stroke)) { window.paint_path(p,ink(col)); }
        }
        _=>{}
    } }
}

fn plot(c: &Chart, ox: f32, oy: f32, width: f32, height: f32) -> Vec<Item> {
    let mut out=vec![];
    let at=|(x,y):(f32,f32)| (ox+x,oy+y);
    if c.kind==ChartKind::Pie {
        let Some(s)=c.series.first() else { return out };
        let largest=s.values.iter().flatten().copied().filter(|v|v.is_finite()).fold(0.,f64::max);
        if largest<=0. { return out; }
        let sum: f64=s.values.iter().flatten().filter(|v| **v>0. && v.is_finite()).map(|v|v/largest).sum();
        let r=width.min(height)*0.46; let (cx,cy)=(width/2.,height/2.); let mut a=-std::f64::consts::FRAC_PI_2;
        for (i,v) in s.values.iter().enumerate() { let v=v.unwrap_or(0.); if v<=0. || !v.is_finite() { continue; }
            let end=a+(v/largest)/sum*std::f64::consts::TAU; let steps=((end-a)*24.).ceil().max(2.) as usize; let mut pts=vec![at((cx,cy))];
            for k in 0..=steps { let t=a+(end-a)*k as f64/steps as f64; pts.push(at((cx+r*t.cos() as f32,cy+r*t.sin() as f32))); }
            out.push(Item::Poly { pts,closed:true,fill:Some(rgba(color_hex(c,i))),stroke:None,width:0. }); a=end;
        } return out;
    }
    let lo=c.series.iter().flat_map(|s| s.values.iter().flatten()).copied().filter(|v| v.is_finite()).fold(0.,f64::min);
    let hi=c.series.iter().flat_map(|s| s.values.iter().flatten()).copied().filter(|v| v.is_finite()).fold(0.,f64::max);
    let unit=lo.abs().max(hi.abs()).max(1.); let span=((hi/unit)-(lo/unit)).max(1./unit);
    let left=if c.kind==ChartKind::Bar { 80. } else { 34. };
    let (top,pw,ph)=(4.,(width-left-4.).max(1.),(height-8.).max(1.));
    let vertical=c.kind!=ChartKind::Bar;
    let y=|v:f64| top+ph*(1.-((v/unit-lo/unit)/span) as f32); let x=|v:f64| left+pw*((v/unit-lo/unit)/span) as f32;
    let base=if vertical { y(0.) } else { x(0.) };
    let pts=if vertical { vec![at((left,base)),at((left+pw,base))] } else { vec![at((base,top)),at((base,top+ph))] };
    out.push(Item::Poly { pts,closed:false,fill:None,stroke:Some(rgba(craft::N400)),width:1. });
    let n=c.categories.len().max(c.series.iter().map(|s| s.values.len()).max().unwrap_or(0)).max(1); let ns=c.series.len().max(1);
    for (si,s) in c.series.iter().enumerate() {
        let mut previous=None;
        for (i,value) in s.values.iter().enumerate() { let Some(v)=value.filter(|v| v.is_finite()) else { previous=None; continue };
            if c.kind==ChartKind::Line {
                let pos=at((left+pw*(i as f32+0.5)/n as f32,y(v)));
                if let Some(prev)=previous { out.push(Item::Poly { pts:vec![prev,pos],closed:false,fill:None,stroke:Some(rgba(color_hex(c,si))),width:2. }); }
                previous=Some(pos);
                out.push(Item::Rect { x:pos.0-2.,y:pos.1-2.,w:4.,h:4.,fill:Some(rgba(color_hex(c,si))),stroke:None });
            } else {
                let stride=if vertical { pw } else { ph }/n as f32; let bw=stride*0.75/ns as f32;
                let offset=stride*(i as f32+0.125)+si as f32*bw;
                let (rx,ry,rw,rh)=if vertical { (left+offset,y(v).min(base),bw,(y(v)-base).abs()) } else { (x(v).min(base),top+offset,(x(v)-base).abs(),bw) };
                out.push(Item::Rect { x:ox+rx,y:oy+ry,w:rw.max(0.),h:rh.max(0.),fill:Some(rgba(color_hex(c,si))),stroke:None });
            }
        }
    }
    out
}

pub fn pdf_items(chart: &Chart, x: f32, y: f32, w: f32, h: f32) -> Vec<Item> {
    if w<=0. || h<=0. { return vec![]; }
    let font=(w/32.).clamp(6.,15.).min(h/6.);
    let text=|text:String,x,y,w,size,bold| Item::Text { x,y,w,align:PdfAlign::Left,line:size*1.2,spans:vec![Span { text,font:String::new(),size,bold,italic:false,color:rgba(craft::N900),bg:None,underline:false,strike:false }] };
    let legend:Vec<_>=if chart.kind==ChartKind::Pie { chart.categories.iter().collect() } else { chart.series.iter().map(|s|&s.name).collect() };
    let cols=((w/130.).floor() as usize).max(1); let rows=legend.len().div_ceil(cols);
    let lh=(font*1.2).min(h*0.25/rows.max(1) as f32);
    let top=y+font*1.5; let ph=(h-font*3.-lh*rows as f32).max(1.);
    let mut out=vec![text(chart.title.clone(),x,y,w,font,true)]; out.extend(plot(chart,x,top,w,ph));
    let count=chart.categories.len().max(1);
    for (i,cat) in chart.categories.iter().enumerate() {
        match chart.kind {
            ChartKind::Bar=>out.push(text(cat.clone(),x,top+4.+(ph-8.)*i as f32/count as f32,76.,font*0.7,false)),
            ChartKind::Pie=>{},
            _ if i.is_multiple_of(count.div_ceil(20))=>out.push(text(cat.clone(),x+34.+(w-38.)*i as f32/count as f32,top+ph,(w-38.)/count.min(20) as f32,font*0.7,false)),
            _=>{}
        }
    }
    for (i,name) in legend.into_iter().enumerate() {
        let lx=x+(i%cols) as f32*w/cols as f32; let ly=y+h-lh*rows as f32+(i/cols) as f32*lh;
        out.push(Item::Rect { x:lx,y:ly,w:lh*0.6,h:lh*0.6,fill:Some(rgba(color_hex(chart,i))),stroke:None });
        out.push(text(name.clone(),lx+lh,ly,w/cols as f32-lh,lh*0.8,false));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{pdf_items, plot};
    use pureoffice_core::pdf::Item;
    use pureoffice_opc::chart::{Chart, ChartKind, Series};
    fn sample(kind:ChartKind,values:Vec<Option<f64>>) -> Chart {
        Chart { title:"Quarterly revenue".into(),kind,categories:vec!["A".into(),"B".into(),"C".into()],series:vec![Series { name:"Revenue".into(),values,category_formula:None,value_formula:None }],colors:vec![] }
    }
    #[test]
    fn chart_pdf_has_data_and_labels_for_every_kind() {
        for kind in [ChartKind::Column,ChartKind::Bar,ChartKind::Line,ChartKind::Pie] {
            let items=pdf_items(&sample(kind,vec![Some(10.),None,Some(20.)]),20.,30.,400.,250.);
            assert!(items.iter().any(|i|matches!(i,Item::Text { spans,.. } if spans.iter().any(|s|s.text=="Quarterly revenue"))));
            assert!(items.iter().any(|i|matches!(i,Item::Poly { fill:Some(_),.. } | Item::Rect { fill:Some(_),.. })));
        }
    }
    #[test]
    fn chart_plot_keeps_missing_line_gaps_and_finite_extremes() {
        let items=plot(&sample(ChartKind::Line,vec![Some(-1e308),None,Some(1e308)]),0.,0.,400.,250.);
        assert_eq!(items.iter().filter(|i|matches!(i,Item::Poly { width,.. } if *width==2.)).count(),0);
        for i in items { if let Item::Rect { x,y,w,h,.. }=i { assert!([x,y,w,h].iter().all(|v|v.is_finite())); } }
        let pie=plot(&sample(ChartKind::Pie,vec![Some(1e308),Some(1e308)]),0.,0.,400.,250.);
        assert_eq!(pie.len(),2);
        for i in pie { if let Item::Poly { pts,.. }=i { assert!(pts.iter().all(|(x,y)|x.is_finite() && y.is_finite())); } }
    }
    #[test]
    fn chart_plot_and_pdf_use_native_custom_colors() {
        for kind in [ChartKind::Column,ChartKind::Bar,ChartKind::Line,ChartKind::Pie] {
            let mut chart=sample(kind,vec![Some(10.),Some(20.),Some(30.)]); chart.colors=vec![Some(0x123456)];
            for items in [plot(&chart,0.,0.,400.,250.),pdf_items(&chart,0.,0.,400.,250.)] {
                assert!(items.iter().any(|i|match i { Item::Rect { fill:Some(c),.. }|Item::Poly { fill:Some(c),.. }|Item::Poly { stroke:Some(c),.. }=>(c.r,c.g,c.b)==(0x12,0x34,0x56),_=>false }));
            }
        }
    }
}
