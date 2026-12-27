//! .docx (OOXML) → [`Document`] + [`PageSetup`]: the reverse of `docx::export`
//! (plan §4.4). Reads the zip with `zip`, the XML through the same tiny-DOM
//! shape as `docxml`, and maps pStyle/numbering/tables/drawings/fields back
//! onto the block model.

use crate::editor::styles::named_level;
use crate::model::*;
use crate::page::{HeaderFooter, Margins, MAX_PAGE_TWIPS, PageSetup, Paper, mm_to_px, px_to_mm, twips_to_px};
use anyhow::Result;
use base64::Engine as _;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;
use rustc_hash::FxHashMap;
use std::collections::HashSet;
use std::rc::Rc;

#[path = "move_import.rs"]
mod move_import;
#[path = "column_import.rs"]
mod column_import;

/// 导入 Word 设置.
#[derive(Default)]
pub struct ImportOptions<'a> {
    /// The library's root directory (Store::root_dir): embedded media is
    /// written under `<root>/assets`. None keeps embedded media in data URIs.
    pub library_root: Option<&'a std::path::Path>,
    /// Make 分栏 of the tables that are written for them. The library's editor
    /// has them side by side; pages have them as a table without lines.
    pub columns: bool,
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
    /// The package contains valid content that this importer cannot preserve.
    Unsupported(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::NotDocx => write!(f, "不是有效的 Word (.docx) 文件"),
            ImportError::Malformed(e) => write!(f, "Word 文件内容损坏: {e}"),
            ImportError::Unsupported(e) => write!(f, "Word 文档含有当前不支持且无法无损保留的内容，已拒绝导入 / Word content cannot be preserved by this importer, so import was refused: {e}"),
        }
    }
}

impl std::error::Error for ImportError {}

const REVISION_PART_MAX_BYTES: usize = 32 * 1024 * 1024;
const REVISION_TOTAL_MAX_BYTES: usize = 64 * 1024 * 1024;
const REVISION_MAX_DEPTH: usize = 128;
const REVISION_MAX_ELEMENTS: usize = 250_000;
const OFFICE_REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const STRICT_OFFICE_REL_NS: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";
const STRICT_WORD_NS: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";

#[derive(Clone, Copy)]
struct RevisionLimits {
    part_bytes: usize,
    total_bytes: usize,
    depth: usize,
    elements: usize,
}

const REVISION_LIMITS: RevisionLimits = RevisionLimits {
    part_bytes: REVISION_PART_MAX_BYTES,
    total_bytes: REVISION_TOTAL_MAX_BYTES,
    depth: REVISION_MAX_DEPTH,
    elements: REVISION_MAX_ELEMENTS,
};

#[derive(Default)]
struct RevisionStoryRefs {
    default_even: Vec<String>,
    first: Vec<String>,
}

struct RevisionAttribute {
    raw: String,
    local: String,
    namespace: String,
    value: String,
}

struct RevisionFrame {
    raw: String,
    local: String,
    namespace: String,
    is_section: bool,
    preserved_intermediate_section: bool,
    tracked_token: bool,
    rpr_seen: bool,
    rpr_properties: HashSet<String>,
}

struct RevisionWrapper {
    depth: usize,
    insert: bool,
    /// Inside a w:hyperlink.
    linked: bool,
    text_nodes: usize,
    /// How deep the picture is that the scan is in.
    drawing: Option<usize>,
}

fn revision_unsupported(part: &str, reason: &str) -> ImportError {
    ImportError::Unsupported(format!("{part}: R0 tracked-change preflight: {reason}"))
}

fn revision_namespace(result: ResolveResult<'_>, part: &str) -> Result<String, ImportError> {
    match result {
        ResolveResult::Bound(namespace) => Ok(String::from_utf8_lossy(namespace.as_ref()).into_owned()),
        ResolveResult::Unbound => Ok(String::new()),
        ResolveResult::Unknown(prefix) => Err(ImportError::Malformed(format!("{part}: undeclared XML prefix {}", String::from_utf8_lossy(&prefix)))),
    }
}

fn revision_attributes(reader: &NsReader<&[u8]>, event: &quick_xml::events::BytesStart, part: &str) -> Result<Vec<RevisionAttribute>, ImportError> {
    let mut out = Vec::new();
    for attr in event.attributes() {
        let attr = attr.map_err(|e| ImportError::Malformed(format!("{part}: XML attribute: {e}")))?;
        let raw = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
        if raw == "xmlns" || raw.starts_with("xmlns:") { continue; }
        let (resolved, local) = reader.resolve_attribute(attr.key);
        let namespace = revision_namespace(resolved, part)?;
        let value = attr.unescape_value().map_err(|e| ImportError::Malformed(format!("{part}: XML attribute value: {e}")))?.into_owned();
        out.push(RevisionAttribute { raw, local: String::from_utf8_lossy(local.as_ref()).into_owned(), namespace, value });
    }
    Ok(out)
}

fn revision_name(reader: &NsReader<&[u8]>, raw: &[u8], part: &str) -> Result<(String, String, String), ImportError> {
    let (resolved, local) = reader.resolve_element(quick_xml::name::QName(raw));
    let raw = String::from_utf8_lossy(raw).into_owned();
    Ok((raw, String::from_utf8_lossy(local.as_ref()).into_owned(), revision_namespace(resolved, part)?))
}

fn is_unmodeled_revision(namespace: &str, local: &str) -> bool {
    if namespace == WORD_NS || namespace == STRICT_WORD_NS {
        matches!(local,
            "tblPrChange" | "tblPrExChange" | "tblGridChange" |
            "trPrChange" | "tcPrChange" | "numberingChange" | "cellIns" | "cellDel" | "cellMerge" |
            "moveFrom" | "moveTo" | "moveFromRangeStart" | "moveFromRangeEnd" | "moveToRangeStart" | "moveToRangeEnd" |
            "delInstrText" |
            "customXmlInsRangeStart" | "customXmlInsRangeEnd" | "customXmlDelRangeStart" | "customXmlDelRangeEnd" |
            "customXmlMoveFromRangeStart" | "customXmlMoveFromRangeEnd" | "customXmlMoveToRangeStart" | "customXmlMoveToRangeEnd")
            || local.starts_with("customXml") && (local.ends_with("RangeStart") || local.ends_with("RangeEnd"))
    } else if namespace == W14_NS {
        local.to_ascii_lowercase().contains("conflict")
    } else {
        false
    }
}

fn is_revision_element(namespace: &str, local: &str) -> bool {
    (namespace == WORD_NS || namespace == STRICT_WORD_NS) && matches!(local, "ins" | "del") || is_unmodeled_revision(namespace, local)
}

fn is_wordprocessing_namespace(namespace: &str) -> bool {
    namespace == WORD_NS || namespace == STRICT_WORD_NS
}

/// `path` is that of `end` in the body, or in a cell of a table there, however deep.
fn in_body_or_cell(path: &[&str], end: &[&str]) -> bool {
    let Some(mut rest) = path.strip_prefix(&["w:document", "w:body"]) else { return false };
    while let Some(inner) = rest.strip_prefix(&["w:tbl", "w:tr", "w:tc"]) { rest = inner; }
    rest == end
}

fn supported_revision_path(stack: &[RevisionFrame]) -> bool {
    let path: Vec<&str> = stack.iter().map(|frame| frame.raw.as_str()).collect();
    in_body_or_cell(&path, &["w:p"]) && stack.iter().all(|frame| frame.namespace == WORD_NS)
}

fn supported_row_revision_path(stack: &[RevisionFrame]) -> bool {
    let path: Vec<&str> = stack.iter().map(|frame| frame.raw.as_str()).collect();
    in_body_or_cell(&path, &["w:tbl", "w:tr", "w:trPr"]) && stack.iter().all(|frame| frame.namespace == WORD_NS)
}

fn check_revision_wrapper_attributes(attrs: &[RevisionAttribute], part: &str) -> Result<(), ImportError> {
    let mut seen = HashSet::new();
    for attr in attrs {
        if attr.raw == "xmlns" || attr.raw.starts_with("xmlns:") { continue; }
        let valid = matches!(attr.raw.as_str(), "w:id" | "w:author" | "w:date")
            && attr.namespace == WORD_NS
            && matches!(attr.local.as_str(), "id" | "author" | "date");
        if !valid || !seen.insert(attr.raw.as_str()) {
            return Err(revision_unsupported(part, "tracked wrapper attributes are not consumed losslessly"));
        }
    }
    Ok(())
}

fn check_property_revision(stack: &[RevisionFrame], frame: &RevisionFrame, attrs: &[RevisionAttribute], part: &str) -> Result<(), ImportError> {
    let fail = || revision_unsupported(part, "property revision is outside a canonical paragraph/run or contains unsupported history");
    let is_change = matches!(frame.local.as_str(), "rPrChange" | "pPrChange")
        && (is_wordprocessing_namespace(&frame.namespace) || frame.raw == format!("w:{}", frame.local));
    let Some(index) = stack.iter().rposition(|ancestor| matches!(ancestor.local.as_str(), "rPrChange" | "pPrChange")) else {
        if !is_change { return Ok(()); }
        let expected_parent = if frame.local == "rPrChange" { "rPr" } else { "pPr" };
        let parent_ok = stack.last().is_some_and(|p| p.local == expected_parent && p.namespace == WORD_NS);
        let path: Vec<&str> = stack.iter().map(|p| p.raw.as_str()).collect();
        // The base text of a 拼音指南 is runs of its own.
        let mut run_path = path.clone();
        if path.ends_with(&["w:r", "w:ruby", "w:rubyBase", "w:r", "w:rPr"]) { run_path.drain(path.len() - 4..path.len() - 1); }
        let path_ok = if frame.local == "rPrChange" { in_body_or_cell(&run_path, &["w:p", "w:r", "w:rPr"]) } else { in_body_or_cell(&path, &["w:p", "w:pPr"]) };
        if frame.raw != format!("w:{}", frame.local) || frame.namespace != WORD_NS || !parent_ok || !path_ok { return Err(fail()); }
        let mut seen_attrs = HashSet::new();
        for a in attrs {
            if a.raw == "xmlns" || a.raw.starts_with("xmlns:") { continue; }
            if a.raw != format!("w:{}", a.local) || a.namespace != WORD_NS || !matches!(a.local.as_str(), "id" | "author" | "date") || !seen_attrs.insert(a.raw.as_str()) { return Err(fail()); }
        }
        return Ok(());
    };
    let relative = stack.len() - index;
    let expected = if stack[index].local == "rPrChange" { "rPr" } else { "pPr" };
    if frame.raw != format!("w:{}", frame.local) || frame.namespace != WORD_NS { return Err(fail()); }
    if relative == 1 {
        if frame.local != expected || attrs.iter().any(|a| a.raw != "xmlns" && !a.raw.starts_with("xmlns:")) { return Err(fail()); }
    } else if relative == 2 {
        let allowed = if expected == "rPr" { matches!(frame.local.as_str(), "b" | "bCs" | "i" | "iCs" | "u" | "strike" | "rFonts" | "shd" | "color" | "sz" | "szCs" | "vertAlign" | "spacing" | "eastAsianLayout") }
            else { matches!(frame.local.as_str(), "shd" | "jc" | "ind" | "spacing") };
        if stack.last().is_none_or(|p| p.local != expected) || !allowed { return Err(fail()); }
        let allowed_attrs: &[&str] = match frame.local.as_str() {
            "spacing" if expected == "rPr" => &["val"], "eastAsianLayout" => &["id", "combine"],
            "rFonts" => &["ascii", "hAnsi", "eastAsia"], "b" | "bCs" | "i" | "iCs" | "u" | "strike" | "color" | "sz" | "szCs" | "vertAlign" | "jc" => &["val"],
            "shd" => &["val", "fill"], "ind" => &["left", "right", "firstLine"], "spacing" => &["before", "after", "line", "lineRule"], _ => &[],
        };
        let mut seen_attrs = HashSet::new();
        for a in attrs {
            if a.raw == "xmlns" || a.raw.starts_with("xmlns:") { continue; }
            if a.raw != format!("w:{}", a.local) || a.namespace != WORD_NS || !allowed_attrs.contains(&a.local.as_str()) || !seen_attrs.insert(a.raw.as_str()) { return Err(fail()); }
        }
    } else { return Err(fail()); }
    Ok(())
}

fn check_run_property_attributes(attrs: &[RevisionAttribute], local: &str, part: &str) -> Result<(), ImportError> {
    let consumed: &[&str] = match local {
        "b" | "bCs" | "i" | "iCs" | "u" | "strike" | "dstrike" | "color" | "sz" | "szCs" | "vertAlign" | "highlight" | "spacing" => &["val"],
        "eastAsianLayout" => &["combine"],
        "rFonts" => &["ascii", "eastAsia"],
        "shd" => &["fill"],
        _ => &[],
    };
    for attr in attrs {
        if attr.raw == "xmlns" || attr.raw.starts_with("xmlns:") { continue; }
        let canonical = format!("w:{}", attr.local);
        if consumed.contains(&attr.local.as_str())
            && (is_wordprocessing_namespace(&attr.namespace) || attr.raw == canonical)
            && (attr.namespace != WORD_NS || attr.raw != canonical)
        {
            return Err(revision_unsupported(part, "run-property attribute uses a name the importer does not consume"));
        }
    }
    Ok(())
}

fn unsupported_revision_context(part: &str, stack: &[RevisionFrame], fallback: &str) -> ImportError {
    if stack.iter().any(|frame| (frame.namespace == WORD_NS && frame.local == "txbxContent") || (frame.namespace == WPS_NS && frame.local == "txbx")) {
        revision_unsupported(part, "text-box revisions, including WordArt (艺术字), are unsupported")
    } else {
        revision_unsupported(part, fallback)
    }
}

fn check_tracked_descendant(stack: &mut [RevisionFrame], frame: &RevisionFrame, attrs: &[RevisionAttribute], wrapper: &mut RevisionWrapper, part: &str, empty: bool) -> Result<bool, ImportError> {
    if wrapper.drawing.is_some() {
        return if matches!(frame.local.as_str(), "txbx" | "txbxContent") { Err(unsupported_revision_context(part, stack, "text-box revisions, including WordArt (艺术字), are unsupported")) } else { Ok(false) };
    }
    if frame.namespace != WORD_NS || frame.raw != format!("w:{}", frame.local) {
        return Err(revision_unsupported(part, "tracked content uses a namespace alias or rebound name"));
    }
    let relative = stack.len().saturating_sub(wrapper.depth);
    let mut tracked_token = false;
    match relative {
        0 if frame.local == "r" => {}
        1 if stack.last().is_some_and(|parent| parent.raw == "w:r") && frame.local == "rPr" => {
            let run = stack.last_mut().unwrap();
            if run.rpr_seen { return Err(revision_unsupported(part, "duplicate w:rPr in tracked run")); }
            run.rpr_seen = true;
        }
        1 if stack.last().is_some_and(|parent| parent.raw == "w:r") && frame.local == "t" && wrapper.insert => {}
        1 if stack.last().is_some_and(|parent| parent.raw == "w:r") && frame.local == "delText" && !wrapper.insert => {}
        // A picture is new, or deleted, as a block; `validate_revision_paragraph` sees that it is one.
        1 if stack.last().is_some_and(|parent| parent.raw == "w:r") && frame.local == "drawing" && !empty => {
            wrapper.text_nodes += 1;
            wrapper.drawing = Some(stack.len() + 1);
        }
        // A 域's parts; which fields may be tracked, `FieldRevisionPreflight` decides.
        1 if stack.last().is_some_and(|parent| parent.raw == "w:r") && frame.local == if wrapper.insert { "instrText" } else { "delInstrText" } => {}
        1 if stack.last().is_some_and(|parent| parent.raw == "w:r") && frame.local == "fldChar" => {
            let mut kinds = attrs.iter().filter(|attr| attr.raw != "xmlns" && !attr.raw.starts_with("xmlns:"));
            let kind = kinds.next().is_some_and(|attr| attr.raw == "w:fldCharType" && attr.namespace == WORD_NS && matches!(attr.value.as_str(), "begin" | "separate" | "end"));
            if !kind || kinds.next().is_some() { return Err(revision_unsupported(part, "tracked field character attributes are not consumed losslessly")); }
            if empty { wrapper.text_nodes += 1; }
            tracked_token = true;
        }
        // 拼音指南: the reading and the base text, each in runs.
        _ if tracked_ruby_part(&stack[wrapper.depth..], &frame.local, wrapper.insert) => {
            if frame.local == "rPr" {
                let run = stack.last_mut().unwrap();
                if run.rpr_seen { return Err(revision_unsupported(part, "duplicate w:rPr in tracked run")); }
                run.rpr_seen = true;
            }
        }
        1 if stack.last().is_some_and(|parent| parent.raw == "w:r") && matches!(frame.local.as_str(), "tab" | "br") => {
            if frame.local == "tab" {
                if attrs.iter().any(|attr| attr.raw != "xmlns" && !attr.raw.starts_with("xmlns:")) {
                    return Err(revision_unsupported(part, "tracked tab has unsupported attributes"));
                }
            } else {
                let mut seen_type = false;
                for attr in attrs.iter().filter(|attr| attr.raw != "xmlns" && !attr.raw.starts_with("xmlns:")) {
                    if attr.raw != "w:type" || attr.namespace != WORD_NS || attr.local != "type" || !matches!(attr.value.as_str(), "textWrapping" | "page") || seen_type {
                        return Err(revision_unsupported(part, "tracked break attributes are not consumed losslessly"));
                    }
                    seen_type = true;
                }
            }
            if empty { wrapper.text_nodes += 1; }
            tracked_token = true;
        }
        // How a link looks, which the model has from the link itself.
        2 if wrapper.linked && stack.last().is_some_and(|parent| parent.raw == "w:rPr") && frame.local == "rStyle" && attrs.iter().all(|attr| attr.raw == "w:val" && attr.value == "Hyperlink") => {}
        2 | 5 if stack.last().is_some_and(|parent| parent.raw == "w:rPr") && matches!(frame.local.as_str(), "b" | "bCs" | "i" | "iCs" | "u" | "strike" | "dstrike" | "rFonts" | "shd" | "color" | "sz" | "szCs" | "vertAlign" | "highlight" | "spacing" | "eastAsianLayout") => {
            let properties = &mut stack.last_mut().unwrap().rpr_properties;
            if !properties.insert(frame.local.clone()) { return Err(revision_unsupported(part, "duplicate run property in tracked run")); }
            check_run_property_attributes(attrs, &frame.local, part)?;
        }
        _ => return Err(revision_unsupported(part, "tracked wrapper contains non-text or unsupported inline content")),
    }
    Ok(tracked_token)
}

/// `local` belongs at `path` (below the wrapper) in an inserted or deleted `w:ruby`.
fn tracked_ruby_part(path: &[RevisionFrame], local: &str, insert: bool) -> bool {
    let path: Vec<&str> = path.iter().map(|frame| frame.local.as_str()).collect();
    match path.as_slice() {
        ["r"] => local == "ruby",
        ["r", "ruby"] => matches!(local, "rubyPr" | "rt" | "rubyBase"),
        ["r", "ruby", "rubyPr"] => matches!(local, "rubyAlign" | "hps" | "hpsRaise" | "hpsBaseText" | "lid"),
        ["r", "ruby", "rt" | "rubyBase"] => local == "r",
        ["r", "ruby", "rt" | "rubyBase", "r"] => local == "rPr" || local == if insert { "t" } else { "delText" },
        _ => false,
    }
}

fn capture_revision_story_ref(frame: &RevisionFrame, attrs: &[RevisionAttribute], stack: &[RevisionFrame], refs: &mut RevisionStoryRefs) {
    let is_header_footer = matches!(frame.local.as_str(), "headerReference" | "footerReference")
        && (is_wordprocessing_namespace(&frame.namespace) || frame.raw == format!("w:{}", frame.local));
    let in_section = stack.last().is_some_and(|parent| parent.is_section);
    if !is_header_footer || !in_section { return; }
    let kinds: Vec<_> = attrs.iter().filter(|attr| attr.local == "type" && (is_wordprocessing_namespace(&attr.namespace) || attr.raw == "w:type")).collect();
    let ids: Vec<_> = attrs.iter().filter(|attr| attr.local == "id" && (matches!(attr.namespace.as_str(), OFFICE_REL_NS | STRICT_OFFICE_REL_NS) || attr.raw == "r:id")).collect();
    let section = stack.last().unwrap();
    for kind in kinds {
        if !matches!(kind.value.as_str(), "default" | "even" | "first") { continue; }
        for id in &ids {
            let target = &id.value;
            if kind.value == "first" {
                if !section.preserved_intermediate_section && !refs.first.contains(target) { refs.first.push(target.clone()); }
            } else if !refs.default_even.contains(target) {
                refs.default_even.push(target.clone());
            }
        }
    }
}

fn scan_revision_element(reader: &NsReader<&[u8]>, event: &quick_xml::events::BytesStart, part: &str, is_main: bool, limits: RevisionLimits, elements: &mut usize, main_bodies: &mut usize, stack: &mut Vec<RevisionFrame>, wrapper: &mut Option<RevisionWrapper>, refs: &mut RevisionStoryRefs, empty: bool) -> Result<(), ImportError> {
    *elements += 1;
    let depth = stack.len() + 1;
    if *elements > limits.elements { return Err(revision_unsupported(part, "XML element-count budget exceeded")); }
    if depth > limits.depth { return Err(revision_unsupported(part, "XML depth budget exceeded")); }
    let (raw, local, namespace) = revision_name(reader, event.name().as_ref(), part)?;
    if is_main && local == "body" && (is_wordprocessing_namespace(&namespace) || raw == "w:body")
        && stack.len() == 1
        && stack.last().is_some_and(|parent| parent.local == "document" && (is_wordprocessing_namespace(&parent.namespace) || parent.raw == "w:document"))
    {
        *main_bodies += 1;
        if *main_bodies > 1 { return Err(ImportError::Malformed(format!("{part}: multiple main document body elements"))); }
    }
    let is_section = (is_wordprocessing_namespace(&namespace) && local == "sectPr") || raw == "w:sectPr";
    let preserved_intermediate_section = raw == "w:sectPr" && stack.len() == 4
        && stack.iter().map(|frame| frame.raw.as_str()).eq(["w:document", "w:body", "w:p", "w:pPr"]);
    let mut frame = RevisionFrame { raw, local, namespace, is_section, preserved_intermediate_section, tracked_token: false, rpr_seen: false, rpr_properties: HashSet::new() };
    let attrs = revision_attributes(reader, event, part)?;
    if matches!(frame.local.as_str(), "rPrChange" | "pPrChange")
        && (is_wordprocessing_namespace(&frame.namespace) || frame.raw == format!("w:{}", frame.local)) && empty
    {
        return Err(revision_unsupported(part, "property revision has no previous property set"));
    }
    check_property_revision(stack, &frame, &attrs, part)?;
    if frame.local == "sectPrChange" && (is_wordprocessing_namespace(&frame.namespace) || frame.raw == "w:sectPrChange") {
        if !is_main || empty || frame.raw != "w:sectPrChange" || frame.namespace != WORD_NS
            || !stack.iter().map(|frame| frame.raw.as_str()).eq(["w:document", "w:body", "w:p", "w:pPr", "w:sectPr"])
            || stack.iter().any(|frame| frame.namespace != WORD_NS)
        { return Err(revision_unsupported(part, "section history requires a canonical main-body paragraph section")); }
        check_revision_wrapper_attributes(&attrs, part)?;
    }
    if is_main { capture_revision_story_ref(&frame, &attrs, stack, refs); }
    if matches!(frame.raw.as_str(), "w:ins" | "w:del") && frame.namespace == STRICT_WORD_NS {
        return Err(revision_unsupported(part, "strict OOXML tracked revisions are unsupported by the current importer"));
    }
    if matches!(frame.raw.as_str(), "w:ins" | "w:del") && frame.namespace != WORD_NS {
        return Err(revision_unsupported(part, "canonical tracked-wrapper name is rebound to a different namespace"));
    }
    if frame.namespace == WORD_NS && matches!(frame.raw.as_str(), "w:cellIns" | "w:cellDel" | "w:tblGridChange") {
        let cell = frame.raw != "w:tblGridChange";
        let expected: &[&str] = if cell { &["w:document", "w:body", "w:tbl", "w:tr", "w:tc", "w:tcPr"] } else { &["w:document", "w:body", "w:tbl", "w:tblGrid"] };
        if !is_main || empty != cell || !stack.iter().map(|frame| frame.raw.as_str()).eq(expected.iter().copied()) || stack.iter().any(|frame| frame.namespace != WORD_NS) { return Err(revision_unsupported(part, "column revision outside a canonical top-level table")); }
        if cell { check_revision_wrapper_attributes(&attrs, part)?; }
        if !empty { stack.push(frame); }
        return Ok(());
    }
    let deleted_code = frame.local == "delInstrText" && wrapper.as_ref().is_some_and(|active| !active.insert);
    if is_unmodeled_revision(&frame.namespace, &frame.local) && !deleted_code {
        return Err(revision_unsupported(part, "unmodeled formatting or structural revision"));
    }
    if is_revision_element(&frame.namespace, &frame.local) && !deleted_code {
        let row_marker = matches!(frame.raw.as_str(), "w:ins" | "w:del") && supported_row_revision_path(stack);
        if row_marker {
            if !is_main || !empty { return Err(revision_unsupported(part, "table row marker is not a canonical empty main-body trPr child")); }
            check_revision_wrapper_attributes(&attrs, part)?;
            return Ok(());
        }
        let paragraph_mark = matches!(frame.local.as_str(), "ins" | "del") && stack.len() >= 5
            && stack[stack.len() - 2].raw == "w:pPr" && stack[stack.len() - 1].raw == "w:rPr"
            && supported_revision_path(&stack[..stack.len() - 2]);
        if paragraph_mark {
            if frame.raw != format!("w:{}", frame.local) || frame.namespace != WORD_NS || !empty { return Err(revision_unsupported(part, "paragraph-mark revision marker is not canonical and empty")); }
            check_revision_wrapper_attributes(&attrs, part)?;
            return Ok(());
        }
        if !is_main { return Err(unsupported_revision_context(part, stack, "tracked text outside the supported main-document body")); }
        // Text of a link is revised inside its w:hyperlink.
        let linked = stack.last().is_some_and(|parent| parent.raw == "w:hyperlink" && parent.namespace == WORD_NS);
        if frame.raw != format!("w:{}", frame.local) || !supported_revision_path(&stack[..stack.len() - usize::from(linked)]) {
            return Err(unsupported_revision_context(part, stack, "tracked wrapper is outside a canonical body paragraph or table-cell paragraph"));
        }
        if wrapper.is_some() { return Err(revision_unsupported(part, "nested tracked wrappers are not supported")); }
        check_revision_wrapper_attributes(&attrs, part)?;
        if empty { return Err(revision_unsupported(part, "empty tracked wrapper has no text")); }
        *wrapper = Some(RevisionWrapper { depth, insert: frame.local == "ins", linked, text_nodes: 0, drawing: None });
    } else if let Some(active) = wrapper.as_mut() {
        frame.tracked_token = check_tracked_descendant(stack, &frame, &attrs, active, part, empty)?;
    }
    if stack.last().is_some_and(|parent| (parent.local == "rPrChange" && frame.local == "rPr") || (parent.local == "pPrChange" && frame.local == "pPr")) {
        let parent = stack.last_mut().unwrap();
        if parent.rpr_seen { return Err(revision_unsupported(part, "property revision has duplicate previous property sets")); }
        parent.rpr_seen = true;
    }
    if frame.local == "delText" && frame.namespace == WORD_NS && wrapper.is_none() {
        return Err(unsupported_revision_context(part, stack, "orphan deleted text is not supported"));
    }
    if frame.raw == "w:delText" && frame.namespace != WORD_NS {
        return Err(unsupported_revision_context(part, stack, "canonical deleted-text name is rebound to a different namespace"));
    }
    if !empty {
        stack.push(frame);
    } else if wrapper.as_ref().is_some_and(|active| active.depth == depth) {
        return Err(revision_unsupported(part, "empty tracked wrapper has no text"));
    }
    Ok(())
}

fn scan_revision_part(xml: &str, part: &str, is_main: bool, limits: RevisionLimits, total: &mut usize) -> Result<RevisionStoryRefs, ImportError> {
    if xml.len() > limits.part_bytes { return Err(revision_unsupported(part, "XML part exceeds the byte budget")); }
    *total = total.checked_add(xml.len()).ok_or_else(|| revision_unsupported(part, "aggregate XML byte budget overflow"))?;
    if *total > limits.total_bytes { return Err(revision_unsupported(part, "aggregate XML byte budget exceeded")); }
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut stack = Vec::<RevisionFrame>::new();
    let mut wrapper: Option<RevisionWrapper> = None;
    let mut refs = RevisionStoryRefs::default();
    let mut elements = 0usize;
    let mut main_bodies = 0usize;
    let mut roots = 0usize;
    loop {
        let event = reader.read_event().map_err(|e| ImportError::Malformed(format!("{part}: XML: {e}")))?;
        match event {
            Event::Start(event) => {
                if stack.is_empty() {
                    roots += 1;
                    if roots > 1 { return Err(ImportError::Malformed(format!("{part}: multiple XML root elements"))); }
                }
                scan_revision_element(&reader, &event, part, is_main, limits, &mut elements, &mut main_bodies, &mut stack, &mut wrapper, &mut refs, false)?;
            }
            Event::Empty(event) => {
                if stack.is_empty() {
                    roots += 1;
                    if roots > 1 { return Err(ImportError::Malformed(format!("{part}: multiple XML root elements"))); }
                }
                scan_revision_element(&reader, &event, part, is_main, limits, &mut elements, &mut main_bodies, &mut stack, &mut wrapper, &mut refs, true)?;
            }
            Event::End(event) => {
                let raw = String::from_utf8_lossy(event.name().as_ref()).into_owned();
                if stack.last().is_none_or(|frame| frame.raw != raw) { return Err(ImportError::Malformed(format!("{part}: mismatched XML closing tag {raw}"))); }
                if stack.last().is_some_and(|frame| matches!(frame.local.as_str(), "rPrChange" | "pPrChange") && !frame.rpr_seen) {
                    return Err(revision_unsupported(part, "property revision has no previous property set"));
                }
                if stack.last().is_some_and(|frame| frame.tracked_token) && let Some(active) = wrapper.as_mut() { active.text_nodes += 1; }
                if let Some(active) = wrapper.as_mut() { active.drawing.take_if(|depth| *depth == stack.len()); }
                if wrapper.as_ref().is_some_and(|active| active.depth == stack.len()) {
                    if wrapper.as_ref().is_some_and(|active| active.text_nodes == 0) { return Err(revision_unsupported(part, "tracked wrapper has no text node")); }
                    wrapper = None;
                }
                stack.pop();
            }
            Event::Text(text) => {
                if wrapper.is_some() && stack.last().is_some_and(|frame| frame.tracked_token) {
                    return Err(revision_unsupported(part, "tracked tab or break element has text content"));
                }
                let text = text.unescape().map_err(|e| ImportError::Malformed(format!("{part}: XML text: {e}")))?;
                if stack.is_empty() && !text.trim().is_empty() { return Err(ImportError::Malformed(format!("{part}: non-whitespace text outside the XML root"))); }
                if let Some(active) = wrapper.as_mut().filter(|active| active.drawing.is_none()) {
                    if stack.last().is_some_and(|frame| frame.namespace == WORD_NS && matches!(frame.raw.as_str(), "w:t" | "w:delText" | "w:instrText" | "w:delInstrText")) {
                        if !text.is_empty() { active.text_nodes += 1; }
                    } else if !text.trim().is_empty() {
                        return Err(revision_unsupported(part, "tracked wrapper contains text outside w:t or w:delText"));
                    }
                }
            }
            Event::CData(text) => {
                if stack.is_empty() { return Err(ImportError::Malformed(format!("{part}: CDATA outside the XML root"))); }
                if wrapper.is_some() && stack.last().is_some_and(|frame| frame.tracked_token) {
                    return Err(revision_unsupported(part, "tracked tab or break element has CDATA content"));
                }
                if let Some(active) = wrapper.as_mut().filter(|active| active.drawing.is_none()) {
                    if stack.last().is_some_and(|frame| frame.namespace == WORD_NS && matches!(frame.raw.as_str(), "w:t" | "w:delText" | "w:instrText" | "w:delInstrText")) {
                        if !text.into_inner().is_empty() { active.text_nodes += 1; }
                    } else {
                        return Err(revision_unsupported(part, "tracked wrapper contains CDATA outside a text node"));
                    }
                }
            }
            Event::Comment(_) | Event::PI(_) => {
                if wrapper.is_some() && stack.last().is_some_and(|frame| frame.tracked_token) {
                    return Err(revision_unsupported(part, "tracked tab or break element has internal content"));
                }
            }
            Event::DocType(_) => {}
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() || wrapper.is_some() { return Err(ImportError::Malformed(format!("{part}: unclosed XML elements"))); }
    if roots != 1 { return Err(ImportError::Malformed(format!("{part}: expected exactly one XML root element"))); }
    if is_main { column_import::validate_document(xml)?; }
    Ok(refs)
}

fn preflight_revisions(z: &pureoffice_opc::Package, main: &str, main_xml: &str) -> Result<(), ImportError> {
    preflight_revisions_with_limits(z, main, main_xml, REVISION_LIMITS)
}

fn preflight_revisions_with_limits(z: &pureoffice_opc::Package, main: &str, main_xml: &str, limits: RevisionLimits) -> Result<(), ImportError> {
    let mut total = 0usize;
    let refs = scan_revision_part(main_xml, main, true, limits, &mut total)?;
    let relationships = z.rels(main);
    let mut scanned = HashSet::from([main.to_string()]);
    for (kind, fallback) in [("styles", "word/styles.xml"), ("numbering", "word/numbering.xml"), ("comments", "word/comments.xml"), ("footnotes", "word/footnotes.xml"), ("endnotes", "word/endnotes.xml"), ("settings", "word/settings.xml")] {
        let part = relationships.iter().find(|rel| rel.short_kind() == kind).map(|rel| rel.target.as_str()).unwrap_or(fallback);
        if scanned.insert(part.to_string()) && let Some(xml) = z.text(part) {
            scan_revision_part(&xml, part, false, limits, &mut total)?;
        }
    }
    for id in refs.default_even.iter().chain(refs.first.iter()) {
        if let Some(part) = header_footer_target(&relationships, id)
            && scanned.insert(part.to_string())
            && let Some(xml) = z.text(part)
        {
            scan_revision_part(&xml, part, false, limits, &mut total)?;
        }
    }
    Ok(())
}

fn has_tracked_revision(el: &El) -> bool {
    el.namespace_uri == WORD_NS && matches!(el.name.as_str(), "w:ins" | "w:del" | "w:rPrChange" | "w:pPrChange")
        || el.children.iter().filter_map(Node::el).any(has_tracked_revision)
}

fn has_tracked_text_revision(el: &El, in_properties: bool) -> bool {
    let in_properties = in_properties || matches!(el.name.as_str(), "w:pPr" | "w:rPr");
    (el.namespace_uri == WORD_NS && matches!(el.name.as_str(), "w:ins" | "w:del") && !in_properties)
        || el.children.iter().filter_map(Node::el).any(|child| has_tracked_text_revision(child, in_properties))
}

#[cfg(test)]
fn revision_paragraph_text(el: &El) -> String {
    fn collect(el: &El, out: &mut String) {
        if matches!(el.name.as_str(), "w:t" | "w:delText") {
            out.push_str(&el.text_all());
        } else {
            for child in &el.children {
                if let Node::El(child) = child { collect(child, out); }
            }
        }
    }
    let mut text = String::new();
    collect(el, &mut text);
    text
}

#[derive(Default)]
struct FieldNamespaceFrame {
    parent: Option<Rc<FieldNamespaceFrame>>,
    bindings: FxHashMap<String, String>,
}

#[derive(Clone, Default)]
struct FieldNamespaceScope(Rc<FieldNamespaceFrame>);

impl FieldNamespaceScope {
    fn nested(&self, el: &El) -> Self {
        let mut bindings = FxHashMap::default();
        for (name, value) in &el.attrs {
            if name == "xmlns" {
                bindings.insert(String::new(), value.clone());
            } else if let Some(prefix) = name.strip_prefix("xmlns:") {
                bindings.insert(prefix.to_string(), value.clone());
            }
        }
        if bindings.is_empty() { return self.clone(); }
        Self(Rc::new(FieldNamespaceFrame { parent: Some(Rc::clone(&self.0)), bindings }))
    }

    fn namespace_for_prefix(&self, prefix: &str) -> Option<&str> {
        let mut frame = Some(self.0.as_ref());
        while let Some(current) = frame {
            if let Some(namespace) = current.bindings.get(prefix) { return Some(namespace.as_str()); }
            frame = current.parent.as_deref();
        }
        None
    }

    fn expanded_attribute<'a>(&'a self, raw: &'a str) -> Option<(&'a str, &'a str)> {
        match raw.split_once(':') {
            Some((prefix, local)) => self.namespace_for_prefix(prefix).map(|namespace| (namespace, local)),
            None => Some(("", raw)),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ComplexFieldPhase { Instruction, Result, Unknown }

/// A complex field the preflight is inside of.
struct OpenField {
    phase: ComplexFieldPhase,
    instr: String,
    /// All of it so far is in this paragraph, in the markup the importer reads.
    read: bool,
    /// Tracked text, or a tracked part of the field itself, is in it.
    tracked: bool,
}

#[derive(Clone, Copy)]
enum ComplexFieldChar { Begin, Separate, End, Unknown }

fn complex_field_char(el: &El, scope: &FieldNamespaceScope) -> ComplexFieldChar {
    let mut value = None;
    for (raw, candidate) in &el.attrs {
        if scope.expanded_attribute(raw).is_some_and(|(namespace, local)| local == "fldCharType" && is_wordprocessing_namespace(namespace)) {
            if value.is_some() { return ComplexFieldChar::Unknown; }
            value = Some(candidate.as_str());
        }
    }
    match value {
        Some("begin") => ComplexFieldChar::Begin,
        Some("separate") => ComplexFieldChar::Separate,
        Some("end") => ComplexFieldChar::End,
        _ => ComplexFieldChar::Unknown,
    }
}

fn is_complex_field_element(el: &El) -> bool {
    is_wordprocessing_namespace(&el.namespace_uri) && el.name.rsplit(':').next() == Some("fldChar")
}

fn is_tracked_revision_wrapper(el: &El) -> bool {
    is_wordprocessing_namespace(&el.namespace_uri)
        && matches!(el.name.rsplit(':').next(), Some("ins" | "del"))
}

fn find_descendant_with_scope<'a>(el: &'a El, name: &str, parent: &FieldNamespaceScope) -> Option<(&'a El, FieldNamespaceScope)> {
    let scope = parent.nested(el);
    for child in el.children.iter().filter_map(Node::el) {
        if child.name == name {
            return Some((child, scope.nested(child)));
        }
        if let Some(found) = find_descendant_with_scope(child, name, &scope) {
            return Some(found);
        }
    }
    None
}

struct FieldRevisionPreflight<'a> {
    part: &'a str,
    fields: Vec<OpenField>,
    in_revision: bool,
    /// How many tables it is in.
    tables: usize,
}

/// Tracked text may be in a 域 the model keeps (its runs carry the code, its
/// result can be partly revised) when the field stays in one paragraph and
/// holds no other field.
impl FieldRevisionPreflight<'_> {
    fn unsupported(&self) -> ImportError {
        revision_unsupported(self.part, "tracked text occurs inside a complex field whose association is not preserved")
    }

    fn field_char(&mut self, el: &El, scope: &FieldNamespaceScope, fields: &mut Vec<OpenField>, consumer_active: &mut bool, consumer_path: bool) -> Result<(), ImportError> {
        let was_active = *consumer_active;
        if consumer_path && el.name == "w:fldChar" {
            match el.attr("w:fldCharType") {
                Some("begin") if !*consumer_active => *consumer_active = true,
                Some("end") if *consumer_active => *consumer_active = false,
                _ => {}
            }
        }
        if !is_complex_field_element(el) { return Ok(()); }
        let read = consumer_path && el.name == "w:fldChar" && el.attr("w:fldCharType").is_some();
        let tracked = self.in_revision;
        match complex_field_char(el, scope) {
            kind @ (ComplexFieldChar::Begin | ComplexFieldChar::Unknown) => {
                if tracked && (was_active || !fields.is_empty()) || fields.iter().any(|field| field.tracked) { return Err(self.unsupported()); }
                let phase = if matches!(kind, ComplexFieldChar::Begin) { ComplexFieldPhase::Instruction } else { ComplexFieldPhase::Unknown };
                fields.push(OpenField { phase, instr: String::new(), read, tracked });
            }
            ComplexFieldChar::Separate => match fields.last_mut() {
                Some(field) => { field.phase = ComplexFieldPhase::Result; field.read &= read; field.tracked |= tracked; }
                None if tracked => return Err(self.unsupported()),
                None => {}
            },
            ComplexFieldChar::End => match fields.pop() {
                Some(field) => if (field.tracked || tracked) && !(field.read && read && was_active && matches!(field_op(&field.instr), FieldOp::Field | FieldOp::Enclose(..))) { return Err(self.unsupported()); },
                None if tracked => return Err(self.unsupported()),
                None => {}
            },
        }
        Ok(())
    }

    fn paragraph(&mut self, p: &El, parent: &FieldNamespaceScope) -> Result<(), ImportError> {
        let scope = parent.nested(p);
        let mut consumer_active = false;
        let mut fields = std::mem::take(&mut self.fields);
        self.inline_nodes(&p.children, &scope, &mut fields, false, &mut consumer_active, true)?;
        // What is still open goes on in the next paragraph, which the model can't follow.
        if fields.iter().any(|field| field.tracked) { return Err(self.unsupported()); }
        fields.iter_mut().for_each(|field| field.read = false);
        self.fields = fields;
        Ok(())
    }

    fn inline_nodes(
        &mut self,
        nodes: &[Node],
        parent: &FieldNamespaceScope,
        fields: &mut Vec<OpenField>,
        inherited_field: bool,
        consumer_active: &mut bool,
        consumer_path: bool,
    ) -> Result<(), ImportError> {
        for el in nodes.iter().filter_map(Node::el) {
            let scope = parent.nested(el);
            let revision = is_tracked_revision_wrapper(el);
            if revision && (inherited_field || !fields.is_empty() || *consumer_active) {
                match fields.as_mut_slice() {
                    [field] if !inherited_field && *consumer_active && field.read => field.tracked = true,
                    _ => return Err(self.unsupported()),
                }
            }
            let word_local = is_wordprocessing_namespace(&el.namespace_uri).then(|| el.name.rsplit(':').next().unwrap_or(&el.name));
            let consumer_local = el.name.strip_prefix("w:");
            let local = word_local.or(consumer_local);
            let consumer_path = consumer_path && consumer_local == local;
            match local {
                Some("r") => {
                    for child in el.children.iter().filter_map(Node::el) {
                        let child_scope = scope.nested(child);
                        if child.name == "w:fldChar" || is_complex_field_element(child) {
                            self.field_char(child, &child_scope, fields, consumer_active, consumer_path)?;
                        } else if consumer_path && let Some(field) = fields.last_mut() {
                            match child.name.as_str() {
                                "w:instrText" | "w:delInstrText" => field.instr.push_str(&child.text_all()),
                                // Before the result, text is dropped.
                                "w:t" | "w:delText" | "w:tab" | "w:br" | "w:ruby" if self.in_revision && field.phase != ComplexFieldPhase::Result => return Err(self.unsupported()),
                                _ => {}
                            }
                        }
                    }
                }
                Some("hyperlink" | "smartTag" | "proofErr" | "customXml" | "bookmarkStart" | "ins" | "del") => {
                    let outer = self.in_revision;
                    self.in_revision |= revision;
                    self.inline_nodes(&el.children, &scope, fields, inherited_field, consumer_active, consumer_path)?;
                    self.in_revision = outer;
                }
                Some("sdt") => {
                    if let Some(content) = el.children.iter().filter_map(Node::el).find(|child| {
                        child.name == "w:sdtContent"
                            || is_wordprocessing_namespace(&child.namespace_uri) && child.name.rsplit(':').next() == Some("sdtContent")
                    }) {
                        let content_scope = scope.nested(content);
                        let content_consumer_path = consumer_path && content.name == "w:sdtContent";
                        self.inline_nodes(&content.children, &content_scope, fields, inherited_field, consumer_active, content_consumer_path)?;
                    }
                }
                Some("fldSimple") if matches!(field_op(el.attr("w:instr").unwrap_or_default()), FieldOp::Keep | FieldOp::Field) => {
                    let mut nested_fields = Vec::new();
                    self.inline_nodes(&el.children, &scope, &mut nested_fields, true, consumer_active, consumer_path)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn cell(&mut self, tc: &El, parent: &FieldNamespaceScope) -> Result<(), ImportError> {
        let scope = parent.nested(tc);
        self.tables += 1;
        for child in tc.children.iter().filter_map(Node::el) {
            match child.name.as_str() {
                "w:p" => self.paragraph(child, &scope)?,
                "w:tbl" => self.table(child, &scope)?,
                _ => {}
            }
        }
        self.tables -= 1;
        Ok(())
    }

    fn table(&mut self, table: &El, parent: &FieldNamespaceScope) -> Result<(), ImportError> {
        let scope = parent.nested(table);
        let rows: Vec<_> = table.els("w:tr").collect();
        let has_row_revisions = validate_row_revision_table(table, self.tables > 0)? || column_import::read(table)?.is_some();
        if !has_row_revisions && table_is_callout(table) {
            if let Some(row) = rows.first() {
                let row_scope = scope.nested(row);
                if let Some(tc) = row.els("w:tc").next() { self.cell(tc, &row_scope)?; }
            }
            return Ok(());
        }
        for row in rows {
            let row_scope = scope.nested(row);
            for tc in row.els("w:tc") {
                if tc.el("w:tcPr").and_then(|props| props.el("w:vMerge")).is_some_and(|merge| merge.attr("w:val") != Some("restart")) {
                    continue;
                }
                self.cell(tc, &row_scope)?;
            }
        }
        Ok(())
    }

    fn body_item(&mut self, el: &El, parent: &FieldNamespaceScope) -> Result<(), ImportError> {
        match el.name.as_str() {
            "w:p" => self.paragraph(el, parent),
            "w:tbl" => self.table(el, parent),
            "w:sdt" => {
                if el.find("w:docPartGallery").is_some_and(|gallery| gallery.val() == "Table of Contents") { return Ok(()); }
                if let Some((content, content_scope)) = find_descendant_with_scope(el, "w:sdtContent", parent) {
                    for child in content.children.iter().filter_map(Node::el) {
                        match child.name.as_str() {
                            "w:p" => self.paragraph(child, &content_scope)?,
                            "w:tbl" => self.table(child, &content_scope)?,
                            _ => {}
                        }
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

fn validate_field_revision_associations(document: &[Node], part: &str) -> Result<(), ImportError> {
    fn sections(nodes: &[Node], part: &str) -> Result<(), ImportError> {
        for element in nodes.iter().filter_map(Node::el) {
            if element.name == "w:p" {
                let props: Vec<_> = element.els("w:pPr").collect();
                let sections: Vec<_> = props.iter().flat_map(|props| props.els("w:sectPr")).collect();
                if sections.iter().any(|section| section.el("w:sectPrChange").is_some()) {
                    if props.len() != 1 || sections.len() != 1 { return Err(revision_unsupported(part, "duplicate section history containers")); }
                    section_revision(sections[0]).map_err(|reason| revision_unsupported(part, reason))?;
                }
            }
            sections(&element.children, part)?;
        }
        Ok(())
    }
    sections(document, part)?;
    let Some(root) = document.iter().find_map(Node::el) else { return Ok(()); };
    let root_scope = FieldNamespaceScope::default().nested(root);
    let Some(body) = root.el("w:body") else { return Ok(()); };
    let body_scope = root_scope.nested(body);
    let mut preflight = FieldRevisionPreflight { part, fields: Vec::new(), in_revision: false, tables: 0 };
    for child in body.children.iter().filter_map(Node::el) {
        preflight.body_item(child, &body_scope)?;
    }
    Ok(())
}

fn revision_property_error(part: &str, reason: &str) -> ImportError {
    revision_unsupported(part, reason)
}

fn validate_property_attributes(el: &El, allowed: &[&str], part: &str) -> Result<(), ImportError> {
    let mut seen = HashSet::new();
    for (name, _) in &el.attrs {
        if name == "xmlns" || name.starts_with("xmlns:") { continue; }
        let local = name.strip_prefix("w:").ok_or_else(|| revision_property_error(part, "revision property attribute is not canonical"))?;
        if !allowed.contains(&local) || !seen.insert(name.as_str()) {
            return Err(revision_property_error(part, "revision property attributes are duplicated or unsupported"));
        }
    }
    Ok(())
}

fn property_number(el: &El, name: &str, min: i64, max: i64, part: &str) -> Result<Option<i64>, ImportError> {
    let Some(value) = el.attr(name) else { return Ok(None) };
    let parsed = value.parse::<i64>().ok().filter(|value| (min..=max).contains(value));
    parsed.map(Some).ok_or_else(|| revision_property_error(part, "revision property numeric value is invalid or outside the modeled range"))
}

fn property_on_off(el: &El, part: &str) -> Result<bool, ImportError> {
    match el.attr("w:val").unwrap_or_default() {
        "" | "1" | "true" | "on" => Ok(true),
        "0" | "false" | "off" | "none" => Ok(false),
        _ => Err(revision_property_error(part, "revision on/off property has an unsupported value")),
    }
}

fn validate_run_property_state(rpr: &El, skip_change: bool, part: &str) -> Result<(), ImportError> {
    let mut seen = HashSet::new();
    let mut properties = Vec::new();
    for child in rpr.children.iter().filter_map(Node::el) {
        if skip_change && child.name == "w:rPrChange" { continue; }
        if child.name != format!("w:{}", child.name.rsplit(':').next().unwrap_or(&child.name)) || child.namespace_uri != WORD_NS {
            return Err(revision_property_error(part, "run revision properties use a namespace alias or rebound name"));
        }
        if !seen.insert(child.name.as_str()) {
            return Err(revision_property_error(part, "run revision properties contain duplicate property nodes"));
        }
        let local = child.name.strip_prefix("w:").unwrap_or_default();
        let attrs: &[&str] = match local {
            "b" | "bCs" | "i" | "iCs" | "u" | "strike" => &["val"],
            "rFonts" => &["ascii", "eastAsia", "hAnsi"],
            "shd" => &["val", "fill"],
            "color" => &["val"],
            "sz" | "szCs" | "vertAlign" | "spacing" => &["val"],
            "eastAsianLayout" => &["id", "combine"],
            _ => return Err(revision_property_error(part, "run revision contains a property the marks model cannot preserve")),
        };
        validate_property_attributes(child, attrs, part)?;
        match local {
            "b" | "bCs" | "i" | "iCs" | "strike" => { property_on_off(child, part)?; }
            "u" => if !matches!(child.val(), "" | "single" | "none" | "0" | "false" | "off") {
                return Err(revision_property_error(part, "underline style is not modeled losslessly"));
            },
            "rFonts" => {
                let Some(ascii) = child.attr("w:ascii") else { return Err(revision_property_error(part, "run font does not provide all modeled scripts")); };
                if child.attr("w:eastAsia") != Some(ascii) || child.attr("w:hAnsi") != Some(ascii) {
                    return Err(revision_property_error(part, "run font scripts have different or incomplete values"));
                }
                if is_code_font(ascii) {
                    return Err(revision_property_error(part, "monospace run font is represented as code and cannot preserve its font history"));
                }
            }
            "shd" => {
                let pattern = child.attr("w:val").unwrap_or("clear");
                let fill = child.attr("w:fill").unwrap_or("auto");
                if pattern != "clear" || fill == "auto" || fill.eq_ignore_ascii_case("F2F3F5")
                    || !bg_name_matches_export(fill, crate::palette::bg_color)
                {
                    return Err(revision_property_error(part, "run shading pattern or color is not modeled"));
                }
            }
            "color" => {
                let value = child.val();
                if value == "auto" || parse_hex(value).is_none() {
                    return Err(revision_property_error(part, "run color is not a supported direct color"));
                }
            }
            "sz" | "szCs" => {
                if property_number(child, "w:val", 2, 800, part)?.is_none() {
                    return Err(revision_property_error(part, "revision font size has no numeric value"));
                }
            }
            "vertAlign" => if !matches!(child.val(), "superscript" | "subscript") {
                return Err(revision_property_error(part, "vertical alignment value is not modeled"));
            },
            "spacing" => if property_number(child, "w:val", -31680, 31680, part)?.is_none() {
                return Err(revision_property_error(part, "revision character spacing has no numeric value"));
            },
            "eastAsianLayout" => if !matches!(child.attr("w:combine"), Some("1" | "true" | "on")) {
                return Err(revision_property_error(part, "East Asian layout is not a modeled two-lines-in-one"));
            },
            _ => unreachable!(),
        }
        properties.push(child);
    }
    let property = |name: &str| properties.iter().find(|p| p.name == name).copied();
    for (base, complex) in [("w:b", "w:bCs"), ("w:i", "w:iCs")] {
        if let Some(cs) = property(complex) {
            let Some(base) = property(base) else { return Err(revision_property_error(part, "complex-script property has no matching modeled property")); };
            if property_on_off(base, part)? != property_on_off(cs, part)? {
                return Err(revision_property_error(part, "complex-script and ordinary run properties disagree"));
            }
        }
    }
    if let Some(cs) = property("w:szCs") {
        let Some(size) = property("w:sz") else { return Err(revision_property_error(part, "complex-script size has no modeled size")); };
        if cs.val() != size.val() { return Err(revision_property_error(part, "complex-script and ordinary font sizes disagree")); }
    }
    Ok(())
}

fn validate_paragraph_property_state(ppr: &El, skip_change: bool, part: &str) -> Result<(), ImportError> {
    let mut seen = HashSet::new();
    for child in ppr.children.iter().filter_map(Node::el) {
        if skip_change && child.name == "w:pPrChange" { continue; }
        // Its end can be new, or deleted, as well.
        if skip_change && child.name == "w:rPr" && child.namespace_uri == WORD_NS && child.children.iter().filter_map(Node::el).all(|mark| mark.namespace_uri == WORD_NS && matches!(mark.name.as_str(), "w:ins" | "w:del")) { continue; }
        if child.name != format!("w:{}", child.name.rsplit(':').next().unwrap_or(&child.name)) || child.namespace_uri != WORD_NS {
            return Err(revision_property_error(part, "paragraph revision properties use a namespace alias or rebound name"));
        }
        if !seen.insert(child.name.as_str()) { return Err(revision_property_error(part, "paragraph revision properties contain duplicate property nodes")); }
        let local = child.name.strip_prefix("w:").unwrap_or_default();
        let attrs: &[&str] = match local {
            "jc" => &["val"],
            "shd" => &["val", "fill"],
            "ind" => &["left", "right", "firstLine"],
            "spacing" => &["before", "after", "line", "lineRule"],
            _ => return Err(revision_property_error(part, "paragraph revision contains a property outside the modeled paragraph snapshot")),
        };
        validate_property_attributes(child, attrs, part)?;
        match local {
            "jc" => if !matches!(child.val(), "left" | "center" | "right" | "both") {
                return Err(revision_property_error(part, "paragraph alignment value is not modeled"));
            },
            "shd" => {
                let pattern = child.attr("w:val").unwrap_or("clear");
                let fill = child.attr("w:fill").unwrap_or("auto");
                let no_shading = pattern == "nil" && fill == "auto";
                if !no_shading && (pattern != "clear" || fill == "auto" || !bg_name_matches_export(fill, crate::palette::bg_swatch)) {
                    return Err(revision_property_error(part, "paragraph shading pattern or color is not modeled"));
                }
            }
            "ind" => {
                property_number(child, "w:left", 0, 31680, part)?;
                property_number(child, "w:right", 0, 31680, part)?;
                property_number(child, "w:firstLine", 0, 31680, part)?;
            }
            "spacing" => {
                property_number(child, "w:before", 0, 31680, part)?;
                property_number(child, "w:after", 0, 31680, part)?;
                property_number(child, "w:line", 0, 31680, part)?;
                if child.attr("w:lineRule").is_some_and(|rule| rule != "auto") {
                    return Err(revision_property_error(part, "paragraph line spacing rule is not modeled"));
                }
            }
            _ => unreachable!(),
        }
    }
    Ok(())
}

fn has_revision_object(el: &El) -> bool {
    matches!(el.name.as_str(), "w:drawing" | "w:object" | "w:pict" | "w:footnoteReference" | "w:endnoteReference" | "w:sym")
        || el.children.iter().filter_map(Node::el).any(has_revision_object)
}

fn validate_revision_property_states(p: &El, part: &str) -> Result<(), ImportError> {
    let pprs: Vec<_> = p.els("w:pPr").collect();
    if pprs.iter().any(|ppr| ppr.el("w:pPrChange").is_some()) {
        if pprs.len() != 1 { return Err(revision_property_error(part, "paragraph revision has duplicate current property sets")); }
        let current = pprs[0];
        let changes: Vec<_> = current.els("w:pPrChange").collect();
        if changes.len() != 1 { return Err(revision_property_error(part, "paragraph has duplicate property histories")); }
        validate_paragraph_property_state(current, true, part)?;
        let old: Vec<_> = changes[0].els("w:pPr").collect();
        if old.len() != 1 { return Err(revision_property_error(part, "paragraph history has duplicate or missing previous property sets")); }
        validate_paragraph_property_state(old[0], false, part)?;
    }
    fn walk(el: &El, part: &str) -> Result<(), ImportError> {
        if el.name == "w:r" {
            let rprs: Vec<_> = el.els("w:rPr").collect();
            if rprs.iter().any(|rpr| rpr.el("w:rPrChange").is_some()) {
                if has_revision_object(el) { return Err(revision_property_error(part, "run-format history on an inline-object run is not modeled")); }
                if rprs.len() != 1 { return Err(revision_property_error(part, "run revision has duplicate current property sets")); }
                let changes: Vec<_> = rprs[0].els("w:rPrChange").collect();
                if changes.len() != 1 { return Err(revision_property_error(part, "run has duplicate property histories")); }
                validate_run_property_state(rprs[0], true, part)?;
                let old: Vec<_> = changes[0].els("w:rPr").collect();
                if old.len() != 1 { return Err(revision_property_error(part, "run history has duplicate or missing previous property sets")); }
                validate_run_property_state(old[0], false, part)?;
            }
        }
        for child in el.children.iter().filter_map(Node::el) { walk(child, part)?; }
        Ok(())
    }
    walk(p, part)
}

fn validate_revision_paragraph(p: &El, projected: &Para, imp: &Imp, part: &str) -> Result<(), ImportError> {
    if !has_tracked_revision(p) { return Ok(()); }
    let unsupported = |reason| revision_unsupported(part, reason);
    validate_revision_property_states(p, part)?;
    if projected.paragraph_format_revision.as_ref().is_some_and(|history| projected.para.absolute_line_spacing.is_some() || history.previous.para.absolute_line_spacing.is_some()) {
        return Err(unsupported("paragraph format history inherits absolute line spacing outside the modeled snapshot"));
    }
    let props = p.el("w:pPr");
    if projected.paragraph_format_revision.is_some() && [props, props.and_then(|p| p.el("w:pPrChange")).and_then(|p| p.el("w:pPr"))].into_iter().any(|state| imp.inherits_style_indent(state)) {
        return Err(unsupported("paragraph format history inherits indentation outside the modeled snapshot"));
    }
    if p.name != "w:p" || p.namespace_uri != WORD_NS { return Err(unsupported("paragraph namespace is not consumed by the body importer")); }
    for child in p.children.iter().filter_map(Node::el) {
        let local = child.name.rsplit(':').next().unwrap_or(&child.name);
        if local == "pPr" && (is_wordprocessing_namespace(&child.namespace_uri) || child.name == "w:pPr")
            && (child.name != "w:pPr" || child.namespace_uri != WORD_NS)
        {
            return Err(unsupported("paragraph properties use a namespace alias or rebound name"));
        }
    }
    let ppr = p.el("w:pPr");
    if ppr.is_some_and(|ppr| ppr.namespace_uri != WORD_NS) { return Err(unsupported("paragraph properties use a rebound namespace")); }
    if let Some(ppr) = ppr {
        for child in ppr.children.iter().filter_map(Node::el) {
            let local = child.name.rsplit(':').next().unwrap_or(&child.name);
            if matches!(local, "pStyle" | "numPr" | "outlineLvl" | "pBdr" | "sectPr")
                && (is_wordprocessing_namespace(&child.namespace_uri) || child.name == format!("w:{local}"))
                && (child.name != format!("w:{local}") || child.namespace_uri != WORD_NS)
            {
                return Err(unsupported("paragraph classification properties use a namespace alias or rebound name"));
            }
        }
    }
    let style = projected.style.as_deref().unwrap_or_default();
    let name = imp.styles.get(style).map(|style| style.name.as_str()).unwrap_or_default();
    let id = style.to_lowercase();
    if is_toc_style(&id, name) {
        return Err(unsupported("TOC paragraphs are skipped by the importer"));
    }
    if id == "code" || name == "code" { return Err(unsupported("code paragraphs merge runs into a block without tracked-text semantics")); }
    let class = classify(imp, projected);
    let ppr = p.el("w:pPr");
    let marks = ppr.and_then(|props| props.el("w:rPr")).map_or(0, |rpr| rpr.els("w:ins").count() + rpr.els("w:del").count());
    if marks > 1 { return Err(unsupported("paragraph has duplicate or conflicting paragraph-mark revisions")); }
    // Pictures become blocks of their own, new or deleted with their run; the rest a paragraph can be divided by has no such end.
    let new_pictures = projected.images.iter().filter(|image| image.tracked.is_some()).count();
    if marks == 1 && (new_pictures < projected.images.len() || !projected.textboxes.is_empty() || !projected.charts.is_empty() || projected.page_breaks.iter().any(Option::is_none)) {
        return Err(unsupported("paragraph-mark revision on a paragraph with an object of its own"));
    }
    if tracked_drawings(p, false) != new_pictures { return Err(unsupported("tracked wrapper contains a drawing that is not a picture")); }
    if ppr.and_then(|props| props.el("w:pPrChange")).is_some()
        && matches!(class, K::Title | K::Code | K::Divider | K::Skip)
    { return Err(unsupported("paragraph-format revisions are not retained for this paragraph kind")); }
    if ppr.and_then(|ppr| ppr.el("w:sectPr")).is_some() { return Err(unsupported("paragraph section breaks are not an ordinary text target")); }
    Ok(())
}

/// How many `w:drawing` in `el` are inserted or deleted.
fn tracked_drawings(el: &El, tracked: bool) -> usize {
    let tracked = tracked || el.namespace_uri == WORD_NS && matches!(el.name.as_str(), "w:ins" | "w:del");
    usize::from(tracked && el.name == "w:drawing") + el.children.iter().filter_map(Node::el).map(|child| tracked_drawings(child, tracked)).sum::<usize>()
}

fn table_row_revision(tr: &El) -> Option<Tracked> {
    let trpr = tr.el("w:trPr")?;
    let (kind, marker) = if let Some(marker) = trpr.el("w:ins") {
        (TrackKind::Ins, marker)
    } else {
        (TrackKind::Del, trpr.el("w:del")?)
    };
    Some(Tracked {
        kind,
        id: marker.attr("w:id").unwrap_or_default().to_string(),
        author: marker.attr("w:author").unwrap_or_default().to_string(),
        date: marker.attr("w:date").unwrap_or_default().to_string(),
    })
}

pub(crate) fn strict_section_setup(raw: &str) -> Option<PageSetup> {
    let nodes = parse_dom(&format!("<root xmlns:w=\"{WORD_NS}\">{raw}</root>")).ok()?;
    let root = nodes.first()?.el()?;
    let elements: Vec<_> = root.children.iter().filter_map(Node::el).collect();
    if elements.len() != 1 || root.children.iter().any(|node| matches!(node, Node::Text(text) if !text.trim().is_empty())) { return None; }
    let section = elements[0];
    if section.name != "w:sectPr" || section.namespace_uri != WORD_NS
        || section.attrs.iter().any(|(name, _)| name != "xmlns" && !name.starts_with("xmlns:")) { return None; }
    let pg = section.el("w:pgSz")?;
    let width = pg.attr("w:w")?.parse::<i32>().ok()?;
    let height = pg.attr("w:h")?.parse::<i32>().ok()?;
    let mut setup = PageSetup { portrait: pg.attr("w:orient") != Some("landscape"), ..Default::default() };
    setup.paper = [Paper::A4, Paper::A3, Paper::A5, Paper::B5, Paper::K16, Paper::Letter, Paper::Legal].into_iter().find(|paper| {
        let candidate = PageSetup { paper: *paper, portrait: setup.portrait, ..Default::default() }.sect_pr();
        candidate.pg_w == width && candidate.pg_h == height
    })?;
    let margins = section.el("w:pgMar")?;
    let value = |name| margins.attr(name)?.parse::<i32>().ok().map(twips_to_px);
    setup.margins = Margins { top: value("w:top")?, bottom: value("w:bottom")?, left: value("w:left")?, right: value("w:right")?, header: value("w:header")?, footer: value("w:footer")? };
    setup.title_page = section.el("w:titlePg").is_some();
    if !super::section_setup_supported(&setup) { return None; }
    let expected = parse_dom(&format!("<w:sectPr xmlns:w=\"{WORD_NS}\">{}</w:sectPr>", super::sect_children(&setup))).ok()?;
    let expected = expected.first()?.el()?;
    let mut seen = HashSet::new();
    for node in &section.children {
        let Some(property) = node.el() else { if matches!(node, Node::Text(text) if text.trim().is_empty()) { continue; } return None; };
        if property.namespace_uri != WORD_NS || !seen.insert(&property.name) || !property.children.is_empty() { return None; }
        let expected = expected.children.iter().filter_map(Node::el).find(|candidate| candidate.name == property.name)?;
        let mut actual_attrs: Vec<_> = property.attrs.iter().filter(|(name, _)| name != "xmlns" && !name.starts_with("xmlns:")).collect();
        let mut expected_attrs: Vec<_> = expected.attrs.iter().collect();
        actual_attrs.sort(); expected_attrs.sort();
        if actual_attrs != expected_attrs { return None; }
    }
    Some(setup)
}

pub(crate) fn section_current_supported(raw: &str) -> bool {
    if raw.is_empty() { return true; }
    let Ok(nodes) = parse_dom(&format!("<root xmlns:w=\"{WORD_NS}\">{raw}</root>")) else { return false };
    let Some(root) = nodes.first().and_then(Node::el) else { return false };
    let elements: Vec<_> = root.children.iter().filter_map(Node::el).collect();
    fn no_history(element: &El) -> bool {
        let local = element.name.rsplit(':').next().unwrap_or(&element.name);
        !is_revision_element(WORD_NS, local) && !matches!(local, "rPrChange" | "pPrChange" | "sectPrChange")
            && element.children.iter().filter_map(Node::el).all(no_history)
    }
    elements.len() == 1 && elements[0].name == "w:sectPr" && elements[0].namespace_uri == WORD_NS
        && no_history(elements[0])
        && root.children.iter().all(|node| !matches!(node, Node::Text(text) if !text.trim().is_empty()))
}

fn section_story_refs(section: &El) -> Result<SectionHeaderFooterRefs, &'static str> {
    let mut refs = SectionHeaderFooterRefs::default();
    for reference in section.children.iter().filter_map(Node::el) {
        let (default_index, expected) = match reference.name.rsplit(':').next() {
            Some("headerReference") => (0, "w:headerReference"),
            Some("footerReference") => (1, "w:footerReference"),
            _ => continue,
        };
        let index = match reference.attr("w:type") {
            Some("default") => default_index,
            Some("first") => default_index + 4,
            _ => return Err("unsupported section story references"),
        };
        if refs[index].is_some() || reference.name != expected || reference.namespace_uri != WORD_NS
            || reference.attrs.len() != 2 || !reference.children.is_empty()
        { return Err("unsupported section story references"); }
        refs[index] = Some(reference.attr("r:id").ok_or("invalid section story reference")?.to_owned());
    }
    Ok(refs)
}

fn section_story_part_supported(package: &pureoffice_opc::Package, target: &str, kind: &str, numbered: bool) -> bool {
    let Some(nodes) = package.text(target).and_then(|xml| parse_dom(&xml).ok()) else { return false };
    let Some(root) = nodes.iter().find_map(Node::el) else { return false };
    let expected = if kind == "header" { "w:hdr" } else { "w:ftr" };
    fn valid(parent: &El, numbered: bool) -> bool {
        parent.children.iter().all(|node| match node {
            Node::Text(text) => match parent.name.as_str() {
                "w:instrText" => true,
                "w:t" if numbered => text.trim().bytes().all(|byte| byte.is_ascii_digit()),
                "w:t" => text.is_empty(),
                _ => text.trim().is_empty(),
            },
            Node::El(el) if el.namespace_uri == WORD_NS => {
                (match (parent.name.as_str(), el.name.as_str()) {
                    ("w:hdr" | "w:ftr", "w:p") | ("w:p", "w:pPr" | "w:r") | ("w:r", "w:t") => true,
                    ("w:pPr", "w:pStyle" | "w:jc") => el.children.is_empty(),
                    ("w:r", "w:fldChar") if numbered => el.children.is_empty(),
                    ("w:r", "w:instrText") | ("w:p", "w:fldSimple") if numbered => true,
                    ("w:fldSimple", "w:r") if numbered => el.children.iter().all(|node| node.el().is_none_or(|el| el.name == "w:t")),
                    _ => false,
                }) && valid(el, numbered)
            }
            Node::El(_) => false,
        })
    }
    if root.name != expected || root.namespace_uri != WORD_NS || root.children.iter().filter_map(Node::el).count() != 1
        || !valid(root, numbered)
    { return false; }
    if !numbered { return true; }

    fn page(instruction: &str) -> bool {
        let mut tokens = instruction.split_whitespace();
        tokens.next().is_some_and(|op| op.eq_ignore_ascii_case("PAGE"))
            && (tokens.next().is_none_or(|switch| switch == r"\*"
                && tokens.next().is_some_and(|format| format.eq_ignore_ascii_case("MERGEFORMAT"))))
            && tokens.next().is_none()
    }
    let Some(paragraph) = root.el("w:p") else { return false };
    let mut field = Vec::new();
    for el in paragraph.children.iter().filter_map(Node::el) {
        match el.name.as_str() {
            "w:r" => field.extend(el.children.iter().filter_map(Node::el)
                .filter(|part| part.name != "w:t" || !part.text_all().trim().is_empty())),
            "w:fldSimple" => field.push(el),
            _ => {}
        }
    }
    if let [el] = field.as_slice() {
        return el.name == "w:fldSimple" && el.attr("w:instr").is_some_and(page);
    }
    let control = |el: &El, tag| el.name == "w:fldChar" && el.attr("w:fldCharType") == Some(tag);
    let [begin, body @ .., end] = field.as_slice() else { return false };
    if !control(begin, "begin") || !control(end, "end") { return false; }
    let code_len = body.iter().take_while(|el| el.name == "w:instrText").count();
    let (code, cached) = body.split_at(code_len);
    page(&code.iter().map(|el| el.text_all()).collect::<String>())
        && cached.split_first().is_none_or(|(separator, result)| {
            control(separator, "separate") && result.iter().all(|el| el.name == "w:t")
        })
}

fn section_revision(section: &El) -> Result<Option<SectionRevision>, &'static str> {
    let changes: Vec<_> = section.els("w:sectPrChange").collect();
    if changes.is_empty() { return Ok(None); }
    if changes.len() != 1 { return Err("duplicate section histories"); }
    let change = changes[0];
    let previous: Vec<_> = change.children.iter().filter_map(Node::el).collect();
    if previous.len() != 1 || previous[0].name != "w:sectPr" || previous[0].namespace_uri != WORD_NS
        || change.children.iter().any(|node| matches!(node, Node::Text(text) if !text.trim().is_empty()))
    { return Err("section history requires one previous section property set"); }
    let raw = serialize_el(previous[0]);
    let setup = strict_section_setup(&raw).ok_or("previous section properties are not exactly modeled")?;
    Ok(Some(SectionRevision { metadata: RevisionMetadata { id: change.attr("w:id").unwrap_or_default().into(), author: change.attr("w:author").unwrap_or_default().into(), date: change.attr("w:date").unwrap_or_default().into() }, previous: Box::new(setup), raw }))
}

/// Whether rows of `table` are new or deleted. Some of them only in a table of the body without
/// merged cells; if all of them are, the table is, and may be any.
fn validate_row_revision_table(table: &El, nested: bool) -> Result<bool, ImportError> {
    let rows: Vec<_> = table.els("w:tr").collect();
    let has_markers = rows.iter().any(|row| row.els("w:trPr").any(|props| props.el("w:ins").is_some() || props.el("w:del").is_some()));
    if !has_markers { return Ok(false); }
    fn canonical(element: &El) -> bool {
        (!(is_wordprocessing_namespace(&element.namespace_uri) || element.name.starts_with("w:"))
            || (element.namespace_uri == WORD_NS && element.name.starts_with("w:")))
            && element.children.iter().filter_map(Node::el).all(canonical)
    }
    let revisions: Vec<_> = rows.iter().map(|row| table_row_revision(row)).collect();
    let fail = |reason| revision_unsupported("word/document.xml", reason);
    if !canonical(table) { return Err(fail("table row revisions require canonical Word namespaces throughout the table")); }
    if rows.is_empty() || table.els("w:tblGrid").count() != 1 || table.els("w:tblPr").count() > 1 {
        return Err(fail("table row revisions require one nonempty table grid"));
    }
    let ncols = table.el("w:tblGrid").map(|grid| grid.els("w:gridCol").count()).unwrap_or(0);
    if revisions.iter().all(Option::is_some) {
        let marks = |row: &&El| row.els("w:trPr").count() == 1 && row.el("w:trPr").is_some_and(|props| {
            let marks: Vec<_> = props.els("w:ins").chain(props.els("w:del")).collect();
            marks.len() == 1 && marks[0].children.is_empty()
        });
        if ncols == 0 || !rows.iter().all(marks) { return Err(fail("table row revision marker is not canonical")); }
        if revisions.iter().flatten().any(|mark| mark.kind != revisions[0].as_ref().unwrap().kind) { return Err(fail("mixed table row insertion and deletion revisions are unsupported")); }
        return Ok(true);
    }
    if nested { return Err(fail("revisions of some rows require a top-level table")); }
    if ncols == 0 || rows.iter().any(|row| row.els("w:tc").count() != ncols) {
        return Err(fail("table row revisions require a rectangular cell grid"));
    }
    let mut kind = None;
    for (row, revision) in rows.iter().zip(&revisions) {
        let trprs: Vec<_> = row.els("w:trPr").collect();
        if trprs.len() > 1 { return Err(fail("table row has duplicate trPr elements")); }
        if let Some(revision) = revision {
            if trprs.len() != 1 || trprs[0].els("w:ins").count() + trprs[0].els("w:del").count() != 1
                || trprs[0].els("w:tblHeader").next().is_some()
                || trprs[0].children.iter().filter_map(Node::el).any(|child| !matches!(child.name.as_str(), "w:ins" | "w:del" | "w:tblHeader"))
                || trprs[0].els("w:ins").chain(trprs[0].els("w:del")).any(|marker| !marker.children.is_empty())
            {
                return Err(fail("table row revision marker is not canonical or is on a header row"));
            }
            if kind.is_some_and(|kind| kind != revision.kind) {
                return Err(fail("mixed table row insertion and deletion revisions are unsupported"));
            }
            kind = Some(revision.kind);
        }
        for cell in row.els("w:tc") {
            if cell.children.iter().filter_map(Node::el).any(|child| !matches!(child.name.as_str(), "w:tcPr" | "w:p" | "w:tbl")) {
                return Err(fail("table row revisions do not support cell content outside direct paragraphs and nested tables"));
            }
            if cell.els("w:tcPr").count() > 1 { return Err(fail("table row revisions do not support duplicate cell properties")); }
            if cell.el("w:tcPr").is_some_and(|props| ["w:gridSpan", "w:vMerge", "w:hMerge"].iter().any(|name| props.el(name).is_some())) {
                return Err(fail("table row revisions do not support merged cells"));
            }
        }
    }
    Ok(true)
}

/// Whether a table says that it has no lines, around it or in it.
fn table_is_plain(table: &El) -> bool {
    let hidden = |line: &El| matches!(line.attr("w:val"), Some("none" | "nil"));
    let Some((props, lines)) = table.el("w:tblPr").and_then(|props| Some((props, props.el("w:tblBorders")?))) else { return false };
    ["w:top", "w:left", "w:bottom", "w:right"].iter().all(|side| lines.el(side).is_some_and(hidden))
        // A style may have lines between the cells.
        && ["w:insideH", "w:insideV"].iter().all(|side| lines.el(side).map_or(props.el("w:tblStyle").is_none(), hidden))
        && table.els("w:tr").flat_map(|row| row.els("w:tc")).filter_map(|cell| cell.el("w:tcPr")?.el("w:tcBorders")).flat_map(|lines| &lines.children).filter_map(Node::el).all(hidden)
}

/// 分栏 as they are written: a row of cells without lines and with nothing but
/// a width.
fn table_is_columns(table: &El) -> bool {
    let cells: Vec<_> = table.els("w:tr").flat_map(|row| row.els("w:tc")).collect();
    table.els("w:tr").count() == 1 && (2..=crate::editor::core::MAX_COLUMNS).contains(&cells.len())
        && table.el("w:tblGrid").is_some_and(|grid| grid.els("w:gridCol").count() == cells.len())
        && table.els("w:tr").all(|row| row.el("w:trPr").is_none())
        && cells.iter().filter_map(|cell| cell.el("w:tcPr")).flat_map(|props| &props.children).filter_map(Node::el).all(|prop| prop.name == "w:tcW")
        && table_is_plain(table) && !table.els("w:tblGrid").any(|grid| grid.el("w:tblGridChange").is_some())
}

fn table_is_callout(table: &El) -> bool {
    if table.els("w:tblGrid").any(|grid| grid.el("w:tblGridChange").is_some()) { return false; }
    let ncols = table.el("w:tblGrid").map(|grid| grid.els("w:gridCol").count()).unwrap_or(0).max(1);
    let borderless = table.el("w:tblPr").and_then(|props| props.el("w:tblBorders")).is_some_and(|borders| {
        ["top", "left", "bottom", "right"].iter().all(|side| borders.el(side).is_some_and(|border| matches!(border.attr("w:val"), Some("none" | "nil"))))
    });
    if table.els("w:tr").count() != 1 || ncols != 1 || borderless { return false; }
    let Some(cell) = table.els("w:tr").next().and_then(|row| row.els("w:tc").next()) else { return false; };
    let Some(fill) = cell.el("w:tcPr").and_then(|props| props.el("w:shd")).and_then(|shading| shading.attr("w:fill")) else { return false; };
    bg_name(fill).is_some() || fill != "auto" && !fill.eq_ignore_ascii_case("FFFFFF")
}

fn validate_revision_semantics(document: &[Node], imp: &mut Imp, part: &str) -> Result<(), ImportError> {
    fn walk(el: &El, imp: &mut Imp, projected_texts: &mut FxHashMap<usize, (String, bool)>, part: &str) -> Result<(), ImportError> {
        if el.name == "w:p" {
            let projected = imp.para(el);
            let has_tracked_marks = projected.text.spans().any(|(_, marks)| marks.tracked.is_some()) || projected.images.iter().any(|image| image.tracked.is_some());
            projected_texts.insert(el as *const El as usize, (projected.text.text.clone(), has_tracked_marks));
            if has_tracked_revision(el) { validate_revision_paragraph(el, &projected, imp, part)?; }
            return Ok(());
        }
        if el.name == "w:tbl" && has_tracked_revision(el) && imp.table_style_has_paragraph_properties(el) {
            return Err(revision_unsupported(part, "tracked table history inherits table-style paragraph properties outside the modeled snapshot"));
        }
        for child in el.children.iter().filter_map(Node::el) { walk(child, imp, projected_texts, part)?; }
        if el.name == "w:tc" && has_tracked_revision(el) {
            if has_tracked_text_revision(el, false) && el.el("w:tcPr").and_then(|props| props.el("w:vMerge")).is_some_and(|merge| merge.attr("w:val") != Some("restart")) {
                return Err(revision_unsupported(part, "tracked text in a covered vertical-merge cell is discarded"));
            }
            let items: Vec<_> = el.children.iter().filter_map(Node::el).filter(|child| matches!(child.name.as_str(), "w:p" | "w:tbl")).collect();
            for item in items.iter().rev() {
                if item.name != "w:p" || !projected_texts.get(&(*item as *const El as usize)).is_some_and(|(text, has_tracked_marks)| text.trim().is_empty() && !has_tracked_marks) { break; }
            if has_tracked_text_revision(item, false) { return Err(revision_unsupported(part, "tracked text in a trailing empty cell paragraph is discarded")); }
            }
        }
        Ok(())
    }
    let mut projected_texts = FxHashMap::default();
    if let Some(body) = document.iter().find_map(Node::el).and_then(|root| root.el("w:body")) {
        for child in body.children.iter().filter_map(Node::el) { walk(child, imp, &mut projected_texts, part)?; }
    }
    Ok(())
}

pub fn import(bytes: &[u8], opts: &ImportOptions) -> Result<ImportDocx, ImportError> {
    let z = pureoffice_opc::Package::read(bytes).map_err(|_| ImportError::NotDocx)?;
    let main = z.main_part().unwrap_or_else(|| "word/document.xml".into());
    let read = |z: &pureoffice_opc::Package, name: &str| z.text(name);
    let doc_xml = read(&z, &main).ok_or(ImportError::NotDocx)?;
    let (doc_xml, move_paragraphs) = move_import::normalize(&doc_xml, &main)?;
    preflight_revisions(&z, &main, &doc_xml)?;
    preflight_wordart_namespaces(&doc_xml, &main, false)?;
    let document = parse_dom(&doc_xml).map_err(|e| ImportError::Malformed(format!("word/document.xml: {e}")))?;
    let (validated_wordart_warps,opaque_wordart_effect_runs) = validate_wordart_dom(&document)?;
    let rel_of = |kind: &str| z.rels(&main).into_iter().find(|r| r.short_kind() == kind).map(|r| r.target);
    let part = |kind: &str, fallback: &str| rel_of(kind).unwrap_or_else(|| fallback.into());
    let styles_name = part("styles", "word/styles.xml");
    let styles_xml = read(&z, &styles_name).unwrap_or_default();
    let numbering_name = part("numbering", "word/numbering.xml");
    let numbering_xml = read(&z, &numbering_name).unwrap_or_default();
    let rels_xml = read(&z, &pureoffice_opc::rels_name(&main)).unwrap_or_default();
    let core_xml = read(&z, "docProps/core.xml").unwrap_or_default();
    let comments_name = part("comments", "word/comments.xml");
    let comments_xml = read(&z, &comments_name).unwrap_or_default();
    let footnotes_name = part("footnotes", "word/footnotes.xml");
    let footnotes_xml = read(&z, &footnotes_name).unwrap_or_default();
    let endnotes_name = part("endnotes", "word/endnotes.xml");
    let endnotes_xml = read(&z, &endnotes_name).unwrap_or_default();
    let settings_name = part("settings", "word/settings.xml");
    let settings_xml = read(&z, &settings_name).unwrap_or_default();
    for (part_name, xml) in [(&styles_name, &styles_xml), (&comments_name, &comments_xml), (&footnotes_name, &footnotes_xml), (&endnotes_name, &endnotes_xml)] {
        preflight_wordart_namespaces(xml, part_name, true)?;
    }
    let main_rels = z.rels(&main);
    for part_name in referenced_header_footer_parts(&document, &main_rels) {
        if let Some(xml) = read(&z, &part_name) { preflight_wordart_namespaces(&xml, &part_name, true)?; }
    }
    let styles_info = styles(&styles_xml);
    let (numbering_info, style_nums) = numbering(&numbering_xml);
    let (projection_numbering, projection_style_nums) = numbering(&numbering_xml);
    let semantic_opts = ImportOptions::default();
    let mut semantic_imp = Imp {
        rels: rels(&rels_xml),
        styles: styles(&styles_xml),
        numbering: projection_numbering,
        style_nums: projection_style_nums,
        media: FxHashMap::default(),
        wordart_warps: validated_wordart_warps.clone(),
        wordart_effect_runs: opaque_wordart_effect_runs.clone(),
        comments: comments(&comments_xml),
        footnotes: notes(&footnotes_xml),
        endnotes: notes(&endnotes_xml),
        even_odd: even_odd(&settings_xml),
        last_header: None,
        last_footer: None,
        last_even_header: None,
        last_even_footer: None,
        last_header_first: None,
        last_footer_first: None,
        extra_sections: vec![],
        open_comments: vec![],
        open_bookmarks: vec![],
        rubies: 0,
        cur_track: None,
        last_end: None,
        list_counts: FxHashMap::default(),
        list_numbers: FxHashMap::default(),
        list_ids: FxHashMap::default(),
        counters: FxHashMap::default(),
        counters_seen: FxHashMap::default(),
        warnings: vec![],
        missing: 0,
        opts: &semantic_opts,
        watermark: None,
        custom_styles: custom_styles(&styles_xml),
    };
    validate_field_revision_associations(&document, &main)?;
    validate_revision_semantics(&document, &mut semantic_imp, &main)?;
    if !move_paragraphs.is_empty() {
        let mut projected = Document { blocks: vec![], ..Default::default() };
        let mut markers = move_paragraphs.iter();
        for element in document.iter().find_map(Node::el).and_then(|root| root.el("w:body")).unwrap().children.iter().filter_map(Node::el) {
            if element.name != "w:p" { projected.blocks.push(Block::new(BlockKind::Divider, RichText::default())); continue; }
            let marker = markers.next().cloned().flatten();
            let paragraph = semantic_imp.para(element);
            let mut block = Block::new(BlockKind::Text, paragraph.text.clone());
            block.align = paragraph.align; block.bg = paragraph.bg.clone(); block.para = paragraph.para;
            block.paragraph_format_revision = paragraph.paragraph_format_revision.clone(); block.paragraph_mark = paragraph.paragraph_mark.clone();
            if marker.is_some() && (!matches!(classify(&semantic_imp, &paragraph), K::Text) || !paragraph.images.is_empty() || !paragraph.textboxes.is_empty() || !paragraph.charts.is_empty() || !paragraph.page_breaks.is_empty() || !crate::move_revision::plain(&block)) {
                return Err(revision_unsupported(&main, "move paragraph is not represented losslessly as plain text"));
            }
            block.move_revision = marker; projected.blocks.push(block);
        }
        crate::move_revision::validate(&projected).map_err(|reason| revision_unsupported(&main, reason))?;
    }
    // Embedded media by their rel target relative to the main part's folder
    // (`media/image1.png`).
    let dir = main.rsplit_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_default();
    let mut media: FxHashMap<String, (Vec<u8>, String)> = FxHashMap::default();
    for (name, b) in &z.parts {
        if let Some(stripped) = name.strip_prefix(dir.as_str()) {
            let content_type=z.content_type(name).unwrap_or("application/octet-stream").to_string();
            media.insert(stripped.to_string(), (b.to_vec(),content_type));
        }
    }
    let mut imp = Imp {
        rels: rels(&rels_xml),
        styles: styles_info,
        numbering: numbering_info,
        style_nums,
        media,
        wordart_warps: validated_wordart_warps,
        wordart_effect_runs: opaque_wordart_effect_runs,
        comments: comments(&comments_xml),
        footnotes: notes(&footnotes_xml),
        endnotes: notes(&endnotes_xml),
        even_odd: even_odd(&settings_xml),
        last_header: None,
        last_footer: None,
        last_even_header: None,
        last_even_footer: None,
        last_header_first: None,
        last_footer_first: None,
        extra_sections: vec![],
        open_comments: vec![],
        open_bookmarks: vec![],
        rubies: 0,
        cur_track: None,
        last_end: None,
        list_counts: FxHashMap::default(),
        list_numbers: FxHashMap::default(),
        list_ids: FxHashMap::default(),
        counters: FxHashMap::default(),
        counters_seen: FxHashMap::default(),
        warnings: vec![],
        missing: 0,
        opts,
        watermark: None,
        custom_styles: custom_styles(&styles_xml),
    };
    let body_nodes = document.iter().find_map(|n| n.el()).and_then(|d| d.el("w:body")).map(|body| body.children.as_slice()).unwrap_or(&[]);
    // First pass: body → flat items (paragraphs carry their style info).
    let mut items: Vec<Item> = vec![];
    let source_sections = section_header_footer_refs(&z);
    let mut page = PageSetup { footer: HeaderFooter::default(), ..Default::default() };
    let mut move_paragraphs = move_paragraphs.into_iter();
    // Inside an `INDEX` or `TOC` field's cached result: fields still open.
    let mut in_index: Option<i32> = None;
    for n in body_nodes {
        let Node::El(el) = n else { continue };
        match el.name.as_str() {
            "w:p" => {
                // A section break lives in this paragraph's pPr (task-30):
                // it becomes a Section block after the para; the LAST
                // sectPr also produces `page` (the body-level one wins by
                // order, see the trailing w:sectPr arm).
                let mut skip = false;
                let mut move_revision = move_paragraphs.next().flatten();
                // Text of such a paragraph outside the field stays a paragraph.
                let mut outside = |items: &mut Vec<Item>, part: Option<El>| if let Some(part) = part {
                    let mut paragraph = imp.para(&part);
                    paragraph.move_revision = move_revision.take();
                    items.push(Item::Para(paragraph));
                };
                if let Some(open) = in_index.as_mut() {
                    let (_, after) = index_outside(el, *open);
                    *open += field_scan(el).1;
                    if *open <= 0 { in_index = None; outside(&mut items, after); }
                    skip = true;
                } else if let Some((block, open)) = index_start(el) {
                    // 索引 / 目录: the generated lines become one block.
                    let (before, after) = index_outside(el, 0);
                    outside(&mut items, before);
                    items.push(Item::Table(block));
                    if open > 0 { in_index = Some(open); } else { outside(&mut items, after); }
                    skip = true;
                }
                if !skip {
                    let mut paragraph = imp.para(el);
                    paragraph.move_revision = move_revision;
                    items.push(Item::Para(paragraph));
                }
                if let Some(sp) = el.el("w:pPr").and_then(|p| p.el("w:sectPr")) {
                    let new_page = imp.sect_pr(sp, &z, &main)?;
                    // The body's trailing sectPr is the final `page`; earlier
                    // ones keep their raw XML both as API and as blocks.
                    let section_index = imp.extra_sections.len();
                    let source_hf_refs = source_sections.get(section_index).map(|(_, refs)| Box::new(refs.clone()));
                    imp.extra_sections.push(serialize_el(sp));
                    let revision = section_revision(sp).map_err(|reason| revision_unsupported(&main, reason))?
                        .map(|mut revision| {
                            let explicit = section_story_refs(sp).map_err(|reason| revision_unsupported(&main, reason))?;
                            let valid_refs = super::HEADER_FOOTER_SLOTS.iter().enumerate().all(|(index, (kind, _))| {
                                let current = source_hf_refs.as_ref().and_then(|refs| refs[index].as_ref());
                                if matches!(index, 2 | 3) { return current.is_none(); }
                                explicit[index].as_ref().is_none_or(|id| Some(id) == current)
                                    && current.is_none_or(|id| main_rels.iter().any(|rel| &rel.id == id
                                        && rel.short_kind() == *kind && !rel.external
                                        && section_story_part_supported(&z, &rel.target, kind, index == 1 && new_page.footer.page_number)))
                            });
                            let first_refs_modeled = [(4, &new_page.header_first), (5, &new_page.footer_first)]
                                .into_iter().all(|(index, story)| story.is_some() == source_hf_refs.as_ref().is_some_and(|refs| refs[index].is_some()));
                            if !valid_refs || !first_refs_modeled || !super::section_revision_stories_supported(&new_page) {
                                return Err(revision_unsupported(&main, "unsupported section header or footer stories"));
                            }
                            revision.previous.header = new_page.header.clone();
                            revision.previous.footer = new_page.footer.clone();
                            revision.previous.header_first = new_page.header_first.clone();
                            revision.previous.footer_first = new_page.footer_first.clone();
                            Ok(revision)
                        }).transpose()?;
                    page = new_page;
                    let mut current = sp.clone();
                    current.children.retain(|node| node.el().is_none_or(|element| element.name != "w:sectPrChange"));
                    items.push(Item::Section { raw: serialize_el(&current), setup: page.clone(), source_hf_refs, revision });
                }
            }
            "w:tbl" => items.push(Item::Table(imp.columns(el).unwrap_or_else(|| imp.table(el)))),
            "w:sdt" => {
                if el.find("w:docPartGallery").is_some_and(|g| g.val() == "Table of Contents") {
                    // 目录: its title stays text, the generated lines become one block.
                    let mut instr = String::new();
                    for p in el.el("w:sdtContent").into_iter().flat_map(|c| c.els("w:p")) {
                        instr.push_str(&field_scan(p).0);
                        if !instr.is_empty() { continue; }
                        let title = imp.para(p);
                        if !title.text.text.trim().is_empty() && !is_toc_line(&imp, &title) { items.push(Item::Para(title)); }
                    }
                    items.push(Item::Table(crate::toc::block(crate::toc::parse_instr(&instr).unwrap_or(3))));
                } else if let Some(c) = el.find("w:sdtContent") {
                    for n in &c.children {
                        let Node::El(e) = n else { continue };
                        match e.name.as_str() {
                            "w:p" => items.push(Item::Para(imp.para(e))),
                            "w:tbl" => items.push(Item::Table(imp.columns(e).unwrap_or_else(|| imp.table(e)))),
                            _ => {}
                        }
                    }
                }
            }
            "w:sectPr" => page = imp.sect_pr(el, &z, &main)?,
            _ => {}
        }
    }
    // Second pass: assemble items into blocks (quote/code runs, captions,
    // todo markers, heading numbers, list nesting).
    let mut doc = assemble(&mut imp, items);
    let mut toc = false;
    doc.for_each_block(|b| toc |= crate::toc::is_toc(b));
    if !toc && (doc_xml.contains("TOC") || doc_xml.contains("Table of Contents")) && source_has_toc(&z).unwrap_or(false) {
        imp.warnings.push("目录字段未导入".into());
    }
    crate::move_revision::validate(&doc).map_err(|reason| revision_unsupported(&main, reason))?;
    crate::column_revision::validate(&doc).map_err(|reason| revision_unsupported(&main, reason))?;
    if document_has_opaque_wordart(&doc.blocks) {
        imp.warnings.push("Foreign WordArt effects or warps were preserved, but their appearance may differ in rendering / 已保留外部艺术字效果或变形 XML，但渲染外观可能不同".into());
    }
    doc.tracking.enabled = track_revisions(&settings_xml);
    doc.tracking.author = revision_author(&settings_xml).unwrap_or_else(|| TrackSettings::default().author);
    page.even_odd = imp.even_odd;
    page.watermark = imp.watermark.take();
    doc.styles = modified_builtins(&styles_xml, &settings_xml, &imp.custom_styles);
    doc.styles.append(&mut imp.custom_styles);
    page.page_color = document.iter().find_map(Node::el).and_then(|root| root.el("w:background")).and_then(|bg| bg.attr("w:color"))
        .filter(|c| c.len() == 6).and_then(|c| u32::from_str_radix(c, 16).ok());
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
    crate::editor::fields::number_occurrences(&mut doc.blocks);
    Ok(ImportDocx { doc, page, missing: imp.missing, warnings: imp.warnings, extra_sections })
}

fn document_has_opaque_wordart(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| {
        let art = matches!(&block.kind, BlockKind::TextBox(textbox) if textbox.word_art.as_ref().is_some_and(|art| art.opaque_warp_xml.is_some() || !art.opaque_effect_xml.is_empty() || !art.opaque_empty_effect_runs.is_empty()));
        let table_art=if let BlockKind::Table(table)=&block.kind {table.rows.iter().flatten().any(|cell|document_has_opaque_wordart(&cell.blocks))} else {false};
        art || block.text.runs.iter().any(|run|run.marks.word_art_effect_xml.as_ref().is_some_and(|effects|!effects.is_empty())) || document_has_opaque_wordart(&block.children) || table_art
    })
}

#[derive(Default)]
struct TocComplexField {
    instruction: String,
    in_result: bool,
    valid: bool,
}

fn word_element(el: &El, local: &str) -> bool {
    is_wordprocessing_namespace(&el.namespace_uri) && el.name.rsplit(':').next() == Some(local)
}

fn word_attribute<'a>(el: &'a El, scope: &FieldNamespaceScope, local: &str) -> Result<Option<&'a str>, ImportError> {
    let mut value = None;
    for (raw, candidate) in &el.attrs {
        if scope.expanded_attribute(raw).is_some_and(|(namespace, name)| is_wordprocessing_namespace(namespace) && name == local) {
            if value.is_some() {
                return Err(ImportError::Malformed(format!("duplicate WordprocessingML attribute {local}")));
            }
            value = Some(candidate.as_str());
        }
    }
    Ok(value)
}

fn toc_instruction(instruction: &str) -> bool {
    instruction.split_ascii_whitespace().next().is_some_and(|token| token.eq_ignore_ascii_case("TOC"))
}

fn source_style_names(package: &pureoffice_opc::Package, main: &str) -> Result<FxHashMap<String, String>, ImportError> {
    let styles_part = package.rels(main).into_iter().find(|r| r.short_kind() == "styles").map(|r| r.target).unwrap_or_else(|| "word/styles.xml".into());
    let Some(xml) = package.text(&styles_part) else { return Ok(FxHashMap::default()) };
    let dom = parse_dom(&xml).map_err(|e| ImportError::Malformed(format!("{styles_part}: {e}")))?;
    let root = dom.iter().find_map(Node::el).filter(|root| word_element(root, "styles"))
        .ok_or_else(|| ImportError::Malformed(format!("{styles_part}: missing WordprocessingML styles root")))?;
    let root_scope = FieldNamespaceScope::default().nested(root);
    let mut names = FxHashMap::default();
    for style in root.children.iter().filter_map(Node::el).filter(|style| word_element(style, "style")) {
        let style_scope = root_scope.nested(style);
        let Some(id) = word_attribute(style, &style_scope, "styleId")? else { continue };
        let name = style.children.iter().filter_map(Node::el).find(|child| word_element(child, "name")).map(|name| {
            let name_scope = style_scope.nested(name);
            word_attribute(name, &name_scope, "val").map(|value| value.unwrap_or_default().to_lowercase())
        }).transpose()?.unwrap_or_default();
        names.insert(id.to_string(), name);
    }
    Ok(names)
}

fn sdt_has_toc_gallery(sdt: &El, parent_scope: &FieldNamespaceScope) -> Result<bool, ImportError> {
    let sdt_scope = parent_scope.nested(sdt);
    for properties in sdt.children.iter().filter_map(Node::el).filter(|el| word_element(el, "sdtPr")) {
        let properties_scope = sdt_scope.nested(properties);
        for object in properties.children.iter().filter_map(Node::el).filter(|el| word_element(el, "docPartObj")) {
            let object_scope = properties_scope.nested(object);
            for gallery in object.children.iter().filter_map(Node::el).filter(|el| word_element(el, "docPartGallery")) {
                let gallery_scope = object_scope.nested(gallery);
                if word_attribute(gallery, &gallery_scope, "val")?.is_some_and(|value| value.trim().eq_ignore_ascii_case("Table of Contents")) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn paragraph_uses_toc_style(p: &El, parent_scope: &FieldNamespaceScope, names: &FxHashMap<String, String>) -> Result<bool, ImportError> {
    let p_scope = parent_scope.nested(p);
    let Some(properties) = p.children.iter().filter_map(Node::el).find(|el| word_element(el, "pPr")) else { return Ok(false) };
    let properties_scope = p_scope.nested(properties);
    let Some(style) = properties.children.iter().filter_map(Node::el).find(|el| word_element(el, "pStyle")) else { return Ok(false) };
    let style_scope = properties_scope.nested(style);
    let id = word_attribute(style, &style_scope, "val")?.unwrap_or_default();
    let name = names.get(id).map(String::as_str).unwrap_or_default();
    Ok(is_toc_style(id, name))
}

struct SourceTocDetector<'a> {
    part: &'a str,
    style_names: &'a FxHashMap<String, String>,
    found: bool,
}

impl SourceTocDetector<'_> {
    fn opaque_boundary(fields: &mut [TocComplexField]) {
        if let Some(field) = fields.last_mut().filter(|field| !field.in_result && !toc_instruction(&field.instruction)) {
            field.valid = false;
        }
    }

    fn complex_field_char(&mut self, el: &El, scope: &FieldNamespaceScope, fields: &mut Vec<TocComplexField>, strict: bool) -> Result<(), ImportError> {
        match complex_field_char(el, scope) {
            ComplexFieldChar::Begin => {
                if let Some(parent) = fields.last_mut().filter(|field| !field.in_result) { parent.valid = false; }
                fields.push(TocComplexField { valid: true, ..Default::default() });
            }
            ComplexFieldChar::Separate => {
                let Some(field) = fields.last_mut() else {
                    if strict { return Err(ImportError::Unsupported(format!("{}: unmatched complex-field separator", self.part))); }
                    return Ok(());
                };
                if !field.in_result && field.valid && toc_instruction(&field.instruction) { self.found = true; }
                field.in_result = true;
            }
            ComplexFieldChar::End => {
                let Some(field) = fields.pop() else {
                    if strict { return Err(ImportError::Unsupported(format!("{}: unmatched complex-field end", self.part))); }
                    return Ok(());
                };
                if !field.in_result && field.valid && toc_instruction(&field.instruction) { self.found = true; }
            }
            ComplexFieldChar::Unknown => {}
        }
        Ok(())
    }

    fn element(&mut self, el: &El, parent_scope: &FieldNamespaceScope, fields: &mut Vec<TocComplexField>, strict: bool) -> Result<(), ImportError> {
        if self.found { return Ok(()); }
        if !is_wordprocessing_namespace(&el.namespace_uri) {
            Self::opaque_boundary(fields);
            return Ok(());
        }
        if word_element(el, "txbxContent") {
            Self::opaque_boundary(fields);
            return Ok(());
        }
        let scope = parent_scope.nested(el);
        if word_element(el, "sdt") && sdt_has_toc_gallery(el, parent_scope)? {
            self.found = true;
            return Ok(());
        }
        if word_element(el, "fldSimple") && word_attribute(el, &scope, "instr")?.is_some_and(toc_instruction) {
            self.found = true;
            return Ok(());
        }
        if word_element(el, "p") && paragraph_uses_toc_style(el, parent_scope, self.style_names)? {
            self.found = true;
            return Ok(());
        }
        if word_element(el, "tc") {
            if let Some(field) = fields.last_mut().filter(|field| !field.in_result) { field.valid = false; }
            let mut cell_fields = Vec::new();
            self.children(el, &scope, &mut cell_fields, false)?;
            return Ok(());
        }
        if word_element(el, "fldChar") {
            self.complex_field_char(el, &scope, fields, strict)?;
            return Ok(());
        }
        if el.name.rsplit(':').next() == Some("instrText") {
            if word_element(el, "instrText") {
                if let Some(field) = fields.last_mut().filter(|field| !field.in_result && field.valid) {
                    for child in &el.children {
                        if let Node::Text(text) = child { field.instruction.push_str(text); }
                    }
                }
            } else if let Some(field) = fields.last_mut().filter(|field| !field.in_result) {
                field.valid = false;
            }
            return Ok(());
        }
        self.children(el, &scope, fields, strict)
    }

    fn children(&mut self, el: &El, scope: &FieldNamespaceScope, fields: &mut Vec<TocComplexField>, strict: bool) -> Result<(), ImportError> {
        for child in el.children.iter().filter_map(Node::el) {
            self.element(child, scope, fields, strict)?;
            if self.found { break; }
        }
        Ok(())
    }
}

pub fn source_has_toc(package: &pureoffice_opc::Package) -> Result<bool, ImportError> {
    let main = package.main_part().unwrap_or_else(|| "word/document.xml".into());
    let xml = package.text(&main).ok_or_else(|| ImportError::Malformed(format!("{main}: missing main document part")))?;
    let dom = parse_dom(&xml).map_err(|e| ImportError::Malformed(format!("{main}: {e}")))?;
    let root = dom.iter().find_map(Node::el).filter(|root| word_element(root, "document"))
        .ok_or_else(|| ImportError::Malformed(format!("{main}: missing WordprocessingML document root")))?;
    let root_scope = FieldNamespaceScope::default().nested(root);
    let mut bodies = root.children.iter().filter_map(Node::el).filter(|el| word_element(el, "body"));
    let body = bodies.next()
        .ok_or_else(|| ImportError::Malformed(format!("{main}: missing WordprocessingML body")))?;
    if bodies.next().is_some() { return Err(ImportError::Malformed(format!("{main}: multiple WordprocessingML body elements"))); }
    let body_scope = root_scope.nested(body);
    let style_names = source_style_names(package, &main)?;
    let mut detector = SourceTocDetector { part: &main, style_names: &style_names, found: false };
    let mut fields = Vec::new();
    detector.children(body, &body_scope, &mut fields, true)?;
    if detector.found { return Ok(true); }
    if !fields.is_empty() { return Err(ImportError::Unsupported(format!("{main}: unclosed complex field prevents TOC detection"))); }
    Ok(false)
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
    namespace_uri: String,
    namespace_scope: Vec<(String, String)>,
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
    fn has_expanded_name(&self, namespace: &str, local: &str) -> bool {
        self.namespace_uri == namespace && self.name.rsplit(':').next() == Some(local)
    }
    fn el_ns(&self, namespace: &str, local: &str) -> Option<&El> {
        self.children.iter().find_map(|n| match n { Node::El(e) if e.has_expanded_name(namespace, local) => Some(e), _ => None })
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
    fn find_ns(&self, namespace: &str, local: &str) -> Option<&El> {
        for n in &self.children {
            if let Node::El(e) = n {
                if e.has_expanded_name(namespace, local) {
                    return Some(e);
                }
                if let Some(found) = e.find_ns(namespace, local) {
                    return Some(found);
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
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<El> = vec![El { name: "#root".into(), ..Default::default() }];
    let mut namespaces = vec![vec![("xml".into(), "http://www.w3.org/XML/1998/namespace".into())]];
    loop {
        match reader.read_event()? {
            Event::Start(e) => {
                let attrs = attrs_of(&e)?;
                let scope = nested_namespaces(namespaces.last().unwrap(), &attrs);
                namespaces.push(scope.clone());
                stack.push(El { name: name_of(e.name().as_ref()), namespace_uri: namespace_of(&reader, e.name().as_ref()), namespace_scope: scope, attrs, children: vec![] });
            }
            Event::Empty(e) => {
                let attrs = attrs_of(&e)?;
                let scope = nested_namespaces(namespaces.last().unwrap(), &attrs);
                stack.last_mut().unwrap().children.push(Node::El(El { name: name_of(e.name().as_ref()), namespace_uri: namespace_of(&reader, e.name().as_ref()), namespace_scope: scope, attrs, children: vec![] }));
            }
            Event::End(_) => {
                let el = stack.pop().ok_or_else(|| anyhow::anyhow!("unbalanced xml"))?;
                stack.last_mut().ok_or_else(|| anyhow::anyhow!("unbalanced xml"))?.children.push(Node::El(el));
                namespaces.pop();
            }
            Event::Text(t) => stack.last_mut().unwrap().children.push(Node::Text(t.unescape()?.into_owned())),
            Event::CData(t) => stack.last_mut().unwrap().children.push(Node::Text(String::from_utf8_lossy(&t.into_inner()).into_owned())),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(stack.pop().unwrap_or_default().children)
}

fn nested_namespaces(parent: &[(String, String)], attrs: &[(String, String)]) -> Vec<(String, String)> {
    let mut scope = parent.to_vec();
    for (name, value) in attrs {
        let prefix = if name == "xmlns" { Some("") } else { name.strip_prefix("xmlns:") };
        if let Some(prefix) = prefix {
            if let Some(binding) = scope.iter_mut().find(|(p, _)| p == prefix) { binding.1 = value.clone(); }
            else { scope.push((prefix.to_string(), value.clone())); }
        }
    }
    scope
}

fn namespace_of(reader: &NsReader<&[u8]>, raw: &[u8]) -> String {
    match reader.resolve_element(quick_xml::name::QName(raw)).0 {
        ResolveResult::Bound(namespace) => String::from_utf8_lossy(namespace.as_ref()).into_owned(),
        _ => String::new(),
    }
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

const WORD_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const DRAWING_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const W14_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const VML_NS: &str = "urn:schemas-microsoft-com:vml";
const WPS_NS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const WORDART_EFFECTS: [&str; 5] = ["textFill", "textOutline", "shadow", "glow", "reflection"];
const W14_ELEMENTS: [&str; 12] = ["textFill", "textOutline", "shadow", "glow", "reflection", "gradFill", "gsLst", "gs", "lin", "solidFill", "srgbClr", "alpha"];

#[derive(Clone, Default)]
struct WordArtNsFrame {
    namespace: String,
    local: String,
    prefix: String,
    in_effect: bool,
    in_warp: bool,
    is_wps_shape: bool,
    is_wordart_marker: bool,
    has_wordart: bool,
    has_namespace_mismatch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ParsedWordArtWarp { kind: WordArtWarp, amount: Option<f32>, shift: f32, opaque: bool }

fn unsupported_wordart(reason: &str) -> ImportError {
    ImportError::Unsupported(format!("艺术字内容无法由当前模型无损表示 / WordArt semantics are not representable by the current model: {reason}"))
}

fn xml_prefix(name: &[u8]) -> Option<&[u8]> {
    name.iter().position(|b| *b == b':').map(|i| &name[..i])
}

fn resolved_qname(result: ResolveResult<'_>, raw: &[u8], local: &[u8]) -> Result<(String, String, String), ImportError> {
    let prefix = xml_prefix(raw).map(std::str::from_utf8).transpose().map_err(|e| ImportError::Malformed(format!("invalid namespace prefix: {e}")))?.unwrap_or("").to_string();
    let local = std::str::from_utf8(local).map_err(|e| ImportError::Malformed(format!("invalid XML name: {e}")))?.to_string();
    let namespace = match result {
        ResolveResult::Bound(namespace) => std::str::from_utf8(namespace.as_ref()).map_err(|e| ImportError::Malformed(format!("invalid namespace URI: {e}")))?.to_string(),
        ResolveResult::Unbound if prefix.is_empty() => String::new(),
        ResolveResult::Unbound => return Err(ImportError::Malformed(format!("unbound namespace prefix: {prefix}"))),
        ResolveResult::Unknown(prefix) => return Err(ImportError::Malformed(format!("unbound namespace prefix: {}", String::from_utf8_lossy(&prefix)))),
    };
    Ok((namespace, local, prefix))
}

fn canonical_prefix(namespace: &str) -> Option<&'static str> {
    match namespace {
        WORD_NS => Some("w"),
        DRAWING_NS => Some("a"),
        W14_NS => Some("w14"),
        VML_NS => Some("v"),
        WPS_NS => Some("wps"),
        WP_NS => Some("wp"),
        MC_NS => Some("mc"),
        _ => None,
    }
}

fn canonical_namespace(prefix: &str) -> Option<&'static str> {
    match prefix {
        "w" => Some(WORD_NS),
        "a" => Some(DRAWING_NS),
        "w14" => Some(W14_NS),
        "v" => Some(VML_NS),
        "wps" => Some(WPS_NS),
        "wp" => Some(WP_NS),
        "mc" => Some(MC_NS),
        _ => None,
    }
}

fn importer_path_element(namespace: &str, local: &str) -> bool {
    let names: &[&str] = match namespace {
        WORD_NS => &["document", "body", "p", "r", "rPr", "drawing", "pict", "txbxContent", "tbl", "tr", "tc", "sdt", "sdtContent", "customXml", "smartTag", "hyperlink", "ins", "del"],
        DRAWING_NS => &["graphic", "graphicData", "spPr", "xfrm", "off", "ext", "prstGeom", "avLst", "gd", "prstTxWarp"],
        W14_NS => &W14_ELEMENTS,
        VML_NS => &["shape", "textbox", "textpath"],
        WPS_NS => &["wsp", "cNvSpPr", "spPr", "txbx", "bodyPr"],
        WP_NS => &["inline", "anchor", "simplePos", "positionH", "positionV", "posOffset", "extent", "effectExtent", "wrapNone", "wrapSquare", "wrapTight", "wrapThrough", "wrapTopAndBottom", "docPr", "cNvGraphicFramePr"],
        MC_NS => &["AlternateContent", "Choice", "Fallback"],
        _ => return false,
    };
    names.contains(&local)
}

fn inspect_wordart_start(event: &quick_xml::events::BytesStart<'_>, reader: &NsReader<&[u8]>, stack: &mut [WordArtNsFrame], reject_wordart: bool) -> Result<WordArtNsFrame, ImportError> {
    let raw = event.name();
    let (resolution, local) = reader.resolve_element(raw);
    let (namespace, local, prefix) = resolved_qname(resolution, raw.as_ref(), local.as_ref())?;
    let in_run_properties = stack.iter().any(|parent| parent.local == "rPr" && (parent.namespace == WORD_NS || parent.prefix == "w"));
    let in_textbox = stack.iter().any(|parent| parent.local == "txbxContent" && (parent.namespace == WORD_NS || parent.prefix == "w"));
    let is_warp = local == "prstTxWarp" && (namespace == DRAWING_NS || prefix == "a");
    let is_custom_warp = local == "custTxWarp" && (namespace == DRAWING_NS || prefix == "a");
    let is_effect = namespace == W14_NS && in_run_properties && !stack.last().is_some_and(|parent| parent.in_effect);
    // 水印: a VML text path directly in a header/footer `v:shape` is the
    // watermark the model keeps (`PageSetup::watermark`), not WordArt.
    let is_vml_textpath = local == "textpath" && (namespace == VML_NS || prefix == "v")
        && !(reject_wordart && stack.last().is_some_and(|parent| matches!(parent.local.as_str(), "shape" | "shapetype") && parent.namespace == VML_NS && parent.prefix == "v"));
    let in_effect = stack.last().is_some_and(|parent| parent.in_effect) || is_effect;
    if is_warp && (namespace != DRAWING_NS || prefix != "a") {
        return Err(unsupported_wordart("DrawingML preset warp uses an alternate or rebound namespace prefix / DrawingML 预设变形使用了别名或重绑定的命名空间前缀"));
    }
    if is_custom_warp && (namespace != DRAWING_NS || prefix != "a") {
        return Err(unsupported_wordart("DrawingML custom warp uses an alternate or rebound namespace prefix / DrawingML 自定义变形使用了别名或重绑定的命名空间前缀"));
    }
    if is_vml_textpath && (namespace != VML_NS || prefix != "v") {
        return Err(unsupported_wordart("VML textpath uses an alternate or rebound namespace prefix / VML textpath 使用了别名或重绑定的命名空间前缀"));
    }
    let w14_element = namespace == W14_NS || prefix == "w14";
    let wordart_w14_element = w14_element && (in_run_properties || in_effect);
    if wordart_w14_element {
        if namespace != W14_NS || prefix != "w14" {
            return Err(unsupported_wordart("W14 element uses an alternate or rebound namespace prefix / W14 元素使用了别名或重绑定的命名空间前缀"));
        }
        if !is_effect && !stack.last().is_some_and(|parent| parent.in_effect) {
            return Err(unsupported_wordart("W14 effect child is outside a recognized effect tree / W14 效果子项位于已知效果树之外"));
        }
    }
    let in_warp = stack.last().is_some_and(|parent| parent.in_warp) || is_warp || is_custom_warp;
    let element_namespace_mismatch = canonical_namespace(&prefix).is_some_and(|expected| expected != namespace)
        || canonical_prefix(&namespace).is_some_and(|expected| expected != prefix);
    let protected_hit = wordart_w14_element || in_warp || is_vml_textpath;
    let is_wps_shape = namespace == WPS_NS && local == "wsp";
    let mut frame = WordArtNsFrame {
        namespace,
        local,
        prefix,
        in_effect,
        in_warp,
        is_wps_shape,
        is_wordart_marker: false,
        has_wordart: protected_hit && is_wps_shape,
        has_namespace_mismatch: element_namespace_mismatch,
    };
    let mut expanded_attrs = HashSet::new();
    let mut namespace_mismatch = element_namespace_mismatch;
    let mut warp_preset = None;
    for attr in event.attributes().with_checks(true) {
        let attr = attr.map_err(|e| ImportError::Malformed(format!("XML attribute: {e}")))?;
        let raw_attr = attr.key.as_ref();
        if raw_attr == b"xmlns" || raw_attr.starts_with(b"xmlns:") {
            continue;
        }
        let (resolution, local) = reader.resolve_attribute(attr.key);
        let (attr_namespace, attr_local, attr_prefix) = resolved_qname(resolution, raw_attr, local.as_ref())?;
        if !expanded_attrs.insert((attr_namespace.clone(), attr_local.clone())) {
            return Err(ImportError::Malformed(format!("duplicate expanded attribute: {{{attr_namespace}}}{attr_local}")));
        }
        namespace_mismatch |= canonical_namespace(&attr_prefix).is_some_and(|expected| expected != attr_namespace)
            || canonical_prefix(&attr_namespace).is_some_and(|expected| expected != attr_prefix);
        if frame.in_effect && (attr_namespace == W14_NS || attr_prefix == "w14") && (attr_namespace != W14_NS || attr_prefix != "w14") {
            return Err(unsupported_wordart("W14 effect attribute uses an alternate or rebound namespace prefix / W14 效果属性使用了别名或重绑定的命名空间前缀"));
        }
        if frame.in_warp && (attr_namespace == DRAWING_NS || attr_prefix == "a") && (attr_namespace != DRAWING_NS || attr_prefix != "a") {
            return Err(unsupported_wordart("DrawingML warp attribute uses an alternate or rebound namespace prefix / DrawingML 变形属性使用了别名或重绑定的命名空间前缀"));
        }
        let value = attr.unescape_value().map_err(|e| ImportError::Malformed(format!("XML attribute: {e}")))?;
        if is_warp && attr_namespace.is_empty() && attr_local == "prst" { warp_preset = Some(value.into_owned()); }
    }
    frame.is_wordart_marker = wordart_w14_element || is_custom_warp || is_vml_textpath || (is_warp && warp_preset.as_deref() != Some("textNoShape"));
    if reject_wordart { frame.has_wordart = is_wps_shape && frame.is_wordart_marker; }
    if protected_hit {
        if reject_wordart && frame.is_wordart_marker {
            return Err(unsupported_wordart("WordArt in non-main document stories is not supported / 不支持非主文档故事中的艺术字"));
        }
        if !reject_wordart || frame.is_wordart_marker {
            for path_frame in stack.iter().chain(std::iter::once(&frame)) {
                if canonical_namespace(&path_frame.prefix).is_some_and(|expected| expected != path_frame.namespace)
                    || canonical_prefix(&path_frame.namespace).is_some_and(|expected| expected != path_frame.prefix)
                    || (!importer_path_element(&path_frame.namespace, &path_frame.local)
                        && !(in_textbox && path_frame.namespace == W14_NS && path_frame.prefix == "w14" && path_frame.in_effect)
                        && !(path_frame.namespace == DRAWING_NS && path_frame.prefix == "a" && path_frame.in_warp))
                {
                    return Err(unsupported_wordart("WordArt is under an importer-incompatible namespace path / 艺术字位于导入器无法识别的命名空间路径下"));
                }
            }
        }
    }
    frame.has_namespace_mismatch |= namespace_mismatch;
    if let Some(shape) = stack.iter_mut().rev().find(|frame| frame.is_wps_shape) {
        shape.has_namespace_mismatch |= namespace_mismatch;
        shape.has_wordart |= if reject_wordart { frame.is_wordart_marker } else { protected_hit };
    }
    Ok(frame)
}

fn preflight_wordart_namespaces(xml: &str, part_name: &str, reject_wordart: bool) -> Result<(), ImportError> {
    let result = preflight_wordart_namespaces_inner(xml, reject_wordart);
    result.map_err(|error| match error {
        ImportError::Unsupported(message) => ImportError::Unsupported(format!("{part_name}: {message}")),
        ImportError::Malformed(message) => ImportError::Malformed(format!("{part_name}: {message}")),
        error => error,
    })
}

fn preflight_wordart_namespaces_inner(xml: &str, reject_wordart: bool) -> Result<(), ImportError> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = true;
    let mut stack = Vec::<WordArtNsFrame>::new();
    loop {
        match reader.read_event().map_err(|e| ImportError::Malformed(format!("XML: {e}")))? {
            Event::Start(event) => {
                let frame = inspect_wordart_start(&event, &reader, &mut stack, reject_wordart)?;
                stack.push(frame);
            }
            Event::Empty(event) => {
                inspect_wordart_start(&event, &reader, &mut stack, reject_wordart)?;
            }
            Event::End(_) => {
                let frame = stack.pop().ok_or_else(|| ImportError::Malformed("unmatched closing tag".into()))?;
                if frame.is_wps_shape && frame.has_wordart && frame.has_namespace_mismatch {
                    return Err(unsupported_wordart("WordArt shape contains aliased or rebound namespace names / 艺术字形状中含有别名或重绑定的命名空间名称"));
                }
            }
            Event::DocType(_) => return Err(unsupported_wordart("DOCTYPE/DTD declarations are not supported / 不支持 DOCTYPE/DTD 声明")),
            Event::Text(text) => { text.unescape().map_err(|e| ImportError::Malformed(format!("XML text: {e}")))?; }
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(ImportError::Malformed("unclosed elements".into()));
    }
    Ok(())
}

fn header_footer_target<'a>(rels: &'a [pureoffice_opc::Rel], id: &str) -> Option<&'a str> {
    let rel = rels.iter().find(|rel| rel.id == id)?;
    (!rel.external).then_some(rel.target.as_str())
}

fn referenced_header_footer_parts(nodes: &[Node], rels: &[pureoffice_opc::Rel]) -> Vec<String> {
    fn collect(nodes: &[Node], rels: &[pureoffice_opc::Rel], out: &mut Vec<String>) {
        for node in nodes {
            let Node::El(el) = node else { continue };
            if matches!(el.name.as_str(), "w:headerReference" | "w:footerReference")
                && el.attr("w:type").is_some_and(|kind| matches!(kind, "default" | "even"))
                && let Some(id) = el.attr("r:id")
                && let Some(part) = header_footer_target(rels, id)
                && !out.iter().any(|existing| existing.as_str() == part)
            {
                out.push(part.to_string());
            }
            collect(&el.children, rels, out);
        }
    }
    let mut parts = Vec::new();
    collect(nodes, rels, &mut parts);
    parts
}

fn wordart_attrs(el: &El) -> Vec<(&str, &str)> {
    el.attrs.iter().filter(|(name, _)| name != "xmlns" && !name.starts_with("xmlns:")).map(|(name, value)| (name.as_str(), value.as_str())).collect()
}

fn wordart_element_children(el: &El) -> Result<Vec<&El>, ImportError> {
    let mut out = Vec::new();
    for child in &el.children {
        match child {
            Node::El(child) => out.push(child),
            Node::Text(text) if text.trim().is_empty() => (),
            Node::Text(_) => return Err(unsupported_wordart("unexpected text inside a WordArt warp tree / 艺术字变形树中出现意外文本")),
        }
    }
    Ok(out)
}

fn parse_wordart_warp(el: &El) -> Result<ParsedWordArtWarp, ImportError> {
    use crate::model::WordArtWarp;
    let attrs = wordart_attrs(el);
    if attrs.len() != 1 || attrs[0].0 != "prst" {
        return Err(unsupported_wordart("preset warp has unknown or missing attributes / 预设变形包含未知或缺失属性"));
    }
    let preset = attrs[0].1;
    if preset == "textPlain" {
        return Err(unsupported_wordart("textPlain is not proven equivalent to textNoShape / 尚未证明 textPlain 与 textNoShape 语义相同"));
    }
    let warp = match preset {
        "textNoShape" => WordArtWarp::None,
        "textCurveUp" => WordArtWarp::CurveUp,
        "textCurveDown" => WordArtWarp::CurveDown,
        "textWave1" => WordArtWarp::Wave,
        "textInflate" => WordArtWarp::Inflate,
        "textDeflate" => WordArtWarp::Deflate,
        _ => return Err(unsupported_wordart("unknown preset warp / 未知预设变形")),
    };
    let children = wordart_element_children(el)?;
    if children.len() != 1 || children[0].name != "a:avLst" || !wordart_attrs(children[0]).is_empty() {
        return Err(unsupported_wordart("preset warp must contain exactly one attribute-free adjustment list / 预设变形必须恰含一个无属性调整列表"));
    }
    let mut guides = HashSet::new();
    let mut amount = None;
    let mut shift = 0.;
    for guide in wordart_element_children(children[0])? {
        if guide.name != "a:gd" || !wordart_element_children(guide)?.is_empty() {
            return Err(unsupported_wordart("custom or nested warp guide / 不支持自定义或嵌套变形引导值"));
        }
        let attrs = wordart_attrs(guide);
        if attrs.len() != 2 || !attrs.iter().any(|(name, _)| *name == "name") || !attrs.iter().any(|(name, _)| *name == "fmla") {
            return Err(unsupported_wordart("warp guide has unknown or missing attributes / 变形引导值包含未知或缺失属性"));
        }
        let name = attrs.iter().find(|(name, _)| *name == "name").unwrap().1;
        let formula = attrs.iter().find(|(name, _)| *name == "fmla").unwrap().1;
        if !guides.insert(name) {
            return Err(unsupported_wordart("duplicate warp guide / 重复的变形引导值"));
        }
        let mut parts = formula.split_whitespace();
        if parts.next() != Some("val") {
            return Err(unsupported_wordart("custom warp formula / 不支持自定义变形公式"));
        }
        let value = parts.next().and_then(|v| v.parse::<i32>().ok()).filter(|_| parts.next().is_none())
            .ok_or_else(|| unsupported_wordart("warp guide must use a finite integer val formula / 变形引导值必须使用有限整数 val 公式"))?;
        match (warp, name) {
            (WordArtWarp::Wave, "adj1") => {
                let value = value as f32 / 100000.;
                if !value.is_finite() || value < 0. || value > warp.adjustment().1 {
                    return Err(unsupported_wordart("wave adjustment is outside the supported range / Wave 调整值超出支持范围"));
                }
                amount = Some(value);
            }
            (WordArtWarp::Wave, "adj2") => {
                let value = value as f32 / 100000.;
                if !value.is_finite() || !(-0.1..=0.1).contains(&value) {
                    return Err(unsupported_wordart("wave shift is outside the supported range / Wave 位移超出支持范围"));
                }
                shift = value;
            }
            (WordArtWarp::None, _) => return Err(unsupported_wordart("textNoShape cannot have adjustment guides / textNoShape 不允许包含调整引导值")),
            (WordArtWarp::Wave, _) => return Err(unsupported_wordart("unsupported wave guide name / 不支持的 Wave 引导值名称")),
            (_, "adj") => {
                let value = value as f32 / 100000.;
                if !value.is_finite() || value < 0. || value > warp.adjustment().1 {
                    return Err(unsupported_wordart("warp adjustment is outside the supported range / 变形调整值超出支持范围"));
                }
                amount = Some(value);
            }
            _ => return Err(unsupported_wordart("unsupported warp guide name / 不支持的变形引导值名称")),
        }
    }
    Ok(ParsedWordArtWarp { kind: warp, amount, shift, opaque: false })
}

fn parsed_or_opaque_wordart_warp(el: &El) -> ParsedWordArtWarp {
    parse_wordart_warp(el).unwrap_or(ParsedWordArtWarp { kind: WordArtWarp::None, amount: None, shift: 0., opaque: true })
}

fn is_wordart_effect(name: &str) -> bool {
    name.strip_prefix("w14:").is_some_and(|local| WORDART_EFFECTS.contains(&local))
}

#[derive(Clone,Debug,PartialEq)]
struct WordArtEffectNode { name:String, attrs:Vec<(String,String)>, children:Vec<WordArtEffectNode>, text:String }

fn wordart_effect_node(el:&El)->WordArtEffectNode {
    let mut attrs:Vec<_>=el.attrs.iter().filter(|(name,_)|name!="xmlns"&&!name.starts_with("xmlns:")).cloned().collect();attrs.sort();
    let mut children=Vec::new();let mut text=String::new();
    for child in &el.children {match child {Node::El(el)=>children.push(wordart_effect_node(el)),Node::Text(value) if !value.trim().is_empty()=>text.push_str(value),_=>()}}
    WordArtEffectNode{name:el.name.clone(),attrs,children,text}
}

fn wordart_effects(rpr:&El)->Vec<WordArtEffectNode> {
    rpr.children.iter().filter_map(Node::el).filter(|effect|effect.name.starts_with("w14:")).map(wordart_effect_node).collect()
}

fn expected_wordart_effects(art:&WordArt)->Vec<WordArtEffectNode> {
    let Ok(nodes)=parse_dom(&super::word_art_props(art)) else {return Vec::new()};
    nodes.iter().filter_map(Node::el).map(wordart_effect_node).collect()
}

fn wordart_runs<'a>(el: &'a El, out: &mut Vec<&'a El>) {
    if el.name == "w:r" {
        out.push(el);
        return;
    }
    for child in &el.children {
        if let Node::El(child) = child { wordart_runs(child, out); }
    }
}

fn wordart_run_size(run: &El) -> Result<Option<u32>, ImportError> {
    let Some(rpr) = run.el("w:rPr") else { return Ok(None); };
    let sizes: Vec<_> = rpr.els("w:sz").collect();
    if sizes.len() > 1 {
        return Err(unsupported_wordart("duplicate w:sz in a text run / 文字运行含重复 w:sz"));
    }
    let Some(size) = sizes.first().and_then(|size| size.attr("w:val")) else { return Ok(None); };
    let value = size.parse::<f64>().map_err(|_| unsupported_wordart("invalid WordArt font size / 艺术字字号无效"))?;
    if !value.is_finite() || value < 2. || value > 3276. || value.fract() != 0. {
        return Err(unsupported_wordart("WordArt font size must be finite, positive, and writable / 艺术字字号必须有限、为正且处于可写范围"));
    }
    let half_points = value as u32;
    let complex_sizes: Vec<_> = rpr.els("w:szCs").collect();
    if complex_sizes.len() > 1 {
        return Err(unsupported_wordart("duplicate w:szCs in a text run / 文字运行含重复 w:szCs"));
    }
    if let Some(raw) = complex_sizes.first().and_then(|size| size.attr("w:val")) {
        let complex = raw.parse::<f64>().map_err(|_| unsupported_wordart("invalid complex-script WordArt font size / 艺术字复杂文字字号无效"))?;
        if !complex.is_finite() || complex != value {
            return Err(unsupported_wordart("w:szCs differs from w:sz / w:szCs 与 w:sz 不一致"));
        }
    }
    Ok(Some(half_points))
}

fn validate_textbox_effects(content: &El, _has_warp: bool, opaque_effect_runs:&mut HashSet<usize>) -> Result<(), ImportError> {
    let Some(art)=word_art_of(content) else {
        return Ok(());
    };
    let expected=expected_wordart_effects(&art);
    let expected_size=(art.font_size*1.5).round() as u32;
    let mut runs = Vec::new();
    wordart_runs(content, &mut runs);
    let mut common_size = None;
    for run in runs {
        if run.find("w:delText").is_some() {
            return Err(unsupported_wordart("tracked-deletion text in WordArt is not preserved / 艺术字中的修订删除文字不会被保留"));
        }
        let rprs: Vec<_> = run.els("w:rPr").collect();
        if rprs.len() > 1 {
            return Err(unsupported_wordart("duplicate w:rPr in a text run / 文字运行含重复 w:rPr"));
        }
        let has_text=run.find("w:t").is_some_and(|text|!text.text_all().is_empty());
        if let Some(rpr)=rprs.first() {
            let effects=wordart_effects(rpr);
            for effect in &effects {
                if effects.iter().filter(|other|other.name==effect.name).count()>1 {
                    return Err(unsupported_wordart("duplicate W14 effect in one text run / 同一文字运行中存在重复 W14 效果"));
                }
            }
            if has_text&&effects!=expected {opaque_effect_runs.insert(run as *const El as usize);}
        } else if has_text&&!expected.is_empty() {
            opaque_effect_runs.insert(run as *const El as usize);
        }
        if has_text {
            let size = wordart_run_size(run)?.unwrap_or(expected_size);
            if common_size.is_some_and(|previous| previous != size) {
                return Err(unsupported_wordart("WordArt runs have different font sizes / 艺术字各文字运行字号不同"));
            }
            common_size = Some(size);
        }
    }
    Ok(())
}

fn count_named(el: &El, name: &str) -> usize {
    usize::from(el.name == name) + el.children.iter().filter_map(Node::el).map(|child| count_named(child, name)).sum::<usize>()
}

fn validate_wordart_dom(nodes: &[Node]) -> Result<(FxHashMap<usize, ParsedWordArtWarp>,HashSet<usize>), ImportError> {
    fn walk<'a>(el: &'a El, parent: Option<&str>, in_textbox: bool, ancestors: &mut Vec<&'a El>, warps: &mut FxHashMap<usize, ParsedWordArtWarp>, opaque_effect_runs:&mut HashSet<usize>) -> Result<(), ImportError> {
        if el.name == "v:textpath" {
            return Err(unsupported_wordart("VML textpath is not represented by the current model / 当前模型无法表示 VML textpath"));
        }
        if is_wordart_effect(&el.name) && (!in_textbox || parent != Some("w:rPr")) {
            return Err(unsupported_wordart("W14 text effects outside textbox text runs are not preserved / 文本框文字运行之外的 W14 文本效果不会被保留"));
        }
        if matches!(el.name.as_str(), "a:prstTxWarp" | "a:custTxWarp") {
            let shape = ancestors.iter().rev().find(|ancestor| ancestor.name == "wps:wsp").copied();
            let Some(shape) = shape.filter(|shape| shape.find("w:txbxContent").is_some()) else {
                return Err(unsupported_wordart("DrawingML warp is outside a supported textbox shape / DrawingML 变形位于当前支持范围之外的文本框形状"));
            };
            if count_named(shape, "a:prstTxWarp") + count_named(shape, "a:custTxWarp") != 1 {
                return Err(unsupported_wordart("duplicate DrawingML warp in one shape / 同一形状中存在重复的 DrawingML 变形"));
            }
            if el.name == "a:prstTxWarp" {
                warps.insert(el as *const El as usize, parsed_or_opaque_wordart_warp(el));
            }
        }
        if el.name == "w:txbxContent" {
            let shape = ancestors.iter().rev().find(|ancestor| matches!(ancestor.name.as_str(), "wps:wsp" | "v:shape")).copied();
            let warp_count = shape.map(|shape| count_named(shape, "a:prstTxWarp") + count_named(shape, "a:custTxWarp")).unwrap_or(0);
            if warp_count > 1 {
                return Err(unsupported_wordart("duplicate DrawingML warp in one textbox / 同一文本框中存在重复的 DrawingML 变形"));
            }
            let has_warp = shape.is_some_and(|shape| shape.find("a:prstTxWarp").is_some() || shape.find("a:custTxWarp").is_some());
            validate_textbox_effects(el, has_warp, opaque_effect_runs)?;
        }
        ancestors.push(el);
        for child in &el.children {
            if let Node::El(child) = child { walk(child, Some(&el.name), in_textbox || el.name == "w:txbxContent", ancestors, warps, opaque_effect_runs)?; }
        }
        ancestors.pop();
        Ok(())
    }
    let mut warps = FxHashMap::default();
    let mut opaque_effect_runs=HashSet::new();
    for node in nodes {
        if let Node::El(el) = node { walk(el, None, false, &mut Vec::new(), &mut warps, &mut opaque_effect_runs)?; }
    }
    Ok((warps,opaque_effect_runs))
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
    based_on: Option<String>,
    /// The style's own `w:outlineLvl` (heading level - 1; 9 = body text).
    outline: Option<u8>,
    default: bool,
    line_spacing: Option<crate::model::Paragraph>,
    indent: Option<El>,
    table_paragraph_properties: Option<bool>,
    table_default: bool,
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
        let line_spacing = s.el("w:pPr").filter(|p| p.el("w:spacing").and_then(|s| s.attr("w:line")).is_some()).map(|p| parse_paragraph_properties(p).2);
        let table_paragraph_properties = (s.attr("w:type") == Some("table")).then(|| s.el("w:pPr").into_iter().chain(s.els("w:tblStylePr").filter_map(|p| p.el("w:pPr"))).any(|p| p.children.iter().any(|node| node.el().is_some())));
        out.insert(id.to_string(), StyleInfo { name, num, based_on: s.el("w:basedOn").map(|e| e.val().to_owned()).filter(|id| root.els("w:style").any(|parent| parent.attr("w:styleId") == Some(id.as_str()) && parent.attr("w:type").unwrap_or("paragraph") == s.attr("w:type").unwrap_or("paragraph"))), outline: s.el("w:pPr").and_then(|p| p.el("w:outlineLvl")).and_then(|e| e.val().parse().ok()), default: s.attr("w:type") == Some("paragraph") && matches!(s.attr("w:default"), Some("1" | "true")), line_spacing, indent: s.el("w:pPr").and_then(|p| p.el("w:ind")).cloned(), table_paragraph_properties, table_default: s.attr("w:type") == Some("table") && matches!(s.attr("w:default"), Some("1" | "true")) });
    }
    if let Some(ppr) = root.el("w:docDefaults").and_then(|d| d.el("w:pPrDefault")).and_then(|d| d.el("w:pPr")) {
        out.insert(String::new(), StyleInfo { name: String::new(), num: None, based_on: None, outline: None, default: false, line_spacing: Some(parse_paragraph_properties(ppr).2), indent: ppr.el("w:ind").cloned(), table_paragraph_properties: None, table_default: false });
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

impl Lvl {
    /// Numbered, or with bullets.
    fn ordered(&self) -> bool { self.fmt != "bullet" && !self.text.chars().all(|c| "•◦▪●○■-–".contains(c)) }
}

/// What numbering.xml gives us about one numId.
#[derive(Default)]
struct Numbering {
    /// ilvl → level definition (fmt/lvlText/start after overrides).
    lvls: FxHashMap<u32, Lvl>,
    /// ilvl → explicit start (kept for the Ordered seq path).
    starts: FxHashMap<u32, u32>,
    /// Its abstractNum, which the lists that go on from each other share.
    of: u32,
}

impl Numbering {
    /// Whether the items of a level are numbered: a list can have numbers at one and bullets at
    /// another. A level it says nothing about is like the others.
    fn ordered(&self, ilvl: u32) -> bool {
        self.lvls.get(&ilvl).map_or_else(|| self.lvls.values().all(Lvl::ordered), Lvl::ordered)
    }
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
        out.insert(id, Numbering { lvls, starts, of: abs_id });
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

fn doc_var(xml: &str, name: &str) -> Option<String> {
    let dom = parse_dom(xml).ok()?;
    let root = dom.iter().find_map(Node::el)?;
    root.els("w:docVars")
        .flat_map(|vars| vars.els("w:docVar"))
        .find(|var| var.attr("w:name") == Some(name))
        .and_then(|var| var.attr("w:val"))
        .map(str::to_owned)
}

fn revision_author(xml: &str) -> Option<String> {
    doc_var(xml, "PureOffice.RevisionAuthor")
}

pub(super) fn section_header_footer_refs(source: &pureoffice_opc::Package) -> Vec<(String, SectionHeaderFooterRefs)> {
    let Some(main) = source.main_part() else { return vec![]; };
    let Some(xml) = source.text(&main) else { return vec![]; };
    let Ok(dom) = parse_dom(&xml) else { return vec![]; };
    let Some(body) = dom.iter().find_map(Node::el).and_then(|root| root.el("w:body")) else { return vec![]; };
    let rels = source.rels(&main);
    let mut effective: SectionHeaderFooterRefs = Default::default();
    let mut sections = vec![];
    for node in &body.children {
        let Some(node) = node.el() else { continue; };
        let section = match node.name.as_str() {
            "w:p" => node.el("w:pPr").and_then(|properties| properties.el("w:sectPr")),
            "w:sectPr" => Some(node),
            _ => None,
        };
        let Some(section) = section else { continue; };
        for (index, (kind, slot)) in super::HEADER_FOOTER_SLOTS.iter().enumerate() {
            for reference in section.els(if *kind == "header" { "w:headerReference" } else { "w:footerReference" }) {
                if reference.attr("w:type") == Some(*slot)
                    && let Some(id) = reference.attr("r:id").filter(|id| header_footer_target(&rels, id).is_some())
                {
                    effective[index] = Some(id.to_string());
                }
            }
        }
        sections.push((serialize_el(section), effective.clone()));
    }
    sections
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

fn serialize_wordart_fragment(e: &El) -> String {
    fn write(e: &El, out: &mut String, root: bool) {
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
        out.push('<');
        out.push_str(&e.name);
        if root {
            for (prefix, uri) in &e.namespace_scope {
                let declaration=if prefix.is_empty(){"xmlns".to_string()}else{format!("xmlns:{prefix}")};
                if prefix == "xml" || e.attrs.iter().any(|(name, _)| name == &declaration) { continue; }
                if prefix.is_empty() { out.push_str(&format!(" xmlns=\"{}\"", esc(uri))); }
                else { out.push_str(&format!(" xmlns:{prefix}=\"{}\"", esc(uri))); }
            }
        }
        for (name, value) in &e.attrs { out.push_str(&format!(" {name}=\"{}\"", esc(value))); }
        if e.children.is_empty() { out.push_str("/>"); return; }
        out.push('>');
        for child in &e.children {
            match child {
                Node::Text(text) => out.push_str(&esc(text)),
                Node::El(child) => write(child, out, false),
            }
        }
        out.push_str(&format!("</{}>", e.name));
    }
    let mut out = String::new();
    write(e, &mut out, true);
    out
}

fn serialize_wordart_effect_set(rpr:&El)->String {
    let mut out=String::from("<w:rPr xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">");
    for effect in rpr.children.iter().filter_map(Node::el).filter(|effect|effect.name.starts_with("w14:")) {out.push_str(&serialize_wordart_fragment(effect));}
    out.push_str("</w:rPr>");out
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

pub(crate) fn to_roman(mut n: u32, upper: bool) -> String {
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

pub(crate) fn chinese(mut n: u32) -> String {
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
    move_revision: Option<MoveRevision>,
    text: RichText,
    style: Option<String>,
    /// (numId, ilvl) for list items.
    num: Option<(u32, u32)>,
    /// The number a numbered item shows, and whether it is the first of its numId.
    number: Option<(u32, bool)>,
    /// `w:outlineLvl` on the paragraph itself (heading level - 1).
    outline: Option<u8>,
    align: Align,
    bg: Option<ColorName>,
    para: crate::model::Paragraph,
    paragraph_format_revision: Option<crate::model::ParagraphFormatRevision>,
    paragraph_mark: Option<crate::model::Tracked>,
    /// The revision of the end of the paragraph before it.
    after: Option<Tracked>,
    /// A paragraph border-bottom (our Divider export).
    divider: bool,
    /// `w:keepNext`: on a picture paragraph, the caption below belongs to it.
    keep_next: bool,
    /// Multilevel label was baked into `text`: heading numbers are fixed,
    /// `seq_auto` must not regenerate them.
    baked: bool,
    /// Contains a page break run.
    page_breaks: Vec<Option<Tracked>>,
    /// Runs carried an image (drawing); emitted as its own block.
    images: Vec<ImageSpec>,
    section_break: bool,
    /// 文本框 runs (task-35): each becomes its own TextBox block.
    textboxes: Vec<(crate::model::TextBox, RichText)>,
    /// 图表 (`c:chart` graphic frames) in the paragraph.
    charts: Vec<crate::model::ChartBlock>,
    /// 样式 / 段落边框 / 制表位 / 首字下沉.
    ext: Option<Box<crate::model::ParaExt>>,
}

impl Default for Para {
    fn default() -> Self {
        Para { move_revision: None, after: None, text: RichText::default(), style: None, num: None, number: None, outline: None, align: Align::Left, bg: None, para: crate::model::Paragraph::default(), paragraph_format_revision: None, paragraph_mark: None, divider: false, keep_next: false, baked: false, page_breaks: vec![], images: vec![], section_break: false, textboxes: vec![], charts: vec![], ext: None }
    }
}

/// `w:pBdr` → 段落边框 (one line style; the sides that have a line).
fn para_borders(b: &El) -> Option<crate::model::ParaBorders> {
    let sides: Vec<_> = ["w:top", "w:left", "w:bottom", "w:right"].iter().map(|k| b.el(k).and_then(|e| crate::page::BorderLine::from_attrs(e.attr("w:val"), e.attr("w:sz"), e.attr("w:space"), e.attr("w:color")))).collect();
    let line = sides.iter().flatten().next().copied()?;
    Some(crate::model::ParaBorders { line, sides: [sides[0].is_some(), sides[1].is_some(), sides[2].is_some(), sides[3].is_some()] })
}

/// `w:tabs` → 制表位 (cleared stops dropped).
fn tab_stops(t: &El) -> Vec<crate::model::TabStop> {
    let mut out: Vec<_> = t.els("w:tab").filter_map(|e| {
        let align = crate::model::TabAlign::of(e.attr("w:val")?)?;
        let pos = e.attr("w:pos")?.parse::<f32>().ok()? / 15.;
        Some(crate::model::TabStop { pos, align, leader: crate::model::TabLeader::of(e.attr("w:leader").unwrap_or("none")) })
    }).collect();
    out.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    out
}

/// styles.xml's custom paragraph styles (`w:customStyle="1"`) → 样式.
fn custom_styles(xml: &str) -> Vec<crate::model::StyleDef> {
    paragraph_styles(xml, true)
}

/// 正文 and 标题 1–3 as styles.xml has them, under our ids.
pub(super) fn builtin_defs(xml: &str) -> Vec<crate::model::StyleDef> {
    let mut all = paragraph_styles(xml, false);
    all.retain(|s| crate::editor::styles::builtin_level(&s.id).is_some());
    all
}

/// The built-in 样式 modified here: the definitions our save noted in the
/// settings, with what another program has changed in styles.xml since.
/// Another file's own 正文 / 标题 n say nothing about our paragraphs (their
/// look isn't on them), so those aren't taken for changes.
fn modified_builtins(styles_xml: &str, settings_xml: &str, custom: &[crate::model::StyleDef]) -> Vec<crate::model::StyleDef> {
    let noted = doc_var(settings_xml, super::STYLES_VAR).and_then(|v| serde_json::from_str::<Vec<crate::model::StyleDef>>(&v).ok()).unwrap_or_default();
    let mut out: Vec<crate::model::StyleDef> = vec![];
    for d in noted { if crate::editor::styles::builtin_level(&d.id).is_some() && out.iter().all(|s| s.id != d.id) { out.push(d); } }
    if out.is_empty() { return out }
    let written = builtin_defs(&super::styles_xml(&[&out[..], custom].concat(), &[]));
    let now = builtin_defs(styles_xml);
    let of = |list: &[crate::model::StyleDef], id: &str| list.iter().find(|s| s.id == id).cloned();
    out.into_iter().map(|d| match (of(&written, &d.id), of(&now, &d.id)) {
        (Some(written), Some(now)) => crate::editor::styles::changed_since(d, &written, &now),
        _ => d,
    }).collect()
}

/// The paragraph styles of styles.xml, the custom ones or the built-ins.
fn paragraph_styles(xml: &str, customs: bool) -> Vec<crate::model::StyleDef> {
    let Ok(dom) = parse_dom(xml) else { return vec![] };
    let Some(root) = dom.iter().find_map(Node::el) else { return vec![] };
    let custom = |s: &El| matches!(s.attr("w:customStyle"), Some("1" | "true"));
    // Word's built-ins go by their names (a Chinese Word gives them the ids
    // `1`, `2`, `a`…); ours are Heading1–9 and Normal.
    let parent = |id: &str| {
        let name = root.els("w:style").find(|p| p.attr("w:styleId") == Some(id) && !custom(p)).and_then(|p| p.el("w:name")).map(|n| n.val()).unwrap_or_default();
        match named_level(name) { Some(l) => format!("Heading{l}"), None if name.eq_ignore_ascii_case("normal") => "Normal".into(), None => id.to_string() }
    };
    root.els("w:style").filter(|s| s.attr("w:type").unwrap_or("paragraph") == "paragraph" && custom(s) == customs).filter_map(|s| {
        let id = s.attr("w:styleId")?;
        let id = if customs { id.to_string() } else { parent(id) };
        let ppr = s.el("w:pPr");
        let rpr = s.el("w:rPr");
        let twips = |e: Option<&El>, a: &str| e.and_then(|e| e.attr(a)).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 15.);
        let spacing = ppr.and_then(|p| p.el("w:spacing"));
        let ind = ppr.and_then(|p| p.el("w:ind"));
        let flag = |name: &str| rpr.and_then(|r| r.el(name)).map(|e| !matches!(e.attr("w:val"), Some("0" | "false" | "off")));
        Some(crate::model::StyleDef {
            name: s.el("w:name").map(|n| n.val().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone()),
            based_on: s.el("w:basedOn").map(|b| parent(b.val())),
            font: rpr.and_then(|r| r.el("w:rFonts")).and_then(|f| f.attr("w:eastAsia").or(f.attr("w:ascii"))).map(str::to_string),
            size: rpr.and_then(|r| r.el("w:sz")).and_then(|e| e.val().parse::<f32>().ok()).map(|v| v / 2.),
            color: rpr.and_then(|r| r.el("w:color")).and_then(|e| u32::from_str_radix(e.val(), 16).ok()),
            bold: flag("w:b"), italic: flag("w:i"),
            align: ppr.and_then(|p| p.el("w:jc")).map(|e| e.val().to_string()),
            space_before: twips(spacing, "w:before"), space_after: twips(spacing, "w:after"),
            line_spacing: spacing.filter(|e| e.attr("w:lineRule").is_none_or(|r| r == "auto")).and_then(|e| e.attr("w:line")).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 240.),
            indent_left: twips(ind, "w:left"), indent_first: twips(ind, "w:firstLine"),
            id,
        })
    }).collect()
}

impl Para {
    fn revised(&self) -> bool {
        self.paragraph_mark.is_some() || self.paragraph_format_revision.is_some() || self.text.runs.iter().any(|r| r.marks.tracked.is_some() || r.marks.format_revision.is_some())
    }

    /// Whether the first `cut` bytes, which the model has otherwise, can go: no revision is
    /// lost, as they have none or came (or go) with an end that makes this a paragraph.
    fn revision_spares(&self, cut: usize) -> bool {
        let cut = || self.text.spans().filter(|(r, _)| r.start < cut).map(|(_, m)| m);
        if cut().all(|m| m.tracked.is_none() && m.format_revision.is_none()) { return true }
        let with = |end: &Tracked| cut().all(|m| m.format_revision.is_none() && m.tracked.as_ref().is_some_and(|t| crate::editor::revise::same_change(t, end)));
        let whole = |end: &Tracked| self.text.runs.iter().all(|r| r.marks.tracked.as_ref().is_some_and(|t| t.kind == end.kind));
        self.after.as_ref().is_some_and(with) || self.paragraph_mark.as_ref().is_some_and(|end| with(end) && whole(end))
    }

    /// As a caption it has no revision apart from that of the `picture`.
    fn goes_with(&self, picture: &Block) -> bool {
        let Some(mark) = &picture.paragraph_mark else { return !self.revised() };
        let same = |t: &Option<Tracked>| t.as_ref().is_some_and(|t| crate::editor::revise::same_change(t, mark));
        same(&self.paragraph_mark) && self.paragraph_format_revision.is_none() && self.text.runs.iter().all(|r| same(&r.marks.tracked) && r.marks.format_revision.is_none())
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
    /// The w:ins / w:del its run is in.
    tracked: Option<Tracked>,
}

enum Item {
    Para(Para),
    /// Already assembled (table / grid / callout).
    Table(Block),
    /// A `w:pPr/w:sectPr` section break (task-30): this paragraph ends a
    /// section; raw keeps the sectPr verbatim, setup the parsed page.
    Section { raw: String, setup: PageSetup, source_hf_refs: Option<Box<SectionHeaderFooterRefs>>, revision: Option<SectionRevision> },
}

enum Seg {
    T(String, Marks),
    Img(ImageSpec),
    /// 文本框/形状 (task-35): `wps:wsp`/`v:shape` with `w:txbxContent`.
    TBox(crate::model::TextBox, RichText),
    Chart(crate::model::ChartBlock),
    /// A `w:br w:type="page"` inside the paragraph, and the revision it is.
    PageBreak(Option<Tracked>),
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
    wordart_warps: FxHashMap<usize, ParsedWordArtWarp>,
    wordart_effect_runs: HashSet<usize>,
    /// w:id → 批注 (from comments.xml); the anchor marks quote this id.
    comments: FxHashMap<String, Comment>,
    /// w:id → raw `<footnote>` / `<endnote>` inline XML (body `w:p`s verbatim).
    footnotes: FxHashMap<String, String>,
    endnotes: FxHashMap<String, String>,
    /// `w:evenAndOddHeaders` in settings.xml.
    even_odd: bool,
    /// Last seen parts: Word's sectPr inherits missing
    /// header/footer references from the previous section.
    last_header: Option<HeaderFooter>,
    last_footer: Option<HeaderFooter>,
    last_even_header: Option<HeaderFooter>,
    last_even_footer: Option<HeaderFooter>,
    last_header_first: Option<HeaderFooter>,
    last_footer_first: Option<HeaderFooter>,
    /// Raw sectPr XML of sections before the last (single-PageSetup model).
    extra_sections: Vec<String>,
    /// comment ids whose range is currently open (inside the walk).
    open_comments: Vec<String>,
    /// 书签 open in the paragraph being walked: (w:id, name).
    open_bookmarks: Vec<(String, String)>,
    /// 拼音指南 read so far: each gets its own id.
    rubies: u32,
    /// The enclosing w:ins/w:del for runs being walked (task-30).
    cur_track: Option<crate::model::Tracked>,
    /// The revision of the end of the last paragraph read.
    last_end: Option<Tracked>,
    /// The last number shown at each level of the numIds met so far.
    list_counts: FxHashMap<u32, [Option<u32>; 9]>,
    /// The number of each list item made.
    list_numbers: FxHashMap<BlockId, u32>,
    /// The abstractNum of each list item.
    list_ids: FxHashMap<BlockId, u32>,
    /// Multilevel counter state: numId → [counters; 9] and which are live.
    counters: FxHashMap<u32, [u32; 9]>,
    counters_seen: FxHashMap<u32, [bool; 9]>,
    warnings: Vec<String>,
    missing: usize,
    opts: &'a ImportOptions<'a>,
    /// 水印 found in a header part (document-wide in the model).
    watermark: Option<crate::page::Watermark>,
    /// styles.xml's custom paragraph styles.
    custom_styles: Vec<crate::model::StyleDef>,
}

impl Imp<'_> {
    // ---------- paragraph ----------

    fn table_style_has_paragraph_properties(&self, table: &El) -> bool {
        let mut id = table.el("w:tblPr").and_then(|p| p.el("w:tblStyle")).map(|s| s.val().to_owned()).filter(|id| self.styles.get(id).is_some_and(|s| s.table_paragraph_properties.is_some())).or_else(|| self.styles.iter().find(|(_, s)| s.table_default).map(|(id, _)| id.clone()));
        for _ in 0..self.styles.len() {
            let Some(current) = id.take().and_then(|id| self.styles.get(&id)) else { break };
            if current.table_paragraph_properties == Some(true) { return true; }
            id = current.based_on.clone();
        }
        false
    }

    fn inherits_style_indent(&self, ppr: Option<&El>) -> bool {
        let direct = ppr.and_then(|p| p.el("w:ind"));
        let mut seen = HashSet::new();
        let mut inherits = |style: &StyleInfo| style.indent.as_ref().is_some_and(|ind| ind.attrs.iter().any(|(name, value)| name != "xmlns" && !name.starts_with("xmlns:") && seen.insert(name.clone()) && direct.and_then(|ind| ind.attr(name)).is_none() && !(matches!(name.as_str(), "w:left" | "w:right" | "w:firstLine") && value.parse::<i32>() == Ok(0))));
        let mut id = ppr.and_then(|p| p.el("w:pStyle")).map(|s| s.val().to_owned()).or_else(|| self.styles.iter().find(|(_, s)| s.default).map(|(id, _)| id.clone()));
        for _ in 0..self.styles.len() {
            let Some(current) = id.take().and_then(|id| self.styles.get(&id)) else { break };
            if inherits(current) { return true; }
            id = current.based_on.clone();
        }
        self.styles.get("").is_some_and(inherits)
    }

    /// The heading level (1–9) a style gives: 标题 n itself or, for a style
    /// 基于 one, that heading's unless a nearer `w:outlineLvl` says otherwise.
    fn style_level(&self, id: &str) -> Option<u8> {
        let (mut id, mut outline) = (id.to_string(), None);
        for _ in 0..self.styles.len() {
            let style = self.styles.get(&id)?;
            if let Some(l) = named_level(&id).or_else(|| named_level(&style.name)) { return outline.map_or(Some(l), |o: u8| (o < 9).then_some(o + 1)); }
            outline = outline.or(style.outline);
            id = style.based_on.clone()?;
        }
        None
    }

    fn inherited_line_spacing(&self, style: Option<&str>) -> Option<crate::model::Paragraph> {
        let mut id = style.map(str::to_owned).or_else(|| self.styles.iter().find(|(_, s)| s.default).map(|(id, _)| id.clone()));
        for _ in 0..self.styles.len() {
            let Some(current) = id.take().and_then(|id| self.styles.get(&id)) else { break };
            if let Some(spacing) = current.line_spacing { return Some(spacing); }
            id = current.based_on.clone();
        }
        self.styles.get("").and_then(|s| s.line_spacing).filter(|p| p.absolute_line_spacing.is_some())
    }

    fn para(&mut self, p: &El) -> Para {
        let mut out = Para { after: self.last_end.take(), ..Default::default() };
        // Bookmarks are modelled per paragraph.
        self.open_bookmarks.clear();
        if let Some(spacing) = self.inherited_line_spacing(p.el("w:pPr").and_then(|p| p.el("w:pStyle")).map(|s| s.val())) {
            out.para.line_spacing = spacing.line_spacing; out.para.absolute_line_spacing = spacing.absolute_line_spacing;
        }
        if let Some(ppr) = p.el("w:pPr") {
            out.section_break = ppr.el("w:sectPr").is_some();
            if let Some(s) = ppr.el("w:pStyle") {
                out.style = Some(s.val().to_string());
            }
            let mut ext = crate::model::ParaExt { style: out.style.clone().filter(|id| self.custom_styles.iter().any(|s| s.id == *id)), ..Default::default() };
            ext.borders = ppr.el("w:pBdr").and_then(para_borders);
            ext.tabs = ppr.el("w:tabs").map(tab_stops).unwrap_or_default();
            if let Some(f) = ppr.el("w:framePr").filter(|f| matches!(f.attr("w:dropCap"), Some("drop" | "margin"))) {
                ext.drop_cap = Some(crate::model::DropCap { lines: f.attr("w:lines").and_then(|v| v.parse().ok()).unwrap_or(3).clamp(1, 10), margin: f.attr("w:dropCap") == Some("margin"), font: None, distance: f.attr("w:hSpace").and_then(|v| v.parse::<f32>().ok()).map_or(0., |v| v / 15.) });
            }
            out.ext = (ext != Default::default()).then(|| Box::new(ext));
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
                Some("both") => Align::Justify,
                _ => Align::Left,
            };
            if let Some(shd) = ppr.el("w:shd") { out.bg = shd.attr("w:fill").and_then(bg_name); }
            if let Some(ind) = ppr.el("w:ind") {
                out.para.indent_left = ind.attr("w:left").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 15.;
                out.para.indent_right = ind.attr("w:right").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 15.;
                out.para.indent_first = ind.attr("w:firstLine").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 15.;
            }
            if let Some(spacing) = ppr.el("w:spacing") {
                out.para.space_before = spacing.attr("w:before").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 15.;
                out.para.space_after = spacing.attr("w:after").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 15.;
                if let Some(line) = spacing.attr("w:line") {
                    out.para.absolute_line_spacing = crate::model::AbsoluteLineSpacing::parse(spacing.attr("w:lineRule").unwrap_or("auto"), line);
                    out.para.line_spacing = if out.para.absolute_line_spacing.is_some() { 0. } else { line.parse::<f32>().unwrap_or(0.) / 240. };
                }
            }
            if let Some(change) = ppr.el("w:pPrChange") {
                let previous = change.el("w:pPr");
                let (align, bg, mut para) = previous.map(parse_paragraph_properties).unwrap_or_default();
                if previous.and_then(|p| p.el("w:spacing")).and_then(|s| s.attr("w:line")).is_none()
                    && let Some(inherited) = self.inherited_line_spacing(None)
                {
                    para.line_spacing = inherited.line_spacing; para.absolute_line_spacing = inherited.absolute_line_spacing;
                }
                out.paragraph_format_revision = Some(crate::model::ParagraphFormatRevision {
                    metadata: crate::model::RevisionMetadata { id: change.attr("w:id").unwrap_or_default().into(), author: change.attr("w:author").unwrap_or_default().into(), date: change.attr("w:date").unwrap_or_default().into() },
                    previous: crate::model::ParagraphFormat { align, bg, para },
                });
            }
            if let Some(rpr) = ppr.el("w:rPr") {
                for (name, kind) in [("w:ins", crate::model::TrackKind::Ins), ("w:del", crate::model::TrackKind::Del)] {
                    if let Some(mark) = rpr.el(name) {
                        out.paragraph_mark = Some(crate::model::Tracked { kind, id: mark.attr("w:id").unwrap_or_default().into(), author: mark.attr("w:author").unwrap_or_default().into(), date: mark.attr("w:date").unwrap_or_default().into() });
                    }
                }
            }
            out.divider = ppr.el("w:pBdr").is_some_and(|b| b.el("w:bottom").is_some_and(|b| !matches!(b.attr("w:val"), Some("none" | "nil"))));
            out.keep_next = ppr.el("w:keepNext").is_some_and(|k| !matches!(k.attr("w:val"), Some("0" | "false" | "off")));
        }
        let mut segs: Vec<Seg> = vec![];
        let mut fld: Option<Field> = None;
        self.walk(&p.children, None, &mut segs, &mut fld);
        for s in segs {
            match s {
                Seg::T(t, m) => out.text.push(&t, m),
                Seg::Img(i) => out.images.push(i),
                Seg::TBox(tb, mut body) => { forget_regular(&mut body); out.textboxes.push((tb, body)) }
                Seg::Chart(c) => out.charts.push(c),
                Seg::PageBreak(t) => if out.page_breaks.last() != Some(&t) { out.page_breaks.push(t); },
            }
        }
        // 独立成行: an equation alone in its paragraph stands where `m:jc` says, else in the middle.
        if out.text.text == "\u{fffc}" && let Some(m) = p.find("m:oMathPara") {
            out.align = match m.el("m:oMathParaPr").and_then(|p| p.el("m:jc")).and_then(|j| j.attr("m:val")) { Some("left") => Align::Left, Some("right") => Align::Right, _ => Align::Center };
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
        // Counted here, where paragraphs come in the order of the document: those in a table are
        // made into blocks before the ones around it.
        out.number = out.num.and_then(|(num, ilvl)| self.count_item(num, ilvl));
        self.last_end = out.paragraph_mark.clone();
        out
    }

    /// Word counts a numId on over whatever stands between its items, each level from its start
    /// again after an item of one above it.
    fn count_item(&mut self, num: u32, ilvl: u32) -> Option<(u32, bool)> {
        let n = self.numbering.get(&num)?;
        let (ordered, start) = (n.ordered(ilvl), n.starts.get(&ilvl).copied().unwrap_or(1));
        let first = !self.list_counts.contains_key(&num);
        let counts = self.list_counts.entry(num).or_default();
        let level = (ilvl as usize).min(8);
        if !ordered { counts[level..].fill(None); return None }
        let number = counts[level].map_or(start, |n| n.saturating_add(1));
        counts[level] = Some(number);
        counts[level + 1..].fill(None);
        Some((number, first))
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
            let mut para = self.para(p);
            forget_regular(&mut para.text);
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
                "w:smartTag" | "w:proofErr" | "w:customXml" => self.walk(&e.children, link, out, fld),
                // Word's own hidden ones (_Toc, _GoBack) are regenerated / dropped.
                "w:bookmarkStart" => if let (Some(id), Some(name)) = (e.attr("w:id"), e.attr("w:name")) && !name.starts_with("_Toc") && name != "_GoBack" && crate::editor::fields::valid_bookmark(name) {
                    self.open_bookmarks.push((id.to_string(), name.to_string()));
                },
                "w:bookmarkEnd" => if let Some(id) = e.attr("w:id") { self.open_bookmarks.retain(|(b, _)| b != id); },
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
                    FieldOp::Field => { let at = out.len(); self.walk(&e.children, link, out, fld); mark_field(out, at, e.attr("w:instr").unwrap_or_default(), link); }
                    FieldOp::Xe(entry) => mark_xe(out, &entry),
                    FieldOp::Enclose(shape, text) => out.push(enclosed(&[], 0, shape, &text, link)),
                    FieldOp::Drop => {}
                },
                "m:oMath" | "m:oMathPara" => {
                    let mut m = marks_of(None, link);
                    // OMML → LaTeX; falls back to the raw text when nothing
                    // recognisable is inside.
                    let latex = crate::docx::omml::omml_to_latex_el(e);
                    let src = if latex.is_empty() { e.text_all() } else { latex };
                    m.inline = Some(crate::docxml::to_inline(InlineKind::Equation(src)));
                    self.anchor(&mut m);
                    out.push(Seg::T("\u{fffc}".into(), m));
                }
                _ => {}
            }
        }
    }

    /// One warning for any footnote/endnote seen (raw-preserve import).
    /// One warning for any w:ins/w:del seen (raw-preserve import).
    /// One `w:r`: marks from rPr, then its content children.
    fn wordart_marks(&self,run:&El,link:Option<&str>)->Marks {
        let rpr=run.el("w:rPr");
        let mut marks=marks_of(rpr,link);
        if self.wordart_effect_runs.contains(&(run as *const El as usize)) {
            marks.word_art_effect_xml=Some(rpr.into_iter().flat_map(|rpr|rpr.children.iter().filter_map(Node::el)).filter(|effect|effect.name.starts_with("w14:")).map(serialize_wordart_fragment).collect());
        }
        marks
    }

    /// The comment and the bookmarks open here tag every run and equation they cover.
    fn anchor(&self, m: &mut Marks) {
        if let Some(id) = self.open_comments.first() {
            m.comment = Some(id.clone());
        }
        if !self.open_bookmarks.is_empty() {
            // Every bookmark open here, overlapping ones included.
            let mut names: Vec<&str> = vec![];
            for (_, n) in &self.open_bookmarks { if !names.contains(&n.as_str()) { names.push(n); } }
            let names = names.join(" ");
            m.ext_mut(|e| e.bookmark = Some(names));
        }
    }

    fn run(&mut self, r: &El, link: Option<&str>, out: &mut Vec<Seg>, fld: &mut Option<Field>) {
        let mut m = self.wordart_marks(r, link);
        if let Some(change) = r.el("w:rPr").and_then(|rpr| rpr.el("w:rPrChange")) {
            let previous = marks_of(change.el("w:rPr"), None);
            m.format_revision = Some(crate::model::RunFormatRevision {
                metadata: crate::model::RevisionMetadata { id: change.attr("w:id").unwrap_or_default().into(), author: change.attr("w:author").unwrap_or_default().into(), date: change.attr("w:date").unwrap_or_default().into() },
                previous: Box::new(previous),
            });
        }
        // w:ins/w:del runs keep the tracked-change marks the walk set.
        m.tracked = self.cur_track.clone();
        self.anchor(&mut m);
        for n in &r.children {
            let Node::El(c) = n else { continue };
            match c.name.as_str() {
                // 拼音指南: the base runs carry the reading.
                "w:ruby" => {
                    let reading = c.el("w:rt").map(|rt| rt.text_all()).unwrap_or_default();
                    let mut base = vec![];
                    if let Some(b) = c.el("w:rubyBase") { for r2 in b.children.iter().filter_map(Node::el).filter(|e| e.name == "w:r") { self.run(r2, link, &mut base, fld); } }
                    self.rubies += 1;
                    for s in &mut base { if let Seg::T(t, m2) = s && !t.is_empty() && !reading.trim().is_empty() { m2.ext_mut(|e| { e.ruby = Some(reading.trim().to_string()); e.ruby_id = Some(self.rubies); }); } }
                    out.extend(base);
                }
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
                "w:tab" => out.push(Seg::T("\t".into(), m.clone())),
                "w:br" => {
                    if c.attr("w:type") == Some("page") {
                        out.push(Seg::PageBreak(m.tracked.clone()));
                    } else {
                        out.push(Seg::T("\n".into(), m.clone()));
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
                    } else if let Some(chart) = self.chart_of(c) {
                        out.push(Seg::Chart(chart));
                    } else if let Some(mut img) = (if c.name=="w:drawing" { Some(c) } else { c.find("w:drawing") })
                        .and_then(|d| self.drawing(d))
                        .or_else(|| (if c.name=="w:pict" { Some(c) } else { c.find("w:pict") }).and_then(|p| self.pict(p)))
                    {
                        img.tracked = self.cur_track.clone();
                        out.push(Seg::Img(img));
                    }
                }
                "w:instrText" | "w:delInstrText" => {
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
                            let blank = !out.iter().skip(f.segs).any(|s| matches!(s, Seg::T(t, _) if !t.is_empty()));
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
                                FieldOp::Field => mark_field(out, f.segs, &f.instr, link),
                                FieldOp::Xe(entry) => { out.truncate(f.segs); mark_xe(out, &entry); }
                                FieldOp::Enclose(shape, text) => { let s = enclosed(out, f.segs, shape, &text, link); out.truncate(f.segs); out.push(s); }
                                FieldOp::Drop => out.truncate(f.segs),
                            }
                            // Inserted or deleted without a result: so is what stands in for it.
                            if blank { for s in out.iter_mut().skip(f.segs) { if let Seg::T(_, m) = s { m.tracked = self.cur_track.clone(); } } }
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
        Some(ImageSpec { src: target, external, cx: (cx as u32), cy: (cy as u32), crop, wrap, tracked: None })
    }

    /// 文本框/形状 (task-35): a w:drawing/w:pict containing w:txbxContent.
    /// DrawingML (wps:wsp > a:prstGeom + solidFill + ln) or VML (v:shape
    /// style + fillcolor/strokecolor); body = the txbxContent's w:p runs.
    fn textbox_of(&mut self, d: &El) -> Option<(crate::model::TextBox, RichText)> {
        // A bare preset shape (no text) imports as an empty-bodied shape;
        // pictures, charts and groups keep their own paths.
        let content = match d.find("w:txbxContent") {
            Some(c) => Some(c),
            None if d.find("wps:wsp").is_some() && d.find("pic:pic").is_none() && d.find("c:chart").is_none() && d.find("wpg:wgp").is_none() && d.find("a:prstGeom").is_some_and(|g| g.attr("prst").is_some_and(|p| crate::model::BoxShape::of(p).name() == p)) => None,
            None => return None,
        };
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
        // 竖排: `wps:bodyPr vert` or the VML textbox's layout flow.
        tb.vertical = match d.find("wps:bodyPr").and_then(|b| b.attr("vert")) {
            Some(v) => matches!(v, "eaVert" | "vert" | "wordArtVertRtl" | "mongolianVert"),
            None => d.find("v:textbox").and_then(|t| t.attr("style")).is_some_and(|s| s.contains("layout-flow:vertical")),
        };
        if let Some(sp_pr) = d.find_ns(WPS_NS, "spPr") {
            if let Some(solid) = sp_pr.el_ns(DRAWING_NS, "solidFill")
                && let Some(c) = solid.find_ns(DRAWING_NS, "srgbClr").and_then(|c| c.attr("val"))
            {
                tb.fill = Some(crate::model::ColorName(c.into()));
            } else if sp_pr.el_ns(DRAWING_NS, "noFill").is_some() {
                tb.fill = None;
            }
            if let Some(ln) = sp_pr.el_ns(DRAWING_NS, "ln") {
                tb.stroke_w = int(ln.attr("w")) as f32 / 12700.;
                if let Some(c) = ln.find_ns(DRAWING_NS, "srgbClr").and_then(|c| c.attr("val")) {
                    tb.stroke = Some(crate::model::ColorName(c.into()));
                }
                if ln.find_ns(DRAWING_NS, "noFill").is_some() {
                    tb.stroke = None;
                    tb.stroke_w = 0.;
                }
            }
        }
        // Wrap: wp:anchor like images (wp:inline → None).
        if let Some(a) = d.find("wp:anchor") {
            use crate::model::ImageWrap::*;
            let off = |k: &str| a.el(k).and_then(|p| p.el("wp:posOffset")).map_or(0., |o| o.text_all().trim().parse::<f64>().unwrap_or(0.) as f32 / 9525.);
            tb.pos = (off("wp:positionH"), off("wp:positionV"));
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
        let Some(content) = content else { return Some((tb, RichText::default())) };
        tb.word_art = word_art_of(content);
        if let Some(warp) = d.find("a:prstTxWarp").or_else(|| d.find("a:custTxWarp")) {
            let parsed = self.wordart_warps.get(&(warp as *const El as usize)).copied();
            if let Some(parsed) = parsed {
                if parsed.opaque {
                    tb.word_art.get_or_insert_with(||WordArt {style_present:false,..Default::default()}).opaque_warp_xml=Some(serialize_wordart_fragment(warp));
                } else if parsed.kind!=WordArtWarp::None || tb.word_art.is_some() {
                    let art=tb.word_art.get_or_insert_with(||WordArt {style_present:false,..Default::default()});
                    art.warp=parsed.kind;art.warp_amount=parsed.amount;art.warp_shift=parsed.shift;
                }
            } else {
                tb.word_art.get_or_insert_with(||WordArt {style_present:false,..Default::default()}).opaque_warp_xml=Some(serialize_wordart_fragment(warp));
            }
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

    /// 图表: an inline/anchored `c:chart` whose part parses as the shared
    /// chart model (anything richer stays out, as before).
    fn chart_of(&mut self, d: &El) -> Option<crate::model::ChartBlock> {
        let rid = d.find("c:chart")?.attr("r:id")?;
        let (target, external) = self.rels.get(rid)?.clone();
        if external { return None; }
        let (bytes, _) = self.media.get(target.trim_start_matches('/').trim_start_matches("word/"))?;
        let chart = pureoffice_opc::chart::Chart::parse(std::str::from_utf8(bytes).ok()?)?;
        let ext = d.find("wp:extent");
        let dim = |k: &str| ext.map(|e| int(e.attr(k)) as f32 / 9525.).filter(|v| *v > 0.);
        Some(crate::model::ChartBlock { chart, w: dim("cx").unwrap_or(480.), h: dim("cy").unwrap_or(288.) })
    }

    fn pict(&mut self, p: &El) -> Option<ImageSpec> {
        let data = p.find("v:imagedata")?;
        let rid = data.attr("r:id")?;
        let (target, external) = self.rels.get(rid).cloned().unwrap_or_else(|| (rid.to_string(), false));
        Some(ImageSpec { src: target, external, cx: 0, cy: 0, crop: None, wrap: None, tracked: None })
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
        let crop = i.crop.and_then(super::body_crop_from_src_rect);
        let mut b = Block::new(
            BlockKind::Image { src_kind: "path".into(), src, width: w, height: h, caption, crop, wrap: i.wrap },
            RichText::default(),
        );
        b.align = align;
        b.paragraph_mark = i.tracked;
        b
    }

    // ---------- table ----------

    /// Our 分栏 export. They stand on their own: what is in a cell stays a table.
    fn columns(&mut self, t: &El) -> Option<Block> {
        if !self.opts.columns || !table_is_columns(t) { return None }
        let widths: Vec<f32> = t.el("w:tblGrid")?.els("w:gridCol").map(|c| int(c.attr("w:w")).max(1) as f32).collect();
        let total: f32 = widths.iter().sum();
        let cells = t.el("w:tr")?.els("w:tc").zip(widths);
        let columns = cells.map(|(tc, w)| Block::new(BlockKind::Column { ratio: w / total }, RichText::default()).with_children(self.cell_blocks(tc))).collect();
        Some(Block::new(BlockKind::Grid, RichText::default()).with_children(columns))
    }

    fn table(&mut self, t: &El) -> Block {
        let column = column_import::read(t).expect("column revision preflight");
        let grid: Vec<f32> = if let Some((grid, columns)) = &column {
            let widths = if columns.iter().flatten().next().unwrap().deleted { &grid.previous } else { &grid.current };
            widths.iter().map(|width| *width as f32 / 15.).collect()
        } else { t.el("w:tblGrid").map(|g| g.els("w:gridCol").map(|c| int(c.attr("w:w")) as f32 / 15.).collect()).unwrap_or_default() };
        let ncols = grid.len().max(1);
        let borderless = t.el("w:tblPr").and_then(|p| p.el("w:tblBorders")).is_some_and(|b| {
            ["top", "left", "bottom", "right"].iter().all(|s| b.el(s).is_some_and(|e| matches!(e.attr("w:val"), Some("none" | "nil"))))
        });
        let trs: Vec<&El> = t.els("w:tr").collect();
        let row_revisions: Vec<Option<Tracked>> = trs.iter().map(|row| table_row_revision(row)).collect();
        let has_row_revisions = row_revisions.iter().any(Option::is_some) || column.is_some();
        // 1×1 bordered table = our callout export.
        if !has_row_revisions && trs.len() == 1 && ncols == 1 && !borderless
            && let Some(b) = self.callout(trs[0])
        {
            return b;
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
                    cell.vertical = tcpr.el("w:textDirection").is_some_and(|d| matches!(d.val(), "tbRl" | "tbRlV" | "tb" | "tbV"));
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
        let mut table = Table { column_grid: None, column_revisions: vec![], col_widths: if grid.is_empty() { vec![Table::DEFAULT_WIDTH; ncols] } else { grid }, col_aligns: vec![], header_rows, header_col: false, row_revisions, rows };
        if let Some((grid, columns)) = column { table.column_grid = Some(grid); table.column_revisions = columns; }
        // 表格样式 from the built-in library: its look sets 标题行 / 首列.
        let tbl_pr = t.el("w:tblPr");
        let look = tbl_pr.and_then(|p| p.el("w:tblStyle")).map(|s| s.val().to_string()).filter(|id| crate::table_style::table_style(id).is_some()).map(|style| {
            let l = tbl_pr.and_then(|p| p.el("w:tblLook"));
            let (first_row, last_row, first_col, banded_rows, banded_cols) = crate::table_style::parse_tbl_look(|n| l.and_then(|l| l.attr(n)).map(str::to_string));
            if first_row && table.header_rows == 0 && table.rows.len() > 1 && (table.row_revisions[0].is_none() || table.all_rows_revised().is_some()) { table.header_rows = 1; }
            table.header_col = first_col;
            crate::model::TableLook { style, banded_rows, banded_cols, last_row }
        }).or_else(|| table_is_plain(t).then(|| crate::model::TableLook { style: crate::table_style::PLAIN.into(), ..Default::default() }));
        table.repair();
        let mut b = Block::new(BlockKind::Table(table), RichText::default());
        if let Some(look) = look { b.ext_mut(|e| e.table = Some(look)); }
        b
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
        let revised = |b: &Block| b.paragraph_mark.is_some() || b.paragraph_format_revision.is_some() || b.text.runs.iter().any(|r| r.marks.tracked.is_some() || r.marks.format_revision.is_some());
        let icon = blocks.iter().position(|b| revised(b) || !b.text.text.trim().is_empty()).filter(|&i| !revised(&blocks[i]) && is_emoji_line(&blocks[i].text.text));
        let emoji = icon.map(|i| blocks[i].text.text.trim().to_string()).unwrap_or_else(|| "💡".into());
        if let Some(i) = icon {
            blocks.remove(i);
        }
        while blocks.first().is_some_and(|b| !revised(b) && b.text.text.trim().is_empty() && b.children.is_empty() && matches!(b.kind, BlockKind::Text)) {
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
        while blocks.last().is_some_and(|b| matches!(b.kind, BlockKind::Text) && b.text.text.trim().is_empty() && b.children.is_empty()
            && !b.text.spans().any(|(_, marks)| marks.tracked.is_some() || marks.format_revision.is_some())
            && b.paragraph_format_revision.is_none() && b.paragraph_mark.is_none()) {
            if blocks.len() > 1 && blocks[blocks.len() - 2].paragraph_mark.is_some() { break; }
            blocks.pop();
        }
        if blocks.is_empty() {
            blocks.push(Block::text(""));
        }
        blocks
    }

    // ---------- sectPr ----------

    fn sect_pr(&mut self, s: &El, z: &pureoffice_opc::Package, main: &str) -> Result<PageSetup, ImportError> {
        let mut page = PageSetup { footer: HeaderFooter::default(), ..Default::default() };
        page.even_odd = self.even_odd;
        page.section_start = SectionBreak::from_ooxml(s.el("w:type").and_then(|kind| kind.attr("w:val")));
        if let Some(pg) = s.el("w:pgSz") {
            let (w, h) = (
                pg.attr("w:w").and_then(|v| v.parse::<i32>().ok()).ok_or_else(|| ImportError::Unsupported("invalid page width".into()))?,
                pg.attr("w:h").and_then(|v| v.parse::<i32>().ok()).ok_or_else(|| ImportError::Unsupported("invalid page height".into()))?,
            );
            if !(1..=MAX_PAGE_TWIPS).contains(&w) || !(1..=MAX_PAGE_TWIPS).contains(&h) {
                return Err(ImportError::Unsupported("page dimensions are outside DOCX limits".into()));
            }
            page.portrait = match pg.attr("w:orient") {
                Some("portrait") => true,
                Some("landscape") => false,
                _ => w <= h,
            };
            let (portrait_w, portrait_h) = if page.portrait { (w, h) } else { (h, w) };
            page.paper = [Paper::A4, Paper::A3, Paper::A5, Paper::B5, Paper::K16, Paper::Letter, Paper::Legal]
                .into_iter()
                .find(|p| {
                    let (pw, ph) = p.mm();
                    (crate::page::px_to_twips(mm_to_px(pw)), crate::page::px_to_twips(mm_to_px(ph))) == (portrait_w, portrait_h)
                })
                .unwrap_or(Paper::A4);
            if ![Paper::A4, Paper::A3, Paper::A5, Paper::B5, Paper::K16, Paper::Letter, Paper::Legal].into_iter().any(|p| {
                let (pw, ph) = p.mm();
                (crate::page::px_to_twips(mm_to_px(pw)), crate::page::px_to_twips(mm_to_px(ph))) == (portrait_w, portrait_h)
            }) {
                page.custom_paper_mm = Some((px_to_mm(twips_to_px(portrait_w)), px_to_mm(twips_to_px(portrait_h))));
                page.validate_paper_size().map_err(|e| ImportError::Unsupported(e.into()))?;
            }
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
        page.title_page = s.el("w:titlePg").is_some_and(El::on);
        // 页面边框 / 分栏.
        if let Some(b) = s.el("w:pgBorders") {
            let sides: Vec<_> = ["w:top", "w:left", "w:bottom", "w:right"].iter().map(|k| b.el(k).and_then(|e| crate::page::BorderLine::from_attrs(e.attr("w:val"), e.attr("w:sz"), e.attr("w:space"), e.attr("w:color")))).collect();
            if let Some(line) = sides.iter().flatten().next().copied() {
                let apply = match b.attr("w:display") { Some("firstPage") => crate::page::BorderApply::FirstOnly, Some("notFirstPage") => crate::page::BorderApply::NotFirst, _ => crate::page::BorderApply::All };
                page.borders = Some(crate::page::PageBorders { line, sides: [sides[0].is_some(), sides[1].is_some(), sides[2].is_some(), sides[3].is_some()], from_page: b.attr("w:offsetFrom") == Some("page"), apply });
            }
        }
        if let Some(c) = s.el("w:cols") {
            let count = c.attr("w:num").and_then(|v| v.parse::<u8>().ok()).unwrap_or(1).clamp(1, 12);
            if count > 1 {
                let space = c.attr("w:space").and_then(|v| v.parse::<i32>().ok()).map_or(30., twips_to_px);
                let widths: Vec<f32> = if c.attr("w:equalWidth").is_some_and(|v| v == "0" || v == "false") { c.els("w:col").filter_map(|col| col.attr("w:w").and_then(|v| v.parse::<i32>().ok()).map(twips_to_px)).collect() } else { vec![] };
                page.columns = Some(crate::page::Columns { count, space, widths: if widths.len() == count as usize { widths } else { vec![] }, separator: c.attr("w:sep").is_some_and(|v| v == "1" || v == "true") });
            }
        }
        if let Some(hf) = &self.last_header { page.header = hf.clone(); }
        if let Some(hf) = &self.last_footer { page.footer = hf.clone(); }
        if let Some(hf) = &self.last_even_header { page.header_even = hf.clone(); }
        if let Some(hf) = &self.last_even_footer { page.footer_even = hf.clone(); }
        page.header_first = self.last_header_first.clone();
        page.footer_first = self.last_footer_first.clone();
        let header_footer_rels = z.rels(main);
        for r in s.els("w:headerReference") {
            let target = r.attr("r:id").and_then(|id| header_footer_target(&header_footer_rels, id));
            match r.attr("w:type") {
                Some("default") => {
                    if let Some(hf) = target.and_then(|t| self.hf_part(t, z)) {
                        page.header = hf;
                    }
                }
                Some("even") => {
                    if let Some(hf) = target.and_then(|t| self.hf_part(t, z)) {
                        page.header_even = hf;
                    }
                }
                Some("first") => page.header_first = target.and_then(|t| self.hf_part(t, z)),
                _ => {}
            }
        }
        for r in s.els("w:footerReference") {
            let target = r.attr("r:id").and_then(|id| header_footer_target(&header_footer_rels, id));
            match r.attr("w:type") {
                Some("default") => {
                    if let Some(hf) = target.and_then(|t| self.hf_part(t, z)) {
                        page.footer = hf;
                    }
                }
                Some("even") => {
                    if let Some(hf) = target.and_then(|t| self.hf_part(t, z)) {
                        page.footer_even = hf;
                    }
                }
                Some("first") => page.footer_first = target.and_then(|t| self.hf_part(t, z)),
                _ => {}
            }
        }
        self.last_header = Some(page.header.clone());
        self.last_footer = Some(page.footer.clone());
        self.last_even_header = Some(page.header_even.clone());
        self.last_even_footer = Some(page.footer_even.clone());
        self.last_header_first = page.header_first.clone();
        self.last_footer_first = page.footer_first.clone();
        Ok(page)
    }

    /// 水印: Word/WPS write a VML `PowerPlusWaterMarkObject` (text path) or
    /// `WordPictureWatermark` (picture) in a header paragraph.
    fn watermark_of(&self, p: &El, z: &pureoffice_opc::Package, part: &str) -> Option<crate::page::Watermark> {
        let shape = p.find("v:shape").filter(|s| s.attr("id").is_some_and(|id| id.starts_with("PowerPlusWaterMarkObject") || id.starts_with("WordPictureWatermark")) || s.el("v:textpath").is_some())?;
        let style = shape.attr("style").unwrap_or("");
        let prop = |k: &str| style.split(';').find_map(|kv| kv.trim().strip_prefix(k).map(|v| v.trim().to_string()));
        if let Some(path) = shape.el("v:textpath") {
            let tstyle = path.attr("style").unwrap_or("");
            let font = tstyle.split(';').find_map(|kv| kv.trim().strip_prefix("font-family:")).map(|f| f.trim().trim_matches('"').trim_matches('\'').to_string()).unwrap_or_else(|| "宋体".into());
            let size = tstyle.split(';').find_map(|kv| kv.trim().strip_prefix("font-size:")).and_then(|v| v.trim().trim_end_matches("pt").parse::<f32>().ok()).filter(|v| *v > 1.).unwrap_or(0.);
            let color = shape.attr("fillcolor").map(|c| c.trim_start_matches('#')).and_then(|c| if c.len() == 6 { u32::from_str_radix(c, 16).ok() } else { match c { "silver" => Some(0xC0C0C0), "gray" => Some(0x808080), "red" => Some(0xFF0000), "black" => Some(0), _ => None } }).unwrap_or(0xC0C0C0);
            let semi = shape.el("v:fill").and_then(|f| f.attr("opacity")).is_some_and(|o| o.trim_end_matches('f').parse::<f32>().map_or(true, |v| v < 1. || v > 1000.));
            let diagonal = prop("rotation:").and_then(|r| r.parse::<f32>().ok()).is_some_and(|r| r.rem_euclid(180.) != 0.);
            return Some(crate::page::Watermark::Text { text: path.attr("string").unwrap_or("").to_string(), font, size, color, semi, diagonal });
        }
        let data = shape.el("v:imagedata")?;
        let target = z.rels(part).into_iter().find(|r| Some(r.id.as_str()) == data.attr("r:id"))?.target;
        let bytes = z.get(&target)?;
        let mime = z.content_type(&target).unwrap_or("image/png");
        let src = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
        Some(crate::page::Watermark::Image { src, scale: 0., washout: data.attr("gain").is_some() || data.attr("blacklevel").is_some() })
    }

    /// header*.xml / footer*.xml → HeaderFooter (PAGE → {page}, NUMPAGES →
    /// {total}; a trailing page field beyond the text → page_number).
    fn hf_part(&mut self, name: &str, z: &pureoffice_opc::Package) -> Option<HeaderFooter> {
        let rels = z.rels(name).into_iter().map(|rel| (rel.id, (rel.target, rel.external))).collect();
        let previous = std::mem::replace(&mut self.rels, rels);
        let result = (|| {
            let xml = z.text(name)?;
            let dom = parse_dom(&xml).ok()?;
            let root = dom.iter().find_map(Node::el)?;
            let mut hf = HeaderFooter::default();
            // One part may carry several w:p — task-26 joins them with '\n'.
            let mut first = true;
            // 水印 (Word wraps the gallery ones in a `Watermarks` w:sdt).
            fn paras<'e>(e: &'e El, out: &mut Vec<&'e El>) { for c in e.children.iter().filter_map(Node::el) { if c.name == "w:p" { out.push(c); } else if matches!(c.name.as_str(), "w:sdt" | "w:sdtContent") { paras(c, out); } } }
            let mut all = vec![];
            paras(root, &mut all);
            for p in &all {
                if let Some(mark) = self.watermark_of(p, z, name) { self.watermark.get_or_insert(mark); break; }
            }
            for p in root.els("w:p") {
                // A paragraph that only carries the 水印 shape is not header text.
                if p.text_all().trim().is_empty() && self.watermark_of(p, z, name).is_some() { continue; }
                if first {
                    if let Some(jc) = p.el("w:pPr").and_then(|p| p.el("w:jc")) {
                        hf.align = match jc.val() { "left" => "left".into(), "right" => "right".into(), _ => "center".into() };
                    }
                    first = false;
                } else {
                    hf.text.push('\n');
                }
                let mut segs: Vec<Seg> = vec![];
                let mut fld = None;
                self.walk(&p.children, None, &mut segs, &mut fld);
                for seg in segs {
                    match seg {
                        Seg::T(text, _) => hf.text.push_str(&text),
                        Seg::Img(image) => {
                            let src = if image.external || image.src.starts_with("http://") || image.src.starts_with("https://") {
                                image.src.clone()
                            } else if let Some(bytes) = z.get(&image.src) {
                                let mime = z.content_type(&image.src).unwrap_or("application/octet-stream");
                                if mime.starts_with("image/") {
                                    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
                                } else { image.src.clone() }
                            } else { image.src.clone() };
                            let (width, height) = (image.cx as f32 / 9525., image.cy as f32 / 9525.);
                            hf.images.push(crate::page::HeaderFooterImage {
                                offset: hf.text.len(),
                                src,
                                width: (width > 0.).then_some(width),
                                height: (height > 0.).then_some(height),
                                crop: image.crop,
                            });
                        }
                        Seg::TBox(..) | Seg::Chart(_) | Seg::PageBreak(_) => {}
                    }
                }
            }
            if hf.text.is_empty() && hf.images.is_empty() && root.find("w:p").is_none() { return None; }
            if let Some(text) = hf.text.strip_suffix("{page}") {
                hf.page_number = true;
                hf.text = text.trim_end().to_string();
                for image in &mut hf.images { image.offset = image.offset.min(hf.text.len()); }
            }
            Some(hf)
        })();
        self.rels = previous;
        result
    }
}

// ---------- assembling items → blocks ----------

/// 首字下沉: Word keeps the dropped letter in a framed paragraph of its
/// own; it joins the paragraph after it, which carries the drop cap.
fn join_drop_caps(items: Vec<Item>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    let mut joined = false;
    for item in items {
        if let Item::Para(mut p) = item {
            let was = std::mem::take(&mut joined);
            if !was && let Some(Item::Para(prev)) = out.last()
                && let Some(cap) = prev.ext.as_ref().and_then(|e| e.drop_cap.clone())
                && p.ext.as_ref().is_none_or(|e| e.drop_cap.is_none()) && !prev.text.is_empty() && prev.images.is_empty() && prev.textboxes.is_empty()
            {
                let Some(Item::Para(prev)) = out.pop() else { unreachable!() };
                let mut letter = prev.text;
                let n = letter.len();
                // A font only the letter has is the drop cap's.
                let mut cap = cap;
                let font = letter.marks_at(0).font.filter(|f| p.text.runs.first().is_none_or(|r| r.marks.font.as_ref() != Some(f)));
                if font.is_some() { cap.font = font; }
                letter.update_marks(0..n, |m| { m.size = None; if cap.font.is_some() { m.font = None; } });
                letter.append(&p.text);
                p.text = letter;
                p.ext = Some(Box::new(crate::model::ParaExt { drop_cap: Some(cap), ..p.ext.as_deref().cloned().unwrap_or_default() }));
                joined = true;
            }
            out.push(Item::Para(p));
        } else {
            joined = false;
            out.push(item);
        }
    }
    out
}

fn assemble(imp: &mut Imp, items: Vec<Item>) -> Document {
    let items = join_drop_caps(items);
    let mut doc = Document { blocks: vec![], ..Default::default() };
    let mut caption: Option<String> = None;
    // The last picture paragraph asked to keep with the next one: its caption follows.
    let mut image_keeps_caption = false;
    let mut quote: Option<Block> = None;
    fn flush_quote(doc: &mut Document, quote: &mut Option<Block>) {
        if let Some(q) = quote.take() {
            doc.blocks.push(q);
        }
    }
    /// Where a paragraph goes: in the running quote if it is a quote's too.
    fn place<'a>(doc: &'a mut Document, quote: &'a mut Option<Block>, quoted: bool) -> &'a mut Vec<Block> {
        if quoted {
            // What is new in a quote doesn't divide it.
            let new = doc.blocks.iter().rev().take_while(|b| new_end(b)).count();
            if quote.is_none() && new > 0 && let Some(BlockKind::Quote) = doc.blocks.iter().rev().nth(new).map(|b| &b.kind) {
                let new = doc.blocks.split_off(doc.blocks.len() - new);
                *quote = doc.blocks.pop();
                if let Some(q) = quote { q.children.extend(new); }
            }
            return &mut quote.get_or_insert_with(|| Block::new(BlockKind::Quote, RichText::default())).children;
        }
        flush_quote(doc, quote);
        &mut doc.blocks
    }
    fn paragraph_properties(block: &mut Block, align: Align, bg: &Option<ColorName>, para: &crate::model::Paragraph,
        revision: &Option<crate::model::ParagraphFormatRevision>, mark: &Option<crate::model::Tracked>) {
        block.align = align;
        block.bg = bg.clone();
        block.para = *para;
        block.paragraph_format_revision = revision.clone();
        block.paragraph_mark = mark.clone();
    }
    let mut items = items.into_iter().peekable();
    while let Some(item) = items.next() {
        match item {
            Item::Section { raw, setup, source_hf_refs, revision } => {
                flush_quote(&mut doc, &mut quote);
                // Task-30: 分节符 as a block — the break ends the section it
                // carries; the paragraph itself still follows.
                let mut block = Block::new(BlockKind::Section { setup: Box::new(setup), raw, source_hf_refs }, RichText::default());
                block.section_revision = revision;
                doc.blocks.push(block);
            }
            Item::Table(b) => {
                flush_quote(&mut doc, &mut quote);
                if let Some(c) = caption.take() {
                    doc.blocks.push(Block::new(BlockKind::Text, RichText::plain(c)));
                }
                doc.blocks.push(b);
            }
            Item::Para(mut p) => {
                let kind = classify(imp, &p);
                if !matches!(kind, K::Heading(_)) { forget_regular(&mut p.text); }
                match kind {
                    // 目录 lines without their field: one 目录 stands for them.
                    K::Skip => if !p.text.text.trim().is_empty() && !doc.blocks.last().is_some_and(crate::toc::is_toc) {
                        flush_quote(&mut doc, &mut quote);
                        doc.blocks.push(crate::toc::block(3));
                    },
                    // The 目录's title keeps the look of its style.
                    K::TocTitle => {
                        flush_quote(&mut doc, &mut quote);
                        p.text.update_marks(0..p.text.len(), |m| { m.bold = true; m.size.get_or_insert(16.); });
                        let mut b = Block::new(BlockKind::Text, p.text);
                        paragraph_properties(&mut b, p.align, &p.bg, &p.para, &p.paragraph_format_revision, &p.paragraph_mark);
                        doc.blocks.push(b);
                    }
                    K::Title => {
                        flush_quote(&mut doc, &mut quote);
                        // The end of the title is no revision: one that is new, or deleted, is a heading.
                        if doc.title.text.trim().is_empty() && p.paragraph_mark.is_none() {
                            doc.title = p.text;
                        } else {
                            let mut b = Block::new(BlockKind::Heading { level: 1, seq_auto: false }, p.text);
                            b.paragraph_mark = p.paragraph_mark;
                            doc.blocks.push(b);
                        }
                    }
                    // 题注 numbered by a SEQ field (ours, or Word's 插入题注
                    // away from a picture) stays a paragraph with its field.
                    // So does one with revisions, unless it came, or goes, with the picture.
                    K::Caption if (p.revised() || p.text.spans().any(|(_, m)| m.ext.as_deref().and_then(|e| e.field.as_deref()).is_some_and(|f| f.to_uppercase().starts_with("SEQ"))))
                        && !(image_keeps_caption && doc.blocks.last().is_some_and(|b| matches!(&b.kind, BlockKind::Image { caption: None, .. }) && p.goes_with(b))) => {
                        flush_quote(&mut doc, &mut quote);
                        if let Some(c) = caption.take() { doc.blocks.push(Block::new(BlockKind::Text, RichText::plain(c))); }
                        let mut b = Block::new(BlockKind::Text, p.text);
                        paragraph_properties(&mut b, p.align, &p.bg, &p.para, &p.paragraph_format_revision, &p.paragraph_mark);
                        b.ext = p.ext.clone();
                        b.ext_mut(|e| e.style = Some("Caption".into()));
                        doc.blocks.push(b);
                    }
                    K::Caption => {
                        let text = p.text.plain_text();
                        // Below an uncaptioned image it may be that image's caption (our export
                        // writes them after the picture and keeps the picture with it) or one
                        // introducing the next block: code captions are exported before the code,
                        // table captions sit above tables.
                        let introduces_next = !image_keeps_caption && match items.peek() {
                            Some(Item::Table(b)) => matches!(b.kind, BlockKind::Table(_)),
                            Some(Item::Para(next)) => matches!(classify(imp, next), K::Code),
                            _ => false,
                        };
                        if !introduces_next
                            && let Some(b) = doc.blocks.last_mut().filter(|b| p.goes_with(b))
                            && let BlockKind::Image { caption: slot, .. } = &mut b.kind
                            && slot.is_none()
                        {
                            *slot = Some(text);
                        } else {
                            caption = Some(text);
                        }
                    }
                    K::Heading(level) => {
                        flush_quote(&mut doc, &mut quote);
                        let cut = number_prefix_end(&p.text.text);
                        let seq_auto = !p.baked && cut > 0 && p.revision_spares(cut);
                        let text = if seq_auto { strip_number(p.text) } else { p.text };
                        let mut b = Block::new(BlockKind::Heading { level, seq_auto }, text);
                        paragraph_properties(&mut b, p.align, &p.bg, &p.para, &p.paragraph_format_revision, &p.paragraph_mark);
                        b.ext = p.ext.clone();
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
                        let mut b = Block::new(BlockKind::Text, p.text);
                        paragraph_properties(&mut b, p.align, &p.bg, &p.para, &p.paragraph_format_revision, &p.paragraph_mark);
                        b.ext = p.ext.clone();
                        place(&mut doc, &mut quote, true).push(b);
                    }
                    K::List => {
                        let depth = p.num.map(|(_, ilvl)| ilvl as usize).unwrap_or(0);
                        let of = p.num.map(|(num, _)| imp.numbering.get(&num).map_or(num, |n| n.of));
                        let list = sink(place(&mut doc, &mut quote, quoted(imp, &p)), depth, |b| of.is_some() && imp.list_ids.get(&b.id).copied() == of);
                        let mut b = list_block(imp, &p, list.last());
                        if let Some(of) = of { imp.list_ids.insert(b.id, of); }
                        paragraph_properties(&mut b, p.align, &p.bg, &p.para, &p.paragraph_format_revision, &p.paragraph_mark);
                        b.ext = p.ext.clone();
                        list.push(b);
                    }
                    K::Todo(done) => {
                        let quoted = quoted(imp, &p);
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
                        paragraph_properties(&mut b, p.align, &p.bg, &p.para, &p.paragraph_format_revision, &p.paragraph_mark);
                        b.ext = p.ext.clone();
                        place(&mut doc, &mut quote, quoted).push(b);
                    }
                    K::Divider => {
                        flush_quote(&mut doc, &mut quote);
                        let mut b = Block::new(BlockKind::Divider, RichText::default());
                        b.paragraph_mark = p.paragraph_mark.clone();
                        doc.blocks.push(b);
                    }
                    K::Text => {
                        flush_quote(&mut doc, &mut quote);
                        if let Some(c) = caption.take() {
                            doc.blocks.push(Block::new(BlockKind::Text, RichText::plain(c)));
                        }
                        // A new picture (or 分页符) with the end of its paragraph is only that.
                        let picture = p.text.is_empty() && !(p.images.is_empty() && p.page_breaks.is_empty());
                        if !p.text.is_empty() || p.bg.is_some() || p.paragraph_format_revision.is_some() || p.paragraph_mark.is_some() && !picture || (p.images.is_empty() && p.textboxes.is_empty() && p.charts.is_empty() && p.page_breaks.is_empty() && !p.section_break) {
                            let mut b = Block::new(BlockKind::Text, p.text);
                            paragraph_properties(&mut b, p.align, &p.bg, &p.para, &p.paragraph_format_revision, &p.paragraph_mark);
                        b.ext = p.ext.clone();
                            b.move_revision = p.move_revision;
                            doc.blocks.push(b);
                        }
                    }
                }
                if !p.images.is_empty() {
                    image_keeps_caption = p.keep_next;
                }
                for img in p.images {
                    flush_quote(&mut doc, &mut quote);
                    doc.blocks.push(imp.image_block(img, caption.take(), p.align));
                }
                for (tb, body) in p.textboxes {
                    flush_quote(&mut doc, &mut quote);
                    doc.blocks.push(Block::new(BlockKind::TextBox(tb), body));
                }
                for c in p.charts {
                    flush_quote(&mut doc, &mut quote);
                    doc.blocks.push(Block::new(BlockKind::Chart(Box::new(c)), RichText::default()));
                }
                for tracked in p.page_breaks {
                    flush_quote(&mut doc, &mut quote);
                    let mut b = Block::new(BlockKind::PageBreak, RichText::default());
                    b.paragraph_mark = tracked;
                    doc.blocks.push(b);
                }
            }
        }
    }
    flush_quote(&mut doc, &mut quote);
    doc
}

#[derive(Clone, Copy)]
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
    TocTitle,
    Skip,
}

/// The paragraph's block kind from its styleId / style name / own marks.
fn classify(imp: &Imp, p: &Para) -> K {
    let style = p.style.as_deref().unwrap_or_default();
    let name = imp.styles.get(style).map(|s| s.name.clone()).unwrap_or_default();
    let id = style.to_lowercase();
    if id == "title" || name == "title" {
        return K::Title;
    }
    if id == "tocheading" || name.starts_with("toc heading") || name.starts_with("toc 标题") || name == "目录标题" {
        return K::TocTitle;
    }
    if is_toc_style(&id, &name) {
        return K::Skip;
    }
    if p.num.is_some() {
        return K::List;
    }
    // The paragraph's own `w:outlineLvl` (9 = body text), then its style's;
    // Word's 标题 n stays the level it is called.
    let level = p.outline.map_or_else(|| imp.style_level(style), |o| (o < 9).then_some(o + 1));
    let custom = imp.custom_styles.iter().any(|s| s.id == style);
    if let Some(l) = if custom { level } else { named_level(&id).or_else(|| named_level(&name)) } {
        return K::Heading(l);
    }
    if id == "code" || name == "code" {
        return K::Code;
    }
    // ☑/☐ as written by our export.
    let todo = [("☑", true), ("☐", false)].into_iter().find(|(mark, _)| p.text.text.trim_start().starts_with(mark) && p.revision_spares(marker_end(&p.text.text))).map(|(_, done)| K::Todo(done));
    if quoted(imp, p) {
        return todo.unwrap_or(K::Quote);
    }
    if id == "caption" || name == "caption" || name == "题注" {
        return K::Caption;
    }
    if let Some(l) = level {
        return K::Heading(l);
    }
    if p.divider && p.text.text.trim().is_empty() && !p.text.runs.iter().any(|r| r.marks.tracked.is_some()) {
        return K::Divider;
    }
    todo.unwrap_or(K::Text)
}

/// Whether it has one of Word's quote styles.
fn quoted(imp: &Imp, p: &Para) -> bool {
    let style = p.style.as_deref().unwrap_or_default();
    style.to_lowercase().contains("quote") || imp.styles.get(style).is_some_and(|s| s.name.contains("quote"))
}

fn is_toc_style(id: &str, name: &str) -> bool {
    let id = id.to_lowercase();
    let name = name.to_lowercase();
    id.starts_with("toc") || name.starts_with("toc ") || name.contains("table of contents") || name == "目录标题"
}

/// A generated line of a 目录.
fn is_toc_line(imp: &Imp, p: &Para) -> bool { matches!(classify(imp, p), K::Skip) }

/// A list item that comes after `prev` among its siblings.
fn list_block(imp: &mut Imp, p: &Para, prev: Option<&Block>) -> Block {
    match (p.num, p.number) {
        // The model counts from one item to the next only: the first one, and one that goes on
        // after something else, say their number.
        (_, Some((number, first))) => {
            let next = prev.and_then(|b| imp.list_numbers.get(&b.id)).map_or(1, |n| n.saturating_add(1));
            let b = Block::new(BlockKind::Ordered { seq: (first || number != next).then_some(number) }, p.text.clone());
            imp.list_numbers.insert(b.id, number);
            b
        }
        (Some(_), None) => Block::new(BlockKind::Bullet, p.text.clone()),
        (None, None) => Block::new(BlockKind::Text, p.text.clone()),
    }
}

/// Whether `b` is no paragraph (or table) of its own with its insertion rejected.
fn new_end(b: &Block) -> bool {
    let new = |t: Option<&Tracked>| t.is_some_and(|t| t.kind == TrackKind::Ins);
    match &b.kind {
        BlockKind::Table(t) => new(t.all_rows_revised()),
        _ => new(b.paragraph_mark.as_ref()) && b.children.iter().all(new_end),
    }
}

/// Insert target for a list item at `depth`: the last list block's children. Paragraphs
/// between it and an item of the `same` list belong to that item, or it would have nothing to be in.
/// So does whatever is new there: without it the list is as it was.
pub(crate) fn sink(blocks: &mut Vec<Block>, depth: usize, same: impl Fn(&Block) -> bool) -> &mut Vec<Block> {
    fn end(blocks: &mut Vec<Block>, depth: usize) -> &mut Vec<Block> {
        if depth == 0 || !blocks.last().is_some_and(|b| b.kind.is_list()) { return blocks }
        end(&mut blocks.last_mut().unwrap().children, depth - 1)
    }
    if depth == 0 { return blocks }
    let between = |b: &&Block| matches!(b.kind, BlockKind::Text | BlockKind::Code { .. } | BlockKind::Image { .. } | BlockKind::Table(_))
        || !matches!(b.kind, BlockKind::Bullet | BlockKind::Ordered { .. }) && new_end(b);
    let n = blocks.iter().rev().take_while(between).count();
    let goes_on = n > 0 && n < blocks.len() && {
        let (before, rest) = blocks.split_at(blocks.len() - n);
        let items = || std::iter::successors(before.last(), |b| b.children.last()).take_while(|b| b.kind.is_list());
        items().any(same) || items().count() >= depth && rest.iter().all(new_end)
    };
    let rest = if goes_on { blocks.split_off(blocks.len() - n) } else { vec![] };
    let list = end(blocks, depth);
    list.extend(rest);
    list
}

/// Byte boundary shared by the heading importer and revision preflight.
fn number_prefix_end(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut digits = false;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
        digits |= bytes[i].is_ascii_digit();
        i += 1;
    }
    let ws = if digits { bytes[i..].iter().take_while(|b| b.is_ascii_whitespace()).count() } else { 0 };
    if ws == 0 || i + ws >= bytes.len() {
        return 0;
    }
    i + ws
}

/// "1.2 标题" → "标题" (our export bakes the order into the text).
fn strip_number(t: RichText) -> RichText {
    let cut = number_prefix_end(&t.text);
    strip_prefix(t, cut)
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
    /// Keep the cached text (TOC page numbers, …).
    Keep,
    /// A 域 we model (REF / PAGEREF / SEQ / MERGEFIELD): the cached result
    /// carries the code.
    Field,
    /// 索引项: no result; the entry marks the text before it.
    Xe(String),
    /// 带圈字符 (`EQ \o\ac(○,字)`): the character, enclosed.
    Enclose(crate::model::Enclose, String),
    /// Drop everything (unknown field).
    Drop,
}

fn field_op(instr: &str) -> FieldOp {
    let i = instr.trim().to_uppercase();
    let first = i.split_whitespace().next().unwrap_or_default();
    if let Some(entry) = crate::index::xe_entry(instr) {
        FieldOp::Xe(entry)
    } else if let Some((shape, text)) = eq_enclose(instr) {
        FieldOp::Enclose(shape, text)
    } else if matches!(first, "REF" | "SEQ" | "MERGEFIELD") || first == "PAGEREF" && !i.contains("_TOC") {
        FieldOp::Field
    } else if i.starts_with("NUMPAGES") {
        FieldOp::NumPages
    } else if i.starts_with("PAGEREF") || i.starts_with("TOC") || i.starts_with("HYPERLINK") {
        FieldOp::Keep
    } else if i.starts_with("PAGE") {
        FieldOp::Page
    } else {
        FieldOp::Drop
    }
}

/// `EQ \o\ac(○,字)` (also `\s\up 1(字)` wrapped parts) → the shape and text.
fn eq_enclose(instr: &str) -> Option<(crate::model::Enclose, String)> {
    let i = instr.trim();
    if !i.get(..2).is_some_and(|k| k.eq_ignore_ascii_case("eq")) { return None; }
    let at = i.to_ascii_lowercase().find("\\ac(")?;
    let inner = i[at + 4..].trim_end().strip_suffix(')').unwrap_or(&i[at + 4..]);
    // The top-level comma splits the ring from the character.
    let mut depth = 0;
    let comma = inner.char_indices().find(|(_, c)| { match c { '(' => depth += 1, ')' => depth -= 1, ',' if depth == 0 => return true, _ => {} } false })?.0;
    let bare = |s: &str| { let mut s = s.trim(); while let Some(o) = s.rfind('(') { s = &s[o + 1..]; } s.trim_end_matches(')').trim().to_string() };
    let (ring, text) = (bare(&inner[..comma]), bare(&inner[comma + 1..]));
    let shape = match ring.chars().next()? { '○' | '◯' | '〇' => crate::model::Enclose::Circle, '□' | '◻' => crate::model::Enclose::Square, '△' => crate::model::Enclose::Triangle, '◇' => crate::model::Enclose::Diamond, _ => return None };
    (!text.is_empty()).then_some((shape, text))
}

#[cfg(test)]
pub(crate) fn eq_enclose_for_test(instr: &str) -> Option<(crate::model::Enclose, String)> { eq_enclose(instr) }

/// The enclosed character, in the cached result's marks when there is one.
fn enclosed(out: &[Seg], from: usize, shape: crate::model::Enclose, text: &str, link: Option<&str>) -> Seg {
    let mut m = out.get(from..).and_then(|s| s.iter().find_map(|s| if let Seg::T(t, m) = s && !t.is_empty() { Some(m.clone()) } else { None })).unwrap_or_else(|| marks_of(None, link));
    m.ext_mut(|e| { e.enclose = Some(shape); e.field = None; e.field_id = None; });
    Seg::T(text.to_string(), m)
}

/// An `XE` marks the run just before it (dropped at a paragraph start).
fn mark_xe(out: &mut [Seg], entry: &str) {
    if let Some(Seg::T(_, m)) = out.iter_mut().rev().find(|s| matches!(s, Seg::T(t, _) if !t.is_empty())) { m.ext_mut(|e| e.index = Some(entry.to_string())); }
}

/// The block an `INDEX` or `TOC` field stands for.
fn index_block(instr: &str) -> Option<Block> {
    crate::index::parse_instr(instr).map(crate::index::block).or_else(|| crate::toc::parse_instr(instr).map(crate::toc::block))
}

/// `INDEX` or `TOC` in a body paragraph: (its block, fields opened minus closed in it).
fn index_start(p: &El) -> Option<(Block, i32)> {
    let mut ev = vec![];
    for c in p.children.iter().filter_map(Node::el) { field_events(c, &mut ev); }
    // Fields begun here: (instruction, collecting).
    let mut open: Vec<(String, bool)> = vec![];
    let mut found = None;
    for (kind, text) in ev {
        match kind {
            'b' => open.push((String::new(), true)),
            'i' => if let Some(f) = open.last_mut() && f.1 { f.0.push_str(&text) },
            's' => if let Some(f) = open.last_mut() { f.1 = false; found = found.or_else(|| index_block(&f.0)); },
            _ => if let Some(f) = open.pop() { found = found.or_else(|| index_block(&f.0)); },
        }
    }
    Some((found.or_else(|| open.iter().find_map(|f| index_block(&f.0)))?, field_scan(p).1))
}

/// The field parts in `e`, in order: `b`egin, `i`nstruction, `s`eparator, `e`nd.
fn field_events(e: &El, out: &mut Vec<(char, String)>) {
    let simple = e.name == "w:fldSimple";
    match e.name.as_str() {
        "w:fldChar" => match e.attr("w:fldCharType") { Some("begin") => out.push(('b', String::new())), Some("separate") => out.push(('s', String::new())), Some("end") => out.push(('e', String::new())), _ => {} },
        "w:instrText" => return out.push(('i', e.text_all())),
        _ if simple => out.extend([('b', String::new()), ('i', e.attr("w:instr").unwrap_or_default().to_string()), ('s', String::new())]),
        _ => {}
    }
    for c in e.children.iter().filter_map(Node::el) { field_events(c, out); }
    if simple { out.push(('e', String::new())); }
}

/// Paragraph `p` cut around an `INDEX` or `TOC` field, `open` fields deep on entry (0:
/// the field begins here): its content before the field and after it ends,
/// each a paragraph with `p`'s properties, `None` when there is no content.
fn index_outside(p: &El, open: i32) -> (Option<El>, Option<El>) {
    fn content(e: &El) -> bool {
        e.children.iter().filter_map(Node::el).any(|c| match c.name.as_str() {
            "w:t" => !c.text_all().is_empty(),
            "w:drawing" | "w:pict" | "w:object" | "w:sym" | "w:footnoteReference" | "w:endnoteReference" => true,
            "w:pPr" | "w:instrText" | "w:delText" => false,
            _ => content(c),
        })
    }
    let kids: Vec<(usize, &El)> = p.children.iter().enumerate().filter_map(|(k, n)| n.el().filter(|e| e.name != "w:pPr").map(|e| (k, e))).collect();
    // Before the index: fields seen (child, instruction, collecting); inside: depth.
    let (mut pending, mut depth, mut begin, mut end): (Vec<(usize, String, bool)>, i32, Option<usize>, Option<usize>) = (vec![], open, None, None);
    'scan: for &(k, e) in &kids {
        let mut ev = vec![];
        field_events(e, &mut ev);
        for (kind, text) in ev {
            if depth > 0 {
                match kind { 'b' => depth += 1, 'e' => { depth -= 1; if depth == 0 { end = Some(k); break 'scan } } _ => {} }
                continue;
            }
            match kind {
                'b' => pending.push((k, String::new(), true)),
                'i' => if let Some(f) = pending.last_mut() && f.2 { f.1.push_str(&text) },
                's' | 'e' => {
                    let Some(f) = (if kind == 's' { pending.last_mut().map(|f| { f.2 = false; f.clone() }) } else { pending.pop() }) else { continue };
                    if index_block(&f.1).is_none() { continue }
                    begin = Some(f.0);
                    if kind == 'e' { end = Some(k); break 'scan }
                    depth = 1;
                }
                _ => {}
            }
        }
    }
    let part = |range: &mut dyn Iterator<Item = &(usize, &El)>| {
        let picked: Vec<usize> = range.map(|&(k, _)| k).collect();
        let mut out = p.clone();
        out.children = p.children.iter().enumerate().filter(|(k, n)| picked.contains(k) || n.el().is_some_and(|e| e.name == "w:pPr")).map(|(_, n)| n.clone()).collect();
        picked.iter().any(|&k| p.children[k].el().is_some_and(content)).then_some(out)
    };
    let before = if open == 0 { begin.and_then(|b| part(&mut kids.iter().filter(|(k, _)| *k < b))) } else { None };
    let after = end.and_then(|e| part(&mut kids.iter().filter(|(k, _)| *k > e)));
    (before, after)
}

/// A paragraph's instruction text and field balance (begins − ends).
fn field_scan(p: &El) -> (String, i32) {
    fn go(e: &El, instr: &mut String, bal: &mut i32) {
        for c in e.children.iter().filter_map(Node::el) {
            match c.name.as_str() {
                "w:fldChar" => match c.attr("w:fldCharType") { Some("begin") => *bal += 1, Some("end") => *bal -= 1, _ => {} },
                "w:instrText" => instr.push_str(&c.text_all()),
                "w:fldSimple" => { instr.push_str(c.attr("w:instr").unwrap_or_default()); go(c, instr, bal); }
                _ => go(c, instr, bal),
            }
        }
    }
    let (mut instr, mut bal) = (String::new(), 0);
    go(p, &mut instr, &mut bal);
    (instr, bal)
}

/// The result runs `out[from..]` show field `instr` (a placeholder when
/// Word kept no result).
fn mark_field(out: &mut Vec<Seg>, from: usize, instr: &str, link: Option<&str>) {
    let code = crate::editor::fields::tidy_code(instr);
    let from = from.min(out.len());
    if !out[from..].iter().any(|s| matches!(s, Seg::T(t, _) if !t.is_empty())) {
        let (kind, arg) = crate::editor::fields::field_parts(&code);
        out.push(seg(&if kind == "MERGEFIELD" { format!("«{arg}»") } else { " ".into() }, link));
    }
    // Its own id: the field right before may have the same code.
    let id = out[..from].iter().filter_map(|s| if let Seg::T(_, m) = s { m.field()?.1 } else { None }).max().unwrap_or(0) + 1;
    for s in &mut out[from..] {
        if let Seg::T(_, m) = s { m.ext_mut(|e| { e.field = Some(code.clone()); e.field_id = Some(id); }); }
    }
}

fn seg(s: &str, link: Option<&str>) -> Seg {
    Seg::T(s.to_string(), marks_of(None, link))
}

fn word_art_of(content: &El) -> Option<WordArt> {
    fn effect_run(e: &El) -> Option<&El> {
        if e.name == "w:rPr" && e.children.iter().any(|node| node.el().is_some_and(|child| child.name.starts_with("w14:"))) { return Some(e); }
        e.children.iter().find_map(|n| n.el().and_then(effect_run))
    }
    let mut runs = Vec::new();
    wordart_runs(content, &mut runs);
    let r = runs.iter().filter_map(|run|run.el("w:rPr")).find(|rpr|wordart_effects(rpr).iter().any(|effect|effect.name.strip_prefix("w14:").is_some_and(|local|WORDART_EFFECTS.contains(&local))))
        .or_else(||effect_run(content))?;
    let color = |el: &El| el.find("w14:srgbClr").and_then(|c| c.attr("w14:val")).map(|v| ColorName(format!("#{v}")));
    let fill = r.el("w14:textFill").and_then(color)
        .or_else(|| r.el("w:color").and_then(|c| c.attr("w:val")).map(|v| ColorName(format!("#{v}"))))
        .unwrap_or_else(|| ColorName("#000000".into()));
    let outline = r.el("w14:textOutline");
    let font_size=r.el("w:sz").and_then(|size|size.attr("w:val")).and_then(|value|value.parse::<f32>().ok())
        .or_else(||runs.iter().find_map(|run|run.el("w:rPr").and_then(|rpr|rpr.el("w:sz")).and_then(|size|size.attr("w:val")).and_then(|value|value.parse::<f32>().ok())))
        .unwrap_or(24.)/1.5;
    let mut art=WordArt {
        fill,
        outline: outline.and_then(color),
        outline_width: outline.and_then(|e| e.attr("w14:w")).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 9525.).unwrap_or(0.),
        shadow: r.el("w14:shadow").is_some(),
        font_size,
        gradient:r.el("w14:textFill").and_then(|f|f.find("w14:gsLst")).and_then(|gs|gs.children.iter().filter_map(|n|n.el()).next_back()).and_then(color),
        glow:r.el("w14:glow").and_then(color),reflection:r.el("w14:reflection").is_some(),..Default::default()
    };
    let expected=expected_wordart_effects(&art);
    art.emit_native_empty_effects=runs.iter()
        .filter(|run|!run.find("w:t").is_some_and(|text|!text.text_all().is_empty()))
        .filter_map(|run|run.el("w:rPr"))
        .any(|rpr| {let effects=wordart_effects(rpr);!effects.is_empty()&&effects==expected});
    art.opaque_empty_effect_runs=runs.iter()
        .filter(|run|!run.find("w:t").is_some_and(|text|!text.text_all().is_empty()))
        .filter_map(|run|run.el("w:rPr"))
        .filter(|rpr| {let effects=wordart_effects(rpr);!effects.is_empty()&&effects!=expected})
        .map(serialize_wordart_effect_set).collect();
    Some(art)
}

/// Outside a heading 不加粗 needs no saying: text is not bold there anyway.
fn forget_regular(t: &mut RichText) {
    let says = |m: &Marks| m.ext.as_deref().is_some_and(|e| e.regular) || m.format_revision.as_ref().is_some_and(|r| r.previous.ext.is_some());
    if !t.spans().any(|(_, m)| says(m)) { return; }
    t.update_marks(0..t.len(), |m| { m.set_regular(false); if let Some(r) = &mut m.format_revision { r.previous.set_regular(false); } });
}

/// `w:rPr` → Marks; `link` comes from the enclosing w:hyperlink.
fn marks_of(rpr: Option<&El>, link: Option<&str>) -> Marks {
    let mut m = Marks { link: link.map(str::to_string), ..Default::default() };
    let Some(r) = rpr else { return m };
    let has = |n: &str| r.el(n).is_some_and(|e| e.on());
    m.bold = has("w:b") || has("w:bCs");
    if !m.bold && r.el("w:b").is_some() { m.set_regular(true); }
    m.italic = has("w:i") || has("w:iCs");
    m.underline = r.el("w:u").is_some_and(|u| u.on());
    m.strike = has("w:strike") || has("w:dstrike");
    let mono = r.el("w:rFonts").and_then(|f| f.attr("w:ascii")).is_some_and(is_code_font);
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
    if let Some(sp) = r.el("w:spacing").and_then(|e| e.attr("w:val")).and_then(|v| v.parse::<f32>().ok()).filter(|v| *v != 0.) {
        m.ext_mut(|e| e.spacing = Some(sp / 20.));
    }
    // 双行合一.
    if r.el("w:eastAsianLayout").and_then(|e| e.attr("w:combine")).is_some_and(|v| matches!(v, "1" | "true" | "on")) {
        m.ext_mut(|e| e.combine = true);
    }
    m.vert = match r.el("w:vertAlign").map(|e| e.val()) {
        Some("superscript") => Some(crate::model::Vert::Superscript),
        Some("subscript") => Some(crate::model::Vert::Subscript),
        _ => None,
    };
    if let Some(h) = r.el("w:highlight").map(|e| e.val()).and_then(highlight_name) {
        m.bg_color = Some(h);
    } else if !m.code
        && let Some(f) = r.el("w:shd").and_then(|s| s.attr("w:fill")).and_then(|fill| bg_name_for_export(fill, crate::palette::bg_color).or_else(|| bg_name(fill)))
    {
        m.bg_color = Some(f);
    }
    let effects:Vec<String> = r.children.iter().filter_map(Node::el)
        .filter(|effect| effect.name.starts_with("w14:") && !is_wordart_effect(&effect.name))
        .map(serialize_wordart_fragment).collect();
    if !effects.is_empty(){m.word_art_effect_xml=Some(effects);}
    m
}

fn parse_paragraph_properties(ppr: &El) -> (Align, Option<ColorName>, crate::model::Paragraph) {
    let align = match ppr.el("w:jc").map(|e| e.val()) { Some("center") => Align::Center, Some("right") => Align::Right, Some("both") => Align::Justify, _ => Align::Left };
    let bg = ppr.el("w:shd").and_then(|e| e.attr("w:fill")).and_then(|fill| bg_name_for_export(fill, crate::palette::bg_swatch).or_else(|| bg_name(fill)));
    let mut para = crate::model::Paragraph::default();
    if let Some(ind) = ppr.el("w:ind") {
        para.indent_left = ind.attr("w:left").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 15.;
        para.indent_right = ind.attr("w:right").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 15.;
        para.indent_first = ind.attr("w:firstLine").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 15.;
    }
    if let Some(spacing) = ppr.el("w:spacing") {
        para.space_before = spacing.attr("w:before").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 15.;
        para.space_after = spacing.attr("w:after").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 15.;
        para.absolute_line_spacing = crate::model::AbsoluteLineSpacing::parse(spacing.attr("w:lineRule").unwrap_or("auto"), spacing.attr("w:line").unwrap_or("0"));
        para.line_spacing = if para.absolute_line_spacing.is_some() { 0. } else { spacing.attr("w:line").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.) / 240. };
    }
    (align, bg, para)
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

fn bg_name_matches_export(hexv: &str, color: fn(&str) -> Option<crate::palette::Rgba>) -> bool {
    bg_name_for_export(hexv, color).is_some()
}

fn bg_name_for_export(hexv: &str, color: fn(&str) -> Option<crate::palette::Rgba>) -> Option<ColorName> {
    if hexv.len() != 6 || !hexv.bytes().all(|byte| byte.is_ascii_hexdigit()) { return None; }
    let actual = rgb(hexv)?;
    crate::palette::BG_COLORS.into_iter().flatten().chain(crate::palette::CALLOUT_BG_COLORS.into_iter().flatten()).find_map(|name| {
        let expected = color(name)?;
        (actual == (expected.r, expected.g, expected.b)).then(|| ColorName(name.to_string()))
    })
}

pub(crate) fn is_code_font(font: &str) -> bool {
    let font = font.to_ascii_lowercase();
    font.contains("consol") || font.contains("courier") || font.contains("mono") || font.contains("menlo") || font.contains("cascadia")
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

#[cfg(test)]
mod revision_import_preflight_tests {
    use super::*;
    use crate::docx::{Options, export, export_preserving};
    use pureoffice_opc::{FileKind, Package, Rel};

    fn raw_docx(main: &str) -> Vec<u8> {
        let mut package = Package::new();
        package.put("word/document.xml", main.as_bytes().to_vec(), None);
        package.write()
    }

    fn revision_row(marker: &str, text: &str) -> String {
        let props = if marker.is_empty() { String::new() } else { format!("<w:trPr>{marker}</w:trPr>") };
        format!("<w:tr>{props}<w:tc><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc></w:tr>")
    }

    #[test]
    fn tracked_section_revisions_review_after_two_preserving_docx_saves() {
        use crate::editor::core::{Core, ReviewKind};
        for accept in [false, true] { for opaque_current in [false, true] {
            let setup = PageSetup::default();
            let previous = format!("<w:sectPr>\n  {}\n</w:sectPr>", crate::docx::sect_children(&setup));
            let mut bytes = related_docx("word/document.xml", &wml(&format!("<w:p><w:pPr>{previous}</w:pPr></w:p><w:p><w:r><w:t>sentinel</w:t></w:r></w:p>")), &[]);
            let mut core = Core::new(import(&bytes, &ImportOptions::default()).unwrap().doc);
            let section = core.doc.blocks.iter().find(|block| matches!(block.kind, BlockKind::Section { .. })).unwrap().id;
            let BlockKind::Section { raw: old_raw, .. } = &core.block(section).unwrap().kind else { panic!() };
            let old_raw = old_raw.clone();
            core.set_tracking(true, "Ada");
            let setup = core.section_setup(section).unwrap();
            let changed = PageSetup { portrait: false, ..setup.clone() };
            assert!(core.set_section_page(section, changed.clone()));
            if opaque_current {
                let BlockKind::Section { raw, .. } = &mut core.block_mut(section).unwrap().kind else { panic!() };
                *raw = format!("<w:sectPr>{}</w:sectPr>", crate::docx::sect_children(&PageSetup { section_start: SectionBreak::Continuous, ..changed.clone() }));
            }
            let marker = core.block(section).unwrap().section_revision.clone().unwrap();
            for _ in 0..2 {
                let source = Package::read(&bytes).unwrap();
                bytes = export_preserving(&core.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap().bytes;
                core = Core::new(import(&bytes, &ImportOptions::default()).unwrap().doc);
                let block = core.doc.blocks.iter().find(|block| block.section_revision.is_some()).unwrap();
                let observed = block.section_revision.as_ref().unwrap();
                assert_eq!(observed.metadata, marker.metadata);
                assert_eq!(observed.previous.sect_pr(), marker.previous.sect_pr());
                assert_eq!(observed.previous.footer.page_number, marker.previous.footer.page_number);
                let BlockKind::Section { raw, .. } = &block.kind else { panic!() };
                assert_eq!(raw.contains("continuous"), opaque_current);
                assert!(!raw.contains("sectPrChange"));
            }
            assert!(core.review_by_id(ReviewKind::Section, &marker.metadata.id, accept));
            let block = core.doc.blocks.iter().find(|block| matches!(block.kind, BlockKind::Section { .. })).unwrap();
            let BlockKind::Section { setup: actual, raw, .. } = &block.kind else { panic!() };
            let accepted = PageSetup { section_start: if opaque_current { SectionBreak::Continuous } else { changed.section_start }, ..changed };
            assert_eq!(actual.sect_pr(), if accept { accepted.sect_pr() } else { setup.sect_pr() });
            assert_eq!(actual.section_start, if accept { accepted.section_start } else { setup.section_start });
            assert_eq!(actual.footer.page_number, setup.footer.page_number);
            if !accept { assert_eq!(*raw, old_raw); }
            assert!(!core.has_tracked());
            assert!(core.undo()); assert!(core.has_tracked());
            assert!(core.redo()); assert!(!core.has_tracked());
            let reopened = import(&export(&core.doc, &Options::default()).bytes, &ImportOptions::default()).unwrap();
            assert!(!Core::new(reopened.doc).has_tracked());
        } }
    }

    #[test]
    fn tracked_move_revisions_review_after_two_docx_and_docxml_saves() {
        use crate::editor::core::{Core, DropPlace, ReviewKind};
        for accept in [false, true] { for before in [false, true] {
            let mut core = Core::new(Document { blocks: ["first\tline\nsoft", "", "middle", "last"].into_iter().map(Block::text).collect(), tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
            let ids: Vec<_> = core.doc.blocks.iter().map(|block| block.id).collect();
            let (sources, target, place) = if before { (&ids[2..], ids[0], DropPlace::Before) } else { (&ids[..2], ids[3], DropPlace::After) };
            assert!(core.move_blocks(sources, target, place));
            let marker = core.doc.blocks.iter().find_map(|block| block.move_revision.clone()).unwrap();
            let mut bytes = export(&core.doc, &Options::default()).bytes;
            let xml = Package::read(&bytes).unwrap().text("word/document.xml").unwrap();
            assert!(!xml.contains("<w:ins") && !xml.contains("<w:del"));
            fn annotation_ids(element: &El, ids: &mut HashSet<String>) {
                if matches!(element.name.as_str(), "w:moveFrom" | "w:moveTo" | "w:moveFromRangeStart" | "w:moveToRangeStart") { assert!(ids.insert(element.attr("w:id").unwrap().into())); }
                for child in element.children.iter().filter_map(Node::el) { annotation_ids(child, ids); }
            }
            let mut ids = HashSet::new(); annotation_ids(parse_dom(&xml).unwrap()[0].el().unwrap(), &mut ids); assert_eq!(ids.len(), 10);
            for _ in 0..2 {
                let doc = import(&bytes, &ImportOptions::default()).unwrap().doc;
                let doc = crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap();
                assert_eq!(doc.blocks.iter().filter(|block| block.move_revision.is_some()).count(), 4);
                assert!(doc.blocks.iter().filter_map(|block| block.move_revision.as_ref()).all(|revision| revision.name == marker.name));
                let package = Package::read(&bytes).unwrap();
                bytes = export_preserving(&doc, &Options::default(), Some(&package), FileKind::Docx).unwrap().bytes;
                core = Core::new(doc);
            }
            assert!(core.review_by_id(ReviewKind::Move, &marker.name, accept)); assert!(!core.has_tracked());
            let values: Vec<_> = core.doc.blocks.iter().map(|block| block.text.text.as_str()).collect();
            assert_eq!(values, if accept { vec!["middle", "last", "first\tline\nsoft", ""] } else { vec!["first\tline\nsoft", "", "middle", "last"] });
            assert!(core.undo()); assert!(core.has_tracked()); assert!(core.redo()); assert!(!core.has_tracked());
            let reopened = import(&export(&core.doc, &Options::default()).bytes, &ImportOptions::default()).unwrap().doc;
            assert!(!Core::new(reopened).has_tracked());
        } }
    }

    #[test]
    fn pr25_055b81c4_0002_move_normalization_preserves_neighbor_revision_leaves() {
        use crate::editor::core::Core;
        let mut core = Core::new(Document { blocks: ["source", "middle", "last"].into_iter().map(Block::text).collect(), tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
        let ordinary = Package::read(&export(&core.doc, &Options::default()).bytes).unwrap().text("word/document.xml").unwrap();
        core.move_block(core.doc.blocks[0].id, core.doc.blocks[2].id, true);
        let moved = Package::read(&export(&core.doc, &Options::default()).bytes).unwrap().text("word/document.xml").unwrap();
        let mut failures = vec![];
        for neighbor in [
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="1500"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>old</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:trPr><w:ins w:id="200" w:author="Ada"/></w:trPr><w:tc><w:p><w:r><w:t>new</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
            r#"<w:p><w:pPr><w:rPr><w:ins w:id="201" w:author="Ada"/></w:rPr></w:pPr><w:r><w:t>split</w:t></w:r></w:p><w:p><w:r><w:t>end</w:t></w:r></w:p>"#,
        ] {
            let add = |xml: &str| raw_docx(&xml.replace("</w:body>", &format!("{neighbor}</w:body>")));
            assert!(import(&add(&ordinary), &ImportOptions::default()).is_ok(), "control is not supported");
            if let Err(error) = import(&add(&moved), &ImportOptions::default()) { failures.push(error.to_string()); }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn move_revision_import_rejects_incomplete_unpaired_alias_nested_and_mixed_forms() {
        use crate::editor::core::Core;
        let mut core = Core::new(Document { blocks: ["source", "middle", "last"].into_iter().map(Block::text).collect(), tracking: TrackSettings { enabled: true, author: "Ada".into() }, ..Default::default() });
        core.move_block(core.doc.blocks[0].id, core.doc.blocks[2].id, true);
        let revision = core.doc.blocks.iter().find_map(|block| block.move_revision.clone()).unwrap();
        let bytes = export(&core.doc, &Options::default()).bytes;
        let xml = Package::read(&bytes).unwrap().text("word/document.xml").unwrap();
        assert!(import(&raw_docx(&xml), &ImportOptions::default()).is_ok());
        assert!(import(&raw_docx(&xml.replace("<w:document", "\n<w:document")), &ImportOptions::default()).is_ok());
        let start = xml.find("<w:pPr>").unwrap(); let end = start + xml[start..].find("</w:pPr>").unwrap() + "</w:pPr>".len();
        let mut missing_mark = xml.clone(); missing_mark.replace_range(start..end, "");
        let bad = vec![
            missing_mark,
            xml.replace("w:moveToRangeEnd", "w:moveFromRangeEnd"),
            xml.replacen(&format!("w:name=\"{}\"", revision.name), "w:name=\"unpaired\"", 1),
            xml.replacen(&format!("w:id=\"{}\"", revision.paragraph_id), &format!("w:id=\"{}\"", revision.run_id), 1),
            format!("{xml}<second-root/>"),
            format!("{xml}outside text"),
            xml.replace("</w:document>", ""),
            xml.replace(&revision.metadata.date, "not-date"),
            xml.replacen("<w:rPr><w:moveFrom", "<w:rPr><w:ins", 1),
            xml.replacen("source</w:t>", "different</w:t>", 1),
            xml.replace("w:moveFrom", "q:moveFrom").replacen("<w:document ", &format!("<w:document xmlns:q=\"{WORD_NS}\" "), 1),
            xml.replace("<w:body>", "<w:body><w:tbl><w:tr><w:tc>").replace("</w:body>", "</w:tc></w:tr></w:tbl></w:body>"),
            xml.replace("</w:moveFrom>", "<w:ins w:id=\"99\"><w:r><w:t>mixed</w:t></w:r></w:ins></w:moveFrom>"),
        ];
        for bad in bad { assert!(import(&raw_docx(&bad), &ImportOptions::default()).is_err(), "{bad}"); }
        let neighboring = xml.replace("</w:body>", "<w:p><w:ins w:id=\"99\"><w:r><w:t>neighbor</w:t></w:r></w:ins></w:p></w:body>");
        let mut core = Core::new(import(&raw_docx(&neighboring), &ImportOptions::default()).unwrap().doc);
        let name = core.doc.blocks.iter().find_map(|block| block.move_revision.as_ref().map(|revision| revision.name.clone())).unwrap();
        assert!(core.review_by_id(crate::editor::core::ReviewKind::Move, &name, true)); assert!(core.has_tracked());
    }

    #[test]
    fn section_revision_self_closing_current_raw_keeps_its_history_on_export() {
        let previous = PageSetup { portrait: false, ..Default::default() };
        let mut block = Block::new(BlockKind::Section { setup: Box::default(), raw: "<w:sectPr/>\n".into(), source_hf_refs: None }, RichText::default());
        block.section_revision = Some(SectionRevision { metadata: RevisionMetadata { id: "91".into(), author: "Ada".into(), date: "2026-03-04T05:06:07Z".into() }, previous: Box::new(previous.clone()), raw: String::new() });
        let doc = Document { blocks: vec![block], ..Default::default() };
        let doc = crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap();
        let mut bytes = export(&doc, &Options::default()).bytes;
        for _ in 0..2 {
            let doc = import(&bytes, &ImportOptions::default()).unwrap().doc;
            let doc = crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap();
            let section = doc.blocks.iter().find_map(|block| block.section_revision.as_ref()).unwrap();
            assert_eq!(section.previous.sect_pr(), previous.sect_pr());
            assert!(section.previous.footer.page_number);
            bytes = export(&doc, &Options::default()).bytes;
        }
    }

    #[test]
    fn section_revision_keeps_current_footer_relationship_out_of_history() {
        let footer = format!("<w:ftr xmlns:w=\"{WORD_NS}\"><w:p/></w:ftr>");
        let previous = crate::docx::sect_children(&PageSetup::default());
        let current = crate::docx::sect_children(&PageSetup { portrait: false, ..Default::default() });
        let make = |previous_ref: &str| {
            let body = format!(r#"<w:p><w:pPr><w:sectPr><w:footerReference w:type="default" r:id="rId1"/>{current}<w:sectPrChange w:id="91"><w:sectPr>{previous_ref}{previous}</w:sectPr></w:sectPrChange></w:sectPr></w:pPr></w:p>"#);
            related_docx("word/document.xml", &wml(&body), &[("footer", "word/footer1.xml", &footer)])
        };
        let file = make("");
        let source = Package::read(&file).unwrap();
        let reopened = import(&file, &ImportOptions::default()).unwrap();
        let saved = export_preserving(&reopened.doc, &Options { page: Some(&reopened.page), ..Default::default() }, Some(&source), FileKind::Docx).unwrap();
        let package = Package::read(&saved.bytes).unwrap();
        let xml = package.text("word/document.xml").unwrap();
        let (outer, change) = xml.split_once("<w:sectPrChange").unwrap();
        let (history, _) = change.split_once("</w:sectPrChange>").unwrap();
        assert!(outer.contains(r#"<w:footerReference w:type="default" r:id="rId1""#));
        assert!(!history.contains("Reference"));
        assert!(import(&saved.bytes, &ImportOptions::default()).is_ok());
        assert!(matches!(import(&make(r#"<w:footerReference w:type="default" r:id="rId1"/>"#), &ImportOptions::default()), Err(ImportError::Unsupported(_))));
    }

    #[test]
    fn section_revision_reopens_after_resetting_inherited_first_footer() {
        use crate::editor::core::{Core, ReviewKind};
        let first = PageSetup { title_page: true, footer_first: Some(HeaderFooter { text: "First only".into(), ..Default::default() }), ..Default::default() };
        let section = |setup| Block::new(BlockKind::Section { setup: Box::new(setup), raw: String::new(), source_hf_refs: None }, RichText::default());
        let mut pending = section(PageSetup::default());
        pending.section_revision = Some(SectionRevision { metadata: RevisionMetadata { id: "91".into(), author: "Ada".into(), date: String::new() },
            previous: Box::new(PageSetup { portrait: false, ..Default::default() }), raw: String::new() });
        let doc = Document { blocks: vec![Block::text("First"), section(first), Block::text("Second"), pending], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let mut unsupported = Package::read(&bytes).unwrap();
        let main = unsupported.main_part().unwrap();
        let reset = section_header_footer_refs(&unsupported)[1].1[5].clone().unwrap();
        let target = unsupported.rels(&main).into_iter().find(|rel| rel.id == reset).unwrap().target;
        unsupported.put(&target, format!("<w:ftr xmlns:w=\"{WORD_NS}\"><w:p/><w:tbl/></w:ftr>"), None);
        assert!(matches!(import(&unsupported.write(), &ImportOptions::default()), Err(ImportError::Unsupported(_))));
        for accept in [false, true] {
            let source = Package::read(&bytes).unwrap();
            let imported = import(&bytes, &ImportOptions::default()).unwrap();
            let local = crate::docxml::parse(&crate::docxml::serialize(&imported.doc)).unwrap();
            let mut core = Core::new(local);
            let pending = core.doc.blocks.iter().find(|block| block.section_revision.is_some()).unwrap();
            let BlockKind::Section { setup, .. } = &pending.kind else { panic!() };
            assert!(setup.footer_first.as_ref().is_some_and(HeaderFooter::is_empty));
            assert!(core.review_by_id(ReviewKind::Section, "91", accept));
            let saved = export_preserving(&core.doc, &Options { page: Some(&imported.page), ..Default::default() }, Some(&source), FileKind::Docx).unwrap();
            let reopened = import(&saved.bytes, &ImportOptions::default()).unwrap();
            let mut sections = reopened.doc.blocks.iter().filter_map(|block| match &block.kind { BlockKind::Section { setup, .. } => Some(setup), _ => None });
            assert_eq!(sections.next().unwrap().footer_first.as_ref().unwrap().text, "First only");
            let reviewed = sections.next().unwrap();
            assert_eq!(reviewed.portrait, accept);
            assert!(reviewed.footer_first.as_ref().is_some_and(HeaderFooter::is_empty));
        }
    }

    #[test]
    fn section_revision_refuses_default_stories_with_unmodeled_content() {
        let previous = crate::docx::sect_children(&PageSetup::default());
        let current = crate::docx::sect_children(&PageSetup { portrait: false, ..Default::default() });
        let table = r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2500"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p><w:r><w:t>Keep this table</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#;
        let story = format!(r#"<w:ftr xmlns:w="{WORD_NS}"><w:p/>{table}</w:ftr>"#);
        let footer = r#"<w:footerReference w:type="default" r:id="rId1"/>"#;
        for inherited in [false, true] {
            let preceding = if inherited { format!("<w:p><w:pPr><w:sectPr>{footer}{previous}</w:sectPr></w:pPr></w:p>") } else { String::new() };
            let explicit = if inherited { "" } else { footer };
            let body = format!(r#"{preceding}<w:p><w:pPr><w:sectPr>{explicit}{current}<w:sectPrChange w:id="91"><w:sectPr>{previous}</w:sectPr></w:sectPrChange></w:sectPr></w:pPr></w:p>"#);
            let file = related_docx("word/document.xml", &wml(&body), &[("footer", "word/footer1.xml", &story)]);
            assert!(matches!(import(&file, &ImportOptions::default()), Err(ImportError::Unsupported(_))));
        }
    }

    #[test]
    fn section_revision_page_footer_round_trips_word_field_codes() {
        let previous = crate::docx::sect_children(&PageSetup::default());
        let current = crate::docx::sect_children(&PageSetup { portrait: false, ..Default::default() });
        let body = wml(&format!(r#"<w:p><w:pPr><w:sectPr><w:footerReference w:type="default" r:id="rId1"/>{current}<w:sectPrChange w:id="91"><w:sectPr>{previous}</w:sectPr></w:sectPrChange></w:sectPr></w:pPr></w:p>"#));
        let simple = r#"<w:fldSimple w:instr=" PAGE \* MERGEFORMAT "><w:r><w:t>1</w:t></w:r></w:fldSimple>"#;
        let complex = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>PA</w:instrText></w:r><w:r><w:instrText xml:space="preserve">GE \* MERGEFORMAT </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
        let make = |field: &str| {
            let story = format!(r#"<w:ftr xmlns:w="{WORD_NS}"><w:p><w:pPr><w:jc w:val="center"/></w:pPr>{field}</w:p></w:ftr>"#);
            related_docx("word/document.xml", &body, &[("footer", "word/footer1.xml", &story)])
        };
        for field in [simple, complex] {
            let bytes = make(field);
            let source = Package::read(&bytes).unwrap();
            let imported = import(&bytes, &ImportOptions::default()).unwrap();
            let doc = crate::docxml::parse(&crate::docxml::serialize(&imported.doc)).unwrap();
            let saved = export_preserving(&doc, &Options { page: Some(&imported.page), ..Default::default() }, Some(&source), FileKind::Docx).unwrap();
            let package = Package::read(&saved.bytes).unwrap();
            assert_eq!(package.text("word/footer1.xml"), source.text("word/footer1.xml"));
            let reopened = import(&saved.bytes, &ImportOptions::default()).unwrap();
            let section = reopened.doc.blocks.iter().find(|b| b.section_revision.is_some()).unwrap();
            let BlockKind::Section { setup, .. } = &section.kind else { panic!() };
            assert_eq!(setup.footer, HeaderFooter::centered(true));
            assert_eq!(section.section_revision.as_ref().unwrap().previous.footer, setup.footer);
        }
        for field in [simple.replace("MERGEFORMAT", "ROMAN"), complex.replace("MERGEFORMAT", "ROMAN")] {
            assert!(matches!(import(&make(&field), &ImportOptions::default()), Err(ImportError::Unsupported(_))));
        }
    }

    #[test]
    fn section_revision_import_rejects_unmodeled_malformed_and_wrong_context_histories() {
        let previous = format!("<w:sectPr>{}</w:sectPr>", crate::docx::sect_children(&PageSetup::default()));
        let history = format!("<w:sectPrChange w:id=\"91\" w:author=\"Ada\">{previous}</w:sectPrChange>");
        let wrap = |history: &str| format!("<w:p><w:pPr><w:sectPr>{}{history}</w:sectPr></w:pPr></w:p>", crate::docx::sect_children(&PageSetup::default()));
        assert!(import(&raw_docx(&wml(&wrap(&history))), &ImportOptions::default()).is_ok());
        let mut bad = vec![
            wrap("<w:sectPrChange/>"), wrap("<w:sectPrChange><w:pgSz/></w:sectPrChange>"), wrap(&format!("{history}{history}")),
            wrap(&history.replace("<w:sectPr>", "<w:sectPr><w:type w:val=\"nextPage\"/>")),
            wrap(&history.replace("11906", "10205")), wrap(&history.replace("11906", "NaN")),
            wrap(&history.replace("w:gutter=\"0\"", "w:gutter=\"40\"")),
            wrap(&history.replace("<w:cols", "<w:cols w:num=\"2\"")),
            wrap(&history.replace("<w:pgSz", "<w:pgSz/><w:pgSz")),
            wrap(&history.replace("<w:sectPrChange", &format!("<q:sectPrChange xmlns:q=\"{WORD_NS}\"" )).replace("</w:sectPrChange>", "</q:sectPrChange>")),
            format!("<w:sectPr>{history}</w:sectPr>"),
        ];
        bad.push(format!("<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", wrap(&history)));
        for body in bad { assert!(import(&raw_docx(&wml(&body)), &ImportOptions::default()).is_err(), "{body}"); }
    }

    #[test]
    fn section_revision_future_full_custom_section_is_refused_and_preserved() {
        use crate::editor::core::{Core, TrackEditError};
        let mut bytes = include_bytes!("../../tests/fixtures/future-full.docx").to_vec();
        let mut core = Core::new(import(&bytes, &ImportOptions::default()).unwrap().doc);
        core.doc.tracking.enabled = true;
        let section = core.doc.blocks.iter().find(|block| matches!(block.kind, BlockKind::Section { .. })).unwrap().id;
        let original = core.doc.clone();
        let BlockKind::Section { raw, .. } = &core.block(section).unwrap().kind else { panic!() };
        let raw = raw.clone(); assert!(raw.contains("10205")); assert!(raw.contains("nextPage"));
        let mut changed = core.section_setup(section).unwrap(); changed.portrait = !changed.portrait;
        assert!(!core.set_section_page(section, changed));
        assert_eq!(core.take_track_error(), Some(TrackEditError::Formatting));
        assert_eq!(core.doc, original); assert!(!core.undo());
        for _ in 0..2 {
            let source = Package::read(&bytes).unwrap();
            bytes = export_preserving(&core.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap().bytes;
            core = Core::new(import(&bytes, &ImportOptions::default()).unwrap().doc);
            assert!(core.doc.blocks.iter().any(|block| matches!(&block.kind, BlockKind::Section { raw: current, .. } if current == &raw)));
            assert!(core.doc.blocks.iter().all(|block| block.section_revision.is_none()));
        }
    }

    fn revision_table(rows: &str) -> String {
        format!("<w:tbl><w:tblGrid><w:gridCol w:w=\"1500\"/></w:tblGrid>{rows}</w:tbl>")
    }

    #[test]
    fn table_row_revision_refuses_unread_cell_content() {
        let wrapped = |row: String| row.replace("<w:p>", "<w:sdt><w:sdtContent><w:p>")
            .replace("</w:p>", "</w:p></w:sdtContent></w:sdt>");
        for wrap_marked in [false, true] {
            let baseline = revision_row("", "baseline");
            let marked = revision_row("<w:ins w:id=\"42\"/>", "inserted");
            let rows = if wrap_marked { baseline + &wrapped(marked) } else { wrapped(baseline) + &marked };
            let result = import(&raw_docx(&wml(&revision_table(&rows))), &ImportOptions::default());
            assert!(result.is_err(), "revised table imported despite silently dropping wrapped cell text");
        }
    }

    #[test]
    fn table_row_revisions_import_metadata_and_preserving_round_trip_twice() {
        let baseline = revision_row("", "baseline");
        let first = revision_row("<w:ins w:author=\"Ada\" w:date=\"2026-02-03T04:06:00Z\"/>", "empty id");
        let second = revision_row("<w:ins w:id=\"42\" w:author=\"Grace\" w:date=\"2026-02-03T04:06:01Z\"/>", "distinct id");
        let mut bytes = related_docx("word/document.xml", &wml(&revision_table(&format!("{baseline}{first}{second}"))), &[]);
        for _ in 0..3 {
            let imported = import(&bytes, &ImportOptions::default()).unwrap();
            let BlockKind::Table(table) = &imported.doc.blocks[0].kind else { panic!() };
            assert_eq!(table.rows.len(), 3);
            assert!(table.row_revisions[0].is_none());
            assert_eq!(table.row_revisions[1].as_ref().unwrap(), &Tracked { kind: TrackKind::Ins, id: "".into(), author: "Ada".into(), date: "2026-02-03T04:06:00Z".into() });
            assert_eq!(table.row_revisions[2].as_ref().unwrap().id, "42");
            assert_eq!(table.rows[2][0].blocks[0].text.text, "distinct id");
            let source = Package::read(&bytes).unwrap();
            bytes = export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap().bytes;
            let package = Package::read(&bytes).unwrap();
            let xml = std::str::from_utf8(package.get("word/document.xml").unwrap()).unwrap();
            assert!(xml.contains("<w:trPr><w:ins"), "{xml}");
        }
    }

    #[test]
    fn table_row_revisions_reject_malformed_orphan_alias_and_unsupported_contexts() {
        let baseline = revision_row("", "baseline");
        let ins = "<w:ins w:id=\"42\"/>";
        let marked = revision_row(ins, "inserted");
        // All of a table can be new, wherever it is and whatever is merged in it.
        for body in [revision_table(&marked), revision_table(&marked.replace("<w:tc>", "<w:tc><w:tcPr><w:gridSpan w:val=\"1\"/><w:vMerge w:val=\"restart\"/></w:tcPr>").replace("<w:ins w:id=\"42\"/>", "<w:tblHeader/><w:ins w:id=\"42\"/>")),
            revision_table(&revision_row("", "x")).replace("<w:p>", &format!("{}<w:p>", revision_table(&format!("{marked}{marked}"))))]
        {
            let doc = import(&raw_docx(&wml(&body)), &ImportOptions::default()).unwrap_or_else(|e| panic!("{e}: {body}")).doc;
            let BlockKind::Table(t) = &doc.blocks[0].kind else { panic!("{body}") };
            let t = if let BlockKind::Table(inner) = &t.rows[0][0].blocks[0].kind { inner } else { t };
            assert!(t.whole_revision().is_some_and(|mark| mark.id == "42") && t.row_revision_shape_valid(), "{body}");
        }
        let mut bad = vec![
            revision_table(&format!("{baseline}{}", revision_row("<w:ins/><w:del/>", "duplicate"))),
            revision_table(&format!("{baseline}{}", revision_row("<w:ins><w:r/></w:ins>", "nonempty"))),
            revision_table(&format!("{baseline}{}", revision_row("<w:tblHeader/><w:ins/>", "header"))),
            revision_table(&format!("{baseline}{marked}{}", revision_row("<w:del/>", "mixed"))),
            revision_table(&format!("{baseline}{}", marked.replace("<w:tc>", "<w:tc><w:tcPr><w:gridSpan w:val=\"2\"/></w:tcPr>"))),
            revision_table(&format!("{baseline}{}", marked.replace("<w:trPr>", "<w:trPr/><w:trPr>"))),
            revision_table(&format!("{baseline}{}", marked.replace("<w:trPr><w:ins w:id=\"42\"/></w:trPr>", ins))),
            revision_table(&format!("{baseline}{}", marked.replace("<w:ins", &format!("<q:ins xmlns:q=\"{WORD_NS}\"")))),
            revision_table(&format!("{baseline}{}", marked.replace("<w:ins", "<w:ins xmlns:w=\"urn:wrong\""))),
            revision_table(&format!("{baseline}{}", marked.replace("<w:tc>", "<w:tc><w:tcPr/><w:tcPr><w:gridSpan w:val=\"2\"/></w:tcPr>"))),
            revision_table(&format!("{baseline}{}", marked.replace("<w:p>", &format!("<q:p xmlns:q=\"{WORD_NS}\">" )).replace("</w:p>", "</q:p>"))),
            revision_table(&format!("{baseline}{}", marked.replace("</w:tr>", &format!("<q:tc xmlns:q=\"{WORD_NS}\"><w:p/></q:tc></w:tr>")))),
        ];
        bad.push(format!("<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", revision_table(&format!("{baseline}{marked}"))));
        bad.push(revision_table(&format!("{baseline}{marked}")).replace("<w:gridCol w:w=\"1500\"/>", "<w:gridCol w:w=\"1500\"/><w:gridCol w:w=\"1500\"/>"));
        bad.push(revision_table(&format!("{baseline}{marked}")).replace("<w:tblGrid><w:gridCol w:w=\"1500\"/></w:tblGrid>", ""));
        for body in bad {
            assert!(import(&raw_docx(&wml(&body)), &ImportOptions::default()).is_err(), "{body}");
        }
    }

    #[test]
    fn tracked_table_row_local_operations_review_after_two_docx_saves() {
        use crate::editor::core::{Core, ReviewKind};
        use crate::editor::table_ops::{CellSel, CellSelKind};
        for deleting in [false, true] { for accept in [false, true] {
            let rows = (0..3).map(|row| revision_row("", &format!("row{row}"))).collect::<String>();
            let mut bytes = related_docx("word/document.xml", &wml(&revision_table(&rows)), &[]);
            let imported = import(&bytes, &ImportOptions::default()).unwrap();
            let mut core = Core::new(imported.doc);
            let table = core.doc.blocks[0].id;
            core.set_tracking(true, "Ada");
            if deleting {
                core.select_cells(CellSel { table, anchor: (1, 0), head: (1, 0), kind: CellSelKind::Rows });
                core.table_delete_selected();
            } else { core.table_insert(table, false, 1); }
            let marker = core.table(table).unwrap().row_revisions[1].as_ref().unwrap().clone();
            for _ in 0..2 {
                let source = Package::read(&bytes).unwrap();
                bytes = export_preserving(&core.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap().bytes;
                core = Core::new(import(&bytes, &ImportOptions::default()).unwrap().doc);
                let BlockKind::Table(table) = &core.doc.blocks[0].kind else { panic!() };
                assert_eq!(table.row_revisions[1], Some(marker.clone()));
                assert_eq!(table.rows[0][0].blocks[0].text.text, "row0");
            }
            assert!(core.review_by_id(ReviewKind::TableRow, &marker.id, accept));
            let BlockKind::Table(table) = &core.doc.blocks[0].kind else { panic!() };
            assert_eq!(table.rows.len(), match (deleting, accept) { (true, true) => 2, (false, true) => 4, _ => 3 });
            assert!(!table.has_row_revisions());
            let reopened = import(&export(&core.doc, &Options::default()).bytes, &ImportOptions::default()).unwrap();
            assert!(!Core::new(reopened.doc).has_tracked());
        } }
    }

    #[test]
    fn table_row_revision_expansion_preserves_supplied_boundary_qa_fixture() {
        use crate::editor::core::{Core, ReviewKind};
        let original = include_bytes!("../../tests/fixtures/boundary-qa-original.docx");
        let mut bytes = original.to_vec();
        let mut doc = import(&bytes, &ImportOptions::default()).unwrap().doc;
        let boundaries: Vec<_> = doc.blocks.iter().filter_map(|block| block.paragraph_mark.clone()).collect();
        assert_eq!(boundaries.iter().map(|mark| mark.id.as_str()).collect::<Vec<_>>(), ["8101", "8102"]);
        let table = Table { column_grid: None, column_revisions: vec![None; 1], col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None; 2], rows: vec![vec![TableCell::empty()], vec![TableCell::empty()]] };
        let block = Block::new(BlockKind::Table(table), RichText::default());
        let table = block.id;
        doc.blocks.push(block);
        let mut core = Core::new(doc);
        core.set_tracking(true, "Row QA");
        core.table_insert(table, false, 1);
        let row_id = core.table(table).unwrap().row_revisions[1].as_ref().unwrap().id.clone();
        for _ in 0..2 {
            let source = Package::read(&bytes).unwrap();
            bytes = export_preserving(&core.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap().bytes;
            core = Core::new(import(&bytes, &ImportOptions::default()).unwrap().doc);
            assert_eq!(core.doc.blocks.iter().filter_map(|block| block.paragraph_mark.clone()).collect::<Vec<_>>(), boundaries);
            assert!(core.doc.blocks.iter().any(|block| block.text.text == "BOUNDARY-QA-START"));
            assert!(core.doc.blocks.iter().any(|block| block.text.text == "BOUNDARY-QA-END"));
        }
        assert!(core.review_by_id(ReviewKind::TableRow, &row_id, false));
        assert_eq!(core.doc.blocks.iter().filter_map(|block| block.paragraph_mark.clone()).collect::<Vec<_>>(), boundaries);
        assert!(core.review_by_id(ReviewKind::ParagraphMark, "8101", false));
        assert!(core.doc.blocks.iter().any(|block| block.text.text == "INS-LEFT||INS-RIGHT"));
        assert!(core.review_by_id(ReviewKind::ParagraphMark, "8102", true));
        assert!(core.doc.blocks.iter().any(|block| block.text.text == "DEL-LEFT||DEL-RIGHT"));
        assert!(core.undo());
        assert!(core.doc.blocks.iter().any(|block| block.paragraph_mark.as_ref().is_some_and(|mark| mark.id == "8102")));
    }

    #[test]
    fn pr18_round4_0003_saved_body_does_not_apply_the_default_twice() {
        let mut doc = Document { blocks: vec![Block::text("line\nline")], ..Default::default() };
        for _ in 0..2 { doc = super::import(&export(&doc, &Options::default()).bytes, &ImportOptions::default()).unwrap().doc; assert_eq!(doc.blocks[0].para.line_spacing, 0.); }
    }

    #[test]
    fn pr18_round4_0001_inherited_absolute_history_never_saves_unopenable_docx() {
        for rule in ["exact", "atLeast"] {
            let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:docDefaults><w:pPrDefault><w:pPr><w:spacing w:line="480" w:lineRule="{rule}"/></w:pPr></w:pPrDefault></w:docDefaults></w:styles>"#);
            let history = r#"<w:pPr><w:jc w:val="right"/><w:pPrChange w:id="1" w:author="Ada"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr>"#;
            for ppr in ["", history] {
                let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p>{ppr}<w:r><w:t>text</w:t></w:r></w:p></w:body></w:document>"#);
                match super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default()) {
                    Err(ImportError::Unsupported(_)) if !ppr.is_empty() => {},
                    Ok(mut imported) => for _ in 0..2 { imported = super::import(&export(&imported.doc, &Options::default()).bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("inherited {rule} history saves unopenable DOCX: {error}")); },
                    Err(error) => panic!("ordinary absolute paragraph rejected: {error}"),
                }
            }
        }
    }

    #[test]
    fn pr18_delta_60c4d0fb_0001_only_actual_absolute_inheritance_is_refused() {
        for rule in ["exact", "atLeast"] {
            let spacing = format!(r#"<w:pPr><w:spacing w:line="480" w:lineRule="{rule}"/></w:pPr>"#);
            for defaults in [format!("<w:docDefaults><w:pPrDefault>{spacing}</w:pPrDefault></w:docDefaults>"), format!(r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal">{spacing}</w:style>"#)] {
                let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}">{defaults}</w:styles>"#);
                for relative_rule in ["", r#" w:lineRule="auto""#] {
                    let current = format!(r#"<w:spacing w:line="360"{relative_rule}/>"#); let previous = format!(r#"<w:spacing w:line="240"{relative_rule}/>"#);
                    for (now, old, supported) in [(current.as_str(), previous.as_str(), true), ("", previous.as_str(), false), (current.as_str(), "", false), ("", "", false), (r#"<w:spacing w:before="120"/>"#, previous.as_str(), false), (current.as_str(), r#"<w:spacing w:before="120"/>"#, false)] {
                        let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:pPr>{now}<w:jc w:val="right"/><w:pPrChange w:id="1" w:author="Ada"><w:pPr>{old}<w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr><w:r><w:t>text</w:t></w:r></w:p></w:body></w:document>"#);
                        let imported = super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default());
                        if !supported { assert!(matches!(imported, Err(ImportError::Unsupported(_)))); continue; }
                        let mut doc = imported.unwrap_or_else(|error| panic!("explicit relative states under {rule} default were rejected: {error}")).doc;
                        for _ in 0..2 {
                            assert_eq!(doc.blocks[0].para.line_spacing, 1.5); assert!(doc.blocks[0].para.absolute_line_spacing.is_none());
                            let mut core = crate::editor::core::Core::new(doc.clone()); assert_eq!(core.review_all(false), 1); assert_eq!(core.doc.blocks[0].para.line_spacing, 1.);
                            doc = super::import(&export(&doc, &Options::default()).bytes, &ImportOptions::default()).unwrap().doc;
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn pr18_round4_0004_alignment_rejection_keeps_inherited_spacing() {
        let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:pPr><w:spacing w:line="480" w:lineRule="auto"/></w:pPr></w:style></w:styles>"#);
        let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:pPr><w:jc w:val="right"/><w:pPrChange w:id="1" w:author="Ada"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr><w:r><w:t>text</w:t></w:r></w:p></w:body></w:document>"#);
        let mut doc = super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default()).unwrap().doc;
        for _ in 0..2 {
            let mut core = crate::editor::core::Core::new(doc.clone()); core.review_all(false); assert_eq!(core.doc.blocks[0].para.line_spacing, 2.);
            doc = super::import(&export(&doc, &Options::default()).bytes, &ImportOptions::default()).unwrap().doc;
        }
    }

    #[test]
    fn pr18_delta_036e1499_0001_inherited_indent_is_not_reset_on_rejection() {
        for inherited in [r#"<w:docDefaults><w:pPrDefault><w:pPr><w:ind w:left="360"/></w:pPr></w:pPrDefault></w:docDefaults>"#, r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:basedOn w:val="Base"/></w:style><w:style w:type="paragraph" w:styleId="Base"><w:pPr><w:ind w:left="360"/></w:pPr></w:style>"#] {
            let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}">{inherited}</w:styles>"#);
            for old in ["", r#"<w:ind w:right="0"/>"#, r#"<w:ind w:left="300"/>"#] {
                let history = format!(r#"<w:pPrChange w:id="1" w:author="Ada"><w:pPr>{old}<w:jc w:val="left"/></w:pPr></w:pPrChange>"#);
                for revision in ["", history.as_str()] {
                    let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:pPr><w:ind w:left="720"/><w:jc w:val="right"/>{revision}</w:pPr><w:r><w:t>text</w:t></w:r></w:p></w:body></w:document>"#);
                    let imported = super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default());
                    let inherits = !revision.is_empty() && !old.contains("w:left");
                    let mut doc = match imported { Err(ImportError::Unsupported(_)) if inherits => continue, other => other.unwrap().doc };
                    for _ in 0..2 {
                        let mut core = crate::editor::core::Core::new(doc.clone()); core.review_all(false);
                        assert_eq!(core.doc.blocks[0].para.indent_left, if revision.is_empty() { 48. } else if inherits { 24. } else { 20. });
                        doc = super::import(&export(&doc, &Options::default()).bytes, &ImportOptions::default()).unwrap().doc;
                    }
                }
            }
        }
    }

    #[test]
    fn pr18_delta_5ae15f5a_0001_inherited_default_zero_indent_is_preserved() {
        for attribute in ["left", "right", "firstLine"] {
            for value in ["0", "-0", "+0", "000"] {
                let indent = format!(r#"<w:pPr><w:ind w:{attribute}="{value}"/></w:pPr>"#);
                for defaults in [format!("<w:docDefaults><w:pPrDefault>{indent}</w:pPrDefault></w:docDefaults>"), format!(r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:basedOn w:val="Base"/>{indent}</w:style><w:style w:type="paragraph" w:styleId="Base"><w:pPr><w:ind w:{attribute}="360"/></w:pPr></w:style>"#)] {
                    let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}">{defaults}</w:styles>"#);
                    let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:pPr><w:jc w:val="right"/><w:pPrChange w:id="1" w:author="Ada"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr><w:r><w:t>text</w:t></w:r></w:p></w:body></w:document>"#);
                    let mut doc = super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default()).unwrap().doc;
                    for _ in 0..2 {
                        for accept in [false, true] { let mut core = crate::editor::core::Core::new(doc.clone()); assert_eq!(core.review_all(accept), 1); assert_eq!(core.doc.blocks[0].para, crate::model::Paragraph::default()); }
                        doc = super::import(&export(&doc, &Options::default()).bytes, &ImportOptions::default()).unwrap().doc;
                    }
                }
            }
        }
    }

    #[test]
    fn pr18_delta_d69755fb_0001_cross_type_base_cannot_mask_default_indent() {
        for kind in ["character", "table", "paragraph"] {
            let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:docDefaults><w:pPrDefault><w:pPr><w:ind w:left="360"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:basedOn w:val="Base"/></w:style><w:style w:type="{kind}" w:styleId="Base"><w:pPr><w:ind w:left="0"/></w:pPr></w:style></w:styles>"#);
            let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:pPr><w:jc w:val="right"/><w:pPrChange w:id="1" w:author="Ada"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr><w:r><w:t>text</w:t></w:r></w:p></w:body></w:document>"#);
            match super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default()) {
                Err(ImportError::Unsupported(_)) if kind != "paragraph" => {},
                Ok(imported) => { let mut core = crate::editor::core::Core::new(imported.doc); core.review_all(false); assert_eq!(core.doc.blocks[0].para.indent_left, if kind == "paragraph" { 0. } else { 24. }, "{kind}"); },
                Err(error) => panic!("same-type zero inheritance rejected: {error}"),
            }
        }
    }

    #[test]
    fn pr18_delta_d69755fb_0002_table_style_history_cannot_lose_indent() {
        for props in ["", r#"<w:pPr><w:ind w:left="720"/></w:pPr>"#, r#"<w:tblStylePr w:type="firstRow"><w:pPr><w:ind w:left="720"/></w:pPr></w:tblStylePr>"#] {
            for inherited in [false, true] {
                let style = if inherited { format!(r#"<w:style w:type="table" w:default="1" w:styleId="T"><w:basedOn w:val="Base"/></w:style><w:style w:type="table" w:styleId="Base">{props}</w:style>"#) } else { format!(r#"<w:style w:type="table" w:default="1" w:styleId="T">{props}</w:style>"#) };
                let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:docDefaults><w:pPrDefault><w:pPr><w:ind w:left="0"/></w:pPr></w:pPrDefault></w:docDefaults>{style}</w:styles>"#);
                for history in ["", r#"<w:pPrChange w:id="1" w:author="Ada"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange>"#] {
                  for selector in ["", r#"<w:tblStyle w:val="T"/>"#] {
                    let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:tbl><w:tblPr>{selector}<w:tblLook w:firstRow="1"/></w:tblPr><w:tblGrid><w:gridCol w:w="1500"/></w:tblGrid><w:tr><w:tc><w:p><w:pPr><w:jc w:val="right"/>{history}</w:pPr><w:r><w:t>text</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#);
                    match super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default()) {
                        Err(ImportError::Unsupported(_)) if !history.is_empty() && !props.is_empty() => {},
                        Ok(imported) if !history.is_empty() => { let mut core = crate::editor::core::Core::new(imported.doc); core.review_all(false); let BlockKind::Table(table) = &core.doc.blocks[0].kind else { panic!("table was flattened") }; assert_eq!(table.rows[0][0].blocks[0].para.indent_left, if props.is_empty() { 0. } else { 48. }); },
                        Ok(_) => {}, Err(error) => panic!("ordinary styled table rejected: {error}"),
                    }
                  }
                }
            }
        }
    }

    fn related_docx(main_path: &str, main: &str, parts: &[(&str, &str, &str)]) -> Vec<u8> {
        let mut package = Package::new();
        package.put(main_path, main.as_bytes().to_vec(), None);
        package.set_rels("", &[Rel {
            id: "rIdOfficeDocument".into(),
            kind: format!("{OFFICE_REL_NS}/officeDocument"),
            target: main_path.into(),
            external: false,
        }]);
        let mut relationships = Vec::new();
        for (index, (kind, target, xml)) in parts.iter().enumerate() {
            package.put(target, xml.as_bytes().to_vec(), None);
            relationships.push(Rel {
                id: format!("rId{}", index + 1),
                kind: format!("{OFFICE_REL_NS}/{kind}"),
                target: (*target).into(),
                external: false,
            });
        }
        package.set_rels(main_path, &relationships);
        package.write()
    }

    #[test]
    fn source_toc_detector_recognizes_sdt_simple_and_split_complex_fields() {
        let sdt = wml(r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>"#);
        let simple = wml(r#"<w:p><w:fldSimple w:instr=" TOC \o &quot;1-3&quot; "><w:r><w:t>Contents</w:t></w:r></w:fldSimple></w:p>"#);
        let complex = wml(r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TO</w:instrText></w:r></w:p><w:p><w:r><w:instrText>C \o &quot;1-3&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Contents</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#);
        for xml in [sdt, simple, complex] {
            let package = Package::read(&raw_docx(&xml)).unwrap();
            assert!(source_has_toc(&package).unwrap());
        }
        let default_namespace = format!(r#"<document xmlns="{WORD_NS}" xmlns:w="{WORD_NS}"><body><sdt><sdtPr><docPartObj><docPartGallery w:val="Table of Contents"/></docPartObj></sdtPr></sdt></body></document>"#);
        assert!(source_has_toc(&Package::read(&raw_docx(&default_namespace)).unwrap()).unwrap());
        let strict = format!(r#"<s:document xmlns:s="{STRICT_WORD_NS}"><s:body><s:fldSimple s:instr="toc \h"/></s:body></s:document>"#);
        assert!(source_has_toc(&Package::read(&raw_docx(&strict)).unwrap()).unwrap());
    }

    #[test]
    fn source_toc_detector_uses_main_and_related_styles_and_only_used_styles() {
        let main = format!(r#"<d:document xmlns:d="{WORD_NS}"><d:body><d:p><d:pPr><d:pStyle d:val="CustomContents"/></d:pPr><d:r><d:t>Contents</d:t></d:r></d:p></d:body></d:document>"#);
        let styles = format!(r#"<q:styles xmlns:q="{WORD_NS}"><q:style q:styleId="CustomContents"><q:name q:val="Table of Contents"/></q:style></q:styles>"#);
        let bytes = related_docx("custom/document.xml", &main, &[("styles", "custom/styles.xml", &styles)]);
        assert!(source_has_toc(&Package::read(&bytes).unwrap()).unwrap());

        let main = wml("<w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:t>Heading</w:t></w:r></w:p>");
        let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:style w:styleId="TOC1"><w:name w:val="TOC 1"/></w:style></w:styles>"#);
        let mut package = Package::read(&raw_docx(&main)).unwrap();
        package.put("word/styles.xml", styles.into_bytes(), None);
        assert!(!source_has_toc(&Package::read(&package.write()).unwrap()).unwrap());

        let main = format!(r#"<q:document xmlns:q="{WORD_NS}"><q:body><q:p><q:pPr><q:pStyle q:val="NamedStyle"/></q:pPr></q:p></q:body></q:document>"#);
        let styles = format!(r#"<q:styles xmlns:q="{WORD_NS}"><q:style q:styleId="NamedStyle"><q:name q:val="TOC Index"/></q:style></q:styles>"#);
        let mut package = Package::new();
        package.put("word/document.xml", main.into_bytes(), None);
        package.put("word/styles.xml", styles.into_bytes(), None);
        assert!(source_has_toc(&package).unwrap());

        let legacy = wml(r#"<w:p><w:pPr><w:pStyle w:val="TOCWhatever"/></w:pPr><w:r><w:t>legacy skip</w:t></w:r></w:p>"#);
        let package = Package::read(&raw_docx(&legacy)).unwrap();
        assert!(source_has_toc(&package).unwrap());
        let imported = super::import(&package.write(), &ImportOptions::default()).unwrap();
        assert_eq!(imported.doc.blocks.len(), 1);
        assert!(crate::toc::is_toc(&imported.doc.blocks[0]));
    }

    #[test]
    fn source_toc_detector_ignores_non_toc_and_foreign_signals() {
        let bodies = [
            r#"<w:p><w:r><w:t>Table of Contents</w:t></w:r></w:p>"#,
            r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Bibliography"/></w:docPartObj></w:sdtPr></w:sdt>"#,
            r#"<w:p><w:fldSimple w:instr="PAGE"/></w:p>"#,
            r#"<w:p><w:fldSimple w:instr="PAGEREF _Toc1"/></w:p>"#,
            r#"<w:p><w:fldSimple w:instr="TOCFOO \o"/></w:p>"#,
            r#"<w:p><w:fldSimple w:instr="HYPERLINK \l &quot;TOC&quot;"/></w:p>"#,
            r#"<w:p><w:r><w:instrText>TOC</w:instrText></w:r></w:p>"#,
            r#"<w:sdt><w:sdtPr><w:docPartObj><f:docPartGallery xmlns:f="urn:foreign" f:val="Table of Contents"/></w:docPartObj></w:sdtPr></w:sdt>"#,
            r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery xmlns:f="urn:foreign" f:val="Table of Contents"/></w:docPartObj></w:sdtPr></w:sdt>"#,
            r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery val="Table of Contents"/></w:docPartObj></w:sdtPr></w:sdt>"#,
            r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery xmlns:w="urn:foreign" w:val="Table of Contents"/></w:docPartObj></w:sdtPr></w:sdt>"#,
            r#"<w:sdt><w:sdtPr><w:docPartObj><u:docPartGallery u:val="Table of Contents"/></w:docPartObj></w:sdtPr></w:sdt>"#,
            r#"<w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj>"#,
            r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:instrText>TO</w:instrText><w:fldChar w:fldCharType="begin"/><w:instrText>C</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>nested result</w:t><w:fldChar w:fldCharType="end"/><w:instrText> \\o</w:instrText><w:fldChar w:fldCharType="separate"/><w:fldChar w:fldCharType="end"/></w:p>"#,
            r#"<w:p><w:fldChar w:fldCharType="begin"/><w:instrText>TO</w:instrText><f:instrText xmlns:f="urn:foreign">C</f:instrText><w:instrText> \\o</w:instrText><w:fldChar w:fldCharType="separate"/><w:fldChar w:fldCharType="end"/></w:p>"#,
            r#"<w:tbl><w:tr><w:tc><w:p><w:fldChar w:fldCharType="begin"/><w:instrText>TO</w:instrText></w:p></w:tc><w:tc><w:p><w:instrText>C \\o</w:instrText><w:fldChar w:fldCharType="separate"/><w:fldChar w:fldCharType="end"/></w:p></w:tc></w:tr></w:tbl>"#,
            r#"<w:p><w:fldChar w:fldCharType="begin"/><w:instrText>TO</w:instrText></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>unrelated cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:instrText>C \\o</w:instrText><w:fldChar w:fldCharType="separate"/><w:fldChar w:fldCharType="end"/></w:p>"#,
        ];
        for (index, body) in bodies.into_iter().enumerate() {
            let package = Package::read(&raw_docx(&wml(body))).unwrap();
            assert!(!source_has_toc(&package).unwrap(), "case {index}");
        }
    }

    #[test]
    fn source_toc_detector_isolates_textbox_story_fields() {
        let split_body_field = wml(r#"<w:p><w:fldChar w:fldCharType="begin"/><w:instrText>TO</w:instrText><w:drawing><w:txbxContent><w:p><w:instrText>C</w:instrText></w:p></w:txbxContent></w:drawing><w:fldChar w:fldCharType="separate"/><w:t>cached</w:t><w:fldChar w:fldCharType="end"/></w:p>"#);
        let package = Package::read(&raw_docx(&split_body_field)).unwrap();
        assert!(!source_has_toc(&package).unwrap(), "textbox instruction must not complete a body field");

        let body_field_with_textbox_field = wml(r#"<w:p><w:fldChar w:fldCharType="begin"/><w:instrText>TOC</w:instrText><w:drawing><w:txbxContent><w:p><w:fldChar w:fldCharType="begin"/><w:instrText>PAGE</w:instrText><w:fldChar w:fldCharType="separate"/><w:t>1</w:t><w:fldChar w:fldCharType="end"/></w:p></w:txbxContent></w:drawing><w:fldChar w:fldCharType="separate"/><w:t>Contents</w:t><w:fldChar w:fldCharType="end"/></w:p>"#);
        let package = Package::read(&raw_docx(&body_field_with_textbox_field)).unwrap();
        assert!(source_has_toc(&package).unwrap(), "textbox field must not invalidate a body TOC field");

        let textbox_toc = wml(r#"<w:p><w:drawing><w:txbxContent><w:p><w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr></w:sdt></w:p></w:txbxContent></w:drawing></w:p>"#);
        let package = Package::read(&raw_docx(&textbox_toc)).unwrap();
        assert!(!source_has_toc(&package).unwrap(), "textbox TOC is not a body regeneration intent");

        let foreign_instruction = wml(r#"<w:p><w:fldChar w:fldCharType="begin"/><w:instrText>TO</w:instrText><f:opaque xmlns:f="urn:foreign"><w:instrText>C</w:instrText></f:opaque><w:fldChar w:fldCharType="separate"/><w:fldChar w:fldCharType="end"/></w:p>"#);
        let package = Package::read(&raw_docx(&foreign_instruction)).unwrap();
        assert!(!source_has_toc(&package).unwrap(), "foreign instruction must not complete a body field");
    }

    #[test]
    fn source_toc_detector_fails_closed_for_malformed_main_xml_and_unclosed_body_field() {
        for xml in [
            "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>",
            r#"<f:document xmlns:f="urn:foreign"><f:body/></f:document>"#,
        ] {
            assert!(matches!(source_has_toc(&Package::read(&raw_docx(xml)).unwrap()), Err(ImportError::Malformed(_))));
        }
        let multiple_bodies = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body/><w:body><w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr></w:sdt></w:body></w:document>"#);
        assert!(matches!(source_has_toc(&Package::read(&raw_docx(&multiple_bodies)).unwrap()), Err(ImportError::Malformed(_))));
        let unclosed = wml(r#"<w:p><w:fldChar w:fldCharType="begin"/><w:instrText>TOC</w:instrText></w:p>"#);
        assert!(matches!(source_has_toc(&Package::read(&raw_docx(&unclosed)).unwrap()), Err(ImportError::Unsupported(_))));
    }

    fn revision_test_package_with_image(bytes: &[u8]) -> Vec<u8> {
        let mut package = Package::read(bytes).unwrap();
        let main = package.main_part().unwrap();
        let mut xml = package.text(&main).unwrap();
        if !xml.contains("xmlns:a=") { xml = xml.replacen("<w:document ", &format!("<w:document xmlns:a=\"{DRAWING_NS}\" "), 1); }
        if !xml.contains("xmlns:r=") { xml = xml.replacen("<w:document ", &format!("<w:document xmlns:r=\"{OFFICE_REL_NS}\" "), 1); }
        xml = xml.replace("</w:body>", r#"<w:p><w:r><w:drawing><a:blip r:embed="rIdRevisionTestImage"/></w:drawing></w:r></w:p></w:body>"#);
        package.put(&main, xml.into_bytes(), None);
        let png = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==").unwrap();
        package.put("word/media/revision-test.png", png, Some("image/png"));
        let mut rels = package.rels(&main);
        rels.push(Rel { id: "rIdRevisionTestImage".into(), kind: format!("{OFFICE_REL_NS}/image"), target: "word/media/revision-test.png".into(), external: false });
        package.set_rels(&main, &rels);
        package.write()
    }

    fn assert_field_rejected_before_media(main: &str, case: &str) {
        let bytes = revision_test_package_with_image(&related_docx("word/document.xml", main, &[]));
        let library_root = std::env::temp_dir().join(format!("pureoffice-field-revision-rejected-{case}-{}", uuid::Uuid::new_v4()));
        assert!(!library_root.exists());
        let result = super::import(&bytes, &ImportOptions { library_root: Some(&library_root), ..Default::default() });
        let diagnostic = result.as_ref().err().map(ToString::to_string).unwrap_or_else(|| "import succeeded".into());
        let created_library = library_root.exists();
        if created_library { std::fs::remove_dir_all(&library_root).unwrap(); }
        assert!(matches!(result, Err(ImportError::Unsupported(_))), "{case}: {diagnostic}");
        assert!(!created_library, "{case}: field preflight ran after media extraction");
    }

    fn revision_test_rewrite_main(bytes: &[u8], edit: impl FnOnce(&mut String)) -> Vec<u8> {
        let mut package = Package::read(bytes).unwrap();
        let main = package.main_part().unwrap();
        let mut xml = package.text(&main).unwrap();
        edit(&mut xml);
        package.put(&main, xml.into_bytes(), None);
        package.write()
    }

    #[test]
    fn text_around_an_index_field_is_kept() {
        let r = |t: &str| format!(r#"<w:r><w:t xml:space="preserve">{t}</w:t></w:r>"#);
        let fc = |k: &str| format!(r#"<w:r><w:fldChar w:fldCharType="{k}"/></w:r>"#);
        let instr = r#"<w:r><w:instrText xml:space="preserve"> INDEX \e "	" \c "2" </w:instrText></w:r>"#;
        // Two paragraphs: text, the field's start and first line / last line, the end, text.
        let body = format!("<w:p>{}{}{instr}{}{}</w:p><w:p>{}{}{}</w:p><w:p>{}</w:p>", r("前言"), fc("begin"), fc("separate"), r("北京, 1"), r("上海, 2"), fc("end"), r("结语"), r("正文"));
        let doc = super::import(&raw_docx(&wml(&body)), &ImportOptions::default()).unwrap().doc;
        let texts: Vec<_> = doc.blocks.iter().map(|b| if crate::index::is_index(b) { "[索引]".to_string() } else { b.text.text.clone() }).collect();
        assert_eq!(texts, ["前言", "[索引]", "结语", "正文"]);
        // In one paragraph, with nothing outside: only the index.
        let body = format!("<w:p>{}{instr}{}{}{}</w:p>", fc("begin"), fc("separate"), r("北京, 1"), fc("end"));
        let doc = super::import(&raw_docx(&wml(&body)), &ImportOptions::default()).unwrap().doc;
        assert_eq!(doc.blocks.iter().filter(|b| crate::index::is_index(b)).count(), 1);
        assert!(doc.blocks.iter().all(|b| crate::index::is_index(b) || b.text.text.is_empty()));
        // In one paragraph, text on both sides.
        let body = format!("<w:p>{}{}{instr}{}{}{}{}</w:p>", r("左"), fc("begin"), fc("separate"), r("北京, 1"), fc("end"), r("右"));
        let doc = super::import(&raw_docx(&wml(&body)), &ImportOptions::default()).unwrap().doc;
        let texts: Vec<_> = doc.blocks.iter().map(|b| if crate::index::is_index(b) { "[索引]".to_string() } else { b.text.text.clone() }).collect();
        assert_eq!(texts, ["左", "[索引]", "右"]);
    }

    fn wml(body: &str) -> String {
        format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:r="{OFFICE_REL_NS}" xmlns:a="{DRAWING_NS}"><w:body>{body}</w:body></w:document>"#)
    }

    fn assert_unsupported(main: &str) {
        let result = super::import(&raw_docx(main), &ImportOptions::default());
        let diagnostic = result.as_ref().err().map(ToString::to_string).unwrap_or_else(|| "import succeeded".into());
        assert!(matches!(result, Err(ImportError::Unsupported(_))), "expected Unsupported for {main}; got {diagnostic}");
    }

    fn assert_bytes_unsupported(bytes: &[u8]) {
        assert!(matches!(super::import(bytes, &ImportOptions::default()), Err(ImportError::Unsupported(_))));
    }

    fn tracked_runs(text: &RichText) -> Vec<(String, Marks)> {
        text.spans().filter_map(|(range, marks)| marks.tracked.as_ref().map(|_| (text.text[range].to_string(), (*marks).clone()))).collect()
    }

    fn tracked_projection(doc: &Document) -> Vec<Vec<(String, Marks)>> {
        let mut out = vec![tracked_runs(&doc.blocks[0].text)];
        let BlockKind::Table(table) = &doc.blocks[1].kind else { panic!("expected the raw two-column table"); };
        for row in &table.rows {
            for cell in row {
                for block in &cell.blocks {
                    let runs = tracked_runs(&block.text);
                    if !runs.is_empty() { out.push(runs); }
                }
            }
        }
        out
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum TokenLocation { Body, Cell }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum TrackedToken { Tab, Break, TextBreak }

    impl TrackedToken {
        fn xml(self) -> &'static str {
            match self {
                Self::Tab => "<w:tab/>",
                Self::Break => "<w:br/>",
                Self::TextBreak => "<w:br w:type=\"textWrapping\"/>",
            }
        }

        fn text(self) -> &'static str {
            match self { Self::Tab => "\t", Self::Break | Self::TextBreak => "\n" }
        }
    }

    fn token_text(doc: &Document, location: TokenLocation) -> &RichText {
        match location {
            TokenLocation::Body => &doc.blocks[0].text,
            TokenLocation::Cell => {
                let BlockKind::Table(table) = &doc.blocks[0].kind else { panic!("expected one-cell table"); };
                &table.rows[0][0].blocks[0].text
            }
        }
    }

    fn token_document(location: TokenLocation, text: &str) -> Document {
        match location {
            TokenLocation::Body => Document { blocks: vec![Block::text(text)], ..Default::default() },
            TokenLocation::Cell => {
                let cell = TableCell { blocks: vec![Block::text(text)], ..TableCell::empty() };
                let table = Table { column_grid: None, column_revisions: vec![None; 1], col_widths: vec![100.], col_aligns: vec![], header_rows: 0, header_col: false, row_revisions: vec![None], rows: vec![vec![cell]] };
                Document { blocks: vec![Block::new(BlockKind::Table(table), RichText::default())], ..Default::default() }
            }
        }
    }

    fn tracked_token_package(location: TokenLocation, kind: crate::model::TrackKind, token: TrackedToken, pure: bool) -> Vec<u8> {
        let text_tag = if kind == crate::model::TrackKind::Ins { "t" } else { "delText" };
        let token_run = format!(r#"<w:r><w:rPr><w:i/><w:u w:val="single"/><w:sz w:val="24"/><w:color w:val="336699"/></w:rPr>{}</w:r>"#, token.xml());
        let runs = if pure {
            token_run
        } else {
            format!(r#"<w:r><w:rPr><w:b/><w:sz w:val="28"/><w:rFonts w:ascii="Noto Sans" w:eastAsia="Noto Sans"/></w:rPr><w:{text_tag}>甲</w:{text_tag}></w:r>{token_run}<w:r><w:rPr><w:strike/><w:color w:val="993366"/></w:rPr><w:{text_tag}>乙</w:{text_tag}></w:r>"#)
        };
        let wrapper = if kind == crate::model::TrackKind::Ins { "ins" } else { "del" };
        let (prefix, suffix) = if pure { ("", "") } else { (r#"<w:r><w:t>前</w:t></w:r>"#, r#"<w:r><w:t>后</w:t></w:r>"#) };
        let paragraph = format!(r#"<w:p>{prefix}<w:commentRangeStart w:id="4"/><w:{wrapper} w:id="77" w:author="Token probe" w:date="2024-05-06T07:08:09Z">{runs}</w:{wrapper}><w:commentRangeEnd w:id="4"/>{suffix}</w:p>"#);
        let body = match location {
            TokenLocation::Body => paragraph,
            TokenLocation::Cell => format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p>{}</w:p></w:tc></w:tr></w:tbl>"#, paragraph.trim_start_matches("<w:p>").trim_end_matches("</w:p>")),
        };
        let main = wml(&body);
        let comments = format!(r#"<w:comments xmlns:w="{WORD_NS}"><w:comment w:id="4" w:author="Reviewer" w:date="2024-05-06"><w:p><w:r><w:t>Token comment</w:t></w:r></w:p></w:comment></w:comments>"#);
        related_docx("word/document.xml", &main, &[("comments", "word/comments.xml", &comments)])
    }

    fn legacy_literal_tab_package(location: TokenLocation, kind: crate::model::TrackKind) -> Vec<u8> {
        let mut package = Package::read(&tracked_token_package(location, kind, TrackedToken::Tab, false)).unwrap();
        let tag = if kind == crate::model::TrackKind::Ins { "t" } else { "delText" };
        let xml = package.text("word/document.xml").unwrap();
        assert_eq!(xml.matches("<w:tab/>").count(), 1);
        let literal_tab = format!("<w:{tag} xml:space=\"preserve\">\t</w:{tag}>");
        package.put("word/document.xml", xml.replace("<w:tab/>", &literal_tab).into_bytes(), None);
        package.write()
    }

    fn text_element_has_literal_tab(xml: &str, tag: &str) -> bool {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let mut rest = xml;
        while let Some(start) = rest.find(&open) {
            let content = start + open.len();
            if rest.as_bytes().get(content).is_some_and(|c| c.is_ascii_whitespace() || *c == b'>') {
                let content_start = content + rest[content..].find('>').unwrap() + 1;
                let content_end = content_start + rest[content_start..].find(&close).unwrap();
                if rest[content_start..content_end].contains('\t') {
                    return true;
                }
                rest = &rest[content_end + close.len()..];
            } else {
                rest = &rest[content..];
            }
        }
        false
    }

    fn assert_no_literal_tab_in_text_nodes(xml: &str) {
        assert!(!text_element_has_literal_tab(xml, "w:t"), "literal TAB in w:t: {xml}");
        assert!(!text_element_has_literal_tab(xml, "w:delText"), "literal TAB in w:delText: {xml}");
    }

    fn assert_standard_tab_xml(bytes: &[u8], count: usize) -> String {
        let package = Package::read(bytes).unwrap();
        let xml = package.text("word/document.xml").unwrap();
        assert_eq!(xml.matches("<w:tab/>").count(), count);
        assert_no_literal_tab_in_text_nodes(&xml);
        xml
    }

    fn assert_tracked_tab_xml(bytes: &[u8], kind: crate::model::TrackKind, pure: bool) {
        let xml = assert_standard_tab_xml(bytes, 1);
        let rpr = "<w:rPr><w:i/><w:iCs/><w:u w:val=\"single\"/><w:sz w:val=\"24\"/><w:szCs w:val=\"24\"/><w:color w:val=\"336699\"/></w:rPr>";
        assert!(xml.contains(&format!("<w:r>{rpr}<w:tab/></w:r>")), "{xml}");
        let wrapper = if kind == crate::model::TrackKind::Ins { "ins" } else { "del" };
        assert!(xml.contains(&format!("<w:{wrapper} w:id=\"77\" w:author=\"Token probe\" w:date=\"2024-05-06T07:08:09Z\">")), "{xml}");
        if kind == crate::model::TrackKind::Del && !pure {
            assert!(xml.contains("<w:delText xml:space=\"preserve\">甲</w:delText>"), "{xml}");
            assert!(xml.contains("<w:delText xml:space=\"preserve\">乙</w:delText>"), "{xml}");
        }
    }

    fn assert_hyperlink_tab_xml(bytes: &[u8]) {
        let package = Package::read(bytes).unwrap();
        let xml = package.text("word/document.xml").unwrap();
        assert_standard_tab_xml(bytes, 1);
        let start = xml.find("<w:hyperlink ").unwrap();
        let end = start + xml[start..].find("</w:hyperlink>").unwrap() + "</w:hyperlink>".len();
        let link = &xml[start..end];
        let run_start = link.find("<w:r>").unwrap();
        let run_end = run_start + link[run_start..].find("</w:r>").unwrap() + "</w:r>".len();
        let run = &link[run_start..run_end];
        assert!(run.contains("<w:rPr>") && run.contains("<w:tab/>"), "{run}");
        let open_end = link.find('>').unwrap();
        let open = &link[..open_end];
        let rel_start = open.find("r:id=\"").unwrap() + "r:id=\"".len();
        let rel_id = &open[rel_start..rel_start + open[rel_start..].find('"').unwrap()];
        let rel = package.target("word/document.xml", rel_id).unwrap();
        assert!(rel.external);
        assert_eq!(rel.target, "https://example.com/token");
    }

    fn tracked_mixed_tab_package(location: TokenLocation, kind: crate::model::TrackKind, text: &str) -> Vec<u8> {
        let tag = if kind == crate::model::TrackKind::Ins { "t" } else { "delText" };
        let wrapper = if kind == crate::model::TrackKind::Ins { "ins" } else { "del" };
        let paragraph = format!(r#"<w:p><w:{wrapper} w:id="77" w:author="Token probe" w:date="2024-05-06T07:08:09Z"><w:r><w:rPr><w:i/><w:u w:val="single"/></w:rPr><w:{tag} xml:space="preserve">{text}</w:{tag}></w:r></w:{wrapper}></w:p>"#);
        let body = match location {
            TokenLocation::Body => paragraph,
            TokenLocation::Cell => format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p>{}</w:p></w:tc></w:tr></w:tbl>"#, paragraph.trim_start_matches("<w:p>").trim_end_matches("</w:p>")),
        };
        related_docx("word/document.xml", &wml(&body), &[])
    }

    fn mixed_tab_cell_hyperlink_package() -> Vec<u8> {
        let text = "A\tB\nC";
        let body = format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p></w:tc><w:tc><w:tcPr/><w:p><w:hyperlink r:id="rIdLink"><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r></w:hyperlink></w:p></w:tc></w:tr></w:tbl>"#);
        let mut package = Package::read(&related_docx("word/document.xml", &wml(&body), &[])).unwrap();
        package.set_rels("word/document.xml", &[Rel {
            id: "rIdLink".into(), kind: format!("{OFFICE_REL_NS}/hyperlink"), target: "https://example.com/token".into(), external: true,
        }]);
        package.write()
    }

    fn is_word_element(node: roxmltree::Node<'_, '_>, name: &str) -> bool {
        node.tag_name().namespace() == Some(WORD_NS) && node.tag_name().name() == name
    }

    fn expected_mixed_run_tokens(text: &str, text_tag: &str) -> Vec<Vec<String>> {
        let mut runs = Vec::new();
        for (line_index, line) in text.split('\n').enumerate() {
            if line_index > 0 { runs.push(vec!["br".into()]); }
            let parts: Vec<_> = line.split('\t').collect();
            let mut tokens = Vec::new();
            for (index, part) in parts.iter().enumerate() {
                if !part.is_empty() { tokens.push(format!("{text_tag}:{part}")); }
                if index + 1 < parts.len() { tokens.push("tab".into()); }
            }
            runs.push(tokens);
        }
        runs
    }

    fn assert_mixed_runs(parent: roxmltree::Node<'_, '_>, text: &str, text_tag: &str, expected_props: &[&str]) {
        let runs: Vec<_> = parent.children().filter(|node| is_word_element(*node, "r")).collect();
        let expected = expected_mixed_run_tokens(text, text_tag);
        assert_eq!(runs.len(), expected.len(), "{parent:?}");
        let mut shared_rpr = None;
        for (run, expected_tokens) in runs.iter().zip(expected) {
            let rpr: Vec<_> = run.children().filter(|node| is_word_element(*node, "rPr")).collect();
            assert!(rpr.len() <= 1, "{run:?}");
            if !expected_props.is_empty() { assert_eq!(rpr.len(), 1, "{run:?}"); }
            let properties: Vec<String> = rpr.first().into_iter().flat_map(|rpr| rpr.children().filter(|node| node.is_element())).map(|node| node.tag_name().name().to_owned()).collect();
            assert_eq!(properties, expected_props, "{run:?}");
            let mut signature: Vec<String> = rpr.first().into_iter().flat_map(|rpr| rpr.children().filter(|node| node.is_element())).map(|node| {
                let mut attrs: Vec<_> = node.attributes().map(|attr| format!("{}:{}={}", attr.namespace().unwrap_or(""), attr.name(), attr.value())).collect();
                attrs.sort();
                format!("{}:{attrs:?}", node.tag_name().name())
            }).collect();
            signature.sort();
            if let Some(previous) = &shared_rpr { assert_eq!(&signature, previous, "{run:?}"); }
            else { shared_rpr = Some(signature); }
            let tokens: Vec<String> = run.children().filter(|node| node.is_element() && !is_word_element(*node, "rPr")).map(|node| {
                let name = node.tag_name().name();
                match name {
                    "t" | "delText" => format!("{name}:{}", node.text().unwrap_or_default()),
                    "tab" | "br" => name.to_owned(),
                    _ => panic!("unexpected run child {node:?}"),
                }
            }).collect();
            assert_eq!(tokens, expected_tokens, "{run:?}");
        }
    }

    fn assert_tracked_mixed_tab_xml(bytes: &[u8], location: TokenLocation, kind: crate::model::TrackKind, text: &str) {
        let xml = assert_standard_tab_xml(bytes, text.matches('\t').count());
        let wrapper_name = if kind == crate::model::TrackKind::Ins { "ins" } else { "del" };
        let text_tag = if kind == crate::model::TrackKind::Ins { "t" } else { "delText" };
        assert!(xml.contains(&format!("<w:{wrapper_name} w:id=\"77\" w:author=\"Token probe\" w:date=\"2024-05-06T07:08:09Z\">")), "{xml}");
        let tree = roxmltree::Document::parse(&xml).unwrap();
        let wrappers: Vec<_> = tree.root_element().descendants().filter(|node| is_word_element(*node, wrapper_name)).collect();
        assert_eq!(wrappers.len(), 1, "{xml}");
        assert_eq!(wrappers[0].ancestors().any(|node| is_word_element(node, "tc")), location == TokenLocation::Cell);
        let other_text_tag = if text_tag == "t" { "delText" } else { "t" };
        assert_eq!(wrappers[0].descendants().filter(|node| is_word_element(*node, other_text_tag)).count(), 0, "{xml}");
        assert_mixed_runs(wrappers[0], text, text_tag, &["i", "iCs", "u"]);
    }

    fn table_cell_text(doc: &Document, index: usize) -> &RichText {
        let BlockKind::Table(table) = &doc.blocks[0].kind else { panic!("expected one-row table"); };
        &table.rows[0][index].blocks[0].text
    }

    fn assert_mixed_table_cell_xml(bytes: &[u8]) {
        let package = Package::read(bytes).unwrap();
        let xml = assert_standard_tab_xml(bytes, 2);
        let tree = roxmltree::Document::parse(&xml).unwrap();
        let cells: Vec<_> = tree.root_element().descendants().filter(|node| is_word_element(*node, "tc")).collect();
        assert_eq!(cells.len(), 2, "{xml}");
        assert!(!cells[0].descendants().any(|node| is_word_element(node, "hyperlink")), "{xml}");
        let plain_paragraph = cells[0].descendants().find(|node| is_word_element(*node, "p")).unwrap();
        assert_mixed_runs(plain_paragraph, "A\tB\nC", "t", &[]);
        let links: Vec<_> = cells[1].descendants().filter(|node| is_word_element(*node, "hyperlink")).collect();
        assert_eq!(links.len(), 1, "{xml}");
        assert_mixed_runs(links[0], "A\tB\nC", "t", &["rStyle", "b", "bCs"]);
        let start = xml.find("<w:hyperlink ").unwrap();
        let end = start + xml[start..].find("</w:hyperlink>").unwrap() + "</w:hyperlink>".len();
        let open = &xml[start..start + xml[start..].find('>').unwrap()];
        let rel_start = open.find("r:id=\"").unwrap() + "r:id=\"".len();
        let rel_id = &open[rel_start..rel_start + open[rel_start..].find('"').unwrap()];
        let rel = package.target("word/document.xml", rel_id).unwrap();
        assert!(rel.external);
        assert_eq!(rel.target, "https://example.com/token");
        assert_eq!(xml[start..end].matches("<w:tab/>").count(), 1);
    }

    fn ordinary_link_token_package() -> Vec<u8> {
        let main = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:r="{OFFICE_REL_NS}"><w:body><w:p><w:hyperlink r:id="rIdLink"><w:r><w:rPr><w:b/><w:sz w:val="28"/></w:rPr><w:tab/><w:br/><w:br w:type="textWrapping"/><w:t>尾</w:t></w:r></w:hyperlink></w:p></w:body></w:document>"#);
        let mut package = Package::new();
        package.put("word/document.xml", main.into_bytes(), None);
        package.set_rels("", &[Rel { id: "rIdOfficeDocument".into(), kind: format!("{OFFICE_REL_NS}/officeDocument"), target: "word/document.xml".into(), external: false }]);
        package.set_rels("word/document.xml", &[Rel { id: "rIdLink".into(), kind: format!("{OFFICE_REL_NS}/hyperlink"), target: "https://example.com/token".into(), external: true }]);
        package.write()
    }

    fn expected_token_text(kind: crate::model::TrackKind, token: TrackedToken, pure: bool) -> RichText {
        let tracked = crate::model::Tracked { kind, id: "77".into(), author: "Token probe".into(), date: "2024-05-06T07:08:09Z".into() };
        let mut text = RichText::default();
        if !pure { text.push("前", Marks::default()); }
        if !pure {
            text.push("甲", Marks { bold: true, size: Some(14.), font: Some("Noto Sans".into()), tracked: Some(tracked.clone()), ..Default::default() });
        }
        text.push(token.text(), Marks { italic: true, underline: true, size: Some(12.), color_hex: Some(0x336699), tracked: Some(tracked.clone()), ..Default::default() });
        if !pure {
            text.push("乙", Marks { strike: true, color_hex: Some(0x993366), tracked: Some(tracked), ..Default::default() });
        }
        if !pure { text.push("后", Marks::default()); }
        text
    }

    fn without_comment(mut marks: Marks) -> Marks {
        marks.comment = None;
        marks
    }

    fn assert_tracked_token_doc(doc: &Document, location: TokenLocation, expected: &RichText, kind: crate::model::TrackKind) {
        let text = token_text(doc, location);
        let actual = charwise_marks(text).into_iter().map(|(ch, marks)| (ch, without_comment(marks))).collect::<Vec<_>>();
        let expected = charwise_marks(expected).into_iter().map(|(ch, marks)| (ch, without_comment(marks))).collect::<Vec<_>>();
        assert_eq!(actual, expected);
        assert_eq!(doc.comments.len(), 1);
        let comment_id = doc.comments[0].id.as_str();
        for (_, marks) in text.spans() {
            if let Some(tracked) = marks.tracked.as_ref() {
                assert_eq!(tracked.kind, kind);
                assert_eq!(tracked.id, "77");
                assert_eq!(tracked.author, "Token probe");
                assert_eq!(tracked.date, "2024-05-06T07:08:09Z");
                assert_eq!(marks.comment.as_deref(), Some(comment_id));
            } else {
                assert!(marks.comment.is_none());
            }
        }
    }

    fn expected_reviewed_token_marks(expected: &RichText, accept: bool) -> Vec<(char, Marks)> {
        charwise_marks(expected).into_iter().filter_map(|(ch, mut marks)| {
            let keep = match marks.tracked.as_ref().map(|tracked| tracked.kind) {
                Some(crate::model::TrackKind::Ins) => accept,
                Some(crate::model::TrackKind::Del) => !accept,
                None => true,
            };
            if !keep { return None; }
            marks.tracked = None;
            Some((ch, without_comment(marks)))
        }).collect()
    }

    fn assert_tracked_token_review(doc: &Document, location: TokenLocation, expected: &RichText, kind: crate::model::TrackKind) {
        for accept in [true, false] {
            let expected_reviewed = expected_reviewed_token_marks(expected, accept);
            let mut core = crate::editor::core::Core::new(doc.clone());
            assert!(core.review_all(accept) > 0);
            let reviewed = token_text(&core.doc, location);
            let actual = charwise_marks(reviewed).into_iter().map(|(ch, marks)| (ch, without_comment(marks))).collect::<Vec<_>>();
            assert_eq!(actual, expected_reviewed);
            assert!(reviewed.runs.iter().all(|run| run.marks.tracked.is_none()));
            assert!(core.undo());
            assert_tracked_token_doc(&core.doc, location, expected, kind);
            assert!(core.redo());
            let redone = token_text(&core.doc, location);
            let actual = charwise_marks(redone).into_iter().map(|(ch, marks)| (ch, without_comment(marks))).collect::<Vec<_>>();
            assert_eq!(actual, expected_reviewed);
        }
    }

    fn revision_test_kinds() -> Vec<(&'static str, BlockKind)> {
        vec![
            ("heading-auto", BlockKind::Heading { level: 2, seq_auto: true }),
            ("heading-manual", BlockKind::Heading { level: 2, seq_auto: false }),
            ("bullet", BlockKind::Bullet),
            ("ordered", BlockKind::Ordered { seq: Some(4) }),
            ("todo-open", BlockKind::Todo { done: false }),
            ("todo-done", BlockKind::Todo { done: true }),
        ]
    }

    fn revision_test_text(kind: &BlockKind) -> RichText {
        let done = matches!(kind, BlockKind::Todo { done: true });
        let mut text = RichText::default();
        text.push("左", Marks {
            bold: true, underline: true, strike: done, size: Some(14.), font: Some("Noto Sans".into()),
            color_hex: Some(0x336699), ..Default::default()
        });
        text.push("右", Marks {
            italic: true, strike: done, size: Some(12.), font: Some("Noto Serif".into()),
            color_hex: Some(0x993366), ..Default::default()
        });
        text
    }

    fn charwise_marks(text: &RichText) -> Vec<(char, Marks)> {
        let spans: Vec<_> = text.spans().map(|(range, marks)| (range, marks.clone())).collect();
        text.text.char_indices().map(|(offset, ch)| {
            let marks = spans.iter().find(|(range, _)| range.start <= offset && offset < range.end).map(|(_, marks)| marks.clone()).unwrap_or_default();
            (ch, marks)
        }).collect()
    }

    fn expected_revision_import_text(text: &RichText, kind: &BlockKind) -> RichText {
        let mut expected = text.clone();
        if matches!(kind, BlockKind::Todo { done: true }) {
            for run in &mut expected.runs { run.marks.strike = false; }
        }
        expected
    }

    fn revision_wrapper_texts(xml: &str) -> Vec<String> {
        fn walk(el: &El, out: &mut Vec<String>) {
            if matches!(el.name.as_str(), "w:ins" | "w:del") {
                out.push(revision_paragraph_text(el));
            } else {
                for child in el.children.iter().filter_map(Node::el) { walk(child, out); }
            }
        }
        let dom = parse_dom(xml).unwrap();
        let mut out = vec![];
        for el in dom.iter().filter_map(Node::el) { walk(el, &mut out); }
        out
    }

    fn tracked_text_fixture() -> String {
        format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:r="{OFFICE_REL_NS}"><w:body>
            <w:p><w:ins w:id="11" w:author="Ada" w:date="2024-04-05T00:00:00Z"><w:r><w:rPr><w:b/></w:rPr><w:t>加粗🙂</w:t></w:r><w:r><w:rPr><w:i/><w:sz w:val="28"/><w:rFonts w:ascii="Noto Sans" w:eastAsia="Noto Sans"/><w:color w:val="336699"/></w:rPr><w:t>彩色</w:t></w:r></w:ins><w:del w:id="12" w:author="Bo" w:date="2024-04-06T00:00:00Z"><w:r><w:rPr><w:strike/></w:rPr><w:delText>旧🙂</w:delText></w:r></w:del><w:r><w:t>plain text</w:t></w:r></w:p>
            <w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr>
                <w:tc><w:p><w:ins w:id="21" w:author="Cell" w:date="2024-04-07T00:00:00Z"><w:r><w:rPr><w:i/></w:rPr><w:t>单元格插入</w:t></w:r></w:ins></w:p></w:tc>
                <w:tc><w:p><w:del w:id="22" w:author="Cell" w:date="2024-04-08T00:00:00Z"><w:r><w:delText>单元格删除</w:delText></w:r></w:del></w:p></w:tc>
            </w:tr></w:tbl>
        </w:body></w:document>"#)
    }

    #[test]
    fn rpr_change_imports_previous_format() {
        let bytes = raw_docx(&format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:r><w:rPr><w:rPrChange w:id="9" w:author="Ada" w:date="2024-04-05T00:00:00Z"><w:rPr/></w:rPrChange></w:rPr><w:t>text</w:t></w:r></w:p></w:body></w:document>"#));
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let revision = imported.doc.blocks[0].text.spans().find_map(|(_, marks)| marks.format_revision.as_ref()).unwrap();
        assert_eq!(revision.metadata.id, "9");
        assert!(!revision.previous.bold);
    }

    #[test]
    fn pr18_new6_absolute_spacing_is_not_silently_rewritten_as_a_multiplier() {
        for rule in ["exact", "atLeast"] {
            for value in [480, 481, 0, -240] {
                let xml = format!("<w:document xmlns:w=\"{WORD_NS}\"><w:body><w:p><w:pPr><w:spacing w:line=\"{value}\" w:lineRule=\"{rule}\"/></w:pPr><w:r><w:t>x</w:t></w:r></w:p></w:body></w:document>");
                let mut document = import(&raw_docx(&xml), &ImportOptions::default()).unwrap().doc;
                for _ in 0..2 {
                    let mut core = crate::editor::core::Core::new(document);
                    let id = core.doc.blocks[0].id; core.set_tracking(true, "Ada"); let before = core.doc.clone(); core.set_align(&[id], Align::Center);
                    assert_eq!(core.take_track_error(), Some(crate::editor::core::TrackEditError::Formatting)); assert_eq!(core.doc, before);
                    let para = core.doc.blocks[0].para;
                    assert_eq!(para.line_spacing, 0.); assert_eq!(para.absolute_line_spacing, crate::model::AbsoluteLineSpacing::parse(rule, &value.to_string()));
                    assert_eq!(serde_json::from_str::<crate::model::Paragraph>(&serde_json::to_string(&para).unwrap()).unwrap(), para);
                    document = crate::docxml::parse(&crate::docxml::serialize(&core.doc)).unwrap(); assert_eq!(document.blocks[0].para, para);
                    let bytes = export(&document, &Options::default()).bytes; let saved = Package::read(&bytes).unwrap().text("word/document.xml").unwrap();
                    assert!(saved.contains(&format!("w:line=\"{value}\" w:lineRule=\"{rule}\"")), "{saved}");
                    document = import(&bytes, &ImportOptions::default()).unwrap().doc; assert_eq!(document.blocks[0].para, para);
                }
            }
        }
        assert_eq!(serde_json::from_str::<crate::model::Paragraph>("{}").unwrap(), Default::default());
        for xml in ["<p line-rule=\"exact\">x</p>", "<p line-rule=\"bogus\" line-twips=\"480\">x</p>"] { assert!(crate::docxml::parse(xml).is_err()); }
    }

    #[test]
    fn pr18_round3_0005_inherited_line_height_is_not_zeroed() {
        let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:pPr><w:pStyle w:val="Tall"/><w:spacing w:before="120"/></w:pPr><w:r><w:t>text</w:t></w:r></w:p></w:body></w:document>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:style w:type="paragraph" w:styleId="Tall"><w:pPr><w:spacing w:line="480" w:lineRule="auto"/></w:pPr></w:style></w:styles>"#);
        let imported = super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default()).unwrap();
        assert_eq!(imported.doc.blocks[0].para.line_spacing, 2.);
    }

    #[test]
    fn pr18_round3_0005_line_spacing_inheritance_defaults_chains_and_overrides() {
        let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:docDefaults><w:pPrDefault><w:pPr><w:spacing w:line="720"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Base"><w:pPr><w:spacing w:line="480" w:lineRule="exact"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Child"><w:basedOn w:val="Base"/></w:style><w:style w:type="character" w:default="1" w:styleId="Character"/><w:style w:type="paragraph" w:styleId="Cycle"><w:basedOn w:val="Cycle"/></w:style></w:styles>"#);
        for (ppr, multiplier, absolute) in [("", 0., Some(AbsoluteLineSpacing::Exact(480))), (r#"<w:pStyle w:val="Child"/><w:spacing w:before="120"/>"#, 0., Some(AbsoluteLineSpacing::Exact(480))), (r#"<w:pStyle w:val="Child"/><w:spacing w:line="240" w:lineRule="auto"/>"#, 1., None), (r#"<w:pStyle w:val="Cycle"/>"#, 0., None)] {
            let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:pPr>{ppr}</w:pPr><w:r><w:t>text</w:t></w:r></w:p></w:body></w:document>"#);
            let mut doc = super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default()).unwrap().doc;
            for _ in 0..2 { assert_eq!(doc.blocks[0].para.line_spacing, multiplier); assert_eq!(doc.blocks[0].para.absolute_line_spacing, absolute); doc = super::import(&export(&doc, &Options::default()).bytes, &ImportOptions::default()).unwrap().doc; }
        }
    }

    #[test]
    fn modeled_current_and_previous_property_values_import_losslessly() {
        let xml = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body>
            <w:p><w:pPr><w:jc w:val="center"/><w:ind w:left="120" w:firstLine="60"/><w:spacing w:before="120" w:after="240" w:line="360" w:lineRule="auto"/><w:pPrChange w:id="20"><w:pPr><w:jc w:val="left"/><w:ind w:left="60"/><w:spacing w:line="240" w:lineRule="auto"/></w:pPr></w:pPrChange></w:pPr>
              <w:r><w:rPr><w:b/><w:bCs/><w:i/><w:iCs/><w:u w:val="single"/><w:rFonts w:ascii="Arial" w:eastAsia="Arial" w:hAnsi="Arial"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:color w:val="336699"/><w:vertAlign w:val="superscript"/><w:rPrChange w:id="21"><w:rPr><w:b w:val="0"/><w:bCs w:val="0"/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:rPrChange></w:rPr><w:t>x</w:t></w:r>
            </w:p>
        </w:body></w:document>"#);
        let imported = super::import(&raw_docx(&xml), &ImportOptions::default()).unwrap();
        let block = &imported.doc.blocks[0];
        assert_eq!(block.align, Align::Center);
        assert_eq!(block.paragraph_format_revision.as_ref().unwrap().previous.align, Align::Left);
        let marks = block.text.spans().next().unwrap().1;
        assert!(marks.bold && marks.italic && marks.underline);
        assert_eq!(marks.size, Some(12.));
        assert_eq!(marks.format_revision.as_ref().unwrap().previous.size, Some(10.));
    }

    /// Word tracks a change of the spacing or of 双行合一 itself: rejected, the old comes back.
    #[test]
    fn character_spacing_histories_import_and_reject() {
        let doc = |current: &str, previous: &str| super::import(&raw_docx(&wml(&format!(r#"<w:p><w:r><w:rPr>{current}<w:rPrChange w:id="1" w:author="A"><w:rPr>{previous}</w:rPr></w:rPrChange></w:rPr><w:t>字</w:t></w:r></w:p>"#))), &ImportOptions::default()).unwrap().doc;
        let (wide, narrow, two) = (r#"<w:spacing w:val="40"/>"#, r#"<w:spacing w:val="-15"/>"#, r#"<w:eastAsianLayout w:id="5" w:combine="1"/>"#);
        for (current, previous, now, old) in [(wide, "", (Some(2.), false), (None, false)), ("", narrow, (None, false), (Some(-0.75), false)), (two, wide, (None, true), (Some(2.), false))] {
            for (accept, expected) in [(true, now), (false, old)] {
                let mut core = crate::editor::core::Core::new(doc(current, previous));
                assert_eq!(core.review_all(accept), 1);
                let ext = core.doc.blocks[0].text.runs[0].marks.ext();
                assert_eq!((ext.spacing, ext.combine), expected, "{current} {previous}");
            }
        }
    }

    #[test]
    fn property_histories_reject_unmodeled_values_duplicates_and_object_runs() {
        let run = |current: &str, previous: &str| format!(r#"<w:p><w:r><w:rPr>{current}<w:rPrChange w:id="1"><w:rPr>{previous}</w:rPr></w:rPrChange></w:rPr><w:t>x</w:t></w:r></w:p>"#);
        let paragraph = |current: &str, previous: &str| format!(r#"<w:p><w:pPr>{current}<w:pPrChange w:id="2"><w:pPr>{previous}</w:pPr></w:pPrChange></w:pPr><w:r><w:t>x</w:t></w:r></w:p>"#);
        let cases = [
            run(r#"<w:u w:val="double"/>"#, ""),
            run("", r#"<w:u w:val="wave"/>"#),
            run(r#"<w:rFonts w:ascii="A" w:eastAsia="B"/>"#, ""),
            run("", r#"<w:rFonts w:ascii="A" w:hAnsi="B"/>"#),
            run(r#"<w:rFonts w:hAnsi="Arial"/>"#, ""),
            run("", r#"<w:rFonts w:hAnsi="Arial"/>"#),
            run(r#"<w:rFonts w:ascii="Arial" w:hAnsi="Arial"/>"#, ""),
            run("", r#"<w:rFonts w:ascii="Arial" w:hAnsi="Arial"/>"#),
            run(r#"<w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Consolas"/>"#, ""),
            run("", r#"<w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Consolas"/>"#),
            run(r#"<w:b/><w:bCs w:val="0"/>"#, ""),
            run("", r#"<w:i/><w:iCs w:val="0"/>"#),
            run(r#"<w:bCs/>"#, ""),
            run(r#"<w:sz w:val="24"/><w:szCs w:val="26"/>"#, ""),
            run("", r#"<w:szCs w:val="20"/>"#),
            run(r#"<w:sz w:val="NaN"/>"#, ""),
            run("", r#"<w:sz w:val="801"/>"#),
            run(r#"<w:sz/>"#, ""),
            run(r#"<w:shd w:val="pct50" w:fill="FFFF00"/>"#, ""),
            run(r#"<w:shd w:val="solid" w:fill="FBBFBC"/>"#, ""),
            run("", r#"<w:shd w:val="solid" w:fill="FBBFBC"/>"#),
            run(r#"<w:shd w:val="clear" w:fill="F2F3F4"/>"#, ""),
            run("", r#"<w:shd w:val="clear" w:fill="F2F3F4"/>"#),
            run(r#"<w:shd w:val="clear" w:fill="F2F3F5"/>"#, ""),
            run("", r#"<w:shd w:val="clear" w:fill="F2F3F5"/>"#),
            run(r#"<w:shd w:val="clear" w:fill="00FBBFBC"/>"#, ""),
            run("", r##"<w:shd w:val="clear" w:fill="#FBBFBC"/>"##),
            run(r#"<w:color w:val="auto"/>"#, ""),
            run(r#"<w:spacing w:val="NaN"/>"#, ""),
            run("", r#"<w:spacing w:val="31681"/>"#),
            run(r#"<w:spacing/>"#, ""),
            run("", r#"<w:spacing w:before="20"/>"#),
            run(r#"<w:eastAsianLayout w:id="1" w:vert="1"/>"#, ""),
            run("", r#"<w:eastAsianLayout w:id="1" w:combine="1" w:combineBrackets="round"/>"#),
            run("", r#"<w:eastAsianLayout w:id="1"/>"#),
            run("", r#"<w:color w:val="auto"/>"#),
            run("", r#"<w:shd w:val="clear" w:fill="010203"/>"#),
            run(r#"<w:b/><w:b/>"#, ""),
            run(r#"<w:b/><w:rPrChange w:id="3"><w:rPr/></w:rPrChange>"#, ""),
            paragraph(r#"<w:spacing w:line="240" w:lineRule="exact"/>"#, ""),
            paragraph("", r#"<w:spacing w:line="240" w:lineRule="atLeast"/>"#),
            paragraph(r#"<w:ind w:left="NaN"/>"#, ""),
            paragraph("", r#"<w:ind w:left="31681"/>"#),
            paragraph(r#"<w:spacing w:before="inf"/>"#, ""),
            paragraph("", r#"<w:spacing w:after="31681"/>"#),
            paragraph(r#"<w:ind w:hanging="120"/>"#, ""),
            paragraph(r#"<w:shd w:val="pct50" w:fill="FFFF00"/>"#, ""),
            paragraph(r#"<w:shd w:val="solid" w:fill="FFFFCC"/>"#, ""),
            paragraph("", r#"<w:shd w:val="solid" w:fill="FFFFCC"/>"#),
            paragraph(r#"<w:shd w:val="clear" w:fill="F2F3F4"/>"#, ""),
            paragraph("", r#"<w:shd w:val="clear" w:fill="F2F3F4"/>"#),
            paragraph(r#"<w:shd w:val="clear" w:fill="00FFFFCC"/>"#, ""),
            paragraph("", r##"<w:shd w:val="clear" w:fill="#FFFFCC"/>"##),
            paragraph(r#"<w:shd w:val="nil" w:fill="FFFFCC"/>"#, ""),
            paragraph("", r#"<w:shd w:val="nil" w:fill="FFFFCC"/>"#),
            paragraph("", r#"<w:shd w:val="clear" w:fill="010203"/>"#),
            paragraph(r#"<w:jc w:val="start"/>"#, ""),
            paragraph(r#"<w:jc w:val="left"/><w:jc w:val="right"/>"#, ""),
            paragraph(r#"<w:jc w:val="center"/><w:pPrChange w:id="3"><w:pPr/></w:pPrChange>"#, ""),
        ];
        for fragment in cases { assert_unsupported(&wml(&fragment)); }
        let duplicate_run_sets = wml(r#"<w:p><w:r><w:rPr><w:rPrChange w:id="1"><w:rPr/></w:rPrChange></w:rPr><w:rPr/><w:t>x</w:t></w:r></w:p>"#);
        let duplicate_paragraph_sets = wml(r#"<w:p><w:pPr><w:jc w:val="center"/><w:pPrChange w:id="1"><w:pPr/></w:pPrChange></w:pPr><w:pPr><w:jc w:val="left"/></w:pPr><w:r><w:t>x</w:t></w:r></w:p>"#);
        assert_unsupported(&duplicate_run_sets);
        assert_unsupported(&duplicate_paragraph_sets);
        let object_run = wml(r#"<w:p><w:r><w:rPr><w:rPrChange w:id="4"><w:rPr/></w:rPrChange></w:rPr><w:drawing/><w:t>x</w:t></w:r></w:p>"#);
        assert_unsupported(&object_run);
    }

    #[test]
    fn exact_revised_run_and_paragraph_shading_round_trips() {
        let xml = wml(r#"<w:p>
            <w:pPr><w:shd w:val="clear" w:fill="FFFFCC"/><w:pPrChange w:id="2"><w:pPr><w:shd w:val="clear" w:fill="FFFFCC"/></w:pPr></w:pPrChange></w:pPr>
            <w:r><w:rPr><w:shd w:val="clear" w:fill="FBBFBC"/><w:rPrChange w:id="1"><w:rPr><w:shd w:val="clear" w:fill="FBBFBC"/></w:rPr></w:rPrChange></w:rPr><w:t>x</w:t></w:r>
        </w:p>"#);
        let imported = super::import(&raw_docx(&xml), &ImportOptions::default()).unwrap();
        let saved = export(&imported.doc, &Options::default());
        let reopened = super::import(&saved.bytes, &ImportOptions::default()).unwrap();
        let block = &reopened.doc.blocks[0];
        assert_eq!(block.bg, Some(ColorName("light-yellow".into())));
        assert_eq!(block.paragraph_format_revision.as_ref().unwrap().previous.bg, Some(ColorName("light-yellow".into())));
        let marks = block.text.spans().next().unwrap().1;
        assert_eq!(marks.bg_color, Some(ColorName("light-red".into())));
        assert_eq!(marks.format_revision.as_ref().unwrap().previous.bg_color, Some(ColorName("light-red".into())));
    }

    #[test]
    fn supplied_future_full_fixture_reviews_formats_independently_and_preserves_round_trips() {
        use crate::editor::core::{Core, Pos, ReviewKind, ReviewTarget};
        const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/future-full.docx");

        fn text_revisions(doc: &Document) -> Vec<(String, TrackKind, String, String, String)> {
            let mut revisions = Vec::new();
            for block in &doc.blocks {
                for (range, marks) in block.text.spans() {
                    if let Some(revision) = &marks.tracked {
                        revisions.push((revision.id.clone(), revision.kind, revision.author.clone(), revision.date.clone(), block.text.text[range].to_string()));
                    }
                }
            }
            revisions.sort_by(|left, right| left.0.cmp(&right.0));
            revisions
        }

        fn text_snapshot(doc: &Document) -> Vec<String> {
            let mut texts = vec![doc.title.text.clone()];
            for block in &doc.blocks { texts.push(block.text.text.clone()); }
            texts
        }

        fn section_snapshot(doc: &Document) -> Vec<(String, String)> {
            doc.blocks.iter().filter_map(|block| match &block.kind {
                BlockKind::Section { setup, raw, .. } => Some((format!("{setup:?}"), raw.clone())),
                _ => None,
            }).collect()
        }

        fn wordart_snapshot(doc: &Document) -> Vec<(String, TextBox)> {
            doc.blocks.iter().filter_map(|block| match &block.kind {
                BlockKind::TextBox(textbox) if textbox.word_art.is_some() => Some((block.text.text.clone(), textbox.clone())),
                _ => None,
            }).collect()
        }

        fn revision_count(doc: &Document) -> usize {
            let mut count = 0;
            for block in &doc.blocks {
                for (_, marks) in block.text.spans() {
                    count += usize::from(marks.tracked.is_some()) + usize::from(marks.format_revision.is_some());
                }
                count += usize::from(block.paragraph_format_revision.is_some()) + usize::from(block.paragraph_mark.is_some());
            }
            count
        }

        fn target(doc: &Document, kind: ReviewKind, id: &str) -> ReviewTarget {
            match kind {
                ReviewKind::RunFormat => doc.blocks.iter().find_map(|block| {
                    block.text.spans().find_map(|(range, marks)| marks.format_revision.as_ref()
                        .filter(|revision| revision.metadata.id == id)
                        .map(|_| ReviewTarget { position: Pos::new(block.id, range.start), kind, id: id.into() }))
                }).unwrap(),
                ReviewKind::ParagraphFormat => doc.blocks.iter().find_map(|block| block.paragraph_format_revision.as_ref()
                    .filter(|revision| revision.metadata.id == id)
                    .map(|_| ReviewTarget { position: Pos::new(block.id, 0), kind, id: id.into() })).unwrap(),
                _ => unreachable!(),
            }
        }

        let imported = super::import(FIXTURE, &ImportOptions::default()).unwrap();
        let original = imported.doc;
        let expected_text_revisions = text_revisions(&original);
        assert_eq!(revision_count(&original), 4);
        assert_eq!(expected_text_revisions, vec![
            ("7101".into(), TrackKind::Ins, "Cross Regression QA".into(), "2026-02-03T04:05:06Z".into(), "INSERTED-TEXT".into()),
            ("7102".into(), TrackKind::Del, "Cross Regression QA".into(), "2026-02-03T04:05:07Z".into(), "DELETED-TEXT".into()),
        ]);
        let run_block = target(&original, ReviewKind::RunFormat, "7201").position.block;
        let paragraph_block = target(&original, ReviewKind::ParagraphFormat, "7202").position.block;
        let run_revision = original.blocks.iter().find(|block| block.id == run_block).unwrap().text.spans().next().unwrap().1.format_revision.as_ref().unwrap();
        assert_eq!((run_revision.metadata.id.as_str(), run_revision.metadata.author.as_str(), run_revision.metadata.date.as_str()), ("7201", "Cross Regression QA", "2026-02-03T04:05:08Z"));
        let paragraph_revision = original.blocks.iter().find(|block| block.id == paragraph_block).unwrap().paragraph_format_revision.as_ref().unwrap();
        assert_eq!((paragraph_revision.metadata.id.as_str(), paragraph_revision.metadata.author.as_str(), paragraph_revision.metadata.date.as_str()), ("7202", "Cross Regression QA", "2026-02-03T04:05:09Z"));

        let expected_texts = text_snapshot(&original);
        let expected_sections = section_snapshot(&original);
        let expected_wordart = wordart_snapshot(&original);
        let comparable_page = |mut setup: PageSetup| {
            if setup.header == HeaderFooter::centered(false) { setup.header = HeaderFooter::default(); }
            setup
        };
        let expected_page = comparable_page(imported.page.clone());
        let expected_extra_sections = imported.extra_sections;
        assert_eq!(expected_sections.len(), 1);
        assert!(expected_sections[0].1.contains("w:w=\"10205\""));
        assert_eq!(expected_wordart.len(), 1);
        assert_eq!(expected_wordart[0].0, "WORDART-SENTINEL");
        let all_text = expected_texts.join("\n");
        for sentinel in ["S1-START", "REVISION-PARAGRAPH-START", "REVISION-PARAGRAPH-END", "FORMAT-SENTINEL", "STRUCTURE-SENTINEL", "S1-SECTION-END", "S2-START", "WORDART-SENTINEL", "S2-END"] {
            assert!(all_text.contains(sentinel), "missing sentinel {sentinel}");
        }
        let section = original.blocks.iter().find_map(|block| match &block.kind {
            BlockKind::Section { setup, .. } => Some(setup),
            _ => None,
        }).unwrap();
        assert!(section.custom_paper_mm.is_some());
        assert_eq!((section.sect_pr().pg_w, section.sect_pr().pg_h), (10205, 13606));

        for (kind, id, accept) in [
            (ReviewKind::RunFormat, "7201", true),
            (ReviewKind::RunFormat, "7201", false),
            (ReviewKind::ParagraphFormat, "7202", true),
            (ReviewKind::ParagraphFormat, "7202", false),
        ] {
            let mut core = Core::new(original.clone());
            let target = target(&core.doc, kind, id);
            assert!(core.review_target(&target, accept), "failed to review {kind:?} {id} accept={accept}");
            assert_eq!(text_revisions(&core.doc), expected_text_revisions);
            assert_eq!(revision_count(&core.doc), 3);
            assert_eq!(text_snapshot(&core.doc), expected_texts);
            assert_eq!(section_snapshot(&core.doc), expected_sections);
            assert_eq!(wordart_snapshot(&core.doc), expected_wordart);
            match kind {
                ReviewKind::RunFormat => {
                    let block = core.doc.blocks.iter().find(|block| block.id == run_block).unwrap();
                    let marks = block.text.spans().next().unwrap().1;
                    assert_eq!(marks.bold, !accept);
                    assert!(marks.format_revision.is_none());
                    assert!(core.doc.blocks.iter().find(|block| block.id == paragraph_block).unwrap().paragraph_format_revision.is_some());
                }
                ReviewKind::ParagraphFormat => {
                    let block = core.doc.blocks.iter().find(|block| block.id == paragraph_block).unwrap();
                    assert_eq!(block.align, if accept { Align::Center } else { Align::Left });
                    assert!(block.paragraph_format_revision.is_none());
                    assert!(core.doc.blocks.iter().find(|block| block.id == run_block).unwrap().text.spans().next().unwrap().1.format_revision.is_some());
                }
                _ => unreachable!(),
            }
        }

        let mut core = Core::new(original.clone());
        assert!(core.review_target(&target(&core.doc, ReviewKind::RunFormat, "7201"), false));
        assert!(core.review_target(&target(&core.doc, ReviewKind::ParagraphFormat, "7202"), true));
        let mut doc = core.doc;
        let mut page = imported.page;
        let mut bytes = FIXTURE.to_vec();
        let mut source = Package::read(&bytes).unwrap();
        for pass in 0..2 {
            let options = Options { page: Some(&page), ..Default::default() };
            let saved = export_preserving(&doc, &options, Some(&source), FileKind::Docx).unwrap_or_else(|error| panic!("preserving save {}: {error}", pass + 1));
            bytes = saved.bytes;
            source = Package::read(&bytes).unwrap();
            let reopened = super::import(&bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("reopen {}: {error:?}", pass + 1));
            assert_eq!(text_revisions(&reopened.doc), expected_text_revisions);
            assert_eq!(revision_count(&reopened.doc), 2);
            assert_eq!(text_snapshot(&reopened.doc), expected_texts);
            assert_eq!(section_snapshot(&reopened.doc), expected_sections);
            assert_eq!(wordart_snapshot(&reopened.doc), expected_wordart);
            assert_eq!(reopened.extra_sections, expected_extra_sections);
            assert_eq!(comparable_page(reopened.page.clone()), expected_page);
            let run = reopened.doc.blocks.iter().find(|block| block.text.text.contains("FORMAT-SENTINEL")).unwrap().text.spans().next().unwrap().1;
            assert!(run.bold && run.format_revision.is_none());
            let paragraph = reopened.doc.blocks.iter().find(|block| block.text.text.contains("STRUCTURE-SENTINEL")).unwrap();
            assert_eq!(paragraph.align, Align::Center);
            assert!(paragraph.paragraph_format_revision.is_none());
            doc = reopened.doc;
            page = reopened.page;
        }
    }

    #[test]
    fn a_paragraph_mark_is_kept_whatever_follows_and_rejected_as_in_word() {
        use crate::docxml::serialize;
        let marker = r#"<w:pPr><w:rPr><w:rFonts w:hint="eastAsia"/><w:ins w:id="1" w:author="a" w:date="2026-01-01T00:00:00Z"/><w:lang w:val="en-US"/></w:rPr></w:pPr>"#;
        let p = |props: &str, text: &str| format!(r#"<w:p>{props}<w:r><w:t>{text}</w:t></w:r></w:p>"#);
        let chained = marker.replace(r#"w:id="1""#, r#"w:id="2""#);
        // (what follows "left", all of it with the mark rejected)
        for (next, want) in [
            (String::new(), "<p>left</p>".to_string()),
            (p("", "right"), "<p>leftright</p>".into()),
            (p(r#"<w:pPr><w:jc w:val="center"/></w:pPr>"#, "right"), "<p align=\"center\">leftright</p>".into()),
            (p(r#"<w:pPr><w:pStyle w:val="Heading1"/></w:pPr>"#, "right"), "<h1>leftright</h1>".into()),
            (p(&chained, "middle") + &p("", "right"), "<p pmark=\"ins\" pmark-id=\"2\" pmark-author=\"a\" pmark-date=\"2026-01-01T00:00:00Z\">leftmiddle</p><p>right</p>".into()),
        ] {
            for (before, after) in [("", ""), ("<w:tbl><w:tblGrid><w:gridCol w:w=\"900\"/></w:tblGrid><w:tr><w:tc>", "</w:tc></w:tr></w:tbl>")] {
                let main = wml(&format!("{before}{}{next}{after}", p(marker, "left")));
                let doc = super::import(&raw_docx(&main), &ImportOptions::default()).unwrap().doc;
                let mut c = crate::editor::core::Core::new(doc);
                assert!(c.review_by_id(crate::editor::core::ReviewKind::ParagraphMark, "1", false), "{main}");
                let blocks = if let BlockKind::Table(t) = &c.doc.blocks[0].kind { t.rows[0][0].blocks.clone() } else { c.doc.blocks.clone() };
                let xml: String = serialize(&Document { blocks, ..Default::default() }).split_once("</title>").unwrap().1.lines().map(str::trim_start).collect();
                assert_eq!(xml, want, "{main}");
            }
        }
        assert_unsupported(&wml(&(p(&marker.replace("<w:lang w:val=\"en-US\"/>", "<w:del w:id=\"3\"/>"), "left") + &p("", "right"))));
        // A picture that was there can't have a new end.
        let picture = r#"<w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><a:blip r:embed="rId1"/></wp:inline></w:drawing></w:r>"#;
        assert_unsupported(&wml(&format!("<w:p>{marker}{picture}</w:p><w:p/>")));
        assert_unsupported(&wml(&format!("<w:p><w:ins w:id=\"3\">{}</w:ins></w:p>", picture.replace("<a:blip r:embed=\"rId1\"/>", ""))));
        let new = wml(&format!("<w:p>{marker}<w:ins w:id=\"4\">{picture}</w:ins></w:p><w:p/>"));
        let doc = super::import(&raw_docx(&new), &ImportOptions::default()).unwrap().doc;
        assert_eq!((doc.blocks.len(), matches!(doc.blocks[0].kind, BlockKind::Image { .. }), doc.blocks[0].paragraph_mark.as_ref().map(|t| t.id.as_str())), (2, true, Some("4")));
    }

    #[test]
    fn all_known_unmodeled_word_and_w14_revisions_are_rejected() {
        for fragment in [
            r#"<w:p><w:pPr><w:pPrChange/></w:pPr></w:p>"#,
            r#"<w:p><w:pPr><w:pPrChange w:id="9"><w:pPr><w:tabs/></w:pPr></w:pPrChange></w:pPr></w:p>"#,
            r#"<w:sectPr><w:sectPrChange/></w:sectPr>"#,
            r#"<w:tbl><w:tblPr><w:tblPrChange/></w:tblPr></w:tbl>"#,
            r#"<w:tbl><w:tblPrEx><w:tblPrExChange/></w:tblPrEx></w:tbl>"#,
            r#"<w:tbl><w:tblGrid><w:tblGridChange/></w:tblGrid></w:tbl>"#,
            r#"<w:tr><w:trPr><w:trPrChange/></w:trPr></w:tr>"#,
            r#"<w:tc><w:tcPr><w:tcPrChange/><w:cellIns/><w:cellDel/><w:cellMerge/></w:tcPr></w:tc>"#,
            r#"<w:numPr><w:numberingChange/></w:numPr>"#,
            r#"<w:moveFrom><w:r><w:delText>x</w:delText></w:r></w:moveFrom><w:moveTo><w:r><w:t>x</w:t></w:r></w:moveTo>"#,
            r#"<w:moveFromRangeStart/><w:moveFromRangeEnd/><w:moveToRangeStart/><w:moveToRangeEnd/>"#,
            r#"<w:r><w:delInstrText> PAGE </w:delInstrText></w:r>"#,
            r#"<w:customXmlInsRangeStart/><w:customXmlInsRangeEnd/><w:customXmlDelRangeStart/><w:customXmlDelRangeEnd/>"#,
            r#"<w:customXmlMoveFromRangeStart/><w:customXmlMoveFromRangeEnd/><w:customXmlMoveToRangeStart/><w:customXmlMoveToRangeEnd/>"#,
        ] {
            assert_unsupported(&wml(fragment));
        }
        for fragment in [
            r#"<w14:conflictIns/>"#,
            r#"<w14:conflictDel/>"#,
            r#"<w14:customXmlConflictInsertionRangeStart/><w14:customXmlConflictInsertionRangeEnd/>"#,
            r#"<w14:customXmlConflictDeletionRangeStart/><w14:customXmlConflictDeletionRangeEnd/>"#,
        ] {
            let xml = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:w14="{W14_NS}"><w:body>{fragment}</w:body></w:document>"#);
            assert_unsupported(&xml);
        }
    }

    #[test]
    fn tracked_wrapper_paths_attributes_and_inline_content_are_strict() {
        let cases = [
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:ins w:id="1"><w:p><w:r><w:t>x</w:t></w:r></w:p></w:ins></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:ins w:id="1"><w:del w:id="2"><w:r><w:delText>x</w:delText></w:r></w:del></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:r><w:delText>x</w:delText></w:r></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:ins w:id="1"><w:hyperlink><w:r><w:t>x</w:t></w:r></w:hyperlink></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:ins w:id="1"><w:r><w:fldSimple><w:r><w:t>x</w:t></w:r></w:fldSimple></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:del w:id="1"><w:r><w:drawing/></w:r></w:del></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:ins w:id="1"><w:r><w:object/></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:ins w:id="1" w:future="x"><w:r><w:t>x</w:t></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:ins w:id="1"><w:r><w:delText>x</w:delText></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:del w:id="1"><w:r><w:t>x</w:t></w:r></w:del></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:ins w:id="1"><w:r><w:t></w:t></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:ins w:id="1"><w:r><w:footnoteReference w:id="2"/></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:pPr><w:rPr><w:ins w:id="1"><w:r><w:t>mark</w:t></w:r></w:ins></w:rPr></w:pPr></w:p></w:body></w:document>"#),
        ];
        for xml in cases { assert_unsupported(&xml); }
    }

    #[test]
    fn field_state_before_tracked_text_is_rejected() {
        let body = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:ins w:id="1" w:author="A"><w:r><w:t>tracked result</w:t></w:r></w:ins><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#;
        assert_field_rejected_before_media(&wml(body), "same-paragraph-field-text");
        for token in ["<w:tab/>", "<w:br/>"] {
            let body = format!(r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:ins w:id="2" w:author="A"><w:r>{token}</w:r></w:ins><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#);
            assert_field_rejected_before_media(&wml(&body), "same-paragraph-field-token");
        }
    }

    /// A merge field inserted or deleted with its code, as Word writes it, and
    /// one whose result alone was revised.
    #[test]
    fn tracked_merge_fields_import_as_word_writes_them() {
        let part = |kind: &str| format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#);
        for (wrapper, code, text, kind) in [("ins", "instrText", "t", TrackKind::Ins), ("del", "delInstrText", "delText", TrackKind::Del)] {
            let wrap = |xml: &str| format!(r#"<w:{wrapper} w:id="7" w:author="A" w:date="2024-05-06T07:08:09Z">{xml}</w:{wrapper}>"#);
            let (begin, separate, end) = (part("begin"), part("separate"), part("end"));
            let code = format!(r#"<w:r><w:{code} xml:space="preserve"> MERGEFIELD 姓名 </w:{code}></w:r>"#);
            let said = |t: &str| format!("<w:r><w:{text}>{t}</w:{text}></w:r>");
            let whole = [
                wrap(&[&begin, &code, &separate, &said("张三"), &end].map(String::as_str).concat()),
                [&begin, &code, &separate, &said("张三"), &end].map(|x| wrap(x)).concat(),
                // Only the result.
                format!(r#"{begin}<w:r><w:instrText> MERGEFIELD 姓名 </w:instrText></w:r>{separate}{}{end}"#, wrap(&said("张三"))),
            ];
            for field in &whole {
                let doc = super::import(&raw_docx(&wml(&format!("<w:p><w:r><w:t>前</w:t></w:r>{field}<w:r><w:t>后</w:t></w:r></w:p>"))), &ImportOptions::default()).unwrap().doc;
                let t = &doc.blocks[0].text;
                let runs: Vec<_> = t.spans().map(|(r, m)| (&t.text[r], m.field().map(|f| f.0), m.tracked.as_ref().map(|t| (t.kind, t.id.as_str())))).collect();
                assert_eq!(runs, [("前", None, None), ("张三", Some("MERGEFIELD 姓名"), Some((kind, "7"))), ("后", None, None)], "{field}");
            }
            // Without a result the stand-in is revised too.
            let doc = super::import(&raw_docx(&wml(&format!("<w:p>{}</w:p>", wrap(&[&begin, &code, &end].map(String::as_str).concat())))), &ImportOptions::default()).unwrap().doc;
            assert_eq!(doc.blocks[0].text.text, "«姓名»");
            assert_eq!(doc.blocks[0].text.runs[0].marks.tracked.as_ref().map(|t| t.kind), Some(kind));
            // What the model can't keep is refused as before.
            let page = code.replace("MERGEFIELD 姓名", "PAGE");
            for (name, body) in [
                ("another-field", format!("<w:p>{}</w:p>", wrap(&[&begin, &page, &separate, &said("1"), &end].map(String::as_str).concat()))),
                ("text-in-code", format!("<w:p>{}</w:p>", wrap(&[&begin, &code, &said("x"), &separate, &end].map(String::as_str).concat()))),
                ("nested", format!("<w:p>{}</w:p>", wrap(&[&begin, &code, &separate, &begin, &code, &separate, &said("x"), &end, &end].map(String::as_str).concat()))),
                ("nested-untracked", format!("<w:p>{}{begin}{end}{}</w:p>", wrap(&[&begin, &code, &separate, &said("x")].map(String::as_str).concat()), wrap(&end))),
                ("unclosed", format!("<w:p>{}</w:p><w:p>{}</w:p>", wrap(&[&begin, &code, &separate, &said("x")].map(String::as_str).concat()), wrap(&end))),
                ("next-paragraph", format!("<w:p>{begin}<w:r><w:instrText> MERGEFIELD 姓名 </w:instrText></w:r>{separate}</w:p><w:p>{}</w:p><w:p>{end}</w:p>", wrap(&said("x")))),
                ("end-alone", format!("<w:p>{}</w:p>", wrap(&end))),
            ] {
                assert_field_rejected_before_media(&wml(&body), &format!("{wrapper}-{name}"));
            }
            let other = if wrapper == "ins" { code.replace("instrText", "delInstrText") } else { code.replace("delInstrText", "instrText") };
            assert_unsupported(&wml(&format!("<w:p>{}</w:p>", wrap(&[&begin, &other, &separate, &said("x"), &end].map(String::as_str).concat()))));
        }
    }

    #[test]
    fn tracked_revisions_inside_open_complex_fields_are_rejected_across_paragraphs() {
        for (wrapper, text_tag) in [("ins", "t"), ("del", "delText")] {
            let tracked = format!(r#"<w:{wrapper} w:id="8" w:author="Field probe" w:date="2024-05-06T07:08:09Z"><w:r><w:{text_tag}>result</w:{text_tag}></w:r></w:{wrapper}>"#);
            let field_start = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
            let field_end = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
            let body = format!(r#"<w:p>{field_start}</w:p><w:p>{tracked}</w:p><w:p>{field_end}</w:p>"#);
            assert_field_rejected_before_media(&wml(&body), "cross-paragraph");

            let cell = format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p>{field_start}</w:p><w:p>{tracked}</w:p><w:p>{field_end}</w:p></w:tc></w:tr></w:tbl>"#);
            assert_field_rejected_before_media(&wml(&cell), "same-cell-cross-paragraph");

            for token in ["<w:tab/>", "<w:br/>"] {
                let tracked_token = format!(r#"<w:{wrapper} w:id="10" w:author="Field probe"><w:r>{token}</w:r></w:{wrapper}>"#);
                let body = format!(r#"<w:p>{field_start}</w:p><w:p>{tracked_token}</w:p><w:p>{field_end}</w:p>"#);
                assert_field_rejected_before_media(&wml(&body), "cross-paragraph-token");
                let cell = format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p>{field_start}</w:p><w:p>{tracked_token}</w:p><w:p>{field_end}</w:p></w:tc></w:tr></w:tbl>"#);
                assert_field_rejected_before_media(&wml(&cell), "same-cell-cross-paragraph-token");
            }
        }
    }

    #[test]
    fn tracked_revision_after_nested_field_end_is_rejected_while_outer_field_remains_open() {
        let body = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> OUTER </w:instrText></w:r></w:p>
            <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> INNER </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>inner result</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:ins w:id="9" w:author="Field probe"><w:r><w:t>outer result</w:t></w:r></w:ins></w:p>
            <w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#;
        assert_field_rejected_before_media(&wml(body), "nested-field");
    }

    #[test]
    fn tracked_revision_inside_field_across_table_cells_and_rows_is_rejected() {
        for (wrapper, text_tag) in [("ins", "t"), ("del", "delText")] {
            let tracked = format!(r#"<w:{wrapper} w:id="18" w:author="Field probe"><w:r><w:{text_tag}>result</w:{text_tag}></w:r></w:{wrapper}>"#);
            let body = format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                <w:tr><w:tc><w:tcPr/><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r></w:p></w:tc><w:tc><w:tcPr/><w:p><w:r><w:t>other cell</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:tc><w:tcPr/><w:p>{tracked}</w:p></w:tc><w:tc><w:tcPr/><w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:tc></w:tr></w:tbl>"#);
            assert_field_rejected_before_media(&wml(&body), "cross-cell-row");
        }
    }

    #[test]
    fn field_namespace_scopes_share_frames_and_preserve_binding_resolution() {
        fn el(attrs: &[(&str, &str)]) -> El {
            El { attrs: attrs.iter().map(|(name, value)| ((*name).to_string(), (*value).to_string())).collect(), ..El::default() }
        }

        let root = FieldNamespaceScope::default().nested(&el(&[
            ("xmlns", "urn:root-default"),
            ("xmlns:p", WORD_NS),
            ("xmlns:q", "urn:root-q"),
        ]));
        assert_eq!(root.0.bindings.len(), 3);
        assert_eq!(root.namespace_for_prefix(""), Some("urn:root-default"));
        assert_eq!(root.namespace_for_prefix("p"), Some(WORD_NS));
        assert_eq!(root.expanded_attribute("plain"), Some(("", "plain")));
        assert_eq!(root.expanded_attribute("missing:value"), None);

        let unchanged = root.nested(&el(&[]));
        assert!(Rc::ptr_eq(&root.0, &unchanged.0));

        let child = root.nested(&el(&[("xmlns:p", STRICT_WORD_NS)]));
        assert_eq!(child.0.bindings.len(), 1);
        assert!(Rc::ptr_eq(child.0.parent.as_ref().unwrap(), &root.0));
        assert_eq!(child.namespace_for_prefix("p"), Some(STRICT_WORD_NS));
        assert_eq!(child.namespace_for_prefix("q"), Some("urn:root-q"));
        assert_eq!(root.namespace_for_prefix("p"), Some(WORD_NS));

        let grandchild = child.nested(&el(&[("xmlns:p", "urn:foreign")]));
        assert_eq!(grandchild.0.bindings.len(), 1);
        assert!(Rc::ptr_eq(grandchild.0.parent.as_ref().unwrap(), &child.0));
        assert_eq!(grandchild.expanded_attribute("p:fldCharType"), Some(("urn:foreign", "fldCharType")));
        assert_eq!(child.expanded_attribute("p:fldCharType"), Some((STRICT_WORD_NS, "fldCharType")));
        assert_eq!(root.expanded_attribute("p:fldCharType"), Some((WORD_NS, "fldCharType")));

        let left = root.nested(&el(&[("xmlns:p", "urn:left")]));
        let right = root.nested(&el(&[("xmlns:p", "urn:right")]));
        assert!(Rc::ptr_eq(left.0.parent.as_ref().unwrap(), &root.0));
        assert!(Rc::ptr_eq(right.0.parent.as_ref().unwrap(), &root.0));
        assert_eq!(left.namespace_for_prefix("p"), Some("urn:left"));
        assert_eq!(right.namespace_for_prefix("p"), Some("urn:right"));
        assert_eq!(root.namespace_for_prefix("p"), Some(WORD_NS));

        let empty_prefix = child.nested(&el(&[("xmlns:p", "")]));
        assert_eq!(empty_prefix.0.bindings.len(), 1);
        assert_eq!(empty_prefix.namespace_for_prefix("p"), Some(""));
        assert_eq!(empty_prefix.expanded_attribute("p:fldCharType"), Some(("", "fldCharType")));

        let empty_default = child.nested(&el(&[("xmlns", "")]));
        assert_eq!(empty_default.0.bindings.len(), 1);
        assert_eq!(empty_default.namespace_for_prefix(""), Some(""));
        assert_eq!(empty_default.expanded_attribute("plain"), Some(("", "plain")));
    }

    #[test]
    fn field_namespace_aliases_and_consumer_state_are_checked_independently() {
        let cases = [
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><x:r><w:fldChar w:fldCharType="begin"/></x:r><w:ins w:id="30"><w:r><w:t>same paragraph alias run</w:t></w:r></w:ins><x:r><w:fldChar w:fldCharType="end"/></x:r></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><x:r><w:fldChar w:fldCharType="begin"/></x:r></w:p><w:p><w:ins w:id="30"><w:r><w:t>cross paragraph alias run</w:t></w:r></w:ins></w:p><w:p><x:r><w:fldChar w:fldCharType="end"/></x:r></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><x:hyperlink><x:r><x:fldChar x:fldCharType="begin"/></x:r></x:hyperlink><w:ins w:id="30"><w:r><w:t>alias inline container</w:t></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><x:r><x:fldChar x:fldCharType="end"/></x:r><w:ins w:id="30"><w:r><w:t>consumer remains active</w:t></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><w:r><x:fldChar x:fldCharType="begin"/></w:r></w:p><w:p><w:ins w:id="31"><w:r><w:t>alias result</w:t></w:r></w:ins></w:p><w:p><w:r><x:fldChar x:fldCharType="end"/></w:r></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><w:r><w:fldChar x:fldCharType="begin"/></w:r><w:ins w:id="32"><w:r><w:t>alias attribute</w:t></w:r></w:ins><w:r><w:fldChar x:fldCharType="end"/></w:r></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><x:fldChar x:fldCharType="end"/></w:r><w:ins w:id="33"><w:r><w:t>consumer remains active</w:t></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:r><w:fldChar xmlns:w="urn:foreign" w:fldCharType="begin"/></w:r><w:ins w:id="34"><w:r><w:t>rebound consumer</w:t></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:r><w:fldChar/></w:r><w:ins w:id="35"><w:r><w:t>unknown field type</w:t></w:r></w:ins></w:p></w:body></w:document>"#),
        ];
        for (index, main) in cases.iter().enumerate() { assert_field_rejected_before_media(main, &format!("field-namespace-{index}")); }

        let foreign = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:f="urn:foreign"><w:body><w:p><w:r><f:fldChar f:fldCharType="begin"/></w:r><f:r><w:fldChar w:fldCharType="begin"/></f:r><w:ins w:id="36"><w:r><w:t>kept</w:t></w:r></w:ins></w:p></w:body></w:document>"#);
        let imported = super::import(&raw_docx(&foreign), &ImportOptions::default()).unwrap();
        assert_eq!(tracked_runs(&imported.doc.blocks[0].text).len(), 1);
        assert_eq!(imported.doc.blocks[0].text.text, "kept");

        let completed_alias = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><x:r><x:fldChar x:fldCharType="begin"/></x:r><x:r><x:instrText> PAGE </x:instrText></x:r><x:r><x:fldChar x:fldCharType="separate"/></x:r><w:r><w:t>1</w:t></w:r><x:r><x:fldChar x:fldCharType="end"/></x:r></w:p><w:p><w:ins w:id="37"><w:r><w:t>after alias field</w:t></w:r></w:ins></w:p></w:body></w:document>"#);
        let imported = super::import(&raw_docx(&completed_alias), &ImportOptions::default()).unwrap();
        assert_eq!(imported.doc.blocks[1].text.text, "after alias field");
        assert_eq!(tracked_runs(&imported.doc.blocks[1].text)[0].1.tracked.as_ref().unwrap().id, "37");

        let canonical_begin_alias_end = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p><w:p><x:r><x:fldChar x:fldCharType="end"/></x:r></w:p><w:p><w:ins w:id="38"><w:r><w:t>after alias end</w:t></w:r></w:ins></w:p></w:body></w:document>"#);
        let imported = super::import(&raw_docx(&canonical_begin_alias_end), &ImportOptions::default()).unwrap();
        assert_eq!(tracked_runs(&imported.doc.blocks[2].text)[0].1.tracked.as_ref().unwrap().id, "38");
    }

    #[test]
    fn fields_in_unconsumed_story_subtrees_do_not_contaminate_body_revisions() {
        let tracked = r#"<w:ins w:id="41" w:author="Field scope"><w:r><w:t>kept</w:t></w:r></w:ins>"#;
        let textbox = format!(r#"<w:p><w:r><w:drawing><w:txbxContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p></w:txbxContent></w:drawing></w:r></w:p><w:p>{tracked}</w:p>"#);
        let opaque = format!(r#"<w:p xmlns:f="urn:foreign"><f:opaque><w:r><w:fldChar w:fldCharType="begin"/></w:r></f:opaque>{tracked}</w:p>"#);
        let toc_sdt = format!(r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr><w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p></w:sdtContent></w:sdt><w:p>{tracked}</w:p>"#);
        let ignored_callout_cell = format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:shd w:fill="FFF2CC"/></w:tcPr><w:p><w:r><w:t>callout</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p></w:tc></w:tr></w:tbl><w:p>{tracked}</w:p>"#);
        for body in [textbox, opaque, toc_sdt, ignored_callout_cell] {
            let imported = super::import(&raw_docx(&wml(&body)), &ImportOptions::default()).unwrap();
            assert!(imported.doc.blocks.iter().any(|block| tracked_runs(&block.text).iter().any(|(text, tracked)| text == "kept" && tracked.tracked.as_ref().is_some_and(|change| change.id == "41"))));
        }

        let consumed_grid_cell = r#"<w:tbl><w:tblPr><w:tblBorders><w:top w:val="nil"/><w:left w:val="nil"/><w:bottom w:val="nil"/><w:right w:val="nil"/></w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>grid content</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:ins w:id="42"><w:r><w:t>after grid</w:t></w:r></w:ins></w:p>"#;
        assert_field_rejected_before_media(&wml(consumed_grid_cell), "consumed-grid-cell");

        let simple_scope = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p><w:p><w:fldSimple w:instr="PAGEREF target"><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:fldSimple><w:ins w:id="44"><w:r><w:t>outer result</w:t></w:r></w:ins></w:p><w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#;
        assert_field_rejected_before_media(&wml(simple_scope), "fld-simple-independent-scope");

        let simple_unclosed = wml(r#"<w:p><w:fldSimple w:instr="PAGEREF target"><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:fldSimple></w:p><w:p><w:ins w:id="45"><w:r><w:t>after simple field</w:t></w:r></w:ins></w:p>"#);
        let imported = super::import(&raw_docx(&simple_unclosed), &ImportOptions::default()).unwrap();
        assert!(imported.doc.blocks.iter().any(|block| block.text.text == "after simple field" && tracked_runs(&block.text).iter().any(|(_, marks)| marks.tracked.as_ref().is_some_and(|change| change.id == "45"))));

        let simple_consumer_active = wml(r#"<w:p><w:fldSimple w:instr="PAGEREF target"><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:fldSimple><w:ins w:id="46"><w:r><w:t>same paragraph</w:t></w:r></w:ins></w:p>"#);
        assert_field_rejected_before_media(&simple_consumer_active, "fld-simple-consumer-active");

        let skipped_merge_end = r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:ins w:id="43"><w:r><w:t>after merge</w:t></w:r></w:ins></w:p>"#;
        assert_field_rejected_before_media(&wml(skipped_merge_end), "skipped-vmerge-end");
    }

    #[test]
    fn complete_fields_allow_tracked_text_before_and_after_and_preserve_review_marks() {
        for (wrapper, text_tag, kind) in [("ins", "t", crate::model::TrackKind::Ins), ("del", "delText", crate::model::TrackKind::Del)] {
            let first = format!(r#"<w:{wrapper} w:id="51" w:author="Field review" w:date="2024-05-06T07:08:09Z"><w:r><w:{text_tag}>before</w:{text_tag}></w:r></w:{wrapper}><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:{wrapper} w:id="52" w:author="Field review" w:date="2024-05-06T07:08:09Z"><w:r><w:{text_tag}>after</w:{text_tag}></w:r></w:{wrapper}>"#);
            let next = format!(r#"<w:{wrapper} w:id="53" w:author="Field review" w:date="2024-05-06T07:08:09Z"><w:r><w:{text_tag}>next paragraph</w:{text_tag}></w:r></w:{wrapper}>"#);
            let main = wml(&format!("<w:p>{first}</w:p><w:p>{next}</w:p>"));
            let bytes = related_docx("word/document.xml", &main, &[]);
            let mut source = Package::read(&bytes).unwrap();
            let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap();
            let expected_texts = vec!["before{page}after".to_string(), "next paragraph".to_string()];
            assert_eq!(imported.doc.blocks.iter().map(|block| block.text.text.clone()).collect::<Vec<_>>(), expected_texts);
            let expected_marks = imported.doc.blocks.iter().map(|block| charwise_marks(&block.text)).collect::<Vec<_>>();
            for pass in 0..2 {
                let saved = export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap();
                source = Package::read(&saved.bytes).unwrap();
                imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("{kind:?} preserving pass {pass}: {error}"));
                assert_eq!(imported.doc.blocks.iter().map(|block| block.text.text.clone()).collect::<Vec<_>>(), expected_texts);
                assert_eq!(imported.doc.blocks.iter().map(|block| charwise_marks(&block.text)).collect::<Vec<_>>(), expected_marks);
            }

            for (accept, expected) in [(true, if kind == crate::model::TrackKind::Ins { expected_texts.clone() } else { vec!["{page}".into(), "".into()] }),
                (false, if kind == crate::model::TrackKind::Ins { vec!["{page}".into(), "".into()] } else { expected_texts.clone() })] {
                let mut core = crate::editor::core::Core::new(imported.doc.clone());
                assert!(core.review_all(accept) > 0);
                assert_eq!(core.doc.blocks.iter().map(|block| block.text.text.clone()).collect::<Vec<_>>(), expected);
                assert!(core.doc.blocks.iter().all(|block| block.text.spans().all(|(_, marks)| marks.tracked.is_none())));
                assert!(core.undo());
                assert_eq!(core.doc.blocks.iter().map(|block| block.text.text.clone()).collect::<Vec<_>>(), expected_texts);
                assert_eq!(core.doc.blocks.iter().map(|block| charwise_marks(&block.text)).collect::<Vec<_>>(), expected_marks);
                assert!(core.redo());
                assert_eq!(core.doc.blocks.iter().map(|block| block.text.text.clone()).collect::<Vec<_>>(), expected);
            }
        }
    }

    #[test]
    fn completed_cross_paragraph_and_cross_cell_fields_allow_later_revisions() {
        let verify = |doc: &Document, expected_text: &str, expected_id: &str, expected_kind: crate::model::TrackKind| {
            let mut runs = Vec::new();
            for block in &doc.blocks {
                runs.extend(tracked_runs(&block.text));
                if let BlockKind::Table(table) = &block.kind {
                    for row in &table.rows {
                        for cell in row {
                            for block in &cell.blocks { runs.extend(tracked_runs(&block.text)); }
                        }
                    }
                }
            }
            assert_eq!(runs.len(), 1);
            assert_eq!(runs[0].0, expected_text);
            let tracked = runs[0].1.tracked.as_ref().unwrap();
            assert_eq!(tracked.kind, expected_kind);
            assert_eq!(tracked.id, expected_id);
            assert_eq!(tracked.author, "Completed field");
            assert_eq!(tracked.date, "2024-05-06T07:08:09Z");
        };

        for (wrapper, text_tag, kind) in [("ins", "t", crate::model::TrackKind::Ins), ("del", "delText", crate::model::TrackKind::Del)] {
            let tracked = format!(r#"<w:{wrapper} w:id="61" w:author="Completed field" w:date="2024-05-06T07:08:09Z"><w:r><w:{text_tag}>after complete field</w:{text_tag}></w:r></w:{wrapper}>"#);
            let field = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r></w:p><w:p><w:r><w:t>unrevised result</w:t></w:r></w:p><w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#;
            let main = wml(&format!("{field}<w:p>{tracked}</w:p>"));
            let bytes = related_docx("word/document.xml", &main, &[]);
            let mut source = Package::read(&bytes).unwrap();
            let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap();
            verify(&imported.doc, "after complete field", "61", kind);
            for pass in 0..2 {
                let saved = export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap();
                source = Package::read(&saved.bytes).unwrap();
                imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("cross-paragraph {kind:?} preserving pass {pass}: {error}"));
                verify(&imported.doc, "after complete field", "61", kind);
            }

            let cell_tracked = format!(r#"<w:p><w:{wrapper} w:id="62" w:author="Completed field" w:date="2024-05-06T07:08:09Z"><w:r><w:{text_tag}>after cross-cell field</w:{text_tag}></w:r></w:{wrapper}></w:p>"#);
            let table = format!(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r></w:p></w:tc><w:tc><w:tcPr/><w:p><w:r><w:t>other cell</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:tcPr/><w:p><w:r><w:t>unrevised result</w:t></w:r></w:p></w:tc><w:tc><w:tcPr/><w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>{cell_tracked}</w:tc></w:tr></w:tbl>"#);
            let bytes = related_docx("word/document.xml", &wml(&table), &[]);
            let mut source = Package::read(&bytes).unwrap();
            let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap();
            verify(&imported.doc, "after cross-cell field", "62", kind);
            for pass in 0..2 {
                let saved = export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap();
                source = Package::read(&saved.bytes).unwrap();
                imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("cross-cell {kind:?} preserving pass {pass}: {error}"));
                verify(&imported.doc, "after cross-cell field", "62", kind);
            }
        }
    }

    #[test]
    fn image_import_still_writes_assets_after_field_preflight() {
        let bytes = revision_test_package_with_image(&related_docx("word/document.xml", &wml("<w:p><w:r><w:t>image control</w:t></w:r></w:p>"), &[]));
        let library_root = std::env::temp_dir().join(format!("pureoffice-field-revision-image-control-{}", uuid::Uuid::new_v4()));
        assert!(!library_root.exists());
        let imported = super::import(&bytes, &ImportOptions { library_root: Some(&library_root), ..Default::default() }).unwrap();
        let expected = Package::read(&bytes).unwrap().parts.iter().find(|(name, _)| name == "word/media/revision-test.png").unwrap().1.clone();
        assert!(image::load_from_memory(&expected).is_ok());
        let assets: Vec<_> = std::fs::read_dir(library_root.join("assets")).unwrap().map(|entry| entry.unwrap().path()).collect();
        assert_eq!(assets.len(), 1);
        assert_eq!(std::fs::read(&assets[0]).unwrap(), *expected);
        assert!(imported.doc.blocks.iter().any(|block| matches!(&block.kind, BlockKind::Image { .. })));
        std::fs::remove_dir_all(&library_root).unwrap();
    }

    #[test]
    fn canonical_namespace_aliases_and_rebindings_are_rejected_but_foreign_names_are_ignored() {
        let cases = [
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><x:ins w:id="1"><w:r><w:t>x</w:t></w:r></x:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><x:p><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></x:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><w:ins x:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><w:ins w:id="1"><w:r><x:t>x</x:t></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><ins xmlns="{WORD_NS}" w:id="1"><w:r><w:t>x</w:t></w:r></ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:ins xmlns:w="urn:foreign" w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:del xmlns:w="urn:foreign" w:id="1"><w:r><w:delText>x</w:delText></w:r></w:del></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}"><w:body><w:p><w:r><w:rPr><x:rPrChange/></w:rPr></w:r></w:p></w:body></w:document>"#),
        ];
        for xml in cases { assert_unsupported(&xml); }

        let foreign = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:f="urn:foreign"><w:body><w:p><w:r><w:rPr><f:rPrChange/></w:rPr><w:t>normal</w:t></w:r><f:ins><w:r><w:t>ignored</w:t></w:r></f:ins></w:p></w:body></w:document>"#);
        let imported = super::import(&raw_docx(&foreign), &ImportOptions::default()).unwrap();
        assert_eq!(imported.doc.blocks[0].text.text, "normal");
    }

    #[test]
    fn strict_ooxml_revision_namespaces_and_foreign_deleted_field_names_are_handled() {
        let cases = [
            format!(r#"<w:document xmlns:w="{STRICT_WORD_NS}"><w:body><w:p><w:r><w:rPr><w:rPrChange/></w:rPr></w:r></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{STRICT_WORD_NS}"><w:body><w:p><x:ins><x:r><x:t>tracked</x:t></x:r></x:ins></w:p></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{STRICT_WORD_NS}"><w:body><w:p><w:ins><w:r><w:t>tracked</w:t></w:r></w:ins></w:p></w:body></w:document>"#),
        ];
        for xml in cases { assert_unsupported(&xml); }
        let foreign = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:f="urn:foreign"><w:body><w:p><w:r><f:delInstrText>plain</f:delInstrText><w:t>kept</w:t></w:r></w:p></w:body></w:document>"#);
        let imported = super::import(&raw_docx(&foreign), &ImportOptions::default()).unwrap();
        assert_eq!(imported.doc.blocks[0].text.text, "kept");
    }

    #[test]
    fn revision_scanner_requires_one_root_and_allows_declaration_and_comments() {
        for xml in ["<a/><b/>", "<a/>extra", "before<a/>", "<a>"] {
            let mut total = 0;
            assert!(matches!(scan_revision_part(xml, "test.xml", false, REVISION_LIMITS, &mut total), Err(ImportError::Malformed(_))), "{xml}");
        }
        let mut total = 0;
        assert!(scan_revision_part("<?xml version=\"1.0\"?><!-- before --><a><!-- inside --></a><!-- after -->", "test.xml", false, REVISION_LIMITS, &mut total).is_ok());
        let main = "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body/></w:document><w:document/>";
        assert!(matches!(super::import(&raw_docx(main), &ImportOptions::default()), Err(ImportError::Malformed(_))));
        let duplicate_body = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:r><w:t>first</w:t></w:r></w:p></w:body><w:body><w:p><w:ins w:id="1"><w:r><w:t>tracked</w:t></w:r></w:ins></w:p></w:body></w:document>"#);
        assert!(matches!(super::import(&raw_docx(&duplicate_body), &ImportOptions::default()), Err(ImportError::Malformed(_) | ImportError::Unsupported(_))));
    }

    #[test]
    fn foreign_same_local_names_do_not_block_tracked_text() {
        let xml = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:f="urn:foreign"><w:body><w:p><f:pPr><f:pStyle f:val="Title"/></f:pPr><w:ins w:id="31" w:author="Ada"><w:r><w:rPr><w:b f:val="0"/></w:rPr><w:t>tracked text</w:t></w:r></w:ins></w:p></w:body></w:document>"#);
        let imported = super::import(&raw_docx(&xml), &ImportOptions::default()).unwrap();
        let runs = tracked_runs(&imported.doc.blocks[0].text);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].0, "tracked text");
        assert!(runs[0].1.bold);
        assert_eq!(runs[0].1.tracked.as_ref().unwrap().id, "31");
    }

    #[test]
    fn body_and_single_cell_text_revisions_round_trip_and_remain_reviewable() {
        let main = tracked_text_fixture();
        let bytes = related_docx("word/document.xml", &main, &[]);
        let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let expected = tracked_projection(&imported.doc);
        let body = &expected[0];
        assert_eq!(body[0].0, "加粗🙂");
        assert!(body[0].1.bold);
        assert_eq!(body[0].1.tracked.as_ref().unwrap().id, "11");
        assert_eq!(body[0].1.tracked.as_ref().unwrap().author, "Ada");
        assert_eq!(body[0].1.tracked.as_ref().unwrap().date, "2024-04-05T00:00:00Z");
        assert_eq!(body[1].0, "彩色");
        assert!(body[1].1.italic);
        assert_eq!(body[1].1.size, Some(14.));
        assert_eq!(body[1].1.font.as_deref(), Some("Noto Sans"));
        assert_eq!(body[1].1.color_hex, Some(0x336699));
        assert_eq!(body[2].1.tracked.as_ref().unwrap().kind, crate::model::TrackKind::Del);
        assert!(expected.iter().flatten().any(|(_, marks)| marks.tracked.as_ref().is_some_and(|tracked| tracked.id == "21")));
        assert!(expected.iter().flatten().any(|(_, marks)| marks.tracked.as_ref().is_some_and(|tracked| tracked.id == "22")));

        let mut source = Package::read(&bytes).unwrap();
        for pass in 0..2 {
            let saved = export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap();
            source = Package::read(&saved.bytes).unwrap();
            imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| {
                let saved_package = Package::read(&saved.bytes).unwrap();
                panic!("preserving pass {pass}: {error}\n{}", saved_package.text("word/document.xml").unwrap_or_default())
            });
            assert_eq!(tracked_projection(&imported.doc), expected, "preserving pass {pass}");
        }
        let block_id = imported.doc.blocks[0].id;
        let before_text = imported.doc.blocks[0].text.text.clone();
        let mut edit_core = crate::editor::core::Core::new(imported.doc.clone());
        edit_core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(block_id, before_text.len()));
        edit_core.insert_text(" edited");
        assert!(edit_core.doc.blocks[0].text.text.ends_with(" edited"));
        assert!(edit_core.undo());
        assert_eq!(edit_core.doc.blocks[0].text.text, before_text);
        assert_eq!(tracked_projection(&edit_core.doc), expected);
        assert!(edit_core.redo());
        assert!(edit_core.doc.blocks[0].text.text.ends_with(" edited"));

        let mut reject_core = crate::editor::core::Core::new(imported.doc.clone());
        assert!(reject_core.review_all(false) > 0);
        assert!(tracked_projection(&reject_core.doc).iter().all(Vec::is_empty));
        assert!(reject_core.undo());
        assert_eq!(tracked_projection(&reject_core.doc), expected);
        assert!(reject_core.redo());
        assert!(tracked_projection(&reject_core.doc).iter().all(Vec::is_empty));

        let mut accept_core = crate::editor::core::Core::new(imported.doc.clone());
        assert!(accept_core.review_all(true) > 0);
        assert!(tracked_projection(&accept_core.doc).iter().all(Vec::is_empty));
    }

    #[test]
    fn explicit_tracked_tab_and_break_tokens_preserve_text_marks_and_metadata() {
        for location in [TokenLocation::Body, TokenLocation::Cell] {
            for kind in [crate::model::TrackKind::Ins, crate::model::TrackKind::Del] {
                for token in [TrackedToken::Tab, TrackedToken::Break, TrackedToken::TextBreak] {
                    for pure in [true, false] {
                        let bytes = tracked_token_package(location, kind, token, pure);
                        let expected = expected_token_text(kind, token, pure);
                        for preserving in [false, true] {
                            let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap_or_else(|error| {
                                panic!("{location:?} {kind:?} {token:?} pure={pure}: {error}")
                            });
                            let mut source = Package::read(&bytes).unwrap();
                            assert_tracked_token_doc(&imported.doc, location, &expected, kind);
                            assert_tracked_token_review(&imported.doc, location, &expected, kind);
                            for pass in 0..2 {
                                let saved = if preserving {
                                    export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap()
                                } else {
                                    export(&imported.doc, &Options::default())
                                };
                                if token == TrackedToken::Tab {
                                    assert_tracked_tab_xml(&saved.bytes, kind, pure);
                                }
                                source = Package::read(&saved.bytes).unwrap();
                                imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| {
                                    panic!("{location:?} {kind:?} {token:?} pure={pure} preserving={preserving} pass {pass}: {error}")
                                });
                                assert_tracked_token_doc(&imported.doc, location, &expected, kind);
                                assert_tracked_token_review(&imported.doc, location, &expected, kind);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn writer_serializes_tab_characters_inside_the_original_run() {
        let rpr = "<w:rPr><w:i/><w:iCs/></w:rPr>";
        for (input, tab_count, expected_runs) in [
            (
                "A\tB\nC",
                1,
                format!("<w:r>{rpr}<w:t xml:space=\"preserve\">A</w:t><w:tab/><w:t xml:space=\"preserve\">B</w:t></w:r><w:r>{rpr}<w:br/></w:r><w:r>{rpr}<w:t xml:space=\"preserve\">C</w:t></w:r>"),
            ),
            (
                "\t\t\n\t",
                3,
                format!("<w:r>{rpr}<w:tab/><w:tab/></w:r><w:r>{rpr}<w:br/></w:r><w:r>{rpr}<w:tab/></w:r>"),
            ),
        ] {
            let mut text = RichText::default();
            text.push(input, Marks { italic: true, ..Default::default() });
            let doc = Document { blocks: vec![Block::new(BlockKind::Text, text)], ..Default::default() };
            let bytes = export(&doc, &Options::default()).bytes;
            let xml = assert_standard_tab_xml(&bytes, tab_count);
            assert!(xml.contains(&expected_runs), "input {input:?}: {xml}");
        }
    }

    #[test]
    fn writer_keeps_no_tab_and_empty_line_run_xml_unchanged() {
        let rpr = "<w:rPr><w:i/><w:iCs/></w:rPr>";
        let expected = format!("<w:r>{rpr}<w:t xml:space=\"preserve\">A</w:t></w:r><w:r>{rpr}<w:br/></w:r><w:r>{rpr}<w:t xml:space=\"preserve\"></w:t></w:r><w:r>{rpr}<w:br/></w:r><w:r>{rpr}<w:t xml:space=\"preserve\">B</w:t></w:r>");
        assert_eq!(super::super::run_text_el(rpr, "A\n\nB", "w:t"), expected);
        assert_eq!(super::super::run_text_el(rpr, "", "w:delText"), format!("<w:r>{rpr}<w:delText xml:space=\"preserve\"></w:delText></w:r>"));
    }

    #[test]
    fn paired_empty_tracked_tab_and_break_tokens_are_supported() {
        for location in [TokenLocation::Body, TokenLocation::Cell] {
            for kind in [crate::model::TrackKind::Ins, crate::model::TrackKind::Del] {
                for (token, empty, paired) in [
                    (TrackedToken::Tab, "<w:tab/>", "<w:tab></w:tab>"),
                    (TrackedToken::Break, "<w:br/>", "<w:br></w:br>"),
                    (TrackedToken::TextBreak, "<w:br w:type=\"textWrapping\"/>", "<w:br w:type=\"textWrapping\"></w:br>"),
                ] {
                    let bytes = tracked_token_package(location, kind, token, true);
                    let bytes = revision_test_rewrite_main(&bytes, |xml| {
                        assert!(xml.contains(empty));
                        *xml = xml.replace(empty, paired);
                    });
                    let imported = super::import(&bytes, &ImportOptions::default()).unwrap_or_else(|error| {
                        panic!("{location:?} {kind:?} {token:?}: {error}")
                    });
                    let expected = expected_token_text(kind, token, true);
                    assert_tracked_token_doc(&imported.doc, location, &expected, kind);
                }
            }
        }
    }

    #[test]
    fn model_tab_character_exports_as_explicit_w_tab_and_round_trips_revision_marks() {
        let marks = Marks { bold: true, tracked: Some(crate::model::Tracked {
            kind: crate::model::TrackKind::Ins, id: "model-tab".into(), author: "Model tab".into(), date: "2024-05-06T07:08:09Z".into(),
        }), ..Default::default() };
        let mut text = RichText::default();
        text.push("\t", marks);
        let doc = Document { blocks: vec![Block::new(BlockKind::Text, text.clone())], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let package = Package::read(&bytes).unwrap();
        let xml = assert_standard_tab_xml(&bytes, 1);
        assert!(xml.contains("<w:ins w:id=\"model-tab\" w:author=\"Model tab\" w:date=\"2024-05-06T07:08:09Z\">"));
        let mut source = package;
        let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(charwise_marks(&imported.doc.blocks[0].text), charwise_marks(&text));
        for pass in 0..2 {
            let saved = export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap();
            assert_standard_tab_xml(&saved.bytes, 1);
            source = Package::read(&saved.bytes).unwrap();
            imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("model tab preserving pass {pass}: {error}"));
            assert_eq!(charwise_marks(&imported.doc.blocks[0].text), charwise_marks(&text), "pass {pass}");
        }
    }

    #[test]
    fn legacy_literal_tabs_in_text_and_deleted_text_round_trip_with_marks_and_revisions() {
        for location in [TokenLocation::Body, TokenLocation::Cell] {
            for kind in [crate::model::TrackKind::Ins, crate::model::TrackKind::Del] {
                let bytes = legacy_literal_tab_package(location, kind);
                let tag = if kind == crate::model::TrackKind::Ins { "t" } else { "delText" };
                let input = Package::read(&bytes).unwrap();
                let input_xml = input.text("word/document.xml").unwrap();
                assert!(input_xml.contains(&format!("<w:{tag} xml:space=\"preserve\">\t</w:{tag}>")));
                assert!(!input_xml.contains("<w:tab/>"));
                let expected = expected_token_text(kind, TrackedToken::Tab, false);
                for preserving in [false, true] {
                    let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap();
                    let mut source = Package::read(&bytes).unwrap();
                    assert_tracked_token_doc(&imported.doc, location, &expected, kind);
                    for pass in 0..2 {
                        let saved = if preserving {
                            export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap()
                        } else {
                            export(&imported.doc, &Options::default())
                        };
                        assert_tracked_tab_xml(&saved.bytes, kind, false);
                        source = Package::read(&saved.bytes).unwrap();
                        imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| {
                            panic!("legacy literal {tag} {location:?} {kind:?} preserving={preserving} pass {pass}: {error}")
                        });
                        assert_tracked_token_doc(&imported.doc, location, &expected, kind);
                    }
                }
            }
        }
    }

    #[test]
    fn ordinary_tab_and_break_tokens_keep_run_and_hyperlink_marks() {
        let imported = super::import(&ordinary_link_token_package(), &ImportOptions::default()).unwrap();
        let text = &imported.doc.blocks[0].text;
        assert_eq!(text.text, "\t\n\n尾");
        let marks = Marks { bold: true, size: Some(14.), link: Some("https://example.com/token".into()), ..Default::default() };
        let expected = vec![('\t', marks.clone()), ('\n', marks.clone()), ('\n', marks.clone()), ('尾', marks)];
        assert_eq!(charwise_marks(text), expected);
    }

    #[test]
    fn valid_hyperlink_tabs_export_with_the_original_relationship_and_marks() {
        let bytes = ordinary_link_token_package();
        let marks = Marks { bold: true, size: Some(14.), link: Some("https://example.com/token".into()), ..Default::default() };
        let expected = vec![('\t', marks.clone()), ('\n', marks.clone()), ('\n', marks.clone()), ('尾', marks.clone())];
        for preserving in [false, true] {
            let mut source = Package::read(&bytes).unwrap();
            let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap();
            for pass in 0..2 {
                let saved = if preserving {
                    export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap()
                } else {
                    export(&imported.doc, &Options::default())
                };
                assert_hyperlink_tab_xml(&saved.bytes);
                source = Package::read(&saved.bytes).unwrap();
                imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| {
                    panic!("hyperlink preserving={preserving} pass {pass}: {error}")
                });
                let text = &imported.doc.blocks[0].text;
                assert_eq!(text.text, "\t\n\n尾");
                assert_eq!(charwise_marks(text), expected);
            }
        }
    }

    #[test]
    fn tracked_mixed_tab_text_keeps_one_run_marks_across_body_and_cells() {
        for location in [TokenLocation::Body, TokenLocation::Cell] {
            for kind in [crate::model::TrackKind::Ins, crate::model::TrackKind::Del] {
                for text in ["A\tB\nC", "\tA\t\tB\t"] {
                    let bytes = tracked_mixed_tab_package(location, kind, text);
                    let original = super::import(&bytes, &ImportOptions::default()).unwrap();
                    assert_eq!(token_text(&original.doc, location).text, text, "{location:?} {kind:?} {text:?}");
                    let expected_marks = charwise_marks(token_text(&original.doc, location));
                    for preserving in [false, true] {
                        let mut source = Package::read(&bytes).unwrap();
                        let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap();
                        for pass in 0..2 {
                            let saved = if preserving {
                                export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap()
                            } else {
                                export(&imported.doc, &Options::default())
                            };
                            assert_tracked_mixed_tab_xml(&saved.bytes, location, kind, text);
                            source = Package::read(&saved.bytes).unwrap();
                            imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| {
                                panic!("{location:?} {kind:?} {text:?} preserving={preserving} pass {pass}: {error}")
                            });
                            assert_eq!(token_text(&imported.doc, location).text, text, "{location:?} {kind:?} {text:?} pass {pass}");
                            assert_eq!(charwise_marks(token_text(&imported.doc, location)), expected_marks, "{location:?} {kind:?} {text:?} preserving={preserving} pass {pass}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn mixed_tabs_in_table_cells_preserve_plain_and_hyperlink_runs_across_roundtrips() {
        let bytes = mixed_tab_cell_hyperlink_package();
        let original = super::import(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(table_cell_text(&original.doc, 0).text, "A\tB\nC");
        assert_eq!(table_cell_text(&original.doc, 1).text, "A\tB\nC");
        let expected_marks = [charwise_marks(table_cell_text(&original.doc, 0)), charwise_marks(table_cell_text(&original.doc, 1))];
        for preserving in [false, true] {
            let mut source = Package::read(&bytes).unwrap();
            let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap();
            for pass in 0..2 {
                let saved = if preserving {
                    export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap()
                } else {
                    export(&imported.doc, &Options::default())
                };
                assert_mixed_table_cell_xml(&saved.bytes);
                source = Package::read(&saved.bytes).unwrap();
                imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| {
                    panic!("mixed cell preserving={preserving} pass {pass}: {error}")
                });
                for index in 0..2 {
                    assert_eq!(table_cell_text(&imported.doc, index).text, "A\tB\nC", "cell {index} preserving={preserving} pass {pass}");
                    assert_eq!(charwise_marks(table_cell_text(&imported.doc, index)), expected_marks[index], "cell {index} preserving={preserving} pass {pass}");
                }
            }
        }
    }

    #[test]
    fn tracked_break_review_accept_reject_and_undo_preserve_character_semantics() {
        for (location, kind, token) in [
            (TokenLocation::Body, crate::model::TrackKind::Ins, TrackedToken::Tab),
            (TokenLocation::Cell, crate::model::TrackKind::Del, TrackedToken::Break),
        ] {
            let bytes = tracked_token_package(location, kind, token, true);
            let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
            let expected = expected_token_text(kind, token, true);
            assert_tracked_token_review(&imported.doc, location, &expected, kind);
        }
    }

    #[test]
    fn core_created_single_softbreak_insertions_and_deletions_round_trip_in_body_and_cell() {
        for location in [TokenLocation::Body, TokenLocation::Cell] {
            for kind in [crate::model::TrackKind::Ins, crate::model::TrackKind::Del] {
                let initial = if kind == crate::model::TrackKind::Ins { "左右" } else { "左\n右" };
                let base = token_document(location, initial);
                let original = export(&base, &Options::default()).bytes;
                let mut source = Package::read(&original).unwrap();
                let mut core = crate::editor::core::Core::new(base);
                let block_id = match location {
                    TokenLocation::Body => core.doc.blocks[0].id,
                    TokenLocation::Cell => {
                        let BlockKind::Table(table) = &core.doc.blocks[0].kind else { panic!("expected one-cell table"); };
                        table.rows[0][0].blocks[0].id
                    }
                };
                assert!(core.set_tracking(true, "Core softbreak"));
                let mut selection = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(block_id, "左".len()));
                if kind == crate::model::TrackKind::Del {
                    selection.head = crate::editor::core::Pos::new(block_id, "左\n".len());
                }
                core.sel = selection;
                if kind == crate::model::TrackKind::Ins { core.insert_text("\n"); } else { core.delete_selection(); }
                assert!(core.take_track_error().is_none());
                let expected = charwise_marks(token_text(&core.doc, location));
                let newline = expected.iter().find(|(ch, marks)| *ch == '\n' && marks.tracked.is_some()).expect("Core softbreak was not tracked");
                let tracked = newline.1.tracked.as_ref().unwrap();
                assert_eq!(tracked.kind, kind);
                assert_eq!(tracked.author, "Core softbreak");
                let mut current = core.doc.clone();
                for pass in 0..2 {
                    let saved = export_preserving(&current, &Options::default(), Some(&source), FileKind::Docx).unwrap();
                    source = Package::read(&saved.bytes).unwrap();
                    let imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("{location:?} {kind:?} preserving pass {pass}: {error}"));
                    assert_eq!(charwise_marks(token_text(&imported.doc, location)), expected, "{location:?} {kind:?} pass {pass}");
                    current = imported.doc;
                }
                let expected_text = token_text(&current, location).clone();
                for accept in [true, false] {
                    let expected_reviewed = expected_reviewed_token_marks(&expected_text, accept);
                    let mut reviewer = crate::editor::core::Core::new(current.clone());
                    assert!(reviewer.review_all(accept) > 0, "{location:?} {kind:?} accept={accept}");
                    let reviewed = token_text(&reviewer.doc, location);
                    let actual = charwise_marks(reviewed).into_iter().map(|(ch, marks)| (ch, without_comment(marks))).collect::<Vec<_>>();
                    assert_eq!(actual, expected_reviewed, "{location:?} {kind:?} accept={accept}");
                    assert!(reviewed.runs.iter().all(|run| run.marks.tracked.is_none()));
                    assert!(reviewer.undo());
                    assert_eq!(charwise_marks(token_text(&reviewer.doc, location)), charwise_marks(&expected_text));
                    assert!(reviewer.redo());
                    let redone = charwise_marks(token_text(&reviewer.doc, location)).into_iter().map(|(ch, marks)| (ch, without_comment(marks))).collect::<Vec<_>>();
                    assert_eq!(redone, expected_reviewed, "{location:?} {kind:?} redo accept={accept}");
                }
            }
        }
    }

    #[test]
    fn tracked_tab_and_break_tokens_reject_unrepresentable_forms() {
        let invalid_tokens = [
            "<w:tab w:val=\"left\"/>",
            "<w:tab><w:t>x</w:t></w:tab>",
            "<w:tab> </w:tab>",
            "<w:tab><![CDATA[]]></w:tab>",
            "<w:tab>&#x20;</w:tab>",
            "<w:tab><!--content--></w:tab>",
            "<w:br w:type=\"column\"/>",
            "<w:br w:type=\"unknown\"/>",
            "<w:br w:type=\"textWrapping\" w:clear=\"left\"/>",
            "<w:br w:clear=\"left\"/>",
            "<w:br type=\"textWrapping\"/>",
            "<w:br xmlns:x=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" x:type=\"textWrapping\"/>",
            "<w:br xmlns:f=\"urn:foreign\" f:type=\"textWrapping\"/>",
            "<w:br> </w:br>",
            "<w:br><![CDATA[ ]]></w:br>",
            "<w:br>&#x20;</w:br>",
            "<w:br><w:t>x</w:t></w:br>",
            "<w:br>text</w:br>",
            "<w:cr/>",
            "<w:softHyphen/>",
            "<x:tab xmlns:x=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"/>",
        ];
        for token in invalid_tokens {
            let xml = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:ins w:id="1"><w:r>{token}</w:r></w:ins></w:p></w:body></w:document>"#);
            assert_unsupported(&xml);
        }
    }

    #[test]
    fn heading_list_and_todo_without_revisions_import_unchanged() {
        for (label, kind) in revision_test_kinds() {
            let text = revision_test_text(&kind);
            let doc = Document { blocks: vec![Block::new(kind.clone(), text.clone())], ..Default::default() };
            let bytes = export(&doc, &Options::default()).bytes;
            let imported = super::import(&bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("{label}: {error}"));
            let block = &imported.doc.blocks[0];
            let expected_kind = kind.clone();
            assert_eq!(block.kind, expected_kind, "{label}");
            assert_eq!(block.text.text, text.text, "{label}");
            let expected = expected_revision_import_text(&text, &kind);
            assert_eq!(charwise_marks(&block.text), charwise_marks(&expected), "{label}");
            assert!(block.text.runs.iter().all(|run| run.marks.tracked.is_none()), "{label}");
        }
    }

    #[test]
    fn heading_plain_preserve() {
        for level in 1..=3 {
            let mut text = RichText::default();
            text.push("Plain ", Marks { bold: true, ..Default::default() });
            text.push("heading", Marks { italic: true, underline: true, ..Default::default() });
            let kind = BlockKind::Heading { level, seq_auto: false };
            let bytes = export(&Document { blocks: vec![Block::new(kind.clone(), text.clone())], ..Default::default() }, &Options::default()).bytes;
            let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
            assert_eq!(imported.doc.blocks[0].kind, kind, "level {level}");
            assert_eq!(imported.doc.blocks[0].text, text, "level {level}");
        }
    }

    #[test]
    fn repeated_title_heading_stays_literal_and_nonautomatic() {
        let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>Document title</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>2. Repeated literal</w:t></w:r></w:p></w:body></w:document>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:style w:styleId="Title"><w:name w:val="Title"/></w:style></w:styles>"#);
        let bytes = related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]);
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(imported.doc.title.text, "Document title");
        assert_eq!(imported.doc.blocks[0].kind, BlockKind::Heading { level: 1, seq_auto: false });
        assert_eq!(imported.doc.blocks[0].text.text, "2. Repeated literal");
        let exported = export(&imported.doc, &Options::default()).bytes;
        let package = Package::read(&exported).unwrap();
        let xml = package.text(&package.main_part().unwrap()).unwrap();
        assert!(xml.contains("2. Repeated literal"));
        assert!(!xml.contains("1. 2. Repeated literal"));
    }

    #[test]
    fn tracked_core_run_and_paragraph_format_revisions_round_trip() {
        use crate::editor::core::{Core, Pos, Selection};

        let mut core = Core::new(Document { blocks: vec![Block::text("text")], ..Default::default() });
        assert!(core.set_tracking(true, "Ada"));
        let id = core.doc.blocks[0].id;
        core.sel = Selection { anchor: Pos::new(id, 0), head: Pos::new(id, 4) };
        core.apply_marks(|marks| {
            marks.font = Some("Arial".into());
            marks.size = Some(12.5);
            marks.color_hex = Some(0x123456);
        });
        core.update_paragraph_format(&[id], |format| {
            format.align = Align::Center;
            format.bg = Some(ColorName("light-yellow".into()));
            format.para.indent_left = 24.;
            format.para.space_before = 8.;
            format.para.space_after = 16.;
            format.para.line_spacing = 1.5;
        });
        assert!(core.take_track_error().is_none());

        let bytes = export(&core.doc, &Options::default()).bytes;
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let block = &imported.doc.blocks[0];
        let marks = block.text.spans().next().unwrap().1;
        let run_revision = marks.format_revision.as_ref().unwrap();
        assert_eq!(run_revision.metadata.author, "Ada");
        assert_eq!(run_revision.previous.as_ref(), &Marks::default());
        assert_eq!(marks.font.as_deref(), Some("Arial"));
        assert_eq!(marks.size, Some(12.5));
        assert_eq!(marks.color_hex, Some(0x123456));

        let paragraph_revision = block.paragraph_format_revision.as_ref().unwrap();
        assert_eq!(paragraph_revision.metadata.author, "Ada");
        assert_eq!(paragraph_revision.previous, crate::model::ParagraphFormat::default());
        assert_eq!(block.align, Align::Center);
        assert_eq!(block.bg, Some(ColorName("light-yellow".into())));
        assert_eq!(block.para.indent_left, 24.);
        assert_eq!(block.para.space_before, 8.);
        assert_eq!(block.para.space_after, 16.);
        assert_eq!(block.para.line_spacing, 1.5);
    }

    #[test]
    fn tracked_end_of_cell_split_preserves_its_endpoint_for_accept_and_reject() {
        use crate::editor::core::{Core, Pos, ReviewKind, ReviewTarget, Selection};

        fn cell_paragraphs(doc: &Document) -> &[Block] {
            let BlockKind::Table(table) = &doc.blocks[0].kind else { panic!("expected a table"); };
            &table.rows[0][0].blocks
        }

        let main = wml(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#);
        let original = super::import(&raw_docx(&main), &ImportOptions::default()).unwrap();
        let mut editor = Core::new(original.doc);
        assert!(editor.set_tracking(true, "Ada"));
        let first = cell_paragraphs(&editor.doc)[0].clone();
        editor.sel = Selection::caret(Pos::new(first.id, first.text.len()));
        editor.enter();
        let exported = export(&editor.doc, &Options::default()).bytes;

        for accept in [true, false] {
            let reopened = super::import(&exported, &ImportOptions::default()).unwrap();
            let mut reviewer = Core::new(reopened.doc);
            let blocks = cell_paragraphs(&reviewer.doc);
            assert_eq!(blocks.len(), 2);
            let left = &blocks[0];
            let mark = left.paragraph_mark.as_ref().unwrap();
            let target = ReviewTarget { position: Pos::new(left.id, 0), kind: ReviewKind::ParagraphMark, id: mark.id.clone() };
            assert!(reviewer.review_target(&target, accept));
            let blocks = cell_paragraphs(&reviewer.doc);
            if accept {
                assert_eq!(blocks.len(), 2);
                assert!(blocks[0].paragraph_mark.is_none());
            } else {
                assert_eq!(blocks.len(), 1);
                assert_eq!(blocks[0].text.text, "cell");
            }
        }
    }

    #[test]
    fn core_heading_list_and_todo_revisions_round_trip_and_remain_reviewable() {
        for (label, kind) in revision_test_kinds() {
            for edit in [crate::model::TrackKind::Ins, crate::model::TrackKind::Del] {
                let text = revision_test_text(&kind);
                let base = Document { blocks: vec![Block::new(kind.clone(), text)], ..Default::default() };
                let source_bytes = export(&base, &Options::default()).bytes;
                let mut source = Package::read(&source_bytes).unwrap();
                let mut core = crate::editor::core::Core::new(base);
                let id = core.doc.blocks[0].id;
                assert!(core.set_tracking(true, "R0 revision test"));
                match edit {
                    crate::model::TrackKind::Ins => {
                        core.sel = crate::editor::core::Selection::caret(crate::editor::core::Pos::new(id, "左".len()));
                        core.insert_text("新");
                    }
                    crate::model::TrackKind::Del => {
                        core.sel = crate::editor::core::Selection {
                            anchor: crate::editor::core::Pos::new(id, 0),
                            head: crate::editor::core::Pos::new(id, "左".len()),
                        };
                        core.delete_selection();
                    }
                }
                assert!(core.take_track_error().is_none(), "{label} {edit:?}");
                let expected = expected_revision_import_text(&core.doc.blocks[0].text, &kind);
                let tracked: Vec<_> = expected.runs.iter().filter_map(|run| run.marks.tracked.as_ref()).collect();
                assert_eq!(tracked.len(), 1, "{label} {edit:?}");
                assert_eq!(tracked[0].kind, edit, "{label} {edit:?}");
                assert_eq!(tracked[0].author, "R0 revision test", "{label} {edit:?}");
                assert!(!tracked[0].id.is_empty() && !tracked[0].date.is_empty(), "{label} {edit:?}");

                let expected_kind = kind.clone();
                let mut current = core.doc.clone();
                for pass in 0..2 {
                    let saved = export_preserving(&current, &Options::default(), Some(&source), FileKind::Docx).unwrap();
                    let saved_package = Package::read(&saved.bytes).unwrap();
                    let main = saved_package.main_part().unwrap();
                    let xml = saved_package.text(&main).unwrap();
                    let wrapper_texts = revision_wrapper_texts(&xml);
                    assert_eq!(wrapper_texts.len(), 1, "{label} {edit:?} pass {pass}: {xml}");
                    assert_eq!(wrapper_texts[0], if edit == crate::model::TrackKind::Ins { "新" } else { "左" }, "{label} {edit:?} pass {pass}");
                    if pass == 0 && label == "heading-auto" {
                        assert!(xml.contains("1. "), "automatic heading prefix missing: {xml}");
                        assert!(!wrapper_texts[0].contains("1. "), "automatic heading prefix was tracked: {xml}");
                    }
                    if pass == 0 && let BlockKind::Todo { done } = &kind {
                        let marker = if *done { "☑ " } else { "☐ " };
                        assert!(xml.contains(marker), "todo marker missing: {xml}");
                        assert!(!wrapper_texts[0].contains(marker), "todo marker was tracked: {xml}");
                    }
                    let imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| {
                        panic!("{label} {edit:?} preserving pass {pass}: {error}\n{xml}")
                    });
                    let block = &imported.doc.blocks[0];
                    assert_eq!(block.kind, expected_kind, "{label} {edit:?} pass {pass}");
                    assert_eq!(block.text.text, expected.text, "{label} {edit:?} pass {pass}");
                    assert_eq!(charwise_marks(&block.text), charwise_marks(&expected), "{label} {edit:?} pass {pass}");
                    current = imported.doc;
                    source = saved_package;
                }

                let mut accepted = crate::editor::core::Core::new(current.clone());
                assert!(accepted.review_all(true) > 0, "{label} {edit:?} accept");
                let accepted_text = match edit {
                    crate::model::TrackKind::Ins => "左新右",
                    crate::model::TrackKind::Del => "右",
                };
                assert_eq!(accepted.doc.blocks[0].text.text, accepted_text, "{label} {edit:?} accept");
                assert!(accepted.doc.blocks[0].text.runs.iter().all(|run| run.marks.tracked.is_none()), "{label} {edit:?} accept");
                assert_eq!(accepted.doc.blocks[0].kind, expected_kind, "{label} {edit:?} accept");

                let mut rejected = crate::editor::core::Core::new(current);
                assert!(rejected.review_all(false) > 0, "{label} {edit:?} reject");
                let rejected_text = match edit {
                    crate::model::TrackKind::Ins | crate::model::TrackKind::Del => "左右",
                };
                assert_eq!(rejected.doc.blocks[0].text.text, rejected_text, "{label} {edit:?} reject");
                assert!(rejected.doc.blocks[0].text.runs.iter().all(|run| run.marks.tracked.is_none()), "{label} {edit:?} reject");
                assert_eq!(rejected.doc.blocks[0].kind, expected_kind, "{label} {edit:?} reject");
            }
        }
    }

    #[test]
    fn revisions_over_heading_numbers_and_boxes_leave_them_in_the_text() {
        let opened = |main: &str, prefix: &str| {
            let doc = super::import(&raw_docx(main), &ImportOptions::default()).unwrap().doc;
            let b = doc.blocks[0].clone();
            assert!(b.text.text.starts_with(prefix) && tracked_runs(&b.text).iter().map(|(t, _)| t.as_str()).collect::<String>().starts_with(prefix), "{main}");
            b.kind.clone()
        };
        for edit in [crate::model::TrackKind::Ins, crate::model::TrackKind::Del] {
            let (wrapper, text_tag) = match edit {
                crate::model::TrackKind::Ins => ("ins", "t"),
                crate::model::TrackKind::Del => ("del", "delText"),
            };
            for crosses_into_user_text in [false, true] {
                let mut heading_runs = format!("<w:r><w:{text_tag}>1.</w:{text_tag}></w:r><w:r><w:{text_tag}> </w:{text_tag}></w:r>");
                let heading_suffix = if crosses_into_user_text {
                    heading_runs.push_str(&format!("<w:r><w:{text_tag}>Title</w:{text_tag}></w:r>"));
                    " rest"
                } else { "Title" };
                let heading = format!(r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:{wrapper} w:id="81" w:author="A" w:date="2024-01-02">{heading_runs}</w:{wrapper}><w:r><w:t>{heading_suffix}</w:t></w:r></w:p>"#);
                assert_eq!(opened(&wml(&heading), "1. "), BlockKind::Heading { level: 2, seq_auto: false });

                for done in [false, true] {
                    let marker = if done { "☑" } else { "☐" };
                    let mut todo_runs = format!("<w:r><w:{text_tag}>  </w:{text_tag}></w:r><w:r><w:{text_tag}>{marker} </w:{text_tag}></w:r>");
                    let todo_suffix = if crosses_into_user_text {
                        todo_runs.push_str(&format!("<w:r><w:{text_tag}>task</w:{text_tag}></w:r>"));
                        " rest"
                    } else { "task" };
                    let todo = format!(r#"<w:p><w:{wrapper} w:id="82" w:author="A" w:date="2024-01-02">{todo_runs}</w:{wrapper}><w:r><w:t>{todo_suffix}</w:t></w:r></w:p>"#);
                    assert_eq!(opened(&wml(&todo), &format!("  {marker} ")), BlockKind::Text);
                }
            }
        }

        let base = revision_test_package_with_image(&export(&Document::default(), &Options::default()).bytes);
        let invalid = revision_test_rewrite_main(&base, |xml| {
            let heading = r#"<w:p><w:pPr><w:pStyle w:val="Code"/></w:pPr><w:ins w:id="91"><w:r><w:t>1. </w:t></w:r></w:ins><w:r><w:t>image-adjacent</w:t></w:r></w:p>"#;
            *xml = xml.replace("</w:body>", &format!("{heading}</w:body>"));
        });
        let library_root = std::env::temp_dir().join(format!("pureoffice-heading-revision-rejected-{}", uuid::Uuid::new_v4()));
        assert!(!library_root.exists());
        let result = super::import(&invalid, &ImportOptions { library_root: Some(&library_root), ..Default::default() });
        assert!(matches!(result, Err(ImportError::Unsupported(_))));
        assert!(!library_root.exists(), "rejection wrote extracted media");
    }

    #[test]
    fn body_comment_anchors_do_not_block_text_revisions() {
        let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:commentRangeStart w:id="4"/><w:ins w:id="5" w:author="A"><w:r><w:t>text</w:t></w:r></w:ins><w:commentRangeEnd w:id="4"/></w:p></w:body></w:document>"#);
        assert!(super::import(&raw_docx(&main), &ImportOptions::default()).is_ok());
    }

    #[test]
    fn linked_comments_and_anchors_survive_two_preserving_round_trips_with_text_revisions() {
        let main = format!(r#"<w:document xmlns:w="{WORD_NS}"><w:body><w:p><w:commentRangeStart w:id="4"/><w:ins w:id="5" w:author="A" w:date="2024-01-02"><w:r><w:t>commented tracked text</w:t></w:r></w:ins><w:commentRangeEnd w:id="4"/></w:p></w:body></w:document>"#);
        let comments = format!(r#"<w:comments xmlns:w="{WORD_NS}"><w:comment w:id="4" w:author="Reviewer" w:date="2024-01-03"><w:p><w:r><w:t>Associated comment body</w:t></w:r></w:p></w:comment></w:comments>"#);
        let bytes = related_docx("word/document.xml", &main, &[("comments", "word/comments.xml", &comments)]);
        let mut imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let assert_comment = |doc: &Document| {
            assert_eq!(doc.comments.len(), 1);
            let comment = &doc.comments[0];
            assert_eq!(comment.author, "Reviewer");
            assert_eq!(comment.date, "2024-01-03");
            assert_eq!(comment.text, "Associated comment body");
            assert!(doc.blocks[0].text.spans().any(|(_, marks)| marks.comment.as_deref() == Some(comment.id.as_str())));
        };
        assert_comment(&imported.doc);
        let mut source = Package::read(&bytes).unwrap();
        for pass in 0..2 {
            let saved = export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap();
            source = Package::read(&saved.bytes).unwrap();
            imported = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| {
                panic!("comment preserving pass {pass}: {error}");
            });
            assert_comment(&imported.doc);
        }
    }

    #[test]
    fn consumed_nonmain_revision_parts_are_rejected_and_track_revisions_setting_is_not() {
        for (kind, root) in [("styles", "styles"), ("numbering", "numbering"), ("comments", "comments"), ("footnotes", "footnotes"), ("endnotes", "endnotes"), ("settings", "settings")] {
            let part = format!(r#"<w:{root} xmlns:w="{WORD_NS}"><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:{root}>"#);
            let bytes = related_docx("word/document.xml", &wml("<w:p><w:r><w:t>plain</w:t></w:r></w:p>"), &[(kind, &format!("word/{kind}.xml"), &part)]);
            assert_bytes_unsupported(&bytes);
        }
        let settings = format!(r#"<w:settings xmlns:w="{WORD_NS}"><w:trackRevisions/></w:settings>"#);
        let bytes = related_docx("word/document.xml", &wml("<w:p><w:r><w:t>plain</w:t></w:r></w:p>"), &[("settings", "word/settings.xml", &settings)]);
        assert!(super::import(&bytes, &ImportOptions::default()).is_ok());
    }

    #[test]
    fn active_header_footer_and_final_first_stories_are_scanned() {
        for (kind, element, story_root, section_type) in [
            ("header", "headerReference", "hdr", "default"),
            ("header", "headerReference", "hdr", "even"),
            ("footer", "footerReference", "ftr", "default"),
            ("footer", "footerReference", "ftr", "even"),
            ("header", "headerReference", "hdr", "first"),
            ("footer", "footerReference", "ftr", "first"),
        ] {
            let main = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:r="{OFFICE_REL_NS}"><w:body><w:sectPr><w:{element} w:type="{section_type}" r:id="rId1"/></w:sectPr></w:body></w:document>"#);
            let story = format!(r#"<w:{story_root} xmlns:w="{WORD_NS}"><w:p><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p></w:{story_root}>"#);
            let bytes = related_docx("word/document.xml", &main, &[(kind, &format!("word/{kind}1.xml"), &story)]);
            assert_bytes_unsupported(&bytes);
        }
    }

    #[test]
    fn final_first_story_references_are_namespace_aware_without_scanning_opaque_headers() {
        let story = format!(r#"<w:hdr xmlns:w="{WORD_NS}"><w:p><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p></w:hdr>"#);
        let cases = [
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}" xmlns:r="{OFFICE_REL_NS}"><w:body><x:sectPr><w:headerReference w:type="first" r:id="rId1"/></x:sectPr></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}" xmlns:r="{OFFICE_REL_NS}"><w:body><w:sectPr><x:headerReference w:type="first" r:id="rId1"/></w:sectPr></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}" xmlns:q="{OFFICE_REL_NS}"><w:body><w:sectPr><w:headerReference x:type="first" q:id="rId1"/></w:sectPr></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:x="{WORD_NS}" xmlns:q="{OFFICE_REL_NS}"><w:body><x:sectPr><x:headerReference x:type="first" q:id="rId1"/></x:sectPr></w:body></w:document>"#),
            format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:r="{OFFICE_REL_NS}"><w:body><w:sectPr xmlns:w="urn:foreign"><w:headerReference w:type="first" r:id="rId1"/></w:sectPr></w:body></w:document>"#),
        ];
        for main in cases {
            let bytes = related_docx("word/document.xml", &main, &[("header", "word/header1.xml", &story)]);
            assert_bytes_unsupported(&bytes);
        }

        let foreign_ref = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:f="urn:foreign" xmlns:r="{OFFICE_REL_NS}"><w:body><f:sectPr><f:headerReference f:type="first" r:id="rId1"/></f:sectPr></w:body></w:document>"#);
        for main in [wml("<w:p><w:r><w:t>plain</w:t></w:r></w:p>"), foreign_ref] {
            let bytes = related_docx("word/document.xml", &main, &[("header", "word/header1.xml", &story)]);
            assert!(super::import(&bytes, &ImportOptions::default()).is_ok());
        }
    }

    #[test]
    fn relocated_main_relationship_targets_and_intermediate_first_stories_are_respected() {
        let main = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:r="{OFFICE_REL_NS}"><w:body><w:sectPr><w:headerReference w:type="default" r:id="rId1"/></w:sectPr></w:body></w:document>"#);
        let story = format!(r#"<w:hdr xmlns:w="{WORD_NS}"><w:p><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p></w:hdr>"#);
        let relocated = related_docx("relocated/document.xml", &main, &[("header", "relocated/stories/header.xml", &story)]);
        assert_bytes_unsupported(&relocated);
        let plain_story = format!(r#"<w:hdr xmlns:w="{WORD_NS}"><w:p><w:r><w:t>kept</w:t></w:r></w:p></w:hdr>"#);
        let relocated = related_docx("relocated/document.xml", &main, &[("header", "relocated/stories/header.xml", &plain_story)]);
        let imported = super::import(&relocated, &ImportOptions::default()).unwrap();
        assert_eq!(imported.page.header.text, "kept");

        let main = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:r="{OFFICE_REL_NS}"><w:body><w:p><w:pPr><w:sectPr><w:headerReference w:type="first" r:id="rId1"/></w:sectPr></w:pPr><w:r><w:t>middle</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#);
        let bytes = related_docx("word/document.xml", &main, &[("header", "word/header1.xml", &story)]);
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        assert!(imported.doc.blocks.iter().any(|block| matches!(&block.kind, BlockKind::Section { raw, .. } if raw.contains("headerReference"))));
        let original = Package::read(&bytes).unwrap();
        let saved = export_preserving(&imported.doc, &Options::default(), Some(&original), FileKind::Docx).unwrap();
        let preserved = Package::read(&saved.bytes).unwrap();
        assert_eq!(preserved.get("word/header1.xml"), original.get("word/header1.xml"));
        assert!(preserved.text("word/document.xml").unwrap().contains("headerReference"));
    }

    #[test]
    fn opaque_unconsumed_parts_are_not_scanned_and_survive_preserving_export() {
        let main = wml("<w:p><w:r><w:t>plain</w:t></w:r></w:p>");
        let mut package = Package::read(&related_docx("word/document.xml", &main, &[])).unwrap();
        let opaque = format!(r#"<f:extension xmlns:f="urn:foreign" xmlns:w="{WORD_NS}"><w:rPrChange/></f:extension>"#).into_bytes();
        package.put("customXml/item1.xml", opaque.clone(), None);
        let bytes = package.write();
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let source = Package::read(&bytes).unwrap();
        let saved = export_preserving(&imported.doc, &Options::default(), Some(&source), FileKind::Docx).unwrap();
        let preserved = Package::read(&saved.bytes).unwrap();
        assert_eq!(preserved.get("customXml/item1.xml"), Some(opaque.as_slice()));
    }

    #[test]
    fn importer_transformations_cannot_silently_drop_tracked_targets() {
        for (style_id, name) in [("TOC1", "TOC 1"), ("Code", "Code")] {
            let main = wml(&format!(r#"<w:p><w:pPr><w:pStyle w:val="{style_id}"/></w:pPr><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p>"#));
            let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:style w:type="paragraph" w:styleId="{style_id}"><w:name w:val="{name}"/></w:style></w:styles>"#);
            let bytes = related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]);
            assert_bytes_unsupported(&bytes);
        }
        // The title keeps them in its text; with a new end it is a heading that has that.
        for mark in ["", r#"<w:rPr><w:ins w:id="2"/></w:rPr>"#] {
            let main = wml(&format!(r#"<w:p><w:pPr><w:pStyle w:val="Title"/>{mark}</w:pPr><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p><w:p/>"#));
            let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/></w:style></w:styles>"#);
            let doc = super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default()).unwrap().doc;
            assert_eq!(tracked_runs(if mark.is_empty() { &doc.title } else { &doc.blocks[0].text }).len(), 1);
            assert_eq!(doc.blocks[0].paragraph_mark.is_some(), !mark.is_empty());
        }
        for (style_id, quote) in [("Caption", false), ("Quote", true)] {
            let main = wml(&format!(r#"<w:p><w:pPr><w:pStyle w:val="{style_id}"/></w:pPr><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p>"#));
            let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:style w:type="paragraph" w:styleId="{style_id}"><w:name w:val="{style_id}"/></w:style></w:styles>"#);
            let doc = super::import(&related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]), &ImportOptions::default()).unwrap().doc;
            let b = if quote { assert_eq!(doc.blocks[0].kind, BlockKind::Quote); &doc.blocks[0].children[0] } else { &doc.blocks[0] };
            assert_eq!(tracked_runs(&b.text).len(), 1);
        }
        let list = wml(r#"<w:p><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p>"#);
        let imported_list = super::import(&raw_docx(&list), &ImportOptions::default()).unwrap();
        assert_eq!(imported_list.doc.blocks[0].kind, BlockKind::Bullet);
        assert_eq!(imported_list.doc.blocks[0].text.text, "x");
        assert_eq!(tracked_runs(&imported_list.doc.blocks[0].text).len(), 1);
        // A new box in a paragraph that was there is text; one with its paragraph is the paragraph's.
        let todo = wml(r#"<w:p><w:ins w:id="1"><w:r><w:t>☑ done</w:t></w:r></w:ins></w:p>"#);
        let doc = super::import(&raw_docx(&todo), &ImportOptions::default()).unwrap().doc;
        assert_eq!((&doc.blocks[0].kind, tracked_runs(&doc.blocks[0].text)[0].0.as_str()), (&BlockKind::Text, "☑ done"));
        let todo = wml(r#"<w:p><w:pPr><w:rPr><w:ins w:id="1"/></w:rPr></w:pPr><w:ins w:id="1"><w:r><w:t>☑ done</w:t></w:r></w:ins></w:p><w:p/>"#);
        let doc = super::import(&raw_docx(&todo), &ImportOptions::default()).unwrap().doc;
        assert_eq!((&doc.blocks[0].kind, tracked_runs(&doc.blocks[0].text)[0].0.as_str()), (&BlockKind::Todo { done: true }, "done"));
        let section_break = wml(r#"<w:p><w:pPr><w:sectPr/></w:pPr><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p>"#);
        assert_unsupported(&section_break);

        let callout = wml(r#"<w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:shd w:fill="FFFF00"/></w:tcPr><w:p><w:ins w:id="1"><w:r><w:t>💡 text</w:t></w:r></w:ins></w:p></w:tc></w:tr></w:tbl>"#);
        for (main, text) in [(callout.clone(), "💡 text"), (callout.replace("💡 text", "💡"), "💡")] {
            let doc = super::import(&raw_docx(&main), &ImportOptions::default()).unwrap().doc;
            assert!(matches!(doc.blocks[0].kind, BlockKind::Callout { .. }));
            assert_eq!(tracked_runs(&doc.blocks[0].children[0].text)[0].0, text);
        }
        let borderless = wml(r#"<w:tbl><w:tblPr><w:tblBorders xmlns="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><top w:val="nil"/><left w:val="nil"/><bottom w:val="nil"/><right w:val="nil"/></w:tblBorders></w:tblPr><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid><w:tr><w:tc><w:p><w:ins w:id="1"><w:r><w:t>x</w:t></w:r></w:ins></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>"#);
        // It stays a table, whose cells keep their revisions.
        let opened = super::import(&raw_docx(&borderless), &ImportOptions { columns: true, ..Default::default() }).unwrap();
        let BlockKind::Table(table) = &opened.doc.blocks[0].kind else { panic!("expected a table"); };
        assert_eq!(tracked_runs(&table.rows[0][0].blocks[0].text).len(), 1);
        let trailing_empty = wml(r#"<w:tbl><w:tblGrid><w:gridCol/></w:tblGrid><w:tr><w:tc><w:p><w:ins w:id="1"><w:r><w:t xml:space="preserve"> </w:t></w:r></w:ins></w:p></w:tc></w:tr></w:tbl>"#);
        let trailing_empty_bytes = related_docx("word/document.xml", &trailing_empty, &[]);
        let mut trailing_empty_doc = super::import(&trailing_empty_bytes, &ImportOptions::default()).unwrap();
        let BlockKind::Table(table) = &trailing_empty_doc.doc.blocks[0].kind else { panic!("expected whitespace cell table"); };
        assert_eq!(table.rows[0][0].blocks[0].text.text, " ");
        let expected_whitespace = tracked_runs(&table.rows[0][0].blocks[0].text);
        assert_eq!(expected_whitespace.len(), 1);
        let mut trailing_empty_source = Package::read(&trailing_empty_bytes).unwrap();
        for pass in 0..2 {
            let saved = export_preserving(&trailing_empty_doc.doc, &Options::default(), Some(&trailing_empty_source), FileKind::Docx).unwrap();
            trailing_empty_source = Package::read(&saved.bytes).unwrap();
            trailing_empty_doc = super::import(&saved.bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("tracked trailing whitespace pass {pass}: {error}"));
            let BlockKind::Table(table) = &trailing_empty_doc.doc.blocks[0].kind else { panic!("expected whitespace cell table on pass {pass}"); };
            assert_eq!(table.rows[0][0].blocks[0].text.text, " ");
            assert_eq!(tracked_runs(&table.rows[0][0].blocks[0].text), expected_whitespace, "pass {pass}");
        }
        let vmerge = wml(r#"<w:tbl><w:tblGrid><w:gridCol/></w:tblGrid><w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>top</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:ins w:id="1"><w:r><w:t>lost</w:t></w:r></w:ins></w:p></w:tc></w:tr></w:tbl>"#);
        assert_unsupported(&vmerge);
    }

    #[test]
    fn stream_budgets_accept_exact_limits_and_reject_each_overage() {
        assert_eq!(REVISION_PART_MAX_BYTES, 32 * 1024 * 1024);
        assert_eq!(REVISION_TOTAL_MAX_BYTES, 64 * 1024 * 1024);
        assert_eq!(REVISION_MAX_DEPTH, 128);
        assert_eq!(REVISION_MAX_ELEMENTS, 250_000);
        let xml = "<a><b/></a>";
        let exact = RevisionLimits { part_bytes: xml.len(), total_bytes: xml.len(), depth: 2, elements: 2 };
        let mut total = 0;
        assert!(scan_revision_part(xml, "test.xml", false, exact, &mut total).is_ok());
        for limits in [
            RevisionLimits { part_bytes: xml.len() - 1, ..exact },
            RevisionLimits { total_bytes: xml.len() - 1, ..exact },
            RevisionLimits { depth: 1, ..exact },
            RevisionLimits { elements: 1, ..exact },
        ] {
            let mut total = 0;
            assert!(matches!(scan_revision_part(xml, "test.xml", false, limits, &mut total), Err(ImportError::Unsupported(_))));
        }

        let main = wml("<w:p/>");
        let styles = format!(r#"<w:styles xmlns:w="{WORD_NS}"><w:style/></w:styles>"#);
        let bytes = related_docx("word/document.xml", &main, &[("styles", "word/styles.xml", &styles)]);
        let package = Package::read(&bytes).unwrap();
        let total_bytes = main.len() + styles.len();
        let exact = RevisionLimits { part_bytes: total_bytes, total_bytes, depth: 128, elements: 250_000 };
        assert!(preflight_revisions_with_limits(&package, "word/document.xml", &main, exact).is_ok());
        let over = RevisionLimits { total_bytes: total_bytes - 1, ..exact };
        assert!(matches!(preflight_revisions_with_limits(&package, "word/document.xml", &main, over), Err(ImportError::Unsupported(_))));
    }
}

#[cfg(test)]
mod word_art_preflight_tests {
    use super::*;
    use crate::docx::{Options, export, export_preserving};
    use pureoffice_opc::{FileKind, LimitKind, Package, Rel};

    struct TestDir(std::path::PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("pureoffice-opc-docx-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn authored_docx(warp: crate::model::WordArtWarp, two_runs: bool) -> Vec<u8> {
        let mut text = RichText::plain("first");
        if two_runs { text.push(" second", Marks { bold: true, ..Default::default() }); }
        authored_docx_text(warp, text)
    }

    fn authored_docx_text(warp: crate::model::WordArtWarp, text: RichText) -> Vec<u8> {
        let art = WordArt {
            fill: ColorName("#1848A0".into()), outline: Some(ColorName("#162E40".into())), outline_width: 2.,
            shadow: true, font_size: 48., gradient: Some(ColorName("#CA3465".into())), warp,
            warp_amount: (warp != crate::model::WordArtWarp::None).then_some(0.15),
            warp_shift: if warp == crate::model::WordArtWarp::Wave { 0.05 } else { 0. },
            glow: Some(ColorName("#8CAAEE".into())), reflection: true, ..Default::default()
        };
        let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(TextBox { word_art: Some(art), ..Default::default() }), text)], ..Default::default() };
        export(&doc, &Options::default()).bytes
    }

    fn rewrite_main(bytes: &[u8], edit: impl FnOnce(&mut String)) -> Vec<u8> {
        let mut package = Package::read(bytes).unwrap();
        let main = package.main_part().unwrap();
        let mut xml = package.text(&main).unwrap();
        edit(&mut xml);
        package.put(&main, xml.into_bytes(), None);
        package.write()
    }

    fn with_w14_checkbox(bytes: &[u8]) -> Vec<u8> {
        rewrite_main(bytes, |xml| {
            if !xml.contains("xmlns:w14=") {
                replace_once(xml, "<w:document ", &format!("<w:document xmlns:w14=\"{W14_NS}\" "));
            }
            let checkbox = r#"<w:sdt><w:sdtPr><w14:checkbox><w14:checked w14:val="1"/><w14:checkedState w14:val="2612" w14:font="MS Gothic"/><w14:uncheckedState w14:val="2610" w14:font="MS Gothic"/></w14:checkbox></w:sdtPr><w:sdtContent><w:p><w:r><w:t>checkbox</w:t></w:r></w:p></w:sdtContent></w:sdt>"#;
            replace_once(xml, "</w:body>", &format!("{checkbox}</w:body>"));
        })
    }

    fn assert_wordart_docx_size_round_trips(half_points: u32, expected: f32) {
        let mut current = rewrite_main(&authored_docx(crate::model::WordArtWarp::None, false), |xml| {
            replace_once(xml, "<w:sz w:val=\"72\"/>", &format!("<w:sz w:val=\"{half_points}\"/>"));
            replace_once(xml, "<w:szCs w:val=\"72\"/>", &format!("<w:szCs w:val=\"{half_points}\"/>"));
        });
        for pass in 0..2 {
            let imported = super::import(&current, &ImportOptions::default()).unwrap_or_else(|error| panic!("w:sz={half_points} pass={pass}: {error}"));
            let BlockKind::TextBox(textbox) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
            let art = textbox.word_art.as_ref().expect("WordArt missing");
            assert_eq!(art.font_size, expected, "w:sz={half_points} pass={pass}");
            let canonical = crate::docxml::serialize(&imported.doc);
            assert!(canonical.contains(&format!("art-size=\"{expected}\"")), "{canonical}");
            let reopened = crate::docxml::parse(&canonical).unwrap_or_else(|error| panic!("w:sz={half_points} pass={pass} DocxXML: {error}; {canonical}"));
            assert_eq!(crate::docxml::serialize(&reopened), canonical);
            current = export(&reopened, &Options::default()).bytes;
        }
        let reopened = super::import(&current, &ImportOptions::default()).unwrap_or_else(|error| panic!("w:sz={half_points} final DOCX reopen: {error}"));
        let BlockKind::TextBox(textbox) = &reopened.doc.blocks[0].kind else { panic!("textbox missing") };
        assert_eq!(textbox.word_art.as_ref().unwrap().font_size, expected);
    }

    fn assert_preflight_unsupported(bytes: &[u8]) {
        let package = Package::read(bytes).unwrap();
        let main = package.main_part().unwrap();
        let xml = package.text(&main).unwrap();
        let result = preflight_wordart_namespaces(&xml, &main, false);
        assert!(matches!(&result, Err(ImportError::Unsupported(_))), "{result:?}");
    }

    fn replace_once(xml: &mut String, from: &str, to: &str) {
        let at = xml.find(from).unwrap_or_else(|| panic!("missing {from:?} in document.xml"));
        xml.replace_range(at..at + from.len(), to);
    }

    fn alias_wps_shape_properties(xml: &mut String) {
        replace_once(xml, "<wps:wsp>", &format!("<wps:wsp xmlns:wps1=\"{WPS_NS}\">"));
        replace_once(xml, "<wps:spPr>", "<wps1:spPr>");
        replace_once(xml, "</wps:spPr>", "</wps1:spPr>");
    }

    fn default_drawing_shape_properties(xml: &mut String) {
        let start = xml.find("<wps:spPr>").expect("missing WPS shape properties");
        let end = xml[start..].find("</wps:spPr>").expect("unclosed WPS shape properties") + start + "</wps:spPr>".len();
        let mut sp_pr = xml[start..end].to_string();
        replace_once(&mut sp_pr, "<wps:spPr>", &format!("<wps:spPr xmlns=\"{DRAWING_NS}\">"));
        sp_pr = sp_pr.replace("a:solidFill", "solidFill").replace("a:srgbClr", "srgbClr").replace("a:ln", "ln");
        let line = sp_pr.find("<ln ").expect("missing line in WPS shape properties");
        sp_pr.insert_str(line, "<ext xmlns=\"urn:spoof\"><ln w=\"999999\"><solidFill><srgbClr val=\"FF00FF\"/></solidFill></ln></ext>");
        xml.replace_range(start..end, &sp_pr);
    }

    fn remove_wordart_effects(xml: &mut String) {
        for name in WORDART_EFFECTS {
            let open = format!("<w14:{name}");
            let close = format!("</w14:{name}>");
            while let Some(start) = xml.find(&open) {
                let tag_end = xml[start..].find('>').expect("unclosed WordArt effect tag") + start + 1;
                let end = if xml[start..tag_end].trim_end().ends_with("/>") {
                    tag_end
                } else {
                    xml[start..].find(&close).expect("unclosed WordArt effect") + start + close.len()
                };
                xml.replace_range(start..end, "");
            }
        }
    }

    fn move_wps_body_pr_before_textbox(xml: &mut String) {
        let textbox = xml.find("<wps:txbx>").expect("missing WPS textbox");
        let start = xml.find("<wps:bodyPr ").expect("missing WPS body properties");
        let end = xml[start..].find("</wps:bodyPr>").expect("unclosed WPS body properties") + start + "</wps:bodyPr>".len();
        let body_pr = xml[start..end].to_string();
        xml.replace_range(start..end, "");
        xml.insert_str(textbox, &body_pr);
    }

    fn edit_warp(xml: &mut String, from: &str, to: &str) {
        let start = xml.find("<a:prstTxWarp").expect("missing preset warp");
        let close = xml[start..].find("</a:prstTxWarp>").expect("unclosed preset warp") + start + "</a:prstTxWarp>".len();
        let mut warp = xml[start..close].to_string();
        replace_once(&mut warp, from, to);
        xml.replace_range(start..close, &warp);
    }

    fn edit_wps_textbox(xml: &mut String, from: &str, to: &str) {
        let start = xml.find("<wps:txbx><w:txbxContent>").expect("missing WPS textbox");
        let close = xml[start..].find("</w:txbxContent>").expect("unclosed WPS textbox") + start;
        let mut content = xml[start..close].to_string();
        replace_once(&mut content, from, to);
        xml.replace_range(start..close, &content);
    }

    fn insert_wps_textbox_run(xml: &mut String, run: &str) {
        let start = xml.find("<wps:txbx><w:txbxContent>").expect("missing WPS textbox");
        let close = xml[start..].find("</w:txbxContent>").expect("unclosed WPS textbox") + start;
        let paragraph = xml[start..close].find("</w:p>").expect("missing WPS textbox paragraph") + start;
        xml.insert_str(paragraph, run);
    }

    fn alias_art_run(xml: &mut String) {
        let effect = xml.find("<w14:textFill>").expect("missing WordArt textFill");
        let start = xml[..effect].rfind("<w:r>").expect("missing text run");
        let close = xml[effect..].find("</w:r>").expect("unclosed text run") + effect;
        xml.replace_range(close..close + "</w:r>".len(), "</x:r>");
        xml.replace_range(start..start + "<w:r>".len(), &format!("<x:r xmlns:x=\"{WORD_NS}\">"));
    }

    fn replace_nth(xml: &mut String, from: &str, to: &str, occurrence: usize) {
        let mut offset = 0;
        for _ in 0..occurrence {
            let at = xml[offset..].find(from).unwrap_or_else(|| panic!("missing occurrence {occurrence} of {from:?}"));
            offset += at + from.len();
        }
        let at = xml[offset..].find(from).unwrap_or_else(|| panic!("missing occurrence {occurrence} of {from:?}")) + offset;
        xml.replace_range(at..at + from.len(), to);
    }

    fn assert_unsupported(bytes: &[u8]) {
        assert_unsupported_with_part(bytes, None);
    }

    fn assert_unsupported_with_part(bytes: &[u8], expected_part: Option<&str>) {
        match super::import(bytes, &ImportOptions::default()) {
            Err(ImportError::Unsupported(reason)) => {
                assert!(reason.contains("艺术字") && reason.contains("WordArt"), "{reason}");
                if let Some(part) = expected_part { assert!(reason.contains(part), "{reason}"); }
                let diagnostic = ImportError::Unsupported(reason).to_string();
                assert!(diagnostic.contains("已拒绝导入") && diagnostic.contains("import was refused"), "{diagnostic}");
                assert!(!diagnostic.contains("损坏"), "{diagnostic}");
            }
            Err(error) => panic!("expected Unsupported, got {error}"),
            Ok(_) => panic!("unsupported WordArt was silently imported"),
        }
    }

    fn assert_revision_unsupported_with_part(bytes: &[u8], expected_part: &str) {
        match super::import(bytes, &ImportOptions::default()) {
            Err(ImportError::Unsupported(reason)) => {
                assert!(reason.contains("R0 tracked-change preflight"), "{reason}");
                assert!(reason.contains(expected_part), "{reason}");
            }
            Err(error) => panic!("expected tracked-revision Unsupported, got {error}"),
            Ok(_) => panic!("tracked revision outside the supported main body was silently imported"),
        }
    }

    fn package_with_image(bytes: &[u8]) -> Vec<u8> {
        let mut package = Package::read(bytes).unwrap();
        let main = package.main_part().unwrap();
        let mut xml = package.text(&main).unwrap();
        let image = r#"<w:p><w:r><w:drawing><a:blip r:embed="rIdWordArtImage"/></w:drawing></w:r></w:p>"#;
        let at = xml.find("</w:body>").unwrap();
        xml.insert_str(at, image);
        package.put(&main, xml.into_bytes(), None);
        package.put("word/media/image1.png", vec![0x89, 0x50, 0x4e, 0x47], Some("image/png"));
        let mut rels = package.rels(&main);
        rels.push(Rel { id: "rIdWordArtImage".into(), kind: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image".into(), target: "word/media/image1.png".into(), external: false });
        package.set_rels(&main, &rels);
        package.write()
    }

    fn set_central_uncompressed_size(bytes: &mut [u8], name: &[u8], size: u32) {
        let eocd = bytes.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
        let mut pos = u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(bytes[eocd + 10..eocd + 12].try_into().unwrap());
        for _ in 0..count {
            assert_eq!(&bytes[pos..pos + 4], b"PK\x01\x02");
            let name_len = u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().unwrap()) as usize;
            let extra_len = u16::from_le_bytes(bytes[pos + 30..pos + 32].try_into().unwrap()) as usize;
            let comment_len = u16::from_le_bytes(bytes[pos + 32..pos + 34].try_into().unwrap()) as usize;
            if &bytes[pos + 46..pos + 46 + name_len] == name {
                bytes[pos + 24..pos + 28].copy_from_slice(&size.to_le_bytes());
                return;
            }
            pos += 46 + name_len + extra_len + comment_len;
        }
        panic!("missing ZIP entry {}", String::from_utf8_lossy(name));
    }

    fn package_with_story_part(bytes: &[u8], kind: &str, target: &str, xml: &str) -> Vec<u8> {
        let mut package = Package::read(bytes).unwrap();
        let main = package.main_part().unwrap();
        let id = format!("rIdWordArt{}", kind);
        if kind == "header" || kind == "footer" {
            let mut main_xml = package.text(&main).unwrap();
            let reference = format!("<w:sectPr><w:{kind}Reference w:type=\"default\" r:id=\"{id}\"/></w:sectPr>");
            replace_once(&mut main_xml, "</w:body>", &format!("{reference}</w:body>"));
            package.put(&main, main_xml.into_bytes(), None);
        }
        let mut rels = package.rels(&main);
        rels.retain(|rel| rel.short_kind() != kind);
        rels.push(Rel { id, kind: format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}"), target: target.into(), external: false });
        package.set_rels(&main, &rels);
        package.put(target, xml.as_bytes().to_vec(), None);
        package.write()
    }

    fn synthetic_header_footer_docx(main: &str, header_target: &str, footer_target: &str, header_external: bool, footer_external: bool) -> Vec<u8> {
        const REL_NS_TEST: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let mut package = Package::new();
        let document = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:r="{REL_NS_TEST}"><w:body><w:p><w:r><w:t>body</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdHeader"/><w:footerReference w:type="default" r:id="rIdFooter"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="0" w:right="0" w:bottom="0" w:left="0" w:header="720" w:footer="1080" w:gutter="0"/></w:sectPr></w:body></w:document>"#);
        package.put(main, document.into_bytes(), Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"));
        package.set_rels("", &[Rel { id: "rIdMain".into(), kind: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument".into(), target: main.into(), external: false }]);
        let mode = |external| if external { r#" TargetMode="External""# } else { "" };
        let rels = format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdHeader" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="{header_target}"{}/><Relationship Id="rIdFooter" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="{footer_target}"{}/></Relationships>"#, mode(header_external), mode(footer_external));
        package.put(&pureoffice_opc::rels_name(main), rels.into_bytes(), None);
        let header_part = (!header_external).then(|| pureoffice_opc::resolve(main, header_target));
        let footer_part = (!footer_external).then(|| pureoffice_opc::resolve(main, footer_target));
        let header_xml = |text: &str| format!(r#"<w:hdr xmlns:w="{WORD_NS}"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:hdr>"#);
        let footer_xml = |text: &str| format!(r#"<w:ftr xmlns:w="{WORD_NS}"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:ftr>"#);
        for (part, text) in [("word/header1.xml", "WORD HEADER DECOY"), ("pureoffice2/word/header1.xml", "SECOND HEADER DECOY"), ("unreferenced/header.xml", "UNREFERENCED HEADER DECOY")] {
            if Some(part) != header_part.as_deref() { package.put(part, header_xml(text).into_bytes(), Some("application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml")); }
        }
        for (part, text) in [("word/footer1.xml", "WORD FOOTER DECOY"), ("pureoffice2/word/footer1.xml", "SECOND FOOTER DECOY"), ("unreferenced/footer.xml", "UNREFERENCED FOOTER DECOY")] {
            if Some(part) != footer_part.as_deref() { package.put(part, footer_xml(text).into_bytes(), Some("application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml")); }
        }
        if let Some(part) = header_part { package.put(&part, header_xml("ACTIVE HEADER").into_bytes(), Some("application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml")); }
        if let Some(part) = footer_part { package.put(&part, footer_xml("ACTIVE FOOTER").into_bytes(), Some("application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml")); }
        package.write()
    }

    fn duplicate_story_rel(id: &str, target: &str, kind: &str, external: bool) -> Rel {
        Rel { id: id.into(), kind: format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}"), target: target.into(), external }
    }

    fn synthetic_duplicate_header_footer_docx(rels: &[Rel], parts: &[(&str, &str, &str, bool)]) -> Vec<u8> {
        synthetic_duplicate_header_footer_docx_for_types(rels, parts, "default", "default")
    }

    fn synthetic_duplicate_header_footer_docx_for_types(rels: &[Rel], parts: &[(&str, &str, &str, bool)], header_type: &str, footer_type: &str) -> Vec<u8> {
        const REL_NS_TEST: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let main = "word/document.xml";
        let mut package = Package::new();
        let document = format!(r#"<w:document xmlns:w="{WORD_NS}" xmlns:r="{REL_NS_TEST}"><w:body><w:p><w:r><w:t>body</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="{header_type}" r:id="rIdHeader"/><w:footerReference w:type="{footer_type}" r:id="rIdFooter"/></w:sectPr></w:body></w:document>"#);
        package.put(main, document.into_bytes(), Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"));
        let root_rels = format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdMain" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="{main}"/></Relationships>"#);
        package.put(&pureoffice_opc::rels_name(""), root_rels.into_bytes(), None);
        package.set_rels(main, rels);
        for (target, text, kind, unsupported_wordart) in parts {
            let wordart = if *unsupported_wordart { r#"<w:r><w:drawing><a:custTxWarp/></w:drawing></w:r>"# } else { "" };
            let (root, content_type) = if *kind == "header" {
                ("hdr", "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml")
            } else {
                ("ftr", "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml")
            };
            let xml = format!(r#"<w:{root} xmlns:w="{WORD_NS}" xmlns:a="{DRAWING_NS}"><w:p><w:r><w:t>{text}</w:t></w:r>{wordart}</w:p></w:{root}>"#);
            package.put(target, xml.into_bytes(), Some(content_type));
        }
        package.write()
    }

    fn revision_story_xml(kind: &str, text: &str, with_wordart: bool) -> String {
        let root = if kind == "header" { "hdr" } else { "ftr" };
        let drawing = if with_wordart { r#"<w:r><w:drawing><a:custTxWarp/></w:drawing></w:r>"# } else { "" };
        format!(r#"<w:{root} xmlns:w="{WORD_NS}" xmlns:a="{DRAWING_NS}"><w:p><w:r><w:t>{text}</w:t></w:r><w:ins w:id="1"><w:r><w:t>tracked</w:t></w:r></w:ins>{drawing}</w:p></w:{root}>"#)
    }

    fn replace_story_xml(bytes: &[u8], target: &str, kind: &str, xml: String) -> Vec<u8> {
        let content_type = if kind == "header" {
            "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"
        } else {
            "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"
        };
        let mut package = Package::read(bytes).unwrap();
        package.put(target, xml.into_bytes(), Some(content_type));
        package.write()
    }

    fn assert_imported_header_footer(page: &crate::page::PageSetup) {
        assert_eq!((page.header.text.as_str(), page.header.page_number), ("ACTIVE HEADER", false));
        assert_eq!((page.footer.text.as_str(), page.footer.page_number), ("ACTIVE FOOTER", false));
        assert_eq!((page.margins.top, page.margins.right, page.margins.bottom, page.margins.left, page.margins.header, page.margins.footer), (0., 0., 0., 0., 48., 72.));
    }

    #[test]
    fn header_footer_relationship_targets_resolve_against_the_actual_main_part() {
        let cases = [
            ("word/document.xml", "../pureoffice1/word/header1.xml", "../pureoffice1/word/footer1.xml"),
            ("word/document.xml", "/pureoffice1/word/header1.xml", "/pureoffice1/word/footer1.xml"),
            ("word/document.xml", "header1.xml", "footer1.xml"),
            ("custom/document.xml", "../parts/header1.xml", "../parts/footer1.xml"),
        ];
        for (main, header, footer) in cases {
            let bytes = synthetic_header_footer_docx(main, header, footer, false, false);
            let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
            assert_imported_header_footer(&imported.page);
            assert_eq!(Package::read(&bytes).unwrap().main_part().as_deref(), Some(main));
        }
    }

    #[test]
    fn header_footer_targets_survive_two_export_preserving_round_trips() {
        let mut bytes = synthetic_header_footer_docx("word/document.xml", "../pureoffice1/word/header1.xml", "../pureoffice1/word/footer1.xml", false, false);
        for pass in 0..2 {
            let imported = super::import(&bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("import pass {pass}: {error}"));
            assert_imported_header_footer(&imported.page);
            let source = Package::read(&bytes).unwrap();
            let options = Options { page: Some(&imported.page), ..Default::default() };
            bytes = export_preserving(&imported.doc, &options, Some(&source), FileKind::Docx).unwrap_or_else(|error| panic!("save pass {pass}: {error}")).bytes;
        }
        let reopened = super::import(&bytes, &ImportOptions::default()).unwrap();
        assert_imported_header_footer(&reopened.page);
    }

    #[test]
    fn external_header_footer_relationships_never_load_internal_decoys() {
        let bytes = synthetic_header_footer_docx("word/document.xml", "header1.xml", "footer1.xml", true, true);
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        assert!(imported.page.header.text.is_empty());
        assert!(!imported.page.header.page_number);
        assert!(imported.page.footer.text.is_empty());
        assert!(!imported.page.footer.page_number);
    }

    #[test]
    fn duplicate_header_footer_relationship_ids_use_first_match_for_preflight_and_import() {
        let external_then_internal = synthetic_duplicate_header_footer_docx(
            &[
                duplicate_story_rel("rIdHeader", "https://example.invalid/header.xml", "header", true),
                duplicate_story_rel("rIdHeader", "word/header-decoy.xml", "header", false),
                duplicate_story_rel("rIdFooter", "https://example.invalid/footer.xml", "footer", true),
                duplicate_story_rel("rIdFooter", "word/footer-decoy.xml", "footer", false),
            ],
            &[
                ("word/header-decoy.xml", "SECOND HEADER DECOY", "header", true),
                ("word/footer-decoy.xml", "SECOND FOOTER DECOY", "footer", true),
            ],
        );
        let imported = super::import(&external_then_internal, &ImportOptions::default()).unwrap();
        assert!(imported.page.header.text.is_empty());
        assert!(imported.page.footer.text.is_empty());

        let internal_then_external = synthetic_duplicate_header_footer_docx(
            &[
                duplicate_story_rel("rIdHeader", "word/header-first.xml", "header", false),
                duplicate_story_rel("rIdHeader", "https://example.invalid/header.xml", "header", true),
                duplicate_story_rel("rIdFooter", "word/footer-first.xml", "footer", false),
                duplicate_story_rel("rIdFooter", "https://example.invalid/footer.xml", "footer", true),
            ],
            &[
                ("word/header-first.xml", "FIRST HEADER", "header", false),
                ("word/footer-first.xml", "FIRST FOOTER", "footer", false),
            ],
        );
        let imported = super::import(&internal_then_external, &ImportOptions::default()).unwrap();
        assert_eq!(imported.page.header.text, "FIRST HEADER");
        assert_eq!(imported.page.footer.text, "FIRST FOOTER");

        let internal_then_internal = synthetic_duplicate_header_footer_docx(
            &[
                duplicate_story_rel("rIdHeader", "word/header-first.xml", "header", false),
                duplicate_story_rel("rIdHeader", "word/header-decoy.xml", "header", false),
                duplicate_story_rel("rIdFooter", "word/footer-first.xml", "footer", false),
                duplicate_story_rel("rIdFooter", "word/footer-decoy.xml", "footer", false),
            ],
            &[
                ("word/header-first.xml", "FIRST HEADER", "header", false),
                ("word/header-decoy.xml", "SECOND HEADER DECOY", "header", true),
                ("word/footer-first.xml", "FIRST FOOTER", "footer", false),
                ("word/footer-decoy.xml", "SECOND FOOTER DECOY", "footer", true),
            ],
        );
        let imported = super::import(&internal_then_internal, &ImportOptions::default()).unwrap();
        assert_eq!(imported.page.header.text, "FIRST HEADER");
        assert_eq!(imported.page.footer.text, "FIRST FOOTER");

        let selected_wordart = synthetic_duplicate_header_footer_docx(
            &[
                duplicate_story_rel("rIdHeader", "https://example.invalid/header.xml", "header", true),
                duplicate_story_rel("rIdHeader", "word/header-decoy.xml", "header", false),
                duplicate_story_rel("rIdFooter", "word/footer-selected.xml", "footer", false),
                duplicate_story_rel("rIdFooter", "word/footer-later.xml", "footer", false),
            ],
            &[
                ("word/header-decoy.xml", "HEADER DECOY", "header", true),
                ("word/footer-selected.xml", "SELECTED FOOTER", "footer", true),
                ("word/footer-later.xml", "LATER FOOTER", "footer", false),
            ],
        );
        assert_unsupported_with_part(&selected_wordart, Some("word/footer-selected.xml"));
    }

    #[test]
    fn duplicate_header_footer_revision_preflight_matches_first_relationship_for_default_and_even() {
        for section_type in ["default", "even"] {
            let external_first = synthetic_duplicate_header_footer_docx_for_types(
                &[
                    duplicate_story_rel("rIdHeader", "https://example.invalid/header.xml", "header", true),
                    duplicate_story_rel("rIdHeader", "word/header-decoy.xml", "header", false),
                    duplicate_story_rel("rIdFooter", "https://example.invalid/footer.xml", "footer", true),
                    duplicate_story_rel("rIdFooter", "word/footer-decoy.xml", "footer", false),
                ],
                &[
                    ("word/header-decoy.xml", "SECOND HEADER DECOY", "header", true),
                    ("word/footer-decoy.xml", "SECOND FOOTER DECOY", "footer", true),
                ],
                section_type,
                section_type,
            );
            let external_first = replace_story_xml(&external_first, "word/header-decoy.xml", "header", revision_story_xml("header", "SECOND HEADER DECOY", true));
            let external_first = replace_story_xml(&external_first, "word/footer-decoy.xml", "footer", revision_story_xml("footer", "SECOND FOOTER DECOY", true));
            let imported = super::import(&external_first, &ImportOptions::default())
                .unwrap_or_else(|error| panic!("external-first {section_type} references must ignore later internal decoys: {error}"));
            assert!(imported.page.header.text.is_empty());
            assert!(imported.page.footer.text.is_empty());
            assert!(imported.page.header_even.text.is_empty());
            assert!(imported.page.footer_even.text.is_empty());

            for kind in ["header", "footer"] {
                let (id, other_id, target, later, header_type, footer_type) = if kind == "header" {
                    ("rIdHeader", "rIdFooter", "word/header-revision.xml", "word/header-later.xml", section_type, "default")
                } else {
                    ("rIdFooter", "rIdHeader", "word/footer-revision.xml", "word/footer-later.xml", "default", section_type)
                };
                let first_internal = synthetic_duplicate_header_footer_docx_for_types(
                    &[
                        duplicate_story_rel(other_id, "https://example.invalid/other.xml", if kind == "header" { "footer" } else { "header" }, true),
                        duplicate_story_rel(id, target, kind, false),
                        duplicate_story_rel(id, later, kind, false),
                    ],
                    &[(target, "FIRST REVISION", kind, false), (later, "LATER DECOY", kind, false)],
                    header_type,
                    footer_type,
                );
                let first_internal = replace_story_xml(&first_internal, target, kind, revision_story_xml(kind, "FIRST REVISION", false));
                assert_revision_unsupported_with_part(&first_internal, target);

                let first_internal_plain = synthetic_duplicate_header_footer_docx_for_types(
                    &[
                        duplicate_story_rel(other_id, "https://example.invalid/other.xml", if kind == "header" { "footer" } else { "header" }, true),
                        duplicate_story_rel(id, target, kind, false),
                        duplicate_story_rel(id, later, kind, false),
                    ],
                    &[(target, "FIRST STORY", kind, false), (later, "LATER DECOY", kind, true)],
                    header_type,
                    footer_type,
                );
                let first_internal_plain = replace_story_xml(&first_internal_plain, later, kind, revision_story_xml(kind, "LATER DECOY", true));
                let imported = super::import(&first_internal_plain, &ImportOptions::default()).unwrap();
                let selected = match (kind, section_type) {
                    ("header", "default") => &imported.page.header,
                    ("header", "even") => &imported.page.header_even,
                    ("footer", "default") => &imported.page.footer,
                    _ => &imported.page.footer_even,
                };
                assert_eq!(selected.text, "FIRST STORY", "first internal {kind} {section_type} relationship must win");
            }
        }
    }

    #[test]
    fn opaque_wordart_in_table_cells_requests_appearance_fallback_warning() {
        let text_box=Block::new(BlockKind::TextBox(TextBox {word_art:Some(WordArt {opaque_warp_xml:Some("<a:prstTxWarp xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" prst=\"textArchUp\"/>".into()),..Default::default()}),..Default::default()}),RichText::default());
        let cell=TableCell {blocks:vec![text_box],..TableCell::empty()};
        let table=Table { column_grid: None, column_revisions: vec![None; 0],col_widths:vec![],col_aligns:vec![],header_rows:0,header_col:false,row_revisions:vec![None],rows:vec![vec![cell]]};
        let blocks=[Block::new(BlockKind::Table(table),RichText::default())];
        assert!(super::document_has_opaque_wordart(&blocks));
    }

    #[test]
    fn word_art_import_preserves_foreign_known_effect_variants_and_rejects_malformed_structure() {
        let base = authored_docx(crate::model::WordArtWarp::Wave, false);
        let preserved=|bytes:&[u8]| {
            let imported=super::import(bytes,&ImportOptions::default()).expect("valid foreign effect should import");
            assert!(imported.doc.blocks[0].text.runs.iter().any(|run|run.marks.word_art_effect_xml.is_some()));
            assert!(imported.warnings.iter().any(|warning|warning.contains("appearance may differ")));
        };
        for (from, to) in [
            ("w14:ang=\"5400000\"", "w14:ang=\"5400001\""),
            ("w14:dir=\"2700000\"", "w14:dir=\"2700001\""),
            ("w14:rad=\"38100\"", "w14:rad=\"38101\""),
            ("w14:stA=\"35000\"", "w14:stA=\"35001\""),
        ] {
            let bytes = rewrite_main(&base, |xml| replace_once(xml, from, to));
            preserved(&bytes);
        }
        let bytes = rewrite_main(&base, |xml| replace_once(xml, "</w14:gsLst>", "<w14:gs w14:pos=\"50000\"><w14:srgbClr w14:val=\"FFFFFF\"/></w14:gs></w14:gsLst>"));
        preserved(&bytes);
        let bytes = rewrite_main(&base, |xml| replace_once(xml, "<w14:textFill>", "<w14:textFill w14:future=\"1\">"));
        preserved(&bytes);
        let bytes = rewrite_main(&base, |xml| replace_once(xml, "</w14:solidFill>", "<w14:schemeClr w14:val=\"accent1\"/></w14:solidFill>"));
        preserved(&bytes);
        let duplicate_shadow = "<w14:shadow w14:blurRad=\"38100\" w14:dist=\"19050\" w14:dir=\"2700000\" w14:sx=\"100000\" w14:sy=\"100000\" w14:algn=\"ctr\"><w14:srgbClr w14:val=\"000000\"><w14:alpha w14:val=\"40000\"/></w14:srgbClr></w14:shadow>";
        let bad = rewrite_main(&base, |xml| replace_once(xml, "</w14:shadow>", &format!("</w14:shadow>{duplicate_shadow}")));
        assert_unsupported(&bad);
        let bytes = rewrite_main(&authored_docx(crate::model::WordArtWarp::None, true), |xml| replace_nth(xml, "w14:val=\"1848A0\"", "w14:val=\"999999\"", 1));
        preserved(&bytes);
        let outside = r#"<w:p><w:r><w:rPr><w14:textFill><w14:solidFill><w14:srgbClr w14:val="1848A0"/></w14:solidFill></w14:textFill></w:rPr><w:t>outside</w:t></w:r></w:p>"#;
        let bad = rewrite_main(&base, |xml| replace_once(xml, "</w:body>", &format!("{outside}</w:body>")));
        assert_unsupported(&bad);
        let bad = rewrite_main(&base, |xml| replace_once(xml, "</w:body>", "<v:textpath string=\"lost\"/></w:body>"));
        assert_unsupported(&bad);
    }

    #[test]
    fn wordart_warp_without_effects_imports_independent_of_child_order() {
        let base = authored_docx(crate::model::WordArtWarp::Wave, false);
        for body_pr_first in [false, true] {
            let bytes = rewrite_main(&base, |xml| {
                remove_wordart_effects(xml);
                if body_pr_first { move_wps_body_pr_before_textbox(xml); }
            });
            let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
            let BlockKind::TextBox(textbox) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
            assert_eq!(textbox.word_art.as_ref().unwrap().warp, crate::model::WordArtWarp::Wave);
        }
        let plain=rewrite_main(&authored_docx(crate::model::WordArtWarp::Wave,false),|xml|{
            remove_wordart_effects(xml);
            let start=xml.find("<a:prstTxWarp").expect("missing preset warp");
            let end=xml[start..].find("</a:prstTxWarp>").expect("unclosed preset warp")+start+"</a:prstTxWarp>".len();
            xml.replace_range(start..end,"<a:prstTxWarp prst=\"textNoShape\"><a:avLst/></a:prstTxWarp>");
        });
        let imported=super::import(&plain,&ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox)=&imported.doc.blocks[0].kind else {panic!("textbox missing")};
        assert!(textbox.word_art.is_none(),"textNoShape alone must not create WordArt");
    }

    #[test]
    fn word_art_warp_guide_whitespace_survives_two_round_trips() {
        let base = authored_docx(crate::model::WordArtWarp::Wave, false);
        let input = rewrite_main(&base, |xml| {
            edit_warp(xml, "name=\"adj1\" fmla=\"val 15000\"", "name=\"adj1\" fmla=\"val\t  15000\"");
            edit_warp(xml, "name=\"adj2\" fmla=\"val 5000\"", "name=\"adj2\" fmla=\"val  5000\"");
        });
        let mut bytes = input;
        for pass in 0..2 {
            let imported = super::import(&bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("pass {pass}: {error}"));
            let BlockKind::TextBox(textbox) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
            let art = textbox.word_art.as_ref().expect("WordArt missing");
            assert_eq!((art.warp, art.warp_amount, art.warp_shift), (crate::model::WordArtWarp::Wave, Some(0.15), 0.05));
            bytes = crate::docx::export(&imported.doc, &Options::default()).bytes;
        }
    }

    #[test]
    fn word_art_empty_and_multiline_text_survive_two_round_trips() {
        for text in ["", "line one\nline two"] {
            let mut bytes = authored_docx_text(crate::model::WordArtWarp::Wave, RichText::plain(text));
            for pass in 0..2 {
                let imported = super::import(&bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("{text:?} pass {pass}: {error}"));
                let BlockKind::TextBox(textbox) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
                assert_eq!(imported.doc.blocks[0].text.plain_text(), text);
                let art = textbox.word_art.as_ref().expect("WordArt missing");
                assert_eq!((art.warp, art.warp_amount, art.warp_shift, art.font_size), (crate::model::WordArtWarp::Wave, Some(0.15), 0.05, 48.));
                bytes = crate::docx::export(&imported.doc, &Options::default()).bytes;
            }
        }
    }

    #[test]
    fn foreign_wordart_warps_survive_docxml_and_two_docx_round_trips() {
        let base=authored_docx(crate::model::WordArtWarp::Wave,false);
        for custom in [false,true] {
            let mut bytes=rewrite_main(&base,|xml| {
                if custom {
                    replace_once(xml,"<a:prstTxWarp prst=\"textWave1\"","<a:custTxWarp");
                    replace_once(xml,"</a:prstTxWarp>","</a:custTxWarp>");
                } else {replace_once(xml,"prst=\"textWave1\"","prst=\"textArchUp\"");}
            });
            for pass in 0..2 {
                let imported=super::import(&bytes,&ImportOptions::default()).unwrap_or_else(|e|panic!("pass {pass}: {e}"));
                let BlockKind::TextBox(textbox)=&imported.doc.blocks[0].kind else {panic!("textbox missing")};
                let raw=textbox.word_art.as_ref().unwrap().opaque_warp_xml.as_deref().expect("opaque warp missing");
                assert!(raw.contains(if custom {"custTxWarp"} else {"textArchUp"}));assert!(raw.contains("xmlns:a="));
                let xml=crate::docxml::serialize(&imported.doc);let reopened=crate::docxml::parse(&xml).unwrap();
                let BlockKind::TextBox(roundtrip)=&reopened.blocks[0].kind else {panic!("DocxXML textbox missing")};
                assert_eq!(roundtrip.word_art.as_ref().unwrap().opaque_warp_xml.as_deref(),Some(raw));
                bytes=crate::docx::export(&reopened,&Options::default()).bytes;
            }
            let reopened=super::import(&bytes,&ImportOptions::default()).unwrap();
            let BlockKind::TextBox(textbox)=&reopened.doc.blocks[0].kind else {panic!("DOCX textbox missing")};
            assert!(textbox.word_art.as_ref().unwrap().opaque_warp_xml.as_deref().unwrap().contains(if custom {"custTxWarp"} else {"textArchUp"}));
        }
    }

    #[test]
    fn foreign_wordart_effects_survive_mixed_runs_text_edits_empty_text_and_round_trips() {
        fn unstyled_marks(text:&RichText)->&Marks {
            let offset=text.text.find("unstyled").expect("unstyled text missing");let mut start=0;
            for run in &text.runs {let end=start+run.len;if offset<end{return &run.marks;}start=end;}
            panic!("unstyled run missing")
        }
        let effect="<w14:scene3d w14:mode=\"opaque\"><w14:lightRig w14:dir=\"tl\"/></w14:scene3d>";
        let mixed=rewrite_main(&authored_docx(crate::model::WordArtWarp::Wave,true),|xml|replace_nth(xml,"<w:rPr>",&format!("<w:rPr>{effect}"),1));
        let mut bytes=mixed;
        for pass in 0..2 {
            let mut imported=super::import(&bytes,&ImportOptions::default()).unwrap_or_else(|e|panic!("mixed pass {pass}: {e}"));
            let marks:Vec<_>=imported.doc.blocks[0].text.runs.iter().flat_map(|run|run.marks.word_art_effect_xml.as_deref().unwrap_or_default().iter()).collect();
            assert!(marks.iter().any(|raw|raw.contains("xmlns:w14=")&&raw.contains("lightRig")));
            imported.doc.blocks[0].text.push(" edited",Marks::default());
            let xml=crate::docxml::serialize(&imported.doc);let doc=crate::docxml::parse(&xml).unwrap();
            assert!(doc.blocks[0].text.runs.iter().any(|run|run.marks.word_art_effect_xml.as_deref().unwrap_or_default().iter().any(|raw|raw.contains("lightRig"))));
            bytes=crate::docx::export(&doc,&Options::default()).bytes;
        }
        let reopened=super::import(&bytes,&ImportOptions::default()).unwrap();
        assert!(reopened.doc.blocks[0].text.plain_text().ends_with(" edited"));
        assert!(reopened.doc.blocks[0].text.runs.iter().any(|run|run.marks.word_art_effect_xml.as_deref().unwrap_or_default().iter().any(|raw|raw.contains("lightRig"))));

        let mut styled_unstyled=rewrite_main(&authored_docx(crate::model::WordArtWarp::Wave,false),|xml|insert_wps_textbox_run(xml,"<w:r><w:t>unstyled</w:t></w:r>"));
        for pass in 0..2 {
            let imported=super::import(&styled_unstyled,&ImportOptions::default()).unwrap_or_else(|e|panic!("styled/unstyled pass {pass}: {e}"));
            let unstyled=unstyled_marks(&imported.doc.blocks[0].text);
            assert!(unstyled.word_art_effect_xml.as_ref().is_some_and(Vec::is_empty));
            let xml=crate::docxml::serialize(&imported.doc);let doc=crate::docxml::parse(&xml).unwrap();
            let unstyled_doc=unstyled_marks(&doc.blocks[0].text);
            assert!(unstyled_doc.word_art_effect_xml.as_ref().is_some_and(Vec::is_empty));
            let exported=crate::docx::export(&doc,&Options::default()).bytes;
            let main=Package::read(&exported).unwrap();let xml=main.text(&main.main_part().unwrap()).unwrap();
            let text=xml.find("unstyled").expect("unstyled output missing");
            let run_start=xml[..text].rfind("<w:r>").expect("unstyled run start missing");
            let run_end=xml[text..].find("</w:r>").expect("unstyled run end missing")+text;
            assert!(!xml[run_start..run_end].contains("<w14:"),"unstyled run acquired generated WordArt effects");
            styled_unstyled=exported;
        }
        let reopened=super::import(&styled_unstyled,&ImportOptions::default()).unwrap();
        let unstyled=unstyled_marks(&reopened.doc.blocks[0].text);
        assert!(unstyled.word_art_effect_xml.as_ref().is_some_and(Vec::is_empty));

        let empty=rewrite_main(&authored_docx_text(crate::model::WordArtWarp::Wave,RichText::default()),|xml|replace_once(xml,"<w14:textFill>",&format!("{effect}<w14:textFill>")));
        let mut bytes=empty;
        for pass in 0..2 {
            let imported=super::import(&bytes,&ImportOptions::default()).unwrap_or_else(|e|panic!("empty pass {pass}: {e}"));
            let BlockKind::TextBox(textbox)=&imported.doc.blocks[0].kind else {panic!("textbox missing")};
            assert!(textbox.word_art.as_ref().unwrap().opaque_empty_effect_runs.iter().any(|raw|raw.contains("lightRig")));
            let xml=crate::docxml::serialize(&imported.doc);let doc=crate::docxml::parse(&xml).unwrap();
            let BlockKind::TextBox(roundtrip)=&doc.blocks[0].kind else {panic!("DocxXML textbox missing")};
            assert!(roundtrip.word_art.as_ref().unwrap().opaque_empty_effect_runs.iter().any(|raw|raw.contains("lightRig")));
            bytes=crate::docx::export(&doc,&Options::default()).bytes;
        }
        let reopened=super::import(&bytes,&ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox)=&reopened.doc.blocks[0].kind else {panic!("DOCX textbox missing")};
        assert!(textbox.word_art.as_ref().unwrap().opaque_empty_effect_runs.iter().any(|raw|raw.contains("lightRig")));
    }

    #[test]
    fn empty_native_wordart_effects_regenerate_after_style_edit() {
        let art=crate::model::WordArt {fill:crate::model::ColorName("#AABBCC".into()),shadow:true,font_size:48.,..Default::default()};
        let doc=crate::model::Document {blocks:vec![crate::model::Block::new(crate::model::BlockKind::TextBox(crate::model::TextBox {word_art:Some(art),..Default::default()}),RichText::default())],..Default::default()};
        let bytes=crate::docx::export(&doc,&Options::default()).bytes;
        let imported=super::import(&bytes,&ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox)=&imported.doc.blocks[0].kind else {panic!("textbox missing")};
        assert!(textbox.word_art.as_ref().unwrap().opaque_empty_effect_runs.is_empty());
        assert!(textbox.word_art.as_ref().unwrap().emit_native_empty_effects);
        let mut edited=imported.doc.clone();
        let BlockKind::TextBox(textbox)=&mut edited.blocks[0].kind else {panic!("textbox missing")};
        textbox.word_art.as_mut().unwrap().fill=crate::model::ColorName("#112233".into());
        let output=crate::docx::export(&edited,&Options::default()).bytes;
        let package=Package::read(&output).unwrap();let xml=package.text(&package.main_part().unwrap()).unwrap();
        assert!(xml.contains("w14:val=\"112233\""),"{xml}");
        assert!(!xml.contains("AABBCC"),"{xml}");
    }

    #[test]
    fn empty_native_and_foreign_wordart_effects_round_trip_both_orders() {
        fn with_foreign_run(bytes:&[u8],before_native:bool)->Vec<u8> {
            let foreign="<w:r><w:rPr><w14:scene3d w14:mode=\"opaque\"><w14:lightRig w14:dir=\"tl\"/></w14:scene3d></w:rPr></w:r>";
            rewrite_main(bytes,|xml| {
                if !xml.contains("xmlns:w14=") {replace_once(xml,"<w:document ",&format!("<w:document xmlns:w14=\"{W14_NS}\" "));}
                let txbox=xml.find("<w:txbxContent").expect("textbox content missing");
                let content=txbox+xml[txbox..].find('>').unwrap()+1;
                let end=content+xml[content..].find("</w:txbxContent>").unwrap();
                let paragraph_end=content+xml[content..end].rfind("</w:p>").unwrap();
                let native=xml[content..paragraph_end].find("<w:r>").map(|offset|content+offset);
                let insert=if before_native {native.unwrap_or(paragraph_end)} else {paragraph_end};
                xml.insert_str(insert,foreign);
            })
        }
        fn assert_mixed(doc:&crate::model::Document) {
            let BlockKind::TextBox(textbox)=&doc.blocks[0].kind else {panic!("textbox missing")};
            let art=textbox.word_art.as_ref().unwrap();
            assert!(art.emit_native_empty_effects);
            assert!(art.opaque_empty_effect_runs.iter().any(|raw|raw.contains("scene3d")));
        }

        let native=authored_docx_text(crate::model::WordArtWarp::None,RichText::default());
        for before_native in [false,true] {
            let mut bytes=with_foreign_run(&native,before_native);
            let imported=super::import(&bytes,&ImportOptions::default()).unwrap();
            let mut doc=imported.doc;
            assert_mixed(&doc);
            let BlockKind::TextBox(textbox)=&mut doc.blocks[0].kind else {panic!("textbox missing")};
            let art=textbox.word_art.as_mut().unwrap();
            assert_eq!(art.fill.0,"#1848A0");
            art.fill=ColorName("#112233".into());
            for _ in 0..2 {
                let xml=crate::docxml::serialize(&doc);
                assert!(xml.contains("art-native-empty-effects=\"true\""));
                doc=crate::docxml::parse(&xml).unwrap();assert_mixed(&doc);
                bytes=crate::docx::export(&doc,&Options::default()).bytes;
                let package=Package::read(&bytes).unwrap();let main=package.main_part().unwrap();let xml=package.text(&main).unwrap();
                assert!(xml.contains("w14:textFill")&&xml.contains("w14:val=\"112233\""),"{xml}");
                assert_eq!(xml.matches("<w14:scene3d").count(),1,"{xml}");
                doc=super::import(&bytes,&ImportOptions::default()).unwrap().doc;assert_mixed(&doc);
                let BlockKind::TextBox(textbox)=&doc.blocks[0].kind else {panic!("round-trip textbox missing")};
                assert_eq!(textbox.word_art.as_ref().unwrap().fill.0,"#112233");
            }
        }

        let plain=crate::model::Document {blocks:vec![Block::new(BlockKind::TextBox(crate::model::TextBox::default()),RichText::default())],..Default::default()};
        let mut bytes=with_foreign_run(&crate::docx::export(&plain,&Options::default()).bytes,false);
        let mut doc=super::import(&bytes,&ImportOptions::default()).unwrap().doc;
        for _ in 0..2 {
            let xml=crate::docxml::serialize(&doc);assert!(!xml.contains("art-native-empty-effects=\"true\""));
            doc=crate::docxml::parse(&xml).unwrap();
            bytes=crate::docx::export(&doc,&Options::default()).bytes;
            let package=Package::read(&bytes).unwrap();let main=package.main_part().unwrap();let xml=package.text(&main).unwrap();
            assert!(xml.contains("<w14:scene3d"),"{xml}");
            assert!(!xml.contains("<w14:textFill")&&!xml.contains("<w14:shadow"),"{xml}");
            doc=super::import(&bytes,&ImportOptions::default()).unwrap().doc;
            let BlockKind::TextBox(textbox)=&doc.blocks[0].kind else {panic!("foreign-only textbox missing")};
            let art=textbox.word_art.as_ref().unwrap();assert!(!art.emit_native_empty_effects);
            assert!(art.opaque_empty_effect_runs.iter().any(|raw|raw.contains("scene3d")));
        }
    }

    #[test]
    fn warp_only_textbox_preserves_run_size_and_color() {
        let mut text=RichText::default();
        text.push("styled",Marks {size:Some(23.),color_hex:Some(0x993366),..Default::default()});
        let art=crate::model::WordArt {warp:crate::model::WordArtWarp::Wave,style_present:false,..Default::default()};
        let doc=crate::model::Document {blocks:vec![crate::model::Block::new(crate::model::BlockKind::TextBox(crate::model::TextBox {word_art:Some(art),..Default::default()}),text)],..Default::default()};
        let bytes=crate::docx::export(&doc,&Options::default()).bytes;
        let imported=super::import(&bytes,&ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox)=&imported.doc.blocks[0].kind else {panic!("textbox missing")};
        assert!(textbox.word_art.as_ref().is_some_and(|art|!art.style_present));
        assert!(imported.doc.blocks[0].text.spans().any(|(_,marks)|marks.size==Some(23.)&&marks.color_hex==Some(0x993366)));
        let docxml=crate::docxml::serialize(&imported.doc);assert!(docxml.contains("art-style-present=\"false\""));
        let doc=crate::docxml::parse(&docxml).unwrap();
        let output=crate::docx::export(&doc,&Options::default()).bytes;
        let package=Package::read(&output).unwrap();let xml=package.text(&package.main_part().unwrap()).unwrap();
        assert!(xml.contains("<w:sz w:val=\"46\""),"{xml}");
        assert!(xml.contains("<w:color w:val=\"993366\""),"{xml}");
        assert!(!xml.contains("<w14:textFill>"),"{xml}");
        let reopened=super::import(&output,&ImportOptions::default()).unwrap();
        assert!(reopened.doc.blocks[0].text.spans().any(|(_,marks)|marks.size==Some(23.)&&marks.color_hex==Some(0x993366)));
    }

    #[test]
    fn wordart_nontext_runs_deletions_and_font_sizes_are_protected() {
        let base = authored_docx(crate::model::WordArtWarp::Wave, false);
        let preserved=|bytes:&[u8]| {
            let imported=super::import(bytes,&ImportOptions::default()).expect("valid foreign effect should import");
            let BlockKind::TextBox(textbox)=&imported.doc.blocks[0].kind else {panic!("textbox missing")};
            assert!(textbox.word_art.as_ref().unwrap().opaque_empty_effect_runs.iter().any(|raw|raw.contains("blurRad=\"999\"")));
            assert!(imported.warnings.iter().any(|warning|warning.contains("appearance may differ")));
        };
        let custom_shadow = r#"<w:r><w:rPr><w14:shadow w14:blurRad="999"/></w:rPr></w:r>"#;
        let bytes = rewrite_main(&base, |xml| insert_wps_textbox_run(xml, custom_shadow));
        preserved(&bytes);
        let mut bytes=bytes;
        for pass in 0..2 {
            let imported=super::import(&bytes,&ImportOptions::default()).unwrap_or_else(|e|panic!("empty run pass {pass}: {e}"));
            let xml=crate::docxml::serialize(&imported.doc);let doc=crate::docxml::parse(&xml).unwrap();
            let BlockKind::TextBox(textbox)=&doc.blocks[0].kind else {panic!("DocxXML textbox missing")};
            assert!(textbox.word_art.as_ref().unwrap().opaque_empty_effect_runs.iter().any(|raw|raw.contains("blurRad=\"999\"")));
            bytes=crate::docx::export(&doc,&Options::default()).bytes;
        }
        let reopened=super::import(&bytes,&ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox)=&reopened.doc.blocks[0].kind else {panic!("DOCX textbox missing")};
        assert!(textbox.word_art.as_ref().unwrap().opaque_empty_effect_runs.iter().any(|raw|raw.contains("blurRad=\"999\"")));
        let malformed = rewrite_main(&base, |xml| edit_wps_textbox(xml, "</w:rPr><w:t", "</w:rPr><w:rPr><w14:shadow w14:blurRad=\"999\"/></w:rPr><w:t"));
        assert_unsupported(&malformed);
        let bad = rewrite_main(&base, |xml| edit_wps_textbox(xml, "<w:t xml:space=\"preserve\">first</w:t>", "<w:delText>first</w:delText>"));
        assert_unsupported(&bad);
        for value in ["NaN", "Inf", "0", "3277"] {
            let bad = rewrite_main(&base, |xml| edit_wps_textbox(xml, "<w:sz w:val=\"72\"/>", &format!("<w:sz w:val=\"{value}\"/>")));
            assert_unsupported(&bad);
        }
        let bad = rewrite_main(&authored_docx(crate::model::WordArtWarp::Wave, true), |xml| {
            replace_nth(xml, "<w:sz w:val=\"72\"/>", "<w:sz w:val=\"74\"/>", 1);
            replace_nth(xml, "<w:szCs w:val=\"72\"/>", "<w:szCs w:val=\"74\"/>", 1);
        });
        assert_unsupported(&bad);
    }

    #[test]
    fn unknown_w14_effect_outside_textbox_remains_rejected() {
        let xml=r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"><w:body><w:p><w:r><w:rPr><w14:futureEffect/></w:rPr><w:t>x</w:t></w:r></w:p></w:body></w:document>"#;
        assert!(preflight_wordart_namespaces(xml,"word/document.xml",false).is_err());
    }

    #[test]
    fn wordart_namespace_scope_alias_spoof_and_xml_guards() {
        let base = authored_docx(crate::model::WordArtWarp::Wave, false);
        let scoped = rewrite_main(&base, |xml| replace_once(xml, "<a:prstTxWarp prst=", "<a:prstTxWarp xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" prst="));
        assert!(super::import(&scoped, &ImportOptions::default()).is_ok());
        let scoped_w14 = rewrite_main(&base, |xml| replace_once(xml, "<w14:textFill>", &format!("<w14:textFill xmlns:w14=\"{W14_NS}\">")));
        assert!(super::import(&scoped_w14, &ImportOptions::default()).is_ok());
        let alias_run = rewrite_main(&base, alias_art_run);
        assert_unsupported(&alias_run);
        let rebound_rpr = rewrite_main(&base, |xml| edit_wps_textbox(xml, "<w:rPr>", "<w:rPr xmlns:w=\"urn:wrong\">"));
        assert_unsupported(&rebound_rpr);
        let rebound_wps = rewrite_main(&base, |xml| replace_once(xml, "<wps:wsp>", "<wps:wsp xmlns:wps=\"urn:wrong\">"));
        assert_unsupported(&rebound_wps);
        let unknown_effect = rewrite_main(&base, |xml| replace_once(xml, "<w14:textFill>", "<w14:scene3d/><w14:textFill>"));
        assert!(super::import(&unknown_effect, &ImportOptions::default()).is_ok());
        let alias_effect = rewrite_main(&base, |xml| replace_once(xml, "<w14:textFill>", &format!("<x:scene3d xmlns:x=\"{W14_NS}\"/><w14:textFill>")));
        assert_unsupported(&alias_effect);
        let custom_warp = rewrite_main(&base, |xml| replace_once(xml, "</wps:bodyPr>", "<a:custTxWarp><a:avLst/></a:custTxWarp></wps:bodyPr>"));
        assert_unsupported(&custom_warp);
        let sibling_alias = rewrite_main(&base, |xml| replace_once(xml, "</w:body>", &format!("<x:r xmlns:x=\"{WORD_NS}\"><x:rPr/></x:r></w:body>")));
        assert!(super::import(&sibling_alias, &ImportOptions::default()).is_ok());
        let sibling_graphic_alias = rewrite_main(&base, |xml| {
            let sibling = format!("<w:p><w:r><w:drawing><a:graphic xmlns:a=\"{DRAWING_NS}\"><a:graphicData uri=\"{WPS_NS}\"><wps:wsp xmlns:wps=\"{WPS_NS}\"><wps:txbx><w:txbxContent><w:p><x:r xmlns:x=\"{WORD_NS}\"><x:t>ordinary</x:t></x:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></w:drawing></w:r></w:p>");
            replace_once(xml, "</w:body>", &format!("{sibling}</w:body>"));
        });
        let sibling_result = super::import(&sibling_graphic_alias, &ImportOptions::default());
        if let Err(error) = sibling_result { panic!("sibling graphic alias import failed: {error}"); }
        let alias_text = rewrite_main(&base, |xml| {
            replace_once(xml, "<w:t xml:space=\"preserve\">first</w:t>", &format!("<x:t xmlns:x=\"{WORD_NS}\" xml:space=\"preserve\">first</x:t>"));
        });
        assert_preflight_unsupported(&alias_text);
        let rebound_text = rewrite_main(&base, |xml| {
            replace_once(xml, "<w:t xml:space=\"preserve\">first</w:t>", "<w:t xmlns:w=\"urn:wrong\" xml:space=\"preserve\">first</w:t>");
        });
        assert_preflight_unsupported(&rebound_text);
        let alias_size = rewrite_main(&base, |xml| {
            replace_once(xml, "<w:sz w:val=\"72\"/>", &format!("<x:sz xmlns:x=\"{WORD_NS}\" x:val=\"72\"/>"));
        });
        assert_preflight_unsupported(&alias_size);
        let rebound_size = rewrite_main(&base, |xml| replace_once(xml, "<w:sz w:val=\"72\"/>", "<w:sz xmlns:w=\"urn:wrong\" w:val=\"72\"/>"));
        assert_preflight_unsupported(&rebound_size);
        let alias_complex_size = rewrite_main(&base, |xml| {
            replace_once(xml, "<w:szCs w:val=\"72\"/>", &format!("<x:szCs xmlns:x=\"{WORD_NS}\" x:val=\"72\"/>"));
        });
        assert_preflight_unsupported(&alias_complex_size);
        let no_shape = rewrite_main(&authored_docx(crate::model::WordArtWarp::None, false), |xml| {
            replace_once(xml, "</wps:bodyPr>", "<a:prstTxWarp prst=\"textNoShape\"><a:avLst/></a:prstTxWarp></wps:bodyPr>");
        });
        assert!(super::import(&no_shape, &ImportOptions::default()).is_ok());
        let alias_a = rewrite_main(&base, |xml| {
            replace_once(xml, "<a:prstTxWarp prst=", "<x:prstTxWarp xmlns:x=\"http://schemas.openxmlformats.org/drawingml/2006/main\" prst=");
            replace_once(xml, "</a:prstTxWarp>", "</x:prstTxWarp>");
        });
        assert_unsupported(&alias_a);
        let spoof_a = rewrite_main(&base, |xml| replace_once(xml, "<a:prstTxWarp prst=", "<a:prstTxWarp xmlns:a=\"urn:spoof\" prst="));
        assert_unsupported(&spoof_a);
        let alias_w14 = rewrite_main(&base, |xml| {
            replace_once(xml, "<w14:textFill>", "<x:textFill xmlns:x=\"http://schemas.microsoft.com/office/word/2010/wordml\">");
            replace_once(xml, "</w14:textFill>", "</x:textFill>");
        });
        assert_unsupported(&alias_w14);
        let spoof_w14 = rewrite_main(&base, |xml| replace_once(xml, "<w14:textFill>", "<w14:textFill xmlns:w14=\"urn:spoof\">") );
        assert_unsupported(&spoof_w14);
        assert!(matches!(preflight_wordart_namespaces(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p x:bad="1"/></w:document>"#, "word/document.xml", false), Err(ImportError::Malformed(_))));
        assert!(matches!(preflight_wordart_namespaces(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:a="urn:x" xmlns:b="urn:x"><w:p a:x="1" b:x="2"/></w:document>"#, "word/document.xml", false), Err(ImportError::Malformed(_))));
        assert!(matches!(preflight_wordart_namespaces("<!DOCTYPE w:document><w:document/>", "word/document.xml", false), Err(ImportError::Unsupported(_))));
    }

    #[test]
    fn w14_checkbox_content_control_imports_without_wordart() {
        let bytes = with_w14_checkbox(&export(&Document::default(), &Options::default()).bytes);
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("checkbox document rejected: {error}"));
        assert!(imported.doc.blocks.iter().all(|block| !matches!(&block.kind, BlockKind::TextBox(textbox) if textbox.word_art.is_some())));
    }

    #[test]
    fn w14_checkbox_content_control_coexists_with_authored_wordart() {
        let bytes = with_w14_checkbox(&authored_docx(crate::model::WordArtWarp::Wave, false));
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap_or_else(|error| panic!("checkbox WordArt document rejected: {error}"));
        assert!(imported.doc.blocks.iter().any(|block| matches!(&block.kind, BlockKind::TextBox(textbox) if textbox.word_art.is_some())));
    }

    #[test]
    fn wordart_docx_minimum_size_round_trips_through_docxml() {
        assert_wordart_docx_size_round_trips(2, 2. / 1.5);
    }

    #[test]
    fn wordart_docx_maximum_size_round_trips_through_docxml() {
        assert_wordart_docx_size_round_trips(3276, 3276. / 1.5);
    }

    #[test]
    fn word_art_preflight_rejects_before_writing_media() {
        let base = package_with_image(&authored_docx(crate::model::WordArtWarp::Wave, false));
        let valid_root = std::env::temp_dir().join(format!("pureoffice-wordart-valid-{}", uuid::Uuid::new_v4()));
        assert!(!valid_root.exists());
        assert!(super::import(&base, &ImportOptions { library_root: Some(&valid_root), ..Default::default() }).is_ok());
        assert!(valid_root.exists(), "image control was not extracted");
        std::fs::remove_dir_all(&valid_root).unwrap();

        let duplicate_shadow = "<w14:shadow w14:blurRad=\"38100\" w14:dist=\"19050\" w14:dir=\"2700000\" w14:sx=\"100000\" w14:sy=\"100000\" w14:algn=\"ctr\"><w14:srgbClr w14:val=\"000000\"><w14:alpha w14:val=\"40000\"/></w14:srgbClr></w14:shadow>";
        let invalid = rewrite_main(&base, |xml| replace_once(xml, "</w14:shadow>", &format!("</w14:shadow>{duplicate_shadow}")));
        let rejected_root = std::env::temp_dir().join(format!("pureoffice-wordart-rejected-{}", uuid::Uuid::new_v4()));
        assert!(!rejected_root.exists());
        assert!(matches!(super::import(&invalid, &ImportOptions { library_root: Some(&rejected_root), ..Default::default() }), Err(ImportError::Unsupported(_))));
        assert!(!rejected_root.exists(), "rejected document wrote extracted media");
    }

    #[test]
    fn oversized_docx_media_is_rejected_before_asset_extraction_without_source_mutation() {
        let temp = TestDir::new();
        let source_path = temp.0.join("source.docx");
        let valid = package_with_image(&authored_docx(crate::model::WordArtWarp::Wave, false));
        std::fs::write(&source_path, &valid).unwrap();
        let source = std::fs::read(&source_path).unwrap();
        assert_eq!(source, valid);

        let valid_root = temp.0.join("valid-library");
        assert!(super::import(&source, &ImportOptions { library_root: Some(&valid_root), ..Default::default() }).is_ok());
        assert!(valid_root.join("assets").is_dir(), "valid control did not extract media");
        assert_eq!(std::fs::read(&source_path).unwrap(), source);

        let mut oversized = source.clone();
        set_central_uncompressed_size(&mut oversized, b"word/media/image1.png", 64 * 1024 * 1024 + 1);
        std::fs::write(&source_path, &oversized).unwrap();
        let source = std::fs::read(&source_path).unwrap();
        assert_eq!(source, oversized);
        assert!(matches!(
            Package::read(&source),
            Err(pureoffice_opc::Error::Limit { kind, limit, actual })
                if kind == LimitKind::PartBytes && limit == 64 * 1024 * 1024 && actual == 64 * 1024 * 1024 + 1
        ));

        let rejected_root = temp.0.join("rejected-library");
        assert!(!rejected_root.exists());
        assert!(super::import(&source, &ImportOptions { library_root: Some(&rejected_root), ..Default::default() }).is_err());
        assert!(!rejected_root.join("assets").exists(), "rejected document wrote extracted media");
        assert_eq!(std::fs::read(&source_path).unwrap(), source);
    }

    #[test]
    fn revisions_inside_wordart_textboxes_are_rejected() {
        let base = authored_docx(crate::model::WordArtWarp::Wave, false);
        let revised_text = rewrite_main(&base, |xml| {
            edit_wps_textbox(xml, "<w:t xml:space=\"preserve\">first</w:t>", "<w:ins w:id=\"1\"><w:r><w:t>first</w:t></w:r></w:ins>");
        });
        assert_unsupported(&revised_text);
        for token in ["<w:tab/>", "<w:br/>"] {
            let revised = rewrite_main(&base, |xml| {
                edit_wps_textbox(xml, "<w:t xml:space=\"preserve\">first</w:t>", &format!("<w:ins w:id=\"1\"><w:r>{token}</w:r></w:ins>"));
            });
            assert_unsupported(&revised);
        }
    }

    #[test]
    fn revision_preflight_rejects_late_story_before_writing_media_or_mutating_source() {
        let base = package_with_image(&authored_docx(crate::model::WordArtWarp::Wave, false));
        let story = format!(r#"<w:hdr xmlns:w="{WORD_NS}"><w:p><w:r><w:rPr><w:rPrChange w:id="9"><w:rPr/></w:rPrChange></w:rPr><w:t>old</w:t></w:r></w:p></w:hdr>"#);
        let bytes = package_with_story_part(&base, "header", "word/header1.xml", &story);
        let original = bytes.clone();
        let library_root = std::env::temp_dir().join(format!("pureoffice-revision-rejected-{}", uuid::Uuid::new_v4()));
        assert!(!library_root.exists());
        let result = super::import(&bytes, &ImportOptions { library_root: Some(&library_root), ..Default::default() });
        assert!(matches!(result, Err(ImportError::Unsupported(_))));
        let wrote = library_root.exists();
        if wrote { let _ = std::fs::remove_dir_all(&library_root); }
        assert!(!wrote, "revision rejection wrote extracted media");
        assert_eq!(bytes, original);
    }

    #[test]
    fn wordart_in_consumed_nonmain_parts_is_rejected_before_media_extraction() {
        let effect = r#"<w14:textFill><w14:solidFill><w14:srgbClr w14:val="1848A0"/></w14:solidFill></w14:textFill>"#;
        let run = format!("<w:r><w:rPr>{effect}</w:rPr><w:t>outside</w:t></w:r>");
        let paragraph = format!("<w:p>{run}</w:p>");
        let base = package_with_image(&authored_docx(crate::model::WordArtWarp::Wave, false));
        let stories = vec![
            ("styles", "word/styles.xml", "styles", format!(r#"<w:styles xmlns:w="{WORD_NS}" xmlns:w14="{W14_NS}"><w:style w:type="paragraph" w:styleId="Normal"><w:rPr>{effect}</w:rPr></w:style></w:styles>"#)),
            ("comments", "word/comments.xml", "comments", format!(r#"<w:comments xmlns:w="{WORD_NS}" xmlns:w14="{W14_NS}"><w:comment w:id="1">{paragraph}</w:comment></w:comments>"#)),
            ("footnotes", "word/footnotes.xml", "footnotes", format!(r#"<w:footnotes xmlns:w="{WORD_NS}" xmlns:w14="{W14_NS}"><w:footnote w:id="1">{paragraph}</w:footnote></w:footnotes>"#)),
            ("endnotes", "word/endnotes.xml", "endnotes", format!(r#"<w:endnotes xmlns:w="{WORD_NS}" xmlns:w14="{W14_NS}"><w:endnote w:id="1">{paragraph}</w:endnote></w:endnotes>"#)),
            ("header", "word/header1.xml", "header1", format!(r#"<w:hdr xmlns:w="{WORD_NS}" xmlns:w14="{W14_NS}">{paragraph}</w:hdr>"#)),
            ("footer", "word/footer1.xml", "footer1", format!(r#"<w:ftr xmlns:w="{WORD_NS}" xmlns:w14="{W14_NS}">{paragraph}</w:ftr>"#)),
            ("header", "pureoffice1/word/header1.xml", "header-relocated", format!(r#"<w:hdr xmlns:w="{WORD_NS}" xmlns:w14="{W14_NS}">{paragraph}</w:hdr>"#)),
            ("footer", "pureoffice1/word/footer1.xml", "footer-relocated", format!(r#"<w:ftr xmlns:w="{WORD_NS}" xmlns:w14="{W14_NS}">{paragraph}</w:ftr>"#)),
        ];
        for (kind, target, root_name, xml) in stories {
            let bytes = package_with_story_part(&base, kind, target, &xml);
            let library_root = std::env::temp_dir().join(format!("pureoffice-wordart-nonmain-{root_name}-{}", uuid::Uuid::new_v4()));
            assert!(!library_root.exists());
            let result = super::import(&bytes, &ImportOptions { library_root: Some(&library_root), ..Default::default() });
            match result {
                Err(ImportError::Unsupported(reason)) => {
                    assert!(reason.contains(target) && reason.contains("WordArt"), "{reason}");
                    assert!(!reason.contains("损坏"), "{reason}");
                }
                Err(error) => panic!("expected Unsupported for {target}, got {error}"),
                Ok(_) => panic!("WordArt in {target} was silently imported"),
            }
            assert!(!library_root.exists(), "media was extracted before rejecting {target}");
        }
    }

    #[test]
    fn wordart_ordinary_document_and_textbox_controls_import() {
        let ordinary = Document { blocks: vec![Block::text("ordinary text"), Block::new(BlockKind::TextBox(TextBox::default()), RichText::plain("plain box"))], ..Default::default() };
        let bytes = crate::docx::export(&ordinary, &Options::default()).bytes;
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        assert!(imported.doc.blocks.iter().any(|block| block.text.plain_text() == "ordinary text"));
        let textbox = imported.doc.blocks.iter().find_map(|block| match &block.kind {
            BlockKind::TextBox(textbox) => Some(textbox),
            _ => None,
        }).unwrap();
        assert!(textbox.word_art.is_none());
        assert!(textbox.fill.is_none());
        assert_eq!(textbox.stroke, Some(crate::model::ColorName("000000".into())));
    }

    #[test]
    fn wps_no_fill_overrides_vml_fallback_fill() {
        let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(TextBox::default()), RichText::plain("plain box"))], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let bytes = rewrite_main(&bytes, |xml| replace_once(xml, "<v:shape id=\"tb1\"", "<v:shape id=\"tb1\" fillcolor=\"#FF00FF\""));
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
        assert!(textbox.fill.is_none());
        assert_eq!(textbox.stroke, Some(crate::model::ColorName("000000".into())));
    }

    #[test]
    fn wps_alias_solid_fill_imports_without_vml_fallback() {
        let textbox = TextBox { fill: Some(ColorName("12AB34".into())), stroke: Some(ColorName("112233".into())), stroke_w: 1., ..Default::default() };
        let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(textbox), RichText::plain("plain box"))], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let bytes = rewrite_main(&bytes, |xml| {
            alias_wps_shape_properties(xml);
            replace_once(xml, " fillcolor=\"#12AB34\"", "");
        });
        let package = Package::read(&bytes).unwrap();
        let xml = package.text(&package.main_part().unwrap()).unwrap();
        assert!(xml.contains("<wps1:spPr>"));
        assert!(xml.contains(&format!("xmlns:wps1=\"{WPS_NS}\"")));
        assert!(!xml.contains("fillcolor="));
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
        assert_eq!(textbox.fill, Some(ColorName("12AB34".into())));
        assert_eq!(textbox.stroke, Some(ColorName("112233".into())));
        let round_trip = export(&imported.doc, &Options::default()).bytes;
        let reopened = super::import(&round_trip, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox) = &reopened.doc.blocks[0].kind else { panic!("round-trip textbox missing") };
        assert_eq!(textbox.fill, Some(ColorName("12AB34".into())));
        assert_eq!(textbox.stroke, Some(ColorName("112233".into())));
    }

    #[test]
    fn wps_alias_no_fill_overrides_vml_and_keeps_line_stroke() {
        let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(TextBox::default()), RichText::plain("plain box"))], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let bytes = rewrite_main(&bytes, |xml| {
            alias_wps_shape_properties(xml);
            replace_once(xml, "<v:shape id=\"tb1\"", "<v:shape id=\"tb1\" fillcolor=\"#FF00FF\"");
        });
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
        assert!(textbox.fill.is_none());
        assert_eq!(textbox.stroke, Some(ColorName("000000".into())));
        let round_trip = export(&imported.doc, &Options::default()).bytes;
        let reopened = super::import(&round_trip, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox) = &reopened.doc.blocks[0].kind else { panic!("round-trip textbox missing") };
        assert!(textbox.fill.is_none());
        assert_eq!(textbox.stroke, Some(ColorName("000000".into())));
    }

    #[test]
    fn wrong_wps_alias_does_not_override_vml_fallback() {
        let textbox = TextBox { fill: Some(ColorName("12AB34".into())), stroke: Some(ColorName("112233".into())), stroke_w: 1., ..Default::default() };
        let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(textbox), RichText::plain("plain box"))], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let bytes = rewrite_main(&bytes, |xml| {
            replace_once(xml, "<wps:spPr>", "<wps1:spPr xmlns:wps1=\"urn:spoof\">");
            replace_once(xml, "</wps:spPr>", "</wps1:spPr>");
            replace_once(xml, "fillcolor=\"#12AB34\"", "fillcolor=\"#FF00FF\"");
        });
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
        assert_eq!(textbox.fill, Some(ColorName("FF00FF".into())));
        assert_eq!(textbox.stroke, Some(ColorName("112233".into())));
    }

    #[test]
    fn wps_solid_fill_overrides_vml_and_line_fills() {
        let textbox = TextBox { fill: Some(ColorName("12AB34".into())), stroke: Some(ColorName("112233".into())), stroke_w: 1., ..Default::default() };
        let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(textbox), RichText::plain("filled box"))], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let bytes = rewrite_main(&bytes, |xml| replace_once(xml, "fillcolor=\"#12AB34\"", "fillcolor=\"#FF00FF\""));
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
        assert_eq!(textbox.fill, Some(ColorName("12AB34".into())));
        assert_eq!(textbox.stroke, Some(ColorName("112233".into())));
    }

    #[test]
    fn scoped_drawing_default_namespace_fill_and_line_round_trip_after_rebind() {
        let textbox = TextBox { fill: Some(ColorName("12AB34".into())), stroke: Some(ColorName("112233".into())), stroke_w: 1., ..Default::default() };
        let doc = Document { blocks: vec![Block::new(BlockKind::TextBox(textbox), RichText::plain("plain box"))], ..Default::default() };
        let bytes = export(&doc, &Options::default()).bytes;
        let bytes = rewrite_main(&bytes, |xml| {
            replace_once(xml, "fillcolor=\"#12AB34\"", "fillcolor=\"#FF00FF\"");
            default_drawing_shape_properties(xml);
        });
        let package = Package::read(&bytes).unwrap();
        let xml = package.text(&package.main_part().unwrap()).unwrap();
        assert!(xml.contains(&format!("<wps:spPr xmlns=\"{DRAWING_NS}\">")));
        assert!(xml.contains("<ext xmlns=\"urn:spoof\"><ln w=\"999999\">"));
        let imported = super::import(&bytes, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox) = &imported.doc.blocks[0].kind else { panic!("textbox missing") };
        assert_eq!(textbox.fill, Some(ColorName("12AB34".into())));
        assert_eq!(textbox.stroke, Some(ColorName("112233".into())));
        assert_eq!(textbox.stroke_w, 1.);
        let round_trip = export(&imported.doc, &Options::default()).bytes;
        let reopened = super::import(&round_trip, &ImportOptions::default()).unwrap();
        let BlockKind::TextBox(textbox) = &reopened.doc.blocks[0].kind else { panic!("round-trip textbox missing") };
        assert_eq!(textbox.fill, Some(ColorName("12AB34".into())));
        assert_eq!(textbox.stroke, Some(ColorName("112233".into())));
        assert_eq!(textbox.stroke_w, 1.);
    }
}

#[cfg(test)]
mod caption_attachment_tests {
    use super::*;

    fn png() -> Vec<u8> {
        let mut out = std::io::Cursor::new(vec![]);
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([40, 90, 200, 255]))).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn picture(caption: Option<&str>) -> Block {
        let src = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png()));
        Block::new(BlockKind::Image { src_kind: "src".into(), src, width: Some(20.), height: Some(20.), caption: caption.map(Into::into), crop: None, wrap: None }, RichText::default())
    }

    fn code(caption: Option<&str>) -> Block {
        Block::new(BlockKind::Code { lang: String::new(), caption: caption.map(Into::into), wrap: false }, RichText::plain("cargo build"))
    }

    fn table() -> Block {
        crate::legacy::table_block(vec![vec!["甲".into(), "乙".into()]])
    }

    fn export(blocks: Vec<Block>) -> Vec<u8> {
        let out = crate::docx::export(&Document { blocks, ..Default::default() }, &crate::docx::Options::default());
        assert_eq!(out.missing, 0, "{:?}", out.warnings);
        out.bytes
    }

    /// Rewrites the main part, e.g. to make an export look like an older or external file.
    fn patch(bytes: &[u8], f: impl Fn(String) -> String) -> Vec<u8> {
        let mut package = pureoffice_opc::Package::read(bytes).unwrap();
        let main = package.main_part().unwrap();
        let xml = f(package.text(&main).unwrap());
        package.put(&main, xml.into_bytes(), None);
        package.write()
    }

    /// (kind, caption) per block, empty text blocks dropped.
    fn shape(bytes: &[u8]) -> Vec<(&'static str, Option<String>)> {
        let doc = import(bytes, &ImportOptions::default()).unwrap().doc;
        doc.blocks.iter().filter_map(|b| match &b.kind {
            BlockKind::Image { caption, .. } => Some(("image", caption.clone())),
            BlockKind::Code { caption, .. } => Some(("code", caption.clone())),
            BlockKind::Table(_) => Some(("table", None)),
            BlockKind::Text if !b.text.text.trim().is_empty() => Some(("text", Some(b.text.text.clone()))),
            _ => None,
        }).collect()
    }

    #[test]
    fn code_caption_after_uncaptioned_image_stays_with_the_code() {
        let bytes = export(vec![picture(None), code(Some("安装命令"))]);
        assert_eq!(shape(&bytes), vec![("image", None), ("code", Some("安装命令".into()))]);
    }

    #[test]
    fn image_caption_round_trips_before_code_and_tables() {
        let bytes = export(vec![picture(Some("图 1：总览")), code(None)]);
        assert_eq!(shape(&bytes), vec![("image", Some("图 1：总览".into())), ("code", None)]);
        let bytes = export(vec![picture(Some("图 1：总览")), table()]);
        assert_eq!(shape(&bytes), vec![("image", Some("图 1：总览".into())), ("table", None)]);
        let bytes = export(vec![picture(Some("图 1：总览")), code(Some("安装命令"))]);
        assert_eq!(shape(&bytes), vec![("image", Some("图 1：总览".into())), ("code", Some("安装命令".into()))]);
    }

    #[test]
    fn external_table_caption_after_uncaptioned_image_is_not_taken_by_the_image() {
        let bytes = export(vec![picture(None), Block::text("表 1：数据"), table()]);
        let bytes = patch(&bytes, |xml| {
            let at = xml.find("表 1：数据").unwrap();
            let p = xml[..at].rfind("<w:p>").unwrap() + "<w:p>".len();
            format!("{}<w:pPr><w:pStyle w:val=\"Caption\"/></w:pPr>{}", &xml[..p], &xml[p..])
        });
        assert_eq!(shape(&bytes), vec![("image", None), ("text", Some("表 1：数据".into())), ("table", None)]);
    }

    #[test]
    fn caption_below_image_without_keep_next_still_attaches() {
        // Older exports and external files have no keepNext on the picture paragraph.
        let bytes = patch(&export(vec![picture(Some("图 2")), Block::text("正文")]), |xml| xml.replace("<w:keepNext/>", ""));
        assert_eq!(shape(&bytes), vec![("image", Some("图 2".into())), ("text", Some("正文".into()))]);
    }
}
