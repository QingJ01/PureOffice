use crate::*;

#[derive(Clone,Copy,Debug,PartialEq)]
pub struct Border {pub color:Rgb,pub width:f32}

#[derive(Clone,Debug,PartialEq)]
pub struct CellStyle {
    pub fill:Option<Rgb>,
    /// Left, top, right, bottom; None means no border.
    pub borders:[Option<Border>;4],
    pub grid_span:usize,
    pub row_span:usize,
    pub h_merge:bool,
    pub v_merge:bool,
}

impl Default for CellStyle {fn default()->Self {Self {fill:None,borders:[None;4],grid_span:1,row_span:1,h_merge:false,v_merge:false}}}

pub fn sizes(total:i64,values:&[i64],n:usize)->Vec<i64> {
    if n==0 {return vec![];}
    let weights:Vec<f64>=(0..n).map(|i|values.get(i).copied().filter(|v|*v>0).unwrap_or((total/n as i64).max(1)) as f64).collect();let sum:f64=weights.iter().sum();let mut pos=0.;let mut previous=0;
    weights.into_iter().map(|v| {pos+=v;let end=(pos/sum*total.max(1) as f64).round() as i64;let width=end-previous;previous=end;width}).collect()
}

impl Shape {
    /// 插入 › 表格: `rows`×`cols` empty cells in the banded default style, an
    /// `accent` header row with white bold text over two light tints of it.
    /// The header's style rides an empty run: typed text copies the first run.
    pub fn new_table(id:u32,frame:(i64,i64,i64,i64),rows:usize,cols:usize,accent:Rgb)->Shape {
        let tint=|keep:f32|[16,8,0].into_iter().map(|sh| {let c=((accent>>sh)&0xFF) as f32;((c*keep+255.*(1.-keep)).round() as u32)<<sh}).sum::<u32>();
        let (rows,cols)=(rows.max(1),cols.max(1));let mut s=Shape::new(id,&format!("表格 {id}"),"rect",frame);s.kind=Kind::Table;
        let header=vec![Run {bold:true,color:Some(0xFFFFFF),..Default::default()}];
        s.table=(0..rows).map(|r|vec![TextBody {paras:vec![Para {def_size:18.,runs:if r==0 {header.clone()} else {vec![]},..Default::default()}],scale:1.,color:if r==0 {0xFFFFFF} else {0x000000},own_color:crate::Hint(r==0),..Default::default()};cols]).collect();
        let rule=Some(Border {color:0xFFFFFF,width:1.});
        s.table_cells=(0..rows).map(|r|vec![CellStyle {fill:Some(match r {0=>accent,r if r%2==1=>tint(0.25),_=>tint(0.12)}),borders:[rule;4],..Default::default()};cols]).collect();s
    }
    pub fn table_widths(&self)->Vec<i64> {sizes(self.w,&self.table_cols,self.table.iter().map(Vec::len).max().unwrap_or(0))}
    pub fn table_heights(&self)->Vec<i64> {sizes(self.h,&self.table_rows,self.table.len())}
    pub fn cell_style(&self,r:usize,c:usize)->CellStyle {
        self.table_cells.get(r).and_then(|row|row.get(c)).cloned().unwrap_or_else(||CellStyle {fill:(r==0).then_some(0xDCE6F5),borders:[Some(Border {color:0x9E9E9E,width:0.75});4],..Default::default()})
    }
    pub fn cell_rect(&self,r:usize,c:usize)->Option<(i64,i64,i64,i64)> {
        self.table.get(r)?.get(c)?;let st=self.cell_style(r,c);if st.h_merge||st.v_merge {return None;}let ws=self.table_widths();let hs=self.table_heights();let (rs,cs)=(st.row_span,st.grid_span);if rs==0||cs==0||rs>hs.len()-r||cs>ws.len()-c {return None;}Some((self.x+ws[..c].iter().sum::<i64>(),self.y+hs[..r].iter().sum::<i64>(),ws[c..c+cs].iter().sum(),hs[r..r+rs].iter().sum()))
    }
    pub fn cell_at(&self,x:i64,y:i64)->Option<(usize,usize)> {
        if x<self.x||y<self.y||x>self.x+self.w||y>self.y+self.h {return None;}
        let index=|values:Vec<i64>,v:i64| {let mut pos=0;let last=values.len().saturating_sub(1);values.iter().position(|w| {pos+=*w;v<pos}).unwrap_or(last)};
        let r=index(self.table_heights(),y-self.y);let c=index(self.table_widths(),x-self.x);self.cell_anchor(r,c)
    }
    pub fn cell_anchor(&self,r:usize,c:usize)->Option<(usize,usize)> {
        self.table.get(r)?.get(c)?;let (mut ar,mut ac)=(r,c);
        loop {let st=self.cell_style(ar,ac);if st.h_merge {ac=ac.checked_sub(1)?;} else if st.v_merge {ar=ar.checked_sub(1)?;} else {return (r-ar<st.row_span&&c-ac<st.grid_span).then_some((ar,ac));}}
    }
    pub fn table_spans(&self)->Option<Vec<(usize,usize,usize,usize)>> {
        let nr=self.table.len();let nc=self.table.first()?.len();if nr==0||nc==0||self.table.iter().any(|r|r.len()!=nc) {return None;}let mut owners=vec![vec![None;nc];nr];let mut spans=vec![];
        for r in 0..nr {for c in 0..nc {let st=self.cell_style(r,c);if st.h_merge||st.v_merge {continue;}let (rs,cs)=(st.row_span,st.grid_span);if rs==0||cs==0||rs>nr-r||cs>nc-c {return None;}for row in owners.iter_mut().skip(r).take(rs) {for owner in row.iter_mut().skip(c).take(cs) {if owner.replace((r,c)).is_some() {return None;}}}spans.push((r,c,rs,cs));}}
        for (r,row) in owners.iter().enumerate() {for (c,owner) in row.iter().enumerate() {if *owner!=self.cell_anchor(r,c) {return None;}let st=self.cell_style(r,c);let (ar,ac)=(*owner)?;if st.h_merge&&c==ac||st.v_merge&&r==ar||st.grid_span==0||st.row_span==0||st.grid_span>1&&(c!=ac||st.grid_span!=self.cell_style(ar,ac).grid_span)||st.row_span>1&&(r!=ar||st.row_span!=self.cell_style(ar,ac).row_span) {return None;}}}Some(spans)
    }
    pub(crate) fn span(&mut self,r:usize,c:usize,rs:usize,cs:usize) {for dr in 0..rs {for dc in 0..cs {let st=&mut self.table_cells[r+dr][c+dc];st.grid_span=if dc==0 {cs} else {1};st.row_span=if dr==0 {rs} else {1};st.h_merge=dc>0;st.v_merge=dr>0;}}}
    pub fn table_selection(&self,r0:usize,c0:usize,r1:usize,c1:usize)->Option<[usize;4]> {
        let spans=self.table_spans()?;let mut range=[r0.min(r1),c0.min(c1),r0.max(r1),c0.max(c1)];if range[2]>=self.table.len()||range[3]>=self.table[0].len() {return None;}
        loop {let old=range;for &(r,c,rs,cs) in &spans {if r<=range[2]&&r+rs>range[0]&&c<=range[3]&&c+cs>range[1] {range=[range[0].min(r),range[1].min(c),range[2].max(r+rs-1),range[3].max(c+cs-1)];}}if range==old {return Some(range);}}
    }
    pub fn table_merge(&mut self,range:[usize;4])->bool {
        if self.kind!=Kind::Table {return false;}
        let Some([r0,c0,r1,c1])=self.table_selection(range[0],range[1],range[2],range[3]) else {return false;};let original=self.cell_style(r0,c0);if original.row_span==r1-r0+1&&original.grid_span==c1-c0+1 {return false;}let spans=self.table_spans().unwrap();self.materialize_cells();let mut body=self.table[r0][c0].clone();body.paras.clear();
        for (r,c,_,_) in spans {if r<r0||r>r1||c<c0||c>c1 {continue;}let cell=&self.table[r][c];if cell.plain().is_empty() {continue;}let ratio=cell.scale.max(0.3)/body.scale.max(0.3);for mut p in cell.paras.clone() {p.def_size*=ratio;for run in &mut p.runs {run.size=run.size.map(|s|s*ratio);if run.color.is_none() {run.color=Some(cell.color);}}body.paras.push(p);}}
        let mut style=original;let right=self.cell_anchor(r0,c1).unwrap();let bottom=self.cell_anchor(r1,c0).unwrap();style.borders[2]=self.cell_style(right.0,right.1).borders[2];style.borders[3]=self.cell_style(bottom.0,bottom.1).borders[3];for r in r0..=r1 {for c in c0..=c1 {self.table[r][c]=TextBody {scale:1.,..Default::default()};self.table_cells[r][c]=style.clone();}}self.table[r0][c0]=body;self.span(r0,c0,r1-r0+1,c1-c0+1);self.dirty=true;true
    }
    pub fn table_unmerge(&mut self,range:[usize;4])->bool {
        if self.kind!=Kind::Table {return false;}
        let Some([r0,c0,r1,c1])=self.table_selection(range[0],range[1],range[2],range[3]) else {return false;};let spans=self.table_spans().unwrap();if !spans.iter().any(|&(r,c,rs,cs)|r>=r0&&r<=r1&&c>=c0&&c<=c1&&(rs>1||cs>1)) {return false;}self.materialize_cells();for (r,c,rs,cs) in spans {if r>=r0&&r<=r1&&c>=c0&&c<=c1 {for dr in 0..rs {for dc in 0..cs {self.span(r+dr,c+dc,1,1);}}}}self.dirty=true;true
    }
    fn materialize_cells(&mut self) {self.table_cells=self.table.iter().enumerate().map(|(r,row)|(0..row.len()).map(|c|self.cell_style(r,c)).collect()).collect();self.table_rows=self.table_heights();self.table_cols=self.table_widths();}
    pub fn set_cell_fill(&mut self,r:usize,c:usize,fill:Option<Rgb>)->bool {
        if self.kind!=Kind::Table {return false;}let Some((r,c))=self.cell_anchor(r,c) else {return false;};let st=self.cell_style(r,c);self.materialize_cells();for row in self.table_cells.iter_mut().skip(r).take(st.row_span) {for cell in row.iter_mut().skip(c).take(st.grid_span) {cell.fill=fill;}}self.dirty=true;true
    }
    pub fn table_axis(&mut self,row:bool,insert:bool,at:usize)->bool {
        let nr=self.table.len();let nc=self.table.first().map_or(0,Vec::len);let n=if row {nr} else {nc};
        if self.kind!=Kind::Table||n==0||nr>256||nc>256||self.table.iter().any(|r|r.len()!=nc)||at>n||(!insert&&(n==1||at==n))||(insert&&n==256) {return false;}
        let Some(spans)=self.table_spans() else {return false;};let merged:Vec<_>=spans.into_iter().filter(|s|s.2>1||s.3>1).map(|(r,c,rs,cs)|(r,c,rs,cs,self.table[r][c].clone(),self.cell_style(r,c))).collect();self.materialize_cells();
        if row {if insert {let styles=self.table_cells[at.min(nr-1)].clone();self.table.insert(at,vec![TextBody {scale:1.,..Default::default()};nc]);self.table_cells.insert(at,styles);self.table_rows.insert(at,self.table_rows[at.min(nr-1)]);} else {self.table.remove(at);self.table_cells.remove(at);self.table_rows.remove(at);}}
        else {for (cells,styles) in self.table.iter_mut().zip(&mut self.table_cells) {if insert {let style=styles[at.min(nc-1)].clone();cells.insert(at,TextBody {scale:1.,..Default::default()});styles.insert(at,style);} else {cells.remove(at);styles.remove(at);}}if insert {self.table_cols.insert(at,self.table_cols[at.min(nc-1)]);} else {self.table_cols.remove(at);}}
        for styles in &mut self.table_cells {for st in styles {st.grid_span=1;st.row_span=1;st.h_merge=false;st.v_merge=false;}}
        for (r,c,rs,cs,body,style) in merged {let (mut start,mut count)=if row {(r,rs)} else {(c,cs)};if insert {if at<=start {start+=1;}else if at<start+count {count+=1;}}else if at<start {start-=1;}else if at<start+count {count-=1;}
            if count==0 {continue;}let (r,c,rs,cs)=if row {(start,c,count,cs)}else{(r,start,rs,count)};self.table[r][c]=body;self.table_cells[r][c]=style;self.span(r,c,rs,cs);}
        self.table_rows=self.table_heights();self.table_cols=self.table_widths();self.dirty=true;true
    }
}

pub(crate) fn read(s:&mut Shape,tbl:&xml::El,ctx:&Ctx) {
    s.table_rows=tbl.els("tr").map(|r|r.int("h").unwrap_or(0)).collect();
    s.table_cells=tbl.els("tr").map(|row|row.els("tc").map(|tc| {
        let p=tc.el("tcPr");let mut style=CellStyle {fill:p.and_then(|p|fill(p,ctx.theme)),..Default::default()};
        style.grid_span=tc.attr("gridSpan").map(|v|v.parse().unwrap_or(0)).unwrap_or(1);style.row_span=tc.attr("rowSpan").map(|v|v.parse().unwrap_or(0)).unwrap_or(1);style.h_merge=tc.attr("hMerge").is_some_and(|v|matches!(v,"1"|"true"));style.v_merge=tc.attr("vMerge").is_some_and(|v|matches!(v,"1"|"true"));
        if ["hMerge","vMerge"].iter().any(|key|tc.attr(key).is_some_and(|v|!matches!(v,"1"|"true"|"0"|"false"))) {s.table_losses.push("损坏的合并标记 / Invalid merged-cell flag".into());}
        if p.is_some_and(|p|p.el("gradFill").is_some()||p.el("blipFill").is_some()||p.el("pattFill").is_some()) {s.table_losses.push("复杂单元格填充 / Complex cell fill".into());}
        if p.is_some_and(|p|p.find("alpha").is_some_and(|a|a.attr("val")!=Some("100000"))) {s.table_losses.push("填充或边框透明度 / Fill or border opacity".into());}
        for (i,key) in ["lnL","lnT","lnR","lnB"].into_iter().enumerate() {if let Some(line)=p.and_then(|p|p.el(key)) {if line.el("noFill").is_none() {style.borders[i]=fill(line,ctx.theme).map(|color|Border {color,width:line.int("w").unwrap_or(12700) as f32/EMU_PER_PT as f32});}
            if line.el("prstDash").is_some_and(|d|d.attr("val")!=Some("solid"))||line.attr("cmpd").is_some_and(|v|v!="sng") {s.table_losses.push("非实线或复合边框 / Dashed or compound border".into());}}}
        if p.is_some_and(|p|["lnL","lnR","lnT","lnB"].iter().any(|k|p.el(k).is_some_and(|l|l.el("gradFill").is_some()||l.el("pattFill").is_some()))) {s.table_losses.push("复杂边框填充 / Complex border fill".into());}
        if p.is_some_and(|p|["lnTlToBr","lnBlToTr"].iter().any(|k|p.el(k).is_some_and(|l|l.el("noFill").is_none()))||[("marL",91440),("marR",91440),("marT",45720),("marB",45720)].iter().any(|(k,v)|p.attr(k).is_some()&&p.int(k)!=Some(*v))||p.attr("vert").is_some_and(|v|v!="horz")||p.attr("anchor").is_some_and(|v|v!="t")) {s.table_losses.push("单元格边距、方向或对角线 / Cell margins, direction or diagonals".into());}style
    }).collect()).collect();
    if s.table_cols.len()!=s.table.first().map_or(0,Vec::len)||s.table_spans().is_none() {s.table_losses.push("损坏、重叠或超界的合并网格 / Merged grid is invalid, overlapping or out of bounds".into());}else {for (r,c,rs,cs) in s.table_spans().unwrap() {s.span(r,c,rs,cs);}}
    if tbl.el("tblPr").is_some_and(|p|p.el("tableStyleId").is_some()||p.el("tableStyle").is_some()) {s.table_losses.push("表格主题样式 / Table theme style".into());}s.table_losses.sort();s.table_losses.dedup();
}

/// A cell has no style to hold its own text colour: its runs name it.
fn cell_xml(t:&TextBody)->String {
    if !t.own_color.0 {return txbody_xml(t,"a:txBody");}
    let mut t=t.clone();for r in t.paras.iter_mut().flat_map(|p|&mut p.runs).filter(|r|r.link.is_none()) {r.color.get_or_insert(t.color);}txbody_xml(&t,"a:txBody")
}

pub(crate) fn xml(s:&Shape)->String {
    let grid:String=s.table_widths().iter().map(|w|format!("<a:gridCol w=\"{w}\"/>")).collect();let hs=s.table_heights();
    let rows:String=s.table.iter().enumerate().map(|(r,row)| {let cells:String=row.iter().enumerate().map(|(c,text)| {let st=s.cell_style(r,c);let mut props=String::new();for (name,index) in [("lnL",0),("lnR",2),("lnT",1),("lnB",3)] {props+=&match st.borders[index] {Some(b)=>format!("<a:{name} w=\"{}\"><a:solidFill><a:srgbClr val=\"{:06X}\"/></a:solidFill><a:prstDash val=\"solid\"/></a:{name}>",(b.width*EMU_PER_PT as f32).round() as i64,b.color),None=>format!("<a:{name}><a:noFill/></a:{name}>")};}props+=&st.fill.map(|color|format!("<a:solidFill><a:srgbClr val=\"{color:06X}\"/></a:solidFill>")).unwrap_or_else(||"<a:noFill/>".into());let attrs=format!(" gridSpan=\"{}\" rowSpan=\"{}\" hMerge=\"{}\" vMerge=\"{}\"",st.grid_span,st.row_span,u8::from(st.h_merge),u8::from(st.v_merge));format!("<a:tc{attrs}>{}<a:tcPr>{props}</a:tcPr></a:tc>",cell_xml(text))}).collect();format!("<a:tr h=\"{}\">{cells}</a:tr>",hs[r])}).collect();
    format!("<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{}\" name=\"{}\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr/><a:tblGrid>{grid}</a:tblGrid>{rows}</a:tbl></a:graphicData></a:graphic>{}</p:graphicFrame>",s.id,esc(&s.name),s.x,s.y,s.w,s.h,losses_xml(s))
}

pub(crate) fn losses_xml(s:&Shape)->String {
    if s.table_losses.is_empty() {return String::new();}let rows=s.table_rows.iter().map(i64::to_string).collect::<Vec<_>>().join(" ");let losses:String=s.table_losses.iter().map(|loss|format!("<po:loss value=\"{}\"/>",esc(loss))).collect();format!("<p:extLst><p:ext uri=\"urn:pureoffice:table-losses\"><po:tableLosses xmlns:po=\"urn:pureoffice:slides\" rows=\"{rows}\">{losses}</po:tableLosses></p:ext></p:extLst>")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grid()->Shape {let mut s=Shape::new(1,"spans","rect",(0,0,4000,4000));s.kind=Kind::Table;s.table=vec![vec![TextBody {scale:1.,..Default::default()};4];4];for r in 0..4 {for c in 0..4 {s.table[r][c].paras=vec![Para {runs:vec![Run {text:format!("{r}{c}"),..Default::default()}],def_size:14.,..Default::default()}];}}s}
    #[test]
    fn new_table_saves_its_banded_style() {
        let mut p=Presentation::new();p.slides[0].shapes.push(Shape::new_table(7,(100,200,3000,900),3,4,0x2B6CD8));p.slides[0].dirty=true;
        let q=Presentation::open(&p.save().unwrap()).unwrap();let t=q.slides[0].shapes.iter().find(|s|s.kind==Kind::Table).expect("table survives");
        assert_eq!((t.table.len(),t.table[0].len(),t.x,t.y,t.w,t.h),(3,4,100,200,3000,900));
        let fills:Vec<_>=(0..3).map(|r|t.cell_style(r,1).fill).collect();assert_eq!(fills,[Some(0x2B6CD8),Some(0xCADAF5),Some(0xE6EDFA)]);
        assert_eq!(t.cell_style(2,3).borders[3],Some(Border {color:0xFFFFFF,width:1.}));let head=&t.table[0][0].paras[0].runs;assert!(head.first().is_some_and(|r|r.bold&&r.color==Some(0xFFFFFF)),"the header's white bold run survives: {head:?}");
    }
    /// Header text without a colour of its own is as white in the file as on screen; other rows name none.
    #[test]
    fn header_text_stays_white_after_its_run_formatting_went() {
        let mut p=Presentation::new();let mut s=Shape::new_table(7,(100,200,3000,900),2,3,0x2B6CD8);
        for (r,c) in [(0,0),(0,1),(1,0)] {s.table[r][c].paras[0].runs=vec![Run {text:"x".into(),color:(c==1).then_some(0xC00000),..Default::default()}];}
        s.table[0][2].paras[0].runs=vec![Run {text:"link".into(),link:Some(("rId9".into(),"https://example.com/".into())),..Default::default()}];
        p.slides[0].shapes=vec![s];p.slides[0].dirty=true;let q=Presentation::open(&p.save().unwrap()).unwrap();
        let color=|r:usize,c:usize|q.slides[0].shapes[0].table[r][c].paras[0].runs[0].color;
        assert_eq!([color(0,0),color(0,1),color(0,2),color(1,0)],[Some(0xFFFFFF),Some(0xC00000),None,None]);
    }
    #[test]
    fn rectangular_merges_geometry_selection_and_unmerge_preserve_text() {
        let mut s=grid();assert!(s.table_merge([0,0,0,3]));assert!(s.table_merge([1,0,3,0]));assert!(s.table_merge([1,1,2,2]));assert_eq!(s.table_spans().unwrap().len(),8);assert_eq!(s.cell_rect(1,1),Some((1000,1000,2000,2000)));assert!(s.cell_rect(2,2).is_none());assert_eq!(s.cell_at(2500,2500),Some((1,1)));assert_eq!(s.cell_at(10,3999),Some((1,0)));assert_eq!(s.cell_anchor(2,2),Some((1,1)));assert_eq!(s.table_selection(2,2,3,3),Some([1,1,3,3]));assert_eq!(s.table[1][1].plain(),"11\n12\n21\n22");assert!(s.table[2][2].plain().is_empty());assert!(!s.table_merge([1,1,2,2]));assert!(s.table_unmerge([2,2,2,2]));assert_eq!(s.cell_at(2500,2500),Some((2,2)));assert_eq!(s.table[1][1].plain(),"11\n12\n21\n22");assert!(!s.table_unmerge([2,2,2,2]));assert!(s.table_spans().is_some());
        let mut s=grid();assert!(s.table_merge([0,2,0,3]));s.table_cells[0][3].borders=[None;4];let border=s.cell_style(0,2).borders[2];assert!(s.table_merge([0,0,0,3]));assert_eq!(s.cell_style(0,0).borders[2],border);
    }
    #[test]
    fn structural_edits_expand_shrink_and_promote_merged_anchors() {
        for row in [true,false] {let mut s=grid();assert!(s.table_merge([0,0,2,2]));let text=s.table[0][0].clone();assert!(s.table_axis(row,true,1));assert_eq!((s.cell_style(0,0).row_span,s.cell_style(0,0).grid_span),if row {(4,3)}else{(3,4)});assert!(s.table_axis(row,false,1));assert!(s.table_axis(row,false,0));assert_eq!(s.table[0][0],text);assert_eq!((s.cell_style(0,0).row_span,s.cell_style(0,0).grid_span),if row {(2,3)}else{(3,2)});assert!(s.table_spans().is_some());assert!(s.table_axis(row,true,0));assert_eq!(s.cell_anchor(1,1),Some(if row {(1,0)}else{(0,1)}));assert!(s.table_spans().is_some());}
    }
    #[test]
    fn malformed_empty_and_out_of_bounds_spans_do_not_mutate() {
        let mut s=grid();let old=s.clone();assert!(!s.table_merge([0,0,99,99]));assert!(!s.table_unmerge([0,0,0,0]));assert_eq!(s.table,old.table);s.materialize_cells();s.table_cells[0][0].grid_span=usize::MAX;assert!(s.table_spans().is_none());assert!(s.cell_rect(0,0).is_none());assert!(!s.table_axis(true,true,1));assert!(!s.table_merge([0,0,1,1]));s.table.clear();assert!(s.table_spans().is_none());assert!(!s.table_merge([0,0,0,0]));
    }
    #[test]
    fn pptx_merge_flags_covered_content_and_malformed_topology() {
        let mut p=Presentation::new();let mut s=grid();assert!(s.table_merge([0,0,1,1]));s.table[1][1].paras=vec![Para {runs:vec![Run {text:"HIDDEN".into(),..Default::default()}],..Default::default()}];s.table_cells[1][1].fill=Some(0x00FF00);p.slides[0].shapes=vec![s];p.slides[0].dirty=true;let bytes=p.save().unwrap();let q=Presentation::open(&bytes).unwrap();let s=&q.slides[0].shapes[0];assert!(s.table_spans().is_some());assert_eq!(s.table[1][1].plain(),"HIDDEN");assert_eq!(s.cell_style(1,1).fill,Some(0x00FF00));let report=q.compatibility_report(pureoffice_opc::FileKind::Ppt);assert!(report.issues.iter().any(|i|i.en.contains("Hidden text")));assert!(report.issues.iter().any(|i|i.en.contains("Independent continuation")));assert!(!q.compatibility_report(pureoffice_opc::FileKind::Pptx).has("slides.tables"));
        let part=&p.slides[0].part;let source=p.pkg.text(part).unwrap();for raw in [source.replacen("hMerge=\"1\"","hMerge=\"0\"",1),source.replacen("rowSpan=\"2\"","rowSpan=\"999999999999999999999999999\"",1),source.replacen("rowSpan=\"2\"","rowSpan=\"0\"",1)] {let mut pkg=p.pkg.clone();pkg.put(part,raw,None);let q=Presentation::open(&pkg.write()).unwrap();assert!(q.slides[0].shapes[0].table_spans().is_none());assert!(q.compatibility_report(pureoffice_opc::FileKind::Ppt).blocked());}
    }
    #[test]
    fn pptx_large_plain_grid_keeps_its_existing_format_boundary() {
        let mut p=Presentation::new();let mut s=grid();s.table=vec![vec![TextBody {scale:1.,..Default::default()}];257];p.slides[0].shapes=vec![s];p.slides[0].dirty=true;assert!(!p.compatibility_report(pureoffice_opc::FileKind::Pptx).blocked());assert!(p.compatibility_report(pureoffice_opc::FileKind::Ppt).blocked());let q=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(q.slides[0].shapes[0].table_spans().unwrap().len(),257);
    }
}
