//! The right-click suggestions for a misspelled word: corrections (bold,
//! first), then 忽略全部 and 添加到词典. A component puts [`SpellMenu::rows`]
//! at the top of its own context menu, or shows [`SpellMenu::el`] alone.

use super::{enabled, speller};
use crate::settings::tr;
use crate::theme::Theme;
use crate::ui;
use gpui::*;
use std::ops::Range;
use std::rc::Rc;

/// Corrections a menu offers at most.
const MENU_SUGGESTIONS: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub enum MenuChoice {
    /// Put this correction in place of the word.
    Replace(String),
    /// 忽略全部: the speller already ignores the word everywhere.
    IgnoreAll,
    /// 添加到词典: the speller already added it to the user dictionary.
    AddToDictionary,
}

#[derive(Clone, Debug)]
pub struct SpellMenu {
    pub word: String,
    /// Where the word is in the text given to [`SpellMenu::at`].
    pub range: Range<usize>,
    pub suggestions: Vec<String>,
    /// Window position for [`SpellMenu::el`] (the right-click).
    pub position: Point<Pixels>,
}

impl SpellMenu {
    /// The menu for a right-click at byte `ix` of `text` (inside a word or
    /// just after it): None while 输入时检查拼写 is off or the word there is
    /// spelled right.
    pub fn at(text: &str, ix: usize, position: Point<Pixels>) -> Option<SpellMenu> {
        if !enabled() { return None }
        let s = speller();
        let range = s.misspelled_at(text, ix)?;
        let word = text[range.clone()].to_string();
        Some(SpellMenu { suggestions: s.suggest(&word, MENU_SUGGESTIONS), word, range, position })
    }

    /// Let the speller do its part of `choice` (remember 忽略全部, save
    /// 添加到词典); [`SpellMenu::rows`] calls it before the caller hears.
    pub fn apply(&self, choice: &MenuChoice) {
        match choice {
            MenuChoice::Replace(_) => {}
            MenuChoice::IgnoreAll => speller().ignore_all(&self.word),
            MenuChoice::AddToDictionary => if let Err(e) = speller().add_word(&self.word) { log::warn!("spell: cannot add {:?} to the dictionary: {e}", self.word) },
        }
    }

    /// The menu's rows (`ui::menu_row`s, then a separator): for the top of a
    /// component's own context menu. `on_pick` gets the choice after
    /// [`SpellMenu::apply`] (and a redraw of every window for 忽略全部 /
    /// 添加到词典); it replaces [`SpellMenu::range`] for `Replace` and
    /// closes the menu for every choice.
    pub fn rows(&self, on_pick: impl Fn(&MenuChoice, &mut Window, &mut App) + 'static) -> Vec<AnyElement> {
        let on_pick: Rc<dyn Fn(&MenuChoice, &mut Window, &mut App)> = Rc::new(on_pick);
        let this = Rc::new(self.clone());
        let row = |ix: usize, id: &'static str, label: String, bold: bool, choice: MenuChoice| {
            let group: SharedString = format!("spell-menu-{ix}").into();
            let (this, on_pick) = (this.clone(), on_pick.clone());
            let label = ui::menu_label(label, group.clone(), gpui::white());
            ui::menu_row((id, ix), group)
                .debug_selector(move || format!("{id}-{ix}"))
                .child(if bold { label.font_weight(FontWeight::SEMIBOLD) } else { label })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    this.apply(&choice);
                    // Every window drops the word's squiggles.
                    if !matches!(choice, MenuChoice::Replace(_)) { cx.refresh_windows() }
                    on_pick(&choice, window, cx)
                })
                .into_any_element()
        };
        let mut out: Vec<AnyElement> = self.suggestions.iter().enumerate().map(|(i, s)| row(i, "spell-fix", s.clone(), true, MenuChoice::Replace(s.clone()))).collect();
        if out.is_empty() {
            out.push(div().h(px(ui::MENU_ROW_H)).mx(px(5.)).px(px(8.)).flex().items_center().text_size(px(13.)).text_color(Theme::text_caption()).debug_selector(|| "spell-none".into()).child(tr("无拼写建议", "No suggestions")).into_any_element());
        }
        out.push(separator());
        out.push(row(0, "spell-ignore", tr("忽略全部", "Ignore All").into(), false, MenuChoice::IgnoreAll));
        out.push(row(0, "spell-add", tr("添加到词典", "Add to Dictionary").into(), false, MenuChoice::AddToDictionary));
        out
    }

    /// The menu on its own, a popover at [`SpellMenu::position`]. Clicking
    /// outside it is the caller's to handle (close it on mouse down).
    pub fn el(&self, on_pick: impl Fn(&MenuChoice, &mut Window, &mut App) + 'static) -> AnyElement {
        deferred(anchored().anchor(Corner::TopLeft).position(self.position).snap_to_window_with_margin(px(8.)).child(
            ui::popover().id("spell-menu").occlude().debug_selector(|| "spell-menu".into()).min_w(px(200.)).max_w(px(320.)).py(px(ui::MENU_PAD_Y)).flex().flex_col()
                .children(self.rows(on_pick)),
        )).with_priority(3).into_any_element()
    }
}

impl SpellMenu {
    /// [`SpellMenu::el`] over a transparent backdrop covering the window: a
    /// click outside the menu (either button) calls `on_close`. For views
    /// without a context menu of their own (表格's grid, 演示's canvas).
    pub fn popup(&self, window: &Window, on_pick: impl Fn(&MenuChoice, &mut Window, &mut App) + 'static, on_close: impl Fn(&mut Window, &mut App) + 'static) -> Vec<AnyElement> {
        let vp = window.viewport_size();
        let close = Rc::new(on_close);
        let (left, right) = (close.clone(), close);
        let backdrop = deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.))).child(
            div().id("spell-menu-backdrop").occlude().w(vp.width).h(vp.height)
                .on_mouse_down(MouseButton::Left, move |_, w, cx| left(w, cx)).on_mouse_down(MouseButton::Right, move |_, w, cx| right(w, cx)),
        )).with_priority(2).into_any_element();
        vec![backdrop, self.el(on_pick)]
    }
}

/// The hairline between menu sections.
fn separator() -> AnyElement { div().h(px(1.)).mx(px(13.)).my(px(4.)).bg(Theme::line_border()).into_any_element() }

#[cfg(test)]
mod tests {
    use super::super::{misspelled, set_enabled, test_lock, unique_word};
    use super::*;
    use std::cell::RefCell;
    // `gpui::*` brings GPUI's own `test` macro: `#[test]` must stay the built-in one.
    use std::prelude::v1::test;

    struct Host { menu: Option<SpellMenu>, picked: Rc<RefCell<Vec<MenuChoice>>> }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let picked = self.picked.clone();
            let entity = cx.entity().downgrade();
            div().size_full().children(self.menu.as_ref().map(|m| m.el(move |c, _, cx| { picked.borrow_mut().push(c.clone()); entity.update(cx, |h, cx| { h.menu = None; cx.notify() }).ok(); })))
        }
    }

    fn host(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext, Rc<RefCell<Vec<MenuChoice>>>) {
        let picked = Rc::new(RefCell::new(vec![]));
        let p = picked.clone();
        let (host, cx) = cx.add_window_view(move |_, _| Host { menu: None, picked: p });
        cx.simulate_resize(size(px(640.), px(480.)));
        (host, cx, picked)
    }

    /// Right-click at byte `ix` of `text`: the menu opens when there is a misspelling.
    fn open(host: &Entity<Host>, cx: &mut VisualTestContext, text: &str, ix: usize) -> Option<SpellMenu> {
        let menu = SpellMenu::at(text, ix, point(px(40.), px(30.)));
        host.update(cx, |h, cx| { h.menu = menu.clone(); cx.notify() });
        cx.update(|window, app| window.draw(app).clear());
        menu
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let b = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
        cx.simulate_click(b.center(), Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, app| window.draw(app).clear());
    }

    #[gpui::test]
    fn picking_a_suggestion_reports_it(cx: &mut TestAppContext) {
        let _lock = test_lock();
        let (host, cx, picked) = host(cx);
        let text = "We recieve mail";
        assert!(open(&host, cx, text, 1).is_none(), "We is spelled right");
        assert!(cx.debug_bounds("spell-menu").is_none());
        let m = open(&host, cx, text, 6).unwrap();
        assert_eq!((m.word.as_str(), m.range.clone()), ("recieve", 3..10));
        assert_eq!(m.suggestions.first().map(String::as_str), Some("receive"));
        assert!(m.suggestions.len() <= MENU_SUGGESTIONS);
        assert!(cx.debug_bounds("spell-menu").is_some() && cx.debug_bounds("spell-ignore-0").is_some() && cx.debug_bounds("spell-add-0").is_some());
        click(cx, "spell-fix-0");
        assert_eq!(*picked.borrow(), [MenuChoice::Replace("receive".into())]);
        assert!(host.read_with(cx, |h, _| h.menu.is_none()), "the callback closed it");
    }

    #[gpui::test]
    fn ignore_all_and_add_reach_the_speller(cx: &mut TestAppContext) {
        let _lock = test_lock();
        let (host, cx, picked) = host(cx);
        let odd = unique_word("zorbleflax");
        open(&host, cx, &format!("{odd} rules"), 3).unwrap();
        click(cx, "spell-ignore-0");
        assert_eq!(*picked.borrow(), [MenuChoice::IgnoreAll]);
        assert!(speller().is_ignored(&odd.to_uppercase()) && SpellMenu::at(&odd, 2, point(px(0.), px(0.))).is_none());

        let word = unique_word("quuxspell");
        open(&host, cx, &format!("{word} works"), 2).unwrap();
        click(cx, "spell-add-0");
        assert_eq!(picked.borrow().last(), Some(&MenuChoice::AddToDictionary));
        assert!(speller().user_words().contains(&word) && speller().is_correct(&word));
        speller().remove_word(&word).unwrap();
    }

    #[gpui::test]
    fn no_suggestions_row_and_switched_off(cx: &mut TestAppContext) {
        let _lock = test_lock();
        let _prefs = crate::settings::test_preferences_guard();
        let (host, cx, _) = host(cx);
        open(&host, cx, "qzxjvwkq", 0).unwrap();
        assert!(cx.debug_bounds("spell-none").is_some() && cx.debug_bounds("spell-fix-0").is_none());
        cx.update(|_, app| set_enabled(false, app));
        assert!(!enabled() && SpellMenu::at("qzxjvwkq", 0, point(px(0.), px(0.))).is_none());
        assert!(misspelled("qzxjvwkq teh").is_empty());
        cx.update(|_, app| set_enabled(true, app));
        assert!(enabled() && misspelled("qzxjvwkq teh").len() == 2);
    }
}
