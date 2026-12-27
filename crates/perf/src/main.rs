//! Engine timings with generated samples.
//!
//!     cargo run --release -p pureoffice_perf -- run [--full] [filter]
//!     cargo run --release -p pureoffice_perf -- check
//!     cargo run --release -p pureoffice_perf -- baseline
//!     cargo run --release -p pureoffice_perf -- samples <dir>
//!
//! `check` compares with baseline.json and fails when something takes more
//! than 1.5 times as long. Times are scaled by how fast this machine does a
//! fixed piece of work, so that the file does not depend on who wrote it.

mod samples;

use pureoffice_core::{docx, editor::core::{Core, Pos, Selection}};
use pureoffice_opc::FileKind;
use pureoffice_pdf::Pdf;
use pureoffice_sheet::{Workbook, history::WorkbookHistory};
use pureoffice_slides::Presentation;
use std::{collections::BTreeMap, hint::black_box, path::Path, time::{Duration, Instant}};

/// Slower than this many times the baseline is a failure…
const LIMIT: f64 = 1.5;
/// …unless the difference is this small, in ms: timer noise.
const SLACK: f64 = 0.3;

const BASELINE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/baseline.json");

/// One thing to time. `prepare` makes the state, which is not timed, and
/// returns what is.
struct Case { name: String, prepare: Box<dyn Fn() -> Box<dyn FnMut()>> }

fn case<S: 'static>(out: &mut Vec<Case>, name: String, prepare: impl Fn() -> S + 'static, run: impl Fn(&mut S) + Clone + 'static) {
    out.push(Case { name, prepare: Box::new(move || { let (mut state, run) = (prepare(), run.clone()); Box::new(move || run(&mut state)) }) });
}

fn cases(full: bool) -> Vec<Case> {
    let sizes = |quick: &[usize], all: &[usize]| if full { all.to_vec() } else { quick.to_vec() };
    let mut out = vec![];
    for n in sizes(&[5000], &[1000, 10_000, 50_000]) {
        let file = move || samples::sheet(n).save(FileKind::Xlsx).unwrap();
        let open = move || Workbook::open(&file(), FileKind::Xlsx, "perf").unwrap();
        case(&mut out, format!("sheet/open/{n}"), file, |f| { black_box(Workbook::open(f, FileKind::Xlsx, "perf").unwrap()); });
        case(&mut out, format!("sheet/save/{n}"), open, |wb| { black_box(wb.save(FileKind::Xlsx).unwrap()); });
        // What ⌘S and the automatic backup keep the window waiting for.
        case(&mut out, format!("sheet/copy/{n}"), open, |wb| { black_box(wb.detach()); });
        case(&mut out, format!("sheet/edit-cell/{n}"), move || { let wb = open(); (WorkbookHistory::new(&wb), wb, 0) }, move |(history, wb, i)| {
            *i += 1;
            let value = i.to_string();
            wb.evaluate_once(|wb| wb.model.set_user_input(0, n as i32 / 2, 3, &value)).unwrap();
            assert!(history.record(wb));
        });
        case(&mut out, format!("sheet/undo/{n}"), move || { let wb = open(); (WorkbookHistory::new(&wb), wb, 0) }, move |(history, wb, i)| {
            // An edit and its undo: every round starts from the same state.
            *i += 1;
            let value = format!("{i}.5");
            wb.evaluate_once(|wb| wb.model.set_user_input(0, n as i32 / 2, 3, &value)).unwrap();
            assert!(history.record(wb) && history.undo(wb).unwrap());
        });
        case(&mut out, format!("sheet/recalculate/{n}"), open, |wb| wb.model.evaluate_all());
        case(&mut out, format!("sheet/statistics/{n}"), move || { let mut wb = open(); wb.select((1, 1), (1_048_576, 16_384)); wb }, |wb| { black_box(wb.stats()); });
        case(&mut out, format!("sheet/find-nothing/{n}"), open, |wb| assert!(wb.find("no such text").is_none()));
    }
    for n in sizes(&[4000], &[1000, 2000, 4000, 8000]) {
        case(&mut out, format!("sheet/lookups/{n}"), move || samples::lookups(n), |wb| wb.model.evaluate_all());
        case(&mut out, format!("sheet/running-totals/{n}"), move || samples::running(n), |wb| wb.model.evaluate_all());
    }
    for n in sizes(&[2000], &[1000, 5000, 20_000]) {
        let file = move || docx::export(&samples::writer(n), &Default::default()).bytes;
        case(&mut out, format!("writer/open/{n}"), file, |f| { black_box(docx::import(f, &Default::default()).unwrap()); });
        case(&mut out, format!("writer/save/{n}"), move || samples::writer(n), |d| { black_box(docx::export(d, &Default::default())); });
        case(&mut out, format!("writer/undo/{n}"), move || {
            let mut core = Core::new(samples::writer(n));
            core.sel = Selection::caret(Pos::new(core.doc.blocks[n / 2].id, 3));
            core
        }, |core| {
            // A new paragraph and its undo: copies what a checkpoint holds.
            core.enter();
            assert!(core.undo());
        });
    }
    for n in sizes(&[200_000], &[10_000, 200_000, 1_100_000]) {
        case(&mut out, format!("markdown/import/{n}"), move || samples::markdown(n), |s| { black_box(pureoffice_core::markdown::from_markdown(s)); });
    }
    for n in sizes(&[100], &[20, 100, 500]) {
        let file = move || samples::slides(n).save_as(FileKind::Pptx).unwrap();
        let open = move || Presentation::open(&file()).unwrap();
        case(&mut out, format!("slides/open/{n}"), file, |f| { black_box(Presentation::open(f).unwrap()); });
        case(&mut out, format!("slides/save/{n}"), open, |p| { black_box(p.save_as(FileKind::Pptx).unwrap()); });
        case(&mut out, format!("slides/copy/{n}"), open, |p| { black_box(p.clone()); });
    }
    for n in sizes(&[200], &[50, 500, 2000]) {
        case(&mut out, format!("pdf/open/{n}"), move || samples::pdf(n), |f| { black_box(Pdf::open(f.clone()).unwrap()); });
        case(&mut out, format!("pdf/read-text/{n}"), move || Pdf::open(samples::pdf(n)).unwrap(), |p| { black_box(p.text_index(8)); });
        case(&mut out, format!("pdf/search-again/{n}"), move || Pdf::open(samples::pdf(n)).unwrap().text_index(8), |i| assert!(i.search("no such text").is_empty()));
        case(&mut out, format!("pdf/page/{n}"), move || Pdf::open(samples::pdf(n)).unwrap(), move |p| { black_box(p.render(n / 2, 2.).unwrap()); });
    }
    out
}

/// The median in ms, of at least `least` runs and as many as fit in `budget`.
fn median(run: &mut dyn FnMut(), least: usize, budget: Duration) -> f64 {
    let (mut times, start) = (vec![], Instant::now());
    while times.len() < least || start.elapsed() < budget && times.len() < 500 {
        let t = Instant::now();
        run();
        times.push(t.elapsed().as_secs_f64() * 1e3);
    }
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

/// Hashing, sorting, copying and arithmetic, as the engines do: 1 on the
/// machine and at the moment the unit was chosen.
fn speed() -> f64 {
    let mut work = || {
        let mut words: Vec<String> = (0..20_000u64).map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 20).to_string()).collect();
        words.sort();
        let map: std::collections::HashMap<&str, usize> = words.iter().enumerate().map(|(i, w)| (w.as_str(), i)).collect();
        black_box(words.iter().map(|w| map[w.as_str()] as f64 * 1.1).sum::<f64>());
    };
    median(&mut work, 15, Duration::ZERO) / 5.
}

fn measure(case: &Case) -> f64 { median(&mut *(case.prepare)(), 5, Duration::from_millis(120)) }

fn read_baseline() -> BTreeMap<String, f64> {
    serde_json::from_slice(&std::fs::read(BASELINE).expect("crates/perf/baseline.json")).unwrap()
}

/// What is over its budget, measured up to four times: a passing hiccup of
/// the machine is not a regression.
fn too_slow(case: &Case, base: f64) -> Option<f64> {
    let mut best = f64::MAX;
    for _ in 0..4 {
        best = best.min(measure(case) / speed());
        if best <= (base * LIMIT).max(base + SLACK) { return None }
    }
    Some(best)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["run", ref rest @ ..] => {
            let filter = rest.iter().find(|a| **a != "--full").copied().unwrap_or("");
            for c in cases(rest.contains(&"--full")).iter().filter(|c| c.name.contains(filter)) { println!("{:<32} {:>10.3} ms", c.name, measure(c)); }
        }
        ["baseline"] => {
            let unit = speed();
            let all: BTreeMap<String, f64> = cases(false).iter().map(|c| (c.name.clone(), (measure(c) / unit * 1e3).round() / 1e3)).collect();
            std::fs::write(BASELINE, serde_json::to_string_pretty(&all).unwrap() + "\n").unwrap();
            println!("{} budgets written, machine speed {unit:.2}", all.len());
        }
        ["check"] => {
            let (base, cases) = (read_baseline(), cases(false));
            let missing: Vec<_> = cases.iter().filter(|c| !base.contains_key(&c.name)).map(|c| c.name.as_str()).collect();
            assert!(missing.is_empty(), "no budget for {missing:?}: run `baseline`");
            let slow: Vec<_> = cases.iter().filter_map(|c| Some((&c.name, base[&c.name], too_slow(c, base[&c.name])?))).collect();
            for (name, base, now) in &slow { eprintln!("{name}: {now:.2} ms, {:.1} times the {base:.2} ms it should take", now / base); }
            if !slow.is_empty() { std::process::exit(1) }
            println!("{} timings within {LIMIT} times their budget", cases.len());
        }
        ["samples", dir] => {
            std::fs::create_dir_all(dir).unwrap();
            for (name, make) in samples::files() {
                let path = Path::new(dir).join(name);
                if !path.exists() { std::fs::write(path, make()).unwrap(); }
            }
        }
        _ => { eprintln!("usage: pureoffice_perf run [--full] [filter] | check | baseline | samples <dir>"); std::process::exit(2) }
    }
}
