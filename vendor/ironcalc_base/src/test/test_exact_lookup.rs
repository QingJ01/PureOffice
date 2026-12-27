#![allow(clippy::unwrap_used)]

//! pureoffice: lookups answered from an index (`functions/exact_lookup.rs`)
//! give what searching gives.

use crate::model::Model;
use crate::test::util::new_empty_model;

/// Evaluates with the index, for vectors of any length, or without it.
/// Returns how many lookups it answered.
fn evaluate(model: &mut Model, indexed: bool) -> u32 {
    model.evaluation.lookups.min_length = if indexed { 1 } else { usize::MAX };
    model.evaluate();
    model.evaluation.lookups.hits
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn pick<'b>(&mut self, from: &[&'b str]) -> &'b str {
        from[self.below(from.len())]
    }
}

/// Every cell that has something, as text.
fn contents(model: &Model) -> Vec<(i32, i32, String)> {
    let sheet = model.workbook.worksheet(0).unwrap();
    let cells: Vec<(i32, i32)> = sheet.sheet_data.cells().map(|(r, c, _)| (r, c)).collect();
    cells
        .into_iter()
        .map(|(row, column)| {
            (
                row,
                column,
                model.get_formatted_cell_value(0, row, column).unwrap(),
            )
        })
        .collect()
}

const KEYS: [&str; 20] = [
    "1", "2", "3", "1.5", "0", "-4", "0.3", "TRUE", "FALSE", "apple", "Apple", "pear", "a*", "p?ar",
    "~*", "", "", "'1", "ß", "ss",
];

const LOOKUPS: [&str; 14] = [
    "=VLOOKUP({t},$A$1:$B$12,2,FALSE)",
    "=VLOOKUP({t},$A$1:$B$12,2,FALSE)",
    "=VLOOKUP({t},$A$1:$B$12,2)",
    "=HLOOKUP({t},$A$1:$L$2,2,FALSE)",
    "=MATCH({t},$A$1:$A$12,0)",
    "=MATCH({t},$A$1:$A$12,1)",
    "=MATCH({t},$A$1:$L$1,0)",
    "=XMATCH({t},$A$1:$A$12)",
    "=XMATCH({t},$A$1:$A$12,0,-1)",
    "=XMATCH({t},$A$1:$A$12,2)",
    "=XLOOKUP({t},$A$1:$A$12,$B$1:$B$12,\"none\")",
    "=XLOOKUP({t},$A$1:$A$12,$B$1:$B$12,\"none\",0,-1)",
    "=XLOOKUP({t},$A:$A,$B:$B)",
    "=IFERROR(MATCH({t},$B$1:$B$12,0),0)",
];

#[test]
fn random_sheets_evaluate_the_same_with_and_without_the_index() {
    // More of them: IRONCALC_LOOKUP_SEEDS=20000 cargo test.
    let seeds = std::env::var("IRONCALC_LOOKUP_SEEDS").ok().and_then(|n| n.parse().ok());
    let mut hits = 0;
    for seed in 1..=seeds.unwrap_or(600_u64) {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut sheet: Vec<(String, String)> = Vec::new();
        for row in 1..=12 {
            for column in ["A", "B"] {
                let value = match random.below(12) {
                    // Formulas among the values: chains, cycles, arrays that spill.
                    0 => format!("=A{}+1", 1 + random.below(12)),
                    1 => format!("=D{}", 1 + random.below(20)),
                    2 => format!("=B{}&\"\"", 1 + random.below(12)),
                    3 if random.below(3) == 0 => {
                        format!("=SEQUENCE(1+MOD(D{},4))", 1 + random.below(20))
                    }
                    _ => random.pick(&KEYS).to_string(),
                };
                sheet.push((format!("{column}{row}"), value));
            }
        }
        for column in ["C", "F", "G", "H"] {
            sheet.push((format!("{column}1"), random.pick(&KEYS).to_string()));
        }
        for row in 1..=20 {
            let target = match random.below(3) {
                0 => format!("A{}", 1 + random.below(12)),
                1 => format!("B{}", 1 + random.below(14)),
                _ => random
                    .pick(&["1", "0", "2", "TRUE", "FALSE", "\"apple\"", "\"a*\"", "\"\"", "0.1+0.2"])
                    .to_string(),
            };
            let formula = random.pick(&LOOKUPS).replace("{t}", &target);
            sheet.push((format!("D{row}"), formula));
        }
        let fill = |model: &mut Model| {
            for (cell, value) in &sheet {
                if !value.is_empty() {
                    model._set(cell, value);
                }
            }
        };
        let (mut with, mut without) = (new_empty_model(), new_empty_model());
        fill(&mut with);
        fill(&mut without);
        hits += evaluate(&mut with, true);
        assert_eq!(evaluate(&mut without, false), 0);
        assert_eq!(contents(&with), contents(&without), "seed {seed}: {sheet:?}");
        // And after an edit, with what the last evaluation left behind.
        let (cell, value) = (format!("A{}", 1 + random.below(12)), random.pick(&KEYS));
        for model in [&mut with, &mut without] {
            model._set(&cell, value);
        }
        hits += evaluate(&mut with, true);
        evaluate(&mut without, false);
        assert_eq!(contents(&with), contents(&without), "seed {seed}, {cell}={value}: {sheet:?}");
    }
    assert!(hits > 2000, "{hits}");
}

#[test]
fn a_column_of_lookups_searches_twice_and_asks_the_index_after_that() {
    let mut model = new_empty_model();
    for row in 1..=100 {
        model._set(&format!("A{row}"), &format!("{}", (row * 37) % 101));
        model._set(&format!("B{row}"), &format!("{row}"));
        model._set(&format!("D{row}"), &format!("=VLOOKUP({row},$A$1:$B$100,2,FALSE)"));
    }
    model.evaluate();
    assert_eq!(model.evaluation.lookups.hits, 98);
    for row in 1..=100 {
        let at: i32 = model._get_text(&format!("D{row}")).parse().unwrap();
        assert_eq!((at * 37) % 101, row);
    }
    // The next evaluation sees the edit.
    model._set("A50", "1000");
    model._set("D1", "=VLOOKUP(1000,$A$1:$B$100,2,FALSE)");
    model.evaluate();
    assert_eq!(model._get_text("D1"), "50");
    assert_eq!(model._get_text(&format!("D{}", (50 * 37) % 101)), "#N/A");
}

#[test]
fn short_ranges_and_ranges_used_once_have_no_index() {
    let mut model = new_empty_model();
    for row in 1..=60 {
        model._set(&format!("A{row}"), &format!("{row}"));
        // Not anchored: every formula has a range of its own.
        model._set(&format!("C{row}"), &format!("=MATCH({row},A{row}:A{},0)", row + 40));
        model._set(&format!("D{row}"), &format!("=MATCH({row},$A$1:$A$31,0)"));
    }
    model.evaluate();
    assert_eq!(model.evaluation.lookups.hits, 0);
    assert_eq!(model._get_text("C7"), "1");
    assert_eq!(model._get_text("D31"), "31");
    assert_eq!(model._get_text("D32"), "#N/A");
}

#[test]
fn whole_columns_follow_an_array_that_spills_below_the_used_area() {
    for indexed in [true, false] {
        let mut model = new_empty_model();
        for row in 1..=5 {
            model._set(&format!("A{row}"), &format!("{row}"));
            model._set(&format!("C{row}"), "=XMATCH(40,A:A)");
            model._set(&format!("D{row}"), "=XLOOKUP(40,A:A,A:A)");
        }
        // Runs after the lookups the first time.
        model._set("A6", "=SEQUENCE(40,1,6)");
        evaluate(&mut model, indexed);
        for row in 1..=5 {
            assert_eq!(model._get_text(&format!("C{row}")), "40");
            assert_eq!(model._get_text(&format!("D{row}")), "40");
        }
        model._set("A6", "=SEQUENCE(3,1,6)");
        evaluate(&mut model, indexed);
        assert_eq!(model._get_text("C5"), "#N/A");
    }
}

#[test]
fn a_loop_through_the_searched_range_is_not_indexed() {
    let shown = [false, true].map(|indexed| {
        let mut model = new_empty_model();
        for row in 1..=10 {
            model._set(&format!("A{row}"), &format!("{row}"));
        }
        // A5 needs D1 to D3, which read A5.
        model._set("A5", "=D1+D2+D3");
        for row in 1..=8 {
            model._set(&format!("D{row}"), "=MATCH(3,$A$1:$A$10,0)");
        }
        evaluate(&mut model, indexed);
        assert_eq!(model._get_text("A5"), "#CIRC!");
        assert_eq!(model._get_text("D1"), "#CIRC!");
        assert_eq!(model._get_text("D8"), "3");
        contents(&model)
    });
    assert_eq!(shown[0], shown[1]);
}
