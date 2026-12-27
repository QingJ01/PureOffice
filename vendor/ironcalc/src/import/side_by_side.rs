//! pureoffice: reads the cells of several worksheets at a time.
//!
//! The only thing the sheets share while their cells are read is the list of
//! shared strings, to which inline strings are added in the order they are met.
//! Each sheet gathers its own here, and they join the list when the sheets are
//! put together, one after the other. Everything else that depends on the order
//! of the sheets is left to `load_sheets`.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;

use ironcalc_base::expressions::parser::Parser;
use ironcalc_base::types::Cell;

use crate::error::XlsxError;

use super::shared_strings::{SharedStringTable, StringTable};
use super::sheet_data::{read_sheet_data, SheetDataXml};

/// Formulas are parsed recursively, and threads have small stacks: 512 KB on
/// macOS, 2 MB by default in Rust. The main thread has 8 MB at most.
const STACK_SIZE: usize = 16 * 1024 * 1024;

/// Below this many bytes of XML a thread costs about what it saves. The tests
/// read every sheet on threads.
const MIN_BYTES: usize = if cfg!(test) { 1 } else { 256 * 1024 };

pub(super) struct SheetPart<'a> {
    pub(super) name: &'a str,
    pub(super) xml: &'a [u8],
}

/// The shared strings as one sheet sees them: those of the file and, with
/// numbers of their own, the ones it adds.
struct SheetStrings<'a> {
    file: &'a SharedStringTable,
    added: Vec<String>,
    index: HashMap<String, i32>,
}

/// The number of the first string a sheet adds, the others going down from it.
/// No list of strings gets this long.
const FIRST_ADDED: i32 = i32::MAX;

impl StringTable for SheetStrings<'_> {
    fn index_of(&mut self, s: &str) -> i32 {
        if let Some(i) = self.file.find(s).or_else(|| self.index.get(s).copied()) {
            return i;
        }
        let i = FIRST_ADDED - self.added.len() as i32;
        self.added.push(s.to_string());
        self.index.insert(s.to_string(), i);
        i
    }
}

/// A sheet whose cells are read but point at strings of its own.
pub(super) struct ReadSheet {
    data: Result<SheetDataXml, XlsxError>,
    added: Vec<String>,
}

impl ReadSheet {
    fn read(part: &SheetPart, file: &SharedStringTable, parser: &mut Parser) -> ReadSheet {
        let mut strings = SheetStrings {
            file,
            added: Vec::new(),
            index: HashMap::new(),
        };
        let data = read_sheet_data(part.xml, part.name, parser, &mut strings);
        ReadSheet {
            data,
            added: strings.added,
        }
    }

    /// The sheet, its strings added to the list. To be called in the order of
    /// the sheets, as each finds the strings of the ones before it there.
    pub(super) fn finish(self, strings: &mut SharedStringTable) -> Result<SheetDataXml, XlsxError> {
        let mut sheet = self.data?;
        if !self.added.is_empty() {
            let places: Vec<i32> = self.added.iter().map(|s| strings.index_of(s)).collect();
            for (row, column) in std::mem::take(&mut sheet.string_cells) {
                if let Some(Cell::SharedString { si, .. }) = sheet.sheet_data.cell_mut(row, column)
                {
                    // Another cell can have taken the place of the one that
                    // had the string, in a file that has it twice
                    let added = i64::from(FIRST_ADDED) - i64::from(*si);
                    if let Some(place) = usize::try_from(added).ok().and_then(|i| places.get(i)) {
                        *si = *place;
                    }
                }
            }
        }
        Ok(sheet)
    }
}

/// Reads the cells of `parts` on as many threads as are worth it. The sheets
/// that are None in the result are left to the caller: all of them if there is
/// a single one, or little to read.
pub(super) fn read_side_by_side<'p>(
    parts: &[Option<SheetPart>],
    strings: &SharedStringTable,
    new_parser: &(dyn Fn() -> Parser<'p> + Sync),
) -> Vec<Option<ReadSheet>> {
    let threads = thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let size: usize = parts.iter().flatten().map(|part| part.xml.len()).sum();
    let threads = threads
        .min(parts.iter().flatten().count())
        .min(size / MIN_BYTES);
    read_on_threads(parts, strings, new_parser, threads)
}

fn read_on_threads<'p>(
    parts: &[Option<SheetPart>],
    strings: &SharedStringTable,
    new_parser: &(dyn Fn() -> Parser<'p> + Sync),
    threads: usize,
) -> Vec<Option<ReadSheet>> {
    if threads < 2 {
        return Vec::new();
    }
    // The largest first, so that none of them is left for the end
    let mut order: Vec<(usize, &SheetPart)> = parts
        .iter()
        .enumerate()
        .filter_map(|(i, part)| Some((i, part.as_ref()?)))
        .collect();
    order.sort_by_key(|(_, part)| std::cmp::Reverse(part.xml.len()));
    let next = AtomicUsize::new(0);
    let read: Mutex<Vec<Option<ReadSheet>>> = Mutex::new(parts.iter().map(|_| None).collect());
    let work = || {
        while let Some((i, part)) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
            let sheet = ReadSheet::read(part, strings, &mut new_parser());
            if let Ok(mut read) = read.lock() {
                read[*i] = Some(sheet);
            }
        }
    };
    thread::scope(|scope| {
        let started: Vec<_> = (0..threads)
            .filter_map(|_| {
                let thread = thread::Builder::new().stack_size(STACK_SIZE);
                thread.spawn_scoped(scope, work).ok()
            })
            .collect();
        for thread in started {
            // A sheet that no thread was there for, or that one panicked at,
            // is left to the caller, who gets to it (and panics) in its turn.
            let _ = thread.join();
        }
    });
    read.into_inner().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{Cursor, Read, Write};
    use std::path::{Path, PathBuf};

    use ironcalc_base::types::{Cell, Workbook};
    use ironcalc_base::Model;

    use crate::export::save_xlsx_to_parts;
    use crate::import::{load_from_xlsx_bytes, load_from_xlsx_parts};

    /// The workbook read one sheet at a time and several at a time: the same,
    /// down to the order of the strings and formulas, or the same error.
    fn both_ways(bytes: &[u8]) -> Result<Workbook, String> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut parts = HashMap::new();
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).unwrap();
            let mut part = Vec::new();
            file.read_to_end(&mut part).unwrap();
            let name = file.name().unwrap().to_string();
            parts.insert(name, part);
        }
        let part = |name: &str| parts.get(name).map(Vec::as_slice);
        let one = load_from_xlsx_bytes(bytes, "book", "en", "UTC").map_err(|e| e.to_string());
        let many =
            load_from_xlsx_parts(bytes, &part, "book", "en", "UTC").map_err(|e| e.to_string());
        assert!(one == many);
        many
    }

    fn files(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files(&path, found);
            } else if path.extension().is_some_and(|e| e == "xlsx") {
                found.push(path);
            }
        }
    }

    #[test]
    fn the_test_files_are_read_the_same_side_by_side() {
        let mut found = Vec::new();
        files(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"),
            &mut found,
        );
        assert!(found.len() > 200);
        for path in found {
            both_ways(&std::fs::read(path).unwrap()).unwrap();
        }
    }

    /// An xlsx of these sheets, each given by its rows.
    fn book(sheets: &[String]) -> Vec<u8> {
        let mut model = Model::new_empty("book", "en", "UTC", "en").unwrap();
        model
            .set_user_input(0, 1, 1, "in the file".to_string())
            .unwrap();
        for _ in 1..sheets.len() {
            model.new_sheet();
        }
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let mut rows = sheets.iter();
        for part in save_xlsx_to_parts(&model).unwrap() {
            zip.start_file(&part.name, zip::write::SimpleFileOptions::default())
                .unwrap();
            let mut xml = part.xml;
            if part.rows.is_some() {
                let rows = format!("<sheetData>{}</sheetData>", rows.next().unwrap());
                xml = xml.replace("<sheetData></sheetData>", &rows);
            }
            zip.write_all(xml.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn text(at: &str, text: &str) -> String {
        format!("<c r=\"{at}\" t=\"inlineStr\"><is><t>{text}</t></is></c>")
    }

    #[test]
    fn strings_of_the_sheets_are_numbered_in_their_order() {
        let sheets: Vec<String> = (0..7)
            .map(|i| {
                let a = text("A1", "in every sheet") + &text("B1", &format!("only in {i}"));
                // One the sheet before has too, one of the file, a cell twice
                // and a row twice
                let b = text("A2", &format!("only in {}", i.max(1) - 1))
                    + &text("B2", "in the file")
                    + &text("C2", "lost")
                    + "<c r=\"C2\" t=\"s\"><v>0</v></c>"
                    + &format!("<c r=\"D2\" t=\"str\"><v>_x0041_{i}</v></c>")
                    + "<c r=\"E2\" t=\"str\"><f>A1&amp;B1</f><v>no shared string</v></c>";
                format!("<row r=\"1\">{a}</row><row r=\"2\">{b}</row><row r=\"1\">{a}</row>")
            })
            .collect();
        let workbook = both_ways(&book(&sheets)).unwrap();
        assert_eq!(workbook.shared_strings.len(), 1 + 1 + 7 + 1 + 7);
        assert_eq!(
            workbook.shared_strings[..3],
            [
                "in the file".to_string(),
                "in every sheet".to_string(),
                "only in 0".to_string(),
            ]
        );
    }

    #[test]
    fn cells_with_a_known_formula_point_at_it() {
        let formulas = [
            "A1+1", "A2+1", "B1*2", "A4+1", "A5+", "A6+", "B4*2", "$A$1", "A9+1", "$A$1", "A11+",
        ];
        let rows: String = (1..)
            .zip(formulas)
            .map(|(r, f)| format!("<row r=\"{r}\"><c r=\"B{r}\"><f>{f}</f><v>0</v></c></row>"))
            .collect();
        let workbook = both_ways(&book(&[rows.clone(), rows])).unwrap();
        for sheet in &workbook.worksheets {
            let of_cell: Vec<&str> = (1..=formulas.len() as i32)
                .map(|row| match sheet.sheet_data.cell(row, 2).as_deref() {
                    Some(Cell::CellFormula { f, .. }) => &*sheet.shared_formulas[*f as usize],
                    cell => panic!("{cell:?}"),
                })
                .collect();
            // One that cannot be parsed stays as it is written
            let (next, up) = ("R[0]C[-1]+1", "R[-2]C[0]*2");
            assert_eq!(
                of_cell,
                [
                    next,
                    next,
                    up,
                    next,
                    "A5+",
                    "A6+",
                    "R[-3]C[0]*2",
                    "R1C1",
                    next,
                    "R1C1",
                    "A11+"
                ]
            );
            assert_eq!(sheet.shared_formulas.len(), 7);
        }
    }

    #[test]
    fn the_first_sheet_with_an_error_reports_it() {
        let good = format!("<row r=\"1\">{}</row>", text("A1", "good"));
        let bad = [
            "<row><c><v>1</v></c></row>",
            "<row r=\"1\"><c r=\"A1\"><f t=\"what\">1</f></c></row>",
            "<row r=\"1\"><c r=\"A1\"></row>",
        ];
        for first in 0..3 {
            let mut sheets = vec![good.clone(); 6];
            sheets[first] = bad[first].to_string();
            sheets[4] = bad[(first + 1) % 3].to_string();
            assert!(both_ways(&book(&sheets)).is_err());
        }
    }
}
