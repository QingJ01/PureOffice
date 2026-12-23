//! 打印 › 讲义 and 备注页: A4 PDF pages with 1, 2, 3, 4, 6 or 9 slides each
//! (3: with lines to write on), or one slide with its notes per page. The
//! slides are the same painting as PDF export.

use super::SlidesView;
use gpui::*;
use pureoffice_core::{palette::Rgba,pdf::{Item,PagePaint,PdfAlign,PdfDoc,Span}};
use pureoffice_slides::Presentation;

const A4:(f32,f32)=(595.28,841.89);
const MARGIN:f32=42.;
fn grey(v:u8)->Rgba {Rgba {r:v,g:v,b:v,a:1.}}

#[derive(Clone,Copy,Debug,PartialEq)]
pub enum Handout {Slides(usize),Notes}

/// (columns, rows) of a handout page.
fn grid(n:usize)->(usize,usize) {match n {1=>(1,1),2=>(1,2),3=>(1,3),4=>(2,2),6=>(2,3),_=>(3,3)}}

/// Slide page `items` (slide pt) placed at (x, y), `k` times its size, framed.
fn place(items:&[Item],sw:f32,sh:f32,x:f32,y:f32,k:f32)->Vec<Item> {
    vec![Item::Transform {matrix:[k,0.,0.,k,x,y],items:vec![Item::Clip {x:0.,y:0.,w:sw,h:sh,items:items.to_vec()}]},Item::Rect {x,y,w:sw*k,h:sh*k,fill:None,stroke:Some(grey(150))}]
}
fn page_number(n:usize)->Item {
    Item::Text {x:MARGIN,y:A4.1-MARGIN+12.,w:A4.0-2.*MARGIN,align:PdfAlign::Center,line:12.,spans:vec![Span {text:n.to_string(),font:String::new(),size:9.,bold:false,italic:false,color:grey(110),bg:None,underline:false,strike:false}]}
}

pub fn handout_doc(p:&Presentation,kind:Handout)->PdfDoc {
    let slides=crate::export_pdf::slides_doc(p);let (sw,sh)=(slides.w.max(1.),slides.h.max(1.));
    let (cw,ch)=(A4.0-2.*MARGIN,A4.1-2.*MARGIN-18.);
    let mut pages=vec![];
    match kind {
        Handout::Slides(n) => {
            let n=[1,2,3,4,6,9].into_iter().find(|&k|k>=n).unwrap_or(9);let (cols,rows)=grid(n);
            let gap=14.;let lined=n==3;
            // Lined handouts give each slide the left half of its row.
            let (cell_w,cell_h)=((cw-gap*(cols as f32-1.))/cols as f32/if lined {2.} else {1.},(ch-gap*(rows as f32-1.))/rows as f32);
            let k=(cell_w/sw).min(cell_h/sh);let (w,h)=(sw*k,sh*k);
            for (pi,chunk) in slides.pages.chunks(n).enumerate() {
                let mut items=vec![];
                for (j,page) in chunk.iter().enumerate() {
                    let (c,r)=(j%cols,j/cols);
                    let x0=MARGIN+c as f32*(cell_w*if lined {2.} else {1.}+gap);let y0=MARGIN+r as f32*(cell_h+gap);
                    let (x,y)=(x0+(cell_w-w)/2.,y0+(cell_h-h)/2.);
                    items.extend(place(&page.items,sw,sh,x,y,k));
                    if lined {let lx=x0+cell_w+gap;let step=(h/7.).max(14.);let mut ly=y+step;while ly<=y+h+0.5 {items.push(Item::Line {x0:lx,y0:ly,x1:MARGIN+cw,y1:ly,color:grey(170),width:0.5});ly+=step;}}
                }
                items.push(page_number(pi+1));pages.push(PagePaint {items,size:None});
            }
        }
        Handout::Notes => {
            // The slide takes the width of the page, but no more than a bit over
            // half its height: a portrait one leaves room for the notes too.
            let gap=24.;let k=(cw/sw).min((ch-gap)*0.55/sh);let (w,h)=(sw*k,sh*k);
            for (i,page) in slides.pages.iter().enumerate() {
                let mut items=place(&page.items,sw,sh,MARGIN+(cw-w)/2.,MARGIN,k);
                let notes=p.slides.get(i).map(|s|s.notes.as_str()).unwrap_or("");
                if !notes.trim().is_empty() {
                    let paras=notes.split('\n').map(|l|pureoffice_slides::Para {runs:vec![pureoffice_slides::Run {text:l.into(),size:Some(12.),..Default::default()}],def_size:12.,..Default::default()}).collect();
                    let body=pureoffice_slides::TextBody {paras,scale:1.,color:0x262626,..Default::default()};
                    let (top,bottom)=(MARGIN+h+gap,MARGIN+ch);
                    // Notes longer than the page go on on the next one.
                    let mut up=0.;
                    for mut item in super::text::lines_with_insets(&body,MARGIN,top,cw,bottom-top,[0.,0.,0.,0.]) {
                        if let Item::Text {y,line,..}=&mut item {
                            if *y-up+*line>bottom&&*y-up>MARGIN {
                                items.push(page_number(pages.len()+1));pages.push(PagePaint {items:std::mem::take(&mut items),size:None});
                                up=*y-MARGIN;
                            }
                            *y-=up;
                        }
                        items.push(item);
                    }
                }
                items.push(page_number(pages.len()+1));pages.push(PagePaint {items,size:None});
            }
        }
    }
    PdfDoc {w:A4.0,h:A4.1,scale:1.,pages}
}

impl SlidesView {
    /// 打印讲义 / 备注页: asks where, then writes the PDF.
    pub fn export_handout(&mut self,kind:Handout,window:&mut Window,cx:&mut Context<Self>) {
        self.end_edit(window,cx);if self.editing||self.master_mode_blocked(cx) {return;}
        let doc=handout_doc(&self.pres,kind);
        let stem=self.title.trim_end_matches(".pptx").to_string();
        let name=match kind {Handout::Notes=>crate::localized_format!("{} 备注页.pdf","{} notes.pdf",stem),Handout::Slides(n)=>crate::localized_format!("{} 讲义（每页 {} 张）.pdf","{} handout ({} per page).pdf",stem,n)};
        let dir=dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
        let rx=cx.prompt_for_new_path(&dir,Some(&name));
        cx.spawn(async move |this,cx| {
            let Ok(Ok(Some(dest)))=rx.await else {return};
            let saved=cx.background_executor().spawn(async move {pureoffice_core::pdf::write(&doc,&dest).map_err(|e|e.to_string())}).await;
            let _=this.update(cx,|v,cx| {v.note=Some(match saved {Ok(())=>crate::settings::tr("已导出讲义","Handout exported").into(),Err(e)=>crate::localized_format!("导出讲义失败：{}","Couldn't export the handout: {}",e).into()});cx.notify();});
        }).detach();
    }
}

pub(super) fn handout_items()->Vec<crate::ribbon::Item<SlidesView>> {
    let mut out:Vec<crate::ribbon::Item<SlidesView>>=[1usize,2,3,4,6,9].into_iter().map(|n|crate::ribbon::Item::text(crate::localized_format!("讲义：每页 {} 张幻灯片{}","Handout: {} slides per page{}",n,if n==3 {crate::settings::tr("（带备注线）"," (with lines)")} else {""}),Some("print"),move |v:&mut SlidesView,w,cx|v.export_handout(Handout::Slides(n),w,cx))).collect();
    out.push(crate::ribbon::Item::new("备注页","Notes pages",Some("print"),|v:&mut SlidesView,w,cx|v.export_handout(Handout::Notes,w,cx)));
    out
}

#[cfg(test)]
mod tests {
    use super::{Handout,handout_doc};
    use pureoffice_core::pdf::Item;
    use pureoffice_slides::Presentation;

    fn deck(n:usize)->Presentation {
        let mut p=Presentation::new();for i in 1..n {p.add_slide(Some(i-1),None);}
        for (i,s) in p.slides.iter_mut().enumerate() {let mut b=pureoffice_slides::Shape::new(9,"T","rect",(914400,914400,4572000,914400));b.text=Some(pureoffice_slides::TextBody {paras:vec![pureoffice_slides::Para {runs:vec![pureoffice_slides::Run {text:format!("Slide{}",i+1),..Default::default()}],def_size:24.,..Default::default()}],scale:1.,..Default::default()});s.shapes=vec![b];s.dirty=true;}
        p
    }
    fn count(items:&[Item],f:&dyn Fn(&Item)->bool)->usize {items.iter().map(|i|usize::from(f(i))+match i {Item::Transform {items,..}|Item::Clip {items,..}|Item::Opacity {items,..}=>count(items,f),_=>0}).sum()}

    #[test]
    fn handouts_put_n_slides_on_each_a4_page() {
        let p=deck(7);
        for (n,pages) in [(1,7),(2,4),(3,3),(4,2),(6,2),(9,1)] {
            let doc=handout_doc(&p,Handout::Slides(n));
            assert_eq!((doc.pages.len(),doc.w.round(),doc.h.round()),(pages,595.,842.),"{n} per page");
            let first=&doc.pages[0].items;
            assert_eq!(count(first,&|i|matches!(i,Item::Transform {matrix,..} if matrix[1]==0.&&matrix[0]<1.)),n.min(7),"slides on the first page");
            assert_eq!(count(first,&|i|matches!(i,Item::Line {..}))>0,n==3,"lines only on the 3-up handout");
        }
        // The PDF carries every slide's text.
        let bytes=pureoffice_core::pdf::render(&handout_doc(&p,Handout::Slides(6))).unwrap();
        let pdf=pureoffice_pdf::Pdf::open(bytes).unwrap();assert_eq!(pdf.len(),2);
        let text=pdf.text(0);for i in 1..=6 {assert!(text.contains(&format!("Slide{i}")),"{text}");}
    }

    /// 竖版幻灯片: the slide is bounded by the page's height too, so its notes
    /// stay on the page; landscape decks keep the page's full width.
    #[test]
    fn notes_pages_leave_room_for_the_notes() {
        fn texts(items:&[Item])->Vec<(f32,f32,String)> {items.iter().filter_map(|i|if let Item::Text {y,line,spans,..}=i {Some((*y,*line,spans.iter().map(|s|s.text.as_str()).collect()))} else {None}).collect()}
        let slide=|items:&[Item]|items.iter().find_map(|i|if let Item::Transform {matrix,..}=i {Some(*matrix)} else {None}).unwrap();
        for (w,h,k,left) in [(960.,540.,511.28/960.,42.),(720.,540.,511.28/720.,42.),(540.,960.,0.4101,(595.28-540.*0.4101)/2.)] {
            let mut p=deck(1);p.size=((w*12700.) as i64,(h*12700.) as i64);p.slides[0].notes="Remember the demo".into();
            let doc=handout_doc(&p,Handout::Notes);assert_eq!(doc.pages.len(),1);
            let items=&doc.pages[0].items;let m=slide(items);
            assert!((m[0]-k).abs()<0.001&&(m[4]-left).abs()<0.5&&m[5]==42.,"{w}×{h}: {m:?}");
            let note=texts(items).into_iter().find(|t|t.2.contains("Remember")).unwrap();
            assert!(note.0>=42.+h*m[3]&&note.0+note.1<842.-42.,"{w}×{h}: {note:?}");
        }
        // Long notes go on on the next page, none lost or off the page.
        let mut p=deck(2);p.size=(540*12700,960*12700);p.slides[0].notes=(1..=90).map(|i|format!("Line{i}.")).collect::<Vec<_>>().join("\n");
        let doc=handout_doc(&p,Handout::Notes);assert_eq!(doc.pages.len(),4);
        let all:Vec<_>=doc.pages.iter().flat_map(|p|texts(&p.items)).filter(|t|t.2.starts_with("Line")).collect();
        assert_eq!(all.iter().map(|t|t.2.clone()).collect::<Vec<_>>(),(1..=90).map(|i|format!("Line{i}.")).collect::<Vec<_>>());
        assert!(all.iter().all(|t|t.0>=42.&&t.0+t.1<=842.-42.-18.+0.5),"{all:?}");
    }

    #[test]
    fn notes_pages_print_each_slide_with_its_notes() {
        let mut p=deck(2);p.slides[0].notes="Remember the demo\nSecond line".into();
        let doc=handout_doc(&p,Handout::Notes);assert_eq!(doc.pages.len(),2);
        let pdf=pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).unwrap()).unwrap();
        let t=pdf.text(0);assert!(t.contains("Slide1")&&t.contains("Remember the demo")&&t.contains("Second line"),"{t}");
        assert!(!pdf.text(1).contains("Remember"));
    }
}
