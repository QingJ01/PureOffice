//! 下载为 → Word (.docx): the document model as an OOXML zip package.
//! Page geometry comes from `page::PageSetup` (plan §4.7); the XML mirrors
//! the measured parts of docs/pureoffice-feature-map.md §9.2.

use crate::model::*;
use crate::page::PageSetup;
use base64::Engine as _;
use std::fmt::Write as _;

pub(crate) mod import;
mod omml;
mod preserve;

pub use import::{ImportDocx, ImportError, ImportOptions, import, source_has_toc};
pub use omml::{latex_to_omml, omml_to_latex};
pub use preserve::{export_preserving, has_macros};

/// Body-image crops are visible-rectangle endpoints internally; OOXML
/// `a:srcRect` stores the fractions removed from each edge.
pub(crate) fn body_crop_from_src_rect(crop: [f32; 4]) -> Option<[f32; 4]> {
    let [l, t, r, b] = crop.map(|v| v.clamp(0., 1.));
    let endpoints = [l, t, 1. - r, 1. - b];
    // srcRect is quantized to 1/100000; below half a unit a positive width
    // is float rounding on an exactly empty inset, not a real sliver.
    let min_visible = 0.000005;
    if endpoints[2] - endpoints[0] > min_visible && endpoints[3] - endpoints[1] > min_visible && endpoints != [0., 0., 1., 1.] { return Some(endpoints) }
    // Older PureOffice exports wrote the internal endpoints directly into
    // a:srcRect. Those values are impossible as OOXML insets whenever they
    // add up to a full edge, so recover them as endpoints.
    let legacy = [l, t, r, b];
    ((l + r >= 1. || t + b >= 1.) && l < r && t < b && legacy != [0., 0., 1., 1.]).then_some(legacy)
}

pub(crate) fn src_rect_from_body_crop(crop: [f32; 4]) -> Option<[f32; 4]> {
    let [l, t, r, b] = crop;
    (crop.iter().all(|v| (0. ..=1.).contains(v)) && l < r && t < b && crop != [0., 0., 1., 1.]).then_some([l, t, 1. - r, 1. - b])
}

/// 导出 Word 设置.
#[derive(Default)]
pub struct Options<'a> {
    pub library_root: Option<&'a std::path::Path>,
    /// Titles of the document's child pages (what 子页面列表 shows).
    pub sub_pages: &'a [String],
    /// Page setup; None exports stock A4 like the reference build.
    pub page: Option<&'a PageSetup>,
    /// Write a real TOC field (目录) before the body, unless the document
    /// has a 目录 of its own.
    pub toc: bool,
}

/// A complete .docx plus what went missing on the way (mirrors
/// `markdown::Export`).
pub struct ExportDocx {
    pub bytes: Vec<u8>,
    /// Images / attachments that could not be embedded.
    pub missing: usize,
    pub warnings: Vec<String>,
}

pub(crate) fn agreed_legacy_first_stories(source: &pureoffice_opc::Package) -> (Option<crate::page::HeaderFooter>, Option<crate::page::HeaderFooter>) {
    let (source_refs, stories) = legacy_first_story_map(source);
    let candidates: Vec<_> = source_refs.iter().map(|(_, refs)| refs).collect();
    (agreed_first_story(&candidates, 4, &stories), agreed_first_story(&candidates, 5, &stories))
}

fn legacy_first_story_map(source: &pureoffice_opc::Package) -> (Vec<(String, SectionHeaderFooterRefs)>, rustc_hash::FxHashMap<String, crate::page::HeaderFooter>) {
    let source_refs = import::section_header_footer_refs(source);
    let mut stories = rustc_hash::FxHashMap::default();
    let Ok(imported) = import::import(&source.write(), &import::ImportOptions::default()) else { return (source_refs, stories) };
    let mut record = |refs: &SectionHeaderFooterRefs, setup: &PageSetup| {
        for (slot, story) in [(4, setup.header_first.as_ref()), (5, setup.footer_first.as_ref())] {
            if let (Some(id), Some(story)) = (refs[slot].as_ref(), story) { stories.entry(id.clone()).or_insert_with(|| story.clone()); }
        }
    };
    for block in &imported.doc.blocks {
        if let BlockKind::Section { setup, source_hf_refs: Some(refs), .. } = &block.kind { record(refs, setup); }
    }
    if let Some((_, refs)) = source_refs.last() { record(refs, &imported.page); }
    (source_refs, stories)
}

fn agreed_first_story(candidates: &[&SectionHeaderFooterRefs], slot: usize, stories: &rustc_hash::FxHashMap<String, crate::page::HeaderFooter>) -> Option<crate::page::HeaderFooter> {
    let first = candidates.first()?.get(slot)?.as_ref()?;
    if candidates.iter().any(|refs| refs[slot].as_ref() != Some(first)) { return None; }
    Some(stories.get(first).cloned().unwrap_or_default())
}

pub(crate) fn hydrate_legacy_first_stories(doc: &mut Document, page: &mut PageSetup, source: &pureoffice_opc::Package) {
    let (source_refs, stories) = legacy_first_story_map(source);
    let all: Vec<_> = source_refs.iter().map(|(_, refs)| refs).collect();
    for block in &mut doc.blocks {
        let BlockKind::Section { setup, raw, source_hf_refs } = &mut block.kind else { continue; };
        let raw_candidates: Vec<_> = source_refs.iter().filter(|(source_raw, _)| raw.is_empty() || source_raw == raw)
            .map(|(_, refs)| refs).collect();
        for (slot, modeled) in [(4, &mut setup.header_first), (5, &mut setup.footer_first)] {
            if modeled.is_some() { continue; }
            let reference = if let Some(refs) = source_hf_refs.as_deref() { Some(refs[slot].clone()) }
                else { agreed_reference(&raw_candidates, slot) };
            if let Some(Some(id)) = reference { *modeled = Some(stories.get(&id).cloned().unwrap_or_default()); }
        }
    }
    for (slot, modeled) in [(4, &mut page.header_first), (5, &mut page.footer_first)] {
        if modeled.is_some() { continue; }
        if let Some(Some(id)) = agreed_reference(&all, slot) { *modeled = Some(stories.get(&id).cloned().unwrap_or_default()); }
    }
}

fn agreed_reference(candidates: &[&SectionHeaderFooterRefs], slot: usize) -> Option<Option<String>> {
    let first = candidates.first()?.get(slot)?.clone();
    candidates.iter().all(|refs| refs[slot] == first).then_some(first)
}

pub fn export(doc: &Document, opts: &Options) -> ExportDocx {
    export_inner(doc,opts,None)
}

fn export_inner(doc: &Document, opts: &Options, source: Option<&pureoffice_opc::Package>) -> ExportDocx {
    let default_page = PageSetup::default();
    let page = opts.page.unwrap_or(&default_page);
    let mut settings_page = page.clone();
    doc.for_each_block(|block| {
        if let BlockKind::Section { setup, .. } = &block.kind { settings_page.even_odd |= setup.even_odd; }
    });
    let mut legacy_section_refs = rustc_hash::FxHashMap::default();
    let mut legacy_empty_raw_refs = std::array::from_fn(|_| None);
    let legacy_empty_first_stories = source.map(agreed_legacy_first_stories).unwrap_or((None, None));
    if let Some(source) = source {
        let source_refs = import::section_header_footer_refs(source);
        for (raw, refs) in &source_refs {
            legacy_section_refs.entry(raw.clone()).and_modify(|previous: &mut LegacyHeaderFooterRefs| {
                for (slot, candidate) in previous.iter_mut().zip(refs) {
                    if slot.as_ref() != Some(candidate) { *slot = None; }
                }
            }).or_insert_with(|| (*refs).clone().map(Some));
        }
        if let Some((_, first)) = source_refs.first() {
            for slot in 0..6 {
                if source_refs.iter().all(|(_, refs)| refs[slot] == first[slot]) {
                    legacy_empty_raw_refs[slot] = Some(first[slot].clone());
                }
            }
        }
    }
    let mut w = DocxWriter {
        opts,
        page,
        rels: vec![],
        images: vec![],
        nums: vec![],
        next_num: 100,
        within: 0,
        quote: false,
        parts: vec![],
        missing: 0,
        warnings: vec![],
        heading_orders: crate::editor::core::heading_orders(&doc.blocks),
        comment_ids: doc.comments.iter().enumerate().map(|(i, c)| (c.id.clone(), i as u32)).collect(),
        footnotes: vec![],
        endnotes: vec![],
        reserved: source.and_then(|p|p.main_part().map(|m|p.rels(&m))).unwrap_or_default().into_iter().map(|r|r.id).collect(),
        header_footers: vec![],
        header_footer_rels: vec![],
        preserve_header_footer_refs: source.is_some(),
        legacy_section_refs,
        legacy_empty_raw_refs,
        legacy_empty_first_stories: [legacy_empty_first_stories.0, legacy_empty_first_stories.1],
        empty_first_refs: [None, None],
        effective_header_footer_refs: Default::default(),
        even_odd: settings_page.even_odd,
        user_bookmarks: Default::default(),
        table_styles: vec![],
        index_lines: crate::index::build(crate::index::entries(doc).into_iter().map(|(e, ..)| (e, 0))),
        toc_heads: vec![],
        custom_styles: doc.styles.iter().filter(|s| crate::editor::styles::builtin_level(&s.id).is_none()).map(|s| (s.id.clone(), crate::editor::styles::heading_level(&doc.styles, &s.id))).collect(),
        styles: &doc.styles,
        style_bi: (false, false),
    };
    let body = w.document(doc);
    // Footnote/endnote parts exist iff the body referenced any; their rels
    // are appended after the seeded ones (they need no r:id in the body).
    if !w.footnotes.is_empty() {
        w.rel("footnotes", "footnotes.xml", false);
    }
    if !w.endnotes.is_empty() {
        w.rel("endnotes", "endnotes.xml", false);
    }
    let numbering = w.numbering();
    // 批注 part is only written when the document has comments.
    let comments = (!doc.comments.is_empty()).then(|| w.comments_xml(doc));
    // The package: content types as the writer lists them, then the parts.
    let mut z = pureoffice_opc::Package { content_types: pureoffice_opc::ContentTypes::parse(&w.content_types()).unwrap_or_default(), parts: vec![] };
    let put = |z: &mut pureoffice_opc::Package, name: &str, data: &[u8]| z.parts.push((name.to_string(), std::sync::Arc::new(data.to_vec())));
    put(&mut z, "_rels/.rels", ROOT_RELS.as_bytes());
    put(&mut z, "docProps/core.xml", w.core_props(doc).as_bytes());
    put(&mut z, "docProps/app.xml", APP_PROPS.as_bytes());
    put(&mut z, "word/document.xml", body.as_bytes());
    put(&mut z, "word/_rels/document.xml.rels", w.document_rels().as_bytes());
    put(&mut z, "word/styles.xml", styles_xml(&doc.styles, &w.table_styles).as_bytes());
    put(&mut z, "word/settings.xml", settings_xml(&settings_page, &doc.tracking, &doc.styles).as_bytes());
    put(&mut z, "word/fontTable.xml", FONT_TABLE.as_bytes());
    put(&mut z, "word/numbering.xml", numbering.as_bytes());
    put(&mut z, "word/theme/theme1.xml", THEME.as_bytes());
    for (_, name, xml) in &w.header_footers {
        put(&mut z, &format!("word/{name}"), xml.as_bytes());
    }
    for (part, rels) in &w.header_footer_rels {
        z.set_rels(&format!("word/{part}"), rels);
    }
    if !w.footnotes.is_empty() {
        put(&mut z, "word/footnotes.xml", notes_xml("w:footnotes", "w:footnote", &w.footnotes).as_bytes());
    }
    if !w.endnotes.is_empty() {
        put(&mut z, "word/endnotes.xml", notes_xml("w:endnotes", "w:endnote", &w.endnotes).as_bytes());
    }
    if let Some(part) = comments {
        put(&mut z, "word/comments.xml", part.as_bytes());
    }
    for img in &w.images {
        put(&mut z, &format!("word/media/{}", img.name), &img.bytes);
    }
    for (name, _, xml) in &w.parts {
        put(&mut z, &format!("word/{name}"), xml.as_bytes());
    }
    let bytes = z.write();
    ExportDocx { bytes, missing: w.missing, warnings: w.warnings }
}

struct Media {
    name: String,
    bytes: Vec<u8>,
}

struct Num {
    id: u32,
    abstract_id: u32,
    /// The number its first item shows.
    start: u32,
    /// The `w:ilvl` its items are at.
    level: usize,
}

struct DocxWriter<'a> {
    /// Custom 样式 written to styles.xml (paragraphs reference them): the id
    /// and, for one built on 标题 n, its heading level.
    custom_styles: Vec<(String, Option<u8>)>,
    /// The document's 样式, modified built-ins included.
    styles: &'a [crate::model::StyleDef],
    /// Bold / italic of the style of the paragraph being written.
    style_bi: (bool, bool),
    /// 书签 written so far (a name goes out once; ids after the _Toc ones).
    user_bookmarks: rustc_hash::FxHashSet<String>,
    /// Built-in 表格样式 the body uses (their definitions go to styles.xml).
    table_styles: Vec<&'static str>,
    /// The 索引 an `INDEX` field caches (no page numbers: Word fills them).
    index_lines: Vec<crate::index::IndexLine>,
    /// The headings written so far (level, text), what a `TOC` field caches;
    /// the Nth has the bookmark `_Toc00000N`.
    toc_heads: Vec<(u8, String)>,
    opts: &'a Options<'a>,
    page: &'a PageSetup,
    /// document.xml.rels entries: (rId, type suffix, target, external).
    rels: Vec<(String, &'static str, String, bool)>,
    images: Vec<Media>,
    /// Extra parts under `word/` (charts…): (name, content type, xml).
    parts: Vec<(String, &'static str, String)>,
    nums: Vec<Num>,
    next_num: u32,
    /// How many containers (quote, callout, columns, table) are around what is being written,
    /// and whether the innermost is a quote.
    within: u32,
    quote: bool,
    missing: usize,
    warnings: Vec<String>,
    heading_orders: rustc_hash::FxHashMap<BlockId, String>,
    /// 批注 id → `w:id` (comments.xml order is 0,1,2…).
    comment_ids: rustc_hash::FxHashMap<String, u32>,
    /// `<footnote>`/`<endnote>` inline bodies collected while writing
    /// document.xml — they become the word/footnotes.xml parts.
    footnotes: Vec<String>,
    endnotes: Vec<String>,
    reserved: std::collections::HashSet<String>,
    header_footers: Vec<(&'static str, String, String)>,
    header_footer_rels: Vec<(String, Vec<pureoffice_opc::Rel>)>,
    preserve_header_footer_refs: bool,
    legacy_section_refs: rustc_hash::FxHashMap<String, LegacyHeaderFooterRefs>,
    legacy_empty_raw_refs: LegacyHeaderFooterRefs,
    legacy_empty_first_stories: [Option<crate::page::HeaderFooter>; 2],
    empty_first_refs: [Option<String>; 2],
    effective_header_footer_refs: HeaderFooterRefs,
    even_odd: bool,
}

type HeaderFooterRefs = SectionHeaderFooterRefs;
type LegacyHeaderFooterRefs = [Option<Option<String>>; 6];
const HEADER_FOOTER_SLOTS: [(&str, &str); 6] = [
    ("header", "default"), ("footer", "default"), ("header", "even"),
    ("footer", "even"), ("header", "first"), ("footer", "first"),
];

const REL_OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// Word's text-watermark shape type (`#_x0000_t136`, a plain text path).
const WATERMARK_SHAPETYPE: &str = "<v:shapetype id=\"_x0000_t136\" coordsize=\"21600,21600\" o:spt=\"136\" adj=\"10800\" path=\"m@7,l@8,m@5,21600l@6,21600e\"><v:formulas><v:f eqn=\"sum #0 0 10800\"/><v:f eqn=\"prod #0 2 1\"/><v:f eqn=\"sum 21600 0 @1\"/><v:f eqn=\"sum 0 0 @2\"/><v:f eqn=\"sum 21600 0 @3\"/><v:f eqn=\"if @0 @3 0\"/><v:f eqn=\"if @0 21600 @1\"/><v:f eqn=\"if @0 0 @2\"/><v:f eqn=\"if @0 @4 21600\"/><v:f eqn=\"mid @5 @6\"/><v:f eqn=\"mid @8 @5\"/><v:f eqn=\"mid @7 @8\"/><v:f eqn=\"mid @6 @7\"/><v:f eqn=\"sum @6 0 @5\"/></v:formulas><v:path textpathok=\"t\" o:connecttype=\"custom\" o:connectlocs=\"@9,0;@10,10800;@11,21600;@12,10800\" o:connectangles=\"270,180,90,0\"/><v:textpath on=\"t\" fitshape=\"t\"/><v:handles><v:h position=\"#0,bottomRight\" xrange=\"6629,14971\"/></v:handles><o:lock v:ext=\"edit\" text=\"t\" shapetype=\"t\"/></v:shapetype>";

impl DocxWriter<'_> {
    fn rel(&mut self, kind: &'static str, target: impl Into<String>, external: bool) -> String {
        let id = (1..).map(|i|format!("rId{i}")).find(|id|!self.reserved.contains(id) && !self.rels.iter().any(|r|&r.0==id)).expect("free relationship id");
        self.rels.push((id.clone(), kind, target.into(), external));
        id
    }

    /// Allocate the fixed document parts first so their rIds are stable.
    fn seed_rels(&mut self) {
        self.rel("styles", "styles.xml", false);
        self.rel("settings", "settings.xml", false);
        self.rel("numbering", "numbering.xml", false);
        self.rel("fontTable", "fontTable.xml", false);
        self.rel("theme", "theme/theme1.xml", false);
        if !self.comment_ids.is_empty() {
            self.rel("comments", "comments.xml", false);
        }
    }

    fn header_footer_refs(&mut self, page: &PageSetup, raw: &str, source_hf_refs: Option<&SectionHeaderFooterRefs>) -> String {
        let preserved = self.preserve_header_footer_refs.then(|| pureoffice_opc::xml::parse(raw)).flatten();
        let legacy_refs = self.legacy_section_refs.get(raw).cloned();
        let empty = crate::page::HeaderFooter::default();
        let first_header = page.header_first.as_ref().unwrap_or(&empty);
        let first_footer = page.footer_first.as_ref().unwrap_or(&empty);
        let content = [&page.header, &page.footer,
            if page.even_odd { &page.header_even } else { &page.header },
            if page.even_odd { &page.footer_even } else { &page.footer }, first_header, first_footer];
        let slot_present = [true, true, true, true, page.header_first.is_some(), page.footer_first.is_some()];
        let legacy_empty_first = raw.is_empty() && source_hf_refs.is_none();
        let mut refs = String::new();
        for (index, (kind, slot)) in HEADER_FOOTER_SLOTS.into_iter().enumerate() {
            let mirror_default = slot == "even" && self.even_odd && !page.even_odd;
            let source_index = if mirror_default { index - 2 } else { index };
            let absent_first = slot == "first" && !slot_present[index];
            let unchanged_legacy_first = legacy_empty_first && slot == "first" && slot_present[index]
                && self.legacy_empty_first_stories[index - 4].as_ref().is_some_and(|story| story == content[index]);
            let original = if unchanged_legacy_first { self.legacy_empty_raw_refs[index].as_ref() }
                else { (!absent_first).then(|| preserved.as_ref().and_then(|_| source_hf_refs.map(|refs| &refs[source_index])
                .or_else(|| legacy_refs.as_ref().and_then(|refs| refs[source_index].as_ref())))
                .or_else(|| (legacy_empty_first && slot == "first" && !slot_present[index]).then(|| self.legacy_empty_raw_refs[index].as_ref()).flatten())).flatten() };
            let existing = preserved.as_ref().and_then(|root| root.children.iter().find(|child| child.name == format!("{kind}Reference") && child.attr("type") == Some(slot)));
            if let Some(child) = existing.filter(|_| !mirror_default && !absent_first) {
                refs.push_str(&raw[child.span.0..child.span.1]);
                self.effective_header_footer_refs[index] = child.attr("id").map(str::to_string);
                continue;
            }
            if absent_first {
                let had_reference = self.effective_header_footer_refs[index].is_some() || existing.is_some()
                    || source_hf_refs.is_some_and(|refs| refs[index].is_some())
                    || legacy_refs.as_ref().and_then(|refs| refs[index].as_ref()).is_some_and(Option::is_some)
                    || self.legacy_empty_raw_refs[index].as_ref().is_some_and(Option::is_some);
                if !had_reference { continue; }
                let first_slot = index - 4;
                if let Some(id) = self.empty_first_refs[first_slot].clone() {
                    if self.effective_header_footer_refs[index].as_ref() != Some(&id) {
                        write!(refs, "<w:{kind}Reference w:type=\"{slot}\" r:id=\"{}\"/>", xml(&id)).unwrap();
                    }
                    self.effective_header_footer_refs[index] = Some(id);
                    continue;
                }
            }
            if let Some(original) = original {
                let desired = original.clone();
                if desired == self.effective_header_footer_refs[index] && !mirror_default { continue; }
                if let Some(id) = desired {
                    write!(refs, "<w:{kind}Reference w:type=\"{slot}\" r:id=\"{}\"/>", xml(&id)).unwrap();
                    self.effective_header_footer_refs[index] = Some(id);
                    continue;
                }
            } else if slot == "even" && !self.even_odd {
                continue;
            }
            let part_number = self.header_footers.iter().filter(|(k, _, _)| *k == kind).count() + 1;
            let name = format!("{kind}{part_number}.xml");
            let id = self.rel(kind, &name, false);
            let (tag, style) = if kind == "header" { ("w:hdr", "Header") } else { ("w:ftr", "Footer") };
            let part = name.clone();
            let xml = self.hf_part(tag, style, &part, content[index]);
            self.header_footers.push((kind, name, xml));
            self.effective_header_footer_refs[index] = Some(id.clone());
            if absent_first { self.empty_first_refs[index - 4] = Some(id.clone()); }
            write!(refs, "<w:{kind}Reference w:type=\"{slot}\" r:id=\"{id}\"/>").unwrap();
        }
        refs
    }

    fn hf_part(&mut self, root: &str, style: &str, part: &str, hf: &crate::page::HeaderFooter) -> String {
        let jc = match hf.align.as_str() { "right" => "right", "left" => "left", _ => "center" };
        let mut xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><{root} xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">");
        let field = |instr: &str| -> String {
            format!("<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> {instr} </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r>")
        };
        let mut images: Vec<_> = hf.images.iter().map(|image| {
            let mut offset=image.offset.min(hf.text.len());
            while !hf.text.is_char_boundary(offset) { offset-=1; }
            (offset,image)
        }).collect();
        images.sort_by_key(|(offset, _)| *offset);
        let mut relationships = Vec::new();
        if root == "w:hdr" && self.page.watermark.is_some() {
            // VML needs its namespaces on the part root.
            xml.insert_str(xml.len() - 1, " xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:w10=\"urn:schemas-microsoft-com:office:word\"");
            let mark = self.watermark_xml(&mut relationships);
            xml.push_str(&mark);
        }
        let mut image_index = 0;
        let lines: Vec<_> = hf.text.split('\n').collect();
        let mut line_start = 0;
        for (line_index, line) in lines.iter().enumerate() {
            let line_end = line_start + line.len();
            write!(xml, "<w:p><w:pPr><w:pStyle w:val=\"{style}\"/><w:jc w:val=\"{jc}\"/></w:pPr>").unwrap();
            let mut cursor = line_start;
            while image_index < images.len() && images[image_index].0 <= line_end {
                let (image_offset,image) = images[image_index];
                let requested = image_offset.clamp(line_start, line_end);
                let offset = (line_start..=requested).rev().find(|offset| hf.text.is_char_boundary(*offset)).unwrap_or(line_start);
                push_hf_text(&mut xml, &hf.text[cursor..offset], &field);
                xml.push_str(&self.hf_image(image, &mut relationships, image_index));
                cursor = offset;
                image_index += 1;
            }
            push_hf_text(&mut xml, &hf.text[cursor..line_end], &field);
            if hf.page_number && line_index + 1 == lines.len() {
                if !line.is_empty() && !line.ends_with(' ') { xml.push_str(&run_text("", " ")); }
                xml.push_str(&field("PAGE"));
            }
            xml.push_str("</w:p>");
            line_start = line_end + 1;
        }
        xml.push_str(&format!("</{root}>"));
        if !relationships.is_empty() { self.header_footer_rels.push((part.into(), relationships)); }
        xml
    }

    /// A header/footer picture's bytes: a data URI or a library path.
    fn hf_media(&self, src: &str) -> Option<(&'static str, &'static str, Option<(u32, u32)>, Vec<u8>)> {
        let library = crate::store::Store::root_dir();
        let root = self.opts.library_root.unwrap_or(&library);
        if src.starts_with("http://") || src.starts_with("https://") {
            None
        } else if src.starts_with("data:") {
            decode_inline_image(src).and_then(|(extension, bytes)| {
                let path = std::path::PathBuf::from(format!("inline{extension}"));
                sniff(&path, &bytes).map(|(ext, mime, px)| (ext, mime, px, bytes))
            })
        } else {
            crate::store::own_file(root, src)
                .and_then(|path| crate::store::read_bounded(&path, crate::store::EXPORT_FILE_LIMIT).ok().map(|bytes| (path, bytes)))
                .and_then(|(path, bytes)| sniff(&path, &bytes).map(|(ext, mime, px)| (ext, mime, px, bytes)))
        }
    }

    /// 水印 as Word writes it: a VML `PowerPlusWaterMarkObject` text path or
    /// a washed-out `WordPictureWatermark` picture, centred on the margins
    /// behind the text, in its own header paragraph.
    fn watermark_xml(&mut self, relationships: &mut Vec<pureoffice_opc::Rel>) -> String {
        let Some(wm) = self.page.watermark.clone() else { return String::new() };
        let content_w = self.page.content_w();
        let shape = match &wm {
            crate::page::Watermark::Text { text, font, color, semi, diagonal, size: explicit } => {
                let size = wm.text_size(content_w);
                let width = (text.chars().map(|c| if c.is_ascii() { 0.55 } else { 1. }).sum::<f32>().max(1.) * size).min(content_w * 1.3 * 0.75);
                let rotation = if *diagonal { "rotation:315;" } else { "" };
                let opacity = if *semi { "<v:fill opacity=\".5\"/>" } else { "" };
                format!("{WATERMARK_SHAPETYPE}<v:shape id=\"PowerPlusWaterMarkObject{n}\" o:spid=\"_x0000_s{spid}\" type=\"#_x0000_t136\" style=\"position:absolute;margin-left:0;margin-top:0;width:{width:.1}pt;height:{height:.1}pt;{rotation}z-index:-251654144;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin\" o:allowincell=\"f\" fillcolor=\"#{color:06X}\" stroked=\"f\">{opacity}<v:textpath style=\"font-family:&quot;{}&quot;;font-size:{fs}pt\" string=\"{}\"/><w10:wrap anchorx=\"margin\" anchory=\"margin\"/></v:shape>",
                    xml(font), xml(text), fs = if *explicit > 0. { format!("{explicit}") } else { "1".into() }, n = self.header_footers.len() + 1, spid = 3000 + self.header_footers.len(), height = size * 1.1, color = color & 0xFF_FFFF)
            }
            crate::page::Watermark::Image { src, scale, washout } => {
                let Some((ext, _, natural, bytes)) = self.hf_media(src) else { self.missing += 1; self.warnings.push("水印图片未嵌入".into()); return String::new() };
                let name = format!("watermark{}{}", self.images.len() + 1, ext);
                self.images.push(Media { name: name.clone(), bytes });
                let rid = format!("rIdWm{}", relationships.len() + 1);
                relationships.push(pureoffice_opc::Rel { id: rid.clone(), kind: format!("{REL_OFFICE}/image"), target: format!("word/media/{name}"), external: false });
                let (nw, nh) = natural.map(|(w, h)| (w.max(1) as f32, h.max(1) as f32)).unwrap_or((200., 200.));
                let k = if *scale > 0. { *scale } else { (content_w / nw).min(self.page.content_h() / nh) };
                let wash = if *washout { " gain=\"19661f\" blacklevel=\"22938f\"" } else { "" };
                format!("<v:shape id=\"WordPictureWatermark{n}\" o:spid=\"_x0000_s{spid}\" type=\"#_x0000_t75\" style=\"position:absolute;margin-left:0;margin-top:0;width:{:.1}pt;height:{:.1}pt;z-index:-251653120;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin\" o:allowincell=\"f\"><v:imagedata r:id=\"{rid}\" o:title=\"watermark\"{wash}/><w10:wrap anchorx=\"margin\" anchory=\"margin\"/></v:shape>",
                    nw * k * 0.75, nh * k * 0.75, n = self.header_footers.len() + 1, spid = 3000 + self.header_footers.len())
            }
        };
        format!("<w:p><w:pPr><w:pStyle w:val=\"Header\"/></w:pPr><w:r><w:rPr><w:noProof/></w:rPr><w:pict>{shape}</w:pict></w:r></w:p>")
    }

    fn hf_image(&mut self, image: &crate::page::HeaderFooterImage, relationships: &mut Vec<pureoffice_opc::Rel>, index: usize) -> String {
        let media = self.hf_media(&image.src);
        let Some((ext, _mime, natural, bytes)) = media else {
            self.missing += 1;
            self.warnings.push(format!("页眉页脚图片未嵌入: {}", image.src));
            return String::new();
        };
        let natural = natural.unwrap_or((24, 24));
        let name = format!("hf-image{}{}", self.images.len() + 1, ext);
        self.images.push(Media { name: name.clone(), bytes });
        let rid = format!("rId{}", relationships.len() + 1);
        relationships.push(pureoffice_opc::Rel { id: rid.clone(), kind: format!("{REL_OFFICE}/image"), target: format!("word/media/{name}"), external: false });
        let width = image.width.filter(|value| value.is_finite() && *value > 0.);
        let height = image.height.filter(|value| value.is_finite() && *value > 0.);
        let (width, height) = match (width, height) {
            (Some(width), Some(height)) => (width, height),
            (Some(width), None) => (width, width * natural.1 as f32 / natural.0.max(1) as f32),
            (None, Some(height)) => (height * natural.0.max(1) as f32 / natural.1.max(1) as f32, height),
            (None, None) => (natural.0 as f32, natural.1 as f32),
        };
        let extent = |value: f32| -> u32 { (value * 9525.).round().clamp(1., u32::MAX as f32) as u32 };
        let (cx, cy) = (extent(width), extent(height));
        let crop = image.crop.map(|crop| format!("<a:srcRect l=\"{}\" t=\"{}\" r=\"{}\" b=\"{}\"/>",
            (crop[0].clamp(0., 1.) * 100000.).round() as u32, (crop[1].clamp(0., 1.) * 100000.).round() as u32,
            (crop[2].clamp(0., 1.) * 100000.).round() as u32, (crop[3].clamp(0., 1.) * 100000.).round() as u32)).unwrap_or_default();
        format!("<w:r><w:drawing><wp:inline><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{}\" name=\"HeaderFooterImage{}\"/><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"0\" name=\"HeaderFooterImage{}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{rid}\"/>{crop}<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>", index + 1, index + 1, index + 1)
    }

    // ---------- document.xml ----------

    fn document(&mut self, doc: &Document) -> String {
        self.seed_rels();
        let mut out = String::with_capacity(1 << 16);
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>");
        out.push_str("<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"");
        out.push_str(" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"");
        out.push_str(" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\"");
        out.push_str(" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"");
        out.push_str(" xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"");
        out.push_str(" xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\"");
        // task-44: mc:AlternateContent (text boxes) needs both mc: and v:.
        out.push_str(" xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"");
        out.push_str(" xmlns:v=\"urn:schemas-microsoft-com:vml\"");
        out.push_str(" xmlns:o=\"urn:schemas-microsoft-com:office:office\"");
        let mut has_word_art = false;
        doc.for_each_block(|b| {
            if matches!(&b.kind, BlockKind::TextBox(t) if t.word_art.is_some()) { has_word_art = true; }
        });
        if has_word_art {
            out.push_str(" xmlns:w14=\"http://schemas.microsoft.com/office/word/2010/wordml\" mc:Ignorable=\"w14\"");
        }
        out.push('>');
        // 页面颜色: CT_Document puts w:background before w:body.
        if let Some(c) = self.opts.page.and_then(|p| p.page_color) {
            write!(out, "<w:background w:color=\"{:06X}\"/>", c & 0xFF_FFFF).unwrap();
        }
        out.push_str("<w:body>");
        // A TOC field over zero headings renders as an empty 目录 in Word.
        let mut own = false;
        doc.for_each_block(|b| own |= crate::toc::is_toc(b));
        if self.opts.toc && !own && has_heading(&doc.blocks) {
            out.push_str(&toc_mark(3, true));
        }
        let title = doc.title.text.trim();
        if !title.is_empty() {
            out.push_str(&self.para(&doc.title, "<w:pPr><w:pStyle w:val=\"Title\"/></w:pPr>", None));
        }
        out.push_str(&self.blocks(&doc.blocks, 0));
        // sectPr closes the body (schema order: refs, pgSz, pgMar, cols,
        // titlePg, docGrid).
        out.push_str("<w:sectPr>");
        out.push_str(&self.header_footer_refs(self.page, "", None));
        out.push_str(&sect_children(self.page));
        out.push_str("</w:sectPr>");
        out.push_str("</w:body></w:document>");
        // 目录 fields cache the headings, all known by now.
        while let Some(at) = out.find(TOC_MARK) {
            let arg = at + TOC_MARK.len();
            let toc = self.toc(out[arg..arg + 1].parse().unwrap_or(3), &out[arg + 1..arg + 2] == "1");
            out.replace_range(at..arg + 4, &toc);
        }
        out
    }

    /// A `Section` block → `w:p` with `w:pPr/w:sectPr`: the section that
    /// ends here. `raw` (the imported sectPr verbatim, until the page
    /// dialog edits it) is retained with its source package.
    fn section_break(&mut self, raw: &str, setup: &PageSetup, source_hf_refs: Option<&SectionHeaderFooterRefs>, revision: Option<&SectionRevision>) -> String {
        let refs = self.header_footer_refs(setup, raw, source_hf_refs);
        let mut section = String::from("<w:sectPr");
        if let Some(root) = pureoffice_opc::xml::parse(raw) {
            for (key, value) in &root.attrs { write!(section, " {key}=\"{}\"", xml(value)).unwrap(); }
            section.push('>');
            section.push_str(&refs);
            for child in &root.children {
                if !matches!(child.name.as_str(), "headerReference" | "footerReference") { section.push_str(&raw[child.span.0..child.span.1]); }
            }
        } else {
            section.push('>');
            section.push_str(&refs);
            section.push_str(&sect_children(setup));
        }
        if let Some(revision) = revision {
            // OOXML CT_SectPrBase history excludes header/footer references.
            let previous = if revision.raw.is_empty() { format!("<w:sectPr>{}</w:sectPr>", sect_children(&revision.previous)) } else { revision.raw.clone() };
            let metadata = Tracked { kind: TrackKind::Ins, id: revision.metadata.id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone() };
            write!(section, "<w:sectPrChange{}>{previous}</w:sectPrChange>", revision_attrs(&metadata)).unwrap();
        }
        section.push_str("</w:sectPr>");
        format!("<w:p><w:pPr>{section}</w:pPr></w:p>")
    }

    /// `w:p` with the given pPr fragment ("" for none) over a RichText.
    /// `bookmark` wraps the content in a `_TocNNNNNN` bookmark for PAGEREF.
    fn para(&mut self, text: &RichText, ppr: &str, bookmark: Option<u32>) -> String {
        let mut s = String::from("<w:p>");
        s.push_str(ppr);
        if let Some(id) = bookmark {
            write!(s, "<w:bookmarkStart w:id=\"{id}\" w:name=\"_Toc{id:06}\"/>").unwrap();
        }
        let style = self.style_props(ppr.split_once("<w:pStyle w:val=\"").and_then(|(_, s)| s.split_once('"')).map(|s| s.0));
        // A heading's run that is not bold and doesn't say so outright is bold
        // here all the same (only headings have a bookmark).
        let outer = std::mem::replace(&mut self.style_bi, (style.bold == Some(true) && bookmark.is_none(), style.italic == Some(true)));
        s.push_str(&self.runs(text));
        self.style_bi = outer;
        if let Some(id) = bookmark {
            write!(s, "<w:bookmarkEnd w:id=\"{id}\"/>").unwrap();
        }
        s.push_str("</w:p>");
        s
    }

    /// The custom 样式 of `b` among those written, with its heading level.
    fn custom_style(&self, b: &Block) -> Option<&(String, Option<u8>)> {
        let id = b.ext.as_deref()?.style.as_deref()?;
        self.custom_styles.iter().find(|(s, _)| s == id)
    }

    /// What a paragraph takes from its style (`None`: 正文) as far as the
    /// document's own definitions say; the paragraph has to switch off what
    /// it doesn't want of that.
    fn style_props(&self, id: Option<&str>) -> crate::model::StyleDef {
        self.styles.iter().find(|s| s.id == id.unwrap_or("Normal")).map(|d| crate::editor::styles::resolve(self.styles, d)).unwrap_or_default()
    }

    /// pPr children in schema order: pStyle, numPr, shd, ind, jc.
    fn ppr(&mut self, b: &Block, style: Option<&str>, ilvl: usize, num: Option<u32>) -> String {
        let mut p = String::from("<w:pPr>");
        let ext = b.ext.as_deref();
        // A custom 样式 when the kind brings no style of its own.
        let custom = ext.and_then(|e| e.style.as_deref()).filter(|id| style.is_none() && (*id == "Caption" || self.custom_style(b).is_some()));
        if let Some(s) = style.or(custom) {
            write!(p, "<w:pStyle w:val=\"{}\"/>", xml_attr(s)).unwrap();
        }
        let of_style = self.style_props(style.or(custom));
        let off = |v: Option<f32>| v.is_some_and(|v| v != 0.);
        // A paragraph moved off its style's heading level says so itself (9 = 正文).
        let level = if let BlockKind::Heading { level, .. } = b.kind { Some(level.clamp(1, 9)) } else { None };
        let outline = custom.and_then(|_| self.custom_style(b)).filter(|s| s.1 != level).map(|_| level.map_or(9, |l| l - 1));
        if let Some(num_id) = num {
            write!(p, "<w:numPr><w:ilvl w:val=\"{ilvl}\"/><w:numId w:val=\"{num_id}\"/></w:numPr>").unwrap();
        }
        // 段落边框 (`w:pBdr`, schema order top, left, bottom, right).
        if let Some(bd) = ext.and_then(|e| e.borders.as_ref()) {
            p.push_str("<w:pBdr>");
            for (side, on) in ["top", "left", "bottom", "right"].iter().zip(bd.sides) { if on { p.push_str(&bd.line.ooxml(side)); } }
            p.push_str("</w:pBdr>");
        }
        if let Some(bg) = b.bg.as_ref().and_then(|c| crate::palette::bg_swatch(&c.0)) {
            write!(p, "<w:shd w:val=\"clear\" w:fill=\"{}\"/>", hex6(bg)).unwrap();
        }
        // 制表位.
        if let Some(tabs) = ext.map(|e| &e.tabs).filter(|t| !t.is_empty()) {
            p.push_str("<w:tabs>");
            for t in tabs {
                write!(p, "<w:tab w:val=\"{}\"{} w:pos=\"{}\"/>", t.align.ooxml(), if t.leader == crate::model::TabLeader::None { String::new() } else { format!(" w:leader=\"{}\"", t.leader.ooxml()) }, crate::page::px_to_twips(t.pos)).unwrap();
            }
            p.push_str("</w:tabs>");
        }
        match b.align {
            Align::Left => if of_style.align.as_deref().is_some_and(|a| a != "left") { p.push_str("<w:jc w:val=\"left\"/>") },
            Align::Center => p.push_str("<w:jc w:val=\"center\"/>"),
            Align::Right => p.push_str("<w:jc w:val=\"right\"/>"),
            Align::Justify => p.push_str("<w:jc w:val=\"both\"/>"),
        }
        // M3 段落属性: indents (px→twips) and spacing (`w:line` is 240ths of a line).
        let para = b.para;
        if para.indent_first != 0. || para.indent_left != 0. || para.indent_right != 0. || off(of_style.indent_left) || off(of_style.indent_first) {
            p.push_str("<w:ind");
            if para.indent_left != 0. || off(of_style.indent_left) {
                write!(p, " w:left=\"{}\"", crate::page::px_to_twips(para.indent_left)).unwrap();
            }
            if para.indent_right != 0. {
                write!(p, " w:right=\"{}\"", crate::page::px_to_twips(para.indent_right)).unwrap();
            }
            if para.indent_first != 0. || off(of_style.indent_first) {
                write!(p, " w:firstLine=\"{}\"", crate::page::px_to_twips(para.indent_first)).unwrap();
            }
            p.push_str("/>");
        }
        if para.absolute_line_spacing.is_some() || para.line_spacing != 0. || para.space_before != 0. || para.space_after != 0. || off(of_style.space_before) || off(of_style.space_after) {
            p.push_str("<w:spacing");
            if para.space_before != 0. || off(of_style.space_before) {
                write!(p, " w:before=\"{}\"", crate::page::px_to_twips(para.space_before)).unwrap();
            }
            if para.space_after != 0. || off(of_style.space_after) {
                write!(p, " w:after=\"{}\"", crate::page::px_to_twips(para.space_after)).unwrap();
            }
            if let Some(spacing) = para.absolute_line_spacing {
                write!(p, " w:line=\"{}\" w:lineRule=\"{}\"", spacing.twips(), spacing.rule()).unwrap();
            } else if para.line_spacing != 0. {
                write!(p, " w:line=\"{}\" w:lineRule=\"auto\"", (para.line_spacing * 240.).round() as i32).unwrap();
            }
            p.push_str("/>");
        }
        if let Some(l) = outline { write!(p, "<w:outlineLvl w:val=\"{l}\"/>").unwrap(); }
        if let Some(mark) = &b.paragraph_mark { p.push_str(&paragraph_mark(mark)); }
        if let Some(change) = &b.paragraph_format_revision {
            let m = &change.metadata;
            write!(p, "<w:pPrChange w:id=\"{}\" w:author=\"{}\" w:date=\"{}\">", xml_attr(&m.id), xml_attr(&m.author), xml_attr(&iso_date(&m.date).unwrap_or_else(|| m.date.clone()))).unwrap();
            p.push_str("<w:pPr>");
            p.push_str(&paragraph_format_properties(&change.previous));
            p.push_str("</w:pPr></w:pPrChange>");
        }
        p.push_str("</w:pPr>");
        if p == "<w:pPr></w:pPr>" { String::new() } else { p }
    }

    /// Runs of a RichText; \u{fffc} runs emit their inline object. A marked
    /// 批注 span becomes `w:commentRangeStart/End` + `w:commentReference`.
    fn runs(&mut self, t: &RichText) -> String {
        self.runs_with_art(t, None)
    }

    fn runs_with_art(&mut self, t: &RichText, art: Option<&WordArt>) -> String {
        let mut out = String::new();
        let art_props = art.map(word_art_props);
        if t.text.is_empty() && let Some(art) = art {
            let marks = if art.style_present { Marks { size: Some(art.font_size * 0.75), ..Default::default() } } else { Marks::default() };
            let base = run_props(&marks);
            let base = base.strip_suffix("</w:rPr>").unwrap_or("<w:rPr>");
            let mut props=if art.emit_native_empty_effects || (art.opaque_effect_xml.is_empty()&&art.opaque_empty_effect_runs.is_empty()){art_props.clone().unwrap_or_default()}else{String::new()};props.push_str(&art.opaque_effect_xml.join(""));
            let rpr = format!("{base}{props}</w:rPr>");
            let mut empty=run_text(&rpr, "");
            for raw in &art.opaque_empty_effect_runs { write!(empty,"<w:r>{raw}</w:r>").unwrap(); }
            return empty;
        }
        // 书签 close after their last run here; 域 wrap their result runs.
        // Overlapping bookmarks: a run may carry several names.
        let bm = |m: &Marks| crate::editor::fields::bookmark_names(m).map(str::to_string).collect::<Vec<_>>();
        let last_bm: Vec<(String, usize)> = t.spans().enumerate().flat_map(|(i, (_, m))| bm(m).into_iter().map(move |n| (n, i))).fold(vec![], |mut acc, (n, i)| { match acc.iter_mut().find(|(a, _)| *a == n) { Some(e) => e.1 = i, None => acc.push((n, i)) } acc });
        let mut open_bm: Vec<(String, usize)> = vec![];
        let mut field: Option<(&str, Option<u32>)> = None;
        // What closes the open 域, and the 索引项 that wait for it: fields don't nest here.
        let (mut field_end, mut after_field) = (String::new(), String::new());
        // 索引项: an XE field right after the marked text.
        let xe: Vec<(bool, Option<String>)> = t.spans().map(|(r, m)| (!r.is_empty(), m.ext.as_deref().and_then(|e| e.index.clone()))).collect();
        for (i, (range, marks)) in t.spans().enumerate() {
            let seg = &t.text[range];
            if seg.is_empty() {
                continue;
            }
            for name in bm(marks) {
                if open_bm.iter().any(|(n, _)| *n == name) || !self.user_bookmarks.insert(name.clone()) { continue; }
                let id = 100_000 + self.user_bookmarks.len();
                write!(out, "<w:bookmarkStart w:id=\"{id}\" w:name=\"{}\"/>", xml_attr(&name)).unwrap();
                open_bm.push((name, id));
            }
            let code = marks.field();
            if code != field {
                out.push_str(&std::mem::take(&mut field_end));
                out.push_str(&std::mem::take(&mut after_field));
                if let Some((c, _)) = code {
                    // 修订: a field inserted or deleted whole takes its code along
                    // (as Word writes it); else only the result's changed runs.
                    let mut result = t.spans().skip(i).filter(|(r, _)| !r.is_empty()).map(|(_, m)| m).take_while(|m| m.field() == code);
                    let track = marks.tracked.as_ref().filter(|a| result.all(|m| m.inline.is_none() && m.tracked.as_ref().is_some_and(|b| b.kind == a.kind)));
                    let (open, close, instr) = match track {
                        Some(t) if t.kind == crate::model::TrackKind::Ins => (format!("<w:ins{}>", revision_attrs(t)), "</w:ins>", "w:instrText"),
                        Some(t) => (format!("<w:del{}>", revision_attrs(t)), "</w:del>", "w:delInstrText"),
                        None => (String::new(), "", "w:instrText"),
                    };
                    write!(out, "{open}<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><{instr} xml:space=\"preserve\"> {} </{instr}></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>{close}", xml(c)).unwrap();
                    field_end = format!("{open}<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>{close}");
                }
                field = code;
            }
            let wid = marks.comment.as_ref().and_then(|id| self.comment_ids.get(id)).copied();
            if let Some(id) = wid {
                write!(out, "<w:commentRangeStart w:id=\"{id}\"/>").unwrap();
            }
            if let Some(obj) = &marks.inline {
                out.push_str(&self.inline_obj(obj, marks));
            } else {
                let rpr = if let Some(art) = art {
                    let mut m = marks.clone();
                    if art.style_present { m.size = Some(art.font_size * 0.75); }
                    let opaque=m.word_art_effect_xml.take();
                    let base = run_props(&m);
                    let base = base.strip_suffix("</w:rPr>").unwrap_or("<w:rPr>");
                    let mut props=if opaque.is_some(){String::new()}else{art_props.clone().unwrap_or_default()};if let Some(opaque)=opaque {props.push_str(&opaque.join(""));}
                    format!("{base}{props}</w:rPr>")
                } else { run_props_in(marks, self.style_bi) };
                // 修订 (task-30): wrap the run set in w:ins/w:del.
                let tracked = marks.tracked.as_ref().map(|t| (t.kind, revision_attrs(t)));
                // 拼音指南 (w:ruby) / 带圈字符 (EQ \o\ac) in place of the plain run.
                // (带圈 is a field too, which a tracked 域 can't hold.)
                let ringed = field.is_some() && tracked.is_some() && marks.ext.as_deref().is_some_and(|e| e.enclose.is_some());
                let special = east_asian_runs(&rpr, seg, marks).filter(|_| !ringed);
                let body = match tracked {
                    Some((crate::model::TrackKind::Del, a)) => {
                        // Deleted, its text and code have names of their own.
                        let gone = |s: String| ["t", "instrText"].iter().fold(s, |s, el| { let del = if *el == "t" { "delText" } else { "delInstrText" }; s.replace(&format!("<w:{el} "), &format!("<w:{del} ")).replace(&format!("</w:{el}>"), &format!("</w:{del}>")) });
                        format!("<w:del{a}>{}</w:del>", special.map(gone).unwrap_or_else(|| run_text_el(&rpr, seg, "w:delText")))
                    }
                    Some((crate::model::TrackKind::Ins, a)) => format!("<w:ins{a}>{}</w:ins>", special.unwrap_or_else(|| run_text(&rpr, seg))),
                    None => special.unwrap_or_else(|| run_text(&rpr, seg)),
                };
                match marks.link.as_ref().filter(|u| crate::paste::link_ok(u)) {
                    Some(url) => {
                        let rid = self.rel("hyperlink", url.clone(), true);
                        write!(out, "<w:hyperlink r:id=\"{rid}\" w:history=\"1\">{body}</w:hyperlink>").unwrap();
                    }
                    None => out.push_str(&body),
                }
            }
            if let Some(id) = wid {
                write!(out, "<w:commentRangeEnd w:id=\"{id}\"/><w:r><w:rPr><w:rStyle w:val=\"CommentReference\"/></w:rPr><w:commentReference w:id=\"{id}\"/></w:r>").unwrap();
            }
            if let Some(e) = &xe[i].1 && xe[i + 1..].iter().find(|(seen, _)| *seen).is_none_or(|(_, n)| n.as_ref() != Some(e)) {
                write!(if field.is_some() { &mut after_field } else { &mut out }, "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> {} </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r>", xml(&crate::index::xe_instr(e))).unwrap();
            }
            open_bm.retain(|(n, id)| { let done = last_bm.iter().any(|(m, l)| m == n && *l == i); if done { write!(out, "<w:bookmarkEnd w:id=\"{id}\"/>").unwrap(); } !done });
        }
        out.push_str(&field_end);
        out.push_str(&after_field);
        for (_, id) in open_bm { write!(out, "<w:bookmarkEnd w:id=\"{id}\"/>").unwrap(); }
        if let Some(art)=art { for raw in &art.opaque_empty_effect_runs { write!(out,"<w:r>{raw}</w:r>").unwrap(); } }
        out
    }

    /// word/comments.xml: every 批注 as a `w:comment` (anchored ones get a
    /// w:id document.xml refers back to; resolved is our extra flag Word
    /// keeps inside the comment).
    fn comments_xml(&mut self, doc: &Document) -> String {
        let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
            <w:comments xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">");
        for (i, c) in doc.comments.iter().enumerate() {
            write!(s, "<w:comment w:id=\"{i}\"").unwrap();
            if !c.author.is_empty() {
                write!(s, " w:author=\"{}\"", xml_attr(&c.author)).unwrap();
            }
            if let Some(d) = iso_date(&c.date) {
                write!(s, " w:date=\"{}\"",xml_attr(&d)).unwrap();
            }
            s.push('>');
            let text = if c.resolved { format!("【已解决】{}", c.text) } else { c.text.clone() };
            s.push_str(&self.para(&RichText::plain(&text), "<w:pPr><w:pStyle w:val=\"CommentText\"/></w:pPr>", None));
            s.push_str("</w:comment>");
        }
        s.push_str("</w:comments>");
        s
    }

    /// One \u{fffc} run's inline object as OOXML runs.
    fn inline_obj(&mut self, obj: &Inline, marks: &Marks) -> String {
        let rpr = run_props(marks);
        match &obj.kind {
            InlineKind::Equation(src) => {
                // Real OMML via LaTeX → MathML → OMML (plan §8.6); sources
                // katex can't parse degrade to a plain-text shell.
                omml::latex_to_omml(src).unwrap_or_else(|| format!("<m:oMath><m:r><m:rPr><m:nor/></m:rPr><m:t xml:space=\"preserve\">{}</m:t></m:r></m:oMath>", xml(src)))
            }
            InlineKind::File(f) => self.file_run(f, &rpr),
            InlineKind::Button(b) if b.action == ButtonAction::OpenLink && crate::paste::link_ok(&b.src) => {
                let rid = self.rel("hyperlink", b.src.clone(), true);
                format!("<w:hyperlink r:id=\"{rid}\" w:history=\"1\">{}</w:hyperlink>", run_text(&rpr, &b.text))
            }
            InlineKind::Note(n) => {
                // Modelled note (task-30): body is RichText → a w:footnote's
                // runs inside one w:p; id assigned in document order.
                let body = self.note_body(n);
                let (ref_tag, sink) = if n.end { ("w:endnoteReference", &mut self.endnotes) } else { ("w:footnoteReference", &mut self.footnotes) };
                // task-44: Word convention — body ids start at 1 (0 is the
                // continuationSeparator).
                let id = sink.len() as u32 + 1;
                sink.push(format!("<w:{} w:id=\"{}\"><w:p>{}</w:p>", if n.end { "endnote" } else { "footnote" }, id, body));
                format!("<w:r><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr><{ref_tag} w:id=\"{id}\"/></w:r>")
            }
            InlineKind::Other { tag } if tag == "footnote" || tag == "endnote" => {
                // Raw-preserved note: strip the `<tag id="…">` wrapper and
                // renumber (the imported w:id may clash with the separators).
                // Inner XML = between the first `>` and the closing `</tag`.
                let body = obj.xml.find('>').zip(obj.xml.rfind("</")).map(|(a, b)| obj.xml[a + 1..b].to_string());
                let (ref_tag, sink) = if tag == "footnote" { ("w:footnoteReference", &mut self.footnotes) } else { ("w:endnoteReference", &mut self.endnotes) };
                let id = sink.len() as u32 + 1;
                if let Some(b) = body {
                    sink.push(format!("<w:{tag} w:id=\"{id}\">{b}"));
                }
                format!("<w:r><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr><{ref_tag} w:id=\"{id}\"/></w:r>")
            }
            InlineKind::Reminder(r) => run_text(&rpr, &r.label("，")),
            InlineKind::DocLink(l) => run_text(&rpr, &l.title),
            _ => {
                let (text, link) = crate::docxml::raw_summary(&obj.xml);
                match link.filter(|l| crate::paste::link_ok(l)) {
                    Some(l) => {
                        let rid = self.rel("hyperlink", l, true);
                        format!("<w:hyperlink r:id=\"{rid}\" w:history=\"1\">{}</w:hyperlink>", run_text(&rpr, &text))
                    }
                    None => run_text(&rpr, &text),
                }
            }
        }
    }

    /// A Note's body as the run set of one w:p.
    fn note_body(&mut self, n: &crate::model::NoteBody) -> String {
        let mut s = String::new();
        // w:footnoteRef marker first, then the body runs.
        s.push_str(if n.end { "<w:r><w:endnoteRef/></w:r>" } else { "<w:r><w:footnoteRef/></w:r>" });
        s.push_str(&self.runs(&n.body));
        s
    }

    /// An attachment: hyperlink to the file when it's inside the library,
    /// else just its name (cloud tokens can't be fetched anyway).
    fn file_run(&mut self, f: &FileBlock, rpr: &str) -> String {
        let library = crate::store::Store::root_dir();
        let root = self.opts.library_root.unwrap_or(&library);
        if f.src_kind == "path" && let Some(path) = crate::store::own_file(root, &f.src) {
            let rid = self.rel("hyperlink", format!("file://{}", path.display()), true);
            return format!("<w:hyperlink r:id=\"{rid}\" w:history=\"1\">{}</w:hyperlink>", run_text(rpr, &f.name));
        }
        run_text(rpr, &f.name)
    }

    // ---------- blocks ----------

    /// `depth` is the list nesting level (w:ilvl).
    fn blocks(&mut self, bs: &[Block], depth: usize) -> String {
        let mut out = String::new();
        let mut seq: Option<u32> = None; // numId of the running ordered list
        // The same without what is new: with that rejected the list goes on. A new item with a
        // number leaves it to the one that counts from it.
        let (mut old, mut left): (Option<u32>, Option<u32>) = (None, None);
        for (i, b) in bs.iter().enumerate() {
            let new = match &b.kind { BlockKind::Table(t) => t.all_rows_revised(), _ => b.paragraph_mark.as_ref().filter(|mark| all_revised(b, mark)) }.is_some_and(|mark| mark.kind == TrackKind::Ins);
            if !matches!(b.kind, BlockKind::Ordered { .. }) { left = None; if !new { old = None; } }
            match &b.kind {
                BlockKind::Ordered { seq: explicit } => {
                    let id = match (explicit, left.or(old).filter(|_| !new).or(seq)) {
                        // An explicit start mid-list restarts numbering.
                        (Some(n), _) => {
                            self.new_num(*n, depth)
                        }
                        (None, Some(id)) => id,
                        (None, None) => {
                            self.new_num(1, depth)
                        }
                    };
                    seq = Some(id);
                    if !new { (old, left) = (seq, None); } else if explicit.is_some() { left = seq; }
                    out.push_str(&self.list_item(b, id, depth));
                }
                BlockKind::Bullet => {
                    seq = None;
                    out.push_str(&self.list_item(b, BULLET_NUM, depth));
                }
                BlockKind::Todo { done } => {
                    seq = None;
                    let mut text = RichText::default();
                    text.push(if *done { "☑ " } else { "☐ " }, Marks { tracked: prefix_revision(b, &bs[..i]), ..Default::default() });
                    let mut rest = b.text.clone();
                    if *done {
                        rest.runs.iter_mut().for_each(|r| r.marks.strike = true);
                    }
                    text.append(&rest);
                    let ppr = self.ppr(b, Some(self.list_style()), depth, None);
                    out.push_str(&self.para(&text, &ppr, None));
                    out.push_str(&self.blocks(&b.children, depth + 1));
                }
                BlockKind::Text => {
                    seq = None;
                    if let Some(revision) = &b.move_revision {
                        let kind = if revision.source { "moveFrom" } else { "moveTo" };
                        let range = if revision.source { &revision.from_range } else { &revision.to_range };
                        let metadata = Tracked { kind: TrackKind::Ins, id: revision.run_id.clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone() };
                        let paragraph_mark = Tracked { id: revision.paragraph_id.clone(), ..metadata.clone() };
                        if revision.index == 0 { write!(out, "<w:{kind}RangeStart w:id=\"{}\" w:name=\"{}\" w:author=\"{}\" w:date=\"{}\"/>", xml_attr(range), xml_attr(&revision.name), xml_attr(&metadata.author), xml_attr(&metadata.date)).unwrap(); }
                        write!(out, "<w:p><w:pPr><w:rPr><w:{kind}{}/></w:rPr></w:pPr><w:{kind}{}>", revision_attrs(&paragraph_mark), revision_attrs(&metadata)).unwrap();
                        out.push_str(&self.runs(&b.text));
                        write!(out, "</w:{kind}></w:p>").unwrap();
                        if revision.index + 1 == revision.count { write!(out, "<w:{kind}RangeEnd w:id=\"{}\"/>", xml_attr(range)).unwrap(); }
                        continue;
                    }
                    // 首字下沉: the letter in its own framed paragraph first.
                    let cap = b.ext.as_ref().and_then(|e| e.drop_cap.as_ref()).and_then(|d| {
                        use unicode_segmentation::UnicodeSegmentation;
                        let len = b.text.text.graphemes(true).next().filter(|g| !g.trim().is_empty() && !g.contains('\u{fffc}'))?.len();
                        Some((d, len))
                    });
                    if let Some((d, len)) = cap {
                        let mut letter = b.text.slice(0..len);
                        let size = (f32::from(d.lines.clamp(1, 10)) * 12.6).round();
                        letter.update_marks(0..len, |m| { m.size = Some(size); if let Some(f) = &d.font { m.font = Some(f.clone()); } });
                        let line = (f32::from(d.lines.clamp(1, 10)) * 15.6 * 20.).round();
                        let mark = b.paragraph_mark.as_ref().filter(|mark| all_revised(b, mark)).map(paragraph_mark).unwrap_or_default();
                        let frame = format!("<w:pPr><w:keepNext/><w:framePr w:dropCap=\"{}\" w:lines=\"{}\" w:hSpace=\"{}\" w:wrap=\"around\" w:vAnchor=\"text\" w:hAnchor=\"text\"/><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"{line}\" w:lineRule=\"exact\"/><w:textAlignment w:val=\"baseline\"/>{mark}</w:pPr>", if d.margin { "margin" } else { "drop" }, d.lines.clamp(1, 10), crate::page::px_to_twips(d.distance));
                        out.push_str(&self.para(&letter, &frame, None));
                        let mut rest = Block::new(BlockKind::Text, b.text.slice(len..b.text.len()));
                        (rest.align, rest.para, rest.bg) = (b.align, b.para, b.bg.clone());
                        (rest.paragraph_mark, rest.paragraph_format_revision) = (b.paragraph_mark.clone(), b.paragraph_format_revision.clone());
                        rest.ext = b.ext.as_deref().and_then(|e| e.for_split());
                        let ppr = self.ppr(&rest, None, depth, None);
                        out.push_str(&self.para(&rest.text, &ppr, None));
                        out.push_str(&self.blocks(&b.children, depth));
                        continue;
                    }
                    let ppr = self.ppr(b, self.quote.then_some(QUOTE), depth, None);
                    let mut p = self.para(&b.text, &ppr, None);
                    // 独立成行: Word places it by `m:jc`, not `w:jc`.
                    if b.is_display_equation() && p.matches("<m:oMath>").count() == 1 {
                        p = p.replace("<m:oMath>", &format!("<m:oMathPara><m:oMathParaPr><m:jc m:val=\"{}\"/></m:oMathParaPr><m:oMath>", if b.align == Align::Right { "right" } else { "center" })).replace("</m:oMath>", "</m:oMath></m:oMathPara>");
                    }
                    out.push_str(&p);
                    out.push_str(&self.blocks(&b.children, depth));
                }
                BlockKind::Heading { level, .. } => {
                    seq = None;
                    let level = (*level).clamp(1, 9);
                    self.toc_heads.push((level, b.text.plain_text()));
                    let bookmark = self.toc_heads.len() as u32;
                    let mut text = b.text.clone();
                    if let Some(order) = self.heading_orders.get(&b.id) {
                        let first = text.spans().next().map(|(_, m)| m.clone()).unwrap_or_default();
                        let mut like = Marks { bold: first.bold, italic: first.italic, tracked: prefix_revision(b, &bs[..i]), ..Default::default() };
                        like.set_regular(first.regular());
                        let mut numbered = RichText::default();
                        numbered.push(&format!("{order} "), like);
                        numbered.append(&text);
                        text = numbered;
                    }
                    // A custom 样式 built on a heading stands for it; one made for
                    // body text would lose the heading's look in Word.
                    let own = self.custom_style(b).is_some_and(|s| s.1.is_some());
                    let ppr = self.ppr(b, (!own).then_some(HEADING[level as usize - 1]), depth, None);
                    out.push_str(&self.para(&text, &ppr, Some(bookmark)));
                    out.push_str(&self.blocks(&b.children, depth));
                }
                BlockKind::Code { caption, .. } => {
                    seq = None;
                    if let Some(c) = caption {
                        out.push_str(&self.para(&RichText::plain(c.as_str()), "<w:pPr><w:pStyle w:val=\"Caption\"/></w:pPr>", None));
                    }
                    let ppr = "<w:pPr><w:pStyle w:val=\"Code\"/></w:pPr>";
                    let mut lines = b.text.text.split('\n');
                    // `split` on "" yields one empty line; keep at least one <w:p>.
                    out.push_str(&self.para(&RichText::plain(lines.next().unwrap_or("")), ppr, None));
                    for line in lines {
                        out.push_str(&self.para(&RichText::plain(line), ppr, None));
                    }
                }
                BlockKind::Quote => {
                    seq = None;
                    if b.children.is_empty() {
                        let ppr = self.ppr(b, Some(QUOTE), depth, None);
                        out.push_str(&self.para(&b.text, &ppr, None));
                    }
                    out.push_str(&self.inside(true, |w| w.contents(&b.children, Some(QUOTE), false)));
                }
                BlockKind::Callout { emoji, bg, border, .. } => {
                    seq = None;
                    out.push_str(&self.inside(false, |w| w.callout(b, emoji, bg.as_ref(), border.as_ref())));
                }
                BlockKind::Divider => {
                    seq = None;
                    write!(out, "<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"D9D9D9\"/></w:pBdr>{}</w:pPr></w:p>", b.paragraph_mark.as_ref().map(paragraph_mark).unwrap_or_default()).unwrap();
                }
                BlockKind::PageBreak => {
                    seq = None;
                    let end = b.paragraph_mark.as_ref().map(|mark| format!("<w:pPr>{}</w:pPr>", paragraph_mark(mark))).unwrap_or_default();
                    write!(out, "<w:p>{end}{}</w:p>", revised(b.paragraph_mark.as_ref(), |_| "<w:r><w:br w:type=\"page\"/></w:r>".into())).unwrap();
                }
                BlockKind::Section { setup, raw, source_hf_refs } => {
                    seq = None;
                    out.push_str(&self.section_break(raw, setup, source_hf_refs.as_deref(), b.section_revision.as_ref()));
                }
                BlockKind::TextBox(t) => {
                    seq = None;
                    out.push_str(&self.textbox(b, t));
                }
                BlockKind::Chart(c) => {
                    seq = None;
                    out.push_str(&self.chart(b, c));
                }
                BlockKind::Image { src, width, height, caption, crop, .. } => {
                    seq = None;
                    out.push_str(&self.image(b, src, *width, *height, *crop));
                    if let Some(c) = caption {
                        let mut text = RichText::default();
                        text.push(c, Marks { tracked: b.paragraph_mark.clone(), ..Default::default() });
                        out.push_str(&self.para(&text, &format!("<w:pPr><w:pStyle w:val=\"Caption\"/>{}</w:pPr>", b.paragraph_mark.as_ref().map(paragraph_mark).unwrap_or_default()), None));
                    }
                }
                BlockKind::Table(t) => {
                    seq = None;
                    out.push_str(&self.inside(false, |w| w.table(t, b.ext.as_ref().and_then(|e| e.table.as_ref()))));
                }
                BlockKind::Grid | BlockKind::Column { .. } => {
                    seq = None;
                    // Grid → single-row table; a stray Column degrades to content.
                    if matches!(b.kind, BlockKind::Grid) {
                        out.push_str(&self.inside(false, |w| w.grid(b)));
                    } else {
                        out.push_str(&self.blocks(&b.children, depth));
                    }
                }
                BlockKind::SubPageList => {
                    seq = None;
                    let ppr = format!("<w:pPr><w:pStyle w:val=\"ListParagraph\"/><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"{BULLET_NUM}\"/></w:numPr></w:pPr>");
                    for t in self.opts.sub_pages {
                        out.push_str(&self.para(&RichText::plain(crate::model::display_title(t)), &ppr, None));
                    }
                }
                BlockKind::Countdown(c) => {
                    seq = None;
                    let ppr = self.ppr(b, None, depth, None);
                    out.push_str(&self.para(&RichText::plain(format!("⏳ 倒计时 {:.0} 秒", c.duration)), &ppr, None));
                }
                BlockKind::File(f) => {
                    seq = None;
                    out.push_str("<w:p>");
                    out.push_str(&self.ppr(b, None, depth, None));
                    out.push_str(&self.file_run(f, &run_props(&Marks::default())));
                    out.push_str("</w:p>");
                }
                BlockKind::Raw { tag, xml: raw } if tag == crate::index::TAG => {
                    seq = None;
                    out.push_str(&self.index_field(crate::index::columns(raw)));
                }
                BlockKind::Raw { tag, xml: raw } if tag == crate::toc::TAG => {
                    seq = None;
                    out.push_str(&toc_mark(crate::toc::levels(raw), false));
                }
                BlockKind::Raw { tag, xml } => {
                    seq = None;
                    self.warnings.push(format!("跳过未识别块 <{tag}>"));
                    let (text, _) = crate::docxml::raw_summary(xml);
                    if !text.is_empty() {
                        let ppr = self.ppr(b, None, depth, None);
                        out.push_str(&self.para(&RichText::plain(&text), &ppr, None));
                    }
                }
            }
        }
        out
    }

    /// Bullet / ordered item plus its nested children one level deeper.
    fn list_item(&mut self, b: &Block, num_id: u32, depth: usize) -> String {
        let ppr = self.ppr(b, Some(self.list_style()), depth, Some(num_id));
        let mut s = self.para(&b.text, &ppr, None);
        s.push_str(&self.blocks(&b.children, depth + 1));
        s
    }

    fn list_style(&self) -> &'static str { if self.quote { QUOTE } else { "ListParagraph" } }

    /// What `f` writes for a container.
    fn inside(&mut self, quote: bool, f: impl FnOnce(&mut Self) -> String) -> String {
        let around = (std::mem::replace(&mut self.quote, quote), self.within);
        self.within += 1;
        let s = f(self);
        (self.quote, self.within) = around;
        s
    }

    /// The blocks in a quote, a callout or a table cell: lists as in the body,
    /// other text as plain paragraphs (of `style`).
    fn contents(&mut self, bs: &[Block], style: Option<&str>, bold: bool) -> String {
        let mut s = String::new();
        for run in bs.chunk_by(|a, b| a.kind.is_list() && b.kind.is_list()) {
            let b = &run[0];
            if b.kind.is_list() && bold {
                let mut run = run.to_vec();
                run.iter_mut().for_each(embolden);
                s.push_str(&self.blocks(&run, 0));
            } else if b.kind.is_list() || !b.kind.has_text() {
                s.push_str(&self.blocks(run, 0));
            } else {
                let mut text = b.text.clone();
                if bold { text.runs.iter_mut().for_each(|r| r.marks.bold = true); }
                let ppr = self.ppr(b, style, 0, None);
                s.push_str(&self.para(&text, &ppr, None));
                s.push_str(&self.blocks(&b.children, 0));
            }
        }
        s
    }

    /// A list at nesting `level` that begins with `start`.
    fn new_num(&mut self, start: u32, level: usize) -> u32 {
        let id = self.next_num;
        self.next_num += 1;
        self.nums.push(Num { id, abstract_id: 1 + self.within, start, level });
        id
    }

    // ---------- callout / grid / table / image ----------

    fn callout(&mut self, b: &Block, emoji: &str, bg: Option<&ColorName>, border: Option<&ColorName>) -> String {
        let fill = bg.and_then(|c| crate::palette::callout_bg(&c.0)).map(hex6).unwrap_or_else(|| "F5F6F7".into());
        let edge = border.and_then(|c| crate::palette::callout_border(&c.0)).map(hex6).unwrap_or_else(|| "EFF0F1".into());
        let w = crate::page::px_to_twips(self.page.content_w());
        let mut s = String::from("<w:tbl><w:tblPr><w:tblW w:w=\"5000\" w:type=\"pct\"/><w:tblBorders>");
        for side in ["top", "left", "bottom", "right"] {
            write!(s, "<w:{side} w:val=\"single\" w:sz=\"8\" w:color=\"{edge}\"/>").unwrap();
        }
        s.push_str("</w:tblBorders><w:tblCellMar><w:top w:w=\"113\" w:type=\"dxa\"/><w:left w:w=\"170\" w:type=\"dxa\"/><w:bottom w:w=\"113\" w:type=\"dxa\"/><w:right w:w=\"170\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr>");
        write!(s, "<w:tblGrid><w:gridCol w:w=\"{w}\"/></w:tblGrid><w:tr><w:tc><w:tcPr>").unwrap();
        write!(s, "<w:tcW w:w=\"{w}\" w:type=\"dxa\"/><w:shd w:val=\"clear\" w:fill=\"{fill}\"/>").unwrap();
        s.push_str("</w:tcPr>");
        s.push_str(&self.para(&RichText::plain(emoji), "", None));
        if b.children.is_empty() {
            s.push_str(&self.para(&b.text, "", None));
        }
        s.push_str(&self.contents(&b.children, None, false));
        end_cell(&mut s);
        s.push_str("</w:tr></w:tbl>");
        s
    }

    /// 分栏 → a one-row fixed table; each Column's children in one cell.
    fn grid(&mut self, b: &Block) -> String {
        let total: f32 = b.children.iter().map(|c| match c.kind { BlockKind::Column { ratio } => ratio.max(0.01), _ => 1. }).sum();
        let content = self.page.content_w();
        let col = |c: &Block| -> i32 {
            let ratio = match c.kind { BlockKind::Column { ratio } => ratio.max(0.01), _ => 1. };
            crate::page::px_to_twips(content * ratio / total)
        };
        let mut s = String::from("<w:tbl><w:tblPr><w:tblW w:w=\"0\" w:type=\"auto\"/><w:tblBorders>");
        for side in ["top", "left", "bottom", "right"] {
            write!(s, "<w:{side} w:val=\"none\" w:sz=\"0\"/>").unwrap();
        }
        s.push_str("</w:tblBorders><w:tblLayout w:type=\"fixed\"/></w:tblPr><w:tblGrid>");
        for c in &b.children {
            write!(s, "<w:gridCol w:w=\"{}\"/>", col(c)).unwrap();
        }
        s.push_str("</w:tblGrid><w:tr>");
        for c in &b.children {
            write!(s, "<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/></w:tcPr>", col(c)).unwrap();
            s.push_str(&self.blocks(&c.children, 0));
            end_cell(&mut s);
        }
        s.push_str("</w:tr></w:tbl>");
        s
    }

    fn table(&mut self, t: &Table, look: Option<&crate::model::TableLook>) -> String {
        let content = self.page.content_w().max(50.);
        let widths_total: f32 = t.col_widths.iter().sum::<f32>().max(1.);
        let col_w: Vec<i32> = t.col_widths.iter().map(|w| crate::page::px_to_twips(if t.has_column_revisions() { *w } else { content * w / widths_total })).collect();
        // 表格样式: the style carries borders, fills and the bold parts.
        let styled = look.and_then(|l| crate::table_style::table_style(&l.style).map(|d| (l, d)));
        if let Some((_, d)) = styled && !self.table_styles.contains(&d.id) { self.table_styles.push(d.id); }
        let plain = crate::table_style::is_plain(look);
        let mut s = String::from("<w:tbl><w:tblPr>");
        if !plain { write!(s, "<w:tblStyle w:val=\"{}\"/>", styled.map_or("TableGrid", |(_, d)| d.id)).unwrap(); }
        s.push_str("<w:tblW w:w=\"0\" w:type=\"auto\"/>");
        if styled.is_none() {
            s.push_str("<w:tblBorders>");
            for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
                if plain { write!(s, "<w:{side} w:val=\"none\" w:sz=\"0\"/>").unwrap(); } else { write!(s, "<w:{side} w:val=\"single\" w:sz=\"4\" w:color=\"D9D9D9\"/>").unwrap(); }
            }
            s.push_str("</w:tblBorders>");
        }
        s.push_str("<w:tblLayout w:type=\"fixed\"/>");
        s.push_str(&styled.map_or_else(|| "<w:tblLook w:val=\"04A0\"/>".to_string(), |(l, _)| crate::table_style::tbl_look_xml(t, l)));
        s.push_str("</w:tblPr><w:tblGrid>");
        let grid_widths = t.column_grid.as_ref().map_or(col_w.as_slice(), |grid| grid.current.as_slice());
        for w in grid_widths {
            write!(s, "<w:gridCol w:w=\"{w}\"/>").unwrap();
        }
        if let Some(grid) = &t.column_grid {
            write!(s, "<w:tblGridChange w:id=\"{}\"><w:tblGrid>", xml_attr(&grid.id)).unwrap();
            for width in &grid.previous { write!(s, "<w:gridCol w:w=\"{width}\"/>").unwrap(); }
            s.push_str("</w:tblGrid></w:tblGridChange>");
        }
        s.push_str("</w:tblGrid>");
        for (r, row) in t.rows.iter().enumerate() {
            s.push_str("<w:tr>");
            let revision = t.row_revisions.get(r).and_then(Option::as_ref);
            if r < t.header_rows || revision.is_some() {
                s.push_str("<w:trPr>");
                if r < t.header_rows { s.push_str("<w:tblHeader/>"); }
                if let Some(revision) = revision {
                    let tag = if revision.kind == crate::model::TrackKind::Ins { "ins" } else { "del" };
                    write!(s, "<w:{tag}{}/>", revision_attrs(revision)).unwrap();
                }
                s.push_str("</w:trPr>");
            }
            for (c, cell) in row.iter().enumerate() {
                if cell.is_covered() {
                    // Covered horizontally (gridSpan): omit the slot entirely.
                    // Covered vertically: emit the vMerge continuation cell.
                    let (or, oc) = t.origin(r, c);
                    if or < r {
                        let origin = &t.rows[or][oc];
                        write!(s, "<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/>", col_w[c]).unwrap();
                        if origin.colspan > 1 {
                            write!(s, "<w:gridSpan w:val=\"{}\"/>", origin.colspan).unwrap();
                        }
                        s.push_str("<w:vMerge/></w:tcPr><w:p/></w:tc>");
                    }
                    continue;
                }
                s.push_str("<w:tc><w:tcPr>");
                let w: i32 = col_w[c..(c + cell.colspan as usize).min(col_w.len())].iter().sum();
                write!(s, "<w:tcW w:w=\"{w}\" w:type=\"dxa\"/>").unwrap();
                if cell.colspan > 1 {
                    write!(s, "<w:gridSpan w:val=\"{}\"/>", cell.colspan).unwrap();
                }
                if cell.rowspan > 1 {
                    s.push_str("<w:vMerge w:val=\"restart\"/>");
                }
                if let Some(bg) = cell.bg.as_ref().and_then(|n| crate::palette::bg_swatch(&n.0)) {
                    write!(s, "<w:shd w:val=\"clear\" w:fill=\"{}\"/>", hex6(bg)).unwrap();
                }
                if cell.vertical { s.push_str("<w:textDirection w:val=\"tbRl\"/>"); }
                if let Some(v) = &cell.valign {
                    let v = match v.as_str() { "center" | "middle" => "center", "bottom" => "bottom", _ => "top" };
                    write!(s, "<w:vAlign w:val=\"{v}\"/>").unwrap();
                }
                if let Some(border) = cell.border.as_ref().and_then(|n| crate::palette::bg_swatch(&n.0)) {
                    write!(s, "<w:tcBorders><w:top w:val=\"single\" w:sz=\"4\" w:color=\"{0}\"/><w:left w:val=\"single\" w:sz=\"4\" w:color=\"{0}\"/><w:bottom w:val=\"single\" w:sz=\"4\" w:color=\"{0}\"/><w:right w:val=\"single\" w:sz=\"4\" w:color=\"{0}\"/></w:tcBorders>", hex6(border)).unwrap();
                }
                if let Some(revision) = t.column_revisions.get(c).and_then(Option::as_ref) {
                    let tag = if revision.deleted { "cellDel" } else { "cellIns" };
                    let tracked = crate::model::Tracked { kind: if revision.deleted { crate::model::TrackKind::Del } else { crate::model::TrackKind::Ins }, id: revision.cell_ids[r].clone(), author: revision.metadata.author.clone(), date: revision.metadata.date.clone() };
                    write!(s, "<w:{tag}{}/>", revision_attrs(&tracked)).unwrap();
                }
                s.push_str("</w:tcPr>");
                let bold = r < t.header_rows || (t.header_col && c == 0);
                s.push_str(&self.contents(&cell.blocks, None, bold));
                end_cell(&mut s);
            }
            s.push_str("</w:tr>");
        }
        s.push_str("</w:tbl>");
        s
    }

    /// w:drawing + media registration. Remote images stay links; data URIs
    /// and library paths are embedded.
    fn image(&mut self, b: &Block, src: &str, width: Option<f32>, height: Option<f32>, crop: Option<[f32; 4]>) -> String {
        if src.starts_with("http://") || src.starts_with("https://") {
            // Remote images are not embedded: keep a clickable link.
            let rid = self.rel("hyperlink", src.to_string(), true);
            let ppr = self.ppr(b, None, 0, None);
            return format!("<w:p>{ppr}<w:hyperlink r:id=\"{rid}\" w:history=\"1\">{}</w:hyperlink></w:p>", revised(b.paragraph_mark.as_ref(), |del| run_text_el("", src, if del { "w:delText" } else { "w:t" })));
        }
        let library = crate::store::Store::root_dir();
        let root = self.opts.library_root.unwrap_or(&library);
        let media = if src.starts_with("data:") {
            decode_inline_image(src).and_then(|(extension,bytes)| {
                let path=std::path::PathBuf::from(format!("inline{extension}"));
                sniff(&path,&bytes).map(|(ext,mime,px)|(ext,mime,px,bytes))
            })
        } else {
            crate::store::own_file(root, src)
                .and_then(|p| crate::store::read_bounded(&p, crate::store::EXPORT_FILE_LIMIT).ok().map(|bytes| (p, bytes)))
                .and_then(|(p, bytes)| {
                    let (ext, mime, px) = sniff(&p, &bytes)?;
                    Some((ext, mime, px, bytes))
                })
        };
        let Some((ext, _mime, natural, bytes)) = media else {
            self.missing += 1;
            self.warnings.push(format!("图片未嵌入: {src}"));
            return String::new();
        };
        let name = format!("image{}{}", self.images.len() + 1, ext);
        let rid = self.rel("image", format!("media/{name}"), false);
        self.images.push(Media { name, bytes });
        // Display size: explicit w/h (px of the visible part) else natural.
        let seen = crop.filter(|c| src_rect_from_body_crop(*c).is_some()).unwrap_or([0., 0., 1., 1.]);
        let natural = natural.map(|(w, h)| (w.max(1) as f32 * (seen[2] - seen[0]), h.max(1) as f32 * (seen[3] - seen[1])));
        let (mut w_px, mut h_px) = match (width, height) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => natural.map(|(nw, nh)| (w, w * nh / nw)).unwrap_or((w, w)),
            (None, Some(h)) => natural.map(|(nw, nh)| (h * nw / nh, h)).unwrap_or((h, h)),
            (None, None) => natural.unwrap_or((400., 300.)),
        };
        // Fit inside the text column.
        let max_px = self.page.content_w();
        if w_px > max_px {
            h_px *= max_px / w_px;
            w_px = max_px;
        }
        let (cx, cy) = ((w_px * 9525.) as u32, (h_px * 9525.) as u32);
        let src_rect = crop.and_then(src_rect_from_body_crop).map(|c| {
            format!("<a:srcRect l=\"{}\" t=\"{}\" r=\"{}\" b=\"{}\"/>",
                (c[0] * 100000.).round() as u32, (c[1] * 100000.).round() as u32,
                (c[2] * 100000.).round() as u32, (c[3] * 100000.).round() as u32)
        }).unwrap_or_default();
        let doc_pr = self.images.len();
        let mut ppr = self.ppr(b, None, 0, None);
        if matches!(b.kind, BlockKind::Image { caption: Some(_), .. }) {
            // Keep the picture with its caption below; the importer reads this to
            // tell the image's caption from one introducing a following table or code.
            if ppr.is_empty() { ppr = "<w:pPr><w:keepNext/></w:pPr>".into(); } else { ppr.insert_str("<w:pPr>".len(), "<w:keepNext/>"); }
        }
        let pic = format!(
            "<a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
             <pic:pic><pic:nvPicPr><pic:cNvPr id=\"0\" name=\"media\"/><pic:cNvPicPr/></pic:nvPicPr>\
             <pic:blipFill><a:blip r:embed=\"{rid}\"/>{src_rect}<a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
             <pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>\
             <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>\
             </a:graphicData></a:graphic>"
        );
        if let Some(wrap) = image_wrap(b) {
            // wp:anchor for 环绕图 (task-30): positioned relative to the
            // paragraph's column / vertical — Word floats it and routes text.
            let behind = wrap == crate::model::ImageWrap::Behind;
            let rel_h: u32 = if behind { 0 } else { 251658240 };
            let wrap_el = wrap.elem();
            let wrap_attr = |a: &'static str| if a == "wrapSquare" || a == "wrapTight" { " w:wrapText=\"largest\"" } else { "" };
            return format!(
                "<w:p>{}{}</w:p>",
                ppr,
                revised(b.paragraph_mark.as_ref(), |_| format!("<w:r><w:drawing>\
                 <wp:anchor distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\" simplePos=\"0\" relativeHeight=\"{rel_h}\" behindDoc=\"{}\" locked=\"0\" layoutInCell=\"1\" allowOverlap=\"1\">\
                 <wp:simplePos x=\"0\" y=\"0\"/>\
                 <wp:positionH relativeFrom=\"column\"><wp:posOffset>0</wp:posOffset></wp:positionH>\
                 <wp:positionV relativeFrom=\"paragraph\"><wp:posOffset>0</wp:posOffset></wp:positionV>\
                 <wp:extent cx=\"{cx}\" cy=\"{cy}\"/>\
                 <wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/>\
                 <{wrap_el}{}/><wp:docPr id=\"{doc_pr}\" name=\"图片 {doc_pr}\"/>\
                 <wp:cNvGraphicFramePr/><wp:graphicFrameLocks xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" noChangeAspect=\"1\"/>\
                 {pic}</wp:anchor></w:drawing></w:r>",
                behind as i32,
                wrap_attr(wrap_el)))
            )
        }
        format!(
            "<w:p>{}{}</w:p>",
            ppr,
            revised(b.paragraph_mark.as_ref(), |_| format!("<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">\
             <wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{doc_pr}\" name=\"图片 {doc_pr}\"/>\
             {pic}</wp:inline></w:drawing></w:r>"))
        )
    }

    /// 文本框/形状 (task-35): w:drawing > mc:AlternateContent with a
    /// DrawingML `wps:wsp` (txbxContent) choice and a VML `v:shape` fallback.
    fn textbox(&mut self, b: &Block, t: &crate::model::TextBox) -> String {
        let w_px = t.w.unwrap_or(200.);
        let h_px = t.h.unwrap_or(80.);
        let (cx, cy) = ((w_px * 9525.) as u32, (h_px * 9525.) as u32);
        let body = self.runs_with_art(&b.text, t.word_art.as_ref());
        let sppr_fill = t.fill.as_ref().map(|c| format!("<a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill>", textbox_fill_hex(&c.0))).unwrap_or_else(|| "<a:noFill/>".into());
        let ln = match &t.stroke {
            Some(c) => format!("<a:ln w=\"{}\"><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill></a:ln>", (t.stroke_w.max(0.5) * 12700.) as u32, color_hex(&c.0)),
            None if t.stroke_w > 0. => format!("<a:ln w=\"{}\"><a:solidFill><a:srgbClr val=\"000000\"/></a:solidFill></a:ln>", (t.stroke_w * 12700.) as u32),
            None => "<a:ln><a:noFill/></a:ln>".into(),
        };
        // VML fallback: plain v:shape (rect-ish) with style attrs.
        let fill_attr = t.fill.as_ref().map(|c| format!(" fillcolor=\"#{}\"", textbox_fill_hex(&c.0))).unwrap_or_default();
        let stroke_attr = t.stroke.as_ref().map(|c| format!(" strokecolor=\"#{}\"", color_hex(&c.0))).unwrap_or_default();
        let stroked = if t.stroke.is_some() || t.stroke_w > 0. { "t" } else { "f" };
        let vml = format!(
            "<v:shape id=\"tb{}\" o:spid=\"_x0000_s{}\" type=\"#_x0000_t75\" style=\"width:{}pt;height:{}pt\"{fill_attr}{stroke_attr} stroked=\"{stroked}\">\
             <v:textbox{}><w:txbxContent><w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape>",
            self.images.len() + 1,
            1026 + self.images.len() as u32,
            w_px * 0.75,
            h_px * 0.75,
            if t.vertical { " style=\"layout-flow:vertical-ideographic\"" } else { "" },
            xml(&b.text.plain_text())
        );
        let warp=t.word_art.as_ref().and_then(|a|a.opaque_warp_xml.clone()).or_else(||t.word_art.as_ref().filter(|a|a.warp!=WordArtWarp::None).map(|a| {
            let mut adjustments=String::new(); if let Some(v)=a.warp_amount {write!(adjustments,r#"<a:gd name="{}" fmla="val {}"/>"#,if a.warp==WordArtWarp::Wave {"adj1"} else {"adj"},(v*100000.).round() as i32).unwrap();}
            if a.warp==WordArtWarp::Wave && a.warp_shift!=0. {write!(adjustments,r#"<a:gd name="adj2" fmla="val {}"/>"#,(a.warp_shift*100000.).round() as i32).unwrap();}
            format!(r#"<a:prstTxWarp prst="{}"><a:avLst>{adjustments}</a:avLst></a:prstTxWarp>"#,a.warp.name())
        })).unwrap_or_default();
        let wps = format!(
            "<wps:wsp><wps:cNvSpPr txBox=\"1\"/><wps:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>\
             <a:prstGeom prst=\"{}\"><a:avLst/></a:prstGeom>{sppr_fill}{ln}</wps:spPr>\
             <wps:txbx><w:txbxContent><w:p>{}</w:p></w:txbxContent></wps:txbx>\
             <wps:bodyPr rot=\"0\" spcFirstLastPara=\"0\" vertOverflow=\"overflow\" horzOverflow=\"overflow\" vert=\"{}\" wrap=\"none\" lIns=\"91440\" tIns=\"45720\" rIns=\"91440\" bIns=\"45720\" numCol=\"1\" spcCol=\"0\" rtlCol=\"0\" anchor=\"t\">{warp}</wps:bodyPr></wps:wsp>",
            t.shape.name(),
            body,
            if t.vertical { "eaVert" } else { "horz" }
        );
        let graphic = format!(
            "<a:graphic><a:graphicData uri=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\">{wps}</a:graphicData></a:graphic>"
        );
        let doc_pr = self.images.len() + 900;
        let ppr = self.ppr(b, None, 0, None);
        let drawing = if let Some(wrap) = t.wrap {
            let behind = wrap == crate::model::ImageWrap::Behind;
            let wrap_el = wrap.elem();
            format!(
                "<wp:anchor distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\" simplePos=\"0\" relativeHeight=\"251658240\" behindDoc=\"{}\" locked=\"0\" layoutInCell=\"1\" allowOverlap=\"1\">\
                 <wp:simplePos x=\"0\" y=\"0\"/>\
                 <wp:positionH relativeFrom=\"column\"><wp:posOffset>{}</wp:posOffset></wp:positionH>\
                 <wp:positionV relativeFrom=\"paragraph\"><wp:posOffset>{}</wp:posOffset></wp:positionV>\
                 <wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/>\
                 <{wrap_el}/><wp:docPr id=\"{doc_pr}\" name=\"文本框 {doc_pr}\"/><wp:cNvGraphicFramePr/>\
                 {graphic}</wp:anchor>",
                behind as i32, (t.pos.0 * 9525.).round() as i64, (t.pos.1 * 9525.).round() as i64
            )
        } else {
            format!(
                "<wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">\
                 <wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{doc_pr}\" name=\"文本框 {doc_pr}\"/>\
                 {graphic}</wp:inline>"
            )
        };
        format!(
            "<w:p>{ppr}<w:r><mc:AlternateContent>\
             <mc:Choice xmlns:wps=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\" Requires=\"wps\">\
             <w:drawing>{drawing}</w:drawing></mc:Choice>\
             <mc:Fallback><w:pict>{vml}</w:pict></mc:Fallback>\
             </mc:AlternateContent></w:r></w:p>"
        )
    }

    /// 图表: a `word/charts/chartN.xml` part (the shared `c:chartSpace`
    /// writer) referenced by an inline `c:chart` graphic frame.
    fn chart(&mut self, b: &Block, c: &crate::model::ChartBlock) -> String {
        let n = self.parts.iter().filter(|p| p.0.starts_with("charts/")).count() + 1;
        let name = format!("charts/chart{n}.xml");
        self.parts.push((name.clone(), "application/vnd.openxmlformats-officedocument.drawingml.chart+xml", c.chart.to_xml()));
        let rid = self.rel("chart", name, false);
        let (cx, cy) = ((c.w.max(1.) * 9525.) as u64, (c.h.max(1.) * 9525.) as u64);
        let ppr = self.ppr(b, None, 0, None);
        format!("<w:p>{ppr}<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/><wp:docPr id=\"{}\" name=\"图表 {n}\"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"><c:chart xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" r:id=\"{rid}\"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>", 1200 + n)
    }

    // ---------- INDEX field ----------

    /// `INDEX` spanning one paragraph per cached line (sub-entries indented);
    /// "未找到索引项。" when nothing is marked.
    fn index_field(&mut self, columns: u8) -> String {
        let mut lines: Vec<(u8, String)> = self.index_lines.iter().map(|l| (l.level, crate::index::line_text(l))).collect();
        if lines.is_empty() { lines.push((1, "未找到索引项。".into())); }
        let n = lines.len();
        let mut s = String::new();
        for (i, (level, text)) in lines.into_iter().enumerate() {
            write!(s, "<w:p><w:pPr><w:ind w:left=\"{}\" w:hanging=\"200\"/></w:pPr>", 200 + (level as u32 - 1) * 200).unwrap();
            if i == 0 { write!(s, "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> {} </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>", xml(&crate::index::instr(columns))).unwrap(); }
            write!(s, "<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r>", xml(&text)).unwrap();
            if i + 1 == n { s.push_str("<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>"); }
            s.push_str("</w:p>");
        }
        s
    }

    // ---------- TOC field ----------

    /// `TOC \o "1-3" \h \z \u` inside a sdt, with cached PAGEREF entries so
    /// the .docx already shows a 目录 before Word regenerates it (F9).
    /// Bookmarks are `_Toc00000N` for the Nth heading, matching `para`.
    fn toc(&self, levels: u8, title: bool) -> String {
        let instr = xml(&crate::toc::instr(levels));
        let heads: Vec<(usize, &(u8, String))> = self.toc_heads.iter().enumerate().filter(|(_, (level, _))| *level <= levels).collect();
        let mut s = String::from("<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val=\"Table of Contents\"/><w:docPartUnique/></w:docPartObj></w:sdtPr><w:sdtContent>");
        if title { s.push_str("<w:p><w:pPr><w:pStyle w:val=\"TOCHeading\"/><w:jc w:val=\"center\"/></w:pPr><w:r><w:t>目录</w:t></w:r></w:p>"); }
        let n = heads.len();
        for (i, (at, (level, title))) in heads.into_iter().enumerate() {
            let style = format!("TOC{}", level.clamp(&1, &9));
            let bid = at + 1;
            s.push_str("<w:p><w:pPr>");
            write!(s, "<w:pStyle w:val=\"{style}\"/><w:tabs><w:tab w:val=\"right\" w:leader=\"dot\" w:pos=\"8306\"/></w:tabs>").unwrap();
            s.push_str("</w:pPr>");
            if i == 0 {
                s.push_str("<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>");
                write!(s, "<w:r><w:instrText xml:space=\"preserve\"> {instr} </w:instrText></w:r>").unwrap();
                s.push_str("<w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>");
            }
            write!(s, "<w:hyperlink w:anchor=\"_Toc{bid:06}\" w:history=\"1\">").unwrap();
            write!(s, "<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r>", xml(title)).unwrap();
            s.push_str("<w:r><w:tab/></w:r>");
            s.push_str("<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>");
            write!(s, "<w:r><w:instrText xml:space=\"preserve\"> PAGEREF _Toc{bid:06} \\h </w:instrText></w:r>").unwrap();
            s.push_str("<w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r>");
            s.push_str("</w:hyperlink>");
            if i + 1 == n {
                s.push_str("<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>");
            }
            s.push_str("</w:p>");
        }
        if n == 0 {
            write!(s, "<w:p><w:pPr><w:pStyle w:val=\"TOC1\"/></w:pPr><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> {instr} </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>右键更新目录</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>").unwrap();
        }
        s.push_str("</w:sdtContent></w:sdt>");
        s
    }

    // ---------- package parts ----------

    fn content_types(&self) -> String {
        let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
            <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
            <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
            <Default Extension=\"xml\" ContentType=\"application/xml\"/>");
        for (ext, mime) in [("png", "image/png"), ("jpeg", "image/jpeg"), ("jpg", "image/jpeg"), ("gif", "image/gif"), ("bmp", "image/bmp"), ("webp", "image/webp"), ("tif", "image/tiff"), ("tiff", "image/tiff"), ("svg", "image/svg+xml"), ("emf", "image/x-emf"), ("wmf", "image/x-wmf")] {
            if self.images.iter().any(|m| m.name.ends_with(&format!(".{ext}"))) {
                write!(s, "<Default Extension=\"{ext}\" ContentType=\"{mime}\"/>").unwrap();
            }
        }
        s.push_str("<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
            <Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>\
            <Override PartName=\"/word/settings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml\"/>\
            <Override PartName=\"/word/fontTable.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml\"/>\
            <Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/>\
            <Override PartName=\"/word/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>\
            <Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>\
            <Override PartName=\"/docProps/app.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.extended-properties+xml\"/>");
        if !self.comment_ids.is_empty() {
            s.push_str("<Override PartName=\"/word/comments.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml\"/>");
        }
        for (kind, name, _) in &self.header_footers {
            write!(s, "<Override PartName=\"/word/{name}\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml\"/>").unwrap();
        }
        if !self.footnotes.is_empty() {
            s.push_str("<Override PartName=\"/word/footnotes.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml\"/>");
        }
        if !self.endnotes.is_empty() {
            s.push_str("<Override PartName=\"/word/endnotes.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml\"/>");
        }
        for (name, ct, _) in &self.parts {
            write!(s, "<Override PartName=\"/word/{name}\" ContentType=\"{ct}\"/>").unwrap();
        }
        s.push_str("</Types>");
        s
    }

    fn document_rels(&self) -> String {
        let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
            <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
        for (id, kind, target, external) in &self.rels {
            write!(s, "<Relationship Id=\"{id}\" Type=\"{REL_OFFICE}/{kind}\" Target=\"{}\"{}/>", xml_attr(target), if *external { " TargetMode=\"External\"" } else { "" }).unwrap();
        }
        s.push_str("</Relationships>");
        s
    }

    fn numbering(&self) -> String {
        let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
            <w:numbering xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">");
        // abstractNum 0: bullets (• ◦ ▪ cycling per level).
        s.push_str("<w:abstractNum w:abstractNumId=\"0\"><w:multiLevelType w:val=\"hybridMultilevel\"/>");
        for lvl in 0..9 {
            let (text, font) = match lvl % 3 { 0 => ("•", "Symbol"), 1 => ("◦", "Courier New"), _ => ("▪", "Wingdings") };
            write!(s, "<w:lvl w:ilvl=\"{lvl}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"bullet\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"{font}\" w:hAnsi=\"{font}\" w:hint=\"default\"/></w:rPr></w:lvl>", 360 * (lvl + 1) + 360).unwrap();
        }
        s.push_str("</w:abstractNum>");
        // The others: ordered, decimal → lowerLetter → lowerRoman. The lists in a container have one
        // of their own, or a list around it would count on from them.
        for id in 1..=self.nums.iter().map(|n| n.abstract_id).max().unwrap_or(1) {
            write!(s, "<w:abstractNum w:abstractNumId=\"{id}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>").unwrap();
            for lvl in 0..9 {
                let fmt = match lvl % 3 { 0 => "decimal", 1 => "lowerLetter", _ => "lowerRoman" };
                write!(s, "<w:lvl w:ilvl=\"{lvl}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{fmt}\"/><w:lvlText w:val=\"%{l}.\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>", 360 * (lvl + 1) + 360, l = lvl + 1).unwrap();
            }
            s.push_str("</w:abstractNum>");
        }
        write!(s, "<w:num w:numId=\"{BULLET_NUM}\"><w:abstractNumId w:val=\"0\"/></w:num>").unwrap();
        for n in &self.nums {
            // Lists with the same abstractNum are one list to Word, which counts on
            // from the one before unless this one says where it begins, 1 included.
            write!(s, "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"{}\"/><w:lvlOverride w:ilvl=\"{}\"><w:startOverride w:val=\"{}\"/></w:lvlOverride></w:num>", n.id, n.abstract_id, n.level, n.start).unwrap();
        }
        s.push_str("</w:numbering>");
        s
    }

    fn core_props(&self, doc: &Document) -> String {
        let (y, mo, d, h, mi) = crate::time::civil(crate::time::now());
        let stamp = format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:00Z");
        let title = doc.title.text.trim();
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
            <cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
            xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" \
            xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\
            <dc:title>{}</dc:title><dc:creator>PureOffice</dc:creator><cp:lastModifiedBy>PureOffice</cp:lastModifiedBy>\
            <dcterms:created xsi:type=\"dcterms:W3CDTF\">{stamp}</dcterms:created>\
            <dcterms:modified xsi:type=\"dcterms:W3CDTF\">{stamp}</dcterms:modified></cp:coreProperties>", xml(title))
    }
}

// ---------- small helpers ----------

/// `Bullet`/`SubPageList` items share this numbering instance.
const BULLET_NUM: u32 = 3;
/// The style of the paragraphs in a quote.
const QUOTE: &str = "QuoteIntense";

const HEADING: [&str; 9] = ["Heading1", "Heading2", "Heading3", "Heading4", "Heading5", "Heading6", "Heading7", "Heading8", "Heading9"];

fn xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

fn xml_attr(s: &str) -> String {
    xml(s).replace('"', "&quot;")
}

/// `YYYY-MM-DD` from the 批注 dialog → `w:date`; anything else passes through
/// (already ISO or empty, in which case `w:date` is omitted).
fn iso_date(d: &str) -> Option<String> {
    let d = d.trim();
    if d.is_empty() {
        return None;
    }
    if d.len() == 10 && d.chars().nth(4) == Some('-') {
        Some(format!("{d}T00:00:00Z"))
    } else {
        Some(d.to_string())
    }
}

/// `RRGGBB` of a palette color (opaque part only).
/// Word does not open a cell whose last block isn't a paragraph.
fn end_cell(s: &mut String) {
    if s.ends_with("</w:tcPr>") || s.ends_with("</w:tbl>") { s.push_str("<w:p/>"); }
    s.push_str("</w:tc>");
}

fn embolden(b: &mut Block) {
    b.text.runs.iter_mut().for_each(|r| r.marks.bold = true);
    b.children.iter_mut().for_each(embolden);
}

fn hex6(c: crate::palette::Rgba) -> String {
    format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

/// A stored color (`#rrggbb` or a palette name) → DrawingML hex.
fn color_hex(s: &str) -> String {
    let h = s.strip_prefix('#').unwrap_or(s);
    if h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()) {
        return h.to_uppercase();
    }
    crate::palette::bg_color(s).or_else(|| crate::palette::text_color(s)).map(hex6).unwrap_or_else(|| "000000".into())
}

fn textbox_fill_hex(s: &str) -> String {
    crate::palette::callout_bg(s).map(hex6).unwrap_or_else(|| color_hex(s))
}

pub(crate) fn word_art_props(art: &WordArt) -> String {
    if !art.style_present { return String::new(); }
    let fill = color_hex(&art.fill.0);
    let mut s=if let Some(end)=&art.gradient {format!(r#"<w14:textFill><w14:gradFill><w14:gsLst><w14:gs w14:pos="0"><w14:srgbClr w14:val="{fill}"/></w14:gs><w14:gs w14:pos="100000"><w14:srgbClr w14:val="{}"/></w14:gs></w14:gsLst><w14:lin w14:ang="5400000" w14:scaled="1"/></w14:gradFill></w14:textFill>"#,color_hex(&end.0))} else {format!("<w14:textFill><w14:solidFill><w14:srgbClr w14:val=\"{fill}\"/></w14:solidFill></w14:textFill>")};
    if let Some(c) = &art.outline {
        let width = (art.outline_width.max(0.) * 9525.).round() as u32;
        write!(s, "<w14:textOutline w14:w=\"{width}\"><w14:solidFill><w14:srgbClr w14:val=\"{}\"/></w14:solidFill></w14:textOutline>", color_hex(&c.0)).unwrap();
    }
    if art.shadow {
        s.push_str("<w14:shadow w14:blurRad=\"38100\" w14:dist=\"19050\" w14:dir=\"2700000\" w14:sx=\"100000\" w14:sy=\"100000\" w14:algn=\"ctr\"><w14:srgbClr w14:val=\"000000\"><w14:alpha w14:val=\"40000\"/></w14:srgbClr></w14:shadow>");
    }
    if let Some(c)=&art.glow {write!(s,r#"<w14:glow w14:rad="38100"><w14:srgbClr w14:val="{}"><w14:alpha w14:val="40000"/></w14:srgbClr></w14:glow>"#,color_hex(&c.0)).unwrap();}
    if art.reflection {s.push_str(r#"<w14:reflection w14:blurRad="0" w14:stA="35000" w14:stPos="0" w14:endA="0" w14:endPos="70000" w14:dist="19050" w14:dir="5400000" w14:fadeDir="5400000" w14:sx="100000" w14:sy="-100000" w14:algn="b"/>"#);}
    s
}

/// `<w:rPr>` fragment for a run's marks ("" when plain). Child order is
/// schema-fixed: rStyle, rFonts, b, i, u, strike, color, shd.
fn run_props(m: &Marks) -> String { run_props_in(m, (false, false)) }

/// [`run_props`] in a paragraph whose style is bold / italic: a run that
/// isn't says so.
fn run_props_in(m: &Marks, style_bi: (bool, bool)) -> String {
    let mut r = String::from("<w:rPr>");
    if m.link.is_some() {
        r.push_str("<w:rStyle w:val=\"Hyperlink\"/>");
    }
    if m.code {
        r.push_str("<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:eastAsia=\"等线\"/>");
    }
    if m.bold {
        r.push_str("<w:b/><w:bCs/>");
    } else if style_bi.0 || m.regular() {
        r.push_str("<w:b w:val=\"0\"/><w:bCs w:val=\"0\"/>");
    }
    if m.italic {
        r.push_str("<w:i/><w:iCs/>");
    } else if style_bi.1 {
        r.push_str("<w:i w:val=\"0\"/><w:iCs w:val=\"0\"/>");
    }
    if m.underline {
        r.push_str("<w:u w:val=\"single\"/>");
    }
    if m.strike {
        r.push_str("<w:strike/>");
    }
    // M3: a run's own font / size / colour / super- or subscript.
    if let Some(font) = &m.font {
        write!(r, "<w:rFonts w:ascii=\"{0}\" w:hAnsi=\"{0}\" w:eastAsia=\"{0}\"/>", xml(font)).unwrap();
    }
    if let Some(size) = m.size {
        let half = (size * 2.).round().clamp(2., 3276.) as i32;
        write!(r, "<w:sz w:val=\"{half}\"/><w:szCs w:val=\"{half}\"/>").unwrap();
    }
    if let Some(hex) = m.color_hex {
        write!(r, "<w:color w:val=\"{hex:06X}\"/>").unwrap();
    } else if let Some(c) = m.text_color.as_ref().and_then(|n| crate::palette::text_color(&n.0)) {
        write!(r, "<w:color w:val=\"{}\"/>", hex6(c)).unwrap();
    }
    // 字符间距 (twentieths of a point).
    if let Some(sp) = m.ext.as_deref().and_then(|e| e.spacing).filter(|s| *s != 0.) {
        write!(r, "<w:spacing w:val=\"{}\"/>", (sp * 20.).round().clamp(-31680., 31680.) as i32).unwrap();
    }
    match m.vert {
        Some(crate::model::Vert::Superscript) => r.push_str("<w:vertAlign w:val=\"superscript\"/>"),
        Some(crate::model::Vert::Subscript) => r.push_str("<w:vertAlign w:val=\"subscript\"/>"),
        None => {}
    }
    let shd = if m.code {
        Some("F2F3F5".to_string())
    } else {
        m.bg_color.as_ref().and_then(|n| crate::palette::bg_color(&n.0)).map(hex6)
    };
    if let Some(fill) = shd {
        write!(r, "<w:shd w:val=\"clear\" w:fill=\"{fill}\"/>").unwrap();
    }
    // 双行合一.
    if m.ext.as_deref().is_some_and(|e| e.combine) { r.push_str("<w:eastAsianLayout w:id=\"1\" w:combine=\"1\"/>"); }
    if let Some(effects)=&m.word_art_effect_xml { for effect in effects { r.push_str(effect); } }
    if let Some(change) = &m.format_revision {
        let metadata = &change.metadata;
        write!(r, "<w:rPrChange w:id=\"{}\" w:author=\"{}\" w:date=\"{}\">", xml_attr(&metadata.id), xml_attr(&metadata.author), xml_attr(&iso_date(&metadata.date).unwrap_or_else(|| metadata.date.clone()))).unwrap();
        let mut previous = (*change.previous).clone();
        previous.tracked = None;
        previous.format_revision = None;
        previous.comment = None;
        previous.inline = None;
        previous.link = None;
        let old = run_props(&previous);
        r.push_str(if old.is_empty() { "<w:rPr/>" } else { &old });
        r.push_str("</w:rPrChange>");
    }
    r.push_str("</w:rPr>");
    if r == "<w:rPr></w:rPr>" { String::new() } else { r }
}

/// 拼音指南: one `w:ruby` over the run (reading at half the base size);
/// 带圈字符: an `EQ \o\ac(○,字)` field per character with the character as
/// its cached result.
fn east_asian_runs(rpr: &str, seg: &str, m: &Marks) -> Option<String> {
    let ext = m.ext.as_deref()?;
    let half_points = (m.size.unwrap_or(10.5) * 2.).round().max(2.) as u32;
    if let Some(shape) = ext.enclose {
        let ring = match shape { crate::model::Enclose::Circle => '○', crate::model::Enclose::Square => '□', crate::model::Enclose::Triangle => '△', crate::model::Enclose::Diamond => '◇' };
        let mut s = String::new();
        for ch in seg.chars() {
            write!(s, "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r>{rpr}<w:instrText xml:space=\"preserve\">eq \\o\\ac({ring},{})</w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>{}<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>", xml(&ch.to_string()), run_text(rpr, &ch.to_string())).unwrap();
        }
        return Some(s);
    }
    let ruby = ext.ruby.as_deref().filter(|r| !r.is_empty())?;
    let hps = (half_points / 2).max(1);
    Some(format!("<w:r><w:ruby><w:rubyPr><w:rubyAlign w:val=\"distributeSpace\"/><w:hps w:val=\"{hps}\"/><w:hpsRaise w:val=\"{}\"/><w:hpsBaseText w:val=\"{half_points}\"/><w:lid w:val=\"zh-CN\"/></w:rubyPr><w:rt><w:r><w:rPr><w:sz w:val=\"{hps}\"/><w:szCs w:val=\"{hps}\"/></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r></w:rt><w:rubyBase>{}</w:rubyBase></w:ruby></w:r>", half_points.saturating_sub(2), xml(ruby), run_text(rpr, seg)))
}

fn revision_attrs(t: &crate::model::Tracked) -> String {
    let mut attrs = String::new();
    if !t.id.is_empty() { write!(attrs, " w:id=\"{}\"", xml_attr(&t.id)).unwrap(); }
    if !t.author.is_empty() { write!(attrs, " w:author=\"{}\"", xml_attr(&t.author)).unwrap(); }
    if !t.date.is_empty() { write!(attrs, " w:date=\"{}\"", xml_attr(&iso_date(&t.date).unwrap_or_else(|| t.date.clone()))).unwrap(); }
    attrs
}

/// The end of a paragraph as a revision, in its properties.
fn paragraph_mark(mark: &crate::model::Tracked) -> String {
    format!("<w:rPr><w:{}{}/></w:rPr>", if mark.kind == crate::model::TrackKind::Ins { "ins" } else { "del" }, revision_attrs(mark))
}

/// Runs (`f`: whether they are deleted ones) in the revision they are.
fn revised(mark: Option<&crate::model::Tracked>, f: impl Fn(bool) -> String) -> String {
    let Some(mark) = mark else { return f(false) };
    let del = mark.kind == crate::model::TrackKind::Del;
    let tag = if del { "del" } else { "ins" };
    format!("<w:{tag}{}>{}</w:{tag}>", revision_attrs(mark), f(del))
}

/// Whether all text of `b` came, or goes, with `mark`.
fn all_revised(b: &Block, mark: &crate::model::Tracked) -> bool {
    b.text.runs.iter().all(|r| r.marks.tracked.as_ref().is_some_and(|t| crate::editor::revise::same_change(t, mark)))
}

/// The revision a number or a ☐ written before the text of `b` is part of: that of the end that
/// makes it a paragraph, new or deleted. Of a paragraph that is divided, the first part with
/// something that was there has the one it had.
fn prefix_revision(b: &Block, before: &[Block]) -> Option<crate::model::Tracked> {
    let whole = |b: &Block, kind| b.text.runs.iter().all(|r| r.marks.tracked.as_ref().is_some_and(|t| t.kind == kind));
    let end = |b: &Block| b.paragraph_mark.clone().filter(|_| b.kind.has_text() && b.children.is_empty());
    let last = before.last().and_then(end);
    if last.as_ref().is_some_and(|t| t.kind == TrackKind::Del) { return last }
    let parts = before.iter().rev().take_while(|b| end(b).is_some_and(|t| t.kind == TrackKind::Ins));
    if parts.into_iter().any(|b| !whole(b, TrackKind::Ins)) { return last }
    b.paragraph_mark.clone().filter(|t| whole(b, t.kind))
}

fn paragraph_format_properties(format: &crate::model::ParagraphFormat) -> String {
    let mut p = String::new();
    if let Some(bg) = format.bg.as_ref().and_then(|c| crate::palette::bg_swatch(&c.0)) {
        write!(p, "<w:shd w:val=\"clear\" w:fill=\"{}\"/>", hex6(bg)).unwrap();
    }
    match format.align {
        Align::Left => {}
        Align::Center => p.push_str("<w:jc w:val=\"center\"/>"),
        Align::Right => p.push_str("<w:jc w:val=\"right\"/>"),
        Align::Justify => p.push_str("<w:jc w:val=\"both\"/>"),
    }
    let para = format.para;
    if para.indent_first != 0. || para.indent_left != 0. || para.indent_right != 0. {
        p.push_str("<w:ind");
        if para.indent_left != 0. { write!(p, " w:left=\"{}\"", crate::page::px_to_twips(para.indent_left)).unwrap(); }
        if para.indent_right != 0. { write!(p, " w:right=\"{}\"", crate::page::px_to_twips(para.indent_right)).unwrap(); }
        if para.indent_first != 0. { write!(p, " w:firstLine=\"{}\"", crate::page::px_to_twips(para.indent_first)).unwrap(); }
        p.push_str("/>");
    }
    if para.absolute_line_spacing.is_some() || para.line_spacing != 0. || para.space_before != 0. || para.space_after != 0. {
        p.push_str("<w:spacing");
        if para.space_before != 0. { write!(p, " w:before=\"{}\"", crate::page::px_to_twips(para.space_before)).unwrap(); }
        if para.space_after != 0. { write!(p, " w:after=\"{}\"", crate::page::px_to_twips(para.space_after)).unwrap(); }
        if let Some(spacing) = para.absolute_line_spacing { write!(p, " w:line=\"{}\" w:lineRule=\"{}\"", spacing.twips(), spacing.rule()).unwrap(); }
        else if para.line_spacing != 0. { write!(p, " w:line=\"{}\" w:lineRule=\"auto\"", (para.line_spacing * 240.).round() as i32).unwrap(); }
        p.push_str("/>");
    }
    p
}

/// `<w:r>` text with `\t` → `<w:tab/>` and `\n` → `<w:br/>`.
fn run_text(rpr: &str, s: &str) -> String {
    run_text_el(rpr, s, "w:t")
}

/// Runs with text in `el` (`w:t` or `w:delText` for w:del content).
fn run_text_el(rpr: &str, s: &str, el: &str) -> String {
    let mut out = String::new();
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            write!(out, "<w:r>{rpr}<w:br/></w:r>").unwrap();
        }
        write!(out, "<w:r>{rpr}").unwrap();
        if line.contains('\t') {
            let mut parts = line.split('\t').peekable();
            while let Some(part) = parts.next() {
                if !part.is_empty() {
                    write!(out, "<{el} xml:space=\"preserve\">{}</{el}>", xml(part)).unwrap();
                }
                if parts.peek().is_some() {
                    out.push_str("<w:tab/>");
                }
            }
        } else {
            write!(out, "<{el} xml:space=\"preserve\">{}</{el}>", xml(line)).unwrap();
        }
        out.push_str("</w:r>");
    }
    out
}

/// (extension, mime, natural px size) from magic bytes / file extension.
fn sniff(path: &std::path::Path, bytes: &[u8]) -> Option<(&'static str, &'static str, Option<(u32, u32)>)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let px = (bytes.len() >= 24).then(|| (u32::from_be_bytes(bytes[16..20].try_into().unwrap()), u32::from_be_bytes(bytes[20..24].try_into().unwrap())));
        return Some((".png", "image/png", px));
    }
    if bytes.starts_with(b"\xff\xd8") {
        return Some((".jpg", "image/jpeg", jpeg_size(bytes)));
    }
    if bytes.starts_with(b"GIF8") {
        let px = (bytes.len() >= 10).then(|| (u16::from_le_bytes(bytes[6..8].try_into().unwrap()) as u32, u16::from_le_bytes(bytes[8..10].try_into().unwrap()) as u32));
        return Some((".gif", "image/gif", px));
    }
    if bytes.starts_with(b"BM") {
        let px = (bytes.len() >= 26).then(|| (u32::from_le_bytes(bytes[18..22].try_into().unwrap()), u32::from_le_bytes(bytes[22..26].try_into().unwrap())));
        return Some((".bmp", "image/bmp", px));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some((".webp", "image/webp", webp_size(bytes)));
    }
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("png") => Some((".png", "image/png", None)),
        Some("jpg" | "jpeg") => Some((".jpg", "image/jpeg", None)),
        Some("gif") => Some((".gif", "image/gif", None)),
        Some("bmp") => Some((".bmp", "image/bmp", None)),
        Some("webp") => Some((".webp", "image/webp", None)),
        Some("tif" | "tiff") => Some((".tif", "image/tiff", None)),
        Some("svg") => Some((".svg", "image/svg+xml", None)),
        Some("emf") => Some((".emf", "image/x-emf", None)),
        Some("wmf") => Some((".wmf", "image/x-wmf", None)),
        _ => None,
    }
}

fn decode_inline_image(src:&str)->Option<(String,Vec<u8>)> {
    let (header,payload)=src.strip_prefix("data:")?.split_once(',')?;
    let mut fields=header.split(';');
    let mime=fields.next()?;
    if fields.next()?!="base64"||fields.next().is_some() { return None; }
    let extension=match mime {
        "image/png"=>".png", "image/jpeg"=>".jpg", "image/gif"=>".gif", "image/bmp"=>".bmp",
        "image/webp"=>".webp", "image/tiff"=>".tif", "image/svg+xml"=>".svg",
        "image/x-emf"|"image/emf"=>".emf", "image/x-wmf"|"image/wmf"=>".wmf", _=>return None,
    };
    let bytes=base64::engine::general_purpose::STANDARD.decode(payload).ok()?;
    Some((extension.into(),bytes))
}

/// Canvas size of a WebP: extended, lossless or lossy.
fn webp_size(b: &[u8]) -> Option<(u32, u32)> {
    let le = |r: std::ops::Range<usize>| b.get(r).map(|b| b.iter().rev().fold(0u32, |n, b| n << 8 | *b as u32));
    match b.get(12..16)? {
        b"VP8X" => Some((le(24..27)? + 1, le(27..30)? + 1)),
        b"VP8L" => le(21..25).map(|n| ((n & 0x3fff) + 1, (n >> 14 & 0x3fff) + 1)),
        b"VP8 " => Some((le(26..28)? & 0x3fff, le(28..30)? & 0x3fff)),
        _ => None,
    }
}

/// First SOF marker's frame size.
fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = b[i + 1];
        let len = u16::from_be_bytes(b[i + 2..i + 4].try_into().ok()?) as usize;
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let h = u16::from_be_bytes(b[i + 5..i + 7].try_into().ok()?) as u32;
            let w = u16::from_be_bytes(b[i + 7..i + 9].try_into().ok()?) as u32;
            return Some((w, h));
        }
        i += 2 + len.max(2);
    }
    None
}

/// Where a 目录 goes until the headings are written (text can't hold a raw `<`).
const TOC_MARK: &str = "<pureoffice-toc ";
fn toc_mark(levels: u8, title: bool) -> String { format!("{TOC_MARK}{}{}/>", levels.clamp(1, 9), title as u8) }

/// Any heading anywhere (containers nest them; used to decide TOC emission).
fn has_heading(blocks: &[Block]) -> bool {
    blocks.iter().any(|b| matches!(b.kind, BlockKind::Heading { .. }) || has_heading(&b.children))
}

/// footnotes.xml / endnotes.xml part: the two separator notes (Word
/// convention: -1 separator, 0 continuationSeparator; bodies start at 1).
/// `bodies[i]` holds `<w:footnote w:id="i+1">…w:p…` so the close tag is
/// appended here.
fn notes_xml(root: &str, tag: &str, bodies: &[String]) -> String {
    let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
        <{root} xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">");
    for (i, t) in ["separator", "continuationSeparator"].iter().enumerate() {
        s.push_str(&format!("<{tag} w:type=\"{t}\" w:id=\"{}\"><w:p><w:r><w:{t}/></w:r></w:p></{tag}>", i as i32 - 1));
    }
    for b in bodies {
        s.push_str(b);
        s.push_str(&format!("</{tag}>"));
    }
    s.push_str(&format!("</{root}>"));
    s
}

/// `b.kind`'s `wrap` when it's an Image block; for `image()`.
fn image_wrap(b: &Block) -> Option<crate::model::ImageWrap> {
    if let BlockKind::Image { wrap, .. } = &b.kind { *wrap } else { None }
}

/// `w:pgSz`/`w:pgMar`/`w:cols`/`w:titlePg`/`w:docGrid` — a sectPr's body,
/// shared by the trailing section and Section blocks (task-30).
pub(crate) fn sect_children(page: &crate::page::PageSetup) -> String {
    let s = page.sect_pr();
    let mut out = format!("<w:type w:val=\"{}\"/>", page.section_start.ooxml());
    write!(out, "<w:pgSz w:w=\"{}\" w:h=\"{}\"{}/>", s.pg_w, s.pg_h, if page.portrait { "" } else { " w:orient=\"landscape\"" }).unwrap();
    write!(out, "<w:pgMar w:top=\"{}\" w:right=\"{}\" w:bottom=\"{}\" w:left=\"{}\" w:header=\"{}\" w:footer=\"{}\" w:gutter=\"0\"/>", s.top, s.right, s.bottom, s.left, s.header, s.footer).unwrap();
    if let Some(b) = &page.borders { out.push_str(&b.ooxml()); }
    match &page.columns { Some(c) if c.count > 1 => out.push_str(&c.ooxml(page.content_w())), _ => out.push_str("<w:cols w:space=\"425\"/>") }
    if page.title_page {
        out.push_str("<w:titlePg/>");
    }
    out.push_str("<w:docGrid w:type=\"lines\" w:linePitch=\"312\"/>");
    out
}

pub(crate) fn section_setup_supported(setup: &crate::page::PageSetup) -> bool {
    let margins = setup.margins;
    let values = [margins.top, margins.bottom, margins.left, margins.right, margins.header, margins.footer];
    let sect = setup.sect_pr();
    setup.custom_paper_mm.is_none() && setup.section_start.is_next_page() && section_revision_stories_supported(setup)
        && values.iter().all(|v| v.is_finite() && *v >= 0. && *v <= 2112.
        && (crate::page::twips_to_px(crate::page::px_to_twips(*v)) - *v).abs() < 0.001)
        && sect.left + sect.right < sect.pg_w && sect.top + sect.bottom < sect.pg_h
}

pub(crate) fn section_revision_stories_supported(setup: &PageSetup) -> bool {
    use crate::page::HeaderFooter;
    let empty = |story: &HeaderFooter| *story == HeaderFooter::default() || *story == HeaderFooter::centered(false);
    !setup.even_odd && empty(&setup.header) && setup.header_even == HeaderFooter::default()
        && setup.footer_even == HeaderFooter::default() && setup.header_first.as_ref().is_none_or(empty)
        && setup.footer_first.as_ref().is_none_or(empty)
        && (empty(&setup.footer) || setup.footer == HeaderFooter::centered(true))
}

pub(crate) fn section_prior_supported(setup: &crate::page::PageSetup, raw: &str) -> bool {
    section_setup_supported(setup) && (raw.is_empty() || import::strict_section_setup(raw).is_some_and(|previous| sect_children(&previous) == sect_children(setup)))
}

pub(crate) fn section_revision_same_stories(current: &PageSetup, previous: &PageSetup) -> bool {
    current.header == previous.header && current.footer == previous.footer
        && current.header_first == previous.header_first && current.footer_first == previous.footer_first
}

/// The document variable (Word keeps those) with the definitions of the
/// modified built-in 样式, as JSON: styles.xml has them merged with what the
/// style looks like anyway.
const STYLES_VAR: &str = "PureOffice.Styles";

/// settings.xml; `w:evenAndOddHeaders` when the doc has odd/even headers.
fn settings_xml(page: &crate::page::PageSetup, tracking: &TrackSettings, styles: &[crate::model::StyleDef]) -> String {
    // CT_Settings orders trackRevisions before defaultTabStop, evenAndOddHeaders
    // before drawing-grid settings, and docVars after compat.
    let eo = if page.even_odd { "<w:evenAndOddHeaders/>" } else { "" };
    // Word only paints w:background with displayBackgroundShape (after zoom).
    let bg = if page.page_color.is_some() { "<w:displayBackgroundShape/>" } else { "" };
    let track = if tracking.enabled { "<w:trackRevisions/>" } else { "" };
    let default_author = TrackSettings::default().author;
    let nondefault_tracking = tracking != &TrackSettings::default();
    let update = "<w:updateFields w:val=\"true\"/>";
    let update_before_compat = if nondefault_tracking { update } else { "" };
    let var = |name: &str, value: &str| format!("<w:docVar w:name=\"{name}\" w:val=\"{}\"/>", xml_attr(value));
    let mut vars = if tracking.author != default_author { var("PureOffice.RevisionAuthor", &tracking.author) } else { String::new() };
    let builtins: Vec<_> = styles.iter().filter(|s| crate::editor::styles::builtin_level(&s.id).is_some()).collect();
    if !builtins.is_empty() { vars += &var(STYLES_VAR, &serde_json::to_string(&builtins).unwrap()); }
    if !vars.is_empty() { vars = format!("<w:docVars>{vars}</w:docVars>"); }
    let settings = SETTINGS
        .replace("<w:bordersDoNotSurroundHeader/>", &format!("{bg}<w:bordersDoNotSurroundHeader/>"))
        .replace("<w:defaultTabStop", &format!("{track}<w:defaultTabStop"))
        .replace("<w:drawingGridVerticalSpacing", &format!("{eo}<w:drawingGridVerticalSpacing"))
        .replace("<w:compat>", &format!("{update_before_compat}<w:compat>"))
        .replace("</w:compat>", &format!("</w:compat>{vars}"));
    if nondefault_tracking { settings } else { settings.replace("</w:settings>", &format!("{update}</w:settings>")) }
}

fn push_hf_text(out: &mut String, text: &str, field: &impl Fn(&str) -> String) {
    let mut rest = text;
    while let Some(index) = rest.find('{') {
        let (head, tail) = rest.split_at(index);
        out.push_str(&run_text("", head));
        if let Some(tail) = tail.strip_prefix("{page}") {
            out.push_str(&field("PAGE"));
            rest = tail;
        } else if let Some(tail) = tail.strip_prefix("{total}") {
            out.push_str(&field("NUMPAGES"));
            rest = tail;
        } else {
            out.push_str(&run_text("", "{"));
            rest = &tail[1..];
        }
    }
    out.push_str(&run_text("", rest));
}

const ROOT_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
    <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
    <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>\
    <Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/>\
    <Relationship Id=\"rId3\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties\" Target=\"docProps/app.xml\"/>\
    </Relationships>";

const APP_PROPS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
    <Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\" \
    xmlns:vt=\"http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes\">\
    <Application>PureOffice</Application><DocSecurity>0</DocSecurity><ScaleCrop>false</ScaleCrop>\
    <Company></Company><LinksUpToDate>false</LinksUpToDate><SharedDoc>false</SharedDoc>\
    <HyperlinksChanged>false</HyperlinksChanged><AppVersion>0.1.7</AppVersion></Properties>";

// settings.xml: PureOffice's compat block verbatim (task-22 parity diff:
// the ~15 Word compat switches + compressPunctuation + Cambria Math mathPr
// control CJK line-breaking/punctuation, so they are copied 1:1) plus
// updateFields so Word refreshes the TOC page numbers on open.
const SETTINGS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
    <w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
    xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\">\
    <w:zoom w:percent=\"100\"/><w:bordersDoNotSurroundHeader/><w:bordersDoNotSurroundFooter/>\
    <w:defaultTabStop w:val=\"420\"/><w:drawingGridVerticalSpacing w:val=\"156\"/>\
    <w:characterSpacingControl w:val=\"compressPunctuation\"/>\
    <w:compat><w:spaceForUL/><w:balanceSingleByteDoubleByteWidth/><w:doNotLeaveBackslashAlone/>\
    <w:ulTrailSpace/><w:doNotExpandShiftReturn/><w:adjustLineHeightInTable/><w:useFELayout/>\
    <w:compatSetting w:name=\"compatibilityMode\" w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"15\"/></w:compat>\
    <m:mathPr><m:mathFont m:val=\"Cambria Math\"/></m:mathPr>\
    <w:themeFontLang w:val=\"en-US\" w:eastAsia=\"zh-CN\"/><w:decimalSymbol w:val=\".\"/><w:listSeparator w:val=\",\"/>\
    </w:settings>";

const FONT_TABLE: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
    <w:fonts xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
    <w:font w:name=\"Times New Roman\"><w:panose1 w:val=\"02020603050405020304\"/><w:family w:val=\"roman\"/></w:font>\
    <w:font w:name=\"宋体\"><w:panose1 w:val=\"02010600030101010101\"/><w:family w:val=\"roman\"/></w:font>\
    <w:font w:name=\"黑体\"><w:panose1 w:val=\"02010600030101010101\"/><w:family w:val=\"swiss\"/></w:font>\
    <w:font w:name=\"等线\"><w:panose1 w:val=\"02010600030101010101\"/><w:family w:val=\"swiss\"/></w:font>\
    <w:font w:name=\"Consolas\"><w:panose1 w:val=\"020B0609020504030204\"/><w:family w:val=\"modern\"/></w:font>\
    <w:font w:name=\"Arial\"><w:panose1 w:val=\"020B0604020202020204\"/><w:family w:val=\"swiss\"/></w:font>\
    </w:fonts>";

const THEME: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
    <a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"Office\">\
    <a:themeElements><a:clrScheme name=\"Office\">\
    <a:dk1><a:sysClr val=\"windowText\" lastClr=\"000000\"/></a:dk1><a:lt1><a:sysClr val=\"window\" lastClr=\"FFFFFF\"/></a:lt1>\
    <a:dk2><a:srgbClr val=\"1F2329\"/></a:dk2><a:lt2><a:srgbClr val=\"F2F3F5\"/></a:lt2>\
    <a:accent1><a:srgbClr val=\"245BDB\"/></a:accent1><a:accent2><a:srgbClr val=\"D83931\"/></a:accent2>\
    <a:accent3><a:srgbClr val=\"2EA121\"/></a:accent3><a:accent4><a:srgbClr val=\"DE7802\"/></a:accent4>\
    <a:accent5><a:srgbClr val=\"6425D0\"/></a:accent5><a:accent6><a:srgbClr val=\"8F959E\"/></a:accent6>\
    <a:hlink><a:srgbClr val=\"245BDB\"/></a:hlink><a:folHlink><a:srgbClr val=\"6425D0\"/></a:folHlink></a:clrScheme>\
    <a:fontScheme name=\"Office\"><a:majorFont><a:latin typeface=\"Times New Roman\"/><a:ea typeface=\"黑体\"/><a:cs typeface=\"\"/></a:majorFont>\
    <a:minorFont><a:latin typeface=\"Times New Roman\"/><a:ea typeface=\"宋体\"/><a:cs typeface=\"\"/></a:minorFont></a:fontScheme>\
    <a:fmtScheme name=\"Office\"><a:fillStyleLst><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:fillStyleLst>\
    <a:lnStyleLst><a:ln><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln><a:ln><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln><a:ln><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:ln></a:lnStyleLst>\
    <a:effectStyleLst><a:effectStyle/><a:effectStyle/><a:effectStyle/></a:effectStyleLst>\
    <a:bgFillStyleLst><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill><a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme>\
    </a:themeElements><a:objectDefaults/><a:extraClrSchemeLst/></a:theme>";

/// styles.xml: the built-in set, 正文 and 标题 1–3 as the document modified
/// them, plus its custom 样式.
fn styles_xml(styles: &[crate::model::StyleDef], tables: &[&str]) -> String {
    let changed = |id: &str| styles.iter().find(|s| s.id == id && crate::editor::styles::builtin_level(id).is_some());
    // 正文 changes the 正文 paragraphs only: the rest of the set stops being
    // based on it and keeps what it had from there.
    let apart = changed("Normal").is_some();
    let builtin = if styles.iter().all(|s| changed(&s.id).is_none()) { STYLES.to_string() } else {
        STYLES.split_inclusive('\n').map(|line| {
            let id = line.split_once("w:styleId=\"").and_then(|(_, s)| s.split_once('"')).map_or("", |s| s.0);
            match changed(id) {
                Some(d) => builtin_style_xml(d, styles, apart) + "\n",
                None if apart && line.contains(ON_NORMAL) => off_normal(line),
                None => line.to_string(),
            }
        }).collect()
    };
    let mut custom: String = styles.iter().filter(|s| crate::editor::styles::builtin_level(&s.id).is_none()).map(style_xml).collect();
    custom.extend(tables.iter().filter_map(|id| crate::table_style::table_style(id)).map(crate::table_style::style_xml));
    if custom.is_empty() { return builtin; }
    let end = builtin.rfind("</w:styles>").unwrap_or(builtin.len());
    format!("{}{custom}\n{}", &builtin[..end], &builtin[end..])
}

const ON_NORMAL: &str = "<w:basedOn w:val=\"Normal\"/>";

/// A built-in style on its own, justified as 正文 is before any change.
fn off_normal(style: &str) -> String {
    let style = style.replace(ON_NORMAL, "");
    if style.contains("<w:jc ") { return style; }
    let jc = "<w:jc w:val=\"both\"/>";
    for before in ["<w:outlineLvl ", "</w:pPr>"] { if let Some(at) = style.find(before) { return format!("{}{jc}{}", &style[..at], &style[at..]); } }
    let at = style.find("<w:rPr>").or(style.find("</w:style>")).unwrap_or(style.len());
    format!("{}<w:pPr>{jc}</w:pPr>{}", &style[..at], &style[at..])
}

/// 正文 / 标题 1–3 with the document's changes over what it looks like
/// anyway (the way [`STYLES`] writes it). 正文 can't be 基于 another style in
/// Word; its element carries what it has from there.
fn builtin_style_xml(d: &crate::model::StyleDef, styles: &[crate::model::StyleDef], apart: bool) -> String {
    use crate::editor::styles::{builtin_level, over, resolve};
    let level = builtin_level(&d.id).unwrap_or(0);
    let mut look = import::builtin_defs(STYLES).into_iter().find(|s| s.id == d.id).unwrap_or_default();
    if apart && level > 0 { look.align = Some("both".into()); }
    let (ppr, rpr) = style_props_xml(&over(look, &resolve(styles, d)));
    if level == 0 { return format!("<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/><w:pPr>{ppr}</w:pPr><w:rPr>{rpr}</w:rPr></w:style>"); }
    let base = d.based_on.as_deref().or((!apart).then_some("Normal")).map(|b| format!("<w:basedOn w:val=\"{}\"/>", xml_attr(b))).unwrap_or_default();
    format!("<w:style w:type=\"paragraph\" w:styleId=\"{}\"><w:name w:val=\"heading {level}\"/>{base}<w:next w:val=\"Normal\"/><w:qFormat/>\
        <w:pPr><w:keepNext/><w:keepLines/>{ppr}<w:outlineLvl w:val=\"{}\"/></w:pPr><w:rPr>{rpr}</w:rPr></w:style>", d.id, level - 1)
}

/// One custom paragraph `w:style`.
fn style_xml(d: &crate::model::StyleDef) -> String {
    let mut x = format!("<w:style w:type=\"paragraph\" w:customStyle=\"1\" w:styleId=\"{}\"><w:name w:val=\"{}\"/>", xml_attr(&d.id), xml_attr(&d.name));
    if let Some(b) = &d.based_on { write!(x, "<w:basedOn w:val=\"{}\"/>", xml_attr(b)).unwrap(); }
    let (ppr, rpr) = style_props_xml(d);
    write!(x, "<w:qFormat/><w:pPr>{ppr}</w:pPr><w:rPr>{rpr}</w:rPr></w:style>").unwrap();
    x.replace("<w:pPr></w:pPr>", "").replace("<w:rPr></w:rPr>", "")
}

/// A definition's own properties: inside its pPr (spacing, ind, jc) and its
/// rPr (rFonts, b, i, color, sz).
fn style_props_xml(d: &crate::model::StyleDef) -> (String, String) {
    let mut x = String::new();
    if d.space_before.is_some() || d.space_after.is_some() || d.line_spacing.is_some() {
        x.push_str("<w:spacing");
        if let Some(v) = d.space_before { write!(x, " w:before=\"{}\"", crate::page::px_to_twips(v)).unwrap(); }
        if let Some(v) = d.space_after { write!(x, " w:after=\"{}\"", crate::page::px_to_twips(v)).unwrap(); }
        if let Some(v) = d.line_spacing { write!(x, " w:line=\"{}\" w:lineRule=\"auto\"", (v * 240.).round() as i32).unwrap(); }
        x.push_str("/>");
    }
    if d.indent_left.is_some() || d.indent_first.is_some() {
        x.push_str("<w:ind");
        if let Some(v) = d.indent_left { write!(x, " w:left=\"{}\"", crate::page::px_to_twips(v)).unwrap(); }
        if let Some(v) = d.indent_first { write!(x, " w:firstLine=\"{}\"", crate::page::px_to_twips(v)).unwrap(); }
        x.push_str("/>");
    }
    if let Some(a) = &d.align { write!(x, "<w:jc w:val=\"{}\"/>", xml_attr(a)).unwrap(); }
    let ppr = std::mem::take(&mut x);
    if let Some(f) = &d.font { let f = xml_attr(f); write!(x, "<w:rFonts w:ascii=\"{f}\" w:hAnsi=\"{f}\" w:eastAsia=\"{f}\"/>").unwrap(); }
    if let Some(b) = d.bold { x.push_str(if b { "<w:b/>" } else { "<w:b w:val=\"0\"/>" }); }
    if let Some(i) = d.italic { x.push_str(if i { "<w:i/>" } else { "<w:i w:val=\"0\"/>" }); }
    if let Some(c) = d.color { write!(x, "<w:color w:val=\"{:06X}\"/>", c & 0xFF_FFFF).unwrap(); }
    if let Some(sz) = d.size { let h = (sz * 2.).round() as u32; write!(x, "<w:sz w:val=\"{h}\"/><w:szCs w:val=\"{h}\"/>").unwrap(); }
    (ppr, x)
}

/// styles.xml: the 26 styleIds of §9.2 plus ListParagraph / QuoteIntense
/// (Word built-in names so the file keeps editing naturally).
/// pPr child order is schema-fixed: pStyle, pBdr, shd, tabs, spacing, ind, jc.
const STYLES: &str = r##"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="宋体" w:cs="Times New Roman"/><w:sz w:val="21"/><w:szCs w:val="21"/><w:lang w:val="en-US" w:eastAsia="zh-CN"/></w:rPr></w:rPrDefault>
<w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="360" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/><w:pPr><w:jc w:val="both"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:spacing w:before="240" w:after="60"/><w:jc w:val="center"/></w:pPr><w:rPr><w:rFonts w:ascii="Arial" w:eastAsia="黑体"/><w:b/><w:sz w:val="32"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="340" w:after="330" w:line="576" w:lineRule="auto"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:b/><w:bCs/><w:sz w:val="44"/><w:szCs w:val="44"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="260" w:after="260" w:line="415" w:lineRule="auto"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:rFonts w:ascii="黑体" w:hAnsi="黑体" w:eastAsia="黑体"/><w:b/><w:bCs/><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="260" w:after="260" w:line="415" w:lineRule="auto"/><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:b/><w:bCs/><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading4"><w:name w:val="heading 4"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="280" w:after="290" w:line="374" w:lineRule="auto"/><w:outlineLvl w:val="3"/></w:pPr><w:rPr><w:rFonts w:ascii="黑体" w:hAnsi="黑体" w:eastAsia="黑体"/><w:b/><w:bCs/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading5"><w:name w:val="heading 5"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="280" w:after="290" w:line="374" w:lineRule="auto"/><w:outlineLvl w:val="4"/></w:pPr><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:b/><w:bCs/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading6"><w:name w:val="heading 6"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="280" w:after="290" w:line="374" w:lineRule="auto"/><w:outlineLvl w:val="5"/></w:pPr><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:b/><w:bCs/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading7"><w:name w:val="heading 7"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="280" w:after="290" w:line="374" w:lineRule="auto"/><w:outlineLvl w:val="6"/></w:pPr><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:b/><w:bCs/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading8"><w:name w:val="heading 8"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="280" w:after="290" w:line="374" w:lineRule="auto"/><w:outlineLvl w:val="7"/></w:pPr><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:b/><w:bCs/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading9"><w:name w:val="heading 9"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="280" w:after="290" w:line="374" w:lineRule="auto"/><w:outlineLvl w:val="8"/></w:pPr><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:b/><w:bCs/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="TOCHeading"><w:name w:val="TOC Heading"/><w:basedOn w:val="Heading1"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:outlineLvl w:val="9"/></w:pPr><w:rPr><w:rFonts w:ascii="黑体" w:hAnsi="黑体" w:eastAsia="黑体"/><w:sz w:val="32"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="TOC1"><w:name w:val="toc 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:line="360" w:lineRule="auto"/><w:ind w:left="0"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="TOC2"><w:name w:val="toc 2"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:line="360" w:lineRule="auto"/><w:ind w:left="420"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="TOC3"><w:name w:val="toc 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:line="360" w:lineRule="auto"/><w:ind w:left="840"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="TOC4"><w:name w:val="toc 4"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:line="360" w:lineRule="auto"/><w:ind w:left="1260"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="TOC5"><w:name w:val="toc 5"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:line="360" w:lineRule="auto"/><w:ind w:left="1680"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="TOC6"><w:name w:val="toc 6"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:line="360" w:lineRule="auto"/><w:ind w:left="2100"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="TOC7"><w:name w:val="toc 7"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:line="360" w:lineRule="auto"/><w:ind w:left="2520"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="TOC8"><w:name w:val="toc 8"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:line="360" w:lineRule="auto"/><w:ind w:left="2940"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="TOC9"><w:name w:val="toc 9"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:line="360" w:lineRule="auto"/><w:ind w:left="3360"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="Header"><w:name w:val="header"/><w:basedOn w:val="Normal"/><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="auto"/></w:pBdr><w:tabs><w:tab w:val="center" w:pos="4153"/><w:tab w:val="right" w:pos="8306"/></w:tabs><w:snapToGrid w:val="0"/><w:jc w:val="center"/></w:pPr><w:rPr><w:sz w:val="18"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Footer"><w:name w:val="footer"/><w:basedOn w:val="Normal"/><w:pPr><w:tabs><w:tab w:val="center" w:pos="4153"/><w:tab w:val="right" w:pos="8306"/></w:tabs><w:snapToGrid w:val="0"/><w:jc w:val="left"/></w:pPr><w:rPr><w:sz w:val="18"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:rPr><w:rFonts w:ascii="Arial" w:eastAsia="黑体"/><w:sz w:val="20"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Code"><w:name w:val="Code"/><w:basedOn w:val="Normal"/><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="F5F6F7"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/><w:jc w:val="left"/></w:pPr><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Consolas"/><w:sz w:val="19"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="720"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="QuoteIntense"><w:name w:val="Intense Quote"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:pBdr><w:left w:val="single" w:sz="18" w:space="8" w:color="8C8C8C"/></w:pBdr><w:ind w:left="284"/></w:pPr><w:rPr><w:color w:val="646A73"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="CommentText"><w:name w:val="annotation text"/><w:basedOn w:val="Normal"/><w:pPr><w:jc w:val="left"/></w:pPr></w:style>
<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/></w:style>
<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>
<w:style w:type="character" w:styleId="CommentReference"><w:name w:val="annotation reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:sz w:val="21"/></w:rPr></w:style>
<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:semiHidden/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>
<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style>
<w:style w:type="numbering" w:styleId="NoList"><w:name w:val="No List"/><w:semiHidden/></w:style>
</w:styles>"##;

// ---------- tests ----------

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn unzip(bytes: &[u8]) -> std::collections::HashMap<String, String> {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut out = std::collections::HashMap::new();
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            let name = f.name().unwrap().to_string();
            if name.ends_with(".xml") || name.ends_with(".rels") {
                let mut s = String::new();
                std::io::Read::read_to_string(&mut f, &mut s).unwrap();
                out.insert(name, s);
            }
        }
        out
    }

    /// The package with `parts` (xml/rels text) replacing or adding entries.
    fn zip_parts(parts: &std::collections::HashMap<String, String>) -> Vec<u8> {
        use std::io::Write as _;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        let mut names: Vec<_> = parts.keys().collect();
        names.sort_by_key(|n| (n.as_str() != "[Content_Types].xml", n.to_string()));
        for name in names { z.start_file(name.as_str(), zip::write::SimpleFileOptions::default()).unwrap(); z.write_all(parts[name].as_bytes()).unwrap(); }
        z.finish().unwrap().into_inner()
    }

    fn assert_textbox_fill_xml(bytes: &[u8], expected: &str) {
        let parts = unzip(bytes);
        let xml = &parts["word/document.xml"];
        assert!(xml.contains(&format!("<a:solidFill><a:srgbClr val=\"{expected}\"/></a:solidFill>")), "{xml}");
        assert!(xml.contains(&format!("fillcolor=\"#{expected}\"")), "{xml}");
    }

    fn assert_textbox_fill_round_trips(doc: &Document, expected: &str) {
        let bytes = export(doc, &Options::default()).bytes;
        assert_textbox_fill_xml(&bytes, expected);
        let imported = import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(tb) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
        assert_eq!(tb.fill.as_ref().map(|c| c.0.as_str()), Some(expected));
        let bytes = export(&imported.doc, &Options::default()).bytes;
        assert_textbox_fill_xml(&bytes, expected);
        let reopened = import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(tb) = &reopened.doc.blocks[0].kind else { panic!("textbox missing") };
        assert_eq!(tb.fill.as_ref().map(|c| c.0.as_str()), Some(expected));
    }

    /// task-44: every part parses under a **strict** XML parser (roxmltree —
    /// catches mangled attribute syntax like `main"xmlns:m` that lenient
    /// readers such as textutil/quick-xml slide past).
    fn check_xml(parts: &std::collections::HashMap<String, String>) {
        for (name, text) in parts {
            roxmltree::Document::parse(text).unwrap_or_else(|e| panic!("{name} not well-formed: {e}\n{text}"));
        }
    }

    #[test]
    fn blank_document_package() {
        let doc = Document::default();
        let out = export(&doc, &Options::default());
        assert!(!out.bytes.is_empty() && out.missing == 0);
        let parts = unzip(&out.bytes);
        for name in ["[Content_Types].xml", "_rels/.rels", "docProps/core.xml", "docProps/app.xml", "word/document.xml", "word/_rels/document.xml.rels", "word/styles.xml", "word/settings.xml", "word/numbering.xml", "word/fontTable.xml", "word/theme/theme1.xml", "word/footer1.xml"] {
            assert!(parts.contains_key(name), "missing part {name}");
        }
        let body = &parts["word/document.xml"];
        assert!(body.contains("<w:pgSz w:w=\"11906\" w:h=\"16838\"/>"), "{body}");
        assert!(body.contains("w:footerReference"));
        assert!(parts["word/footer1.xml"].contains(" PAGE "));
        assert!(parts["word/styles.xml"].contains("w:eastAsia=\"宋体\""));
        check_xml(&parts);
    }

    /// 批注: anchored runs become commentRangeStart/End + commentReference and
    /// word/comments.xml ships only when the document has comments.
    #[test]
    fn comments_package() {
        let mut plain = Document::default();
        let parts = unzip(&export(&plain, &Options::default()).bytes);
        assert!(!parts.contains_key("word/comments.xml"));
        assert!(!parts["[Content_Types].xml"].contains("comments"));

        let mut rich = RichText::plain("前 ");
        rich.push("锚点", Marks { comment: Some("c1".into()), ..Default::default() });
        rich.push(" 后", Marks::default());
        let mut doc = Document { blocks: vec![Block::text("前言")], comments: vec![], ..Default::default() };
        doc.blocks.push(Block::new(BlockKind::Text, rich));
        doc.comments.push(Comment { id: "c1".into(), author: "情酱".into(), date: "2025-01-31".into(), text: "核对一下".into(), resolved: false });
        doc.comments.push(Comment { id: "c2".into(), text: "没锚点也导出".into(), resolved: true, ..Comment::default() });
        plain = doc;
        let parts = unzip(&export(&plain, &Options::default()).bytes);
        let comments = &parts["word/comments.xml"];
        assert!(comments.contains("<w:comment w:id=\"0\" w:author=\"情酱\" w:date=\"2025-01-31T00:00:00Z\">"), "{comments}");
        assert!(comments.contains("<w:comment w:id=\"1\""));
        assert!(comments.contains("【已解决】没锚点也导出"));
        assert!(comments.contains("CommentText"));
        let body = &parts["word/document.xml"];
        assert!(body.contains("<w:commentRangeStart w:id=\"0\"/>"), "{body}");
        assert!(body.contains("<w:commentRangeEnd w:id=\"0\"/>"));
        assert!(body.contains("<w:commentReference w:id=\"0\"/>"));
        assert!(!body.contains("w:id=\"1\""));
        assert!(parts["[Content_Types].xml"].contains("comments+xml"));
        assert!(parts["word/_rels/document.xml.rels"].contains("Target=\"comments.xml\""));
        check_xml(&parts);
    }

    fn fixture_doc() -> Document {
        let cell = |s: &str| TableCell { blocks: vec![Block::text(s)], ..TableCell::empty() };
        let mut rich = RichText::plain("普通 ");
        rich.push("加粗", Marks { bold: true, ..Default::default() });
        rich.push("链接", Marks { link: Some("https://example.com".into()), ..Default::default() });
        rich.push("代码", Marks { code: true, ..Default::default() });
        Document {
            title: RichText::plain("导出测试"),
            blocks: vec![
                Block::new(BlockKind::Heading { level: 1, seq_auto: true }, RichText::plain("第一章")),
                Block::new(BlockKind::Heading { level: 2, seq_auto: true }, RichText::plain("小节")),
                Block::new(BlockKind::Text, rich),
                Block::new(BlockKind::Bullet, RichText::plain("要点一")),
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("第一条")),
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("第二条")),
                Block::new(BlockKind::Ordered { seq: Some(9) }, RichText::plain("第九条")),
                Block::new(BlockKind::Todo { done: true }, RichText::plain("已完成")),
                Block::new(BlockKind::Code { lang: "rust".into(), caption: Some("示例".into()), wrap: false }, RichText::plain("fn a() {}\nfn b() {}")),
                Block::new(BlockKind::Divider, RichText::default()),
                Block::new(BlockKind::Table(Table { column_grid: None, column_revisions: vec![None; 2],
                    col_widths: vec![100., 100.],
                    col_aligns: vec![],
                    header_rows: 1,
                    header_col: false,
                    row_revisions: vec![None; 4],
                    rows: vec![
                        vec![cell("指标"), cell("数值")],
                        vec![TableCell { blocks: vec![Block::text("合并")], colspan: 2, ..TableCell::empty() }, TableCell::covered()],
                        vec![TableCell { blocks: vec![Block::text("跨行")], rowspan: 2, ..TableCell::empty() }, cell("a")],
                        vec![TableCell::covered(), cell("b")],
                    ],
                }), RichText::default()),
                Block::new(BlockKind::SubPageList, RichText::default()),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn full_document_xml() {
        let subs = vec!["子页A".to_string(), "子页B".to_string()];
        let mut page = PageSetup::default();
        page.header.text = "页眉文字".into();
        page.title_page = true;
        let out = export(&fixture_doc(), &Options { sub_pages: &subs, page: Some(&page), toc: true, ..Default::default() });
        assert_eq!(out.missing, 0);
        let parts = unzip(&out.bytes);
        check_xml(&parts);
        let body = &parts["word/document.xml"];
        assert!(parts.contains_key("word/header1.xml") && parts["word/header1.xml"].contains("页眉文字"));
        assert!(body.contains("<w:headerReference"), "header ref");
        assert!(body.contains("<w:titlePg/>"));
        assert!(body.contains("TOC \\o \"1-3\""));
        assert!(body.contains("_Toc000001") && body.contains("PAGEREF _Toc000001"));
        assert!(body.contains("<w:pStyle w:val=\"Heading1\"/>") && body.contains("1. "));
        assert!(body.contains("<w:b/>") && body.contains("<w:rStyle w:val=\"Hyperlink\"/>"));
        assert!(body.contains("Consolas"));
        assert!(body.contains("☑") && body.contains("<w:strike/>"));
        assert!(body.contains("<w:tblHeader/>") && body.contains("<w:gridSpan w:val=\"2\"/>"));
        assert!(body.contains("<w:vMerge w:val=\"restart\"/>") && body.contains("<w:vMerge/>"));
        assert!(body.contains("子页A"));
        // Ordered list: run of two shares one numId, restart at 9 another. Both say where they begin.
        let numbering = &parts["word/numbering.xml"];
        assert!(numbering.contains("startOverride w:val=\"1\"") && numbering.contains("startOverride w:val=\"9\""), "{numbering}");
        // Rels cover hyperlink + header/footer/styles.
        let rels = &parts["word/_rels/document.xml.rels"];
        assert!(rels.contains("Target=\"https://example.com\" TargetMode=\"External\""), "{rels}");
        assert!(rels.contains("header1.xml") && rels.contains("numbering.xml"));
    }

    #[test]
    fn tracking_setting_round_trips_and_explicit_false_is_respected() {
        let default = SETTINGS.replace("</w:settings>", "<w:updateFields w:val=\"true\"/></w:settings>");
        assert_eq!(settings_xml(&PageSetup::default(), &TrackSettings::default(), &[]), default);
        let mut doc = Document::default();
        doc.tracking.enabled = true;
        doc.tracking.author = "本地 & <评审> \"甲\"".into();
        let out = export(&doc, &Options::default());
        let pkg = pureoffice_opc::Package::read(&out.bytes).unwrap();
        let settings = pkg.text("word/settings.xml").unwrap();
        assert!(settings.contains("<w:trackRevisions/>"));
        assert!(settings.contains("</w:compat><w:docVars><w:docVar w:name=\"PureOffice.RevisionAuthor\" w:val=\"本地 &amp; &lt;评审&gt; &quot;甲&quot;\"/></w:docVars>"));
        assert!(settings.find("</w:compat><w:docVars>").unwrap() < settings.find("<m:mathPr>").unwrap());
        assert!(settings.find("<w:updateFields").unwrap() < settings.find("<w:compat>").unwrap());
        assert!(settings.find("<w:trackRevisions").unwrap() < settings.find("<w:defaultTabStop").unwrap());
        let mut page = PageSetup::default();
        page.even_odd = true;
        let ordered = settings_xml(&page, &doc.tracking, &[]);
        assert!(ordered.find("<w:defaultTabStop").unwrap() < ordered.find("<w:evenAndOddHeaders").unwrap());
        assert!(ordered.find("<w:evenAndOddHeaders").unwrap() < ordered.find("<w:drawingGridVerticalSpacing").unwrap());
        let default_core = pureoffice_opc::Package::read(&export(&Document::default(), &Options::default()).bytes).unwrap();
        assert_eq!(pkg.text("docProps/core.xml"), default_core.text("docProps/core.xml"));
        let imported = import(&out.bytes, &ImportOptions::default()).unwrap();
        assert!(imported.doc.tracking.enabled);
        assert_eq!(imported.doc.tracking.author, doc.tracking.author);

        let mut pkg = pureoffice_opc::Package::read(&out.bytes).unwrap();
        let settings = pkg.text("word/settings.xml").unwrap().replace("<w:trackRevisions/>", "<w:trackRevisions w:val=\"false\"/>");
        pkg.put("word/settings.xml", settings, None);
        let imported = import(&pkg.write(), &ImportOptions::default()).unwrap();
        assert!(!imported.doc.tracking.enabled);
        assert_eq!(imported.doc.tracking.author, doc.tracking.author);
    }

    /// Typing and backspacing under 修订 continue one revision each; the
    /// merged runs export as one w:ins / w:del and come back as one change.
    #[test]
    fn continued_typing_revisions_round_trip_as_one_change() {
        use crate::editor::core::{Core, Pos, Selection};
        let mut doc = Document { blocks: vec![Block::text("abc")], ..Default::default() };
        doc.tracking.enabled = true;
        doc.tracking.author = "Ada".into();
        let mut core = Core::new(doc);
        let id = core.doc.blocks[0].id;
        core.sel = Selection::caret(Pos::new(id, 1));
        for ch in ["修", "订", "x", "y"] { core.insert_text(ch); core.break_coalescing(); }
        core.sel = Selection::caret(Pos::new(id, core.len_of(id)));
        for _ in 0..2 { core.backspace(); core.break_coalescing(); }
        let changes = |text: &RichText| -> Vec<(String, Tracked)> {
            let mut out: Vec<(String, Tracked)> = Vec::new();
            for (r, m) in text.spans() {
                let Some(t) = &m.tracked else { continue };
                match out.last_mut() { Some((s, last)) if last == t => s.push_str(&text.text[r]), _ => out.push((text.text[r].to_string(), t.clone())) }
            }
            out
        };
        let before = changes(core.text_of(id).unwrap());
        assert_eq!(before.iter().map(|(s, t)| (s.as_str(), t.kind)).collect::<Vec<_>>(), vec![("修订xy", TrackKind::Ins), ("bc", TrackKind::Del)]);
        let bytes = export(&core.doc, &Options::default()).bytes;
        let body = unzip(&bytes)["word/document.xml"].clone();
        assert_eq!((body.matches("<w:ins ").count(), body.matches("<w:del ").count()), (1, 1), "{body}");
        let imported = import(&bytes, &ImportOptions::default()).unwrap();
        let paragraph = imported.doc.blocks.iter().find(|b| b.text.text == "a修订xybc").unwrap();
        assert_eq!(changes(&paragraph.text), before);
        let reparsed = crate::docxml::parse(&crate::docxml::serialize(&core.doc)).unwrap();
        assert_eq!(changes(&reparsed.blocks[0].text), before);
    }

    #[test]
    fn writer_revision_metadata_round_trips_through_docx() {
        let mut doc = Document::default();
        doc.tracking.enabled = true;
        doc.tracking.author = "Local Author".into();
        let mut text = RichText::default();
        text.push("删除", Marks { bold: true, tracked: Some(Tracked { kind: TrackKind::Del, id: "73".into(), author: "Local Author".into(), date: "2026-02-03T04:05:06Z".into() }), ..Default::default() });
        text.push("插入🙂", Marks { italic: true, tracked: Some(Tracked { kind: TrackKind::Ins, id: "74".into(), author: "Local Author".into(), date: "2026-02-03T04:05:07Z".into() }), ..Default::default() });
        text.push(" plain text", Marks { format_revision: Some(RunFormatRevision {
            metadata: RevisionMetadata { id: "75".into(), author: "Another Author".into(), date: "2026-02-03T04:05:08Z".into() },
            previous: Box::new(Marks { italic: true, ..Default::default() }),
        }), ..Default::default() });
        doc.blocks.push(Block::new(BlockKind::Text, text));
        let bytes = export(&doc, &Options::default()).bytes;
        let parts = unzip(&bytes);
        let body = &parts["word/document.xml"];
        assert!(body.contains("<w:del w:id=\"73\" w:author=\"Local Author\" w:date=\"2026-02-03T04:05:06Z\">"));
        assert!(body.contains("<w:ins w:id=\"74\" w:author=\"Local Author\" w:date=\"2026-02-03T04:05:07Z\">"));
        let imported = import(&bytes, &ImportOptions::default()).unwrap();
        assert!(imported.doc.tracking.enabled);
        assert_eq!(imported.doc.tracking.author, TrackSettings::default().author);
        let paragraph = imported.doc.blocks.iter().find(|b| b.text.text == "删除插入🙂 plain text").unwrap();
        let revisions: Vec<_> = paragraph.text.spans().filter_map(|(_, m)| m.tracked.clone()).collect();
        assert_eq!(revisions, vec![
            Tracked { kind: TrackKind::Del, id: "73".into(), author: "Local Author".into(), date: "2026-02-03T04:05:06Z".into() },
            Tracked { kind: TrackKind::Ins, id: "74".into(), author: "Local Author".into(), date: "2026-02-03T04:05:07Z".into() },
        ]);
        let format = paragraph.text.spans().find_map(|(_, marks)| marks.format_revision.as_ref()).unwrap();
        assert_eq!(format.metadata.id, "75");
        assert_eq!(format.metadata.author, "Another Author");
        assert!(format.previous.italic);
    }

    #[test]
    fn format_and_paragraph_mark_revisions_round_trip_through_docx() {
        let mut doc = Document { blocks: vec![Block::text("A🙂B"), Block::text("paragraph")], ..Default::default() };
        doc.tracking.enabled = true;
        doc.tracking.author = "Ada".into();
        let mut core = crate::editor::core::Core::new(doc);
        let first = core.doc.blocks[0].id;
        let paragraph = core.doc.blocks[1].id;
        core.sel = crate::editor::core::Selection { anchor: crate::editor::core::Pos::new(first, 0), head: crate::editor::core::Pos::new(first, 1) };
        core.apply_marks(|marks| marks.bold = true);
        let run_format_id = core.text_of(first).unwrap().spans().next().unwrap().1.format_revision.as_ref().unwrap().metadata.id.clone();
        core.set_align(&[paragraph], Align::Center);
        let paragraph_format_id = core.block(paragraph).unwrap().paragraph_format_revision.as_ref().unwrap().metadata.id.clone();
        core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(first, 1));
        core.enter();
        let paragraph_mark_id = core.block(first).unwrap().paragraph_mark.as_ref().unwrap().id.clone();

        let bytes = export(&core.doc, &Options::default()).bytes;
        let body = unzip(&bytes)["word/document.xml"].clone();
        assert!(body.contains("<w:rPrChange"), "{body}");
        assert!(body.contains("<w:pPrChange"), "{body}");
        assert!(body.contains("<w:ins w:id="), "{body}");
        let imported = import(&bytes, &ImportOptions::default()).unwrap();
        let first_imported = imported.doc.blocks.iter().find(|b| b.text.text == "A").unwrap();
        let run = first_imported.text.spans().next().unwrap().1;
        assert!(run.bold);
        assert!(!run.format_revision.as_ref().unwrap().previous.bold);
        assert_eq!(run.format_revision.as_ref().unwrap().metadata.author, "Ada");
        assert_eq!(run.format_revision.as_ref().unwrap().metadata.id, run_format_id);
        assert_eq!(first_imported.paragraph_mark.as_ref().unwrap().id, paragraph_mark_id);
        let formatted = imported.doc.blocks.iter().find(|b| b.paragraph_format_revision.is_some()).unwrap();
        assert_eq!(formatted.align, Align::Center);
        assert_eq!(formatted.paragraph_format_revision.as_ref().unwrap().previous.align, Align::Left);
        assert_eq!(formatted.paragraph_format_revision.as_ref().unwrap().metadata.id, paragraph_format_id);

        let mut review = crate::editor::core::Core::new(imported.doc);
        assert!(review.review_by_id(crate::editor::core::ReviewKind::RunFormat, &run_format_id, false));
        assert!(review.review_by_id(crate::editor::core::ReviewKind::ParagraphFormat, &paragraph_format_id, false));
        assert!(review.review_by_id(crate::editor::core::ReviewKind::ParagraphMark, &paragraph_mark_id, false));
        assert!(review.doc.blocks.iter().any(|b| b.text.text == "A🙂B"));
    }

    #[test]
    fn format_and_boundary_revisions_round_trip_inside_table_cells() {
        let mut cell = TableCell::empty();
        cell.blocks = vec![Block::text("A🙂B"), Block::text("cell format")];
        let table = Table { column_grid: None, column_revisions: vec![None; 1], col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None], rows: vec![vec![cell]] };
        let mut doc = Document { blocks: vec![Block::new(BlockKind::Table(table), RichText::default())], ..Default::default() };
        doc.tracking.enabled = true;
        doc.tracking.author = "Ada".into();
        let mut core = crate::editor::core::Core::new(doc);
        let (first, formatted) = match &core.doc.blocks[0].kind {
            BlockKind::Table(table) => (table.rows[0][0].blocks[0].id, table.rows[0][0].blocks[1].id),
            _ => unreachable!(),
        };
        core.set_align(&[formatted], Align::Center);
        core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(first, 1));
        core.enter();
        let mark_id = core.block(first).unwrap().paragraph_mark.as_ref().unwrap().id.clone();
        let format_id = core.block(formatted).unwrap().paragraph_format_revision.as_ref().unwrap().metadata.id.clone();
        let bytes = export(&core.doc, &Options::default()).bytes;
        let imported = import(&bytes, &ImportOptions::default()).unwrap();
        let table = imported.doc.blocks.iter().find_map(|b| if let BlockKind::Table(t) = &b.kind { Some(t) } else { None }).unwrap();
        assert!(table.rows[0][0].blocks.iter().any(|b| b.paragraph_mark.as_ref().is_some_and(|m| m.id == mark_id)));
        assert!(table.rows[0][0].blocks.iter().any(|b| b.paragraph_format_revision.as_ref().is_some_and(|r| r.metadata.id == format_id)));
        let mut review = crate::editor::core::Core::new(imported.doc);
        assert!(review.review_by_id(crate::editor::core::ReviewKind::ParagraphMark, &mark_id, false));
        assert!(review.review_by_id(crate::editor::core::ReviewKind::ParagraphFormat, &format_id, false));
        let table = match &review.doc.blocks[0].kind { BlockKind::Table(t) => t, _ => unreachable!() };
        assert_eq!(table.rows[0][0].blocks[0].text.text, "A🙂B");
        assert_eq!(table.rows[0][0].blocks[1].align, Align::Left);
    }

    #[test]
    fn core_generated_revisions_and_local_author_survive_preserving_docx_saves() {
        let source_doc = Document { blocks: vec![Block::text("前旧🙂后")], ..Default::default() };
        let source_bytes = export(&source_doc, &Options::default()).bytes;
        let source = pureoffice_opc::Package::read(&source_bytes).unwrap();
        let imported = import(&source_bytes, &ImportOptions::default()).unwrap();
        let author = "本地 & <评审> \"甲\"";
        let mut core = crate::editor::core::Core::new(imported.doc);
        let id = core.doc.blocks[0].id;
        assert!(core.set_tracking(true, author));
        core.sel = crate::editor::core::Selection { anchor: crate::editor::core::Pos::new(id, 3), head: crate::editor::core::Pos::new(id, 10) };
        core.replace_in_block(id, 3..10, "新🙂");
        let first: Vec<_> = core.text_of(id).unwrap().spans().filter_map(|(_, m)| m.tracked.clone()).collect();
        assert_eq!(first.len(), 2);
        assert_eq!(first.iter().map(|t| t.kind).collect::<Vec<_>>(), vec![TrackKind::Del, TrackKind::Ins]);
        assert!(first.iter().all(|t| t.author == author && t.id.parse::<u64>().is_ok() && t.date.ends_with('Z')));

        let saved = export_preserving(&core.doc, &Options::default(), Some(&source), pureoffice_opc::FileKind::Docx).unwrap();
        let saved_pkg = pureoffice_opc::Package::read(&saved.bytes).unwrap();
        let main = saved_pkg.main_part().unwrap();
        let settings_rel = saved_pkg.rels(&main).into_iter().find(|r| r.short_kind() == "settings").unwrap();
        assert_ne!(settings_rel.target, "word/settings.xml");
        let reopened = import(&saved.bytes, &ImportOptions::default()).unwrap();
        assert_eq!(reopened.doc.tracking.author, author);
        let reopened_text = &reopened.doc.blocks[0].text;
        assert_eq!(reopened_text.spans().filter_map(|(_, m)| m.tracked.clone()).collect::<Vec<_>>(), first);

        let mut second = crate::editor::core::Core::new(reopened.doc);
        let id = second.doc.blocks[0].id;
        let end = second.text_of(id).unwrap().len();
        second.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(id, end));
        second.insert_text("末");
        let expected: Vec<_> = second.text_of(id).unwrap().spans().filter_map(|(_, m)| m.tracked.clone()).collect();
        assert_eq!(expected.len(), 3);
        assert_ne!(expected[1].id, expected[2].id);
        let saved_again = export_preserving(&second.doc, &Options::default(), Some(&saved_pkg), pureoffice_opc::FileKind::Docx).unwrap();
        let reopened_again = import(&saved_again.bytes, &ImportOptions::default()).unwrap();
        assert_eq!(reopened_again.doc.tracking.author, author);
        assert_eq!(reopened_again.doc.blocks[0].text.spans().filter_map(|(_, m)| m.tracked.clone()).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn exports_omml_equation() {
        // A <latex> inline becomes real OMML structure, not a text shell.
        let mut rich = RichText::plain("前 ");
        rich.push("\u{fffc}", Marks { inline: Some(crate::docxml::to_inline(InlineKind::Equation(r"E = \sum_{i=1}^{n} \frac{1}{2} m_i v_i^2".into()))), ..Default::default() });
        rich.push(" 后", Marks::default());
        let mut doc = fixture_doc();
        doc.blocks.push(Block::new(BlockKind::Text, rich));
        let out = export(&doc, &Options::default());
        let parts = unzip(&out.bytes);
        check_xml(&parts);
        let body = &parts["word/document.xml"];
        assert!(body.contains("<m:oMath>"), "oMath: {body}");
        assert!(body.contains("<m:nary>") && body.contains("m:chr m:val=\"∑\""), "nary: {body}");
        assert!(body.contains("<m:f>"), "frac: {body}");
        // …and that OMML reads back as LaTeX on import.
        let latex = omml_to_latex(&format!("<root>{}</root>", &body[body.find("<m:oMath>").unwrap()..body.find("</m:oMath>").unwrap() + "</m:oMath>".len()]));
        assert!(latex.contains("\\sum") && latex.contains("\\frac"), "{latex}");
    }

    #[test]
    fn embeds_local_image() {
        // A 1×1 transparent PNG.
        const PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
            0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00, 0x01, 0x00, 0x00,
            0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
            0x42, 0x60, 0x82,
        ];
        let root = std::env::temp_dir().join(format!("pureoffice-docx-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/pixel.png"), PNG).unwrap();
        let doc = Document {
            blocks: vec![Block::new(BlockKind::Image { src_kind: "path".into(), src: "assets/pixel.png".into(), width: Some(1.), height: Some(1.), caption: Some("像素".into()), crop: None, wrap: None }, RichText::default())],
            ..Default::default()
        };
        let out = export(&doc, &Options { library_root: Some(&root), ..Default::default() });
        assert_eq!(out.missing, 0, "{:?}", out.warnings);
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&out.bytes)).unwrap();
        let mut names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().unwrap().to_string()).collect();
        names.sort();
        assert!(names.iter().any(|n| n == "word/media/image1.png"), "{names:?}");
        let parts = unzip(&out.bytes);
        assert!(parts["word/document.xml"].contains("<w:drawing>") && parts["word/document.xml"].contains("wp:extent"));
        assert!(parts["[Content_Types].xml"].contains("Extension=\"png\""));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A picture without a size of its own is written as large as it is, and keeps its proportions.
    #[test]
    fn a_picture_without_a_size_keeps_its_own() {
        use base64::Engine as _;
        let shot = |format| {
            let mut out = std::io::Cursor::new(vec![]);
            image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(160, 90, image::Rgb([40, 90, 200]))).write_to(&mut out, format).unwrap();
            out.into_inner()
        };
        let webp = |head: &[u8]| [b"RIFF\0\0\0\0WEBP", head].concat();
        let all = [
            ("png", shot(image::ImageFormat::Png)), ("jpeg", shot(image::ImageFormat::Jpeg)), ("gif", shot(image::ImageFormat::Gif)), ("bmp", shot(image::ImageFormat::Bmp)),
            ("webp", webp(b"VP8X\x0a\0\0\0\0\0\0\0\x9f\0\0\x59\0\0")), ("webp", webp(&[b"VP8L\x05\0\0\0\x2f".as_slice(), &(159u32 | 89 << 14).to_le_bytes()].concat())),
            ("webp", webp(b"VP8 \x0a\0\0\0\0\0\0\x9d\x01\x2a\xa0\0\x5a\0")),
        ];
        for (kind, bytes) in all {
            let src = format!("data:image/{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
            for (width, height, crop, want) in [(None, None, None, (160, 90)), (Some(80.), None, None, (80, 45)), (None, Some(180.), None, (320, 180)),
                (None, None, Some([0.25, 0., 0.75, 1.]), (80, 90)), (Some(40.), None, Some([0.25, 0., 0.75, 1.]), (40, 45))] {
                let image = Block::new(BlockKind::Image { src_kind: "src".into(), src: src.clone(), width, height, caption: None, crop, wrap: None }, RichText::default());
                let out = export(&Document { blocks: vec![image], ..Default::default() }, &Options::default());
                assert_eq!(out.missing, 0, "{:?}", out.warnings);
                let xml = &unzip(&out.bytes)["word/document.xml"];
                assert!(xml.contains(&format!("<wp:extent cx=\"{}\" cy=\"{}\"/>", want.0 * 9525, want.1 * 9525)), "{kind} {want:?} {xml}");
                if kind != "webp" {
                    let back = import::import(&out.bytes, &Default::default()).unwrap().doc;
                    assert!(back.blocks.iter().any(|b| matches!(&b.kind, BlockKind::Image { width, height, .. } if (*width, *height) == (Some(want.0 as f32), Some(want.1 as f32)))), "{kind} {want:?}");
                }
            }
        }
    }

    #[test]
    fn asymmetric_body_image_crop_uses_ooxml_insets_and_round_trips() {
        let src = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGIAAQAABQABDQottAAAAABJRU5ErkJggg==";
        let endpoints = [0.2, 0.1, 0.8, 0.7];
        let doc = Document { blocks: vec![Block::new(BlockKind::Image { src_kind: "src".into(), src: src.into(), width: Some(120.), height: Some(120.), caption: None, crop: Some(endpoints), wrap: None }, RichText::default())], ..Default::default() };
        let out = export(&doc, &Options::default());
        assert_eq!(out.missing, 0, "{:?}", out.warnings);
        let correct = "<a:srcRect l=\"20000\" t=\"10000\" r=\"20000\" b=\"30000\"/>";
        assert!(unzip(&out.bytes)["word/document.xml"].contains(correct), "{}", unzip(&out.bytes)["word/document.xml"]);

        let imported = import(&out.bytes, &ImportOptions::default()).unwrap();
        let crop = imported.doc.blocks.iter().find_map(|b| match &b.kind { BlockKind::Image { crop, .. } => Some(*crop), _ => None }).flatten();
        assert_eq!(crop, Some(endpoints));
        let reexported = export(&imported.doc, &Options::default());
        assert!(unzip(&reexported.bytes)["word/document.xml"].contains(correct));
    }

    #[test]
    fn legacy_body_image_crop_endpoints_are_recovered() {
        let legacy = [0.2, 0.1, 0.8, 0.7];
        assert_eq!(body_crop_from_src_rect(legacy), Some(legacy));
        // Exact 100% totals can look like a sub-float sliver before recovery.
        let wide_legacy = [0.1, 0.1, 0.9, 0.9];
        assert_eq!(body_crop_from_src_rect(wide_legacy), Some(wide_legacy));
        // Valid OOXML insets still win when they can also be read as endpoints.
        assert_eq!(body_crop_from_src_rect([0.1, 0.1, 0.2, 0.2]), Some([0.1, 0.1, 0.8, 0.8]));
    }

    #[test]
    fn inline_imported_image_survives_docx_export_round_trip() {
        const PNG:&[u8]=&[
            0x89,0x50,0x4E,0x47,0x0D,0x0A,0x1A,0x0A,0x00,0x00,0x00,0x0D,0x49,0x48,0x44,0x52,
            0x00,0x00,0x00,0x01,0x00,0x00,0x00,0x01,0x08,0x06,0x00,0x00,0x00,0x1F,0x15,0xC4,
            0x89,0x00,0x00,0x00,0x0D,0x49,0x44,0x41,0x54,0x78,0x9C,0x62,0x00,0x01,0x00,0x00,
            0x05,0x00,0x01,0x0D,0x0A,0x2D,0xB4,0x00,0x00,0x00,0x00,0x49,0x45,0x4E,0x44,0xAE,0x42,0x60,0x82,
        ];
        let root=std::env::temp_dir().join(format!("pureoffice-inline-image-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/pixel.png"),PNG).unwrap();
        let doc=Document { blocks:vec![Block::new(BlockKind::Image { src_kind:"path".into(),src:"assets/pixel.png".into(),width:Some(1.),height:Some(1.),caption:None,crop:None,wrap:None },RichText::default())],..Default::default() };
        let input=export(&doc,&Options { library_root:Some(&root),..Default::default() }).bytes;
        let imported=import(&input,&ImportOptions::default()).unwrap();
        assert_eq!(imported.missing,0,"{:?}",imported.warnings);
        let src=imported.doc.blocks.iter().find_map(|b| match &b.kind { BlockKind::Image { src,.. }=>Some(src.clone()), _=>None }).expect("image missing");
        assert!(src.starts_with("data:image/png;base64,"));
        let output=export(&imported.doc,&Options::default());
        assert_eq!(output.missing,0,"{:?}",output.warnings);
        let package=pureoffice_opc::Package::read(&output.bytes).unwrap();
        assert_eq!(package.get("word/media/image1.png"),Some(PNG));
        let round_trip=import(&output.bytes,&ImportOptions::default()).unwrap();
        assert_eq!(round_trip.missing,0);
        let round_trip_src=round_trip.doc.blocks.iter().find_map(|b| match &b.kind { BlockKind::Image { src,.. }=>Some(src), _=>None }).expect("round-trip image missing");
        assert_eq!(round_trip_src,&src);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_image_counts() {
        let doc = Document {
            blocks: vec![Block::new(BlockKind::Image { src_kind: "path".into(), src: "assets/gone.png".into(), width: None, height: None, caption: None, crop: None, wrap: None }, RichText::default())],
            ..Default::default()
        };
        let out = export(&doc, &Options { library_root: Some(std::path::Path::new("/nonexistent")), ..Default::default() });
        assert_eq!(out.missing, 1);
        assert!(!out.warnings.is_empty());
    }

    #[test]
    fn page_color_and_paragraph_shading_round_trip() {
        let mut page = PageSetup { page_color: Some(0xFFF2CC), ..Default::default() };
        let mut doc = Document { blocks: vec![Block::text("shaded"), Block::text("plain")], ..Default::default() };
        doc.blocks[0].bg = Some(ColorName("light-blue".into()));
        doc.blocks[0].para.absolute_line_spacing = Some(crate::model::AbsoluteLineSpacing::AtLeast(360));
        for _ in 0..2 {
            let bytes = export(&doc, &Options { page: Some(&page), ..Default::default() }).bytes;
            let pkg = pureoffice_opc::Package::read(&bytes).unwrap();
            let main = pkg.text("word/document.xml").unwrap();
            assert!(main.contains("<w:background w:color=\"FFF2CC\"/><w:body>"), "{main}");
            assert!(pkg.text("word/settings.xml").unwrap().contains("<w:zoom w:percent=\"100\"/><w:displayBackgroundShape/>"));
            let out = import(&bytes, &ImportOptions::default()).unwrap();
            assert_eq!(out.page.page_color, Some(0xFFF2CC));
            assert_eq!(out.doc.blocks[0].bg, Some(ColorName("light-blue".into())));
            assert_eq!(out.doc.blocks[0].para.absolute_line_spacing, Some(crate::model::AbsoluteLineSpacing::AtLeast(360)));
            assert!(out.doc.blocks[1].bg.is_none());
            (doc, page) = (out.doc, out.page);
        }
        page.page_color = None;
        let bytes = export(&doc, &Options { page: Some(&page), ..Default::default() }).bytes;
        let pkg = pureoffice_opc::Package::read(&bytes).unwrap();
        assert!(!pkg.text("word/document.xml").unwrap().contains("w:background"));
        assert!(!pkg.text("word/settings.xml").unwrap().contains("displayBackgroundShape"));
        assert_eq!(import(&bytes, &ImportOptions::default()).unwrap().page.page_color, None);
        let json = serde_json::to_string(&PageSetup { page_color: Some(0x123456), ..Default::default() }).unwrap();
        assert_eq!(serde_json::from_str::<PageSetup>(&json).unwrap().page_color, Some(0x123456));
        assert!(!serde_json::to_string(&PageSetup::default()).unwrap().contains("page_color"));
    }

    #[test]
    fn import_round_trip() {
        let mut page = PageSetup::default();
        page.header.text = "页眉文字".into();
        page.header.page_number = true;
        page.title_page = true;
        let bytes = export(&fixture_doc(), &Options { sub_pages: &["子页A".into()], page: Some(&page), ..Default::default() }).bytes;
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        let (doc, page) = (&out.doc, &out.page);
        assert_eq!(doc.title.text, "导出测试");
        assert!(page.title_page && page.header.text == "页眉文字" && page.header.page_number);
        let kinds: Vec<String> = doc.blocks.iter().map(|b| format!("{:?}", std::mem::discriminant(&b.kind))).collect();
        assert_eq!(kinds.len(), doc.blocks.len());
        // 标题编号被剥掉，级别保留.
        assert_eq!(doc.blocks[0].kind, BlockKind::Heading { level: 1, seq_auto: true });
        assert_eq!(doc.blocks[0].text.text, "第一章");
        assert_eq!(doc.blocks[1].kind, BlockKind::Heading { level: 2, seq_auto: true });
        // 富文本 marks.
        let rich = &doc.blocks[2].text;
        assert!(rich.text.contains("加粗") && rich.text.contains("代码"));
        assert!(rich.spans().any(|(r, m)| m.bold && &rich.text[r.clone()] == "加粗"));
        assert!(rich.spans().any(|(_, m)| m.link.as_deref() == Some("https://example.com")));
        assert!(rich.spans().any(|(_, m)| m.code));
        // 列表：bullet + 两个 ordered 段（1..2，startOverride 9）.
        assert_eq!(doc.blocks[3].kind, BlockKind::Bullet);
        assert_eq!(doc.blocks[4].kind, BlockKind::Ordered { seq: Some(1) });
        assert_eq!(doc.blocks[5].kind, BlockKind::Ordered { seq: None });
        assert_eq!(doc.blocks[6].kind, BlockKind::Ordered { seq: Some(9) });
        assert_eq!(doc.blocks[7].kind, BlockKind::Todo { done: true });
        assert_eq!(doc.blocks[7].text.text, "已完成");
        // 代码块：两行合一，空段落消失.
        assert!(matches!(doc.blocks[8].kind, BlockKind::Code { .. }));
        assert_eq!(doc.blocks[8].text.text, "fn a() {}\nfn b() {}");
        assert_eq!(doc.blocks[9].kind, BlockKind::Divider);
        // 表格：gridSpan + vMerge + 表头行.
        let BlockKind::Table(t) = &doc.blocks[10].kind else { panic!("table: {kinds:?}") };
        assert_eq!(t.header_rows, 1);
        assert_eq!(t.rows[1][0].colspan, 2);
        assert!(t.rows[1][1].is_covered());
        assert_eq!(t.rows[2][0].rowspan, 2);
        assert!(t.rows[3][0].is_covered() && !t.rows[3][1].is_covered());
        assert_eq!(t.rows[0][0].blocks[0].text.text, "指标");
        // 子页面列表导成 bullet，TOC 字段被跳过.
        let last = doc.blocks.last().unwrap();
        assert!(matches!(last.kind, BlockKind::Bullet) && last.text.text.contains("子页A"), "{last:?}");
    }

    #[test]
    fn import_rejects_garbage() {
        assert!(matches!(import(b"not a docx", &ImportOptions::default()), Err(ImportError::NotDocx)));
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        use std::io::Write as _;
        z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"<w:document").unwrap();
        let bytes = z.finish().unwrap().into_inner();
        assert!(matches!(import(&bytes, &ImportOptions::default()), Err(ImportError::Malformed(_))));
    }

    /// A Word-flavoured package (not ours): style-level lists, merged cells,
    /// a fldSimple PAGE in the footer, Letter landscape.
    #[test]
    fn import_word_shapes() {
        use crate::page::Paper;
        use std::io::Write as _;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        let put = |z: &mut zip::ZipWriter<std::io::Cursor<Vec<u8>>>, name: &str, data: &str| {
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(data.as_bytes()).unwrap();
        };
        put(&mut z, "word/_rels/document.xml.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x" Target="footer1.xml"/></Relationships>"#);
        put(&mut z, "word/styles.xml", r#"<?xml version="1.0"?><w:styles xmlns:w="x"><w:style w:styleId="ListBullet"><w:name w:val="List Bullet"/><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr></w:style><w:style w:styleId="ListNumber"><w:name w:val="List Number"/><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr></w:style></w:styles>"#);
        put(&mut z, "word/numbering.xml", r#"<?xml version="1.0"?><w:numbering xmlns:w="x"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="2"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="3"><w:abstractNumId w:val="2"/></w:num></w:numbering>"#);
        put(&mut z, "word/footer1.xml", r#"<?xml version="1.0"?><w:ftr xmlns:w="x"><w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>第</w:t></w:r><w:fldSimple w:instr=" PAGE "><w:r><w:t>3</w:t></w:r></w:fldSimple><w:r><w:t>页</w:t></w:r></w:p></w:ftr>"#);
        put(&mut z, "word/document.xml", r#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body>
            <w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>Foreign</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Head</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="ListBullet"/></w:pPr><w:r><w:t>bul</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="ListNumber"/></w:pPr><w:r><w:t>one</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="ListNumber"/></w:pPr><w:r><w:t>two</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
              <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>wide</w:t></w:r></w:p></w:tc></w:tr>
              <w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>tall</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc></w:tr>
              <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>y</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            <w:sectPr><w:headerReference w:type="default" r:id="rId1" xmlns:r="r"/><w:footerReference w:type="default" r:id="rId1" xmlns:r="r"/><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="1152" w:right="1152" w:bottom="1152" w:left="1152" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>
            </w:body></w:document>"#);
        let bytes = z.finish().unwrap().into_inner();
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(out.doc.title.text, "Foreign");
        assert_eq!(out.doc.blocks[0].kind, BlockKind::Heading { level: 1, seq_auto: false });
        assert_eq!(out.doc.blocks[1].kind, BlockKind::Bullet);
        assert_eq!(out.doc.blocks[2].kind, BlockKind::Ordered { seq: Some(1) });
        assert_eq!(out.doc.blocks[3].kind, BlockKind::Ordered { seq: None });
        let BlockKind::Table(t) = &out.doc.blocks[4].kind else { panic!("{:?}", out.doc.blocks[4].kind) };
        assert_eq!(t.rows[0][0].colspan, 2);
        assert_eq!(t.rows[1][0].rowspan, 2);
        assert!(t.rows[2][0].is_covered());
        assert_eq!(t.rows[2][0].blocks.len(), 0);
        // Letter landscape (15840×12240 twips), margins 1152 twips = 76.8px.
        assert!(!out.page.portrait && out.page.paper == Paper::Letter);
        assert!((out.page.margins.top - 76.8).abs() < 0.1);
        assert_eq!(out.page.footer.text, "第{page}页");
        assert_eq!(out.page.footer.align, "right");
    }

    /// Minimal package writer for import tests.
    pub(crate) fn mk_docx(parts: &[(&str, &str)]) -> Vec<u8> {
        use std::io::Write as _;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        for (name, data) in parts {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(data.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    #[test]
    fn import_comments() {
        let bytes = mk_docx(&[
            ("word/document.xml", r#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body>
                <w:p><w:r><w:t>前面</w:t></w:r>
                  <w:commentRangeStart w:id="0"/>
                  <w:r><w:t>重点</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>内容</w:t></w:r>
                  <w:commentRangeEnd w:id="0"/>
                  <w:r><w:t>后面</w:t></w:r></w:p>
                <w:p><w:commentRangeStart w:id="1"/><w:r><w:t>旧的</w:t></w:r><w:commentRangeEnd w:id="1"/></w:p>
            </w:body></w:document>"#),
            ("word/comments.xml", r#"<?xml version="1.0"?><w:comments xmlns:w="x">
                <w:comment w:id="0" w:author="张三" w:date="2026-11-08T19:00:00Z"><w:p><w:r><w:t>这条说了什么</w:t></w:r></w:p></w:comment>
                <w:comment w:id="1" w:author="李四"><w:p><w:r><w:t>【已解决】</w:t></w:r><w:r><w:t>已改</w:t></w:r></w:p></w:comment>
            </w:comments>"#),
        ]);
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        let doc = &out.doc;
        assert_eq!(doc.comments.len(), 2);
        assert_eq!(doc.comments[0].author, "张三");
        assert_eq!(doc.comments[0].date, "2026-11-08T19:00:00Z");
        assert_eq!(doc.comments[0].text, "这条说了什么");
        assert!(!doc.comments[0].resolved);
        assert!(doc.comments[1].resolved);
        assert_eq!(doc.comments[1].text, "已改");
        // Anchors: "重点内容" carries id 0, "旧的" id 1; neighbours don't.
        let p0 = &doc.blocks[0].text;
        assert_eq!(p0.text, "前面重点内容后面");
        assert_eq!(comment_anchor(&doc.blocks, "0").map(|(_, r)| p0.text[r].to_string()).as_deref(), Some("重点内容"));
        assert!(p0.spans().any(|(r, m)| &p0.text[r] == "前面" && m.comment.is_none()));
        let p1 = &doc.blocks[1].text;
        assert!(p1.spans().all(|(_, m)| m.comment.as_deref() == Some("1")));
    }

    /// Word counts a list on over what stands between its items; the model says the number there.
    /// Quotes, callouts, columns and tables in a cell and in the body: everything in them is written
    /// once, lists stay lists, and Word can open the cell.
    #[test]
    fn containers_keep_their_lists_and_write_everything_once() {
        let b = |kind, text: &str| Block::new(kind, RichText::plain(text));
        let n = |seq, text: &str| b(BlockKind::Ordered { seq }, text);
        let inside = |tag: &str| {
            let t = |s: &str| format!("{tag}-{s}.");
            vec![b(BlockKind::Text, &t("text")), n(Some(4), &t("four")), n(None, &t("five")).with_children(vec![n(None, &t("a")), b(BlockKind::Bullet, &t("dot"))]), b(BlockKind::Todo { done: false }, &t("open")), b(BlockKind::Todo { done: true }, &t("done")), b(BlockKind::Bullet, &t("bullet")), b(BlockKind::Text, &t("end"))]
        };
        let quote = |tag: &str| b(BlockKind::Quote, "").with_children(inside(tag));
        let callout = |tag: &str| b(BlockKind::Callout { emoji: "💡".into(), bg: Some(ColorName("light-yellow".into())), border: None, text_color: None }, "").with_children(inside(tag));
        let grid = |tag: &str| b(BlockKind::Grid, "").with_children(["l", "r"].map(|c| b(BlockKind::Column { ratio: 0.5 }, "").with_children(inside(&format!("{tag}{c}")))).to_vec());
        let table = |blocks: Vec<Vec<Block>>| {
            let mut table = crate::legacy::table_block(vec![vec!["head".into(); blocks.len()], vec!["".into(); blocks.len()]]);
            let BlockKind::Table(t) = &mut table.kind else { unreachable!() };
            for (c, blocks) in t.rows[1].iter_mut().zip(blocks) { c.blocks = blocks; }
            table
        };
        let cells = vec![vec![quote("cq")], vec![callout("cc")], vec![grid("cg")], vec![table(vec![inside("ct")])]];
        let doc = Document { blocks: vec![quote("q"), Block::text("between"), callout("c"), grid("g"), table(cells)], ..Default::default() };
        let bytes = export(&doc, &Default::default()).bytes;
        let xml = pureoffice_opc::Package::read(&bytes).unwrap().text("word/document.xml").unwrap();
        for tag in ["q", "c", "gl", "gr", "cq", "cc", "cgl", "cgr", "ct"] {
            for what in ["text", "four", "five", "a", "dot", "open", "done", "bullet", "end"] { assert_eq!([">", " "].map(|before| xml.matches(&format!("{before}{tag}-{what}.<")).count()).iter().sum::<usize>(), 1, "{tag}-{what}"); }
        }
        assert!(!xml.contains("</w:tbl></w:tc>") && !xml.contains("</w:tcPr></w:tc>"));
        let back = import(&bytes, &Default::default()).unwrap().doc;
        // Kinds, numbers, texts and what is nested, without ids.
        fn outline(bs: &[Block], out: &mut String) {
            for (i, b) in bs.iter().enumerate() {
                let kind = match &b.kind { BlockKind::Ordered { .. } => format!("{}.", crate::editor::core::ordered_number(bs, i)), BlockKind::Callout { emoji, .. } => format!("callout {emoji}"), BlockKind::Grid | BlockKind::Table(_) => "table".into(), k => format!("{k:?}") };
                write!(out, "({kind} {}{}", b.text.text, if b.para == Default::default() { "" } else { " with paragraph properties" }).unwrap();
                if let BlockKind::Table(t) = &b.kind { for c in t.rows.iter().flatten() { out.push('|'); outline(&c.blocks, out); } }
                // 分栏 comes back as a table.
                for c in &b.children { if let BlockKind::Column { .. } = c.kind { out.push('|'); outline(&c.children, out); } }
                if !matches!(b.kind, BlockKind::Grid) { outline(&b.children, out); }
                out.push_str(")\n");
            }
        }
        let [was, now] = [&doc, &back].map(|d| { let mut s = String::new(); outline(&d.blocks, &mut s); s });
        assert_eq!(was, now);
        // What isn't text is written in a quote too.
        let quote = b(BlockKind::Quote, "").with_children(vec![Block::text("said"), crate::legacy::table_block(vec![vec!["in a quote".into()]])]);
        let xml = pureoffice_opc::Package::read(&export(&Document { blocks: vec![quote], ..Default::default() }, &Default::default()).bytes).unwrap().text("word/document.xml").unwrap();
        assert_eq!((xml.matches("said").count(), xml.matches("in a quote").count()), (1, 1));
    }

    /// 分栏 come back as 分栏 in the library, and as a table without lines on pages, which is
    /// written for columns again. Whatever columns don't have stays a table.
    #[test]
    fn columns_come_back_and_tables_without_lines_stay_without() {
        let columns = ImportOptions { columns: true, ..Default::default() };
        let open = |bytes: &[u8], opts: &ImportOptions| import(bytes, opts).unwrap().doc;
        let save = |doc: &Document| export(doc, &Default::default()).bytes;
        let main = |bytes: &[u8]| pureoffice_opc::Package::read(bytes).unwrap().text("word/document.xml").unwrap();
        let col = |ratio, texts: &[&str]| Block::new(BlockKind::Column { ratio }, RichText::default()).with_children(texts.iter().map(|t| Block::text(t)).collect());
        let doc = Document { blocks: vec![Block::text("before"), Block::new(BlockKind::Grid, RichText::default()).with_children(vec![col(0.2, &["one", "two"]), col(0.5, &[""]), col(0.3, &["three"])]), Block::text("after")], ..Default::default() };
        let check = |doc: &Document| {
            assert_eq!(doc.blocks.len(), 3);
            assert_eq!(doc.blocks[1].kind, BlockKind::Grid);
            for (c, (ratio, texts)) in doc.blocks[1].children.iter().zip([(0.2, vec!["one", "two"]), (0.5, vec![""]), (0.3, vec!["three"])]) {
                let BlockKind::Column { ratio: r } = c.kind else { panic!("{:?}", c.kind) };
                assert!((r - ratio).abs() < 1e-3, "{r} {ratio}");
                assert_eq!(c.children.iter().map(|b| b.text.text.as_str()).collect::<Vec<_>>(), texts);
            }
        };
        let bytes = save(&doc);
        let back = open(&bytes, &columns);
        check(&back);
        assert_eq!(main(&save(&back)), main(&bytes));
        // By way of pages.
        let mut paged = open(&bytes, &Default::default());
        assert!(matches!(paged.blocks[1].kind, BlockKind::Table(_)) && crate::table_style::is_plain(paged.blocks[1].ext().table.as_ref()));
        let saved = save(&paged);
        assert!(!main(&saved).contains("w:val=\"single\""));
        check(&open(&saved, &columns));
        // A 标题行 is bold in it, and brings no lines.
        let (mut core, id) = (crate::editor::core::Core::new(paged.clone()), paged.blocks[1].id);
        assert!(core.set_table_look(id, |_, rows, _| *rows = 1));
        let look = core.block(id).unwrap().ext().table.unwrap();
        assert_eq!(crate::table_style::cell_look(core.table(id).unwrap(), &look, 0, 0), crate::table_style::CellLook { bold: true, ..Default::default() });
        assert!(crate::table_style::is_plain(Some(&look)));
        // Its look is saved in the library's format, and with a row more it has no lines either.
        let xml = crate::docxml::serialize(&paged);
        assert_eq!(crate::docxml::parse(&xml).unwrap().blocks[1].ext().table, paged.blocks[1].ext().table);
        let BlockKind::Table(t) = &mut paged.blocks[1].kind else { unreachable!() };
        t.rows.push(t.rows[0].iter().map(|_| crate::model::TableCell::empty()).collect());
        t.row_revisions.push(None);
        let taller = open(&save(&paged), &columns);
        assert!(matches!(&taller.blocks[1].kind, BlockKind::Table(t) if t.rows.len() == 2) && crate::table_style::is_plain(taller.blocks[1].ext().table.as_ref()));

        // (what is changed in the file, whether it has no lines still)
        let with = |from: &str, to: &str| {
            let mut package = pureoffice_opc::Package::read(&bytes).unwrap();
            let xml = package.text("word/document.xml").unwrap();
            assert!(xml.contains(from), "{from}");
            package.put("word/document.xml", xml.replacen(from, to, 1), None);
            package.write()
        };
        let line = "<w:insideV w:val=\"single\" w:sz=\"4\"/></w:tblBorders>";
        let run = "<w:r><w:t>x</w:t></w:r>";
        for (from, to, plain) in [
            ("</w:tblBorders>", line, false),
            ("<w:tbl><w:tblPr>", "<w:tbl><w:tblPr><w:tblStyle w:val=\"TableGrid\"/>", false),
            ("<w:tcPr>", "<w:tcPr><w:tcBorders><w:bottom w:val=\"single\" w:sz=\"4\"/></w:tcBorders>", false),
            ("<w:tcPr>", "<w:tcPr><w:shd w:val=\"clear\" w:fill=\"FFFF00\"/>", true),
            ("<w:tcPr>", "<w:tcPr><w:vAlign w:val=\"center\"/>", true),
            ("<w:tr>", "<w:tr><w:trPr><w:tblHeader/></w:trPr>", true),
        ] {
            for opts in [&columns, &Default::default()] {
                let doc = open(&with(from, to), opts);
                assert!(matches!(doc.blocks[1].kind, BlockKind::Table(_)), "{to}");
                assert_eq!(crate::table_style::is_plain(doc.blocks[1].ext().table.as_ref()), plain, "{to}");
            }
        }
        let revised = open(&with("</w:tcPr>", &format!("</w:tcPr><w:p><w:ins w:id=\"1\" w:author=\"a\" w:date=\"2026-01-01T00:00:00Z\">{run}</w:ins></w:p>")), &columns);
        assert!(matches!(revised.blocks[1].kind, BlockKind::Grid) && revised.blocks[1].children[0].children[0].text.runs[0].marks.tracked.is_some());
        // As other programs write them: every line, and what doesn't show.
        let theirs = with("</w:tblBorders>", "<w:insideH w:val=\"nil\"/><w:insideV w:val=\"nil\"/></w:tblBorders>");
        check(&open(&theirs, &columns));
    }

    #[test]
    fn lists_in_a_cell_keep_their_kind_numbers_and_levels() {
        let b = |kind, text: &str| Block::new(kind, RichText::plain(text));
        let n = |seq, text: &str| b(BlockKind::Ordered { seq }, text);
        let cell = || vec![b(BlockKind::Text, "text"), n(Some(4), "four"), n(None, "five").with_children(vec![n(None, "a"), b(BlockKind::Bullet, "dot")]), n(None, "six"), b(BlockKind::Bullet, "bullet"), b(BlockKind::Todo { done: false }, "to do"), n(None, "one")];
        let mut table = crate::legacy::table_block(vec![vec!["".into(), "".into()], vec!["".into(), "".into()]]);
        let BlockKind::Table(t) = &mut table.kind else { unreachable!() };
        t.header_rows = 1;
        for (r, c) in [(0, 0), (1, 1)] { t.rows[r][c].blocks = cell(); }
        let back = import(&export(&Document { blocks: vec![table], ..Default::default() }, &Default::default()).bytes, &Default::default()).unwrap().doc;
        let BlockKind::Table(t) = &back.blocks[0].kind else { panic!("{:?}", back.blocks[0].kind) };
        for (r, c) in [(0, 0), (1, 1)] {
            let (was, now) = (cell(), &t.rows[r][c].blocks);
            assert_eq!(now.iter().map(|b| b.text.text.trim_start_matches("☐ ")).collect::<Vec<_>>(), was.iter().map(|b| b.text.text.as_str()).collect::<Vec<_>>());
            let number = |list: &[Block], i: usize| matches!(list[i].kind, BlockKind::Ordered { .. }).then(|| crate::editor::core::ordered_number(list, i));
            assert_eq!((0..7).map(|i| number(now, i)).collect::<Vec<_>>(), (0..7).map(|i| number(&was, i)).collect::<Vec<_>>());
            assert!(matches!(now[4].kind, BlockKind::Bullet));
            let kids = &now[2].children;
            assert!(kids.len() == 2 && number(kids, 0) == Some(1) && matches!(kids[1].kind, BlockKind::Bullet), "{kids:?}");
            // 标题行 is bold, in what is nested as well.
            assert!(now[1..].iter().chain(kids).all(|b| b.text.runs.iter().all(|m| m.marks.bold == (r == 0))));
        }
    }

    #[test]
    fn import_lists_that_go_on_after_something_else() {
        let numbering = r#"<?xml version="1.0"?><w:numbering xmlns:w="x">
            <w:abstractNum w:abstractNumId="7">
              <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
              <w:lvl w:ilvl="1"><w:start w:val="3"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2."/></w:lvl>
            </w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="7"/></w:num>
            <w:num w:numId="2"><w:abstractNumId w:val="7"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="1"/></w:lvlOverride></w:num>
        </w:numbering>"#;
        let p = |list: Option<(u32, u32)>| format!("<w:p>{}<w:r><w:t>x</w:t></w:r></w:p>", list.map_or(String::new(), |(num, level)| format!(r#"<w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{num}"/></w:numPr></w:pPr>"#)));
        let body: String = [Some((1, 0)), Some((1, 0)), None, Some((1, 0)), Some((1, 1)), Some((1, 1)), Some((1, 0)), Some((1, 1)), Some((2, 0)), Some((2, 0)), Some((1, 0))].into_iter().map(p).collect();
        let doc = import(&mk_docx(&[("word/numbering.xml", numbering), ("word/document.xml", &format!(r#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body>{body}</w:body></w:document>"#))]), &ImportOptions::default()).unwrap().doc;
        let seqs = |blocks: &[Block]| blocks.iter().map(|b| if let BlockKind::Ordered { seq } = b.kind { Some(seq) } else { None }).collect::<Vec<_>>();
        assert_eq!(seqs(&doc.blocks), [Some(Some(1)), Some(None), None, Some(Some(3)), Some(None), Some(Some(1)), Some(None), Some(Some(5))]);
        assert_eq!(seqs(&doc.blocks[3].children), [Some(Some(3)), Some(None)]);
        assert_eq!(seqs(&doc.blocks[4].children), [Some(Some(3))]);
        let numbers: Vec<u32> = [0, 1, 3, 4, 5, 6, 7].into_iter().map(|i| crate::editor::core::ordered_number(&doc.blocks, i)).collect();
        assert_eq!(numbers, [1, 2, 3, 4, 1, 2, 5]);
        // Saved and opened again they are the same.
        let back = import(&export(&doc, &Options::default()).bytes, &ImportOptions::default()).unwrap().doc;
        assert_eq!([0, 1, 3, 4, 5, 6, 7].map(|i| crate::editor::core::ordered_number(&back.blocks, i)).to_vec(), numbers);
        assert_eq!(crate::editor::core::ordered_number(&back.blocks[4].children, 0), 3);
        // Items in a table count between those before and after it.
        let one = p(Some((1, 0)));
        let body = format!("{one}<w:tbl><w:tblGrid><w:gridCol w:w=\"3000\"/></w:tblGrid><w:tr><w:tc>{one}{one}</w:tc></w:tr></w:tbl>{one}");
        let doc = import(&mk_docx(&[("word/numbering.xml", numbering), ("word/document.xml", &format!(r#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body>{body}</w:body></w:document>"#))]), &ImportOptions::default()).unwrap().doc;
        let BlockKind::Table(t) = &doc.blocks[1].kind else { panic!("{:?}", doc.blocks[1].kind) };
        assert_eq!((seqs(&doc.blocks), seqs(&t.rows[0][0].blocks)), (vec![Some(Some(1)), None, Some(Some(4))], vec![Some(Some(2)), Some(None)]));
    }

    #[test]
    fn import_multilevel_numbering() {
        let bytes = mk_docx(&[
            ("word/styles.xml", r#"<?xml version="1.0"?><w:styles xmlns:w="x">
                <w:style w:styleId="1"><w:name w:val="heading 1"/></w:style>
                <w:style w:styleId="2"><w:name w:val="heading 2"/></w:style>
            </w:styles>"#),
            ("word/numbering.xml", r#"<?xml version="1.0"?><w:numbering xmlns:w="x">
                <w:abstractNum w:abstractNumId="7">
                  <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:pStyle w:val="1"/></w:lvl>
                  <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1.%2"/><w:pStyle w:val="2"/></w:lvl>
                </w:abstractNum>
                <w:num w:numId="9"><w:abstractNumId w:val="7"/></w:num>
            </w:numbering>"#),
            ("word/document.xml", r#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body>
                <w:p><w:pPr><w:pStyle w:val="1"/></w:pPr><w:r><w:t>引言</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="2"/></w:pPr><w:r><w:t>背景</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="2"/></w:pPr><w:r><w:t>方法</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="1"/></w:pPr><w:r><w:t>结论</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="2"/></w:pPr><w:r><w:t>展望</w:t></w:r></w:p>
            </w:body></w:document>"#),
        ]);
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        let texts: Vec<&str> = out.doc.blocks.iter().map(|b| b.text.text.as_str()).collect();
        assert_eq!(texts, ["1. 引言", "1.1 背景", "1.2 方法", "2. 结论", "2.1 展望"]);
        assert_eq!(out.doc.blocks[0].kind, BlockKind::Heading { level: 1, seq_auto: false });
        assert_eq!(out.doc.blocks[1].kind, BlockKind::Heading { level: 2, seq_auto: false });
    }

    #[test]
    fn import_tracked_changes_preserved() {
        let bytes = mk_docx(&[
            ("word/document.xml", r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
                <w:p><w:r><w:t>旧</w:t></w:r>
                  <w:del w:id="9" w:author="Ada" w:date="2024-04-05T00:00:00Z"><w:r><w:delText>删除词</w:delText></w:r></w:del>
                  <w:ins w:id="10" w:author="Bo" w:date="2024-04-06T00:00:00Z"><w:r><w:t>插入词</w:t></w:r></w:ins>
                  <w:r><w:t>文</w:t></w:r></w:p>
            </w:body></w:document>"#),
        ]);
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        let t = &out.doc.blocks[0].text;
        assert_eq!(t.text, "旧删除词插入词文");
        // Task-30: w:ins/w:del → Marks.tracked (renders like underline/strike).
        assert!(t.spans().any(|(r, m)| &t.text[r] == "删除词" && m.tracked.as_ref().is_some_and(|t| t.kind == crate::model::TrackKind::Del)));
        assert!(t.spans().any(|(r, m)| &t.text[r] == "插入词" && m.tracked.as_ref().is_some_and(|t| t.kind == crate::model::TrackKind::Ins)));
        let deleted = t.spans().find(|(r, _)| &t.text[r.clone()] == "删除词").unwrap().1.tracked.as_ref().unwrap();
        assert_eq!((deleted.id.as_str(), deleted.author.as_str(), deleted.date.as_str()), ("9", "Ada", "2024-04-05T00:00:00Z"));
        let inserted = t.spans().find(|(r, _)| &t.text[r.clone()] == "插入词").unwrap().1.tracked.as_ref().unwrap();
        assert_eq!((inserted.id.as_str(), inserted.author.as_str(), inserted.date.as_str()), ("10", "Bo", "2024-04-06T00:00:00Z"));
        // The plain runs before/after stay untracked.
        assert!(t.spans().filter(|(r, _)| { let s = &t.text[r.clone()]; s == "旧" || s == "文" }).all(|(_, m)| m.tracked.is_none()));
        // Re-export: w:ins/w:del round-trip (delText element for deletions).
        let bytes = export(&out.doc, &Options::default()).bytes;
        let xml = unzip(&bytes);
        let body = &xml["word/document.xml"];
        assert!(body.contains("<w:ins"), "{body}");
        assert!(body.contains("<w:del") && body.contains("w:delText"), "{body}");
    }

    #[test]
    fn comments_multiline_and_timestamp_round_trip() {
        let bytes=mk_docx(&[
            ("word/document.xml",r#"<w:document xmlns:w="x"><w:body><w:p><w:commentRangeStart w:id="0"/><w:r><w:t>锚点</w:t></w:r><w:commentRangeEnd w:id="0"/></w:p></w:body></w:document>"#),
            ("word/comments.xml",r#"<w:comments xmlns:w="x"><w:comment w:id="0" w:author="作者😀" w:date="2024-02-29T13:45:32.25+08:00">
                <w:p><w:r><w:t xml:space="preserve"> 正文一😀</w:t></w:r><w:r><w:br/><w:t>软换行</w:t><w:tab/><w:t>尾</w:t></w:r></w:p>
                <w:p/><w:p><w:r><w:t xml:space="preserve">第二段 </w:t></w:r></w:p><w:p/>
            </w:comment><w:comment w:id="1" w:date="2026-11-09T00:00:00Z"><w:p/></w:comment></w:comments>"#),
        ]);
        let first=import(&bytes,&ImportOptions::default()).unwrap().doc;
        assert_eq!(first.comments[0].text," 正文一😀\n软换行\t尾\n\n第二段 \n");
        assert_eq!(first.comments[0].date,"2024-02-29T13:45:32.25+08:00");
        assert_eq!(first.comments[0].author,"作者😀");assert_eq!(first.comments[1].text,"");assert_eq!(first.comments[1].date,"2026-11-09");
        let mut first=first;first.comments[0].resolved=true;
        let second=import(&export(&first,&Options::default()).bytes,&ImportOptions::default()).unwrap().doc;
        assert_eq!(first.comments,second.comments);
    }

    #[test]
    fn export_import_comments_round_trip() {
        let mut doc = Document { title: RichText::plain("c"), blocks: vec![], ..Default::default() };
        let mut t = RichText::plain("前文");
        t.push("锚点", Marks { comment: Some("c1".into()), ..Default::default() });
        t.push("后文", Marks::default());
        doc.blocks.push(Block::new(BlockKind::Text, t));
        doc.comments = vec![Comment { id: "c1".into(), author: "我".into(), date: "2026-11-08".into(), text: "看一下".into(), resolved: true }];
        let bytes = export(&doc, &Options::default()).bytes;
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(out.doc.comments.len(), 1);
        let c = &out.doc.comments[0];
        assert_eq!(c.author, "我");
        assert_eq!(c.date, "2026-11-08");
        assert!(c.resolved);
        assert_eq!(c.text, "看一下");
        let rich = &out.doc.blocks[0].text;
        assert_eq!(comment_anchor(&out.doc.blocks, &c.id).map(|(_, r)| rich.text[r].to_string()).as_deref(), Some("锚点"));
    }

    #[test]
    fn import_footnotes() {
        let bytes = mk_docx(&[
            ("word/document.xml", r#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body>
                <w:p><w:r><w:t>正文</w:t></w:r><w:r><w:footnoteReference w:id="2"/></w:r><w:r><w:t>尾</w:t></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p>
            </w:body></w:document>"#),
            ("word/footnotes.xml", r#"<?xml version="1.0"?><w:footnotes xmlns:w="x">
                <w:footnote w:type="separator" w:id="-2"><w:p/></w:footnote>
                <w:footnote w:id="2"><w:p><w:r><w:t>脚注内容</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#),
            ("word/endnotes.xml", r#"<?xml version="1.0"?><w:endnotes xmlns:w="x">
                <w:endnote w:id="1"><w:p><w:r><w:t>尾注内容</w:t></w:r></w:p></w:endnote>
            </w:endnotes>"#),
        ]);
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        let t = &out.doc.blocks[0].text;
        assert_eq!(t.text, "正文\u{fffc}尾\u{fffc}");
        let objs: Vec<&Inline> = t.spans().filter_map(|(_, m)| m.inline.as_ref()).collect();
        assert_eq!(objs.len(), 2);
        // Task-30: notes are modelled — kind Note with a parsed body.
        let InlineKind::Note(n) = &objs[0].kind else { panic!("{:?}", objs[0].kind) };
        assert!(!n.end && n.body.text == "脚注内容", "{:?}", n.body.text);
        let InlineKind::Note(n) = &objs[1].kind else { panic!("{:?}", objs[1].kind) };
        assert!(n.end && n.body.text == "尾注内容", "{:?}", n.body.text);
        assert!(t.spans().all(|(_, m)| m.inline.is_none() || m.vert == Some(Vert::Superscript)));
    }

    #[test]
    fn export_import_footnotes_round_trip() {
        let mut rich = RichText::plain("前文");
        rich.push("\u{fffc}", Marks {
            inline: Some(Inline { kind: InlineKind::Other { tag: "footnote".into() }, xml: "<footnote id=\"2\"><w:p><w:r><w:t>原始脚注</w:t></w:r></w:p></footnote>".into() }),
            ..Default::default()
        });
        let doc = Document { title: RichText::plain("fn"), blocks: vec![Block::new(BlockKind::Text, rich)], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let parts = unzip(&bytes);
        let fn_xml = &parts["word/footnotes.xml"];
        assert!(fn_xml.contains("原始脚注") && fn_xml.contains("separator"), "{fn_xml}");
        // task-44: Word convention — separator=-1, continuationSeparator=0,
        // bodies from 1; the in-body reference matches.
        assert!(fn_xml.contains("w:id=\"-1\"") && fn_xml.contains("w:id=\"0\"") && fn_xml.contains("w:id=\"1\""), "{fn_xml}");
        assert!(parts["word/document.xml"].contains("<w:footnoteReference w:id=\"1\""), "{}", parts["word/document.xml"]);
        assert!(parts["word/_rels/document.xml.rels"].contains("footnotes.xml"));
        // Re-import: the note survives as an inline again.
        let back = import(&bytes, &ImportOptions::default()).unwrap();
        let t = &back.doc.blocks[0].text;
        assert!(t.spans().any(|(_, m)| m.inline.as_ref().is_some_and(|i| i.xml.contains("原始脚注"))));
    }

    /// task-35: a TextBox block writes wps:wsp txbxContent (+ VML fallback)
    /// and reads back with its geometry and body.
    #[test]
    fn textbox_round_trip() {
        let tb = crate::model::TextBox {
            w: Some(240.), h: Some(120.),
            fill: Some(ColorName("#AABBCC".into())),
            stroke: Some(ColorName("#112233".into())),
            stroke_w: 1.5,
            shape: crate::model::BoxShape::Ellipse,
            wrap: Some(crate::model::ImageWrap::Square),
            word_art: None,
            pos: (0., 0.),
            vertical: false,
        };
        let mut body = RichText::plain("框内 ");
        body.push("加粗", Marks { bold: true, ..Default::default() });
        let doc = Document {
            title: RichText::plain("tb"),
            blocks: vec![
                Block::new(BlockKind::TextBox(tb.clone()), body),
                Block::new(BlockKind::Text, RichText::plain("后文")),
            ],
            ..Default::default()
        };
        let bytes = export(&doc, &Options::default()).bytes;
        let parts = unzip(&bytes);
        let body_xml = &parts["word/document.xml"];
        check_xml(&parts);
        assert!(body_xml.contains("wps:wsp") && body_xml.contains("w:txbxContent"), "{body_xml}");
        assert!(body_xml.contains("prst=\"ellipse\"") && body_xml.contains("wrapSquare"));
        assert!(body_xml.contains("srgbClr val=\"AABBCC\"") && body_xml.contains("srgbClr val=\"112233\""));
        assert!(body_xml.contains("v:shape") && body_xml.contains("mc:Fallback"));
        let back = import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(t) = &back.doc.blocks[0].kind else { panic!("{:?}", back.doc.blocks[0].kind) };
        assert_eq!(t.shape, crate::model::BoxShape::Ellipse);
        assert!((t.w.unwrap() - 240.).abs() < 1. && (t.h.unwrap() - 120.).abs() < 1., "{t:?}");
        assert_eq!(t.fill.as_ref().map(|c| c.0.as_str()), Some("AABBCC"));
        assert_eq!(t.stroke.as_ref().map(|c| c.0.as_str()), Some("112233"));
        assert_eq!(t.wrap, Some(crate::model::ImageWrap::Square));
        assert_eq!(back.doc.blocks[0].text.text, "框内 加粗");
        assert!(back.doc.blocks[0].text.spans().any(|(r, m)| &back.doc.blocks[0].text.text[r] == "加粗" && m.bold));
        assert_eq!(t.word_art, None);
    }

    /// 插入 › 形状: every gallery preset keeps its geometry, colors, size,
    /// floating offset and body through DOCX and DocxXML.
    #[test]
    fn shape_gallery_round_trips_geometry_offsets_and_text() {
        use crate::model::{BoxShape, ImageWrap, TextBox};
        let blocks: Vec<Block> = BoxShape::GALLERY.iter().enumerate().map(|(i, (shape, zh, _))| {
            let t = TextBox { shape: *shape, w: Some(100. + i as f32 * 10.), h: Some(60.), fill: Some(ColorName("#4472C4".into())), stroke: Some(ColorName("#2F5597".into())), stroke_w: 2., wrap: (i % 2 == 0).then_some(ImageWrap::InFront), pos: if i % 2 == 0 { (12. * i as f32, 30.) } else { (0., 0.) }, ..Default::default() };
            Block::new(BlockKind::TextBox(t), RichText::plain(if *shape == BoxShape::Line { "" } else { zh }))
        }).collect();
        let doc = Document { title: RichText::plain("shapes"), blocks: blocks.clone(), ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let parts = unzip(&bytes);
        check_xml(&parts);
        for (shape, ..) in BoxShape::GALLERY { assert!(parts["word/document.xml"].contains(&format!("prst=\"{}\"", shape.name())), "{shape:?}"); }
        let back = import(&bytes, &ImportOptions::default()).unwrap();
        let got: Vec<_> = back.doc.blocks.iter().filter_map(|b| match &b.kind { BlockKind::TextBox(t) => Some((t.clone(), b.text.text.clone())), _ => None }).collect();
        assert_eq!(got.len(), blocks.len());
        for (b, (t, text)) in blocks.iter().zip(&got) {
            let BlockKind::TextBox(want) = &b.kind else { unreachable!() };
            assert_eq!((t.shape, t.wrap, t.fill.as_ref().map(|c| c.0.as_str()), t.stroke.as_ref().map(|c| c.0.as_str())), (want.shape, want.wrap, Some("4472C4"), Some("2F5597")));
            assert!((t.w.unwrap() - want.w.unwrap()).abs() < 0.5 && (t.stroke_w - 2.).abs() < 0.01, "{t:?}");
            if want.wrap.is_some() { assert!((t.pos.0 - want.pos.0).abs() < 0.5 && (t.pos.1 - want.pos.1).abs() < 0.5, "{t:?}"); }
            assert_eq!(text, &b.text.text);
        }
        let xml = crate::docxml::serialize(&back.doc);
        let again = crate::docxml::parse(&xml).unwrap();
        assert_eq!(crate::docxml::serialize(&again), xml);
        assert!(xml.contains("shape=\"star5\"") && xml.contains("pos-x=\"48\""), "{xml}");
    }

    /// 插入 › 图表: every chart kind writes a `c:chartSpace` part and reads
    /// back with its data, title, size and colors; DocxXML keeps it too.
    #[test]
    fn charts_round_trip_through_docx_parts_and_docxml() {
        use crate::model::ChartBlock;
        use pureoffice_opc::chart::ChartKind;
        let kinds = ChartKind::ALL;
        let blocks: Vec<Block> = kinds.iter().enumerate().map(|(i, k)| {
            let mut c = ChartBlock::sample(*k);
            c.chart.title = format!("图表 {i}"); c.w = 400. + i as f32 * 10.; c.h = 250.;
            if *k == ChartKind::Column { c.chart.colors = vec![Some(0xC00000), None, Some(0x00B050)]; c.chart.series[1].values[2] = None; }
            if *k == ChartKind::Scatter { c.chart.series[1].x = Some(vec!["10".into(), "20.5".into()]); }
            Block::new(BlockKind::Chart(Box::new(c)), RichText::default())
        }).collect();
        let doc = Document { title: RichText::plain("charts"), blocks: blocks.clone(), ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let parts = unzip(&bytes);
        check_xml(&parts);
        assert!(parts.contains_key("word/charts/chart5.xml") && parts["[Content_Types].xml"].contains("/word/charts/chart1.xml"));
        assert!(parts["word/_rels/document.xml.rels"].contains("relationships/chart\" Target=\"charts/chart1.xml"));
        let back = import(&bytes, &ImportOptions::default()).unwrap();
        let got: Vec<_> = back.doc.blocks.iter().filter_map(|b| match &b.kind { BlockKind::Chart(c) => Some(c.as_ref().clone()), _ => None }).collect();
        assert_eq!(got.len(), kinds.len());
        for (want, got) in blocks.iter().zip(&got) {
            let BlockKind::Chart(want) = &want.kind else { unreachable!() };
            assert_eq!(got.chart, want.chart);
            assert!((got.w - want.w).abs() < 0.5 && (got.h - want.h).abs() < 0.5);
        }
        let xml = crate::docxml::serialize(&back.doc);
        assert_eq!(crate::docxml::serialize(&crate::docxml::parse(&xml).unwrap()), xml);
        assert!(xml.contains("<chart type=\"pie\"") && xml.contains("values=\"2.4,4.4,,2.8\""), "{xml}");
        // Saved over a source package, the chart part travels too.
        let source = pureoffice_opc::Package::read(&bytes).unwrap();
        let again = export_preserving(&back.doc, &Options::default(), Some(&source), pureoffice_opc::FileKind::Docx).unwrap();
        let reread = import(&again.bytes, &ImportOptions::default()).unwrap();
        assert_eq!(reread.doc.blocks.iter().filter(|b| matches!(b.kind, BlockKind::Chart(_))).count(), kinds.len());
    }

    /// 书签 (`w:bookmarkStart/End`) and 域 (REF / PAGEREF / MERGEFIELD as
    /// complex fields) read back as the same marks; Word's own `_Toc` /
    /// `_GoBack` bookmarks and point bookmarks are left out.
    #[test]
    fn bookmarks_and_fields_round_trip() {
        let mark = |t: &str, f: &dyn Fn(&mut crate::model::MarkExt)| { let mut m = Marks::default(); m.ext_mut(f); let mut r = RichText::default(); r.push(t, m); r };
        let mut p0 = RichText::plain("第一章 ");
        p0.append(&mark("总则", &|e| e.bookmark = Some("总则".into())));
        let mut bold = mark("条款", &|e| e.bookmark = Some("_Ref123".into()));
        bold.runs[0].marks.bold = true;
        p0.append(&bold);
        let mut p1 = RichText::plain("参见");
        p1.append(&mark("总则", &|e| e.field = Some("REF 总则 \\h".into())));
        p1.append(&RichText::plain("第"));
        p1.append(&mark("1", &|e| e.field = Some("PAGEREF 总则 \\h".into())));
        p1.append(&RichText::plain("页，致"));
        p1.append(&mark("«姓名»", &|e| e.field = Some("MERGEFIELD 姓名".into())));
        // A 题注 paragraph numbered by SEQ.
        let mut p2 = RichText::plain("表 ");
        p2.append(&mark("1", &|e| e.field = Some("SEQ 表 \\* ARABIC".into())));
        p2.append(&RichText::plain(" 数据"));
        let mut cap = Block::new(BlockKind::Text, p2);
        cap.align = crate::model::Align::Center;
        cap.ext_mut(|e| e.style = Some("Caption".into()));
        let mut doc = Document { blocks: vec![Block::new(BlockKind::Heading { level: 1, seq_auto: false }, p0), Block::new(BlockKind::Text, p1), cap], ..Default::default() };
        // Fields come back numbered in order.
        crate::editor::fields::number_occurrences(&mut doc.blocks);
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            let parts = unzip(&bytes);
            check_xml(&parts);
            let body = &parts["word/document.xml"];
            assert!(body.contains("w:name=\"总则\"/>") && body.contains("w:name=\"_Ref123\"/>"), "{body}");
            assert!(body.contains("<w:instrText xml:space=\"preserve\"> REF 总则 \\h </w:instrText>"), "{body}");
            assert_eq!(body.matches("w:fldCharType=\"begin\"").count(), 4);
            let out = import(&bytes, &ImportOptions::default()).unwrap();
            for i in 0..2 { assert_eq!(out.doc.blocks[i].text, doc.blocks[i].text, "block {i}"); }
            assert_eq!((&out.doc.blocks[2].text, out.doc.blocks[2].align, &out.doc.blocks[2].ext), (&doc.blocks[2].text, doc.blocks[2].align, &doc.blocks[2].ext));
            doc = out.doc;
        }
        // Word's markup: hidden and point bookmarks drop, an uncached MERGEFIELD gets its «name».
        let xml = "<w:p><w:bookmarkStart w:id=\"0\" w:name=\"_GoBack\"/><w:bookmarkEnd w:id=\"0\"/><w:bookmarkStart w:id=\"1\" w:name=\"pt\"/><w:bookmarkEnd w:id=\"1\"/><w:r><w:t>称呼</w:t></w:r><w:fldSimple w:instr=\" MERGEFIELD 称呼 \"/></w:p>";
        let out = import(&mk_docx(&[("word/document.xml", &format!("<?xml version=\"1.0\"?><w:document xmlns:w=\"x\"><w:body>{xml}</w:body></w:document>"))]), &ImportOptions::default()).unwrap();
        let t = &out.doc.blocks[0].text;
        assert_eq!(t.text, "称呼«称呼»");
        assert!(t.spans().all(|(_, m)| m.ext().bookmark.is_none()));
        assert_eq!(t.spans().last().unwrap().1.ext().field.as_deref(), Some("MERGEFIELD 称呼"));
    }

    /// 样式 (custom styles in styles.xml + `w:pStyle`), 段落边框 (`w:pBdr`)
    /// and 制表位 (`w:tabs`) read back the same, twice over.
    #[test]
    fn styles_paragraph_borders_and_tabs_round_trip() {
        use crate::model::{ParaBorders, StyleDef, TabAlign, TabLeader, TabStop};
        let style = StyleDef { id: "KeyPoint".into(), name: "要点".into(), based_on: Some("Normal".into()), font: Some("黑体".into()), size: Some(14.), color: Some(0x1F4E79), bold: Some(true), italic: Some(false), align: Some("center".into()), space_before: Some(12.), space_after: Some(6.), line_spacing: Some(1.5), indent_left: Some(28.), indent_first: Some(24.) };
        let child = StyleDef { id: "KeyPoint2".into(), name: "要点二".into(), based_on: Some("KeyPoint".into()), italic: Some(true), ..Default::default() };
        let mut doc = Document { blocks: vec![Block::text("样式段落"), Block::text("目录项\t12"), Block::text("普通")], styles: vec![style, child], ..Default::default() };
        doc.blocks[0].ext_mut(|e| { e.style = Some("KeyPoint".into()); e.borders = Some(ParaBorders { line: crate::page::BorderLine { style: crate::page::LineStyle::Double, color: 0xC00000, width: 1.5, space: 4. }, sides: [true, true, true, true] }); });
        doc.blocks[1].ext_mut(|e| { e.style = Some("KeyPoint2".into()); e.tabs = vec![TabStop { pos: 96., align: TabAlign::Center, leader: TabLeader::None }, TabStop { pos: 552., align: TabAlign::Right, leader: TabLeader::Dot }]; e.borders = Some(ParaBorders { line: crate::page::BorderLine { style: crate::page::LineStyle::Single, color: 0, width: 0.5, space: 1. }, sides: [false, false, true, false] }); });
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            let parts = unzip(&bytes);
            check_xml(&parts);
            assert!(parts["word/styles.xml"].contains("w:customStyle=\"1\" w:styleId=\"KeyPoint\"><w:name w:val=\"要点\"/><w:basedOn w:val=\"Normal\"/>"), "{}", parts["word/styles.xml"]);
            let body = &parts["word/document.xml"];
            assert!(body.contains("<w:pStyle w:val=\"KeyPoint\"/><w:pBdr><w:top w:val=\"double\" w:sz=\"12\" w:space=\"4\" w:color=\"C00000\"/>"), "{body}");
            assert!(body.contains("<w:tabs><w:tab w:val=\"center\" w:pos=\"1440\"/><w:tab w:val=\"right\" w:leader=\"dot\" w:pos=\"8280\"/></w:tabs>"), "{body}");
            let out = import(&bytes, &ImportOptions::default()).unwrap();
            assert_eq!(out.doc.styles, doc.styles);
            for i in 0..3 { assert_eq!(out.doc.blocks[i].ext, doc.blocks[i].ext, "block {i}"); }
            doc = out.doc;
        }
        // DocxXML keeps them too.
        let back = crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap();
        assert_eq!((back.styles, back.blocks[0].ext.clone()), (doc.styles.clone(), doc.blocks[0].ext.clone()));
    }

    /// A custom 样式 基于 标题 n stays on its headings: same style, same level,
    /// twice over, and editing the style after reopening reaches them. A
    /// paragraph moved off that level (or a heading in a body-text style)
    /// keeps its own.
    #[test]
    fn custom_heading_styles_round_trip() {
        use crate::{editor::core::Core, model::StyleDef};
        let style = |id: &str, name: &str, base: &str| StyleDef { id: id.into(), name: name.into(), based_on: Some(base.into()), ..Default::default() };
        let mut c = Core::new(Document { blocks: ["章", "节", "小节", "四级", "降级", "转正文", "正文样式", "普通标题"].iter().map(|t| Block::text(t)).collect(), ..Default::default() });
        let ids: Vec<_> = c.doc.blocks.iter().map(|b| b.id).collect();
        let chapter = StyleDef { size: Some(26.), color: Some(0x1F4E79), ..style("Style1", "章标题", "Heading1") };
        for d in [chapter.clone(), style("Style2", "节标题", "Style1"), style("Style3", "小节标题", "Heading3"), style("Style4", "标题 4", "Heading3"), StyleDef { size: Some(14.), ..style("Style5", "要点", "Normal") }] { assert!(c.define_style(d)); }
        for (i, id) in ["Style1", "Style2", "Style3", "Style4", "Style1", "Style1", "Style5", "Heading2"].iter().enumerate() { assert!(c.apply_style(&ids[i..=i], id)); }
        c.turn_into(&ids[4..5], BlockKind::Heading { level: 2, seq_auto: false });
        c.turn_into(&ids[5..6], BlockKind::Text);
        c.turn_into(&ids[6..7], BlockKind::Heading { level: 1, seq_auto: false });
        let look = |d: &Document| d.blocks.iter().map(|b| (if let BlockKind::Heading { level, .. } = b.kind { level } else { 0 }, b.ext().style)).collect::<Vec<_>>();
        let own = |id: &str| Some(id.to_string());
        let want = vec![(1, own("Style1")), (1, own("Style2")), (3, own("Style3")), (3, own("Style4")), (2, own("Style1")), (0, own("Style1")), (1, None), (2, None)];
        let mut doc = c.doc.clone();
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            let parts = unzip(&bytes);
            check_xml(&parts);
            let body = &parts["word/document.xml"];
            // Only what the style doesn't say is written on the paragraph.
            assert_eq!(body.matches("<w:pStyle w:val=\"Style1\"/>").count(), 3, "{body}");
            assert_eq!(body.matches("<w:outlineLvl").count(), 3, "{body}");
            assert!(body.contains("<w:outlineLvl w:val=\"9\"/>") && body.contains("<w:pStyle w:val=\"Heading1\"/>"), "{body}");
            let out = import(&bytes, &ImportOptions::default()).unwrap().doc;
            assert_eq!((look(&out), &out.styles), (want.clone(), &c.doc.styles));
            doc = out;
        }
        let xml = crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap();
        assert_eq!(look(&xml), want);
        let mut c = Core::new(doc);
        assert!(c.define_style(StyleDef { size: Some(30.), ..chapter }));
        assert_eq!([0, 1, 4, 7].map(|i| c.doc.blocks[i].text.spans().next().unwrap().1.size), [Some(30.), Some(30.), Some(30.), None]);
    }

    /// 不加粗 in a heading is written and read as such (also as the format a
    /// tracked change had before); elsewhere it needs no saying.
    #[test]
    fn a_heading_that_is_not_bold_round_trips() {
        use crate::{editor::core::Core, model::StyleDef};
        let mut c = Core::new(Document { blocks: ["一章", "二章", "三章", "正文"].iter().map(|t| Block::text(t)).collect(), ..Default::default() });
        let ids: Vec<_> = c.doc.blocks.iter().map(|b| b.id).collect();
        let style = StyleDef { id: "Chapter".into(), name: "章".into(), based_on: Some("Heading1".into()), bold: Some(false), ..Default::default() };
        assert!(c.define_style(style.clone()) && c.apply_style(&ids[..2], "Chapter"));
        // Under a style that is bold, a run with nothing of its own stays a bold heading.
        let strong = StyleDef { id: "Strong".into(), name: "粗".into(), bold: Some(true), ..style.clone() };
        assert!(c.define_style(strong) && c.apply_style(&ids[2..3], "Strong"));
        c.block_mut(ids[2]).unwrap().text.update_marks(0..3, |m| m.bold = false);
        c.doc.tracking.enabled = true;
        c.doc.tracking.author = "甲".into();
        c.sel = crate::editor::core::Selection { anchor: crate::editor::core::Pos::new(ids[1], 0), head: crate::editor::core::Pos::new(ids[1], 6) };
        c.apply_marks(|m| m.bold = true);
        c.doc.tracking.enabled = false;
        c.block_mut(ids[0]).unwrap().kind = BlockKind::Heading { level: 1, seq_auto: true };
        let look = |d: &Document| d.blocks.iter().map(|b| (b.kind.clone(), b.text.spans().map(|(r, m)| (r.len(), m.bold, m.regular(), m.format_revision.as_ref().map(|r| (r.previous.bold, r.previous.regular())))).collect::<Vec<_>>())).collect::<Vec<_>>();
        let want = look(&c.doc);
        assert_eq!(want[0].1, [(6, false, true, None)]);
        assert_eq!(want[1].1, [(6, true, false, Some((false, true)))]);
        assert_eq!(want[2].1[0], (3, false, false, None));
        let mut doc = c.doc.clone();
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            let parts = unzip(&bytes);
            check_xml(&parts);
            // The first with the number in front of it, and what the second was.
            assert_eq!(parts["word/document.xml"].matches("<w:b w:val=\"0\"/>").count(), 2, "{}", parts["word/document.xml"]);
            doc = import(&bytes, &ImportOptions::default()).unwrap().doc;
            assert_eq!(look(&doc), want);
        }
        assert_eq!(look(&crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap()), want);
        // 正文 (and a table cell) with `w:b` off, as other programs write it.
        let body = r#"<w:p><w:r><w:rPr><w:b w:val="0"/><w:rPrChange w:id="1" w:author="a" w:date="2024-01-01T00:00:00Z"><w:rPr><w:b w:val="0"/><w:i/></w:rPr></w:rPrChange></w:rPr><w:t>平</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:rPr><w:b w:val="0"/></w:rPr><w:t>格</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
        let mut parts = unzip(&export(&Document { blocks: vec![Block::text("占位")], ..Default::default() }, &Default::default()).bytes);
        let xml = &parts["word/document.xml"];
        let (a, b) = (xml.find("<w:p>").unwrap(), xml.find("<w:sectPr").unwrap());
        let xml = format!("{}{body}{}", &xml[..a], &xml[b..]);
        parts.insert("word/document.xml".into(), xml);
        let got = import(&zip_parts(&parts), &ImportOptions::default()).unwrap().doc;
        let mut seen = 0;
        got.for_each_block(|b| for (_, m) in b.text.spans() { seen += 1; assert!(m.ext.is_none() && m.format_revision.as_ref().is_none_or(|r| r.previous.ext.is_none()), "{m:?}"); });
        assert!(seen >= 1);
    }

    /// 正文 and 标题 1–3 modified in the document: the definitions come back as
    /// they were (twice over), new paragraphs and later edits use them, and
    /// they reach only the paragraphs they reach here.
    #[test]
    fn modified_builtin_styles_round_trip() {
        use crate::{editor::core::Core, model::StyleDef};
        let def = |id: &str| crate::editor::styles::builtin_def(id).unwrap();
        let mut c = Core::new(Document { blocks: ["正文", "居左不加粗", "章", "节", "清单", "自定义", "四级"].iter().map(|t| Block::text(t)).collect(), ..Default::default() });
        let ids: Vec<_> = c.doc.blocks.iter().map(|b| b.id).collect();
        // 22 pt is what 标题 1 has anyway; set by hand it is still a setting.
        let normal = StyleDef { font: Some("楷体".into()), size: Some(14.), bold: Some(true), align: Some("center".into()), space_after: Some(8.), line_spacing: Some(1.75), indent_first: Some(28.), ..def("Normal") };
        let one = StyleDef { size: Some(22.), color: Some(0xC00000), space_before: Some(10.3), name: "章标题".into(), ..def("Heading1") };
        let two = StyleDef { italic: Some(true), based_on: Some("Style1".into()), ..def("Heading2") };
        let own = StyleDef { id: "Style1".into(), name: "要点".into(), based_on: Some("Heading1".into()), indent_left: Some(20.), ..Default::default() };
        for d in [&normal, &one, &own, &two] { assert!(c.define_style(d.clone())); }
        for (i, id) in [(2, "Heading1"), (3, "Heading2"), (5, "Style1")] { assert!(c.apply_style(&ids[i..=i], id)); }
        c.turn_into(&ids[4..5], BlockKind::Bullet);
        c.turn_into(&ids[6..7], BlockKind::Heading { level: 4, seq_auto: false });
        for i in [1, 4, 6] {
            let b = c.block_mut(ids[i]).unwrap();
            (b.align, b.para) = (Align::Left, crate::model::Paragraph { line_spacing: b.para.line_spacing, ..Default::default() });
            let n = b.text.len();
            b.text.update_marks(0..n, |m| *m = Marks::default());
        }
        let look = |d: &Document| d.blocks.iter().map(|b| {
            let m = b.text.spans().next().unwrap().1.clone();
            let p = b.para;
            (b.kind.clone(), b.ext().style, b.align, (p.space_before.round(), p.space_after, p.indent_left, p.indent_first), (m.font, m.size, m.color_hex, m.bold, m.italic))
        }).collect::<Vec<_>>();
        let want = look(&c.doc);
        let styles = vec![normal.clone(), one.clone(), two.clone(), own.clone()];
        let mut doc = c.doc.clone();
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            let parts = unzip(&bytes);
            check_xml(&parts);
            let xml = &parts["word/styles.xml"];
            let style = |id: &str| xml.lines().find(|l| l.contains(&format!("w:styleId=\"{id}\""))).unwrap().to_string();
            assert!(style("Normal").contains("w:default=\"1\"") && style("Normal").contains("<w:sz w:val=\"28\"/>"), "{xml}");
            // What 标题 1 has anyway stays under the changes, for other programs.
            for has in ["<w:name w:val=\"heading 1\"/>", "w:line=\"576\"", "w:eastAsia=\"宋体\"", "<w:color w:val=\"C00000\"/>", "<w:outlineLvl w:val=\"0\"/>"] { assert!(style("Heading1").contains(has), "{has}: {}", style("Heading1")); }
            assert!(style("Heading2").contains("<w:basedOn w:val=\"Style1\"/>") && style("Heading2").contains("w:left=\"300\"") && style("Heading2").contains("C00000"), "{}", style("Heading2"));
            for id in ["Heading1", "Heading4", "ListParagraph", "Caption", "TOC1"] { assert!(!style(id).contains(ON_NORMAL) && style(id).contains("<w:jc w:val=\"both\"/>"), "{}", style(id)); }
            // The plain paragraph switches off what 正文 now has.
            let body = &parts["word/document.xml"];
            let plain = &body[..body.find("居左不加粗").unwrap()];
            let plain = &plain[plain.rfind("<w:p>").unwrap()..];
            for has in ["<w:jc w:val=\"left\"/>", "w:firstLine=\"0\"", "w:after=\"0\"", "<w:b w:val=\"0\"/>"] { assert!(plain.contains(has), "{has}: {plain}"); }
            let out = import(&bytes, &ImportOptions::default()).unwrap().doc;
            assert_eq!(out.styles, styles);
            assert_eq!(look(&out), want);
            doc = out;
        }
        // A new paragraph gets the modified look; a later change reaches the old ones.
        doc.blocks.push(Block::text("新章"));
        let mut c = Core::new(doc);
        let ids: Vec<_> = c.doc.blocks.iter().map(|b| b.id).collect();
        assert!(c.apply_style(&ids[7..], "Heading1"));
        let color = |c: &Core, i: usize| c.doc.blocks[i].text.spans().next().unwrap().1.color_hex;
        assert_eq!((color(&c, 7), c.doc.blocks[7].para.space_before), (Some(0xC00000), 10.3));
        assert!(c.define_style(StyleDef { color: Some(0x00B050), ..one.clone() }));
        assert_eq!([0, 2, 3, 5, 7].map(|i| color(&c, i)), [None, Some(0x00B050), Some(0x00B050), Some(0x00B050), Some(0x00B050)]);
        // 恢复默认: nothing is left of it in the file.
        for id in ["Normal", "Heading1", "Heading2", "Style1"] { assert!(c.delete_style(id)); }
        let parts = unzip(&export(&c.doc, &Default::default()).bytes);
        assert_eq!(parts["word/styles.xml"], STYLES);
        assert!(!parts["word/settings.xml"].contains(STYLES_VAR));
    }

    /// Another program changes 标题 1 in a file of ours, under the ids a
    /// Chinese Word uses: its change counts, the rest of the definition stays.
    #[test]
    fn builtin_styles_modified_elsewhere_are_followed() {
        use crate::model::StyleDef;
        let one = StyleDef { size: Some(26.), color: Some(0xC00000), space_after: Some(10.3), ..crate::editor::styles::builtin_def("Heading1").unwrap() };
        let doc = Document { blocks: vec![Block::new(BlockKind::Heading { level: 1, seq_auto: false }, RichText::plain("章"))], styles: vec![one.clone()], ..Default::default() };
        let mut parts = unzip(&export(&doc, &Default::default()).bytes);
        let reopen = |parts: &std::collections::HashMap<String, String>| import(&zip_parts(parts), &ImportOptions::default()).unwrap().doc;
        let xml = parts["word/styles.xml"].replace("\"Heading1\"", "\"1\"").replace("\"Normal\"", "\"a\"").replace("<w:name w:val=\"a\"/>", "<w:name w:val=\"Normal\"/>");
        let body = parts["word/document.xml"].replace("\"Heading1\"", "\"1\"");
        parts.extend([("word/styles.xml".to_string(), xml.clone()), ("word/document.xml".to_string(), body)]);
        let back = reopen(&parts);
        assert_eq!((back.styles, back.blocks[0].kind.clone()), (vec![one.clone()], doc.blocks[0].kind.clone()));
        parts.insert("word/styles.xml".into(), xml.replace("C00000", "0070C0").replace("<w:sz w:val=\"52\"/>", "<w:i/><w:sz w:val=\"52\"/>"));
        assert_eq!(reopen(&parts).styles, [StyleDef { color: Some(0x0070C0), italic: Some(true), ..one }]);
        // Without our note the file's own 标题 1 is no change of the user's.
        let settings = parts["word/settings.xml"].replace(STYLES_VAR, "Other");
        parts.insert("word/settings.xml".into(), settings);
        assert!(reopen(&parts).styles.is_empty());
    }

    /// Custom styles in a Chinese Word's file, whose 标题 n are called `1`, `2`:
    /// the level comes through 基于, the nearest `w:outlineLvl` wins (9 = body
    /// text), and all of it survives our own save.
    #[test]
    fn custom_heading_styles_of_other_files_keep_their_level() {
        let style = |id: &str, name: &str, base: &str, ppr: &str| format!("<w:style w:type=\"paragraph\" w:customStyle=\"1\" w:styleId=\"{id}\"><w:name w:val=\"{name}\"/><w:basedOn w:val=\"{base}\"/><w:pPr>{ppr}</w:pPr></w:style>");
        let styles = format!("<w:styles xmlns:w=\"x\"><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"a\"><w:name w:val=\"Normal\"/></w:style>\
            <w:style w:type=\"paragraph\" w:styleId=\"1\"><w:name w:val=\"heading 1\"/><w:basedOn w:val=\"a\"/><w:pPr><w:outlineLvl w:val=\"0\"/></w:pPr></w:style>\
            <w:style w:type=\"paragraph\" w:styleId=\"5\"><w:name w:val=\"heading 5\"/><w:basedOn w:val=\"a\"/><w:pPr><w:outlineLvl w:val=\"4\"/></w:pPr></w:style>{}{}{}{}{}</w:styles>",
            style("a0", "章", "1", ""), style("a1", "五级", "5", ""), style("a2", "附录", "a0", "<w:outlineLvl w:val=\"2\"/>"), style("a3", "目录题", "1", "<w:outlineLvl w:val=\"9\"/>"), style("a4", "正文缩进", "a", ""));
        let p = |style: &str, ppr: &str| format!("<w:p><w:pPr><w:pStyle w:val=\"{style}\"/>{ppr}</w:pPr><w:r><w:t>{style}</w:t></w:r></w:p>");
        let main = format!("<w:document xmlns:w=\"x\"><w:body>{}{}{}{}{}{}{}</w:body></w:document>", p("a0", ""), p("a1", ""), p("a2", ""), p("a3", ""), p("a4", ""), p("a4", "<w:outlineLvl w:val=\"1\"/>"), p("a0", "<w:outlineLvl w:val=\"9\"/>"));
        let doc = import(&mk_docx(&[("word/styles.xml", &styles), ("word/document.xml", &main)]), &ImportOptions::default()).unwrap().doc;
        let look = |d: &Document| d.blocks.iter().map(|b| (if let BlockKind::Heading { level, .. } = b.kind { level } else { 0 }, b.ext().style.unwrap_or_default())).collect::<Vec<_>>();
        let want = [(1, "a0"), (5, "a1"), (3, "a2"), (0, "a3"), (0, "a4"), (2, "a4"), (0, "a0")].map(|(l, s)| (l, s.to_string()));
        assert_eq!(look(&doc), want);
        assert_eq!(doc.styles.iter().map(|s| s.based_on.as_deref().unwrap()).collect::<Vec<_>>(), ["Heading1", "Heading5", "a0", "Heading1", "Normal"]);
        let again = import(&export(&doc, &Default::default()).bytes, &ImportOptions::default()).unwrap().doc;
        // A heading in a body-text style is saved as the plain 标题 2.
        let mut saved = want.clone();
        saved[5].1.clear();
        assert_eq!(look(&again), saved);
        // 应用样式 gives the same level.
        let mut c = crate::editor::core::Core::new(Document { blocks: vec![Block::text("x")], styles: again.styles, ..Default::default() });
        let id = c.doc.blocks[0].id;
        assert!(c.apply_style(&[id], "a1"));
        assert_eq!(c.block(id).unwrap().kind, BlockKind::Heading { level: 5, seq_auto: false });
    }

    /// 表格样式: `w:tblStyle` + `w:tblLook` with the style's definition in
    /// styles.xml read back as the same look, 标题行 and 首列, twice over;
    /// an unknown style stays a plain table.
    #[test]
    fn table_styles_round_trip() {
        use crate::model::{TableCell, TableLook};
        let rows: Vec<Vec<TableCell>> = (0..4).map(|r| (0..3).map(|c| TableCell { blocks: vec![Block::text(&format!("{r}{c}"))], ..TableCell::empty() }).collect()).collect();
        let t = Table { column_grid: None, column_revisions: vec![None; 3], col_widths: vec![100.; 3], col_aligns: vec![], header_rows: 1, header_col: true, row_revisions: vec![None; 4], rows };
        let mut styled = Block::new(BlockKind::Table(t.clone()), RichText::default());
        styled.ext_mut(|e| e.table = Some(TableLook { style: "GridTable4-Accent2".into(), banded_rows: true, banded_cols: false, last_row: true }));
        let mut doc = Document { blocks: vec![styled, Block::text("间隔"), Block::new(BlockKind::Table(Table { header_col: false, ..t }), RichText::default())], ..Default::default() };
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            let parts = unzip(&bytes);
            check_xml(&parts);
            assert_eq!(parts["word/styles.xml"].matches("w:styleId=\"GridTable4-Accent2\"").count(), 1);
            assert!(parts["word/styles.xml"].contains("<w:tblStylePr w:type=\"firstRow\"><w:rPr><w:b/><w:bCs/><w:color w:val=\"FFFFFF\"/></w:rPr><w:tcPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"ED7D31\"/>"));
            let body = &parts["word/document.xml"];
            assert!(body.contains("<w:tblStyle w:val=\"GridTable4-Accent2\"/>") && body.contains("w:firstRow=\"1\" w:lastRow=\"1\" w:firstColumn=\"1\" w:lastColumn=\"0\" w:noHBand=\"0\" w:noVBand=\"1\""), "{body}");
            let out = import(&bytes, &ImportOptions::default()).unwrap();
            let tables: Vec<_> = out.doc.blocks.iter().filter_map(|b| match &b.kind { BlockKind::Table(t) => Some((b.ext.clone(), t.header_rows, t.header_col)), _ => None }).collect();
            assert_eq!(tables, vec![(doc.blocks[0].ext.clone(), 1, true), (None, 1, false)]);
            doc = out.doc;
        }
        // A Word document's built-in style id maps onto the library; the
        // legacy `w:val` mask says first row + first column + row bands.
        let xml = String::from("<w:tbl><w:tblPr><w:tblStyle w:val=\"GridTable5Dark-Accent1\"/><w:tblLook w:val=\"04A0\"/></w:tblPr><w:tblGrid><w:gridCol w:w=\"2000\"/><w:gridCol w:w=\"2000\"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr><w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>");
        let out = import(&mk_docx(&[("word/document.xml", &format!("<?xml version=\"1.0\"?><w:document xmlns:w=\"x\"><w:body>{xml}</w:body></w:document>"))]), &ImportOptions::default()).unwrap();
        let b = out.doc.blocks.iter().find(|b| matches!(b.kind, BlockKind::Table(_))).unwrap();
        let BlockKind::Table(t) = &b.kind else { unreachable!() };
        assert_eq!((b.ext().table.map(|l| (l.style, l.banded_rows)), t.header_rows, t.header_col), (Some(("GridTable5Dark-Accent1".into(), true)), 1, true));
    }

    /// 竖排: text boxes (`wps:bodyPr vert="eaVert"` + the VML layout flow)
    /// and table cells (`w:textDirection tbRl`) read back vertical.
    #[test]
    fn vertical_text_round_trips() {
        let tb = crate::model::TextBox { w: Some(80.), h: Some(160.), vertical: true, ..Default::default() };
        let mut cell = TableCell { blocks: vec![Block::text("竖排")], ..TableCell::empty() };
        cell.vertical = true;
        let t = Table { column_grid: None, column_revisions: vec![None; 2], col_widths: vec![100.; 2], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None; 2], rows: vec![vec![cell, TableCell::empty()], vec![TableCell::empty(), TableCell::empty()]] };
        let mut doc = Document { blocks: vec![Block::new(BlockKind::TextBox(tb), RichText::plain("竖排文字")), Block::new(BlockKind::Table(t), RichText::default())], ..Default::default() };
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            let body = &unzip(&bytes)["word/document.xml"];
            assert!(body.contains("vert=\"eaVert\"") && body.contains("layout-flow:vertical-ideographic") && body.contains("<w:textDirection w:val=\"tbRl\"/>"), "{body}");
            let out = import(&bytes, &ImportOptions::default()).unwrap();
            assert!(out.doc.blocks.iter().any(|b| matches!(&b.kind, BlockKind::TextBox(t) if t.vertical)));
            let BlockKind::Table(t) = &out.doc.blocks.iter().find(|b| matches!(b.kind, BlockKind::Table(_))).unwrap().kind else { unreachable!() };
            assert!(t.rows[0][0].vertical && !t.rows[0][1].vertical);
            doc = out.doc;
        }
    }

    /// 字符间距: `w:rPr/w:spacing` (twentieths of a point) both ways.
    #[test]
    fn east_asian_layout_round_trips() {
        let mut t = RichText::default();
        t.push("前", Marks::default());
        let mut ruby = Marks::default();
        ruby.ext_mut(|e| e.ruby = Some("pīn yīn".into()));
        t.push("拼音", ruby);
        let mut ring = Marks { bold: true, ..Default::default() };
        ring.ext_mut(|e| e.enclose = Some(crate::model::Enclose::Circle));
        t.push("甲", ring.clone());
        ring.ext_mut(|e| e.enclose = Some(crate::model::Enclose::Diamond));
        t.push("乙", ring);
        let mut two = Marks::default();
        two.ext_mut(|e| e.combine = true);
        t.push("双行合一", two);
        t.push("后", Marks::default());
        let mut doc = Document { blocks: vec![Block::new(BlockKind::Text, t)], ..Default::default() };
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            let body = &unzip(&bytes)["word/document.xml"];
            assert!(body.contains("<w:ruby>") && body.contains("pīn yīn</w:t></w:r></w:rt><w:rubyBase>"), "{body}");
            assert!(body.contains("eq \\o\\ac(○,甲)") && body.contains("eq \\o\\ac(◇,乙)"), "{body}");
            assert!(body.contains("<w:eastAsianLayout w:id=\"1\" w:combine=\"1\"/>"), "{body}");
            let out = import(&bytes, &ImportOptions::default()).unwrap();
            let b = &out.doc.blocks[0].text;
            assert_eq!(b.text, "前拼音甲乙双行合一后");
            let got: Vec<_> = b.spans().map(|(r, m)| (b.text[r].to_string(), m.ext().ruby, m.ext().enclose, m.ext().combine, m.bold)).collect();
            assert_eq!(got, vec![
                ("前".into(), None, None, false, false),
                ("拼音".into(), Some("pīn yīn".into()), None, false, false),
                ("甲".into(), None, Some(crate::model::Enclose::Circle), false, true),
                ("乙".into(), None, Some(crate::model::Enclose::Diamond), false, true),
                ("双行合一".into(), None, None, true, false),
                ("后".into(), None, None, false, false),
            ]);
            doc = out.doc;
        }
        // One reading a character, side by side and the same: two guides, not one.
        let mut t = RichText::default();
        for (s, id) in [("人", 1), ("人", 2), ("们", 3)] { let mut m = Marks::default(); m.ext_mut(|e| { e.ruby = Some("rén".into()); e.ruby_id = Some(id); }); t.push(s, m); }
        let mut doc = Document { blocks: vec![Block::new(BlockKind::Text, t)], ..Default::default() };
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            assert_eq!(unzip(&bytes)["word/document.xml"].matches("<w:ruby>").count(), 3);
            let back = import(&bytes, &ImportOptions::default()).unwrap().doc;
            assert_eq!(back.blocks[0].text, doc.blocks[0].text);
            doc = back;
        }
        // Word's own 带圈字符 code (an enlarged ring, the character raised).
        assert_eq!(super::import::eq_enclose_for_test("eq \\o\\ac(○,\\s\\up 1(字))"), Some((crate::model::Enclose::Circle, "字".into())));
    }

    #[test]
    fn character_spacing_round_trips() {
        let mut t = RichText::default();
        t.push("普通", Marks::default());
        let mut wide = Marks { bold: true, ..Default::default() };
        wide.ext_mut(|e| e.spacing = Some(2.));
        t.push("加宽", wide);
        let mut tight = Marks::default();
        tight.ext_mut(|e| e.spacing = Some(-0.5));
        t.push("紧缩", tight);
        let mut doc = Document { blocks: vec![Block::new(BlockKind::Text, t)], ..Default::default() };
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            let body = &unzip(&bytes)["word/document.xml"];
            assert!(body.contains("<w:spacing w:val=\"40\"/>") && body.contains("<w:spacing w:val=\"-10\"/>"), "{body}");
            let out = import(&bytes, &ImportOptions::default()).unwrap();
            let got: Vec<_> = out.doc.blocks[0].text.spans().map(|(r, m)| (out.doc.blocks[0].text.text[r].to_string(), m.ext().spacing)).collect();
            assert_eq!(got, vec![("普通".into(), None), ("加宽".into(), Some(2.)), ("紧缩".into(), Some(-0.5))]);
            doc = out.doc;
        }
    }

    /// 首字下沉: the letter goes out as Word's framed `w:dropCap` paragraph
    /// and joins its paragraph again on the way back, twice over.
    #[test]
    fn drop_caps_round_trip() {
        use crate::model::DropCap;
        let mut a = Block::text("春眠不觉晓，处处闻啼鸟。夜来风雨声，花落知多少。");
        a.ext_mut(|e| e.drop_cap = Some(DropCap { lines: 3, margin: false, font: None, distance: 6. }));
        let mut b = Block::text("Margin cap");
        b.ext_mut(|e| { e.drop_cap = Some(DropCap { lines: 2, margin: true, font: Some("黑体".into()), distance: 0. }); e.borders = Some(crate::model::ParaBorders { line: Default::default(), sides: [true; 4] }); });
        let mut doc = Document { blocks: vec![a, Block::text("中间"), b], ..Default::default() };
        for _ in 0..2 {
            let bytes = export(&doc, &Default::default()).bytes;
            let parts = unzip(&bytes);
            check_xml(&parts);
            let body = &parts["word/document.xml"];
            assert!(body.contains("<w:framePr w:dropCap=\"drop\" w:lines=\"3\" w:hSpace=\"90\""), "{body}");
            assert!(body.contains("<w:framePr w:dropCap=\"margin\" w:lines=\"2\""), "{body}");
            assert!(body.contains("<w:t xml:space=\"preserve\">春</w:t>") || body.contains("<w:t>春</w:t>"), "{body}");
            let out = import(&bytes, &ImportOptions::default()).unwrap();
            let texts: Vec<_> = out.doc.blocks.iter().map(|b| b.text.text.clone()).collect();
            assert_eq!(texts, doc.blocks.iter().map(|b| b.text.text.clone()).collect::<Vec<_>>());
            for i in [0, 2] { assert_eq!(out.doc.blocks[i].ext, doc.blocks[i].ext, "block {i}"); }
            assert!(out.doc.blocks[0].text.spans().all(|(_, m)| m.size.is_none()), "the letter's big size stays in the frame");
            doc = out.doc;
        }
    }

    /// 水印 / 页面边框 / 分栏: header VML watermark, `w:pgBorders` and
    /// `w:cols` read back the same, twice over; the watermark paragraph
    /// never leaks into the header text.
    #[test]
    fn watermark_page_borders_and_columns_round_trip() {
        use crate::page::{BorderApply, BorderLine, Columns, LineStyle, PageBorders, Watermark};
        let mut page = PageSetup::default();
        page.header.text = "页眉文字".into();
        page.watermark = Some(Watermark::Text { text: "机密文件".into(), font: "黑体".into(), size: 54., color: 0xFF0000, semi: true, diagonal: true });
        page.borders = Some(PageBorders { line: BorderLine { style: LineStyle::Double, color: 0x2F5597, width: 1.5, space: 24. }, sides: [true, false, true, false], from_page: true, apply: BorderApply::NotFirst });
        page.columns = Some(Columns { count: 2, space: 28., widths: vec![], separator: true });
        let mut doc = Document { blocks: vec![Block::text("正文")], ..Default::default() };
        for _ in 0..2 {
            let bytes = export(&doc, &Options { page: Some(&page), ..Default::default() }).bytes;
            let parts = unzip(&bytes);
            check_xml(&parts);
            let header = parts.iter().find(|(k, v)| k.starts_with("word/header") && v.contains("PowerPlusWaterMarkObject")).map(|(_, v)| v.clone()).expect("a header carries the watermark");
            assert!(header.contains("string=\"机密文件\"") && header.contains("rotation:315") && header.contains("opacity"), "{header}");
            let body = &parts["word/document.xml"];
            assert!(body.contains("<w:pgBorders w:display=\"notFirstPage\" w:offsetFrom=\"page\"><w:top w:val=\"double\" w:sz=\"12\" w:space=\"24\" w:color=\"2F5597\"/><w:bottom"), "{body}");
            assert!(body.contains("<w:cols w:num=\"2\" w:sep=\"1\" w:space=\"420\"/>"), "{body}");
            let out = import(&bytes, &ImportOptions::default()).unwrap();
            assert_eq!((&out.page.watermark, &out.page.borders, &out.page.columns), (&page.watermark, &page.borders, &page.columns));
            assert_eq!(out.page.header.text, "页眉文字");
            (doc, page) = (out.doc, out.page);
        }
        // Word's gallery watermark sits in a `Watermarks` w:sdt and uses
        // named colors and an auto (1pt, fit-to-shape) size.
        let bytes = export(&doc, &Options { page: Some(&page), ..Default::default() }).bytes;
        let mut parts = unzip(&bytes);
        let header = parts.keys().find(|k| k.starts_with("word/header") && parts[*k].contains("PowerPlusWaterMarkObject")).cloned().unwrap();
        let xml = parts[&header].clone();
        let start = xml.find("<w:p><w:pPr><w:pStyle w:val=\"Header\"/></w:pPr><w:r><w:rPr><w:noProof/>").unwrap();
        let end = start + xml[start..].find("</w:p>").unwrap() + 6;
        let sdt = format!("<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val=\"Watermarks\"/></w:docPartObj></w:sdtPr><w:sdtContent>{}</w:sdtContent></w:sdt>", xml[start..end].replace("fillcolor=\"#FF0000\"", "fillcolor=\"silver\"").replace("font-size:54pt", "font-size:1pt"));
        parts.insert(header, format!("{}{sdt}{}", &xml[..start], &xml[end..]));
        let out = import(&zip_parts(&parts), &ImportOptions::default()).unwrap();
        assert!(matches!(&out.page.watermark, Some(Watermark::Text { text, size, color: 0xC0C0C0, .. }) if text == "机密文件" && *size == 0.), "{:?}", out.page.watermark);
        assert_eq!(out.page.header.text, "页眉文字");
        // Unequal 偏左 columns and a picture watermark.
        let mut png = vec![];
        image::DynamicImage::new_rgb8(4, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let src = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&png));
        page.watermark = Some(Watermark::Image { src: src.clone(), scale: 0., washout: true });
        page.columns = Some(Columns { count: 2, space: 28., widths: vec![200., 400.], separator: false });
        let bytes = export(&doc, &Options { page: Some(&page), ..Default::default() }).bytes;
        let parts = unzip(&bytes);
        assert!(parts["word/document.xml"].contains("w:equalWidth=\"0\"><w:col w:w="));
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(out.page.watermark, Some(Watermark::Image { src, scale: 0., washout: true }));
        let cols = out.page.columns.clone().unwrap();
        assert_eq!((cols.count, cols.widths.len()), (2, 2));
        assert!((cols.widths[1] / cols.widths[0] - 2.).abs() < 0.01, "{cols:?}");
        let json = serde_json::to_string(&out.page).unwrap();
        assert_eq!(serde_json::from_str::<PageSetup>(&json).unwrap(), out.page);
    }

    /// A preset shape without a text body (common in real documents) still
    /// imports as an editable shape.
    #[test]
    fn bare_preset_shape_without_textbody_imports_as_shape() {
        let t = crate::model::TextBox { shape: crate::model::BoxShape::Triangle, ..Default::default() };
        let doc = Document { title: RichText::plain("s"), blocks: vec![Block::new(BlockKind::TextBox(t), RichText::default())], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let mut parts = unzip(&bytes);
        let body = parts["word/document.xml"].clone();
        let start = body.find("<wps:txbx>").unwrap(); let end = body.find("</wps:txbx>").unwrap() + "</wps:txbx>".len();
        let fb0 = body.find("<mc:Fallback>").unwrap(); let fb1 = body.find("</mc:Fallback>").unwrap() + "</mc:Fallback>".len();
        let stripped = format!("{}{}{}", &body[..start], &body[end..fb0], &body[fb1..]);
        parts.insert("word/document.xml".into(), stripped);
        let back = import(&zip_parts(&parts), &ImportOptions::default()).unwrap();
        assert!(back.doc.blocks.iter().any(|b| matches!(&b.kind, BlockKind::TextBox(t) if t.shape == crate::model::BoxShape::Triangle)), "{:?}", back.doc.blocks);
    }

    #[test]
    fn textbox_named_fill_matches_callout_rgb_on_repeated_docx_round_trip() {
        let source = crate::docxml::parse("<title></title>\n<text-box width=\"500\" height=\"45\" fill=\"light-blue\" stroke=\"blue\">Textbox709</text-box>\n").unwrap();
        let BlockKind::TextBox(tb) = &source.blocks[0].kind else { panic!("textbox missing") };
        assert_eq!(tb.fill, Some(ColorName("light-blue".into())));
        assert_textbox_fill_round_trips(&source, "F0F4FF");

        for name in crate::palette::CALLOUT_BG_COLORS.into_iter().flatten() {
            let c = crate::palette::callout_bg(name).unwrap();
            let expected = format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b);
            if name == "light-blue" { assert_eq!(expected, "F0F4FF"); }
            let tb = TextBox { fill: Some(ColorName(name.into())), ..Default::default() };
            let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(tb), RichText::plain("box"))], ..Default::default() };
            assert_textbox_fill_round_trips(&doc, &expected);
        }
    }

    #[test]
    fn textbox_explicit_and_bare_hex_fills_round_trip_exactly() {
        for raw in ["#F0F4FF", "#AABBCC", "F0F4FF", "AABBCC"] {
            let expected = raw.trim_start_matches('#').to_ascii_uppercase();
            let tb = TextBox { fill: Some(ColorName(raw.into())), ..Default::default() };
            let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(tb), RichText::plain("box"))], ..Default::default() };
            assert_textbox_fill_round_trips(&doc, &expected);
        }
    }

    #[test]
    fn textbox_no_fill_stays_no_fill() {
        let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(TextBox::default()), RichText::plain("box"))], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let parts = unzip(&bytes);
        let xml = &parts["word/document.xml"];
        assert!(xml.contains("<a:noFill/>"), "{xml}");
        assert!(!xml.contains("fillcolor="), "{xml}");
        let imported = import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(tb) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
        assert!(tb.fill.is_none());
    }

    #[test]
    fn textbox_fill_fix_leaves_stroke_and_word_art_colors_unchanged() {
        let art = WordArt { fill: ColorName("light-blue".into()), ..Default::default() };
        let tb = TextBox { fill: Some(ColorName("light-blue".into())), stroke: Some(ColorName("blue".into())), word_art: Some(art), ..Default::default() };
        let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(tb), RichText::plain("box"))], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let parts = unzip(&bytes);
        let xml = &parts["word/document.xml"];
        assert!(xml.contains("<a:solidFill><a:srgbClr val=\"F0F4FF\"/></a:solidFill>"), "{xml}");
        assert!(xml.contains("fillcolor=\"#F0F4FF\""), "{xml}");
        assert!(xml.contains("<a:ln w=\"12700\"><a:solidFill><a:srgbClr val=\"4E83FD\"/></a:solidFill></a:ln>"), "{xml}");
        assert!(xml.contains("<w14:srgbClr w14:val=\"BACEFD\""), "{xml}");
    }

    #[test]
    fn word_art_docx_round_trip() {
        let art = WordArt { fill: ColorName("#AABBCC".into()), outline: Some(ColorName("#112233".into())), outline_width: 2., shadow: true, font_size: 48., ..Default::default() };
        let tb = TextBox { word_art: Some(art.clone()), ..Default::default() };
        let mut text = RichText::plain("艺术 ");
        text.push("加粗", Marks { bold: true, italic: true, ..Default::default() });
        let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(tb), text)], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let parts = unzip(&bytes);
        check_xml(&parts);
        let xml = &parts["word/document.xml"];
        assert!(xml.contains("xmlns:w14=\"http://schemas.microsoft.com/office/word/2010/wordml\" mc:Ignorable=\"w14\""), "{xml}");
        assert!(xml.contains("<w14:textFill><w14:solidFill><w14:srgbClr w14:val=\"AABBCC\""), "{xml}");
        assert!(xml.contains("<w14:textOutline w14:w=\"19050\"><w14:solidFill><w14:srgbClr w14:val=\"112233\""), "{xml}");
        assert!(xml.contains("<w14:shadow") && xml.contains("<w:sz w:val=\"72\"/>"), "{xml}");
        assert!(xml.contains("<w:b/><w:bCs/><w:i/><w:iCs/>"), "{xml}");
        let back = import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(t) = &back.doc.blocks[0].kind else { panic!("{:?}", back.doc.blocks[0].kind) };
        assert_eq!(t.word_art, Some(art));
        assert_eq!(back.doc.blocks[0].text.text, "艺术 加粗");
        assert!(back.doc.blocks[0].text.spans().any(|(r, m)| &back.doc.blocks[0].text.text[r] == "加粗" && m.bold && m.italic));
        let plain = Document { blocks: vec![Block::new(BlockKind::TextBox(TextBox::default()), RichText::plain("普通"))], ..Default::default() };
        let plain_bytes = export(&plain, &Options::default()).bytes;
        let plain_xml = &unzip(&plain_bytes)["word/document.xml"];
        assert!(!plain_xml.contains("w14:") && !plain_xml.contains("mc:Ignorable"), "{plain_xml}");
        let plain_back = import(&plain_bytes, &ImportOptions::default()).unwrap();
        assert!(matches!(&plain_back.doc.blocks[0].kind, BlockKind::TextBox(t) if t.word_art.is_none()));
    }

    #[test]
    fn word_art_advanced_native_and_docxml_round_trip() {
        for warp in [WordArtWarp::CurveUp,WordArtWarp::CurveDown,WordArtWarp::Wave,WordArtWarp::Inflate,WordArtWarp::Deflate] {
            let art=WordArt {fill:ColorName("#1848A0".into()),gradient:Some(ColorName("#CA3465".into())),outline:Some(ColorName("#162E40".into())),glow:Some(ColorName("#8CAAEE".into())),reflection:true,shadow:true,warp,warp_amount:Some(0.15),warp_shift:if warp==WordArtWarp::Wave {0.05} else {0.},..Default::default()};
            let doc=Document {blocks:vec![Block::new(BlockKind::TextBox(TextBox {word_art:Some(art.clone()),w:Some(320.),h:Some(90.),..Default::default()}),RichText::plain("艺术字 Wave"))],..Default::default()};
            let canonical=crate::docxml::serialize(&doc); let parsed=crate::docxml::parse(&canonical).unwrap(); assert_eq!(crate::docxml::serialize(&parsed),canonical);
            let bytes=export(&doc,&Options::default()).bytes; let parts=unzip(&bytes); check_xml(&parts); let xml=&parts["word/document.xml"];
            for tag in ["w14:gradFill","w14:glow","w14:reflection","w14:textOutline","w14:shadow",warp.name()] {assert!(xml.contains(tag),"{tag}: {xml}");}
            assert!(xml.contains("w14:ang=\"5400000\"")); assert!(xml.contains("fmla=\"val 15000\""));
            let imported=import(&bytes,&ImportOptions::default()).unwrap(); let BlockKind::TextBox(tb)=&imported.doc.blocks[0].kind else {panic!()}; assert_eq!(tb.word_art,Some(art)); assert_eq!(imported.doc.blocks[0].text.plain_text(),"艺术字 Wave");
            let again=export(&imported.doc,&Options::default()).bytes; let again=import(&again,&ImportOptions::default()).unwrap(); let BlockKind::TextBox(tb2)=&again.doc.blocks[0].kind else {panic!()}; assert_eq!(tb2.word_art,tb.word_art);
        }
    }

    #[test]
    fn authored_word_art_warp_effect_combinations_survive_two_docx_round_trips() {
        for warp in [WordArtWarp::None, WordArtWarp::CurveUp, WordArtWarp::CurveDown, WordArtWarp::Wave, WordArtWarp::Inflate, WordArtWarp::Deflate] {
            for effects in 0..32 {
                let outline = (effects & 1 != 0).then(|| ColorName("#162E40".into()));
                let art = WordArt {
                    fill: ColorName("#1848A0".into()),
                    outline_width: if outline.is_some() { 2. } else { 0. },
                    outline,
                    shadow: effects & 2 != 0,
                    font_size: 48.,
                    gradient: (effects & 4 != 0).then(|| ColorName("#CA3465".into())),
                    warp,
                    warp_amount: (warp != WordArtWarp::None).then_some(0.15),
                    warp_shift: if warp == WordArtWarp::Wave { 0.05 } else { 0. },
                    glow: (effects & 8 != 0).then(|| ColorName("#8CAAEE".into())),
                    reflection: effects & 16 != 0,
                    ..Default::default()
                };
                let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(TextBox { word_art: Some(art.clone()), ..Default::default() }), RichText::plain("editable WordArt"))], ..Default::default() };
                let mut bytes = export(&doc, &Options::default()).bytes;
                for pass in 0..2 {
                    let back = import(&bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("warp={warp:?} effects={effects} pass={pass}: {error}"));
                    let BlockKind::TextBox(textbox) = &back.doc.blocks[0].kind else { panic!("textbox missing") };
                    assert_eq!(textbox.word_art.as_ref(), Some(&art), "warp={warp:?} effects={effects} pass={pass}");
                    assert_eq!(back.doc.blocks[0].text.plain_text(), "editable WordArt");
                    bytes = export(&back.doc, &Options::default()).bytes;
                }
            }
        }
    }

    #[test]
    fn word_art_named_ink_agrees_with_native_color() {
        for name in ["blue","purple","orange","#123456","invalid"] {
            assert_eq!(color_hex(name),hex6(crate::wordart::ink(name))); assert_eq!(crate::wordart::ink(name).a,1.);
        }
    }

    #[test]
    fn word_art_round_trip_keeps_blank_paragraphs_without_drawing_or_break_wrappers() {
        let tb=TextBox {w:Some(320.),h:Some(90.),word_art:Some(WordArt {warp:WordArtWarp::CurveUp,gradient:Some(ColorName("#935AF6".into())),reflection:true,..Default::default()}),..Default::default()};
        let mut doc=Document {blocks:vec![
            Block::text(""),
            Block::new(BlockKind::TextBox(tb),RichText::plain("Office 艺术字 QA")),
            Block::text(""),
            Block::new(BlockKind::PageBreak,RichText::default()),
            Block::text(""),
            Block::new(BlockKind::Section {setup:Box::default(),raw:String::new(), source_hf_refs: None},RichText::default()),
            Block::text("末尾"),
            Block::text(""),
        ],..Default::default()};
        let kinds:Vec<_>=doc.blocks.iter().map(|b| std::mem::discriminant(&b.kind)).collect();
        let texts:Vec<_>=doc.blocks.iter().map(|b| b.text.plain_text()).collect();
        for _ in 0..2 {
            doc=import(&export(&doc,&Options::default()).bytes,&ImportOptions::default()).unwrap().doc;
            assert_eq!(doc.blocks.iter().map(|b| std::mem::discriminant(&b.kind)).collect::<Vec<_>>(),kinds);
            assert_eq!(doc.blocks.iter().map(|b| b.text.plain_text()).collect::<Vec<_>>(),texts);
        }
    }

    /// VML-only 文本框 (Word older path): v:shape + v:textbox.
    #[test]
    fn import_vml_textbox() {
        let bytes = mk_docx(&[
            ("word/document.xml", r##"<?xml version="1.0"?><w:document xmlns:w="x" xmlns:v="v"><w:body>
                <w:p><w:r><w:pict><v:shape style="width:150pt;height:60pt" fillcolor="#FFEE00" strokecolor="#333333"><v:textbox><w:txbxContent><w:p><w:r><w:t>VML正文</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></w:r></w:p>
                <w:p><w:r><w:t>后</w:t></w:r></w:p>
            </w:body></w:document>"##),
        ]);
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(t) = &out.doc.blocks[0].kind else { panic!("{:?}", out.doc.blocks[0].kind) };
        assert!((t.w.unwrap() - 200.).abs() < 1. && (t.h.unwrap() - 80.).abs() < 1., "{t:?}");
        assert_eq!(t.fill.as_ref().map(|c| c.0.as_str()), Some("FFEE00"));
        assert_eq!(out.doc.blocks[0].text.text, "VML正文");
    }

    #[test]
    fn import_even_odd_headers() {
        let bytes = mk_docx(&[
            ("word/settings.xml", r#"<?xml version="1.0"?><w:settings xmlns:w="x"><w:evenAndOddHeaders/></w:settings>"#),
            ("word/_rels/document.xml.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rId1" Type="x" Target="header1.xml"/><Relationship Id="rId2" Type="x" Target="header2.xml"/>
            </Relationships>"#),
            ("word/header1.xml", r#"<?xml version="1.0"?><w:hdr xmlns:w="x"><w:p><w:r><w:t>奇数页眉</w:t></w:r></w:p></w:hdr>"#),
            ("word/header2.xml", r#"<?xml version="1.0"?><w:hdr xmlns:w="x"><w:p><w:r><w:t>偶数页眉</w:t></w:r></w:p></w:hdr>"#),
            ("word/document.xml", r#"<?xml version="1.0"?><w:document xmlns:w="x" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:r><w:t>正文</w:t></w:r></w:p>
                <w:sectPr><w:headerReference w:type="default" r:id="rId1"/><w:headerReference w:type="even" r:id="rId2"/></w:sectPr>
            </w:body></w:document>"#),
        ]);
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        assert!(out.page.even_odd);
        assert_eq!(out.page.header.text, "奇数页眉");
        assert_eq!(out.page.header_even.text, "偶数页眉");
    }

    #[test]
    fn title_page_and_even_odd_headers_respect_ooxml_on_off_values() {
        for (value, expected) in [(None, true), (Some("true"), true), (Some("1"), true), (Some("on"), true), (Some("false"), false), (Some("0"), false), (Some("off"), false)] {
            let attr = value.map(|value| format!(" w:val=\"{value}\"")).unwrap_or_default();
            let main = format!(r#"<w:document xmlns:w="x"><w:body><w:p><w:pPr><w:sectPr><w:titlePg{attr}/></w:sectPr></w:pPr></w:p><w:sectPr><w:titlePg{attr}/></w:sectPr></w:body></w:document>"#);
            let settings = format!(r#"<w:settings xmlns:w="x"><w:evenAndOddHeaders{attr}/></w:settings>"#);
            let bytes = mk_docx(&[("word/document.xml", &main), ("word/settings.xml", &settings)]);
            let imported = import(&bytes, &ImportOptions::default()).unwrap();
            let section = imported.doc.blocks.iter().find_map(|block| match &block.kind { BlockKind::Section { setup, .. } => Some(setup.as_ref()), _ => None }).unwrap();
            for page in [&imported.page, section] {
                assert_eq!(page.title_page, expected, "titlePg {value:?}");
                assert_eq!(page.even_odd, expected, "evenAndOddHeaders {value:?}");
            }
        }
        let bytes = mk_docx(&[("word/document.xml", r#"<w:document xmlns:w="x"><w:body><w:sectPr/></w:body></w:document>"#)]);
        let page = import(&bytes, &ImportOptions::default()).unwrap().page;
        assert!(!page.title_page && !page.even_odd);
        let imported = import(include_bytes!("../tests/fixtures/NEW-continuous-odd-even.docx"), &ImportOptions::default()).unwrap();
        assert!(!imported.page.title_page);
        for block in &imported.doc.blocks {
            if let BlockKind::Section { setup, .. } = &block.kind { assert!(!setup.title_page); }
        }
    }

    #[test]
    fn export_even_odd_headers() {
        let mut page = PageSetup::default();
        page.even_odd = true;
        page.header.text = "奇".into();
        page.header_even.text = "偶".into();
        page.footer_even.text = "偶脚".into();
        let bytes = export(&fixture_doc(), &Options { page: Some(&page), ..Default::default() }).bytes;
        let parts = unzip(&bytes);
        assert!(parts["word/settings.xml"].contains("evenAndOddHeaders"));
        let body = &parts["word/document.xml"];
        assert!(body.contains("<w:headerReference w:type=\"even\"") && body.contains("<w:footerReference w:type=\"even\""), "{body}");
        assert!(parts["word/header2.xml"].contains("偶") && parts["word/footer2.xml"].contains("偶脚"));
        // And it re-imports.
        let back = import(&bytes, &ImportOptions::default()).unwrap();
        assert!(back.page.even_odd && back.page.header_even.text == "偶" && back.page.footer_even.text == "偶脚");
    }

    #[test]
    fn multiline_header_footer_round_trip() {
        // task-26: '\n' lines ⇄ one w:p per line.
        let mut page = PageSetup::default();
        page.header.text = "第一行\n第二行".into();
        page.footer.text = "左\n右".into();
        page.footer.page_number = true;
        let bytes = export(&fixture_doc(), &Options { page: Some(&page), ..Default::default() }).bytes;
        let parts = unzip(&bytes);
        let h = &parts["word/header1.xml"];
        assert_eq!(h.matches("<w:p>").count(), 2, "{h}");
        assert!(h.contains("第一行") && h.contains("第二行"));
        let f = &parts["word/footer1.xml"];
        assert_eq!(f.matches("<w:p>").count(), 2, "{f}");
        assert!(f.contains("PAGE"), "{f}");
        // Back the other way: N paragraphs join with '\n'.
        let back = import(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(back.page.header.text, "第一行\n第二行", "{:?}", back.page.header);
        assert!(back.page.footer.text.starts_with("左\n右"));
        assert!(back.page.footer.page_number);
    }

    /// One list can have numbers at some levels and bullets at others.
    #[test]
    fn numbers_and_bullets_of_one_list() {
        let n = |text: &str| Block::new(BlockKind::Ordered { seq: None }, RichText::plain(text));
        let doc = Document { blocks: vec![
            n("one").with_children(vec![n("a").with_children(vec![n("i"), n("ii")]), n("b").with_children(vec![n("i")])]), n("two"),
        ], ..Default::default() };
        let mut package = pureoffice_opc::Package::read(&export(&doc, &Default::default()).bytes).unwrap();
        let xml = package.text("word/numbering.xml").unwrap();
        fn kinds(bs: &[Block], out: &mut String) {
            for (i, b) in bs.iter().enumerate() {
                match b.kind { BlockKind::Ordered { .. } => *out += &crate::editor::core::ordered_number(bs, i).to_string(), BlockKind::Bullet => out.push('•'), _ => out.push('-') }
                if !b.children.is_empty() { out.push('('); kinds(&b.children, out); out.push(')'); }
            }
        }
        for (fmt, expected) in [("lowerLetter", "1(•(12)•(1))2"), ("decimal", "•(1(12)2(1))•"), ("lowerRoman", "1(1(••)2(•))2")] {
            package.put("word/numbering.xml", xml.replace(&format!("<w:numFmt w:val=\"{fmt}\"/>"), "<w:numFmt w:val=\"bullet\"/>"), None);
            let back = import(&package.write(), &Default::default()).unwrap().doc;
            let mut out = String::new();
            kinds(&back.blocks, &mut out);
            assert_eq!(out, expected, "{fmt}");
            let again = import(&export(&back, &Default::default()).bytes, &Default::default()).unwrap().doc;
            let mut out = String::new();
            kinds(&again.blocks, &mut out);
            assert_eq!(out, expected, "{fmt} again");
        }
    }

    /// A paragraph between nested items is in the item around them, so that those after it
    /// stay nested; one before an item that isn't, or before another list, is not.
    #[test]
    fn nested_items_go_on_after_a_paragraph() {
        let n = |seq, text: &str| Block::new(BlockKind::Ordered { seq }, RichText::plain(text));
        let dot = |text: &str| Block::new(BlockKind::Bullet, RichText::plain(text));
        let doc = Document { blocks: vec![
            n(None, "one").with_children(vec![n(None, "a").with_children(vec![n(None, "i"), Block::text("in a"), n(Some(2), "ii")]), Block::text("in one"), n(Some(2), "b")]),
            Block::text("outside"),
            n(Some(2), "two"),
            dot("dot").with_children(vec![dot("ring"), Block::text("in dot"), dot("ring too")]),
            Block::text("end"),
        ], ..Default::default() };
        fn outline(bs: &[Block], depth: usize, out: &mut Vec<String>) {
            for (i, b) in bs.iter().enumerate() {
                let marker = match b.kind { BlockKind::Ordered { .. } => crate::editor::core::ordered_marker(crate::editor::core::ordered_number(bs, i), depth), BlockKind::Bullet => "•".into(), _ => "-".into() };
                out.push(format!("{}{marker} {}", " ".repeat(depth), b.text.text));
                outline(&b.children, depth + 1, out);
            }
        }
        let of = |doc: &Document| { let mut out = vec![]; outline(&doc.blocks, 0, &mut out); out };
        let bytes = export(&doc, &Default::default()).bytes;
        let back = import(&bytes, &Default::default()).unwrap().doc;
        assert_eq!(of(&back), of(&doc));
        assert_eq!(of(&crate::doc::import(&crate::doc_write::export(&doc)).unwrap()), of(&doc));
        // A list of its own begins outside, with what is before it.
        let mut package = pureoffice_opc::Package::read(&bytes).unwrap();
        let xml = package.text("word/numbering.xml").unwrap();
        let id = package.text("word/document.xml").unwrap().split("<w:ilvl w:val=\"1\"/><w:numId w:val=\"").nth(2).unwrap().split('"').next().unwrap().to_string();
        let other = xml.replace(&format!("<w:num w:numId=\"{id}\"><w:abstractNumId w:val=\"1\"/>"), &format!("<w:num w:numId=\"{id}\"><w:abstractNumId w:val=\"77\"/>"));
        assert_ne!(other, xml);
        let at = other.find("<w:num ").unwrap();
        package.put("word/numbering.xml", format!("{}<w:abstractNum w:abstractNumId=\"77\"><w:lvl w:ilvl=\"1\"><w:start w:val=\"1\"/><w:numFmt w:val=\"lowerLetter\"/><w:lvlText w:val=\"%2)\"/></w:lvl></w:abstractNum>{}", &other[..at], &other[at..]), None);
        let back = import(&package.write(), &Default::default()).unwrap().doc;
        assert_eq!(of(&back)[..7], ["1. one", " a. a", "  i. i", "  - in a", "  ii. ii", "- in one", "2. b"]);
    }

    #[test]
    fn nested_lists_ilvl_round_trip() {
        // task-26: nested list children ⇄ numPr ilvl (same numId).
        let mut doc = Document::default();
        let mut l1 = Block::new(BlockKind::Bullet, RichText::plain("一级"));
        l1.children.push(Block::new(BlockKind::Bullet, RichText::plain("二级a")));
        l1.children.push({
            let mut deep = Block::new(BlockKind::Bullet, RichText::plain("二级b"));
            deep.children.push(Block::new(BlockKind::Bullet, RichText::plain("三级")));
            deep
        });
        doc.blocks.push(l1);
        doc.blocks.push(Block::new(BlockKind::Bullet, RichText::plain("一级二")));
        let bytes = export(&doc, &Options::default()).bytes;
        let body = unzip(&bytes)["word/document.xml"].clone();
        // 4 items: ilvl 0,1,1,2 — all numId=1 (BULLET_NUM=3? check actual).
        let ilvls: Vec<_> = body.match_indices("<w:ilvl w:val=\"").map(|(i, _)| &body[i + 15..i + 16]).collect();
        assert_eq!(ilvls, ["0", "1", "1", "2", "0"], "{body}");
        // Same numId for all bullets.
        let num_ids: Vec<_> = body.match_indices("<w:numId w:val=\"").map(|(i, _)| body[i + 15..].chars().take_while(|c| *c != '"').collect::<String>()).collect();
        assert!(num_ids.iter().all(|n| n == &num_ids[0]), "{num_ids:?}");
        // Round-trip: nested children preserved.
        let back = import(&bytes, &ImportOptions::default()).unwrap();
        let top = &back.doc.blocks;
        assert_eq!(top.len(), 3);
        assert!(matches!(top[0].kind, BlockKind::Text) && top[0].text.is_empty());
        assert_eq!(top[1].text.plain_text(), "一级");
        assert_eq!(top[2].text.plain_text(), "一级二");
        let kids = &top[1].children;
        assert_eq!(kids.len(), 2);
        assert!(matches!(kids[0].kind, BlockKind::Bullet));
        assert_eq!(kids[1].children.len(), 1, "三级 nested");
        assert_eq!(kids[1].children[0].text.text, "三级");
    }

    /// 独立成行 is Word's `m:oMathPara`, an equation in the line a bare `m:oMath`.
    #[test]
    fn display_equations_round_trip_as_omath_para() {
        let eq = |align| { let mut b = Block::new(BlockKind::Text, RichText::default()); b.text.push("\u{fffc}", Marks { inline: Some(crate::docxml::to_inline(InlineKind::Equation("\\frac{1}{2}+x^2".into()))), ..Default::default() }); b.align = align; b };
        let mut inline = Block::text("式 ");
        inline.text.append(&eq(Align::Left).text);
        inline.align = Align::Center;
        let doc = Document { blocks: vec![eq(Align::Center), inline, eq(Align::Right), eq(Align::Left)], ..Default::default() };
        let mut bytes = export(&doc, &Options::default()).bytes;
        for _ in 0..2 {
            let body = unzip(&bytes)["word/document.xml"].clone();
            assert_eq!((body.matches("<m:oMathPara>").count(), body.matches("</m:oMath></m:oMathPara></w:p>").count(), body.matches("<m:oMath>").count()), (2, 2, 4), "{body}");
            let back = import(&bytes, &ImportOptions::default()).unwrap().doc;
            assert_eq!(back.blocks.iter().map(|b| (b.align, b.is_display_equation(), b.text.text.clone())).collect::<Vec<_>>(), doc.blocks.iter().map(|b| (b.align, b.is_display_equation(), b.text.text.clone())).collect::<Vec<_>>());
            bytes = export(&back, &Options::default()).bytes;
        }
        // Word leaves `m:jc` out for one in the middle.
        let word = |ppr: &str| { let xml = format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"><w:body><w:p><m:oMathPara>{ppr}<m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></m:oMathPara></w:p></w:body></w:document>"#); import(&mk_docx(&[("word/document.xml", &xml)]), &ImportOptions::default()).unwrap().doc.blocks[0].align };
        assert_eq!((word(""), word(r#"<m:oMathParaPr><m:jc m:val="left"/></m:oMathParaPr>"#)), (Align::Center, Align::Left));
    }

    /// A 目录 keeps its place, levels and title; only its levels are cached.
    #[test]
    fn toc_block_round_trips_in_place() {
        let head = |level, t: &str| Block::new(BlockKind::Heading { level, seq_auto: false }, RichText::plain(t));
        let doc = Document { blocks: vec![Block::text("封面"), crate::toc::block(2), head(1, "一 <a>"), head(3, "细"), head(2, "二"), Block::text("正文")], ..Default::default() };
        let mut bytes = export(&doc, &Options { toc: true, ..Default::default() });
        for _ in 0..3 {
            assert!(bytes.warnings.is_empty(), "{:?}", bytes.warnings);
            let body = unzip(&bytes.bytes)["word/document.xml"].clone();
            assert_eq!(body.matches("docPartGallery").count(), 1);
            assert!(body.contains("TOC \\o \"1-2\"") && body.contains(">一 &lt;a&gt;<") && !body.contains("TOCHeading"), "{body}");
            for (n, listed) in [(1, true), (2, false), (3, true)] {
                assert!(body.contains(&format!("w:name=\"_Toc{n:06}\"")));
                assert_eq!(body.contains(&format!("PAGEREF _Toc{n:06} ")), listed, "{n}");
            }
            let back = import(&bytes.bytes, &ImportOptions::default()).unwrap();
            assert!(back.warnings.is_empty(), "{:?}", back.warnings);
            let shape = |d: &Document| d.blocks.iter().map(|b| (b.kind.clone(), b.text.plain_text())).collect::<Vec<_>>();
            assert_eq!(shape(&back.doc), shape(&doc));
            bytes = export(&back.doc, &Options::default());
        }
        // Without headings it stays too.
        let empty = Document { blocks: vec![crate::toc::block(3), Block::text("正文")], ..Default::default() };
        let back = import(&export(&empty, &Options::default()).bytes, &ImportOptions::default()).unwrap().doc;
        assert_eq!(back.blocks.len(), 2);
        assert!(crate::toc::is_toc(&back.blocks[0]));
    }

    /// The ways a 目录 is written in other files: with a title in its control,
    /// bare across paragraphs, in one field, as styled lines.
    #[test]
    fn toc_fields_of_other_writers_become_one_block() {
        let fld = |kind: &str| format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#);
        let run = |t: &str| format!("<w:r><w:t>{t}</w:t></w:r>");
        let line = |inner: &str| format!(r#"<w:p><w:pPr><w:pStyle w:val="TOC1"/></w:pPr>{inner}</w:p>"#);
        let field = format!("{}<w:r><w:instrText> TOC \\o &quot;1-4&quot; \\h </w:instrText></w:r>{}", fld("begin"), fld("separate"));
        let page = format!("{}<w:r><w:instrText> PAGEREF _Toc1 \\h </w:instrText></w:r>{}{}{}", fld("begin"), fld("separate"), run("1"), fld("end"));
        let lines = format!("{}{}", line(&format!("{field}{}{page}", run("甲"))), line(&format!("{}{page}", run("乙"))));
        let closing = format!("<w:p>{}</w:p>", fld("end"));
        let title = r#"<w:p><w:pPr><w:pStyle w:val="TOCHeading"/><w:jc w:val="center"/></w:pPr><w:r><w:t>目　录</w:t></w:r></w:p>"#;
        let sdt = |inner: &str| format!(r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr><w:sdtContent>{inner}</w:sdtContent></w:sdt>"#);
        let simple = format!(r#"<w:p>{}<w:fldSimple w:instr=" TOC \o &quot;1-4&quot; ">{}</w:fldSimple></w:p>"#, run("前"), run("甲"));
        for (body, title, levels) in [
            (sdt(&format!("{title}{lines}{closing}")), Some("目　录"), 4),
            (format!("{title}{lines}{closing}"), Some("目　录"), 4),
            (simple, Some("前"), 4),
            (format!("{}{}", line(&run("甲\t1")), line(&run("乙\t2"))), None, 3),
        ] {
            let xml = format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>甲</w:t></w:r></w:p></w:body></w:document>"#);
            let out = import(&mk_docx(&[("word/document.xml", &xml)]), &ImportOptions::default()).unwrap();
            assert!(out.warnings.is_empty(), "{:?}", out.warnings);
            let blocks = &out.doc.blocks;
            let at = title.is_some() as usize;
            assert_eq!(blocks.len(), at + 2, "{blocks:?}");
            if let Some(t) = title { assert!(blocks[0].kind == BlockKind::Text && blocks[0].text.text == t); }
            assert_eq!(blocks[at].kind, crate::toc::block(levels).kind);
            assert_eq!(blocks[at + 1].text.text, "甲");
        }
        // 图表目录 stays the text it is; a 目录 the body can't hold is said to be lost.
        let figures = format!("<w:p>{}<w:r><w:instrText> TOC \\h \\c &quot;图&quot; </w:instrText></w:r>{}{}{}</w:p>", fld("begin"), fld("separate"), run("图 1"), fld("end"));
        let doc = |body: &str| import(&mk_docx(&[("word/document.xml", &format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#))]), &ImportOptions::default()).unwrap();
        assert_eq!(doc(&figures).doc.blocks[0].text.text, "图 1");
        let cell = format!("<w:tbl><w:tblGrid><w:gridCol w:w=\"2000\"/><w:gridCol w:w=\"2000\"/></w:tblGrid><w:tr><w:tc>{}<w:p/></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr></w:tbl>", sdt(&lines));
        assert!(doc(&cell).warnings.iter().any(|w| w.contains("目录字段未导入")));
    }

    #[test]
    fn export_no_headings_no_toc() {
        // No heading blocks → even with toc:true the TOC field is skipped.
        let mut doc = fixture_doc();
        doc.blocks.retain(|b| !matches!(b.kind, BlockKind::Heading { .. }));
        let body = {
            let bytes = export(&doc, &Options { toc: true, ..Default::default() }).bytes;
            unzip(&bytes)["word/document.xml"].clone()
        };
        assert!(!body.contains("TOC \\o"), "{body}");
        // With a heading it reappears.
        let bytes = export(&fixture_doc(), &Options { toc: true, ..Default::default() }).bytes;
        assert!(unzip(&bytes)["word/document.xml"].contains("TOC \\o"));
    }

    #[test]
    fn import_even_header_inherits_across_sections() {
        // Section 1 has the even header, section 2 doesn't: Word inherits.
        let bytes = mk_docx(&[
            ("word/settings.xml", r#"<?xml version="1.0"?><w:settings xmlns:w="x"><w:evenAndOddHeaders/></w:settings>"#),
            ("word/_rels/document.xml.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rId1" Type="x" Target="header2.xml"/>
            </Relationships>"#),
            ("word/header2.xml", r#"<?xml version="1.0"?><w:hdr xmlns:w="x"><w:p><w:r><w:t>偶数页眉</w:t></w:r></w:p></w:hdr>"#),
            ("word/document.xml", r#"<?xml version="1.0"?><w:document xmlns:w="x" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:pPr><w:sectPr><w:headerReference w:type="even" r:id="rId1"/><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:pPr><w:r><w:t>第一节</w:t></w:r></w:p>
                <w:p><w:r><w:t>第二节</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>
            </w:body></w:document>"#),
        ]);
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        assert!(out.page.even_odd);
        assert_eq!(out.page.header_even.text, "偶数页眉", "even header should inherit into the last section");
    }

    #[test]
    fn import_multi_section() {
        let bytes = mk_docx(&[
            ("word/document.xml", r#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body>
                <w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="100" w:right="100" w:bottom="100" w:left="100" w:header="850" w:footer="992"/></w:sectPr></w:pPr><w:r><w:t>第一节</w:t></w:r></w:p>
                <w:p><w:r><w:t>第二节</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="850" w:footer="992"/></w:sectPr>
            </w:body></w:document>"#),
        ]);
        let out = import(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(out.extra_sections.len(), 1);
        assert!(out.extra_sections[0].contains("w:pgSz w:w=\"12240\""));
        // Task-30: the earlier section survives as a Section block after
        // its last paragraph, carrying the parsed 12240×15840 setup.
        let sec = out.doc.blocks.iter().find(|b| matches!(b.kind, BlockKind::Section { .. })).expect("no Section block");
        let BlockKind::Section { setup, raw, .. } = &sec.kind else { unreachable!() };
        assert!(raw.contains("w:pgSz w:w=\"12240\""));
        assert!((setup.margins.top - crate::page::twips_to_px(100)).abs() < 0.1);
        // Last section wins: A4 defaults margins 1440 twips = 96px.
        assert!((out.page.margins.top - 96.).abs() < 0.1);
    }

    #[test]
    fn edited_arbitrary_sections_and_global_page_round_trip_at_twip_precision() {
        let source = mk_docx(&[("word/document.xml", r#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body>
            <w:p><w:pPr><w:sectPr><w:pgSz w:w="11907" w:h="16839"/></w:sectPr></w:pPr><w:r><w:t>First section</w:t></w:r></w:p>
            <w:p><w:r><w:t>Second section</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="10001" w:h="15002"/></w:sectPr>
        </w:body></w:document>"#)]);
        let imported = import(&source, &ImportOptions::default()).unwrap();
        assert_eq!((imported.page.sect_pr().pg_w, imported.page.sect_pr().pg_h), (10001, 15002));
        let section_id = imported.doc.blocks.iter().find(|b| matches!(b.kind, BlockKind::Section { .. })).unwrap().id;
        let mut core = crate::editor::core::Core::new(imported.doc);
        let mut section = core.section_setup(section_id).unwrap();
        assert_eq!((section.sect_pr().pg_w, section.sect_pr().pg_h), (11907, 16839));
        section.portrait = false;
        section.margins.left += 1.;
        assert!(core.set_section_page(section_id, section));
        assert!(matches!(&core.block(section_id).unwrap().kind, BlockKind::Section { raw, .. } if raw.is_empty()));

        let mut global = imported.page;
        let first = export(&core.doc, &Options { page: Some(&global), ..Default::default() });
        let round_trip = import(&first.bytes, &ImportOptions::default()).unwrap();
        assert_eq!((round_trip.page.sect_pr().pg_w, round_trip.page.sect_pr().pg_h), (10001, 15002));
        let edited = round_trip.doc.blocks.iter().find(|b| matches!(b.kind, BlockKind::Section { .. })).unwrap();
        let BlockKind::Section { setup, .. } = &edited.kind else { unreachable!() };
        assert!(!setup.portrait);
        assert_eq!((setup.sect_pr().pg_w, setup.sect_pr().pg_h), (16839, 11907));

        global = round_trip.page;
        let second = export(&round_trip.doc, &Options { page: Some(&global), ..Default::default() });
        let final_round_trip = import(&second.bytes, &ImportOptions::default()).unwrap();
        let edited = final_round_trip.doc.blocks.iter().find(|b| matches!(b.kind, BlockKind::Section { .. })).unwrap();
        let BlockKind::Section { setup, .. } = &edited.kind else { unreachable!() };
        assert_eq!((setup.sect_pr().pg_w, setup.sect_pr().pg_h), (16839, 11907));

        let invalid = mk_docx(&[("word/document.xml", r#"<w:document xmlns:w="x"><w:body><w:p/><w:sectPr><w:pgSz w:w="0" w:h="10000"/></w:sectPr></w:body></w:document>"#)]);
        assert!(import(&invalid, &ImportOptions::default()).is_err());
    }

    #[test]
    fn section_break_kind_survives_setup_edits_and_docx_round_trip() {
        let mut setup = PageSetup::default();
        setup.section_start = SectionBreak::Continuous;
        let section = Block::new(BlockKind::Section {
            setup: Box::new(setup), raw: String::new(), source_hf_refs: None,
        }, RichText::default());
        let doc = Document { blocks: vec![Block::text("before"), section, Block::text("after")], ..Default::default() };
        let source = export(&doc, &Options::default()).bytes;
        let imported = import(&source, &ImportOptions::default()).unwrap();
        let id = imported.doc.blocks.iter().find(|block| matches!(block.kind, BlockKind::Section { .. })).unwrap().id;
        let mut core = crate::editor::core::Core::new(imported.doc);
        let mut setup = core.section_setup(id).unwrap();
        setup.portrait = false;
        assert!(core.set_section_page(id, setup));
        assert_eq!(core.section_setup(id).unwrap().section_start, SectionBreak::Continuous);
        let output = export(&core.doc, &Options::default()).bytes;
        let round_trip = import(&output, &ImportOptions::default()).unwrap();
        assert!(round_trip.doc.blocks.iter().any(|block| matches!(&block.kind, BlockKind::Section { setup, .. } if setup.section_start == SectionBreak::Continuous)));
    }

    #[test]
    fn final_sectpr_type_starts_final_section_not_preceding_section() {
        let bytes = mk_docx(&[("word/document.xml", r#"<w:document xmlns:w="x"><w:body>
            <w:p><w:r><w:t>First</w:t></w:r></w:p>
            <w:p><w:pPr><w:sectPr><w:type w:val="nextPage"/><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:pPr><w:r><w:t>Second</w:t></w:r></w:p>
            <w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>
        </w:body></w:document>"#)]);
        let imported = import(&bytes, &ImportOptions::default()).unwrap();
        let section = imported.doc.blocks.iter().find_map(|block| match &block.kind {
            BlockKind::Section { setup, .. } => Some(setup), _ => None,
        }).unwrap();
        assert_eq!(section.section_start, SectionBreak::NextPage);
        assert_eq!(imported.page.section_start, SectionBreak::Continuous);
    }

    #[test]
    fn custom_middle_fixture_keeps_dimensions_after_orientation_or_page_number_edit() {
        let imported = import(&custom_middle_with_numbered_footers(), &ImportOptions::default()).unwrap();
        let global = imported.page.clone();
        let section_id = |doc: &Document, width, height| doc.blocks.iter().find_map(|block| {
            let BlockKind::Section { setup, .. } = &block.kind else { return None; };
            let sect = setup.sect_pr();
            (sect.pg_w == width && sect.pg_h == height).then_some(block.id)
        }).unwrap();

        let mut orientation = crate::editor::core::Core::new(imported.doc.clone());
        let id = section_id(&orientation.doc, 9638, 13606);
        let mut setup = orientation.section_setup(id).unwrap();
        setup.portrait = false;
        assert!(orientation.set_section_page(id, setup));
        assert!(matches!(&orientation.block(id).unwrap().kind, BlockKind::Section { raw, .. } if raw.is_empty()));
        let saved = export(&orientation.doc, &Options { page: Some(&global), ..Default::default() });
        let reopened = import(&saved.bytes, &ImportOptions::default()).unwrap();
        let section = reopened.doc.blocks.iter().find_map(|block| match &block.kind {
            BlockKind::Section { setup, .. } if !setup.portrait => Some(setup), _ => None,
        }).unwrap();
        assert_eq!((section.sect_pr().pg_w, section.sect_pr().pg_h), (13606, 9638));

        let mut page_number = crate::editor::core::Core::new(imported.doc);
        let id = section_id(&page_number.doc, 9638, 13606);
        let mut setup = page_number.section_setup(id).unwrap();
        setup.footer.page_number = false;
        assert!(page_number.set_section_page(id, setup));
        assert!(matches!(&page_number.block(id).unwrap().kind, BlockKind::Section { raw, .. } if raw.is_empty()));
        let saved = export(&page_number.doc, &Options { page: Some(&global), ..Default::default() });
        let reopened = import(&saved.bytes, &ImportOptions::default()).unwrap();
        let id = section_id(&reopened.doc, 9638, 13606);
        let setup = reopened.doc.blocks.iter().find(|block| block.id == id).and_then(|block| match &block.kind {
            BlockKind::Section { setup, .. } => Some(setup), _ => None,
        }).unwrap();
        assert_eq!((setup.sect_pr().pg_w, setup.sect_pr().pg_h), (9638, 13606));
        assert!(!setup.footer.page_number);
    }

    fn custom_middle_with_numbered_footers() -> Vec<u8> {
        let mut source = pureoffice_opc::Package::read(include_bytes!("../tests/fixtures/custom-middle-input.docx")).unwrap();
        let xml = source.text("word/document.xml").unwrap().replace("<w:sectPr>", r#"<w:sectPr><w:footerReference xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" w:type="default" r:id="numberedFooter"/>"#);
        source.put("word/document.xml", xml, None);
        source.put("word/numbered-footer.xml", r#"<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:fldSimple w:instr="PAGE"><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p></w:ftr>"#, Some("application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"));
        let mut rels = source.rels("word/document.xml");
        rels.push(pureoffice_opc::Rel { id: "numberedFooter".into(), kind: format!("{}/footer", pureoffice_opc::REL), target: "word/numbered-footer.xml".into(), external: false });
        source.set_rels("word/document.xml", &rels);
        source.write()
    }

    #[test]
    fn section_footer_page_number_off_survives_plain_and_preserving_exports() {
        let input = custom_middle_with_numbered_footers();
        let imported = import(&input, &ImportOptions::default()).unwrap();
        let source = pureoffice_opc::Package::read(&input).unwrap();
        let section_setups = |doc: &Document, global: &PageSetup| {
            let mut setups = doc.blocks.iter().filter_map(|block| match &block.kind {
                BlockKind::Section { setup, .. } => Some((**setup).clone()), _ => None,
            }).collect::<Vec<_>>();
            setups.push(global.clone());
            setups
        };
        for changed in 0..2 {
            let mut core = crate::editor::core::Core::new(imported.doc.clone());
            let ids = core.doc.blocks.iter().filter_map(|block| matches!(block.kind, BlockKind::Section { .. }).then_some(block.id)).collect::<Vec<_>>();
            let mut setup = core.section_setup(ids[changed]).unwrap();
            setup.footer.page_number = false;
            assert!(core.set_section_page(ids[changed], setup));
            let expected = section_setups(&core.doc, &imported.page);
            for source in [None, Some(&source)] {
                let saved = export_preserving(&core.doc, &Options { page: Some(&imported.page), ..Default::default() }, source, pureoffice_opc::FileKind::Docx).unwrap();
                let reopened = import(&saved.bytes, &ImportOptions::default()).unwrap();
                let actual = section_setups(&reopened.doc, &reopened.page);
                assert_eq!(actual.len(), 3);
                for (actual, expected) in actual.iter().zip(&expected) {
                    assert_eq!(actual.sect_pr(), expected.sect_pr());
                    assert_eq!(actual.header.render(1, 3), expected.header.render(1, 3));
                    assert_eq!(actual.footer, expected.footer);
                }
            }
        }
    }

    #[test]
    fn section_header_footer_parts_keep_empty_even_and_first_slots_separate() {
        let mut opening = PageSetup::default();
        opening.header.align = "center".into();
        opening.header_even.align = "center".into();
        opening.header.text = "OPEN".into();
        opening.header_even.text = "OPEN EVEN".into();
        opening.footer_even = crate::page::HeaderFooter::centered(true);
        opening.even_odd = true;
        let mut middle = opening.clone();
        middle.header = crate::page::HeaderFooter::centered(false);
        middle.footer = crate::page::HeaderFooter::centered(false);
        middle.header_even = crate::page::HeaderFooter::centered(false);
        middle.footer_even = crate::page::HeaderFooter::centered(false);
        middle.title_page = true;
        middle.header_first = Some(crate::page::HeaderFooter::centered(false));
        middle.footer_first = Some(crate::page::HeaderFooter::centered(false));
        let mut global = opening.clone();
        global.header.text = "FINAL".into();
        global.header_even.text = "FINAL EVEN".into();
        global.title_page = true;
        global.header_first = Some(crate::page::HeaderFooter::centered(false));
        global.footer_first = Some(crate::page::HeaderFooter::centered(false));
        let doc = Document { blocks: vec![
            Block::text("Opening"), Block::new(BlockKind::Section { setup: Box::new(opening.clone()), raw: String::new(), source_hf_refs: None }, Default::default()),
            Block::text("Middle"), Block::new(BlockKind::Section { setup: Box::new(middle.clone()), raw: String::new(), source_hf_refs: None }, Default::default()),
            Block::text("Final"),
        ], ..Default::default() };
        let bytes = export(&doc, &Options { page: Some(&global), ..Default::default() }).bytes;
        let package = pureoffice_opc::Package::read(&bytes).unwrap();
        let main = package.text("word/document.xml").unwrap();
        assert_eq!(main.matches("w:type=\"first\"").count(), 4);
        for rel in package.rels("word/document.xml") { if !rel.external { assert!(package.has(&rel.target), "{}", rel.target); } }
        let reopened = import(&bytes, &ImportOptions::default()).unwrap();
        let actual = reopened.doc.blocks.iter().filter_map(|block| match &block.kind { BlockKind::Section { setup, .. } => Some(setup.as_ref()), _ => None }).chain(std::iter::once(&reopened.page)).collect::<Vec<_>>();
        for (actual, expected) in actual.iter().zip([&opening, &middle, &global]) {
            assert_eq!(actual.header, expected.header);
            assert_eq!(actual.footer, expected.footer);
            assert_eq!(actual.header_even, expected.header_even);
            assert_eq!(actual.footer_even, expected.footer_even);
            assert_eq!(actual.header_first, expected.header_first);
            assert_eq!(actual.footer_first, expected.footer_first);
            assert_eq!(actual.title_page, expected.title_page);
        }
    }

    #[test]
    fn header_footer_export_retains_images_with_unicode_and_out_of_range_offsets() {
        let src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
        let mut setup=PageSetup::default();
        setup.header.text="表🙂\n次行".into();
        setup.header.images=vec![
            crate::page::HeaderFooterImage {offset:1,src:src.into(),width:None,height:None,crop:None},
            crate::page::HeaderFooterImage {offset:usize::MAX,src:src.into(),width:None,height:None,crop:None},
        ];
        let bytes=export(&Document::default(),&Options {page:Some(&setup),..Default::default()}).bytes;
        let package=pureoffice_opc::Package::read(&bytes).unwrap();
        let header=package.parts.iter().find(|(name,_)|name.starts_with("word/header")&&!name.ends_with(".rels")).map(|(_,bytes)|String::from_utf8_lossy(bytes)).unwrap();
        assert_eq!(header.matches("<a:blip").count(),2,"{header}");
        assert_eq!(package.parts.iter().filter(|(name,_)|name.starts_with("word/media/")).count(),2);
    }
}
