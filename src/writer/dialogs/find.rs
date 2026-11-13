//! 查找替换 (7.6): the FindBar — a strip docked under the ribbon, not a
//! modal. The binary's `Find`/`render_find`/`find_step`/`replace_one`/
//! `replace_all` map to this entity's events; `WriterView` performs the
//! document work and feeds the match count back with `set_matches`.

use crate::input::{TextField, TextFieldEvent};
use crate::settings::tr;
use crate::theme;
use gpui::{prelude::FluentBuilder, *};

/// Events the bar emits; `WriterView` handles the document side.
#[derive(Clone, Debug)]
pub enum FindEvent {
    /// 查找框内容变了 (`query`, `case_sensitive`) — re-run the match scan.
    QueryChanged { query: String, case_sensitive: bool },
    /// 上一处/下一处 (or Enter / Shift+Enter in the find field).
    Step { forward: bool },
    /// 替换当前匹配.
    ReplaceCurrent { query: String, with: String, case_sensitive: bool },
    /// 全部替换.
    ReplaceAll { query: String, with: String, case_sensitive: bool },
    /// 替换 row opened/closed.
    ReplaceToggled { open: bool },
    /// ✕ / ESC closed the bar.
    Closed,
}

/// The 查找/替换 strip (7.6):
///
/// ```text
/// 查找内容 [____] [上一处] [下一处] [ ]区分大小写 [替换...] [×]
/// 替换为   [____] [替换]  [全部替换]           [收起替换]
/// ```
///
/// Kept as its own entity (like `editor::find::Find`) so it stays open —
/// and keeps its own focus — while the document steps through matches.
pub struct FindBar {
    pub find: Entity<TextField>,
    pub replace: Entity<TextField>,
    pub case_sensitive: bool,
    pub replace_open: bool,
    /// `Some((done, total))` once WriterView has scanned; `total == 0` shows
    /// `没有找到匹配项`.
    pub matches: Option<(usize, usize)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FindEvent> for FindBar {}

impl FindBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // TextField bakes Theme tokens in at construction; build under the
        // forced-light Writer override (render re-applies it).
        let find = cx.new(|cx| crate::theme::light(|| {
            let mut f = TextField::new("查找内容", cx);
            f.size = 13.;
            f.line_height = 20.;
            f
        }));
        let replace = cx.new(|cx| crate::theme::light(|| {
            let mut f = TextField::new("替换为", cx);
            f.size = 13.;
            f.line_height = 20.;
            f
        }));
        let subs = vec![
            cx.subscribe_in(&find, window, |this, _, ev: &TextFieldEvent, window, cx| this.on_find(ev, window, cx)),
            cx.subscribe_in(&replace, window, |this, _, ev: &TextFieldEvent, window, cx| this.on_replace(ev, window, cx)),
        ];
        window.focus(&find.read(cx).focus_handle(cx));
        find.update(cx, |f, cx| f.select_all_text(cx));
        FindBar { find, replace, case_sensitive: false, replace_open: false, matches: None, _subs: subs }
    }

    /// WriterView reports the match state after each `QueryChanged`/`Step`.
    /// `total == 0` shows `没有找到匹配项`.
    pub fn set_matches(&mut self, done: usize, total: usize, cx: &mut Context<Self>) {
        self.matches = Some((done, total));
        cx.notify();
    }

    /// Pre-fill the find field (⌘F with a selection copies it in, like the
    /// reference). Returns the query for an immediate `QueryChanged`.
    pub fn set_query(&self, query: &str, cx: &mut Context<Self>) {
        self.find.update(cx, |f, cx| f.set_text(query, cx));
    }

    fn query(&self, cx: &App) -> String {
        self.find.read(cx).text.clone()
    }

    pub fn search(&self, cx: &App) -> (String, bool) {
        (self.query(cx), self.case_sensitive)
    }

    fn with_text(&self, cx: &App) -> String {
        self.replace.read(cx).text.clone()
    }

    /// Find field: typing re-scans, Enter steps forward, Shift+Enter steps
    /// back, ESC closes — the `editor::find` contract.
    fn on_find(&mut self, ev: &TextFieldEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TextFieldEvent::Changed => {
                let query = self.query(cx);
                let case = self.case_sensitive;
                cx.emit(FindEvent::QueryChanged { query, case_sensitive: case });
            }
            TextFieldEvent::Submit => cx.emit(FindEvent::Step { forward: true }),
            TextFieldEvent::ShiftSubmit => cx.emit(FindEvent::Step { forward: false }),
            TextFieldEvent::Cancel => cx.emit(FindEvent::Closed),
            _ => {}
        }
        let _ = window;
        cx.notify();
    }

    /// Replace field: Enter = 替换当前, Shift+Enter = 全部替换, ESC closes.
    fn on_replace(&mut self, ev: &TextFieldEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TextFieldEvent::Submit => {
                let (q, w, c) = (self.query(cx), self.with_text(cx), self.case_sensitive);
                cx.emit(FindEvent::ReplaceCurrent { query: q, with: w, case_sensitive: c });
            }
            TextFieldEvent::ShiftSubmit => {
                let (q, w, c) = (self.query(cx), self.with_text(cx), self.case_sensitive);
                cx.emit(FindEvent::ReplaceAll { query: q, with: w, case_sensitive: c });
            }
            TextFieldEvent::Cancel => cx.emit(FindEvent::Closed),
            _ => {}
        }
        let _ = window;
        cx.notify();
    }
}

impl Render for FindBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Docked inside the forced-light Writer chrome, but drawn after the
        // root `theme::light` closure returns — re-apply the override.
        crate::theme::light(|| self.bar(cx))
    }
}

impl FindBar {
    fn bar(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (done, total) = self.matches.unwrap_or((0, 0));
        let none = self.matches.is_some() && total == 0;
        let btn = |id: &'static str, lbl: &'static str| {
            div()
                .id(id)
                .debug_selector(|| id.to_string())
                .h(px(26.))
                .px(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(crate::fluent::text())
                .hover(|s| s.bg(crate::fluent::hover()))
                .child(lbl)
        };
        let field = |id: &'static str, e: &Entity<TextField>, w: f32| {
            div()
                .debug_selector(|| id.to_string())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .h(px(26.))
                .w(px(w))
                .px(px(6.))
                .flex()
                .items_center()
                .bg(crate::fluent::surface())
                .border_1()
                .border_color(crate::fluent::stroke())
                .rounded(px(6.))
                .child(e.clone())
        };

        let mut bar = div()
            .id("find-bar")
            .key_context("WriterFind")
            .flex()
            .flex_col()
            .w(px(560.))
            .bg(crate::fluent::surface())
            .border_1()
            .border_color(crate::fluent::stroke())
            .rounded(px(10.))
            .shadow(theme::shadow_menu())
            .py(px(6.))
            .px(px(8.))
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().w(px(56.)).flex_none().text_size(px(12.)).text_color(crate::fluent::text_secondary()).child(tr("查找内容", "Find")))
                    .child(field("find-query-field", &self.find, 200.))
                    .child(
                        // 上一处 / 下一处
                        btn("find-prev", tr("上一处", "Previous")).on_click(cx.listener(|_, _, _, cx| cx.emit(FindEvent::Step { forward: false }))),
                    )
                    .child(btn("find-next", tr("下一处", "Next")).on_click(cx.listener(|_, _, _, cx| cx.emit(FindEvent::Step { forward: true }))))
                    .child(
                        // 区分大小写
                        div()
                            .id("find-case")
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .cursor_pointer()
                            .child(div().size(px(14.)).flex_none().flex().items_center().justify_center().rounded(px(3.)).border_1().border_color(if self.case_sensitive { crate::fluent::accent(pureoffice_opc::Family::Writer) } else { crate::fluent::text_secondary() }).when(self.case_sensitive, |d| d.bg(crate::fluent::accent(pureoffice_opc::Family::Writer)).child(crate::fluent::icon("checkmark", 10., gpui::white()))))
                            .child(div().text_size(px(12.)).text_color(crate::fluent::text_secondary()).child(tr("区分大小写", "Aa")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.case_sensitive = !this.case_sensitive;
                                let query = this.query(cx);
                                let case = this.case_sensitive;
                                cx.emit(FindEvent::QueryChanged { query, case_sensitive: case });
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        // 替换... / 收起替换
                        btn("find-toggle", if self.replace_open { tr("收起替换", "Hide") } else { tr("替换...", "Replace...") }).on_click(cx.listener(|this, _, _, cx| {
                            this.replace_open = !this.replace_open;
                            let open = this.replace_open;
                            cx.emit(FindEvent::ReplaceToggled { open });
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .id("find-close")
                            .size(px(22.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(crate::fluent::hover()))
                            .child(crate::fluent::icon("dismiss", 12., crate::fluent::text_secondary()))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FindEvent::Closed))),
                    ),
            );

        // 没有找到匹配项 / n/m — right under the find field.
        if self.matches.is_some() {
            bar = bar.child(
                div()
                    .pl(px(62.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(if none { Hsla::from(gpui::rgb(0xC50F1F)) } else { crate::fluent::text_secondary() })
                    .child(if none { tr("没有找到匹配项", "No matches").to_string() } else { format!("{done}/{total}") }),
            );
        }

        if self.replace_open {
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().w(px(56.)).flex_none().text_size(px(12.)).text_color(crate::fluent::text_secondary()).child(tr("替换为", "Replace")))
                    .child(field("find-replace-field", &self.replace, 200.))
                    .child(btn("find-replace", tr("替换", "Replace")).on_click(cx.listener(|this, _, _, cx| {
                        let (q, w, c) = (this.query(cx), this.with_text(cx), this.case_sensitive);
                        cx.emit(FindEvent::ReplaceCurrent { query: q, with: w, case_sensitive: c });
                    })))
                    .child(btn("find-replace-all", tr("全部替换", "All")).on_click(cx.listener(|this, _, _, cx| {
                        let (q, w, c) = (this.query(cx), this.with_text(cx), this.case_sensitive);
                        cx.emit(FindEvent::ReplaceAll { query: q, with: w, case_sensitive: c });
                    }))),
            );
        }
        bar
    }
}
