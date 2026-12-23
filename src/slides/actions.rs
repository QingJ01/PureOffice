//! 插入 › 动作 (what clicking an object does in 放映), 插入 › 缩放定位
//! (a picture of a slide that jumps there and comes back) and
//! 放映 › 自定义放映 (named slide sequences). Each edit is one undo step.

use super::{SlidesView,presenter::{Step,visible_navigation}};
use crate::{fd,fluent,input::{TextField,TextFieldEvent}};
use gpui::*;
use pureoffice_opc::Family;
use pureoffice_slides::{Kind,Shape,action::Action,custom_shows::CustomShow};

#[derive(Default)]
pub(super) struct ActionsUi {
    url:Option<UrlDlg>,
    pub shows:Option<ShowsDlg>,
    /// 自定义放映 being played: its slides and the position in them.
    playing:Option<(Vec<usize>,usize)>,
    /// 缩放定位 in 放映: (the zoom's slide, its target): leaving the target returns.
    zoom_return:Option<(usize,usize)>,
}
pub(super) struct UrlDlg {field:Entity<TextField>,target:(usize,u32),error:Option<String>}
pub(super) struct ShowsDlg {name:Entity<TextField>,picked:Vec<usize>,editing:Option<usize>,error:Option<String>}

/// The choices of the 动作 menu.
#[derive(Clone,Copy,Debug,PartialEq)]
pub enum Pick {None,Next,Prev,First,Last,End,Slide(usize)}

/// A slide's title (its title placeholder's text), for menus.
pub(super) fn slide_label(p:&pureoffice_slides::Presentation,i:usize)->String {
    let title=p.slides.get(i).and_then(|s|s.shapes.iter().find(|s|s.ph.as_ref().is_some_and(|p|matches!(p.0.as_str(),"title"|"ctrTitle")))).and_then(|s|s.text.as_ref()).map(|t|t.plain().trim().replace('\n'," ")).filter(|t|!t.is_empty());
    match title {Some(t)=>format!("{}. {}",i+1,t.chars().take(24).collect::<String>()),None=>crate::localized_format!("{}. 幻灯片 {}","{}. Slide {}",i+1,i+1)}
}

impl SlidesView {
    fn action_target(&self)->bool {!self.master_mode&&self.selected.and_then(|i|self.active_shape(i)).is_some()}
    pub fn action_enabled(&self)->bool {self.action_target()}
    pub fn current_action(&self)->Option<Action> {self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.action.clone())}

    /// 动作设置 on the selected object.
    pub fn set_click_action(&mut self,pick:Pick,cx:&mut Context<Self>) {
        if !self.action_target() {return;}
        self.checkpoint();
        let action=match pick {
            Pick::None=>None,Pick::Next=>Some(Action::Next),Pick::Prev=>Some(Action::Prev),Pick::First=>Some(Action::First),Pick::Last=>Some(Action::Last),Pick::End=>Some(Action::End),
            Pick::Slide(j)=> {let Some(part)=self.pres.slides.get(j).map(|s|s.part.clone()) else {return};let rid=self.pres.slide_rel(self.current,&part);Some(Action::Slide {rid,part,back:false})}
        };
        if let Some(s)=self.shape_mut() {s.action=action;s.dirty=true;}
        self.changed(cx);
    }

    /// 动作 › 超链接到网址….
    pub fn open_action_url(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if !self.action_target()||self.ext.actions.url.is_some() {return;}
        self.end_edit(window,cx);if self.editing {return;}
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)) else {return};
        let current=match &s.action {Some(Action::Url {url,..})=>url.clone(),_=>String::new()};let target=(self.current,s.id);
        let field=cx.new(|cx| {let mut f=TextField::new("https://",cx);f.text=current;f});
        self._subs.push(cx.subscribe_in(&field,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Submit=>v.apply_action_url(w,cx),TextFieldEvent::Cancel=>v.close_action_url(w,cx),TextFieldEvent::Changed=>cx.notify(),_=>{}}));
        window.focus(&field.focus_handle(cx));self.ext.actions.url=Some(UrlDlg {field,target,error:None});cx.notify();
    }
    pub(super) fn close_action_url(&mut self,window:&mut Window,cx:&mut Context<Self>) {self.ext.actions.url=None;window.focus(&self.focus);cx.notify();}
    pub(super) fn apply_action_url(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(d)=&self.ext.actions.url else {return};
        if self.current!=d.target.0||self.selected.and_then(|i|self.active_shape(i)).is_none_or(|s|s.id!=d.target.1) {if let Some(d)=&mut self.ext.actions.url {d.error=Some(crate::settings::tr("所选对象已改变，请取消后重新打开","The selection changed; cancel and open again").into());}cx.notify();return;}
        match super::format::normalize_url(&d.field.read(cx).text) {
            Ok(url)=> {
                self.close_action_url(window,cx);self.checkpoint();
                let rid=self.pres.link_rel(self.current,&url);
                if let Some(s)=self.shape_mut() {s.action=Some(Action::Url {rid,url});s.dirty=true;}
                self.changed(cx);
            }
            Err(e)=> {if let Some(d)=&mut self.ext.actions.url {d.error=Some(fd::bi(e));}cx.notify();}
        }
    }

    /// 缩放定位: a picture of slide `target` on this slide; in 放映 a click
    /// shows it and the next step comes back here.
    pub fn insert_zoom(&mut self,target:usize,window:&mut Window,cx:&mut Context<Self>) {
        self.end_edit(window,cx);if self.editing||self.master_mode||target>=self.pres.slides.len() {return;}
        let png=slide_thumbnail(&self.pres,target,480);
        self.checkpoint();self.clear_curve_mode();
        let (part,rid)=self.pres.add_image(self.current,png,"png");
        let target_part=self.pres.slides[target].part.clone();let jump=self.pres.slide_rel(self.current,&target_part);
        let (w,h)=self.pres.size;let (zw,zh)=(w/4,h/4);
        let n=self.pres.slides[self.current].shapes.iter().filter(|s|matches!(s.action,Some(Action::Slide {back:true,..}))).count() as i64;
        let id=self.pres.next_shape_id(self.current);
        let mut s=Shape::new(id,&crate::localized_format!("缩放定位 {}","Zoom {}",target+1),"rect",((w-zw)/2+(n%4)*w/24,(h-zh)/2+(n%4)*h/24,zw,zh));
        s.kind=Kind::Picture;s.image=Some(part);s.embed=Some(rid);s.line=Some((0xBFBFBF,0.75));
        s.action=Some(Action::Slide {rid:jump,part:target_part,back:true});
        if let Some(list)=self.active_vec_mut() {list.push(s);self.selected=Some(list.len()-1);}
        self.extra_sel.clear();self.changed(cx);
    }

    // ---- 放映 ----

    /// A click on an object with an action in 放映; false when it has none.
    pub(super) fn run_action(&mut self,a:&Action,window:&mut Window,cx:&mut Context<Self>)->bool {
        let Some(i)=self.show else {return false};
        match a {
            Action::Next|Action::Prev|Action::First|Action::Last=> {
                let key=match a {Action::Next=>"pagedown",Action::Prev=>"pageup",Action::First=>"home",_=>"end"};
                let hidden:Vec<bool>=self.pres.slides.iter().map(|s|s.hidden).collect();
                match visible_navigation(key,i,&hidden).map(|s|self.ext_step(i,key,s)) {Some(Step::Slide(j))=>self.show_jump(j,cx),Some(Step::Exit)=>self.end_show(window,cx),None=>{}}
            }
            Action::End=>self.end_show(window,cx),
            Action::Slide {part,back,..}=> {let Some(j)=self.pres.slide_of(part) else {return false};if *back {self.ext.actions.zoom_return=Some((i,j));}self.show_jump(j,cx);}
            Action::Url {url,..}=>cx.open_url(url),
            Action::Other=>return false,
        }
        cx.notify();true
    }
    fn show_jump(&mut self,j:usize,cx:&mut Context<Self>) {self.clear_object_build();self.show_anim=None;self.show=Some(j);self.begin_transition(cx);cx.notify();}

    /// The slide change of a 放映 step (a key, a click, an action button), after
    /// 缩放定位, 自定义放映 and 循环放映 have their say.
    pub(super) fn ext_step(&mut self,i:usize,key:&str,step:Step)->Step {
        if key=="escape" {return step;}
        let forward=matches!(key,"right"|"down"|"space"|"enter"|"pagedown");
        if forward&&let Some((back,t))=self.ext.actions.zoom_return&&t==i {self.ext.actions.zoom_return=None;return Step::Slide(back);}
        let looping=self.pres.loop_show();
        if let Some((list,pos))=&mut self.ext.actions.playing {
            if list.is_empty() {return Step::Exit;}
            // A jump that left the show's order continues from where it was.
            let p=if list.get(*pos)==Some(&i) {*pos} else {list.iter().position(|&s|s==i).unwrap_or(*pos)};
            let next=match key {"home"=>Some(0),"end"=>Some(list.len()-1),_ if forward=>(p+1<list.len()).then_some(p+1).or(looping.then_some(0)),_=>Some(p.saturating_sub(1))};
            return match next {Some(n)=> {*pos=n;Step::Slide(list[n])},None=>Step::Exit};
        }
        // 循环放映: past the last slide comes the first again; only Escape ends it.
        if step==Step::Exit&&looping {Step::Slide(self.first_visible(0))} else {step}
    }
    pub(super) fn clear_ext_show(&mut self) {self.ext.actions.playing=None;self.ext.actions.zoom_return=None;}

    // ---- 自定义放映 ----

    pub fn play_custom_show(&mut self,k:usize,window:&mut Window,cx:&mut Context<Self>) {
        let list=self.pres.custom_show_slides(k);
        if list.is_empty() {self.note=Some(crate::settings::tr("这个自定义放映没有幻灯片","This custom show has no slides").into());cx.notify();return;}
        self.start_show(list[0],window,cx);
        if self.show.is_none() {return;}
        if self.show!=Some(list[0]) {self.show=Some(list[0]);self.begin_transition(cx);}
        self.ext.actions.playing=Some((list,0));cx.notify();
    }
    pub fn open_custom_show(&mut self,editing:Option<usize>,window:&mut Window,cx:&mut Context<Self>) {
        if self.ext.actions.shows.is_some() {return;}
        self.end_edit(window,cx);if self.editing {return;}
        let (name,picked)=match editing.and_then(|k|self.pres.custom_shows.get(k)) {
            Some(c)=>(c.name.clone(),self.pres.custom_show_slides(editing.unwrap_or(0))),
            None=>(crate::localized_format!("自定义放映 {}","Custom show {}",self.pres.custom_shows.len()+1),{let mut s:Vec<usize>=self.ext_selected_slides();if s.is_empty() {s=(0..self.pres.slides.len()).collect();}s}),
        };
        let field=cx.new(|cx| {let mut f=TextField::new("",cx);f.text=name;f});
        self._subs.push(cx.subscribe_in(&field,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Submit=>v.apply_custom_show(w,cx),TextFieldEvent::Cancel=>v.close_custom_show(w,cx),TextFieldEvent::Changed=>cx.notify(),_=>{}}));
        window.focus(&field.focus_handle(cx));self.ext.actions.shows=Some(ShowsDlg {name:field,picked,editing,error:None});cx.notify();
    }
    /// The slides picked in the slide list (just the current one otherwise).
    fn ext_selected_slides(&self)->Vec<usize> {vec![self.current]}
    pub(super) fn close_custom_show(&mut self,window:&mut Window,cx:&mut Context<Self>) {self.ext.actions.shows=None;window.focus(&self.focus);cx.notify();}
    pub(super) fn apply_custom_show(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(d)=&self.ext.actions.shows else {return};
        let name=d.name.read(cx).text.trim().to_string();
        let err=if name.is_empty() {Some(crate::settings::tr("请输入放映名称","Enter a name for the show"))} else if d.picked.is_empty() {Some(crate::settings::tr("请至少选择一张幻灯片","Pick at least one slide"))} else if self.pres.custom_shows.iter().enumerate().any(|(k,c)|c.name==name&&Some(k)!=d.editing) {Some(crate::settings::tr("已有同名的自定义放映","A custom show with this name exists"))} else {None};
        if let Some(e)=err {if let Some(d)=&mut self.ext.actions.shows {d.error=Some(e.into());}cx.notify();return;}
        let slides:Vec<String>=d.picked.iter().filter_map(|&i|self.pres.slides.get(i).map(|s|s.part.clone())).collect();let editing=d.editing;
        self.close_custom_show(window,cx);self.checkpoint();
        match editing.and_then(|k|self.pres.custom_shows.get_mut(k)) {
            Some(c)=> {c.name=name;c.slides=slides;}
            None=> {let id=self.pres.next_show_id();self.pres.custom_shows.push(CustomShow {name,id,slides});}
        }
        self.pres.shows_dirty=true;self.changed(cx);
    }
    pub fn delete_custom_show(&mut self,k:usize,cx:&mut Context<Self>) {
        if k>=self.pres.custom_shows.len() {return;}
        self.checkpoint();self.pres.custom_shows.remove(k);self.pres.shows_dirty=true;self.changed(cx);
    }
    fn toggle_show_slide(&mut self,i:usize,cx:&mut Context<Self>) {
        if let Some(d)=&mut self.ext.actions.shows {if let Some(p)=d.picked.iter().position(|&s|s==i) {d.picked.remove(p);} else {d.picked.push(i);}d.error=None;}cx.notify();
    }

    // ---- dialogs ----

    pub(super) fn actions_modal(&self)->bool {self.ext.actions.url.is_some()||self.ext.actions.shows.is_some()}
    pub(super) fn actions_escape(&mut self,window:&mut Window,cx:&mut Context<Self>) {if self.ext.actions.url.is_some() {self.close_action_url(window,cx);} else {self.close_custom_show(window,cx);}}
    pub(super) fn actions_focused(&self,window:&Window,cx:&App)->bool {
        self.ext.actions.url.as_ref().is_some_and(|d|d.field.read(cx).is_focused(window))||self.ext.actions.shows.as_ref().is_some_and(|d|d.name.read(cx).is_focused(window))
    }
    pub(super) fn actions_dialog_el(&self,cx:&mut Context<Self>)->Option<AnyElement> {
        let tr=crate::settings::tr;const F:Family=Family::Slides;
        let scrim=|card:Stateful<Div>|div().absolute().inset_0().bg(fd::scrim_color()).flex().items_center().justify_center().p(px(16.)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).child(card).into_any_element();
        if let Some(d)=&self.ext.actions.url {
            let card=fd::card("action-url-dialog").w(px(440.))
                .child(fd::header(tr("动作：超链接到网址","Action: link to a web address"),cx.listener(|v,_,w,cx|v.close_action_url(w,cx))))
                .child(fd::body().child(fd::field(tr("地址","Address"),fd::input(&d.field).w(px(380.)))).child(fd::hint(tr("放映时单击这个对象打开地址。","Clicking the object in the show opens the address."))).children(d.error.as_ref().map(|e|fd::error(e.clone()))))
                .child(fd::footer().child(fd::secondary("action-url-cancel",tr("取消","Cancel")).on_click(cx.listener(|v,_,w,cx|v.close_action_url(w,cx)))).child(fd::primary("action-url-apply",tr("确定","OK"),F).on_click(cx.listener(|v,_,w,cx|v.apply_action_url(w,cx)))));
            return Some(scrim(card));
        }
        let d=self.ext.actions.shows.as_ref()?;
        let mut list=div().id("custom-show-slides").flex().flex_col().gap(px(2.)).max_h(px(320.)).overflow_y_scroll().p(px(4.)).rounded(px(4.)).border_1().border_color(fluent::divider());
        for i in 0..self.pres.slides.len() {
            let order=d.picked.iter().position(|&s|s==i);
            list=list.child(div().id(("custom-show-slide",i)).debug_selector(move ||format!("custom-show-slide-{i}")).flex().items_center().gap(px(8.)).px(px(6.)).h(px(28.)).rounded(px(4.)).cursor_pointer().hover(|s|s.bg(fluent::hover()))
                .child(div().w(px(22.)).text_size(px(11.)).text_color(fluent::accent(F)).child(order.map(|o|format!("{}",o+1)).unwrap_or_default()))
                .child(fd::checkbox(("custom-show-check",i),slide_label(&self.pres,i),order.is_some(),F))
                .on_click(cx.listener(move |v,_,_,cx|v.toggle_show_slide(i,cx))));
        }
        let card=fd::card("custom-show-dialog").w(px(460.)).max_h_full()
            .child(fd::header(if d.editing.is_some() {tr("编辑自定义放映","Edit custom show")} else {tr("新建自定义放映","New custom show")},cx.listener(|v,_,w,cx|v.close_custom_show(w,cx))))
            .child(fd::body().child(fd::field(tr("放映名称","Show name"),fd::input(&d.name).w(px(400.))))
                .child(fd::field(tr("幻灯片（按勾选顺序放映）","Slides (shown in the order you tick them)"),list))
                .children(d.error.as_ref().map(|e|fd::error(e.clone()))))
            .child(fd::footer().child(fd::secondary("custom-show-cancel",tr("取消","Cancel")).on_click(cx.listener(|v,_,w,cx|v.close_custom_show(w,cx)))).child(fd::primary("custom-show-apply",tr("确定","OK"),F).on_click(cx.listener(|v,_,w,cx|v.apply_custom_show(w,cx)))));
        Some(scrim(card))
    }
}

/// A PNG of slide `i`, `width` pixels wide (what PDF export paints); a plain
/// frame when it can't be rendered.
pub(super) fn slide_thumbnail(p:&pureoffice_slides::Presentation,i:usize,width:u32)->Vec<u8> {
    let render=|| -> Option<Vec<u8>> {
        let mut one=p.clone();one.slides=vec![one.slides.get(i)?.clone()];
        let doc=crate::export_pdf::slides_doc(&one);
        let pdf=pureoffice_pdf::Pdf::open(pureoffice_core::pdf::render(&doc).ok()?).ok()?;
        let bm=pdf.render(0,width as f32/doc.w.max(1.))?;
        let img=image::RgbaImage::from_raw(bm.width,bm.height,bm.rgba)?;
        let mut out=std::io::Cursor::new(vec![]);img.write_to(&mut out,image::ImageFormat::Png).ok()?;Some(out.into_inner())
    };
    render().unwrap_or_else(|| {
        let h=(width as i64*p.size.1/p.size.0.max(1)).max(1) as u32;
        let img=image::RgbaImage::from_fn(width,h,|x,y|if x==0||y==0||x+1==width||y+1==h {image::Rgba([160,160,160,255])} else {image::Rgba([245,245,245,255])});
        let mut out=std::io::Cursor::new(vec![]);let _=img.write_to(&mut out,image::ImageFormat::Png);out.into_inner()
    })
}

/// Rows of the 动作 menu.
pub(super) fn action_items(v:&SlidesView)->Vec<crate::ribbon::Item<SlidesView>> {
    use crate::ribbon::Item;
    let cur=v.current_action();let mark=|on:bool,zh:&'static str,en:&'static str|format!("{}{}",if on {"✓ "} else {""},crate::settings::tr(zh,en));
    let mut out=vec![
        Item::text(mark(cur.is_none(),"无动作","None"),Some("dismiss"),|v:&mut SlidesView,_,cx|v.set_click_action(Pick::None,cx)),
        Item::text(mark(cur==Some(Action::Next),"下一张幻灯片","Next slide"),Some("arrow_right"),|v:&mut SlidesView,_,cx|v.set_click_action(Pick::Next,cx)),
        Item::text(mark(cur==Some(Action::Prev),"上一张幻灯片","Previous slide"),Some("arrow_left"),|v:&mut SlidesView,_,cx|v.set_click_action(Pick::Prev,cx)),
        Item::text(mark(cur==Some(Action::First),"第一张幻灯片","First slide"),Some("arrow_up"),|v:&mut SlidesView,_,cx|v.set_click_action(Pick::First,cx)),
        Item::text(mark(cur==Some(Action::Last),"最后一张幻灯片","Last slide"),Some("arrow_down"),|v:&mut SlidesView,_,cx|v.set_click_action(Pick::Last,cx)),
        Item::text(mark(cur==Some(Action::End),"结束放映","End show"),Some("dismiss"),|v:&mut SlidesView,_,cx|v.set_click_action(Pick::End,cx)),
        Item::text(mark(matches!(cur,Some(Action::Url {..})),"超链接到网址…","Link to a web address…"),Some("link"),|v:&mut SlidesView,w,cx|v.open_action_url(w,cx)),
    ];
    let to=match &cur {Some(Action::Slide {part,..})=>v.pres.slide_of(part),_=>None};
    for i in 0..v.pres.slides.len().min(60) {
        let label=format!("{}{}{}",if to==Some(i) {"✓ "} else {""},crate::settings::tr("跳转到 ","Go to "),slide_label(&v.pres,i));
        out.push(Item::text(label,Some("slide_layout"),move |v:&mut SlidesView,_,cx|v.set_click_action(Pick::Slide(i),cx)));
    }
    out
}
pub(super) fn zoom_items(v:&SlidesView)->Vec<crate::ribbon::Item<SlidesView>> {
    (0..v.pres.slides.len().min(60)).filter(|&i|i!=v.current).map(|i|crate::ribbon::Item::text(slide_label(&v.pres,i),Some("slide_layout"),move |v:&mut SlidesView,w,cx|v.insert_zoom(i,w,cx))).collect()
}
pub(super) fn custom_show_items(v:&SlidesView)->Vec<crate::ribbon::Item<SlidesView>> {
    use crate::ribbon::Item;
    let mut out:Vec<Item<SlidesView>>=v.pres.custom_shows.iter().enumerate().map(|(k,c)|Item::text(crate::localized_format!("放映「{}」","Play “{}”",c.name),Some("play"),move |v:&mut SlidesView,w,cx|v.play_custom_show(k,w,cx))).collect();
    out.push(Item::new("新建自定义放映…","New custom show…",Some("add"),|v:&mut SlidesView,w,cx|v.open_custom_show(None,w,cx)));
    for (k,c) in v.pres.custom_shows.iter().enumerate() {
        out.push(Item::text(crate::localized_format!("编辑「{}」…","Edit “{}”…",c.name),Some("edit"),move |v:&mut SlidesView,w,cx|v.open_custom_show(Some(k),w,cx)));
        out.push(Item::text(crate::localized_format!("删除「{}」","Delete “{}”",c.name),Some("delete"),move |v:&mut SlidesView,_,cx|v.delete_custom_show(k,cx)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::SlidesView;
    use super::Pick;
    use gpui::{Modifiers,TestAppContext,VisualTestContext,point,px};
    use pureoffice_slides::{Presentation,Shape,action::Action};

    fn deck()->Presentation {let mut p=Presentation::new();for i in 0..4 {p.add_slide(Some(i),None);}p.slides[0].shapes=vec![Shape::new(5,"Button","rect",(914400,914400,1828800,914400))];p}

    #[gpui::test]
    fn actions_zooms_and_custom_shows_play_in_the_show(cx:&mut TestAppContext) {
        let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(deck(),None,"Act".into(),window,cx));
        cx.simulate_resize(gpui::size(px(1400.),px(900.)));
        view.update_in(cx,|v,w,cx| {
            v.selected=Some(0);v.set_click_action(Pick::Slide(3),cx);
            assert!(matches!(v.current_action(),Some(Action::Slide {back:false,..})));
            v.set_click_action(Pick::Last,cx);assert_eq!(v.current_action(),Some(Action::Last));
            v.undo(cx);v.selected=Some(0);assert!(matches!(v.current_action(),Some(Action::Slide {..})),"each change undoes");
            // 缩放定位 to slide 3 (index 2).
            v.insert_zoom(2,w,cx);
            let z=v.pres.slides[0].shapes.last().unwrap().clone();
            assert_eq!(z.kind,pureoffice_slides::Kind::Picture);assert!(matches!(&z.action,Some(Action::Slide {back:true,part,..}) if v.pres.slide_of(part)==Some(2)));
            let saved=Presentation::open(&v.pres.clone().save().unwrap()).unwrap();
            assert_eq!(saved.slides[0].shapes.last().unwrap().action.as_ref().map(|a|matches!(a,Action::Slide {back:true,..})),Some(true),"the zoom reads back as a picture with its jump");
            // A custom show: slides 4, 2.
            v.open_custom_show(None,w,cx);
            if let Some(d)=&mut v.ext.actions.shows {d.picked=vec![3,1];}
            v.apply_custom_show(w,cx);assert_eq!(v.pres.custom_show_slides(0),vec![3,1]);
            let back=Presentation::open(&v.pres.clone().save().unwrap()).unwrap();assert_eq!(back.custom_show_slides(0),vec![3,1]);
        });
        // Show: the zoom jumps to slide 3, the next step returns to slide 1.
        view.update_in(cx,|v,w,cx| {
            v.start_show(0,w,cx);
            let z=v.pres.slides[0].shapes.last().unwrap().action.clone().unwrap();assert!(v.run_action(&z,w,cx));assert_eq!(v.show,Some(2));
            v.navigate_show("right",w,cx);assert_eq!(v.show,Some(0),"back to the zoom's slide");
            let a=v.pres.slides[0].shapes[0].action.clone().unwrap();v.run_action(&a,w,cx);assert_eq!(v.show,Some(3),"the button jumps to slide 4");
            v.run_action(&Action::First,w,cx);assert_eq!(v.show,Some(0));
            v.run_action(&Action::End,w,cx);assert_eq!(v.show,None);
            v.play_custom_show(0,w,cx);assert_eq!(v.show,Some(3));
            v.navigate_show("right",w,cx);assert_eq!(v.show,Some(1));
            v.navigate_show("left",w,cx);assert_eq!(v.show,Some(3));
            v.navigate_show("right",w,cx);v.navigate_show("right",w,cx);assert_eq!(v.show,None,"the show ends after its last slide");
            // 循环放映: the custom show starts over; Escape still ends it.
            v.pres.set_loop_show(true);
            v.play_custom_show(0,w,cx);v.navigate_show("right",w,cx);v.navigate_show("right",w,cx);assert_eq!(v.show,Some(3),"a looping show starts over");
            v.navigate_show("right",w,cx);assert_eq!(v.show,Some(1));
            v.navigate_show("escape",w,cx);assert_eq!(v.show,None);
            // So does the whole deck, by an action button as by a key; hidden slides stay out.
            v.pres.slides[0].hidden=true;v.pres.slides[4].hidden=true;
            v.start_show(3,w,cx);v.run_action(&Action::Next,w,cx);assert_eq!(v.show,Some(1),"Next on the last slide starts over");
            v.run_action(&Action::Last,w,cx);assert_eq!(v.show,Some(3));
            v.navigate_show("right",w,cx);assert_eq!(v.show,Some(1));
            v.run_action(&Action::End,w,cx);assert_eq!(v.show,None,"结束放映 still ends it");
            v.play_custom_show(0,w,cx);v.run_action(&Action::Next,w,cx);v.run_action(&Action::Next,w,cx);assert_eq!(v.show,Some(3),"a custom show starts over from its own first slide");
            v.navigate_show("escape",w,cx);
            v.pres.set_loop_show(false);
            v.start_show(3,w,cx);v.run_action(&Action::Next,w,cx);assert_eq!(v.show,None,"without looping the show ends");
            v.pres.slides[0].hidden=false;v.pres.slides[4].hidden=false;
        });
        // A click on the object in the show runs its action.
        view.update_in(cx,|v,w,cx|v.start_show(0,w,cx));
        cx.update(|window,app|window.draw(app).clear());
        let (vp,size)=view.update_in(cx,|v,w,_|(w.viewport_size(),v.pres.size));
        let k=(f32::from(vp.width)/size.0 as f32).min(f32::from(vp.height)/size.1 as f32);
        let ox=(f32::from(vp.width)-size.0 as f32*k)/2.;let oy=(f32::from(vp.height)-size.1 as f32*k)/2.;
        cx.simulate_click(point(px(ox+(914400.+900000.)*k),px(oy+(914400.+400000.)*k)),Modifiers::none());
        view.read_with(cx,|v,_|assert_eq!(v.show,Some(3)));
        let _:&mut VisualTestContext=cx;
    }

    #[gpui::test]
    fn clicks_find_animated_objects_where_they_show(cx:&mut TestAppContext) {
        use pureoffice_slides::{Kind,animation::{Animation,Effect,Trigger}};
        let mut p=deck();
        let mut link=Shape::new(6,"Link","rect",(914400,3657600,1828800,914400));
        link.text=Some(pureoffice_slides::TextBody {scale:1.,paras:vec![pureoffice_slides::Para {def_size:18.,runs:vec![pureoffice_slides::Run {text:"site".into(),link:Some(("rId9".into(),"https://example.com/".into())),..Default::default()}],..Default::default()}],..Default::default()});
        p.slides[0].shapes[0].action=Some(Action::End);p.slides[0].shapes.push(link);
        // Click 1: the button appears and the link with it. Click 2: the button moves right by 0.4 slides and doubles.
        let step=|mut a:Animation,first:bool| {a.duration_ms=0;if !first {a.trigger=Trigger::WithPrevious;}a};
        let mut path=Animation::motion(5,0);path.path=vec![(0.,0.),(0.4,0.)];path.curve=false;
        let mut grow=Animation::new(5,Effect::Grow,false);grow.amount=2.;
        p.slides[0].animations.effects=vec![step(Animation::new(5,Effect::Appear,false),true),step(Animation::new(6,Effect::Appear,false),false),step(path,true),step(grow,false)];
        let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(p,None,"Anim".into(),window,cx));
        cx.simulate_resize(gpui::size(px(1400.),px(900.)));
        view.update_in(cx,|v,w,cx|v.start_show(0,w,cx));
        cx.update(|window,app|window.draw(app).clear());
        let (vp,size)=view.update_in(cx,|v,w,_|(w.viewport_size(),v.pres.size));
        let k=(f32::from(vp.width)/size.0 as f32).min(f32::from(vp.height)/size.1 as f32);
        let (ox,oy)=((f32::from(vp.width)-size.0 as f32*k)/2.,(f32::from(vp.height)-size.1 as f32*k)/2.);
        let at=move |x:f32,y:f32|point(px(ox+x*k),px(oy+y*k));
        let (home,site)=(at(1828800.,1371600.),at(1828800.,4114800.));
        // Neither shows yet: the click goes on to the first build instead of ending the show.
        view.read_with(cx,|v,_| {assert!(v.show_shape_at(0,home,vp).is_none());assert!(v.link_at(0,site,vp).is_none());});
        cx.simulate_click(home,Modifiers::none());
        view.read_with(cx,|v,_| {assert_eq!((v.show,v.animation.build),(Some(0),1));assert_eq!(v.show_shape_at(0,home,vp).map(|s|s.id),Some(5));assert_eq!(v.link_at(0,site,vp).as_deref(),Some("https://example.com/"));});
        view.update_in(cx,|v,w,cx|v.navigate_show("right",w,cx));
        // Moved and grown: its old place is free, the new one (past the old size too) is not.
        let moved=0.4*size.0 as f32;
        view.read_with(cx,|v,_| {
            assert_eq!(v.animation.build,2);assert!(v.show_shape_at(0,at(914400.+100.,1371600.),vp).is_none());
            assert_eq!(v.show_shape_at(0,at(1828800.+moved+1700000.,1371600.+800000.),vp).map(|s|s.id),Some(5));
        });
        cx.simulate_click(at(1828800.+moved,1371600.),Modifiers::none());
        view.read_with(cx,|v,_|assert_eq!(v.show,None,"the button ends the show where it stands"));
        // A turned shape is hit where it is drawn; members of a group follow it.
        view.update_in(cx,|v,w,cx| {
            let mut bar=Shape::new(7,"Bar","rect",(3657600,2743200,1828800,182880));bar.rot=90.;
            let mut g=Shape::new(8,"Group","rect",(3657600,2743200,1828800,182880));g.kind=Kind::Group;g.children=vec![bar];
            v.pres.slides[0].shapes=vec![g];v.pres.slides[0].animations.effects.clear();v.start_show(0,w,cx);
            assert!(v.show_shape_at(0,at(3657600.+100000.,2834640.),vp).is_none());
            assert_eq!(v.show_shape_at(0,at(4572000.,2834640.+800000.),vp).map(|s|s.id),Some(7));
        });
    }

    #[gpui::test]
    fn presenter_view_runs_object_actions(cx:&mut TestAppContext) {
        let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(deck(),None,"Act".into(),window,cx));
        cx.simulate_resize(gpui::size(px(1400.),px(900.)));
        view.update_in(cx,|v,w,cx| {v.selected=Some(0);v.set_click_action(Pick::Slide(2),cx);v.start_show(0,w,cx);v.presenter=true;});
        cx.update(|window,app|window.draw(app).clear());
        // The presenter slide fits the left 68% of the window.
        let (vp,size)=view.update_in(cx,|v,w,_|(w.viewport_size(),v.pres.size));
        let lw=f32::from(vp.width)*0.68;
        let k=(lw/size.0 as f32).min(f32::from(vp.height)/size.1 as f32);
        let ox=(lw-size.0 as f32*k)/2.;let oy=(f32::from(vp.height)-size.1 as f32*k)/2.;
        cx.simulate_click(point(px(ox+(914400.+900000.)*k),px(oy+(914400.+400000.)*k)),Modifiers::none());
        view.read_with(cx,|v,_|assert_eq!(v.show,Some(2),"the button jumps instead of going to the next slide"));
        // Off the button, a click still goes on.
        cx.simulate_click(point(px(ox+10.),px(oy+10.)),Modifiers::none());
        view.read_with(cx,|v,_|assert_eq!(v.show,Some(3)));
    }
}
