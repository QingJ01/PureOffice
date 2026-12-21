use super::{SlidesView,draw};
use gpui::*;
use pureoffice_slides::{Direction,TransitionKind};

#[derive(Debug,PartialEq)]
pub(super) enum Step {Slide(usize),Exit}
#[derive(Debug,PartialEq)]
pub(super) enum BuildStep {Start(usize),Finish(usize),Slide}
pub(super) fn build_navigation(key:&str,build:usize,builds:usize,elapsed:u64,end:u64)->BuildStep {
    if matches!(key,"right"|"down"|"space"|"enter"|"pagedown") {if build<builds {return BuildStep::Start(build+1);}else if elapsed<end {return BuildStep::Finish(build);}}
    if matches!(key,"left"|"up"|"pageup"|"backspace")&&build>0 {return BuildStep::Finish(build-1);}
    BuildStep::Slide
}
pub(super) fn navigation(key:&str,current:usize,count:usize) -> Option<Step> {
    if !matches!(key,"escape"|"right"|"down"|"space"|"enter"|"pagedown"|"left"|"up"|"pageup"|"backspace"|"home"|"end") {return None;}
    if count==0||key=="escape" {return Some(Step::Exit);}
    let i=current.min(count-1);
    Some(match key {
        "right"|"down"|"space"|"enter"|"pagedown"=>if i+1<count {Step::Slide(i+1)} else {Step::Exit},
        "left"|"up"|"pageup"|"backspace"=>Step::Slide(i.saturating_sub(1)),
        "home"=>Step::Slide(0),"end"=>Step::Slide(count-1),_=>Step::Exit,
    })
}
/// `navigation` over the slides that 放映 shows: hidden ones are passed over.
pub(super) fn visible_navigation(key:&str,current:usize,hidden:&[bool]) -> Option<Step> {
    let n=hidden.len();let step=navigation(key,current,n)?;
    let Step::Slide(j)=step else {return Some(step)};
    if !hidden.get(j).copied().unwrap_or(false) {return Some(step);}
    Some(match key {
        "right"|"down"|"space"|"enter"|"pagedown"=>(j+1..n).find(|&k|!hidden[k]).map(Step::Slide).unwrap_or(Step::Exit),
        "left"|"up"|"pageup"|"backspace"=>(0..j).rev().find(|&k|!hidden[k]).map(Step::Slide).unwrap_or(Step::Slide(current)),
        "home"=>(0..n).find(|&k|!hidden[k]).map(Step::Slide).unwrap_or(step),
        _=>(0..n).rev().find(|&k|!hidden[k]).map(Step::Slide).unwrap_or(step),
    })
}
pub(super) fn shortcuts_allowed(editing:bool,text_field_focused:bool)->bool {!editing&&!text_field_focused}
pub(super) fn restore_focus_after_exit(showing:bool,text_field_focused:bool)->bool {showing&&!text_field_focused}

struct Audience {owner:WeakEntity<SlidesView>,controller:AnyWindowHandle,focus:FocusHandle,_subs:Vec<Subscription>}
impl Audience {
    fn new(owner:Entity<SlidesView>,controller:AnyWindowHandle,window:&mut Window,cx:&mut Context<Self>) -> Self {
        #[cfg(all(feature="devtools",target_os="macos"))]
        crate::devtools::inherit_scripted_window_level(controller,window,cx);
        let closed=window.window_handle();let weak=owner.downgrade();let close_owner=weak.clone();let close_controller=controller;
        window.on_window_should_close(cx,move |_,cx| {
            let close_owner=close_owner.clone();
            let _=close_controller.update(cx,move |_,controller_window,cx| {
                let focus=close_owner.update(cx,|v,cx| {
                    if v.audience!=Some(closed) {return None;}
                    let input_focused=v.editing||v.has_focused_text_field(controller_window,cx);
                    v.audience=None;v.clear_show_state();cx.notify();
                    restore_focus_after_exit(true,input_focused).then(||v.focus.clone())
                }).ok().flatten();
                if let Some(focus)=focus {controller_window.focus(&focus);}
            });true
        });
        let observe=cx.observe_in(&owner,window,|_,owner,_,cx| {if owner.read(cx).show.is_some() {cx.notify();}});
        let release=cx.observe_release_in(&owner,window,|_,_,w,_|w.remove_window());
        let focus=cx.focus_handle();window.focus(&focus);
        Self {owner:owner.downgrade(),controller,focus,_subs:vec![observe,release]}
    }
    fn navigate(&self,key:&str,cx:&mut Context<Self>) {
        let owner=self.owner.clone();let key=key.to_string();
        let _=self.controller.update(cx,move |_,w,cx| {let _=owner.update(cx,|v,cx|v.navigate_show(&key,w,cx));});
    }
}
impl Render for Audience {
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>) -> impl IntoElement {
        let vp=window.viewport_size();let slide=self.owner.update(cx,|v,_|v.show.map(|i|v.playback_frame(i,vp))).ok().flatten();
        div().size_full().bg(black()).flex().items_center().justify_center().track_focus(&self.focus).children(slide)
            .on_mouse_down(MouseButton::Left,cx.listener(|v,e:&MouseDownEvent,w,cx| {
                w.focus(&v.focus);let (vp,pos)=(w.viewport_size(),e.position);let owner=v.owner.clone();
                // Clips, action buttons, zooms and links work in this window too (run in
                // the controller window, like navigation); elsewhere a click goes on.
                let hit=v.controller.update(cx,move |_,cw,cx|owner.update(cx,|o,cx|o.show_object_click(pos,vp,cw,cx)).unwrap_or(false)).unwrap_or(false);
                if !hit {v.navigate("right",cx);}
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(|v,e:&KeyDownEvent,_,cx| {if navigation(&e.keystroke.key,0,1).is_some() {v.navigate(&e.keystroke.key,cx);cx.stop_propagation();}}))
    }
}

impl SlidesView {
    /// A click in 放映 on a slide drawn to fill `vp`: clips, action buttons and
    /// zooms, then hyperlinks. False when it hit none of them.
    pub(super) fn show_object_click(&mut self,pos:Point<Pixels>,vp:Size<Pixels>,window:&mut Window,cx:&mut Context<Self>)->bool {
        if self.ext_show_click(pos,vp,window,cx) {return true;}
        let Some(url)=self.show.and_then(|i|self.link_at(i,pos,vp)) else {return false};
        cx.open_url(&url);true
    }

    pub fn start_presenter(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.show.is_some()||self.gradient_pending(cx)||self.master_mode_blocked(cx) {return;}
        self.end_edit(window,cx);if self.editing||self.pres.slides.is_empty() {return;}
        self.finish_curve_drag();self.clear_curve_mode();
        let current=window.display(cx).map(|d|d.id());let other=cx.displays().into_iter().find(|d|Some(d.id())!=current);
        if other.is_none()&&window.is_fullscreen() {self.note=Some("请先退出窗口全屏，再打开单屏独立放映 / Leave full screen before opening a separate window on one display".into());cx.notify();return;}
        let bounds=other.as_ref().map(|d|WindowBounds::Fullscreen(d.bounds())).unwrap_or_else(||WindowBounds::Windowed(Bounds::centered(current,size(px(800.),px(500.)),cx)));
        let owner=cx.weak_entity();let controller=window.window_handle();self.show_window=Some(controller);
        self.show=Some(self.first_visible(self.current.min(self.pres.slides.len()-1)));self.presenter=true;self.show_fullscreen=false;self.show_started=Some(std::time::Instant::now());
        let started=self.show_started;let display=other.map(|d|d.id());window.focus(&self.focus);
        // open_window draws synchronously; the controller must not be borrowed then.
        cx.defer(move |cx| {
            let Some(owner)=owner.upgrade().filter(|v|v.read(cx).show_started==started&&v.read(cx).show.is_some()) else {return};let source=owner.clone();
            let result=cx.open_window(WindowOptions {window_bounds:Some(bounds),display_id:display,focus:false,titlebar:Some(TitlebarOptions {title:Some(crate::settings::tr("PureOffice · 放映","PureOffice · Slide Show").into()),..Default::default()}),app_id:Some(crate::APP_ID.into()),window_min_size:Some(size(px(320.),px(180.))),..Default::default()},move |w,cx|cx.new(|cx|Audience::new(source,controller,w,cx)));
            owner.update(cx,|v,cx| {match result {
                Ok(handle)=> {v.audience=Some(handle.into());v.begin_transition(cx);v.begin_presenter_clock(cx);}
                Err(e)=> {v.clear_show_state();v.note=Some(crate::localized_format!("无法打开放映窗口：{}","Unable to open presentation window: {}",e).into());}
            }cx.notify();});
        });
        cx.notify();
    }
    pub(super) fn close_audience(&mut self,cx:&mut Context<Self>) {
        if let Some(handle)=self.audience.take() {cx.defer(move |cx| {let _=handle.update(cx,|_,w,_|w.remove_window());});}
    }
    pub(super) fn clear_show_state(&mut self) {
        self.clear_object_build();
        if let Some(i)=self.show.take() {self.clear_curve_mode();if self.current!=i {self.current=i;self.clear_animation_selection();}}
        self.selected=None;self.extra_sel.clear();self.group_stack.clear();self.cell_sel=None;self.drag=None;
        self.presenter=false;self.show_started=None;self.show_anim=None;self.show_window=None;self.ink=Default::default();self.advance_token=self.advance_token.wrapping_add(1);self.ext.player=None;self.clear_ext_show();
    }
    pub(super) fn navigate_show(&mut self,key:&str,window:&mut Window,cx:&mut Context<Self>) -> bool {
        let Some(i)=self.show else {return false};let hidden:Vec<bool>=self.pres.slides.iter().map(|s|s.hidden).collect();let Some(mut step)=visible_navigation(key,i,&hidden) else {return false};
        // 循环放映: past the last slide comes the first again; only Escape ends it.
        if step==Step::Exit&&key!="escape"&&self.pres.loop_show() {step=Step::Slide(self.first_visible(0));}
        let backward=matches!(key,"left"|"up"|"pageup"|"backspace");
        let animations=&self.pres.slides[i].animations;
        match build_navigation(key,self.animation.build,animations.builds(),self.build_elapsed(),animations.build_duration(self.animation.build)) {
            BuildStep::Start(build)=> {self.show_anim=None;self.start_object_build(build,false,cx);return true;},
            BuildStep::Finish(build)=> {self.show_anim=None;self.start_object_build(build,true,cx);return true;},
            BuildStep::Slide=>{}
        }
        // 缩放定位 returns and 自定义放映 order.
        let step=self.ext_step(i,key,step);
        match step {Step::Slide(next)=> {self.show=Some(next);self.begin_transition(cx);if backward&&next!=i||key=="end" {self.start_object_build(self.pres.slides[next].animations.builds(),true,cx);}},Step::Exit=>self.end_show(window,cx)}
        cx.notify();true
    }
    pub(super) fn playback_frame(&mut self,i:usize,vp:Size<Pixels>) -> AnyElement {
        let (sw,sh)=(self.pres.size.0 as f32,self.pres.size.1 as f32);let s=(f32::from(vp.width)/sw).min(f32::from(vp.height)/sh);
        let slide=draw::playback(self,i,s);let (w,h)=(sw*s,sh*s);let kind=self.pres.slides.get(i).map(|s|s.transition).unwrap_or_default();
        let progress=self.show_anim.and_then(|(k,started,dur)|(k==kind.kind).then(||(started.elapsed().as_secs_f32()/dur).clamp(0.,1.)));
        match (kind.kind,progress) {
            (TransitionKind::Fade,Some(p))=>div().w(px(w)).h(px(h)).opacity(p).child(slide).into_any_element(),
            (TransitionKind::Wipe,Some(p))=> {
                let (dx,dy,mw,mh,mx,my)=match kind.dir {Direction::Left=>(0.,0.,w*(1.-p),h,w*p,0.),Direction::Right=>(-w*(1.-p),0.,w*(1.-p),h,0.,0.),Direction::Up=>(0.,0.,w,h*(1.-p),0.,h*p),Direction::Down=>(0.,-h*(1.-p),w,h*(1.-p),0.,0.)};
                div().w(px(w)).h(px(h)).overflow_hidden().child(div().w(px(w)).h(px(h)).relative().left(px(dx)).top(px(dy)).child(slide)).child(div().absolute().left(px(mx)).top(px(my)).w(px(mw)).h(px(mh)).bg(black())).into_any_element()
            }
            (TransitionKind::Split|TransitionKind::Zoom,Some(p))=> {
                let masks=super::design::reveal_masks(kind.kind,kind.dir,w,h,p);
                div().w(px(w)).h(px(h)).relative().overflow_hidden().opacity(if kind.kind==TransitionKind::Zoom {p.max(0.2)} else {1.}).child(slide).children(masks.into_iter().filter(|m|m.2>0.&&m.3>0.).map(|(x,y,mw,mh)|div().absolute().left(px(x)).top(px(y)).w(px(mw)).h(px(mh)).bg(black()))).into_any_element()
            }
            (TransitionKind::Push|TransitionKind::Cover,Some(p))=> {
                let (dx,dy)=match kind.dir {Direction::Left=>(w*(1.-p),0.),Direction::Right=>(-w*(1.-p),0.),Direction::Up=>(0.,h*(1.-p)),Direction::Down=>(0.,-h*(1.-p))};
                div().w(px(w)).h(px(h)).overflow_hidden().child(div().w(px(w)).h(px(h)).relative().left(px(dx)).top(px(dy)).child(slide)).into_any_element()
            }
            _=>div().w(px(w)).h(px(h)).child(slide).into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{navigation,Step,build_navigation,BuildStep,restore_focus_after_exit,shortcuts_allowed};
    #[test]
    fn hidden_slides_are_passed_over() {
        use super::visible_navigation;
        let h=[false,true,false,true];
        assert_eq!(visible_navigation("right",0,&h),Some(Step::Slide(2)));
        assert_eq!(visible_navigation("right",2,&h),Some(Step::Exit));
        assert_eq!(visible_navigation("left",2,&h),Some(Step::Slide(0)));
        assert_eq!(visible_navigation("end",0,&h),Some(Step::Slide(2)));
        assert_eq!(visible_navigation("escape",0,&h),Some(Step::Exit));
    }
    #[test]
    fn clicks_step_builds_and_back_reverses_before_changing_slide() {
        assert_eq!(build_navigation("right",0,2,0,0),BuildStep::Start(1));
        assert_eq!(build_navigation("space",1,2,0,500),BuildStep::Start(2));
        assert_eq!(build_navigation("right",2,2,100,500),BuildStep::Finish(2));
        assert_eq!(build_navigation("right",2,2,500,500),BuildStep::Slide);
        assert_eq!(build_navigation("left",2,2,500,500),BuildStep::Finish(1));
        assert_eq!(build_navigation("left",1,2,500,500),BuildStep::Finish(0));
        assert_eq!(build_navigation("left",0,2,0,0),BuildStep::Slide);
        for key in ["escape","home","end"] {assert_eq!(build_navigation(key,1,3,0,500),BuildStep::Slide);}
        assert_eq!(build_navigation("right",0,0,0,0),BuildStep::Slide);
    }
    #[test]
    fn presenter_navigation_clamps_and_exits() {
        assert_eq!(navigation("right",0,3),Some(Step::Slide(1)));assert_eq!(navigation("left",0,3),Some(Step::Slide(0)));assert_eq!(navigation("end",0,3),Some(Step::Slide(2)));assert_eq!(navigation("home",2,3),Some(Step::Slide(0)));
        assert_eq!(navigation("right",2,3),Some(Step::Exit));assert_eq!(navigation("escape",1,3),Some(Step::Exit));assert_eq!(navigation("right",0,0),Some(Step::Exit));assert_eq!(navigation("z",0,3),None);
    }
    #[test]
    fn presenter_exit_restores_shortcut_focus_without_stealing_text_input() {
        assert!(restore_focus_after_exit(true,false));assert!(!restore_focus_after_exit(true,true));assert!(!restore_focus_after_exit(false,false));
        assert!(shortcuts_allowed(false,false));assert!(!shortcuts_allowed(true,false));assert!(!shortcuts_allowed(false,true));
    }
}
