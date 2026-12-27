//! The history against the plain one it stands for: a list of whole copies.
//! And, on the way, what an edit evaluates against a full evaluation.

use super::*;
use crate::{UserModel, autofilter::Cmp, calcmode::CalcMode, tables::TableFlag};
use pureoffice_opc::chart::ChartKind;

struct Random(u64);

impl Random {
    fn new(seed: u64) -> Self { Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1) }
    fn below(&mut self, n: i32) -> i32 {
        self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17;
        ((self.0 >> 8) % n as u64) as i32
    }
    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str { from[self.below(from.len() as i32) as usize] }
    fn cell(&mut self) -> (i32, i32) { (1 + self.below(9), 1 + self.below(6)) }
    fn name(&mut self) -> String { let (r, c) = self.cell(); format!("{}{r}", crate::column_name(c)) }
    fn rect(&mut self) -> (i32, i32, i32, i32) { let ((a, b), (c, d)) = (self.cell(), self.cell()); (a.min(c), b.min(d), a.max(c), b.max(d)) }
}

/// Everything a state is, copied.
struct Plain { workbook: calc::types::Workbook, extras: Extras, sheet: u32, cell: (i32, i32) }

impl Plain {
    fn of(wb: &Workbook) -> Self {
        let (_, r, c) = wb.model.get_selected_cell();
        Self { workbook: wb.model.get_model().workbook.clone(), extras: Extras::of(wb), sheet: wb.model.get_selected_sheet(), cell: (r, c) }
    }
    /// Down to the bit where the order of a map cannot make a difference.
    fn bytes(workbook: &calc::types::Workbook) -> Option<Vec<u8>> {
        if workbook.tables.len() > 1 || workbook.worksheets.iter().any(|w| w.links.len() > 1) { return None }
        UserModel::from_model(calc::Model::from_workbook(workbook.clone(), LANG).ok()?).to_bytes().into()
    }
    fn same_document(&self, other: &Self) -> bool { self.workbook == other.workbook && self.extras == other.extras }
    fn check(&self, wb: &Workbook, what: &str) {
        let now = Self::of(wb);
        assert!(self.workbook == now.workbook, "{what}");
        assert!(Self::bytes(&self.workbook) == Self::bytes(&now.workbook), "{what}");
        assert!(self.extras == now.extras, "{what}");
        assert_eq!((self.sheet, self.cell), (now.sheet, now.cell), "{what}");
    }
}

const VALUES: [&str; 12] = ["1", "2", "3", "0", "-5", "7.5", "East", "West", "TRUE", "2024-01-05", "12", "text"];
const FORMULAS: [&str; 22] = [
    "={c}+1", "={c}*{c}", "=SUM(A$1:{c})", "=SUM({c}:{c})", "=IF({c}>2,{c},{c})", "=COUNTIF(A$1:A$9,{c})", "=SUMIF(A$1:A$9,{c},B$1:B$9)", "=IFERROR({c}/{c},0)",
    "=VLOOKUP({c},A$1:C$9,2,FALSE)", "=SUM(A:A)", "=total*2", "=INDEX(A:B,{n},1)", "=SEQUENCE({n})", "=SUM(Sheet1!{c}:{c})", "=TODAY()", "=OFFSET({c},1,0)", "=INDIRECT(\"B\"&{n})",
    "=SUBTOTAL(9,A1:A9)", "=HYPERLINK(\"https://a.example/\"&{c},\"x\")", "=SUM(Table1[Column1])", "=MAX(A$1:B{n})", "={c}&\"-\"&{c}",
];

fn input(random: &mut Random) -> String {
    if random.below(2) == 0 { return random.pick(&VALUES).into() }
    let mut f = random.pick(&FORMULAS).to_string();
    while let Some(at) = f.find("{c}") { f.replace_range(at..at + 3, &random.name()); }
    f.replace("{n}", &(1 + random.below(4)).to_string())
}

/// One edit through what the app calls. Some are refused, which is an edit that
/// does nothing.
fn edit(random: &mut Random, wb: &mut Workbook) -> String {
    let sheet = random.below(wb.sheet_names().len() as i32) as u32;
    let _ = wb.model.set_selected_sheet(sheet);
    let ((r, c), rect) = (random.cell(), random.rect());
    wb.select((rect.0, rect.1), (rect.2, rect.3));
    match random.below(48) {
        0..=19 => { let v = input(random); let _ = wb.evaluate_once(|w| w.model.set_user_input(sheet, r, c, &v)); format!("{sheet}!{r},{c} = {v}") }
        20 | 21 => { let area = wb.area(); let _ = wb.evaluate_once(|w| w.model.range_clear_contents(&area)); format!("clear {rect:?}") }
        22 | 23 => { let _ = wb.evaluate_once(|w| w.fill_to(rect.2 + 3, rect.3)); format!("fill {rect:?}") }
        24 | 25 => {
            let clip = wb.copy().unwrap();
            wb.select((r, c), (r, c));
            let cut = random.below(2) == 0;
            let _ = wb.evaluate_once(|w| w.paste(Some(&clip), &clip.csv, cut));
            format!("paste {rect:?} to {r},{c}, cut: {cut}")
        }
        26 => { let area = wb.area(); let _ = wb.model.update_range_style(&area, "font.b", random.pick(&["true", "false"])); format!("bold {rect:?}") }
        27 => { let text = random.pick(&["a note", "another"]); let _ = wb.set_comment(sheet, r, c, "me", text); format!("note {r},{c}") }
        28 => { let link = crate::links::parse_address("https://a.example", None).unwrap(); let _ = wb.set_link(sheet, (r, c, r, c), link, Some("a link")); format!("link {r},{c}") }
        29 => { if let Ok(chart) = wb.chart_from_range(sheet, rect, ChartKind::Column) { let _ = wb.add_chart(sheet, chart, Some(rect)); } format!("chart {rect:?}") }
        30 => { let _ = wb.toggle_filter(); "filter".into() }
        31 => { let _ = wb.filter_custom(rect.1, Some((Cmp::Gt, "1".into()))); "filter >1".into() }
        32 => { let _ = wb.create_table(sheet, rect, true, "TableStyleMedium2", "Table", "Column"); format!("table {rect:?}") }
        33 => { let _ = wb.evaluate_once(|w| w.set_table_flag(0, TableFlag::Totals, random.below(2) == 0, "Total")); "totals".into() }
        34 => { let _ = wb.create_data_table(sheet, rect, None, Some((r, c))); format!("data table {rect:?}, {r},{c}") }
        35 => { let name = random.pick(&["Sheet1", "Data", "Other"]); let _ = wb.rename_sheet(sheet, name); format!("rename {sheet} {name}") }
        36 => { let _ = wb.copy_sheet(sheet, None); format!("copy {sheet}") }
        37 => { if wb.sheet_names().len() > 2 { let _ = wb.delete_sheet(sheet); } format!("delete {sheet}") }
        38 => { let _ = wb.move_sheet(sheet, 0); format!("move {sheet}") }
        39 => { let _ = wb.evaluate_once(|w| w.model.insert_rows(sheet, r, 1)); format!("insert row {r}") }
        40 => { let _ = wb.evaluate_once(|w| w.model.delete_columns(sheet, c, 1)); format!("delete column {c}") }
        41 => { let _ = wb.set_defined_name(None, "total", None, "Sheet1!$A$1"); "name".into() }
        42 => { wb.set_page_setup(sheet, PageSetup { grid: random.below(2) == 0, ..PageSetup::default() }); "page".into() }
        43 => { let mode = [CalcMode::Auto, CalcMode::Manual, CalcMode::AutoNoTable, CalcMode::Auto][random.below(4) as usize]; wb.set_calc_mode(mode); format!("{mode:?}") }
        44 => { let _ = wb.recalc(); "F9".into() }
        45 => { let _ = wb.model.set_rows_hidden(sheet, r, r, random.below(2) == 0); wb.auto_evaluate(); format!("hide {r}") }
        46 => { let _ = wb.cf_add(calc::cf_types::CfRuleInput::Formula { formula: "=A1>1".into(), format: crate::fill_style(Some("#FF0000"), None), stop_if_true: false }); "rule".into() }
        _ => "nothing".into(),
    }
}

/// What the edits left is what evaluating everything gives.
fn assert_evaluated(wb: &Workbook, what: &str) {
    if wb.calc_mode() == CalcMode::Manual { return }
    let workbook = || wb.model.get_model().workbook.clone();
    let mut full = calc::Model::from_workbook(workbook(), LANG).unwrap();
    full.evaluate_all();
    if full.workbook == workbook() { return }
    let texts = |m: &calc::Model| -> Vec<String> {
        m.workbook.worksheets.iter().enumerate().flat_map(|(s, w)| w.sheet_data.cells().map(|(r, c, _)| (s, r, c)).collect::<Vec<_>>())
            .map(|(s, r, c)| format!("{s}!{r},{c} {:?}: {}", m.get_cell_formula(s as u32, r, c), m.get_formatted_cell_value(s as u32, r, c).unwrap_or_default())).collect()
    };
    let (found, expected) = (texts(wb.model.get_model()), texts(&full));
    // What a loop gives where arrays are about depends on which came first.
    if found.iter().chain(&expected).any(|t| t.ends_with("#CIRC!") || t.ends_with("#SPILL!")) { return }
    for (a, b) in found.iter().zip(&expected) { assert_eq!(a, b, "{what}"); }
    assert_eq!(found.len(), expected.len(), "{what}");
}

fn assert_counts(history: &WorkbookHistory) {
    let steps: Vec<&Step> = history.undo.iter().chain(history.redo.iter().rev()).collect();
    let mut bytes = 0;
    for (i, step) in steps.iter().enumerate() {
        assert_eq!(step.cost, step.snapshot.cost(i.checked_sub(1).map(|i| &steps[i].snapshot)), "step {i} of {}", steps.len());
        bytes += step.cost;
    }
    assert_eq!(history.bytes, bytes);
}

#[test]
fn random_edits_undo_and_redo_like_whole_copies() {
    // More of them: PUREOFFICE_HISTORY_SEEDS=2000 cargo test.
    let seeds = std::env::var("PUREOFFICE_HISTORY_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(120u64);
    let first = std::env::var("PUREOFFICE_HISTORY_FIRST").ok().and_then(|n| n.parse().ok()).unwrap_or(1u64);
    let (mut undone, mut dropped) = (0, 0);
    for seed in first..first + seeds {
        let mut random = Random::new(seed);
        let mut wb = Workbook::new("History");
        wb.model.new_sheet().unwrap();
        for _ in 0..25 { let ((r, c), v) = (random.cell(), input(&mut random)); let _ = wb.model.set_user_input(random.below(2) as u32, r, c, &v); }
        wb.model.evaluate();
        let mut history = WorkbookHistory::new(&wb);
        if seed % 3 == 0 { history.limit = history.bytes + random.below(8000) as usize; }
        let mut undo = vec![Plain::of(&wb)];
        let mut redo: Vec<Plain> = Vec::new();
        let mut done = Vec::new();
        for _ in 0..40 {
            match random.below(12) {
                0..=2 => {
                    done.push("undo".to_string());
                    let what = format!("seed {seed}: {done:#?}");
                    assert_eq!(history.undo(&mut wb).unwrap(), undo.len() > 1, "{what}");
                    if undo.len() > 1 { redo.push(undo.pop().unwrap()); undone += 1; }
                    undo.last().unwrap().check(&wb, &what);
                }
                3 | 4 => {
                    done.push("redo".to_string());
                    let what = format!("seed {seed}: {done:#?}");
                    assert_eq!(history.redo(&mut wb).unwrap(), !redo.is_empty(), "{what}");
                    undo.extend(redo.pop());
                    undo.last().unwrap().check(&wb, &what);
                }
                5 => {
                    let cell = random.cell();
                    wb.model.set_selected_cell(cell.0, cell.1).unwrap();
                    history.note_navigation(&wb);
                    done.push(format!("go to {cell:?}"));
                    let now = undo.last_mut().unwrap();
                    (now.sheet, now.cell) = (wb.model.get_selected_sheet(), cell);
                }
                kind => {
                    done.push(edit(&mut random, &mut wb));
                    let what = format!("seed {seed}: {done:#?}");
                    let now = Plain::of(&wb);
                    let same = now.same_document(undo.last().unwrap());
                    assert_eq!(history.record(&wb), !same, "{what}");
                    if same {
                        *undo.last_mut().unwrap() = now;
                    } else {
                        undo.push(now);
                        redo.clear();
                    }
                    if kind == 6 {
                        // As the charts do, which follow the cells.
                        done.push(format!("and {}", edit(&mut random, &mut wb)));
                        history.amend(&wb);
                        *undo.last_mut().unwrap() = Plain::of(&wb);
                    }
                    assert_evaluated(&wb, &format!("seed {seed}: {done:#?}"));
                }
            }
            assert_counts(&history);
            // Steps go from the old end, and only for a reason.
            if undo.len() > history.undo.len() {
                assert!(seed % 3 == 0);
                dropped += undo.len() - history.undo.len();
                undo.drain(..undo.len() - history.undo.len());
            }
            assert_eq!((history.undo.len(), history.redo.len()), (undo.len(), redo.len()), "seed {seed}: {done:#?}");
            assert_eq!((history.can_undo(), history.can_redo()), (undo.len() > 1, !redo.is_empty()));
        }
    }
    assert!(undone as u64 > 4 * seeds && (seeds < 9 || dropped > 0), "{undone} undone, {dropped} dropped");
}

#[test]
fn an_edit_of_a_long_sheet_takes_little_and_the_limit_holds() {
    let mut wb = Workbook::new("Long");
    wb.evaluate_once(|w| for r in 1..=6000 {
        for (c, v) in [(1, r.to_string()), (2, format!("=A{r}*2")), (3, format!("text {}", r % 50))] { w.model.set_user_input(0, r, c, &v).unwrap(); }
    });
    let mut history = WorkbookHistory::new(&wb);
    let whole = history.bytes;
    for i in 0..5 {
        wb.evaluate_once(|w| w.model.set_user_input(0, 3000, 1, &(9000 + i).to_string())).unwrap();
        assert!(history.record(&wb));
    }
    assert!(history.bytes < 3 * whole, "{} of {whole}", history.bytes);
    // With less room the oldest go, and what they shared with the next one
    // stays and counts.
    history.limit = whole + whole / 2;
    wb.evaluate_once(|w| w.model.set_user_input(0, 1, 1, "4")).unwrap();
    assert!(history.record(&wb));
    assert!(history.undo.len() < 7 && history.undo.len() > 2 && history.bytes <= history.limit && history.bytes > whole, "{} steps, {}", history.undo.len(), history.bytes);
    assert_counts(&history);
    while history.undo(&mut wb).unwrap() {}
    assert_eq!(wb.model.get_formatted_cell_value(0, 1, 2).unwrap(), "2");
    while history.redo(&mut wb).unwrap() {}
    assert_eq!(wb.model.get_formatted_cell_value(0, 1, 2).unwrap(), "8");
    assert_eq!(wb.model.get_formatted_cell_value(0, 3000, 2).unwrap(), "18008");
}
