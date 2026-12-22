//! 审阅 › 拼写检查: a dialog that steps through a document's misspelled
//! words from the caret on, wrapping round to where it began. For each it
//! shows the word in its sentence and corrections; 更改 / 全部更改 /
//! 忽略 / 全部忽略 / 添加到词典 / 下一个. The document is reached only through
//! [`SpellSource`], which each component implements over its own text runs.

use super::{enabled, set_enabled, speller};
use crate::input::{TextField, TextFieldEvent};
use crate::ribbon::{self, Cmd, Ctl};
use crate::settings::tr;
use crate::{fd, fluent};
use gpui::{prelude::FluentBuilder, *};
use pureoffice_opc::Family;
use std::ops::Range;
use std::rc::Rc;

/// What a component gives the 拼写检查 dialog: its text as runs (a
/// paragraph, a cell, a text box paragraph), each with a key that stays
/// valid while words in it are replaced.
pub trait SpellSource: Focusable + Sized + 'static {
    /// Names one run: a paragraph id, (sheet, row, column), (slide, shape, paragraph).
    type Key: Clone + PartialEq + 'static;
    /// Finish what is being edited (it goes into the document) before the
    /// text is read; false when the dialog can't open now.
    fn spell_prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool;
    /// Every run to check, in reading order.
    fn spell_segments(&self, cx: &App) -> Vec<(Self::Key, String)>;
    /// Put `text` in place of bytes `range` of run `key`, as one undo step.
    /// Returns the byte where it ends in the run now, which is where what
    /// followed the word begins: with 修订 on the old word may still be
    /// before it. None when that text cannot change (protected, read-only).
    fn spell_replace(&mut self, key: &Self::Key, range: Range<usize>, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<usize>;
    /// Bring the word into view and select it.
    fn spell_reveal(&mut self, key: &Self::Key, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>);
    /// Where checking starts (the caret's run and byte); None starts at the beginning.
    fn spell_start(&self, _cx: &App) -> Option<(Self::Key, usize)> { None }
    /// The component, for the accent of 更改.
    fn spell_family(&self) -> Family;
    /// Where the view keeps the open dialog: render it while Some, and
    /// count it in `DocView::modal_open`.
    fn spell_dialog(&mut self) -> &mut Option<Entity<SpellDialog>>;
}

/// Open 拼写检查 for `v` (the 审阅 command, F7); focuses it when open already.
pub fn open_dialog<V: SpellSource>(v: &mut V, window: &mut Window, cx: &mut Context<V>) {
    if let Some(d) = v.spell_dialog().clone() { d.update(cx, |d, cx| d.focus_field(window, cx)); return }
    if !v.spell_prepare(window, cx) { return }
    let segments = v.spell_segments(cx);
    let start = v.spell_start(cx).and_then(|(k, ix)| { let i = segments.iter().position(|s| s.0 == k)?; Some((i, word_start(&segments[i].1, ix))) }).unwrap_or((0, 0));
    let (keys, texts): (Vec<V::Key>, Vec<String>) = segments.into_iter().unzip();
    let link = Rc::new(ViewLink { view: cx.entity().downgrade(), keys: keys.clone() });
    let family = v.spell_family();
    let dialog = cx.new(|cx| SpellDialog::new(link, family, keys.len(), start, window, cx));
    // V is being updated: the first word is found in this snapshot and shown directly, not through the link.
    let first = dialog.update(cx, |d, cx| { let i = d.find_in(&texts); let at = i.as_ref().map(|i| (i.seg, i.range.clone())); d.set_issue(i, &texts, window, cx); at });
    if let Some((seg, range)) = first { v.spell_reveal(&keys[seg], range, window, cx) }
    *v.spell_dialog() = Some(dialog);
    cx.notify();
}

/// 审阅 › 校对: 拼写检查 (F7) and the 输入时检查拼写 switch. The ids are the
/// component's own (the title bar search lists commands by id).
pub fn ribbon_group<V: SpellSource>(check_id: &'static str, live_id: &'static str) -> ribbon::Group<V> {
    ribbon::group("校对", "Proofing", "book_open", vec![
        Ctl::Big(Cmd::new(check_id, "拼写检查", "Spelling", "book_open", |v, w, cx| open_dialog(v, w, cx)).keys("F7")),
        Ctl::Col(vec![Ctl::Small(Cmd::new(live_id, "输入时检查拼写", "Check as you type", "checkmark_square", |_, _, cx| set_enabled(!enabled(), cx)).on(|_| enabled()))]),
    ])
}

/// Corrections the dialog lists.
const SUGGESTIONS: usize = 8;
/// Characters of the sentence shown on each side of the word.
const CONTEXT: usize = 60;

/// The view behind the dialog, by run index.
trait Link {
    /// Every run's text now, in the order the dialog opened with; None once the view is gone.
    fn texts(&self, cx: &App) -> Option<Vec<String>>;
    fn replace(&self, seg: usize, range: Range<usize>, text: &str, window: &mut Window, cx: &mut App) -> Option<usize>;
    fn reveal(&self, seg: usize, range: Range<usize>, window: &mut Window, cx: &mut App);
    fn close(&self, window: &mut Window, cx: &mut App);
}

struct ViewLink<V: SpellSource> { view: WeakEntity<V>, keys: Vec<V::Key> }

impl<V: SpellSource> Link for ViewLink<V> {
    fn texts(&self, cx: &App) -> Option<Vec<String>> { Some(align(&self.keys, self.view.upgrade()?.read(cx).spell_segments(cx))) }
    fn replace(&self, seg: usize, range: Range<usize>, text: &str, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.view.update(cx, |v, cx| v.spell_replace(&self.keys[seg], range, text, window, cx)).ok().flatten()
    }
    fn reveal(&self, seg: usize, range: Range<usize>, window: &mut Window, cx: &mut App) {
        self.view.update(cx, |v, cx| v.spell_reveal(&self.keys[seg], range, window, cx)).ok();
    }
    fn close(&self, window: &mut Window, cx: &mut App) {
        self.view.update(cx, |v, cx| { *v.spell_dialog() = None; window.focus(&v.focus_handle(cx)); cx.notify() }).ok();
    }
}

/// `fresh` texts in the order of `keys`; a run no longer there reads empty.
fn align<K: PartialEq>(keys: &[K], fresh: Vec<(K, String)>) -> Vec<String> {
    let mut fresh: Vec<Option<(K, String)>> = fresh.into_iter().map(Some).collect();
    keys.iter().enumerate().map(|(i, k)| {
        let same = |f: &Option<(K, String)>| f.as_ref().is_some_and(|f| f.0 == *k);
        let at = if fresh.get(i).is_some_and(same) { Some(i) } else { fresh.iter().position(same) };
        at.and_then(|j| fresh[j].take()).map(|f| f.1).unwrap_or_default()
    }).collect()
}

/// `ix` moved back to the start of the word it falls in, so the word under
/// the caret is checked too.
fn word_start(text: &str, ix: usize) -> usize {
    let mut ix = ix.min(text.len());
    while !text.is_char_boundary(ix) { ix -= 1 }
    pureoffice_spell::words(text, &speller().options()).iter().find(|w| w.range.start < ix && ix < w.range.end).map_or(ix, |w| w.range.start)
}

/// Up to [`CONTEXT`] characters each side of `range`, on one line, and where the word is in it.
fn context(text: &str, range: Range<usize>) -> (SharedString, Range<usize>) {
    let from = text[..range.start].char_indices().rev().nth(CONTEXT - 1).map_or(0, |(i, _)| i);
    let to = text[range.end..].char_indices().nth(CONTEXT).map_or(text.len(), |(i, _)| range.end + i);
    let pre = if from > 0 { "…" } else { "" };
    let mut s = String::from(pre);
    for c in text[from..to].chars() { if c.is_control() { s.extend(std::iter::repeat_n(' ', c.len_utf8())) } else { s.push(c) } }
    if to < text.len() { s.push('…') }
    let at = pre.len() + range.start - from;
    (s.into(), at..at + range.len())
}

/// The word being shown: `step` runs on from the start run, which is `seg`.
#[derive(Clone, Debug, PartialEq)]
struct Issue { step: usize, seg: usize, range: Range<usize>, word: String }

pub struct SpellDialog {
    link: Rc<dyn Link>,
    family: Family,
    focus: FocusHandle,
    /// 更改为.
    field: Entity<TextField>,
    /// Runs when it opened.
    n: usize,
    /// Run and byte where checking began; it ends there after wrapping round.
    start: (usize, usize),
    /// Progress: runs on from `start` (n: back in the start run, before its byte), byte in that run.
    at: (usize, usize),
    issue: Option<Issue>,
    context: SharedString,
    context_word: Range<usize>,
    suggestions: Vec<String>,
    selected: Option<usize>,
    changes: usize,
    /// 全部更改 so far: these words are changed wherever they turn up later.
    change_all: Vec<(String, String)>,
    error: Option<SharedString>,
    _subs: Vec<Subscription>,
}

impl SpellDialog {
    fn new(link: Rc<dyn Link>, family: Family, n: usize, start: (usize, usize), window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new(tr("更改为", "Change to"), cx));
        let subs = vec![cx.subscribe_in(&field, window, |d, _, ev, w, cx| match ev {
            TextFieldEvent::Submit => d.change(w, cx),
            TextFieldEvent::Cancel => d.close(w, cx),
            TextFieldEvent::Changed => { d.selected = None; cx.notify() }
            _ => {}
        })];
        SpellDialog { link, family, focus: cx.focus_handle(), field, n, start, at: (0, start.1), issue: None, context: "".into(), context_word: 0..0, suggestions: vec![], selected: None, changes: 0, change_all: vec![], error: None, _subs: subs }
    }

    /// The word shown, None once checking is done.
    #[cfg(test)]
    pub fn word(&self) -> Option<&str> { self.issue.as_ref().map(|i| i.word.as_str()) }
    #[cfg(test)]
    pub fn suggestions(&self) -> &[String] { &self.suggestions }
    /// Words changed so far.
    #[cfg(test)]
    pub fn changes(&self) -> usize { self.changes }
    #[cfg(test)]
    pub fn is_done(&self) -> bool { self.issue.is_none() }

    fn focus_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.issue.is_some() { window.focus(&self.field.focus_handle(cx)) } else { window.focus(&self.focus) }
        cx.notify();
    }

    /// The next misspelled word at or after `at`, in visiting order.
    fn find_in(&self, texts: &[String]) -> Option<Issue> {
        if self.n == 0 || texts.len() != self.n { return None }
        let s = speller();
        for step in self.at.0..=self.n {
            let seg = (self.start.0 + step) % self.n;
            let text = &texts[seg];
            let lo = if step == self.at.0 { self.at.1 } else { 0 };
            let hi = if step == self.n { self.start.1.min(text.len()) } else { text.len() };
            if lo >= hi { continue }
            if let Some(r) = s.misspelled(text).into_iter().find(|r| r.start >= lo && r.end <= hi) {
                return Some(Issue { step, seg, word: text[r.clone()].to_string(), range: r });
            }
        }
        None
    }

    fn set_issue(&mut self, issue: Option<Issue>, texts: &[String], window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        match &issue {
            Some(i) => {
                (self.context, self.context_word) = context(&texts[i.seg], i.range.clone());
                self.suggestions = speller().suggest(&i.word, SUGGESTIONS);
                self.selected = (!self.suggestions.is_empty()).then_some(0);
                self.at = (i.step, i.range.start);
                let fill = self.suggestions.first().unwrap_or(&i.word).clone();
                self.field.update(cx, |f, cx| { f.set_text(&fill, cx); f.select_all_text(cx) });
            }
            None => { self.suggestions.clear(); self.selected = None; self.context = "".into() }
        }
        self.issue = issue;
        self.focus_field(window, cx);
    }

    /// Show the next word, changing on the way the words 全部更改 covers.
    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        loop {
            let Some(texts) = self.link.texts(cx) else { return self.close(window, cx) };
            let issue = self.find_in(&texts);
            if let Some(i) = &issue && let Some(to) = self.change_all.iter().find(|c| c.0 == i.word).map(|c| c.1.clone()) {
                let end = self.replace_in(i.seg, i.range.clone(), &to, window, cx);
                self.at = (i.step, end.unwrap_or(i.range.end));
                continue;
            }
            if let Some(i) = &issue { self.link.reveal(i.seg, i.range.clone(), window, cx) }
            return self.set_issue(issue, &texts, window, cx);
        }
    }

    /// Replace in the document, keeping `start` and `at` on the same text;
    /// where the new text ends, None when it can't change.
    fn replace_in(&mut self, seg: usize, range: Range<usize>, to: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        let end = self.link.replace(seg, range.clone(), to, window, cx)?;
        let shift = |o: &mut usize| if *o >= range.end { *o = *o - range.end + end } else if *o > range.start { *o = end };
        let current = (self.start.0 + self.at.0) % self.n.max(1);
        if seg == self.start.0 { shift(&mut self.start.1) }
        if seg == current { shift(&mut self.at.1) }
        self.changes += 1;
        Some(end)
    }

    fn cannot_change(&mut self, cx: &mut Context<Self>) {
        self.error = Some(tr("这里的文字不能更改。", "This text can't be changed.").into());
        cx.notify();
    }

    /// 更改: the shown word becomes the 更改为 text.
    pub fn change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.issue.clone() else { return };
        let to = self.field.read(cx).text.clone();
        if to == i.word { return self.skip(window, cx) }
        let current = self.link.texts(cx).is_some_and(|t| t.get(i.seg).and_then(|s| s.get(i.range.clone())) == Some(i.word.as_str()));
        if !current { self.at = (i.step, i.range.start); return self.advance(window, cx) }
        let Some(end) = self.replace_in(i.seg, i.range.clone(), &to, window, cx) else { return self.cannot_change(cx) };
        self.at = (i.step, end);
        self.advance(window, cx)
    }

    /// 全部更改: every place the word is misspelled, before and after this one.
    pub fn change_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.issue.clone() else { return };
        let to = self.field.read(cx).text.clone();
        if to == i.word { return self.ignore_all(window, cx) }
        let Some(texts) = self.link.texts(cx) else { return self.close(window, cx) };
        let mut this_one = false;
        for (seg, text) in texts.iter().enumerate() {
            for r in speller().misspelled(text).into_iter().rev().filter(|r| text[r.clone()] == i.word) {
                let end = self.replace_in(seg, r.clone(), &to, window, cx);
                // Go on after this one; the changes before it move that along.
                if seg == i.seg && r == i.range && let Some(end) = end { (this_one, self.at.1) = (true, end) }
            }
        }
        if !this_one { return self.cannot_change(cx) }
        self.change_all.push((i.word.clone(), to.clone()));
        self.advance(window, cx)
    }

    /// 忽略: leave this one, go on.
    pub fn ignore(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.skip(window, cx) }

    /// 下一个: go on without deciding.
    pub fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.skip(window, cx) }

    fn skip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.issue.take() else { return };
        self.at = (i.step, i.range.end);
        self.advance(window, cx)
    }

    /// 全部忽略: the word is right everywhere until the app quits.
    pub fn ignore_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = &self.issue else { return };
        speller().ignore_all(&i.word);
        cx.refresh_windows();
        self.skip(window, cx)
    }

    /// 添加到词典: saved in the user dictionary.
    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = &self.issue else { return };
        if let Err(e) = speller().add_word(&i.word) {
            self.error = Some(format!("{}{e}", tr("无法添加到词典：", "Couldn't add to the dictionary: ")).into());
            return cx.notify();
        }
        cx.refresh_windows();
        self.skip(window, cx)
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.link.close(window, cx) }

    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(s) = self.suggestions.get(ix).cloned() else { return };
        self.selected = Some(ix);
        self.field.update(cx, |f, cx| { f.set_text(&s, cx); f.select_all_text(cx) });
        cx.notify();
    }
}

impl Focusable for SpellDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() }
}

impl Render for SpellDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let f = self.family;
        let button = |id: &'static str, zh: &'static str, en: &'static str, primary: bool, run: fn(&mut SpellDialog, &mut Window, &mut Context<SpellDialog>)| {
            let b = if primary { fd::primary(id, tr(zh, en), f) } else { fd::secondary(id, tr(zh, en)) };
            b.w_full().debug_selector(move || id.to_string()).on_click(cx.listener(move |d, _, w, cx| run(d, w, cx)))
        };
        let body = match &self.issue {
            None => fd::body().child(fd::message(fd::Tone::Info, if self.changes == 0 { tr("拼写检查完成，没有需要更改的单词。", "The spelling check is complete. Nothing to change.").to_string() } else {
                format!("{}{}", tr("拼写检查完成。已更改的单词：", "The spelling check is complete. Words changed: "), self.changes)
            }).debug_selector(|| "spell-done".into())),
            Some(_) => {
                let word = HighlightStyle { color: Some(super::color()), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
                let sentence = div().min_h(px(64.)).max_h(px(104.)).overflow_hidden().px(px(10.)).py(px(8.)).rounded(px(4.)).border_1().border_color(fluent::stroke()).bg(fluent::surface())
                    .line_height(px(20.)).whitespace_normal().debug_selector(|| "spell-context".into())
                    .child(StyledText::new(self.context.clone()).with_highlights([(self.context_word.clone(), word)]));
                let list = div().id("spell-sugs").h(px(150.)).overflow_y_scroll().py(px(2.)).rounded(px(4.)).border_1().border_color(fluent::stroke()).bg(fluent::surface())
                    .children(self.suggestions.iter().enumerate().map(|(ix, s)| {
                        div().id(("spell-sug", ix)).debug_selector(move || format!("spell-sug-{ix}")).h(px(26.)).px(px(10.)).flex().items_center().cursor_pointer().whitespace_nowrap()
                            .when(self.selected == Some(ix), |d| d.bg(fluent::accent_soft(f))).when(self.selected != Some(ix), |d| d.hover(|s| s.bg(fluent::hover())))
                            .child(s.clone())
                            .on_click(cx.listener(move |d, ev: &ClickEvent, w, cx| { d.pick(ix, cx); if ev.click_count() >= 2 { d.change(w, cx) } }))
                    }))
                    .when(self.suggestions.is_empty(), |d| d.child(div().px(px(10.)).py(px(4.)).text_color(fluent::text_secondary()).child(tr("无拼写建议", "No suggestions"))));
                let left = div().flex_1().min_w_0().flex().flex_col().gap(px(14.))
                    .child(fd::field(tr("不在词典中", "Not in dictionary"), sentence))
                    .child(fd::field(tr("更改为", "Change to"), fd::input(&self.field)))
                    .child(fd::field(tr("建议", "Suggestions"), list));
                let right = div().w(px(124.)).flex_none().flex().flex_col().gap(px(8.)).pt(px(20.))
                    .child(button("spell-ignore", "忽略", "Ignore", false, Self::ignore))
                    .child(button("spell-ignore-all", "全部忽略", "Ignore All", false, Self::ignore_all))
                    .child(button("spell-add", "添加到词典", "Add to Dictionary", false, Self::add))
                    .child(div().h(px(10.)))
                    .child(button("spell-change", "更改", "Change", true, Self::change))
                    .child(button("spell-change-all", "全部更改", "Change All", false, Self::change_all))
                    .child(button("spell-next", "下一个", "Next", false, Self::next));
                fd::body().child(div().flex().gap(px(16.)).child(left).child(right))
                    .when_some(self.error.clone(), |d, e| d.child(fd::error(e)))
            }
        };
        let footer = fd::footer().child(if self.issue.is_some() { fd::secondary("spell-close", tr("关闭", "Close")) } else { fd::primary("spell-close", tr("关闭", "Close"), f) }
            .debug_selector(|| "spell-close".into()).on_click(cx.listener(|d, _, w, cx| d.close(w, cx))));
        let card = fd::card("spell-dialog").w(px(560.)).max_w_full().track_focus(&self.focus).debug_selector(|| "spell-dialog".into())
            .on_key_down(cx.listener(|d, ev: &KeyDownEvent, w, cx| match ev.keystroke.key.as_str() {
                "escape" => { cx.stop_propagation(); d.close(w, cx) }
                "enter" if d.issue.is_none() => { cx.stop_propagation(); d.close(w, cx) }
                _ => {}
            }))
            .child(fd::header(tr("拼写检查", "Spelling"), cx.listener(|d, _, w, cx| d.close(w, cx))))
            .child(body)
            .child(footer);
        div().absolute().inset_0().bg(fd::scrim_color()).flex().items_center().justify_center().p(px(16.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui::*` brings GPUI's own `test` macro: `#[test]` must stay the built-in one.
    use std::prelude::v1::test;
    use std::cell::RefCell;

    /// A document of plain paragraphs, keyed by a paragraph id.
    struct Doc { focus: FocusHandle, paras: Vec<(u32, String)>, caret: Option<(u32, usize)>, revealed: Rc<RefCell<Vec<(u32, String)>>>, locked: bool, tracked: bool, dialog: Option<Entity<SpellDialog>> }

    impl Focusable for Doc { fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() } }

    impl SpellSource for Doc {
        type Key = u32;
        fn spell_prepare(&mut self, _: &mut Window, _: &mut Context<Self>) -> bool { true }
        fn spell_segments(&self, _: &App) -> Vec<(u32, String)> { self.paras.clone() }
        fn spell_replace(&mut self, key: &u32, range: Range<usize>, text: &str, _: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
            if self.locked { return None }
            let p = &mut self.paras.iter_mut().find(|p| p.0 == *key).unwrap().1;
            // 修订: the old word stays, blanked for the speller.
            let old = if self.tracked { " ".repeat(range.len()) } else { String::new() };
            let end = range.start + old.len() + text.len();
            p.replace_range(range, &(old + text));
            cx.notify();
            Some(end)
        }
        fn spell_reveal(&mut self, key: &u32, range: Range<usize>, _: &mut Window, _: &mut Context<Self>) {
            let p = &self.paras.iter().find(|p| p.0 == *key).unwrap().1;
            self.revealed.borrow_mut().push((*key, p[range].to_string()));
        }
        fn spell_start(&self, _: &App) -> Option<(u32, usize)> { self.caret }
        fn spell_family(&self) -> Family { Family::Writer }
        fn spell_dialog(&mut self) -> &mut Option<Entity<SpellDialog>> { &mut self.dialog }
    }

    impl Render for Doc {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().relative().size_full().track_focus(&self.focus).children(self.dialog.clone())
        }
    }

    fn doc<'a>(cx: &'a mut TestAppContext, paras: &[&str], caret: Option<(u32, usize)>) -> (Entity<Doc>, &'a mut VisualTestContext, Rc<RefCell<Vec<(u32, String)>>>) {
        cx.update(crate::input::bind_keys);
        let revealed = Rc::new(RefCell::new(vec![]));
        let paras: Vec<(u32, String)> = paras.iter().enumerate().map(|(i, p)| (i as u32 * 10, p.to_string())).collect();
        let r = revealed.clone();
        let (doc, cx) = cx.add_window_view(move |_, cx| Doc { focus: cx.focus_handle(), paras, caret, revealed: r, locked: false, tracked: false, dialog: None });
        cx.simulate_resize(size(px(900.), px(700.)));
        doc.update_in(cx, |d, w, cx| { w.focus(&d.focus); open_dialog(d, w, cx) });
        draw(cx);
        (doc, cx, revealed)
    }

    fn draw(cx: &mut VisualTestContext) { cx.run_until_parked(); cx.update(|window, app| window.draw(app).clear()) }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let b = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        cx.simulate_click(b.center(), Modifiers::default());
        draw(cx);
    }

    fn word(doc: &Entity<Doc>, cx: &mut VisualTestContext) -> Option<String> {
        doc.read_with(cx, |d, cx| d.dialog.as_ref().and_then(|x| x.read(cx).word().map(String::from)))
    }

    fn texts(doc: &Entity<Doc>, cx: &mut VisualTestContext) -> Vec<String> { doc.read_with(cx, |d, _| d.paras.iter().map(|p| p.1.clone()).collect()) }

    #[gpui::test]
    fn steps_through_and_changes(cx: &mut TestAppContext) {
        let _lock = super::super::test_lock();
        let (doc, cx, revealed) = doc(cx, &["Teh first line.", "", "We recieve a lettr today, a lettr again."], None);
        assert_eq!(word(&doc, cx).as_deref(), Some("Teh"));
        assert_eq!(revealed.borrow().last(), Some(&(0, "Teh".to_string())));
        assert!(cx.debug_bounds("spell-context").is_some() && cx.debug_bounds("spell-sug-0").is_some());
        let first = doc.read_with(cx, |d, cx| d.dialog.as_ref().unwrap().read(cx).suggestions().first().cloned());
        assert_eq!(first.as_deref(), Some("The"));
        click(cx, "spell-change");
        assert_eq!(texts(&doc, cx)[0], "The first line.");
        assert_eq!(word(&doc, cx).as_deref(), Some("recieve"));
        assert_eq!(revealed.borrow().last(), Some(&(20, "recieve".to_string())));
        // Enter in 更改为 is 更改.
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert_eq!(texts(&doc, cx)[2], "We receive a lettr today, a lettr again.");
        assert_eq!(word(&doc, cx).as_deref(), Some("lettr"));
        // Type a correction of one's own, then 全部更改.
        cx.simulate_keystrokes("l e t t e r");
        draw(cx);
        click(cx, "spell-change-all");
        assert_eq!(texts(&doc, cx)[2], "We receive a letter today, a letter again.");
        assert!(doc.read_with(cx, |d, cx| d.dialog.as_ref().unwrap().read(cx).is_done()));
        assert_eq!(doc.read_with(cx, |d, cx| d.dialog.as_ref().unwrap().read(cx).changes()), 4);
        assert!(cx.debug_bounds("spell-done").is_some());
        click(cx, "spell-close");
        assert!(doc.read_with(cx, |d, _| d.dialog.is_none()));
        assert!(cx.update(|w, app| doc.read(app).focus.is_focused(w)), "focus returns to the document");
    }

    /// 修订 keeps the replaced words in the text: checking goes on after the
    /// new ones and wraps round to the word it began at, wherever that is now.
    #[gpui::test]
    fn progress_follows_text_that_keeps_the_old_words(cx: &mut TestAppContext) {
        let _lock = super::super::test_lock();
        const TEXT: &str = "recieve mispelled recieve then lettr";
        for (caret, all, order) in [(18, true, &["recieve", "lettr", "mispelled"][..]), (18, false, &["recieve", "lettr", "recieve", "mispelled"]), (0, true, &["recieve", "mispelled", "lettr"]), (31, true, &["lettr", "recieve", "mispelled"])] {
            let (doc, cx, _) = doc(cx, &[TEXT, "fine"], Some((0, caret)));
            doc.update(cx, |d, _| d.tracked = true);
            for w in order {
                assert_eq!(word(&doc, cx).as_deref(), Some(*w), "from {caret}, all: {all}");
                click(cx, if all { "spell-change-all" } else { "spell-change" });
            }
            assert!(doc.read_with(cx, |d, cx| d.dialog.as_ref().unwrap().read(cx).is_done()));
            let now = texts(&doc, cx)[0].split_whitespace().map(String::from).collect::<Vec<_>>();
            assert_eq!(now, ["receive", "misspelled", "receive", "then", "letter"], "from {caret}, all: {all}");
        }
    }

    #[gpui::test]
    fn ignore_add_next_and_wrap_from_the_caret(cx: &mut TestAppContext) {
        let _lock = super::super::test_lock();
        let (a, b, c) = (super::super::unique_word("blorpa"), super::super::unique_word("blorpb"), "zzyzxq");
        let paras = [format!("{c} one wrod"), format!("{a} and {b} and {a}"), "speling here".to_string()];
        let paras: Vec<&str> = paras.iter().map(String::as_str).collect();
        // The caret is inside `a` in the second paragraph: that word comes first, the first paragraph last.
        let (doc, cx, _) = doc(cx, &paras, Some((10, 2)));
        assert_eq!(word(&doc, cx), Some(a.clone()));
        click(cx, "spell-ignore-all");
        assert!(speller().is_ignored(&a));
        assert_eq!(word(&doc, cx), Some(b.clone()), "the second {a} is ignored too");
        click(cx, "spell-add");
        assert!(speller().user_words().contains(&b) && speller().is_correct(&b));
        assert_eq!(word(&doc, cx).as_deref(), Some("speling"));
        click(cx, "spell-next");
        assert_eq!(word(&doc, cx).as_deref(), Some(c));
        click(cx, "spell-ignore");
        assert_eq!(word(&doc, cx).as_deref(), Some("wrod"));
        click(cx, "spell-ignore");
        assert!(doc.read_with(cx, |d, cx| d.dialog.as_ref().unwrap().read(cx).is_done()), "it stops where it began");
        assert_eq!(texts(&doc, cx), paras);
        speller().remove_word(&b).unwrap();
        cx.simulate_keystrokes("escape");
        draw(cx);
        assert!(doc.read_with(cx, |d, _| d.dialog.is_none()));
    }

    #[gpui::test]
    fn suggestions_pick_and_read_only_text(cx: &mut TestAppContext) {
        let _lock = super::super::test_lock();
        let (doc, cx, _) = doc(cx, &["Plese wait"], None);
        assert_eq!(word(&doc, cx).as_deref(), Some("Plese"));
        let sugs = doc.read_with(cx, |d, cx| d.dialog.as_ref().unwrap().read(cx).suggestions().to_vec());
        assert!(sugs.len() >= 2 && sugs.contains(&"Please".to_string()), "{sugs:?}");
        click(cx, "spell-sug-1");
        let field = doc.read_with(cx, |d, cx| d.dialog.as_ref().unwrap().read(cx).field.read(cx).text.clone());
        assert_eq!(field, sugs[1]);
        doc.update(cx, |d, _| d.locked = true);
        click(cx, "spell-change");
        assert_eq!(texts(&doc, cx), ["Plese wait"]);
        assert_eq!(word(&doc, cx).as_deref(), Some("Plese"), "a word that cannot change stays shown");
        doc.update(cx, |d, _| d.locked = false);
        let please = sugs.iter().position(|s| s == "Please").unwrap();
        let b = cx.debug_bounds(Box::leak(format!("spell-sug-{please}").into_boxed_str())).unwrap();
        cx.simulate_event(MouseDownEvent { button: MouseButton::Left, position: b.center(), modifiers: Modifiers::default(), click_count: 2, first_mouse: false });
        cx.simulate_event(MouseUpEvent { button: MouseButton::Left, position: b.center(), modifiers: Modifiers::default(), click_count: 2 });
        draw(cx);
        assert_eq!(texts(&doc, cx), ["Please wait"], "a double click changes");
        // A second F7 while open keeps the one dialog.
        let before = doc.read_with(cx, |d, _| d.dialog.as_ref().map(|d| d.entity_id()));
        doc.update_in(cx, open_dialog);
        assert_eq!(doc.read_with(cx, |d, _| d.dialog.as_ref().map(|d| d.entity_id())), before);
    }

    #[test]
    fn context_and_alignment() {
        let long = format!("{}teh{}", "a ".repeat(50), " b".repeat(50));
        let (s, r) = context(&long, 100..103);
        assert_eq!(&s[r.clone()], "teh");
        assert!(s.starts_with('…') && s.ends_with('…'));
        let (s, r) = context("line\nwith tehh\tend", 10..14);
        let s: &str = &s;
        assert_eq!((s, &s[r]), ("line with tehh end", "tehh"));
        assert_eq!(align(&[1, 2, 3], vec![(1, "a".into()), (3, "c".into())]), ["a", "", "c"]);
        assert_eq!(align(&[1, 2], vec![(2, "b".into()), (1, "a".into())]), ["a", "b"]);
        assert_eq!(word_start("say helo there", 6), 4);
        assert_eq!(word_start("say helo there", 4), 4);
        assert_eq!(word_start("中文", 1), 0);
    }
}
