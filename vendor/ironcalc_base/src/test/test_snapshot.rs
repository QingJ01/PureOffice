#![allow(clippy::unwrap_used)]

//! pureoffice: a snapshot (`snapshot.rs`) has everything the workbook has, and
//! shares with the one before what did not change.

use crate::cf_types::{CfRuleInput, ValueOperator};
use crate::test::test_incremental::{clear_the_way, edit, workbook, Random};
use crate::test::util::new_empty_model;
use crate::types::{Dxf, Workbook};
use crate::{Snapshot, UserModel};

/// What `to_bytes()` writes, but the maps in order.
fn contents(workbook: &Workbook) -> Vec<Vec<u8>> {
    let mut workbook = workbook.clone();
    let mut tables: Vec<_> = std::mem::take(&mut workbook.tables).into_iter().collect();
    tables.sort_by(|a, b| a.0.cmp(&b.0));
    let mut contents = vec![bitcode::encode(&tables)];
    for worksheet in &mut workbook.worksheets {
        let mut links: Vec<_> = std::mem::take(&mut worksheet.links).into_iter().collect();
        links.sort_by_key(|(position, _)| *position);
        contents.push(bitcode::encode(&links));
    }
    contents.push(bitcode::encode(&workbook));
    contents
}

#[test]
fn random_edits_are_put_back_exactly() {
    // More of them: IRONCALC_SNAPSHOT_SEEDS=5000 cargo test.
    let seeds = std::env::var("IRONCALC_SNAPSHOT_SEEDS").ok().and_then(|n| n.parse().ok());
    let seeds = seeds.unwrap_or(40_u64);
    let (mut in_place, mut all) = (0, 0);
    for seed in 1..=seeds {
        let mut random = Random::new(seed.wrapping_add(1 << 40));
        let arrays = random.below(3) == 0;
        let mut model = workbook(&mut random, arrays);
        if random.below(4) != 0 {
            clear_the_way(&mut model);
        }
        let mut states = vec![(Snapshot::new(&model, None), contents(&model.model.workbook))];
        let mut current = 0;
        let mut done = Vec::new();
        for _ in 0..30 {
            if random.below(3) == 0 {
                // Mostly to one of the last, as undo does.
                let count = states.len() as i32;
                current = (count - 1 - random.below(3)).max(0) as usize;
                if random.below(4) == 0 {
                    current = random.below(count) as usize;
                }
                let (snapshot, expected) = &states[current];
                let whole = snapshot.restore("en").unwrap();
                assert!(contents(&whole.model.workbook) == *expected, "seed {seed}: {done:#?}");
                all += 1;
                in_place += snapshot.restore_cells(&mut model.model).unwrap() as i32;
                model.restore(snapshot, "en").unwrap();
                assert!(contents(&model.model.workbook) == *expected, "seed {seed}: {done:#?}");
                assert!(Snapshot::new(&model, Some(snapshot)) == *snapshot, "seed {seed}");
                done.push(format!("to state {current}"));
                // What is evaluated next is what a new model evaluates.
                if random.below(2) == 0 {
                    let mut full = model.model.copy();
                    model.evaluate();
                    full.evaluate_all();
                    model.model.assert_same_results(&full);
                }
            } else {
                done.push(edit(&mut random, &mut model, arrays));
            }
            let (before, before_contents) = &states[current];
            let snapshot = Snapshot::new(&model, Some(before));
            let now = contents(&model.model.workbook);
            assert_eq!(snapshot == *before, now == *before_contents, "seed {seed}: {done:#?}");
            assert!(snapshot == Snapshot::new(&model, None), "seed {seed}: {done:#?}");
            if now == *before_contents {
                assert_eq!(snapshot.size(Some(before)), 0);
            }
            states.push((snapshot, now));
            current = states.len() - 1;
        }
    }
    assert!(in_place * 5 > all, "{in_place} of {all}");
}

fn large() -> UserModel<'static> {
    let mut model = UserModel::from_model(new_empty_model());
    model.pause_evaluation();
    for row in 1..=5000 {
        model.set_user_input(0, row, 1, &row.to_string()).unwrap();
        model.set_user_input(0, row, 2, &format!("text {row}")).unwrap();
        model.set_user_input(0, row, 3, &format!("=A{row}*2")).unwrap();
    }
    model.resume_evaluation();
    model.evaluate();
    model
}

#[test]
fn an_edit_costs_the_rows_around_it() {
    let mut model = large();
    let before = Snapshot::new(&model, None);
    let whole = before.size(None);
    assert_eq!(Snapshot::new(&model, Some(&before)).size(Some(&before)), 0);
    // The formula beside it changes, too, and is in the same chunk.
    model.set_user_input(0, 3000, 1, "7").unwrap();
    let after = Snapshot::new(&model, Some(&before));
    assert!(after != before);
    assert!(after.size(Some(&before)) * 4 < whole, "{whole}");
    // A new text comes at the end of the list.
    model.set_user_input(0, 3000, 2, "something else").unwrap();
    let text = Snapshot::new(&model, Some(&after));
    assert!(text.size(Some(&after)) * 3 < whole);
    // The same value again is no change.
    model.set_user_input(0, 3000, 1, "7").unwrap();
    assert!(Snapshot::new(&model, Some(&text)) == text);
    assert_eq!(Snapshot::new(&model, Some(&text)).size(Some(&text)), 0);
}

#[test]
fn undo_leaves_only_the_edit_to_be_evaluated() {
    let mut model = large();
    let before = Snapshot::new(&model, None);
    model.set_user_input(0, 3000, 1, "7").unwrap();
    assert_eq!(model.model.evaluation.formulas_run, Some(1));
    model.restore(&before, "en").unwrap();
    assert_eq!(model.get_formatted_cell_value(0, 3000, 3), Ok("6000".to_string()));
    model.set_user_input(0, 20, 1, "8").unwrap();
    assert_eq!(model.model.evaluation.formulas_run, Some(2));
    assert_eq!(model.get_formatted_cell_value(0, 20, 3), Ok("16".to_string()));
    assert_eq!(model.get_formatted_cell_value(0, 3000, 3), Ok("6000".to_string()));
}

/// What is not in the snapshot, but shown with the cells, is there at once.
#[test]
fn links_and_formats_go_back_with_the_cells() {
    let mut model = UserModel::from_model(new_empty_model());
    model.set_user_input(0, 1, 1, "1").unwrap();
    let rule = CfRuleInput::CellIs {
        operator: ValueOperator::GreaterThan,
        formula: "3".to_string(),
        formula2: None,
        format: Dxf::default(),
        stop_if_true: false,
    };
    model.add_conditional_formatting(0, "A1:B2", rule).unwrap();
    let link = "=HYPERLINK(\"https://a.example\",$A$1)";
    model.set_user_input(0, 1, 3, link).unwrap();
    let shown = |model: &UserModel| (model.model.links.len(), model.model.cf_cache.len());
    let before = Snapshot::new(&model, None);
    assert_eq!(shown(&model), (1, 0));
    model.set_user_input(0, 2, 3, link).unwrap();
    model.set_user_input(0, 1, 1, "7").unwrap();
    let after = Snapshot::new(&model, Some(&before));
    assert_eq!(shown(&model), (2, 1));
    assert!(before.restore_cells(&mut model.model).unwrap());
    assert_eq!(shown(&model).1, 0);
    assert!(!model.model.links.contains_key(&(0, 2, 3)));
    model.evaluate();
    assert_eq!(shown(&model), (1, 0));
    assert!(after.restore_cells(&mut model.model).unwrap());
    assert_eq!(shown(&model).1, 1);
    // A link is there once its formula ran.
    model.evaluate();
    assert_eq!(shown(&model), (2, 1));
}

/// The strings of two models start the same and go apart: a snapshot of one is
/// nothing to go by for the other. Nor is one of the texts that an undo took
/// away.
#[test]
fn as_many_strings_are_not_the_same_strings() {
    let texts = |model: &mut UserModel, rows: std::ops::Range<i32>, text: &str| {
        for row in rows {
            model.set_user_input(0, row, 1, &format!("{text} {row}")).unwrap();
        }
    };
    let mut model = UserModel::from_model(new_empty_model());
    texts(&mut model, 1..1000, "one");
    let first = Snapshot::new(&model, None);
    texts(&mut model, 1000..1100, "two");
    let second = Snapshot::new(&model, Some(&first));
    model.restore(&first, "en").unwrap();
    texts(&mut model, 1000..1100, "three");
    let third = Snapshot::new(&model, Some(&second));
    assert!(third == Snapshot::new(&model, None));
    assert!(third != second);

    let mut other = UserModel::from_model(new_empty_model());
    texts(&mut other, 1..1100, "other");
    assert!(Snapshot::new(&other, Some(&second)) == Snapshot::new(&other, None));
}

#[test]
fn texts_typed_after_an_undo_take_the_place_of_others() {
    let mut model = UserModel::from_model(new_empty_model());
    model.set_user_input(0, 1, 1, "one").unwrap();
    let one = Snapshot::new(&model, None);
    model.set_user_input(0, 2, 1, "two").unwrap();
    let two = Snapshot::new(&model, Some(&one));
    model.restore(&one, "en").unwrap();
    model.set_user_input(0, 2, 1, "2nd").unwrap();
    let other = Snapshot::new(&model, Some(&two));
    assert!(other != two);
    for (snapshot, text) in [(&two, "two"), (&other, "2nd")] {
        model.restore(snapshot, "en").unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 2, 1), Ok(text.to_string()));
        assert_eq!(model.get_formatted_cell_value(0, 1, 1), Ok("one".to_string()));
    }
}
