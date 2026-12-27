#![allow(clippy::unwrap_used)]

mod _rels;
mod conditional_formatting;
mod doc_props;
mod dxfs_styles;
mod escape;
mod shared_strings;
mod styles;
mod styles_util;
mod theme;
mod workbook;
mod workbook_xml_rels;
mod worksheets;
mod xml_constants;

use std::io::BufWriter;
use std::{
    fs,
    io::{Seek, Write},
};

use ironcalc_base::expressions::utils::number_to_column;
use ironcalc_base::types::{SheetState, Workbook};
use ironcalc_base::{get_milliseconds_since_epoch, Model};

use self::xml_constants::XML_DECLARATION;

use crate::error::XlsxError;

#[cfg(test)]
mod test;

fn get_content_types_xml(workbook: &Workbook) -> String {
    // A list of all files in the zip
    let mut content = vec![
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#.to_string(),
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#.to_string(),
        r#"<Default Extension="xml" ContentType="application/xml"/>"#.to_string(),
        r#"<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#.to_string(),
    ];
    for worksheet in 0..workbook.worksheets.len() {
        let sheet = format!(
            r#"<Override PartName="/xl/worksheets/sheet{}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#,
            worksheet + 1
        );
        content.push(sheet);
    }
    content.push(
        r#"<Override PartName="/xl/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>"#.to_string(),
    );
    content.extend([
        r#"<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>"#.to_string(),
        r#"<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>"#.to_string(),
        r#"<Override PartName="/xl/metadata.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml"/>"#.to_string(),
        r#"<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>"#.to_string(),
        r#"<Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>"#.to_string(),
        r#"</Types>"#.to_string(),
    ]);
    format!("{XML_DECLARATION}\n{}", content.join(""))
}

/// Exports a model to an xlsx file
pub fn save_to_xlsx(model: &Model, file_name: &str) -> Result<(), XlsxError> {
    let file_path = std::path::Path::new(&file_name);
    if file_path.exists() {
        return Err(XlsxError::IO(format!("file {file_name} already exists")));
    }
    let file = fs::File::create(file_path).unwrap();
    let writer = BufWriter::new(file);
    save_xlsx_to_writer(model, writer)?;

    Ok(())
}

/// pureoffice: a file of an xlsx, not packed yet.
pub struct Part {
    pub name: String,
    /// All of it but, for a worksheet, its rows: these go in its (empty)
    /// `sheetData`.
    pub xml: String,
    pub rows: Option<String>,
}

impl Part {
    fn new(name: &str, xml: String) -> Part {
        Part {
            name: name.to_string(),
            xml,
            rows: None,
        }
    }
}

pub fn save_xlsx_to_writer<W: Write + Seek>(model: &Model, writer: W) -> Result<W, XlsxError> {
    let mut zip = zip::ZipWriter::new(writer);

    let options = zip::write::SimpleFileOptions::default();

    // pureoffice: the parts come from `save_xlsx_to_parts`, and a folder is
    // added ahead of the first file in it
    let mut folders = std::collections::HashSet::new();
    for part in save_xlsx_to_parts(model)? {
        for (end, _) in part.name.match_indices('/') {
            if folders.insert(part.name[..end].to_string()) {
                zip.add_directory(&part.name[..end], options)?;
            }
        }
        zip.start_file(&part.name, options)?;
        let (head, tail) = worksheets::split_at_rows(&part.xml);
        zip.write_all(head.as_bytes())?;
        zip.write_all(part.rows.unwrap_or_default().as_bytes())?;
        zip.write_all(tail.as_bytes())?;
    }

    let writer = zip.finish()?;
    Ok(writer)
}

/// pureoffice: the files of the xlsx in the order they are written, for a
/// caller that changes them before they are packed.
pub fn save_xlsx_to_parts(model: &Model) -> Result<Vec<Part>, XlsxError> {
    let workbook = &model.workbook;
    // IronCalc does not keep track of the selected sheet: the active tab is
    // the first visible sheet.
    let selected_sheet = workbook
        .worksheets
        .iter()
        .position(|ws| ws.state == SheetState::Visible)
        .unwrap_or(0) as u32;

    // root folder
    let mut parts = vec![Part::new(
        "[Content_Types].xml",
        get_content_types_xml(workbook),
    )];
    let mut add = |name: &str, xml: String| parts.push(Part::new(name, xml));

    add("docProps/app.xml", doc_props::get_app_xml(workbook));
    let milliseconds = get_milliseconds_since_epoch();
    add(
        "docProps/core.xml",
        doc_props::get_core_xml(workbook, milliseconds)?,
    );

    // Package-relationship item
    add("_rels/.rels", _rels::get_dot_rels(workbook));

    add(
        "xl/sharedStrings.xml",
        shared_strings::get_shared_strings_xml(workbook),
    );
    add("xl/styles.xml", styles::get_styles_xml(workbook));
    add(
        "xl/workbook.xml",
        workbook::get_workbook_xml(workbook, selected_sheet),
    );
    add("xl/metadata.xml", include_str!("metadata.xml").to_string());
    add("xl/theme/theme1.xml", theme::get_theme_xml(&workbook.theme));
    add(
        "xl/_rels/workbook.xml.rels",
        workbook_xml_rels::get_workbook_xml_rels(workbook),
    );

    // sheet rels parts (one per sheet with external hyperlinks)
    for (sheet_index, worksheet) in workbook.worksheets.iter().enumerate() {
        if let Some(rels_xml) = worksheets::get_worksheet_xml_rels(worksheet) {
            add(
                &format!("xl/worksheets/_rels/sheet{}.xml.rels", sheet_index + 1),
                rels_xml,
            );
        }
    }
    for (sheet_index, worksheet) in workbook.worksheets.iter().enumerate() {
        let id = sheet_index + 1;
        let dimension = model
            .workbook
            .worksheet(sheet_index as u32)
            .unwrap()
            .dimension();
        let column_min_str = number_to_column(dimension.min_column).unwrap();
        let column_max_str = number_to_column(dimension.max_column).unwrap();
        let min_row = dimension.min_row;
        let max_row = dimension.max_row;
        let sheet_dimension_str = &format!("{column_min_str}{min_row}:{column_max_str}{max_row}");
        let is_sheet_selected = selected_sheet as usize == sheet_index;
        let (xml, rows) = worksheets::get_worksheet_xml_apart(
            worksheet,
            &model.parsed_formulas[sheet_index],
            sheet_dimension_str,
            is_sheet_selected,
        );
        parts.push(Part {
            name: format!("xl/worksheets/sheet{id}.xml"),
            xml,
            rows: Some(rows),
        });
    }
    Ok(parts)
}

/// Exports a model to an icalc file
pub fn save_to_icalc(model: &Model, file_name: &str) -> Result<(), XlsxError> {
    let file_path = std::path::Path::new(&file_name);
    if file_path.exists() {
        return Err(XlsxError::IO(format!("file {file_name} already exists")));
    }
    let s = bitcode::encode(&model.workbook);
    let mut file = fs::File::create(file_path)?;
    file.write_all(&s)?;

    Ok(())
}
