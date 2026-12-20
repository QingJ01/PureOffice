//! OpenDocument Text (.odt, from LibreOffice and WPS): headings, paragraphs
//! with alignment, bulleted lists, tables, embedded pictures, and bold /
//! italic / underline / strike from the automatic styles. Read only; saving
//! goes to .docx.

use crate::model::*;
use base64::Engine as _;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::collections::{HashMap, HashSet};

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
    /// A picture was lifted out of this paragraph: if nothing else is left
    /// it carried only the picture and must not leave an empty block behind.
    had_image: bool,
}

impl Para {
    fn continuation(&self) -> Para {
        Para { text: RichText::default(), kind: self.kind.clone(), align: self.align, style: self.style.clone(), had_image: true }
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

/// Fully decodes (within the decoder's default memory limits) to tell a
/// broken picture from a good one. Only paid when a frame has a fallback.
fn decodes(bytes: &[u8]) -> bool {
    let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format() else { return false };
    match reader.decode() {
        Ok(_) | Err(image::ImageError::Limits(_)) => true,
        Err(_) => false,
    }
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
    verify: bool,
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
    if verify && !decodes(bytes) {
        cache.insert(part, None);
        return None;
    }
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
    if para.had_image && para.text.text.trim().is_empty() {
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
    } else if let Some(p) = paras.last_mut() {
        p.had_image = true;
    }
    blocks.push(image);
}

/// Master-page links of paragraph / table styles: `style:master-page-name`
/// and the parent each style inherits from.
#[derive(Default)]
struct MasterLinks {
    master: HashMap<String, String>,
    parent: HashMap<String, String>,
}

impl MasterLinks {
    fn note(&mut self, e: &BytesStart) {
        let Some(name) = attr(e, b"style:name") else { return };
        if let Some(m) = attr(e, b"style:master-page-name").filter(|m| !m.is_empty()) {
            self.master.insert(name.clone(), m);
        }
        if let Some(parent) = attr(e, b"style:parent-style-name") {
            self.parent.insert(name, parent);
        }
    }
}

/// Cover / back-cover page backgrounds of the master pages the body uses:
/// the default page style, those named by the styles of its paragraphs and
/// tables, and their `style:next-style-name` successors. Unused template
/// masters stay out of the document.
fn page_covers(pkg: &pureoffice_opc::Package, used_styles: &HashSet<String>, mut links: MasterLinks) -> (Vec<String>, Vec<String>) {
    let Some(xml) = pkg.text("styles.xml") else { return (vec![], vec![]) };
    let mut layouts: HashMap<String, String> = HashMap::new();
    let mut layout: Option<String> = None;
    let mut masters: Vec<(String, String, String)> = vec![];
    let mut next: HashMap<String, String> = HashMap::new();
    let mut r = Reader::from_str(&xml);
    while let Ok(ev) = r.read_event() {
        match ev {
            // A self-closing layout has no background and no end tag to reset `layout`.
            Event::Empty(e) if e.name().as_ref() == b"style:page-layout" => layout = None,
            Event::Start(e) | Event::Empty(e) => match e.name().as_ref() {
                b"style:page-layout" => layout = attr(&e, b"style:name"),
                b"style:background-image" => {
                    if let (Some(layout), Some(href)) = (&layout, attr(&e, b"xlink:href")) {
                        layouts.entry(layout.clone()).or_insert(href);
                    }
                }
                b"style:style" => {
                    // Automatic styles in content.xml win over same-named common ones.
                    let mut own = MasterLinks::default();
                    own.note(&e);
                    for (k, v) in own.master { links.master.entry(k).or_insert(v); }
                    for (k, v) in own.parent { links.parent.entry(k).or_insert(v); }
                }
                b"style:master-page" => {
                    let name = attr(&e, b"style:name").unwrap_or_default();
                    if let Some(n) = attr(&e, b"style:next-style-name").filter(|n| !n.is_empty()) {
                        next.insert(name.clone(), n);
                    }
                    if let Some(page_layout) = attr(&e, b"style:page-layout-name") {
                        masters.push((name, attr(&e, b"style:display-name").unwrap_or_default(), page_layout));
                    }
                }
                _ => {}
            },
            Event::End(e) if e.name().as_ref() == b"style:page-layout" => layout = None,
            Event::Eof => break,
            _ => {}
        }
    }
    let mut used: HashSet<String> = HashSet::new();
    // Without an explicit master the document starts on the default page style.
    if let Some((name, ..)) = masters.iter().find(|(n, ..)| n == "Standard").or(masters.first()) {
        used.insert(name.clone());
    }
    for style in used_styles {
        let mut s = style.as_str();
        for _ in 0..16 {
            if let Some(m) = links.master.get(s) {
                used.insert(m.clone());
                break;
            }
            let Some(parent) = links.parent.get(s) else { break };
            s = parent;
        }
    }
    let mut pending: Vec<String> = used.iter().cloned().collect();
    while let Some(m) = pending.pop() {
        if let Some(n) = next.get(&m)
            && used.insert(n.clone())
        {
            pending.push(n.clone());
        }
    }
    let mut front = vec![];
    let mut back = vec![];
    for (name, display, page_layout) in masters {
        if !used.contains(&name) {
            continue;
        }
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
    let mut links = MasterLinks::default();
    let mut used_styles: HashSet<String> = HashSet::new();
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
                b"style:style" => {
                    cur_style = attr(&e, b"style:name");
                    links.note(&e);
                }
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
                    used_styles.insert(style.clone());
                    let st = styles.get(&style).copied().unwrap_or_default();
                    let kind = if e.name().as_ref() == b"text:h" {
                        BlockKind::Heading { level: attr(&e, b"text:outline-level").and_then(|v| v.parse().ok()).unwrap_or(1u8).clamp(1, 6), seq_auto: false }
                    } else if list_depth > 0 {
                        BlockKind::Bullet
                    } else {
                        BlockKind::Text
                    };
                    span = vec![st];
                    paras.push(Para { text: RichText::default(), kind, align: st.align.unwrap_or_default(), style, had_image: false });
                }
                b"text:span" => span.push(attr(&e, b"text:style-name").and_then(|n| styles.get(&n).copied()).unwrap_or_default()),
                b"text:list" => list_depth += 1,
                b"table:table" => {
                    used_styles.extend(attr(&e, b"table:style-name"));
                }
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
                    // An empty paragraph can still be the one that opens a cover page.
                    b"text:h" | b"text:p" => used_styles.extend(attr(&e, b"text:style-name")),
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
                        let candidates = frame.images.len();
                        for (i, image) in frame.images.into_iter().enumerate() {
                            // A signature is not a picture: when another candidate remains, a
                            // corrupt preferred bitmap must not hide the good fallback.
                            if let Some(block) = materialize_image(&pkg, &image.href, frame.width, frame.height, frame.align, opts, &mut images, &mut image_count, i + 1 < candidates) {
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
    let covers = page_covers(&pkg, &used_styles, links);
    let mut all = vec![];
    for href in &covers.0 {
        if let Some(b) = materialize_image(&pkg, href, None, None, Align::Center, opts, &mut images, &mut image_count, false) {
            all.push(b);
        }
    }
    all.append(&mut blocks);
    for href in &covers.1 {
        if let Some(b) = materialize_image(&pkg, href, None, None, Align::Center, opts, &mut images, &mut image_count, false) {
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

    /// A PNG that really decodes (a signature alone is not a picture).
    fn png() -> Vec<u8> {
        let mut out = std::io::Cursor::new(vec![]);
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([30, 120, 220, 255]))).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn odt_package(content: &str, styles: &str) -> Vec<u8> {
        let mut pkg = pureoffice_opc::Package::new();
        pkg.put("content.xml", content.as_bytes(), Some("application/vnd.oasis.opendocument.text"));
        pkg.put("styles.xml", styles.as_bytes(), Some("application/vnd.oasis.opendocument.text"));
        pkg.put("Pictures/pixel.png", png(), None);
        pkg.put("Pictures/cover.png", png(), None);
        // PNG signature and header, then nothing: sniffs as PNG, cannot decode.
        pkg.put("Pictures/broken.png", png()[..33].to_vec(), None);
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

    const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0""#;

    fn content(auto_styles: &str, body: &str) -> String {
        format!(r#"<?xml version="1.0"?><office:document-content {NS}><office:automatic-styles>{auto_styles}</office:automatic-styles><office:body><office:text>{body}</office:text></office:body></office:document-content>"#)
    }

    /// Standard (plain) and Cover (with a page background) master pages.
    fn cover_styles() -> String {
        format!(r#"<?xml version="1.0"?><office:document-styles {NS}><office:automatic-styles><style:page-layout style:name="pm1"/><style:page-layout style:name="pm2"><style:page-layout-properties><style:background-image xlink:href="Pictures/cover.png"/></style:page-layout-properties></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Standard" style:page-layout-name="pm1"/><style:master-page style:name="Cover" style:page-layout-name="pm2" style:next-style-name="Standard"/></office:master-styles></office:document-styles>"#)
    }

    fn images(doc: &Document) -> Vec<(String, Option<String>)> {
        doc.blocks.iter().filter_map(|b| match &b.kind { BlockKind::Image { src, caption, .. } => Some((src.clone(), caption.clone())), _ => None }).collect()
    }

    #[test]
    fn caption_paragraph_after_image_only_paragraph_attaches_to_the_image() {
        let body = r#"<text:p text:style-name="Standard"><draw:frame svg:width="10mm" svg:height="5mm"><draw:image xlink:href="Pictures/pixel.png"/></draw:frame></text:p><text:p text:style-name="Caption">图 1：总览</text:p><text:p text:style-name="Standard"></text:p><text:p text:style-name="Standard">正文</text:p>"#;
        let doc = import(&odt_package(&content("", body), &cover_styles())).unwrap();
        assert_eq!(images(&doc).iter().map(|i| i.1.as_deref()).collect::<Vec<_>>(), vec![Some("图 1：总览")], "{:?}", doc.blocks);
        let kinds: Vec<_> = doc.blocks.iter().map(|b| (matches!(b.kind, BlockKind::Image { .. }), b.text.text.as_str())).collect();
        // No empty block left where the picture was; the source's own empty paragraph stays.
        assert_eq!(kinds, vec![(true, ""), (false, ""), (false, "正文")]);
    }

    #[test]
    fn corrupt_preferred_bitmap_falls_back_to_the_next_candidate() {
        let body = r#"<text:p text:style-name="Standard"><draw:frame svg:width="10mm" svg:height="5mm"><draw:image xlink:href="Pictures/broken.png"/><draw:image xlink:href="Pictures/pixel.png"/></draw:frame>后文</text:p>"#;
        let doc = import(&odt_package(&content("", body), &cover_styles())).unwrap();
        let found = images(&doc);
        assert_eq!(found.len(), 1, "{:?}", doc.blocks);
        let data = found[0].0.strip_prefix("data:image/png;base64,").unwrap();
        assert_eq!(base64::engine::general_purpose::STANDARD.decode(data).unwrap(), png(), "the decodable fallback wins");
        // A lone candidate is still taken on its signature: nothing better to fall back to.
        let body = r#"<text:p><draw:frame><draw:image xlink:href="Pictures/broken.png"/></draw:frame>后文</text:p>"#;
        assert_eq!(images(&import(&odt_package(&content("", body), &cover_styles())).unwrap()).len(), 1);
    }

    #[test]
    fn cover_backgrounds_come_only_from_master_pages_in_use() {
        let body = r#"<text:p text:style-name="Standard">正文</text:p>"#;
        let doc = import(&odt_package(&content("", body), &cover_styles())).unwrap();
        assert!(images(&doc).is_empty(), "an unused Cover master must not add its artwork: {:?}", doc.blocks);
        let auto = r#"<style:style style:name="P1" style:family="paragraph" style:parent-style-name="Standard" style:master-page-name="Cover"/>"#;
        let body = r#"<text:p text:style-name="P1">封面</text:p><text:p text:style-name="Standard">正文</text:p>"#;
        let doc = import(&odt_package(&content(auto, body), &cover_styles())).unwrap();
        assert_eq!(images(&doc).len(), 1, "the Cover master the first paragraph opens: {:?}", doc.blocks);
        assert!(matches!(doc.blocks[0].kind, BlockKind::Image { .. }));
    }
}
