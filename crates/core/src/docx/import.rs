//! .docx (OOXML) → [`Document`] + [`PageSetup`]: the reverse of `docx::export`
//! (plan §4.4). Reads the zip with `zip`, the XML through the same tiny-DOM
//! shape as `docxml`, and maps pStyle/numbering/tables/drawings/fields back
//! onto the block model.

use crate::model::*;
use crate::page::{HeaderFooter, Margins, PageSetup, Paper, px_to_mm, twips_to_px};
use anyhow::Result;
use base64::Engine as _;
use quick_xml::Reader;
use quick_xml::events::Event;
use rustc_hash::FxHashMap;

/// 导入 Word 设置.
#[derive(Default)]
pub struct ImportOptions<'a> {
    /// The library's root directory (Store::root_dir): embedded media is
    /// written under `<root>/assets`. None keeps embedded media in data URIs.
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
    let z = pureoffice_opc::Package::read(bytes).map_err(|_| ImportError::NotDocx)?;
    let main = z.main_part().unwrap_or_else(|| "word/document.xml".into());
    let read = |z: &pureoffice_opc::Package, name: &str| z.text(name);
    let doc_xml = read(&z, &main).ok_or(ImportError::NotDocx)?;
    let rel_of = |kind: &str| z.rels(&main).into_iter().find(|r| r.short_kind() == kind).map(|r| r.target);
    let part = |kind: &str, fallback: &str| read(&z, &rel_of(kind).unwrap_or_else(|| fallback.into())).unwrap_or_default();
    let styles_xml = part("styles", "word/styles.xml");
    let numbering_xml = part("numbering", "word/numbering.xml");
    let rels_xml = read(&z, &pureoffice_opc::rels_name(&main)).unwrap_or_default();
    let core_xml = read(&z, "docProps/core.xml").unwrap_or_default();
    let comments_xml = part("comments", "word/comments.xml");
    let footnotes_xml = part("footnotes", "word/footnotes.xml");
    let endnotes_xml = part("endnotes", "word/endnotes.xml");
    let settings_xml = part("settings", "word/settings.xml");
    // Embedded media by their rel target relative to the main part's folder
    // (`media/image1.png`).
    let dir = main.rsplit_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_default();
    let mut media: FxHashMap<String, (Vec<u8>, String)> = FxHashMap::default();
    for (name, b) in &z.parts {
        if let Some(stripped) = name.strip_prefix(dir.as_str()) {
            let content_type=z.content_type(name).unwrap_or("application/octet-stream").to_string();
            media.insert(stripped.to_string(), (b.clone(),content_type));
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
        open_comments: vec![],
        cur_track: None,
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
                // A section break lives in this paragraph's pPr (task-30):
                // it becomes a Section block after the para; the LAST
                // sectPr also produces `page` (the body-level one wins by
                // order, see the trailing w:sectPr arm).
                items.push(Item::Para(imp.para(el)));
                if let Some(sp) = el.el("w:pPr").and_then(|p| p.el("w:sectPr")) {
                    page = imp.sect_pr(sp, &z);
                    // The body's trailing sectPr is the final `page`; earlier
                    // ones keep their raw XML both as API and as blocks.
                    imp.extra_sections.push(serialize_el(sp));
                    items.push(Item::Section { raw: serialize_el(sp), setup: page.clone() });
                }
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
            "w:sectPr" => page = imp.sect_pr(el, &z),
            _ => {}
        }
    }
    // Second pass: assemble items into blocks (quote/code runs, captions,
    // todo markers, heading numbers, list nesting).
    let mut doc = assemble(&mut imp, items);
    doc.tracking.enabled = track_revisions(&settings_xml);
    doc.tracking.author = revision_author(&settings_xml).unwrap_or_else(|| TrackSettings::default().author);
    page.even_odd = imp.even_odd;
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

/// All text inside an XML fragment (task-40: raw w: footnote bodies →
/// their visible text for the .doc writer).
pub(crate) fn xml_text(xml: &str) -> String {
    parse_dom(xml).ok().map(|dom| dom.iter().map(|n| match n { Node::El(e) => e.text_all(), Node::Text(t) => t.clone() }).collect()).unwrap_or_default()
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
        let mut text = comment_text(c);
        let resolved = text.starts_with("【已解决】");
        if resolved {
            text = text.strip_prefix("【已解决】").unwrap_or(&text).to_string();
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

fn comment_text(c:&El) -> String {
    fn runs(e:&El,out:&mut String) {
        match e.name.as_str() {
            "w:t"|"w:delText"=>out.push_str(&e.text_all()),
            "w:br"|"w:cr"=>out.push('\n'),
            "w:tab"=>out.push('\t'),
            "w:noBreakHyphen"=>out.push('\u{2011}'),
            "w:softHyphen"=>out.push('\u{ad}'),
            _=>for c in e.children.iter().filter_map(Node::el) {runs(c,out);},
        }
    }
    fn paragraphs(e:&El,out:&mut Vec<String>) {
        if e.name=="w:p" {let mut text=String::new();runs(e,&mut text);out.push(text);}
        else {for c in e.children.iter().filter_map(Node::el) {paragraphs(c,out);}}
    }
    let mut text=vec![];paragraphs(c,&mut text);text.join("\n")
}

/// Undo only the canonical midnight suffix emitted for a date-only value.
fn iso_date(s: &str) -> Option<String> {
    s.strip_suffix("T00:00:00Z").filter(|d|d.len()==10).map(str::to_string)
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

fn track_revisions(xml: &str) -> bool {
    let Ok(dom) = parse_dom(xml) else { return false };
    let Some(root) = dom.iter().find_map(Node::el) else { return false };
    root.els("w:trackRevisions").any(El::on)
}

fn revision_author(xml: &str) -> Option<String> {
    let dom = parse_dom(xml).ok()?;
    let root = dom.iter().find_map(Node::el)?;
    root.els("w:docVars")
        .flat_map(|vars| vars.els("w:docVar"))
        .find(|var| var.attr("w:name") == Some("PureOffice.RevisionAuthor"))
        .and_then(|var| var.attr("w:val"))
        .map(str::to_owned)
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
    section_break: bool,
    /// 文本框 runs (task-35): each becomes its own TextBox block.
    textboxes: Vec<(crate::model::TextBox, RichText)>,
}

impl Default for Para {
    fn default() -> Self {
        Para { text: RichText::default(), style: None, num: None, outline: None, align: Align::Left, bg: None, divider: false, baked: false, page_break: false, images: vec![], section_break: false, textboxes: vec![] }
    }
}

struct ImageSpec {
    /// rId target (`media/…`) or an external URL.
    src: String,
    external: bool,
    cx: u32,
    cy: u32,
    crop: Option<[f32; 4]>,
    /// `wp:anchor`'s wrap mode; None = `wp:inline` (嵌入型).
    wrap: Option<crate::model::ImageWrap>,
}

enum Item {
    Para(Para),
    /// Already assembled (table / grid / callout).
    Table(Block),
    /// A `w:pPr/w:sectPr` section break (task-30): this paragraph ends a
    /// section; raw keeps the sectPr verbatim, setup the parsed page.
    Section { raw: String, setup: PageSetup },
}

enum Seg {
    T(String, Marks),
    Img(ImageSpec),
    /// 文本框/形状 (task-35): `wps:wsp`/`v:shape` with `w:txbxContent`.
    TBox(crate::model::TextBox, RichText),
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
    media: FxHashMap<String, (Vec<u8>,String)>,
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
    /// comment ids whose range is currently open (inside the walk).
    open_comments: Vec<String>,
    /// The enclosing w:ins/w:del for runs being walked (task-30).
    cur_track: Option<crate::model::Tracked>,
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
            out.section_break = ppr.el("w:sectPr").is_some();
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
                Seg::TBox(tb, body) => out.textboxes.push((tb, body)),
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

    /// `<footnote id="…">w:p…</footnote>` (what `notes()` stored) → the
    /// note's body as RichText: each w:p's runs, paras joined by a newline.
    fn note_body(&mut self, xml: &str) -> RichText {
        let mut out = RichText::default();
        let Ok(dom) = parse_dom(xml) else { return out };
        let Some(root) = dom.iter().find_map(Node::el) else { return out };
        for (i, p) in root.els("w:p").enumerate() {
            if i > 0 {
                out.push("\n", Marks::default());
            }
            let para = self.para(p);
            out.append(&para.text);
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
                // w:ins/w:del → Marks.tracked (task-30): we model tracking
                // now, so runs keep kind + id + author + date for the
                // accept/reject UI and the docx round-trip.
                "w:ins" | "w:del" => {
                    self.cur_track = Some(crate::model::Tracked {
                        kind: if e.name == "w:ins" { crate::model::TrackKind::Ins } else { crate::model::TrackKind::Del },
                        id: e.attr("w:id").unwrap_or_default().to_string(),
                        author: e.attr("w:author").unwrap_or_default().to_string(),
                        date: e.attr("w:date").unwrap_or_default().to_string(),
                    });
                    self.walk(&e.children, link, out, fld);
                    self.cur_track = None;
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
    /// One warning for any w:ins/w:del seen (raw-preserve import).
    /// One `w:r`: marks from rPr, then its content children.
    fn run(&mut self, r: &El, link: Option<&str>, out: &mut Vec<Seg>, fld: &mut Option<Field>) {
        let mut m = marks_of(r.el("w:rPr"), link);
        // Comment anchors tag every covered run; w:ins/w:del runs keep the
        // tracked-change marks the walk set.
        m.tracked = self.cur_track.clone();
        if let Some(id) = self.open_comments.first() {
            m.comment = Some(id.clone());
        }
        for n in &r.children {
            let Node::El(c) = n else { continue };
            match c.name.as_str() {
                "w:footnoteReference" | "w:endnoteReference" => {
                    let end = c.name == "w:endnoteReference";
                    let id = c.attr("w:id").unwrap_or_default();
                    let body = if end { self.endnotes.get(id).cloned() } else { self.footnotes.get(id).cloned() };
                    if let Some(xml) = body {
                        // Task-30: model the note. `notes()` kept the body
                        // verbatim as `<tag id>…w:p…</tag>`; parse the w:p
                        // runs into RichText so the note is editable and
                        // un-parseable bits stay as raw markup of the body.
                        let mut m2 = m.clone();
                        m2.vert = Some(Vert::Superscript);
                        m2.inline = Some(Inline { kind: InlineKind::Note(crate::model::NoteBody { end, body: self.note_body(&xml) }), xml });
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
                "w:drawing" | "w:pict" | "mc:AlternateContent" => {
                    // task-35: txbxContent wins (a drawing may carry both a
                    // wps:wsp choice and a v:shape fallback — same box);
                    // an AlternateContent without a textbox still yields
                    // its drawing image (or the VML pict fallback).
                    if let Some(tb) = self.textbox_of(c) {
                        out.push(Seg::TBox(tb.0, tb.1));
                    } else if let Some(img) = (if c.name=="w:drawing" { Some(c) } else { c.find("w:drawing") })
                        .and_then(|d| self.drawing(d))
                        .or_else(|| (if c.name=="w:pict" { Some(c) } else { c.find("w:pict") }).and_then(|p| self.pict(p)))
                    {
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
        // wp:anchor → floating wrap; wp:inline → 嵌入型 (None).
        let anchor = d.find("wp:anchor");
        let wrap = anchor.map(|a| {
            use crate::model::ImageWrap::*;
            if a.attr("behindDoc") == Some("1") {
                Behind
            } else if a.el("wrapTopAndBottom").is_some() {
                TopBottom
            } else if a.el("wrapTight").is_some() || a.el("wrapThrough").is_some() {
                Tight
            } else if a.el("wrapNone").is_some() {
                InFront
            } else {
                Square // wrapSquare + Word's "square" default.
            }
        });
        Some(ImageSpec { src: target, external, cx: (cx as u32), cy: (cy as u32), crop, wrap })
    }

    /// 文本框/形状 (task-35): a w:drawing/w:pict containing w:txbxContent.
    /// DrawingML (wps:wsp > a:prstGeom + solidFill + ln) or VML (v:shape
    /// style + fillcolor/strokecolor); body = the txbxContent's w:p runs.
    fn textbox_of(&mut self, d: &El) -> Option<(crate::model::TextBox, RichText)> {
        let content = d.find("w:txbxContent")?;
        let mut tb = crate::model::TextBox::default();
        // Size: wp:extent (EMU) or VML style width/height (pt/px).
        if let Some(e) = d.find("wp:extent") {
            tb.w = Some(int(e.attr("cx")) as f32 / 9525.);
            tb.h = Some(int(e.attr("cy")) as f32 / 9525.);
        }
        if let Some(vs) = d.find("v:shape") {
            if let Some(style) = vs.attr("style") {
                let dim = |k: &str| {
                    style.split(';').find_map(|p| p.trim().strip_prefix(k).and_then(|v| v.strip_suffix("pt").or(v.strip_suffix("px")).or(Some(v))).and_then(|v| v.trim().parse::<f32>().ok()))
                };
                if tb.w.is_none() {
                    tb.w = dim("width:").map(|v| v / 0.75);
                    tb.h = dim("height:").map(|v| v / 0.75);
                }
            }
            if tb.fill.is_none() {
                tb.fill = vs.attr("fillcolor").filter(|c| *c != "none").map(|c| crate::model::ColorName(c.trim_start_matches('#').into()));
            }
            if tb.stroke.is_none() {
                tb.stroke = vs.attr("strokecolor").map(|c| crate::model::ColorName(c.trim_start_matches('#').into()));
                if vs.attr("stroked") == Some("f") {
                    tb.stroke = None;
                    tb.stroke_w = 0.;
                }
            }
            tb.shape = crate::model::BoxShape::of(vs.attr("o:shapeType").or(Some(vs.name.as_str())).unwrap_or("rect"));
        }
        // DrawingML prstGeom beats the VML fallback's coarse name.
        if let Some(g) = d.find("a:prstGeom") {
            tb.shape = crate::model::BoxShape::of(g.attr("prst").unwrap_or("rect"));
        }
        if let Some(solid) = d.find("a:solidFill")
            && tb.fill.is_none()
            && let Some(c) = solid.find("a:srgbClr").and_then(|c| c.attr("val"))
        {
            tb.fill = Some(crate::model::ColorName(c.into()));
        }
        if let Some(ln) = d.find("a:ln") {
            tb.stroke_w = int(ln.attr("w")) as f32 / 12700.;
            if let Some(c) = ln.find("a:srgbClr").and_then(|c| c.attr("val")) {
                tb.stroke = Some(crate::model::ColorName(c.into()));
            }
            if ln.find("a:noFill").is_some() {
                tb.stroke = None;
                tb.stroke_w = 0.;
            }
        }
        // Wrap: wp:anchor like images (wp:inline → None).
        if let Some(a) = d.find("wp:anchor") {
            use crate::model::ImageWrap::*;
            tb.wrap = Some(if a.attr("behindDoc") == Some("1") {
                Behind
            } else if a.el("wrapTopAndBottom").is_some() {
                TopBottom
            } else if a.el("wrapTight").is_some() || a.el("wrapThrough").is_some() {
                Tight
            } else if a.el("wrapNone").is_some() {
                InFront
            } else {
                Square
            });
        }
        tb.word_art = word_art_of(content);
        if let Some(warp)=d.find("a:prstTxWarp") && let Some(kind)=warp.attr("prst").and_then(WordArtWarp::of) {
            let art=tb.word_art.get_or_insert_with(WordArt::default); art.warp=kind;
            let adjustment=|name:&str|warp.find("a:avLst").and_then(|list|list.children.iter().filter_map(|n|n.el()).find(|e|e.attr("name")==Some(name))).and_then(|e|e.attr("fmla")).and_then(|s|s.strip_prefix("val ")).and_then(|s|s.trim().parse::<f32>().ok()).map(|v|v/100000.);
            art.warp_amount=adjustment(if kind==WordArtWarp::Wave {"adj1"} else {"adj"}); art.warp_shift=adjustment("adj2").unwrap_or(0.);
        }
        // Body: each w:p's text, '\n' between paragraphs.
        let mut body = RichText::default();
        for (i, n) in content.children.iter().enumerate() {
            let Some(e) = n.el().filter(|e| e.name == "w:p") else { continue };
            if i > 0 {
                body.push("\n", Marks::default());
            }
            let mut segs: Vec<Seg> = vec![];
            let mut fld: Option<Field> = None;
            self.walk(&e.children, None, &mut segs, &mut fld);
            for s in segs {
                if let Seg::T(t, m) = s {
                    body.push(&t, m);
                }
            }
        }
        Some((tb, body))
    }

    fn pict(&mut self, p: &El) -> Option<ImageSpec> {
        let data = p.find("v:imagedata")?;
        let rid = data.attr("r:id")?;
        let (target, external) = self.rels.get(rid).cloned().unwrap_or_else(|| (rid.to_string(), false));
        Some(ImageSpec { src: target, external, cx: 0, cy: 0, crop: None, wrap: None })
    }

    /// An image run → its block; library-local media is written to assets.
    fn image_block(&mut self, i: ImageSpec, caption: Option<String>, align: Align) -> Block {
        let src = if i.external || i.src.starts_with("http://") || i.src.starts_with("https://") {
            i.src.clone()
        } else {
            let name = i.src.rsplit('/').next().unwrap_or("image").replace(['\\', ':'], "_");
            match self.media.get(&i.src) {
                Some((bytes,mime)) if self.opts.library_root.is_none() && mime.starts_with("image/") => {
                    format!("data:{mime};base64,{}",base64::engine::general_purpose::STANDARD.encode(bytes))
                }
                Some((bytes,_)) if self.opts.library_root.is_some() => {
                    let root=self.opts.library_root.unwrap();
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
                _ => {
                    self.missing += 1;
                    self.warnings.push(format!("图片未导入: {}", i.src));
                    i.src.clone()
                }
            }
        };
        let (w, h) = (i.cx as f32 / 9525., i.cy as f32 / 9525.);
        let (w, h) = if w > 0. && h > 0. { (Some(w), Some(h)) } else { (None, None) };
        let mut b = Block::new(
            BlockKind::Image { src_kind: "path".into(), src, width: w, height: h, caption, crop: i.crop, wrap: i.wrap },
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
        let mut table = Table { col_widths: if grid.is_empty() { vec![Table::DEFAULT_WIDTH; ncols] } else { grid }, col_aligns: vec![], header_rows, header_col: false, rows };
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

    fn sect_pr(&mut self, s: &El, z: &pureoffice_opc::Package) -> PageSetup {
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
    fn hf_part(&mut self, name: &str, z: &pureoffice_opc::Package) -> Option<HeaderFooter> {
        let xml = z.text(name)?;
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
            Item::Section { raw, setup } => {
                flush_quote(&mut doc, &mut quote);
                // Task-30: 分节符 as a block — the break ends the section it
                // carries; the paragraph itself still follows.
                doc.blocks.push(Block::new(BlockKind::Section { setup: Box::new(setup), raw }, RichText::default()));
            }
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
                        if !p.text.is_empty() || p.bg.is_some() || (p.images.is_empty() && p.textboxes.is_empty() && !p.page_break && !p.section_break) {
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
                for (tb, body) in p.textboxes {
                    flush_quote(&mut doc, &mut quote);
                    doc.blocks.push(Block::new(BlockKind::TextBox(tb), body));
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

fn word_art_of(content: &El) -> Option<WordArt> {
    fn effect_run(e: &El) -> Option<&El> {
        if e.name == "w:rPr" && ["w14:textFill", "w14:textOutline", "w14:shadow","w14:glow","w14:reflection"].iter().any(|name| e.el(name).is_some()) { return Some(e); }
        e.children.iter().find_map(|n| n.el().and_then(effect_run))
    }
    let r = effect_run(content)?;
    let color = |el: &El| el.find("w14:srgbClr").and_then(|c| c.attr("w14:val")).map(|v| ColorName(format!("#{v}")));
    let fill = r.el("w14:textFill").and_then(color)
        .or_else(|| r.el("w:color").and_then(|c| c.attr("w:val")).map(|v| ColorName(format!("#{v}"))))
        .unwrap_or_else(|| ColorName("#000000".into()));
    let outline = r.el("w14:textOutline");
    Some(WordArt {
        fill,
        outline: outline.and_then(color),
        outline_width: outline.and_then(|e| e.attr("w14:w")).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 9525.).unwrap_or(0.),
        shadow: r.el("w14:shadow").is_some(),
        font_size: r.el("w:sz").and_then(|e| e.attr("w:val")).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 1.5).unwrap_or(16.),
        gradient:r.el("w14:textFill").and_then(|f|f.find("w14:gsLst")).and_then(|gs|gs.children.iter().filter_map(|n|n.el()).next_back()).and_then(color),
        glow:r.el("w14:glow").and_then(color),reflection:r.el("w14:reflection").is_some(),..Default::default()
    })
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
