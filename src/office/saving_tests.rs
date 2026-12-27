//! 保存 in the background: what is on disk and what counts as saved when the
//! document is edited, saved again, protected or closed before the file is
//! written, and when it cannot be written.

use super::*;
use crate::{mdview::MdView, model::Block, pdfview::PdfView, sheet::SheetView, slides::SlidesView, writer::WriterView};
use gpui::{TestAppContext, VisualTestContext};
use pureoffice_opc::{Family, FileKind};
use std::{path::Path, prelude::v1::test};

const ALL: [Family; 5] = [Family::Writer, Family::Sheet, Family::Slides, Family::Markdown, Family::Pdf];

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("pureoffice-saving-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Folder(path)
    }

    /// A document to open.
    fn file(&self, family: Family) -> PathBuf {
        let (name, bytes) = match family {
            Family::Writer => ("w.docx", crate::docx::export(&crate::model::Document { blocks: vec![Block::text("原文")], ..Default::default() }, &Default::default()).bytes),
            Family::Sheet => ("s.xlsx", pureoffice_sheet::Workbook::new("s").save(FileKind::Xlsx).unwrap()),
            Family::Slides => ("p.pptx", pureoffice_slides::Presentation::new().save_as(FileKind::Pptx).unwrap()),
            Family::Markdown => ("m.md", "# 原文\n".into()),
            Family::Pdf => ("f.pdf", pureoffice_core::pdf_portable::render(&pureoffice_core::pdf::PdfDoc { w: 300., h: 200., scale: 0.75, pages: vec![pureoffice_core::pdf::PagePaint { items: vec![], size: None }] }).unwrap()),
        };
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

/// The text of the file at `path`, wherever [`edit`] puts it.
fn read(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap();
    let kind = pureoffice_opc::sniff(&bytes, path.extension().unwrap().to_str().unwrap());
    match kind.family().unwrap() {
        Family::Writer => crate::docx::import(&bytes, &Default::default()).unwrap().doc.blocks.iter().map(|b| b.text.plain_text()).collect(),
        Family::Sheet => pureoffice_sheet::Workbook::open(&bytes, kind, "s").unwrap().model.get_cell_content(0, 1, 1).unwrap(),
        Family::Slides => pureoffice_slides::Presentation::open(&bytes).unwrap().slides[0].notes.clone(),
        Family::Markdown => String::from_utf8(bytes).unwrap(),
        Family::Pdf => pureoffice_pdf::Pdf::open(bytes).unwrap().annots(0).into_iter().map(|a| format!("{:?}", a.kind)).collect(),
    }
}

/// Put `text` into the document of tab `ix`.
fn edit(office: &Entity<OfficeWindow>, ix: usize, text: &str, cx: &mut VisualTestContext) {
    cx.update(|window, app| {
        let view = office.read(app).tabs[ix].view.view();
        let view = match view.downcast::<WriterView>() { Ok(v) => return v.update(app, |v, cx| v.insert_text(text, cx)), Err(v) => v };
        let view = match view.downcast::<SheetView>() { Ok(v) => return v.update(app, |v, cx| { v.wb.model.set_user_input(0, 1, 1, text).unwrap(); v.changed(cx); }), Err(v) => v };
        let view = match view.downcast::<SlidesView>() { Ok(v) => return v.update(app, |v, cx| { v.pres.slides[0].notes = text.into(); v.pres.slides[0].notes_dirty = true; v.changed(cx); }), Err(v) => v };
        let view = match view.downcast::<MdView>() { Ok(v) => return v.update(app, |v, cx| v.append_for_test(text, window, cx)), Err(v) => v };
        view.downcast::<PdfView>().unwrap().update(app, |v, cx| v.note_for_test(text, cx));
    });
}

fn open<'a>(paths: &[PathBuf], cx: &'a mut TestAppContext) -> (Entity<OfficeWindow>, &'a mut VisualTestContext) {
    let (office, cx) = cx.add_window_view(OfficeWindow::new);
    cx.update(|window, app| office.update(app, |w, cx| w.open_paths(paths.to_vec(), window, cx)));
    cx.run_until_parked();
    cx.update(|_, app| assert_eq!(office.read(app).tabs.len(), paths.len()));
    (office, cx)
}

fn save(office: &Entity<OfficeWindow>, ix: usize, cx: &mut VisualTestContext) {
    cx.update(|window, app| { let view = office.read(app).tabs[ix].view.clone(); view.save(false, window, app); });
}

fn state(office: &Entity<OfficeWindow>, ix: usize, cx: &mut VisualTestContext) -> (bool, String) {
    cx.update(|_, app| { let view = &office.read(app).tabs[ix].view; (view.dirty(app), view.status(app).save.to_string()) })
}

fn saving() -> (bool, String) { (true, crate::settings::tr("正在保存…", "Saving…").into()) }
fn saved() -> (bool, String) { (false, crate::settings::tr("已保存", "Saved").into()) }
fn unsaved() -> (bool, String) { (true, crate::settings::tr("有未保存的修改", "Unsaved changes").into()) }

fn backup_id(office: &Entity<OfficeWindow>, ix: usize, cx: &mut VisualTestContext) -> String { cx.update(|_, app| office.read(app).tabs[ix].backup_id.clone()) }
fn kept(id: &str) -> bool { pureoffice_core::recovery::read(&recovery_dir(), id).is_ok() }

fn guards() -> (std::sync::MutexGuard<'static, ()>, impl Drop) {
    (super::open_failure_atomicity_tests::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()), crate::settings::test_preferences_guard())
}

/// The file gets what the document said at ⌘S. An edit made at any step until
/// it is written stays unsaved, and the next ⌘S writes it without a question.
#[gpui::test(iterations = 3)]
fn edits_during_a_save_stay_unsaved(cx: &mut TestAppContext) {
    let _guards = guards();
    let folder = Folder::new();
    let paths = ALL.map(|f| folder.file(f));
    let (office, cx) = open(&paths, cx);
    for (ix, path) in paths.iter().enumerate() {
        let id = backup_id(&office, ix, cx);
        for steps in 0..6 {
            // Markdown: the source first, then the visual page.
            if steps == 3 && let Ok(md) = cx.update(|_, app| office.read(app).tabs[ix].view.view().downcast::<MdView>()) { cx.update(|window, app| md.update(app, |v, cx| v.switch_for_test(window, cx))); }
            let (first, second) = (format!("first{steps}"), format!("second{steps}"));
            let before = std::fs::read(path).unwrap();
            edit(&office, ix, &first, cx);
            cx.run_until_parked();
            assert_eq!(state(&office, ix, cx), unsaved(), "{path:?}");
            office.update(cx, |w, cx| assert!(w.back_up(cx)));
            save(&office, ix, cx);
            assert_eq!(state(&office, ix, cx), saving(), "not saved before it is written: {path:?}");
            assert!(std::fs::read(path).unwrap() == before, "written on the main thread: {path:?}");
            for _ in 0..steps { cx.executor().tick(); }
            let during = state(&office, ix, cx) == saving();
            edit(&office, ix, &second, cx);
            cx.run_until_parked();
            assert!(kept(&id) || !during, "the recovery copy went with the edits still in need of it: {path:?}");
            let text = read(path);
            assert!(text.contains(&first) && !text.contains(&second), "{path:?} after {steps} steps: {text}");
            assert_eq!(state(&office, ix, cx), unsaved(), "{path:?} after {steps} steps");
            save(&office, ix, cx);
            cx.run_until_parked();
            assert!(!cx.has_pending_prompt(), "its own save is not a conflict: {path:?}");
            assert!(read(path).contains(&second), "{path:?} after {steps} steps");
            assert_eq!(state(&office, ix, cx), saved(), "{path:?} after {steps} steps");
            assert!(!kept(&id), "a recovery copy outlived the save: {path:?}");
        }
    }
}

/// ⌘S while a file is being written is not lost, and neither is 另存为.
#[gpui::test(iterations = 3)]
fn saves_asked_for_during_a_save_follow_it(cx: &mut TestAppContext) {
    let _guards = guards();
    let folder = Folder::new();
    let paths = ALL.map(|f| folder.file(f));
    let (office, cx) = open(&paths, cx);
    for (ix, path) in paths.iter().enumerate() {
        edit(&office, ix, "one", cx);
        save(&office, ix, cx);
        edit(&office, ix, "two", cx);
        save(&office, ix, cx);
        save(&office, ix, cx);
        assert!(!cx.did_prompt_for_new_path());
        cx.run_until_parked();
        assert!(read(path).contains("two") && state(&office, ix, cx) == saved(), "{path:?}");
        // 另存为, with the first file still being written.
        let copy = path.with_file_name(format!("copy.{}", path.extension().unwrap().to_str().unwrap()));
        edit(&office, ix, "three", cx);
        save(&office, ix, cx);
        cx.update(|window, app| { let view = office.read(app).tabs[ix].view.clone(); view.save(true, window, app); });
        edit(&office, ix, "four", cx);
        cx.simulate_new_path_selection(|_| Some(copy.clone()));
        cx.run_until_parked();
        assert!(read(path).contains("three") && !read(path).contains("four"), "{path:?}");
        assert!(read(&copy).contains("four"), "{copy:?}");
        cx.update(|_, app| assert_eq!(office.read(app).tabs[ix].view.path(app).as_ref(), Some(&copy)));
        assert_eq!(state(&office, ix, cx), saved());
    }
}

/// ⌘S on a new document that is just being written to its first file: the
/// same file, not another 另存为 panel.
#[gpui::test]
fn a_new_document_is_asked_for_its_name_once(cx: &mut TestAppContext) {
    let _guards = guards();
    let folder = Folder::new();
    let (office, cx) = cx.add_window_view(OfficeWindow::new);
    cx.update(|window, app| office.update(app, |w, cx| w.new_of(Family::Sheet, window, cx)));
    let path = folder.0.join("new.xlsx");
    edit(&office, 0, "one", cx);
    save(&office, 0, cx);
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    while state(&office, 0, cx) != saving() { assert!(cx.executor().tick()); }
    edit(&office, 0, "two", cx);
    save(&office, 0, cx);
    assert!(!cx.did_prompt_for_new_path());
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_new_path());
    assert_eq!((read(&path).as_str(), state(&office, 0, cx)), ("two", saved()));
}

#[cfg(unix)]
fn writable(folder: &Folder, on: bool) {
    std::fs::set_permissions(&folder.0, std::os::unix::fs::PermissionsExt::from_mode(if on { 0o755 } else { 0o555 })).unwrap();
}

/// A file that cannot be written: everything stays unsaved, the reason shows,
/// and nothing closes over it.
#[cfg(unix)]
#[gpui::test(iterations = 3)]
fn a_failed_save_leaves_everything_unsaved(cx: &mut TestAppContext) {
    let _guards = guards();
    let folder = Folder::new();
    let paths = ALL.map(|f| folder.file(f));
    let (office, cx) = open(&paths, cx);
    for (ix, path) in paths.iter().enumerate() {
        let before = std::fs::read(path).unwrap();
        edit(&office, ix, "one", cx);
        writable(&folder, false);
        save(&office, ix, cx);
        save(&office, ix, cx);
        cx.update(|window, app| office.update(app, |w, cx| w.close_tab(ix, window, cx)));
        cx.run_until_parked();
        writable(&folder, true);
        assert!(std::fs::read(path).unwrap() == before);
        assert_eq!(state(&office, ix, cx), unsaved(), "{path:?}");
        cx.update(|_, app| {
            let w = office.read(app);
            assert_eq!(w.tabs.len(), paths.len(), "closed over a failed save");
            assert!(w.toast.borrow().is_some());
        });
        save(&office, ix, cx);
        cx.run_until_parked();
        assert!(read(path).contains("one") && !cx.has_pending_prompt());
        assert_eq!(state(&office, ix, cx), saved(), "{path:?}");
    }
}

/// Closing the tab waits for the file, at any step. What was edited since is
/// in a recovery copy, as for any other unsaved tab.
#[gpui::test(iterations = 3)]
fn closing_a_tab_waits_for_the_file(cx: &mut TestAppContext) {
    let _guards = guards();
    for (steps, more) in (0..5).flat_map(|s| [(s, false), (s, true)]) {
        let folder = Folder::new();
        let paths = ALL.map(|f| folder.file(f));
        let (office, cx) = open(&paths, cx);
        for path in &paths {
            // The tab moves up as the ones before it close.
            let id = backup_id(&office, 0, cx);
            edit(&office, 0, "one", cx);
            save(&office, 0, cx);
            if more { edit(&office, 0, "two", cx); }
            cx.update(|window, app| office.update(app, |w, cx| { let n = w.tabs.len(); w.close_tab(0, window, cx); assert_eq!(w.tabs.len(), n, "closed before the file was written"); }));
            for _ in 0..steps { cx.executor().tick(); }
            // Impatient: a second × changes nothing.
            cx.update(|window, app| office.update(app, |w, cx| if let Some(ix) = w.tabs.iter().position(|t| t.backup_id == id) { w.close_tab(ix, window, cx) }));
            cx.run_until_parked();
            assert!(read(path).contains("one") && !read(path).contains("two"));
            cx.update(|_, app| assert!(office.read(app).tabs.iter().all(|t| t.backup_id != id), "{path:?} is still open"));
            assert_eq!(kept(&id), more, "{path:?} after {steps} steps");
            discard_backup(&id).unwrap();
        }
    }
}

/// 关闭窗口 and 退出: the window goes once every file is written.
#[gpui::test(iterations = 3)]
fn closing_the_window_and_quitting_wait_for_the_files(cx: &mut TestAppContext) {
    let _guards = guards();
    for case in ["close", "save and close", "edited", "quit", "save and quit"] {
        let folder = Folder::new();
        let paths = ALL.map(|f| folder.file(f));
        let (office, cx) = open(&paths, cx);
        let handle = cx.update(|window, _| window.window_handle());
        for ix in 0..paths.len() { edit(&office, ix, "one", cx); }
        if !case.starts_with("save") { for ix in 0..paths.len() { save(&office, ix, cx); } }
        if case == "edited" { edit(&office, 2, "two", cx); }
        match case {
            "quit" => cx.cx.update(|cx| assert!(!request_app_quit(cx), "quits before the files are written")),
            "save and quit" => cx.cx.update(save_all_office_and_continue_quit),
            "save and close" => cx.update(|window, app| office.update(app, |w, cx| w.save_window_close(window, cx))),
            _ => cx.update(|window, app| office.update(app, |w, cx| { w.request_window_close(window, cx); w.request_window_close(window, cx); })),
        }
        assert!(cx.cx.windows().contains(&handle), "{case}: closed before the files were written");
        cx.run_until_parked();
        for path in &paths { assert!(read(path).contains("one"), "{case}: {path:?}"); }
        assert_eq!(cx.cx.windows().contains(&handle), matches!(case, "edited" | "quit" | "save and quit"), "{case}");
        match case {
            // Asked, as for any other unsaved change.
            "edited" => cx.update(|_, app| office.update(app, |w, _| assert!(w.confirm_window_close && !w.confirm_quit))),
            "quit" | "save and quit" => cx.cx.update(|cx| { assert!(!office.read(cx).confirm_quit); assert!(request_app_quit(cx), "{case}"); }),
            _ => continue,
        }
        handle.update(cx, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
    }
}

/// 保存并关闭 with one file that fails keeps the window.
#[cfg(unix)]
#[gpui::test]
fn the_window_stays_when_a_file_fails(cx: &mut TestAppContext) {
    let _guards = guards();
    let (folder, locked) = (Folder::new(), Folder::new());
    let paths = [folder.file(Family::Sheet), locked.file(Family::Markdown), folder.file(Family::Writer)];
    let (office, cx) = open(&paths, cx);
    for ix in 0..3 { edit(&office, ix, "one", cx); }
    writable(&locked, false);
    cx.update(|window, app| office.update(app, |w, cx| w.save_window_close(window, cx)));
    cx.run_until_parked();
    writable(&locked, true);
    assert_eq!([0, 1, 2].map(|ix| state(&office, ix, cx)), [saved(), unsaved(), saved()]);
    assert!(!read(&paths[1]).contains("one"));
    cx.update(|_, app| assert!(office.read(app).toast.borrow().is_some()));
}

/// Another program changed the file: the question comes from the background,
/// and closing waits for the answer.
#[gpui::test(iterations = 3)]
fn a_conflict_is_asked_about_before_closing(cx: &mut TestAppContext) {
    let _guards = guards();
    let folder = Folder::new();
    let paths = ALL.map(|f| folder.file(f));
    let (office, cx) = open(&paths, cx);
    for path in &paths {
        edit(&office, 0, "mine", cx);
        std::fs::write(path, b"theirs").unwrap();
        for answer in [("取消", "Cancel"), ("覆盖", "Overwrite")] {
            let open = cx.update(|_, app| office.read(app).tabs.len());
            save(&office, 0, cx);
            // ⌘S again after another edit: still one question.
            edit(&office, 0, "mine too", cx);
            save(&office, 0, cx);
            cx.update(|window, app| office.update(app, |w, cx| w.close_tab(0, window, cx)));
            cx.run_until_parked();
            assert_eq!(cx.pending_prompt().unwrap().0, crate::settings::tr("保存冲突", "Save conflict"));
            assert_eq!(std::fs::read(path).unwrap(), b"theirs");
            cx.simulate_prompt_answer(crate::settings::tr(answer.0, answer.1));
            cx.run_until_parked();
            assert!(!cx.has_pending_prompt());
            let left = cx.update(|_, app| office.read(app).tabs.len());
            if answer.1 == "Cancel" {
                assert_eq!((std::fs::read(path).unwrap(), left, state(&office, 0, cx)), (b"theirs".to_vec(), open, unsaved()));
            } else {
                assert!(read(path).contains("mine") && left == open - 1, "{path:?}");
            }
        }
    }
}

/// The file has the password there was at ⌘S. One set or removed since counts
/// for the next save, and the document is unsaved until then.
#[gpui::test(iterations = 3)]
fn a_password_changed_during_a_save_is_for_the_next_one(cx: &mut TestAppContext) {
    let _guards = guards();
    for (family, steps) in [Family::Writer, Family::Sheet, Family::Slides].into_iter().flat_map(|f| (0..4).map(move |s| (f, s))) {
        let folder = Folder::new();
        let path = folder.file(family);
        let (office, cx) = open(std::slice::from_ref(&path), cx);
        let set = |password: Option<&str>, cx: &mut VisualTestContext| cx.update(|_, app| { let view = office.read(app).tabs[0].view.clone(); view.set_password(password.map(Into::into), app); });
        let locked = || crate::crypt::has_cfb_signature(&path).unwrap();
        edit(&office, 0, "one", cx);
        save(&office, 0, cx);
        for _ in 0..steps { cx.executor().tick(); }
        set(Some("synthetic"), cx);
        cx.run_until_parked();
        assert!(!locked() && read(&path).contains("one"));
        assert_eq!(state(&office, 0, cx), unsaved(), "{family:?} after {steps} steps");
        save(&office, 0, cx);
        for _ in 0..steps { cx.executor().tick(); }
        set(None, cx);
        cx.run_until_parked();
        assert!(locked(), "{family:?}: the password was there at ⌘S");
        assert_eq!(state(&office, 0, cx), unsaved());
        // The encrypted file is not replaced with a plain one.
        save(&office, 0, cx);
        cx.run_until_parked();
        assert!(locked() && cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
    }
}

/// The file is written while the user has gone on to another field.
#[gpui::test]
fn a_finished_save_leaves_the_focus_alone(cx: &mut TestAppContext) {
    let _guards = guards();
    let folder = Folder::new();
    let (office, cx) = open(&[folder.file(Family::Sheet)], cx);
    cx.update(|window, app| window.draw(app).clear());
    edit(&office, 0, "one", cx);
    save(&office, 0, cx);
    let search = cx.update(|window, app| { let f = office.read(app).search.read(app).focus_handle(app); window.focus(&f); f });
    cx.run_until_parked();
    cx.update(|window, app| { window.draw(app).clear(); assert!(search.is_focused(window)); });
    assert_eq!(state(&office, 0, cx), saved());
}
