//! The same paint ops as the Quartz exporter, rendered with krilla: the PDF
//! path on Windows and Linux (and usable on macOS too). Text uses the requested
//! system font, falling back to a CJK font for missing families/glyphs;
//! measurement and painting use the same resolved faces.

use crate::pdf::{Item, PdfAlign, PdfDoc, Span};
use krilla::Document;
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Rect, Size};
use krilla::page::PageSettings;
use krilla::paint::{Fill, Stroke,FillRule,LinearGradient,LineCap,LineJoin,SpreadMethod,Stop};
use krilla::num::NormalizedF32;
use krilla::text::{Font, TextDirection};
use std::{collections::HashMap,sync::{Arc, Mutex, OnceLock}};

#[derive(Clone)]
struct Face {
    data: Arc<Vec<u8>>,
    index: u32,
    bold:bool,
    italic:bool,
}

fn load(candidates: &[(&str, u32)]) -> Option<Face> {
    candidates.iter().find_map(|(p, i)| std::fs::read(p).ok().map(|d| Face { data: Arc::new(d), index: *i,bold:false,italic:false }))
}

fn regular() -> Option<&'static Face> {
    static F: OnceLock<Option<Face>> = OnceLock::new();
    F.get_or_init(|| {
        load(&[
            ("/System/Library/Fonts/STHeiti Light.ttc", 0),
            ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
            ("C:\\Windows\\Fonts\\msyh.ttc", 0),
            ("C:\\Windows\\Fonts\\simsun.ttc", 0),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
            ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2),
            ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
        ])
    })
    .as_ref()
}

fn bold() -> Option<&'static Face> {
    static F: OnceLock<Option<Face>> = OnceLock::new();
    F.get_or_init(|| {
        load(&[
            ("/System/Library/Fonts/STHeiti Medium.ttc", 0),
            ("/System/Library/Fonts/Hiragino Sans GB.ttc", 1),
            ("C:\\Windows\\Fonts\\msyhbd.ttc", 0),
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 2),
            ("/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc", 2),
        ])
    })
    .as_ref()
    .or_else(regular)
}

fn database()->&'static fontdb::Database {
    static DB:OnceLock<fontdb::Database>=OnceLock::new();
    DB.get_or_init(|| {let mut db=fontdb::Database::new();db.load_system_fonts();db})
}

fn face_data(id:fontdb::ID)->Option<(Arc<Vec<u8>>,u32)> {
    static CACHE:OnceLock<Mutex<HashMap<fontdb::ID,(Arc<Vec<u8>>,u32)>>>=OnceLock::new();
    let cache=CACHE.get_or_init(Default::default);
    if let Ok(cache)=cache.lock() && let Some(data)=cache.get(&id) {return Some(data.clone());}
    let loaded=database().with_face_data(id,|data,index|(Arc::new(data.to_vec()),index))?;
    if let Ok(mut cache)=cache.lock() {cache.insert(id,loaded.clone());}
    Some(loaded)
}

/// Discards outline verbs: only whether a glyph has an outline matters.
struct NoOutline;
impl ttf_parser::OutlineBuilder for NoOutline {fn move_to(&mut self,_:f32,_:f32) {} fn line_to(&mut self,_:f32,_:f32) {} fn quad_to(&mut self,_:f32,_:f32,_:f32,_:f32) {} fn curve_to(&mut self,_:f32,_:f32,_:f32,_:f32,_:f32,_:f32) {} fn close(&mut self) {}}

/// Whether ttf-parser can turn `ch` in this face into a path. Recent macOS
/// (the macos-15 CI runner too) ships the system UI font, SFNS.ttf, with
/// outlines it cannot read: the cmap maps every letter, every path is empty.
fn outlines(face:&ttf_parser::Face,ch:char)->bool {
    face.glyph_index(ch).filter(|g|g.0!=0).is_some_and(|g|ch.is_whitespace()||face.outline_glyph(g,&mut NoOutline).is_some())
}

/// A face WordArt can draw: a probe glyph (the first of a few common
/// letters it maps) has an outline.
fn outline_capable(face:&Face)->bool {
    ttf_parser::Face::parse(&face.data,face.index).ok().is_some_and(|f|['H','a','0','中','あ','가','ا','א'].into_iter().find(|ch|f.glyph_index(*ch).is_some_and(|g|g.0!=0)).is_none_or(|ch|outlines(&f,ch)))
}

/// Stand-in for a requested face that cannot be outlined: an outline-capable
/// sans serif at the same weight and slant, Arial first (installed on every
/// desktop platform, Helvetica's metrics).
fn outline_substitute(span:&Span)->Option<Face> {
    static CACHE:OnceLock<Mutex<HashMap<(bool,bool),Option<Face>>>>=OnceLock::new();
    let cache=CACHE.get_or_init(Default::default);let key=(span.bold,span.italic);
    if let Ok(cache)=cache.lock() && let Some(face)=cache.get(&key) {return face.clone();}
    let db=database();
    let found=[fontdb::Family::Name("Arial"),fontdb::Family::Name("Helvetica Neue"),fontdb::Family::Name("Helvetica"),fontdb::Family::SansSerif].into_iter().find_map(|family| {
        let id=db.query(&fontdb::Query {families:&[family],weight:if span.bold {fontdb::Weight::BOLD} else {fontdb::Weight::NORMAL},style:if span.italic {fontdb::Style::Italic} else {fontdb::Style::Normal},..Default::default()})?;
        let (data,index)=face_data(id)?;let face=Face {data,index,bold:span.bold,italic:span.italic};
        outline_capable(&face).then_some(face)
    }).or_else(||if span.bold {bold()} else {regular()}.filter(|f|outline_capable(f)).cloned());
    if let Ok(mut cache)=cache.lock() {cache.insert(key,found.clone());}
    found
}

/// `outline`: WordArt paths, so the face must outline `ch`, and LastResort
/// (macOS maps every code point to its placeholder boxes) does not count —
/// a character only it covers is a missing glyph.
fn system_face_for_char(ch:char,span:&Span,outline:bool)->Option<Face> {
    static CACHE:OnceLock<Mutex<HashMap<(char,bool,bool,bool),Option<Face>>>>=OnceLock::new();
    let cache=CACHE.get_or_init(Default::default);let key=(ch,span.bold,span.italic,outline);
    if let Ok(cache)=cache.lock() && let Some(face)=cache.get(&key) {return face.clone();}
    let db=database();
    let id=db.faces().filter(|info|!outline||info.post_script_name!="LastResort").find_map(|info|db.with_face_data(info.id,|data,index| {
        let face=ttf_parser::Face::parse(data,index).ok()?;
        face.glyph_index(ch).filter(|glyph|glyph.0!=0)?;
        (!outline||outlines(&face,ch)).then_some(info.id)
    }).flatten());
    let found=id.and_then(face_data).map(|(data,index)|Face {data,index,bold:span.bold,italic:span.italic});
    if let Ok(mut cache)=cache.lock() {if cache.len()>=512 {cache.clear();}cache.insert(key,found.clone());}
    found
}

fn face(span: &Span) -> Option<Face> {
    {
        static CACHE:OnceLock<Mutex<HashMap<(String,bool,bool),Option<Face>>>>=OnceLock::new();
        let key=(span.font.clone(),span.bold,span.italic);
        let cache=CACHE.get_or_init(Default::default);
        if let Ok(c)=cache.lock() && let Some(f)=c.get(&key) {return f.clone().or_else(||if span.bold {bold()} else {regular()}.cloned());}
        let db=database();
        let family=match span.font.as_str() {""|".SystemUIFont"=>if cfg!(target_os="macos") {fontdb::Family::Name(".SF NS")} else if cfg!(target_os="windows") {fontdb::Family::Name("Segoe UI")} else {fontdb::Family::SansSerif},".AppleSystemUIFontMonospaced"=>fontdb::Family::Monospace,name=>fontdb::Family::Name(name)};
        let found=db.query(&fontdb::Query {families:&[family],weight:if span.bold {fontdb::Weight::BOLD} else {fontdb::Weight::NORMAL},style:if span.italic {fontdb::Style::Italic} else {fontdb::Style::Normal},..Default::default()})
            .and_then(|id|db.with_face_data(id,|data,index|Face {data:Arc::new(data.to_vec()),index,bold:span.bold,italic:span.italic}));
        if let Ok(mut c)=cache.lock() {if c.len()>=128 {c.clear();}c.insert(key,found.clone());}
        if found.is_some() {return found;}
    }
    if span.bold {bold()} else {regular()}.cloned()
}

fn runs(span:&Span) -> Vec<(Face,&str)> {runs_for(span,false)}

/// `outline`: faces for WordArt paths — ones ttf-parser cannot outline are
/// swapped for `outline_substitute`, and per-character fallback skips them.
fn runs_for(span:&Span,outline:bool) -> Vec<(Face,&str)> {
    let usable=|face:Option<Face>|if outline {face.and_then(|f|if outline_capable(&f) {Some(f)} else {outline_substitute(span)})} else {face};
    let Some(primary)=usable(face(span)) else {return vec![]};
    let fallback=if span.bold {bold()} else {regular()}.filter(|f|!outline||outline_capable(f));
    let system=usable(face(&Span {text:String::new(),font:String::new(),size:span.size,bold:span.bold,italic:span.italic,color:span.color,bg:None,underline:false,strike:false}));
    let parsed=ttf_parser::Face::parse(&primary.data,primary.index).ok();
    let parsed_system=system.as_ref().and_then(|face|ttf_parser::Face::parse(&face.data,face.index).ok());
    let parsed_fallback=fallback.and_then(|face|ttf_parser::Face::parse(&face.data,face.index).ok());
    let mut out:Vec<(Face,&str)>=vec![];let mut dynamic=HashMap::new();let mut start=0;let mut previous=primary.clone();
    for (i,ch) in span.text.char_indices() {
        let selected=if parsed.as_ref().is_some_and(|f|f.glyph_index(ch).is_some()) {&primary}
            else if parsed_system.as_ref().is_some_and(|f|f.glyph_index(ch).is_some()) {system.as_ref().unwrap()}
            else if parsed_fallback.as_ref().is_some_and(|f|f.glyph_index(ch).is_some()) {fallback.unwrap()}
            else if ttf_parser::Face::parse(&previous.data,previous.index).ok().and_then(|f|f.glyph_index(ch)).is_some_and(|glyph|glyph.0!=0) {&previous}
            else {dynamic.entry(ch).or_insert_with(||system_face_for_char(ch,span,outline).unwrap_or_else(||primary.clone()))};
        if i>start&&(!Arc::ptr_eq(&previous.data,&selected.data)||previous.index!=selected.index) {out.push((previous.clone(),&span.text[start..i]));start=i;}
        previous=selected.clone();
    }
    if start<span.text.len() {out.push((previous,&span.text[start..]));}out
}

pub(crate) fn outline_runs(font:&str,text:&str)->Vec<(Arc<Vec<u8>>,u32,String)> {
    let span=Span {text:text.into(),font:font.into(),size:12.,bold:true,italic:false,color:crate::palette::Rgba {r:0,g:0,b:0,a:1.},bg:None,underline:false,strike:false};
    runs_for(&span,true).into_iter().map(|(face,text)|(face.data,face.index,text.into())).collect()
}

fn variations(f:&Face,size:f32)->Vec<(ttf_parser::Tag,f32)> {
    let Ok(face)=ttf_parser::Face::parse(&f.data,f.index) else {return vec![]};
    face.variation_axes().into_iter().filter_map(|a| {let value=match &a.tag.to_bytes() {b"opsz"=>size,b"wght" if f.bold=>700.,b"ital" if f.italic=>1.,b"slnt" if f.italic=> -12.,_=>return None};Some((a.tag,value.clamp(a.min_value,a.max_value)))}).collect()
}

fn semantic_glyphs(face:&Face,text:&str)->Option<Vec<krilla::text::KrillaGlyph>> {
    let parsed=ttf_parser::Face::parse(&face.data,face.index).ok()?;
    if text.chars().all(|ch|parsed.glyph_index(ch).is_some_and(|g|g.0!=0)) {return None;}
    let substitute=parsed.glyph_index('?')?;
    Some(text.char_indices().map(|(i,ch)| {
        let glyph=parsed.glyph_index(ch).filter(|g|g.0!=0).unwrap_or(substitute);
        krilla::text::KrillaGlyph::new(krilla::text::GlyphId::new(glyph.0 as u32),parsed.glyph_hor_advance(glyph).unwrap_or(0) as f32/parsed.units_per_em() as f32,0.,0.,0.,i..i+ch.len_utf8(),None)
    }).collect())
}

fn semantic_runs<'a>(span:&'a Span,mut selected:Vec<(Face,&'a str)>)->Vec<(Face,&'a str)> {
    if selected.is_empty()&&span.color.a==0.&&!span.text.is_empty() {
        static FONT:OnceLock<Face>=OnceLock::new();
        let face=FONT.get_or_init(||Face {data:Arc::new(include_bytes!("../../../assets/fonts/katex/KaTeX_Main-Regular.ttf").to_vec()),index:0,bold:false,italic:false});
        selected.push((face.clone(),&span.text));
    }
    selected
}

/// Advance width of `text` at `size` (pt).
fn width(f: &Face, text: &str, size: f32) -> f32 {
    let Some(mut face)=rustybuzz::Face::from_slice(&f.data,f.index) else {return text.chars().count() as f32*size*0.6};
    face.set_variations(&variations(f,size).into_iter().map(|(tag,value)|rustybuzz::Variation {tag,value}).collect::<Vec<_>>());
    let mut buffer=rustybuzz::UnicodeBuffer::new();buffer.push_str(text);buffer.guess_segment_properties();
    rustybuzz::shape(&face,&[],buffer).glyph_positions().iter().map(|p|p.x_advance as f32/face.units_per_em() as f32*size).sum()
}

pub(crate) fn text_width(spans:&[Span]) -> f32 {spans.iter().map(|s| {let resolved=runs(s);if resolved.is_empty() {s.text.chars().count() as f32*s.size*0.6} else {resolved.iter().map(|(f,text)|width(f,text,s.size)).sum::<f32>()}}).sum()}

fn color(c: crate::palette::Rgba) -> rgb::Color {
    rgb::Color::new(c.r, c.g, c.b)
}

fn opacity(c:crate::palette::Rgba)->NormalizedF32 {NormalizedF32::new(crate::pdf::quantized_alpha(c.a)).unwrap_or(NormalizedF32::ZERO)}

fn art_path(layer:&crate::wordart::ArtLayer,s:f32)->Option<krilla::geom::Path> {
    if !crate::wordart::valid_layer(layer)||!s.is_finite()||s<=0. {return None;}
    let mut pb=PathBuilder::new();
    let point=|p:tiny_skia::Point| {let (x,y)=(p.x*s,p.y*s);if x.is_finite()&&y.is_finite(){Some((x,y))}else{None}};
    for segment in layer.path.segments() {match segment {
        tiny_skia::PathSegment::MoveTo(p)=>{let (x,y)=point(p)?;pb.move_to(x,y);},
        tiny_skia::PathSegment::LineTo(p)=>{let (x,y)=point(p)?;pb.line_to(x,y);},
        tiny_skia::PathSegment::QuadTo(p,q)=>{let (x1,y1)=point(p)?;let (x,y)=point(q)?;pb.quad_to(x1,y1,x,y);},
        tiny_skia::PathSegment::CubicTo(p,q,r)=>{let (x1,y1)=point(p)?;let (x2,y2)=point(q)?;let (x,y)=point(r)?;pb.cubic_to(x1,y1,x2,y2,x,y);},
        tiny_skia::PathSegment::Close=>pb.close(),
    }}
    pb.finish()
}

fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Option<krilla::geom::Path> {
    let mut pb = PathBuilder::new();
    pb.push_rect(Rect::from_xywh(x, y, w.max(0.01), h.max(0.01))?);
    pb.finish()
}

fn draw_items(sf:&mut krilla::surface::Surface<'_>,items:&[Item],s:f32) {
        for item in items {
            match item {
                Item::TextRow {..} => draw_items(sf,&crate::pdf::text_row_items(item,text_width),s),
                Item::Transform {matrix,items} => {
                    if matrix.iter().all(|v|v.is_finite()) {let [a,b,c,d,x,y]=*matrix;sf.push_transform(&krilla::geom::Transform::from_row(a,b,c,d,x*s,y*s));draw_items(sf,items,s);sf.pop();}
                }
                Item::Clip { x,y,w,h,items } => {
                    if *w>0. && *h>0. && let Some(path)=rect_path(x*s,y*s,w*s,h*s) {
                        sf.push_clip_path(&path,&FillRule::NonZero); draw_items(sf,items,s); sf.pop();
                    }
                }
                Item::Opacity {alpha,items} => {
                    if alpha.is_finite() {sf.push_opacity(NormalizedF32::new(alpha.clamp(0.,1.)).unwrap_or(NormalizedF32::ZERO));draw_items(sf,items,s);sf.pop();}
                }
                Item::ArtPath {layer} => {
                    if let Some(path)=art_path(layer,s) {
                        let [a,b,c,d,x,y]=layer.transform;let (tx,ty)=(x*s,y*s);
                        if !tx.is_finite()||!ty.is_finite(){continue;}
                        sf.push_transform(&krilla::geom::Transform::from_row(a,b,c,d,tx,ty));
                        match &layer.paint {
                            crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Solid(c))=>{
                                sf.set_stroke(None);sf.set_fill(Some(Fill {paint:color(*c).into(),opacity:opacity(*c),rule:FillRule::NonZero}));sf.draw_path(&path);
                            }
                            crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {top,bottom,start,end})=>{
                                let (top,bottom)=(top*s,bottom*s);
                                if !top.is_finite()||!bottom.is_finite()||bottom<=top {sf.pop();continue;}
                                let gradient=LinearGradient {x1:0.,y1:top,x2:0.,y2:bottom,transform:krilla::geom::Transform::identity(),spread_method:SpreadMethod::Pad,stops:vec![Stop {offset:NormalizedF32::ZERO,color:color(*start).into(),opacity:opacity(*start)},Stop {offset:NormalizedF32::ONE,color:color(*end).into(),opacity:opacity(*end)}],anti_alias:true};
                                sf.set_stroke(None);sf.set_fill(Some(Fill {paint:gradient.into(),opacity:NormalizedF32::ONE,rule:FillRule::NonZero}));sf.draw_path(&path);
                            }
                            crate::wordart::ArtPaint::Stroke {color:c,width}=>{
                                let width=width*s;if !width.is_finite()||width<=0. {sf.pop();continue;}
                                sf.set_fill(None);sf.set_stroke(Some(Stroke {paint:color(*c).into(),width,miter_limit:4.,line_cap:LineCap::Butt,line_join:LineJoin::Miter,opacity:opacity(*c),dash:None}));sf.draw_path(&path);
                            }
                        }
                        sf.pop();
                    }
                }
                Item::Rect { x, y, w, h, fill, stroke } => {
                    if let Some(path) = rect_path(x * s, y * s, w * s, h * s) {
                        sf.set_fill(fill.map(|c| Fill { paint: color(c).into(),opacity:opacity(c), ..Default::default() }));
                        sf.set_stroke(stroke.map(|c| Stroke { paint: color(c).into(), width: 0.5,opacity:opacity(c), ..Default::default() }));
                        if fill.is_some() || stroke.is_some() {
                            sf.draw_path(&path);
                        }
                    }
                }
                Item::Line { x0, y0, x1, y1, color: c, width: w } => {
                    let mut pb = PathBuilder::new();
                    pb.move_to(x0 * s, y0 * s);
                    pb.line_to(x1 * s, y1 * s);
                    if let Some(path) = pb.finish() {
                        sf.set_fill(None);
                        sf.set_stroke(Some(Stroke { paint: color(*c).into(), width: (w * s).max(0.25),opacity:opacity(*c), ..Default::default() }));
                        sf.draw_path(&path);
                    }
                }
                Item::Poly { pts, closed, fill, stroke, width } => {
                    let mut pb = PathBuilder::new();
                    for (i, &(x, y)) in pts.iter().enumerate() {
                        if i == 0 { pb.move_to(x * s, y * s) } else { pb.line_to(x * s, y * s) }
                    }
                    if *closed {
                        pb.close();
                    }
                    if let Some(path) = pb.finish() {
                        sf.set_fill(fill.filter(|_| *closed).map(|c| Fill { paint: color(c).into(),opacity:opacity(c), ..Default::default() }));
                        sf.set_stroke(stroke.map(|c| Stroke { paint: color(c).into(), width: (width * s).max(0.25),opacity:opacity(c), ..Default::default() }));
                        sf.draw_path(&path);
                    }
                }
                Item::Picture {bytes,x,y,w,h,crop}=>{
                    if let Some([dx,dy,iw,ih])=crate::pdf::picture_bounds(*w,*h,*crop) {
                        let data:krilla::Data=bytes.clone().into();let image=krilla::image::Image::from_png(data.clone(),true).or_else(|_|krilla::image::Image::from_jpeg(data,true));
                        if let (Ok(image),Some(size),Some(clip))=(image,Size::from_wh(iw*s,ih*s),rect_path(x*s,y*s,w*s,h*s)) {
                            sf.push_clip_path(&clip,&FillRule::NonZero);sf.push_transform(&krilla::geom::Transform::from_translate((x+dx)*s,(y+dy)*s));sf.draw_image(image,size);sf.pop();sf.pop();
                        }
                    }
                }
                Item::Image { bytes, x, y, w, h, crop } => {
                    let data: krilla::Data = bytes.clone().into();
                    let img = krilla::image::Image::from_png(data.clone(), true).or_else(|_| krilla::image::Image::from_jpeg(data, true));
                    if let Ok(img)=img {
                        if crop.is_none() {
                            if let Some(size)=Size::from_wh((w*s).max(0.1),(h*s).max(0.1)) {
                                sf.push_transform(&krilla::geom::Transform::from_translate(x*s,y*s));sf.draw_image(img,size);sf.pop();
                            }
                        } else if let Some([dx,dy,iw,ih])=crate::pdf::picture_bounds(*w,*h,*crop) {
                            let size=Size::from_wh((iw*s).max(0.1),(ih*s).max(0.1));
                            let clip=rect_path(x*s,y*s,w*s,h*s);
                            if let (Some(size),Some(clip))=(size,clip) {
                                sf.push_clip_path(&clip,&FillRule::NonZero);
                                sf.push_transform(&krilla::geom::Transform::from_translate((x+dx)*s,(y+dy)*s));
                                sf.draw_image(img,size);sf.pop();sf.pop();
                            }
                        } else if let Some(size)=Size::from_wh((w*s).max(0.1),(h*s).max(0.1)) {
                            sf.push_transform(&krilla::geom::Transform::from_translate(x*s,y*s));sf.draw_image(img,size);sf.pop();
                        }
                    }
                }
                Item::Text { x, y, w, align, line, spans } => {
                    let total=text_width(spans)*s;
                    let mut cx = match align {
                        PdfAlign::Left => x * s,
                        PdfAlign::Center => x * s + (w * s - total).max(0.) / 2.,
                        PdfAlign::Right => x * s + (w * s - total).max(0.),
                    };
                    let tallest = spans.iter().map(|sp| sp.size * s).fold(0., f32::max);
                    // Baseline: centred line box, ascent ≈ 0.88 em.
                    let top = y * s + if *line > 0. { (line * s - tallest * 1.2).max(0.) / 2. } else { 0. };
                    let base = top + tallest * 0.95;
                    for sp in spans {
                        let resolved=semantic_runs(sp,runs(sp));
                        let size = sp.size * s;
                        let wsp=resolved.iter().map(|(f,text)|width(f,text,sp.size)*s).sum::<f32>();
                        if let Some(bg) = sp.bg
                            && let Some(path) = rect_path(cx, base-size*0.95, wsp, size * 1.2)
                        {
                            sf.set_stroke(None);
                            sf.set_fill(Some(Fill { paint: color(bg).into(),opacity:opacity(bg), ..Default::default() }));
                            sf.draw_path(&path);
                        }
                        let mut run_x=cx;
                        for (f,text) in resolved {
                            let coords=variations(&f,sp.size).into_iter().map(|(tag,value)|(krilla::text::Tag::new(&tag.to_bytes()),value)).collect::<Vec<_>>();
                            if let Some(font) = Font::new_variable(krilla::Data::from(f.data.clone()), f.index,&coords) {
                                sf.set_stroke(None);
                                sf.set_fill(Some(Fill { paint: color(sp.color).into(),opacity:opacity(sp.color), ..Default::default() }));
                                if let Some(glyphs)=if sp.color.a==0. {semantic_glyphs(&f,text)} else {None} {
                                    sf.draw_glyphs(Point::from_xy(run_x,base),&glyphs,font,text,size,false);
                                } else {sf.draw_text(Point::from_xy(run_x, base), font, size, text, false, TextDirection::Auto);}
                            }
                            run_x+=width(&f,text,sp.size)*s;
                        }
                        for (on, dy) in [(sp.underline, size * 0.12), (sp.strike, -size * 0.3)] {
                            if on {
                                let mut pb = PathBuilder::new();
                                pb.move_to(cx, base + dy);
                                pb.line_to(cx + wsp, base + dy);
                                if let Some(path) = pb.finish() {
                                    sf.set_fill(None);
                                    sf.set_stroke(Some(Stroke { paint: color(sp.color).into(), width: (size / 16.).max(0.4),opacity:opacity(sp.color), ..Default::default() }));
                                    sf.draw_path(&path);
                                }
                            }
                        }
                        cx += wsp;
                    }
                }
            }
        }
}

pub fn render(doc: &PdfDoc) -> std::io::Result<Vec<u8>> {
    crate::pdf::validate(doc)?;
    let mut out = Document::new();
    for page in &doc.pages {
        let (w,h)=page.size.unwrap_or((doc.w,doc.h));
        let mut p=out.start_page_with(PageSettings::new(Size::from_wh(w,h).ok_or_else(||std::io::Error::other("page size"))?));
        let mut sf=p.surface();
        draw_items(&mut sf,&page.items,doc.scale);
        sf.finish();
        p.finish();
    }
    out.finish().map_err(|e| std::io::Error::other(format!("{e:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::Rgba;
    use crate::pdf::PagePaint;

    #[test]
    fn wordart_semantics_use_bundled_font_when_no_faces_resolve() {
        let source="No fonts ? \u{0378}\u{10FFFD}";
        let mut span=Span {text:source.into(),font:String::new(),size:16.,bold:false,italic:false,color:Rgba {r:0,g:0,b:0,a:0.},bg:None,underline:false,strike:false};
        let selected=semantic_runs(&span,vec![]);assert_eq!(selected.len(),1);
        let (face,text)=&selected[0];let glyphs=semantic_glyphs(face,text).unwrap();
        let font=Font::new_variable(krilla::Data::from(face.data.clone()),face.index,&[]).unwrap();
        let mut document=Document::new();let mut page=document.start_page_with(PageSettings::new(Size::from_wh(300.,80.).unwrap()));
        let mut surface=page.surface();surface.set_fill(Some(Fill {paint:color(span.color).into(),opacity:opacity(span.color),..Default::default()}));
        surface.draw_glyphs(Point::from_xy(5.,20.),&glyphs,font,text,16.,false);surface.finish();page.finish();
        let parsed=pureoffice_pdf::Pdf::open(document.finish().unwrap()).unwrap();assert_eq!(parsed.text(0).trim(),source);
        span.color.a=1.;assert!(semantic_runs(&span,vec![]).is_empty());
    }

    #[test]
    fn system_font_instances_keep_logical_advances_at_document_scales() {
        for name in ["",".SystemUIFont"] {for size in [13.,40.] {for bold in [false,true] {for scale in [0.75,1.,2.] {
            let mut run=Span {text:"Sheet556".into(),font:name.into(),size,bold,italic:false,color:crate::palette::hex(0),bg:None,underline:false,strike:false};let expected=text_width(std::slice::from_ref(&run))*scale;run.text.push('|');
            let doc=PdfDoc {w:800.,h:400.,scale,pages:vec![PagePaint {size:None,items:vec![Item::Text {x:10.,y:10.,w:700.,align:PdfAlign::Left,line:60.,spans:vec![run]}]}]};let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();let chars=pdf.chars(0);assert_eq!(chars.iter().map(|c|c.text.as_str()).collect::<String>(),"Sheet556|");let advance=chars.last().unwrap().x-chars[0].x;assert!((advance-expected).abs()<0.02,"{name} size {size} bold {bold} scale {scale}: {advance} != {expected}");
        }}}}
    }

    #[test]
    fn cjk_primary_groups_arabic_system_fallback_as_one_run() {
        let span=Span {text:"AمرحباZ".into(),font:"Noto Sans CJK SC".into(),size:16.,bold:false,italic:false,color:crate::palette::hex(0),bg:None,underline:false,strike:false};
        let primary=face(&span).unwrap();let parsed=ttf_parser::Face::parse(&primary.data,primary.index).unwrap();
        assert!("مرحبا".chars().all(|ch|parsed.glyph_index(ch).is_none_or(|glyph|glyph.0==0)));
        let first=system_face_for_char('م',&span,false).unwrap();let second=system_face_for_char('ر',&span,false).unwrap();
        assert!(Arc::ptr_eq(&first.data,&second.data));
        let resolved=runs(&span);
        assert_eq!(resolved.iter().map(|(_,text)|*text).collect::<String>(),span.text);
        assert_eq!(resolved.len(),3);
        assert_eq!(resolved.iter().filter(|(_,text)|*text=="مرحبا").count(),1);
    }

    #[test]
    fn named_font_faces_styles_metrics_and_cjk_fallback() {
        let mut run=Span {text:"iiiiWWWW".into(),font:String::new(),size:16.,bold:false,italic:false,color:crate::palette::hex(0),bg:None,underline:false,strike:false};
        let Some(name)=["Courier New","DejaVu Sans Mono","Liberation Mono"].into_iter().find(|name| {
            run.font=(*name).into();
            if !face(&run).is_some_and(|f|ttf_parser::Face::parse(&f.data,f.index).unwrap().is_monospaced()) {return false;}
            run.bold=true;run.italic=true;
            let styled=face(&run).is_some_and(|f| {let parsed=ttf_parser::Face::parse(&f.data,f.index).unwrap();parsed.is_bold()&&parsed.is_italic()});
            run.bold=false;run.italic=false;
            styled
        }) else {assert!(regular().is_none(),"install a monospaced system font with bold italic");return;};
        run.font=name.into();let mono=face(&run).unwrap();
        assert!((width(&mono,"iiii",16.)-width(&mono,"WWWW",16.)).abs()<0.01);
        run.bold=true;run.italic=true;let styled=face(&run).unwrap();let parsed=ttf_parser::Face::parse(&styled.data,styled.index).unwrap();
        assert!(parsed.is_bold()&&parsed.is_italic());
        run.bold=false;run.italic=false;run.text="i中文W".into();
        let resolved=runs(&run);assert_eq!(resolved.iter().map(|(_,s)|*s).collect::<String>(),run.text);
        assert!(resolved.len()>=3);assert_eq!(resolved[1].1,"中文");
        assert!((text_width(std::slice::from_ref(&run))-resolved.iter().map(|(f,s)|width(f,s,run.size)).sum::<f32>()).abs()<0.01);
        let doc=PdfDoc {w:250.,h:80.,scale:1.,pages:vec![PagePaint {size:None,items:vec![Item::Text {x:10.,y:10.,w:230.,align:PdfAlign::Left,line:20.,spans:vec![run.clone()]}]}]};
        let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();assert_eq!(pdf.text(0).trim(),run.text);
        run.font="PureOffice Missing Font".into();let fallback=face(&run).unwrap();assert!(Arc::ptr_eq(&fallback.data,&regular().unwrap().data));
        run.text.clear();assert!(runs(&run).is_empty());assert_eq!(text_width(&[run]),0.);
    }

    #[test]
    fn renders_text_shapes_and_lines() {
        if regular().is_none() {
            return; // no CJK system font on this machine
        }
        let ink = Rgba { r: 0x20, g: 0x20, b: 0x20, a: 1. };
        let span = |t: &str, bold| Span { text: t.into(), font: String::new(), size: 16., bold, italic: false, color: ink, bg: None, underline: true, strike: false };
        let page = PagePaint {
            size: None,
            items: vec![
                Item::Rect { x: 10., y: 10., w: 200., h: 40., fill: Some(Rgba { r: 0xEE, g: 0xEE, b: 0xEE, a: 1. }), stroke: Some(ink) },
                Item::Line { x0: 0., y0: 60., x1: 300., y1: 60., color: ink, width: 1. },
                Item::Poly { pts: vec![(300., 300.), (400., 300.), (350., 380.)], closed: true, fill: Some(ink), stroke: Some(ink), width: 1. },
                Item::Text { x: 10., y: 70., w: 400., align: PdfAlign::Center, line: 24., spans: vec![span("标题 Hello", true), span(" 正文", false)] },
            ],
        };
        let doc = PdfDoc { w: 595., h: 842., scale: 0.75, pages: vec![page.clone(), page] };
        let bytes = render(&doc).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        // Read it back with the app's PDF reader: two pages, text drawn.
        let pdf = pureoffice_pdf::Pdf::open(bytes).unwrap();
        assert_eq!(pdf.len(), 2);
        assert_eq!(pdf.pages[0], (595., 842.));
        let bm = pdf.render(0, 1.).unwrap();
        let w = bm.width as usize;
        let dark = |y0: usize, y1: usize| (y0..y1).flat_map(|y| (0..w).map(move |x| (y * w + x) * 4)).filter(|&i| bm.rgba[i] < 100).count();
        assert!(dark(50, 80) > 50, "the text line is inked");
        assert!(dark(230, 280) > 500, "the triangle is filled (scaled by 0.75)");
    }

    #[test]
    fn image_crop_renders_all_four_edges_and_invalid_crops_fall_back_to_full_image() {
        use std::io::Cursor;
        let image=image::RgbaImage::from_fn(8,8,|x,y|if x==0||x==7||y==0||y==7 {image::Rgba([0,0,255,255])} else {image::Rgba([255,0,0,255])});
        let mut bytes=Cursor::new(Vec::new());image::DynamicImage::ImageRgba8(image).write_to(&mut bytes,image::ImageFormat::Png).unwrap();
        let bytes=bytes.into_inner();
        let pixel=|crop:Option<[f32;4]>| {
            let doc=PdfDoc {w:64.,h:64.,scale:1.,pages:vec![PagePaint {size:None,items:vec![Item::Image {bytes:bytes.clone(),x:0.,y:0.,w:64.,h:64.,crop}]}]};
            let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();let bitmap=pdf.render(0,1.).unwrap();
            let at=(2*bitmap.width as usize+2)*4;bitmap.rgba[at..at+4].to_vec()
        };
        assert_eq!(pixel(Some([0.25,0.25,0.25,0.25])),[255,0,0,255]);
        assert_eq!(pixel(None),[0,0,255,255]);
        assert_eq!(pixel(Some([0.8,0.,0.3,0.])),[0,0,255,255]);
        assert_eq!(pixel(Some([1.,0.25,0.,0.25])),[0,0,255,255]);
    }
}
