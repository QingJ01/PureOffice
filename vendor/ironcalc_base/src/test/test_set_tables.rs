#![allow(clippy::unwrap_used)]

use std::collections::HashMap;

use crate::test::util::new_empty_model;
use crate::types::{Table, TableColumn, TableStyleInfo};

fn table(reference: &str) -> Table {
    let column = |id: u32, name: &str| TableColumn { id, name: name.to_string(), ..Default::default() };
    Table {
        name: "Sales".to_string(),
        display_name: "Sales".to_string(),
        sheet_name: "Sheet1".to_string(),
        reference: reference.to_string(),
        totals_row_count: 0,
        header_row_count: 1,
        header_row_dxf_id: None,
        data_dxf_id: None,
        totals_row_dxf_id: None,
        columns: vec![column(1, "Item"), column(2, "Amount")],
        style_info: TableStyleInfo { name: None, show_first_column: false, show_last_column: false, show_row_stripes: true, show_column_stripes: false },
        has_filters: true,
    }
}

// pureoffice: a table added after loading resolves in formulas typed later.
#[test]
fn set_tables_reaches_the_parser() {
    let mut model = new_empty_model();
    for (r, (item, amount)) in [("Item", "Amount"), ("a", "2"), ("b", "3")].into_iter().enumerate() {
        model.set_user_input(0, r as i32 + 1, 1, item.to_string()).unwrap();
        model.set_user_input(0, r as i32 + 1, 2, amount.to_string()).unwrap();
    }
    model.set_user_input(0, 1, 4, "=SUM(Sales[Amount])".to_string()).unwrap();
    model.evaluate();
    assert_ne!(model.get_formatted_cell_value(0, 1, 4).unwrap(), "5");

    model.set_tables(HashMap::from([("Sales".to_string(), table("A1:B3"))]));
    model.set_user_input(0, 1, 4, "=SUM(Sales[Amount])".to_string()).unwrap();
    model.evaluate();
    assert_eq!(model.get_formatted_cell_value(0, 1, 4).unwrap(), "5");

    // Grown by a row: the next formula sees it, the stored one keeps its range.
    model.set_user_input(0, 4, 2, "4".to_string()).unwrap();
    model.set_tables(HashMap::from([("Sales".to_string(), table("A1:B4"))]));
    model.set_user_input(0, 2, 4, "=SUM(Sales[Amount])".to_string()).unwrap();
    model.evaluate();
    assert_eq!(model.get_formatted_cell_value(0, 2, 4).unwrap(), "9");
    assert_eq!(model.get_formatted_cell_value(0, 1, 4).unwrap(), "5");
}
