use super::SlidesView;
use crate::{fluent,input::TextField};
use gpui::*;
use gpui::prelude::FluentBuilder;
use pureoffice_slides::{Presentation,animation::{Animation,Effect,Trigger}};
use std::time::{Duration,Instant};

#[derive(Default)]
pub(super) struct Ui {
    pub pane:bool,
    owner:Option<usize>,
    owner_part:Option<String>,
    selected:Option<usize>,
    fields:Option<[Entity<TextField>;2]>,
    selected_model:Option<Animation>,
    pub build:usize,
    started:Option<Instant>,
    generation:u64,
}

#[derive(Clone,Debug,PartialEq,Eq)]
enum SelectionSync {Preserve,Refresh([String;2]),Reset}

fn field_values(a:&Animation)->[String;2] {[format!("{}",a.duration_ms as f64/1000.),format!("{}",a.delay_ms as f64/1000.)]}

fn write_fields(cx:&mut impl AppContext,fields:&[Entity<TextField>;2],values:[String;2]) {
    for (field,value) in fields.iter().zip(values) {field.update(cx,|f,cx|f.set_text(&value,cx));}
}

fn clear_selection(ui:&mut Ui) {
    ui.owner=None;ui.owner_part=None;ui.selected=None;ui.selected_model=None;ui.fields=None;
}

fn sync_selection(ui:&mut Ui,current:usize,part:&str,effects:&[Animation])->SelectionSync {
    let index=ui.owner.filter(|owner|*owner==current).filter(|_|ui.owner_part.as_deref()==Some(part)).and(ui.selected).filter(|i|*i<effects.len());
    let Some(index)=index else {clear_selection(ui);return SelectionSync::Reset;};
    let selected=&effects[index];
    if ui.selected_model.as_ref()==Some(selected) {SelectionSync::Preserve}
    else {ui.selected_model=Some(selected.clone());SelectionSync::Refresh(field_values(selected))}
}
pub(super) fn effect_name(e:Effect,exit:bool)->&'static str {
    match (e,exit) {(Effect::Appear,false)=>"出现 / Appear",(Effect::Appear,true)=>"消失 / Disappear",(Effect::Fade,false)=>"淡入 / Fade in",(Effect::Fade,true)=>"淡出 / Fade out",(Effect::Fly,false)=>"飞入 / Fly in",(Effect::Fly,true)=>"飞出 / Fly out",(Effect::Wipe,false)=>"擦入 / Wipe in",(Effect::Wipe,true)=>"擦出 / Wipe out",(Effect::Zoom,false)=>"缩放进入 / Zoom in",(Effect::Zoom,true)=>"缩小退出 / Shrink out",
        (Effect::Pulse,_)=>"脉冲 / Pulse",(Effect::Grow,_)=>"放大/缩小 / Grow/Shrink",(Effect::Spin,_)=>"陀螺旋 / Spin",(Effect::Transparency,_)=>"透明 / Transparency",(Effect::Color,_)=>"填充颜色 / Fill color",(Effect::Path,_)=>"动作路径 / Motion path"}
}
fn milliseconds(s:&str)->Option<u32> {s.trim().parse::<f64>().ok().filter(|v|v.is_finite()&&(0. ..=60.).contains(v)).map(|v|(v*1000.).round() as u32)}
fn commit(p:&mut Presentation,undo:&mut Vec<Presentation>,redo:&mut Vec<Presentation>,slide:usize,effects:Vec<Animation>)->Result<bool,String> {
    let Some(s)=p.slides.get(slide) else {return Err("Missing slide".into());};
    s.animations.validate(&effects,&s.shapes)?;if effects==s.animations.effects {return Ok(false);}
    let before=p.clone();let s=&mut *p.slides[slide];s.animations.replace(effects,&s.shapes)?;s.dirty=true;
    Ok(super::table_history::record(before,p,undo,redo))
}

impl SlidesView {
    pub(super) fn animation_index(&self)->Option<usize> {
        let slide=self.pres.slides.get(self.current)?;
        self.animation.owner.filter(|i|*i==self.current).filter(|_|self.animation.owner_part.as_deref()==Some(slide.part.as_str())).and(self.animation.selected).filter(|i|*i<slide.animations.effects.len())
    }
    pub(super) fn animation_editable(&self)->bool {!self.in_master_mode()&&self.show.is_none()&&self.pres.slides.get(self.current).is_some_and(|s|s.animations.editable())}
    fn put_animations(&mut self,effects:Vec<Animation>,cx:&mut Context<Self>)->bool {
        let Some(s)=self.pres.slides.get(self.current) else {return false;};
        if let Err(e)=s.animations.validate(&effects,&s.shapes) {self.note=Some(e.into());cx.notify();return false;}
        if effects==s.animations.effects {return false;}
        self.finish_col_drag();self.finish_curve_drag();
        match commit(&mut self.pres,&mut self.undo,&mut self.redo,self.current,effects) {Ok(true)=> {self.changed(cx);true},Ok(false)=>false,Err(e)=> {self.note=Some(e.into());cx.notify();false}}
    }
    pub fn add_animation(&mut self,effect:Effect,exit:bool,window:&mut Window,cx:&mut Context<Self>) {
        self.end_edit(window,cx);if self.editing||!self.animation_editable() {return;}
        let Some(id)=self.selected.and_then(|i|self.active_shape(i)).map(|s|s.id) else {return;};
        let a=if effect==Effect::Path {Animation::motion(id,3)}else{Animation::new(id,effect,exit)};self.push_animation(a,cx);
    }
    /// 动作路径 preset `i` on the selected shape.
    pub fn add_motion(&mut self,i:usize,window:&mut Window,cx:&mut Context<Self>) {
        self.end_edit(window,cx);if self.editing||!self.animation_editable() {return;}
        let Some(id)=self.selected.and_then(|i|self.active_shape(i)).map(|s|s.id) else {return;};self.push_animation(Animation::motion(id,i),cx);
    }
    pub(super) fn push_animation(&mut self,a:Animation,cx:&mut Context<Self>) {
        let mut effects=self.pres.slides[self.current].animations.effects.clone();effects.push(a);let i=effects.len()-1;
        if self.put_animations(effects,cx) {self.animation.pane=true;self.pick_animation(i,cx);}
    }
    /// The selected animation becomes `effect`, keeping its target, trigger and timing.
    pub fn set_animation_effect(&mut self,effect:Effect,exit:bool,cx:&mut Context<Self>) {
        self.change_animation(|a| {if a.effect==effect&&a.exit==exit {return;}let mut n=if effect==Effect::Path {Animation::motion(a.shape,3)}else{Animation::new(a.shape,effect,exit)};n.trigger=a.trigger;n.delay_ms=a.delay_ms;if effect.lasting()==a.effect.lasting() {n.duration_ms=a.duration_ms;}*a=n;},cx);
    }
    pub fn change_animation(&mut self,f:impl FnOnce(&mut Animation),cx:&mut Context<Self>) {
        if !self.animation_editable() {return;}let Some(i)=self.animation_index() else {return;};
        let mut effects=self.pres.slides[self.current].animations.effects.clone();f(&mut effects[i]);if self.put_animations(effects,cx) {self.pick_animation(i,cx);}
    }
    pub fn move_animation(&mut self,delta:isize,cx:&mut Context<Self>) {
        if !self.animation_editable() {return;}let Some(i)=self.animation_index() else {return;};let mut effects=self.pres.slides[self.current].animations.effects.clone();let next=i.saturating_add_signed(delta).min(effects.len()-1);if next==i {return;}
        let effect=effects.remove(i);effects.insert(next,effect);if self.put_animations(effects,cx) {self.pick_animation(next,cx);}
    }
    pub fn delete_animation(&mut self,cx:&mut Context<Self>) {
        if !self.animation_editable() {return;}let Some(i)=self.animation_index() else {return;};let mut effects=self.pres.slides[self.current].animations.effects.clone();effects.remove(i);
        if self.put_animations(effects,cx) {self.clear_animation_selection();}
    }
    fn pick_animation(&mut self,i:usize,cx:&mut Context<Self>) {
        let Some((part,a))=self.pres.slides.get(self.current).and_then(|s|s.animations.effects.get(i).map(|a|(s.part.clone(),a.clone()))) else {return;};
        self.animation.owner=Some(self.current);self.animation.owner_part=Some(part);self.animation.selected=Some(i);self.animation.selected_model=Some(a.clone());
        if self.animation.fields.is_none() {
            let fields=std::array::from_fn(|_|cx.new(|cx|TextField::new("",cx)));
            self.animation.fields=Some(fields);
        }
        if let Some(fields)=&self.animation.fields {write_fields(cx,fields,field_values(&a));}
        cx.notify();
    }
    pub(super) fn clear_animation_selection(&mut self) {clear_selection(&mut self.animation);}
    pub(super) fn has_focused_field(&self,window:&Window,cx:&App)->bool {
        self.animation.pane&&self.animation.fields.as_ref().is_some_and(|fields|fields.iter().any(|field|field.read(cx).is_focused(window)))
    }
    pub(super) fn sync_animation_selection_after_history(&mut self,cx:&mut Context<Self>) {
        let current=self.current;let slide=self.pres.slides.get(current);
        let part=slide.map_or("",|s|s.part.as_str());let effects=slide.map_or(&[][..],|s|s.animations.effects.as_slice());
        if let SelectionSync::Refresh(values)=sync_selection(&mut self.animation,current,part,effects) {
            if self.animation.fields.is_none() {self.animation.fields=Some(std::array::from_fn(|_|cx.new(|cx|TextField::new("",cx))));}
            if let Some(fields)=&self.animation.fields {write_fields(cx,fields,values);}
            cx.notify();
        }
    }
    pub fn apply_animation_time(&mut self,cx:&mut Context<Self>) {
        let Some(fields)=&self.animation.fields else {return;};
        let Some((duration,delay))=milliseconds(&fields[0].read(cx).text).zip(milliseconds(&fields[1].read(cx).text)) else {self.note=Some(crate::settings::tr("时间须在 0 到 60 秒之间","Times must be between 0 and 60 seconds").into());cx.notify();return;};
        self.change_animation(|a| {a.duration_ms=duration;a.delay_ms=delay;},cx);
    }
    pub fn toggle_animation_pane(&mut self,cx:&mut Context<Self>) {self.animation.pane= !self.animation.pane;cx.notify();}
    pub(super) fn animation_pane(&self,cx:&mut Context<Self>)->AnyElement {
        let Some(s)=self.pres.slides.get(self.current) else {return div().into_any_element();};
        let tr=crate::settings::tr;const F:pureoffice_opc::Family=pureoffice_opc::Family::Slides;
        let selected=self.animation_index();
        let mut pane=div().id("animation-pane").w(px(300.)).h_full().flex_none().bg(fluent::surface()).border_l_1().border_color(fluent::divider()).flex().flex_col().text_color(fluent::text()).text_size(px(12.))
            .child(div().flex_none().flex().items_center().justify_between().pl(px(16.)).pr(px(8.)).h(px(48.)).child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(tr("动画窗格","Animation pane"))).child(crate::fd::icon_button("animation-close","dismiss","Close").on_click(cx.listener(|v,_,window,cx| {v.animation.pane=false;crate::office::restore_editor_focus(window,cx.entity_id(),cx);cx.notify();}))));
        if !s.animations.editable() {return pane.child(div().px(px(16.)).flex().flex_col().gap(px(8.)).child(crate::fd::message(crate::fd::Tone::Warning,tr("这一页的动画时间线较复杂，已原样保留，暂不能在这里编辑。","This slide's animation timeline is complex and is kept as is; it can't be edited here."))).children(s.animations.warnings.iter().map(|w|crate::fd::hint(crate::fd::bi(w))))).into_any_element();}
        let rows=s.animations.effects.iter().enumerate().map(|(i,a)| {
            let (trigger,icon)=match a.trigger {Trigger::Click=>(tr("单击时","On click"),"play"),Trigger::WithPrevious=>(tr("与上一动画同时","With previous"),"link"),Trigger::AfterPrevious=>(tr("上一动画之后","After previous"),"history")};
            let on=selected==Some(i);
            div().id(("animation-row",i)).mx(px(8.)).px(px(8.)).py(px(6.)).rounded(px(4.)).cursor_pointer().flex().items_center().gap(px(8.)).when(on,|d|d.bg(fluent::accent_soft(F))).hover(|d|d.bg(fluent::hover()))
                .child(div().w(px(20.)).flex_none().text_color(fluent::text_secondary()).child(format!("{}",i+1)))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(format!("{} · {}",crate::fd::bi(effect_name(a.effect,a.exit)),crate::localized_format!("对象 {}","Shape {}",a.shape))))
                    .child(div().flex().items_center().gap(px(4.)).text_color(fluent::text_secondary()).child(fluent::icon(icon,12.,fluent::text_secondary())).child(format!("{} · {}s{}",trigger,a.duration_ms as f64/1000.,if a.delay_ms>0 {format!(" + {}s",a.delay_ms as f64/1000.)} else {String::new()}))))
                .on_click(cx.listener(move |v,_,_,cx|v.pick_animation(i,cx))).into_any_element()
        }).collect::<Vec<_>>();
        let empty=rows.is_empty();
        pane=pane.child(div().id("animation-order").flex_1().min_h_0().overflow_y_scroll().children(rows).when(empty,|d|d.child(div().px(px(16.)).child(crate::fd::hint(tr("这一页还没有动画。选中对象后从「动画」选项卡添加。","No animations on this slide yet. Select an object and add one from the Animations tab."))))));
        let mut foot=div().flex_none().flex().flex_col().gap(px(10.)).px(px(16.)).py(px(12.)).border_t_1().border_color(fluent::divider());
        if selected.is_some()&&let Some(fields)=&self.animation.fields {
            foot=foot.child(div().flex().gap(px(8.)).child(div().flex_1().min_w_0().child(crate::fd::field(tr("持续时间","Duration"),crate::fd::input_unit(&fields[0],tr("秒","s"))))).child(div().flex_1().min_w_0().child(crate::fd::field(tr("延迟","Delay"),crate::fd::input_unit(&fields[1],tr("秒","s"))))))
                .child(div().flex().child(crate::fd::secondary("animation-time",tr("应用时间","Apply timing")).on_click(cx.listener(|v,_,_,cx|v.apply_animation_time(cx)))));
        }
        pane.child(foot.child(div().flex().flex_wrap().gap(px(2.))
            .child(crate::fd::subtle("animation-up","arrow_up",tr("上移","Up")).on_click(cx.listener(|v,_,_,cx|v.move_animation(-1,cx))))
            .child(crate::fd::subtle("animation-down","arrow_down",tr("下移","Down")).on_click(cx.listener(|v,_,_,cx|v.move_animation(1,cx))))
            .child(crate::fd::subtle("animation-delete","delete",tr("删除","Delete")).on_click(cx.listener(|v,_,_,cx|v.delete_animation(cx))))
            .child(crate::fd::subtle("animation-preview","play",tr("预览","Preview")).on_click(cx.listener(|v,_,w,cx|v.start_show(v.current,w,cx)))))).into_any_element()
    }
    pub(super) fn build_elapsed(&self)->u64 {self.animation.started.map_or(0,|s|s.elapsed().as_millis().min(u64::MAX as u128) as u64)}
    pub(super) fn start_object_build(&mut self,build:usize,complete:bool,cx:&mut Context<Self>) {
        let Some(i)=self.show else {return;};let duration=self.pres.slides[i].animations.build_duration(build);
        self.animation.build=build;self.animation.started=Some(Instant::now().checked_sub(Duration::from_millis(if complete {duration}else{0})).unwrap_or_else(Instant::now));self.animation.generation=self.animation.generation.wrapping_add(1);let generation=self.animation.generation;
        cx.notify();if complete||duration==0 {return;}
        cx.spawn(async move |this,cx| {loop {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            let done=this.update(cx,|v,cx| {if v.show!=Some(i)||v.animation.generation!=generation {return true;}cx.notify();v.build_elapsed()>=duration}).unwrap_or(true);
            if done {break;}
        }}).detach();
    }
    pub(super) fn clear_object_build(&mut self) {self.animation.build=0;self.animation.started=None;self.animation.generation=self.animation.generation.wrapping_add(1);}
}

#[cfg(test)]
mod tests {
    use super::{milliseconds,commit,sync_selection,Ui,SelectionSync,field_values};
    use pureoffice_slides::{Presentation,Shape,Direction,animation::{Animation,Effect,Trigger}};
    #[test]
    fn adding_animation_is_one_undo_step() {
        let mut p=Presentation::new();p.slides[0].shapes=vec![Shape::new(5,"Animated","rect",(0,0,914400,914400))];
        let before=p.clone();let (mut undo,mut redo)=(vec![],vec![]);let effects=vec![Animation::new(5,Effect::Fade,false)];
        assert!(commit(&mut p,&mut undo,&mut redo,0,effects.clone()).unwrap());assert_eq!(undo.len(),1);assert_eq!(p.slides[0].animations.effects,effects);
        let previous=undo.pop().unwrap();redo.push(std::mem::replace(&mut p,previous));
        assert!(p.slides[0].animations.effects.is_empty());assert_eq!(p.slides[0].dirty,before.slides[0].dirty);assert_eq!(redo.len(),1);
        assert_eq!(redo[0].slides[0].animations.effects,vec![Animation::new(5,Effect::Fade,false)]);
    }
    #[test]
    fn animation_changes_are_one_history_step_with_recovery_and_validation() {
        let mut p=Presentation::new();p.slides[0].shapes=vec![Shape::new(5,"Animated","rect",(0,0,914400,914400))];p.slides[0].dirty=true;
        let (mut undo,mut redo)=(vec![],vec![]);let mut states=vec![p.clone()];let mut effects=vec![];
        for action in 0..7 {
            match action {0=>effects.push(Animation::new(5,Effect::Fly,false)),1=>effects[0].direction=Direction::Right,2=> {effects[0].duration_ms=700;effects[0].delay_ms=250;},3=>effects[0].trigger=Trigger::AfterPrevious,4=>effects.push(Animation::new(5,Effect::Fade,true)),5=>effects.swap(0,1),_=> {effects.remove(0);}}
            assert!(commit(&mut p,&mut undo,&mut redo,0,effects.clone()).unwrap());assert_eq!(undo.len(),action+1);states.push(p.clone());
            let reopened=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(reopened.slides[0].animations.effects,effects);
        }
        assert!(!commit(&mut p,&mut undo,&mut redo,0,effects.clone()).unwrap());let n=undo.len();let mut bad=effects;bad[0].delay_ms=60_001;assert!(commit(&mut p,&mut undo,&mut redo,0,bad).is_err());assert_eq!(undo.len(),n);
        for expected in states[..states.len()-1].iter().rev() {let previous=undo.pop().unwrap();redo.push(std::mem::replace(&mut p,previous));assert_eq!(p.slides[0].animations.effects,expected.slides[0].animations.effects);}
        assert!(undo.is_empty());for expected in states.iter().skip(1) {let next=redo.pop().unwrap();undo.push(std::mem::replace(&mut p,next));assert_eq!(p.slides[0].animations.effects,expected.slides[0].animations.effects);}
        assert!(redo.is_empty());
    }
    #[test]
    fn animation_seconds_are_bounded_and_finite() {
        assert_eq!(milliseconds("0"),Some(0));assert_eq!(milliseconds("0.125"),Some(125));assert_eq!(milliseconds("60"),Some(60_000));
        for s in ["","NaN","inf","-1","60.001","1e99","abc"] {assert_eq!(milliseconds(s),None);}
    }
    #[test]
    fn animation_fields_follow_history_and_reset_invalid_selection() {
        let mut p=Presentation::new();p.slides[0].shapes=vec![Shape::new(5,"Animated","rect",(0,0,914400,914400))];
        let mut before=Animation::new(5,Effect::Fly,false);before.direction=Direction::Right;before.duration_ms=500;before.delay_ms=250;
        let slide=&mut *p.slides[0];slide.animations.replace(vec![before.clone()],&slide.shapes).unwrap();
        assert_eq!(field_values(&before),["0.5","0.25"]);
        let mut ui=Ui {owner:Some(0),owner_part:Some(p.slides[0].part.clone()),selected:Some(0),selected_model:Some(before.clone()),..Default::default()};
        let mut applied=before.clone();applied.duration_ms=1200;applied.delay_ms=750;applied.trigger=Trigger::AfterPrevious;applied.direction=Direction::Up;
        let (mut undo,mut redo)=(vec![],vec![]);assert!(commit(&mut p,&mut undo,&mut redo,0,vec![applied.clone()]).unwrap());
        let sync=sync_selection(&mut ui,0,&p.slides[0].part,&p.slides[0].animations.effects);
        assert_eq!(sync,SelectionSync::Refresh(["1.2".into(),"0.75".into()]));
        let mut draft=match sync {SelectionSync::Refresh(values)=>values,_=>unreachable!()};
        assert_eq!(ui.selected_model.as_ref(),Some(&applied));
        assert_eq!(sync_selection(&mut ui,0,&p.slides[0].part,&p.slides[0].animations.effects),SelectionSync::Preserve);assert_eq!(draft,["1.2","0.75"]);
        draft=["9".into(),"0.1".into()];
        assert_eq!(sync_selection(&mut ui,0,&p.slides[0].part,&p.slides[0].animations.effects),SelectionSync::Preserve);assert_eq!(draft,["9","0.1"]);
        assert!(super::super::history::undo(&mut undo,&mut redo,&mut p));
        let sync=sync_selection(&mut ui,0,&p.slides[0].part,&p.slides[0].animations.effects);
        assert_eq!(sync,SelectionSync::Refresh(["0.5".into(),"0.25".into()]));
        draft=match sync {SelectionSync::Refresh(values)=>values,_=>unreachable!()};
        assert_eq!(ui.selected_model.as_ref(),Some(&before));assert_eq!(draft,["0.5","0.25"]);
        assert!(super::super::history::redo(&mut undo,&mut redo,&mut p));
        let sync=sync_selection(&mut ui,0,&p.slides[0].part,&p.slides[0].animations.effects);
        assert_eq!(sync,SelectionSync::Refresh(["1.2".into(),"0.75".into()]));
        draft=match sync {SelectionSync::Refresh(values)=>values,_=>unreachable!()};
        assert_eq!(ui.selected_model.as_ref(),Some(&applied));assert_eq!(draft,["1.2","0.75"]);
        let mut switched=Ui {owner:Some(0),owner_part:Some(p.slides[0].part.clone()),selected:Some(0),selected_model:Some(applied.clone()),..Default::default()};
        assert_eq!(sync_selection(&mut switched,1,"other-slide",&p.slides[0].animations.effects),SelectionSync::Reset);
        assert!(switched.owner.is_none()&&switched.owner_part.is_none()&&switched.selected.is_none()&&switched.selected_model.is_none()&&switched.fields.is_none());
        assert!(commit(&mut p,&mut undo,&mut redo,0,vec![]).unwrap());
        assert_eq!(sync_selection(&mut ui,0,&p.slides[0].part,&p.slides[0].animations.effects),SelectionSync::Reset);
        assert!(ui.owner.is_none()&&ui.owner_part.is_none()&&ui.selected.is_none()&&ui.selected_model.is_none()&&ui.fields.is_none());
    }
}
