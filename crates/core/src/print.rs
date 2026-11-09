//! Print via `NSPrintOperation` (macOS): the writer's `PdfDoc` paint ops are
//! drawn straight into the print context — the same page-direct path the
//! reference implementation takes for both export and print, no PDF
//! intermediate. `to_data` exercises the identical pipeline headlessly
//! (`NSPrintOperation PDFOperationWithView:…toData:`) and doubles as a
//! PDF-export fallback.
//!
//! A tiny dynamic NSView subclass owns the drawing: `drawRect:` translates
//! the y-up print context to each page's origin and calls `pdf::paint_items`.

use crate::pdf::PdfDoc;

pub use crate::pdf::SUPPORTED;

/// Open the print panel for `doc`; `title` labels the job. Fails when the
/// user cancels or the printer errors.
#[cfg(target_os = "macos")]
pub fn print(doc: &PdfDoc, title: &str) -> std::io::Result<()> {
    macos::run(doc, title)
}

/// The document as PDF bytes produced *through the print pipeline*.
///
/// `PDFOperationWithView:` doesn't paginate: the whole view paints onto one
/// tall page. Single-page documents round-trip exactly; this is the
/// headless `drawRect:` test and a PDF-export fallback — multi-page printing
/// goes through `print` (NSPrintOperation paginates via knowsPageRange:).
#[cfg(target_os = "macos")]
pub fn to_data(doc: &PdfDoc) -> std::io::Result<Vec<u8>> {
    macos::to_data(doc)
}

/// Non-macOS stubs.
#[cfg(not(target_os = "macos"))]
pub fn print(_doc: &PdfDoc, _title: &str) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "NSPrintOperation is macOS only"))
}
#[cfg(not(target_os = "macos"))]
pub fn to_data(_doc: &PdfDoc) -> std::io::Result<Vec<u8>> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "NSPrintOperation is macOS only"))
}

#[cfg(target_os = "macos")]
mod macos {
    use crate::pdf::{PdfDoc, macos as pdf};
    use core_graphics::context::CGContext;
    use core_graphics::geometry::{CGPoint, CGSize};
    use objc::declare::ClassDecl;
    use objc::runtime::{Class, Object, Sel};
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::c_void;
    use std::io::Error;

    /// NSRect for `drawRect:`/`insideRect:` — layout-identical to CGRect but
    /// implement `objc::Encode` locally (the objc crate's core_graphics
    /// encode feature isn't enabled).
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSRect {
        origin: CGPoint,
        size: CGSize,
    }
    unsafe impl objc::Encode for NSRect {
        fn encode() -> objc::Encoding {
            unsafe { objc::Encoding::from_str("{NSRect={NSPoint=dd}{NSSize=dd}}") }
        }
    }
    impl NSRect {
        fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
            NSRect { origin: CGPoint::new(x, y), size: CGSize::new(w, h) }
        }
    }

    /// NSRange for knowsPageRange: — {NSUInteger, NSUInteger}.
    #[repr(C)]
    struct NSRange {
        location: usize,
        length: usize,
    }
    unsafe impl objc::Encode for NSRange {
        fn encode() -> objc::Encoding {
            unsafe { objc::Encoding::from_str("{NSRange=QQ}") }
        }
    }
    /// `NSRange *` — pointer Encode can't be added on raw ptrs (orphan rule),
    /// a named struct wraps it.
    #[repr(transparent)]
    struct NSRangeRef(*mut NSRange);
    unsafe impl objc::Encode for NSRangeRef {
        fn encode() -> objc::Encoding {
            unsafe { objc::Encoding::from_str("^{NSRange=QQ}") }
        }
    }

    /// "pureoffice_print_view": `doc` (Box<PdfDoc>) + `pages` (page count).
    fn view_class() -> &'static Class {
        unsafe {
            if let Some(c) = Class::get("pureoffice_print_view") {
                return c;
            }
            let mut decl = ClassDecl::new("pureoffice_print_view", class!(NSView)).expect("register class");
            decl.add_ivar::<*mut c_void>("doc");
            decl.add_ivar::<usize>("pages");
            // NSPrintOperation asks knowsPageRange:/rectForPage:, then calls
            // drawRect: once per page; currentPage tells which page to paint.
            // Context is y-up (isFlipped default NO), the same convention
            // paint_items assumes; translate so the page's origin lands at 0.
            extern "C" fn draw_rect(this: &Object, _cmd: Sel, rect: NSRect) {
                unsafe {
                    let gctx: *mut Object = msg_send![class!(NSGraphicsContext), currentContext];
                    if gctx.is_null() {
                        return;
                    }
                    let raw: core_graphics::sys::CGContextRef = msg_send![gctx, CGContext];
                    if raw.is_null() {
                        return;
                    }
                    let doc: *mut c_void = *this.get_ivar("doc");
                    if doc.is_null() {
                        return;
                    }
                    let doc: &PdfDoc = &*(doc.cast());
                    let cur: *mut Object = msg_send![class!(NSPrintOperation), currentOperation];
                    // NSPrintOperation tells the page via currentPage;
                    // PDFOperationWithView sends the whole rect once
                    // (currentPage 0) — the rect's origin selects the page.
                    let page_idx: usize = if cur.is_null() {
                        (rect.origin.y / doc.h as f64) as usize + 1
                    } else {
                        let p: usize = msg_send![cur, currentPage];
                        if p == 0 { (rect.origin.y / doc.h as f64) as usize + 1 } else { p }
                    };
                    let i = page_idx.saturating_sub(1).min(doc.pages.len().saturating_sub(1));
                    let cx = CGContext::from_existing_context_ptr(raw);
                    cx.save();
                    cx.translate(0., i as f64 * doc.h as f64);
                    pdf::paint_items(&cx, doc, &doc.pages[i].items);
                    cx.restore();
                }
            }
            // Pagination: one view rect per page, 1-based.
            extern "C" fn knows_page_range(this: &Object, _cmd: Sel, range: NSRangeRef) -> bool {
                unsafe {
                    let pages: usize = *this.get_ivar("pages");
                    let range = range.0;
                    if range.is_null() || pages == 0 {
                        return false;
                    }
                    *range = NSRange { location: 1, length: pages };
                    true
                }
            }
            extern "C" fn rect_for_page(this: &Object, _cmd: Sel, page: usize) -> NSRect {
                unsafe {
                    let doc: *mut c_void = *this.get_ivar("doc");
                    if doc.is_null() {
                        return NSRect::new(0., 0., 0., 0.);
                    }
                    let doc: &PdfDoc = &*(doc.cast());
                    let i = page.saturating_sub(1);
                    NSRect::new(0., i as f64 * doc.h as f64, doc.w as f64, doc.h as f64)
                }
            }
            extern "C" fn dealloc(this: &Object, _cmd: Sel) {
                unsafe {
                    let doc: *mut c_void = *this.get_ivar("doc");
                    if !doc.is_null() {
                        drop(Box::from_raw(doc.cast::<PdfDoc>()));
                    }
                    #[repr(C)]
                    struct ObjcSuper {
                        receiver: *mut Object,
                        super_class: *const Class,
                    }
                    unsafe extern "C" {
                        fn objc_msgSendSuper(sup: *const ObjcSuper, sel: Sel);
                    }
                    let sup = ObjcSuper { receiver: this as *const Object as *mut Object, super_class: class!(NSView) };
                    objc_msgSendSuper(&sup, sel!(dealloc));
                }
            }
            decl.add_method(sel!(drawRect:), draw_rect as extern "C" fn(&Object, Sel, NSRect));
            decl.add_method(sel!(knowsPageRange:), knows_page_range as extern "C" fn(&Object, Sel, NSRangeRef) -> bool);
            decl.add_method(sel!(rectForPage:), rect_for_page as extern "C" fn(&Object, Sel, usize) -> NSRect);
            decl.add_method(sel!(dealloc), dealloc as extern "C" fn(&Object, Sel));
            decl.register()
        }
    }

    /// NSPrintInfo matching the document's own page size, zero margins (the
    /// layout already carries them) and no centering.
    fn print_info(doc: &PdfDoc) -> *mut Object {
        unsafe {
            let info: *mut Object = msg_send![class!(NSPrintInfo), sharedPrintInfo];
            let info: *mut Object = msg_send![info, copy];
            let _: () = msg_send![info, setPaperSize: CGSize::new(doc.w as f64, doc.h as f64)];
            let _: () = msg_send![info, setTopMargin: 0.0f64];
            let _: () = msg_send![info, setBottomMargin: 0.0f64];
            let _: () = msg_send![info, setLeftMargin: 0.0f64];
            let _: () = msg_send![info, setRightMargin: 0.0f64];
            let _: () = msg_send![info, setHorizontallyCentered: false];
            let _: () = msg_send![info, setVerticallyCentered: false];
            info
        }
    }

    /// A view owning a retained clone of `doc` (released in dealloc).
    fn make_view(doc: &PdfDoc) -> *mut Object {
        unsafe {
            let n = doc.pages.len();
            let frame = NSRect::new(0., 0., doc.w as f64, n as f64 * doc.h as f64);
            let view: *mut Object = msg_send![view_class(), alloc];
            let view: *mut Object = msg_send![view, initWithFrame: frame];
            if !view.is_null() {
                (*view).set_ivar("doc", Box::into_raw(Box::new(doc.clone())) as *mut c_void);
                (*view).set_ivar("pages", n);
            }
            view
        }
    }

    pub(super) fn run(doc: &PdfDoc, title: &str) -> std::io::Result<()> {
        let pool = pdf::autorelease_pool_push();
        let out = (|| unsafe {
            let view = make_view(doc);
            if view.is_null() {
                return Err(Error::other("NSView alloc failed"));
            }
            let info = print_info(doc);
            let op: *mut Object = msg_send![class!(NSPrintOperation), printOperationWithView: view printInfo: info];
            if op.is_null() {
                let _: () = msg_send![view, release];
                return Err(Error::other("NSPrintOperation failed"));
            }
            if !title.is_empty() {
                let _: () = msg_send![op, setJobTitle: pdf::ns_str(title)];
            }
            let _: () = msg_send![op, runOperation];
            let ok: bool = msg_send![op, printOperationDidRunSuccessfully];
            let _: () = msg_send![view, release];
            if !ok {
                return Err(Error::other("print operation did not complete"));
            }
            Ok(())
        })();
        pdf::autorelease_pool_pop(pool);
        out
    }

    /// The same view through `PDFOperationWithView:insideRect:toData:` —
    /// returns the produced PDF bytes.
    pub(super) fn to_data(doc: &PdfDoc) -> std::io::Result<Vec<u8>> {
        let pool = pdf::autorelease_pool_push();
        let out = (|| unsafe {
            let view = make_view(doc);
            if view.is_null() {
                return Err(Error::other("NSView alloc failed"));
            }
            let n = doc.pages.len();
            let rect = NSRect::new(0., 0., doc.w as f64, n as f64 * doc.h as f64);
            let data: *mut Object = msg_send![class!(NSMutableData), data];
            let info = print_info(doc);
            let op: *mut Object = msg_send![class!(NSPrintOperation), PDFOperationWithView: view insideRect: rect toData: data printInfo: info];
            if op.is_null() {
                let _: () = msg_send![view, release];
                return Err(Error::other("PDFOperationWithView failed"));
            }
            let _: () = msg_send![op, runOperation];
            let len: usize = msg_send![data, length];
            let ptr: *const u8 = msg_send![data, bytes];
            let _: () = msg_send![view, release];
            if len == 0 || ptr.is_null() {
                return Err(Error::other("empty print output"));
            }
            Ok(std::slice::from_raw_parts(ptr, len).to_vec())
        })();
        pdf::autorelease_pool_pop(pool);
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(target_os = "macos")]
    fn print_pipeline_writes_pdf() {
        // The print path must produce a real PDF with all items drawn.
        use crate::palette;
        use crate::pdf::{Item, PagePaint, PdfAlign, PdfDoc, Span};
        let ink = palette::hex(0x1f2329);
        let mut page = PagePaint::default();
        page.items.push(Item::Text {
            x: 10., y: 10., w: 500., align: PdfAlign::Left, line: 28.,
            spans: vec![Span { text: "打印 Print".into(), font: "PingFang SC".into(), size: 18., bold: true, italic: false, color: ink, bg: None, underline: false, strike: false }],
        });
        page.items.push(Item::Rect { x: 10., y: 60., w: 100., h: 40., fill: None, stroke: Some(ink) });
        let doc = PdfDoc { w: 595.28, h: 841.89, scale: 0.75, pages: vec![page] };
        let bytes = super::to_data(&doc).unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "header");
        let path = std::env::temp_dir().join("pureoffice-print-test.pdf");
        std::fs::write(&path, &bytes).unwrap();
        let s = String::from_utf8_lossy(&bytes);
        // One page at paper size, Quartz producer — the print pipeline drew it.
        assert!(s.contains("/Count 1"), "one page");
        assert!(s.contains("Quartz PDFContext"), "producer: {s}");
    }
}
