//! Searchable PDF text and its transparent, rotated canvas preview.
use pureoffice_core::{palette::Rgba,pdf::{self,Item,PagePaint,PdfAlign,PdfDoc,Span}};
use pureoffice_slides::{Align,Anchor,TextBody,art::Vert};
use std::{collections::VecDeque,sync::{Arc,Mutex,OnceLock}};
use unicode_segmentation::UnicodeSegmentation;

const DEFAULT_INSETS:[f32;4]=[7.2,3.6,7.2,3.6];

pub fn rotation(degrees:f32,cx:f32,cy:f32) -> [f32;6] {
    let (s,c)=degrees.to_radians().sin_cos();[c,s,-s,c,cx-c*cx+s*cy,cy-s*cx-c*cy]
}

/// Baseline of a vertically centred run relative to its line, per point of
/// font size (ascent − line height / 2 of the common UI and CJK faces). Pieces
/// drawn on their own use it to sit on the line's baseline.
pub(super) const CENTRE_TO_BASELINE:f32=0.33;

/// Spans cut to `start..end` of their joined text, each with its index.
fn slice_ix(spans:&[Span],start:usize,end:usize)->Vec<(usize,usize,Span)> {
    let mut offset=0;spans.iter().enumerate().filter_map(|(i,s)| {let a=start.saturating_sub(offset).min(s.text.len());let b=end.saturating_sub(offset).min(s.text.len());let at=offset;offset+=s.text.len();(a<b).then(||(i,at+a,Span {text:s.text[a..b].into(),..s.clone()}))}).collect()
}

/// Line breaks of `spans` (joined text) within `w`: (start, end) with the
/// trailing blanks dropped. `extra` adds per-grapheme 字符间距 by span.
fn wrap_ranges(spans:&[Span],extra:&[f32],w:f32)->Vec<(usize,usize)> {
    let text=spans.iter().map(|s|s.text.as_str()).collect::<String>();let mut out=vec![];let mut offset=0;
    let measure=|a:usize,b:usize| {let cut=slice_ix(spans,a,b);pdf::text_width(&cut.iter().map(|c|c.2.clone()).collect::<Vec<_>>())+cut.iter().map(|(i,_,s)|extra.get(*i).copied().unwrap_or(0.)*s.text.graphemes(true).count() as f32).sum::<f32>()};
    let emit=|out:&mut Vec<(usize,usize)>,start:usize,end:usize|out.push((start,start+text[start..end].trim_end().len()));
    for paragraph in text.split('\n') {
        let mut start=offset;let mut end=start;
        for (i,word) in paragraph.split_word_bound_indices() {
            let at=offset+i;let until=at+word.len();
            if word.trim().is_empty() {if end==start {start=until;}end=until;continue;}
            if end>start&&measure(start,until)>w {emit(&mut out,start,end);start=at;}
            if measure(at,until)>w {
                for (i,g) in word.grapheme_indices(true) {let a=at+i;let b=a+g.len();if a>start&&measure(start,b)>w {emit(&mut out,start,a);start=a;}}
            }
            end=until;
        }
        emit(&mut out,start,end);offset+=paragraph.len()+1;
    }
    out
}

/// The face a theme font draws in (its installed family where we know it).
fn theme_font(name:&str)->String {crate::fonts::family(name).map(str::to_string).unwrap_or_else(||name.to_string())}

/// A run as a PDF span: 上标 / 下标 draw smaller (and shifted, see [`Piece`]),
/// 突出显示 is the span background.
fn span(r:&pureoffice_slides::Run,p:&pureoffice_slides::Para,t:&TextBody)->Span {
    let rgba=|c:u32|Rgba {r:(c>>16) as u8,g:(c>>8) as u8,b:c as u8,a:1.};
    let size=(r.size.unwrap_or(p.def_size)*t.scale.max(0.3)*if r.baseline!=0 {0.65} else {1.}).clamp(1.,512.);
    Span {text:r.text.replace('\u{b}',"\n"),font:r.font.clone().unwrap_or_else(||theme_font(&t.font.0)),size,bold:r.bold,italic:r.italic,underline:r.underline||r.link.is_some(),strike:r.strike,color:rgba(if r.link.is_some()&&r.color.is_none() {0x0563C1} else {r.color.unwrap_or(t.color)}),bg:r.highlight.map(rgba)}
}

/// Part of a line from one run: flat text offsets `start..end` (see
/// `pureoffice_slides::rich`), its span, the baseline shift `dy` (px, down)
/// and 字符间距 added after each grapheme.
#[derive(Clone,Debug)]
pub struct Piece {pub start:usize,pub end:usize,pub span:Span,pub dy:f32,pub spacing:f32}

/// A laid-out line in the text frame (pt, origin at the frame's top-left).
#[derive(Clone,Debug)]
pub struct Line {pub start:usize,pub end:usize,pub x:f32,pub y:f32,pub room:f32,pub height:f32,pub align:PdfAlign,pub marker:Option<Span>,pub pieces:Vec<Piece>}

/// Same look (text aside).
fn same_style(a:&Span,b:&Span)->bool {a.font==b.font&&a.size==b.size&&a.bold==b.bold&&a.italic==b.italic&&a.underline==b.underline&&a.strike==b.strike&&a.color==b.color&&a.bg==b.bg}

impl Line {
    fn plain(&self)->bool {self.pieces.iter().all(|p|p.dy==0.&&p.spacing==0.)}
    /// The spans drawn as one text run (bullet merged into a first piece of its style).
    fn spans(&self)->Vec<Span> {
        let mut out:Vec<Span>=self.pieces.iter().map(|p|p.span.clone()).collect();
        if let Some(m)=&self.marker {match out.first_mut() {Some(first) if same_style(first,m)=>first.text=format!("{}{}",m.text,first.text),_=>out.insert(0,m.clone())}}
        out
    }
    /// Drawing groups: (x, width, y shift, spans with their flat start (None:
    /// the bullet), 字符间距 of a one-grapheme group).
    pub fn groups(&self)->Vec<(f32,f32,f32,Vec<(Option<usize>,Span)>,f32)> {
        let mut gs:Vec<(f32,f32,Vec<(Option<usize>,Span)>,f32)>=vec![];
        if self.plain() {
            let mut spans:Vec<(Option<usize>,Span)>=self.marker.iter().map(|m|(None,m.clone())).collect();spans.extend(self.pieces.iter().map(|p|(Some(p.start),p.span.clone())));
            let w=pdf::text_width(&spans.iter().map(|s|s.1.clone()).collect::<Vec<_>>());gs.push((w,0.,spans,0.));
        } else {
            if let Some(m)=&self.marker {gs.push((pdf::text_width(std::slice::from_ref(m)),0.,vec![(None,m.clone())],0.));}
            let base=self.pieces.iter().filter(|p|p.dy==0.).map(|p|p.span.size).chain(self.marker.iter().map(|m|m.size)).fold(0f32,f32::max);
            let base=if base>0. {base} else {self.pieces.iter().map(|p|p.span.size).fold(0f32,f32::max)};
            for p in &self.pieces {
                let dy=(base-p.span.size)*CENTRE_TO_BASELINE+p.dy;
                if p.spacing!=0. {
                    for (i,g) in p.span.text.grapheme_indices(true) {let s=Span {text:g.into(),..p.span.clone()};gs.push((pdf::text_width(std::slice::from_ref(&s))+p.spacing,dy,vec![(Some(p.start+i),s)],p.spacing));}
                    continue;
                }
                match gs.last_mut() {
                    Some(last) if last.1==dy&&last.3==0.&&last.2.iter().all(|s|s.0.is_some())=> {last.2.push((Some(p.start),p.span.clone()));last.0=pdf::text_width(&last.2.iter().map(|s|s.1.clone()).collect::<Vec<_>>());}
                    _=>gs.push((pdf::text_width(std::slice::from_ref(&p.span)),dy,vec![(Some(p.start),p.span.clone())],0.)),
                }
            }
        }
        let total:f32=gs.iter().map(|g|g.0).sum();
        let mut x=self.x+match self.align {PdfAlign::Center=>(self.room-total).max(0.)/2.,PdfAlign::Right=>(self.room-total).max(0.),_=>0.};
        gs.into_iter().map(|(w,dy,spans,sp)| {let at=x;x+=w;(at,w,dy,spans,sp)}).collect()
    }
    /// 竖排 (East Asian): each grapheme on its own, CJK ones turned upright.
    fn upright_items(&self)->Vec<Item> {
        let gs=self.groups();let mut out=vec![];
        if let Some(m)=&self.marker {out.push(Item::Text {x:gs.first().map_or(self.x,|g|g.0),y:self.y,w:self.room,align:PdfAlign::Left,line:self.height,spans:vec![m.clone()]});}
        for p in &self.pieces {for (i,g) in p.span.text.grapheme_indices(true) {
            let (x0,x1)=(self.caret_in(&gs,p.start+i),self.caret_in(&gs,p.start+i+g.len()));
            let text=Item::Text {x:x0,y:self.y+p.dy,w:(x1-x0).max(0.)+1.,align:PdfAlign::Left,line:self.height,spans:vec![Span {text:g.into(),..p.span.clone()}]};
            out.push(if g.chars().next().is_some_and(upright) {Item::Transform {matrix:rotation(-90.,(x0+x1)/2.,self.y+self.height/2.),items:vec![text]}} else {text});
        }}
        out
    }
    /// The paint ops at offset (`ox`, `oy`).
    pub fn items(&self,ox:f32,oy:f32)->Vec<Item> {
        if self.plain() {return vec![Item::Text {x:ox+self.x,y:oy+self.y,w:self.room,align:self.align,line:self.height,spans:self.spans()}];}
        self.groups().into_iter().map(|(x,w,dy,spans,_)|Item::Text {x:ox+x,y:oy+self.y+dy,w,align:PdfAlign::Left,line:self.height,spans:spans.into_iter().map(|s|s.1).collect()}).collect()
    }
    fn caret_in(&self,gs:&[(f32,f32,f32,Vec<(Option<usize>,Span)>,f32)],off:usize)->f32 {
        let off=off.clamp(self.start,self.end);
        for (gi,(x,w,_,spans,sp)) in gs.iter().enumerate() {
            let end=spans.iter().rev().find_map(|s|s.0.map(|a|a+s.1.text.len()));
            if gi+1<gs.len()&&end.is_none_or(|e|off>e) {continue;}
            if *sp!=0. {return x+if spans.first().and_then(|s|s.0).is_some_and(|a|off>a) {*w} else {0.};}
            let mut prefix=vec![];
            for (at,s) in spans {match at {
                None=>prefix.push(s.clone()),
                Some(a)=> {if off<=*a {break;}let mut cut=(off-a).min(s.text.len());while !s.text.is_char_boundary(cut) {cut-=1;}prefix.push(Span {text:s.text[..cut].into(),..s.clone()});if off<a+s.text.len() {break;}}
            }}
            return x+pdf::text_width(&prefix).min(*w+0.01);
        }
        self.x
    }
    /// The x (text frame) of flat offset `off` on this line, clamped to it.
    pub fn caret_x(&self,off:usize)->f32 {self.caret_in(&self.groups(),off)}
    /// The flat offset on this line nearest to `x`.
    pub fn offset_at(&self,x:f32)->usize {
        let gs=self.groups();let mut best=(f32::INFINITY,self.start);
        let mut stops=vec![self.start,self.end];for p in &self.pieces {for (i,_) in p.span.text.grapheme_indices(true) {stops.push(p.start+i);}stops.push(p.end);}
        stops.sort_unstable();stops.dedup();
        for off in stops.into_iter().filter(|o|*o>=self.start&&*o<=self.end) {let d=(self.caret_in(&gs,off)-x).abs();if d<best.0 {best=(d,off);}}
        best.1
    }
}

/// A text body's lines in its frame (pt). `matrix` maps the text frame to the
/// shape frame for rotated text directions.
#[derive(Clone,Debug,Default)]
pub struct Layout {pub lines:Vec<Line>,pub matrix:Option<[f32;6]>,
    /// eaVert: CJK glyphs stand upright in the turned lines.
    pub upright:bool}

/// Glyphs East Asian vertical text keeps upright.
fn upright(c:char)->bool {matches!(c as u32,0x1100..=0x11FF|0x2E80..=0x303F|0x3040..=0x30FF|0x3100..=0x31FF|0x3400..=0x4DBF|0x4E00..=0x9FFF|0xAC00..=0xD7AF|0xF900..=0xFAFF|0xFE30..=0xFE4F|0xFF00..=0xFFEF|0x20000..=0x2FFFF)}

impl Layout {
    /// The line holding flat offset `off` (the later one at a wrap point when `after`).
    pub fn line_of(&self,off:usize,after:bool)->Option<usize> {
        let hits:Vec<usize>=self.lines.iter().enumerate().filter(|(_,l)|l.start<=off&&off<=l.end).map(|(i,_)|i).collect();
        if after {hits.last().copied()} else {hits.first().copied()}.or_else(||self.lines.iter().rposition(|l|l.start<=off)).or((!self.lines.is_empty()).then_some(0))
    }
    pub fn items(&self,ox:f32,oy:f32)->Vec<Item> {
        let items:Vec<Item>=if self.upright {self.lines.iter().flat_map(Line::upright_items).collect()} else {self.lines.iter().flat_map(|l|l.items(if self.matrix.is_some() {0.} else {ox},if self.matrix.is_some() {0.} else {oy})).collect()};
        match self.matrix {Some([a,b,c,d,e,f])=>vec![Item::Transform {matrix:[a,b,c,d,e+ox,f+oy],items}],None=>items}
    }
}

/// Lays `t` out in a `w` × `h` frame with `insets` (l, t, r, b).
pub fn layout(t:&TextBody,w:f32,h:f32,insets:[f32;4])->Layout {
    let [l,tp,r,b]=insets;
    // 文字方向: lines laid out across the height, then turned into the frame.
    match t.vert {
        Vert::Horz=>flat_layout(t,w,h,insets),
        Vert::Vert|Vert::EaVert=>Layout {matrix:Some([0.,1.,-1.,0.,w,0.]),upright:t.vert==Vert::EaVert,..flat_layout(t,h,w,[tp,r,b,l])},
        Vert::Vert270=>Layout {matrix:Some([0.,-1.,1.,0.,0.,h]),..flat_layout(t,h,w,[b,l,tp,r])},
    }
}
fn flat_layout(t:&TextBody,w:f32,h:f32,insets:[f32;4])->Layout {
    let [left,top,right,bottom]=insets;
    let mut lines=Vec::new();let mut cy=0.;
    let starts=pureoffice_slides::rich::starts(t);
    for (pi,p) in t.paras.iter().enumerate() {
        let size=(p.def_size*t.scale.max(0.3)).clamp(1.,512.);
        let mut spans=p.runs.iter().map(|r|span(r,p,t)).collect::<Vec<_>>();
        let extra:Vec<f32>=p.runs.iter().map(|r|r.spacing as f32/100.*t.scale.max(0.3)).collect();
        let shift:Vec<f32>=p.runs.iter().map(|r|-(r.baseline as f32/100_000.)*(r.size.unwrap_or(p.def_size)*t.scale.max(0.3)).clamp(1.,512.)).collect();
        // An empty paragraph shows no bullet (the canvas does the same).
        let mut mark=0;
        if let Some(m)=t.marker(pi).filter(|_|p.runs.iter().any(|r|!r.text.is_empty()))&&let Some(f)=spans.first_mut() {let m=format!("{m}  ");mark=m.len();f.text=format!("{m}{}",f.text);}
        // Joined text (bullet aside) maps one to one onto the paragraph's flat text.
        let flat=|j:usize|starts[pi]+j.saturating_sub(mark);
        // 文本之前 (else 27 pt a level) and 首行 (negative: hanging) indents.
        let indent=p.indent.unwrap_or(p.level as f32*27.).max(0.);let first=p.first_line.unwrap_or(0.).max(-indent);let room=(w-left-right-indent-first.max(0.)).max(1.);
        let align=match p.align {Align::Center=>PdfAlign::Center,Align::Right=>PdfAlign::Right,_=>PdfAlign::Left};
        cy+=p.space_before.unwrap_or(0.);
        for (li,(a,b)) in wrap_ranges(&spans,&extra,room).into_iter().enumerate() {
            let cut=slice_ix(&spans,a,b);
            let height=cut.iter().map(|c|c.2.size).fold(if cut.is_empty() {size}else{0.},f32::max)*1.2*p.line_spacing.unwrap_or(1.).clamp(0.5,10.);
            let mut marker=None;let mut pieces=vec![];
            for (i,at,s) in cut {
                let (at,s)=if i==0&&at<mark {
                    let k=(mark-at).min(s.text.len());marker=Some(Span {text:s.text[..k].into(),..s.clone()});
                    if k==s.text.len() {continue;}
                    (mark,Span {text:s.text[k..].into(),..s})
                } else {(at,s)};
                let start=flat(at);pieces.push(Piece {start,end:start+s.text.len(),span:s,dy:shift[i],spacing:extra[i]});
            }
            lines.push(Line {start:flat(a.max(mark)),end:flat(b.max(mark)),x:left+indent+if li==0 {first} else {0.},y:cy,room,height,align,marker,pieces});cy+=height;
        }
        cy+=p.space_after.unwrap_or(0.);
    }
    let off=top+match t.anchor {Anchor::Top=>0.,Anchor::Middle=>((h-top-bottom-cy)/2.).max(0.),Anchor::Bottom=>(h-top-bottom-cy).max(0.)};
    for l in &mut lines {l.y+=off;}
    Layout {lines,matrix:None,upright:false}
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
pub fn lines_with_insets(t:&TextBody,x:f32,y:f32,w:f32,h:f32,insets:[f32;4])->Vec<Item>{word_art(t,x,y,w,h).unwrap_or_else(||layout(t,w,h,insets).items(x,y))}

/// 艺术字: the text drawn as outlines with its effects and warp (the shared
/// WordArt renderer), plus invisible text for search; None when it is plain
/// text or the renderer can't draw it (then it is drawn as ordinary text).
pub fn word_art(t:&TextBody,x:f32,y:f32,w:f32,h:f32)->Option<Vec<Item>> {
    use pureoffice_core::model::{ColorName,WordArt,WordArtWarp};
    let warp=t.warp.as_deref().and_then(WordArtWarp::of).unwrap_or_default();
    if t.art.is_none()&&warp==WordArtWarp::None {return None;}
    let a=t.art.clone().unwrap_or_default();
    let (p,r)=t.paras.iter().flat_map(|p|p.runs.iter().map(move |r|(p,r))).find(|(_,r)|!r.text.trim().is_empty())?;
    let sp=span(r,p,t);let hex=|c:u32|ColorName(format!("#{:06X}",c&0xFFFFFF));
    let colour=r.color.unwrap_or(t.color);
    let art=WordArt {fill:hex(a.gradient.map_or(colour,|g|g.0)),outline:a.outline.map(|o|hex(o.0)),outline_width:a.outline.map_or(1.,|o|o.1),shadow:a.shadow,font_size:sp.size,gradient:a.gradient.map(|g|hex(g.1)),warp,glow:a.glow.map(hex),reflection:a.reflection,..Default::default()};
    let ink=|c:&ColorName|pureoffice_core::wordart::ink(&c.0);
    let colors=pureoffice_core::wordart::Colors {fill:ink(&art.fill),gradient:art.gradient.as_ref().map(ink),outline:art.outline.as_ref().map(ink),glow:art.glow.as_ref().map(ink),shadow:Rgba {r:0,g:0,b:0,a:0.4}};
    let items=pdf::wordart_items(&art,&t.plain(),w,h,&colors,&sp.font,sp.size).ok()?;
    Some(vec![Item::Transform {matrix:[1.,0.,0.,1.,x,y],items}])
}

#[derive(Clone,PartialEq)]
struct Key {body:TextBody,font:String,w:f32,h:f32,rot:f32,scale:f32,table:bool,insets:[f32;4]}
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
    let key=Key {body:t.clone(),font:t.font.0.clone(),w,h,rot,scale,table,insets};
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
    fn texts(items:&[Item])->Vec<(f32,f32,String)> {
        let mut out=vec![];for item in items {match item {Item::Text {x,y,spans,..}=>out.push((*x,*y,spans.iter().map(|s|s.text.as_str()).collect())),Item::Clip {items,..}|Item::Transform {items,..}=>out.extend(texts(items)),_=>{}}}out
    }
    fn body(runs:Vec<pureoffice_slides::Run>)->TextBody {TextBody {scale:1.,paras:vec![pureoffice_slides::Para {def_size:20.,runs,..Default::default()}],..Default::default()}}

    #[test]
    fn superscript_and_subscript_shift_off_the_baseline_everywhere() {
        use pureoffice_slides::Run;
        let r=|t:&str,b:i32|Run {text:t.into(),baseline:b,..Default::default()};
        let t=body(vec![r("E=mc",0),r("2",30000),r(" H",0),r("2",-25000),r("O",0)]);
        // The canvas preview, thumbnails and the show draw these items; PDF export uses lines_with_insets.
        for items in [items_with_insets(&t,0.,0.,300.,60.,DEFAULT_INSETS),lines_with_insets(&t,0.,0.,300.,60.,DEFAULT_INSETS)] {
            let parts=texts(&items);
            let y=|label:&str,nth:usize|parts.iter().filter(|p|p.2==label).nth(nth).map(|p|p.1).unwrap();
            let base=y("E=mc",0);
            assert!(y("2",0)<base-3.,"superscript sits higher: {parts:?}");
            assert!(y("2",1)>base+1.,"subscript sits lower: {parts:?}");
            let xs:Vec<f32>=parts.iter().map(|p|p.0).collect();assert!(xs.windows(2).all(|w|w[1]>w[0]),"pieces run left to right: {parts:?}");
        }
        // Plain lines keep their single text item (searchable PDF unchanged).
        assert_eq!(texts(&lines_with_insets(&body(vec![r("plain",0)]),0.,0.,300.,60.,DEFAULT_INSETS)).len(),1);
    }

    #[test]
    fn character_spacing_widens_text_and_caret_offsets_match_the_runs() {
        use pureoffice_slides::Run;
        let plain=layout(&body(vec![Run {text:"abcd".into(),..Default::default()}]),300.,60.,DEFAULT_INSETS);
        let wide=layout(&body(vec![Run {text:"abcd".into(),spacing:500,..Default::default()}]),300.,60.,DEFAULT_INSETS);
        let (a,b)=(plain.lines[0].caret_x(4)-plain.lines[0].caret_x(0),wide.lines[0].caret_x(4)-wide.lines[0].caret_x(0));
        assert!((b-a-20.).abs()<0.5,"5 pt after each of 4 letters: {a} → {b}");
        // Mixed runs and a bullet: offsets map back to the flat text, monotonic in x.
        let mut t=body(vec![Run {text:"ab".into(),..Default::default()},Run {text:"cd".into(),bold:true,size:Some(30.),..Default::default()}]);t.paras[0].bullet=true;
        t.paras.push(pureoffice_slides::Para {def_size:20.,runs:vec![Run {text:"ef".into(),..Default::default()}],..Default::default()});
        let l=layout(&t,300.,100.,DEFAULT_INSETS);
        assert_eq!((l.lines[0].start,l.lines[0].end,l.lines[1].start,l.lines[1].end),(0,4,5,7));
        let xs:Vec<f32>=(0..=4).map(|o|l.lines[0].caret_x(o)).collect();assert!(xs.windows(2).all(|w|w[1]>w[0]),"{xs:?}");
        assert!(xs[0]>l.lines[0].x+5.,"the caret starts after the bullet");
        for o in 0..=4 {assert_eq!(l.lines[0].offset_at(xs[o]),o);}
        assert_eq!(l.line_of(6,false),Some(1));
    }

    #[test]
    fn vertical_text_lays_lines_down_the_frame() {
        use pureoffice_slides::{Run,art::Vert};
        let mut t=body(vec![Run {text:"竖排文字 ab".into(),..Default::default()}]);
        let flat=layout(&t,120.,300.,DEFAULT_INSETS);assert!(flat.matrix.is_none());
        for (v,matrix) in [(Vert::Vert,[0.,1.,-1.,0.,120.,0.]),(Vert::Vert270,[0.,-1.,1.,0.,0.,300.]),(Vert::EaVert,[0.,1.,-1.,0.,120.,0.])] {
            t.vert=v;let l=layout(&t,120.,300.,DEFAULT_INSETS);
            assert_eq!(l.matrix,Some(matrix));assert_eq!(l.upright,v==Vert::EaVert);
            // Lines run along the 300 pt height: room is the height less the side insets.
            assert!((l.lines[0].room-(300.-7.2)).abs()<0.01,"{v:?} {}",l.lines[0].room);
            let items=l.items(10.,20.);
            let Some(Item::Transform {matrix:m,..})=items.first() else {panic!("turned")};assert_eq!((m[4],m[5]),(matrix[4]+10.,matrix[5]+20.));
            assert_eq!(labels(&items).concat(),"竖排文字 ab");
        }
        // eaVert: CJK glyphs drawn one by one and turned back upright; latin ones not.
        t.vert=Vert::EaVert;let items=layout(&t,120.,300.,DEFAULT_INSETS).items(0.,0.);
        let Some(Item::Transform {items:inner,..})=items.first() else {panic!()};
        let turned=inner.iter().filter(|i|matches!(i,Item::Transform {..})).count();
        assert_eq!(turned,4,"four CJK glyphs");assert_eq!(inner.len(),"竖排文字 ab".chars().count());
        // The caret maps through the same matrix (text editing follows the turn).
        let l=layout(&t,120.,300.,DEFAULT_INSETS);assert!(l.lines[0].caret_x(3)>l.lines[0].caret_x(0));
    }

    #[test]
    fn word_art_draws_outlines_and_keeps_its_text_searchable() {
        use pureoffice_slides::{Run,art::TextArt};
        let mut t=body(vec![Run {text:"Art 艺术".into(),size:Some(40.),bold:true,color:Some(0x4472C4),..Default::default()}]);
        assert!(word_art(&t,0.,0.,300.,80.).is_none(),"plain text is not 艺术字");
        t.art=Some(TextArt {outline:Some((0xC00000,1.)),shadow:true,glow:Some(0xFFC000),reflection:true,..Default::default()});t.warp=Some("textCurveUp".into());
        let items=lines_with_insets(&t,10.,20.,300.,80.,DEFAULT_INSETS);
        fn walk(items:&[Item],paths:&mut usize,text:&mut String) {for i in items {match i {Item::ArtPath {..}=>*paths+=1,Item::Text {spans,..}=>text.push_str(&spans.iter().map(|s|s.text.as_str()).collect::<String>()),Item::Clip {items,..}|Item::Transform {items,..}|Item::Opacity {items,..}=>walk(items,paths,text),_=>{}}}}
        let (mut paths,mut text)=(0,String::new());walk(&items,&mut paths,&mut text);
        assert!(paths>0,"outlined glyphs");assert_eq!(text,"Art 艺术","one invisible copy for search and copy");
        let Some(Item::Transform {matrix,..})=items.first() else {panic!()};assert_eq!((matrix[4],matrix[5]),(10.,20.));
        // The canvas and thumbnails rasterize the same items.
        assert!(preview(&t,300.,80.,0.,1.).is_some());
    }

    #[test]
    fn wrapped_lines_keep_flat_offsets_and_break_like_before() {
        use pureoffice_slides::Run;
        let t=body(vec![Run {text:"one two three four five six".into(),..Default::default()}]);
        let l=layout(&t,90.,200.,DEFAULT_INSETS);
        assert!(l.lines.len()>1);
        let flat="one two three four five six";
        for w in l.lines.windows(2) {assert!(w[0].end<=w[1].start);}
        let joined:Vec<&str>=l.lines.iter().map(|ln|&flat[ln.start..ln.end]).collect();
        assert_eq!(joined,labels(&lines_with_insets(&t,0.,0.,90.,200.,DEFAULT_INSETS)));
    }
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
