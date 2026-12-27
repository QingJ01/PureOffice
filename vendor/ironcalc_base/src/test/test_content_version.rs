#![allow(clippy::unwrap_used)]

//! pureoffice: `Worksheet::content_version` is another number whenever a cell or
//! what is hidden changed.

use std::collections::HashMap;

use crate::expressions::types::Area;
use crate::test::test_incremental::{edit, workbook, Random};
use crate::test::util::new_empty_model;
use crate::types::Col;
use crate::{Snapshot, UserModel};

fn version(model: &UserModel, sheet: u32) -> u64 {
    model.model.workbook.worksheet(sheet).unwrap().content_version()
}

/// Asks for the version of the first sheet after an edit, and that it is new.
fn changes(model: &mut UserModel, what: &str, edit: impl FnOnce(&mut UserModel)) {
    let before = version(model, 0);
    assert_eq!(version(model, 0), before, "{what}");
    edit(model);
    assert_ne!(version(model, 0), before, "{what}");
}

fn stays(model: &mut UserModel, what: &str, edit: impl FnOnce(&mut UserModel)) {
    let before = version(model, 0);
    edit(model);
    assert_eq!(version(model, 0), before, "{what}");
}

#[test]
fn it_follows_cells_and_what_is_hidden() {
    let mut model = UserModel::from_model(new_empty_model());
    model.new_sheet().unwrap();
    let input = |row: i32, column: i32, text: &'static str| {
        move |model: &mut UserModel| model.set_user_input(0, row, column, text).unwrap()
    };
    changes(&mut model, "a number", input(1, 1, "1"));
    changes(&mut model, "a text", input(1, 1, "one"));
    changes(&mut model, "far down", input(40_000, 2, "2"));
    changes(&mut model, "a formula", input(3, 1, "=B40000+Sheet2!A1"));
    // The result is in another block of rows than the edit, or the edit on
    // another sheet.
    changes(&mut model, "a result", |model| {
        let rows_above = model.model.workbook.worksheets[0].sheet_data.chunk_stamps()[0];
        model.set_user_input(0, 40_000, 2, "3").unwrap();
        assert_ne!(model.model.workbook.worksheets[0].sheet_data.chunk_stamps()[0], rows_above);
    });
    changes(&mut model, "a result of another sheet", |model| {
        model.set_user_input(1, 1, 1, "5").unwrap();
    });
    changes(&mut model, "clearing", |model| {
        let area = Area {
            sheet: 0,
            row: 1,
            column: 1,
            width: 1,
            height: 1,
        };
        model.range_clear_all(&area).unwrap();
    });
    changes(&mut model, "a hidden row", |m| m.set_rows_hidden(0, 5, 5, true).unwrap());
    changes(&mut model, "another one", |m| m.set_rows_hidden(0, 7, 9, true).unwrap());
    changes(&mut model, "one row less", |m| m.set_rows_hidden(0, 8, 8, false).unwrap());
    changes(&mut model, "a hidden column", |m| m.set_columns_hidden(0, 5, 5, true).unwrap());
    changes(&mut model, "one after it", |m| m.set_columns_hidden(0, 6, 6, true).unwrap());
    changes(&mut model, "it shows again", |m| m.set_columns_hidden(0, 5, 5, false).unwrap());
    changes(&mut model, "a row instead", |model| {
        model.set_columns_hidden(0, 6, 6, false).unwrap();
        model.set_rows_hidden(0, 6, 6, true).unwrap();
    });

    stays(&mut model, "nothing to calculate", |model| model.evaluate());
    stays(&mut model, "the same results", |model| model.evaluate_all());
    stays(&mut model, "the selection", |m| m.set_selected_cell(9, 9).unwrap());
    stays(&mut model, "a height", |m| m.set_rows_height(0, 2, 2, 50.0).unwrap());
    stays(&mut model, "a cell nothing here reads", |model| {
        model.set_user_input(1, 9, 9, "5").unwrap();
    });
}

#[test]
fn hidden_rows_are_not_hidden_columns() {
    let model = new_empty_model();
    let shown = model.workbook.worksheet(0).unwrap();
    let (mut rows, mut columns) = (shown.clone(), shown.clone());
    rows.set_row_hidden(5, true).unwrap();
    rows.set_row_hidden(6, true).unwrap();
    // As a file has them: one record for both.
    columns.cols.push(Col {
        min: 5,
        max: 6,
        width: 10.0,
        custom_width: false,
        hidden: true,
        style: None,
    });
    let versions = [shown, &rows, &columns].map(|sheet| sheet.content_version());
    assert!(versions[0] != versions[1] && versions[0] != versions[2]);
    assert_ne!(versions[1], versions[2]);
}

/// Two states with the same version are the same state, over all there were,
/// with undo and going back to snapshots.
#[test]
fn no_two_states_share_one() {
    // The values of the cells, and what is hidden.
    let shown = |model: &UserModel, sheet: usize| -> String {
        let workbook = &model.model.workbook;
        let worksheet = &workbook.worksheets[sheet];
        let mut text = String::new();
        for (row, column, cell) in worksheet.sheet_data.cells() {
            let value = cell.value(&workbook.shared_strings, model.model.language);
            text += &format!("{row},{column}: {value:?} {}\n", cell.get_style());
        }
        for row in worksheet.rows.iter().filter(|row| row.hidden) {
            text += &format!("row {}\n", row.r);
        }
        for column in worksheet.cols.iter().filter(|column| column.hidden) {
            text += &format!("columns {} to {}\n", column.min, column.max);
        }
        text
    };
    let mut same = 0;
    for seed in 1..=15 {
        let mut random = Random::new(seed + (1 << 41));
        let arrays = random.below(3) == 0;
        let mut model = workbook(&mut random, arrays);
        let mut states: HashMap<u64, String> = HashMap::new();
        let mut snapshots: Vec<Snapshot> = Vec::new();
        let mut done = Vec::new();
        for _ in 0..30 {
            if !snapshots.is_empty() && random.below(5) == 0 {
                let index = random.below(snapshots.len() as i32) as usize;
                model.restore(&snapshots[index], "en").unwrap();
                done.push(format!("to state {index}"));
            } else {
                done.push(edit(&mut random, &mut model, arrays));
            }
            snapshots.push(Snapshot::new(&model, snapshots.last()));
            for sheet in 0..model.model.workbook.worksheets.len() {
                let now = shown(&model, sheet);
                if let Some(before) = states.insert(version(&model, sheet as u32), now.clone()) {
                    same += 1;
                    assert_eq!(before, now, "seed {seed}: {done:#?}");
                }
            }
        }
    }
    assert!(same > 200, "{same}");
}
