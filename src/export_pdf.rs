//! 导出为 PDF for the spreadsheet and presentation components: each turns
//! its model into the same paint ops the writer uses (`pureoffice_core::pdf`),
//! rendered by Quartz on macOS and krilla elsewhere.

use gpui::*;
use std::path::{Path, PathBuf};
use pureoffice_core::palette::Rgba;
use pureoffice_core::pdf::{Item, PagePaint, PdfAlign, PdfDoc, Span};
use pureoffice_sheet::Workbook;
use pureoffice_slides::{EMU_PER_PT, Kind, Presentation};
use crate::sheet::borders::{self, BorderRect, BorderSide};
use crate::sheet::{spill, text};

fn rgba(c: u32) -> Rgba {
    Rgba { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8, a: 1. }
}

const INK: u32 = 0x202020;

fn span(text: String, size: f32, bold: bool, italic: bool, underline: bool, color: u32) -> Span {
    Span { text, font: String::new(), size, bold, italic, color: rgba(color), bg: None, underline, strike: false }
}

/// Break `text` into lines no wider than `w` (approximate advances: CJK a
/// full em, other characters about half).
fn wrap(text: &str, size: f32, w: f32) -> Vec<String> {
    let mut lines = vec![];
    let mut cur = String::new();
    let mut cw = 0.;
    for ch in text.chars() {
        let adv = if (ch as u32) < 0x2E80 { size * 0.55 } else { size };
        if cw + adv > w && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            cw = 0.;
        }
        cur.push(ch);
        cw += adv;
    }
    lines.push(cur);
    lines
}

fn diagram_items(d: &pureoffice_slides::smartart::SmartArt, x: f32, y: f32, w: f32, h: f32) -> Vec<Item> {
    use crate::theme::craft;
    use pureoffice_slides::smartart::Style;
    let mut out=vec![]; let frames=d.boxes();
    for path in d.connector_paths() {
        for segment in path.windows(2){let (a,b)=(segment[0],segment[1]);if a==b{continue;}out.push(Item::Line { x0:x+a.0*w,y0:y+a.1*h,x1:x+b.0*w,y1:y+b.1*h,color:rgba(d.color(0).unwrap_or(craft::B500)),width:2. });}
    }
    for (i,(node,(nx,ny,nw,nh))) in d.nodes.iter().zip(frames).enumerate() {
        let (nx,ny,nw,nh)=(x+nx*w,y+ny*h,nw*w,nh*h);
        let color=d.color(i); let line=color.unwrap_or(craft::B500); let ink=if d.style==Style::Outline {line} else if color.is_some() {craft::N00} else {INK};
        let shape=pureoffice_slides::geom::outline("roundRect",nw,nh).unwrap();
        if d.style==Style::Shadow { out.push(Item::Poly {pts:shape.pts.iter().map(|&(x,y)|(nx+x+2.,ny+y+2.)).collect(),closed:true,fill:Some(Rgba {r:0,g:0,b:0,a:0.18}),stroke:None,width:1.}); }
        out.push(Item::Poly {pts:shape.pts.iter().map(|&(x,y)|(nx+x,ny+y)).collect(),closed:true,fill:(d.style!=Style::Outline).then(||rgba(color.unwrap_or(craft::B100))),stroke:Some(rgba(line)),width:1.});
        let size=pureoffice_slides::smartart::SmartArt::font_size(w,nw,nh); let lines=wrap(&node.text,size,(nw-8.).max(1.));
        let top=ny+((nh-lines.len() as f32*size*1.2)/2.).max(0.);
        for (i,line) in lines.into_iter().enumerate() { out.push(Item::Text { x:nx+4.,y:top+i as f32*size*1.2,w:(nw-8.).max(1.),align:PdfAlign::Center,line:size*1.2,spans:vec![span(line,size,false,false,false,ink)] }); }
    }
    out
}

/// Every slide as one page the slide's size.
pub fn slides_doc(p: &Presentation) -> PdfDoc {
    let pt = |e: i64| e as f32 / EMU_PER_PT as f32;
    let (w, h) = (pt(p.size.0), pt(p.size.1));
    let pages = (0..p.slides.len())
        .map(|i| {
            let mut items = vec![Item::Rect { x: 0., y: 0., w, h, fill: Some(rgba(p.background(i))), stroke: None }];
            let mut shapes: Vec<&pureoffice_slides::Shape> = vec![];
            fn leaves<'a>(source: &'a [pureoffice_slides::Shape], out: &mut Vec<&'a pureoffice_slides::Shape>) {
                for s in source.iter().filter(|s| !s.hidden) { if s.kind==Kind::Group { leaves(&s.children,out); } else { out.push(s); } }
            }
            let mut effective=p.background_picture(i).into_iter().chain(p.inherited_shapes(i)).collect::<Vec<_>>();
            fn final_shapes(source:&[pureoffice_slides::Shape],animations:&pureoffice_slides::animation::Animations)->Vec<pureoffice_slides::Shape> {source.iter().filter(|s|animations.final_visible(s.id)).map(|s| {let mut s=s.clone();s.children=final_shapes(&s.children,animations);s}).collect()}
            effective.extend(final_shapes(&p.slides[i].shapes,&p.slides[i].animations));leaves(&effective,&mut shapes);
            for s in shapes {
                let (x, y, sw, sh) = (pt(s.x), pt(s.y), pt(s.w), pt(s.h));
                match s.kind {
                    Kind::Chart => {
                        if let Some(chart)=&s.chart { items.extend(crate::charts::pdf_items_with_axes(chart,x,y,sw,sh,s.chart_has_explicit_axes)); }
                        continue;
                    }
                    Kind::SmartArt => {
                        if let Some(d)=&s.smart_art { items.extend(diagram_items(d,x,y,sw,sh)); }
                        continue;
                    }
                    Kind::Picture => {
                        if let Some(b) = s.image.as_deref().and_then(|part| p.media(part)) {
                            items.push(Item::Picture { bytes: b.to_vec(), x, y, w: sw, h: sh, crop: s.picture_crop() });
                        }
                        continue;
                    }
                    Kind::Table => {
                        for (ri, row) in s.table.iter().enumerate() {
                            for (ci, cell) in row.iter().enumerate() {
                                let Some((cx,cy,cw,ch))=s.cell_rect(ri,ci) else {continue;};let (cx,cy,cw,ch)=(pt(cx),pt(cy),pt(cw),pt(ch));let st=s.cell_style(ri,ci);
                                items.push(Item::Rect {x:cx,y:cy,w:cw,h:ch,fill:st.fill.map(rgba),stroke:None});
                                items.push(Item::Clip {x:cx,y:cy,w:cw,h:ch,items:crate::slides::text::table_items(cell,cx,cy,cw,ch)});
                                for (i,b) in st.borders.into_iter().enumerate() {if let Some(b)=b {let (x0,y0,x1,y1)=match i {0=>(cx,cy,cx,cy+ch),1=>(cx,cy,cx+cw,cy),2=>(cx+cw,cy,cx+cw,cy+ch),_=>(cx,cy+ch,cx+cw,cy+ch)};items.push(Item::Line {x0,y0,x1,y1,color:rgba(b.color),width:b.width});}}
                            }
                        }
                        continue;
                    }
                    _ => {}
                }
                let margins=s.text_margins.map(pt);
                let shadow_text=s.shadow.and(s.text.as_ref()).and_then(|t|crate::slides::text::preview_with_insets(t,sw,sh,s.rot,1.,margins));
                let shadow=pureoffice_slides::shadow::layer(s,sw,sh,shadow_text.as_ref().map(|t|&t.alpha));
                let shadow_item=|layer:&pureoffice_slides::paint::Layer|Item::Image {bytes:layer.png.as_ref().clone(),x:x+layer.x,y:y+layer.y,w:layer.w,h:layer.h,crop:None};
                let inner=s.shadow.is_some_and(|s|s.inner);
                if !inner&&let Some(layer)=&shadow {items.push(shadow_item(layer));}
                let body=if s.shadow.is_some() {pureoffice_slides::shadow::body(s,sw,sh)} else {pureoffice_slides::paint::gradient(s,sw,sh)};
                if let Some(layer)=body {
                    items.push(Item::Image {bytes:layer.png.as_ref().clone(),x:x+layer.x,y:y+layer.y,w:layer.w,h:layer.h,crop:None});
                } else if let Some(g) = &s.freeform {
                    let outlines = g.outlines(sw, sh);
                    let arrow_at = outlines.iter().rposition(|p| p.stroke);
                    for (i, p) in outlines.into_iter().enumerate() {
                        let o = pureoffice_slides::geom::transform(&p.outline, sw, sh, s.rot, s.flip_h, s.flip_v);
                        let pts: Vec<(f32, f32)> = o.pts.iter().map(|&(px_, py)| (x + px_, y + py)).collect();
                        let width = s.line.map(|l| l.1).unwrap_or(0.75);
                        if s.arrow && p.stroke && Some(i) == arrow_at && pts.len() >= 2 && let Some((c, _)) = s.line {
                            let (a, b) = (pts[pts.len() - 2], pts[pts.len() - 1]);
                            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                            let len = (dx * dx + dy * dy).sqrt().max(0.01);
                            let (ux, uy, z) = (dx / len, dy / len, (width * 3.).max(5.));
                            let base = (b.0 - ux * z, b.1 - uy * z);
                            items.push(Item::Poly { pts: vec![b, (base.0 - uy * z / 2., base.1 + ux * z / 2.), (base.0 + uy * z / 2., base.1 - ux * z / 2.)], closed: true, fill: Some(rgba(c)), stroke: None, width: 0. });
                        }
                        items.push(Item::Poly {
                            pts,
                            closed: o.closed,
                            fill: p.fill.then(|| s.fill.map(rgba)).flatten(),
                            stroke: p.stroke.then(|| s.line.map(|l| rgba(l.0))).flatten(),
                            width,
                        });
                    }
                } else {
                    let boxy = s.geom == "rect" || s.geom == "custom";
                    let outline = (!boxy || s.rot != 0. || s.flip_h || s.flip_v).then(|| pureoffice_slides::geom::outline(if s.geom == "custom" { "rect" } else { &s.geom }, sw, sh)).flatten();
                    if let Some(o) = outline {
                        let o = pureoffice_slides::geom::transform(&o, sw, sh, s.rot, s.flip_h, s.flip_v);
                        let pts: Vec<(f32, f32)> = o.pts.iter().map(|&(px_, py)| (x + px_, y + py)).collect();
                        let width = s.line.map(|l| l.1).unwrap_or(0.75);
                        if s.arrow && pts.len() >= 2 && let Some((c, _)) = s.line {
                            let (a, b) = (pts[pts.len() - 2], pts[pts.len() - 1]);
                            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                            let len = (dx * dx + dy * dy).sqrt().max(0.01);
                            let (ux, uy, z) = (dx / len, dy / len, (width * 3.).max(5.));
                            let base = (b.0 - ux * z, b.1 - uy * z);
                            items.push(Item::Poly { pts: vec![b, (base.0 - uy * z / 2., base.1 + ux * z / 2.), (base.0 + uy * z / 2., base.1 - ux * z / 2.)], closed: true, fill: Some(rgba(c)), stroke: None, width: 0. });
                        }
                        items.push(Item::Poly { pts, closed: o.closed, fill: s.fill.map(rgba), stroke: s.line.map(|l| rgba(l.0)), width });
                    } else if s.fill.is_some() || s.line.is_some() {
                        items.push(Item::Rect { x, y, w: sw, h: sh, fill: s.fill.map(rgba), stroke: s.line.map(|l| rgba(l.0)) });
                    }
                }
                let Some(t) = &s.text else {if inner&&let Some(layer)=&shadow {items.push(shadow_item(layer));}continue};
                if s.rot.rem_euclid(360.).abs()>0.01||s.shadow.is_some() {
                    items.push(Item::Transform {matrix:crate::slides::text::rotation(s.rot,x+sw/2.,y+sh/2.),items:crate::slides::text::items_with_insets(t,x,y,sw,sh,margins)});
                } else {items.extend(crate::slides::text::lines_with_insets(t,x,y,sw,sh,margins));}
                if inner&&let Some(layer)=&shadow {items.push(shadow_item(layer));}
            }
            PagePaint { items,size:None }
        })
        .collect();
    PdfDoc { w, h, scale: 1., pages }
}

#[derive(Clone, Copy)]
struct SheetPaint { scale:f32, viewport:(f32,f32), origin:(f32,f32) }

fn sheet_borders(wb:&Workbook,b:&pureoffice_sheet::calc::types::Border,rect:BorderRect,mask:[bool;4],diagonals:bool,paint:SheetPaint) -> Vec<Item> {
    let s=paint.scale;
    let rect=BorderRect {left:rect.left/s,top:rect.top/s,width:rect.width/s,height:rect.height/s};
    let line=|seg:borders::Segment|Item::Line {x0:paint.origin.0+seg.from.0*s,y0:paint.origin.1+seg.from.1*s,x1:paint.origin.0+seg.to.0*s,y1:paint.origin.1+seg.to.1*s,color:rgba(seg.color),width:seg.width*s};
    let mut out=vec![];
    for ((side,item),enabled) in [(BorderSide::Top,&b.top),(BorderSide::Bottom,&b.bottom),(BorderSide::Left,&b.left),(BorderSide::Right,&b.right)].into_iter().zip(mask) {
        if enabled && let Some(item)=item {
            let color=borders::color(&wb.model.resolve_color(&item.color)).unwrap_or(0);
            out.extend(borders::edge(side,rect,&item.style,color,1.,(paint.viewport.0/s,paint.viewport.1/s)).into_iter().map(line));
        }
    }
    if diagonals && let Some(item)=&b.diagonal {
        let color=borders::color(&wb.model.resolve_color(&item.color)).unwrap_or(0);
        let mut items=vec![];
        for up in [false,true] {
            if if up {b.diagonal_up} else {b.diagonal_down} {
                let clip=BorderRect {left:0.,top:0.,width:paint.viewport.0/s,height:paint.viewport.1/s};
                items.extend(borders::diagonal(rect,up,&item.style,color,1.,Some(clip)).into_iter().map(line));
            }
        }
        if !items.is_empty() {out.push(Item::Clip {x:paint.origin.0+rect.left*s,y:paint.origin.1+rect.top*s,w:rect.width*s,h:rect.height*s,items});}
    }
    out
}

fn sheet_text_lines(run:&Span,w:f32,wrap:bool) -> Vec<String> {
    text::lines(&run.text,w,wrap,|s|pureoffice_core::pdf::text_width(&[Span {text:s.into(),..run.clone()}]))
}

fn sheet_text(run:Span,alignment:Option<&pureoffice_sheet::calc::types::Alignment>,kind:Option<pureoffice_sheet::calc::types::CellType>,rect:BorderRect,scale:f32) -> Item {
    let align=match text::horizontal(alignment,kind) {
        text::Horizontal::Left=>PdfAlign::Left,text::Horizontal::Center=>PdfAlign::Center,text::Horizontal::Right=>PdfAlign::Right,
    };
    let unit=0.75*scale;let pad=3.*unit;let w=(rect.width-2.*pad).max(1.);let line=run.size+4.*unit;
    let lines=sheet_text_lines(&run,w,alignment.is_some_and(|a|a.wrap_text));
    let h=lines.len() as f32*line;
    let offset=text::block_top(alignment,rect.height,h,unit);
    let items=lines.into_iter().enumerate().filter_map(|(i,text)| {
        let y=rect.top+offset+i as f32*line;
        if text.is_empty()||y>=rect.top+rect.height||y+line<=rect.top {return None;}
        let span=Span {text,..run.clone()};let overflow=(pureoffice_core::pdf::text_width(std::slice::from_ref(&span))-w).max(0.);
        let x=rect.left+pad-match align {PdfAlign::Right=>overflow,PdfAlign::Center=>overflow/2.,_=>0.};
        Some(Item::Text {x,y,w,align,line,spans:vec![span]})
    }).collect();
    Item::Clip {x:rect.left,y:rect.top,w:rect.width,h:rect.height,items}
}

/// Paginated sheets with cell text, fills, borders, merges and chart anchors.
pub fn sheet_doc(wb: &Workbook) -> PdfDoc {
    let m = &wb.model;
    let mut pages = vec![];
    let (date,time)=pureoffice_sheet::printing::now_strings();
    let file=wb.model.get_name();
    for (si, name) in wb.sheet_names().iter().enumerate() {
        let sheet = si as u32;
        // Used range, merges, 迷你图 cells and floating objects all print.
        let (rows, cols) = wb.printed_extent(sheet);
        let merges=m.get_merged_cells(sheet).unwrap_or_default();
        // Text running on over empty cells prints there too, on columns past the used ones as well.
        let measure=|s:&pureoffice_sheet::calc::types::Style,bold:bool,t:&str|pureoffice_core::pdf::text_width(&[Span {font:text::font_family(&s.font.name).into(),..span(t.into(),text::font_px(s.font.sz),s.font.b||bold,s.font.i,false,INK)}]);
        let cols=spill::reach(wb,sheet,cols,&measure);
        let spills:std::collections::HashMap<i32,Vec<spill::Spill>>=(1..=rows).filter_map(|r|{let s=spill::row_spills(wb,sheet,r,&merges,(1,16_384),1.,&|c|spill::column_width(wb,sheet,c),&|c|spill::shown(wb,sheet,r,c),&measure);(!s.is_empty()).then_some((r,s))}).collect();
        let setup=wb.print.get(name).cloned().unwrap_or_default();
        let charts:Vec<_>=wb.charts.iter().filter(|c|&c.sheet==name).filter_map(|c|wb.chart_rect(c).map(|r|(c,r))).collect();
        let drawings:Vec<_>=wb.x.drawings.iter().filter(|d|&d.sheet==name).filter_map(|d|wb.drawing_rect(d).map(|r|(d,r))).collect();
        let layout=wb.layout(sheet,rows,cols);
        let (pw,ph)=layout.paper; let [left,right,top,bottom,head_y,foot_y]=layout.margins; let heading=layout.heading; let scale=layout.scale;
        let (aw,ah)=((pw-left-right-heading).max(1.),(ph-top-bottom-heading).max(1.));
        let widths:Vec<f32>=layout.widths.iter().map(|w|w*scale).collect(); let heights:Vec<f32>=layout.heights.iter().map(|h|h*scale).collect();
        let prefix=|values:&[f32]| { let mut out=vec![0.]; for v in values { out.push(out.last().copied().unwrap_or(0.)+v); } out };
        let xs=prefix(&widths); let ys=prefix(&heights);
        let hf=wb.header_footer(sheet);
        let count=layout.pages.len();
        // A cell's text at its place on the page; `over` is the part of a run-on
        // one that shows: where it starts from the cell's left edge, and its width.
        let cell_text=|row:i32,col:i32,st:&pureoffice_sheet::calc::types::Style,tp:&pureoffice_sheet::tables::TablePaint,rect:BorderRect,at:(f32,f32),s:f32,over:Option<(f32,f32)>| {
            // 显示公式 prints the formulas (hidden ones on a protected sheet stay hidden).
            let (text,formula)=spill::shown(wb,sheet,row,col);
            if text.is_empty() {return None;}
            let own=borders::color(&m.resolve_color(&st.font.color)).filter(|c|*c!=0||tp.color.is_some());
            let color=wb.table_text(tp,&st.font.color).or(own).unwrap_or(INK);
            let text=if over.is_some() {text::single_line(text)} else {text};
            let text_span=Span {font:text::font_family(&st.font.name).into(),strike:st.font.strike,..span(text,text::font_px(st.font.sz),st.font.b||tp.bold,st.font.i,st.font.u,color)};
            let local=BorderRect {left:0.,top:0.,width:rect.width/s,height:rect.height/s};
            let mut item=sheet_text(text_span,st.alignment.as_ref(),if formula {Some(pureoffice_sheet::calc::types::CellType::Text)} else {m.get_cell_type(sheet,row,col).ok()},local,1./0.75);
            if let (Item::Clip {x,w,..},Some(o))=(&mut item,over) {(*x,*w)=o;}
            Some(Item::Transform {matrix:[s,0.,0.,s,at.0,at.1],items:vec![item]})
        };
        for (number,page) in layout.pages.iter().enumerate() {
            // Each axis: (index 0-based, page offset, size, segment start 0-based, segment offset).
            let axis=|rows:bool,(a,b):(i32,i32)| {
                let sizes=if rows {&heights} else {&widths}; let pre=if rows {&ys} else {&xs};
                let mut out=vec![]; let mut off=0.;
                for (s,e) in layout.titles_before(rows,a).into_iter().chain([(a,b)]) {
                    let (s0,seg_off)=((s-1) as usize,off);
                    for i in s0..e as usize { out.push((i,seg_off+pre[i]-pre[s0],sizes[i],s0,seg_off)); }
                    off+=pre[e as usize]-pre[s0];
                }
                out
            };
            let (row_list,col_list)=(axis(true,page.rows),axis(false,page.cols));
            let (c0,c1,r0,r1)=((page.cols.0-1) as usize,page.cols.1 as usize,(page.rows.0-1) as usize,page.rows.1 as usize);
            let tw=col_list.iter().map(|c|c.2).sum::<f32>(); let th=row_list.iter().map(|r|r.2).sum::<f32>();
            // Where the body (not the repeated titles) starts on the page.
            let (bx,by)=(col_list.iter().find(|c|c.0==c0).map_or(0.,|c|c.1),row_list.iter().find(|r|r.0==r0).map_or(0.,|r|r.1));
            let mut items = vec![];
            let mut cell_items=vec![]; let mut border_items=vec![];
            let mut painted_merges=std::collections::HashSet::new();
            // The runs of columns side by side: the repeated titles and the body.
            let mut runs:Vec<(usize,usize,usize,f32)>=vec![];
            for c in &col_list {match runs.last_mut() {Some(r) if r.1+1==c.0&&r.2==c.3=>r.1=c.0,_=>runs.push((c.0,c.0,c.3,c.4))}}
            let ox=left+heading+if setup.h_center { (aw-tw).max(0.)/2. } else { 0. };
            let oy=top+heading+if setup.v_center { (ah-th).max(0.)/2. } else { 0. };
            if setup.headings {
                for &(c,x,w,_,_) in &col_list { items.push(Item::Text { x:ox+x,y:oy-heading,w,align:PdfAlign::Center,line:heading,spans:vec![span(pureoffice_sheet::column_name(c as i32+1),10.,false,false,false,INK)] }); }
            }
            for &(r,ry,rh,rs,rso) in &row_list {
                if rh<=0. { continue; }
                let y=oy+ry;
                let row_spills=spills.get(&(r as i32+1)).map_or(&[][..],|s|s);
                if setup.headings { items.push(Item::Text { x:ox-heading,y,w:heading,align:PdfAlign::Right,line:rh,spans:vec![span((r+1).to_string(),10.,false,false,false,INK)] }); }
                for &(c,cx,cw,cs,cso) in &col_list {
                    if cw<=0. { continue; }
                    let x=ox+cx;
                    let (row, col) = (r as i32 + 1, c as i32 + 1);
                    let merge=merges.iter().find(|merge|row>=merge.row && row<=merge.last_row() && col>=merge.column && col<=merge.last_column());
                    let paint=SheetPaint {scale:0.75*scale,viewport:(tw.min(aw),th.min(ah)),origin:(ox,oy)};
                    let cell_rect=BorderRect {left:x-ox,top:y-oy,width:cw,height:rh};
                    if let Some(merge)=merge && (row,col)!=(merge.row,merge.column) {
                        let st=m.get_cell_style(sheet,row,col).unwrap_or_default();
                        border_items.extend(sheet_borders(wb,&st.border,cell_rect,[row==merge.row,row==merge.last_row(),col==merge.column,col==merge.last_column()],false,paint));
                    }
                    let (row,col,rect)=if let Some(merge)=merge {
                        if !painted_merges.insert((merge.row,merge.column)) { continue; }
                        let (mr,mc)=(merge.row as usize-1,merge.column as usize-1);
                        let (lc,lr)=((merge.last_column() as usize).min(xs.len()-1),(merge.last_row() as usize).min(ys.len()-1));
                        (merge.row,merge.column,BorderRect {left:cso+xs[mc]-xs[cs],top:rso+ys[mr]-ys[rs],width:xs[lc]-xs[mc],height:ys[lr]-ys[mr]})
                    } else {(row,col,cell_rect)};
                    let (px,py)=(ox+rect.left,oy+rect.top);
                    if setup.grid {
                        // Text running on hides the lines it crosses.
                        let (l,r)=(row_spills.iter().any(|s|s.crosses(col-1)),row_spills.iter().any(|s|s.crosses(col)));
                        let color=rgba(crate::theme::craft::N300);let (x1,y1)=(px+rect.width,py+rect.height);
                        if !l&&!r {cell_items.push(Item::Rect {x:px,y:py,w:rect.width,h:rect.height,fill:None,stroke:Some(color)});}
                        else {cell_items.extend([(px,py,x1,py,true),(px,y1,x1,y1,true),(px,py,px,y1,!l),(x1,py,x1,y1,!r)].into_iter().filter(|e|e.4).map(|(x0,y0,x1,y1,_)|Item::Line {x0,y0,x1,y1,color,width:1.}));}
                    }
                    let st=m.get_extended_cell_style(sheet,row,col).map(|e|e.style).unwrap_or_default();
                    // 表格 styles: under the cell's own fill, font color and borders.
                    let tp=wb.table_paint(sheet,row,col).unwrap_or_default();
                    if let Some(color)=borders::color(&m.resolve_color(&st.fill.color)).or(tp.fill) {cell_items.push(Item::Rect {x:px,y:py,w:rect.width,h:rect.height,fill:Some(rgba(color)),stroke:None});}
                    if tp.top.is_some()||tp.bottom.is_some() {
                        let line=|l:Option<(u32,bool)>|l.map(|(c,double)|pureoffice_sheet::calc::types::BorderItem {style:if double {pureoffice_sheet::calc::types::BorderStyle::Double} else {pureoffice_sheet::calc::types::BorderStyle::Thin},color:pureoffice_sheet::calc::types::Color::Rgb(format!("#{c:06X}"))});
                        let b=pureoffice_sheet::calc::types::Border {top:line(tp.top),bottom:line(tp.bottom),..Default::default()};
                        border_items.extend(sheet_borders(wb,&b,rect,[true;4],true,paint));
                    }
                    border_items.extend(sheet_borders(wb,&st.border,rect,[true;4],true,paint));
                    // 迷你图 inside the cell.
                    if let Some(marks)=wb.spark_marks(sheet,row,col) {
                        let (bx,by,bw,bh)=(px+2.,py+2.,(rect.width-4.).max(1.),(rect.height-4.).max(1.));
                        for mk in marks { cell_items.push(match mk {
                            pureoffice_sheet::sparklines::SparkMark::Line(pts,c)=>Item::Poly {pts:pts.into_iter().map(|(x,y)|(bx+x*bw,by+y*bh)).collect(),closed:false,fill:None,stroke:Some(rgba(c)),width:1.},
                            pureoffice_sheet::sparklines::SparkMark::Bar(x,y,w,h,c)=>Item::Rect {x:bx+x*bw,y:by+y*bh,w:w*bw,h:(h*bh).max(0.75),fill:Some(rgba(c)),stroke:None},
                            pureoffice_sheet::sparklines::SparkMark::Dot(x,y,c)=>Item::Rect {x:bx+x*bw-1.5,y:by+y*bh-1.5,w:3.,h:3.,fill:Some(rgba(c)),stroke:None},
                        }); }
                    }
                    if !row_spills.iter().any(|s|s.col==col) {cell_items.extend(cell_text(row,col,&st,&tp,rect,(px,py),paint.scale,None));}
                }
                // Over the cells beside it, on every page it reaches.
                for sp in row_spills {
                    let (row,c)=(r as i32+1,sp.col as usize-1);
                    let st=m.get_extended_cell_style(sheet,row,sp.col).map(|e|e.style).unwrap_or_default();let tp=wb.table_paint(sheet,row,sp.col).unwrap_or_default();
                    for &(a,b,cs,cso) in &runs {
                        let (first,last)=((sp.first as usize-1).max(a),(sp.last as usize-1).min(b));
                        if first>last||c+1>=xs.len() {continue;}
                        let s=0.75*scale;let left=cso+xs[c]-xs[cs];
                        let rect=BorderRect {left,top:ry,width:widths[c],height:rh};
                        cell_items.extend(cell_text(row,sp.col,&st,&tp,rect,(ox+left,oy+ry),s,Some(((xs[first]-xs[c])/s,(xs[last+1]-xs[first])/s))));
                    }
                }
            }
            if !border_items.is_empty() {cell_items.push(Item::Clip {x:ox,y:oy,w:tw.min(aw),h:th.min(ah),items:border_items});}
            if !merges.is_empty() || tw>aw || th>ah {items.push(Item::Clip {x:ox,y:oy,w:tw.min(aw),h:th.min(ah),items:cell_items});}
            else {items.extend(cell_items);}
            // Floating objects sit on the body, clipped off the titles.
            let (bw,bh)=((tw-bx).min(aw-bx).max(0.),(th-by).min(ah-by).max(0.));
            let place=|r:&pureoffice_sheet::ChartRect| { let s=0.75*scale; let (x,y,w,h)=(r.x as f32*s,r.y as f32*s,r.width as f32*s,r.height as f32*s); (x+w<xs[c0] || x>xs[c1] || y+h<ys[r0] || y>ys[r1]).then_some(()).map_or(Some((ox+bx+x-xs[c0],oy+by+y-ys[r0],w,h,s)),|_|None) };
            for (d,r) in &drawings {
                let Some((x,y,w,h,s))=place(r) else { continue };
                items.push(Item::Clip { x:ox+bx,y:oy+by,w:bw,h:bh,items:crate::sheet::print::drawing_items(d,x,y,w,h,s) });
            }
            for (chart,r) in &charts {
                let Some((x,y,w,h,_))=place(r) else { continue };
                if x+w<=ox+bx || x>=ox+bx+(xs[c1]-xs[c0]) || y+h<=oy+by || y>=oy+by+(ys[r1]-ys[r0]) { continue; }
                let mut drawing=vec![Item::Rect { x,y,w,h,fill:Some(rgba(0xFFFFFF)),stroke:None }];
                drawing.extend(crate::charts::pdf_items(&chart.chart,x,y,w,h));
                items.push(Item::Clip { x:ox+bx,y:oy+by,w:bw,h:bh,items:drawing });
            }
            items.extend(crate::sheet::print::header_footer_items(&hf,&pureoffice_sheet::printing::HfContext {page:number+1,pages:count,sheet:name,file:&file,date:&date,time:&time},(pw,ph),left,right,head_y,foot_y));
            pages.push(PagePaint { items,size:Some((pw,ph)) });
        }
        for chart in wb.charts.iter().filter(|c|&c.sheet==name && wb.chart_rect(c).is_none()) {
            let w=pw-left-right; let h=(w*0.6).min(ph-top-bottom);
            let mut items=crate::charts::pdf_items(&chart.chart,left,top+24.,w,(h-24.).max(1.));
            items.insert(0,Item::Text { x:left,y:top,w,align:PdfAlign::Left,line:18.,spans:vec![span("Unsupported chart anchor: shown separately / 图表位置无法解析，单独输出".into(),10.,false,false,false,INK)] });
            pages.push(PagePaint { items,size:Some((pw,ph)) });
        }
    }
    if pages.is_empty() {
        pages.push(PagePaint::default());
    }
    let (w,h)=pages[0].size.unwrap_or((595.,842.));
    PdfDoc { w,h,scale:1.,pages }
}

/// Ask where to save `name` and write `doc` there. `done` gets what to tell the user, if they chose
/// a file; `source` is the file being edited, which is never replaced.
pub fn save<V: 'static>(name: String, source: Option<PathBuf>, doc: PdfDoc, window: &mut Window, cx: &mut Context<V>, done: impl FnOnce(&mut V, SharedString) + 'static) {
    let rx = crate::transfer::save_path(&name, cx);
    cx.spawn_in(window, async move |this, cx| {
        let Some(path) = rx.await else { return };
        let told = if replaces(source.as_deref(), &path) {
            KEEPS_SOURCE.into()
        } else {
            match pureoffice_core::pdf::render(&doc).map_err(|e| e.to_string()).and_then(|bytes| crate::store::write_atomic(&path, &bytes).map_err(|e| e.to_string())) {
                Ok(()) => "PDF 已导出 / PDF exported".into(),
                Err(e) => crate::localized_format!("PDF 导出失败：{}", "PDF export failed: {}", e).into(),
            }
        };
        this.update(cx, |v, cx| { done(v, told); cx.notify(); }).ok();
    })
    .detach();
}

pub(crate) const KEEPS_SOURCE: &str = "不能用 PDF 覆盖正在编辑的文件，请换一个文件名 / The PDF cannot replace the file being edited: choose another name";

/// Whether writing to `path` would replace the file being edited.
pub(crate) fn replaces(source: Option<&Path>, path: &Path) -> bool { source.is_some_and(|source| crate::store::same_path(source, path)) }

#[cfg(test)]
mod tests {
    /// 导出为 PDF says how it went, and leaves the file being edited and one it cannot replace alone.
    #[gpui::test]
    fn exporting_says_whether_the_pdf_was_written(cx: &mut gpui::TestAppContext) {
        use crate::office::{DocCommand, DocOpen, DocView};
        fn check<V: DocView>(source: Vec<u8>, ext: &str, cx: &mut gpui::TestAppContext) {
            let dir = std::env::temp_dir().join(format!("pureoffice-pdf-export-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(dir.join("folder.pdf")).unwrap();
            let path = dir.join(format!("a.{ext}"));
            std::fs::write(&path, &source).unwrap();
            let (view, cx) = cx.add_window_view(|w, cx| V::open(&DocOpen::File(path.clone()), w, cx));
            let mut export = |to: Option<PathBuf>| {
                view.update_in(cx, |v, w, cx| v.command(DocCommand::ExportPdf, w, cx));
                cx.run_until_parked();
                cx.simulate_new_path_selection(|_| to);
                cx.run_until_parked();
                view.read_with(cx, |v, cx| v.status_items(cx).iter().find(|s| s.contains("PDF")).map(|s| s.to_string()))
            };
            assert_eq!(export(None), None, "cancelled: nothing to say");
            let failed = export(Some(dir.join("folder.pdf"))).unwrap();
            assert!(failed.contains("失败") || failed.contains("failed"), "{failed}");
            assert_eq!(export(Some(dir.join("folder.pdf/../").join(path.file_name().unwrap()))).unwrap(), super::KEEPS_SOURCE);
            assert_eq!(std::fs::read(&path).unwrap(), source);
            assert!(export(Some(dir.join("a.pdf"))).unwrap().contains("PDF 已导出"));
            assert!(std::fs::read(dir.join("a.pdf")).unwrap().starts_with(b"%PDF"));
            std::fs::remove_dir_all(dir).unwrap();
        }
        use std::path::PathBuf;
        check::<crate::sheet::SheetView>(super::Workbook::new("a").save(pureoffice_opc::FileKind::Xlsx).unwrap(), "xlsx", cx);
        check::<crate::slides::SlidesView>(super::Presentation::new().save().unwrap(), "pptx", cx);
    }

    #[test]
    fn explicit_margin_pdf_uses_rich_rotated_text_and_shadow_preview() {
        use pureoffice_slides::{Presentation,Shape,TextBody,Para,Run,ShadowSpec};
        use pureoffice_core::pdf::Item;
        let mut p=Presentation::new();p.slides[0].shapes.clear();let mut shape=Shape::new(88,"Margin text","rect",(1_270_000,1_270_000,2_286_000,1_524_000));shape.rot=27.;shape.text=Some(TextBody {scale:1.,paras:vec![Para {def_size:18.,runs:vec![Run {text:"serif ".into(),font:Some("Times New Roman".into()),size:Some(18.),..Default::default()},Run {text:"bold".into(),font:Some("Arial".into()),size:Some(22.),bold:true,..Default::default()}],..Default::default()}],..Default::default()});shape.text_margins=[254_000,127_000,76_200,50_800];shape.text_margins_explicit=true;shape.shadow=Some(ShadowSpec {blur:25_400,dist:12_700,dir:45.,..Default::default()});p.slides[0].shapes.push(shape);let doc=super::slides_doc(&p);let mut spans=Vec::new();let(mut rotated,mut images)=(false,0);fn walk(items:&[Item],spans:&mut Vec<pureoffice_core::pdf::Span>,rotated:&mut bool,images:&mut usize){for item in items{match item{Item::Text {spans:items,..}=>spans.extend(items.clone()),Item::Transform {items,..}=>{*rotated=true;walk(items,spans,rotated,images)},Item::Clip {items,..}=>walk(items,spans,rotated,images),Item::Image {..}=>*images+=1,_=>{}}}}walk(&doc.pages[0].items,&mut spans,&mut rotated,&mut images);assert!(rotated);assert!(images>=1);assert!(spans.iter().any(|s|s.font=="Times New Roman"&&!s.bold));assert!(spans.iter().any(|s|s.font=="Arial"&&s.bold));for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render]{let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();assert!(pdf.text(0).contains("serif"));assert!(pdf.text(0).contains("bold"));}
    }

    #[test]
    fn slide_animation_pdf_uses_final_visibility_in_both_exporters() {
        use pureoffice_slides::{Shape,TextBody,Para,Run,animation::{Animation,Effect}};
        let mut p=super::Presentation::new();p.slides[0].shapes.clear();
        for (id,label) in [(2,"FINALVISIBLE"),(3,"EXITREMOVED")] {let mut s=Shape::new(id,label,"rect",(1270000,1270000*id as i64,3810000,635000));s.fill=Some(if id==2 {0x00AA00}else{0xFF0000});s.text=Some(TextBody {scale:1.,paras:vec![Para {runs:vec![Run {text:label.into(),size:Some(18.),..Default::default()}],..Default::default()}],..Default::default()});p.slides[0].shapes.push(s);}
        let effects=vec![Animation::new(2,Effect::Fade,false),Animation::new(3,Effect::Fade,true)];let s=&mut *p.slides[0];s.animations.replace(effects,&s.shapes).unwrap();
        let doc=super::slides_doc(&p);
        for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] {let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();assert!(pdf.text(0).contains("FINALVISIBLE"));assert!(!pdf.text(0).contains("EXITREMOVED"));let bm=pdf.render(0,1.).unwrap();assert!(bm.rgba.as_chunks::<4>().0.iter().any(|p|p[0]<20&&p[1]>100&&p[2]<20));assert!(!bm.rgba.as_chunks::<4>().0.iter().any(|p|p[0]>220&&p[1]<20&&p[2]<20));}
    }
    #[test]
    fn edited_foreign_smartart_cached_text_reaches_pdf() {
        let mut p=Presentation::open(include_bytes!("../crates/slides/tests/fixtures/foreign-smartart-text.pptx")).unwrap();
        p.slides[0].shapes.iter_mut().find(|shape|shape.diagram_parts.is_some()).unwrap().set_foreign_smartart_text("Edited & text\nBeta\nGamma").unwrap();
        let doc=slides_doc(&p);
        for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] {
            let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();
            let extracted=pdf.text(0);
            let normalized=extracted.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(normalized.contains("Edited & text"),"{extracted:?}");
        }
    }
    #[test]
    #[ignore="writes headless caller comparison artifacts"]
    fn caller_scale_comparison_artifacts() {
        use pureoffice_core::pdf::PdfDoc;
        let out=std::path::PathBuf::from(std::env::var("PDF_CALLER_COMPARISON_OUT").unwrap());let raw=std::fs::read(std::env::var("PDF_CALLER_SHEET_INPUT").unwrap()).unwrap();let start=raw.windows(4).position(|b|b==b"PK\x03\x04").unwrap();let wb=Workbook::open(&raw[start..],pureoffice_opc::FileKind::Xlsx,"comparison").unwrap();let p=pureoffice_slides::ppt::import(&std::fs::read(std::env::var("PDF_CALLER_SLIDES_INPUT").unwrap()).unwrap()).unwrap();
        for (name,doc) in [("sheet",sheet_doc(&wb)),("slides",slides_doc(&p))] {for (backend,render) in [("native",pureoffice_core::pdf::render as fn(&PdfDoc)->std::io::Result<Vec<u8>>),("portable",pureoffice_core::pdf_portable::render)] {let bytes=render(&doc).unwrap();std::fs::write(out.join(format!("{name}-{backend}.pdf")),&bytes).unwrap();let pdf=pureoffice_pdf::Pdf::open(bytes).unwrap();let chars=pdf.chars(0);println!("{name} {backend} scale={} chars={chars:?}",doc.scale);let bitmap=pdf.render(0,2.).unwrap();image::save_buffer(out.join(format!("{name}-{backend}.png")),&bitmap.rgba,bitmap.width,bitmap.height,image::ColorType::Rgba8).unwrap();}}
    }

    use super::{EMU_PER_PT, Presentation, Workbook, diagram_items, rgba, sheet_doc, sheet_text, sheet_text_lines, slides_doc, span, BorderRect};
    use pureoffice_core::pdf::{Item, PdfAlign};

    #[test]
    fn caller_text_advance_to_geometry_matches_ui_units_in_both_exporters() {
        use pureoffice_core::{pdf,model::{Document,Marks}};
        use pureoffice_sheet::calc::types::Style;
        use pureoffice_slides::{Shape,TextBody,Para,Run};
        let text="Sheet556";let token="Sheet556|";let mut cases=vec![];
        for size in [0,11,12,40] {
            let mut wb=Workbook::new("proportions");wb.model.set_columns_width(0,1,1,300.).unwrap();wb.model.set_rows_height(0,1,1,100.).unwrap();wb.model.set_user_input(0,1,1,token).unwrap();
            let mut st=Style::default();st.font.name="Inter".into();st.font.sz=size;wb.model.set_selected_cell(1,1).unwrap();wb.model.on_paste_styles(&[vec![st]]).unwrap();
            let ui=pdf::Span {font:crate::sheet::text::font_family("Inter").into(),..span(text.into(),crate::sheet::text::font_px(size),false,false,false,0)};
            let expected=pdf::text_width(&[ui])/300.;for scale in [50,100,200] {wb.print.insert(wb.sheet_name(0).unwrap(),pureoffice_sheet::PageSetup {scale,..Default::default()});let doc=sheet_doc(&wb);assert!(sheet_items(&doc.pages[0].items).iter().any(|i|matches!(i,Item::Clip {w,..} if (*w-300.).abs()<0.01)));cases.push((format!("sheet-{size}-scale-{scale}"),doc,expected,225.*scale as f32/100.));}
        }
        for bold in [false,true] {
            let mut p=Presentation::new();let mut s=Shape::new(90,token,"rect",(0,0,p.size.0/2,p.size.1/2));s.text=Some(TextBody {paras:vec![Para {runs:vec![Run {text:token.into(),bold,..Default::default()}],def_size:40.,..Default::default()}],scale:1.,..Default::default()});p.slides[0].shapes=vec![s];
            let ui=pdf::Span {font:crate::theme::UI_FONT.into(),..span(text.into(),40.,bold,false,false,0)};let width=p.size.0 as f32/EMU_PER_PT as f32;let expected=pdf::text_width(&[ui])/width;cases.push((format!("slides-bold-{bold}"),slides_doc(&p),expected,width));
        }
        let mut core=crate::editor::core::Core::new(Document::default());core.sel=crate::editor::core::Selection::caret(crate::editor::core::Pos::new(core.doc.blocks[0].id,0));core.insert_text(token);core.select_all();core.apply_marks(|m|*m=Marks {font:Some("Arial".into()),size:Some(40.),..Default::default()});let mut setup=crate::page::PageSetup::default();setup.footer.page_number=false;
        let pages=crate::writer::layout::paginate(&core.doc,&setup,&mut |b,s,w|crate::writer::layout::para_lines(&b.text.text,s,w));let doc=crate::writer::pdf::build(&core.doc,&setup,&pages,&[]).unwrap();let ui=pdf::Span {font:"Arial".into(),..span(text.into(),40.*crate::page::PX_PER_PT,false,false,false,0)};let expected=pdf::text_width(&[ui])/(doc.w/doc.scale);let width=doc.w;cases.push(("writer".into(),doc,expected,width));
        for (name,doc,expected,width) in cases {for (backend,render) in [pdf::render,pureoffice_core::pdf_portable::render].into_iter().enumerate() {let q=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();let chars=q.chars(0);let start=chars.iter().position(|c|c.text=="S").unwrap();let glyphs=&chars[start..start+token.len()];assert_eq!(glyphs.iter().map(|c|c.text.as_str()).collect::<String>(),token);let advance=glyphs.last().unwrap().x-glyphs[0].x;let ratio=advance/width;let error=(ratio/expected-1.).abs();println!("PROPORTION {name} backend={backend} advance={advance:.5} geometry={width:.5} pdf={ratio:.6} ui={expected:.6} error={error:.6}");assert!(error<0.02,"{name} backend {backend}: {ratio} versus UI {expected}");let bitmap=q.render(0,2.).unwrap();assert!(bitmap.rgba.as_chunks::<4>().0.iter().any(|p|p[..3].iter().all(|c|*c<80)));}}
        assert_eq!(crate::sheet::text::font_px(-1),13.);assert_eq!(crate::sheet::text::font_family("missing"),crate::theme::UI_FONT);
    }
    use pureoffice_slides::{Gradient, Kind};
    use pureoffice_slides::freeform::{Geometry, Path, Segment};

    fn inked(bytes: Vec<u8>) -> (usize, usize) {
        let pdf = pureoffice_pdf::Pdf::open(bytes).unwrap();
        let bm = pdf.render(0, 1.).unwrap();
        (pdf.len(), bm.rgba.chunks(4).filter(|p| p[0] < 120 && p[1] < 120 && p[2] < 120).count())
    }

    fn sheet_items(items:&[Item]) -> Vec<&Item> {
        let mut out=vec![];
        for item in items {out.push(item); match item {Item::Clip {items,..}|Item::Transform {items,..}=>out.extend(sheet_items(items)),_=>{}}}
        out
    }

    fn text_box_for_label(items:&[Item],needle:&str)->Option<(f32,f32,f32)> {
        for item in items {
            match item {
                Item::Clip {w,items,..}=>{
                    for child in items {
                        if let Item::Text {w:text_width,spans,..}=child
                            && spans.iter().any(|span|span.text.contains(needle)) {
                            return Some((*w,*text_width,pureoffice_core::pdf::text_width(spans)));
                        }
                    }
                    if let Some(found)=text_box_for_label(items,needle) {return Some(found);}
                }
                Item::Transform {items,..}=>if let Some(found)=text_box_for_label(items,needle) {return Some(found);},
                _=>{}
            }
        }
        None
    }

    fn every_n_label_workbook(axis:&str)->Workbook {
        use pureoffice_sheet::pivot::{Aggregate,DateBounds,DateGrouping,DateUnit,PivotSpec,PivotValue};
        let mut wb=Workbook::new("Pivot labels");wb.fill(0,&[
            vec!["Date".into(),"Amount".into(),"Region".into()],
            vec!["45350".into(),"8".into(),axis.into()],
            vec!["45351".into(),"18".into(),axis.into()],
            vec!["45352".into(),"3".into(),axis.into()],
            vec!["45353".into(),"4".into(),axis.into()],
        ]).unwrap();
        wb.create_pivot(PivotSpec {source:wb.sheet_name(0).unwrap(),range:(1,1,5,3),rows:vec![0],columns:vec![2],values:vec![PivotValue {field:1,aggregate:Aggregate::Sum}],filters:vec![],date_group:Some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:Some(DateBounds::Days((45350,45353))),day_interval:2}),numeric_group:None,manual_groups:vec![],target:String::new()}).unwrap();wb
    }

    #[test]
    fn pivot_labels_fit_model_widths_and_keep_other_clips() {
        let axis="A very long column axis category";let label="2024-02-28 – 2024-02-29";let mut wb=every_n_label_workbook(axis);
        crate::sheet::text::fit_pivot_label_columns(&mut wb,0,|style,label|{
            let run=pureoffice_core::pdf::Span {font:crate::sheet::text::font_family(&style.font.name).into(),strike:style.font.strike,..super::span(label.into(),crate::sheet::text::font_px(style.font.sz),style.font.b,style.font.i,style.font.u,super::INK)};
            pureoffice_core::pdf::text_width(std::slice::from_ref(&run))
        });
        let target=wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap();
        let doc=sheet_doc(&wb);
        for needle in [label,axis] {
            let (clip_width,text_width,measured_width)=text_box_for_label(&doc.pages[target].items,needle).unwrap();
            assert!(measured_width<=text_width+0.01,"{needle}: measured {measured_width} exceeds text clip {text_width}");
            assert!((clip_width-text_width-6.).abs()<0.01);
        }
        let pdf=pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).unwrap()).unwrap();assert!(pdf.text(target).contains(label));assert!(pdf.text(target).contains(axis));

        let mut custom=every_n_label_workbook(axis);let target=custom.sheet_names().iter().position(|name|name==&custom.pivots[0].spec.target).unwrap() as u32;custom.model.set_columns_width(target,1,1,120.).unwrap();
        crate::sheet::text::fit_pivot_label_columns(&mut custom,0,|style,label|{
            let run=pureoffice_core::pdf::Span {font:crate::sheet::text::font_family(&style.font.name).into(),strike:style.font.strike,..super::span(label.into(),crate::sheet::text::font_px(style.font.sz),style.font.b,style.font.i,style.font.u,super::INK)};
            pureoffice_core::pdf::text_width(std::slice::from_ref(&run))
        });
        assert_eq!(custom.model.get_column_width(target,1).unwrap(),120.);

        let mut ordinary=Workbook::new("Ordinary sheet");ordinary.model.set_user_input(0,1,1,"'A long ordinary worksheet label").unwrap();ordinary.model.set_user_input(0,1,2,"x").unwrap();let doc=sheet_doc(&ordinary);
        let (clip_width,_,_)=text_box_for_label(&doc.pages[0].items,"A long ordinary worksheet label").unwrap();assert!((clip_width-90.).abs()<0.01);
    }
    #[test]
    fn datetime_pivot_full_iso_sentinel_and_axis_fit_pdf_model_clips() {
        use pureoffice_sheet::pivot::{datetime_serial_from_iso,Aggregate,DateBounds,DateGrouping,DateUnit,PivotSpec,PivotValue};
        let axis="A long datetime column axis title";let start=datetime_serial_from_iso("2024-02-29T00:00:00").unwrap();let end=datetime_serial_from_iso("2024-03-01T00:00:00").unwrap();let source=["2024-02-28T23:59:59","2024-02-29T00:00:00","2024-03-01T00:00:00"].map(|value|(datetime_serial_from_iso(value).unwrap() as f64/86_400.).to_string());let mut wb=Workbook::new("Date-time PDF labels");wb.fill(0,&[vec!["Date".into(),"Amount".into(),"Region".into()],vec![source[0].clone(),"8".into(),axis.into()],vec![source[1].clone(),"18".into(),axis.into()],vec![source[2].clone(),"3".into(),axis.into()]]).unwrap();wb.create_pivot(PivotSpec {source:wb.sheet_name(0).unwrap(),range:(1,1,4,3),rows:vec![0],columns:vec![2],values:vec![PivotValue {field:1,aggregate:Aggregate::Sum}],filters:vec![],date_group:Some(DateGrouping {field:0,units:vec![DateUnit::Seconds],bounds:Some(DateBounds::Seconds((start,end))),day_interval:1}),numeric_group:None,manual_groups:vec![],target:String::new()}).unwrap();
        let sentinel="<2024-02-29T00:00:00";crate::sheet::text::fit_pivot_label_columns(&mut wb,0,|style,label|{let run=pureoffice_core::pdf::Span {font:crate::sheet::text::font_family(&style.font.name).into(),strike:style.font.strike,..super::span(label.into(),crate::sheet::text::font_px(style.font.sz),style.font.b,style.font.i,style.font.u,super::INK)};pureoffice_core::pdf::text_width(std::slice::from_ref(&run))});let target=wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap();let doc=sheet_doc(&wb);for needle in [sentinel,axis] {let (clip_width,text_width,measured_width)=text_box_for_label(&doc.pages[target].items,needle).unwrap();assert!(measured_width<=text_width+0.01,"{needle}: measured {measured_width} exceeds clip {text_width}");assert!((clip_width-text_width-6.).abs()<0.01);}let pdf=pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).unwrap()).unwrap();assert!(pdf.text(target).contains(sentinel));assert!(pdf.text(target).contains(axis));
    }

    #[test]
    fn manual_group_row_and_column_labels_fit_model_widths_and_render_intact() {
        use pureoffice_sheet::pivot::{Aggregate,ManualGroup,ManualGrouping,PivotSpec,PivotValue,summarize};
        let base_title="A descriptive manual category source axis title";let axis="A descriptive geographic region axis title";let group_one="First manual group with a long descriptive label for the pivot";let group_two="Second manual group caption with enough text to fit its column";let ungrouped="Unassigned source category with a long display label";let mut wb=Workbook::new("Manual group PDF labels");wb.fill(0,&[
            vec![base_title.into(),"Amount".into(),axis.into()],
            vec!["Alpha".into(),"10".into(),"East".into()],
            vec!["Alpine".into(),"12".into(),"West".into()],
            vec!["Beta".into(),"20".into(),"East".into()],
            vec!["Bravo".into(),"25".into(),"West".into()],
            vec![ungrouped.into(),"7".into(),"East".into()],
        ]).unwrap();let source=wb.sheet_name(0).unwrap();let manual=ManualGrouping {field:0,groups:vec![ManualGroup {name:group_one.into(),members:vec![serde_json::json!("Alpha"),serde_json::json!("Alpine")]},ManualGroup {name:group_two.into(),members:vec![serde_json::json!("Beta"),serde_json::json!("Bravo")]}]};let make_spec=|rows,columns|PivotSpec {source:source.clone(),range:(1,1,6,3),rows,columns,values:vec![PivotValue {field:1,aggregate:Aggregate::Sum}],filters:vec![],date_group:None,numeric_group:None,manual_groups:vec![manual.clone()],target:String::new()};
        wb.create_pivot(make_spec(vec![3],vec![2])).unwrap();wb.create_pivot(make_spec(vec![2],vec![3])).unwrap();assert_eq!(wb.pivots[0].spec.rows,vec![3]);assert_eq!(wb.pivots[1].spec.columns,vec![3]);let before=wb.pivots.iter().map(|pivot|summarize(&pivot.snapshot,&pivot.spec).unwrap()).collect::<Vec<_>>();
        for index in 0..wb.pivots.len() {crate::sheet::text::fit_pivot_label_columns(&mut wb,index,|style,label|{let run=pureoffice_core::pdf::Span {font:crate::sheet::text::font_family(&style.font.name).into(),strike:style.font.strike,..super::span(label.into(),crate::sheet::text::font_px(style.font.sz),style.font.b,style.font.i,style.font.u,super::INK)};pureoffice_core::pdf::text_width(std::slice::from_ref(&run))});}
        let after=wb.pivots.iter().map(|pivot|summarize(&pivot.snapshot,&pivot.spec).unwrap()).collect::<Vec<_>>();assert_eq!(before,after,"fitting model column widths must not change pivot totals");let derived_title=format!("{base_title} (Group)");for (pivot_index,table) in after.iter().enumerate() {let labels=table.iter().flatten().filter_map(serde_json::Value::as_str).collect::<Vec<_>>();let axis_title=if pivot_index==0 {derived_title.as_str()}else{axis};for label in [group_one,group_two,ungrouped,axis_title] {assert!(labels.contains(&label),"missing manual pivot label {label:?} in {labels:?}");}}
        for pivot in &wb.pivots {wb.print.insert(pivot.spec.target.clone(),pureoffice_sheet::PageSetup {paper:8,landscape:true,margins:[0.;6],..Default::default()});}let doc=sheet_doc(&wb);let ranges=wb.sheet_names().iter().enumerate().map(|(index,_)|{let (rows,cols)=wb.used(index as u32);(rows,(1..=cols).map(|column|wb.model.get_column_width(index as u32,column).unwrap_or_default()).collect::<Vec<_>>())}).collect::<Vec<_>>();assert_eq!(doc.pages.len(),wb.sheet_names().len(),"A3 landscape keeps each manual pivot page together; sheet rows and widths: {ranges:?}");
        for (pivot_index,pivot) in wb.pivots.iter().enumerate() {let sheet=wb.sheet_names().iter().position(|name|name==&pivot.spec.target).unwrap();let table=&after[pivot_index];let axis_title=if pivot_index==0 {derived_title.as_str()}else{axis};for label in [group_one,group_two,ungrouped,axis_title] {let column=table.iter().find_map(|row|row.iter().position(|value|value.as_str()==Some(label))).expect("label column in pivot table");let model_width=wb.model.get_column_width(sheet as u32,column as i32+1).unwrap() as f32;let (clip_width,text_width,measured_width)=text_box_for_label(&doc.pages[sheet].items,label).expect("manual label text clip");assert!(measured_width<=text_width+0.01,"{label}: measured {measured_width} exceeds text clip {text_width}");assert!((clip_width-model_width).abs()<0.01,"{label}: PDF clip {clip_width} differs from model column width {model_width}");assert!((text_width-(model_width-6.)).abs()<0.01,"{label}: text clip {text_width} is not model width minus 6");}}
        let pdf=pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).unwrap()).unwrap();for (pivot_index,pivot) in wb.pivots.iter().enumerate() {let page=wb.sheet_names().iter().position(|name|name==&pivot.spec.target).unwrap();let extracted=pdf.text(page);let axis_title=if pivot_index==0 {derived_title.as_str()}else{axis};for label in [group_one,group_two,ungrouped,axis_title] {assert!(extracted.contains(label),"PDF omitted full label {label:?}: {extracted:?}");}}
    }

    #[test]
    fn sheet_text_measured_word_cjk_grapheme_and_hard_breaks() {
        let mut run=span("alpha beta".into(),12.,false,false,false,0);
        run.font="Arial".into();
        let width=|text:&str|pureoffice_core::pdf::text_width(&[pureoffice_core::pdf::Span {text:text.into(),..run.clone()}]);
        let w=width("alpha").max(width("beta"))+0.1;
        assert_eq!(sheet_text_lines(&run,w,true),["alpha","beta"]);
        assert_eq!(sheet_text_lines(&run,w,false),["alpha beta"]);
        let cjk=pureoffice_core::pdf::Span {text:"甲乙丙丁".into(),..run.clone()};
        assert_eq!(sheet_text_lines(&cjk,width("甲乙")+0.1,true),["甲乙","丙丁"]);
        let graphemes=pureoffice_core::pdf::Span {text:"a\u{301}a\u{301}".into(),..run.clone()};
        assert_eq!(sheet_text_lines(&graphemes,width("a\u{301}")+0.1,true),["a\u{301}","a\u{301}"]);
        let hard=pureoffice_core::pdf::Span {text:"one\r\n\r\ntwo\rthree".into(),..run.clone()};
        assert_eq!(sheet_text_lines(&hard,100.,false),["one","","two","three"]);
        let long=pureoffice_core::pdf::Span {text:"abcdefgh".into(),..run.clone()};
        let lines=sheet_text_lines(&long,width("ab")+0.1,true);
        assert!(lines.len()>2); assert_eq!(lines.concat(),long.text);
        assert!(lines.iter().all(|s|width(s)<=width("ab")+0.1));
        let tiny=sheet_text_lines(&run,0.,true);assert_eq!(tiny.concat(),"alphabeta");
        let empty=sheet_text(pureoffice_core::pdf::Span {text:String::new(),..run},None,None,BorderRect {left:0.,top:0.,width:0.,height:0.},1.);
        assert!(matches!(empty,Item::Clip {items,..} if items.is_empty()));
    }

    #[test]
    fn sheet_text_vertical_alignment_matches_ui_and_horizontal_general_types() {
        use pureoffice_sheet::calc::types::{Alignment,VerticalAlignment as V,HorizontalAlignment as H,CellType};
        for scale in [0.5,1.,2.] {
            let run=span("ONE".into(),12.*scale,false,false,false,0);
            let rect=BorderRect {left:10.,top:20.,width:200.*scale,height:80.*scale};
            for wrap_text in [false,true] {
                for (vertical,offset) in [(V::Top,1.5),(V::Justify,1.5),(V::Center,32.5),(V::Distributed,32.5),(V::Bottom,62.75)] {
                    let a=Alignment {vertical,wrap_text,..Default::default()};
                    let item=sheet_text(run.clone(),Some(&a),None,rect,scale);
                    let Item::Clip {items,..}=item else {panic!()};
                    assert!(matches!(&items[0],Item::Text {y,line,..} if (*y-20.-offset*scale).abs()<0.01 && (*line-15.*scale).abs()<0.01));
                }
            }
            for (vertical,offset) in [(V::Top,1.5),(V::Justify,1.5),(V::Center,25.),(V::Distributed,25.),(V::Bottom,47.75)] {
                let a=Alignment {vertical,wrap_text:true,..Default::default()};
                let item=sheet_text(pureoffice_core::pdf::Span {text:"ONE\nTWO".into(),..run.clone()},Some(&a),None,rect,scale);
                let Item::Clip {items,..}=item else {panic!()};assert_eq!(items.len(),2);
                for (i,item) in items.iter().enumerate() {assert!(matches!(item,Item::Text {y,..} if (*y-20.-(offset+i as f32*15.)*scale).abs()<0.01));}
            }
            let item=sheet_text(run,None,None,rect,scale);
            assert!(matches!(item,Item::Clip {items,..} if matches!(&items[0],Item::Text {y,..} if (*y-20.-62.75*scale).abs()<0.01)));
        }
        let rect=BorderRect {left:0.,top:0.,width:100.,height:80.};
        for (horizontal,kind,expected) in [(H::General,CellType::Number,PdfAlign::Right),(H::General,CellType::Text,PdfAlign::Left),(H::General,CellType::LogicalValue,PdfAlign::Center),(H::General,CellType::ErrorValue,PdfAlign::Center),(H::Left,CellType::Number,PdfAlign::Left),(H::Right,CellType::Text,PdfAlign::Right),(H::Center,CellType::Text,PdfAlign::Center),(H::CenterContinuous,CellType::Text,PdfAlign::Center)] {
            let a=Alignment {horizontal,..Default::default()};
            let item=sheet_text(span("x".into(),12.,false,false,false,0),Some(&a),Some(kind),rect,1.);
            assert!(matches!(item,Item::Clip {items,..} if matches!(&items[0],Item::Text {align,..} if std::mem::discriminant(align)==std::mem::discriminant(&expected))));
        }
    }

    #[test]
    fn sheet_pdf_wrapped_merged_fonts_strike_clipping_and_search_in_both_renderers() {
        use pureoffice_sheet::calc::{types::{Style,Alignment,VerticalAlignment as V,Color},expressions::types::Area};
        let mut wb=Workbook::new("text");
        wb.model.set_columns_width(0,1,4,80.).unwrap();wb.model.set_rows_height(0,1,3,40.).unwrap();
        wb.model.merge_cells_center(&Area {sheet:0,row:1,column:1,width:2,height:2}).unwrap();
        wb.model.set_user_input(0,1,1,"ALPHA BETA GAMMA DELTA").unwrap();
        let mut st=Style::default();st.font.name="Courier New".into();st.font.sz=14;st.font.b=true;st.font.i=true;st.font.u=true;st.font.strike=true;st.font.color=Color::Rgb("#FF00FF".into());
        st.alignment=Some(Alignment {wrap_text:true,vertical:V::Top,..Default::default()});
        wb.model.set_selected_cell(1,1).unwrap();wb.model.on_paste_styles(&[vec![st]]).unwrap();
        wb.model.set_user_input(0,1,3,"中文").unwrap();
        let mut fallback=Style::default();fallback.font.name="PureOffice Missing Font".into();fallback.font.color=Color::Rgb("#0000FF".into());
        wb.model.set_selected_cell(1,3).unwrap();wb.model.on_paste_styles(&[vec![fallback]]).unwrap();
        wb.model.set_user_input(0,2,3,"UNWRAPPED TEXT MUST NOT OVERFLOW INTO D2").unwrap();wb.model.set_user_input(0,2,4,"x").unwrap();
        let mut clipped=Style::default();clipped.font.color=Color::Rgb("#FF0000".into());
        wb.model.set_selected_cell(2,3).unwrap();wb.model.on_paste_styles(&[vec![clipped]]).unwrap();
        wb.model.set_user_input(0,3,4,"42").unwrap();
        let name=wb.sheet_name(0).unwrap();wb.print.insert(name,pureoffice_sheet::PageSetup {margins:[0.5;6],grid:false,..Default::default()});
        let doc=sheet_doc(&wb);let items=sheet_items(&doc.pages[0].items);
        let wrapped:Vec<_>=items.iter().filter_map(|i|if let Item::Text {y,spans,..}=i {spans.first().filter(|s|s.font=="Courier New").map(|s|(*y,s))} else {None}).collect();
        assert!(wrapped.len()>=2);assert!(wrapped.windows(2).all(|p|p[0].0<p[1].0));
        assert_eq!(wrapped.iter().map(|(_,s)|s.text.replace(' ',"")).collect::<String>(),"ALPHABETAGAMMADELTA");
        assert!(wrapped.iter().all(|(_,s)|s.size==crate::sheet::text::font_px(14) && s.bold && s.italic && s.underline && s.strike && s.color.r==255 && s.color.b==255));
        assert!(items.iter().any(|i|matches!(i,Item::Transform {matrix,..} if *matrix==[0.75,0.,0.,0.75,36.,36.])));
        assert!(items.iter().any(|i|matches!(i,Item::Clip {x,y,w,h,..} if *x==0. && *y==0. && *w==160. && *h==80.)));
        assert!(items.iter().any(|i|matches!(i,Item::Text {spans,..} if spans.iter().any(|s|s.text=="中文" && s.font==crate::theme::UI_FONT))));
        assert!(items.iter().any(|i|matches!(i,Item::Text {align:PdfAlign::Right,spans,..} if spans[0].text=="42")));
        let mut plain=doc.clone();
        fn unstrike(items:&mut [Item]) {for item in items {match item {Item::Text {spans,..}=>for s in spans {s.strike=false;},Item::Clip {items,..}|Item::Transform {items,..}=>unstrike(items),_=>{}}}}
        unstrike(&mut plain.pages[0].items);
        for (renderer,render) in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render].into_iter().enumerate() {
            let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();let bm=pdf.render(0,3.).unwrap();
            let text=pdf.text(0);let compact:String=text.chars().filter(|c|!c.is_whitespace()).collect();
            assert!(compact.contains("ALPHABETAGAMMADELTA"),"renderer {renderer}: {text:?}");assert!(text.contains("中文"),"renderer {renderer}: {text:?}");assert_eq!(pdf.search("ALPHA").len(),1);
            let no=pureoffice_pdf::Pdf::open(render(&plain).unwrap()).unwrap().render(0,3.).unwrap();
            let magenta=|bytes:&[u8]|bytes.as_chunks::<4>().0.iter().filter(|p|p[0]>180 && p[1]<80 && p[2]>180).count();
            assert!(magenta(&bm.rgba)>magenta(&no.rgba)+10,"strike must add visible ink");
            let red=(200..285).flat_map(|y|(650..825).map(move |x|(x,y))).filter(|&(x,y)| {let i=(y*bm.width as usize+x)*4;bm.rgba[i]>180 && bm.rgba[i+1]<80 && bm.rgba[i+2]<80}).count();
            assert_eq!(red,0,"unwrapped text must clip before the filled neighbor");
        }
    }

    #[test]
    fn sheet_pdf_cjk_searchability_with_default_and_unknown_font() {
        let mut results=vec![];
        for (renderer,render) in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render].into_iter().enumerate() {
            for font in ["","PureOffice Missing Font"] {
                let run=pureoffice_core::pdf::Span {font:font.into(),..span("中文".into(),11.,false,false,false,0)};
                let doc=pureoffice_core::pdf::PdfDoc {w:200.,h:100.,scale:1.,pages:vec![pureoffice_core::pdf::PagePaint {size:None,items:vec![Item::Text {x:10.,y:10.,w:180.,align:PdfAlign::Left,line:14.,spans:vec![run]}]}]};
                let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();results.push((renderer,font,pdf.text(0)));
            }
        }
        assert!(results.iter().all(|(_,_,text)|text.trim()=="中文"),"{results:?}");
    }

    #[test]
    fn sheet_pdf_wrapped_text_clips_at_merged_page_bands_in_both_renderers() {
        use pureoffice_sheet::calc::{types::{Style,Alignment,VerticalAlignment as V,Color},expressions::types::Area};
        let mut wb=Workbook::new("text bands");
        wb.model.set_columns_width(0,1,5,120.).unwrap();wb.model.set_rows_height(0,1,2,400.).unwrap();
        wb.model.merge_cells_center(&Area {sheet:0,row:1,column:1,width:5,height:2}).unwrap();
        wb.model.set_user_input(0,1,1,&"LEFT CENTER RIGHT EDGE TEXT ".repeat(18)).unwrap();
        let mut st=Style::default();st.font.sz=36;st.font.color=Color::Rgb("#CC0000".into());st.alignment=Some(Alignment {wrap_text:true,vertical:V::Top,..Default::default()});
        wb.model.set_selected_cell(1,1).unwrap();wb.model.on_paste_styles(&[vec![st]]).unwrap();
        let name=wb.sheet_name(0).unwrap();wb.print.insert(name,pureoffice_sheet::PageSetup {paper:11,margins:[0.5;6],grid:false,..Default::default()});
        let doc=sheet_doc(&wb);assert_eq!(doc.pages.len(),4);
        for page in &doc.pages {assert!(matches!(&page.items[0],Item::Clip {w,h,items,..} if *w<=348. && *h==300. && items.iter().any(|i|matches!(i,Item::Transform {items,..} if matches!(&items[0],Item::Clip {w,h,..} if *w==600. && *h==800.)))));}
        for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] {
            let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();
            for page in 0..4 {
                let bm=pdf.render(page,1.).unwrap();let mut red=0;
                for y in 0..bm.height as usize {for x in 0..bm.width as usize {let i=(y*bm.width as usize+x)*4;if bm.rgba[i]>100 && bm.rgba[i+1]<80 && bm.rgba[i+2]<80 {red+=1;assert!((36..384).contains(&x) && (36..336).contains(&y),"ink outside page band: {x},{y}");}}}
                assert!(red>20,"text must reach band {page}");
            }
        }
    }

    #[test]
    fn sheet_pdf_paints_table_styles_under_cell_formatting() {
        let mut wb=Workbook::new("table");
        wb.fill(0,&[vec!["名称".into(),"值".into()],vec!["a".into(),"1".into()],vec!["b".into(),"2".into()]]).unwrap();
        wb.create_table(0,(1,1,3,2),true,"TableStyleMedium2","表","列").unwrap();
        let head=wb.table_paint(0,1,1).unwrap().fill.unwrap();
        let band=wb.table_paint(0,2,1).unwrap().fill.unwrap();
        let doc=sheet_doc(&wb); let items=sheet_items(&doc.pages[0].items);
        for want in [head,band] { assert!(items.iter().any(|i|matches!(i,Item::Rect {fill:Some(c),..} if *c==rgba(want))),"{want:06X}"); }
        assert!(items.iter().any(|i|matches!(i,Item::Text {spans,..} if spans.iter().any(|s|s.text=="名称" && s.bold && s.color==rgba(0xFFFFFF)))));
        assert!(items.iter().any(|i|matches!(i,Item::Text {spans,..} if spans.iter().any(|s|s.text=="a" && !s.bold && s.color==rgba(super::INK)))));
        // Black set by hand is the cell's own colour, not the automatic one.
        wb.model.update_range_style(&pureoffice_sheet::calc::expressions::types::Area {sheet:0,row:1,column:2,width:1,height:1},"font.color","#000000").unwrap();
        let doc=sheet_doc(&wb); let items=sheet_items(&doc.pages[0].items);
        for (text,want) in [("名称",0xFFFFFF),("值",0)] { assert!(items.iter().any(|i|matches!(i,Item::Text {spans,..} if spans.iter().any(|s|s.text==text && s.bold && s.color==rgba(want)))),"{text}"); }
        // 迷你图 print as polylines / bars.
        wb.add_sparklines(0,pureoffice_sheet::sparklines::SparkKind::Line,(0,(2,2,3,2)),(4,2,4,2)).unwrap();
        let doc=sheet_doc(&wb); let items=sheet_items(&doc.pages[0].items);
        assert!(items.iter().any(|i|matches!(i,Item::Poly {closed:false,pts,stroke:Some(c),..} if pts.len()==2 && *c==rgba(0x376092))));
        // A blank cell between the values breaks the line.
        for (c,v) in [(4,"1"),(5,"2"),(7,"3"),(8,"4")] { wb.model.set_user_input(0,2,c,v).unwrap(); }
        wb.add_sparklines(0,pureoffice_sheet::sparklines::SparkKind::Line,(0,(2,4,2,8)),(4,2,4,2)).unwrap();
        let doc=sheet_doc(&wb); let items=sheet_items(&doc.pages[0].items);
        assert_eq!(items.iter().filter_map(|i|if let Item::Poly {closed:false,pts,stroke:Some(c),..}=i {(*c==rgba(0x376092)).then_some(pts.len())} else {None}).collect::<Vec<_>>(),[2,2]);
        // 显示公式 prints formulas instead of values.
        wb.model.set_user_input(0,5,1,"=SUM(B2:B3)").unwrap(); wb.model.evaluate(); wb.set_show_formulas(0,true);
        let doc=sheet_doc(&wb); let items=sheet_items(&doc.pages[0].items);
        assert!(items.iter().any(|i|matches!(i,Item::Text {spans,..} if spans.iter().any(|s|s.text=="=SUM(B2:B3)"))));
    }

    #[test]
    fn sheet_pdf_fill_font_double_dotted_and_diagonals_in_both_renderers() {
        use pureoffice_sheet::calc::types::{Style,BorderItem,BorderStyle as B,Color};
        let mut wb=Workbook::new("paint");
        wb.model.set_columns_width(0,1,3,120.).unwrap(); wb.model.set_rows_height(0,1,2,80.).unwrap();
        wb.model.set_user_input(0,1,1,"MMMM").unwrap();
        let mut st=Style::default(); st.fill.color=Color::Rgb("#FFFF00".into()); st.font.color=Color::Rgb("#FF00FF".into()); st.font.sz=18;
        let edge=|style,color:&str|Some(BorderItem {style,color:Color::Rgb(color.into())});
        st.border.top=edge(B::Double,"#FF0000"); st.border.bottom=edge(B::Dotted,"#0000FF"); st.border.right=edge(B::Thick,"#00AA00");
        st.border.diagonal=edge(B::Thin,"#00FFFF"); st.border.diagonal_down=true; st.border.diagonal_up=true;
        wb.model.set_selected_cell(1,1).unwrap(); wb.model.on_paste_styles(&[vec![st]]).unwrap();
        let mut blank=Style::default(); blank.fill.color=Color::Rgb("#AA4400".into());
        wb.model.set_selected_cell(1,3).unwrap(); wb.model.on_paste_styles(&[vec![blank]]).unwrap();
        let name=wb.sheet_name(0).unwrap(); wb.print.insert(name,pureoffice_sheet::PageSetup {margins:[0.5;6],grid:false,..Default::default()});
        let doc=sheet_doc(&wb); let items=sheet_items(&doc.pages[0].items);
        assert!(items.iter().any(|i|matches!(i,Item::Rect {fill:Some(c),..} if c.r==255 && c.g==255 && c.b==0)));
        assert!(items.iter().any(|i|matches!(i,Item::Rect {fill:Some(c),..} if c.r==170 && c.g==68 && c.b==0)));
        assert!(items.iter().any(|i|matches!(i,Item::Text {spans,..} if spans.iter().any(|s|s.color.r==255 && s.color.g==0 && s.color.b==255))));
        let red=items.iter().filter(|i|matches!(i,Item::Line {color,..} if color.r==255 && color.g==0 && color.b==0)).count();
        let blue=items.iter().filter(|i|matches!(i,Item::Line {color,..} if color.r==0 && color.g==0 && color.b==255)).count();
        assert_eq!(red,2); assert!(blue>30);
        assert_eq!(items.iter().filter(|i|matches!(i,Item::Line {x0,y0,x1,y1,color,..} if x0!=x1 && y0!=y1 && color.g==255 && color.b==255)).count(),2);
        for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] {
            let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap(); let bm=pdf.render(0,4.).unwrap();
            let pixel=|x:f32,y:f32| {let i=((y*4.) as usize*bm.width as usize+(x*4.) as usize)*4; &bm.rgba[i..i+3]};
            let red=|p:&[u8]|p[0]>200 && p[1]<70 && p[2]<70;
            assert!(red(pixel(60.,36.3)),"first double line: {:?}",pixel(60.,36.3));
            assert!(red(pixel(60.,37.9)),"second double line: {:?}",pixel(60.,37.9));
            let gap=pixel(60.,37.1); assert!(gap[0]>200 && gap[1]>200 && gap[2]<70,"double gap: {gap:?}");
            let dot=pixel(40.1,95.5); assert!(dot[2]>150 && dot[0]<100,"dot: {dot:?}");
            let gap=pixel(40.85,95.5); assert!(gap[0]>150 && gap[1]>150,"dot gap: {gap:?}");
            let magenta=bm.rgba.as_chunks::<4>().0.iter().filter(|p|p[0]>180 && p[1]<80 && p[2]>180).count();
            let cyan=bm.rgba.as_chunks::<4>().0.iter().filter(|p|p[0]<80 && p[1]>180 && p[2]>180).count();
            assert!(magenta>100 && cyan>100,"font={magenta}, diagonals={cyan}");
        }
    }

    #[test]
    fn sheet_pdf_all_styles_merges_hidden_axes_and_page_bands() {
        use pureoffice_sheet::calc::{types::{Style,BorderItem,BorderStyle as B,Color},expressions::types::Area};
        let mut wb=Workbook::new("bands");
        wb.model.set_columns_width(0,1,9,60.).unwrap(); wb.model.set_rows_height(0,1,4,80.).unwrap();
        let styles=[B::Thin,B::Medium,B::Thick,B::Dotted,B::Double,B::MediumDashed,B::MediumDashDot,B::MediumDashDotDot,B::SlantDashDot];
        for (c,style) in styles.into_iter().enumerate() {
            let mut st=Style::default(); st.border.top=Some(BorderItem {style,color:Color::Rgb("#AA0000".into())});
            wb.model.set_user_input(0,3,c as i32+1,"x").unwrap(); wb.model.set_selected_cell(3,c as i32+1).unwrap(); wb.model.on_paste_styles(&[vec![st]]).unwrap();
        }
        let doc=sheet_doc(&wb); let items=sheet_items(&doc.pages[0].items);
        assert!(items.iter().filter(|i|matches!(i,Item::Line {..})).count()>40);
        wb.model.set_columns_width(0,1,9,120.).unwrap();
        wb.model.set_rows_hidden(0,2,2,true).unwrap(); wb.model.set_columns_hidden(0,2,2,true).unwrap();
        wb.model.set_selected_cell(1,1).unwrap();
        wb.model.merge_cells_center(&Area {sheet:0,row:1,column:1,width:5,height:2}).unwrap();
        let mut st=Style::default(); st.fill.color=Color::Rgb("#112233".into()); st.border.diagonal=Some(BorderItem {style:B::Double,color:Color::Rgb("#00FFFF".into())}); st.border.diagonal_down=true;
        wb.model.set_selected_cell(1,1).unwrap(); wb.model.on_paste_styles(&[vec![st]]).unwrap();
        let name=wb.sheet_name(0).unwrap(); wb.print.insert(name,pureoffice_sheet::PageSetup {paper:11,margins:[0.5;6],grid:true,..Default::default()});
        let doc=sheet_doc(&wb); assert!(doc.pages.len()>1);
        for page in doc.pages.iter().take(2) {
            let items=sheet_items(&page.items);
            assert!(items.iter().any(|i|matches!(i,Item::Rect {w,h,fill:Some(c),..} if (*w-360.).abs()<0.01 && (*h-60.).abs()<0.01 && c.r==17)));
            assert!(items.iter().any(|i|matches!(i,Item::Line {x0,y0,x1,y1,color,..} if x0!=x1 && y0!=y1 && color.b==255)));
        }
        for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] {
            let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();
            for page in 0..2 {
                let bm=pdf.render(page,2.).unwrap();
                let pixel=|x:usize,y:usize| {let i=(y*bm.width as usize+x)*4; &bm.rgba[i..i+3]};
                assert_eq!(pixel(10,100),[255,255,255],"band content must not paint into margins");
                assert!(bm.rgba.as_chunks::<4>().0.iter().any(|p|p[0]<80 && p[1]>180 && p[2]>180),"diagonal on band {page}");
            }
        }
        let empty=sheet_doc(&Workbook::new("empty")); assert_eq!(empty.pages.len(),1); assert!(empty.pages[0].items.is_empty());
    }

    #[test]
    fn slides_tables_pdf_preserves_grid_fill_borders_and_text_runs() {
        use pureoffice_slides::{Shape,TextBody,Para,Run,tables::{CellStyle,Border}};
        let mut p=Presentation::new();let mut s=Shape::new(91,"Styled table","rect",(914400,914400,2743200,1371600));s.kind=Kind::Table;s.table=vec![vec![TextBody {scale:1.,..Default::default()};2];2];s.table_cols=vec![914400,1828800];s.table_rows=vec![457200,914400];
        s.table[0][0]=TextBody {paras:vec![Para {runs:vec![Run {text:"Bold ".into(),bold:true,size:Some(14.),color:Some(0xFFFFFF),..Default::default()},Run {text:"Italic".into(),italic:true,size:Some(14.),color:Some(0xFF0000),..Default::default()}],..Default::default()}],scale:1.,..Default::default()};
        s.table_cells=(0..2).map(|r|(0..2).map(|_|CellStyle {fill:Some(if r==0 {0x145AB4} else {0xFFFFFF}),borders:[Some(Border {color:0x404040,width:2.});4],..Default::default()}).collect()).collect();p.slides[0].shapes=vec![s];p.slides[0].dirty=true;
        let doc=slides_doc(&p);let rects:Vec<_>=doc.pages[0].items.iter().filter_map(|i|if let Item::Rect {x,y,w,h,fill:Some(f),..}=i {Some((*x,*y,*w,*h,*f))} else {None}).collect();assert!(rects.iter().any(|r|r.0==72.&&r.1==72.&&r.2==72.&&r.3==36.&&r.4==rgba(0x145AB4)));assert!(rects.iter().any(|r|r.0==144.&&r.1==108.&&r.2==144.&&r.3==72.));
        fn collect_spans(items:&[Item])->Vec<&pureoffice_core::pdf::Span> {let mut out=vec![];for i in items {match i {Item::Text {spans,..}=>out.extend(spans),Item::Clip {items,..}|Item::Transform {items,..}=>out.extend(collect_spans(items)),_=>{}}}out}
        let runs=collect_spans(&doc.pages[0].items);assert!(runs.iter().any(|r|r.bold&&r.color==rgba(0xFFFFFF)));assert!(runs.iter().any(|r|r.italic&&r.color==rgba(0xFF0000)));
        for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] {let bytes=render(&doc).unwrap();let pdf=pureoffice_pdf::Pdf::open(bytes).unwrap();let bm=pdf.render(0,1.).unwrap();let pixel=|x:usize,y:usize| {let at=(y*bm.width as usize+x)*4;&bm.rgba[at..at+3]};assert_eq!(pixel(200,90),[20,90,180]);assert_eq!(pixel(200,150),[255,255,255]);assert_eq!(pixel(80,108),[64,64,64]);let mut red=false;let mut white=false;for y in 74..107 {for x in 74..143 {let p=pixel(x,y);red|=p[0]>150&&p[1]<100&&p[2]<100;white|=p.iter().all(|v|*v>230);}}assert!(red&&white);}
    }

    #[test]
    fn slides_merged_cells_pdf_has_only_anchor_text_and_outer_borders() {
        use pureoffice_slides::{Shape,TextBody,Para,Run,tables::{CellStyle,Border}};
        let e=EMU_PER_PT as i64;let mut p=Presentation::new();let mut s=Shape::new(91,"Merged","rect",(72*e,72*e,360*e,240*e));s.kind=Kind::Table;s.table=vec![vec![TextBody {scale:1.,..Default::default()};4];4];s.table_cells=vec![vec![CellStyle {fill:Some(0xFFFFFF),borders:[Some(Border {color:0x404040,width:1.5});4],..Default::default()};4];4];assert!(s.table_merge([0,0,0,3]));assert!(s.table_merge([1,0,3,0]));assert!(s.table_merge([1,1,2,2]));for (r,c,label,color) in [(0,0,"HEADER",0x145AB4),(1,0,"VERTICAL",0xD0F0D0),(1,1,"BLOCK",0xFFE0A0)] {s.table[r][c].paras=vec![Para {runs:vec![Run {text:label.into(),size:Some(14.),..Default::default()}],def_size:14.,..Default::default()}];s.set_cell_fill(r,c,Some(color));}p.slides[0].shapes=vec![s];
        for resized in [false,true] {if resized {p.slides[0].shapes[0].table_cols=vec![110*e,70*e,90*e,90*e];}let doc=slides_doc(&p);let cells=doc.pages[0].items.iter().filter(|i|matches!(i,Item::Clip {..})).count();assert_eq!(cells,8);let x=if resized {182}else{162};
            for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] {let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();for label in ["HEADER","VERTICAL","BLOCK"] {assert_eq!(pdf.text(0).matches(label).count(),1);}let bm=pdf.render(0,2.).unwrap();let pixel=|x:usize,y:usize| {let i=(y*2*bm.width as usize+x*2)*4;&bm.rgba[i..i+3]};assert_eq!(pixel(x,110),[20,90,180]);assert_eq!(pixel(100,192),[208,240,208]);assert_eq!(pixel(252,192),[255,224,160]);assert_eq!(pixel(x,210),[64,64,64]);}
        }
    }

    #[test]
    #[ignore]
    fn native_fixture_all_slides_pptx_pdf_audit() {
        let dir=std::env::var("PURE_OFFICE_PPT_FIXTURE_DIR").expect("explicit fixture directory required");let mut count=0;
        let mut paths=["pictures-notes.ppt","tables.ppt","masters.ppt","tables-merged.ppt"].into_iter().map(|name|std::path::Path::new(&dir).join(name)).collect::<Vec<_>>();paths.push(std::env::var("PURE_OFFICE_EDITED_PPT").expect("explicit read-only supplied PPT required").into());
        for path in paths {let mut p=pureoffice_slides::ppt::import(&std::fs::read(&path).unwrap()).unwrap();let before=slides_doc(&p);let q=Presentation::open(&p.save_as(pureoffice_opc::FileKind::Pptx).unwrap()).unwrap();let after=slides_doc(&q);
            for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] {let a=pureoffice_pdf::Pdf::open(render(&before).unwrap()).unwrap();let b=pureoffice_pdf::Pdf::open(render(&after).unwrap()).unwrap();for i in 0..p.slides.len() {assert_eq!(a.text(i),b.text(i),"{} slide {}",path.display(),i+1);let a=a.render(i,1.).unwrap();let b=b.render(i,1.).unwrap();assert_eq!((a.width,a.height),(b.width,b.height));let changed=a.rgba.as_chunks::<4>().0.iter().zip(b.rgba.as_chunks::<4>().0).filter(|(a,b)|a!=b).count();println!("{} slide {} changed_pixels={changed}",path.display(),i+1);assert!(a.rgba==b.rgba,"{} slide {} changed_pixels={changed}",path.display(),i+1);}if path.file_name().unwrap()=="tables-merged.ppt"||path.file_name().unwrap()=="edited.ppt" {assert!(b.text(1).contains("R2C4"));}}
            println!("{}: {} slides, Quartz/portable text and rasters unchanged",path.file_name().unwrap().to_string_lossy(),p.slides.len());count+=p.slides.len();
        }println!("PPTX_PDF_AUDIT_SLIDES={count}");
    }

    #[test]
    fn slides_masters_effective_scene_background_and_styles_in_both_renderers() {
        use pureoffice_opc::{Rel,REL};
        let mut p=Presentation::new();p.set_size(2540000,1905000);p.add_slide(None,None);p.add_slide(None,None);p.save().unwrap();
        let ns="xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
        let (image,_)=p.add_image(0,{let pix=image::RgbaImage::from_pixel(10,10,image::Rgba([30,180,60,255]));let mut bytes=std::io::Cursor::new(vec![]);pix.write_to(&mut bytes,image::ImageFormat::Png).unwrap();bytes.into_inner()},"png");
        let master="ppt/slideMasters/renderMaster.xml";let layout="ppt/slideLayouts/renderLayout.xml";
        p.pkg.put(master,format!("<p:sldMaster {ns}><p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"E8F2FF\"/></a:solidFill></p:bgPr></p:bg><p:spTree><p:pic><p:nvPicPr><p:cNvPr id=\"90\" name=\"Logo\"/></p:nvPicPr><p:blipFill><a:blip r:embed=\"logo\"/></p:blipFill><p:spPr><a:xfrm><a:off x=\"127000\" y=\"127000\"/><a:ext cx=\"254000\" cy=\"254000\"/></a:xfrm></p:spPr></p:pic><p:sp><p:nvSpPr><p:cNvPr id=\"91\" name=\"Title placeholder\"/><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"127000\" y=\"635000\"/><a:ext cx=\"2286000\" cy=\"635000\"/></a:xfrm></p:spPr></p:sp></p:spTree></p:cSld><p:txStyles><p:titleStyle><a:lvl1pPr><a:buNone/><a:defRPr sz=\"4000\" b=\"1\"><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill></a:defRPr></a:lvl1pPr></p:titleStyle></p:txStyles></p:sldMaster>"),Some("application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"));
        p.pkg.put(layout,format!("<p:sldLayout {ns}><p:cSld><p:spTree/></p:cSld></p:sldLayout>"),Some("application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"));p.pkg.set_rels(layout,&[Rel {id:"master".into(),kind:format!("{REL}/slideMaster"),target:master.into(),external:false}]);p.pkg.set_rels(master,&[Rel {id:"logo".into(),kind:format!("{REL}/image"),target:image.clone(),external:false}]);
        for (i,slide) in p.slides.iter().enumerate() {let bg=if i==1 {"<p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"FFFFFF\"/></a:solidFill></p:bgPr></p:bg>"}else if i==2 {"<p:bg><p:bgPr><a:blipFill><a:blip r:embed=\"background\"/></a:blipFill></p:bgPr></p:bg>"}else {""};p.pkg.put(&slide.part,format!("<p:sld {ns} showMasterSp=\"{}\"><p:cSld>{bg}<p:spTree><p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Title\"/><p:nvPr><p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>Title</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>",u8::from(i!=1)),None);p.pkg.set_rels(&slide.part,&[Rel {id:"layout".into(),kind:format!("{REL}/slideLayout"),target:layout.into(),external:false},Rel {id:"background".into(),kind:format!("{REL}/image"),target:image.clone(),external:false}]);}
        let p=Presentation::open(&p.pkg.write()).unwrap();assert_eq!(p.slides[0].shapes.len(),1);assert_eq!(p.inherited_shapes(0).len(),1);assert!(p.inherited_shapes(1).is_empty());assert_eq!(p.effective_shapes(2).len(),3);let title=&p.slides[0].shapes[0];assert_eq!((title.x,title.y,title.w,title.h),(127000,635000,2286000,635000));let text=title.text.as_ref().unwrap();assert_eq!(text.paras[0].def_size,40.);assert!(text.paras[0].runs[0].bold);assert_eq!(text.paras[0].runs[0].color,Some(0xFF0000));
        let doc=slides_doc(&p);assert!(doc.pages[0].items.iter().any(|i|matches!(i,Item::Text {spans,..} if spans.iter().any(|s|s.bold&&s.size==40.&&s.color==rgba(0xFF0000)))));
        for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] {let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();for page in 0..3 {let bm=pdf.render(page,1.).unwrap();let pixel=|x:usize,y:usize|{let at=(y*bm.width as usize+x)*4;&bm.rgba[at..at+3]};assert_eq!(pixel(190,140),if page==0 {&[232,242,255]}else if page==1 {&[255,255,255]}else {&[30,180,60]});assert_eq!(pixel(20,20),if page==1 {&[255,255,255]}else {&[30,180,60]});assert!(bm.rgba.as_chunks::<4>().0.iter().any(|p|p[0]>180&&p[1]<80&&p[2]<80));}}
    }

    #[test]
    fn slides_picture_pdf_uses_frame_semantics_for_pptx_with_and_without_crop() {
        let mut p=Presentation::new();p.slides[0].shapes.clear();
        let mut png=std::io::Cursor::new(vec![]);image::RgbImage::new(8,8).write_to(&mut png,image::ImageFormat::Png).unwrap();
        let (part,id)=p.add_image(0,png.into_inner(),"png");
        for (i,crop) in ["<a:srcRect l=\"12500\"/>",""].into_iter().enumerate() {
            let xml=format!("<p:pic><p:nvPicPr><p:cNvPr id=\"{}\" name=\"Picture\"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"{id}\"/>{crop}<a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"3657600\" cy=\"2743200\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",i+1);
            let mut s=pureoffice_slides::Shape::from_xml(i as u32+1,"Picture",&xml);s.kind=Kind::Picture;s.image=Some(part.clone());s.embed=Some(id.clone());p.slides[0].shapes.push(s);
        }
        p.slides[0].dirty=true;let bytes=p.save_as(pureoffice_opc::FileKind::Pptx).unwrap();let q=Presentation::open(&bytes).unwrap();assert_eq!(q.slides[0].shapes[0].picture_crop(),Some([0.125,0.,0.,0.]));assert_eq!(q.slides[0].shapes[1].picture_crop(),None);
        let doc=slides_doc(&q);let pictures:Vec<_>=doc.pages[0].items.iter().filter_map(|i|if let Item::Picture {w,h,crop,..}=i {Some((*w,*h,*crop))} else {None}).collect();assert_eq!(pictures,vec![(288.,216.,Some([0.125,0.,0.,0.])),(288.,216.,None)]);
    }

    #[test]
    fn exports_a_deck() {
        let mut p = Presentation::new();
        p.slides[0].shapes[0].text = Some(pureoffice_slides::TextBody { paras: vec![pureoffice_slides::Para { runs: vec![pureoffice_slides::Run { text: "年度工作总结".into(), ..Default::default() }], def_size: 44., ..Default::default() }], scale: 1., ..Default::default() });
        p.add_slide(None, None);
        let mut star = pureoffice_slides::Shape::new(40, "Star", "star5", (0, 0, 2_000_000, 2_000_000));
        star.fill = Some(0x000000);
        star.rot = 20.;
        p.slides[1].shapes.push(star);
        let doc = slides_doc(&p);
        assert!(doc.pages[1].items.iter().any(|i| matches!(i, pureoffice_core::pdf::Item::Poly { closed: true, .. })));
        assert_eq!((doc.w as i32, doc.h as i32), (960, 540));
        let (pages, ink) = inked(pureoffice_core::pdf::render(&doc).unwrap());
        assert_eq!(pages, 2);
        assert!(ink > 200, "the title is drawn ({ink} dark px)");
    }

    #[test]
    fn exports_gradient_as_image_with_searchable_text() {
        let mut p=Presentation::new();
        p.slides[0].shapes.clear();
        let mut shape=pureoffice_slides::Shape::new(40,"Gradient","rect",(100_000,100_000,5_080_000,1_270_000));
        shape.fill_grad=Some(Gradient {stops:vec![(0xFF0000,0.),(0x00FF00,0.5),(0x0000FF,1.)],..Default::default()});
        shape.text=Some(pureoffice_slides::TextBody {paras:vec![pureoffice_slides::Para {runs:vec![pureoffice_slides::Run {text:"Searchable gradient".into(),..Default::default()}],def_size:20.,..Default::default()}],scale:1.,..Default::default()});
        p.slides[0].shapes.push(shape);
        let doc=slides_doc(&p);
        assert!(doc.pages[0].items.iter().any(|i|matches!(i,Item::Image {..})));
        assert!(doc.pages[0].items.iter().any(|i|matches!(i,Item::Text {spans,..} if spans.iter().any(|s|s.text.contains("Searchable gradient")))));
        let pdf=pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).unwrap()).unwrap();
        assert!(pdf.text(0).contains("Searchable gradient"));
        assert!(pdf.render(0,1.).is_some());
    }

    #[test]
    fn exports_inner_and_outer_text_shadows_with_searchable_glyphs() {
        for inner in [false,true] {
            let mut p=Presentation::new();let mut s=pureoffice_slides::Shape::new(44,"Text shadow","rect",(500_000,1_000_000,3_810_000,1_270_000));
            s.rot=37.;s.shadow=Some(pureoffice_slides::ShadowSpec {color:0x0000FF,alpha:0.6,blur:50800,dist:38100,dir:45.,inner,..Default::default()});
            s.text=Some(pureoffice_slides::TextBody {paras:vec![pureoffice_slides::Para {runs:vec![pureoffice_slides::Run {text:"Shadow glyph".into(),..Default::default()}],def_size:24.,..Default::default()}],scale:1.,..Default::default()});
            p.slides[0].shapes=vec![s];let doc=slides_doc(&p);let image=|i:&Item|matches!(i,Item::Image {..});let layer=if inner {doc.pages[0].items.iter().rposition(image)} else {doc.pages[0].items.iter().position(image)}.unwrap();let text=doc.pages[0].items.iter().position(|i|matches!(i,Item::Transform {..})).unwrap();assert_eq!(layer>text,inner);
            let pdf=pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).unwrap()).unwrap();assert!(pdf.text(0).contains("Shadow glyph"));assert!(pdf.render(0,1.).is_some());
        }
    }

    #[test]
    fn opaque_rect_body_covers_overlapping_outer_shadow() {
        let emu=|pt:f32|(pt*EMU_PER_PT as f32).round() as i64;
        let mut p=Presentation::new();p.slides[0].shapes.clear();
        let mut s=pureoffice_slides::Shape::new(45,"Shadow overlap","rect",(emu(100.),emu(100.),emu(200.),emu(120.)));
        s.fill=Some(0xE02010);
        s.shadow=Some(pureoffice_slides::ShadowSpec {color:0x1020E0,alpha:1.,blur:0,dist:emu(30.),dir:0.,..Default::default()});
        p.slides[0].shapes.push(s);
        let pdf=pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&slides_doc(&p)).unwrap()).unwrap();
        let bm=pdf.render(0,1.).unwrap();
        let at=|x:usize,y:usize| {let i=(y*bm.width as usize+x)*4;[bm.rgba[i],bm.rgba[i+1],bm.rgba[i+2],bm.rgba[i+3]]};
        let body=at(200,150);assert!(body[0]>200&&body[1]<70&&body[2]<70,"body must cover the overlapping shadow: {body:?}");
        let outside=at(315,150);assert!(outside[2]>150&&outside[0]<80&&outside[1]<80,"offset shadow must remain visible outside the body: {outside:?}");
    }

    #[test]
    fn exports_freeform_curves_with_flags_endpoints_and_transforms() {
        let geometry = Geometry { paths: vec![
            Path { segments: vec![Segment::Move((0.1, 0.5)), Segment::Cubic((0.1, 0.05), (0.9, 0.05), (0.9, 0.5))], fill: false, stroke: true },
            Path { segments: vec![Segment::Move((0.2, 0.2)), Segment::Line((0.8, 0.2)), Segment::Line((0.8, 0.8)), Segment::Close], fill: true, stroke: false },
        ] };
        let mut p = Presentation::new();
        p.slides[0].shapes.clear();
        let mut s = pureoffice_slides::Shape::new(41, "Curve", "custom", (100_000, 200_000, 2_000_000, 1_000_000));
        s.freeform = Some(geometry.clone());
        s.fill = Some(0x123456);
        s.line = Some((0x000000, 2.25));
        s.rot = 90.;
        s.flip_h = true;
        s.flip_v = true;
        p.slides[0].shapes.push(s.clone());
        let doc = slides_doc(&p);
        let polys: Vec<_> = doc.pages[0].items.iter().filter_map(|i| if let Item::Poly { pts, closed, fill, stroke, .. } = i { Some((pts, closed, fill, stroke)) } else { None }).collect();
        assert_eq!(polys.len(), 2);
        assert!(polys[0].0.len() > 12, "the cubic is adaptively tessellated");
        assert!(!*polys[0].1 && polys[0].2.is_none() && polys[0].3.is_some());
        assert!(*polys[1].1 && polys[1].2.is_some() && polys[1].3.is_none());
        let (x, y, w, h) = (s.x as f32 / EMU_PER_PT as f32, s.y as f32 / EMU_PER_PT as f32, s.w as f32 / EMU_PER_PT as f32, s.h as f32 / EMU_PER_PT as f32);
        let expected = geometry.outlines(w, h);
        for (actual, point) in [(polys[0].0[0], expected[0].outline.pts[0]), (*polys[0].0.last().unwrap(), *expected[0].outline.pts.last().unwrap())] {
            let transformed = pureoffice_slides::geom::transform(&expected[0].outline, w, h, s.rot, s.flip_h, s.flip_v);
            let index = if point == expected[0].outline.pts[0] { 0 } else { transformed.pts.len() - 1 };
            assert!((actual.0 - (x + transformed.pts[index].0)).abs() < 0.01);
            assert!((actual.1 - (y + transformed.pts[index].1)).abs() < 0.01);
        }
    }

    #[test]
    fn exports_a_workbook() {
        let mut w = Workbook::new("t");
        for r in 1..=120 {
            w.model.set_user_input(0, r, 1, &format!("第{r}行")).unwrap();
            w.model.set_user_input(0, r, 2, &r.to_string()).unwrap();
        }
        w.model.evaluate();
        let doc = sheet_doc(&w);
        assert!(doc.pages.len() >= 2, "120 rows span pages");
        let (_, ink) = inked(pureoffice_core::pdf::render(&doc).unwrap());
        assert!(ink > 200);
    }

    #[test]
    fn exports_chart_and_smartart_inside_nested_groups() {
        use pureoffice_opc::chart::{Chart,ChartKind,Series};
        use pureoffice_slides::smartart::{SmartArt,Layout};
        let chart=Chart { title:"Revenue chart".into(),kind:ChartKind::Column,categories:vec!["North".into(),"South".into()],series:vec![Series { name:"Sales".into(),values:vec![Some(-5.),Some(12.)],category_formula:None,value_formula:None,plot:None,x:None }],colors:vec![] };
        let mut p=Presentation::new(); p.slides[0].shapes.clear(); p.add_chart(0,chart.clone()).unwrap();
        let diagram=SmartArt::from_text(Layout::Process,"Start\nFinish").unwrap(); p.add_smart_art(0,diagram).unwrap();
        let mut inner=pureoffice_slides::Shape::new(100,"inner","rect",(0,0,1,1)); inner.kind=Kind::Group; inner.children=std::mem::take(&mut p.slides[0].shapes);
        let mut outer=pureoffice_slides::Shape::new(101,"outer","rect",(0,0,1,1)); outer.kind=Kind::Group; outer.children.push(inner); p.slides[0].shapes.push(outer);
        let doc=slides_doc(&p);
        let labels=doc.pages[0].items.iter().filter_map(|i|if let Item::Text { spans,.. }=i { Some(spans.iter().map(|s|s.text.as_str()).collect::<String>()) } else { None }).collect::<Vec<_>>();
        assert!(labels.iter().any(|s|s=="Revenue chart")); assert!(labels.iter().any(|s|s=="Finish"));
        let pdf=pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).unwrap()).unwrap();
        assert!(pdf.text(0).contains("Revenue")); assert!(pdf.text(0).contains("Finish"));
        let mut wb=Workbook::new("Charts"); wb.add_chart(0,chart,None);
        let doc=sheet_doc(&wb); assert!(!doc.pages[0].items.is_empty());
        assert!(pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).unwrap()).unwrap().text(0).contains("Revenue"));
    }

    #[test]
    fn smartart_pdf_palette_outline_shadow() {
        use pureoffice_slides::smartart::{SmartArt,Layout,Style};
        let mut art=SmartArt::from_text(Layout::Process,"Start\nFinish").unwrap(); art.colors=vec![crate::theme::craft::B500,crate::theme::craft::O500]; art.style=Style::Outline;
        let items=diagram_items(&art,0.,0.,400.,200.);
        let shapes=items.iter().filter_map(|i|if let Item::Poly {fill,stroke,..}=i {Some((fill,stroke))} else {None}).collect::<Vec<_>>(); assert_eq!(shapes.len(),2); assert!(shapes.iter().all(|(fill,stroke)|fill.is_none() && stroke.is_some()));
        let text=items.iter().filter_map(|i|if let Item::Text {spans,..}=i {Some(spans[0].color)} else {None}).collect::<Vec<_>>(); assert_eq!(text[0].r,rgba(art.colors[0]).r); assert_eq!(text[1].b,rgba(art.colors[1]).b);
        art.style=Style::Shadow; let items=diagram_items(&art,0.,0.,400.,200.); assert_eq!(items.iter().filter(|i|matches!(i,Item::Poly {fill:Some(c),..} if c.a==0.18)).count(),2);
    }

    #[test]
    fn smartart_pdf_emits_route_segments_and_skips_degenerate_paths(){
        use pureoffice_slides::smartart::{Connection,ElbowAxis,Frame,Layout,SmartArt};
        let edge=Connection{source:1,target:2};let mut art=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();art.set_connections(Some(vec![edge])).unwrap();art.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.6,0.6,0.2,0.2)).unwrap();art.set_connection_route(edge,Some(ElbowAxis::Horizontal)).unwrap();
        let path=art.connector_paths()[0].clone();let items=diagram_items(&art,0.,0.,100.,50.);let lines=items.iter().filter_map(|item|if let Item::Line{x0,y0,x1,y1,..}=item{Some((*x0,*y0,*x1,*y1))}else{None}).collect::<Vec<_>>();assert_eq!(lines.len(),path.len()-1);
        for (line,segment) in lines.iter().zip(path.windows(2)){assert!((line.0-segment[0].0*100.).abs()<1e-4&&(line.1-segment[0].1*50.).abs()<1e-4&&(line.2-segment[1].0*100.).abs()<1e-4&&(line.3-segment[1].1*50.).abs()<1e-4);}
        art.set_connection_waypoints(edge,vec![(0.4,0.32),(0.6,0.66)]).unwrap();let path=art.connector_paths()[0].clone();let items=diagram_items(&art,0.,0.,100.,50.);let lines=items.iter().filter_map(|item|if let Item::Line{x0,y0,x1,y1,..}=item{Some((*x0,*y0,*x1,*y1))}else{None}).collect::<Vec<_>>();assert_eq!(lines.len(),path.len()-1);for (line,segment) in lines.iter().zip(path.windows(2)){assert!((line.0-segment[0].0*100.).abs()<1e-4&&(line.1-segment[0].1*50.).abs()<1e-4&&(line.2-segment[1].0*100.).abs()<1e-4&&(line.3-segment[1].1*50.).abs()<1e-4);}
        let mut touching=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();touching.set_connections(Some(vec![edge])).unwrap();touching.set_node_frame(1,Frame::new(0.1,0.2,0.2,0.2)).unwrap();touching.set_node_frame(2,Frame::new(0.3,0.2,0.2,0.2)).unwrap();touching.set_connection_route(edge,Some(ElbowAxis::Horizontal)).unwrap();assert_eq!(touching.connector_paths()[0].len(),1);assert!(diagram_items(&touching,0.,0.,100.,50.).iter().all(|item|!matches!(item,Item::Line{..})));
    }

    #[test]
    fn long_text_prints_over_the_empty_cells_beside_it() {
        // F is on the second page and the last used column; G is empty.
        let mut wb=Workbook::new("Run on");
        for (c,t) in ["Region","Item","Sales","Cost","Profit","Formula witness"].into_iter().enumerate() {wb.model.set_user_input(0,1,c as i32+1,t).unwrap();wb.model.set_user_input(0,2,c as i32+1,"1").unwrap();}
        wb.model.set_columns_width(0,1,1,300.).unwrap();
        let name=wb.sheet_name(0).unwrap();wb.print.insert(name.clone(),pureoffice_sheet::PageSetup {grid:true,..Default::default()});
        fn clip<'a>(items:&'a [Item],text:&str)->Option<(f32,f32,&'a Item)> {items.iter().find_map(|i|match i {
            Item::Clip {x,w,items,..} if items.iter().any(|i|matches!(i,Item::Text {spans,..} if spans[0].text==text))=>Some((*x,*w,i)),
            Item::Clip {items,..}|Item::Transform {items,..}=>clip(items,text),_=>None})}
        let measured=|t:&str|pureoffice_core::pdf::text_width(&[pureoffice_core::pdf::Span {font:crate::sheet::text::font_family("").into(),..span(t.into(),crate::sheet::text::font_px(11),false,false,false,0)}]);
        assert!(measured("Formula witness")+6.>90.,"too long for the default column");
        let doc=sheet_doc(&wb);assert_eq!(doc.pages.len(),2);
        let (x,w,_)=clip(&doc.pages[1].items,"Formula witness").unwrap();assert_eq!((x,w),(0.,180.),"over F1 and the empty G1");
        assert_eq!(clip(&doc.pages[0].items,"Region").unwrap().1,300.);
        for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] {let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();assert!(pdf.text(1).contains("Formula witness"),"{:?}",pdf.text(1));}
        // Something in G1 stops it at the cell's edge again.
        wb.model.set_user_input(0,1,7,"x").unwrap();
        assert_eq!(clip(&sheet_doc(&wb).pages[1].items,"Formula witness").unwrap().1,90.);
        // Cut by a page break, it goes on on the next page.
        wb.model.set_user_input(0,1,7,"").unwrap();wb.insert_page_break(0,1,7);
        let doc=sheet_doc(&wb);assert_eq!(doc.pages.len(),3);
        assert_eq!(clip(&doc.pages[1].items,"Formula witness").map(|c|(c.0,c.1)),Some((0.,90.)));
        assert_eq!(clip(&doc.pages[2].items,"Formula witness").map(|c|(c.0,c.1)),Some((90.,90.)));
    }

    #[test]
    fn exports_per_sheet_paper_orientation_and_fit_settings() {
        let mut wb=Workbook::new("Pages");
        for r in 1..=100 { wb.model.set_user_input(0,r,1,&r.to_string()).unwrap(); }
        let first=wb.sheet_name(0).unwrap();
        wb.print.insert(first,pureoffice_sheet::PageSetup { paper:1,landscape:true,fit:true,headings:true,grid:true,..Default::default() });
        wb.model.new_sheet().unwrap(); wb.model.set_user_input(1,1,1,"Second sheet").unwrap();
        let second=wb.sheet_name(1).unwrap(); wb.print.insert(second,pureoffice_sheet::PageSetup { paper:8,..Default::default() });
        let doc=sheet_doc(&wb); assert_eq!(doc.pages.len(),2); assert_eq!(doc.pages[0].size,Some((792.,612.))); assert_eq!(doc.pages[1].size,Some((842.,1191.)));
        for bytes in [pureoffice_core::pdf::render(&doc).unwrap(),pureoffice_core::pdf_portable::render(&doc).unwrap()] {
            let pdf=pureoffice_pdf::Pdf::open(bytes).unwrap(); assert_eq!(pdf.pages,vec![(792.,612.),(842.,1191.)]); assert!(pdf.text(0).contains("100"));
        }
    }

    #[test]
    fn anchored_charts_share_sheet_pages_and_clip_across_page_edges() {
        use pureoffice_opc::chart::ChartKind;
        use pureoffice_sheet::ChartRect;
        let mut wb=Workbook::new("Anchored"); wb.fill(0,&[vec!["Month".into(),"Sales".into()],vec!["Jan".into(),"10".into()],vec!["Feb".into(),"20".into()]]).unwrap();
        let mut chart=wb.chart_from_range(0,(1,1,3,2),ChartKind::Column).unwrap(); chart.title="Anchor chart".into(); chart.colors=vec![Some(0x123456)];
        let part=wb.add_chart(0,chart,Some((1,1,3,2))).unwrap(); wb.set_chart_rect(&part,ChartRect { x:100.,y:100.,width:300.,height:180. }).unwrap();
        let first=sheet_doc(&wb); assert_eq!(first.pages.len(),1,"No detached chart page");
        let clip=first.pages[0].items.iter().find_map(|i|if let Item::Clip { x,y,items,.. }=i && items.iter().any(|i|matches!(i,Item::Rect {w,h,..} if *w==225. && *h==135.)) { Some((*x,*y,items)) } else { None }).unwrap();
        assert!(clip.2.iter().any(|i|matches!(i,Item::Rect { x,y,w,h,.. } if (*x-clip.0-75.).abs()<0.01 && (*y-clip.1-75.).abs()<0.01 && *w==225. && *h==135.)));
        // One that fits on a page goes to the next page whole; a wider one is cut.
        for (width,pages) in [(500.,1),(800.,2)] {
            wb.set_chart_rect(&part,ChartRect { x:450.,y:100.,width,height:180. }).unwrap();
            let doc=sheet_doc(&wb); assert!(doc.pages.len()>1); assert_eq!(doc.pages.iter().filter(|p|p.items.iter().any(|i|matches!(i,Item::Clip { .. }))).count(),pages,"{width}");
        }
        let doc=sheet_doc(&wb);
        for render in [pureoffice_core::pdf::render,pureoffice_core::pdf_portable::render] { let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap(); assert_eq!(pdf.len(),doc.pages.len()); assert!(pdf.render(1,1.).is_some()); }
    }
}
