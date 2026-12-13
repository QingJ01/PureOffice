//! M4-image (task-20): real image blocks on the page — decode through the
//! app's picture cache (`doc_picture`, same loader the note editor uses),
//! Word-style sizing (fit the column, own page when taller than one), the
//! caption line under the image, and the insert flow (`pick_image` on
//! `WriterView`, files copied into the library's `assets/`).
//!
//! Cell images stay placeholders (table cells paint plain text for now).

use super::layout;
use crate::editor::image::PictureExt;
use crate::editor_theme::Theme;
use crate::model::*;
use crate::store::image_path;
use base64::Engine as _;
use gpui::{prelude::FluentBuilder, *};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Reserved for the caption under the image (PDF draws it in the same band).
pub const CAPTION_H: f32 = 20.;
/// Smallest rendered image edge (`editor::image::MIN`).
pub const MIN: f32 = 32.;
/// Image whose pixels can't be measured (upstream's FALLBACK).
pub const FALLBACK: (f32, f32) = (480., 270.);
/// Uncropped view of the whole image.
pub const FULL: [f32; 4] = [0., 0., 1., 1.];

thread_local! {
    /// Pixel size per path — read once, then shared by layout and paint.
    static DIMS: RefCell<HashMap<PathBuf, Option<(f32, f32)>>> = RefCell::default();
    static INLINE: RefCell<InlineImageCache> = RefCell::default();
}

const INLINE_CACHE_LIMIT:usize=64*1024*1024;

#[derive(Default)]
struct InlineImageCache {
    images:HashMap<String,(Arc<RenderImage>,(f32,f32))>,
    bytes:usize,
}

/// Local file for an image `src` (assets-relative or absolute); None for
/// remote/missing sources — those fall to the placeholder box.
fn path_of(src: &str) -> Option<PathBuf> {
    image_path(src).filter(|p| p.is_file())
}

fn decode_inline(key:&str,bytes:&[u8])->Option<(Arc<RenderImage>,(f32,f32))> {
    if let Some(image)=INLINE.with(|m|m.borrow().images.get(key).cloned()) { return Some(image); }
    let mut rgba=image::load_from_memory(bytes).ok()?.to_rgba8();
    rgba_to_bgra(&mut rgba);
    let natural=(rgba.width() as f32,rgba.height() as f32);
    let cost=rgba.as_raw().len().saturating_add(key.len());
    let render=Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]));
    let decoded=(render,natural);
    if cost<=INLINE_CACHE_LIMIT {
        INLINE.with(|m| {
            let mut cache=m.borrow_mut();
            if cache.bytes.saturating_add(cost)>INLINE_CACHE_LIMIT { cache.images.clear(); cache.bytes=0; }
            cache.images.insert(key.to_string(),decoded.clone());
            cache.bytes+=cost;
        });
    }
    Some(decoded)
}

fn inline_image(src:&str)->Option<(Arc<RenderImage>,(f32,f32))> {
    let (header,payload)=src.strip_prefix("data:")?.split_once(',')?;
    if !header.starts_with("image/")||!header.ends_with(";base64") { return None; }
    let bytes=base64::engine::general_purpose::STANDARD.decode(payload).ok()?;
    decode_inline(src,&bytes)
}

/// Decoded pixels for either a data URI or a local library asset.
pub fn render_image(src:&str)->Option<(Arc<RenderImage>,(f32,f32))> {
    if src.starts_with("data:") { return inline_image(src); }
    let path=path_of(src)?;
    let key=path.to_string_lossy().into_owned();
    if let Some(image)=INLINE.with(|m|m.borrow().images.get(&key).cloned()) { return Some(image); }
    decode_inline(&key,&std::fs::read(path).ok()?)
}

fn rgba_to_bgra(image:&mut image::RgbaImage) {
    for pixel in image.pixels_mut() { pixel.0.swap(0,2); }
}

/// Natural pixel size of a local image (cached; header read only).
pub fn dims(p: &Path) -> Option<(f32, f32)> {
    if let Some(d) = DIMS.with(|m| m.borrow().get(p).copied()) {
        return d;
    }
    let d = image::ImageReader::open(p)
        .ok()
        .and_then(|r| r.with_guessed_format().ok())
        .and_then(|r| r.into_dimensions().ok())
        .map(|(w, h)| (w as f32, h as f32));
    DIMS.with(|m| m.borrow_mut().insert(p.to_path_buf(), d));
    d
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;

    #[test]
    fn inline_image_converts_rgba_to_bgra_and_preserves_alpha() {
        let rgba=image::RgbaImage::from_raw(3,1,vec![255,0,0,255,0,255,0,128,0,0,255,64]).unwrap();
        let mut png=std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgba).write_to(&mut png,image::ImageFormat::Png).unwrap();
        let source=format!("data:image/png;base64,{}",base64::engine::general_purpose::STANDARD.encode(png.into_inner()));
        let (render,dimensions)=super::inline_image(&source).unwrap();
        assert_eq!(dimensions,(3.,1.));
        assert_eq!(render.as_bytes(0).unwrap(),&[0,0,255,255,0,255,0,128,255,0,0,64]);
    }
}

/// A crop that is in range, ordered and not the whole image.
fn valid_crop(c: Option<[f32; 4]>) -> Option<[f32; 4]> {
    c.filter(|c| c.iter().all(|v| (0. ..=1.).contains(v)) && c[0] < c[2] && c[1] < c[3] && *c != FULL)
}

/// Inline images inside `rt`: (byte offset of each U+FFFC, image fields).
pub fn inline_spans(rt: &RichText) -> Vec<(usize, InlineImage)> {
    let mut out = vec![];
    for (r, m) in rt.spans() {
        let Some(obj) = m.inline.as_ref() else { continue };
        if let Some(image) = obj.image() {
            for (i, _) in rt.text[r.clone()].char_indices() {
                out.push((r.start + i, image.clone()));
            }
        }
    }
    out
}

/// An inline image laid out for one line. `w`/`h` are the visible cropped
/// box; `full_w`/`full_h` are the uncropped image at the same scale.
pub struct InlineImgGeom {
    pub ix: usize,
    pub adv: f32,
    pub w: f32,
    pub h: f32,
    pub full_w: f32,
    pub full_h: f32,
    pub crop: [f32; 4],
    pub image: Option<Arc<RenderImage>>,
}

fn inline_natural(src: &str) -> Option<(f32, f32)> {
    path_of(src).and_then(|p| dims(&p)).or_else(|| render_image(src).map(|(_, d)| d))
}

/// Inline display size: explicit width/height first, natural pixels next,
/// capped only by the text column. Unlike block images there is no 32px floor.
pub fn inline_display(width: Option<f32>, height: Option<f32>, crop: Option<[f32; 4]>, natural: Option<(f32, f32)>, container: f32) -> (f32, f32, f32, f32, [f32; 4]) {
    let c = valid_crop(crop).unwrap_or(FULL);
    let (frw, frh) = ((c[2] - c[0]).max(0.01), (c[3] - c[1]).max(0.01));
    let (w, h) = match (width, height, natural) {
        (Some(w), Some(h), _) if w > 0. && h > 0. => (w, h),
        (Some(w), _, Some((nw, nh))) if w > 0. && nw > 0. => (w, w * (nh * frh) / (nw * frw)),
        (_, Some(h), Some((nw, nh))) if h > 0. && nh > 0. => (h * (nw * frw) / (nh * frh), h),
        (_, _, Some((nw, nh))) if nw > 0. && nh > 0. => (nw * frw, nh * frh),
        _ => (24., 24.),
    };
    let scale = (container.max(1.) / w).min(1.);
    let (w, h) = ((w * scale).max(1.), (h * scale).max(1.));
    (w, h, w / frw, h / frh, c)
}

pub fn inline_geom(ix: usize, image: &InlineImage, container: f32, zoom: f32) -> InlineImgGeom {
    let natural = inline_natural(&image.src);
    let (w, h, fw, fh, crop) = inline_display(image.width, image.height, image.crop, natural, container);
    InlineImgGeom { ix, adv: w * zoom, w: w * zoom, h: h * zoom, full_w: fw * zoom, full_h: fh * zoom, crop, image: render_image(&image.src).map(|(image, _)| image) }
}

pub(crate) fn pdf_crop_insets(c:Option<[f32;4]>)->Option<[f32;4]> {
    let [left,top,right,bottom]=valid_crop(c)?;
    Some([left,top,1.-right,1.-bottom])
}

/// Screen bounds of the visible (cropped) image box, recorded each frame so
/// the floating toolbar can anchor to the picture.
#[derive(Clone)]
pub struct ImgHit {
    pub id: BlockId,
    pub bounds: Bounds<Pixels>,
}

/// The visible size before any explicit `width`/`height`: the natural
/// pixels scaled by the crop. Zoom ops take this as their 100%.
pub fn natural_wh(b: &Block) -> (f32, f32) {
    let BlockKind::Image { src, crop, .. } = &b.kind else { return FALLBACK };
    let c = valid_crop(*crop).unwrap_or(FULL);
    path_of(src).and_then(|p| dims(&p)).or_else(||inline_image(src).map(|(_,d)|d)).map(|(w, h)| (w * (c[2] - c[0]), h * (c[3] - c[1]))).unwrap_or(FALLBACK)
}

/// Display size of an image block: `width`/`height` when set, else the
/// natural size; capped to `container` wide and `max_h` tall (keeping the
/// aspect) so a giant image fills its own page instead of overflowing.
/// Returns (visible w, h, full w, h at that zoom, crop).
pub(crate) fn display(width: Option<f32>, height: Option<f32>, crop: Option<[f32; 4]>, natural: Option<(f32, f32)>, container: f32, max_h: f32) -> (f32, f32, f32, f32, [f32; 4]) {
    let c = valid_crop(crop).unwrap_or(FULL);
    let (frw, frh) = (c[2] - c[0], c[3] - c[1]);
    let (w, h) = match (width, height, natural) {
        (Some(w), Some(h), _) if w > 0. && h > 0. => (w, h),
        (Some(w), _, Some((nw, nh))) if w > 0. && nw > 0. => (w, w * (nh * frh) / (nw * frw)),
        (_, _, Some((nw, nh))) if nw > 0. && nh > 0. => (nw * frw, nh * frh),
        _ => FALLBACK,
    };
    // Fit the column (height scales with width), then fit max_h by shrinking
    // both — a giant image fills its page instead of overflowing.
    let dw = w.max(MIN).min(container.max(MIN));
    let mut dh = h * dw / w;
    let mut dw = dw;
    if dh > max_h.max(MIN) {
        dw = dw * max_h.max(MIN) / dh;
        dh = max_h.max(MIN);
    }
    (dw, dh, dw / frw, dh / frh, c)
}

/// task-30 环绕: the image's display width in `container` — the lane a
/// 四周型/紧密型 float reserves on its page.
pub fn block_w(b: &Block, container: f32) -> f32 {
    let BlockKind::Image { src, width, height, crop, .. } = &b.kind else { return 0. };
    let natural = path_of(src).and_then(|p| dims(&p)).or_else(||inline_image(src).map(|(_,d)|d));
    display(*width, *height, *crop, natural, container, f32::MAX).0
}

pub(crate) fn header_footer_natural_size(src: &str) -> Option<(f32, f32)> {
    let path = path_of(src);
    path.as_deref().and_then(dims).or_else(|| inline_image(src).map(|(_, size)| size))
}

/// The block's layout height: image box (and the caption band). `max_h` is
/// the page's content height — the atomic rule already gives an oversized
/// image its own page; capping here keeps the paint inside the sheet.
pub fn block_h(b: &Block, container: f32, max_h: f32) -> f32 {
    let BlockKind::Image { src, width, height, caption, crop, .. } = &b.kind else { return 0. };
    let natural = path_of(src).and_then(|p| dims(&p)).or_else(||inline_image(src).map(|(_,d)|d));
    let cap = caption.as_ref().is_some_and(|c| !c.is_empty());
    let (_, h, ..) = display(*width, *height, *crop, natural, container, (max_h - if cap { CAPTION_H } else { 0. }).max(MIN));
    h + if cap { CAPTION_H } else { 0. }
}

/// The painted image: centred box (or the block's own alignment), rounded
/// corners on whole images, caption under it, bordered placeholder for a
/// missing file.
pub fn header_footer_image_el(src: &str, width: Option<f32>, height: Option<f32>, crop: Option<[f32; 4]>, zoom: f32) -> AnyElement {
    let path = path_of(src);
    let inline = path.is_none().then(|| inline_image(src)).flatten();
    let natural = path.as_deref().and_then(dims).or_else(|| inline.as_ref().map(|(_, dims)| *dims));
    let (mut w, mut h) = match (width, height, natural) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some((nw, nh))) => (w, w * nh / nw.max(1.)),
        (None, Some(h), Some((nw, nh))) => (h * nw.max(1.) / nh.max(1.), h),
        (Some(w), None, None) => (w, w),
        (None, Some(h), None) => (h, h),
        (None, None, Some((nw, nh))) => (nw, nh),
        (None, None, None) => (24., 24.),
    };
    w = (w * zoom).max(1.); h = (h * zoom).max(1.);
    let c = crop.unwrap_or([0., 0., 0., 0.]);
    let fw = w / (1. - c[0] - c[2]).clamp(0.01, 1.);
    let fh = h / (1. - c[1] - c[3]).clamp(0.01, 1.);
    let source: Option<ImageSource> = path.map(Into::into).or_else(|| inline.as_ref().map(|(image, _)| image.clone().into()));
    if let Some(source) = source {
        div().relative().w(px(w)).h(px(h)).overflow_hidden().child(
            img(source).doc_picture().absolute().left(px(-c[0] * fw)).top(px(-c[1] * fh)).w(px(fw)).h(px(fh)).object_fit(ObjectFit::Fill).into_any_element()
        ).into_any_element()
    } else { div().w(px(w)).h(px(h)).border_1().border_color(Theme::line_border()).into_any_element() }
}

pub fn image_el(view: &super::WriterView, block: &Block, placed: &layout::Placed, container: f32, zoom: f32, cx: &mut Context<super::WriterView>) -> AnyElement {
    let BlockKind::Image { src, width, height, caption, crop, .. } = &block.kind else { return div().into_any_element() };
    let path = path_of(src);
    let inline=path.is_none().then(||inline_image(src)).flatten();
    let natural = path.as_deref().and_then(dims).or_else(||inline.as_ref().map(|(_,d)|*d));
    let cap = caption.as_ref().filter(|c| !c.is_empty());
    let max_h = placed.h - if cap.is_some() { CAPTION_H } else { 0. };
    let (dw, dh, fw, fh, c) = display(*width, *height, *crop, natural, container, max_h.max(MIN));
    let (dw, dh, fw, fh) = (dw * zoom, dh * zoom, fw * zoom, fh * zoom);
    let radius = if c != FULL { 0. } else { 5. };

    let box_el = move |w: f32, h: f32| {
        div()
            .w(px(w))
            .h(px(h))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .border_1()
            .border_color(Theme::line_border())
            .text_size(px(11. * zoom))
            .text_color(Theme::text_caption())
            .child(crate::settings::text("图片"))
    };
    let image_source:Option<ImageSource>=path.map(Into::into).or_else(||inline.as_ref().map(|(image,_)|image.clone().into()));
    let content: AnyElement = match image_source {
        Some(source) => {
            let (iw, ih, ix, iy) = if c != FULL {
                (fw, fh, -c[0] * fw, -c[1] * fh)
            } else {
                (dw, dh, 0., 0.)
            };
            div()
                .relative()
                .w(px(dw))
                .h(px(dh))
                .overflow_hidden()
                .child(
                    img(source)
                        .doc_picture()
                        .absolute()
                        .left(px(ix))
                        .top(px(iy))
                        .w(px(iw))
                        .h(px(ih))
                        .rounded(px(radius))
                        .object_fit(ObjectFit::Fill)
                        .with_loading(move || box_el(dw, dh).into_any_element())
                        .with_fallback(move || box_el(dw, dh).into_any_element())
                        .into_any_element(),
                )
                .into_any_element()
        }
        None => box_el(dw, dh).into_any_element(),
    };
    let caption_el = cap.map(|c| {
        div()
            .w_full()
            .mt(px(4. * zoom))
            .h(px((CAPTION_H - 4.) * zoom))
            .flex()
            .justify_center()
            .text_size(px(11. * zoom))
            .line_height(px(14. * zoom))
            .text_color(Theme::text_caption())
            .overflow_hidden()
            .whitespace_nowrap()
            .child(c.clone())
            .into_any_element()
    });
    let id = block.id;
    let hits = view.img_hits.clone();
    div()
        .id(("wimg", id.0))
        .w_full()
        .flex()
        .map(|d| match block.align {
            Align::Left => d.justify_start(),
            Align::Center => d.justify_center(),
            Align::Right => d.justify_end(),
            Align::Justify => d.justify_start(),
        })
        .child(
            div()
                .flex()
                .flex_col()
                .relative()
                .w(px(dw))
                .child(content)
                .children(caption_el)
                .child(
                    canvas(
                        move |bounds, _, _| hits.borrow_mut().push(ImgHit { id, bounds }),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                ),
        )
        // A click selects the block (Word's picture selection): the caption
        // tool, the floating bar and Delete then act on it; right-click opens
        // the picture menu. The caret is untouched.
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |v, _ev, _window, cx| {
                cx.stop_propagation();
                v.core.select_block(id);
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |v, ev: &MouseDownEvent, _window, cx| {
                cx.stop_propagation();
                v.core.select_block(id);
                v.img_menu = Some(ev.position);
                cx.notify();
            }),
        )
        .into_any_element()
}
