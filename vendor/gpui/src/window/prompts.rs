use std::ops::Deref;

use futures::channel::oneshot;

use crate::{
    AnyView, App, AppContext as _, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, PromptButton, PromptLevel, Render,
    StatefulInteractiveElement, Styled, KeyDownEvent, MouseButton, ScrollHandle, SharedString, div, opaque_grey, px, white,
};

use super::Window;

/// The event emitted when a prompt's option is selected.
/// The usize is the index of the selected option, from the actions
/// passed to the prompt.
pub struct PromptResponse(pub usize);

/// A prompt that can be rendered in the window.
pub trait Prompt: EventEmitter<PromptResponse> + Focusable {}

impl<V: EventEmitter<PromptResponse> + Focusable> Prompt for V {}

/// A handle to a prompt that can be used to interact with it.
pub struct PromptHandle {
    sender: oneshot::Sender<usize>,
}

impl PromptHandle {
    pub(crate) fn new(sender: oneshot::Sender<usize>) -> Self {
        Self { sender }
    }

    /// Construct a new prompt handle from a view of the appropriate types
    pub fn with_view<V: Prompt + Render>(
        self,
        view: Entity<V>,
        window: &mut Window,
        cx: &mut App,
    ) -> RenderablePromptHandle {
        let mut sender = Some(self.sender);
        let previous_focus = window.focused(cx);
        let window_handle = window.window_handle();
        cx.subscribe(&view, move |_: Entity<V>, e: &PromptResponse, cx| {
            if let Some(sender) = sender.take() {
                sender.send(e.0).ok();
                window_handle
                    .update(cx, |_, window, _cx| {
                        window.prompt.take();
                        if let Some(previous_focus) = &previous_focus {
                            window.focus(previous_focus);
                        }
                    })
                    .ok();
            }
        })
        .detach();

        window.focus(&view.focus_handle(cx));

        RenderablePromptHandle {
            view: Box::new(view),
        }
    }
}

/// A prompt handle capable of being rendered in a window.
pub struct RenderablePromptHandle {
    pub(crate) view: Box<dyn PromptViewHandle>,
}

/// Use this function in conjunction with [App::set_prompt_builder] to force
/// GPUI to always use the fallback prompt renderer.
pub fn fallback_prompt_renderer(
    level: PromptLevel,
    message: &str,
    detail: Option<&str>,
    actions: &[PromptButton],
    handle: PromptHandle,
    window: &mut Window,
    cx: &mut App,
) -> RenderablePromptHandle {
    let long_detail=detail.is_some_and(|detail|prompt_detail_requires_scroll(detail,window));
    let renderer = cx.new(|cx| FallbackPromptRenderer {
        _level: level,
        message: message.to_string(),
        detail: detail.map(ToString::to_string),
        actions: actions.to_vec(),
        focus: cx.focus_handle(),
        detail_scroll: ScrollHandle::new(),
        long_detail,
    });

    handle.with_view(renderer, window, cx)
}

/// The default GPUI fallback for rendering prompts, when the platform doesn't support it.
pub struct FallbackPromptRenderer {
    _level: PromptLevel,
    message: String,
    detail: Option<String>,
    actions: Vec<PromptButton>,
    focus: FocusHandle,
    detail_scroll: ScrollHandle,
    long_detail: bool,
}

pub(crate) fn prompt_detail_requires_scroll(detail:&str,window:&Window)->bool {
    let viewport=window.bounds().size;let card_width=px(448.).min((viewport.width-px(32.)).max(px(1.)));let text_width=(card_width-px(24.)).max(px(1.));let font_size=px(12.);let line_height=px(20.);let style=window.text_style();let runs=[style.to_run(detail.len())];
    let chars_per_line=((f32::from(text_width)/(f32::from(font_size)*2.)).floor() as usize).max(1);let conservative_lines=detail.lines().map(|line|{let count=line.chars().count().max(1);count.saturating_add(chars_per_line-1)/chars_per_line}).sum::<usize>();let conservative_height=conservative_lines as f32*f32::from(line_height);let available_height=f32::from((viewport.height-px(160.)).max(px(0.)));
    window.text_system().shape_text(SharedString::from(detail.to_string()),font_size,&runs,Some(text_width),None).map_or(conservative_height>available_height,|lines|{
        let detail_height=lines.iter().fold(px(0.),|height,line|height+line.size(line_height).height);f32::from(detail_height).max(conservative_height)>available_height
    })
}

impl Render for FallbackPromptRenderer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // pureoffice: Neither the scrim nor the prompt controls may hit-test content behind the modal.
        let overlay = div().size_full().occlude();
        if self.long_detail {
            let viewport=window.bounds().size;let max_height=(viewport.height-px(32.)).max(px(1.));let max_width=(viewport.width-px(32.)).max(px(1.));
            let mut prompt=div().id("gpui-prompt-card").debug_selector(||"gpui-prompt-card".into()).cursor_default().track_focus(&self.focus).w(px(448.)).max_w(max_width).h(max_height).max_h(max_height).bg(white()).rounded_lg().overflow_hidden().flex().flex_col();
            prompt=prompt.child(div().id("gpui-prompt-title").debug_selector(||"gpui-prompt-title".into()).flex_none().w_full().p(px(12.)).text_size(px(16.)).child(self.message.clone()));
            if let Some(detail)=self.detail.clone() {
                prompt=prompt.child(div().id("gpui-prompt-body").debug_selector(||"gpui-prompt-body".into()).flex_1().min_h_0().w_full().overflow_y_scroll().track_scroll(&self.detail_scroll).px(px(12.)).text_sm().line_height(px(20.)).child(div().id("gpui-prompt-detail").debug_selector(||"gpui-prompt-detail".into()).w_full().child(detail)));
            }
            let actions=self.actions.iter().enumerate().map(|(ix,action)|{let id=match ix {0=>ElementId::from("gpui-prompt-action-0"),1=>ElementId::from("gpui-prompt-action-1"),_=>ElementId::from(("gpui-prompt-action",ix))};let selector=format!("gpui-prompt-action-{ix}");div().id(id).debug_selector(||selector).flex_1().min_w(px(88.)).h(px(32.)).px(px(8.)).flex().items_center().justify_center().border_1().border_color(opaque_grey(0.2,0.5)).rounded_xs().cursor_pointer().text_sm().whitespace_nowrap().child(action.label().clone()).on_click(cx.listener(move |_,_,_,cx|cx.emit(PromptResponse(ix))))});
            prompt=prompt.child(div().id("gpui-prompt-footer").debug_selector(||"gpui-prompt-footer".into()).flex_none().flex().flex_wrap().justify_end().gap(px(8.)).p(px(12.)).children(actions));
            let cancel_ix=self.actions.iter().position(PromptButton::is_cancel);
            prompt=prompt.on_key_down(cx.listener(move |_,event:&KeyDownEvent,window,cx|{if event.keystroke.key=="escape" {if let Some(cancel_ix)=cancel_ix{window.prevent_default();cx.emit(PromptResponse(cancel_ix));}}cx.stop_propagation();}));
            return overlay.id("gpui-prompt-overlay").on_scroll_wheel(|_,_,cx|cx.stop_propagation()).on_any_mouse_down(|_,_,cx|cx.stop_propagation()).on_mouse_up(MouseButton::Left,|_,_,cx|cx.stop_propagation()).on_mouse_up(MouseButton::Right,|_,_,cx|cx.stop_propagation()).child(div().size_full().bg(opaque_grey(0.5,0.6)).absolute().top_0().left_0()).child(div().size_full().absolute().top_0().left_0().flex().items_center().justify_center().p(px(16.)).child(prompt)).into_any_element();
        }
        let prompt = div()
            .cursor_default()
            .track_focus(&self.focus)
            .w_72()
            .bg(white())
            .rounded_lg()
            .overflow_hidden()
            .p_3()
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .justify_around()
                    .child(div().overflow_hidden().child(self.message.clone())),
            )
            .children(self.detail.clone().map(|detail| {
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .justify_around()
                    .text_sm()
                    .mb_2()
                    .child(div().child(detail))
            }))
            .children(self.actions.iter().enumerate().map(|(ix, action)| {
                div()
                    .flex()
                    .flex_row()
                    .justify_around()
                    .border_1()
                    .border_color(opaque_grey(0.2, 0.5))
                    .mt_1()
                    .rounded_xs()
                    .cursor_pointer()
                    .text_sm()
                    .child(action.label().clone())
                    .id(ix)
                    .debug_selector(|| format!("gpui-prompt-action-{ix}"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(PromptResponse(ix));
                    }))
            }));

        overlay
            .child(
                div()
                    .size_full()
                    .bg(opaque_grey(0.5, 0.6))
                    .absolute()
                    .top_0()
                    .left_0(),
            )
            .child(
                div()
                    .size_full()
                    .absolute()
                    .top_0()
                    .left_0()
                    .flex()
                    .flex_col()
                    .justify_around()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .justify_around()
                            .child(prompt),
                    ),
            )
            .into_any_element()
    }
}

impl EventEmitter<PromptResponse> for FallbackPromptRenderer {}

impl Focusable for FallbackPromptRenderer {
    fn focus_handle(&self, _: &crate::App) -> FocusHandle {
        self.focus.clone()
    }
}

pub(crate) trait PromptViewHandle {
    fn any_view(&self) -> AnyView;
}

impl<V: Prompt + Render> PromptViewHandle for Entity<V> {
    fn any_view(&self) -> AnyView {
        self.clone().into()
    }
}

pub(crate) enum PromptBuilder {
    Default,
    Custom(
        Box<
            dyn Fn(
                PromptLevel,
                &str,
                Option<&str>,
                &[PromptButton],
                PromptHandle,
                &mut Window,
                &mut App,
            ) -> RenderablePromptHandle,
        >,
    ),
}

impl Deref for PromptBuilder {
    type Target = dyn Fn(
        PromptLevel,
        &str,
        Option<&str>,
        &[PromptButton],
        PromptHandle,
        &mut Window,
        &mut App,
    ) -> RenderablePromptHandle;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Default => &fallback_prompt_renderer,
            Self::Custom(f) => f.as_ref(),
        }
    }
}
