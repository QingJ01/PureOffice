//! OpenDocument Text (.odt, from LibreOffice and WPS): headings, paragraphs
//! with alignment, bulleted lists, tables, embedded pictures, and bold /
//! italic / underline / strike from the automatic styles. Read only; saving
//! goes to .docx.

use crate::model::*;
use base64::Engine as _;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::collections::HashMap;

#[derive(Clone, Copy, Default)]
struct Sty {
    marks: (bool, bool, bool, bool),
    align: Option<Align>,
    graphic_align: Option<Align>,
}

struct Para {
    text: RichText,
    kind: BlockKind,
    align: Align,
    style: String,
}

impl Para {
    fn continuation(&self) -> Para {
        Para { text: RichText::default(), kind: self.kind.clone(), align: self.align, style: self.style.clone() }
    }
}

struct ImageRef {
    href: String,
}

struct Frame {
    width: Option<f32>,
    height: Option<f32>,
    align: Align,
    images: Vec<ImageRef>,
}

fn attr(e: &BytesStart, key: &[u8]) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.as_ref() == key).and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}

/// Import without a document-library location: embedded pictures stay in the
/// model as data URIs. Prefer `import_opts` in the app so they land under the
/// app-private media root instead.
pub fn import(bytes: &[u8]) -> Option<Document> {
    import_opts(bytes, &ImportOptions::default())
}

#[derive(Default)]
pub struct ImportOptions<'a> {
    /// App-private media root: extracted pictures are written under
    /// `assets/` and image blocks reference the absolute file. Without it
    /// pictures remain embedded as data URIs.
    pub library_root: Option<&'a std::path::Path>,
}

fn length_px(v: &str) -> Option<f32> {
    let v = v.trim();
    let split = v.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(v.len());
    let n: f32 = v[..split].trim().parse().ok()?;
    match v[split..].trim() {
        "" | "px" => Some(n),
        "mm" => Some(n * 96. / 25.4),
        "cm" => Some(n * 96. / 2.54),
        "in" => Some(n * 96.),
        "pt" => Some(n * 96. / 72.),
        _ => None,
    }
}

fn supported_image(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return Some((".png", "image/png")) }
    if bytes.starts_with(b"\xff\xd8") { return Some((".jpg", "image/jpeg")) }
    if bytes.starts_with(b"GIF8") { return Some((".gif", "image/gif")) }
    if bytes.starts_with(b"BM") { return Some((".bmp", "image/bmp")) }
    None
}

fn part_name(href: &str) -> String {
    let href = href.trim_start_matches("./").trim_start_matches('/');
    let bytes = href.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(a), Some(b)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((a * 16 + b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn image_with(src_kind: String, src: String, width: Option<f32>, height: Option<f32>, align: Align) -> Block {
    let mut b = Block::new(
        BlockKind::Image { src_kind, src, width, height, caption: None, crop: None, wrap: None },
        RichText::default(),
    );
    b.align = align;
    b
}

fn materialize_image(
    pkg: &pureoffice_opc::Package,
    href: &str,
    width: Option<f32>,
    height: Option<f32>,
    align: Align,
    opts: &ImportOptions,
    cache: &mut HashMap<String, Option<(String, String)>>,
    ordinal: &mut usize,
) -> Option<Block> {
    if href.starts_with("http://") || href.starts_with("https://") || href.starts_with("data:") {
        return Some(image_with("src".into(), href.into(), width, height, align));
    }
    let part = part_name(href);
    if let Some(cached) = cache.get(&part) {
        let (src_kind, src) = cached.clone()?;
        return Some(image_with(src_kind, src, width, height, align));
    }
    let bytes = pkg.get(&part)?;
    let (ext, mime) = supported_image(bytes)?;
    *ordinal += 1;
    let inline = || format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
    let mut stored = ("src".to_string(), inline());
    if let Some(root) = opts.library_root {
        let name = format!("{}-odt-image{}{}", &uuid::Uuid::new_v4().simple().to_string()[..8], *ordinal, ext);
        let assets = root.join("assets");
        if std::fs::create_dir_all(&assets).is_ok() {
            let path = assets.join(&name);
            if std::fs::write(&path, bytes).is_ok() {
                let path = path.canonicalize().unwrap_or(path);
                stored = ("path".to_string(), path.to_string_lossy().into_owned());
            }
        }
    }
    cache.insert(part, Some(stored.clone()));
    Some(image_with(stored.0, stored.1, width, height, align))
}

fn caption_style(style: &str) -> bool {
    let s = style.replace("_20_", " ").to_ascii_lowercase();
    matches!(s.as_str(), "figure" | "caption" | "illustration" | "drawing") || s.starts_with("caption ")
}

fn push_para(blocks: &mut Vec<Block>, cell: &mut Option<String>, para: Para) {
    if let Some(c) = cell {
        if !c.is_empty() {
            c.push('\n');
        }
        c.push_str(&para.text.text);
        return;
    }
    let caption = caption_style(&para.style).then(|| para.text.text.trim().to_string()).filter(|s| !s.is_empty());
    if let Some(caption) = caption
        && let Some(b) = blocks.last_mut()
        && let BlockKind::Image { caption: slot, .. } = &mut b.kind
        && slot.is_none()
    {
        *slot = Some(caption);
        return;
    }
    let mut b = Block::new(para.kind, para.text);
    b.align = para.align;
    blocks.push(b);
}

fn emit_image(blocks: &mut Vec<Block>, cell: &mut Option<String>, paras: &mut Vec<Para>, image: Block) {
    // Table cells are still text-only in this importer; do not detach their
    // pictures into the surrounding story.
    if cell.is_some() {
        return;
    }
    let split = paras.last().is_some_and(|p| !p.text.text.trim().is_empty());
    if split {
        let continuation = paras.last().map(|p| p.continuation());
        if let Some(done) = paras.pop() {
            push_para(blocks, cell, done);
        }
        if let Some(next) = continuation {
            paras.push(next);
        }
    }
    blocks.push(image);
}

fn page_covers(pkg: &pureoffice_opc::Package) -> (Vec<String>, Vec<String>) {
    let Some(xml) = pkg.text("styles.xml") else { return (vec![], vec![]) };
    let mut layouts: HashMap<String, String> = HashMap::new();
    let mut layout: Option<String> = None;
    let mut masters: Vec<(String, String, String)> = vec![];
    let mut r = Reader::from_str(&xml);
    while let Ok(ev) = r.read_event() {
        match ev {
            Event::Start(e) | Event::Empty(e) => match e.name().as_ref() {
                b"style:page-layout" => layout = attr(&e, b"style:name"),
                b"style:background-image" => {
                    if let (Some(layout), Some(href)) = (&layout, attr(&e, b"xlink:href")) {
                        layouts.entry(layout.clone()).or_insert(href);
                    }
                }
                b"style:master-page" => {
                    if let Some(page_layout) = attr(&e, b"style:page-layout-name") {
                        masters.push((attr(&e, b"style:name").unwrap_or_default(), attr(&e, b"style:display-name").unwrap_or_default(), page_layout));
                    }
                }
                _ => {}
            },
            Event::End(e) if e.name().as_ref() == b"style:page-layout" => layout = None,
            Event::Eof => break,
            _ => {}
        }
    }
    let mut front = vec![];
    let mut back = vec![];
    for (name, display, page_layout) in masters {
        let Some(href) = layouts.get(&page_layout) else { continue };
        let label = format!("{} {}", name.replace("_20_", " "), display.replace("_20_", " ")).to_ascii_lowercase();
        if !label.contains("cover") {
            continue;
        }
        let target = if label.contains("back") { &mut back } else { &mut front };
        if !target.contains(href) {
            target.push(href.clone());
        }
    }
    (front, back)
}

pub fn import_opts(bytes: &[u8], opts: &ImportOptions) -> Option<Document> {
    let pkg = pureoffice_opc::Package::read(bytes).ok()?;
    let xml = pkg.text("content.xml")?;
    let covers = page_covers(&pkg);
    let mut styles: HashMap<String, Sty> = HashMap::new();
    let mut cur_style: Option<String> = None;
    let mut blocks: Vec<Block> = vec![];
    let mut paras: Vec<Para> = vec![];
    let mut span: Vec<Sty> = vec![];
    let mut frames: Vec<Frame> = vec![];
    let mut images: HashMap<String, Option<(String, String)>> = HashMap::new();
    let mut image_count = 0usize;
    let mut metadata_depth = 0usize;
    let mut list_depth = 0usize;
    let mut cell: Option<String> = None;
    let mut row: Vec<String> = vec![];
    let mut rows: Vec<Vec<String>> = vec![];
    let mut in_body = false;
    let mut r = Reader::from_str(&xml);
    let marks_of = |span: &[Sty]| {
        let mut m = Marks::default();
        for s in span {
            let (b, i, u, st) = s.marks;
            m.bold |= b;
            m.italic |= i;
            m.underline |= u;
            m.strike |= st;
        }
        m
    };
    while let Ok(ev) = r.read_event() {
        match ev {
            Event::Start(e) | Event::Empty(e) if !in_body => match e.name().as_ref() {
                b"style:style" => cur_style = attr(&e, b"style:name"),
                b"style:text-properties" => {
                    if let Some(n) = &cur_style {
                        let s = styles.entry(n.clone()).or_default();
                        s.marks.0 |= attr(&e, b"fo:font-weight").is_some_and(|v| v == "bold");
                        s.marks.1 |= attr(&e, b"fo:font-style").is_some_and(|v| v == "italic");
                        s.marks.2 |= attr(&e, b"style:text-underline-style").is_some_and(|v| v != "none");
                        s.marks.3 |= attr(&e, b"style:text-line-through-style").is_some_and(|v| v != "none");
                    }
                }
                b"style:paragraph-properties" => {
                    if let Some(n) = &cur_style {
                        styles.entry(n.clone()).or_default().align = attr(&e, b"fo:text-align").map(|v| match v.as_str() {
                            "center" => Align::Center,
                            "end" | "right" => Align::Right,
                            "justify" => Align::Justify,
                            _ => Align::Left,
                        });
                    }
                }
                b"style:graphic-properties" => {
                    if let Some(n) = &cur_style {
                        styles.entry(n.clone()).or_default().graphic_align = attr(&e, b"style:horizontal-pos").map(|v| match v.as_str() {
                            "center" => Align::Center,
                            "right" => Align::Right,
                            _ => Align::Left,
                        });
                    }
                }
                b"office:text" => in_body = true,
                _ => {}
            },
            Event::Start(e) => match e.name().as_ref() {
                b"text:h" | b"text:p" => {
                    let style = attr(&e, b"text:style-name").unwrap_or_default();
                    let st = styles.get(&style).copied().unwrap_or_default();
                    let kind = if e.name().as_ref() == b"text:h" {
                        BlockKind::Heading { level: attr(&e, b"text:outline-level").and_then(|v| v.parse().ok()).unwrap_or(1u8).clamp(1, 6), seq_auto: false }
                    } else if list_depth > 0 {
                        BlockKind::Bullet
                    } else {
                        BlockKind::Text
                    };
                    span = vec![st];
                    paras.push(Para { text: RichText::default(), kind, align: st.align.unwrap_or_default(), style });
                }
                b"text:span" => span.push(attr(&e, b"text:style-name").and_then(|n| styles.get(&n).copied()).unwrap_or_default()),
                b"text:list" => list_depth += 1,
                b"table:table-cell" => cell = Some(String::new()),
                b"table:table-row" => row.clear(),
                b"draw:frame" => {
                    let style = attr(&e, b"draw:style-name").and_then(|n| styles.get(&n).copied()).unwrap_or_default();
                    frames.push(Frame {
                        width: attr(&e, b"svg:width").and_then(|v| length_px(&v)),
                        height: attr(&e, b"svg:height").and_then(|v| length_px(&v)),
                        align: style.graphic_align.unwrap_or(Align::Left),
                        images: vec![],
                    });
                }
                b"draw:image" => {
                    if let (Some(frame), Some(href)) = (frames.last_mut(), attr(&e, b"xlink:href")) {
                        frame.images.push(ImageRef { href });
                    }
                }
                b"svg:title" | b"svg:desc" => metadata_depth += 1,
                _ => {}
            },
            Event::Empty(e) => {
                match e.name().as_ref() {
                    b"draw:image" => {
                        if let (Some(frame), Some(href)) = (frames.last_mut(), attr(&e, b"xlink:href")) {
                            frame.images.push(ImageRef { href });
                        }
                    }
                    b"text:s" | b"text:tab" | b"text:line-break" if metadata_depth == 0 => {
                        if let Some(p) = paras.last_mut() {
                            match e.name().as_ref() {
                                b"text:s" => p.text.push(&" ".repeat(attr(&e, b"text:c").and_then(|v| v.parse().ok()).unwrap_or(1)), marks_of(&span)),
                                b"text:tab" => p.text.push("\t", marks_of(&span)),
                                b"text:line-break" => p.text.push("\n", marks_of(&span)),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(t) => {
                if metadata_depth == 0
                    && let Some(p) = paras.last_mut()
                {
                    let s = t.unescape().map(|c| c.into_owned()).unwrap_or_default();
                    p.text.push(&s, marks_of(&span));
                }
            }
            Event::End(e) => match e.name().as_ref() {
                b"text:h" | b"text:p" => {
                    if let Some(p) = paras.pop() {
                        push_para(&mut blocks, &mut cell, p);
                    }
                }
                b"text:span" => {
                    span.pop();
                }
                b"text:list" => list_depth = list_depth.saturating_sub(1),
                b"table:table-cell" => row.push(cell.take().unwrap_or_default()),
                b"table:table-row" => rows.push(std::mem::take(&mut row)),
                b"table:table" => blocks.push(crate::legacy::table_block(std::mem::take(&mut rows))),
                b"draw:frame" => {
                    if let Some(frame) = frames.pop() {
                        for image in frame.images {
                            if let Some(block) = materialize_image(&pkg, &image.href, frame.width, frame.height, frame.align, opts, &mut images, &mut image_count) {
                                emit_image(&mut blocks, &mut cell, &mut paras, block);
                                break;
                            }
                        }
                    }
                }
                b"svg:title" | b"svg:desc" => metadata_depth = metadata_depth.saturating_sub(1),
                b"office:text" => in_body = false,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    let mut all = vec![];
    for href in &covers.0 {
        if let Some(b) = materialize_image(&pkg, href, None, None, Align::Center, opts, &mut images, &mut image_count) {
            all.push(b);
        }
    }
    all.append(&mut blocks);
    for href in &covers.1 {
        if let Some(b) = materialize_image(&pkg, href, None, None, Align::Center, opts, &mut images, &mut image_count) {
            all.push(b);
        }
    }
    if all.is_empty() {
        all.push(Block::text(""));
    }
    Some(Document { blocks: all, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
        0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00, 0x01, 0x00, 0x00,
        0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
        0x42, 0x60, 0x82,
    ];

    fn odt_package(content: &str, styles: &str) -> Vec<u8> {
        let mut pkg = pureoffice_opc::Package::new();
        pkg.put("content.xml", content.as_bytes(), Some("application/vnd.oasis.opendocument.text"));
        pkg.put("styles.xml", styles.as_bytes(), Some("application/vnd.oasis.opendocument.text"));
        pkg.put("Pictures/pixel.png", PNG, None);
        pkg.put("Pictures/cover.png", PNG, None);
        pkg.put("Pictures/vector.svm", b"VCLMTF\0not-a-bitmap", None);
        pkg.write()
    }

    fn imaged_odt() -> Vec<u8> {
        let content = r##"<?xml version="1.0"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0">
<office:automatic-styles><style:style style:name="fr1" style:family="graphic"><style:graphic-properties style:horizontal-pos="center"/></style:style></office:automatic-styles>
<office:body><office:text><text:p text:style-name="Text_20_body"><draw:frame text:anchor-type="paragraph"><draw:text-box><text:p text:style-name="Figure"><draw:frame draw:style-name="fr1" text:anchor-type="paragraph" svg:width="10mm" svg:height="5mm"><draw:image xlink:href="Pictures/vector.svm"/><draw:image xlink:href="Pictures/pixel.png"/><svg:title>metadata not body text</svg:title></draw:frame>Figure <text:sequence>13</text:sequence>: Snap-rectangle</text:p></draw:text-box></draw:frame>The attributes continue.</text:p></office:text></office:body></office:document-content>"##;
        let styles = r##"<?xml version="1.0"?>
<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:xlink="http://www.w3.org/1999/xlink"><office:styles><style:page-layout style:name="Mpm1"><style:page-layout-properties><style:background-image xlink:href="Pictures/cover.png"/></style:page-layout-properties></style:page-layout><style:master-page style:name="Cover" style:page-layout-name="Mpm1"/></office:styles></office:document-styles>"##;
        odt_package(content, styles)
    }

    #[test]
    fn reads_textutil_odt() {
        let b = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/legacy.odt")).unwrap();
        let d = import(&b).unwrap();
        let body = d.blocks.iter().find(|b| b.text.text.contains("加粗")).unwrap();
        assert!(body.text.spans().any(|(r, m)| m.bold && body.text.text[r].contains("加粗")));
        assert!(d.blocks.iter().any(|b| b.text.text == "居中段落" && b.align == crate::model::Align::Center));
        assert!(d.blocks.iter().any(|b| matches!(&b.kind, crate::model::BlockKind::Table(t) if t.rows.len() == 2)));
    }

    #[test]
    fn imports_cover_and_figure_images_and_docx_round_trip() {
        let bytes = imaged_odt();
        let root = std::env::temp_dir().join(format!("pureoffice-odt-test-{}", uuid::Uuid::new_v4()));
        let doc = import_opts(&bytes, &ImportOptions { library_root: Some(&root) }).unwrap();
        let images: Vec<_> = doc.blocks.iter().filter_map(|b| match &b.kind {
            BlockKind::Image { src, width, height, caption, .. } => Some((src.clone(), *width, *height, caption.clone())),
            _ => None,
        }).collect();
        assert_eq!(images.len(), 2, "{:?}", doc.blocks);
        assert!(images[0].0.ends_with(".png"));
        assert!((images[1].1.unwrap() - 37.8).abs() < 0.1, "{images:?}");
        assert!((images[1].2.unwrap() - 18.9).abs() < 0.1, "{images:?}");
        assert_eq!(images[1].3.as_deref(), Some("Figure 13: Snap-rectangle"));
        assert!(!doc.blocks.iter().any(|b| b.text.text.contains("metadata not body text")));
        assert!(doc.blocks.iter().any(|b| b.text.text.contains("The attributes continue.")));
        assert_eq!(doc.blocks.iter().filter(|b| matches!(b.kind, BlockKind::Image { .. })).count(), 2, "unsupported VCLMTF must not become a duplicate image");

        let out = crate::docx::export(&doc, &crate::docx::Options { library_root: Some(&root), ..Default::default() });
        assert_eq!(out.missing, 0, "{:?}", out.warnings);
        let reopened = crate::docx::import(&out.bytes, &crate::docx::ImportOptions::default()).unwrap();
        let round_trip: Vec<_> = reopened.doc.blocks.iter().filter_map(|b| match &b.kind {
            BlockKind::Image { caption, .. } => Some(caption.clone()),
            _ => None,
        }).collect();
        assert_eq!(round_trip.len(), 2, "{:?}", reopened.doc.blocks);
        assert_eq!(round_trip[1].as_deref(), Some("Figure 13: Snap-rectangle"));
        let _ = std::fs::remove_dir_all(root);
    }
}
