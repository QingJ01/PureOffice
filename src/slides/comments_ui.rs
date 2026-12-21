//! 审阅 › 批注: the comments pane, markers on the slide, and adding,
//! replying to, editing and deleting comments (each one undo step).

use super::SlidesView;
use crate::{fd, fluent, input::{TextField, TextFieldEvent}};
use gpui::{prelude::FluentBuilder, *};
use pureoffice_opc::Family;
use pureoffice_slides::comments::{Comment, initials, snap};

fn tr(zh: &'static str, en: &'static str) -> &'static str { crate::settings::tr(zh, en) }
const F: Family = Family::Slides;

/// What the draft box is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Draft { New, Reply(usize), Edit(usize, Option<usize>) }

#[derive(Default)]
pub(super) struct CommentsUi {
    /// The pane and the markers are shown.
    pub show: bool,
    pub selected: Option<usize>,
    pub draft: Option<Draft>,
    pub field: Option<Entity<TextField>>,
    pub author: Option<Entity<TextField>>,
}

/// Local time as the comment's `dt`.
fn now() -> String {
    let (y, m, d, h, mi) = pureoffice_core::time::civil(pureoffice_core::time::now());
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:00.000")
}

/// `2026-03-01T10:20:30.000` → `2026-03-01 10:20`.
fn short_time(t: &str) -> String { t.get(..16).map(|s| s.replace('T', " ")).unwrap_or_else(|| t.to_string()) }

impl SlidesView {
    fn comments(&self) -> &[Comment] { self.pres.slides.get(self.current).map(|s| s.comments.as_slice()).unwrap_or(&[]) }

    fn comment_author(&self, cx: &App) -> String {
        let typed = self.ext.comments.author.as_ref().map(|f| f.read(cx).text.trim().to_string()).unwrap_or_default();
        if !typed.is_empty() { return typed; }
        self.pres.slides.iter().flat_map(|s| &s.comments).flat_map(|c| std::iter::once(c).chain(&c.replies)).max_by(|a, b| a.time.cmp(&b.time)).map(|c| c.author.clone()).unwrap_or_else(|| tr("本地作者", "Local Author").into())
    }

    fn ensure_comment_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ext.comments.field.is_none() {
            let f = cx.new(|cx| TextField::new(tr("输入批注内容，按回车发布", "Type a comment, Enter to post"), cx));
            let sub = cx.subscribe_in(&f, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.post_comment(window, cx),
                TextFieldEvent::Cancel => { v.ext.comments.draft = None; window.focus(&v.focus); cx.notify(); }
                _ => {}
            });
            self._subs.push(sub);self.ext.comments.field = Some(f);
        }
        if self.ext.comments.author.is_none() {
            let name = self.comment_author(cx);
            self.ext.comments.author = Some(cx.new(|cx| { let mut f = TextField::new(tr("作者", "Author"), cx); f.set_text(&name, cx); f }));
        }
    }

    fn start_draft(&mut self, draft: Draft, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window, cx);if self.editing { return; }
        self.ensure_comment_fields(window, cx);
        self.ext.comments.show = true;self.ext.comments.draft = Some(draft);
        if let Some(f) = self.ext.comments.field.clone() { f.update(cx, |f, cx| { f.set_text(text, cx); f.select_all_text(cx); }); window.focus(&f.focus_handle(cx)); }
        cx.notify();
    }

    /// 新建批注: on the selected object's top-right corner, else the slide's top-left.
    pub fn new_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.master_mode || self.show.is_some() { return; }
        self.start_draft(Draft::New, "", window, cx);
    }

    pub fn toggle_comments(&mut self, cx: &mut Context<Self>) { self.ext.comments.show = !self.ext.comments.show; if !self.ext.comments.show { self.ext.comments.draft = None; } cx.notify(); }

    fn edit_comments(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Vec<Comment>)) {
        self.checkpoint();
        let Some(s) = self.pres.slides.get_mut(self.current) else { return };
        f(&mut s.comments);s.comments_dirty = true;
        self.changed(cx);
    }

    /// 发布: the draft as a new comment, a reply or the edited text.
    pub(super) fn post_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.ext.comments.draft else { return };
        let text = self.ext.comments.field.as_ref().map(|f| f.read(cx).text.trim().to_string()).unwrap_or_default();
        if text.is_empty() { return; }
        let author = self.comment_author(cx);
        let make = |x: i64, y: i64| Comment { initials: initials(&author), author: author.clone(), time: now(), text: text.clone(), x: snap(x), y: snap(y), replies: vec![] };
        match draft {
            Draft::New => {
                let (x, y) = self.selected.and_then(|i| self.active_shape(i)).map(|s| (s.x + s.w, s.y)).unwrap_or((127_000, 127_000));
                let c = make(x.clamp(0, self.pres.size.0 - 254_000), y.clamp(0, self.pres.size.1 - 254_000));
                let mut at = 0;self.edit_comments(cx, |list| { list.push(c); at = list.len() - 1; });
                self.ext.comments.selected = Some(at);
            }
            Draft::Reply(i) => { let c = make(0, 0); self.edit_comments(cx, |list| if let Some(p) = list.get_mut(i) { p.replies.push(Comment { x: p.x, y: p.y, ..c }); }); self.ext.comments.selected = Some(i); }
            Draft::Edit(i, r) => self.edit_comments(cx, |list| if let Some(p) = list.get_mut(i) { match r { Some(r) => if let Some(q) = p.replies.get_mut(r) { q.text = text.clone(); }, None => p.text = text.clone() } }),
        }
        self.ext.comments.draft = None;
        window.focus(&self.focus);cx.notify();
    }

    /// 删除: a reply, or a comment with its replies.
    pub fn delete_comment(&mut self, i: usize, reply: Option<usize>, cx: &mut Context<Self>) {
        if self.comments().get(i).is_none() { return; }
        self.edit_comments(cx, |list| match reply { Some(r) => { if r < list[i].replies.len() { list[i].replies.remove(r); } } None => { list.remove(i); } });
        let n = self.comments().len();
        self.ext.comments.selected = (n > 0).then(|| i.min(n - 1));
        self.ext.comments.draft = None;
    }

    /// 上一条 / 下一条: through every comment of the deck.
    pub fn step_comment(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let all: Vec<(usize, usize)> = self.pres.slides.iter().enumerate().flat_map(|(s, sl)| (0..sl.comments.len()).map(move |c| (s, c))).collect();
        if all.is_empty() { self.note = Some(tr("演示文稿中没有批注", "No comments in this presentation").into()); cx.notify(); return; }
        let here = self.ext.comments.selected.map(|c| (self.current, c));
        let next = match here.and_then(|h| all.iter().position(|a| *a == h)) {
            Some(i) => if forward { (i + 1) % all.len() } else { (i + all.len() - 1) % all.len() },
            None => if forward { all.iter().position(|a| a.0 >= self.current).unwrap_or(0) } else { all.iter().rposition(|a| a.0 <= self.current).unwrap_or(all.len() - 1) },
        };
        self.end_edit(window, cx);if self.editing { return; }
        let (s, c) = all[next];
        if self.current != s { self.current = s; self.selected = None; self.group_stack.clear(); self.clear_animation_selection(); }
        self.ext.comments.show = true;self.ext.comments.selected = Some(c);
        cx.notify();
    }

    /// Markers (initials in a speech bubble) at each comment's place.
    pub(super) fn comment_markers(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !self.ext.comments.show || self.master_mode { return vec![]; }
        let k = self.scale;let sel = self.ext.comments.selected;
        self.comments().iter().enumerate().map(|(i, c)| {
            let on = sel == Some(i);
            div().id(("slide-comment-marker", i)).debug_selector(move || format!("slide-comment-marker-{i}")).absolute().left(px(c.x as f32 * k)).top(px(c.y as f32 * k)).min_w(px(22.)).h(px(18.)).px(px(4.))
                .rounded_tl(px(4.)).rounded_tr(px(4.)).rounded_br(px(4.)).bg(if on { fluent::accent(F) } else { fluent::surface() }).border_1().border_color(fluent::accent(F)).shadow_sm()
                .flex().items_center().justify_center().text_size(px(10.)).font_weight(FontWeight::SEMIBOLD).text_color(if on { gpui::white() } else { fluent::accent(F) }).cursor_pointer()
                .child(format!("{}{}", c.initials, if c.replies.is_empty() { String::new() } else { format!(" {}", c.replies.len() + 1) }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| { v.ext.comments.selected = Some(i); cx.stop_propagation(); cx.notify(); }))
                .into_any_element()
        }).collect()
    }

    pub(super) fn comments_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let ui = &self.ext.comments;
        let card = |id: (&'static str, usize), c: &Comment, reply: bool| div().id(id).flex().flex_col().gap(px(2.)).when(reply, |d| d.ml(px(16.)).pl(px(8.)).border_l_2().border_color(fluent::divider()))
            .child(div().flex().items_center().gap(px(6.))
                .child(div().size(px(20.)).flex_none().rounded_full().bg(fluent::accent_soft(F)).text_color(fluent::accent(F)).text_size(px(10.)).flex().items_center().justify_center().child(c.initials.clone()))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::SEMIBOLD).child(if c.author.is_empty() { tr("未知作者", "Unknown author").to_string() } else { c.author.clone() }))
                .child(div().flex_none().text_color(fluent::text_secondary()).text_size(px(11.)).child(short_time(&c.time))))
            .child(div().pl(px(26.)).child(c.text.clone()));
        let rows = self.comments().iter().enumerate().map(|(i, c)| {
            let on = ui.selected == Some(i);
            let mut thread = div().id(("slide-comment", i)).mx(px(8.)).p(px(8.)).rounded(px(6.)).flex().flex_col().gap(px(8.)).cursor_pointer()
                .border_1().border_color(if on { fluent::accent(F) } else { fluent::divider() })
                .on_click(cx.listener(move |v, _, _, cx| { v.ext.comments.selected = Some(i); cx.notify(); }))
                .child(card(("slide-comment-card", i), c, false));
            for (r, reply) in c.replies.iter().enumerate() {
                thread = thread.child(div().flex().flex_col().child(card(("slide-comment-reply", i * 1000 + r), reply, true))
                    .when(on, |d| d.child(div().ml(px(24.)).flex().gap(px(2.))
                        .child(fd::subtle(("slide-comment-reply-edit", i * 1000 + r), "edit", tr("编辑", "Edit")).on_click(cx.listener(move |v, _, w, cx| { let t = v.comments()[i].replies[r].text.clone(); v.start_draft(Draft::Edit(i, Some(r)), &t, w, cx); })))
                        .child(fd::subtle(("slide-comment-reply-delete", i * 1000 + r), "delete", tr("删除", "Delete")).on_click(cx.listener(move |v, _, _, cx| v.delete_comment(i, Some(r), cx)))))));
            }
            thread.when(on, |d| d.child(div().flex().flex_wrap().gap(px(2.))
                .child(fd::subtle(("slide-comment-reply-btn", i), "comment", tr("回复", "Reply")).debug_selector(move || format!("slide-comment-reply-{i}")).on_click(cx.listener(move |v, _, w, cx| v.start_draft(Draft::Reply(i), "", w, cx))))
                .child(fd::subtle(("slide-comment-edit", i), "edit", tr("编辑", "Edit")).on_click(cx.listener(move |v, _, w, cx| { let t = v.comments()[i].text.clone(); v.start_draft(Draft::Edit(i, None), &t, w, cx); })))
                .child(fd::subtle(("slide-comment-delete", i), "delete", tr("删除", "Delete")).debug_selector(move || format!("slide-comment-delete-{i}")).on_click(cx.listener(move |v, _, _, cx| v.delete_comment(i, None, cx))))))
                .into_any_element()
        }).collect::<Vec<_>>();
        let empty = rows.is_empty();
        let mut foot = div().flex_none().flex().flex_col().gap(px(8.)).px(px(16.)).py(px(12.)).border_t_1().border_color(fluent::divider());
        if let (Some(draft), Some(field), Some(author)) = (ui.draft, &ui.field, &ui.author) {
            let title = match draft { Draft::New => tr("新建批注", "New comment"), Draft::Reply(_) => tr("回复", "Reply"), Draft::Edit(..) => tr("编辑批注", "Edit comment") };
            foot = foot.child(fd::label(title)).child(fd::input(author)).child(fd::input(field))
                .child(div().flex().justify_end().gap(px(8.))
                    .child(fd::secondary("slide-comment-cancel", tr("取消", "Cancel")).on_click(cx.listener(|v, _, w, cx| { v.ext.comments.draft = None; w.focus(&v.focus); cx.notify(); })))
                    .child(fd::primary("slide-comment-post", tr("发布", "Post"), F).debug_selector(|| "slide-comment-post".into()).on_click(cx.listener(|v, _, w, cx| v.post_comment(w, cx)))));
        } else {
            foot = foot.child(div().flex().gap(px(2.)).child(fd::subtle("slide-comment-new", "add", tr("新建批注", "New comment")).on_click(cx.listener(|v, _, w, cx| v.new_comment(w, cx)))));
        }
        div().id("slide-comments-pane").debug_selector(|| "slide-comments-pane".into()).w(px(300.)).h_full().flex_none().bg(fluent::surface()).border_l_1().border_color(fluent::divider()).flex().flex_col().text_color(fluent::text()).text_size(px(12.))
            .child(div().flex_none().flex().items_center().justify_between().pl(px(16.)).pr(px(8.)).h(px(48.)).child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(tr("批注", "Comments")))
                .child(fd::icon_button("slide-comments-close", "dismiss", "Close").on_click(cx.listener(|v, _, _, cx| v.toggle_comments(cx)))))
            .child(div().id("slide-comments-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(8.)).children(rows)
                .when(empty, |d| d.child(div().px(px(16.)).child(fd::hint(tr("这一页还没有批注。", "No comments on this slide."))))))
            .child(foot)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::SlidesView;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    fn draw(cx: &mut VisualTestContext) { cx.update(|window, app| window.draw(app).clear()); }

    #[gpui::test]
    fn add_reply_edit_and_delete_comments_with_undo(cx: &mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SlidesView::build(pureoffice_slides::Presentation::new(), None, "Comments".into(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1500.), gpui::px(900.)));
        view.update_in(cx, |v, w, cx| { v.selected = Some(0); v.new_comment(w, cx); });
        cx.run_until_parked();
        cx.simulate_input("第一条");
        cx.simulate_keystrokes("enter");
        draw(cx);
        view.update(cx, |v, _| {
            let c = &v.pres.slides[0].comments;
            assert_eq!(c.len(), 1);assert_eq!(c[0].text, "第一条");
            let s = &v.pres.slides[0].shapes[0];
            assert!((c[0].x - s.x - s.w).abs() < 1588 && (c[0].y - s.y).abs() < 1588, "at the selected object's corner");
            assert!(c[0].time.len() >= 16 && !c[0].author.is_empty());
            assert!(v.ext.comments.show && v.pres.slides[0].comments_dirty);
        });
        assert!(cx.debug_bounds("slide-comments-pane").is_some() && cx.debug_bounds("slide-comment-marker-0").is_some());
        // Reply through the pane.
        let reply = cx.debug_bounds("slide-comment-reply-0").expect("回复");
        cx.simulate_click(reply.center(), Modifiers::default());
        cx.run_until_parked();
        cx.simulate_input("收到");
        let post = cx.debug_bounds("slide-comment-post").expect("发布");
        cx.simulate_click(post.center(), Modifiers::default());
        view.update(cx, |v, _| assert_eq!(v.pres.slides[0].comments[0].replies.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["收到"]));
        // Saved and read back with the reply threaded under it.
        view.update(cx, |v, _| { let back = pureoffice_slides::Presentation::open(&v.pres.clone().save().unwrap()).unwrap(); assert_eq!(back.slides[0].comments, v.pres.slides[0].comments); });
        view.update(cx, |v, cx| {
            v.delete_comment(0, None, cx);
            assert!(v.pres.slides[0].comments.is_empty());
            v.undo(cx);
            assert_eq!(v.pres.slides[0].comments[0].replies.len(), 1, "one undo brings the thread back");
            v.undo(cx);
            assert!(v.pres.slides[0].comments[0].replies.is_empty());
        });
        view.update_in(cx, |v, w, cx| { v.step_comment(true, w, cx); assert_eq!(v.ext.comments.selected, Some(0)); v.toggle_comments(cx); assert!(!v.ext.comments.show); });
    }
}
