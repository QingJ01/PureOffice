//! The clipboard: text, and what GPUI leaves out — our own documents, HTML,
//! RTF, and a picture next to text.

use crate::model::{Block, BlockKind, Document};
use gpui::{App, ClipboardEntry, ClipboardItem, Image, ImageFormat};

/// What is on the clipboard, or goes there.
#[derive(Clone, Default)]
pub struct Clip {
    pub text: Option<String>,
    /// DocxXML: a copy made in this app.
    pub doc: Option<String>,
    pub html: Option<String>,
    pub rtf: Option<Vec<u8>>,
    pub images: Vec<Image>,
}

/// Scripted runs (`FDL_SCRIPT`) must not touch the shared system clipboard: this stands in for it.
/// Tests have GPUI's own, which holds only text; the rest is here.
#[derive(Clone, Default)]
struct Stand(Clip);
impl gpui::Global for Stand {}

fn scripted() -> bool {
    std::env::var_os("FDL_SCRIPT").is_some()
}

pub fn write(clip: Clip, cx: &mut App) {
    if scripted() { return cx.set_global(Stand(clip)) }
    // (Elsewhere nothing would hold our document beside a picture.)
    let image = clip.images.first().filter(|_| cfg!(target_os = "macos"));
    let item = match (&clip.text, image) {
        (Some(t), _) if !t.is_empty() || image.is_none() => Some(match &clip.doc {
            Some(d) => ClipboardItem::new_string_with_json_metadata(t.clone(), d.clone()),
            None => ClipboardItem::new_string(t.clone()),
        }),
        (_, Some(i)) => Some(ClipboardItem::new_image(i)),
        _ => None,
    };
    // (In tests what was there before is gone too where this has no place for a picture.)
    #[cfg(test)]
    let item = item.or_else(|| Some(ClipboardItem::new_string(String::new())));
    if let Some(item) = item { cx.write_to_clipboard(item); }
    #[cfg(all(target_os = "macos", not(test)))]
    mac::add(mac::general(), &clip);
    #[cfg(test)]
    cx.set_global(Stand(clip));
}

pub fn read(cx: &mut App) -> Clip {
    if scripted() { return cx.try_global::<Stand>().cloned().unwrap_or_default().0 }
    let mut clip = Clip::default();
    for e in cx.read_from_clipboard().iter().flat_map(|i| i.entries()) {
        match e {
            ClipboardEntry::String(s) => {
                clip.doc = s.metadata_json::<String>();
                clip.text = Some(s.text().clone());
            }
            ClipboardEntry::Image(i) => clip.images.push(i.clone()),
        }
    }
    #[cfg(all(target_os = "macos", not(test)))]
    mac::rest(mac::general(), &mut clip);
    #[cfg(test)]
    if let Some(Stand(own)) = cx.try_global::<Stand>().cloned() && own.text.clone().unwrap_or_default() == clip.text.clone().unwrap_or_default() { clip = own; }
    clip
}

/// Put plain text on the clipboard.
pub fn write_text(text: String, cx: &mut App) { write(Clip { text: Some(text), ..Clip::default() }, cx); }

/// The clipboard's plain text.
pub fn read_text(cx: &mut App) -> Option<String> {
    if scripted() { return read(cx).text }
    cx.read_from_clipboard().and_then(|i| i.text())
}

/// Devtools `clip`: what the next paste finds.
#[cfg(feature = "devtools")]
pub fn stand_in(set: impl FnOnce(&mut Clip), cx: &mut App) {
    let mut clip = cx.try_global::<Stand>().cloned().unwrap_or_default().0;
    // Not what was copied here before.
    if clip.doc.is_some() { clip = Clip::default(); }
    set(&mut clip);
    cx.set_global(Stand(clip));
}

/// A copied document: for this app, and as text, HTML and (one picture alone) an image for others.
pub fn of(d: &Document) -> Clip {
    // What a program reading the HTML gets in one go.
    let mut room = 16 * 1024 * 1024;
    let mut images = vec![];
    let alone = matches!(&d.blocks[..], [b] if matches!(b.kind, BlockKind::Image { .. }));
    let html = pureoffice_core::clip::html(&d.blocks, &mut |b| {
        let Some((bytes, format)) = picture(b) else {
            return match &b.kind { BlockKind::Image { src, .. } if src.starts_with("http") => Some(src.clone()), _ => None };
        };
        if bytes.len() > room { return None }
        room -= bytes.len();
        use base64::Engine;
        let src = format!("data:{};base64,{}", format.mime_type(), base64::engine::general_purpose::STANDARD.encode(&bytes));
        if alone { images.push(Image::from_bytes(format, bytes)); }
        Some(src)
    });
    Clip { text: Some(pureoffice_core::clip::text(&d.blocks)), doc: Some(crate::docxml::serialize(d)), html: Some(html), rtf: None, images }
}

/// The bytes of an image block, as much of it as shows.
fn picture(b: &Block) -> Option<(Vec<u8>, ImageFormat)> {
    use base64::Engine;
    let BlockKind::Image { src, crop, .. } = &b.kind else { return None };
    let bytes = match src.strip_prefix("data:") {
        Some(data) => base64::engine::general_purpose::STANDARD.decode(data.split_once(',')?.1).ok()?,
        None => {
            let path = if src.starts_with("http") { crate::editor::image::cached_remote(src) } else { crate::store::own_file(&crate::office::app_dir(), src) };
            crate::store::read_bounded(&path?, 20 * 1024 * 1024).ok()?
        }
    };
    let format = match image::guess_format(&bytes) {
        Ok(image::ImageFormat::Png) => ImageFormat::Png,
        Ok(image::ImageFormat::Jpeg) => ImageFormat::Jpeg,
        Ok(image::ImageFormat::Gif) => ImageFormat::Gif,
        Ok(image::ImageFormat::WebP) => ImageFormat::Webp,
        Ok(image::ImageFormat::Bmp) => ImageFormat::Bmp,
        _ => return None,
    };
    let Some([l, t, r, z]) = crop.filter(|c| c[0] < c[2] && c[1] < c[3] && *c != [0., 0., 1., 1.]) else { return Some((bytes, format)) };
    let im = image::load_from_memory(&bytes).ok()?;
    let px = |v: f32, n: u32| (v.clamp(0., 1.) * n as f32).round() as u32;
    let (x, y) = (px(l, im.width()), px(t, im.height()));
    let im = im.crop_imm(x, y, px(r, im.width()).saturating_sub(x).max(1), px(z, im.height()).saturating_sub(y).max(1));
    Some((png(&im)?, ImageFormat::Png))
}

fn png(im: &image::DynamicImage) -> Option<Vec<u8>> {
    let mut out = std::io::Cursor::new(vec![]);
    im.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// A copied picture as a file of it: its bytes and extension (a TIFF as PNG, which documents hold).
pub fn image_file(i: &Image) -> (Vec<u8>, &'static str) {
    let ext = match i.format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Webp => "webp",
        ImageFormat::Svg => "svg",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
        _ => "png",
    };
    if ext == "tiff" && let Some(png) = image::load_from_memory(&i.bytes).ok().and_then(|im| png(&im)) { return (png, "png") }
    (i.bytes.clone(), ext)
}

/// The pasteboard itself.
#[cfg(target_os = "macos")]
mod mac {
    use super::Clip;
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};

    const HTML: &str = "public.html";
    const RTF: &str = "public.rtf";
    /// Beside a picture there is no text for GPUI to keep our document with.
    const DOC: &str = "com.pureoffice.docxml";

    fn string(s: &str) -> *mut Object {
        unsafe {
            let o: *mut Object = msg_send![class!(NSString), alloc];
            let o: *mut Object = msg_send![o, initWithBytes: s.as_ptr() length: s.len() encoding: 4usize]; // NSUTF8StringEncoding
            msg_send![o, autorelease]
        }
    }

    #[cfg_attr(test, allow(dead_code))]
    pub fn general() -> *mut Object { unsafe { msg_send![class!(NSPasteboard), generalPasteboard] } }

    fn put(pb: *mut Object, kind: &str, bytes: &[u8]) {
        unsafe {
            let data: *mut Object = msg_send![class!(NSData), dataWithBytes: bytes.as_ptr() length: bytes.len()];
            let _: bool = msg_send![pb, setData: data forType: string(kind)];
        }
    }

    fn get(pb: *mut Object, kind: &str) -> Option<Vec<u8>> {
        unsafe {
            let data: *mut Object = msg_send![pb, dataForType: string(kind)];
            if data.is_null() { return None }
            let (p, len): (*const u8, usize) = (msg_send![data, bytes], msg_send![data, length]);
            (!p.is_null() && len > 0).then(|| std::slice::from_raw_parts(p, len).to_vec())
        }
    }

    /// The kinds GPUI didn't write, onto what it did.
    pub fn add(pb: *mut Object, clip: &Clip) {
        if let Some(h) = &clip.html { put(pb, HTML, h.as_bytes()); }
        if let Some(r) = &clip.rtf { put(pb, RTF, r); }
        if let Some(d) = clip.doc.as_ref().filter(|_| clip.text.as_ref().is_none_or(|t| t.is_empty())) { put(pb, DOC, d.as_bytes()); }
    }

    /// The kinds GPUI didn't read. A document of ours says it all.
    pub fn rest(pb: *mut Object, clip: &mut Clip) {
        let text = |kind: &str| get(pb, kind).map(|b| match b.as_slice() {
            // Firefox writes UTF-16.
            [0xff, 0xfe, rest @ ..] => String::from_utf16_lossy(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()),
            _ => String::from_utf8_lossy(&b).into_owned(),
        });
        if clip.doc.is_none() { clip.doc = text(DOC); }
        if clip.doc.is_some() { return }
        clip.html = text(HTML);
        if clip.html.is_none() { clip.rtf = get(pb, RTF); }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// On a pasteboard of its own: the user's is not touched.
        #[test]
        fn formats_go_through_a_pasteboard() {
            unsafe {
                let pool: *mut Object = msg_send![class!(NSAutoreleasePool), new];
                let pb: *mut Object = msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                let _: isize = msg_send![pb, clearContents];
                let clip = Clip { doc: Some("<p>文</p>".into()), html: Some("<b>字</b>".into()), rtf: Some(b"{\\rtf1 x}".to_vec()), ..Clip::default() };
                add(pb, &clip);
                let mut got = Clip::default();
                rest(pb, &mut got);
                assert_eq!((got.doc, got.html.is_none()), (clip.doc.clone(), true));
                let _: isize = msg_send![pb, clearContents];
                add(pb, &Clip { doc: None, ..clip.clone() });
                let mut got = Clip::default();
                rest(pb, &mut got);
                assert_eq!((got.doc, got.html, got.rtf), (None, clip.html.clone(), None));
                let _: isize = msg_send![pb, clearContents];
                add(pb, &Clip { doc: None, html: None, ..clip.clone() });
                let mut got = Clip::default();
                rest(pb, &mut got);
                assert_eq!((got.html, got.rtf), (None, clip.rtf));
                let _: () = msg_send![pb, releaseGlobally];
                let _: () = msg_send![pool, drain];
            }
        }
    }
}
