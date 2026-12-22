//! The Fluent-style window chrome: the title bar with document tabs, the
//! start page (greeting, 新建 by type, templates, 最近), the Backstage
//! behind 文件, and the status bar.

use super::*;
use crate::fluent;
use pureoffice_opc::{Family, FileKind};

pub const TITLE_H: f32 = 40.;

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

    pub(super) fn title_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let on_home = self.active.is_none() && !self.backstage;
        let mut bar = div().w_full().h(px(TITLE_H)).flex().items_center().gap(px(2.)).pl(px(TRAFFIC_GAP)).pr(px(8.)).title_bar().bg(fluent::window_bg());
        bar = bar.child(
            self.tab_button("tab-home", on_home)
                .on_click(cx.listener(|w, _, _, cx| {
                    w.backstage = false;
                    w.show_home(cx)
                }))
                .child(fluent::icon("home", 16., if on_home { fluent::text() } else { fluent::text_secondary() }))
                .child(div().text_size(px(13.)).child(ui_text(crate::settings::tr("首页", "Home")))),
        );
        for ix in 0..self.tabs.len() {
            let d = &self.tabs[ix].view;
            let (title, path, dirty, family) = (d.title(cx), d.path(cx), d.dirty(cx), d.family());
            let on = self.active == Some(ix) && !self.backstage;
            bar = bar.child(
                self.tab_button(("tab", ix), on)
                    .max_w(px(220.))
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
        // ＋ opens the 新建 menu (one item per component).
        let menu = self.new_menu.then(|| {
            deferred(
                anchored().snap_to_window_with_margin(px(8.)).child(
                    div()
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
            )
        });
        bar = bar.child(
            div()
                .relative()
                .child(
                    div()
                        .id("tab-new")
                        .no_drag()
                        .size(px(28.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|d| d.bg(fluent::hover()))
                        .tip(crate::settings::tr("新建", "New"), None)
                        .on_click(cx.listener(|w, _, _, cx| {
                            w.new_menu = !w.new_menu;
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
                .child(div().text_size(px(12.)).text_color(if on { fluent::accent(family) } else { fluent::text_secondary() }).child(if on { crate::settings::tr("已加密", "Encrypted") } else { crate::settings::tr("加密", "Encrypt") }))
        });
        let modal = self.doc_modal(cx);
        bar.child(div().flex_1()).children(self.search_box(cx)).child(div().flex_1()).children(lock).child(div().no_drag().pr(px(6.)).text_size(px(12.)).text_color(fluent::text_secondary()).child(APP_NAME))
            .when(modal, |b| b.child(modal_shield("title-modal-shield", true)))
    }

    /// Commands of the active document matching the search text.
    fn search_hits(&self, cx: &App) -> Vec<crate::ribbon::CmdInfo> {
        let q = self.search.read(cx).text.trim().to_lowercase();
        let Some(t) = self.active.and_then(|i| self.tabs.get(i)) else { return vec![] };
        if q.is_empty() {
            return vec![];
        }
        t.view.commands(cx).into_iter().filter(|c| c.label.to_lowercase().contains(&q) || c.id.contains(&q)).take(8).collect()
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
        if let Some(t) = self.active.and_then(|i| self.tabs.get(i)).map(|t| t.view.clone()) {
            t.run_command(id, window, cx);
        }
        cx.notify();
    }

    fn search_box(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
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
                .no_drag()
                .relative()
                .w(px(300.))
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
                .child(div().w(px(150.)).text_size(px(11.)).line_height(px(15.)).text_color(fluent::text_secondary()).whitespace_nowrap().overflow_hidden().text_ellipsis().child(t.desc))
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
            .child(self.nav_item("home-recovery", "arrow_undo", crate::settings::tr("文档恢复", "Recovery"), self.nav == HomeNav::Recovery).on_click(cx.listener(|w, _, _, cx| { w.nav = HomeNav::Recovery; cx.notify(); })));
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
            .child(item("bs-back", "arrow_undo", crate::settings::tr("返回", "Back")).on_click(cx.listener(|w, _, _, cx| { w.backstage = false; cx.notify(); })))
            .child(div().h(px(12.)))
            .child(item("bs-home", "home", crate::settings::tr("首页", "Home")).on_click(cx.listener(|w, _, _, cx| { w.backstage = false; w.show_home(cx); })))
            .child(item("bs-new", "add", crate::settings::tr("新建", "New")).on_click(cx.listener(|w, _, _, cx| { w.backstage = false; w.nav = HomeNav::Templates; w.show_home(cx); })))
            .child(item("bs-open", "folder_open", crate::settings::tr("打开", "Open")).on_click(cx.listener(|w, _, window, cx| { w.backstage = false; w.open_dialog(window, cx); })))
            .child(div().mx(px(16.)).my(px(8.)).h(px(1.)).bg(gpui::white().opacity(0.3)))
            .child(item("bs-save", "save", crate::settings::tr("保存", "Save")).on_click(cx.listener(|w, _, window, cx| { w.backstage = false; w.save_active(false, window, cx); })))
            .child(item("bs-save-as", "save", crate::settings::tr("另存为", "Save as")).on_click(cx.listener(|w, _, window, cx| { w.backstage = false; w.save_active(true, window, cx); })))
            .child(item("bs-pdf", "document_pdf", crate::settings::tr("导出为 PDF", "Export as PDF")).on_click(cx.listener(|w, _, window, cx| { w.backstage = false; w.command_active(DocCommand::ExportPdf, window, cx); })))
            .child(item("bs-print", "print", crate::settings::tr("打印", "Print")).on_click(cx.listener(|w, _, window, cx| { w.backstage = false; w.command_active(DocCommand::Print, window, cx); })))
            .child(div().flex_1())
            .child(item("bs-close", "dismiss", crate::settings::tr("关闭", "Close")).on_click(cx.listener(|w, _, window, cx| { w.backstage = false; w.close_active(window, cx); })));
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

    pub(super) fn fluent_status(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.backstage {
            return None;
        }
        let st = self.status(cx)?;
        #[cfg(test)]
        {
            let mut samples=self.shell_zoom_samples.borrow_mut();
            if let Some(budget)=self.shell_zoom_budget.get() {
                assert!(samples.len()<budget,"shell status exceeded synthetic sample budget per transition");
            }
            let (viewport,needs_draw)=self.shell_frame_context.get();
            let effective=self.status(cx).unwrap().zoom;
            eprintln!("GPUI_TEST_SYNTHETIC_FRAME sample={} previous_label={:?} label={} effective_at_label={} viewport={:?} needs_draw_at_render={}",samples.len()+1,samples.last().map(|s|s.0),st.zoom,effective,viewport,needs_draw);
            samples.push((st.zoom,effective,viewport,needs_draw));
        }
        #[cfg(test)]
        if let Some(tab)=self.active.and_then(|ix| self.tabs.get(ix)) {
            super::status_test_capture::record(
                format!("{:?}",cx.entity_id()),
                format!("{:?}",tab.view.view().entity_id()),
                st.items.iter().map(ToString::to_string).collect(),
            );
        }
        let btn = |id: &'static str, icon: &'static str, tip: &'static str| {
            div().id(id).size(px(22.)).flex().items_center().justify_center().rounded(px(4.)).cursor_pointer().hover(|d| d.bg(fluent::hover())).tip(tip, None).child(fluent::icon(icon, 14., fluent::text_secondary()))
        };
        Some(
            div()
                .w_full()
                .h(px(26.))
                .flex_none()
                .flex()
                .items_center()
                .px(px(12.))
                .gap(px(16.))
                .bg(fluent::window_bg())
                .text_size(px(11.))
                .text_color(fluent::text_secondary())
                .children(st.items.into_iter().map(ui_text))
                .child(div().flex_1())
                .child(ui_text(st.language))
                .child(ui_text(st.kind))
                .child(ui_text(st.save))
                .child(btn("st-out", "zoom_out", crate::settings::tr("缩小", "Zoom out")).on_click(cx.listener(|w, _, window, cx| w.command_active(DocCommand::ZoomOut, window, cx))))
                .child(div().w(px(36.)).flex().justify_center().child(ui_text(format!("{}%", st.zoom))))
                .child(btn("st-in", "zoom_in", crate::settings::tr("放大", "Zoom in")).on_click(cx.listener(|w, _, window, cx| w.command_active(DocCommand::ZoomIn, window, cx))))
                .child(btn("st-fit", "page_fit", crate::settings::tr("适应窗口", "Fit")).on_click(cx.listener(|w, _, window, cx| w.command_active(DocCommand::ZoomPageWidth, window, cx))))
                .when(self.doc_modal(cx), |d| d.child(modal_shield("status-modal-shield", false))),
        )
    }
}
