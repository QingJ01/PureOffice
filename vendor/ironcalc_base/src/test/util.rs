#![allow(clippy::unwrap_used)]
#![allow(clippy::panic)]

use std::sync::mpsc;
use std::time::Duration;

use crate::cell::CellValue;
use crate::expressions::types::{Area, CellReferenceIndex};
use crate::model::Model;
use crate::types::Cell;

pub fn new_empty_model<'a>() -> Model<'a> {
    Model::new_empty("model", "en", "UTC", "en").unwrap()
}

/// The results of the formulas, each calculated on a thread of its own. Fails
/// if one of them takes longer than ten seconds: it would take forever.
pub fn evaluate_in_time(formulas: &[String]) -> Vec<CellValue> {
    let running: Vec<_> = formulas
        .iter()
        .map(|formula| {
            let (done, result) = mpsc::channel();
            let formula = formula.clone();
            std::thread::spawn(move || {
                let mut model = new_empty_model();
                model._set("A1", &formula);
                model.evaluate();
                done.send(model.get_cell_value_by_index(0, 1, 1).unwrap())
            });
            result
        })
        .collect();
    let wait = Duration::from_secs(10);
    running
        .iter()
        .zip(formulas)
        .map(|(result, formula)| match result.recv_timeout(wait) {
            Ok(value) => value,
            Err(error) => panic!("{formula} gives no result: {error}"),
        })
        .collect()
}

pub fn assert_values_in_time(cases: &[(&str, f64)]) {
    let formulas: Vec<_> = cases.iter().map(|(formula, _)| formula.to_string()).collect();
    for ((formula, expected), value) in cases.iter().zip(evaluate_in_time(&formulas)) {
        let CellValue::Number(value) = value else {
            panic!("{formula} gives {value:?}")
        };
        let error = (value - expected).abs();
        assert!(error <= 1e-12 * expected.abs(), "{formula} gives {value:e}, not {expected:e}");
    }
}

impl<'a> Model<'a> {
    pub fn _parse_reference(&self, cell: &str) -> CellReferenceIndex {
        if cell.contains('!') {
            self.parse_reference(cell).unwrap()
        } else {
            let sheet_name = self.get_worksheets_properties()[0].name.clone();
            self.parse_reference(&format!("{sheet_name}!{cell}"))
                .unwrap()
        }
    }
    pub fn _set(&mut self, cell: &str, value: &str) {
        let cell_reference = self._parse_reference(cell);
        let column = cell_reference.column;
        let row = cell_reference.row;
        self.set_user_input(cell_reference.sheet, row, column, value.to_string())
            .unwrap();
    }
    pub fn _has_formula(&self, cell: &str) -> bool {
        self._get_formula_opt(cell).is_some()
    }
    pub fn _get_formula(&self, cell: &str) -> String {
        self._get_formula_opt(cell).unwrap_or_default()
    }
    fn _get_formula_opt(&self, cell: &str) -> Option<String> {
        let cell_reference = self._parse_reference(cell);
        let column = cell_reference.column;
        let row = cell_reference.row;
        self.get_cell_formula(cell_reference.sheet, row, column)
            .unwrap()
    }
    pub fn _get_text_at(&self, sheet: u32, row: i32, column: i32) -> String {
        self.get_formatted_cell_value(sheet, row, column).unwrap()
    }
    pub fn _get_text(&self, cell: &str) -> String {
        let CellReferenceIndex { sheet, row, column } = self._parse_reference(cell);
        self._get_text_at(sheet, row, column)
    }
    pub fn _get_cell(&self, cell: &str) -> Cell {
        let cell_reference = self._parse_reference(cell);
        let worksheet = self.workbook.worksheet(cell_reference.sheet).unwrap();
        worksheet
            .cell(cell_reference.row, cell_reference.column)
            .unwrap()
            .into_owned()
    }

    pub fn _cell_clear_contents(
        &mut self,
        sheet: u32,
        row: i32,
        column: i32,
    ) -> Result<(), String> {
        let area = Area {
            sheet,
            row,
            column,
            width: 1,
            height: 1,
        };
        self.range_clear_contents(&area)
    }

    pub fn _cell_clear_all(&mut self, sheet: u32, row: i32, column: i32) -> Result<(), String> {
        let area = Area {
            sheet,
            row,
            column,
            width: 1,
            height: 1,
        };
        self.range_clear_all(&area)
    }
}
