#![allow(clippy::unwrap_used)]

//! pureoffice: totals and criteria answered from what another formula worked
//! out (`functions/running_totals.rs`) are what reading the cells gives.

use crate::model::Model;
use crate::test::util::new_empty_model;

/// Evaluates with the totals, for ranges of any height, or without them.
/// Returns how many formulas used them.
fn evaluate(model: &mut Model, shared: bool) -> u32 {
    model.evaluation.totals.min_rows = if shared { 1 } else { i32::MAX };
    model.evaluate();
    model.evaluation.totals.hits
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

/// Every cell of every sheet, down to the last bit of a number and to where an
/// error comes from.
fn contents(model: &Model) -> Vec<u8> {
    bitcode::encode(&model.workbook.worksheets)
}

/// What differs, for the message.
fn shown(model: &Model) -> Vec<String> {
    let sheet = model.workbook.worksheet(0).unwrap();
    sheet
        .sheet_data
        .cells()
        .map(|(row, column, cell)| format!("{row},{column}: {cell:?}"))
        .collect()
}

fn assert_same(with: &Model, without: &Model, what: &str) {
    if contents(with) != contents(without) {
        for (a, b) in shown(with).iter().zip(&shown(without)) {
            assert_eq!(a, b, "{what}");
        }
        panic!("{what}");
    }
}

const VALUES: [&str; 32] = [
    "1", "2", "3", "0.1", "0.2", "0.3", "0.7", "1e16", "-1e16", "1", "0", "-0.1", "TRUE", "FALSE",
    "apple", "Apple", "pear", "a*", "'2", "'0.30", "'", "", "", "", "=1/0", "=NA()", "=-0.1*0",
    "=0.1+0.2", "=\"\"", "=1E-16", "=1-1E-16", "2024-01-05",
];

const CRITERIA: [&str; 26] = [
    "1", "2", "0.3", "0", "0.1+0.2", "TRUE", "\"apple\"", "\"APPLE\"", "\"a*\"", "\"~a\"", "\"\"",
    "\"=\"", "\"=2\"", "\"=pear\"", "\"<>\"", "\"<>2\"", "\">0.2\"", "\"<=1\"", "\"#N/A\"", "NA()",
    "\"true\"", "\"2024-01-05\"", "\"=0.3\"", "1E-17", "A{r}", "C{n}",
];

const TOTALS: [&str; 34] = [
    "=SUM(A$1:A{n})",
    "=SUM(A$1:A{n})",
    "=SUM(B$1:B{n})",
    "=SUM(A$1:C{n})",
    "=SUM(0,B$1:B{n})",
    "=SUM(-0.1,B$1:B{n},A$1:A{n})",
    "=SUM(B:B)",
    "=AVERAGE(B$1:B{n})",
    "=AVERAGE(0,B$1:B{n},A$1:A{n})",
    "=AVERAGE(B:B)",
    "=COUNT(A$1:A{n},B$1:B{n})",
    "=COUNTA(A$1:A{n})",
    "=COUNTA(A:A,2:2)",
    "=MIN(B$1:B{n})",
    "=MAX(B$1:B{n},A$1:A{n})",
    "=MAX(A:A)+1",
    "=COUNTIF(A$1:A$14,{t})",
    "=COUNTIF(A$1:A$14,{t})",
    "=COUNTIF(A$1:A{n},{t})",
    "=COUNTIF($A$1:$B{n},{t})",
    "=COUNTIF(A:A,{t})",
    "=COUNTIF(2:3,{t})",
    "=COUNTIFS(A$1:A$14,{t},B$1:B$14,{u})",
    "=COUNTIFS(A:A,{t},B:B,{u})",
    "=SUMIF(A$1:A$14,{t},B$1:B$14)",
    "=SUMIF(A$1:A{n},{t},B$1:B{n})",
    "=SUMIF(A$1:A$14,{t})",
    "=SUMIF(A:A,{t},B:B)",
    "=SUMIF(A$1:B$7,{t},B$1:C$7)",
    "=SUMIFS(B$1:B$14,A$1:A$14,{t},C$1:C$14,{u})",
    "=AVERAGEIF(A$1:A$14,{t},B$1:B$14)",
    "=MINIFS(B$1:B$14,A$1:A$14,{t})",
    "=MAXIFS(B$1:B{n},A$1:A{n},{t})",
    "=IFERROR(SUMIF(A$1:A$14,{t},C$1:C$14),0)",
];

fn formula(random: &mut Random, row: usize) -> String {
    let (t, u) = (random.pick(&CRITERIA), random.pick(&CRITERIA));
    let n = if random.below(3) == 0 {
        1 + random.below(18)
    } else {
        row
    };
    random
        .pick(&TOTALS)
        .replace("{t}", t)
        .replace("{u}", u)
        .replace("{n}", &n.to_string())
        .replace("{r}", &(1 + random.below(14)).to_string())
}

#[test]
fn random_sheets_evaluate_the_same_with_and_without_the_totals() {
    // More of them: IRONCALC_TOTALS_SEEDS=20000 cargo test.
    let seeds = std::env::var("IRONCALC_TOTALS_SEEDS").ok().and_then(|n| n.parse().ok());
    let seeds = seeds.unwrap_or(500_u64);
    let mut hits = 0;
    for seed in 1..=seeds {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        // Cells whose formula is an array over an area.
        let mut arrays: Vec<(i32, i32, &str)> = Vec::new();
        let mut cells: Vec<(String, String)> = Vec::new();
        // Formulas before and after the values, and among them: chains,
        // cycles, arrays that spill.
        let arrayed = random.below(4) == 0;
        for row in 1..=14 {
            for column in ["A", "B", "C"] {
                let value = match random.below(16) {
                    0 => format!("=D{}", 1 + random.below(14)),
                    1 => format!("=IFERROR(E{},0)*0.1", 1 + random.below(14)),
                    2 if row > 1 => format!("={column}{}", row - 1),
                    3 if arrayed => format!("=SEQUENCE(1+MOD(D{},4))", 1 + random.below(14)),
                    _ => random.pick(&VALUES).to_string(),
                };
                cells.push((format!("{column}{row}"), value));
            }
            for column in ["D", "E"] {
                cells.push((format!("{column}{row}"), formula(&mut random, row)));
            }
        }
        if arrayed && random.below(2) == 0 {
            arrays.push((3, 2, "=E1:E3*2"));
        }
        let fill = |model: &mut Model| {
            for (cell, value) in &cells {
                if !value.is_empty() {
                    model._set(cell, value);
                }
            }
            for (row, column, value) in &arrays {
                // Refused where it would cut another array.
                let _ = model.set_user_array_formula(0, *row, *column, 1, 3, value);
            }
        };
        let (mut with, mut without) = (new_empty_model(), new_empty_model());
        fill(&mut with);
        fill(&mut without);
        hits += evaluate(&mut with, true);
        assert_eq!(evaluate(&mut without, false), 0);
        assert_same(&with, &without, &format!("seed {seed}: {cells:?}"));
        // And after an edit, with what the last evaluation left behind.
        let cell = format!("{}{}", random.pick(&["A", "B"]), 1 + random.below(14));
        let value = random.pick(&VALUES);
        for model in [&mut with, &mut without] {
            let CellReference { row, column } = position(&cell);
            let _ = model.set_user_input(0, row, column, value.to_string());
        }
        hits += evaluate(&mut with, true);
        evaluate(&mut without, false);
        assert_same(&with, &without, &format!("seed {seed}, {cell}={value}: {cells:?}"));
    }
    assert!(hits as u64 > 10 * seeds, "{hits}");
}

struct CellReference {
    row: i32,
    column: i32,
}

fn position(cell: &str) -> CellReference {
    CellReference {
        row: cell[1..].parse().unwrap(),
        column: (cell.as_bytes()[0] - b'A') as i32 + 1,
    }
}

/// Adds from the first cell on, as SUM does.
fn plain_sum(values: &[f64]) -> f64 {
    values.iter().fold(0.0, |sum, value| sum + value)
}

#[test]
fn a_running_sum_reads_every_row_once() {
    let mut model = new_empty_model();
    let values: Vec<f64> = (1..=200).map(|n| 0.1 * n as f64 - 7.7 / n as f64).collect();
    for (n, value) in values.iter().enumerate() {
        let row = n + 1;
        model._set(&format!("A{row}"), &value.to_string());
        model._set(&format!("B{row}"), &format!("=SUM(A$1:A{row})"));
        model._set(&format!("C{row}"), &format!("=AVERAGE(A$1:A{row})"));
    }
    model.evaluate();
    // The first of 32 rows leaves the note, the next one starts from row 1.
    assert_eq!(model.evaluation.totals.hits, 2 * 169 - 2);
    for row in 1..=200 {
        let sum = plain_sum(&values[..row]);
        for (column, expected) in [(2, sum), (3, sum / row as f64)] {
            let found = model.get_cell_value_by_index(0, row as i32, column).unwrap();
            assert_eq!(found, crate::cell::CellValue::Number(expected), "row {row}");
        }
    }
    // The next evaluation sees the edit.
    model._set("A50", "1000");
    model.evaluate();
    let mut changed = values;
    changed[49] = 1000.0;
    let found = model.get_cell_value_by_index(0, 200, 2).unwrap();
    assert_eq!(found, crate::cell::CellValue::Number(plain_sum(&changed)));
}

#[test]
fn an_error_stops_the_sums_below_it_and_not_the_counts() {
    let mut model = new_empty_model();
    for row in 1..=60 {
        model._set(&format!("A{row}"), if row == 45 { "=1/0" } else { "2" });
        model._set(&format!("B{row}"), &format!("=COUNT(A$1:A{row})"));
        model._set(&format!("C{row}"), &format!("=SUM(A$1:A{row})"));
        model._set(&format!("D{row}"), &format!("=MAX(A$1:A{row})"));
    }
    model.evaluate();
    assert!(model.evaluation.totals.hits > 0);
    for (row, count, sum, max) in
        [(44, "44", "88", "2"), (45, "44", "#DIV/0!", "#DIV/0!"), (60, "59", "#DIV/0!", "#DIV/0!")]
    {
        assert_eq!(model._get_text(&format!("B{row}")), count);
        assert_eq!(model._get_text(&format!("C{row}")), sum);
        assert_eq!(model._get_text(&format!("D{row}")), max);
    }
}

#[test]
fn a_loop_through_the_range_is_found_by_every_formula_on_it() {
    let texts = [false, true].map(|shared| {
        let mut model = new_empty_model();
        for row in 1..=20 {
            model._set(&format!("A{row}"), "1");
            model._set(&format!("B{row}"), &format!("=SUM(A$1:A{row})"));
            model._set(&format!("C{row}"), "=COUNTIF(A$1:A$20,1)");
        }
        model._set("A10", "=B12+C3");
        evaluate(&mut model, shared);
        assert_eq!(model._get_text("A10"), "#CIRC!");
        assert_eq!(model._get_text("B9"), "9");
        contents(&model)
    });
    assert_eq!(texts[0], texts[1]);
}

#[test]
fn whole_columns_follow_an_array_that_spills_below_the_used_area() {
    for shared in [true, false] {
        let mut model = new_empty_model();
        for row in 1..=5 {
            model._set(&format!("A{row}"), &format!("{row}"));
            model._set(&format!("C{row}"), "=MAX(A:A)");
            model._set(&format!("D{row}"), "=COUNTIF(A:A,40)");
            model._set(&format!("E{row}"), "=COUNTA(A:A)");
            model._set(&format!("F{row}"), "=COUNTIF(A:A,\"\")");
        }
        // Runs after them the first time.
        model._set("A6", "=SEQUENCE(40,1,6)");
        evaluate(&mut model, shared);
        for row in 1..=5 {
            assert_eq!(model._get_text(&format!("C{row}")), "45");
            assert_eq!(model._get_text(&format!("D{row}")), "1");
            assert_eq!(model._get_text(&format!("E{row}")), "45");
            assert_eq!(model._get_text(&format!("F{row}")), (1_048_576 - 45).to_string());
        }
        model._set("A6", "=SEQUENCE(3,1,6)");
        evaluate(&mut model, shared);
        assert_eq!(model._get_text("C5"), "8");
        assert_eq!(model._get_text("D5"), "0");
        assert_eq!(model._get_text("F5"), (1_048_576 - 8).to_string());
    }
}

#[test]
fn short_ranges_and_ranges_used_once_are_read() {
    let mut model = new_empty_model();
    for row in 1..=60 {
        model._set(&format!("A{row}"), &format!("{row}"));
        // Not anchored: every formula has a range of its own.
        model._set(&format!("C{row}"), &format!("=SUM(A{row}:A{})", row + 40));
        model._set(&format!("D{row}"), "=SUM($A$1:$A$31)");
        model._set(&format!("E{row}"), &format!("=COUNTIF(A{row}:A{},{row})", row + 40));
        model._set(&format!("F{row}"), "=COUNTIF($A$1:$A$60,\">3\")");
    }
    model.evaluate();
    assert_eq!(model.evaluation.totals.hits, 0);
    assert_eq!(model._get_text("C1"), "861");
    assert_eq!(model._get_text("D9"), "496");
    assert_eq!(model._get_text("E9"), "1");
    assert_eq!(model._get_text("F9"), "57");
}

/// The cells of an array over an area are made when it runs, if they are not
/// there. What was added up before went without them.
#[test]
fn cells_that_an_array_makes_count_from_then_on() {
    let run = |shared: bool| {
        let mut model = new_empty_model();
        model._set("E1", "5");
        model._set("F1", "7");
        for row in 1..=20 {
            model._set(&format!("C{row}"), &format!("=SUM(B$1:B{})", 20 + row));
            model._set(&format!("D{row}"), &format!("=COUNTIF(B$1:B$40,{})", 6 + row % 2));
        }
        model.set_user_array_formula(0, 10, 1, 2, 1, "=E1:F1").unwrap();
        model.evaluate();
        model.workbook.worksheet_mut(0).unwrap().sheet_data.remove_cell(10, 2);
        assert_eq!(evaluate(&mut model, shared) > 0, shared);
        assert_eq!((model._get_text("C2"), model._get_text("C12")), ("0".into(), "7".into()));
        assert_eq!((model._get_text("D3"), model._get_text("D13")), ("0".into(), "1".into()));
        model
    };
    let (mut with, without) = (run(true), run(false));
    assert_same(&with, &without, "an array");
    // Those before it were wrong, and are put right without another edit.
    evaluate(&mut with, true);
    assert_eq!((with._get_text("C2"), with._get_text("D3")), ("7".into(), "1".into()));
}
