//! State and render hooks of the later 演示 tools (查找替换, 格式刷, 批注, 选择窗格…),
//! kept together so `SlidesView::build` and `render` change in one place.

use super::SlidesView;
use gpui::*;

#[derive(Default)]
pub(super) struct Extras {
    pub find: Option<super::find::FindBar>,
    pub painter: Option<super::painter::Painter>,
    pub comments: super::comments_ui::CommentsUi,
    pub path_draw: Option<super::motion::PathDraw>,
    pub player: Option<super::clips::Player>,
    pub text_dlg: Option<super::textdlg::TextDlg>,
    pub selpane: super::selpane::SelPane,
    pub guides: super::guides_ui::GuidesUi,
    pub actions: super::actions::ActionsUi,
    /// The canvas's window position, as last painted.
    pub canvas_origin: std::rc::Rc<std::cell::Cell<Point<Pixels>>>,
    /// 拼写检查: the dialog and the right-click menu.
    pub spell: super::spell::SpellUi,
    /// Where the right-click menu of the thumbnail shown is open.
    pub thumb_menu: Option<Point<Pixels>>,
}

impl SlidesView {
    /// Width taken from the canvas by side panes.
    pub(super) fn ext_side_w(&self) -> f32 { (if self.ext.comments.show && !self.master_mode { 300. } else { 0. }) + if self.ext.selpane.show { 260. } else { 0. } }

    /// Marks drawn over the slide canvas (slide px).
    pub(super) fn ext_canvas(&mut self, mut canvas: Div, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        canvas = canvas.children(self.guide_overlay(cx));
        if let Some(el) = self.find_highlight(cx) { canvas = canvas.child(el); }
        canvas = canvas.children(self.comment_markers(cx));
        if let Some(el) = self.path_overlay() { canvas = canvas.child(el); }
        canvas
    }

    /// Side panes right of the canvas.
    pub(super) fn ext_panes(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![];
        if self.ext.selpane.show { out.push(self.selpane_el(cx)); }
        if self.ext.comments.show && !self.master_mode { out.push(self.comments_pane(cx)); }
        out
    }

    /// Floating bars and dialogs over the whole view.
    pub(super) fn ext_layers(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![];
        if self.ext.find.is_some() { out.push(self.find_bar_el(cx)); }
        if self.ext.text_dlg.is_some() { out.push(self.text_dlg_el(cx)); }
        out.extend(self.actions_dialog_el(cx));
        out.extend(self.ext.spell.dialog.clone().map(|d| d.into_any_element()));
        out.extend(self.spell_menu_el(_window, cx));
        out.extend(self.thumb_menu_el(_window, cx));
        out
    }

    /// A dialog of these tools is open: the rest of the view waits.
    pub(super) fn ext_modal(&self) -> bool { self.ext.text_dlg.is_some() || self.actions_modal() || self.ext.spell.dialog.is_some() }

    /// Keys while [`ext_modal`]: Escape closes the dialog.
    pub(super) fn ext_modal_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if key != "escape" { return; }
        if self.ext.text_dlg.is_some() { self.close_text_dlg(window, cx); } else if self.actions_modal() { self.actions_escape(window, cx); }
        cx.stop_propagation();
    }

    /// A click in 放映 that these tools handle (media clips, actions).
    pub(super) fn ext_show_click(&mut self, pos: Point<Pixels>, vp: Size<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.show else { return false };
        let Some(s) = self.show_shape_at(i, pos, vp) else { return false };
        if s.media.is_some() { self.click_media(i, &s, cx); return true; }
        if let Some(a) = &s.action { return self.run_action(a, window, cx); }
        false
    }

    /// A text field of these tools has the keyboard.
    pub(super) fn ext_field_focused(&self, window: &Window, cx: &App) -> bool {
        self.ext.find.as_ref().is_some_and(|f| f.query.read(cx).is_focused(window) || f.with.read(cx).is_focused(window))
            || [&self.ext.comments.field, &self.ext.comments.author].into_iter().flatten().any(|f| f.read(cx).is_focused(window))
            || self.text_dlg_focused(window, cx) || self.selpane_focused(window, cx) || self.actions_focused(window, cx)
    }
}
