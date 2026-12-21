//! Searchable PDF text and its transparent, rotated canvas preview.
use pureoffice_core::{palette::Rgba,pdf::{self,Item,PagePaint,PdfAlign,PdfDoc,Span}};
use pureoffice_slides::{Align,Anchor,TextBody};
use std::{collections::VecDeque,sync::{Arc,Mutex,OnceLock}};
use unicode_segmentation::UnicodeSegmentation;

const DEFAULT_INSETS:[f32;4]=[7.2,3.6,7.2,3.6];

pub fn rotation(degrees:f32,cx:f32,cy:f32) -> [f32;6] {
    let (s,c)=degrees.to_radians().sin_cos();[c,s,-s,c,cx-c*cx+s*cy,cy-s*cx-c*cy]
}

fn slice(spans:&[Span],start:usize,end:usize)->Vec<Span> {
    let mut offset=0;spans.iter().filter_map(|s| {let a=start.saturating_sub(offset).min(s.text.len());let b=end.saturating_sub(offset).min(s.text.len());offset+=s.text.len();(a<b).then(||Span {text:s.text[a..b].into(),..s.clone()})}).collect()
}

fn wrap(spans:&[Span],w:f32)->Vec<Vec<Span>> {
    let text=spans.iter().map(|s|s.text.as_str()).collect::<String>();let mut out=vec![];let mut offset=0;
    let emit=|out:&mut Vec<Vec<Span>>,start:usize,end:usize|out.push(slice(spans,start,start+text[start..end].trim_end().len()));
    for paragraph in text.split('\n') {
        let mut start=offset;let mut end=start;
        for (i,word) in paragraph.split_word_bound_indices() {
            let at=offset+i;let until=at+word.len();
            if word.trim().is_empty() {if end==start {start=until;}end=until;continue;}
            if end>start&&pdf::text_width(&slice(spans,start,until))>w {emit(&mut out,start,end);start=at;}
            if pdf::text_width(&slice(spans,at,until))>w {
                for (i,g) in word.grapheme_indices(true) {let a=at+i;let b=a+g.len();if a>start&&pdf::text_width(&slice(spans,start,b))>w {emit(&mut out,start,a);start=a;}}
            }
            end=until;
        }
        emit(&mut out,start,end);offset+=paragraph.len()+1;
    }
    out
}

/// A run as a PDF span: 上标 / 下标 draw smaller (the span has no baseline
/// shift), 突出显示 is the span background.
fn span(r:&pureoffice_slides::Run,p:&pureoffice_slides::Para,t:&TextBody)->Span {
    let rgba=|c:u32|Rgba {r:(c>>16) as u8,g:(c>>8) as u8,b:c as u8,a:1.};
    let size=(r.size.unwrap_or(p.def_size)*t.scale.max(0.3)*if r.baseline!=0 {0.65} else {1.}).clamp(1.,512.);
    Span {text:r.text.replace('\u{b}',"\n"),font:r.font.clone().unwrap_or_default(),size,bold:r.bold,italic:r.italic,underline:r.underline||r.link.is_some(),strike:r.strike,color:rgba(if r.link.is_some()&&r.color.is_none() {0x0563C1} else {r.color.unwrap_or(t.color)}),bg:r.highlight.map(rgba)}
}

#[allow(dead_code)]
pub fn items(t:&TextBody,x:f32,y:f32,w:f32,h:f32) -> Vec<Item> {
    items_with_insets(t,x,y,w,h,DEFAULT_INSETS)
}
pub fn items_with_insets(t:&TextBody,x:f32,y:f32,w:f32,h:f32,insets:[f32;4])->Vec<Item>{let [l,t0,r,b]=insets;vec![Item::Clip {x:x+l,y:y+t0,w:(w-l-r).max(0.),h:(h-t0-b).max(0.),items:lines_with_insets(t,x,y,w,h,insets)}]}

#[allow(dead_code)]
pub fn lines(t:&TextBody,x:f32,y:f32,w:f32,h:f32) -> Vec<Item> {
    lines_with_insets(t,x,y,w,h,DEFAULT_INSETS)
}
pub fn lines_with_insets(t:&TextBody,x:f32,y:f32,w:f32,h:f32,insets:[f32;4])->Vec<Item>{
    let [left,top,right,bottom]=insets;
    let mut lines=Vec::new();let mut cy=0.;
    for (pi,p) in t.paras.iter().enumerate() {
        let size=(p.def_size*t.scale.max(0.3)).clamp(1.,512.);
        let mut spans=p.runs.iter().map(|r|span(r,p,t)).collect::<Vec<_>>();
        // An empty paragraph shows no bullet (the canvas does the same).
        if let Some(m)=t.marker(pi).filter(|_|p.runs.iter().any(|r|!r.text.is_empty()))&&let Some(first)=spans.first_mut() {first.text=format!("{m}  {}",first.text);}
        let indent=p.level as f32*27.;let room=(w-left-right-indent).max(1.);
        let align=match p.align {Align::Center=>PdfAlign::Center,Align::Right=>PdfAlign::Right,_=>PdfAlign::Left};
        cy+=p.space_before.unwrap_or(0.);
        for spans in wrap(&spans,room) {
            let height=spans.iter().map(|s|s.size).fold(if spans.is_empty() {size}else{0.},f32::max)*1.2*p.line_spacing.unwrap_or(1.).clamp(0.5,10.);
            lines.push((cy,Item::Text {x:x+left+indent,y:0.,w:room,align,line:height,spans}));cy+=height;
        }
        cy+=p.space_after.unwrap_or(0.);
    }
    let off=top+match t.anchor {Anchor::Top=>0.,Anchor::Middle=>((h-top-bottom-cy)/2.).max(0.),Anchor::Bottom=>(h-top-bottom-cy).max(0.)};
    lines.into_iter().map(|(dy,mut item)| {if let Item::Text {y:ty,..}=&mut item {*ty=y+off+dy;}item}).collect()
}

#[derive(Clone,PartialEq)]
struct Key {body:TextBody,w:f32,h:f32,rot:f32,scale:f32,table:bool,insets:[f32;4]}
#[derive(Clone)]
pub struct Layer {pub image:Arc<gpui::RenderImage>,pub alpha:pureoffice_slides::shadow::AlphaLayer,pub x:f32,pub y:f32,pub w:f32,pub h:f32,bytes:usize}
type Cache=VecDeque<(Key,Layer)>;

#[allow(dead_code)]
pub fn preview(t:&TextBody,w:f32,h:f32,rot:f32,scale:f32) -> Option<Layer> {
    preview_with_insets(t,w,h,rot,scale,DEFAULT_INSETS)
}
pub fn preview_with_insets(t:&TextBody,w:f32,h:f32,rot:f32,scale:f32,insets:[f32;4])->Option<Layer>{preview_inner(t,w,h,rot,scale,false,insets)}

pub fn table_preview(t:&TextBody,w:f32,h:f32,scale:f32)->Option<Layer> {preview_inner(t,w,h,0.,scale,true,DEFAULT_INSETS)}

pub fn table_items(t:&TextBody,x:f32,y:f32,w:f32,h:f32)->Vec<Item> {
    let mut lines=vec![];let mut cy=0.;
    for (pi,p) in t.paras.iter().enumerate() {
        let indent=p.level as f32*27.;let room=(w-14.4-indent).max(1.);let align=match p.align {Align::Center=>PdfAlign::Center,Align::Right=>PdfAlign::Right,_=>PdfAlign::Left};let base=(p.def_size*t.scale.max(0.3)).clamp(1.,512.);let mut row:Vec<Span>=vec![];let mut width=0.;let mut height=base*1.2;
        let flush=|row:&mut Vec<Span>,height:f32,cy:&mut f32,lines:&mut Vec<(f32,Item)>| {lines.push((*cy,Item::Text {x:x+7.2+indent,y:0.,w:room,align,line:height,spans:std::mem::take(row)}));*cy+=height;};
        for (ri,r) in p.runs.iter().enumerate() {
            let template=Span {text:String::new(),..span(r,p,t)};let text=if ri==0&&p.bullet&&p.runs.iter().any(|r|!r.text.is_empty()) {format!("{}  {}",t.marker(pi).unwrap_or_default(),r.text)} else {r.text.clone()};
            for word in text.split_word_bounds() {
                let mut span=template.clone();span.text=word.into();let adv=pdf::text_width(&[span.clone()]);
                if word.contains('\n')||word.contains('\u{b}') {flush(&mut row,height,&mut cy,&mut lines);width=0.;height=base*1.2;continue;}
                if width>0.&&width+adv>room {flush(&mut row,height,&mut cy,&mut lines);width=0.;height=base*1.2;}
                if adv<=room {width+=adv;height=height.max(span.size*1.2);row.push(span);} else {
                    for g in word.graphemes(true) {let mut letter=template.clone();letter.text=g.into();let adv=pdf::text_width(&[letter.clone()]);if width>0.&&width+adv>room {flush(&mut row,height,&mut cy,&mut lines);width=0.;height=base*1.2;}width+=adv;height=height.max(letter.size*1.2);row.push(letter);}
                }
            }
        }
        if !row.is_empty()||p.runs.is_empty() {flush(&mut row,height,&mut cy,&mut lines);}
    }
    let top=3.6+match t.anchor {Anchor::Top=>0.,Anchor::Middle=>((h-7.2-cy)/2.).max(0.),Anchor::Bottom=>(h-7.2-cy).max(0.)};let items=lines.into_iter().map(|(dy,mut item)| {if let Item::Text {y,..}=&mut item {*y=top+dy;}item}).collect();
    vec![Item::Transform {matrix:[1.,0.,0.,1.,0.,y],items:vec![Item::Clip {x:x+7.2,y:3.6,w:(w-14.4).max(0.),h:(h-7.2).max(0.),items}]}]
}

fn preview_raster_scale(scale:f32,bw:f32,bh:f32)->Option<f32> {
    let min=1.01/bw.min(bh);let max=(4096./bw.max(bh)).min((4_000_000./(bw*bh)).sqrt());
    if min>max {return None;}
    Some((scale*2.).clamp(min,max))
}

fn preview_inner(t:&TextBody,w:f32,h:f32,rot:f32,scale:f32,table:bool,insets:[f32;4]) -> Option<Layer> {
    if ![w,h,rot,scale].into_iter().chain(insets).all(f32::is_finite)||insets.iter().any(|v|*v<0.)||w<=0.||h<=0.||scale<=0.||w.max(h)>16384.||t.plain().len()>32768 {return None;}
    static CACHE:OnceLock<Mutex<Cache>>=OnceLock::new();static TABLE_CACHE:OnceLock<Mutex<Cache>>=OnceLock::new();let cache=if table {&TABLE_CACHE} else {&CACHE};let cache=cache.get_or_init(Default::default);
    let key=Key {body:t.clone(),w,h,rot,scale,table,insets};
    if let Ok(mut c)=cache.lock()&&let Some(i)=c.iter().position(|(k,_)|k==&key) {let entry=c.remove(i)?;let layer=entry.1.clone();c.push_back(entry);return Some(layer);}
    let mut matrix=rotation(rot,w/2.,h/2.);
    let corners=[(0.,0.),(w,0.),(0.,h),(w,h)].map(|(x,y)|(matrix[0]*x+matrix[2]*y+matrix[4],matrix[1]*x+matrix[3]*y+matrix[5]));
    let minx=corners.iter().map(|p|p.0).fold(f32::INFINITY,f32::min)-1.;let miny=corners.iter().map(|p|p.1).fold(f32::INFINITY,f32::min)-1.;
    let bw=corners.iter().map(|p|p.0).fold(f32::NEG_INFINITY,f32::max)-minx+1.;let bh=corners.iter().map(|p|p.1).fold(f32::NEG_INFINITY,f32::max)-miny+1.;
    let raster=preview_raster_scale(scale,bw,bh)?;
    matrix[4]-=minx;matrix[5]-=miny;
    let doc=PdfDoc {w:bw,h:bh,scale:1.,pages:vec![PagePaint {size:None,items:vec![Item::Transform {matrix,items:if table {table_items(t,0.,0.,w,h)} else {items_with_insets(t,0.,0.,w,h,insets)}}]}]};
    let pdf=pureoffice_pdf::Pdf::open(pdf::render(&doc).ok()?).ok()?;
    let bm=pdf.render_transparent(0,raster)?;
    let alpha=pureoffice_slides::shadow::AlphaLayer {alpha:Arc::new(bm.rgba.as_chunks::<4>().0.iter().map(|p|p[3]).collect()),width:bm.width,height:bm.height,x:minx*scale,y:miny*scale,w:bw*scale,h:bh*scale};
    let mut buf=image::RgbaImage::from_raw(bm.width,bm.height,bm.rgba)?;for p in buf.pixels_mut() {p.0.swap(0,2);}
    let layer=Layer {image:Arc::new(gpui::RenderImage::new(vec![image::Frame::new(buf)])),alpha,x:minx*scale,y:miny*scale,w:bw*scale,h:bh*scale,bytes:bm.width as usize*bm.height as usize*5};
    if let Ok(mut c)=cache.lock() {c.push_back((key,layer.clone()));while c.len()>if table {1024} else {32}||c.iter().map(|(_,l)|l.bytes).sum::<usize>()>64_000_000 {c.pop_front();}}
    Some(layer)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rows(items:&[Item])->Vec<Vec<Span>> {
        let mut out=vec![];for item in items {match item {Item::Text {spans,..}=>out.push(spans.clone()),Item::Clip {items,..}|Item::Transform {items,..}=>out.extend(rows(items)),_=>{}}}out
    }
    fn labels(items:&[Item])->Vec<String> {rows(items).iter().map(|r|r.iter().map(|s|s.text.as_str()).collect()).collect()}
    #[test]
    fn empty_bullet_paragraphs_draw_no_marker() {
        use pureoffice_slides::{Para,Run};
        let p=|t:&str|Para {def_size:18.,bullet:true,runs:vec![Run {text:t.into(),..Default::default()}],..Default::default()};
        let text=TextBody {scale:1.,paras:vec![p(""),p("item")],..Default::default()};
        assert_eq!(labels(&lines(&text,0.,0.,200.,100.)),["","•  item"],"the thumbnail and PDF match the canvas");
    }
    #[test]
    fn explicit_insets_keep_mixed_runs_rotation_and_text_shadow() {
        use pureoffice_slides::{Para,Run,Shape,ShadowSpec};
        let text=TextBody {scale:1.,paras:vec![Para {def_size:18.,runs:vec![Run {text:"serif ".into(),font:Some("Times New Roman".into()),size:Some(18.),..Default::default()},Run {text:"bold".into(),font:Some("Arial".into()),size:Some(22.),bold:true,color:Some(0x145AB4),..Default::default()}],..Default::default()}],..Default::default()};let insets=[13.,8.,19.,6.];let lines=lines_with_insets(&text,0.,0.,120.,80.,insets);let spans=rows(&lines).into_iter().flatten().collect::<Vec<_>>();assert!(spans.iter().any(|s|s.font=="Times New Roman"&&!s.bold));assert!(spans.iter().any(|s|s.font=="Arial"&&s.bold&&s.color.b==0xB4));let clip=items_with_insets(&text,3.,4.,120.,80.,insets);assert!(matches!(&clip[0],Item::Clip {x,y,w,h,..} if (*x,*y,*w,*h)==(16.,12.,88.,66.)));
        let plain=preview_with_insets(&text,120.,80.,0.,1.,insets).unwrap();let margin=preview_with_insets(&text,120.,80.,0.,1.,[0.,0.,0.,0.]).unwrap();assert_ne!(plain.alpha.alpha.as_ref(),margin.alpha.alpha.as_ref());let rotated=preview_with_insets(&text,120.,80.,31.,1.,insets).unwrap();assert!(rotated.w>plain.w&&rotated.h>plain.h);let mut shape=Shape::new(1,"Shadow","rect",(0,0,1_524_000,1_016_000));shape.fill=Some(0xFFFFFF);shape.shadow=Some(ShadowSpec {blur:25_400,dist:12_700,dir:45.,..Default::default()});assert!(pureoffice_slides::shadow::layer(&shape,120.,80.,Some(&rotated.alpha)).is_some());
    }
    #[test]
    fn textbox_breaks_are_shared_by_preview_and_both_pdf_exporters() {
        use pureoffice_slides::{Presentation,Shape,Para,Run,EMU_PER_PT};
        for (a,b,font) in [("FADE THEN ","WIPE","Arial"),("中文文字换行","测试边界","Arial"),("Mixed serif ","WIPE final","Times New Roman"),("e\u{301}motion ","👩‍👩‍👧‍👦longword","Arial")] {
            for width in [75.,110.,150.,210.] {
                let t=TextBody {scale:1.,paras:vec![Para {def_size:18.,runs:vec![Run {text:a.into(),font:Some(font.into()),size:Some(18.),..Default::default()},Run {text:b.into(),font:Some("Arial".into()),bold:true,size:Some(21.),..Default::default()}],..Default::default()}],..Default::default()};
                let mut p=Presentation::new();let mut s=Shape::new(77,"Wrap","rect",(0,0,(width*EMU_PER_PT as f32) as i64,5080000));s.text=Some(t.clone());p.slides[0].shapes=vec![s];
                let expected=labels(&items(&t,0.,0.,width,400.));let doc=crate::export_pdf::slides_doc(&p);assert_eq!(labels(&doc.pages[0].items),expected);
                let lines=rows(&doc.pages[0].items);assert!(lines.iter().flatten().any(|s|s.bold&&s.font=="Arial"));assert!(lines.iter().flatten().any(|s|s.font==font&&!s.bold));
                for render in [pdf::render,pureoffice_core::pdf_portable::render] {let q=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();let chars=q.chars(0);assert!(!chars.is_empty());assert!(q.render(0,1.).is_some());}
            }
        }
        let t=TextBody {scale:1.,paras:vec![Para {runs:vec![Run {text:"FADE THEN WIPE".into(),size:Some(18.),..Default::default()}],..Default::default()}],..Default::default()};
        assert_eq!(labels(&items(&t,0.,0.,150.,60.)),["FADE THEN","WIPE"]);
        assert_eq!(labels(&items(&TextBody::default(),0.,0.,0.,0.)),Vec::<String>::new());
        let mut empty=t.clone();empty.paras[0].runs[0].text="\n\n".into();assert_eq!(labels(&items(&empty,0.,0.,150.,60.)),["","",""]);
        let mut split=t;split.paras[0].runs[0].text="FADE THEN W".into();split.paras[0].runs.push(Run {text:"IPE".into(),size:Some(18.),..Default::default()});assert_eq!(labels(&items(&split,0.,0.,150.,60.)),["FADE THEN","WIPE"]);
    }

    #[test]
    fn tiny_positive_zoom_preview_has_nonempty_image() {
        let t=TextBody {paras:vec![pureoffice_slides::Para {def_size:18.,runs:vec![pureoffice_slides::Run {text:"ZOOM IN".into(),size:Some(18.),..Default::default()}],..Default::default()}],scale:1.,..Default::default()};
        for scale in [0.001,1.] {
            let size=preview(&t,150.,60.,0.,scale).unwrap().image.size(0);
            assert!(size.width.0>0&&size.height.0>0,"scale={scale} size={size:?}");
        }
        assert!(preview(&t,150.,60.,0.,0.).is_none());
        assert!(preview(&t,150.,60.,0.,f32::NAN).is_none());
    }

    #[test]
    fn preview_raster_scale_preserves_axis_and_area_caps() {
        let (w,h)=(152.,62.);
        let tiny=preview_raster_scale(0.001,w,h).unwrap();
        let normal=preview_raster_scale(1.,w,h).unwrap();
        assert!(tiny>=1.01/h.min(w));
        assert!(normal>=1.01/h.min(w));
        for raster in [tiny,normal] {
            assert!(raster*w.max(h)<=4096.);
            assert!(raster*raster*w*h<=4_000_000.);
        }
        assert_eq!(normal,2.);
        assert!(preview_raster_scale(0.001,16386.,2.).is_none());
    }

    #[test]
    #[ignore]
    fn supplied_native_wrap_audit() {
        let root=std::path::PathBuf::from(std::env::var("SLIDES_WRAP_RUN").unwrap());let mut p=pureoffice_slides::Presentation::open(&std::fs::read(root.join("edited.pptx")).unwrap()).unwrap();
        let blue=p.slides[0].shapes.iter().find(|s|s.name=="FADE THEN WIPE").unwrap().clone();let t=blue.text.as_ref().unwrap();let w=blue.w as f32/pureoffice_slides::EMU_PER_PT as f32;let h=blue.h as f32/pureoffice_slides::EMU_PER_PT as f32;
        println!("SUPPLIED_FRAME_PT={w}x{h} SHARED_LINES={:?}",labels(&items(t,0.,0.,w,h)));
        assert_eq!(labels(&items(t,0.,0.,w,h)),["FADE THEN","WIPE"]);
        let old=pureoffice_pdf::Pdf::open(std::fs::read(root.join("animation-final.pdf")).unwrap()).unwrap();println!("SUPPLIED_OLD_PDF_TEXT={:?}",old.text(0));
        p.slides[0].shapes=vec![blue];p.slides[0].animations=Default::default();p.slides.truncate(1);let doc=crate::export_pdf::slides_doc(&p);
        let out=std::path::PathBuf::from(std::env::var("SLIDES_WRAP_OUT").unwrap());
        for (name,render) in [("quartz",pdf::render as fn(&PdfDoc)->std::io::Result<Vec<u8>>),("portable",pureoffice_core::pdf_portable::render)] {
            let bytes=render(&doc).unwrap();std::fs::write(out.join(format!("{name}.pdf")),&bytes).unwrap();let q=pureoffice_pdf::Pdf::open(bytes).unwrap();let chars=q.chars(0);let mut lines:Vec<(f32,String)>=vec![];
            for c in chars {if let Some((y,s))=lines.last_mut()&&(*y-c.y).abs()<1. {s.push_str(&c.text);}else{lines.push((c.y,c.text));}}
            println!("{name} GLYPH_LINES={lines:?}");assert_eq!(lines.iter().map(|l|l.1.trim()).collect::<Vec<_>>(),["FADE THEN","WIPE"]);
            let bm=q.render(0,2.).unwrap();image::save_buffer(out.join(format!("{name}.png")),&bm.rgba,bm.width,bm.height,image::ColorType::Rgba8).unwrap();
        }
    }
    #[test]
    fn rotated_text_pdf_keeps_searchable_glyphs_and_transparent_bounds() {
        let t=TextBody {paras:vec![pureoffice_slides::Para {runs:vec![pureoffice_slides::Run {text:"ROTATE 测试".into(),size:Some(20.),color:Some(0x145AB4),..Default::default()}],def_size:20.,..Default::default()}],scale:1.,..Default::default()};
        for scale in [1.,0.75] {for portable in [false,true] {
            let render=|degrees| {let doc=PdfDoc {w:300.,h:300.,scale,pages:vec![PagePaint {size:None,items:vec![Item::Transform {matrix:rotation(degrees,150.,150.),items:items(&t,50.,100.,200.,100.)}]}]};pureoffice_pdf::Pdf::open(if portable {pureoffice_core::pdf_portable::render(&doc)} else {pdf::render(&doc)}.unwrap()).unwrap()};
            let base=render(0.).chars(0);
            for degrees in [0.,90.,180.,270.,37.] {
                let pdf=render(degrees);let chars=pdf.chars(0);assert!(chars.iter().map(|c|c.text.as_str()).collect::<String>().contains("ROTATE"));assert_eq!(base.len(),chars.len());
                let [a,b,c,d,x,y]=rotation(degrees,150.,150.);
                for (old,new) in base.iter().zip(&chars) {for (old,new) in old.quad.iter().zip(new.quad) {assert!((a*old.0+c*old.1+x*scale-new.0).abs()<0.1);assert!((b*old.0+d*old.1+y*scale-new.1).abs()<0.1);}}
                let first=chars.first().unwrap();let (dx,dy)=(first.quad[1].0-first.quad[0].0,first.quad[1].1-first.quad[0].1);let angle=dy.atan2(dx).to_degrees();assert!(((angle-degrees+180.).rem_euclid(360.)-180.).abs()<0.1);
                let bm=pdf.render_transparent(0,1.).unwrap();assert!(bm.rgba.as_chunks::<4>().0.iter().any(|p|p[3]==0));assert!(bm.rgba.as_chunks::<4>().0.iter().any(|p|p[3]>200));
                assert!(bm.rgba.as_chunks::<4>().0.iter().any(|p|p[3]>64&&p[3]<220&&p[0]<35&&p[1]>65&&p[2]>150),"antialiased pixels retain straight-alpha blue");
            }
        }}
    }
}
