#![allow(clippy::unwrap_used)]

use crate::cell::CellValue;
use crate::model::Model;
use crate::test::util::new_empty_model;

// pureoffice: a rule formula written for A1, evaluated in another cell.
fn at(model: &mut Model, formula: &str, cell: (i32, i32)) -> Option<CellValue> {
    model.evaluate_formula_at(formula, 0, (1, 1), cell)
}

#[test]
fn evaluate_formula_at_follows_the_cell() {
    let mut model = new_empty_model();
    model._set("A1", "1");
    model._set("A2", "2");
    model._set("B1", "x");
    model.evaluate();
    assert_eq!(at(&mut model, "=ISODD(A1)", (1, 1)), Some(CellValue::Boolean(true)));
    assert_eq!(at(&mut model, "ISODD(A1)", (2, 1)), Some(CellValue::Boolean(false)));
    assert_eq!(at(&mut model, "ROW()*10+COLUMN()", (3, 2)), Some(CellValue::Number(32.0)));
    assert_eq!(at(&mut model, "$A$2", (5, 5)), Some(CellValue::Number(2.0)));
    assert_eq!(at(&mut model, "B1:B1", (1, 1)), Some(CellValue::String("x".to_string())));
    assert_eq!(at(&mut model, "1/0", (1, 1)), Some(CellValue::String("#DIV/0!".to_string())));
    assert_eq!(at(&mut model, "", (1, 1)), None);
    assert_eq!(model._get_text("A1"), "1", "nothing is written");
}
