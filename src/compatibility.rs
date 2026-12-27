use crate::crypt::ProtectionState;
use crate::office::DocView;
use crate::save_conflict::SaveTarget;
use crate::saving::{self,Job,Saver};
use gpui::*;
use pureoffice_opc::compatibility::Report;
use std::path::{Path,PathBuf};

pub(crate) trait CompatibleSave: DocView {
    /// What [`Self::save_done`] needs to know about the written file.
    type Extra: Send+'static;
    fn save_report(&self,_path:&Path) -> Report {Report::default()}
    fn saver_mut(&mut self) -> &mut Saver;
    /// The flag every edit sets.
    fn edited(&mut self) -> &mut bool;
    fn protection(&mut self) -> Option<&mut ProtectionState> {None}
    /// The document as it is now, for a background thread: only clone here.
    /// `None`: it cannot be saved like this, and the view says why.
    fn copy_to_save(&mut self,path:&Path,cx:&mut Context<Self>) -> Option<Job<Self::Extra>>;
    /// `path` holds the copy. [`Self::edited`]: there are changes since.
    fn save_done(&mut self,path:PathBuf,extra:Self::Extra,cx:&mut Context<Self>);
    fn save_failed(&mut self,error:&str,cx:&mut Context<Self>);
}

pub fn request<V:CompatibleSave>(view:&mut V,path:PathBuf,window:&mut Window,cx:&mut Context<V>) {
    if view.saver_mut().pending {return;}
    if view.saver_mut().running() {view.saver_mut().queue(path);return;}
    let report=view.save_report(&path);
    if report.is_empty() {saving::start(view,path,report,None,window,cx);return;}
    let english=crate::settings::english();
    let details=report.issues.iter().map(|i|format!("• {}",if english {&i.en} else {&i.zh})).collect::<Vec<_>>().join("\n");
    let detail=format!("{}: {}\n\n{}\n\n{}",crate::settings::tr("目标","Destination"),path.display(),details,
        crate::settings::tr("继续保存可能永久丢失信息。建议取消后另存为保留完整内容的格式。这不是完整的外部兼容性保证。","Continuing may permanently lose information. Cancel and save in a format that preserves the content. This is not a guarantee of full external compatibility."));
    let mut buttons=vec![PromptButton::cancel(crate::settings::tr("取消","Cancel"))];
    if !report.blocked() {buttons.push(PromptButton::new(crate::settings::tr("仍然保存","Save anyway")));}
    view.saver_mut().pending=true;
    let title=if report.blocked() {crate::settings::tr("无法安全保存","Cannot save safely")} else {crate::settings::tr("保存前兼容性检查","Compatibility check before saving")};
    let rx=window.prompt(PromptLevel::Warning,title,Some(&detail),&buttons,cx);
    cx.notify();
    cx.spawn_in(window,async move |this,cx| {
        let approved=rx.await.ok()==Some(1)&&!report.blocked();
        let _=this.update_in(cx,|v,w,cx| {
            v.saver_mut().pending=false;
            if approved {
                // A queued edit must not reuse approval for a different set of losses.
                if v.save_report(&path)!=report {request(v,path,w,cx);}
                else {saving::start(v,path,report,None,w,cx);}
            } else {saving::settle(v,false,w,cx);}
            crate::office::restore_editor_focus(w,cx.entity_id(),cx);
            cx.notify();
        });
    }).detach();
}

/// The file on disk changed since it was opened. The save goes on, or ends here.
pub(crate) fn ask_overwrite<V:CompatibleSave>(view:&mut V,path:PathBuf,report:Report,target:SaveTarget,window:&mut Window,cx:&mut Context<V>) {
    let title=crate::settings::tr("保存冲突","Save conflict");
    let detail=crate::settings::tr(
        "打开或上次保存后，文件可能已被外部修改。\n覆盖将替换磁盘上的版本。\n取消会保留磁盘文件和当前编辑。",
        "The file on disk may have changed.\nOverwrite replaces the disk file.\nCancel keeps the disk file and your edits.");
    let buttons=[PromptButton::cancel(crate::settings::tr("取消","Cancel")),PromptButton::new(crate::settings::tr("覆盖","Overwrite"))];
    view.saver_mut().pending=true;
    let rx=window.prompt(PromptLevel::Warning,title,Some(detail),&buttons,cx);
    cx.notify();
    cx.spawn_in(window,async move |this,cx| {
        let overwrite=rx.await.ok()==Some(1);
        let _=this.update_in(cx,|v,w,cx| {
            v.saver_mut().pending=false;
            if !overwrite {saving::settle(v,false,w,cx);}
            else if v.save_report(&path)!=report {v.saver_mut().stopped();request(v,path,w,cx);}
            else {saving::start(v,path,report,Some(target),w,cx);}
            crate::office::restore_editor_focus(w,cx.entity_id(),cx);
            cx.notify();
        });
    }).detach();
}

#[cfg(test)]
mod tests {
    use gpui::{App,Context,FocusHandle,Focusable,InteractiveElement,IntoElement,KeyDownEvent,Modifiers,MouseButton,ParentElement,PromptButton,PromptLevel,Render,ScrollDelta,ScrollHandle,ScrollWheelEvent,StatefulInteractiveElement,Styled,TestAppContext,VisualTestContext,Window,div,point,px,size};
    use std::{cell::Cell,rc::Rc};

    struct Background { focus:FocusHandle,clicks:Rc<Cell<usize>>,keys:Rc<Cell<usize>>,mouse_downs:Rc<Cell<usize>>,mouse_ups:Rc<Cell<usize>>,wheels:Rc<Cell<usize>>,scroll:ScrollHandle }

    impl Focusable for Background { fn focus_handle(&self,_:&App)->FocusHandle {self.focus.clone()} }

    impl Render for Background {
        fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement {
            let clicks=self.clicks.clone();let keys=self.keys.clone();let mouse_downs=self.mouse_downs.clone();let mouse_ups_left=self.mouse_ups.clone();let mouse_ups_right=self.mouse_ups.clone();let wheels=self.wheels.clone();div().id("background").size_full().overflow_y_scroll().track_scroll(&self.scroll).track_focus(&self.focus).children((0..100).map(|row|div().h(px(30.)).child(format!("Worksheet row {row}")))).on_any_mouse_down(move |_,_,_|mouse_downs.set(mouse_downs.get()+1)).on_mouse_up(MouseButton::Left,move |_,_,_|mouse_ups_left.set(mouse_ups_left.get()+1)).on_mouse_up(MouseButton::Right,move |_,_,_|mouse_ups_right.set(mouse_ups_right.get()+1)).on_click(move |_,_,_|clicks.set(clicks.get()+1)).on_scroll_wheel(move |_,_,_|wheels.set(wheels.get()+1)).on_key_down(move |_:&KeyDownEvent,_,_|keys.set(keys.get()+1))
        }
    }

    fn center(bounds:gpui::Bounds<gpui::Pixels>)->gpui::Point<gpui::Pixels> {point(bounds.left()+bounds.size.width/2.,bounds.top()+bounds.size.height/2.)}

    fn scroll_at(cx:&mut VisualTestContext,position:gpui::Point<gpui::Pixels>,delta_y:f32) {cx.simulate_event(ScrollWheelEvent {position,delta:ScrollDelta::Pixels(point(px(0.),px(delta_y))),..Default::default()});cx.update(|window,app|window.draw(app).clear());}

    fn assert_visible_prompt(cx:&mut VisualTestContext,height:gpui::Pixels) {
        let card=cx.debug_bounds("gpui-prompt-card").expect("missing scrollable prompt");let title=cx.debug_bounds("gpui-prompt-title").expect("missing prompt title");let body=cx.debug_bounds("gpui-prompt-body").expect("missing scroll viewport");let footer=cx.debug_bounds("gpui-prompt-footer").expect("missing prompt footer");let cancel=cx.debug_bounds("gpui-prompt-action-0").expect("missing Cancel");let save=cx.debug_bounds("gpui-prompt-action-1").expect("missing save action");
        assert!(card.top()>=px(0.)&&card.bottom()<=height);assert!(title.top()>=card.top()&&title.bottom()<=card.bottom());assert!(body.top()>=title.bottom()&&body.bottom()<=footer.top());assert!(footer.bottom()<=card.bottom()&&cancel.bottom()<=height&&save.bottom()<=height);assert!(body.size.height<card.size.height);
    }

    #[gpui::test]
    fn short_fallback_prompt_blocks_background_mouse_down_before_cancel(cx:&mut TestAppContext) {
        let mouse_downs=Rc::new(Cell::new(0));
        let (root,cx)=cx.add_window_view({
            let mouse_downs=mouse_downs.clone();
            move |_,cx|Background{focus:cx.focus_handle(),clicks:Default::default(),keys:Default::default(),mouse_downs,mouse_ups:Default::default(),wheels:Default::default(),scroll:ScrollHandle::new()}
        });
        cx.simulate_resize(size(px(640.),px(480.)));
        let mut response=cx.update(|window,app|{
            window.focus(&root.focus_handle(app));
            app.set_prompt_builder(gpui::fallback_prompt_renderer);
            window.prompt(PromptLevel::Warning,"Compatibility check",Some("Short compatibility warning."),&[PromptButton::cancel("Cancel"),PromptButton::new("Save anyway")],app)
        });
        cx.run_until_parked();
        cx.update(|window,app|window.draw(app).clear());
        assert!(cx.debug_bounds("gpui-prompt-card").is_none(),"expected the short fallback layout");
        let cancel=center(cx.debug_bounds("gpui-prompt-action-0").expect("missing Cancel"));

        cx.simulate_mouse_down(cancel,MouseButton::Left,Modifiers::default());
        assert_eq!(mouse_downs.get(),0,"pressing Cancel must not reach the background");
        assert_eq!(response.try_recv().unwrap(),None);
        cx.simulate_mouse_up(cancel,MouseButton::Left,Modifiers::default());
        assert_eq!(response.try_recv().unwrap(),Some(0));

        cx.update(|window,app|window.draw(app).clear());
        cx.simulate_click(cancel,Modifiers::default());
        assert_eq!(mouse_downs.get(),1,"the background should receive input after dismissal");
    }

    #[gpui::test]
    fn long_compatibility_prompt_scrolls_at_wide_and_small_viewports(cx:&mut TestAppContext) {
        let cx=cx.add_empty_window();cx.simulate_resize(size(px(1600.),px(1200.)));cx.update(|window,app|window.draw(app).clear());
        let short=cx.update(|window,app|window.prompt(PromptLevel::Warning,"Compatibility check",Some("Short compatibility warning."),&[PromptButton::cancel("Cancel"),PromptButton::new("Save anyway")],app));cx.update(|window,app|window.draw(app).clear());assert!(cx.debug_bounds("gpui-prompt-card").is_none(),"short warning should keep the platform prompt");drop(short);
        let edge_cjk=String::from("界").repeat(1500);let mut response=cx.update(|window,app|window.prompt(PromptLevel::Warning,"Compatibility check",Some(&edge_cjk),&[PromptButton::cancel("Cancel"),PromptButton::new("Save anyway")],app));cx.run_until_parked();cx.update(|window,app|window.draw(app).clear());assert_visible_prompt(cx,px(1200.));let cancel=cx.debug_bounds("gpui-prompt-action-0").unwrap();cx.simulate_click(center(cancel),Modifiers::default());assert_eq!(response.try_recv().unwrap(),Some(0));
        let cjk=String::from("界").repeat(6000);
        let mut response=cx.update(|window,app|window.prompt(PromptLevel::Warning,"Compatibility check",Some(&cjk),&[PromptButton::cancel("Cancel"),PromptButton::new("Save anyway")],app));cx.run_until_parked();cx.update(|window,app|window.draw(app).clear());assert_visible_prompt(cx,px(1200.));
        let body=cx.debug_bounds("gpui-prompt-body").unwrap();let detail=cx.debug_bounds("gpui-prompt-detail").unwrap();let footer=cx.debug_bounds("gpui-prompt-footer").unwrap();let cancel=cx.debug_bounds("gpui-prompt-action-0").unwrap();let save=cx.debug_bounds("gpui-prompt-action-1").unwrap();assert!(detail.size.height>body.size.height,"wide unbroken CJK detail must be scrollable");
        cx.simulate_event(ScrollWheelEvent {position:center(body),delta:ScrollDelta::Pixels(point(px(0.),px(-400.))),..Default::default()});cx.update(|window,app|window.draw(app).clear());assert!(cx.debug_bounds("gpui-prompt-detail").unwrap().top()<detail.top());assert_eq!(cx.debug_bounds("gpui-prompt-footer").unwrap(),footer);assert_eq!(cx.debug_bounds("gpui-prompt-action-0").unwrap(),cancel);assert_eq!(cx.debug_bounds("gpui-prompt-action-1").unwrap(),save);
        let save=cx.debug_bounds("gpui-prompt-action-1").unwrap();cx.simulate_click(center(save),Modifiers::default());assert_eq!(response.try_recv().unwrap(),Some(1));

        cx.simulate_resize(size(px(640.),px(480.)));cx.update(|window,app|window.draw(app).clear());let unbroken=String::from("W").repeat(1800);
        let mut response=cx.update(|window,app|window.prompt(PromptLevel::Warning,"Compatibility check",Some(&unbroken),&[PromptButton::cancel("Cancel"),PromptButton::new("Save anyway")],app));cx.run_until_parked();cx.update(|window,app|window.draw(app).clear());assert_visible_prompt(cx,px(480.));
        let cancel=cx.debug_bounds("gpui-prompt-action-0").unwrap();cx.simulate_click(center(cancel),Modifiers::default());assert_eq!(response.try_recv().unwrap(),Some(0));
    }

    #[gpui::test]
    fn long_compatibility_prompt_blocks_background_mouse_and_shortcuts(cx:&mut TestAppContext) {
        let clicks=Rc::new(Cell::new(0));let keys=Rc::new(Cell::new(0));let mouse_downs=Rc::new(Cell::new(0));let mouse_ups=Rc::new(Cell::new(0));let wheels=Rc::new(Cell::new(0));let background_scroll=ScrollHandle::new();let (root,cx)=cx.add_window_view({let clicks=clicks.clone();let keys=keys.clone();let mouse_downs=mouse_downs.clone();let mouse_ups=mouse_ups.clone();let wheels=wheels.clone();let scroll=background_scroll.clone();move |_,cx|Background{focus:cx.focus_handle(),clicks,keys,mouse_downs,mouse_ups,wheels,scroll}});cx.simulate_resize(size(px(640.),px(480.)));cx.update(|window,app|{window.focus(&root.focus_handle(app));window.draw(app).clear()});cx.simulate_click(point(px(10.),px(10.)),Modifiers::default());scroll_at(cx,point(px(10.),px(10.)),-120.);assert!(background_scroll.offset().y<px(0.));assert_eq!(wheels.get(),1);
        let detail=String::from("界").repeat(6000);let mut response=cx.update(|window,app|window.prompt(PromptLevel::Warning,"Compatibility check",Some(&detail),&[PromptButton::cancel("Cancel"),PromptButton::new("Save anyway")],app));cx.run_until_parked();cx.update(|window,app|window.draw(app).clear());let background_offset=background_scroll.offset();let background_wheels=wheels.get();let body=cx.debug_bounds("gpui-prompt-body").unwrap();let detail=cx.debug_bounds("gpui-prompt-detail").unwrap();
        scroll_at(cx,center(body),-120.);let scrolled=cx.debug_bounds("gpui-prompt-detail").unwrap();assert!(scrolled.top()<detail.top(),"prompt body should scroll before propagation is stopped");assert_eq!(background_scroll.offset(),background_offset);assert_eq!(wheels.get(),background_wheels);
        scroll_at(cx,center(body),5000.);let top=cx.debug_bounds("gpui-prompt-detail").unwrap();assert!(top.top()>=cx.debug_bounds("gpui-prompt-body").unwrap().top());scroll_at(cx,center(body),5000.);assert_eq!(cx.debug_bounds("gpui-prompt-detail").unwrap(),top,"wheel at body top should not escape to the background");
        scroll_at(cx,center(body),-10000.);let bottom=cx.debug_bounds("gpui-prompt-detail").unwrap();assert!(bottom.bottom()<=cx.debug_bounds("gpui-prompt-body").unwrap().bottom());scroll_at(cx,center(body),-10000.);assert_eq!(cx.debug_bounds("gpui-prompt-detail").unwrap(),bottom,"wheel at body bottom should not escape to the background");
        let title=cx.debug_bounds("gpui-prompt-title").unwrap();let footer=cx.debug_bounds("gpui-prompt-footer").unwrap();scroll_at(cx,center(title),-120.);scroll_at(cx,center(footer),-120.);scroll_at(cx,point(px(10.),px(10.)),-120.);assert_eq!(cx.debug_bounds("gpui-prompt-detail").unwrap(),bottom);assert_eq!(background_scroll.offset(),background_offset);assert_eq!(wheels.get(),background_wheels,"prompt chrome and scrim wheels must not reach the worksheet");
        let mouse_position=point(px(10.),px(10.));let down_before=mouse_downs.get();let up_before=mouse_ups.get();let clicks_before=clicks.get();cx.simulate_mouse_down(mouse_position,MouseButton::Right,Modifiers::default());cx.simulate_mouse_up(mouse_position,MouseButton::Right,Modifiers::default());cx.simulate_click(mouse_position,Modifiers::default());assert_eq!(mouse_downs.get(),down_before);assert_eq!(mouse_ups.get(),up_before);assert_eq!(clicks.get(),clicks_before,"prompt overlay must block background click paths");cx.simulate_keystrokes("cmd-s");assert_eq!(keys.get(),0,"prompt shortcuts should not reach the worksheet");cx.simulate_keystrokes("escape");assert_eq!(response.try_recv().unwrap(),Some(0));assert_eq!(keys.get(),0);
    }
}
