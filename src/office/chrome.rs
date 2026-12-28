//! The Fluent-style window chrome: the title bar with document tabs, the
//! start page (greeting, 新建 by type, templates, 最近), the Backstage
//! behind 文件, and the status bar.

use super::*;
use crate::fluent;
use pureoffice_opc::{Family, FileKind};

pub const TITLE_H: f32 = 40.;
pub const STATUS_H: f32 = 26.;

/// Components the start page and the ＋ menu offer (the rest arrive with
/// their milestones).
pub const NEW_KINDS: &[Family] = &[Family::Writer, Family::Sheet, Family::Slides, Family::Markdown];

pub fn family_img(f: Family, size: f32) -> Img {
    img(family_icon(f)).size(px(size)).flex_none()
}

/// The icon for a path, by extension (recent list).
pub fn path_family(p: &std::path::Path) -> Family {
    FileKind::from_ext(p.extension().and_then(|e| e.to_str()).unwrap_or("")).family().unwrap_or(Family::Writer)
}

fn new_label(f: Family) -> &'static str {
    match f {
        Family::Writer => crate::settings::tr("空白文档", "Blank document"),
        Family::Sheet => crate::settings::tr("空白表格", "Blank workbook"),
        Family::Slides => crate::settings::tr("空白演示", "Blank presentation"),
        Family::Markdown => crate::settings::tr("Markdown 文档", "Markdown document"),
        Family::Pdf => "PDF",
    }
}

fn greeting() -> &'static str {
    let secs = crate::time::now() as i64 + crate::time::local_offset();
    match (secs.rem_euclid(86_400) / 3600) as u32 {
        5..=10 => crate::settings::tr("早上好", "Good morning"),
        11..=12 => crate::settings::tr("中午好", "Good afternoon"),
        13..=17 => crate::settings::tr("下午好", "Good afternoon"),
        _ => crate::settings::tr("晚上好", "Good evening"),
    }
}

/// Laid over a piece of chrome (title bar, Ribbon, status bar) while the
/// active document has a modal up: clicks and hover stop here, so tabs,
/// commands and their tooltips are out of reach and the dialog keeps focus.
/// Over the title bar it still moves the window.
pub(super) fn modal_shield(id: &'static str, title_bar: bool) -> Stateful<Div> {
    let shield = div().id(id).debug_selector(move || id.to_string()).absolute().inset_0().occlude();
    if title_bar { shield.title_bar() } else { shield }
}

/// The extensions 打开… accepts.
pub fn open_extensions() -> Vec<SharedString> {
    ["docx", "docm", "dotx", "dotm", "doc", "wps", "rtf", "odt", "html", "htm", "xml", "docxxml", "md", "markdown", "txt", "xlsx", "xlsm", "xltx", "xls", "xlsb", "et", "ods", "csv", "tsv", "pdf", "pptx", "pptm", "potx", "ppsx", "ppt", "dps"].iter().map(|s| SharedString::from(*s)).collect()
}

/// A command of the 文件 page, which the title bar search finds too.
struct FileCommand { id: &'static str, zh: &'static str, en: &'static str, icon: &'static str, keys: Option<&'static str>, also: &'static str }

/// In the page's order.
const FILE_COMMANDS: &[FileCommand] = &[
    FileCommand { id: "bs-new", zh: "新建", en: "New", icon: "add", keys: None, also: "" },
    FileCommand { id: "bs-open", zh: "打开", en: "Open", icon: "folder_open", keys: Some("⌘O"), also: "" },
    FileCommand { id: "bs-save", zh: "保存", en: "Save", icon: "save", keys: Some("⌘S"), also: "" },
    FileCommand { id: "bs-save-as", zh: "另存为", en: "Save as", icon: "save", keys: Some("⇧⌘S"), also: "保存副本" },
    FileCommand { id: "bs-pdf", zh: "导出为 PDF", en: "Export as PDF", icon: "document_pdf", keys: Some("⇧⌘P"), also: "输出为 PDF" },
    FileCommand { id: "bs-print", zh: "打印", en: "Print", icon: "print", keys: Some("⌘P"), also: "" },
    FileCommand { id: "bs-trash", zh: "回收站", en: "Trash", icon: "delete", keys: None, also: "" },
    FileCommand { id: "bs-settings", zh: "设置", en: "Settings", icon: "settings", keys: Some("⌘,"), also: "选项 偏好" },
    FileCommand { id: "bs-close", zh: "关闭", en: "Close", icon: "dismiss", keys: Some("⌘W"), also: "" },
];

impl FileCommand {
    fn info(&self) -> crate::ribbon::CmdInfo {
        crate::ribbon::CmdInfo { id: self.id, label: crate::settings::tr(self.zh, self.en), icon: self.icon, keys: self.keys.map(crate::shortcuts::keys) }
    }
    /// `q` is lower case. One Latin letter is in most names: it finds none.
    fn matches(&self, q: &str) -> bool {
        (q.len() > 1) && [self.zh, self.en, self.also].iter().any(|s| s.to_lowercase().contains(q))
    }
}

/// 设置 / 回收站 live in the notes window; it opens once this update is done.
pub(super) fn open_notes_view(view: crate::app::View, cx: &mut App) { cx.defer(move |cx| crate::quick_note::open_view(view, cx)); }

impl OfficeWindow {
    pub fn new_of(&mut self, f: Family, window: &mut Window, cx: &mut Context<Self>) {
        self.new_menu = false;
        self.backstage = false;
        self.add_tab(if f == Family::Writer { DocOpen::Blank } else { DocOpen::New(f) }, window, cx);
    }

    fn tab_button(&self, id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
        div()
            .id(id)
            .no_drag()
            .h(px(30.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(6.))
            .cursor_pointer()
            .when(on, |d| d.bg(fluent::surface()).shadow_sm().text_color(fluent::text()))
            .when(!on, |d| d.text_color(fluent::text_secondary()).hover(|d| d.bg(fluent::hover())))
    }

    /// What the strip of tabs is scrolled for: the active tab, how many there are, the window's width.
    pub(super) fn tabs_now(&self, window: &Window) -> (Option<usize>, usize, i32) {
        (self.active, self.tabs.len(), f32::from(window.viewport_size().width) as i32)
    }

    pub(super) fn title_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_home = self.active.is_none() && !self.backstage;
        // A narrow window gives its room to the tabs: words beside icons go,
        // the search box shrinks, and what still doesn't fit scrolls.
        let vw = f32::from(window.viewport_size().width);
        let (words, search_w) = (vw >= 860., (vw * 0.3).clamp(132., 300.));
        // The active tab comes into view when it or the window changes, not
        // while the user scrolls. Twice: the first frame still goes by the
        // strip's old size.
        let shown = self.tabs_now(window);
        if self.tab_shown != shown { (self.tab_shown, self.tab_follow) = (shown, 2); }
        if self.tab_follow > 0 {
            self.tab_follow -= 1;
            if let Some(ix) = self.active { self.tab_scroll.scroll_to_item(ix); }
            if self.tab_follow > 0 { window.request_animation_frame(); }
        }
        let mut strip = div().id("tab-strip").debug_selector(|| "tab-strip".into()).flex().items_center().h_full().min_w_0().gap(px(2.)).overflow_x_scroll().track_scroll(&self.tab_scroll);
        let mut bar = div().w_full().h(px(TITLE_H)).flex().items_center().gap(px(2.)).pl(px(TRAFFIC_GAP)).pr(px(8.)).title_bar().bg(fluent::window_bg());
        bar = bar.child(
            self.tab_button("tab-home", on_home).flex_none()
                .on_click(cx.listener(|w, _, _, cx| {
                    w.backstage = false;
                    w.show_home(cx)
                }))
                .child(fluent::icon("home", 16., if on_home { fluent::text() } else { fluent::text_secondary() }))
                .when(words, |d| d.child(div().text_size(px(13.)).child(ui_text(crate::settings::tr("首页", "Home"))))),
        );
        for ix in 0..self.tabs.len() {
            let d = &self.tabs[ix].view;
            let (title, path, dirty, family) = (d.title(cx), d.path(cx), d.dirty(cx), d.family());
            let on = self.active == Some(ix) && !self.backstage;
            strip = strip.child(
                self.tab_button(("tab", ix), on)
                    .debug_selector(move || format!("doc-tab-{ix}"))
                    .max_w(px(220.))
                    .min_w(px(110.))
                    .pr(px(4.))
                    .on_click(cx.listener(move |w, _, window, cx| {
                        w.backstage = false;
                        w.switch_tab(ix, window, cx)
                    }))
                    .tip_label(tab_tip(&title, path.as_deref(), dirty), crate::ui::TipSide::Below)
                    .child(family_img(family, 16.))
                    .child(div().min_w_0().flex_1().text_size(px(13.)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(ui_text(title)))
                    .when(dirty, |d| d.child(div().size(px(6.)).rounded_full().bg(fluent::accent(family)).flex_shrink_0()))
                    .child(
                        div()
                            .id(("tab-close", ix))
                            .size(px(20.))
                            .flex_none()
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|d| d.bg(fluent::pressed()))
                            .on_click(cx.listener(move |w, _, window, cx| {
                                cx.stop_propagation();
                                w.close_tab(ix, window, cx);
                            }))
                            .child(fluent::icon("dismiss", 12., fluent::text_secondary())),
                    ),
            );
        }
        bar = bar.child(strip);
        // ＋ opens the 新建 menu (one item per component).
        let vp = window.viewport_size();
        let menu = self.new_menu.then(|| {
            let backdrop = deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.))).child(
                div().id("new-menu-backdrop").occlude().w(vp.width).h(vp.height).on_mouse_down(MouseButton::Left, cx.listener(|w, _, window, cx| { cx.stop_propagation(); w.close_new_menu(window, cx); })),
            )).with_priority(1);
            let panel = deferred(
                anchored().snap_to_window_with_margin(px(8.)).child(
                    div()
                        .id("new-menu")
                        .debug_selector(|| "new-menu".into())
                        .occlude()
                        .mt(px(34.))
                        .w(px(200.))
                        .p(px(4.))
                        .flex()
                        .flex_col()
                        .bg(fluent::surface())
                        .rounded(px(8.))
                        .border_1()
                        .border_color(fluent::stroke())
                        .shadow_lg()
                        .children(NEW_KINDS.iter().map(|&f| {
                            div()
                                .id(("new-kind", f as usize))
                                .h(px(34.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|d| d.bg(fluent::hover()))
                                .on_click(cx.listener(move |w, _, window, cx| w.new_of(f, window, cx)))
                                .child(family_img(f, 20.))
                                .child(div().text_size(px(13.)).text_color(fluent::text()).child(ui_text(new_label(f))))
                        })),
                ),
            ).with_priority(2);
            div().child(backdrop).child(panel)
        });
        bar = bar.child(
            div()
                .relative()
                .flex_none()
                .child(
                    div()
                        .id("tab-new")
                        .debug_selector(|| "tab-new".into())
                        .no_drag()
                        .size(px(28.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|d| d.bg(fluent::hover()))
                        .tip(crate::settings::tr("新建", "New"), None)
                        // The window has the keyboard while the menu is open: Esc closes it.
                        .on_click(cx.listener(|w, _, window, cx| {
                            w.new_menu = true;
                            window.focus(&w.focus);
                            cx.notify();
                        }))
                        .child(fluent::icon("add", 16., fluent::text_secondary())),
                )
                .children(menu),
        );
        // 加密: shown for documents that save in a format with an open password.
        let lock = self.active.and_then(|i| self.tabs.get(i)).filter(|t| t.view.can_encrypt(cx)).map(|t| {
            let on = t.view.encrypted(cx);
            let family = t.view.family();
            div()
                .id("title-encrypt")
                .no_drag()
                .flex_none()
                .h(px(28.))
                .px(px(8.))
                .mr(px(6.))
                .flex()
                .items_center()
                .gap(px(4.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|d| d.bg(fluent::hover()))
                .tip(if on { crate::settings::tr("已设置打开密码，点击修改或移除", "Password protected; click to change or remove") } else { crate::settings::tr("用密码加密此文档", "Encrypt this document with a password") }, None)
                .on_click(cx.listener(|w, _, window, cx| w.open_protect(window, cx)))
                .child(fluent::icon(if on { "lock_closed" } else { "lock_open" }, 16., if on { fluent::accent(family) } else { fluent::text_secondary() }))
                .when(words, |d| d.child(div().text_size(px(12.)).text_color(if on { fluent::accent(family) } else { fluent::text_secondary() }).child(if on { crate::settings::tr("已加密", "Encrypted") } else { crate::settings::tr("加密", "Encrypt") })))
        });
        let modal = self.doc_modal(cx);
        bar.child(div().flex_1()).children(self.search_box(search_w, cx)).child(div().flex_1()).children(lock).when(words, |d| d.child(div().no_drag().flex_none().pr(px(6.)).text_size(px(12.)).text_color(fluent::text_secondary()).child(APP_NAME)))
            .when(modal, |b| b.child(modal_shield("title-modal-shield", true)))
    }

    /// Commands of the active document matching the search text.
    fn search_hits(&self, cx: &App) -> Vec<crate::ribbon::CmdInfo> {
        let q = self.search.read(cx).text.trim().to_lowercase();
        let Some(t) = self.active.and_then(|i| self.tabs.get(i)) else { return vec![] };
        if q.is_empty() {
            return vec![];
        }
        let mut hits: Vec<_> = t.view.commands(cx).into_iter().filter(|c| c.label.to_lowercase().contains(&q) || c.id.contains(&q)).collect();
        // The 文件 page's commands aren't on the Ribbon; they come first.
        let file: Vec<_> = FILE_COMMANDS.iter().filter(|c| c.matches(&q)).map(|c| c.info()).filter(|c| hits.iter().all(|h| h.label != c.label)).collect();
        hits.splice(0..0, file);
        hits.truncate(8);
        hits
    }

    /// Run one of [`FILE_COMMANDS`]; false for an id that isn't one.
    pub(super) fn run_file_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !FILE_COMMANDS.iter().any(|c| c.id == id) { return false }
        self.close_backstage(window, cx);
        match id {
            "bs-new" => { self.nav = HomeNav::Templates; self.show_home(cx) }
            "bs-open" => self.open_dialog(window, cx),
            "bs-save" => self.save_active(false, window, cx),
            "bs-save-as" => self.save_active(true, window, cx),
            "bs-pdf" => self.command_active(DocCommand::ExportPdf, window, cx),
            "bs-print" => self.command_active(DocCommand::Print, window, cx),
            "bs-close" => self.close_active(window, cx),
            "bs-trash" => open_notes_view(crate::app::View::Trash, cx),
            _ => open_notes_view(crate::app::View::Settings, cx),
        }
        true
    }

    /// Closes the ＋ menu: the document has the keyboard again.
    pub(super) fn close_new_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_menu = false;
        self.restore_document_focus(None, true, window, cx);
        cx.notify();
    }

    /// Back from the 文件 page: the document has the keyboard again.
    pub(super) fn close_backstage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backstage = false;
        self.restore_document_focus(None, true, window, cx);
        cx.notify();
    }

    pub(super) fn on_search(&mut self, ev: crate::input::TextFieldEvent, window: &mut Window, cx: &mut Context<Self>) {
        use crate::input::TextFieldEvent as E;
        let n = self.search_hits(cx).len();
        match ev {
            E::Changed => self.search_ix = 0,
            E::Down => self.search_ix = (self.search_ix + 1).min(n.saturating_sub(1)),
            E::Up => self.search_ix = self.search_ix.saturating_sub(1),
            E::Submit => {
                if let Some(c) = self.search_hits(cx).get(self.search_ix).cloned() {
                    self.run_search(c.id, window, cx);
                }
            }
            E::Cancel => self.end_search(window, cx),
            _ => {}
        }
        cx.notify();
    }

    fn end_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |f, cx| f.set_text("", cx));
        if let Some(t) = self.active.and_then(|i| self.tabs.get(i)) {
            window.focus(&t.view.focus_handle(cx));
        }
    }

    fn run_search(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.end_search(window, cx);
        if self.run_file_command(id, window, cx) { return cx.notify() }
        if let Some(t) = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.view.clone()) {
            t.run_command(id, window, cx);
        }
        cx.notify();
    }

    fn search_box(&mut self, w: f32, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.active?;
        let hits = self.search_hits(cx);
        let ix = self.search_ix;
        let list = (!hits.is_empty()).then(|| {
            deferred(
                anchored().snap_to_window_with_margin(px(8.)).child(
                    div()
                        .occlude()
                        .mt(px(32.))
                        .w(px(320.))
                        .p(px(4.))
                        .flex()
                        .flex_col()
                        .bg(fluent::surface())
                        .rounded(px(8.))
                        .border_1()
                        .border_color(fluent::stroke())
                        .shadow_lg()
                        .children(hits.into_iter().enumerate().map(|(i, c)| {
                            let id = c.id;
                            div()
                                .id(("search-hit", i))
                                .h(px(32.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .when(i == ix, |d| d.bg(fluent::hover()))
                                .hover(|d| d.bg(fluent::hover()))
                                .on_click(cx.listener(move |w, _, window, cx| w.run_search(id, window, cx)))
                                .child(fluent::icon(c.icon, 16., fluent::text()))
                                .child(div().flex_1().text_size(px(13.)).text_color(fluent::text()).child(ui_text(c.label)))
                                .children(c.keys.map(|k| div().text_size(px(11.)).text_color(fluent::text_secondary()).child(k)))
                        })),
                ),
            )
        });
        Some(
            div()
                .debug_selector(|| "command-search".into())
                .no_drag()
                .relative()
                .flex_none()
                .w(px(w))
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .bg(fluent::surface())
                .border_1()
                .border_color(fluent::stroke())
                .child(fluent::icon("search", 14., fluent::text_secondary()))
                .child(div().flex_1().min_w_0().child(self.search.clone()))
                .children(list),
        )
    }

    fn nav_item(&self, id: &'static str, icon: &'static str, label: &'static str, on: bool) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(36.))
            .mx(px(8.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(6.))
            .cursor_pointer()
            .when(on, |d| d.bg(fluent::surface()).font_weight(FontWeight::SEMIBOLD))
            .hover(|d| d.bg(fluent::hover()))
            .child(fluent::icon(icon, 18., fluent::text()))
            .child(div().text_size(px(13.)).text_color(fluent::text()).child(ui_text(label)))
    }

    pub(super) fn heading(zh: &'static str, en: &'static str) -> Div {
        div().text_size(px(16.)).line_height(px(24.)).font_weight(FontWeight::SEMIBOLD).text_color(fluent::text()).pb(px(12.)).child(ui_text(crate::settings::tr(zh, en)))
    }

    fn new_tiles(&self, cx: &mut Context<Self>) -> Div {
        div().flex().flex_wrap().gap(px(16.)).children(NEW_KINDS.iter().map(|&f| {
            div()
                .id(("tile-new", f as usize))
                .w(px(150.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .cursor_pointer()
                .on_click(cx.listener(move |w, _, window, cx| w.new_of(f, window, cx)))
                .child(
                    div()
                        .h(px(108.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(fluent::divider())
                        .bg(fluent::surface())
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|d| d.border_color(fluent::accent(f)).shadow_md())
                        .child(family_img(f, 44.)),
                )
                .child(div().text_size(px(13.)).text_color(fluent::text()).child(ui_text(new_label(f))))
        }))
    }

    fn template_tiles(&self, cx: &mut Context<Self>, prefix: &'static str) -> Div {
        div().flex().flex_wrap().gap(px(16.)).children(templates().iter().filter(|t| t.thumb != 0).map(|t| {
            let id = t.id;
            div()
                .id((prefix, t.thumb as usize))
                .w(px(150.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .cursor_pointer()
                .on_click(cx.listener(move |w, _, window, cx| w.new_from_template(id, window, cx)))
                .child(div().w(px(150.)).h(px(186.)).rounded(px(6.)).border_1().border_color(fluent::divider()).bg(fluent::surface()).overflow_hidden().hover(|d| d.border_color(fluent::accent(Family::Writer)).shadow_md()).child(template_thumb(t.thumb)))
                .child(div().text_size(px(13.)).text_color(fluent::text()).child(ui_text(t.name)))
                .child(div().w(px(150.)).text_size(px(11.)).line_height(px(15.)).text_color(fluent::text_secondary()).whitespace_nowrap().overflow_hidden().text_ellipsis().child(ui_text(t.desc)))
        }))
    }

    fn recent_table(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.recent.is_empty() {
            return div().py(px(8.)).text_size(px(13.)).text_color(fluent::text_secondary()).child(ui_text(crate::settings::tr("还没有最近使用的文件。打开或保存文件后会显示在这里。", "No recent files yet. Files you open or save show up here."))).into_any_element();
        }
        let head = div()
            .h(px(32.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(fluent::divider())
            .text_size(px(12.))
            .text_color(fluent::text_secondary())
            .child(div().w(px(24.)))
            .child(div().flex_1().child(ui_text(crate::settings::tr("名称", "Name"))))
            .child(div().w(px(140.)).child(ui_text(crate::settings::tr("打开时间", "Opened"))));
        let mut list = div().flex().flex_col().child(head);
        for doc in self.recent.iter().take(30) {
            let path = doc.path.clone();
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
            let dir = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
            let f = path_family(&path);
            let row = div()
                    .id(Arc::<std::path::Path>::from(path.as_path()))
                    .h(px(48.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|d| d.bg(fluent::hover()))
                    .on_click(cx.listener(move |w, _, window, cx| w.open_path(path.clone(), window, cx)))
                    .child(family_img(f, 24.))
                    .child(div().flex_1().min_w_0().flex().flex_col().child(div().text_size(px(13.)).text_color(fluent::text()).child(ui_text(name))).child(div().text_size(px(11.)).text_color(fluent::text_secondary()).whitespace_nowrap().overflow_hidden().text_ellipsis().child(ui_text(dir))))
                    .child(div().w(px(140.)).text_size(px(12.)).text_color(fluent::text_secondary()).child(ui_text(fmt_time(doc.opened))));
            #[cfg(test)]
            let row = row.debug_selector({ let name=doc.path.file_name().unwrap_or_default().to_string_lossy().into_owned(); move || format!("recent-row-{name}") });
            list = list.child(row);
        }
        list.into_any_element()
    }

    pub(super) fn start_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = div()
            .w(px(NAV_W))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .pt(px(8.))
            .gap(px(2.))
            .bg(fluent::window_bg())
            .child(self.nav_item("home-start", "home", crate::settings::tr("首页", "Home"), self.nav == HomeNav::Start).on_click(cx.listener(|w, _, _, cx| { w.nav = HomeNav::Start; cx.notify(); })))
            .child(self.nav_item("home-new", "add", crate::settings::tr("新建", "New"), self.nav == HomeNav::Templates).on_click(cx.listener(|w, _, _, cx| { w.nav = HomeNav::Templates; cx.notify(); })))
            .child(self.nav_item("home-open", "folder_open", crate::settings::tr("打开", "Open"), false).on_click(cx.listener(|w, _, window, cx| w.open_dialog(window, cx))))
            .child(self.nav_item("home-recent", "history", crate::settings::tr("最近", "Recent"), self.nav == HomeNav::Recent).on_click(cx.listener(|w, _, _, cx| { w.nav = HomeNav::Recent; cx.notify(); })))
            .child(self.nav_item("home-recovery", "arrow_undo", crate::settings::tr("文档恢复", "Recovery"), self.nav == HomeNav::Recovery).on_click(cx.listener(|w, _, _, cx| { w.nav = HomeNav::Recovery; cx.notify(); })))
            .child(div().flex_1())
            .child(self.nav_item("home-trash", "delete", crate::settings::tr("回收站", "Trash"), false).debug_selector(|| "home-trash".into()).on_click(|_, _, cx| open_notes_view(crate::app::View::Trash, cx)))
            .child(self.nav_item("home-settings", "settings", crate::settings::tr("设置", "Settings"), false).mb(px(8.)).debug_selector(|| "home-settings".into()).on_click(|_, _, cx| open_notes_view(crate::app::View::Settings, cx)));
        let body: AnyElement = match self.nav {
            HomeNav::Start => div()
                .flex()
                .flex_col()
                .gap(px(28.))
                .child(div().text_size(px(24.)).line_height(px(32.)).text_color(fluent::text()).child(ui_text(greeting())))
                .child(div().flex().flex_col().child(Self::heading("新建", "New")).child(self.new_tiles(cx)))
                .child(div().flex().flex_col().child(Self::heading("模板", "Templates")).child(self.template_tiles(cx, "tpl")))
                .child(div().flex().flex_col().child(Self::heading("最近", "Recent")).child(self.recent_table(cx)))
                .into_any_element(),
            HomeNav::Templates => div().flex().flex_col().gap(px(28.)).child(div().flex().flex_col().child(Self::heading("新建", "New")).child(self.new_tiles(cx))).child(div().flex().flex_col().child(Self::heading("模板", "Templates")).child(self.template_tiles(cx, "tplb"))).into_any_element(),
            HomeNav::Recent => div().flex().flex_col().child(Self::heading("最近", "Recent")).child(self.recent_table(cx)).into_any_element(),
            HomeNav::Recovery => self.home_recovery(cx).into_any_element(),
        };
        let _ = window;
        div().flex_1().min_h_0().w_full().flex().bg(fluent::window_bg()).child(nav).child(
            div()
                .id("home-content")
                .flex_1()
                .min_w_0()
                .h_full()
                .mr(px(8.))
                .mb(px(8.))
                .rounded(px(8.))
                .bg(fluent::surface())
                .border_1()
                .border_color(fluent::divider())
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .px(px(40.))
                .py(px(32.))
                .child(body),
        )
    }

    /// 文件 → Backstage: the document's file commands in a full page.
    pub(super) fn backstage_page(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.active.and_then(|i| self.tabs.get(i))?;
        let family = t.view.family();
        let accent = fluent::accent(family);
        let title = t.view.title(cx);
        let path = t.view.path(cx);
        let st = t.view.status(cx);
        let item = |id: &'static str, icon: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(40.))
                .px(px(16.))
                .flex()
                .items_center()
                .gap(px(12.))
                .cursor_pointer()
                .text_color(gpui::white())
                .hover(|d| d.bg(gpui::white().opacity(0.15)))
                .child(fluent::icon(icon, 18., gpui::white()))
                .child(div().text_size(px(14.)).child(ui_text(label)))
        };
        let rail = div()
            .w(px(220.))
            .h_full()
            .flex()
            .flex_col()
            .py(px(8.))
            .bg(accent)
            .child(item("bs-back", "arrow_undo", crate::settings::tr("返回", "Back")).on_click(cx.listener(|w, _, window, cx| w.close_backstage(window, cx))))
            .child(div().h(px(12.)))
            .child(item("bs-home", "home", crate::settings::tr("首页", "Home")).on_click(cx.listener(|w, _, _, cx| { w.backstage = false; w.show_home(cx); })))
            .children(FILE_COMMANDS.iter().flat_map(|c| {
                let id = c.id;
                let before = match id {
                    "bs-save" => Some(div().mx(px(16.)).my(px(8.)).h(px(1.)).bg(gpui::white().opacity(0.3))),
                    "bs-trash" => Some(div().flex_1()),
                    _ => None,
                };
                let row = item(id, c.icon, crate::settings::tr(c.zh, c.en)).debug_selector(move || id.into()).on_click(cx.listener(move |w, _, window, cx| { w.run_file_command(id, window, cx); }));
                before.map(IntoElement::into_any_element).into_iter().chain([row.into_any_element()])
            }));
        let row = |k: &'static str, v: SharedString| div().flex().gap(px(16.)).py(px(6.)).child(div().w(px(90.)).text_size(px(13.)).text_color(fluent::text_secondary()).child(ui_text(k))).child(div().flex_1().text_size(px(13.)).text_color(fluent::text()).child(ui_text(v)));
        let info = div()
            .flex_1()
            .h_full()
            .bg(fluent::surface())
            .px(px(48.))
            .py(px(40.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().text_size(px(28.)).pb(px(20.)).text_color(fluent::text()).child(ui_text(crate::settings::tr("信息", "Info"))))
            .child(div().flex().items_center().gap(px(12.)).pb(px(16.)).child(family_img(family, 40.)).child(div().text_size(px(18.)).text_color(fluent::text()).child(ui_text(title))))
            .child(row(crate::settings::tr("类型", "Type"), format!("{} · {}", fluent::family_name(family), st.kind).into()))
            .child(row(crate::settings::tr("位置", "Location"), path.map(|p| p.display().to_string()).unwrap_or_else(|| crate::settings::tr("尚未保存", "Not saved yet").to_string()).into()))
            .child(row(crate::settings::tr("状态", "Status"), st.save.clone()))
            .children(st.items.into_iter().map(|i| row("", i)));
        Some(div().flex_1().min_h_0().w_full().flex().child(rail).child(info).into_any_element())
    }

    /// `narrow`: the zoom buttons matter more than the language and the format.
    /// What the status bar shows, for the tests: once per frame, drawn again or not.
    #[cfg(test)]
    pub(super) fn sample_status(&self, cx: &Context<Self>) {
        let (Some(st), Some(tab)) = (&self.status_line, self.active_tab()) else { return };
        let mut samples=self.shell_zoom_samples.borrow_mut();
        if let Some(budget)=self.shell_zoom_budget.get() {
            assert!(samples.len()<budget,"shell status exceeded synthetic sample budget per transition");
        }
        let (viewport,needs_draw)=self.shell_frame_context.get();
        let effective=self.status(cx).unwrap().zoom;
        eprintln!("GPUI_TEST_SYNTHETIC_FRAME sample={} previous_label={:?} label={} effective_at_label={} viewport={:?} needs_draw_at_render={}",samples.len()+1,samples.last().map(|s|s.0),st.zoom,effective,viewport,needs_draw);
        samples.push((st.zoom,effective,viewport,needs_draw));
        super::status_test_capture::record(format!("{:?}",cx.entity_id()),format!("{:?}",tab.view.view().entity_id()),st.items.iter().map(ToString::to_string).collect());
    }

    pub(super) fn fluent_status(&self, narrow: bool, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let st = self.status_line.as_ref()?;
        let btn = |id: &'static str, icon: &'static str, tip: &'static str| {
            div().id(id).size(px(22.)).flex().items_center().justify_center().rounded(px(4.)).cursor_pointer().hover(|d| d.bg(fluent::hover())).tip(tip, None).child(fluent::icon(icon, 14., fluent::text_secondary()))
        };
        Some(
            div()
                .w_full()
                .h(px(STATUS_H))
                .flex_none()
                .flex()
                .items_center()
                .px(px(12.))
                .gap(px(16.))
                .bg(fluent::window_bg())
                .text_size(px(11.))
                .text_color(fluent::text_secondary())
                .children(st.items.iter().cloned().map(ui_text))
                .child(div().flex_1())
                .when(!narrow, |d| d.child(ui_text(st.language.clone())).child(ui_text(st.kind)))
                .child(ui_text(st.save.clone()))
                .child(btn("st-out", "zoom_out", crate::settings::tr("缩小", "Zoom out")).on_click(cx.listener(|w, _, window, cx| w.command_active(DocCommand::ZoomOut, window, cx))))
                .child(div().w(px(36.)).flex().justify_center().child(ui_text(format!("{}%", st.zoom))))
                .child(btn("st-in", "zoom_in", crate::settings::tr("放大", "Zoom in")).on_click(cx.listener(|w, _, window, cx| w.command_active(DocCommand::ZoomIn, window, cx))))
                .child(btn("st-fit", "page_fit", crate::settings::tr("适应窗口", "Fit")).on_click(cx.listener(|w, _, window, cx| w.command_active(DocCommand::ZoomPageWidth, window, cx))))
                .when(self.doc_modal(cx), |d| d.child(modal_shield("status-modal-shield", false))),
        )
    }
}

#[cfg(test)]
mod shell_tests {
    use super::{Family, OfficeWindow, px};
    use crate::app::Workspace;
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, size};

    fn open(cx: &mut TestAppContext) -> (Entity<OfficeWindow>, &mut VisualTestContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::super::bind_keys);
        cx.add_window_view(OfficeWindow::new)
    }

    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }

    fn new_of(office: &Entity<OfficeWindow>, f: Family, cx: &mut VisualTestContext) { cx.update(|window, app| office.update(app, |w, cx| w.new_of(f, window, cx))); }

    /// Six documents at the smallest window: the tabs scroll, the active one
    /// stays in view, ＋ and the command search stay inside the window.
    #[gpui::test]
    fn a_narrow_title_bar_scrolls_its_tabs(cx: &mut TestAppContext) {
        let (office, cx) = open(cx);
        for _ in 0..3 { new_of(&office, Family::Writer, cx); new_of(&office, Family::Markdown, cx); }
        for (w, tab) in [(480., 5usize), (480., 0), (480., 3), (640., 5), (900., 0)] {
            cx.simulate_resize(size(px(w), px(600.)));
            cx.update(|window, app| office.update(app, |o, cx| o.switch_tab(tab, window, cx)));
            // The strip scrolls to the tab once it was laid out.
            for _ in 0..3 { draw(cx); }
            let names: [&'static str; 6] = ["doc-tab-0", "doc-tab-1", "doc-tab-2", "doc-tab-3", "doc-tab-4", "doc-tab-5"];
            let [strip, active, add, search] = ["tab-strip", names[tab], "tab-new", "command-search"].map(|s| cx.debug_bounds(s).unwrap_or_else(|| panic!("{s}")));
            assert!(active.size.width >= px(100.) && active.left() >= strip.left() - px(1.) && active.right() <= strip.right() + px(1.), "{w} {tab}: {active:?} in {strip:?}");
            assert!(add.left() >= strip.right() && add.right() <= search.left() && add.size.width == px(28.), "{w}: {add:?} {search:?}");
            assert!(search.size.width >= px(130.) && search.right() <= px(w), "{w}: {search:?}");
        }
    }

    #[gpui::test]
    fn escape_leaves_the_file_page_and_cmd_t_opens_a_tab(cx: &mut TestAppContext) {
        let (office, cx) = open(cx);
        cx.simulate_keystrokes("cmd-t");
        let families = |cx: &mut VisualTestContext| cx.update(|_, app| office.read(app).tabs.iter().map(|t| t.view.family()).collect::<Vec<_>>());
        assert_eq!(families(cx), [Family::Writer], "a text document from the start page");
        new_of(&office, Family::Sheet, cx);
        draw(cx);
        cx.simulate_keystrokes("cmd-t");
        assert_eq!(families(cx), [Family::Writer, Family::Sheet, Family::Sheet]);
        draw(cx);
        cx.update(|window, app| {
            let t = office.read(app).tabs[2].view.clone();
            assert!(t.focus_handle(app).contains_focused(window, app));
            office.update(app, |_, cx| cx.notify());
        });
        cx.update(|window, app| office.update(app, |w, cx| { w.backstage = true; window.focus(&w.focus); cx.notify(); }));
        draw(cx);
        cx.simulate_keystrokes("escape");
        draw(cx);
        cx.update(|window, app| {
            let w = office.read(app);
            assert!(!w.backstage && w.active == Some(2));
            assert!(w.tabs[2].view.focus_handle(app).contains_focused(window, app), "typing goes to the document again");
        });
        // ⌘T from the page itself leaves it too.
        cx.update(|window, app| office.update(app, |w, cx| { w.backstage = true; window.focus(&w.focus); cx.notify(); }));
        draw(cx);
        cx.simulate_keystrokes("cmd-t");
        cx.update(|_, app| assert!(!office.read(app).backstage && office.read(app).tabs.len() == 4));
    }

    /// The ＋ menu goes with Esc, a click elsewhere or another tab, and typing goes to the document again.
    #[gpui::test]
    fn the_new_menu_closes_with_escape_or_a_click_elsewhere(cx: &mut TestAppContext) {
        let (office, cx) = open(cx);
        new_of(&office, Family::Writer, cx);
        new_of(&office, Family::Markdown, cx);
        let is_open = |cx: &mut VisualTestContext| { draw(cx); cx.update(|_, app| office.read(app).new_menu) };
        let press = |cx: &mut VisualTestContext| { draw(cx); let at = cx.debug_bounds("tab-new").unwrap().center(); cx.simulate_click(at, Modifiers::default()); };
        for close in ["escape", "outside", "again", "tab"] {
            press(cx);
            assert!(is_open(cx), "{close}");
            match close {
                "escape" => cx.simulate_keystrokes("escape"),
                "outside" => cx.simulate_click(gpui::point(px(400.), px(500.)), Modifiers::default()),
                "again" => press(cx),
                _ => cx.update(|window, app| office.update(app, |w, cx| w.switch_tab(0, window, cx))),
            }
            assert!(!is_open(cx), "{close}");
            cx.update(|window, app| { let w = office.read(app); assert!(w.tabs[w.active.unwrap()].view.focus_handle(app).contains_focused(window, app), "{close}"); });
        }
        // The start page has the menu too.
        cx.update(|_, app| office.update(app, |w, cx| w.show_home(cx)));
        press(cx);
        assert!(is_open(cx));
        cx.simulate_keystrokes("escape");
        assert!(!is_open(cx));
    }

    /// The strips keep their last drawing while nothing they show changes, and
    /// what they show is never behind the document.
    #[gpui::test]
    fn the_shell_is_drawn_again_when_what_it_shows_changes(cx: &mut TestAppContext) {
        use crate::office::strip::drawn;
        let (office, cx) = open(cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        new_of(&office, Family::Writer, cx);
        // Any change to the window makes a frame; which strips does it draw?
        let frame = |cx: &mut VisualTestContext, change: &mut dyn FnMut(&mut OfficeWindow, &mut gpui::Window, &mut gpui::Context<OfficeWindow>)| {
            drawn::take();
            cx.update(|window, app| office.update(app, |w, cx| { change(w, window, cx); cx.notify(); }));
            draw(cx);
            drawn::take()
        };
        for _ in 0..4 { frame(cx, &mut |_, _, _| {}); }
        for _ in 0..3 { assert_eq!(frame(cx, &mut |_, _, _| {}), "", "nothing changed"); }
        // The first letter: a word more, and the title has its dot.
        let typed = frame(cx, &mut |w, _, cx| { w.active_writer_for_test().update(cx, |v, cx| v.insert_text("甲", cx)); });
        assert!(typed.contains('T') && typed.contains('S'), "{typed}");
        assert_eq!(frame(cx, &mut |_, _, _| {}), "");
        // A Ribbon button that shows whether it is on.
        let at = cx.debug_bounds("rb-b").expect("found in a frame that drew no Ribbon").center();
        drawn::take();
        cx.simulate_click(at, Modifiers::default());
        draw(cx);
        assert!(drawn::take().contains('R'), "bold is on");
        // Another look, another language, another document.
        for dark in [true, false] { assert_eq!(crate::theme::looking(dark, || frame(cx, &mut |_, _, _| {})), "RST", "dark: {dark}"); }
        frame(cx, &mut |w, window, cx| w.new_of(Family::Writer, window, cx));
        for _ in 0..4 { frame(cx, &mut |_, _, _| {}); }
        let back = frame(cx, &mut |w, window, cx| w.switch_tab(0, window, cx));
        assert!(back.contains('T') && back.contains('R') && back.contains('S'), "{back}");
    }

    /// A click on the Ribbon leaves the keyboard with the document.
    #[gpui::test]
    fn typing_goes_on_after_a_ribbon_click(cx: &mut TestAppContext) {
        let (office, cx) = open(cx);
        // Focus changes are only told to the front window.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        new_of(&office, Family::Writer, cx);
        draw(cx);
        cx.simulate_input("甲");
        draw(cx);
        let at = cx.debug_bounds("rb-b").unwrap().center();
        cx.simulate_click(at, Modifiers::default());
        // One frame notices the focus on the shell, the next takes keys again.
        for _ in 0..2 { draw(cx); }
        cx.simulate_input("乙");
        cx.update(|_, app| {
            let writer = office.read(app).active_writer_for_test();
            assert_eq!(writer.read(app).core.doc.blocks[0].text.text, "甲乙");
        });
    }

    #[gpui::test]
    fn the_command_search_finds_the_file_page_commands(cx: &mut TestAppContext) {
        let _settings = crate::settings::test_preferences_guard();
        let (office, cx) = open(cx);
        for f in [Family::Writer, Family::Sheet, Family::Slides, Family::Markdown] {
            new_of(&office, f, cx);
            for (q, id) in [("导出", "bs-pdf"), ("输出为", "bs-pdf"), ("pdf", "bs-pdf"), ("另存为", "bs-save-as"), ("设置", "bs-settings"), ("回收站", "bs-trash")] {
                let hits = cx.update(|_, app| office.update(app, |w, cx| { w.search.update(cx, |f, cx| f.set_text(q, cx)); w.search_hits(cx).iter().map(|c| c.id).collect::<Vec<_>>() }));
                assert!(hits.contains(&id), "{f:?} {q}: {hits:?}");
            }
        }
    }

    /// 设置 and 回收站 of the start page open the notes window on that page,
    /// and use it again while it is there.
    #[gpui::test]
    fn settings_and_trash_open_from_the_start_page(cx: &mut TestAppContext) {
        use crate::app::View;
        let _settings = crate::settings::test_preferences_guard();
        let (_office, cx) = open(cx);
        let views = |cx: &mut VisualTestContext| cx.update(|_, app| app.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()).map(|h| { let w = h.read(app).unwrap(); (w.view, w.current.is_some()) }).collect::<Vec<_>>());
        for (row, view) in [("home-settings", View::Settings), ("home-trash", View::Trash)] {
            draw(cx);
            let at = cx.debug_bounds(row).unwrap().center();
            cx.simulate_click(at, Modifiers::default());
            cx.run_until_parked();
            assert_eq!(views(cx), [(view, false)], "{row}: one window, no new document");
        }
    }

    /// 回收站 beside the open sidebar of a small note window: titles keep room.
    #[gpui::test]
    fn trash_titles_stay_readable_in_a_small_window(cx: &mut TestAppContext) {
        use crate::app::View;
        let _settings = crate::settings::test_preferences_guard();
        let (ws, cx) = cx.add_window_view(|window, cx| Workspace::new_view_window(View::Trash, window, cx));
        let store = cx.update(|_, app| app.global::<crate::shared_store::SharedStore>().clone());
        let doc = crate::model::Document { title: crate::model::RichText::plain("一个相当长的已删除文档标题"), ..Default::default() };
        let id = store.clone().create_from(&doc).unwrap();
        store.clone().delete(&id, None).unwrap();
        cx.update(|_, app| ws.update(app, |w, cx| { w.sidebar_open = true; w.show_view(View::Trash, cx) }));
        for (w, least) in [(640., 120.), (1200., 200.)] {
            cx.simulate_resize(size(px(w), px(800.)));
            draw(cx);
            let title = cx.debug_bounds("trash-title-0").unwrap();
            assert!(title.size.width >= px(least) && title.right() <= px(w), "{w}: {title:?}");
        }
    }
}
