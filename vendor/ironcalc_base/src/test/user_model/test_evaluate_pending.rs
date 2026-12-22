#![allow(clippy::unwrap_used)]

use crate::cf_types::{CfRuleInput, ValueOperator};
use crate::expressions::types::Area;
use crate::test::user_model::util::new_empty_user_model;
use crate::types::{Dxf, Fill};
use crate::UserModel;

fn text(model: &UserModel, row: i32, column: i32) -> String {
    model.get_formatted_cell_value(0, row, column).unwrap()
}

// pureoffice: manual calculation. A formula just entered gets a result, from
// the results the others show; those stay, however old.
#[test]
fn only_formulas_without_a_result_are_evaluated() {
    let mut model = new_empty_user_model();
    model.set_user_input(0, 1, 1, "1").unwrap();
    model.set_user_input(0, 1, 2, "=A1*10").unwrap();
    model.pause_evaluation();
    model.set_user_input(0, 1, 1, "5").unwrap();
    model.set_user_input(0, 2, 1, "=B1+A1").unwrap();
    model.set_user_input(0, 3, 1, "=A2*2").unwrap();
    model.set_user_input(0, 1, 4, "=SEQUENCE(2)+B1").unwrap();
    assert!(model.has_pending_formulas());
    model.evaluate_pending();
    assert!(!model.has_pending_formulas());
    assert_eq!(text(&model, 1, 2), "10");
    assert_eq!((text(&model, 2, 1), text(&model, 3, 1)), ("15".into(), "30".into()));
    assert_eq!((text(&model, 1, 4), text(&model, 2, 4)), ("11".into(), "12".into()));
    // Again changes nothing; a full evaluation brings all up to date.
    model.evaluate_pending();
    assert_eq!((text(&model, 1, 2), text(&model, 2, 1)), ("10".into(), "15".into()));
    model.evaluate();
    assert_eq!((text(&model, 1, 2), text(&model, 2, 1)), ("50".into(), "55".into()));
    assert_eq!(text(&model, 2, 4), "52");
}

// Loading a workbook works out its conditional formatting: from the results
// it came with, without calculating the cells the rules look at.
#[test]
fn loading_and_rules_keep_old_results() {
    let mut model = new_empty_user_model();
    model.set_user_input(0, 1, 1, "1").unwrap();
    model.set_user_input(0, 1, 2, "=A1*10").unwrap();
    model
        .set_user_input(0, 1, 3, "=HYPERLINK(\"https://example.com/\"&B1,\"go\")")
        .unwrap();
    model.pause_evaluation();
    model.set_user_input(0, 1, 1, "5").unwrap();
    let format = Dxf {
        fill: Some(Fill::default()),
        ..Default::default()
    };
    let rule = CfRuleInput::CellIs {
        operator: ValueOperator::GreaterThan,
        formula: "3".to_string(),
        formula2: None,
        format,
        stop_if_true: false,
    };
    model.add_conditional_formatting(0, "B1:B2", rule).unwrap();
    model.evaluate_pending();
    assert_eq!(text(&model, 1, 2), "10");
    let mut loaded = UserModel::from_bytes(&model.to_bytes(), "en").unwrap();
    assert_eq!(text(&loaded, 1, 2), "10");
    loaded.pause_evaluation();
    loaded.evaluate_pending();
    assert_eq!(text(&loaded, 1, 2), "10");
    // The link of a HYPERLINK formula is worked out again, to the same place.
    let links = loaded.get_links_list(0).unwrap();
    assert_eq!(links.len(), 1);
    assert!(format!("{links:?}").contains("https://example.com/10"));
}

// While evaluation is paused, nothing else evaluates the workbook either,
// except deleting a sheet: what read it has to show so.
#[test]
fn paused_means_paused() {
    let mut model = new_empty_user_model();
    model.set_user_input(0, 1, 1, "1").unwrap();
    model.set_user_input(0, 1, 2, "=A1*10").unwrap();
    model.pause_evaluation();
    model.set_user_input(0, 1, 1, "5").unwrap();
    model.new_sheet().unwrap();
    model.rename_sheet(1, "Other").unwrap();
    model.new_defined_name("rate", None, "Other!$A$1").unwrap();
    assert_eq!(text(&model, 1, 2), "10");
    let area = Area {
        sheet: 0,
        row: 1,
        column: 1,
        width: 2,
        height: 1,
    };
    model.auto_fill_rows(&area, 2).unwrap();
    model.evaluate_pending();
    assert_eq!(text(&model, 1, 2), "10");
    assert_eq!((text(&model, 2, 1), text(&model, 2, 2)), ("5".into(), "50".into()));
    model.set_user_input(0, 3, 1, "=Other!A1").unwrap();
    model.evaluate_pending();
    assert_eq!((text(&model, 1, 2), text(&model, 3, 1)), ("10".into(), "0".into()));
    model.delete_sheet(1).unwrap();
    assert_eq!(text(&model, 3, 1), "#REF!");
}

#[test]
fn csv_size_is_what_a_paste_writes() {
    assert_eq!(crate::csv_size("1\t2\t3\n4\t5\t6"), (2, 3));
    assert_eq!(crate::csv_size("\"a\tb\nc\"\td\n"), (1, 2));
    assert_eq!(crate::csv_size(""), (0, 0));
}
