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

    // Grown by a row: the stored formula follows it, a fixed range does not.
    model.set_user_input(0, 3, 4, "=SUM($B$2:$B$3)".to_string()).unwrap();
    model.set_user_input(0, 4, 2, "4".to_string()).unwrap();
    assert!(model.set_tables(HashMap::from([("Sales".to_string(), table("A1:B4"))])));
    model.set_user_input(0, 2, 4, "=SUM(Sales[Amount])".to_string()).unwrap();
    model.evaluate();
    assert_eq!(model.get_formatted_cell_value(0, 2, 4).unwrap(), "9");
    assert_eq!(model.get_formatted_cell_value(0, 1, 4).unwrap(), "9");
    assert_eq!(model.get_formatted_cell_value(0, 3, 4).unwrap(), "5");
    assert_eq!(model.get_cell_formula(0, 1, 4).unwrap().unwrap(), "=SUM(Sales[Amount])");
    assert_eq!(model.get_cell_formula(0, 3, 4).unwrap().unwrap(), "=SUM($B$2:$B$3)");
    assert_eq!(model.get_cell_formula_ranges(0, 1, 4).unwrap().unwrap(), "=SUM($B$2:$B$4)");

    // Saved and read back it is still the table's; a renamed column renames it.
    let mut model = crate::Model::from_bytes(&model.to_bytes(), "en").unwrap();
    let mut renamed = table("A1:B3");
    renamed.columns[1].name = "It's [#1] \"net\"".to_string();
    assert!(model.set_tables(HashMap::from([("Sales".to_string(), renamed.clone())])));
    model.evaluate();
    let formula = model.get_cell_formula(0, 1, 4).unwrap().unwrap();
    assert_eq!(formula, "=SUM(Sales[[It''s '['#1'] \"net\"]])");
    assert_eq!(model.get_formatted_cell_value(0, 1, 4).unwrap(), "5");
    model.set_user_input(0, 5, 4, formula.clone()).unwrap();
    assert_eq!(model.get_cell_formula(0, 5, 4).unwrap().unwrap(), formula);

    // Without the table the cells are what is left.
    assert!(model.set_tables(HashMap::new()));
    assert_eq!(model.get_cell_formula(0, 1, 4).unwrap().unwrap(), "=SUM($B$2:$B$3)");
}

// pureoffice: a reference follows its column when another takes its name.
#[test]
fn columns_are_told_apart_by_id() {
    let mut model = new_empty_model();
    for (c, amount) in [(1, "1"), (2, "10")] {
        model.set_user_input(0, 2, c, amount.to_string()).unwrap();
    }
    let named = |reference: &str, columns: &[(u32, &str)]| {
        let mut t = table(reference);
        t.columns = columns.iter().map(|&(id, name)| TableColumn { id, name: name.to_string(), ..Default::default() }).collect();
        HashMap::from([("Sales".to_string(), t)])
    };
    let read = |model: &mut crate::Model| {
        model.evaluate();
        (model.get_cell_formula(0, 1, 4).unwrap().unwrap(), model.get_formatted_cell_value(0, 1, 4).unwrap())
    };
    model.set_tables(named("A1:B2", &[(1, "Item"), (2, "Amount")]));
    model.set_user_input(0, 1, 4, "=SUM(Sales[Amount])".to_string()).unwrap();
    // Item renamed to Amount: the second column is Amount2 now.
    assert!(model.set_tables(named("A1:B2", &[(1, "Amount"), (2, "Amount2")])));
    assert_eq!(read(&mut model), ("=SUM(Sales[Amount2])".to_string(), "10".to_string()));
    // Names swapped.
    model.set_tables(named("A1:B2", &[(1, "Amount2"), (2, "Amount")]));
    assert_eq!(read(&mut model), ("=SUM(Sales[Amount])".to_string(), "10".to_string()));
    // Its column out of the table: the cells stay, not the column named like it.
    let mut out = crate::Model::from_bytes(&model.to_bytes(), "en").unwrap();
    out.set_tables(named("A1:A2", &[(1, "Amount")]));
    assert_eq!(read(&mut out), ("=SUM($B$2)".to_string(), "10".to_string()));
    // Ids that tell nothing apart: the name decides.
    model.set_tables(named("A1:B2", &[(0, "Amount"), (0, "Item")]));
    assert_eq!(read(&mut model), ("=SUM(Sales[Amount])".to_string(), "1".to_string()));
}

// pureoffice: every form of the reference is stored, shown and moved with rows.
#[test]
fn structured_references_keep_their_form() {
    let mut model = new_empty_model();
    model.set_tables(HashMap::from([("Sales".to_string(), table("A1:B4"))]));
    let forms = [
        ("Sales[Amount]", "$B$2:$B$4"),
        ("Sales[#All]", "$A$1:$B$4"),
        ("Sales[#Headers]", "$A$1:$B$1"),
        ("Sales[[#Headers],[Amount]]", "$B$1"),
        ("Sales[[#Data],[Item]:[Amount]]", "$A$2:$B$4"),
        ("Sales[[Item]:[Amount]]", "$A$2:$B$4"),
    ];
    for (i, (form, _)) in forms.iter().enumerate() {
        model.set_user_input(0, 10 + i as i32, 5, format!("=COUNTA({form})")).unwrap();
    }
    let check = |model: &crate::Model, first: i32, ranges: &dyn Fn(&str) -> String| {
        for (i, (form, range)) in forms.iter().enumerate() {
            let row = first + i as i32;
            assert_eq!(model.get_cell_formula(0, row, 5).unwrap().unwrap(), format!("=COUNTA({form})"));
            assert_eq!(model.get_cell_formula_ranges(0, row, 5).unwrap().unwrap(), format!("=COUNTA({})", ranges(range)));
        }
    };
    check(&model, 10, &|r| r.to_string());
    let model = &mut crate::Model::from_bytes(&model.to_bytes(), "en").unwrap();
    check(model, 10, &|r| r.to_string());

    // The first record deleted: the ranges are right before the table is, too.
    model.delete_rows(0, 2, 1).unwrap();
    check(model, 9, &|r| r.replace("$4", "$3"));
    model.set_tables(HashMap::from([("Sales".to_string(), table("A1:B3"))]));
    check(model, 9, &|r| r.replace("$4", "$3"));

    // `#This Row` depends on the cell, so it stays the range it always was.
    model.set_user_input(0, 2, 5, "=Sales[[#This Row],[Amount]]".to_string()).unwrap();
    assert_eq!(model.get_cell_formula(0, 2, 5).unwrap().unwrap(), "=$B$2");
}
