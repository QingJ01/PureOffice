//! .docx (OOXML) → [`Document`] + [`PageSetup`]: the reverse of `docx::export`
//! (plan §4.4). Reads the zip with `zip`, the XML through the same tiny-DOM
//! shape as `docxml`, and maps pStyle/numbering/tables/drawings/fields back
//! onto the block model.

use crate::model::*;
use crate::page::{HeaderFooter, Margins, PageSetup, Paper, px_to_mm, twips_to_px};
use anyhow::Result;
use quick_xml::Reader;
use quick_xml::events::Event;
use rustc_hash::FxHashMap;

/// 导入 Word 设置.
#[derive(Default)]
pub struct ImportOptions<'a> {
    /// The library's root directory (Store::root_dir): embedded media is
    /// written under `<root>/assets` and the block's `src` becomes the
    /// `assets/<name>` path the exporter understands. None keeps the media
    /// name without writing a file (image block still points at it).
    pub library_root: Option<&'a std::path::Path>,
}

/// An imported document plus its page setup (for `Meta.page`), and what
/// couldn't be carried over.
pub struct ImportDocx {
    pub doc: Document,
    pub page: PageSetup,
    /// Embedded media that could not be written under the library.
    pub missing: usize,
    pub warnings: Vec<String>,
    /// 分节符 raw `w:sectPr` XML for every section before the last (our model
    /// keeps one PageSetup; these are preserved so nothing is silently lost).
    pub extra_sections: Vec<String>,
}

#[derive(Debug)]
pub enum ImportError {
    /// Not a zip / not a .docx at all.
    NotDocx,
    /// A package part is malformed XML (message says which).
    Malformed(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::NotDocx => write!(f, "不是有效的 Word (.docx) 文件"),
            ImportError::Malformed(e) => write!(f, "Word 文件内容损坏: {e}"),
        }
    }
}

impl std::error::Error for ImportError {}

pub fn import(bytes: &[u8], opts: &ImportOptions) -> Result<ImportDocx, ImportError> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| ImportError::NotDocx)?;
    let read = |z: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>, name: &str| -> Option<String> {
        let mut f = z.by_name(name).ok()?;
        let mut s = String::new();
        std::io::Read::read_to_string(&mut f, &mut s).ok()?;
        Some(s)
    };
    let doc_xml = read(&mut z, "word/document.xml").ok_or(ImportError::NotDocx)?;
    let styles_xml = read(&mut z, "word/styles.xml").unwrap_or_default();
    let numbering_xml = read(&mut z, "word/numbering.xml").unwrap_or_default();
    let rels_xml = read(&mut z, "word/_rels/document.xml.rels").unwrap_or_default();
    let core_xml = read(&mut z, "docProps/core.xml").unwrap_or_default();
    let comments_xml = read(&mut z, "word/comments.xml").unwrap_or_default();
    let footnotes_xml = read(&mut z, "word/footnotes.xml").unwrap_or_default();
    let endnotes_xml = read(&mut z, "word/endnotes.xml").unwrap_or_default();
    let settings_xml = read(&mut z, "word/settings.xml").unwrap_or_default();
    // Embedded media by their rel target (`media/image1.png`).
    let mut media: FxHashMap<String, Vec<u8>> = FxHashMap::default();
    for name in z.file_names().filter_map(|n| n.ok().map(|c| c.into_owned())).collect::<Vec<_>>() {
        if let Some(stripped) = name.strip_prefix("word/") {
            let mut f = z.by_name(&name).map_err(|_| ImportError::Malformed(name.clone()))?;
            let mut b = vec![];
            if std::io::Read::read_to_end(&mut f, &mut b).is_ok() {
                media.insert(stripped.to_string(), b);
            }
        }
    }
    let mut imp = Imp {
        rels: rels(&rels_xml),
        styles: styles(&styles_xml),
        numbering: numbering(&numbering_xml).0,
        style_nums: numbering(&numbering_xml).1,
        media,
        comments: comments(&comments_xml),
        footnotes: notes(&footnotes_xml),
        endnotes: notes(&endnotes_xml),
        even_odd: even_odd(&settings_xml),
        last_even_header: None,
        last_even_footer: None,
        extra_sections: vec![],
        noted_foot: false,
        open_comments: vec![],
        tracked: false,
        seen_nums: FxHashMap::default(),
        counters: FxHashMap::default(),
        counters_seen: FxHashMap::default(),
        warnings: vec![],
        missing: 0,
        opts,
    };
    let document = parse_dom(&doc_xml).map_err(|e| ImportError::Malformed(format!("word/document.xml: {e}")))?;
    let body = document.iter().find_map(|n| n.el()).and_then(|d| d.el("w:body")).cloned().unwrap_or_default();
    // First pass: body → flat items (paragraphs carry their style info).
    let mut items: Vec<Item> = vec![];
    let mut page = PageSetup::default();
    for n in &body.children {
        let Node::El(el) = n else { continue };
        match el.name.as_str() {
            "w:p" => {
                // A section break lives in this paragraph's pPr: every
                // section before the last is preserved raw (single-PageSetup
                // model), the last one's `sectPr` produces `page`.
                if let Some(sp) = el.el("w:pPr").and_then(|p| p.el("w:sectPr")) {
                    imp.extra_sections.push(serialize_el(sp));
                    page = imp.sect_pr(sp, &mut z);
                }
                items.push(Item::Para(imp.para(el)));
            }
            "w:tbl" => items.push(Item::Table(imp.table(el))),
            "w:sdt" => {
                if el.find("w:docPartGallery").is_some_and(|g| g.val() == "Table of Contents") {
                    imp.warnings.push("目录字段未导入；重新导出可再生成".into());
                } else if let Some(c) = el.find("w:sdtContent") {
                    for n in &c.children {
                        let Node::El(e) = n else { continue };
                        match e.name.as_str() {
                            "w:p" => items.push(Item::Para(imp.para(e))),
                            "w:tbl" => items.push(Item::Table(imp.table(e))),
                            _ => {}
                        }
                    }
                }
            }
            "w:sectPr" => page = imp.sect_pr(el, &mut z),
            _ => {}
        }
    }
    // Second pass: assemble items into blocks (quote/code runs, captions,
    // todo markers, heading numbers, list nesting).
    let mut doc = assemble(&mut imp, items);
    page.even_odd = imp.even_odd;
    if !imp.extra_sections.is_empty() {
        imp.warnings.push(format!("文档含 {} 个更早的分节，仅采用最后一节的页面设置（分节定义已保留在 extra_sections）", imp.extra_sections.len()));
    }
    let extra_sections = std::mem::take(&mut imp.extra_sections);
    doc.comments = std::mem::take(&mut imp.comments).into_values().collect();
    doc.comments.sort_by_key(|c| c.id.parse::<u32>().unwrap_or(u32::MAX));
    if doc.title.text.trim().is_empty()
        && let Some(t) = parse_dom(&core_xml).ok().and_then(|n| n.iter().find_map(Node::el).and_then(|e| e.el("dc:title")).map(|e| e.text_all()))
        && !t.trim().is_empty()
    {
        doc.title = RichText::plain(t.trim());
    }
    if doc.blocks.is_empty() {
        doc.blocks.push(Block::text(""));
    }
    Ok(ImportDocx { doc, page, missing: imp.missing, warnings: imp.warnings, extra_sections })
}

// ---------- tiny DOM (same shape as docxml's) ----------

#[derive(Clone, Debug)]
pub(crate) enum Node {
    El(El),
    Text(String),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct El {
    pub(crate) name: String,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) children: Vec<Node>,
}

impl El {
    pub(crate) fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }
    /// `w:val` attribute value.
    fn val(&self) -> &str {
        self.attr("w:val").unwrap_or_default()
    }
    /// Present and not a "0"/"false"/"none" style off.
    fn on(&self) -> bool {
        !matches!(self.val(), "0" | "false" | "off" | "none")
    }
    pub(crate) fn el(&self, name: &str) -> Option<&El> {
        self.children.iter().find_map(|n| match n { Node::El(e) if e.name == name => Some(e), _ => None })
    }
    pub(crate) fn els(&self, name: &'static str) -> impl Iterator<Item = &El> {
        self.children.iter().filter_map(move |n| match n { Node::El(e) if e.name == name => Some(e), _ => None })
    }
    /// First descendant (depth-first) with this name.
    pub(crate) fn find(&self, name: &str) -> Option<&El> {
        for n in &self.children {
            if let Node::El(e) = n {
                if e.name == name {
                    return Some(e);
                }
                if let Some(f) = e.find(name) {
                    return Some(f);
                }
            }
        }
        None
    }
    /// All text of this subtree.
    pub(crate) fn text_all(&self) -> String {
        let mut s = String::new();
        for n in &self.children {
            match n {
                Node::Text(t) => s.push_str(t),
                Node::El(e) => s.push_str(&e.text_all()),
            }
        }
        s
    }
}

impl Node {
    pub(crate) fn el(&self) -> Option<&El> {
        match self { Node::El(e) => Some(e), _ => None }
    }
}

pub(crate) fn parse_dom(xml: &str) -> Result<Vec<Node>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<El> = vec![El { name: "#root".into(), ..Default::default() }];
    loop {
        match reader.read_event()? {
            Event::Start(e) => stack.push(El { name: name_of(e.name().as_ref()), attrs: attrs_of(&e)?, children: vec![] }),
            Event::Empty(e) => stack.last_mut().unwrap().children.push(Node::El(El { name: name_of(e.name().as_ref()), attrs: attrs_of(&e)?, children: vec![] })),
            Event::End(_) => {
                let el = stack.pop().ok_or_else(|| anyhow::anyhow!("unbalanced xml"))?;
                stack.last_mut().ok_or_else(|| anyhow::anyhow!("unbalanced xml"))?.children.push(Node::El(el));
            }
            Event::Text(t) => stack.last_mut().unwrap().children.push(Node::Text(t.unescape()?.into_owned())),
            Event::CData(t) => stack.last_mut().unwrap().children.push(Node::Text(String::from_utf8_lossy(&t.into_inner()).into_owned())),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(stack.pop().unwrap_or_default().children)
}

fn name_of(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn attrs_of(e: &quick_xml::events::BytesStart) -> Result<Vec<(String, String)>> {
    let mut out = vec![];
    for a in e.attributes() {
        let a = a?;
        out.push((name_of(a.key.as_ref()), a.unescape_value()?.into_owned()));
    }
    Ok(out)
}

// ---------- package parts ----------

/// rId → (target, external).
fn rels(xml: &str) -> FxHashMap<String, (String, bool)> {
    let mut out = FxHashMap::default();
    let Ok(dom) = parse_dom(xml) else { return out };
    let Some(root) = dom.iter().find_map(Node::el) else { return out };
    for r in root.els("Relationship") {
        if let (Some(id), Some(target)) = (r.attr("Id"), r.attr("Target")) {
            out.insert(id.to_string(), (target.to_string(), r.attr("TargetMode") == Some("External")));
        }
    }
    out
}

struct StyleInfo {
    /// Lowercase `w:name` (empty when absent).
    name: String,
    /// The style's own list: (numId, ilvl).
    num: Option<(u32, u32)>,
}

/// styleId → name + style-level numbering.
fn styles(xml: &str) -> FxHashMap<String, StyleInfo> {
    let mut out = FxHashMap::default();
    let Ok(dom) = parse_dom(xml) else { return out };
    let Some(root) = dom.iter().find_map(Node::el) else { return out };
    for s in root.els("w:style") {
        let Some(id) = s.attr("w:styleId") else { continue };
        let name = s.el("w:name").map(|n| n.val().to_lowercase()).unwrap_or_default();
        // "List Bullet"/"List Number" list-ness lives on the style, not the paragraph.
        let num = s.el("w:pPr").and_then(|p| p.el("w:numPr")).and_then(|np| {
            let id: u32 = np.el("w:numId").and_then(|e| e.val().parse().ok())?;
            let ilvl: u32 = np.el("w:ilvl").and_then(|e| e.val().parse().ok()).unwrap_or(0);
            (id != 0).then_some((id, ilvl))
        });
        out.insert(id.to_string(), StyleInfo { name, num });
    }
    out
}

/// Per-level numbering definition.
struct Lvl {
    fmt: String,
    /// `w:lvlText` — "%1.%2." composes higher counters; "%1." is the own one.
    text: String,
    start: u32,
}

/// What numbering.xml gives us about one numId.
#[derive(Default)]
struct Numbering {
    /// Ordered (numbered) vs bullets — the flat `Ordered`/`Bullet` decision.
    ordered: bool,
    /// ilvl → level definition (fmt/lvlText/start after overrides).
    lvls: FxHashMap<u32, Lvl>,
    /// ilvl → explicit start (kept for the Ordered seq path).
    starts: FxHashMap<u32, u32>,
}

fn numbering(xml: &str) -> (FxHashMap<u32, Numbering>, FxHashMap<String, (u32, u32)>) {
    let mut out: FxHashMap<u32, Numbering> = FxHashMap::default();
    // abstractNum's `w:pStyle` link: Heading1 ↔ numId+ilvl without a
    // style-level numPr (Word's other way of numbering headings).
    let mut style_link: FxHashMap<String, (u32, u32)> = FxHashMap::default();
    let Ok(dom) = parse_dom(xml) else { return (out, style_link) };
    let Some(root) = dom.iter().find_map(Node::el) else { return (out, style_link) };
    // abstractNumId → (ilvl → Lvl, pStyle → ilvl)
    let mut abs: FxHashMap<u32, (FxHashMap<u32, Lvl>, Vec<(String, u32)>)> = FxHashMap::default();
    for a in root.els("w:abstractNum") {
        let Some(id) = a.attr("w:abstractNumId").and_then(|v| v.parse().ok()) else { continue };
        let mut lvls = FxHashMap::default();
        let mut pstyles = vec![];
        for l in a.els("w:lvl") {
            let ilvl: u32 = l.attr("w:ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
            let fmt = l.el("w:numFmt").map(|e| e.val()).unwrap_or("decimal").to_string();
            let text = l.el("w:lvlText").map(|e| e.val().to_string()).unwrap_or_default();
            let start: u32 = l.el("w:start").and_then(|e| e.val().parse().ok()).unwrap_or(1);
            if let Some(ps) = l.el("w:pStyle").map(|e| e.val().to_string()) {
                pstyles.push((ps, ilvl));
            }
            lvls.insert(ilvl, Lvl { fmt, text, start });
        }
        abs.insert(id, (lvls, pstyles));
    }
    for n in root.els("w:num") {
        let (Some(id), Some(abs_id)) = (n.attr("w:numId").and_then(|v| v.parse::<u32>().ok()), n.el("w:abstractNumId").and_then(|e| e.val().parse::<u32>().ok())) else { continue };
        let Some((lvls, pstyles)) = abs.get(&abs_id) else { continue };
        let ordered = lvls.values().all(|l| l.fmt != "bullet" && !l.text.chars().all(|c| "•◦▪●○■-–".contains(c)));
        let mut starts: FxHashMap<u32, u32> = lvls.iter().map(|(i, l)| (*i, l.start)).collect();
        for o in n.els("w:lvlOverride") {
            let ilvl: u32 = o.attr("w:ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
            if let Some(v) = o.el("w:startOverride").and_then(|e| e.val().parse().ok()) {
                starts.insert(ilvl, v);
            }
        }
        let lvls = lvls.iter().map(|(i, l)| (*i, Lvl { fmt: l.fmt.clone(), text: l.text.clone(), start: *starts.get(i).unwrap_or(&l.start) })).collect();
        for (ps, il) in pstyles {
            style_link.insert(ps.clone(), (id, *il));
        }
        out.insert(id, Numbering { ordered, lvls, starts });
    }
    (out, style_link)
}

/// w:id → 批注 entry (author/date/text). `w:id` strings are the anchor ids.
fn comments(xml: &str) -> FxHashMap<String, Comment> {
    let mut out = FxHashMap::default();
    let Ok(dom) = parse_dom(xml) else { return out };
    let Some(root) = dom.iter().find_map(Node::el) else { return out };
    for c in root.els("w:comment") {
        let Some(id) = c.attr("w:id") else { continue };
        let mut text = c.text_all().trim().to_string();
        let resolved = text.starts_with("【已解决】");
        if resolved {
            text = text.trim_start_matches("【已解决】").trim_start().to_string();
        }
        let date = c.attr("w:date").and_then(iso_date).unwrap_or_else(|| c.attr("w:date").unwrap_or_default().to_string());
        out.insert(id.to_string(), Comment {
            id: id.to_string(),
            author: c.attr("w:author").unwrap_or_default().to_string(),
            date,
            text,
            resolved,
        });
    }
    out
}

/// `2026-11-08T19:00:00Z` → `2026-11-08` (Comment::date is the display form).
fn iso_date(s: &str) -> Option<String> {
    s.get(..10).map(str::to_string)
}

/// footnotes.xml / endnotes.xml → w:id → raw inline `<footnote id="…">w:p…</footnote>`
/// (body paragraphs verbatim so the export can write them back unchanged).
/// Separator/continuationSeparator/notice entries are skipped — Word gives
/// them negative ids and they aren't real notes.
fn notes(xml: &str) -> FxHashMap<String, String> {
    let mut out = FxHashMap::default();
    let Ok(dom) = parse_dom(xml) else { return out };
    let Some(root) = dom.iter().find_map(Node::el) else { return out };
    for f in root.children.iter().filter_map(Node::el) {
        if !matches!(f.name.as_str(), "w:footnote" | "w:endnote") || f.attr("w:type").is_some() {
            continue;
        }
        let Some(id) = f.attr("w:id") else { continue };
        let mut body = String::new();
        for c in f.els("w:p") {
            body.push_str(&serialize_el(c));
        }
        let tag = f.name.strip_prefix("w:").unwrap();
        out.insert(id.to_string(), format!("<{tag} id=\"{id}\">{body}</{tag}>"));
    }
    out
}

/// `w:evenAndOddHeaders` present in settings.xml?
fn even_odd(xml: &str) -> bool {
    let Ok(dom) = parse_dom(xml) else { return false };
    let Some(root) = dom.iter().find_map(Node::el) else { return false };
    root.els("w:evenAndOddHeaders").any(|e| e.on())
}

/// An `El` back to XML — same escape rules the parser accepts.
fn serialize_el(e: &El) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let mut out = String::new();
    out.push('<');
    out.push_str(&e.name);
    for (k, v) in &e.attrs {
        out.push_str(&format!(" {k}=\"{}\"", esc(v)));
    }
    out.push('>');
    for c in &e.children {
        match c {
            Node::Text(t) => out.push_str(&esc(t)),
            Node::El(e) => out.push_str(&serialize_el(e)),
        }
    }
    out.push_str(&format!("</{}>", e.name));
    out
}

/// ilvl 0-8 → "1", "一", "a", "i", … (numFmt the export writes and Word uses).
fn num_format(fmt: &str, n: u32) -> String {
    match fmt {
        "upperRoman" => to_roman(n, true),
        "lowerRoman" => to_roman(n, false),
        "upperLetter" => to_letter(n, b'A'),
        "lowerLetter" => to_letter(n, b'a'),
        "decimalZero" => format!("{:02}", n),
        "chineseCounting" | "chineseCountingThousand" | "ideographDigital" => chinese(n),
        "none" | "bullet" => String::new(),
        _ => n.to_string(),
    }
}

fn to_roman(mut n: u32, upper: bool) -> String {
    const T: &[(u32, &str)] = &[(1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I")];
    let mut s = String::new();
    for &(v, sym) in T {
        while n >= v {
            s.push_str(sym);
            n -= v;
        }
    }
    if upper { s } else { s.to_lowercase() }
}

fn to_letter(n: u32, base: u8) -> String {
    // a..z, aa..az, ba… (1-based)
    let mut n = n;
    let mut s = vec![];
    while n > 0 {
        n -= 1;
        s.insert(0, (base + (n % 26) as u8) as char);
        n /= 26;
    }
    s.into_iter().collect()
}

fn chinese(mut n: u32) -> String {
    const D: &[char] = &['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    const U: &[&str] = &["", "十", "百", "千", "万"];
    let mut digits = vec![];
    while n > 0 {
        digits.push((n % 10) as usize);
        n /= 10;
    }
    let mut s = String::new();
    let mut pending_zero = false;
    for (i, &d) in digits.iter().enumerate().rev() {
        if d == 0 {
            pending_zero = !s.is_empty();
            continue;
        }
        if pending_zero {
            s.push('零');
            pending_zero = false;
        }
        // 十X / 二十X / X十 (一十 omitted for 10-19 the way Word does)
        if !(d == 1 && i == 1 && digits.len() == 2) {
            s.push(D[d]);
        }
        s.push_str(U[i.min(4)]);
    }
    if s.is_empty() { s.push('零'); }
    s
}

// ---------- items of the body stream ----------

struct Para {
    text: RichText,
    style: Option<String>,
    /// (numId, ilvl) for list items.
    num: Option<(u32, u32)>,
    /// `w:outlineLvl` on the paragraph itself (heading level - 1).
    outline: Option<u8>,
    align: Align,
    bg: Option<ColorName>,
    /// A paragraph border-bottom (our Divider export).
    divider: bool,
    /// Multilevel label was baked into `text`: heading numbers are fixed,
    /// `seq_auto` must not regenerate them.
    baked: bool,
    /// Contains a page break run.
    page_break: bool,
    /// Runs carried an image (drawing); emitted as its own block.
    images: Vec<ImageSpec>,
}

impl Default for Para {
    fn default() -> Self {
        Para { text: RichText::default(), style: None, num: None, outline: None, align: Align::Left, bg: None, divider: false, baked: false, page_break: false, images: vec![] }
    }
}

struct ImageSpec {
    /// rId target (`media/…`) or an external URL.
    src: String,
    external: bool,
    cx: u32,
    cy: u32,
    crop: Option<[f32; 4]>,
}

enum Item {
    Para(Para),
    /// Already assembled (table / grid / callout).
    Table(Block),
}

enum Seg {
    T(String, Marks),
    Img(ImageSpec),
    /// A `w:br w:type="page"` inside the paragraph.
    PageBreak,
}

struct Imp<'a> {
    rels: FxHashMap<String, (String, bool)>,
    /// styleId → name + style-level numbering.
    styles: FxHashMap<String, StyleInfo>,
    /// numId → level definitions.
    numbering: FxHashMap<u32, Numbering>,
    /// abstractNum `w:pStyle` link: styleId → (numId, ilvl).
    style_nums: FxHashMap<String, (u32, u32)>,
    /// media target → bytes pulled out of the zip.
    media: FxHashMap<String, Vec<u8>>,
    /// w:id → 批注 (from comments.xml); the anchor marks quote this id.
    comments: FxHashMap<String, Comment>,
    /// w:id → raw `<footnote>` / `<endnote>` inline XML (body `w:p`s verbatim).
    footnotes: FxHashMap<String, String>,
    endnotes: FxHashMap<String, String>,
    /// `w:evenAndOddHeaders` in settings.xml.
    even_odd: bool,
    /// Last seen even-page parts: Word's sectPr inherits missing
    /// header/footer references from the previous section.
    last_even_header: Option<HeaderFooter>,
    last_even_footer: Option<HeaderFooter>,
    /// Raw sectPr XML of sections before the last (single-PageSetup model).
    extra_sections: Vec<String>,
    /// Footnote/endnote import was reported once.
    noted_foot: bool,
    /// comment ids whose range is currently open (inside the walk).
    open_comments: Vec<String>,
    /// w:ins/w:del seen — one warning covers both.
    tracked: bool,
    /// numIds already given `seq`: continuation items get `seq: None`.
    seen_nums: FxHashMap<u32, ()>,
    /// Multilevel counter state: numId → [counters; 9] and which are live.
    counters: FxHashMap<u32, [u32; 9]>,
    counters_seen: FxHashMap<u32, [bool; 9]>,
    warnings: Vec<String>,
    missing: usize,
    opts: &'a ImportOptions<'a>,
}

impl Imp<'_> {
    // ---------- paragraph ----------

    fn para(&mut self, p: &El) -> Para {
        let mut out = Para::default();
        if let Some(ppr) = p.el("w:pPr") {
            if let Some(s) = ppr.el("w:pStyle") {
                out.style = Some(s.val().to_string());
            }
            if let Some(np) = ppr.el("w:numPr") {
                let num = np.el("w:numId").and_then(|e| e.val().parse().ok()).filter(|n| *n != 0);
                let ilvl = np.el("w:ilvl").and_then(|e| e.val().parse().ok()).unwrap_or(0);
                if let Some(num) = num {
                    out.num = Some((num, ilvl));
                }
            }
            // Style-level list (List Bullet / List Number) or a heading
            // numbered through its style's abstractNum pStyle link.
            if out.num.is_none()
                && let Some(n) = out.style.as_deref().and_then(|s| self.styles.get(s).and_then(|s| s.num).or_else(|| self.style_nums.get(s).copied()))
            {
                out.num = Some(n);
            }
            out.outline = ppr.el("w:outlineLvl").and_then(|e| e.val().parse().ok());
            if let Some(shd) = ppr.el("w:shd") {
                out.bg = shd.attr("w:fill").and_then(bg_name);
            }
            out.align = match ppr.el("w:jc").map(|e| e.val()) {
                Some("center") => Align::Center,
                Some("right") => Align::Right,
                _ => Align::Left,
            };
            out.divider = ppr.el("w:pBdr").is_some_and(|b| b.el("w:bottom").is_some_and(|b| !matches!(b.attr("w:val"), Some("none" | "nil"))));
        }
        let mut segs: Vec<Seg> = vec![];
        let mut fld: Option<Field> = None;
        self.walk(&p.children, None, &mut segs, &mut fld);
        for s in segs {
            match s {
                Seg::T(t, m) => out.text.push(&t, m),
                Seg::Img(i) => out.images.push(i),
                Seg::PageBreak => out.page_break = true,
            }
        }
        // Multilevel numbering (headings "1.1", composed lvlText): bake the
        // label into the text like the export does — it stops being a List.
        if let Some((num, ilvl)) = out.num
            && let Some(label) = self.multilevel_label(&out, num, ilvl as usize)
        {
            let mut text = RichText::plain(format!("{label} "));
            text.append(&out.text);
            out.text = text;
            out.num = None;
            out.baked = true;
        }
        out
    }

    /// A multilevel label for `p` if it needs baking, else None. Two shapes
    /// bake: a heading's numbering (Word's 标题 1/2/3 counters, style or
    /// direct numPr) and any level whose lvlText composes higher counters
    /// (`%1.%2.` at ilvl ≥ 1). Flat single-level `%k.` stays a List block.
    fn multilevel_label(&mut self, p: &Para, num: u32, ilvl: usize) -> Option<String> {
        let n = self.numbering.get(&num)?;
        let heading = p.outline.is_some()
            || p.style.as_deref().is_some_and(|sid| {
                let probe = |s: &str| s.to_ascii_lowercase().trim_start_matches(|c: char| !c.is_ascii_alphanumeric()).to_string();
                let id = probe(sid);
                let name = self.styles.get(sid).map(|i| probe(&i.name)).unwrap_or_default();
                ["heading", "标题"].iter().any(|p| id.starts_with(p) || name.starts_with(p))
            });
        let level_text = n.lvls.get(&(ilvl as u32)).map(|l| l.text.as_str()).unwrap_or_default();
        let composes = (1..=8).any(|k| {
            let needle = format!("%{k}");
            k != ilvl + 1 && level_text.contains(&needle)
        });
        if !heading && !composes {
            return None;
        }
        if ilvl > 8 {
            return None;
        }
        // Bump this level's counter (first use = its start) and reset deeper.
        let ctr = self.counters.entry(num).or_insert_with(|| {
            let mut c = [0u32; 9];
            if let Some(n) = self.numbering.get(&num) {
                for (i, l) in &n.lvls {
                    c[*i as usize] = l.start;
                }
            }
            c
        });
        let seen = self.counters_seen.entry(num).or_insert([false; 9]);
        if seen[ilvl] {
            ctr[ilvl] = ctr[ilvl].saturating_add(1);
        } else {
            seen[ilvl] = true;
        }
        for i in (ilvl + 1)..9 {
            ctr[i] = self.numbering.get(&num).and_then(|n| n.lvls.get(&(i as u32))).map(|l| l.start).unwrap_or(1);
            seen[i] = false;
        }
        // Render lvlText with %k → formatted counter (or the level's start
        // when that ancestor hasn't bumped yet).
        let mut label = level_text.to_string();
        if label.is_empty() {
            label = format!("%{}.", ilvl + 1);
        }
        for k in (1..=9u32).rev() {
            let needle = format!("%{k}");
            if !label.contains(&needle) {
                continue;
            }
            let (i, ctr, seen) = ((k - 1) as usize, self.counters.get(&num).copied().unwrap_or([0; 9]), self.counters_seen.get(&num).copied().unwrap_or([false; 9]));
            let n2 = if seen[i] { ctr[i] } else { n.lvls.get(&k).map(|l| l.start).unwrap_or(1) };
            let fmt = n.lvls.get(&k).map(|l| l.fmt.as_str()).unwrap_or("decimal");
            label = label.replace(&needle, &num_format(fmt, n2));
        }
        Some(label)
    }

    /// Runs under a node list; `link` is the enclosing w:hyperlink's URL.
    /// `fld` carries an in-flight complex field across sibling runs.
    fn walk(&mut self, nodes: &[Node], link: Option<&str>, out: &mut Vec<Seg>, fld: &mut Option<Field>) {
        for n in nodes {
            let Node::El(e) = n else { continue };
            match e.name.as_str() {
                "w:r" => self.run(e, link, out, fld),
                "w:hyperlink" => {
                    let url = e.attr("r:id").and_then(|id| self.rels.get(id).map(|(t, _)| t.clone())).filter(|u| crate::paste::link_ok(u));
                    self.walk(&e.children, url.as_deref().or(link), out, fld);
                }
                // Inline-level containers: dive in. w:ins content is kept as
                // plain text; w:del's delText is kept with strike marks (raw
                // preserve — nothing is dropped, but we don't model tracking).
                "w:ins" => {
                    self.note_tracked("w:ins");
                    self.walk(&e.children, link, out, fld);
                }
                "w:del" => {
                    self.note_tracked("w:del");
                    self.walk(&e.children, link, out, fld);
                }
                "w:smartTag" | "w:proofErr" | "w:customXml" | "w:bookmarkStart" => self.walk(&e.children, link, out, fld),
                "w:commentRangeStart" => {
                    if let Some(id) = e.attr("w:id")
                        && self.comments.contains_key(id)
                    {
                        self.open_comments.push(id.to_string());
                    }
                }
                "w:commentRangeEnd" => {
                    if let Some(id) = e.attr("w:id") {
                        self.open_comments.retain(|c| c != id);
                    }
                }
                "w:sdt" => {
                    if let Some(c) = e.el("w:sdtContent") {
                        self.walk(&c.children, link, out, fld);
                    }
                }
                "w:fldSimple" => match field_op(e.attr("w:instr").unwrap_or_default()) {
                    FieldOp::Page => out.push(seg("{page}", link)),
                    FieldOp::NumPages => out.push(seg("{total}", link)),
                    FieldOp::Keep => self.walk(&e.children, link, out, fld),
                    FieldOp::Drop => {}
                },
                "m:oMath" | "m:oMathPara" => {
                    let mut m = marks_of(None, link);
                    // OMML → LaTeX; falls back to the raw text when nothing
                    // recognisable is inside.
                    let latex = crate::docx::omml::omml_to_latex_el(e);
                    let src = if latex.is_empty() { e.text_all() } else { latex };
                    m.inline = Some(crate::docxml::to_inline(InlineKind::Equation(src)));
                    out.push(Seg::T("\u{fffc}".into(), m));
                }
                _ => {}
            }
        }
    }

    /// One warning for any footnote/endnote seen (raw-preserve import).
    fn note_foot(&mut self) {
        if !self.noted_foot {
            self.noted_foot = true;
            self.warnings.push("脚注/尾注以内联对象保留：正文原样随包往返，应用内暂无专属 UI".into());
        }
    }

    /// One warning for any w:ins/w:del seen (raw-preserve import).
    fn note_tracked(&mut self, what: &str) {
        if !self.tracked {
            self.tracked = true;
            self.warnings.push(format!("修订痕迹({what})已按保留导入：插入为正文、删除为删除线，未建模跟踪"));
        }
    }

    /// One `w:r`: marks from rPr, then its content children.
    fn run(&mut self, r: &El, link: Option<&str>, out: &mut Vec<Seg>, fld: &mut Option<Field>) {
        let mut m = marks_of(r.el("w:rPr"), link);
        // Inside a w:del the text is deleted content — strike it so the
        // review trail reads; comment anchors tag every covered run.
        if r.find("w:delText").is_some() {
            m.strike = true;
        }
        if let Some(id) = self.open_comments.first() {
            m.comment = Some(id.clone());
        }
        for n in &r.children {
            let Node::El(c) = n else { continue };
            match c.name.as_str() {
                "w:footnoteReference" | "w:endnoteReference" => {
                    let tag = if c.name == "w:footnoteReference" { "footnote" } else { "endnote" };
                    let id = c.attr("w:id").unwrap_or_default();
                    let body = if tag == "footnote" { self.footnotes.get(id).cloned() } else { self.endnotes.get(id).cloned() };
                    if let Some(xml) = body {
                        self.note_foot();
                        let mut m2 = m.clone();
                        m2.vert = Some(Vert::Superscript);
                        m2.inline = Some(Inline { kind: InlineKind::Other { tag: tag.into() }, xml });
                        out.push(Seg::T("\u{fffc}".into(), m2));
                    }
                }
                "w:t" | "w:delText" => {
                    // Before `separate` a complex field emits no text.
                    if fld.as_ref().is_some_and(|f| !f.cached) {
                        continue;
                    }
                    let t = c.text_all();
                    if !t.is_empty() {
                        out.push(Seg::T(t, m.clone()));
                    }
                }
                "w:tab" => out.push(seg("\t", link)),
                "w:br" => {
                    if c.attr("w:type") == Some("page") {
                        out.push(Seg::PageBreak);
                    } else {
                        out.push(seg("\n", link));
                    }
                }
                "w:cr" => out.push(seg("\n", link)),
                "w:softHyphen" => out.push(seg("\u{ad}", link)),
                "w:noBreakHyphen" => out.push(seg("-", link)),
                "w:drawing" => {
                    if let Some(img) = self.drawing(c) {
                        out.push(Seg::Img(img));
                    }
                }
                "w:pict" => {
                    if let Some(img) = self.pict(c) {
                        out.push(Seg::Img(img));
                    }
                }
                "w:instrText" => {
                    if let Some(f) = fld.as_mut() {
                        f.instr.push_str(&c.text_all());
                    }
                }
                "w:fldChar" => match c.attr("w:fldCharType") {
                    Some("begin") => {
                        if fld.is_none() {
                            *fld = Some(Field { instr: String::new(), cached: false, segs: out.len() });
                        }
                    }
                    Some("separate") => {
                        if let Some(f) = fld.as_mut() {
                            f.cached = true;
                        }
                    }
                    Some("end") => {
                        if let Some(f) = fld.take() {
                            match field_op(&f.instr) {
                                FieldOp::Page => {
                                    out.truncate(f.segs);
                                    out.push(seg("{page}", link));
                                }
                                FieldOp::NumPages => {
                                    out.truncate(f.segs);
                                    out.push(seg("{total}", link));
                                }
                                // Word's cached result (PAGEREF numbers, …)
                                // stays as plain text.
                                FieldOp::Keep => {}
                                FieldOp::Drop => out.truncate(f.segs),
                            }
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    // ---------- drawing / pict ----------

    fn drawing(&mut self, d: &El) -> Option<ImageSpec> {
        let blip = d.find("a:blip")?;
        let rid = blip.attr("r:embed").or_else(|| blip.attr("r:link"))?;
        let (target, external) = self.rels.get(rid).cloned().unwrap_or_else(|| (rid.to_string(), false));
        let (cx, cy) = d.find("wp:extent").map(|e| (int(e.attr("cx")), int(e.attr("cy")))).unwrap_or((0, 0));
        let crop = d.find("a:srcRect").map(|r| {
            let p = |k: &str| r.attr(k).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 100000.).unwrap_or(0.);
            [p("l"), p("t"), p("r"), p("b")]
        });
        Some(ImageSpec { src: target, external, cx: (cx as u32), cy: (cy as u32), crop })
    }

    fn pict(&mut self, p: &El) -> Option<ImageSpec> {
        let data = p.find("v:imagedata")?;
        let rid = data.attr("r:id")?;
        let (target, external) = self.rels.get(rid).cloned().unwrap_or_else(|| (rid.to_string(), false));
        Some(ImageSpec { src: target, external, cx: 0, cy: 0, crop: None })
    }

    /// An image run → its block; library-local media is written to assets.
    fn image_block(&mut self, i: ImageSpec, caption: Option<String>, align: Align) -> Block {
        let src = if i.external || i.src.starts_with("http://") || i.src.starts_with("https://") {
            i.src.clone()
        } else {
            let name = i.src.rsplit('/').next().unwrap_or("image").replace(['\\', ':'], "_");
            match self.opts.library_root.zip(self.media.get(&i.src)) {
                Some((root, bytes)) => {
                    let unique = format!("{}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8], name);
                    let path = root.join("assets").join(&unique);
                    if std::fs::create_dir_all(path.parent().unwrap_or(root)).is_ok() && std::fs::write(&path, bytes).is_ok() {
                        format!("assets/{unique}")
                    } else {
                        self.missing += 1;
                        self.warnings.push(format!("图片未能写入文档库: {name}"));
                        i.src.clone()
                    }
                }
                None => {
                    self.missing += 1;
                    self.warnings.push(format!("图片未导入: {}", i.src));
                    i.src.clone()
                }
            }
        };
        let (w, h) = (i.cx as f32 / 9525., i.cy as f32 / 9525.);
        let (w, h) = if w > 0. && h > 0. { (Some(w), Some(h)) } else { (None, None) };
        let mut b = Block::new(
            BlockKind::Image { src_kind: "path".into(), src, width: w, height: h, caption, crop: i.crop },
            RichText::default(),
        );
        b.align = align;
        b
    }

    // ---------- table ----------

    fn table(&mut self, t: &El) -> Block {
        let grid: Vec<f32> = t.el("w:tblGrid").map(|g| g.els("w:gridCol").map(|c| int(c.attr("w:w")) as f32 / 15.).collect()).unwrap_or_default();
        let ncols = grid.len().max(1);
        let borderless = t.el("w:tblPr").and_then(|p| p.el("w:tblBorders")).is_some_and(|b| {
            ["top", "left", "bottom", "right"].iter().all(|s| b.el(s).is_some_and(|e| matches!(e.attr("w:val"), Some("none" | "nil"))))
        });
        let trs: Vec<&El> = t.els("w:tr").collect();
        // 1×1 bordered table = our callout export.
        if trs.len() == 1 && ncols == 1 && !borderless
            && let Some(b) = self.callout(trs[0])
        {
            return b;
        }
        // One borderless row with several columns = our 分栏 export.
        if trs.len() == 1 && ncols > 1 && borderless {
            let mut g = Block::new(BlockKind::Grid, RichText::default());
            let total: f32 = grid.iter().sum();
            for (i, tc) in trs[0].els("w:tc").enumerate() {
                let ratio = grid.get(i).copied().unwrap_or(1.) / total.max(1.);
                let mut col = Block::new(BlockKind::Column { ratio }, RichText::default());
                col.children = self.cell_blocks(tc);
                g.children.push(col);
            }
            return g;
        }
        // Real table: fill the grid, honouring gridSpan and vMerge.
        let mut rows: Vec<Vec<TableCell>> = vec![];
        let mut header_rows = 0;
        for (r, tr) in trs.iter().enumerate() {
            let mut row: Vec<TableCell> = vec![];
            let mut col = 0usize;
            for tc in tr.els("w:tc") {
                let tcpr = tc.el("w:tcPr");
                let span: usize = tcpr.and_then(|p| p.el("w:gridSpan")).and_then(|e| e.val().parse().ok()).unwrap_or(1).max(1);
                let vmerge = tcpr.and_then(|p| p.el("w:vMerge")).map(|e| e.attr("w:val") != Some("restart"));
                if vmerge == Some(true) {
                    // Continuation slots: covered, origin's rowspan grows.
                    for _ in 0..span {
                        while row.len() <= col {
                            row.push(TableCell::covered());
                        }
                        if let Some((or, oc)) = rows.iter().enumerate().rev().find_map(|(or, r)| {
                            r.iter().enumerate().find_map(|(oc, c)| (!c.is_covered() && oc <= col && col < oc + c.colspan as usize).then_some((or, oc)))
                        }) {
                            rows[or][oc].rowspan = (r + 1 - or) as u32;
                        }
                        col += 1;
                    }
                    continue;
                }
                while row.len() < col {
                    row.push(TableCell::covered());
                }
                let mut cell = TableCell::empty();
                cell.colspan = span as u32;
                cell.blocks = self.cell_blocks(tc);
                if let Some(tcpr) = tcpr {
                    if let Some(fill) = tcpr.el("w:shd").and_then(|s| s.attr("w:fill")).and_then(bg_name) {
                        cell.bg = Some(fill);
                    }
                    if let Some(color) = tcpr.el("w:tcBorders").and_then(|b| b.el("w:top")).and_then(|e| e.attr("w:color")).and_then(bg_name) {
                        cell.border = Some(color);
                    }
                    cell.valign = tcpr.el("w:vAlign").and_then(|v| match v.val() { "center" => Some("center".into()), "bottom" => Some("bottom".into()), _ => None });
                }
                row.push(cell);
                for _ in 1..span {
                    row.push(TableCell::covered());
                }
                col += span;
            }
            while row.len() < ncols {
                row.push(TableCell::empty());
            }
            rows.push(row);
            if tr.el("w:trPr").is_some_and(|p| p.el("w:tblHeader").is_some()) && r == header_rows {
                header_rows += 1;
            }
        }
        let mut table = Table { col_widths: if grid.is_empty() { vec![Table::DEFAULT_WIDTH; ncols] } else { grid }, header_rows, header_col: false, rows };
        table.repair();
        Block::new(BlockKind::Table(table), RichText::default())
    }

    /// A callout: 1×1 table whose cell carries a background; a leading
    /// one-emoji paragraph becomes the icon.
    fn callout(&mut self, tr: &El) -> Option<Block> {
        let tc = tr.els("w:tc").next()?;
        let tcpr = tc.el("w:tcPr")?;
        let fill = tcpr.el("w:shd").and_then(|s| s.attr("w:fill"))?;
        let bg = bg_name(fill).or_else(|| (fill != "auto" && !fill.eq_ignore_ascii_case("FFFFFF")).then(|| ColorName("light-gray".into())))?;
        let mut blocks = self.cell_blocks(tc);
        // First non-empty paragraph may be the lone emoji icon.
        let icon = blocks.iter().position(|b| !b.text.text.trim().is_empty()).filter(|&i| is_emoji_line(&blocks[i].text.text));
        let emoji = icon.map(|i| blocks[i].text.text.trim().to_string()).unwrap_or_else(|| "💡".into());
        if let Some(i) = icon {
            blocks.remove(i);
        }
        while blocks.first().is_some_and(|b| b.text.text.trim().is_empty() && b.children.is_empty() && matches!(b.kind, BlockKind::Text)) {
            blocks.remove(0);
        }
        let mut b = Block::new(BlockKind::Callout { emoji, bg: Some(bg), border: None, text_color: None }, RichText::default());
        b.children = blocks;
        Some(b)
    }

    /// `w:tc` paragraphs as blocks (nested tables stay tables).
    fn cell_blocks(&mut self, tc: &El) -> Vec<Block> {
        let mut items: Vec<Item> = vec![];
        for n in &tc.children {
            match n.el().map(|e| e.name.as_str()) {
                Some("w:p") => items.push(Item::Para(self.para(n.el().unwrap()))),
                Some("w:tbl") => items.push(Item::Table(self.table(n.el().unwrap()))),
                _ => {}
            }
        }
        let mut blocks = assemble(self, items).blocks;
        while blocks.last().is_some_and(|b| matches!(b.kind, BlockKind::Text) && b.text.text.trim().is_empty() && b.children.is_empty()) {
            blocks.pop();
        }
        if blocks.is_empty() {
            blocks.push(Block::text(""));
        }
        blocks
    }

    // ---------- sectPr ----------

    fn sect_pr(&mut self, s: &El, z: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>) -> PageSetup {
        let mut page = PageSetup::default();
        if let Some(pg) = s.el("w:pgSz") {
            let (w, h) = (int(pg.attr("w:w")), int(pg.attr("w:h")));
            page.portrait = pg.attr("w:orient") != Some("landscape") || w <= h;
            let (wpx, hpx) = (twips_to_px(if page.portrait { w } else { h }), twips_to_px(if page.portrait { h } else { w }));
            let (wmm, hmm) = (px_to_mm(wpx), px_to_mm(hpx));
            page.paper = [Paper::A4, Paper::A3, Paper::A5, Paper::B5, Paper::K16, Paper::Letter, Paper::Legal]
                .into_iter()
                .find(|p| { let (a, b) = p.mm(); (a - wmm).abs() < 3. && (b - hmm).abs() < 3. })
                .unwrap_or_else(|| {
                    self.warnings.push(format!("未识别的纸张 {wmm:.0}×{hmm:.0}mm，按 A4"));
                    Paper::A4
                });
        }
        if let Some(m) = s.el("w:pgMar") {
            page.margins = Margins::from_twips(int(m.attr("w:top")), int(m.attr("w:bottom")), int(m.attr("w:left")), int(m.attr("w:right")));
            if let Some(v) = m.attr("w:header").and_then(|v| v.parse::<i32>().ok()) {
                page.margins.header = twips_to_px(v);
            }
            if let Some(v) = m.attr("w:footer").and_then(|v| v.parse::<i32>().ok()) {
                page.margins.footer = twips_to_px(v);
            }
        }
        page.title_page = s.el("w:titlePg").is_some();
        for r in s.els("w:headerReference") {
            let target = r.attr("r:id").and_then(|id| self.rels.get(id).map(|(t, _)| t.clone()));
            match r.attr("w:type") {
                Some("default") => {
                    if let Some(hf) = target.and_then(|t| self.hf_part(&format!("word/{t}"), z)) {
                        page.header = hf;
                    }
                }
                Some("even") => {
                    if let Some(hf) = target.and_then(|t| self.hf_part(&format!("word/{t}"), z)) {
                        self.last_even_header = Some(hf.clone());
                        page.header_even = hf;
                    }
                }
                _ => {}
            }
        }
        for r in s.els("w:footerReference") {
            let target = r.attr("r:id").and_then(|id| self.rels.get(id).map(|(t, _)| t.clone()));
            match r.attr("w:type") {
                Some("default") => {
                    if let Some(hf) = target.and_then(|t| self.hf_part(&format!("word/{t}"), z)) {
                        page.footer = hf;
                    }
                }
                Some("even") => {
                    if let Some(hf) = target.and_then(|t| self.hf_part(&format!("word/{t}"), z)) {
                        self.last_even_footer = Some(hf.clone());
                        page.footer_even = hf;
                    }
                }
                _ => {}
            }
        }
        // Word inheritance: a section without its own even refs keeps the
        // previous section's even header/footer.
        if page.header_even.is_empty()
            && let Some(hf) = self.last_even_header.clone()
        {
            page.header_even = hf;
        }
        if page.footer_even.is_empty()
            && let Some(hf) = self.last_even_footer.clone()
        {
            page.footer_even = hf;
        }
        page
    }

    /// header*.xml / footer*.xml → HeaderFooter (PAGE → {page}, NUMPAGES →
    /// {total}; a trailing page field beyond the text → page_number).
    fn hf_part(&mut self, name: &str, z: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>) -> Option<HeaderFooter> {
        let mut xml = String::new();
        let mut f = z.by_name(name).ok()?;
        std::io::Read::read_to_string(&mut f, &mut xml).ok()?;
        let dom = parse_dom(&xml).ok()?;
        let root = dom.iter().find_map(Node::el)?;
        let mut hf = HeaderFooter::default();
        let mut text = String::new();
        // One part may carry several w:p — task-26 joins them with '\n'.
        let mut first = true;
        for p in root.els("w:p") {
            if first {
                if let Some(jc) = p.el("w:pPr").and_then(|p| p.el("w:jc")) {
                    hf.align = match jc.val() { "left" => "left".into(), "right" => "right".into(), _ => "center".into() };
                }
                first = false;
            } else {
                text.push('\n');
            }
            let mut segs: Vec<Seg> = vec![];
            let mut fld = None;
            self.walk(&p.children, None, &mut segs, &mut fld);
            for s in segs {
                if let Seg::T(t, _) = s {
                    text.push_str(&t);
                }
            }
        }
        if text.is_empty() && root.find("w:p").is_none() {
            return None;
        }
        // The `text {page}` our export writes → text + page_number.
        if let Some(t) = text.strip_suffix("{page}") {
            hf.page_number = true;
            text = t.trim_end().to_string();
        }
        hf.text = text;
        Some(hf)
    }
}

// ---------- assembling items → blocks ----------

fn assemble(imp: &mut Imp, items: Vec<Item>) -> Document {
    let mut doc = Document { blocks: vec![], ..Default::default() };
    let mut caption: Option<String> = None;
    let mut quote: Option<Block> = None;
    fn flush_quote(doc: &mut Document, quote: &mut Option<Block>) {
        if let Some(q) = quote.take() {
            doc.blocks.push(q);
        }
    }
    for item in items {
        match item {
            Item::Table(b) => {
                flush_quote(&mut doc, &mut quote);
                if let Some(c) = caption.take() {
                    doc.blocks.push(Block::new(BlockKind::Text, RichText::plain(c)));
                }
                doc.blocks.push(b);
            }
            Item::Para(p) => {
                let kind = classify(imp, &p);
                match kind {
                    K::Skip => continue,
                    K::Title => {
                        flush_quote(&mut doc, &mut quote);
                        if doc.title.text.trim().is_empty() {
                            doc.title = p.text;
                        } else {
                            doc.blocks.push(Block::new(BlockKind::Heading { level: 1, seq_auto: true }, p.text));
                        }
                    }
                    K::Caption => caption = Some(p.text.plain_text()),
                    K::Heading(level) => {
                        flush_quote(&mut doc, &mut quote);
                        // Baked numbering stays literal (seq_auto on would
                        // double it); unbaked headings auto-number as before
                        // and keep stripping our own exported prefix.
                        let mut b = Block::new(BlockKind::Heading { level, seq_auto: !p.baked }, if p.baked { p.text } else { strip_number(p.text) });
                        b.align = p.align;
                        b.bg = p.bg;
                        doc.blocks.push(b);
                    }
                    K::Code => {
                        flush_quote(&mut doc, &mut quote);
                        if let Some(b) = doc.blocks.last_mut().filter(|b| matches!(b.kind, BlockKind::Code { .. })) {
                            b.text.text.push('\n');
                            if let Some(r) = b.text.runs.last_mut() {
                                r.len += 1;
                            }
                            b.text.append(&p.text);
                        } else {
                            doc.blocks.push(Block::new(BlockKind::Code { lang: String::new(), caption: caption.take(), wrap: false }, p.text));
                        }
                    }
                    K::Quote => {
                        let q = quote.get_or_insert_with(|| Block::new(BlockKind::Quote, RichText::default()));
                        let mut b = Block::new(BlockKind::Text, p.text);
                        b.align = p.align;
                        b.bg = p.bg;
                        q.children.push(b);
                    }
                    K::List => {
                        flush_quote(&mut doc, &mut quote);
                        let mut b = list_block(imp, &p);
                        b.align = p.align;
                        b.bg = p.bg;
                        let depth = p.num.map(|(_, ilvl)| ilvl as usize).unwrap_or(0);
                        sink(&mut doc.blocks, depth).push(b);
                    }
                    K::Todo(done) => {
                        flush_quote(&mut doc, &mut quote);
                        let mut text = {
                            let cut = marker_end(&p.text.text);
                            strip_prefix(p.text, cut)
                        };
                        if done {
                            // Strike is our export's rendering of `done`, not a mark.
                            let mut out = RichText::default();
                            for (r, m) in text.spans() {
                                let mut m = m.clone();
                                m.strike = false;
                                out.push(&text.text[r], m);
                            }
                            text = out;
                        }
                        let mut b = Block::new(BlockKind::Todo { done }, text);
                        b.align = p.align;
                        doc.blocks.push(b);
                    }
                    K::Divider => {
                        flush_quote(&mut doc, &mut quote);
                        doc.blocks.push(Block::new(BlockKind::Divider, RichText::default()));
                    }
                    K::Text => {
                        flush_quote(&mut doc, &mut quote);
                        if let Some(c) = caption.take() {
                            doc.blocks.push(Block::new(BlockKind::Text, RichText::plain(c)));
                        }
                        if !p.text.is_empty() || p.bg.is_some() {
                            let mut b = Block::new(BlockKind::Text, p.text);
                            b.align = p.align;
                            b.bg = p.bg;
                            doc.blocks.push(b);
                        }
                    }
                }
                for img in p.images {
                    flush_quote(&mut doc, &mut quote);
                    doc.blocks.push(imp.image_block(img, caption.take(), p.align));
                }
                if p.page_break {
                    flush_quote(&mut doc, &mut quote);
                    doc.blocks.push(Block::new(BlockKind::PageBreak, RichText::default()));
                }
            }
        }
    }
    flush_quote(&mut doc, &mut quote);
    doc
}

enum K {
    Title,
    Heading(u8),
    Code,
    Quote,
    Caption,
    List,
    Todo(bool),
    Divider,
    Text,
    Skip,
}

/// The paragraph's block kind from its styleId / style name / own marks.
fn classify(imp: &Imp, p: &Para) -> K {
    let style = p.style.as_deref().unwrap_or_default();
    let name = imp.styles.get(style).map(|s| s.name.clone()).unwrap_or_default();
    let id = style.to_lowercase();
    let level_of = |s: &str| {
        s.strip_prefix("heading")
            .or_else(|| s.strip_prefix("标题"))
            .and_then(|s| s.trim().parse::<u8>().ok())
    };
    if id == "title" || name == "title" {
        return K::Title;
    }
    if id.starts_with("toc") || name.starts_with("toc ") || name.contains("table of contents") || name == "目录标题" {
        return K::Skip;
    }
    if p.num.is_some() {
        return K::List;
    }
    if let Some(l) = level_of(&id).or_else(|| level_of(&name)) {
        return K::Heading(l.clamp(1, 9));
    }
    if id == "code" || name == "code" {
        return K::Code;
    }
    if name.contains("quote") || id.contains("quote") {
        return K::Quote;
    }
    if id == "caption" || name == "caption" || name == "题注" {
        return K::Caption;
    }
    if let Some(l) = p.outline {
        return K::Heading(l.saturating_add(1).clamp(1, 9));
    }
    if p.divider && p.text.text.trim().is_empty() {
        return K::Divider;
    }
    // ☑/☐ as written by our export.
    let t = p.text.text.trim_start();
    if t.starts_with("☑") {
        return K::Todo(true);
    }
    if t.starts_with("☐") {
        return K::Todo(false);
    }
    K::Text
}

fn list_block(imp: &mut Imp, p: &Para) -> Block {
    match p.num {
        Some((num, ilvl)) => {
            let n = imp.numbering.get(&num);
            let ordered = n.is_some_and(|n| n.ordered);
            if ordered {
                // First item of a numId keeps its explicit start; the rest continue.
                let seq = if imp.seen_nums.insert(num, ()).is_none() { Some(n.and_then(|n| n.starts.get(&ilvl)).copied().unwrap_or(1)) } else { None };
                Block::new(BlockKind::Ordered { seq }, p.text.clone())
            } else {
                Block::new(BlockKind::Bullet, p.text.clone())
            }
        }
        None => Block::new(BlockKind::Text, p.text.clone()),
    }
}

/// Insert target for a list item at `depth`: the last list block's children.
fn sink(blocks: &mut Vec<Block>, depth: usize) -> &mut Vec<Block> {
    if depth == 0 || !blocks.last().is_some_and(|b| b.kind.is_list()) {
        return blocks;
    }
    sink(&mut blocks.last_mut().unwrap().children, depth - 1)
}

/// "1.2 标题" → "标题" (our export bakes the order into the text).
fn strip_number(t: RichText) -> RichText {
    let s = t.text.as_str();
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut digits = false;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
        digits |= bytes[i].is_ascii_digit();
        i += 1;
    }
    let ws = if digits { bytes[i..].iter().take_while(|b| b.is_ascii_whitespace()).count() } else { 0 };
    if ws == 0 || i + ws >= bytes.len() {
        return t;
    }
    strip_prefix(t, i + ws)
}

/// Byte offset just past a leading ☑/☐ todo marker (and its space).
fn marker_end(s: &str) -> usize {
    for (i, c) in s.char_indices() {
        if matches!(c, '☑' | '☐') {
            let mut end = i + c.len_utf8();
            if s.as_bytes().get(end) == Some(&b' ') {
                end += 1;
            }
            return end;
        }
        if !c.is_whitespace() {
            break;
        }
    }
    0
}

/// Drop the first `cut` bytes of a RichText, keeping the surviving marks.
fn strip_prefix(t: RichText, cut: usize) -> RichText {
    if cut == 0 {
        return t;
    }
    let s = t.text.as_str();
    let mut out = RichText::default();
    let mut off = 0;
    for r in &t.runs {
        let (a, b) = (off, off + r.len);
        off = b;
        if b <= cut {
            continue;
        }
        out.push(&s[a.max(cut)..b], r.marks.clone());
    }
    out
}

// ---------- fields / marks / helpers ----------

struct Field {
    instr: String,
    /// We've seen `separate`: following w:t is the cached result.
    cached: bool,
    segs: usize,
}

enum FieldOp {
    Page,
    NumPages,
    /// Keep the cached text (PAGEREF, TOC numbers, …).
    Keep,
    /// Drop everything (unknown field).
    Drop,
}

fn field_op(instr: &str) -> FieldOp {
    let i = instr.trim().to_uppercase();
    if i.starts_with("NUMPAGES") {
        FieldOp::NumPages
    } else if i.starts_with("PAGEREF") || i.starts_with("TOC") || i.starts_with("HYPERLINK") {
        FieldOp::Keep
    } else if i.starts_with("PAGE") {
        FieldOp::Page
    } else {
        FieldOp::Drop
    }
}

fn seg(s: &str, link: Option<&str>) -> Seg {
    Seg::T(s.to_string(), marks_of(None, link))
}

/// `w:rPr` → Marks; `link` comes from the enclosing w:hyperlink.
fn marks_of(rpr: Option<&El>, link: Option<&str>) -> Marks {
    let mut m = Marks { link: link.map(str::to_string), ..Default::default() };
    let Some(r) = rpr else { return m };
    let has = |n: &str| r.el(n).is_some_and(|e| e.on());
    m.bold = has("w:b") || has("w:bCs");
    m.italic = has("w:i") || has("w:iCs");
    m.underline = r.el("w:u").is_some_and(|u| u.on());
    m.strike = has("w:strike") || has("w:dstrike");
    let mono = r.el("w:rFonts").and_then(|f| f.attr("w:ascii")).is_some_and(|f| {
        let f = f.to_ascii_lowercase();
        f.contains("consol") || f.contains("courier") || f.contains("mono") || f.contains("menlo") || f.contains("cascadia")
    });
    let code_shd = r.el("w:shd").and_then(|s| s.attr("w:fill")).is_some_and(|f| f.eq_ignore_ascii_case("F2F3F5"));
    m.code = mono || code_shd;
    if let Some(c) = r.el("w:color").and_then(|c| c.attr("w:val")).and_then(font_name) {
        m.text_color = Some(c);
    }
    // M3 rich-text fields.
    if let Some(half) = r.el("w:sz").and_then(|e| e.attr("w:val")).and_then(|v| v.parse::<f32>().ok()) {
        m.size = Some(half / 2.);
    }
    if let Some(f) = r.el("w:rFonts").and_then(|f| f.attr("w:eastAsia").or_else(|| f.attr("w:ascii")))
        && !m.code
    {
        m.font = Some(f.to_string());
    }
    if let Some(v) = r.el("w:color").and_then(|c| c.attr("w:val")).and_then(parse_hex) {
        m.color_hex = Some(v);
    }
    m.vert = match r.el("w:vertAlign").map(|e| e.val()) {
        Some("superscript") => Some(crate::model::Vert::Superscript),
        Some("subscript") => Some(crate::model::Vert::Subscript),
        _ => None,
    };
    if let Some(h) = r.el("w:highlight").map(|e| e.val()).and_then(highlight_name) {
        m.bg_color = Some(h);
    } else if !m.code
        && let Some(f) = r.el("w:shd").and_then(|s| s.attr("w:fill")).and_then(bg_name)
    {
        m.bg_color = Some(f);
    }
    m
}

/// `RRGGBB` → u32.
fn parse_hex(v: &str) -> Option<u32> {
    let h = v.trim().trim_start_matches('#');
    (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten()
}

/// RRGGBB → the palette font color (nearest within ~12 per channel).
fn font_name(hexv: &str) -> Option<ColorName> {
    let (r, g, b) = rgb(hexv)?;
    let mut best: Option<(u32, &str)> = None;
    for (name, v) in crate::palette::FONT_COLORS {
        let Some(name) = name else { continue };
        let d = dist(r, g, b, crate::palette::hex(v));
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, name));
        }
    }
    best.filter(|(d, _)| *d <= 36).map(|(_, n)| ColorName(n.to_string()))
}

/// `w:highlight` names → our light-* palette.
fn highlight_name(v: &str) -> Option<ColorName> {
    let n = match v {
        "yellow" | "darkYellow" => "light-yellow",
        "green" | "darkGreen" => "light-green",
        "cyan" | "turquoise" | "darkCyan" => "light-blue",
        "magenta" | "darkMagenta" => "light-purple",
        "red" | "darkRed" => "light-red",
        "blue" | "darkBlue" => "light-blue",
        "gray25" | "gray50" | "darkGray" | "lightGray" => "light-gray",
        _ => return None,
    };
    Some(ColorName(n.into()))
}

/// RRGGBB fill → a named background (block shading / cell fill).
fn bg_name(hexv: &str) -> Option<ColorName> {
    let (r, g, b) = rgb(hexv)?;
    let mut best: Option<(u32, &str)> = None;
    for name in crate::palette::BG_COLORS.into_iter().flatten().chain(crate::palette::CALLOUT_BG_COLORS.into_iter().flatten()) {
        for c in [crate::palette::bg_swatch(name), crate::palette::callout_bg(name)].into_iter().flatten() {
            let d = dist(r, g, b, c);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, name));
            }
        }
    }
    best.filter(|(d, _)| *d <= 36).map(|(_, n)| ColorName(n.to_string()))
}

fn rgb(s: &str) -> Option<(u8, u8, u8)> {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).ok()?;
    (s.len() >= 6).then_some((((v >> 16) & 0xFF) as u8, ((v >> 8) & 0xFF) as u8, (v & 0xFF) as u8))
}

fn dist(r: u8, g: u8, b: u8, c: crate::palette::Rgba) -> u32 {
    r.abs_diff(c.r) as u32 + g.abs_diff(c.g) as u32 + b.abs_diff(c.b) as u32
}

fn int(v: Option<&str>) -> i32 {
    v.and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// A paragraph that's just one emoji (the callout icon line).
fn is_emoji_line(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && t.chars().count() <= 4 && t.chars().all(|c| !c.is_alphanumeric())
}
