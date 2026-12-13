//! Writer mail merge: visible `«字段»` placeholders, recipient tables and
//! non-destructive document substitution. The engine only produces documents;
//! delivery (print/e-mail) is the caller's job.

use crate::model::{Block, BlockKind, Document, RichText, SectionBreak, each_text, each_text_mut};
use crate::page::PageSetup;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::ops::Range;

/// Word-style visible delimiters of a merge field.
pub const OPEN: char = '«';
pub const CLOSE: char = '»';

/// A recipient table: one header row plus normalized data rows.
#[derive(Clone, Debug, PartialEq)]
pub struct RecipientList {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MergeError {
    EmptySource,
    EmptyHeader(usize),
    DuplicateHeader(String),
    RowTooWide { row: usize, width: usize },
    NoRecipients,
    NoSuchRecord(usize),
    MissingFields(Vec<String>),
    InvalidFieldName(String),
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MergeError::EmptySource => write!(f, "recipient source has no header row"),
            MergeError::EmptyHeader(col) => write!(f, "recipient source column {} has an empty header", col + 1),
            MergeError::DuplicateHeader(name) => write!(f, "recipient source has duplicate field «{name}»"),
            MergeError::RowTooWide { row, width } => write!(f, "recipient row {} has {width} values, more than the header", row + 1),
            MergeError::NoRecipients => write!(f, "recipient source has no recipient rows"),
            MergeError::NoSuchRecord(ix) => write!(f, "recipient record {} does not exist", ix + 1),
            MergeError::MissingFields(fields) => write!(f, "merge fields missing from recipient source: {}", fields.join(", ")),
            MergeError::InvalidFieldName(name) => write!(f, "invalid merge field name «{name}»"),
        }
    }
}

impl std::error::Error for MergeError {}

impl RecipientList {
    /// Normalize spreadsheet/csv rows. The first non-empty row is the header;
    /// wholly empty recipient rows are ignored, short rows are padded.
    pub fn from_rows(rows: Vec<Vec<String>>) -> Result<Self, MergeError> {
        let Some((header_ix, header)) = rows.iter().enumerate().find(|(_, row)| row.iter().any(|v| !v.trim().is_empty())).map(|(i, r)| (i, r.clone())) else {
            return Err(MergeError::EmptySource);
        };
        let width = header.len();
        if width == 0 { return Err(MergeError::EmptySource); }
        let mut headers = Vec::with_capacity(width);
        let mut seen = HashSet::new();
        for (ix, name) in header.into_iter().enumerate() {
            let name = name.trim().to_string();
            if name.is_empty() { return Err(MergeError::EmptyHeader(ix)); }
            if !valid_field_name(&name) { return Err(MergeError::InvalidFieldName(name)); }
            if !seen.insert(name.clone()) { return Err(MergeError::DuplicateHeader(name)); }
            headers.push(name);
        }
        let mut out = vec![];
        for (ix, row) in rows.into_iter().skip(header_ix + 1).enumerate() {
            if row.iter().all(|v| v.trim().is_empty()) { continue; }
            if row.len() > width { return Err(MergeError::RowTooWide { row: header_ix + 1 + ix, width: row.len() }); }
            let mut row: Vec<String> = row.into_iter().map(|v| v.trim().to_string()).collect();
            row.resize(width, String::new());
            out.push(row);
        }
        if out.is_empty() { return Err(MergeError::NoRecipients); }
        Ok(RecipientList { headers, rows: out })
    }

    pub fn len(&self) -> usize { self.rows.len() }
    pub fn is_empty(&self) -> bool { self.rows.is_empty() }

    pub fn record(&self, ix: usize) -> Result<BTreeMap<String, String>, MergeError> {
        let row = self.rows.get(ix).ok_or(MergeError::NoSuchRecord(ix))?;
        Ok(self.headers.iter().cloned().zip(row.iter().cloned()).collect())
    }
}

/// Field names come from recipient headers: non-empty, no delimiters or
/// control whitespace, and not padded with spaces. Interior spaces are fine.
pub fn valid_field_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && name.chars().count() <= 255
        && !name.chars().any(|c| matches!(c, OPEN | CLOSE | '\r' | '\n' | '\t' | '"'))
}

/// The visible placeholder inserted into the template.
pub fn display(name: &str) -> String {
    format!("{OPEN}{name}{CLOSE}")
}

/// `(byte range, field name)` pairs in a string. Nested or empty delimiters
/// are ordinary text.
pub fn field_ranges(text: &str) -> Vec<(Range<usize>, String)> {
    let mut out = vec![];
    let mut at = 0;
    while let Some(rel) = text[at..].find(OPEN) {
        let start = at + rel;
        let inner_start = start + OPEN.len_utf8();
        let Some(close_rel) = text[inner_start..].find(CLOSE) else { break };
        let end = inner_start + close_rel;
        let name = &text[inner_start..end];
        let token_end = end + CLOSE.len_utf8();
        if valid_field_name(name) {
            out.push((start..token_end, name.to_string()));
        }
        at = token_end;
    }
    out
}

/// Parse a Word `MERGEFIELD` instruction (`MERGEFIELD Name` or
/// `MERGEFIELD "Name with spaces"`; formatting switches are ignored).
pub fn parse_word_instruction(instr: &str) -> Option<String> {
    let s = instr.trim();
    let mut end = 0;
    for (ix, ch) in s.char_indices() {
        if ch.is_whitespace() { break; }
        end = ix + ch.len_utf8();
    }
    if end == 0 || !s[..end].eq_ignore_ascii_case("MERGEFIELD") { return None; }
    let rest = s[end..].trim_start();
    if rest.is_empty() { return None; }
    let name = if let Some(rest) = rest.strip_prefix('"') {
        let end = rest.find('"')?;
        &rest[..end]
    } else {
        rest.split_whitespace().next()?
    };
    valid_field_name(name).then(|| name.to_string())
}

/// The instruction Word expects in `w:instr`/`w:instrText`.
pub fn word_instruction(name: &str) -> String {
    if name.chars().any(char::is_whitespace) {
        format!("MERGEFIELD \"{name}\"")
    } else {
        format!("MERGEFIELD {name}")
    }
}

fn substitute_plain(text: &str, record: &BTreeMap<String, String>) -> String {
    let mut out = text.to_string();
    for (range, name) in field_ranges(text).into_iter().rev() {
        if let Some(value) = record.get(&name) {
            out.replace_range(range, value);
        }
    }
    out
}

fn substitute_rich(text: &mut RichText, record: &BTreeMap<String, String>) {
    let ranges = field_ranges(&text.text);
    for (range, name) in ranges.into_iter().rev() {
        let Some(value) = record.get(&name) else { continue };
        let marks = text.marks_at(range.start + OPEN.len_utf8());
        let mut replacement = RichText::default();
        replacement.push(value, marks);
        text.replace(range, &replacement);
    }
}

fn substitute_setup_in_place(setup: &mut PageSetup, record: &BTreeMap<String, String>) {
    for story in [
        &mut setup.header,
        &mut setup.header_even,
        &mut setup.footer,
        &mut setup.footer_even,
    ].into_iter().chain(setup.header_first.iter_mut()).chain(setup.footer_first.iter_mut()) {
        for image in &mut story.images {
            let mut shift = 0isize;
            for (range, name) in field_ranges(&story.text) {
                if range.start >= image.offset { break; }
                if let Some(value) = record.get(&name) {
                    shift += value.len() as isize - (range.end - range.start) as isize;
                }
            }
            image.offset = image.offset.saturating_add_signed(shift).min(story.text.len());
        }
        story.text = substitute_plain(&story.text, record);
        for image in &mut story.images { image.offset = image.offset.min(story.text.len()); }
    }
}

fn substitute_section_setups(blocks: &mut [Block], record: &BTreeMap<String, String>) {
    for block in blocks {
        if let BlockKind::Section { setup, .. } = &mut block.kind {
            substitute_setup_in_place(setup, record);
        }
        substitute_section_setups(&mut block.children, record);
        if let BlockKind::Table(table) = &mut block.kind {
            for row in &mut table.rows {
                for cell in row {
                    substitute_section_setups(&mut cell.blocks, record);
                }
            }
        }
    }
}

fn section_setup_fields(blocks: &[Block], out: &mut BTreeSet<String>) {
    for block in blocks {
        if let BlockKind::Section { setup, .. } = &block.kind {
            for name in page_setup_fields(setup) { out.insert(name); }
        }
        section_setup_fields(&block.children, out);
        if let BlockKind::Table(table) = &block.kind {
            for row in &table.rows {
                for cell in row {
                    section_setup_fields(&cell.blocks, out);
                }
            }
        }
    }
}

/// All merge-field names in the document body/title, sorted and deduplicated.
pub fn document_fields(doc: &Document) -> Vec<String> {
    let mut out = BTreeSet::new();
    for (_, name) in field_ranges(&doc.title.text) { out.insert(name); }
    each_text(&doc.blocks, &mut |text| {
        for (_, name) in field_ranges(&text.text) { out.insert(name); }
    });
    section_setup_fields(&doc.blocks, &mut out);
    out.into_iter().collect()
}

/// Merge-field names used in page headers/footers, sorted and deduplicated.
pub fn page_setup_fields(setup: &PageSetup) -> Vec<String> {
    let mut out = BTreeSet::new();
    for story in [
        &setup.header,
        &setup.header_even,
        &setup.footer,
        &setup.footer_even,
    ].into_iter().chain(setup.header_first.iter()).chain(setup.footer_first.iter()) {
        for (_, name) in field_ranges(&story.text) { out.insert(name); }
    }
    out.into_iter().collect()
}

fn missing_names(fields: Vec<String>, recipients: &RecipientList) -> Vec<String> {
    let headers: HashSet<_> = recipients.headers.iter().collect();
    fields.into_iter().filter(|name| !headers.contains(name)).collect()
}

/// Merge fields with no column in `recipients`.
pub fn missing_fields(doc: &Document, recipients: &RecipientList) -> Vec<String> {
    missing_names(document_fields(doc), recipients)
}

/// Header/footer merge fields with no column in `recipients`.
pub fn missing_page_setup_fields(setup: &PageSetup, recipients: &RecipientList) -> Vec<String> {
    missing_names(page_setup_fields(setup), recipients)
}

/// Substitute one record into a clone of `doc`; the template is unchanged.
pub fn merge_document(doc: &Document, recipients: &RecipientList, ix: usize) -> Result<Document, MergeError> {
    let record = recipients.record(ix)?;
    let missing = missing_fields(doc, recipients);
    if !missing.is_empty() { return Err(MergeError::MissingFields(missing)); }
    let mut out = doc.clone();
    substitute_rich(&mut out.title, &record);
    each_text_mut(&mut out.blocks, &mut |text| substitute_rich(text, &record));
    substitute_section_setups(&mut out.blocks, &record);
    Ok(out)
}

/// Substitute the same record in page header/footer text. Image offsets are
/// shifted with the replacement so anchored pictures stay at their text position.
pub fn merge_page_setup(setup: &PageSetup, recipients: &RecipientList, ix: usize) -> Result<PageSetup, MergeError> {
    let record = recipients.record(ix)?;
    let missing = missing_page_setup_fields(setup, recipients);
    if !missing.is_empty() { return Err(MergeError::MissingFields(missing)); }
    let mut out = setup.clone();
    substitute_setup_in_place(&mut out, &record);
    Ok(out)
}

/// Every recipient as its own merged document.
pub fn merge_all(doc: &Document, recipients: &RecipientList) -> Result<Vec<Document>, MergeError> {
    (0..recipients.len()).map(|ix| merge_document(doc, recipients, ix)).collect()
}

fn fresh_ids(blocks: &mut [Block]) {
    for block in blocks {
        *block = block.fresh_ids();
    }
}

fn remap_comments(doc: &mut Document, record: usize) {
    if doc.comments.is_empty() { return; }
    let suffix = format!("-merge-{record}");
    let mut renamed = HashMap::new();
    for comment in &mut doc.comments {
        let old = comment.id.clone();
        comment.id.push_str(&suffix);
        renamed.insert(old, comment.id.clone());
    }
    each_text_mut(&mut doc.blocks, &mut |text| {
        for run in &mut text.runs {
            if let Some(id) = &mut run.marks.comment
                && let Some(new) = renamed.get(id)
            {
                *id = new.clone();
            }
        }
    });
    for run in &mut doc.title.runs {
        if let Some(id) = &mut run.marks.comment
            && let Some(new) = renamed.get(id)
        {
            *id = new.clone();
        }
    }
}

/// One output document holding every recipient, separated by page breaks.
pub fn merge_combined(doc: &Document, recipients: &RecipientList) -> Result<Document, MergeError> {
    let docs = merge_all(doc, recipients)?;
    let mut iter = docs.into_iter();
    let Some(mut out) = iter.next() else { return Err(MergeError::NoRecipients) };
    for (ix, mut next) in iter.enumerate() {
        out.blocks.push(Block::new(BlockKind::PageBreak, RichText::default()));
        fresh_ids(&mut next.blocks);
        remap_comments(&mut next, ix + 1);
        out.comments.extend(next.comments);
        out.blocks.extend(next.blocks);
    }
    Ok(out)
}

/// One output document holding every recipient as its own next-page section.
/// Unlike [`merge_combined`], headers and footers can differ per recipient:
/// each record's closing section carries that record's merged page setup, and
/// the returned setup is the final record's setup for the document-level
/// section.
pub fn merge_combined_sections(doc: &Document, recipients: &RecipientList, setup: &PageSetup) -> Result<(Document, PageSetup), MergeError> {
    if recipients.is_empty() { return Err(MergeError::NoRecipients); }
    let docs = merge_all(doc, recipients)?;
    let last = recipients.len() - 1;
    let mut iter = docs.into_iter().enumerate();
    let Some((_, mut out)) = iter.next() else { return Err(MergeError::NoRecipients) };
    for (ix, mut next) in iter {
        let mut section_setup = merge_page_setup(setup, recipients, ix - 1)?;
        section_setup.section_start = SectionBreak::NextPage;
        out.blocks.push(Block::new(BlockKind::Section { setup: Box::new(section_setup), raw: String::new(), source_hf_refs: None }, RichText::default()));
        fresh_ids(&mut next.blocks);
        remap_comments(&mut next, ix);
        out.comments.extend(next.comments);
        out.blocks.extend(next.blocks);
    }
    let mut final_setup = merge_page_setup(setup, recipients, last)?;
    final_setup.section_start = SectionBreak::NextPage;
    Ok((out, final_setup))
}

/// A plain-text preview for dialogs: not layout, just the final text content.
pub fn preview_text(doc: &Document, recipients: &RecipientList, ix: usize) -> Result<String, MergeError> {
    merge_document(doc, recipients, ix).map(|doc| doc.plain_text())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Marks;

    fn recipients() -> RecipientList {
        RecipientList::from_rows(vec![
            vec!["姓名".into(), "邮箱".into()],
            vec!["张三".into(), "zhang@example.com".into()],
            vec!["李四".into(), "li@example.com".into()],
        ]).unwrap()
    }

    #[test]
    fn parse_csv_like_rows_and_validate_headers() {
        let list = recipients();
        assert_eq!(list.len(), 2);
        assert_eq!(list.record(0).unwrap()["姓名"], "张三");
        assert!(matches!(RecipientList::from_rows(vec![vec!["a".into(), "".into()], vec!["x".into(), "y".into()]]), Err(MergeError::EmptyHeader(1))));
        assert!(matches!(RecipientList::from_rows(vec![vec!["a".into(), "a".into()], vec!["x".into(), "y".into()]]), Err(MergeError::DuplicateHeader(_))));
        assert!(matches!(RecipientList::from_rows(vec![vec!["a".into()], vec!["x".into(), "y".into()]]), Err(MergeError::RowTooWide { .. })));
    }

    #[test]
    fn fields_scan_and_merge_preserves_marks() {
        let mut text = RichText::plain("亲爱的");
        text.push("«姓名»", Marks { bold: true, ..Default::default() });
        text.push("，您好", Marks::default());
        let mut doc = Document::default();
        doc.blocks = vec![Block::new(BlockKind::Text, text)];
        assert_eq!(document_fields(&doc), vec!["姓名"]);
        let merged = merge_document(&doc, &recipients(), 0).unwrap();
        assert_eq!(merged.blocks[0].text.text, "亲爱的张三，您好");
        assert!(merged.blocks[0].text.spans().any(|(r, m)| m.bold && &merged.blocks[0].text.text[r] == "张三"));
        assert_eq!(doc.blocks[0].text.text, "亲爱的«姓名»，您好");
    }

    #[test]
    fn missing_fields_fail_before_substitution() {
        let mut doc = Document::default();
        doc.blocks = vec![Block::text("«姓名» «电话»")];
        assert!(matches!(merge_document(&doc, &recipients(), 0), Err(MergeError::MissingFields(fields)) if fields == vec!["电话"]));
    }

    #[test]
    fn section_header_footer_fields_scan_and_merge() {
        let mut setup = PageSetup::default();
        setup.header.text = "寄给 «姓名»".into();
        let mut doc = Document::default();
        doc.blocks = vec![
            Block::text("第一节"),
            Block::new(BlockKind::Section { setup: Box::new(setup), raw: String::new(), source_hf_refs: None }, RichText::default()),
        ];
        assert_eq!(document_fields(&doc), vec!["姓名"]);
        let merged = merge_document(&doc, &recipients(), 1).unwrap();
        let BlockKind::Section { setup, .. } = &merged.blocks[1].kind else { panic!("section") };
        assert_eq!(setup.header.text, "寄给 李四");
        let mut missing = Document::default();
        missing.blocks = vec![doc.blocks[1].clone()];
        assert!(matches!(merge_document(&missing, &RecipientList::from_rows(vec![vec!["邮箱".into()], vec!["x".into()]]).unwrap(), 0), Err(MergeError::MissingFields(fields)) if fields == vec!["姓名"]));
    }

    #[test]
    fn combined_output_separates_records_and_refreshes_block_ids() {
        let mut doc = Document::default();
        doc.blocks = vec![Block::text("«姓名»")];
        let combined = merge_combined(&doc, &recipients()).unwrap();
        assert_eq!(combined.blocks.len(), 3);
        assert_eq!(combined.blocks[0].text.text, "张三");
        assert!(matches!(combined.blocks[1].kind, BlockKind::PageBreak));
        assert_eq!(combined.blocks[2].text.text, "李四");
        assert_ne!(combined.blocks[0].id, combined.blocks[2].id);
    }

    #[test]
    fn combined_sections_carry_each_record_page_setup() {
        let mut page = PageSetup::default();
        page.header.text = "寄给 «姓名»".into();
        let mut doc = Document::default();
        doc.blocks = vec![Block::text("«姓名»")];
        let (combined, final_page) = merge_combined_sections(&doc, &recipients(), &page).unwrap();
        assert!(!combined.blocks.iter().any(|b| matches!(b.kind, BlockKind::PageBreak)));
        let sections = combined.blocks.iter().filter_map(|b| match &b.kind { BlockKind::Section { setup, .. } => Some(setup.header.text.as_str()), _ => None }).collect::<Vec<_>>();
        assert_eq!(sections, vec!["寄给 张三"]);
        assert_eq!(final_page.header.text, "寄给 李四");
        assert_eq!(combined.blocks.last().unwrap().text.text, "李四");
    }

    #[test]
    fn docx_combined_sections_keep_per_record_stories_when_preserving_source() {
        let mut page = PageSetup::default();
        page.footer.text = "寄给 «姓名»".into();
        let mut doc = Document::default();
        doc.blocks = vec![Block::text("亲爱的«姓名»")];
        let template = crate::docx::export(&doc, &crate::docx::Options { page: Some(&page), ..Default::default() }).bytes;
        let source = pureoffice_opc::Package::read(&template).unwrap();
        let (combined, final_page) = merge_combined_sections(&doc, &recipients(), &page).unwrap();
        let out = crate::docx::export_preserving(&combined, &crate::docx::Options { page: Some(&final_page), ..Default::default() }, Some(&source), pureoffice_opc::FileKind::Docx).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&out.bytes)).unwrap();
        let mut stories = String::new();
        for index in 0..zip.len() {
            let mut file = zip.by_index(index).unwrap();
            if file.name().is_ok_and(|name| name.contains("header") || name.contains("footer")) {
                std::io::Read::read_to_string(&mut file, &mut stories).unwrap();
            }
        }
        assert!(stories.contains("寄给 张三"), "{stories}");
        assert!(stories.contains("寄给 李四"), "{stories}");
        let imported = crate::docx::import(&out.bytes, &crate::docx::ImportOptions::default()).unwrap();
        let sections = imported.doc.blocks.iter().filter_map(|b| match &b.kind { BlockKind::Section { setup, .. } => Some(setup.footer.text.as_str()), _ => None }).collect::<Vec<_>>();
        assert_eq!(sections, vec!["寄给 张三"]);
        assert_eq!(imported.page.footer.text, "寄给 李四");
    }

    #[test]
    fn word_instructions_parse_plain_and_quoted_names() {
        assert_eq!(parse_word_instruction(" MERGEFIELD 姓名 \\* MERGEFORMAT "), Some("姓名".into()));
        assert_eq!(parse_word_instruction("mergefield \"First Name\" \\* MERGEFORMAT"), Some("First Name".into()));
        assert_eq!(parse_word_instruction("PAGE"), None);
        assert_eq!(word_instruction("First Name"), "MERGEFIELD \"First Name\"");
    }

    #[test]
    fn docx_round_trips_visible_tokens_as_real_mergefields() {
        let mut doc = Document::default();
        doc.blocks = vec![Block::text("亲爱的«姓名» / «First Name»，您好")];
        let bytes = crate::docx::export(&doc, &crate::docx::Options::default()).bytes;
        let xml = {
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
            let mut xml = String::new();
            std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").unwrap(), &mut xml).unwrap();
            xml
        };
        assert!(xml.contains("MERGEFIELD 姓名"), "{xml}");
        assert!(xml.contains("MERGEFIELD &quot;First Name&quot;") || xml.contains("MERGEFIELD \"First Name\""), "{xml}");
        assert_eq!(xml.matches("<w:instrText").count(), 2, "{xml}");
        let imported = crate::docx::import(&bytes, &crate::docx::ImportOptions::default()).unwrap();
        assert_eq!(imported.doc.blocks[0].text.text, "亲爱的«姓名» / «First Name»，您好");
    }

    #[test]
    fn docx_mergefield_keeps_cached_character_formatting() {
        let mut text = RichText::plain("亲爱的");
        text.push("«姓名»", Marks { bold: true, color_hex: Some(0xff0000), ..Default::default() });
        let mut doc = Document::default();
        doc.blocks = vec![Block::new(BlockKind::Text, text)];
        let bytes = crate::docx::export(&doc, &crate::docx::Options::default()).bytes;
        let imported = crate::docx::import(&bytes, &crate::docx::ImportOptions::default()).unwrap();
        let token = imported.doc.blocks[0].text.spans().find(|(r, _)| &imported.doc.blocks[0].text.text[r.clone()] == "«姓名»");
        assert!(token.is_some_and(|(_, marks)| marks.bold && marks.color_hex == Some(0xff0000)), "{:?}", imported.doc.blocks[0].text.runs);
    }
}
