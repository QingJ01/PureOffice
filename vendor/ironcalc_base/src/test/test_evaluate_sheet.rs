#![allow(clippy::unwrap_used)]

use crate::test::util::new_empty_model;

// pureoffice: Shift+F9 recalculates the given sheet only.
#[test]
fn evaluate_sheet_leaves_other_sheets_alone() {
    let mut model = new_empty_model();
    model.add_sheet("Other").unwrap();
    model.set_user_input(0, 1, 1, "1".to_string()).unwrap();
    model.set_user_input(0, 1, 2, "=A1*10".to_string()).unwrap();
    model.set_user_input(1, 1, 1, "=Sheet1!A1+1".to_string()).unwrap();
    model.evaluate();
    model.set_user_input(0, 1, 1, "5".to_string()).unwrap();
    model.evaluate_sheet(0);
    assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "50");
    assert_eq!(model.get_formatted_cell_value(1, 1, 1).unwrap(), "2");
    model.evaluate_sheet(1);
    assert_eq!(model.get_formatted_cell_value(1, 1, 1).unwrap(), "6");
}
