//! Opening files. Reading and parsing one can take seconds, so it runs on
//! another thread: the window stays usable and shows what it is opening,
//! with a way to stop it. Files are opened one after the other, in the order
//! they were asked for.

use super::*;
use gpui::{Animation, AnimationExt as _, ease_in_out, relative};

/// Files that open sooner than this show no card.
const PATIENCE: Duration = Duration::from_millis(250);

pub(super) struct Opening { path: PathBuf, cancelled: Arc<AtomicBool>, card: bool }

enum Found { Document(Box<handle::Loaded>), Protected(crate::crypt::EncryptedSource) }

fn cannot_open(e: impl std::fmt::Display) -> String { crate::localized_format!("无法打开文件：{}", "Cannot open file: {}", e) }

/// Read and parse a file with room for deeply nested documents, which the
/// threads of the background pool have not.
pub(super) fn load(open: DocOpen) -> Result<handle::Loaded, String> {
    crate::saving::aside("open", move || handle::load(open)).unwrap_or_else(|| Err(cannot_open(crate::settings::tr("文件内容无法解析", "its content cannot be parsed"))))
}

fn read(path: PathBuf, cancelled: &AtomicBool) -> Result<Found, String> {
    if crate::crypt::has_cfb_signature(&path).map_err(cannot_open)?
        && let Some(source) = crate::crypt::encrypted_candidate_cancellable(&path, cancelled).map_err(cannot_open)? { return Ok(Found::Protected(source)) }
    if cancelled.load(Ordering::Relaxed) { return Err(String::new()) }
    load(DocOpen::File(path)).map(|d| Found::Document(Box::new(d)))
}

impl OfficeWindow {
    /// Open a file as a tab (Finder open, 最近使用, 打开…). Existing tabs
    /// for the same path activate instead of duplicating.
    pub fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) { self.open_paths(vec![path], window, cx); }

    pub(super) fn open_paths(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        // These take the place of a file that waits for its password, and wait
        // for one that is being read.
        if self.opening.is_none() { self.cancel_open_requests(); }
        self.open_queue.extend(paths);
        self.open_next(window, cx);
    }

    pub(super) fn open_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while self.unlock.is_none() && self.opening.is_none() && let Some(path) = self.open_queue.pop_front() {
            if let Some(ix) = self.tabs.iter().position(|t| t.view.path(cx).as_ref() == Some(&path)) {
                self.switch_tab(ix, window, cx);
                continue;
            }
            let cancelled = Arc::new(AtomicBool::new(false));
            self.opening = Some(Opening { path: path.clone(), cancelled: cancelled.clone(), card: false });
            let current = |w: &Self, id: &Arc<AtomicBool>| w.opening.as_ref().is_some_and(|o| Arc::ptr_eq(&o.cancelled, id));
            let task = cx.background_executor().spawn({ let (path, cancelled) = (path.clone(), cancelled.clone()); async move { read(path, &cancelled) } });
            let id = cancelled.clone();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PATIENCE).await;
                let _ = this.update(cx, |w, cx| if current(w, &id) { if let Some(o) = &mut w.opening { o.card = true; } cx.notify(); });
            }).detach();
            cx.spawn_in(window, async move |this, cx| {
                let found = task.await;
                let _ = this.update_in(cx, |w, window, cx| {
                    if !current(w, &cancelled) { return; }
                    w.opening = None;
                    match found {
                        Ok(Found::Protected(source)) => return w.ask_password(path, source, window, cx),
                        Ok(Found::Document(loaded)) => { w.add_loaded(*loaded, window, cx); w.note_recent(&path); }
                        Err(e) => w.show_toast(e.into(), cx),
                    }
                    cx.notify();
                    w.open_next(window, cx);
                });
            }).detach();
        }
    }

    pub(super) fn note_recent(&mut self, path: &PathBuf) {
        push_recent(path);
        self.recent = recent_docs();
    }

    /// Stop opening files, the ones that wait for it included.
    pub(super) fn cancel_open_requests(&mut self) {
        self.open_queue.clear();
        if let Some(u) = self.unlock.take() { u.cancelled.store(true, Ordering::Relaxed); }
        self.unlock_generation = self.unlock_generation.wrapping_add(1);
        if let Some(o) = self.opening.take() { o.cancelled.store(true, Ordering::Relaxed); }
    }

    /// 取消 on the card: the files after this one still open.
    fn stop_opening(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(o) = self.opening.take() { o.cancelled.store(true, Ordering::Relaxed); }
        self.open_next(window, cx);
        cx.notify();
    }

    /// The file being opened, over the window without blocking it.
    pub(super) fn opening_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let o = self.opening.as_ref().filter(|o| o.card)?;
        let tr = crate::settings::tr;
        let name = o.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let accent = fluent::accent(chrome::path_family(&o.path));
        let more = self.open_queue.len();
        let bar = div().h(px(3.)).w_full().rounded(px(2.)).overflow_hidden().relative().bg(fluent::stroke()).child(
            div().absolute().top_0().h_full().w(relative(0.3)).rounded(px(2.)).bg(accent)
                .with_animation("opening-bar", Animation::new(Duration::from_millis(1400)).repeat().with_easing(ease_in_out), |d, t| d.left(relative(1.3 * t - 0.3))),
        );
        Some(
            deferred(div().absolute().top_0().left_0().right_0().bottom(relative(0.25)).flex().items_center().justify_center().child(
                div().id("opening-card").debug_selector(|| "opening-card".into()).occlude().w(px(360.)).max_w(relative(0.9)).p(px(16.)).flex().flex_col().gap(px(12.))
                    .rounded(px(8.)).border_1().border_color(fluent::stroke()).bg(fluent::surface()).text_color(fluent::text()).shadow_lg()
                    .child(
                        div().flex().items_center().gap(px(12.))
                            .child(
                                div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                                    .child(div().text_size(px(13.)).truncate().child(crate::localized_format!("正在打开 {}", "Opening {}", name)))
                                    .when(more > 0, |d| d.child(div().text_size(px(12.)).text_color(fluent::text_secondary()).child(crate::localized_format!("之后还有 {} 个文件", "{} more after this one", more)))),
                            )
                            .child(crate::fd::secondary("opening-cancel", tr("取消", "Cancel")).debug_selector(|| "opening-cancel".into()).on_click(cx.listener(|w, _, window, cx| w.stop_opening(window, cx)))),
                    )
                    .child(bar),
            ))
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::open_failure_atomicity_tests::TEST_LOCK;
    use ::core::prelude::v1::test;
    use gpui::{TestAppContext, VisualTestContext};
    use pureoffice_opc::FileKind;

    struct Files(PathBuf);
    impl Files {
        fn new() -> Self { let dir = std::env::temp_dir().join(format!("pureoffice-opening-{}", uuid::Uuid::new_v4())); std::fs::create_dir_all(&dir).unwrap(); Files(dir) }
        fn put(&self, name: &str, bytes: &[u8]) -> PathBuf { let p = self.0.join(name); std::fs::write(&p, bytes).unwrap(); p }
        fn sheet(&self, name: &str, text: &str) -> PathBuf {
            let mut wb = pureoffice_sheet::Workbook::new(name);
            wb.model.set_user_input(0, 1, 1, text).unwrap();
            self.put(name, &wb.save(FileKind::Xlsx).unwrap())
        }
    }
    impl Drop for Files { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

    fn open(cx: &mut TestAppContext) -> (Entity<OfficeWindow>, &mut VisualTestContext) { cx.add_window_view(OfficeWindow::new) }
    fn ask(office: &Entity<OfficeWindow>, paths: &[&PathBuf], cx: &mut VisualTestContext) {
        let paths = paths.iter().map(|p| p.to_path_buf()).collect();
        cx.update(|window, app| office.update(app, |w, cx| w.open_paths(paths, window, cx)));
    }
    fn titles(office: &Entity<OfficeWindow>, cx: &mut VisualTestContext) -> Vec<String> { cx.update(|_, app| office.read(app).tabs.iter().map(|t| t.view.title(app).to_string()).collect()) }
    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }

    #[gpui::test]
    fn the_window_is_there_while_a_file_opens(cx: &mut TestAppContext) {
        // The list of recent files is shared.
        let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _settings = crate::settings::test_preferences_guard();
        let files = Files::new();
        let (a, b, c) = (files.sheet("a.xlsx", "one"), files.put("b.md", "# two\n".as_bytes()), files.sheet("c.xlsx", "three"));
        let (office, cx) = open(cx);
        ask(&office, &[&a, &b], cx);
        draw(cx);
        assert_eq!(titles(&office, cx), [""; 0], "nothing is read before the window is drawn");
        assert!(cx.debug_bounds("opening-card").is_none(), "a card would only flash");
        // What is asked for meanwhile waits its turn, and nothing is opened twice.
        ask(&office, &[&c, &a], cx);
        cx.run_until_parked();
        assert_eq!(titles(&office, cx), ["a.xlsx", "b.md", "c.xlsx"]);
        cx.update(|_, app| {
            let w = office.read(app);
            assert!(w.active == Some(0) && w.opening.is_none() && w.open_queue.is_empty(), "asked for last: the first one");
            assert!([&c, &b, &a].iter().all(|p| w.recent.iter().any(|r| r.path == ***p)));
        });
    }

    #[gpui::test]
    fn a_file_that_takes_long_shows_a_card_and_can_be_given_up(cx: &mut TestAppContext) {
        // The list of recent files is shared.
        let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _settings = crate::settings::test_preferences_guard();
        let files = Files::new();
        let (a, b) = (files.sheet("a.xlsx", "one"), files.sheet("b.xlsx", "two"));
        let (office, cx) = open(cx);
        ask(&office, &[&a, &b], cx);
        // As the timer would.
        cx.update(|_, app| office.update(app, |w, cx| { w.opening.as_mut().unwrap().card = true; cx.notify(); }));
        draw(cx);
        assert!(cx.debug_bounds("opening-card").is_some());
        assert!(cx.debug_bounds("opening-cancel").is_some());
        // Not a click: the test's clock does not stop between its two halves.
        cx.update(|window, app| office.update(app, |w, cx| w.stop_opening(window, cx)));
        cx.run_until_parked();
        assert_eq!(titles(&office, cx), ["b.xlsx"], "the next one opens");
        cx.update(|_, app| assert!(office.read(app).opening.is_none()));
        // ⌘W on a window that is opening files stops them all.
        ask(&office, &[&a], cx);
        cx.update(|window, app| office.update(app, |w, cx| w.close_active(window, cx)));
        cx.run_until_parked();
        assert_eq!(titles(&office, cx), [""; 0]);
        cx.update(|_, app| assert!(!office.read(app).recent.iter().any(|r| r.path == a), "it was never opened"));
    }

    #[gpui::test]
    fn a_file_that_cannot_be_read_says_so_and_the_next_one_opens(cx: &mut TestAppContext) {
        // The list of recent files is shared.
        let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _settings = crate::settings::test_preferences_guard();
        let files = Files::new();
        let (bad, good) = (files.0.join("missing.xlsx"), files.sheet("good.xlsx", "x"));
        let (office, cx) = open(cx);
        ask(&office, &[&bad, &good], cx);
        cx.run_until_parked();
        assert_eq!(titles(&office, cx), ["good.xlsx"]);
        cx.update(|_, app| {
            let w = office.read(app);
            assert!(w.toast.borrow().as_ref().is_some_and(|(t, _)| t.contains(crate::settings::tr("无法打开文件", "Cannot open file"))));
            assert!(!w.recent.iter().any(|r| r.path == bad));
        });
    }

    /// A deep document needs more stack than a pool thread has.
    #[test]
    fn a_deep_document_opens_from_a_background_thread() {
        let files = Files::new();
        let path = files.put("deep.md", (0..60).map(|i| format!("{}- {i}\n", "  ".repeat(i))).collect::<String>().as_bytes());
        std::thread::Builder::new().stack_size(512 << 10).spawn(move || assert!(matches!(load(DocOpen::File(path)), Ok(handle::Loaded::Markdown(_))))).unwrap().join().unwrap();
    }
}
