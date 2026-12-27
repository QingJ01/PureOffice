#![allow(clippy::unwrap_used)]

//! pureoffice: evaluating what an edit can have changed (`incremental.rs`)
//! leaves the workbook as evaluating everything does.

use crate::cf_types::{CfRuleInput, ValueOperator};
use crate::expressions::types::Area;
use crate::mock_time;
use crate::test::util::new_empty_model;
use crate::types::Dxf;
use crate::UserModel;

pub(super) struct Random(u64);

impl Random {
    pub(super) fn new(seed: u64) -> Random {
        Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub(super) fn below(&mut self, n: i32) -> i32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 8) % n as u64) as i32
    }

    pub(super) fn pick<'b>(&mut self, from: &[&'b str]) -> &'b str {
        from[self.below(from.len() as i32) as usize]
    }
}

const ROWS: i32 = 10;
const COLUMNS: i32 = 6;

const VALUES: [&str; 16] = [
    "1", "2", "3", "5", "0", "-4", "0.1", "TRUE", "FALSE", "x", "Y", "a*", "'2", "2024-01-05", "7",
    "12",
];

/// `{c}` is a cell nearby, `{f}` a fixed one, `{r}` and `{q}` ranges of any
/// kind, `{o}` a cell of the other sheet, `{n}` a small number.
const FORMULAS: [&str; 77] = [
    "={c}",
    "={c}+{c}",
    "={c}*{f}-{n}",
    "=IFERROR({c}+1,{c})",
    "=IFERROR({c}/{c},0)",
    "=IF({c}>1,{c},{c})",
    "=IF({c}>1,HYPERLINK(\"https://a.example/\"&{c},{c}),{c})",
    "=CHOOSE({n},{c},{c},{r})",
    "={c}&{o}",
    "={o}+{c}",
    "=SUM({r})",
    "=SUM({r})",
    "=SUM({r},{q},{o})",
    "=SUM(A$1:{c})",
    "=SUM(A:A)",
    "=SUM(C:D)",
    "=SUM(3:4)",
    "=COUNTA(B:B)",
    "=COUNTIF(A:A,{c})",
    "=ROWS({r})+COLUMNS(A:A)",
    "=ROW()+COLUMN({c})",
    "=AVERAGE({r})",
    "=MAX({r})-MIN({q})",
    "=SUMIF({r},{c},{q})",
    "=SUMIF(A$1:A$8,{c},B$1:B$8)",
    "=SUMIF(A1:A8,{c},B1:B3)",
    "=SUMIF(A1:A3,{c},B1:B8)",
    "=COUNTIF({r},{c})",
    "=COUNTIFS(A$1:A$8,{c},B$1:B$8,\">0\")",
    "=SUMIFS(B$1:B$8,A$1:A$8,{c},C$1:C$8,\"<>\")",
    "=MAXIFS(B$1:B$8,A$1:A$8,{c})",
    "=AVERAGEIF(data,{c})",
    "=VLOOKUP({c},A$1:C$10,{n},FALSE)",
    "=VLOOKUP({c},A:C,2,FALSE)",
    "=INDEX({r},{n})",
    "=MATCH({c},A$1:A$10,0)",
    "=XLOOKUP({c},A$1:A$8,B$1:B$8,\"none\")",
    "=LOOKUP({c},A$1:A$8,B$1:B$8)",
    "=SUM(OFFSET({c},1,0,{n},1))",
    "=OFFSET({c},{n},0)",
    "=INDIRECT(\"A\"&{n})",
    "=SUM(INDIRECT(\"B1:B\"&{c}))",
    "=SUBTOTAL(9,{r})",
    "=ISFORMULA({c})",
    "=FORMULATEXT({c})",
    "=CELL(\"address\",{c})",
    "=CELL(\"contents\",{c})",
    "=SHEET()+SHEETS()",
    "=rate*{c}",
    "=SUM(data)",
    "=SUM(data)+COUNT(whole)",
    "=twice({c})",
    "=LET(x,{c},y,x+{c},x*y)",
    "=LAMBDA(x,x+{c})({c})",
    "=REDUCE(0,{r},LAMBDA(a,b,a+N(b)))",
    "=SUM(MAP({r},LAMBDA(a,N(a)*2)))",
    "=SUMPRODUCT(N(A$1:A$8=1)*1)",
    "=SUMPRODUCT({r})",
    "=@A:A",
    "=@A$1:A$8+1",
    "=@{r}",
    "=@2:2",
    "=SUM({c}:{c})",
    "=SUM({f}:INDEX(A:A,{n}))",
    "=TEXTJOIN(\",\",TRUE,{r})",
    "=NOW()-NOW()+{c}",
    "=ISBLANK({c})",
    "=ISERROR({r})",
    "=NPV(0.1,{r})",
    "=RANK({c},{r})",
    "=LARGE({r},{n})",
    "=COUNTBLANK({r})",
    "=Sheet2!A1:A1",
    "=SUM(Sheet2!A:A)",
    "=SUM(Sheet1!{r})",
    "=NOPE({c})",
    "=Gone!A1+{c}",
];

const ARRAYS: [&str; 10] = [
    "=SEQUENCE({n})",
    "=SEQUENCE({n},2,{c})",
    "=SEQUENCE(IFERROR(MOD({c},4),1)+1)",
    "=FILTER(A$1:B$8,A$1:A$8>{n},\"\")",
    "=UNIQUE({r})",
    "=SORT({r})",
    "={r}",
    "={r}*2",
    "=SUM({c}#)",
    "=TRANSPOSE({r})",
];

fn cell(random: &mut Random, row: i32, column: i32) -> String {
    // Mostly above or to the left: a sheet of nothing but loops shows little.
    let (mut r, mut c) = (1 + random.below(ROWS), 1 + random.below(COLUMNS));
    if random.below(12) != 0 && (r, c) >= (row, column) {
        (r, c) = (1 + random.below(row.min(ROWS)), 1 + random.below(column.min(COLUMNS)));
        if (r, c) == (row, column) {
            r = if row > 1 { row - 1 } else { ROWS + 2 };
        }
    }
    let letter = (b'A' + c as u8 - 1) as char;
    match random.below(6) {
        0 => format!("${letter}{r}"),
        1 => format!("{letter}${r}"),
        _ => format!("{letter}{r}"),
    }
}

fn range(random: &mut Random, row: i32, column: i32) -> String {
    match random.below(8) {
        0 => "A$1:A$8".to_string(),
        1 => "$A$1:$B$5".to_string(),
        2 => format!("{}:{}", cell(random, row, column), cell(random, row, column)),
        3 => format!("B${}:B{}", 1 + random.below(3), 1 + random.below(ROWS)),
        // Wholly above the cell, or elsewhere.
        _ if row > 1 => {
            let letter = (b'A' + random.below(COLUMNS) as u8) as char;
            format!("{letter}{}:{letter}{}", 1 + random.below(row - 1), row - 1)
        }
        _ => "H1:I3".to_string(),
    }
}

fn formula(random: &mut Random, row: i32, column: i32, arrays: bool) -> String {
    let mut text = if arrays && random.below(5) == 0 {
        random.pick(&ARRAYS).to_string()
    } else {
        random.pick(&FORMULAS).to_string()
    };
    while let Some(at) = text.find('{') {
        let value = match &text[at..at + 3] {
            "{c}" => cell(random, row, column),
            "{f}" => format!("$A${}", 1 + random.below(ROWS)),
            "{o}" => format!("Sheet2!{}", cell(random, row, column)),
            "{n}" => (1 + random.below(4)).to_string(),
            _ => range(random, row, column),
        };
        text.replace_range(at..at + 3, &value);
    }
    text
}

fn area(random: &mut Random, sheet: u32) -> Area {
    let (row, column) = (1 + random.below(ROWS), 1 + random.below(COLUMNS));
    Area {
        sheet,
        row,
        column,
        width: 1 + random.below(COLUMNS - column + 1),
        height: 1 + random.below(ROWS - row + 1),
    }
}

fn shown(area: &Area) -> String {
    let Area {
        sheet,
        row,
        column,
        width,
        height,
    } = area;
    format!("{sheet}!{row},{column} {height}x{width}")
}

fn input(random: &mut Random, model: &mut UserModel, sheet: u32, arrays: bool) -> String {
    let (row, column) = (1 + random.below(ROWS), 1 + random.below(COLUMNS));
    let value = match random.below(10) {
        0 => String::new(),
        1..=4 => random.pick(&VALUES).to_string(),
        _ => formula(random, row, column, arrays),
    };
    let _ = model.set_user_input(sheet, row, column, &value);
    format!("{sheet}!{row},{column} = {value}")
}

/// One edit of any kind. Refused ones do nothing, which is fine.
pub(super) fn edit(random: &mut Random, model: &mut UserModel, arrays: bool) -> String {
    let sheets = model.get_worksheets_properties().len() as i32;
    let sheet = random.below(sheets) as u32;
    let (row, column) = (1 + random.below(ROWS), 1 + random.below(COLUMNS));
    match random.below(61) {
        0..=31 => input(random, model, sheet, arrays),
        60 if arrays => {
            let (area, text) = (area(random, sheet), formula(random, row, column, true));
            let _ = model.set_user_array_formula(
                sheet,
                area.row,
                area.column,
                area.width,
                area.height,
                &text,
            );
            format!("{{{text}}} in {}", shown(&area))
        }
        32..=34 => {
            let area = area(random, sheet);
            let _ = model.range_clear_contents(&area);
            format!("clear {}", shown(&area))
        }
        35 => {
            let area = area(random, sheet);
            let _ = model.range_clear_all(&area);
            format!("clear all {}", shown(&area))
        }
        36..=38 => {
            // Several edits, one evaluation.
            model.pause_evaluation();
            let mut done = Vec::new();
            for _ in 0..1 + random.below(8) {
                done.push(input(random, model, sheet, arrays));
            }
            model.resume_evaluation();
            model.evaluate();
            format!("together {done:?}")
        }
        39..=41 => {
            let source = Area {
                sheet,
                row,
                column,
                width: 1,
                height: 1,
            };
            let _ = model.auto_fill_rows(&source, ROWS + random.below(3));
            format!("fill {}", shown(&source))
        }
        42..=44 => {
            let from = area(random, sheet);
            let last = (from.row + from.height - 1, from.column + from.width - 1);
            let cut = random.below(2) == 0;
            let _ = model.set_selected_sheet(sheet);
            let _ = model.set_selected_cell(from.row, from.column);
            let _ = model.set_selected_range(from.row, from.column, last.0, last.1);
            let copied = model.copy_to_clipboard().unwrap();
            let to = random.below(sheets) as u32;
            let _ = model.set_selected_sheet(to);
            let _ = model.set_selected_cell(row, column);
            if model.paste_from_clipboard(sheet, copied.range, &copied.data, cut).is_err() {
                // Some of it may be there.
                model.evaluate();
            }
            format!("paste {} to {to}!{row},{column}, cut: {cut}", shown(&from))
        }
        45..=48 => {
            let _ = model.undo();
            "undo".to_string()
        }
        49 | 50 => {
            let _ = model.redo();
            "redo".to_string()
        }
        51 => {
            let _ = model.set_rows_hidden(sheet, row, row + 1, random.below(2) == 0);
            model.evaluate();
            format!("hide {sheet}!{row}")
        }
        52 => {
            let n = 1 + random.below(2);
            let _ = match random.below(6) {
                0 => model.insert_rows(sheet, row, n),
                1 => model.delete_rows(sheet, row, n),
                2 => model.insert_columns(sheet, column, n),
                3 => model.delete_columns(sheet, column, n),
                4 => model.move_rows_action(sheet, row, n, 2),
                _ => model.move_columns_action(sheet, column, n, 1),
            };
            format!("rows or columns of {sheet} at {row},{column}")
        }
        53 => {
            let _ = match random.below(5) {
                0 => model.new_sheet(),
                1 if sheets > 2 => model.delete_sheet(sheet),
                2 => model.duplicate_sheet(sheet),
                3 => model.move_sheet(sheet, 0),
                _ => model.rename_sheet(sheet, random.pick(&["Sheet1", "Sheet2", "Gone"])),
            };
            format!("sheets, {sheet}")
        }
        54 => {
            let formula = random.pick(&["Sheet1!$A$2", "Sheet1!$B$1", "Sheet2!$A$1"]);
            let _ = model.update_defined_name("rate", None, "rate", None, formula);
            format!("rate = {formula}")
        }
        55 => {
            let other = if random.below(3) == 0 { "HYPERLINK(\"b\",2)" } else { "1" };
            let rule = CfRuleInput::Formula {
                formula: format!("={}>{other}", cell(random, 1, 1)),
                format: Dxf::default(),
                stop_if_true: false,
            };
            let _ = model.add_conditional_formatting(sheet, "A1:C6", rule);
            model.evaluate();
            "conditional format".to_string()
        }
        56 => {
            let area = area(random, sheet);
            let _ = model.merge_cells(&area);
            model.evaluate();
            format!("merge {}", shown(&area))
        }
        57 => {
            let _ = model.set_locale(random.pick(&["en", "de"]));
            let _ = model.set_timezone(random.pick(&["UTC", "Asia/Tokyo"]));
            "locale".to_string()
        }
        58 => {
            // Like calculation by hand: edits, and results only for new ones.
            model.pause_evaluation();
            let done = input(random, model, sheet, arrays);
            model.evaluate_pending();
            let more = input(random, model, sheet, arrays);
            model.resume_evaluation();
            model.evaluate();
            format!("by hand {done}, {more}")
        }
        _ => {
            model.evaluate();
            "again".to_string()
        }
    }
}

/// The cells on a loop, and the arrays that find no room. As long as there is
/// one everything is evaluated. So most workbooks start without, and most edits
/// that make one are taken back.
fn in_the_way(model: &UserModel) -> Vec<(u32, i32, i32)> {
    let evaluation = &model.model.evaluation;
    let blocked = (evaluation.anchor_order.iter())
        .filter(|anchor| model.model.is_blocked_array(**anchor))
        .map(|anchor| (anchor.sheet, anchor.row, anchor.column));
    evaluation.circular.iter().copied().chain(blocked).collect()
}

pub(super) fn clear_the_way(model: &mut UserModel) {
    loop {
        let cells = in_the_way(model);
        if cells.is_empty() {
            return;
        }
        model.pause_evaluation();
        for (sheet, row, column) in cells {
            let _ = model.set_user_input(sheet, row, column, "3");
        }
        model.resume_evaluation();
        model.evaluate();
    }
}

pub(super) fn workbook(random: &mut Random, arrays: bool) -> UserModel<'static> {
    let mut model = UserModel::from_model(new_empty_model());
    model.pause_evaluation();
    model.new_sheet().unwrap();
    model.new_defined_name("rate", None, "Sheet1!$A$1").unwrap();
    model.new_defined_name("data", None, "Sheet1!$A$1:$A$8").unwrap();
    model.new_defined_name("whole", None, "Sheet1!$C:$C").unwrap();
    model.new_defined_name("twice", None, "=LAMBDA(x,x*2+Sheet1!$B$1)").unwrap();
    for sheet in 0..2 {
        for row in 1..=ROWS {
            for column in 1..=COLUMNS {
                let value = match random.below(10) {
                    0 | 1 => continue,
                    2..=4 if arrays => continue,
                    2..=5 => random.pick(&VALUES).to_string(),
                    _ => formula(random, row, column, arrays),
                };
                let _ = model.set_user_input(sheet, row, column, &value);
            }
        }
        let rule = CfRuleInput::CellIs {
            operator: ValueOperator::GreaterThan,
            formula: "=B2".to_string(),
            formula2: None,
            format: Dxf::default(),
            stop_if_true: false,
        };
        model.add_conditional_formatting(sheet, "A1:F10", rule).unwrap();
    }
    model.resume_evaluation();
    model.evaluate();
    model
}

#[test]
fn random_edits_leave_what_a_full_evaluation_does() {
    // More of them: IRONCALC_INCREMENTAL_SEEDS=5000 cargo test.
    let seeds = std::env::var("IRONCALC_INCREMENTAL_SEEDS").ok().and_then(|n| n.parse().ok());
    let seeds = seeds.unwrap_or(60_u64);
    let first = std::env::var("IRONCALC_INCREMENTAL_FIRST").ok().and_then(|n| n.parse().ok());
    let first = first.unwrap_or(1_u64);
    let (mut partial, mut all) = (0, 0);
    for seed in first..first + seeds {
        let mut random = Random::new(seed);
        let arrays = random.below(3) == 0;
        let messy = random.below(5) == 0;
        let mut model = workbook(&mut random, arrays);
        if !messy {
            clear_the_way(&mut model);
        }
        let mut done = Vec::new();
        for _ in 0..30 {
            if !messy && !in_the_way(&model).is_empty() && random.below(4) != 0 {
                let _ = model.undo();
                done.push("take it back".to_string());
            } else {
                done.push(edit(&mut random, &mut model, arrays));
            }
            // `evaluate` checks this itself under test, but only where it knows
            // that it left something out.
            let mut full = model.model.copy();
            full.evaluate_all();
            let same = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                model.model.assert_same_results(&full)
            }));
            assert!(same.is_ok(), "seed {seed}, after {:#?}", &done[done.len().max(4) - 4..]);
            all += 1;
            partial += model.model.evaluation.formulas_run.is_some() as u64;
        }
    }
    assert!(partial * 4 > all, "{partial} of {all} evaluations were partial");
}

/// How many formulas the last evaluation ran, `None` if all of them.
fn run(model: &UserModel) -> Option<usize> {
    model.model.evaluation.formulas_run
}

fn set(model: &mut UserModel, row: i32, column: i32, value: &str) -> Option<usize> {
    model.set_user_input(0, row, column, value).unwrap();
    run(model)
}

fn shows(model: &UserModel, row: i32, column: i32) -> String {
    model.get_formatted_cell_value(0, row, column).unwrap()
}

/// A column of numbers and three of formulas, evaluated.
fn filled(rows: i32) -> UserModel<'static> {
    let mut model = UserModel::from_model(new_empty_model());
    model.pause_evaluation();
    for row in 1..=rows {
        set(&mut model, row, 1, &row.to_string());
        set(&mut model, row, 2, &format!("=A{row}*2"));
        set(&mut model, row, 3, &format!("=B{row}+1"));
        set(&mut model, row, 4, &format!("=SUM(C{}:C{row})", (row - 2).max(1)));
    }
    model.resume_evaluation();
    model.evaluate();
    assert_eq!(run(&model), None);
    model
}

#[test]
fn an_edit_runs_what_depends_on_it() {
    let mut model = filled(200);
    // B and C of the row, and D of three.
    assert_eq!(set(&mut model, 50, 1, "7"), Some(5));
    assert_eq!(shows(&model, 52, 4), (15 + 103 + 105).to_string());
    // A formula, and one less.
    assert_eq!(set(&mut model, 50, 1, "=A49+A200"), Some(6));
    assert_eq!(set(&mut model, 200, 1, "1"), Some(3 + 6));
    assert_eq!(set(&mut model, 60, 2, "0"), Some(4));
    assert_eq!(set(&mut model, 60, 1, "9"), Some(0));
    // Nothing reads column F, until something does.
    assert_eq!(set(&mut model, 3, 6, "8"), Some(0));
    assert_eq!(set(&mut model, 1, 7, "=SUM(F1:F5)"), Some(1));
    assert_eq!(set(&mut model, 4, 6, "8"), Some(1));
    assert_eq!(shows(&model, 1, 7), "16");
    model.evaluate();
    assert_eq!(run(&model), Some(0));
    // Everything reads this one. It is a lot, but not many.
    for row in 1..=200 {
        model.pause_evaluation();
        set(&mut model, row, 8, &format!("=G$1+A{row}"));
        model.resume_evaluation();
    }
    model.evaluate();
    assert_eq!(set(&mut model, 4, 6, "9"), Some(201));
}

#[test]
fn whole_columns_follow_the_used_area() {
    let mut model = filled(20);
    set(&mut model, 1, 6, "=SUM(A:A)");
    set(&mut model, 2, 6, "=COUNTBLANK(H1:H9)+COUNTA(4:4)");
    assert_eq!(shows(&model, 1, 6), "210");
    // Below everything there is, and to the right.
    set(&mut model, 5000, 1, "1000");
    assert_eq!(shows(&model, 1, 6), "1210");
    set(&mut model, 4, 300, "1");
    assert_eq!(shows(&model, 2, 6), "14");
    set(&mut model, 5000, 1, "");
    assert_eq!(shows(&model, 1, 6), "210");
    set(&mut model, 9000, 1, "5");
    assert_eq!(shows(&model, 1, 6), "215");
    // This one shows how far down cells are used.
    set(&mut model, 3, 6, "=LEN(TEXTJOIN(\"-\",FALSE,A:A))");
    let before = shows(&model, 3, 6);
    assert_eq!(set(&mut model, 9500, 9, "x"), Some(3));
    assert_ne!(shows(&model, 3, 6), before);
}

#[test]
fn a_column_of_formulas_grows_both_ways() {
    let mut model = filled(100);
    for row in [50, 49, 51, 45, 30, 80, 100, 1, 99, 2] {
        assert_eq!(set(&mut model, row, 6, &format!("=A{row}*3")), Some(1));
        for row in [row, 50] {
            assert!(set(&mut model, row, 1, &(row + 1000).to_string()).is_some());
            assert_eq!(shows(&model, row, 6), (3 * (row + 1000)).to_string());
        }
    }
}

#[test]
fn what_does_not_depend_on_cells_runs_every_time() {
    let mut model = filled(20);
    mock_time::set_mock_time(1_700_000_000_000);
    set(&mut model, 1, 6, "=NOW()");
    set(&mut model, 2, 6, "=F1*2");
    set(&mut model, 3, 6, "=RAND()");
    set(&mut model, 4, 6, "=F3");
    set(&mut model, 5, 6, "=OFFSET(A1,A19,0)");
    set(&mut model, 6, 6, "=INDIRECT(\"A\"&3+4)");
    set(&mut model, 7, 6, "=SUBTOTAL(109,A1:A3)");
    let before = [1, 2, 3].map(|row| shows(&model, row, 6));
    assert_eq!(shows(&model, 7, 6), "6");
    mock_time::set_mock_time(1_800_000_000_000);
    model.set_rows_hidden(0, 2, 2, true).unwrap();
    // The cell is read by none of them.
    assert_eq!(set(&mut model, 9, 9, "1"), Some(7));
    for (row, before) in before.iter().enumerate() {
        assert_ne!(shows(&model, row as i32 + 1, 6), *before);
    }
    assert_eq!(shows(&model, 3, 6), shows(&model, 4, 6));
    assert_eq!(shows(&model, 7, 6), "4");
    // What they read is not in their text.
    set(&mut model, 20, 1, "77");
    assert_eq!(shows(&model, 5, 6), "77");
    set(&mut model, 7, 1, "78");
    assert_eq!(shows(&model, 6, 6), "78");
    mock_time::set_mock_time(1_667_906_008_578);
}

#[test]
fn everything_runs_when_more_than_cells_changed() {
    type Edit = fn(&mut UserModel) -> Result<(), String>;
    let edits: [(&str, Edit); 12] = [
        ("insert rows", |m| m.insert_rows(0, 2, 1)),
        ("delete rows", |m| m.delete_rows(0, 2, 1)),
        ("insert columns", |m| m.insert_columns(0, 2, 1)),
        ("delete columns", |m| m.delete_columns(0, 9, 1)),
        ("move rows", |m| m.move_rows_action(0, 2, 1, 1)),
        ("move columns", |m| m.move_columns_action(0, 2, 1, 1)),
        ("new sheet", |m| m.new_sheet()),
        ("rename", |m| m.rename_sheet(0, "Other")),
        ("locale", |m| m.set_locale("de")),
        ("time zone", |m| m.set_timezone("Asia/Tokyo")),
        ("array", |m| m.set_user_input(0, 1, 9, "=SEQUENCE(3)")),
        ("loop", |m| m.set_user_input(0, 1, 1, "=D1")),
    ];
    for (what, edit) in edits {
        let mut model = filled(20);
        assert_eq!(set(&mut model, 5, 1, "7"), Some(5));
        edit(&mut model).unwrap();
        assert_eq!(run(&model), None, "{what}");
    }
    // Until an array has room, and a loop is gone, it stays that way.
    let mut model = filled(20);
    set(&mut model, 2, 9, "1");
    assert_eq!(set(&mut model, 1, 9, "=SEQUENCE(3)"), None);
    assert_eq!(shows(&model, 1, 9), "#SPILL!");
    assert_eq!(set(&mut model, 5, 1, "8"), None);
    assert_eq!(set(&mut model, 2, 9, ""), None);
    assert_eq!(shows(&model, 3, 9), "3");
    assert_eq!(set(&mut model, 5, 1, "9"), Some(5));
    assert_eq!(set(&mut model, 1, 1, "=D1"), None);
    assert_eq!(set(&mut model, 5, 1, "8"), None);
    assert_eq!(set(&mut model, 1, 1, "1"), None);
    assert_eq!(set(&mut model, 5, 1, "9"), Some(5));
}

#[test]
fn links_come_and_go_with_the_formula() {
    let mut model = filled(20);
    set(&mut model, 1, 6, "=IF(A1>1,HYPERLINK(\"https://a.example\",\"a\"),2)");
    let links = |model: &UserModel| model.model.links.len();
    assert_eq!(links(&model), 0);
    assert_eq!(set(&mut model, 1, 1, "2"), Some(6));
    assert_eq!(links(&model), 1);
    assert_eq!(set(&mut model, 2, 1, "5"), Some(5));
    assert_eq!(links(&model), 1);
    set(&mut model, 1, 6, "2");
    assert_eq!(links(&model), 0);
}

/// Bytes for each formula of a sheet, where the rows have the same formulas,
/// and where every cell has one of its own.
fn weight(rows: i32, own: bool) -> usize {
    let mut model = UserModel::from_model(new_empty_model());
    model.pause_evaluation();
    for row in 1..=rows {
        set(&mut model, row, 1, "1");
        let formula = if own {
            format!("=$A${row}*{row}+$A$1")
        } else {
            format!("=A{row}*2+A$1")
        };
        set(&mut model, row, 2, &formula);
    }
    model.resume_evaluation();
    model.evaluate();
    set(&mut model, 2, 1, "2");
    let dependencies = model.model.dependencies().unwrap();
    assert_eq!(dependencies.count, rows as usize);
    dependencies.size()
}

#[test]
fn dependencies_weigh_little() {
    // The same however many rows there are.
    assert!(weight(3000, false) < 2000);
    assert!(weight(3000, true) < 3000 * 500);
}

#[test]
#[ignore = "a measurement"]
#[allow(clippy::print_stdout)]
fn weight_of_the_dependencies() {
    for rows in [1000, 10_000, 50_000] {
        println!("{rows}: {} filled, {} of their own", weight(rows, false), weight(rows, true));
    }
}
