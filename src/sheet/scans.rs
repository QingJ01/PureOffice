//! 查找下一个 and the status bar's 平均值, 计数 and 求和 look at every cell,
//! which takes a large sheet longer than a frame. They run a few milliseconds
//! at a time with the window's own work in between; whatever changes what they
//! look at, or a new search, ends them.

use super::*;
use pureoffice_sheet::{Stats, scan::{FindScan, StatsScan}};
use std::cell::RefCell;
use std::time::{Duration, Instant};

/// The cells looked at between two looks at the clock.
const PIECE: usize = 256;

/// What a scan looks at. It goes on only while this stays the same.
#[derive(Clone, PartialEq)]
struct Subject { sheet: u32, cursor: (i32, i32), selection: (i32, i32, i32, i32), content: u64 }

enum Counting { Running(Box<StatsScan>), Done(Stats) }

pub struct Scans {
    view: Option<WeakEntity<SheetView>>,
    /// The longest the window waits for a part of a scan.
    slice: Duration,
    counting: RefCell<Option<(Subject, Counting)>>,
    finding: Option<(Subject, FindScan)>,
    /// Counts the searches: a new one ends the one before.
    searches: usize,
}

impl Default for Scans {
    fn default() -> Self { Scans { view: None, slice: Duration::from_millis(4), counting: RefCell::default(), finding: None, searches: 0 } }
}

impl Scans {
    fn slice<T>(&self, mut step: impl FnMut(usize) -> Option<T>) -> Option<T> {
        let until = Instant::now() + self.slice;
        loop {
            if let Some(done) = step(PIECE) { return Some(done) }
            if Instant::now() >= until { return None }
        }
    }
}

/// Lets the window do what waits for it.
async fn breathe(cx: &AsyncApp) { cx.background_executor().spawn(async {}).await }

fn searching() -> SharedString { crate::settings::tr("正在查找…", "Searching…").into() }

impl SheetView {
    pub(super) fn scans_of(&mut self, view: WeakEntity<SheetView>) { self.x.scans.view = Some(view); }

    fn subject(&self) -> Subject { Subject { sheet: self.sheet(), cursor: self.cursor(), selection: self.wb.selection(), content: self.wb.content_key(self.sheet()) } }

    /// The numbers of the selection for the status bar; `None` while they are
    /// still being counted.
    pub(super) fn selection_stats(&self, cx: &App) -> Option<Stats> {
        let subject = self.subject();
        let mut counting = self.x.scans.counting.borrow_mut();
        if let Some((s, state)) = &*counting && *s == subject { return match state { Counting::Done(stats) => Some(*stats), Counting::Running(_) => None } }
        let mut scan = Box::new(StatsScan::new(&self.wb));
        let done = self.x.scans.slice(|n| scan.step(&self.wb, n));
        *counting = Some((subject.clone(), done.map_or(Counting::Running(scan), Counting::Done)));
        if done.is_none() && let Some(view) = self.x.scans.view.clone() {
            cx.spawn(async move |cx| loop {
                breathe(cx).await;
                if !view.update(cx, |v, cx| v.count_on(&subject, cx)).unwrap_or(false) { break }
            }).detach();
        }
        done
    }

    /// The next part of a count. Whether there is more to do.
    fn count_on(&mut self, subject: &Subject, cx: &mut Context<Self>) -> bool {
        let current = self.subject() == *subject;
        let scans = &self.x.scans;
        let mut counting = scans.counting.borrow_mut();
        let Some((_, state @ Counting::Running(_))) = counting.as_mut().filter(|(s, _)| s == subject) else { return false };
        if !current { *counting = None; return false }
        let Counting::Running(scan) = state else { return false };
        let Some(stats) = scans.slice(|n| scan.step(&self.wb, n)) else { return true };
        *state = Counting::Done(stats);
        cx.notify();
        false
    }

    pub(super) fn find_next(&mut self, cx: &mut Context<Self>) {
        // What is being typed in a cell counts too.
        if !self.settle(cx) { return }
        let Some((f, _)) = &self.find else { return };
        let scan = FindScan::new(&self.wb, &f.read(cx).text);
        self.x.scans.searches += 1;
        self.x.scans.finding = Some((self.subject(), scan));
        if !self.find_on(cx) { return }
        self.note = Some(searching());
        cx.notify();
        let search = self.x.scans.searches;
        cx.spawn(async move |this, cx| loop {
            breathe(cx).await;
            if !this.update(cx, |v, cx| v.x.scans.searches == search && v.find_on(cx)).unwrap_or(false) { break }
        }).detach();
    }

    /// The next part of a search. Whether there is more to do.
    fn find_on(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((subject, mut scan)) = self.x.scans.finding.take() else { return false };
        let wanted = self.mode == Mode::Ready && self.find.as_ref().is_some_and(|(f, _)| f.read(cx).text == scan.needle());
        let found = if wanted && self.subject() == subject { self.x.scans.slice(|n| scan.step(&self.wb, n)) } else {
            // Something else is being done by now.
            if self.note.as_ref() == Some(&searching()) { self.note = None; cx.notify(); }
            return false
        };
        match found {
            None => { self.x.scans.finding = Some((subject, scan)); return true }
            Some(Some(cell)) => { self.note = None; self.select(cell, cell, cx) }
            Some(None) => { self.note = Some(crate::settings::tr("找不到匹配的内容", "No matches").into()); cx.notify() }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    const ROWS: i32 = 3000;

    fn view(cx: &mut TestAppContext) -> (Entity<SheetView>, &mut VisualTestContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        let mut wb = Workbook::new("scans");
        let rows: Vec<Vec<String>> = (1..=ROWS).map(|r| vec![r.to_string(), if r == ROWS { "last".into() } else { format!("text {r}") }]).collect();
        wb.fill(0, &rows).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "scans".into(), window, cx));
        // Every part ends after one piece, however fast the machine is.
        view.update(cx, |v, _| v.x.scans.slice = Duration::ZERO);
        (view, cx)
    }
    fn items(view: &Entity<SheetView>, cx: &mut VisualTestContext) -> Vec<SharedString> { cx.update(|_, app| view.read(app).status_items(app)) }
    fn sum(n: i32) -> SharedString { crate::localized_format!("求和: {}", "Sum: {}", fmt_num(n as f64)).into() }

    #[gpui::test]
    fn the_numbers_of_a_large_selection_come_in_parts(cx: &mut TestAppContext) {
        let (view, cx) = view(cx);
        view.update(cx, |v, cx| v.select((1, 1), (100, 1), cx));
        assert!(items(&view, cx).contains(&sum(5050)), "a small one is there at once");
        view.update(cx, |v, cx| v.select((1, 1), (ROWS, 2), cx));
        assert_eq!(items(&view, cx), Vec::<SharedString>::new());
        cx.run_until_parked();
        let all = ROWS * (ROWS + 1) / 2;
        assert!(items(&view, cx).contains(&sum(all)));
        // Asking again looks at nothing, a change of any kind counts again.
        view.update(cx, |v, _| assert!(matches!(&*v.x.scans.counting.borrow(), Some((_, Counting::Done(_))))));
        view.update(cx, |v, cx| { v.wb.model.set_user_input(0, 1, 1, "1001").unwrap(); v.changed(cx); });
        items(&view, cx);
        cx.run_until_parked();
        assert!(items(&view, cx).contains(&sum(all + 1000)));
        // Another selection while it counts: the first count is dropped.
        view.update(cx, |v, cx| v.select((2, 1), (ROWS, 2), cx));
        items(&view, cx);
        view.update(cx, |v, cx| v.select((1, 1), (3, 1), cx));
        assert!(items(&view, cx).contains(&sum(1006)));
        cx.run_until_parked();
        assert!(items(&view, cx).contains(&sum(1006)));
    }

    #[gpui::test]
    fn a_search_goes_on_in_parts_until_something_else_is_done(cx: &mut TestAppContext) {
        let (view, cx) = view(cx);
        let search = |text: &'static str, cx: &mut VisualTestContext| view.update_in(cx, |v, w, cx| {
            v.open_find(w, cx);
            v.find.clone().unwrap().0.update(cx, |f, cx| f.set_text(text, cx));
            v.select((1, 1), (1, 1), cx);
            v.find_next(cx);
        });
        let cursor = |cx: &mut VisualTestContext| cx.update(|_, app| view.read(app).cursor());
        let note = |cx: &mut VisualTestContext| cx.update(|_, app| view.read(app).note.clone());
        search("text 9", cx);
        assert_eq!((cursor(cx), note(cx)), ((9, 2), None), "near by: at once");
        search("last", cx);
        assert_eq!((cursor(cx), note(cx)), ((1, 1), Some(searching())));
        cx.run_until_parked();
        assert_eq!((cursor(cx), note(cx)), ((ROWS, 2), None));
        search("nowhere", cx);
        cx.run_until_parked();
        assert_eq!((cursor(cx), note(cx)), ((1, 1), Some(crate::settings::tr("找不到匹配的内容", "No matches").into())));
        // Each of these ends a search that has only begun.
        type Act = fn(&mut SheetView, &mut Window, &mut Context<SheetView>);
        let acts: [(Act, (i32, i32)); 4] = [
            (|v, _, cx| v.select((5, 1), (5, 1), cx), (5, 1)),
            (|v, _, cx| { v.wb.model.set_user_input(0, 2, 1, "0").unwrap(); v.changed(cx) }, (1, 1)),
            (|v, w, cx| v.close_find(w, cx), (1, 1)),
            (|v, _, cx| v.find.clone().unwrap().0.update(cx, |f, cx| f.set_text("las", cx)), (1, 1)),
        ];
        for (act, at) in acts {
            search("last", cx);
            assert_eq!(note(cx), Some(searching()));
            view.update_in(cx, act);
            cx.run_until_parked();
            assert_eq!((cursor(cx), note(cx)), (at, None));
            view.update(cx, |v, _| assert!(v.x.scans.finding.is_none()));
        }
        // A new search takes the place of the one that is running.
        search("last", cx);
        search("text 2999", cx);
        cx.run_until_parked();
        assert_eq!((cursor(cx), note(cx)), ((2999, 2), None));
    }
}
