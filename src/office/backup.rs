//! 文档恢复: the recovery copies of the open tabs. A [`Snapshot`] is taken on
//! the main thread and is usually built and written on a background one, so
//! saving, closing, quitting or removing the copy can overtake it.
use super::{BackupMeta, recovery_dir};
use pureoffice_core::recovery;
use std::{collections::HashMap, path::PathBuf, sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError}};

/// What a recovery copy is made of, detached from the view. Taking it is
/// quick; calling it builds the file (`None`: that failed).
pub type Snapshot = Box<dyn FnOnce() -> Option<Vec<u8>> + Send>;

/// Which turn each recovery copy is at. Taking a copy and removing one both
/// start the next turn, and a copy whose turn has passed is not written: an
/// older state never replaces a newer one, and what was removed (the document
/// was saved, or got a password) does not come back.
static TURNS: LazyLock<Mutex<HashMap<String, Arc<Mutex<u64>>>>> = LazyLock::new(Default::default);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(PoisonError::into_inner) }

fn turn(id: &str) -> Arc<Mutex<u64>> { lock(&TURNS).entry(id.into()).or_default().clone() }

/// A recovery copy that is not written yet.
pub(super) struct Copy {
    dir: PathBuf,
    meta: BackupMeta,
    turn: u64,
    snapshot: Option<Snapshot>,
}

impl Copy {
    pub fn new(id: &str, title: &str, path: Option<PathBuf>, kind: &str, snapshot: Option<Snapshot>) -> Self {
        let turn = turn(id);
        let mut now = lock(&turn);
        *now += 1;
        Copy { dir: recovery_dir(), meta: BackupMeta { id: id.into(), title: title.into(), path, saved_at: crate::time::now(), kind: kind.into() }, turn: *now, snapshot }
    }

    /// [`Self::write`] on a thread of its own, for a background task.
    pub fn write_aside(self) -> anyhow::Result<()> {
        crate::saving::aside("backup", || self.write()).unwrap_or_else(|| Err(anyhow::anyhow!("Snapshot unavailable")))
    }

    /// Build and write the file. Does nothing once overtaken.
    pub fn write(self) -> anyhow::Result<()> {
        let turn = turn(&self.meta.id);
        if *lock(&turn) != self.turn { return Ok(()); }
        let bytes = self.snapshot.and_then(|build| build());
        // Held while writing, so whoever takes the next turn waits for the file.
        let now = lock(&turn);
        if *now != self.turn { return Ok(()); }
        recovery::write(&self.dir, &self.meta, &bytes.ok_or_else(|| anyhow::anyhow!("Snapshot unavailable"))?)
    }
}

/// Remove a recovery copy (its document was restored, saved or protected),
/// and any that is still being made.
pub(super) fn discard(id: &str) -> anyhow::Result<()> {
    let turn = turn(id);
    let mut now = lock(&turn);
    *now += 1;
    recovery::discard(&recovery_dir(), id).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{office::{BACKUP_SECS, DocViewEvent, OfficeWindow}, sheet::SheetView};
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use pureoffice_opc::{Family, FileKind};
    use std::time::Duration;

    fn copy(id: &str, build: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) -> Copy { Copy::new(id, "未保存", None, "md", Some(Box::new(build))) }
    fn kept(id: &str) -> Option<Vec<u8>> { recovery::read(&recovery_dir(), id).ok() }
    fn new_id() -> String { uuid::Uuid::new_v4().to_string() }

    #[test]
    fn an_overtaken_copy_is_not_written() {
        let (id, other) = (new_id(), new_id());
        // Two copies written in the wrong order: the newer one stays.
        let old = copy(&id, || Some(b"old".to_vec()));
        let neighbour = copy(&other, || Some(b"other".to_vec()));
        copy(&id, || Some(b"new".to_vec())).write().unwrap();
        old.write().unwrap();
        assert_eq!(kept(&id).unwrap(), b"new");
        // The document is saved, or gets a password, while its copy is built.
        let saved = id.clone();
        copy(&id, move || { discard(&saved).unwrap(); Some(b"stale".to_vec()) }).write().unwrap();
        assert_eq!(kept(&id), None);
        // A failure counts only for a copy that is still wanted.
        let late = copy(&id, || None);
        discard(&id).unwrap();
        late.write().unwrap();
        assert!(copy(&id, || None).write().is_err());
        assert!(Copy::new(&id, "t", None, "md", None).write_aside().is_err());
        assert_eq!(kept(&id), None);
        // Another document's turns are its own.
        neighbour.write().unwrap();
        assert_eq!(kept(&other).unwrap(), b"other");
        discard(&other).unwrap();
    }

    #[test]
    fn nothing_comes_back_after_a_removal() {
        let id = new_id();
        for i in 0..60 {
            let copy = copy(&id, move || Some(vec![i as u8; 4000]));
            let writer = std::thread::spawn(move || copy.write_aside().unwrap());
            for _ in 0..i % 20 { std::thread::yield_now(); }
            if i % 3 == 0 { std::thread::sleep(Duration::from_micros(i * 20)); }
            discard(&id).unwrap();
            assert_eq!(kept(&id), None, "round {i}");
            writer.join().unwrap();
            assert_eq!(kept(&id), None, "round {i}, after the writer finished");
        }
    }

    #[test]
    fn a_copy_is_built_with_more_stack_than_a_pool_thread_has() {
        #[inline(never)]
        fn deep(n: usize) -> usize { let a = std::hint::black_box([n; 128]); if n == 0 { 0 } else { deep(n - 1) + a[n % 128] - n + 1 } }
        let id = new_id();
        let copy = copy(&id, || Some(deep(4000).to_string().into_bytes()));
        std::thread::Builder::new().stack_size(512 << 10).spawn(move || copy.write_aside().unwrap()).unwrap().join().unwrap();
        assert_eq!(kept(&id).unwrap(), b"4000");
        discard(&id).unwrap();
    }

    /// A window with a workbook, and its recovery id.
    fn workbook(cx: &mut TestAppContext) -> (Entity<OfficeWindow>, Entity<SheetView>, String, &mut VisualTestContext) {
        let (office, cx) = cx.add_window_view(OfficeWindow::new);
        cx.update(|window, app| office.update(app, |w, cx| w.new_of(Family::Sheet, window, cx)));
        let (sheet, id) = cx.update(|_, app| { let t = &office.read(app).tabs[0]; (t.view.view().downcast::<SheetView>().unwrap(), t.backup_id.clone()) });
        cx.run_until_parked();
        (office, sheet, id, cx)
    }

    fn type_in(sheet: &Entity<SheetView>, text: &str, cx: &mut VisualTestContext) {
        sheet.update(cx, |v, cx| { v.wb.model.set_user_input(0, 1, 1, text).unwrap(); v.changed(cx); });
    }

    fn kept_cell(id: &str) -> Option<String> {
        let wb = pureoffice_sheet::Workbook::open(&kept(id)?, FileKind::Xlsx, "kept").unwrap();
        Some(wb.model.get_cell_content(0, 1, 1).unwrap())
    }

    #[gpui::test]
    fn the_timer_backs_up_and_later_changes_get_the_next_one(cx: &mut TestAppContext) {
        let _settings = crate::settings::test_preferences_guard();
        let (office, sheet, id, cx) = workbook(cx);
        type_in(&sheet, "first", cx);
        cx.run_until_parked();
        assert_eq!(kept_cell(&id), None, "not before the timer");
        cx.executor().advance_clock(Duration::from_secs(BACKUP_SECS));
        cx.run_until_parked();
        assert_eq!(kept_cell(&id).as_deref(), Some("first"));
        cx.update(|_, app| {
            let w = office.read(app);
            assert!(w.backup_list.iter().any(|m| m.id == id) && w.backup_writing.is_none());
            assert!(sheet.read(app).dirty, "a recovery copy is not a save");
        });
        // A change made while a copy is being written waits for the next one,
        // even if the timer runs out before the writing is done.
        office.update(cx, |w, cx| assert!(w.back_up(cx)));
        type_in(&sheet, "second", cx);
        office.update(cx, |w, cx| { w.backup_task = None; assert!(w.back_up(cx) && w.backup_task.is_some()); });
        cx.run_until_parked();
        type_in(&sheet, "third", cx);
        cx.executor().advance_clock(Duration::from_secs(BACKUP_SECS));
        cx.run_until_parked();
        assert_eq!(kept_cell(&id).as_deref(), Some("third"));
        discard(&id).unwrap();
    }

    #[gpui::test]
    fn every_component_is_backed_up_and_reopens(cx: &mut TestAppContext) {
        let _settings = crate::settings::test_preferences_guard();
        let (office, cx) = cx.add_window_view(OfficeWindow::new);
        cx.update(|window, app| office.update(app, |w, cx| {
            for f in [Family::Writer, Family::Sheet, Family::Slides, Family::Markdown] { w.new_of(f, window, cx); }
            for t in &w.tabs {
                let v = t.view.view();
                if let Ok(v) = v.clone().downcast::<crate::writer::WriterView>() { v.update(cx, |v, cx| v.insert_text("后台备份", cx)); }
                if let Ok(v) = v.clone().downcast::<SheetView>() { v.update(cx, |v, cx| { v.wb.model.set_user_input(0, 1, 1, "后台备份").unwrap(); v.changed(cx); }); }
                if let Ok(v) = v.clone().downcast::<crate::slides::SlidesView>() { v.update(cx, |v, cx| { v.dirty = true; cx.emit(DocViewEvent::Changed); }); }
                if let Ok(v) = v.downcast::<crate::mdview::MdView>() { v.update(cx, |v, cx| { v.dirty = true; cx.emit(DocViewEvent::Changed); }); }
            }
        }));
        cx.executor().advance_clock(Duration::from_secs(BACKUP_SECS));
        cx.run_until_parked();
        let ids = cx.update(|_, app| office.read(app).tabs.iter().map(|t| t.backup_id.clone()).collect::<Vec<_>>());
        let list = cx.update(|_, app| office.read(app).backup_list.clone());
        for (id, kind) in ids.iter().zip(["writer-recovery", "xlsx", "pptx", "md-recovery"]) {
            let meta = list.iter().find(|m| m.id == *id).unwrap_or_else(|| panic!("no copy of the {kind} tab"));
            assert_eq!(meta.kind, kind);
            assert!(crate::office::valid_backup(kind, &meta.title, &kept(id).unwrap()), "{kind}");
        }
        let doc = recovery::read_writer(&kept(&ids[0]).unwrap()).unwrap().doc;
        assert!(doc.blocks.iter().any(|b| b.text.text.contains("后台备份")));
        assert_eq!(kept_cell(&ids[1]).as_deref(), Some("后台备份"));
        for id in &ids { discard(id).unwrap(); }
    }

    /// Whatever step the automatic backup is at when the document is saved,
    /// protected or closed, the last word is theirs.
    #[gpui::test(iterations = 12)]
    fn saving_protecting_and_closing_overtake_the_automatic_backup(cx: &mut TestAppContext) {
        let _settings = crate::settings::test_preferences_guard();
        let (office, sheet, id, cx) = workbook(cx);
        for steps in 0..6 {
            for case in ["saved", "protected", "closed"] {
                sheet.update(cx, |v, _| v.protection = Default::default());
                type_in(&sheet, "before", cx);
                cx.run_until_parked();
                office.update(cx, |w, cx| assert!(w.back_up(cx)));
                for _ in 0..steps { cx.executor().tick(); }
                match case {
                    "saved" => sheet.update(cx, |v, cx| { v.dirty = false; cx.emit(DocViewEvent::Saved); }),
                    "protected" => sheet.update(cx, |v, cx| crate::office::DocView::set_password(v, Some("synthetic".into()), cx)),
                    _ => {
                        type_in(&sheet, "after", cx);
                        office.update(cx, |w, cx| assert!(w.write_backup_now(cx) && w.backup_writing.is_none()));
                    }
                }
                cx.run_until_parked();
                assert_eq!(kept_cell(&id).as_deref(), (case == "closed").then_some("after"), "{case} after {steps} steps");
            }
        }
        discard(&id).unwrap();
    }
}
