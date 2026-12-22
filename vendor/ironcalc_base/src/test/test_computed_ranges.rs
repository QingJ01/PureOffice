#![allow(clippy::unwrap_used)]

use crate::cf_types::CfRuleInput;
use crate::test::util::new_empty_model;
use crate::types::Dxf;

// pureoffice: what a formula reads is not always in its text.
#[test]
fn ranges_known_only_when_evaluated_are_noted() {
    let mut model = new_empty_model();
    model.add_sheet("Other").unwrap();
    model._set("A1", "2");
    model._set("B1", "=SUM(OFFSET(D1,A1,0,2,1))");
    model._set("B2", "=INDIRECT(\"Other!C\"&A1)");
    model._set("B3", "=SUM(D1:OFFSET(E1,1,0))");
    model._set("B4", "=IF(A1>2,INDIRECT(\"F1\"),SUM(D1:D9))");
    model._set("B5", "=OFFSET(G1,1,0)+1");
    model
        .add_conditional_formatting(
            0,
            "B1:B5",
            CfRuleInput::Formula {
                formula: "INDIRECT(\"H1\")>0".to_string(),
                format: Dxf::default(),
                stop_if_true: false,
            },
        )
        .unwrap();
    let noted = |model: &mut crate::Model, on: bool| {
        let mut list: Vec<_> = model
            .watch_computed_ranges(on)
            .into_iter()
            .map(|(cell, left, right)| {
                let corners = [left.row, left.column, right.row, right.column];
                assert_eq!((cell.sheet, cell.column, left.sheet), (0, 2, right.sheet));
                (cell.row, left.sheet, corners)
            })
            .collect();
        list.sort_unstable();
        list
    };
    model.evaluate();
    assert_eq!(noted(&mut model, true), []);
    model.evaluate();
    let first = [
        (1, 0, [3, 4, 4, 4]),
        (2, 1, [2, 3, 2, 3]),
        (3, 0, [1, 4, 2, 5]),
        (3, 0, [2, 5, 2, 5]),
        (5, 0, [2, 7, 2, 7]),
    ];
    assert_eq!(noted(&mut model, true), first);
    // Both what it read before and what it reads now, until asked.
    model.evaluate();
    model._set("A1", "3");
    model.evaluate();
    let both = noted(&mut model, false);
    assert!(first.iter().all(|r| both.contains(r)));
    assert!(both.contains(&(4, 0, [1, 6, 1, 6])));
    assert!(both.contains(&(2, 1, [3, 3, 3, 3])));
    model.evaluate();
    assert_eq!(noted(&mut model, false), []);
}
