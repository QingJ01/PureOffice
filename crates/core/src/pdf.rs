//! Quartz PDFContext page-direct PDF export (macOS).
//!
//! The writer's `layout::paginate` already produces exact coordinates; this
//! module renders a flat list of paint ops per page into a real PDF via
//! `CGPDFContextCreate` — the same route the reference implementation takes
//! (`/Producer = "Quartz PDFContext"`), not a WebView print. Everything the
//! caller needs is expressed in device-independent px (96 dpi); the PDF media
//! box is in points and drawn coordinates are scaled by 72/96.
//!
//! On other platforms `write` reports `Unsupported` — the writer gate-checks
//! `SUPPORTED` first.

use crate::palette::Rgba;
use std::path::Path;

pub(crate) fn quantized_alpha(alpha:f32)->f32 {if alpha.is_finite() {(alpha.clamp(0.,1.)*255.).round() as u8 as f32/255.} else {0.}}

pub(crate) fn validate(doc:&PdfDoc)->std::io::Result<()> {
    fn invalid(message:&'static str)->std::io::Error {std::io::Error::new(std::io::ErrorKind::InvalidInput,message)}
    fn scaled(v:f32,s:f32)->bool {(v*s).is_finite()}
    fn compose(outer:[f32;6],inner:[f32;6])->Option<[f32;6]> {
        let [a,b,c,d,x,y]=outer;let [e,f,g,h,u,v]=inner;
        let matrix=[a*e+c*f,b*e+d*f,a*g+c*h,b*g+d*h,a*u+c*v+x,b*u+d*v+y];
        matrix.iter().all(|v|v.is_finite()).then_some(matrix)
    }
    fn layer_valid(layer:&crate::wordart::ArtLayer,s:f32,outer:[f32;6])->bool {
        if !crate::wordart::valid_layer(layer) {return false;}
        let Some([a,b,c,d,x,y])=compose(outer,layer.transform) else {return false;};let (tx,ty)=(x*s,y*s);
        let point=|p:tiny_skia::Point| {let (px,py)=(p.x*s,p.y*s);let (xx,yy)=(a*px+c*py+tx,b*px+d*py+ty);[px,py,tx,ty,xx,yy].iter().all(|v|v.is_finite())};
        for segment in layer.path.segments() {let valid=match segment {tiny_skia::PathSegment::MoveTo(p)|tiny_skia::PathSegment::LineTo(p)=>point(p),tiny_skia::PathSegment::QuadTo(p,q)=>point(p)&&point(q),tiny_skia::PathSegment::CubicTo(p,q,r)=>point(p)&&point(q)&&point(r),tiny_skia::PathSegment::Close=>true};if !valid {return false;}}
        match &layer.paint {
            crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {top,bottom,..})=>scaled(*top,s)&&scaled(*bottom,s)&&point(tiny_skia::Point::from_xy(0.,*top))&&point(tiny_skia::Point::from_xy(0.,*bottom)),
            crate::wordart::ArtPaint::Stroke {width,..}=>*width==0.||(*width*s*a.hypot(b).hypot(c).hypot(d)).is_finite(),
            _=>true,
        }
    }
    fn items_valid(items:&[Item],s:f32,outer:Option<[f32;6]>)->std::io::Result<()> {
        for item in items {match item {
            Item::Transform {matrix,items}=>{if !matrix.iter().all(|v|v.is_finite())||!scaled(matrix[4],s)||!scaled(matrix[5],s) {return Err(invalid("Invalid PDF transform / PDF 变换无效"));}items_valid(items,s,outer.and_then(|outer|compose(outer,*matrix)))?;}
            Item::Clip {x,y,w,h,items}=>{if ![x,y,w,h].iter().all(|v|v.is_finite())||*w<0.||*h<0.||![scaled(*x,s),scaled(*y,s),scaled(*w,s),scaled(*h,s)].iter().all(|v|*v) {return Err(invalid("Invalid PDF clip / PDF 裁剪范围无效"));}items_valid(items,s,outer)?;}
            Item::Opacity {alpha,items}=>{if !alpha.is_finite()||!(0. ..=1.).contains(alpha) {return Err(invalid("Invalid PDF group opacity / PDF 组透明度无效"));}items_valid(items,s,outer)?;}
            Item::ArtPath {layer}=>{
                if !outer.is_some_and(|outer|layer_valid(layer,s,outer)) {return Err(invalid("Invalid WordArt PDF path / 艺术字 PDF 路径无效"));}
                if let crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {start,end,..})=&layer.paint&&quantized_alpha(start.a)!=quantized_alpha(end.a) {return Err(invalid("PDF gradients require equal endpoint alpha after 8-bit quantization / PDF 渐变端点透明度量化为 8 位后必须相同"));}
            }
            _=>{}
        }}
        Ok(())
    }
    if !doc.w.is_finite()||!doc.h.is_finite()||doc.w<=0.||doc.h<=0.||!doc.scale.is_finite()||doc.scale<=0. {return Err(invalid("Invalid PDF page size or scale / PDF 页面尺寸或比例无效"));}
    for page in &doc.pages {if let Some((w,h))=page.size&&(!w.is_finite()||!h.is_finite()||w<=0.||h<=0.) {return Err(invalid("Invalid PDF media box / PDF 页面媒体框无效"));}items_valid(&page.items,doc.scale,Some([1.,0.,0.,1.,0.,0.]))?;}
    Ok(())
}

/// Quartz on macOS, krilla (`pdf_portable`) everywhere else.
pub const SUPPORTED: bool = true;

/// One styled text fragment (a `RichText` run, clipped to the drawn line).
#[derive(Clone, Debug)]
pub struct Span {
    pub text: String,
    /// PostScript/family name, ".SystemUIFont" and ".AppleSystemUIFontMonospaced"
    /// resolve to system fonts.
    pub font: String,
    /// Font size in px (scaled to pt when drawn).
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: Rgba,
    /// Highlight behind the glyphs (NSBackgroundColor).
    pub bg: Option<Rgba>,
    pub underline: bool,
    pub strike: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfAlign {
    Left,
    Center,
    Right,
}

/// One paint op on a page; x/y are top-left px inside the page.
#[derive(Clone, Debug)]
pub enum Item {
    /// Affine transform in top-left document coordinates: [a,b,c,d,tx,ty].
    Transform { matrix:[f32;6],items:Vec<Item> },
    /// Clip nested paint operations to the rectangle, restoring state afterward.
    Clip { x:f32,y:f32,w:f32,h:f32,items:Vec<Item> },
    /// Composite nested paint operations as one group at the given opacity.
    Opacity { alpha:f32,items:Vec<Item> },
    /// Text at (x, y); `w` is the column width Center/Right align against,
    /// `line` the line's px height to vertically centre in (0: draw at top).
    Text { x: f32, y: f32, w: f32, align: PdfAlign, line: f32, spans: Vec<Span> },
    /// Inline groups with per-group vertical shifts; advances are backend-local.
    TextRow { x:f32,y:f32,w:f32,align:PdfAlign,line:f32,groups:Vec<(Vec<Span>,f32)> },
    /// Filled and/or stroked rectangle.
    Rect { x: f32, y: f32, w: f32, h: f32, fill: Option<Rgba>, stroke: Option<Rgba> },
    /// A straight segment.
    Line { x0: f32, y0: f32, x1: f32, y1: f32, color: Rgba, width: f32 },
    /// A polygon (`closed`) or polyline through `pts`, filled and/or
    /// stroked at `width`.
    Poly { pts: Vec<(f32, f32)>, closed: bool, fill: Option<Rgba>, stroke: Option<Rgba>, width: f32 },
    /// Render-only WordArt path in local pixels. Both backends validate paths recursively before output; gradient endpoint alpha must match after 8-bit quantization.
    ArtPath { layer: crate::wordart::ArtLayer },
    /// An image fitted into (x, y, w, h); `crop` removes edge fractions like
    /// OOXML's a:srcRect (l, t, r, b in 0..=1).
    Image { bytes: Vec<u8>, x: f32, y: f32, w: f32, h: f32, crop: Option<[f32; 4]> },
    /// A slide picture: stretch the cropped source rectangle onto the frame.
    Picture { bytes: Vec<u8>, x:f32,y:f32,w:f32,h:f32,crop:Option<[f32;4]> },
}

/// Full-image bounds relative to a frame, before clipping to that frame.
pub fn picture_bounds(w:f32,h:f32,crop:Option<[f32;4]>)->Option<[f32;4]> {
    if !w.is_finite()||!h.is_finite()||w<=0.||h<=0. {return None;}
    let [l,t,r,b]=crop.filter(|c|c.iter().all(|v|v.is_finite()&&(0. ..=1.).contains(v))&&c[0]+c[2]<1.&&c[1]+c[3]<1.).unwrap_or([0.;4]);
    let (iw,ih)=(w/(1.-l-r),h/(1.-t-b));let bounds=[-l*iw,-t*ih,iw,ih];bounds.iter().all(|v|v.is_finite()).then_some(bounds)
}

/// One rendered page.
#[derive(Clone, Debug, Default)]
pub struct PagePaint {
    pub items: Vec<Item>,
    /// Per-page media size in points; None uses the document default.
    pub size: Option<(f32, f32)>,
}

pub(crate) fn text_row_items(item:&Item,measure:impl Fn(&[Span])->f32)->Vec<Item> {
    let Item::TextRow {x,y,w,align,line,groups}=item else {return vec![]};
    let widths:Vec<_>=groups.iter().map(|(s,_)|measure(s)).collect();let total=widths.iter().sum::<f32>();let mut x=x+match align {PdfAlign::Center=>(w-total).max(0.)/2.,PdfAlign::Right=>(w-total).max(0.),_=>0.};
    groups.iter().zip(widths).map(|((spans,dy),width)| {let item=Item::Text {x,y:y+dy,w:width,align:PdfAlign::Left,line:*line,spans:spans.clone()};x+=width;item}).collect()
}

/// A whole document: one media size and a list of pages.
#[derive(Clone, Debug)]
pub struct PdfDoc {
    /// Media box, in points.
    pub w: f32,
    pub h: f32,
    /// px → pt scale (the writer paginates at 96 dpi: 0.75).
    pub scale: f32,
    pub pages: Vec<PagePaint>,
}

/// The 128-band reflection fade differs from a continuous ramp by at most 0.35/(2×128).
pub const WORDART_REFLECTION_BANDS: usize = 128;

pub fn wordart_items(art:&crate::model::WordArt,text:&str,w:f32,h:f32,colors:&crate::wordart::Colors,font:&str,size:f32)->Result<Vec<Item>,String> {
    wordart_items_with_warning(art,text,w,h,colors,font,size).map(|(items,_)|items)
}

pub fn wordart_items_with_warning(art:&crate::model::WordArt,text:&str,w:f32,h:f32,colors:&crate::wordart::Colors,font:&str,size:f32)->Result<(Vec<Item>,Option<&'static str>),String> {
    let (prepared,warning)=crate::wordart::prepare_pdf(art,text,w,h,colors,font)?;
    let frame=prepared.frame;
    let mut painted:Vec<Item>=prepared.layers.iter().cloned().map(|layer|Item::ArtPath {layer}).collect();
    if prepared.reflection && let Some(bounds)=prepared.bounds {
        let scale=crate::wordart::raster_scale(w,h);
        let [source_bottom,start,end,translate]=crate::wordart::reflection_geometry(bounds,h,scale);
        if end>start {
            let step=(end-start)/WORDART_REFLECTION_BANDS as f32;
            for band in 0..WORDART_REFLECTION_BANDS {
                let top=start+band as f32*step;
                let bottom=if band+1==WORDART_REFLECTION_BANDS {end} else {top+step};
                let center=(top+bottom)*0.5;
                let alpha=0.35*(1.-(center-start)/(end-start));
                let reflection=Item::Transform {matrix:[1.,0.,0.,-1.,0.,translate],items:vec![Item::Clip {x:0.,y:0.,w:frame[0],h:source_bottom,items:prepared.layers.iter().cloned().map(|layer|Item::ArtPath {layer}).collect()}]};
                painted.push(Item::Opacity {alpha,items:vec![Item::Clip {x:0.,y:top,w:frame[0],h:bottom-top,items:vec![reflection]}]});
            }
        }
    }
    painted.push(Item::Text {x:0.,y:0.,w:frame[0],align:PdfAlign::Center,line:0.,spans:vec![Span {text:text.into(),font:font.into(),size,bold:true,italic:false,color:Rgba {r:0,g:0,b:0,a:0.},bg:None,underline:false,strike:false}]});
    Ok((vec![Item::Clip {x:0.,y:0.,w:frame[0],h:frame[1],items:painted}],warning))
}

/// The bytes of `doc` as a PDF file.
#[cfg(target_os = "macos")]
pub fn render(doc: &PdfDoc) -> std::io::Result<Vec<u8>> {
    validate(doc)?;
    use macos::*;
    let pool = autorelease_pool_push();
    let out = render_inner(doc);
    autorelease_pool_pop(pool);
    out
}

/// Windows / Linux: the krilla renderer.
#[cfg(not(target_os = "macos"))]
pub fn render(doc: &PdfDoc) -> std::io::Result<Vec<u8>> {
    crate::pdf_portable::render(doc)
}

/// Write `doc` to `path`.
pub fn write(doc: &PdfDoc, path: &Path) -> std::io::Result<()> {
    let bytes = render(doc)?;
    std::fs::write(path, bytes)
}

pub fn text_width(spans:&[Span]) -> f32 {
    #[cfg(target_os="macos")]
    {let pool=macos::autorelease_pool_push();let width=macos::text_width(spans);macos::autorelease_pool_pop(pool);width}
    #[cfg(not(target_os="macos"))]
    {crate::pdf_portable::text_width(spans)}
}

#[cfg(target_os = "macos")]
pub(crate) mod macos {
    use super::{Item, PdfAlign, PdfDoc, Span};
    use core_foundation::base::TCFType;
    use core_foundation::data::CFData;
    use core_graphics::context::{CGContext,CGLineCap,CGLineJoin};
    use core_graphics::geometry::{CGAffineTransform, CGPoint, CGRect, CGSize};
    use core_graphics::color_space::CGColorSpace;
    use core_graphics::gradient::{CGGradient,CGGradientDrawingOptions};
    use core_graphics::image::CGImage;
    use foreign_types::ForeignType;
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::c_void;
    use std::io::Error;

    pub(crate) fn autorelease_pool_push() -> *mut c_void {
        unsafe extern "C" { fn objc_autoreleasePoolPush() -> *mut c_void; }
        unsafe { objc_autoreleasePoolPush() }
    }
    pub(crate) fn autorelease_pool_pop(pool: *mut c_void) {
        unsafe extern "C" { fn objc_autoreleasePoolPop(pool: *mut c_void); }
        unsafe { objc_autoreleasePoolPop(pool) }
    }

    /// Paint one page's items into `cx` — shared with `crate::print`, where
    /// the context is NSPrintOperation's instead of a PDF context.
    pub(crate) fn paint_items(cx: &CGContext, doc: &PdfDoc, items: &[Item]) {
        for item in items {
            draw_item(cx, doc, item);
        }
    }

    type CFMutableDataRef = *mut c_void;
    type CGDataConsumerRef = *mut c_void;
    type CGImageSourceRef = *mut c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataCreateMutable(allocator: *const c_void, capacity: isize) -> CFMutableDataRef;
        fn CFDataGetBytePtr(data: CFMutableDataRef) -> *const u8;
        fn CFDataGetLength(data: CFMutableDataRef) -> isize;
        fn CFRelease(cf: *const c_void);
        fn CFAttributedStringSetAttribute(s:*mut c_void,range:core_foundation::base::CFRange,name:*const c_void,value:*const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGDataConsumerCreateWithCFData(data: CFMutableDataRef) -> CGDataConsumerRef;
        fn CGPDFContextCreate(consumer: CGDataConsumerRef, media_box: *const CGRect, aux: *const c_void) -> core_graphics::sys::CGContextRef;
        fn CGContextBeginPage(ctx: core_graphics::sys::CGContextRef, page_info: *const c_void);
        fn CGContextEndPage(ctx: core_graphics::sys::CGContextRef);
        fn CGContextSetAlpha(ctx: core_graphics::sys::CGContextRef, alpha: f64);
        fn CGContextBeginTransparencyLayer(ctx: core_graphics::sys::CGContextRef, auxiliary_info: *const c_void);
        fn CGContextEndTransparencyLayer(ctx: core_graphics::sys::CGContextRef);
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageSourceCreateWithData(data: *const c_void, options: *const c_void) -> CGImageSourceRef;
        fn CGImageSourceCreateImageAtIndex(src: CGImageSourceRef, index: usize, options: *const c_void) -> core_graphics::sys::CGImageRef;
    }

    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        fn CTLineCreateWithAttributedString(s:*const c_void)->*const c_void;
        fn CTLineGetTypographicBounds(line:*const c_void,ascent:*mut f64,descent:*mut f64,leading:*mut f64)->f64;
        fn CTLineGetOffsetForStringIndex(line:*const c_void,index:isize,secondary:*mut f64)->f64;
        fn CTFontGetGlyphsForCharacters(font:*const c_void,characters:*const u16,glyphs:*mut u16,count:isize)->bool;
        fn CTGlyphInfoCreateWithGlyph(glyph:u16,font:*const c_void,base_string:*const c_void)->*const c_void;
        static kCTGlyphInfoAttributeName:*const c_void;
    }

    // NSString attribute keys live in AppKit.
    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSFontAttributeName: *const Object;
        static NSForegroundColorAttributeName: *const Object;
        static NSUnderlineStyleAttributeName: *const Object;
        static NSStrikethroughStyleAttributeName: *const Object;
    }

    const UTF8: usize = 4; // NSUTF8StringEncoding

    pub(crate) fn ns_str(s: &str) -> *mut Object {
        unsafe {
            let o: *mut Object = msg_send![class!(NSString), alloc];
            let o: *mut Object = msg_send![o, initWithBytes: s.as_ptr() length: s.len() encoding: UTF8];
            let _: *mut Object = msg_send![o, autorelease];
            o
        }
    }

    fn ns_color(c: &super::Rgba) -> *mut Object {
        unsafe {
            msg_send![class!(NSColor), colorWithSRGBRed: (c.r as f64) / 255.0 green: (c.g as f64) / 255.0 blue: (c.b as f64) / 255.0 alpha: super::quantized_alpha(c.a) as f64]
        }
    }

    /// The NSFont for a span; falls back to the system font on unknown names.
    fn ns_font(s: &Span) -> *mut Object {
        unsafe {
            let size = s.size.max(1.) as f64;
            let mut font: *mut Object = if s.font == ".SystemUIFont" {
                msg_send![class!(NSFont), systemFontOfSize: size weight: if s.bold { 0.4f64 } else { 0.0 }]
            } else if s.font == ".AppleSystemUIFontMonospaced" {
                msg_send![class!(NSFont), monospacedSystemFontOfSize: size weight: if s.bold { 0.4f64 } else { 0.0 }]
            } else {
                let name = ns_str(&s.font);
                msg_send![class!(NSFont), fontWithName: name size: size]
            };
            if font.is_null() {
                font = msg_send![class!(NSFont), systemFontOfSize: size weight: 0.0f64];
            }
            if s.bold && s.font != ".SystemUIFont" && s.font != ".AppleSystemUIFontMonospaced" {
                let mgr: *mut Object = msg_send![class!(NSFontManager), sharedFontManager];
                let bolded: *mut Object = msg_send![mgr, convertFont: font toHaveTrait: 2usize]; // NSBoldFontMask
                if !bolded.is_null() {
                    font = bolded;
                }
            }
            if s.italic {
                let mgr: *mut Object = msg_send![class!(NSFontManager), sharedFontManager];
                let slanted: *mut Object = msg_send![mgr, convertFont: font toHaveTrait: 1usize]; // NSItalicFontMask
                if !slanted.is_null() {
                    font = slanted;
                }
            }
            font
        }
    }

    /// One span as an NSMutableAttributedString appended to `out`.
    fn append_span(out: *mut Object, s: &Span) {
        unsafe {
            // The equation placeholder has no glyph in text fonts: render as –.
            let text = if s.color.a==0. {s.text.clone()} else {s.text.replace('\u{fffc}', "–")};
            let font = ns_font(s);
            let attrs: *mut Object = msg_send![class!(NSMutableDictionary), alloc];
            let attrs: *mut Object = msg_send![attrs, init];
            let _: () = msg_send![attrs, setObject: font forKey: NSFontAttributeName];
            let color = ns_color(&s.color);
            let _: () = msg_send![attrs, setObject: color forKey: NSForegroundColorAttributeName];
            if s.underline || s.strike {
                let one: *mut Object = msg_send![class!(NSNumber), numberWithInt: 1i32];
                if s.underline {
                    let _: () = msg_send![attrs, setObject: one forKey: NSUnderlineStyleAttributeName];
                }
                if s.strike {
                    let _: () = msg_send![attrs, setObject: one forKey: NSStrikethroughStyleAttributeName];
                }
            }
            let _: *mut Object = msg_send![attrs, autorelease];
            let piece: *mut Object = msg_send![class!(NSMutableAttributedString), alloc];
            let str = ns_str(&text);
            let piece: *mut Object = msg_send![piece, initWithString: str attributes: attrs];
            if s.color.a==0. {
                let mut offset=0;
                for ch in text.chars() {
                    let mut units=[0u16;2];let units=ch.encode_utf16(&mut units);let mut glyphs=[0u16;2];
                    if !CTFontGetGlyphsForCharacters(font.cast(),units.as_ptr(),glyphs.as_mut_ptr(),units.len() as isize)
                        && !crate::pdf_portable::outline_runs(&s.font,&ch.to_string()).iter().any(|(data,index,_)|ttf_parser::Face::parse(data,*index).ok().and_then(|face|face.glyph_index(ch)).is_some_and(|g|g.0!=0)) {
                        let mut substitute=0u16;
                        if CTFontGetGlyphsForCharacters(font.cast(),&('?' as u16),&mut substitute,1) {
                            let info=CTGlyphInfoCreateWithGlyph(substitute,font.cast(),ns_str(&ch.to_string()).cast());
                            if !info.is_null() {CFAttributedStringSetAttribute(piece.cast(),core_foundation::base::CFRange {location:offset,length:units.len() as isize},kCTGlyphInfoAttributeName,info);CFRelease(info);}
                        }
                    }
                    offset+=units.len() as isize;
                }
            }
            let _: *mut Object = msg_send![piece, autorelease];
            let _: () = msg_send![out, appendAttributedString: piece];
        }
    }

    /// An item's px value in points.
    #[inline]
    fn pt(v: f32, doc: &PdfDoc) -> f64 {
        v as f64 * doc.scale as f64
    }

    pub(super) fn text_width(spans:&[Span]) -> f32 {
        unsafe {
            let s:*mut Object=msg_send![class!(NSMutableAttributedString),alloc];let s:*mut Object=msg_send![s,init];
            for span in spans {append_span(s,span);}
            let size:CGSize=msg_send![s,size];let _:()=msg_send![s,release];size.width as f32
        }
    }

    /// Draw one attributed string; (x, y) is the line's top-left in px and
    /// `line` its px height — the text is vertically centred inside it.
    fn draw_text(cx: &CGContext, doc: &PdfDoc, x: f32, y: f32, w: f32, align: PdfAlign, line: f32, spans: &[Span]) {
        if spans.is_empty() {
            return;
        }
        unsafe {
            let s: *mut Object = msg_send![class!(NSMutableAttributedString), alloc];
            let s: *mut Object = msg_send![s, init];
            let _: *mut Object = msg_send![s, autorelease];
            for sp in spans {
                append_span(s, sp);
            }
            let mut x = x as f64;
            let mut y = y as f64;
            let size: CGSize = msg_send![s, size];
            if line > 0. {
                y += (line as f64 - size.height).max(0.) / 2.;
            }
            match align {
                PdfAlign::Center => x += (w as f64 - size.width).max(0.) / 2.,
                PdfAlign::Right => x += (w as f64 - size.width).max(0.),
                _ => {}
            }
            // NSStringDrawing needs a flipped (y-down) CTM to draw upright:
            // flip locally so (x, y) is the text's top-left in page px.
            cx.save();
            cx.translate(0., doc.h as f64);
            cx.scale(doc.scale as f64, -(doc.scale as f64));
            if spans.iter().any(|s|s.bg.is_some()) {
                let line=CTLineCreateWithAttributedString(s.cast());
                if !line.is_null() {
                    let (mut asc,mut desc,mut leading)=(0.,0.,0.);CTLineGetTypographicBounds(line,&mut asc,&mut desc,&mut leading);let base=y+size.height-desc;let mut start=0isize;
                    for sp in spans {let end=start+sp.text.encode_utf16().count() as isize;if let Some(bg)=&sp.bg {let single:*mut Object=msg_send![class!(NSMutableAttributedString),alloc];let single:*mut Object=msg_send![single,init];append_span(single,sp);let run=CTLineCreateWithAttributedString(single.cast());if !run.is_null() {let (mut a,mut d,mut l)=(0.,0.,0.);CTLineGetTypographicBounds(run,&mut a,&mut d,&mut l);let left=CTLineGetOffsetForStringIndex(line,start,std::ptr::null_mut());let right=CTLineGetOffsetForStringIndex(line,end,std::ptr::null_mut());let (r,g,b,alpha)=rgba(bg);cx.set_rgb_fill_color(r,g,b,alpha);cx.fill_rect(CGRect::new(&CGPoint::new(x+left.min(right),base-a),&CGSize::new((right-left).abs(),a+d)));CFRelease(run);}let _:()=msg_send![single,release];}start=end;}
                    CFRelease(line);
                }
            }
            let _: () = msg_send![s, drawAtPoint: CGPoint::new(x, y)];
            cx.restore();
        }
    }

    fn rgba(c: &super::Rgba) -> (f64, f64, f64, f64) {
        (c.r as f64 / 255., c.g as f64 / 255., c.b as f64 / 255., super::quantized_alpha(c.a) as f64)
    }

    fn art_point(cx:&CGContext,doc:&PdfDoc,x:f32,y:f32) {cx.move_to_point(pt(x,doc),doc.h as f64-pt(y,doc));}

    fn art_segment(cx:&CGContext,doc:&PdfDoc,segment:tiny_skia::PathSegment) {
        match segment {
            tiny_skia::PathSegment::MoveTo(p)=>art_point(cx,doc,p.x,p.y),
            tiny_skia::PathSegment::LineTo(p)=>cx.add_line_to_point(pt(p.x,doc),doc.h as f64-pt(p.y,doc)),
            tiny_skia::PathSegment::QuadTo(p,q)=>cx.add_quad_curve_to_point(pt(p.x,doc),doc.h as f64-pt(p.y,doc),pt(q.x,doc),doc.h as f64-pt(q.y,doc)),
            tiny_skia::PathSegment::CubicTo(p,q,r)=>cx.add_curve_to_point(pt(p.x,doc),doc.h as f64-pt(p.y,doc),pt(q.x,doc),doc.h as f64-pt(q.y,doc),pt(r.x,doc),doc.h as f64-pt(r.y,doc)),
            tiny_skia::PathSegment::Close=>cx.close_path(),
        }
    }

    fn draw_art_path(cx:&CGContext,doc:&PdfDoc,layer:&crate::wordart::ArtLayer) {
        if !crate::wordart::valid_layer(layer)||!doc.scale.is_finite()||doc.scale<=0.||!doc.h.is_finite() {return;}
        let [a,b,c,d,x,y]=layer.transform;let (h,s)=(doc.h as f64,doc.scale as f64);
        cx.save();cx.concat_ctm(CGAffineTransform::new(a as f64,-(b as f64),-(c as f64),d as f64,s*x as f64+c as f64*h,h*(1.-d as f64)-s*y as f64));
        let trace=||{cx.begin_path();for segment in layer.path.segments(){art_segment(cx,doc,segment);}};
        match &layer.paint {
            crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Solid(c))=>{let (r,g,b,a)=rgba(c);cx.set_rgb_fill_color(r,g,b,a);trace();cx.fill_path();}
            crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {top,bottom,start,end})=>{
                let space=CGColorSpace::create_device_rgb();let (r1,g1,b1,_)=rgba(start);let (r2,g2,b2,_)=rgba(end);let components=[r1,g1,b1,1.,r2,g2,b2,1.];let gradient=CGGradient::create_with_color_components(&space,&components,&[0.,1.],2);
                trace();cx.clip();cx.set_alpha(super::quantized_alpha(start.a) as f64);cx.draw_linear_gradient(&gradient,CGPoint::new(0.,h-pt(*top,doc)),CGPoint::new(0.,h-pt(*bottom,doc)),CGGradientDrawingOptions::CGGradientDrawsBeforeStartLocation|CGGradientDrawingOptions::CGGradientDrawsAfterEndLocation);
            }
            crate::wordart::ArtPaint::Stroke {color,width} if *width>0.=>{let (r,g,b,a)=rgba(color);cx.set_rgb_stroke_color(r,g,b,a);cx.set_line_width(pt(*width,doc));cx.set_line_cap(CGLineCap::CGLineCapButt);cx.set_line_join(CGLineJoin::CGLineJoinMiter);cx.set_miter_limit(4.);trace();cx.stroke_path();}
            crate::wordart::ArtPaint::Stroke {..}=>{}
        }
        cx.restore();
    }

    fn draw_item(cx: &CGContext, doc: &PdfDoc, item: &Item) {
        match item {
            Item::Transform {matrix,items} => {
                if !matrix.iter().all(|v|v.is_finite()) {return;}
                let [a,b,c,d,x,y]=matrix.map(|v|v as f64);let h=doc.h as f64;let s=doc.scale as f64;
                cx.save();
                // Conjugate the y-down document matrix by the PDF page flip.
                cx.concat_ctm(CGAffineTransform::new(a,-b,-c,d,s*x+c*h,h*(1.-d)-s*y));
                for item in items {draw_item(cx,doc,item);}
                cx.restore();
            }
            Item::Clip { x,y,w,h,items } => {
                if *w<=0. || *h<=0. { return; }
                cx.save();
                cx.clip_to_rect(CGRect::new(&CGPoint::new(pt(*x,doc),doc.h as f64-pt(*y,doc)-pt(*h,doc)),&CGSize::new(pt(*w,doc),pt(*h,doc))));
                for item in items { draw_item(cx,doc,item); }
                cx.restore();
            }
            Item::Opacity {alpha,items} => {
                if !alpha.is_finite() {return;}
                cx.save();
                // A group of one clipped run clips outside the layer: Quartz
                // rounds a clip set inside a transparency layer out to whole
                // points (a 0.225pt band came out as `0 37 45 1 re`), so the
                // WordArt reflection's thin fade bands printed far too faint.
                let items=match items.as_slice() {
                    [Item::Clip {x,y,w,h,items}]=>{if *w<=0.||*h<=0. {cx.restore();return;}cx.clip_to_rect(CGRect::new(&CGPoint::new(pt(*x,doc),doc.h as f64-pt(*y,doc)-pt(*h,doc)),&CGSize::new(pt(*w,doc),pt(*h,doc))));items}
                    items=>items,
                };
                unsafe {let raw=cx.as_ptr() as core_graphics::sys::CGContextRef;CGContextSetAlpha(raw,alpha.clamp(0.,1.) as f64);CGContextBeginTransparencyLayer(raw,std::ptr::null());}
                for item in items {draw_item(cx,doc,item);}
                unsafe {CGContextEndTransparencyLayer(cx.as_ptr() as core_graphics::sys::CGContextRef);}
                cx.restore();
            }
            Item::Text { x, y, w, align, line, spans } => draw_text(cx, doc, *x, *y, *w, *align, *line, spans),
            Item::TextRow {..} => for item in super::text_row_items(item,text_width) {draw_item(cx,doc,&item);},
            Item::ArtPath {layer} => draw_art_path(cx,doc,layer),
            Item::Rect { x, y, w, h, fill, stroke } => {
                let r = CGRect::new(&CGPoint::new(pt(*x, doc), doc.h as f64 - pt(*y, doc) - pt(*h, doc)), &CGSize::new(pt(*w, doc), pt(*h, doc)));
                if let Some(c) = fill {
                    let (r_, g, b, a) = rgba(c);
                    cx.set_rgb_fill_color(r_, g, b, a);
                    cx.fill_rect(r);
                }
                if let Some(c) = stroke {
                    let (r_, g, b, a) = rgba(c);
                    cx.set_rgb_stroke_color(r_, g, b, a);
                    cx.set_line_width(doc.scale as f64);
                    cx.stroke_rect(r);
                }
            }
            Item::Line { x0, y0, x1, y1, color, width } => {
                let (r_, g, b, a) = rgba(color);
                cx.set_rgb_stroke_color(r_, g, b, a);
                cx.set_line_width(pt(*width, doc));
                cx.begin_path();
                cx.move_to_point(pt(*x0, doc), doc.h as f64 - pt(*y0, doc));
                cx.add_line_to_point(pt(*x1, doc), doc.h as f64 - pt(*y1, doc));
                cx.stroke_path();
            }
            Item::Poly { pts, closed, fill, stroke, width } => {
                let trace = || {
                    cx.begin_path();
                    for (i, &(x, y)) in pts.iter().enumerate() {
                        let (px_, py) = (pt(x, doc), doc.h as f64 - pt(y, doc));
                        if i == 0 { cx.move_to_point(px_, py) } else { cx.add_line_to_point(px_, py) }
                    }
                    if *closed {
                        cx.close_path();
                    }
                };
                if let Some(c) = fill.filter(|_| *closed) {
                    let (r_, g, b, a) = rgba(&c);
                    cx.set_rgb_fill_color(r_, g, b, a);
                    trace();
                    cx.fill_path();
                }
                if let Some(c) = stroke {
                    let (r_, g, b, a) = rgba(c);
                    cx.set_rgb_stroke_color(r_, g, b, a);
                    cx.set_line_width(pt(*width, doc));
                    trace();
                    cx.stroke_path();
                }
            }
            Item::Picture {bytes,x,y,w,h,crop}=>{
                let Some([dx,dy,iw,ih])=super::picture_bounds(*w,*h,*crop) else {return;};
                let data=CFData::from_buffer(bytes);let src=unsafe {CGImageSourceCreateWithData(data.as_concrete_TypeRef() as *const c_void,std::ptr::null())};if src.is_null() {return;}
                let img=unsafe {CGImageSourceCreateImageAtIndex(src,0,std::ptr::null())};unsafe {CFRelease(src)};if img.is_null() {return;}
                let img=unsafe {CGImage::from_ptr(img)};cx.save();
                cx.clip_to_rect(CGRect::new(&CGPoint::new(pt(*x,doc),doc.h as f64-pt(*y+*h,doc)),&CGSize::new(pt(*w,doc),pt(*h,doc))));
                cx.draw_image(CGRect::new(&CGPoint::new(pt(*x+dx,doc),doc.h as f64-pt(*y+dy+ih,doc)),&CGSize::new(pt(iw,doc),pt(ih,doc))),&img);cx.restore();
            }
            Item::Image { bytes, x, y, w, h, crop } => {
                let data = CFData::from_buffer(bytes);
                let src = unsafe { CGImageSourceCreateWithData(data.as_concrete_TypeRef() as *const c_void, std::ptr::null()) };
                if src.is_null() {
                    return;
                }
                let img = unsafe { CGImageSourceCreateImageAtIndex(src, 0, std::ptr::null()) };
                unsafe { CFRelease(src) };
                if img.is_null() {
                    return;
                }
                let mut img = unsafe { CGImage::from_ptr(img) };
                if let Some(c) = crop {
                    let (iw, ih) = (img.width() as f64, img.height() as f64);
                    let rect = CGRect::new(
                        &CGPoint::new(c[0].clamp(0., 1.) as f64 * iw, c[1].clamp(0., 1.) as f64 * ih),
                        &CGSize::new((1. - c[0] - c[2]).clamp(0., 1.) as f64 * iw, (1. - c[1] - c[3]).clamp(0., 1.) as f64 * ih),
                    );
                    if let Some(cut) = img.cropped(rect) {
                        img = cut;
                    }
                }
                // Fit inside the box keeping aspect, centred horizontally.
                let (iw, ih) = (img.width() as f64, img.height() as f64);
                let (bw, bh) = (pt(*w, doc), pt(*h, doc));
                let f = (bw / iw).min(bh / ih).min(1.);
                let (dw, dh) = (iw * f, ih * f);
                let dx = pt(*x, doc) + (bw - dw).max(0.) / 2.;
                let dy = doc.h as f64 - pt(*y, doc) - dh;
                cx.draw_image(CGRect::new(&CGPoint::new(dx, dy), &CGSize::new(dw, dh)), &img);
            }
        }
    }

    /// The whole document through CGPDFContext. Returns the PDF bytes.
    pub(super) fn render_inner(doc: &PdfDoc) -> std::io::Result<Vec<u8>> {
        unsafe {
            let data = CFDataCreateMutable(std::ptr::null(), 0);
            if data.is_null() {
                return Err(Error::other("CFDataCreateMutable failed"));
            }
            let consumer = CGDataConsumerCreateWithCFData(data);
            if consumer.is_null() {
                CFRelease(data);
                return Err(Error::other("CGDataConsumerCreateWithCFData failed"));
            }
            let media = CGRect::new(&CGPoint::new(0., 0.), &CGSize::new(doc.w as f64, doc.h as f64));
            let raw = CGPDFContextCreate(consumer, &media, std::ptr::null());
            if raw.is_null() {
                CFRelease(consumer);
                CFRelease(data);
                return Err(Error::other("CGPDFContextCreate failed"));
            }
            let cx = CGContext::from_ptr(raw);
            cx.set_allows_font_smoothing(true);
            cx.set_should_smooth_fonts(true);
            // NSStringDrawing requires a current NSGraphicsContext; a headless
            // process (tests, background threads) has none. Flip flag YES makes
            // drawAtPoint take y-down/top-left coordinates — matching layout.
            // Drain an inner pool so the wrapper releases its context ref
            // before `cx` drops — the context writes the trailer on dealloc.
            let pool = autorelease_pool_push();
            let gctx: *mut Object = msg_send![class!(NSGraphicsContext), graphicsContextWithCGContext: raw flipped: true];
            let prev: *mut Object = msg_send![class!(NSGraphicsContext), currentContext];
            let _: () = msg_send![class!(NSGraphicsContext), setCurrentContext: gctx];
            for page in &doc.pages {
                let (w,h) = page.size.unwrap_or((doc.w,doc.h));
                let media = CGRect::new(&CGPoint::new(0.,0.), &CGSize::new(w as f64,h as f64));
                let page_doc = PdfDoc { w,h,scale:doc.scale,pages:vec![] };
                CGContextBeginPage(raw, &media as *const CGRect as *const c_void);
                for item in &page.items {
                    draw_item(&cx, &page_doc, item);
                }
                CGContextEndPage(raw);
            }
            let _: () = msg_send![class!(NSGraphicsContext), setCurrentContext: prev];
            autorelease_pool_pop(pool);
            // Drop order matters: context writes its trailer on release.
            drop(cx);
            CFRelease(consumer);
            let len = CFDataGetLength(data);
            let ptr = CFDataGetBytePtr(data);
            let bytes = if len > 0 && !ptr.is_null() { std::slice::from_raw_parts(ptr, len as usize).to_vec() } else { vec![] };
            CFRelease(data);
            if bytes.len() < 8 {
                return Err(Error::other("Quartz produced no output"));
            }
            Ok(bytes)
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette;
    use std::io::Read;

    fn test_rect_path(x:f32,y:f32,w:f32,h:f32)->std::sync::Arc<tiny_skia::Path> {
        let mut path=tiny_skia::PathBuilder::new();path.move_to(x,y);path.line_to(x+w,y);path.line_to(x+w,y+h);path.line_to(x,y+h);path.close();std::sync::Arc::new(path.finish().unwrap())
    }

    fn test_art(path:std::sync::Arc<tiny_skia::Path>,paint:crate::wordart::ArtPaint)->Item {
        Item::ArtPath {layer:crate::wordart::ArtLayer {path,transform:[1.,0.,0.,1.,0.,0.],paint}}
    }

    fn wordart_scene(art:&crate::model::WordArt,text:&str,colors:&crate::wordart::Colors)->(std::sync::Arc<Vec<u8>>,PdfDoc) {
        // Vectors in the raster's own font (the system one, as on screen and in a
        // default document): "Arial" matched it only on macOS, where the system
        // font has no outlines and Arial stands in; Windows draws Segoe UI.
        let (w,h)=(160.,80.);let png=crate::wordart::render(art,text,w,h,colors).unwrap();
        let mut items=vec![Item::Rect {x:0.,y:0.,w,h,fill:Some(palette::hex(0xFFFFFF)),stroke:None}];items.extend(wordart_items(art,text,w,h,colors,"",32.).unwrap());
        (png,PdfDoc {w:w*0.75,h:h*0.75,scale:0.75,pages:vec![PagePaint {size:None,items}]})
    }

    fn composite_rgba(rgba:&[u8])->Vec<[u8;3]> {
        rgba.as_chunks::<4>().0.iter().map(|p|{let a=p[3] as u16;[0,1,2].map(|i|((p[i] as u16*a+255*(255-a)+127)/255) as u8)}).collect()
    }

    fn ink_bounds(pixels:&[[u8;3]],w:u32,h:u32)->Option<[u32;4]> {
        let mut bounds=[w,h,0,0];let mut any=false;
        for (i,p) in pixels.iter().enumerate() {if p.iter().any(|v|*v<245) {let (x,y)=(i as u32%w,i as u32/w);bounds=[bounds[0].min(x),bounds[1].min(y),bounds[2].max(x),bounds[3].max(y)];any=true;}}
        any.then_some(bounds)
    }

    fn raster_error(expected:&[[u8;3]],actual:&[[u8;3]],w:u32,h:u32)->(f64,f64,f64,u32) {
        let(mut total,mut ink_total,mut channels)=(0u64,0u64,0u64);let(mut intersection,mut union)=(0u64,0u64);
        for (e,a) in expected.iter().zip(actual) {let e_ink=e.iter().any(|v|*v<245);let a_ink=a.iter().any(|v|*v<245);intersection+=u64::from(e_ink&&a_ink);union+=u64::from(e_ink||a_ink);for i in 0..3 {let d=e[i].abs_diff(a[i]) as u64;total+=d;if e_ink {ink_total+=d;}channels+=1;}}
        let a=ink_bounds(expected,w,h).unwrap();let b=ink_bounds(actual,w,h).unwrap();let delta=[a[0].abs_diff(b[0]),a[1].abs_diff(b[1]),a[2].abs_diff(b[2]),a[3].abs_diff(b[3])].into_iter().max().unwrap();
        (total as f64/(channels as f64).max(1.),ink_total as f64/(expected.iter().filter(|p|p.iter().any(|v|*v<245)).count() as f64*3.).max(1.),intersection as f64/union.max(1) as f64,delta)
    }

    fn decoded_pdf_streams(data:&[u8])->Vec<Vec<u8>> {
        let mut streams=Vec::new();let mut cursor=0;
        while let Some(offset)=data.get(cursor..).and_then(|tail|tail.windows(6).position(|w|w==b"stream")) {
            let marker=cursor+offset;let object_start=data[..marker].windows(3).rposition(|w|w==b"obj").map(|i|i+3).unwrap_or(0);let header=&data[object_start..marker];let mut start=marker+6;
            if data.get(start)==Some(&b'\r') {start+=1;}
            if data.get(start)==Some(&b'\n') {start+=1;}
            let Some(length)=data.get(start..).and_then(|tail|tail.windows(9).position(|w|w==b"endstream")) else {break;};let end=start+length;let mut bytes=data[start..end].to_vec();
            while bytes.last().is_some_and(|b|b.is_ascii_whitespace()) {bytes.pop();}
            if header.windows(11).any(|w|w==b"FlateDecode") {let mut decoded=Vec::new();if flate2::read::ZlibDecoder::new(bytes.as_slice()).read_to_end(&mut decoded).is_ok(){bytes=decoded;}}
            streams.push(bytes);cursor=end+9;
        }
        streams
    }

    fn has_pdf_operator(streams:&[Vec<u8>],operator:&[u8])->bool {streams.iter().any(|s|s.split(|b|b.is_ascii_whitespace()).any(|token|token==operator))}

    #[test]
    fn thin_opacity_bands_keep_their_coverage_in_both_renderers() {
        // The reflection fade: many sub-pixel clipped groups at the same alpha.
        let flip=Item::Transform {matrix:[1.,0.,0.,-1.,0.,60.],items:vec![test_art(test_rect_path(10.,10.,40.,40.),crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Solid(palette::hex(0))))]};
        let mut items=vec![Item::Rect {x:0.,y:0.,w:60.,h:60.,fill:Some(palette::hex(0xFFFFFF)),stroke:None}];
        items.extend((0..134).map(|b|Item::Opacity {alpha:0.35,items:vec![Item::Clip {x:0.,y:10.+b as f32*0.3,w:60.,h:0.3,items:vec![flip.clone()]}]}));
        let doc=PdfDoc {w:45.,h:45.,scale:0.75,pages:vec![PagePaint {size:None,items}]};
        let ink=|bytes:Vec<u8>| {let bm=pureoffice_pdf::Pdf::open(bytes).unwrap().render(0,96./72.).unwrap();let i=((30*bm.width+30)*4) as usize;bm.rgba[i]};
        let (native,portable)=(ink(render(&doc).unwrap()),ink(crate::pdf_portable::render(&doc).unwrap()));
        assert!(native.abs_diff(portable)<=3&&native<200,"native {native} portable {portable}");
    }

    #[test]
    fn wordart_missing_glyph_keeps_other_content_and_original_search_text() {
        let art=crate::model::WordArt::default();let source="Missing ? \u{0378}\u{10FFFD}";
        let colors=crate::wordart::Colors {fill:palette::hex(0x0078D4),gradient:None,outline:None,glow:None,shadow:palette::hex(0)};
        assert!(matches!(crate::wordart::prepare_with_font_checked(&art,source,300.,90.,&colors,"Arial"),Err(crate::wordart::PrepareError::MissingGlyph)));
        let (mut items,warning)=wordart_items_with_warning(&art,source,300.,90.,&colors,"Arial",32.).unwrap();
        assert_eq!(warning,Some(crate::wordart::PDF_FONT_WARNING));
        let (valid,warning)=wordart_items_with_warning(&art,"AzureRim",300.,90.,&colors,"Arial",32.).unwrap();assert!(warning.is_none());
        items.push(Item::Transform {matrix:[1.,0.,0.,1.,0.,100.],items:valid});
        items.push(Item::Text {x:0.,y:210.,w:320.,align:PdfAlign::Left,line:0.,spans:vec![Span {text:"Ordinary body survives".into(),font:"Arial".into(),size:16.,bold:false,italic:false,color:palette::hex(0),bg:None,underline:false,strike:false}]});
        let doc=PdfDoc {w:320.,h:260.,scale:1.,pages:vec![PagePaint {size:None,items}]};
        for renderer in [render,crate::pdf_portable::render] {
            let bytes=renderer(&doc).unwrap();assert!(!bytes.windows(b"/Subtype /Image".len()).any(|s|s==b"/Subtype /Image"));
            let parsed=pureoffice_pdf::Pdf::open(bytes).unwrap();let text=parsed.text(0);
            for source in [source,"AzureRim","Ordinary body survives"] {assert_eq!(text.matches(source).count(),1,"{text:?}");}
            let bitmap=parsed.render(0,1.).unwrap();assert!(bitmap.rgba.as_chunks::<4>().0.iter().any(|p|p[0]>120&&p[1]<60&&p[2]<60));
        }
        let mut invalid=art.clone();invalid.outline_width=f32::NAN;
        assert!(wordart_items(&invalid,source,300.,90.,&colors,"Arial",32.).is_err());
        assert!(wordart_items(&art,source,0.,90.,&colors,"Arial",32.).is_err());
        assert!(wordart_items(&art,&"\u{0378}".repeat(4097),300.,90.,&colors,"Arial",32.).is_err());
        let over_budget=format!("{}\u{0378}","龘".repeat(4095));
        assert!(matches!(crate::wordart::prepare_with_font_checked(&art,&over_budget,300.,90.,&colors,"Arial"),Err(crate::wordart::PrepareError::Invalid(_))));
        assert!(wordart_items(&art,&over_budget,300.,90.,&colors,"Arial",32.).is_err());
        assert!(wordart_items_with_warning(&art,"",300.,90.,&colors,"Arial",32.).unwrap().1.is_none());
    }

    #[test]
    fn srgb_text_and_fill_colors_match_exactly_in_both_pdf_renderers() {
        let colors=[0xFF0000,0x00FF00,0x0000FF,0xFF00FF,0x00FFFF,0xFFFF00,0xE8F2FF];
        let pages=colors.into_iter().map(|color|PagePaint {size:None,items:vec![Item::Rect {x:0.,y:0.,w:240.,h:150.,fill:Some(palette::hex(0xFFFFFF)),stroke:None},Item::Rect {x:10.,y:10.,w:40.,h:40.,fill:Some(palette::hex(color)),stroke:None},Item::Text {x:10.,y:65.,w:220.,align:PdfAlign::Left,line:0.,spans:vec![Span {text:"MMMM".into(),font:"Arial".into(),size:60.,bold:true,italic:false,color:palette::hex(color),bg:None,underline:false,strike:false}]}]}).collect();
        let doc=PdfDoc {w:240.,h:150.,scale:1.,pages};
        for (name,renderer) in [("native",render as fn(&PdfDoc)->std::io::Result<Vec<u8>>),("portable",crate::pdf_portable::render)] {let pdf=pureoffice_pdf::Pdf::open(renderer(&doc).unwrap()).unwrap();for (i,color) in colors.into_iter().enumerate() {let bm=pdf.render(i,1.).unwrap();let rgb=[(color>>16) as u8,(color>>8) as u8,color as u8];let at=(20*bm.width as usize+20)*4;assert_eq!(&bm.rgba[at..at+3],rgb,"{name} fill {color:06X}");let mut counts=std::collections::HashMap::new();for y in 65..145 {for x in 10..230 {let at=(y*bm.width as usize+x)*4;let pixel=[bm.rgba[at],bm.rgba[at+1],bm.rgba[at+2]];if pixel!=[255,255,255] {*counts.entry(pixel).or_insert(0usize)+=1;}}}let dominant=counts.into_iter().max_by_key(|(_,count)|*count).unwrap();assert_eq!(dominant.0,rgb,"{name} text {color:06X}");assert!(dominant.1>100);}}
    }

    #[test]
    fn picture_crop_maps_source_edges_to_frame_without_aspect_fit() {
        for (w,h,crop) in [(384.,288.,Some([0.125,0.,0.,0.])),(384.,288.,Some([0.25,0.125,0.125,0.25])),(384.,288.,None),(96.,300.,None)] {
            let [dx,dy,iw,ih]=picture_bounds(w,h,crop).unwrap();let [l,t,r,b]=crop.unwrap_or([0.;4]);
            for error in [dx+l*iw,dy+t*ih,dx+(1.-r)*iw-w,dy+(1.-b)*ih-h] {assert!(error.abs()<0.0001);}
        }
        assert_eq!(picture_bounds(384.,288.,None),Some([-0.,-0.,384.,288.]));
        for crop in [[f32::NAN,0.,0.,0.],[1.,0.,0.,0.],[-0.1,0.,0.,0.],[0.5,0.,0.5,0.]] {assert_eq!(picture_bounds(384.,288.,Some(crop)),picture_bounds(384.,288.,None));}
        for (w,h) in [(0.,1.),(1.,-1.),(f32::INFINITY,1.)] {assert!(picture_bounds(w,h,None).is_none());}
    }

    #[test]
    fn picture_crop_and_uncropped_stretch_fill_frame_in_both_pdf_renderers() {
        let source=image::RgbImage::from_fn(8,8,|x,y|image::Rgb(if x==0 {[0,0,255]} else if y<4 {[255,0,0]} else {[0,255,0]}));
        let mut png=std::io::Cursor::new(vec![]);source.write_to(&mut png,image::ImageFormat::Png).unwrap();let bytes=png.into_inner();
        let pages=[Some([0.125,0.,0.,0.]),None].into_iter().map(|crop|PagePaint {size:None,items:vec![Item::Rect {x:0.,y:0.,w:180.,h:140.,fill:Some(palette::hex(0xFFFFFF)),stroke:None},Item::Picture {bytes:bytes.clone(),x:20.,y:20.,w:120.,h:90.,crop}]}).collect();
        let doc=PdfDoc {w:180.,h:140.,scale:1.,pages};
        for renderer in [render,crate::pdf_portable::render] {
            let pdf=pureoffice_pdf::Pdf::open(renderer(&doc).unwrap()).unwrap();
            for page in 0..2 {let bm=pdf.render(page,1.).unwrap();let pixel=|x:usize,y:usize| {let at=(y*bm.width as usize+x)*4;&bm.rgba[at..at+3]};
                assert_eq!(pixel(138,22),[255,0,0]);assert_eq!(pixel(138,108),[0,255,0]);
                let left=if page==0 {30} else {22};assert_eq!(pixel(left,22),if page==0 {[255,0,0]} else {[0,0,255]});assert_eq!(pixel(left,108),if page==0 {[0,255,0]} else {[0,0,255]});
                for y in [22,108] {assert_ne!(pixel(21,y),[255,255,255]);}
                for (x,y) in [(18,22),(142,22),(22,18),(22,112)] {assert_eq!(pixel(x,y),[255,255,255]);}
            }
        }
    }

    #[test]
    fn cjk_actual_text_search_distinguishes_unified_characters_from_literal_radicals() {
        let source="中文 ⽂ office";
        let run=Span {text:source.into(),font:String::new(),size:16.,bold:false,italic:false,color:palette::hex(0),bg:None,underline:false,strike:false};
        let doc=PdfDoc {w:400.,h:100.,scale:1.,pages:vec![PagePaint {size:None,items:vec![Item::Text {x:10.,y:10.,w:380.,align:PdfAlign::Left,line:20.,spans:vec![run]}]}]};
        for render in [render,crate::pdf_portable::render] {
            let pdf=pureoffice_pdf::Pdf::open(render(&doc).unwrap()).unwrap();
            assert_eq!(pdf.text(0).trim(),source);assert_eq!(pdf.search("中文").len(),1);assert_eq!(pdf.search("⽂").len(),1);
        }
    }

    #[test]
    fn nested_pdf_clips_restore_state_in_both_renderers() {
        let rect=|x,y,w,h,color|Item::Rect { x,y,w,h,fill:Some(palette::hex(color)),stroke:None };
        let doc=PdfDoc { w:100.,h:100.,scale:1.,pages:vec![PagePaint { size:None,items:vec![rect(0.,0.,100.,100.,0xFFFFFF),Item::Clip { x:20.,y:20.,w:20.,h:20.,items:vec![Item::Clip { x:0.,y:0.,w:60.,h:60.,items:vec![rect(0.,0.,80.,80.,0xFF0000)] }] },rect(60.,60.,10.,10.,0x0000FF)] }] };
        for renderer in [render,crate::pdf_portable::render] {
            let pdf=pureoffice_pdf::Pdf::open(renderer(&doc).unwrap()).unwrap(); let bm=pdf.render(0,1.).unwrap();
            let pixel=|x:usize,y:usize| { let at=(y*bm.width as usize+x)*4; &bm.rgba[at..at+3] };
            assert_eq!(pixel(30,30),[255,0,0]); assert_eq!(pixel(10,10),[255,255,255]); assert_eq!(pixel(45,30),[255,255,255]); assert_eq!(pixel(65,65),[0,0,255]);
        }
    }

    #[test]
    fn quantized_alpha_is_consistent_and_zero_alpha_paints_nothing() {
        assert_eq!(quantized_alpha(0.5),128./255.);
        assert_eq!(quantized_alpha(-1.),0.);assert_eq!(quantized_alpha(2.),1.);assert_eq!(quantized_alpha(f32::NAN),0.);
        let transparent=||palette::Rgba {r:240,g:20,b:30,a:0.};
        let mut baseline=PagePaint::default();baseline.items.push(Item::Rect {x:0.,y:0.,w:120.,h:100.,fill:Some(palette::hex(0xFFFFFF)),stroke:None});
        let mut painted=baseline.clone();painted.items.extend([
            Item::Rect {x:5.,y:5.,w:20.,h:20.,fill:Some(transparent()),stroke:Some(transparent())},
            Item::Line {x0:30.,y0:5.,x1:50.,y1:25.,color:transparent(),width:3.},
            Item::Poly {pts:vec![(55.,5.),(75.,5.),(75.,25.)],closed:true,fill:Some(transparent()),stroke:Some(transparent()),width:2.},
            Item::Text {x:5.,y:35.,w:80.,align:PdfAlign::Left,line:0.,spans:vec![Span {text:"Invisible".into(),font:"Arial".into(),size:18.,bold:false,italic:false,color:transparent(),bg:Some(transparent()),underline:true,strike:true}]},
        ]);
        let mut path=tiny_skia::PathBuilder::new();path.move_to(85.,5.);path.line_to(110.,5.);path.line_to(110.,30.);path.close();let path=std::sync::Arc::new(path.finish().unwrap());
        painted.items.push(Item::ArtPath {layer:crate::wordart::ArtLayer {path:path.clone(),transform:[1.,0.,0.,1.,0.,0.],paint:crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {top:5.,bottom:30.,start:transparent(),end:transparent()})}});
        painted.items.push(Item::ArtPath {layer:crate::wordart::ArtLayer {path,transform:[1.,0.,0.,1.,0.,0.],paint:crate::wordart::ArtPaint::Stroke {color:transparent(),width:2.}}});
        painted.items.push(Item::ArtPath {layer:crate::wordart::ArtLayer {path:test_rect_path(85.,5.,25.,25.),transform:[1.,0.,0.,1.,0.,0.],paint:crate::wordart::ArtPaint::Stroke {color:palette::hex(0xFF0000),width:0.}}});
        let base=PdfDoc {w:120.,h:100.,scale:1.,pages:vec![baseline]};let doc=PdfDoc {w:120.,h:100.,scale:1.,pages:vec![painted]};
        for renderer in [render,crate::pdf_portable::render] {let baseline=pureoffice_pdf::Pdf::open(renderer(&base).unwrap()).unwrap();let parsed=pureoffice_pdf::Pdf::open(renderer(&doc).unwrap()).unwrap();assert!(parsed.text(0).contains("Invisible"));assert_eq!(baseline.render(0,1.).unwrap().rgba,parsed.render(0,1.).unwrap().rgba);}
    }

    #[test]
    fn half_alpha_fill_uses_the_same_eight_bit_opacity_in_both_renderers() {
        let doc=PdfDoc {w:80.,h:60.,scale:1.,pages:vec![PagePaint {size:None,items:vec![Item::Rect {x:0.,y:0.,w:80.,h:60.,fill:Some(palette::hex(0xFFFFFF)),stroke:None},Item::Rect {x:10.,y:10.,w:50.,h:40.,fill:Some(palette::Rgba {r:255,g:0,b:0,a:0.5}),stroke:None}]}]};
        for renderer in [render,crate::pdf_portable::render] {let pdf=pureoffice_pdf::Pdf::open(renderer(&doc).unwrap()).unwrap();let bm=pdf.render(0,1.).unwrap();let at=(20*bm.width as usize+20)*4;let pixel=&bm.rgba[at..at+3];assert_eq!(pixel[0],255);assert!((120..=135).contains(&pixel[1]),"{:?}",pixel);assert!((120..=135).contains(&pixel[2]),"{:?}",pixel);}
    }

    #[test]
    fn constant_alpha_gradients_render_consistently_in_both_backends() {
        let mut path=tiny_skia::PathBuilder::new();path.move_to(0.,0.);path.line_to(20.,0.);path.line_to(20.,20.);path.line_to(0.,20.);path.close();let path=std::sync::Arc::new(path.finish().unwrap());
        let mut page=PagePaint::default();page.items.push(Item::Rect {x:0.,y:0.,w:100.,h:40.,fill:Some(palette::hex(0xFFFFFF)),stroke:None});
        for (x,a) in [(5.,0.),(40.,0.5),(75.,1.)] {let c=palette::Rgba {r:255,g:0,b:0,a};page.items.push(Item::ArtPath {layer:crate::wordart::ArtLayer {path:path.clone(),transform:[1.,0.,0.,1.,x,10.],paint:crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {top:0.,bottom:20.,start:c,end:c})}});}
        let doc=PdfDoc {w:100.,h:40.,scale:1.,pages:vec![page]};
        for renderer in [render,crate::pdf_portable::render] {let pdf=pureoffice_pdf::Pdf::open(renderer(&doc).unwrap()).unwrap();let bm=pdf.render(0,1.).unwrap();let pixel=|x:usize| {let i=(20*bm.width as usize+x)*4;&bm.rgba[i..i+3]};assert_eq!(pixel(15),[255,255,255]);assert_eq!(pixel(50)[0],255);assert!((125..=130).contains(&pixel(50)[1]));assert!((125..=130).contains(&pixel(50)[2]));assert_eq!(pixel(85),[255,0,0]);}
    }

    #[cfg(target_os="macos")]
    #[test]
    fn native_pdf_rejects_varying_gradient_endpoint_alpha() {
        let mut path=tiny_skia::PathBuilder::new();path.move_to(0.,0.);path.line_to(20.,0.);path.line_to(20.,20.);path.line_to(0.,20.);path.close();let path=std::sync::Arc::new(path.finish().unwrap());let a=palette::Rgba {r:255,g:0,b:0,a:0.};let b=palette::Rgba {r:0,g:0,b:255,a:1.};
        let doc=PdfDoc {w:40.,h:40.,scale:1.,pages:vec![PagePaint {size:None,items:vec![Item::ArtPath {layer:crate::wordart::ArtLayer {path,transform:[1.,0.,0.,1.,10.,10.],paint:crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {top:0.,bottom:20.,start:a,end:b})}}]}]};
        assert_eq!(render(&doc).unwrap_err().kind(),std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn both_pdf_renderers_validate_nested_art_paths_and_transforms_before_output() {
        let path=test_rect_path(0.,0.,20.,20.);let start=palette::Rgba {r:255,g:0,b:0,a:0.5};let same=palette::Rgba {r:0,g:0,b:255,a:0.5001};
        let doc=PdfDoc {w:40.,h:40.,scale:1.,pages:vec![PagePaint {size:None,items:vec![Item::Transform {matrix:[1.,0.,0.,1.,2.,2.],items:vec![Item::Clip {x:0.,y:0.,w:30.,h:30.,items:vec![test_art(path.clone(),crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {top:0.,bottom:20.,start,end:same}))]}]}]}]};
        let mut mismatch=doc.clone();let Item::Transform {items,..}=&mut mismatch.pages[0].items[0] else {panic!("transform expected")};let Item::Clip {items,..}=&mut items[0] else {panic!("clip expected")};let Item::ArtPath {layer}=&mut items[0] else {panic!("path expected")};if let crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {end,..})=&mut layer.paint {end.a=0.6;}
        let mut invalid_layer=doc.clone();let Item::Transform {items,..}=&mut invalid_layer.pages[0].items[0] else {panic!("transform expected")};let Item::Clip {items,..}=&mut items[0] else {panic!("clip expected")};let Item::ArtPath {layer}=&mut items[0] else {panic!("path expected")};layer.transform[0]=f32::NAN;
        let mut invalid_gradient=doc.clone();let Item::Transform {items,..}=&mut invalid_gradient.pages[0].items[0] else {panic!("transform expected")};let Item::Clip {items,..}=&mut items[0] else {panic!("clip expected")};let Item::ArtPath {layer}=&mut items[0] else {panic!("path expected")};if let crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {bottom,..})=&mut layer.paint {*bottom=0.;}
        let nested_overflow=PdfDoc {w:40.,h:40.,scale:1.,pages:vec![PagePaint {size:None,items:vec![Item::Transform {matrix:[1e30,0.,0.,1.,0.,0.],items:vec![Item::Transform {matrix:[1e30,0.,0.,1.,0.,0.],items:vec![test_art(test_rect_path(1.,1.,20.,20.),crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Solid(palette::hex(0xFF0000))))]}]}]}]};
        let mut invalid_scale=doc.clone();invalid_scale.scale=0.;let mut nonfinite_scale=doc.clone();nonfinite_scale.scale=f32::NAN;
        for renderer in [render,crate::pdf_portable::render] {
            assert!(renderer(&doc).is_ok());
            for invalid in [&mismatch,&invalid_layer,&invalid_gradient,&nested_overflow,&invalid_scale,&nonfinite_scale] {assert_eq!(renderer(invalid).unwrap_err().kind(),std::io::ErrorKind::InvalidInput);}
        }
    }

    #[test]
    fn invalid_pdf_render_does_not_replace_an_existing_target() {
        let path=std::env::temp_dir().join(format!("pureoffice-pdf-preserve-{}.pdf",uuid::Uuid::new_v4()));std::fs::write(&path,b"existing target").unwrap();let start=palette::Rgba {r:255,g:0,b:0,a:0.};let end=palette::Rgba {r:0,g:0,b:255,a:1.};let doc=PdfDoc {w:40.,h:40.,scale:1.,pages:vec![PagePaint {size:None,items:vec![test_art(test_rect_path(0.,0.,20.,20.),crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {top:0.,bottom:20.,start,end}))]}]};
        assert_eq!(write(&doc,&path).unwrap_err().kind(),std::io::ErrorKind::InvalidInput);assert_eq!(std::fs::read(&path).unwrap(),b"existing target");std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn nested_page_transform_clip_scale_and_gradient_direction_are_preserved() {
        let path=test_rect_path(-5.,-5.,30.,30.);let start=palette::Rgba {r:255,g:0,b:0,a:1.};let end=palette::Rgba {r:0,g:0,b:255,a:1.};
        let mut layer=match test_art(path,crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {top:-5.,bottom:25.,start,end})) {Item::ArtPath {layer}=>layer,_=>unreachable!()};layer.transform=[1.,0.,0.,1.,0.,0.];
        let doc=PdfDoc {w:36.,h:30.,scale:72./96.,pages:vec![PagePaint {size:None,items:vec![Item::Rect {x:0.,y:0.,w:48.,h:40.,fill:Some(palette::hex(0xFFFFFF)),stroke:None},Item::Transform {matrix:[1.,0.,0.,1.,8.,6.],items:vec![Item::Clip {x:0.,y:0.,w:20.,h:20.,items:vec![Item::ArtPath {layer}]}]}]}]};
        for (name,renderer) in [("native",render as fn(&PdfDoc)->std::io::Result<Vec<u8>>),("portable",crate::pdf_portable::render)] {let bytes=renderer(&doc).unwrap();assert!(!bytes.windows(b"/Subtype /Image".len()).any(|w|w==b"/Subtype /Image"));let pdf=pureoffice_pdf::Pdf::open(bytes).unwrap();for density in [1u32,4] {let bm=pdf.render(0,density as f32*96./72.).unwrap();assert_eq!((bm.width,bm.height),(48*density,40*density),"{name} {density}x");let pixels=composite_rgba(&bm.rgba);let b=ink_bounds(&pixels,bm.width,bm.height).unwrap();for (got,want) in [(b[0],8*density),(b[1],6*density),(b[2],28*density),(b[3],26*density)] {assert!(got.abs_diff(want)<=1,"{name} {density}x clipped bounds {b:?}");}let pixel=|x:u32,y:u32|pixels[(y*bm.width+x) as usize];let top=pixel(18*density,7*density);let bottom=pixel(18*density,25*density);assert!(top[0]>top[2],"{name} {density}x top gradient {top:?}");assert!(bottom[2]>bottom[0],"{name} {density}x bottom gradient {bottom:?}");}}
    }

    #[test]
    fn artpath_pdfs_contain_curve_and_shading_paints_without_image_xobjects() {
        let mut path=tiny_skia::PathBuilder::new();path.move_to(3.,20.);path.cubic_to(3.,2.,30.,2.,30.,20.);path.line_to(30.,30.);path.line_to(3.,30.);path.close();let path=std::sync::Arc::new(path.finish().unwrap());let start=palette::Rgba {r:255,g:0,b:0,a:1.};let end=palette::Rgba {r:0,g:0,b:255,a:1.};
        let doc=PdfDoc {w:36.,h:30.,scale:0.75,pages:vec![PagePaint {size:None,items:vec![test_art(path,crate::wordart::ArtPaint::Fill(crate::wordart::ArtFill::Vertical {top:0.,bottom:30.,start,end}))]}]};
        #[cfg(target_os="macos")]
        let renderers=[("native",render as fn(&PdfDoc)->std::io::Result<Vec<u8>>,false),("portable",crate::pdf_portable::render,true)];
        #[cfg(not(target_os="macos"))]
        let renderers=[("portable-dispatch",render as fn(&PdfDoc)->std::io::Result<Vec<u8>>,true),("portable-direct",crate::pdf_portable::render,true)];
        for (name,renderer,pattern) in renderers {let bytes=renderer(&doc).unwrap();assert!(!bytes.windows(b"/Subtype /Image".len()).any(|w|w==b"/Subtype /Image"),"{name}");assert!(bytes.windows(b"/ShadingType 2".len()).any(|w|w==b"/ShadingType 2"),"{name} has no axial shading object");let streams=decoded_pdf_streams(&bytes);assert!(has_pdf_operator(&streams,b"c"),"{name} has no PDF cubic curve operator");let applied=if pattern {bytes.windows(b"/PatternType 2".len()).any(|w|w==b"/PatternType 2")&&has_pdf_operator(&streams,b"scn")} else {has_pdf_operator(&streams,b"sh")};assert!(applied,"{name} has no applied PDF shading paint: {:?}",streams.iter().map(|s|String::from_utf8_lossy(s)).collect::<Vec<_>>());println!("PDF_VECTOR_EVIDENCE {name}: cubic=c shading={} image_xobjects=0",if pattern {"PatternType2/ShadingType2+scn"} else {"ShadingType2+sh"});}
    }

    #[test]
    fn vector_wordart_matches_shared_raster_for_warps_and_effects() {
        use crate::model::{WordArt,WordArtWarp};
        let colors=crate::wordart::Colors {fill:palette::Rgba {r:25,g:80,b:170,a:0.85},gradient:Some(palette::Rgba {r:220,g:55,b:40,a:0.85}),outline:Some(palette::Rgba {r:25,g:25,b:35,a:0.9}),glow:Some(palette::Rgba {r:40,g:120,b:235,a:0.75}),shadow:palette::Rgba {r:0,g:0,b:0,a:0.4}};
        let base=WordArt {font_size:32.,outline_width:2.,shadow:true,glow:Some(crate::model::ColorName("blue".into())),..Default::default()};let mut cases=Vec::new();
        for warp in [WordArtWarp::CurveUp,WordArtWarp::CurveDown,WordArtWarp::Wave,WordArtWarp::Inflate,WordArtWarp::Deflate] {let(_,max)=warp.adjustment();cases.push((format!("{warp:?}-default"),WordArt {warp,..base.clone()},colors.clone()));cases.push((format!("{warp:?}-min"),WordArt {warp,warp_amount:Some(0.),..base.clone()},colors.clone()));cases.push((format!("{warp:?}-max"),WordArt {warp,warp_amount:Some(max),..base.clone()},colors.clone()));}
        for shift in [-0.1,0.1] {cases.push((format!("Wave-shift-{shift}"),WordArt {warp:WordArtWarp::Wave,warp_shift:shift,..base.clone()},colors.clone()));}
        let plain=WordArt {warp:WordArtWarp::None,shadow:false,outline:None,glow:None,..base.clone()};let plain_colors=crate::wordart::Colors {gradient:None,outline:None,glow:None,..colors.clone()};cases.push(("None-solid".into(),plain,plain_colors));
        let none_effects=WordArt {warp:WordArtWarp::None,gradient:Some(crate::model::ColorName("red".into())),outline:Some(crate::model::ColorName("black".into())),glow:Some(crate::model::ColorName("blue".into())),shadow:true,..base.clone()};cases.push(("None-gradient-glow-outline-shadow".into(),none_effects,colors.clone()));
        cases.push(("Simple-outline-shadow".into(),WordArt {outline:Some(crate::model::ColorName("black".into())),outline_width:2.,shadow:true,..Default::default()},colors.clone()));
        cases.push(("Wave-reflection".into(),WordArt {warp:WordArtWarp::Wave,reflection:true,..base.clone()},colors.clone()));
        let mut worst=[(0f64,0f64,1f64,0u32);4];
        for (label,art,colors) in cases {let(png,doc)=wordart_scene(&art,"Vector Office\n中文 42",&colors);let source=image::load_from_memory(&png).unwrap().into_rgba8();for (name,renderer) in [("native",render as fn(&PdfDoc)->std::io::Result<Vec<u8>>),("portable",crate::pdf_portable::render)] {let bytes=renderer(&doc).unwrap();assert!(!bytes.windows(b"/Subtype /Image".len()).any(|w|w==b"/Subtype /Image"),"{name} {label}");let pdf=pureoffice_pdf::Pdf::open(bytes).unwrap();assert_eq!(pdf.text(0).matches("Vector").count(),1,"{name} {label} semantic text");for density in [1u32,4] {let w=160*density;let h=80*density;let expected=image::imageops::resize(&source,w,h,image::imageops::FilterType::Lanczos3);let expected=composite_rgba(expected.as_raw());let bm=pdf.render(0,density as f32*96./72.).unwrap();assert_eq!((bm.width,bm.height),(w,h),"{name} {label} {density}x");let actual=composite_rgba(&bm.rgba);let(mean,ink_mean,iou,bbox)=raster_error(&expected,&actual,w,h);let slot=if density==1 {0}else {1};worst[slot].0=worst[slot].0.max(mean);worst[slot].1=worst[slot].1.max(ink_mean);worst[slot].2=worst[slot].2.min(iou);worst[slot].3=worst[slot].3.max(bbox);assert!(mean<12.,"{name} {label} {density}x mean RGB error {mean:.3}");assert!(ink_mean<20.,"{name} {label} {density}x ink RGB error {ink_mean:.3}");assert!(iou>0.78,"{name} {label} {density}x ink IoU {iou:.4}");assert!(bbox<=density+1,"{name} {label} {density}x bbox delta {bbox}");}}}
        println!("VECTOR_RASTER 1x max_mean={:.3} max_ink_mean={:.3} min_iou={:.4} max_bbox_delta={}; 4x max_mean={:.3} max_ink_mean={:.3} min_iou={:.4} max_bbox_delta={}",worst[0].0,worst[0].1,worst[0].2,worst[0].3,worst[1].0,worst[1].1,worst[1].2,worst[1].3);
    }

    #[test]
    fn portable_pdf_wordart_vectors_match_raster_and_search_once() {
        use crate::model::{WordArt,WordArtWarp};
        let simple_colors=crate::wordart::Colors {fill:palette::Rgba {r:25,g:80,b:170,a:1.},gradient:None,outline:Some(palette::Rgba {r:25,g:25,b:35,a:1.}),glow:None,shadow:palette::Rgba {r:0,g:0,b:0,a:0.4}};
        let reflection_colors=crate::wordart::Colors {fill:palette::Rgba {r:25,g:80,b:170,a:0.85},gradient:Some(palette::Rgba {r:220,g:55,b:40,a:0.85}),outline:Some(palette::Rgba {r:25,g:25,b:35,a:0.9}),glow:Some(palette::Rgba {r:40,g:120,b:235,a:0.75}),shadow:palette::Rgba {r:0,g:0,b:0,a:0.4}};
        let cases=[
            ("outline-shadow",WordArt {outline:Some(crate::model::ColorName("black".into())),outline_width:2.,shadow:true,..Default::default()},simple_colors),
            ("reflection",WordArt {warp:WordArtWarp::Wave,reflection:true,outline:Some(crate::model::ColorName("black".into())),outline_width:2.,shadow:true,gradient:Some(crate::model::ColorName("red".into())),glow:Some(crate::model::ColorName("blue".into())),..Default::default()},reflection_colors),
        ];
        for (label,art,colors) in cases {
            let text="Vector Office\n42";let (png,doc)=wordart_scene(&art,text,&colors);let source=image::load_from_memory(&png).unwrap().into_rgba8();
            let bytes=crate::pdf_portable::render(&doc).unwrap();assert!(!bytes.windows(b"/Subtype /Image".len()).any(|w|w==b"/Subtype /Image"),"{label} image XObject");
            let pdf=pureoffice_pdf::Pdf::open(bytes).unwrap();let extracted=pdf.text(0);assert_eq!(extracted.matches("Vector").count(),1,"{label}: {extracted}");assert_eq!(extracted.matches("42").count(),1,"{label}: {extracted}");
            for density in [1u32,4] {
                let w=160*density;let h=80*density;let expected=image::imageops::resize(&source,w,h,image::imageops::FilterType::Lanczos3);let expected=composite_rgba(expected.as_raw());
                let bm=pdf.render(0,density as f32*96./72.).unwrap();let actual=composite_rgba(&bm.rgba);let(mean,ink_mean,iou,bbox)=raster_error(&expected,&actual,w,h);
                assert!(mean<12.,"{label} {density}x mean RGB error {mean:.3}");assert!(ink_mean<20.,"{label} {density}x ink RGB error {ink_mean:.3}");assert!(iou>0.78,"{label} {density}x ink IoU {iou:.4}");assert!(bbox<=density+1,"{label} {density}x bbox delta {bbox}");
            }
        }
    }

    fn fixture() -> PdfDoc {
        let ink = palette::hex(0x1f2329);
        let mut page = PagePaint::default();
        page.items.push(Item::Text {
            x: 10., y: 10., w: 500., align: PdfAlign::Left, line: 28.,
            spans: vec![
                Span { text: "标题 Hello".into(), font: "PingFang SC".into(), size: 22., bold: true, italic: false, color: ink, bg: None, underline: false, strike: false },
                Span { text: " 普通".into(), font: "PingFang SC".into(), size: 14., bold: false, italic: false, color: ink, bg: None, underline: true, strike: true },
            ],
        });
        page.items.push(Item::Rect { x: 10., y: 60., w: 100., h: 40., fill: Some(palette::hex(0xeef2fa)), stroke: Some(ink) });
        page.items.push(Item::Line { x0: 10., y0: 120., x1: 500., y1: 120., color: palette::rgba(0, 0, 0, 0.15), width: 1. });
        // 8×8 PNG (blue, Pillow-generated).
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x08\x00\x00\x00\x08\x08\x02\x00\x00\x00Km)\xdc\x00\x00\x00\x14IDATx\x9ccT\x89\xbe\xcd\x80\r0a\x15\x1d\xb4\x12\x00\x11\xfc\x01jdMW\xb5\x00\x00\x00\x00IEND\xaeB`\x82";
        page.items.push(Item::Image { bytes: PNG.to_vec(), x: 10., y: 140., w: 64., h: 64., crop: None });
        PdfDoc { w: 595.28, h: 841.89, scale: 0.75, pages: vec![page] }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn writes_real_pdf() {
        let bytes = render(&fixture()).unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "header");
        assert!(bytes.windows(17).any(|w| w == b"Quartz PDFContext"), "producer");
        let path = std::env::temp_dir().join("pureoffice-pdf-test.pdf");
        std::fs::write(&path, &bytes).unwrap();
    }

    #[test]
    fn multi_page() {
        let mut doc = fixture();
        doc.pages.push(doc.pages[0].clone());
        if !SUPPORTED {
            assert!(render(&doc).is_err());
            #[cfg(target_os = "macos")]
            return;
        }
        #[cfg(target_os = "macos")]
        {
            let bytes = render(&doc).unwrap();
            assert!(bytes.windows(7).any(|w| w == b"Count 2"), "two pages");
        }
    }
}
