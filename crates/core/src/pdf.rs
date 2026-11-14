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

/// The bytes of `doc` as a PDF file.
#[cfg(target_os = "macos")]
pub fn render(doc: &PdfDoc) -> std::io::Result<Vec<u8>> {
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
    use core_graphics::context::CGContext;
    use core_graphics::geometry::{CGAffineTransform, CGPoint, CGRect, CGSize};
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
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGDataConsumerCreateWithCFData(data: CFMutableDataRef) -> CGDataConsumerRef;
        fn CGPDFContextCreate(consumer: CGDataConsumerRef, media_box: *const CGRect, aux: *const c_void) -> core_graphics::sys::CGContextRef;
        fn CGContextBeginPage(ctx: core_graphics::sys::CGContextRef, page_info: *const c_void);
        fn CGContextEndPage(ctx: core_graphics::sys::CGContextRef);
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
            msg_send![class!(NSColor), colorWithSRGBRed: (c.r as f64) / 255.0 green: (c.g as f64) / 255.0 blue: (c.b as f64) / 255.0 alpha: c.a as f64]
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
            let text = s.text.replace('\u{fffc}', "–");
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
            let piece: *mut Object = msg_send![class!(NSAttributedString), alloc];
            let str = ns_str(&text);
            let piece: *mut Object = msg_send![piece, initWithString: str attributes: attrs];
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
        (c.r as f64 / 255., c.g as f64 / 255., c.b as f64 / 255., c.a as f64)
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
            Item::Text { x, y, w, align, line, spans } => draw_text(cx, doc, *x, *y, *w, *align, *line, spans),
            Item::TextRow {..} => for item in super::text_row_items(item,text_width) {draw_item(cx,doc,&item);},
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
