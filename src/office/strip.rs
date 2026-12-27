//! The title bar, the Ribbon and the status bar. Most frames change only the
//! document under them, so each one is a view that keeps its last drawing
//! while nothing it shows has changed. What it shows comes from the window
//! and the document, whose changes it is not notified about; a number stands
//! for all of it (`OfficeWindow::strips`), and a new number draws it again.
//! Anything added to one of them has to go into its number too.

use super::*;
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy)]
pub(super) enum Part { Title, Ribbon, Status }

pub(super) struct Strip { office: WeakEntity<OfficeWindow>, part: Part }

impl Strip {
    fn draw(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        #[cfg(test)]
        drawn::note(match self.part { Part::Title => 'T', Part::Ribbon => 'R', Part::Status => 'S' });
        let office = self.office.upgrade()?;
        match self.part {
            Part::Title => Some(office.update(cx, |w, cx| w.title_bar(window, cx).into_any_element())),
            Part::Ribbon => { let view = office.read(cx).active_tab()?.view.clone(); view.ribbon(window, cx) }
            Part::Status => office.update(cx, |w, cx| Some(w.fluent_status(f32::from(window.viewport_size().width) < 600., cx)?.into_any_element())),
        }
    }
}

impl Render for Strip {
    // A column, like the window that the parts are rows of: they fill its width.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement { div().size_full().flex().flex_col().children(self.draw(window, cx)) }
}

fn number(of: impl Hash) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    (of, theme::dark(), crate::settings::english()).hash(&mut h);
    h.finish()
}

/// The three strips and the number of the last frame that drew one afresh.
pub(super) struct Strips { title: Entity<Strip>, ribbon: Entity<Strip>, status: Entity<Strip>, fresh: u64 }

impl Strips {
    pub(super) fn new(cx: &mut Context<OfficeWindow>) -> Self {
        let office = cx.weak_entity();
        let mut strip = |part| { let office = office.clone(); cx.new(|_| Strip { office, part }) };
        Strips { title: strip(Part::Title), ribbon: strip(Part::Ribbon), status: strip(Part::Status), fresh: 0 }
    }

    /// `part`, `height` tall; without a `state` it is drawn again every frame.
    fn show(&mut self, part: Part, height: f32, state: Option<u64>) -> AnyElement {
        let strip = match part { Part::Title => &self.title, Part::Ribbon => &self.ribbon, Part::Status => &self.status };
        self.fresh += 1;
        let state = state.unwrap_or_else(|| number(self.fresh));
        AnyView::from(strip.clone()).cached_for(StyleRefinement::default().w_full().h(px(height)).flex_none(), state).into_any_element()
    }
}

impl OfficeWindow {
    /// The title bar, the Ribbon and the status bar of this frame.
    pub(super) fn strips(&mut self, window: &Window, cx: &mut Context<Self>) -> (AnyElement, Option<AnyElement>, Option<AnyElement>) {
        let title = self.title_state(window, cx);
        let title = self.strips.show(Part::Title, chrome::TITLE_H, title);
        if self.backstage { return (title, None, None) }
        let view = self.active_tab().map(|t| t.view.clone());
        let ribbon = view.as_ref().and_then(|v| v.ribbon_look(cx)).map(|look| self.strips.show(Part::Ribbon, look.height, look.state.map(|s| number((s, view.as_ref().map(|v| v.view().entity_id()))))));
        self.status_line = self.status(cx);
        #[cfg(test)]
        self.sample_status(cx);
        let status = self.status_line.as_ref().map(|s| number((s, self.doc_modal(cx))));
        let status = status.map(|s| self.strips.show(Part::Status, chrome::STATUS_H, Some(s)));
        (title, ribbon, status)
    }

    fn title_state(&self, window: &Window, cx: &App) -> Option<u64> {
        // Open menus and a strip of tabs on its way to the active one.
        if self.new_menu || self.tab_follow > 0 || self.tab_shown != self.tabs_now(window) || !self.search.read(cx).text.is_empty() { return None }
        let tabs: Vec<_> = self.tabs.iter().map(|t| (t.view.title(cx), t.view.path(cx), t.view.dirty(cx), t.view.family() as u8)).collect();
        let lock = self.active_tab().map(|t| (t.view.can_encrypt(cx), t.view.encrypted(cx)));
        Some(number((self.active, self.backstage, tabs, lock, self.doc_modal(cx))))
    }
}

/// Which strips were drawn afresh.
#[cfg(test)]
pub(super) mod drawn {
    thread_local! { static DRAWN: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) }; }
    pub fn note(part: char) { DRAWN.with(|d| d.borrow_mut().push(part)); }
    pub fn take() -> String { let mut all: Vec<char> = DRAWN.with(|d| d.take()).chars().collect(); all.sort(); all.dedup(); all.into_iter().collect() }
}
