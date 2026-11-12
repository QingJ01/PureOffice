use super::*;
use crate::tables::{Border,CellStyle};
use std::collections::BTreeMap;

fn properties(b:&[u8],sp:&Rec)->Option<Result<Vec<i64>,()>> {
    for opt in records(b,sp.start,sp.end).into_iter().filter(|r|matches!(r.ty,0xF00B|0xF122)) {
        let n=opt.inst as usize;if opt.end-opt.start<n*6 {continue;}let mut table=false;let mut rows=None;let mut complex=opt.start+n*6;
        for i in 0..n {let at=opt.start+i*6;let key=u16_at(b,at);let value=u32_at(b,at+2) as usize;if key&0x3FFF==0x039F&&value&1!=0 {table=true;}
            if key&0x8000==0 {continue;}
            if key&0x3FFF==0x03A0 {rows=Some((|| {if complex+6>opt.end {return Err(());}let count=u16_at(b,complex) as usize;let alloc=u16_at(b,complex+2) as usize;let size=u16_at(b,complex+4);if count==0||count>256||alloc<count||size!=4||!matches!(value,v if v==count*4||v==count*4+6)||complex+6+count*4>opt.end {return Err(());}
                let values:Vec<i64>=(0..count).map(|j|u32_at(b,complex+6+j*4) as i32 as i64).collect();if values.iter().any(|v|*v<=0) {return Err(());}Ok(values)
            })());}
            complex=match complex.checked_add(value) {Some(v) if v<=opt.end=>v,_=>opt.end};
        }if table {return Some(rows.unwrap_or(Err(())));}
    }None
}

fn coords(b:&[u8],r:&Rec)->Option<[i64;4]> {
    if r.end-r.start>=16 {Some(std::array::from_fn(|i|u32_at(b,r.start+i*4) as i32 as i64))}
    else if r.end-r.start>=8 {Some([i16_at(b,r.start+2) as i64,i16_at(b,r.start) as i64,i16_at(b,r.start+4) as i64,i16_at(b,r.start+6) as i64])} else {None}
}

pub(super) fn read(b:&[u8],parent:&Rec,g:&mut Shape) {
    let Some(pat)=child(b,parent,0xF004) else {return;};let Some(rows)=properties(b,&pat) else {return;};
    let mut scale_y=1.;
    if let (Some(space),Some(anchor))=(child(b,&pat,0xF009).and_then(|r|coords(b,&r)),child(b,&pat,0xF010).or_else(||child(b,&pat,0xF00F)).and_then(|r|coords(b,&r))) {
        let [sx,sy,ex,ey]=space;let [ax,ay,bx,by]=anchor;if ex>sx&&ey>sy&&bx>ax&&by>ay {
            let scale_x=(bx-ax) as f64/(ex-sx) as f64;scale_y=(by-ay) as f64/(ey-sy) as f64;
            for s in &mut g.children {s.x=((ax as f64+(s.x as f64/EMU_PER_MU-sx as f64)*scale_x)*EMU_PER_MU).round() as i64;s.y=((ay as f64+(s.y as f64/EMU_PER_MU-sy as f64)*scale_y)*EMU_PER_MU).round() as i64;s.w=(s.w as f64*scale_x).round() as i64;s.h=(s.h as f64*scale_y).round() as i64;}
            g.x=(ax as f64*EMU_PER_MU).round() as i64;g.y=(ay as f64*EMU_PER_MU).round() as i64;g.w=((bx-ax) as f64*EMU_PER_MU).round() as i64;g.h=((by-ay) as f64*EMU_PER_MU).round() as i64;
        }
    }
    g.table_rows=rows.as_ref().map(|rows|rows.iter().map(|h|(*h as f64*EMU_PER_MU*scale_y).round() as i64).collect()).unwrap_or_default();
    let result=(|| {
        let rows=rows?;let cells:Vec<_>=g.children.iter().filter(|s|s.geom!="line"&&s.kind==Kind::Shape&&s.w>0&&s.h>0).collect();if cells.is_empty()||cells.len()>65536||g.children.iter().any(|s|s.kind!=Kind::Shape) {return Err(());}
        if cells.iter().any(|s|s.geom!="rect"||s.rot!=0.||s.flip_h||s.flip_v) {return Err(());}let tol=(EMU_PER_MU*2.).ceil() as i64;if g.children.iter().any(|s|s.geom=="line"&&s.line.is_some()&&s.w.abs()>tol&&s.h.abs()>tol) {return Err(());}
        let mut xs:Vec<_>=cells.iter().flat_map(|s|[s.x,s.x+s.w]).collect();let mut ys:Vec<_>=cells.iter().flat_map(|s|[s.y,s.y+s.h]).collect();let top=*ys.iter().min().ok_or(())?;
        let heights:Vec<_>=rows.iter().map(|h|(*h as f64*EMU_PER_MU*scale_y).round() as i64).collect();let mut y=top;for h in &heights {ys.push(y);y+=h;}ys.push(y);
        for line in g.children.iter().filter(|s|s.geom=="line"&&s.line.is_none()&&s.w==0) {xs.push(line.x);}
        let coalesce=|v:&mut Vec<i64>| {v.sort();let mut previous=None;v.retain(|x| {if previous.is_some_and(|p|*x-p<=tol) {false}else{previous=Some(*x);true}});};coalesce(&mut xs);coalesce(&mut ys);let nr=ys.len()-1;let nc=xs.len()-1;
        if nr!=rows.len()||nr>256||nc==0||nc>256||heights.iter().zip(ys.windows(2)).any(|(h,y)|(h-(y[1]-y[0])).abs()>tol) {return Err(());}
        let locate=|edges:&[i64],v:i64|edges.iter().position(|e|(*e-v).abs()<=tol).ok_or(());
        let mut text=vec![vec![TextBody {scale:1.,..Default::default()};nc];nr];let mut styles=vec![vec![CellStyle::default();nc];nr];let mut seen=vec![vec![false;nc];nr];let mut spans=vec![];
        let mut horizontal:BTreeMap<i64,Vec<&Shape>>=BTreeMap::new();let mut vertical:BTreeMap<i64,Vec<&Shape>>=BTreeMap::new();for line in g.children.iter().filter(|s|s.geom=="line") {if line.h.abs()<=tol {horizontal.entry(line.y).or_default().push(line);}else if line.w.abs()<=tol {vertical.entry(line.x).or_default().push(line);}}
        for cell in cells {let r=locate(&ys,cell.y)?;let c=locate(&xs,cell.x)?;let end_r=locate(&ys,cell.y+cell.h)?;let end_c=locate(&xs,cell.x+cell.w)?;if r>=end_r||c>=end_c {return Err(());}for row in seen.iter_mut().take(end_r).skip(r) {for slot in row.iter_mut().take(end_c).skip(c) {if std::mem::replace(slot,true) {return Err(());}}}spans.push((r,c,end_r-r,end_c-c));
            if vertical.range(cell.x+tol+1..(cell.x+cell.w-tol).max(cell.x+tol+1)).flat_map(|(_,v)|v).any(|l|l.line.is_some()&&l.y<cell.y+cell.h-tol&&l.y+l.h>cell.y+tol)||horizontal.range(cell.y+tol+1..(cell.y+cell.h-tol).max(cell.y+tol+1)).flat_map(|(_,v)|v).any(|l|l.line.is_some()&&l.x<cell.x+cell.w-tol&&l.x+l.w>cell.x+tol) {return Err(());}
            text[r][c]=cell.text.clone().unwrap_or_else(||TextBody {scale:1.,..Default::default()});let mut style=CellStyle {fill:cell.fill,borders:[cell.line.map(|(color,width)|Border {color,width});4],..Default::default()};
            for (side,axis,pos,start,end) in [(0,&vertical,cell.x,cell.y,cell.y+cell.h),(1,&horizontal,cell.y,cell.x,cell.x+cell.w),(2,&vertical,cell.x+cell.w,cell.y,cell.y+cell.h),(3,&horizontal,cell.y+cell.h,cell.x,cell.x+cell.w)] {for line in axis.range(pos-tol..=pos+tol).flat_map(|(_,lines)|lines) {let Some((color,width))=line.line else {continue;};let (from,to)=if side==0||side==2 {(line.y,line.y+line.h)} else {(line.x,line.x+line.w)};if from<=start+tol&&to>=end-tol {style.borders[side]=Some(Border {color,width});}}}for row in styles.iter_mut().take(end_r).skip(r) {for st in row.iter_mut().take(end_c).skip(c) {*st=style.clone();}}
        }if seen.iter().flatten().any(|v|!*v) {return Err(());}Ok((text,styles,xs.windows(2).map(|x|x[1]-x[0]).collect::<Vec<_>>(),heights,spans))
    })();
    match result {Ok((text,styles,widths,heights,spans))=> {g.kind=Kind::Table;g.table=text;g.table_cells=styles;g.table_cols=widths;g.table_rows=heights;for (r,c,rs,cs) in spans {g.span(r,c,rs,cs);}g.children.clear();g.dirty=true;},Err(())=>g.table_losses.push("表格矩形重叠、缺口、非网格或损坏；保留绘图组 / Merged rectangles overlap, leave gaps, are non-grid or malformed; drawing group retained".into())}
    for shape in records(b,parent.start,parent.end).into_iter().filter(|r|r.ty==0xF004) {if let Some(opt)=child(b,&shape,0xF00B)&&opt.end-opt.start>=opt.inst as usize*6 {for i in 0..opt.inst as usize {let at=opt.start+i*6;let key=u16_at(b,at)&0x3FFF;let value=u32_at(b,at+2);if value!=0 {let loss=match key {0x0180=>Some("复杂单元格填充 / Complex cell fill"),0x01CE|0x01CD=>Some("非实线或复合边框 / Dashed or compound border"),0x0004=>Some("旋转单元格 / Rotated cell"),0x0081..=0x0084=>Some("单元格边距 / Cell margins"),_=>None};if let Some(loss)=loss {g.table_losses.push(loss.into());}}}}}g.table_losses.sort();g.table_losses.dedup();
}

pub(super) fn metadata(s:&Shape)->Vec<u8> {
    let hs=if s.kind==Kind::Group {s.table_rows.clone()}else{s.table_heights()};let n=hs.len().min(256);let mut array=(n as u16).to_le_bytes().to_vec();array.extend_from_slice(&(n as u16).to_le_bytes());array.extend_from_slice(&4u16.to_le_bytes());for h in hs.iter().take(n) {array.extend_from_slice(&((*h as f64/EMU_PER_MU).round() as i32).to_le_bytes());}
    let mut props=0x039Fu16.to_le_bytes().to_vec();props.extend_from_slice(&1u32.to_le_bytes());props.extend_from_slice(&0x83A0u16.to_le_bytes());props.extend_from_slice(&(array.len() as u32).to_le_bytes());props.extend_from_slice(&array);rec(3,2,0xF122,&props)
}

pub(super) fn cells(s:&Shape)->Vec<Shape> {
    let mut out=vec![];
    for (r,row) in s.table.iter().enumerate() {for (c,text) in row.iter().enumerate() {let Some((x,y,w,h))=s.cell_rect(r,c) else {continue;};let st=s.cell_style(r,c);let mut cell=Shape::new(0,"Cell","rect",(x,y,w,h));cell.fill=st.fill;cell.text=Some(text.clone());out.push(cell);
        for (i,b) in st.borders.into_iter().enumerate() {if let Some(b)=b {let rect=match i {0=>(x,y,0,h),1=>(x,y,w,0),2=>(x+w,y,0,h),_=>(x,y+h,w,0)};let mut line=Shape::new(0,"Border","line",rect);line.line=Some((b.color,b.width));out.push(line);}}
    }}if s.table_spans().is_some_and(|spans|spans.iter().any(|s|s.2>1||s.3>1)) {let mut x=s.x;for width in s.table_widths().iter().take(s.table_widths().len().saturating_sub(1)) {x+=width;out.push(Shape::new(0,"Grid column","line",(x,s.y,0,s.h)));}}out
}
