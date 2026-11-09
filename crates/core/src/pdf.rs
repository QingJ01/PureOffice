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
    /// Text at (x, y); `w` is the column width Center/Right align against,
    /// `line` the line's px height to vertically centre in (0: draw at top).
    Text { x: f32, y: f32, w: f32, align: PdfAlign, line: f32, spans: Vec<Span> },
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
}

/// One rendered page.
#[derive(Clone, Debug, Default)]
pub struct PagePaint {
    pub items: Vec<Item>,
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

#[cfg(target_os = "macos")]
pub(crate) mod macos {
    use super::{Item, PdfAlign, PdfDoc, Span};
    use core_foundation::base::TCFType;
    use core_foundation::data::CFData;
    use core_graphics::context::CGContext;
    use core_graphics::geometry::{CGPoint, CGRect, CGSize};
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

    // NSString attribute keys live in AppKit.
    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSFontAttributeName: *const Object;
        static NSForegroundColorAttributeName: *const Object;
        static NSBackgroundColorAttributeName: *const Object;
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
            msg_send![class!(NSColor), colorWithCalibratedRed: (c.r as f64) / 255.0 green: (c.g as f64) / 255.0 blue: (c.b as f64) / 255.0 alpha: c.a as f64]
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
            if let Some(bg) = &s.bg {
                let c = ns_color(bg);
                let _: () = msg_send![attrs, setObject: c forKey: NSBackgroundColorAttributeName];
            }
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
            let mut x = pt(x, doc);
            let mut y = pt(y, doc);
            let size: CGSize = msg_send![s, size];
            if line > 0. {
                y += (pt(line, doc) - size.height).max(0.) / 2.;
            }
            match align {
                PdfAlign::Center => x += (pt(w, doc) - size.width).max(0.) / 2.,
                PdfAlign::Right => x += (pt(w, doc) - size.width).max(0.),
                _ => {}
            }
            // NSStringDrawing needs a flipped (y-down) CTM to draw upright:
            // flip locally so (x, y) is the text's top-left in page px.
            cx.save();
            cx.translate(0., doc.h as f64);
            cx.scale(1., -1.);
            let _: () = msg_send![s, drawAtPoint: CGPoint::new(x, y)];
            cx.restore();
        }
    }

    fn rgba(c: &super::Rgba) -> (f64, f64, f64, f64) {
        (c.r as f64 / 255., c.g as f64 / 255., c.b as f64 / 255., c.a as f64)
    }

    fn draw_item(cx: &CGContext, doc: &PdfDoc, item: &Item) {
        match item {
            Item::Text { x, y, w, align, line, spans } => draw_text(cx, doc, *x, *y, *w, *align, *line, spans),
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
                CGContextBeginPage(raw, std::ptr::null());
                for item in &page.items {
                    draw_item(&cx, doc, item);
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
            return;
        }
        #[cfg(target_os = "macos")]
        {
            let bytes = render(&doc).unwrap();
            assert!(bytes.windows(7).any(|w| w == b"Count 2"), "two pages");
        }
    }
}
