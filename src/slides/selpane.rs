//! 选择窗格: the objects of the slide (or the opened group), top of the
//! stack first. Click selects, double-click renames, the eye hides or shows,
//! and dragging a row changes the stacking order. Each change is one undo step.

use super::SlidesView;
use crate::{fluent,input::{TextField,TextFieldEvent}};
use gpui::prelude::FluentBuilder;
use gpui::*;
use pureoffice_slides::Kind;

#[derive(Default)]
pub(super) struct SelPane {pub show:bool,
    /// The object being renamed, by id: its row may move meanwhile.
    renaming:Option<(u32,Entity<TextField>)>}

/// The row being dragged (its shape index) and the ghost drawn under the pointer.
#[derive(Clone)]
pub(super) struct Row(pub usize,SharedString);
impl Render for Row {
    fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement {
        div().px(px(10.)).py(px(4.)).rounded(px(4.)).bg(fluent::surface()).border_1().border_color(fluent::stroke()).shadow(crate::theme::shadow_menu()).text_size(px(13.)).child(self.1.clone())
    }
}

pub(super) fn default_name(s:&pureoffice_slides::Shape)->String {
    if !s.name.trim().is_empty() {return s.name.clone();}
    let (zh,en)=match s.kind {Kind::Picture=>("图片","Picture"),Kind::Table=>("表格","Table"),Kind::Chart=>("图表","Chart"),Kind::Group=>("组合","Group"),Kind::SmartArt=>("图示","Diagram"),_=>("形状","Shape")};
    format!("{} {}",crate::settings::tr(zh,en),s.id)
}

impl SlidesView {
    pub fn toggle_selpane(&mut self,cx:&mut Context<Self>) {self.ext.selpane.show ^= true;self.ext.selpane.renaming=None;cx.notify();}
    pub fn selpane_on(&self)->bool {self.ext.selpane.show}

    /// Picks the object of row `i` (⌘: adds or drops it). Hidden objects can't be picked.
    pub fn selpane_pick(&mut self,i:usize,add:bool,window:&mut Window,cx:&mut Context<Self>) {
        if self.active_shape(i).is_none_or(|s|s.hidden) {return;}
        self.end_edit(window,cx);if self.editing {return;}
        if add&&let Some(s)=self.selected&&s!=i {if !self.extra_sel.remove(&i) {self.extra_sel.insert(i);}}
        else {self.selected=Some(i);self.extra_sel.clear();}
        window.focus(&self.focus);cx.notify();
    }

    /// 隐藏 / 显示 one object; hiding drops it from the selection.
    pub fn set_shape_hidden(&mut self,i:usize,hidden:bool,window:&mut Window,cx:&mut Context<Self>) {
        if self.active_shape(i).is_none_or(|s|s.hidden==hidden) {return;}
        self.end_edit(window,cx);if self.editing {return;}
        self.checkpoint();
        if let Some(s)=self.active_shape_mut(i) {s.hidden=hidden;s.dirty=true;}
        if hidden {if self.selected==Some(i) {self.selected=None;}self.extra_sel.remove(&i);}
        self.changed(cx);
    }
    /// 全部显示 / 全部隐藏.
    pub fn set_all_hidden(&mut self,hidden:bool,window:&mut Window,cx:&mut Context<Self>) {
        if self.active_shapes().iter().all(|s|s.hidden==hidden) {return;}
        self.end_edit(window,cx);if self.editing {return;}
        self.checkpoint();
        if let Some(v)=self.active_vec_mut() {for s in v.iter_mut().filter(|s|s.hidden!=hidden) {s.hidden=hidden;s.dirty=true;}}
        if hidden {self.selected=None;self.extra_sel.clear();}
        self.changed(cx);
    }

    pub fn rename_shape(&mut self,i:usize,name:&str,cx:&mut Context<Self>) {
        let name=name.trim();if name.is_empty()||self.active_shape(i).is_none_or(|s|s.name==name) {return;}
        self.checkpoint();
        if let Some(s)=self.active_shape_mut(i) {s.name=name.into();s.dirty=true;}
        self.changed(cx);
    }

    /// Drag in the pane: the object at stack index `from` goes to `to` (0 = bottom).
    pub fn move_shape_to(&mut self,from:usize,to:usize,window:&mut Window,cx:&mut Context<Self>) {
        let n=self.active_shapes().len();if from>=n||to>=n||from==to {return;}
        // A cell being edited is known by its table's place: it is written first.
        self.end_edit(window,cx);if self.editing {return;}
        if !self.restack(|v| {let s=v.remove(from);v.insert(to,s);},cx) {return;}
        self.clear_curve_mode();
        // Indices of the other selected objects shift with the move.
        let map=|i:usize|if i==from {to} else if from<to&&i>from&&i<=to {i-1} else if to<from&&i>=to&&i<from {i+1} else {i};
        self.selected=self.selected.map(map);self.extra_sel=self.extra_sel.iter().map(|&i|map(i)).collect();
        self.changed(cx);
    }

    fn start_rename(&mut self,i:usize,window:&mut Window,cx:&mut Context<Self>) {
        let Some(s)=self.active_shape(i) else {return};let (id,name)=(s.id,default_name(s));
        let f=cx.new(|cx| {let mut f=TextField::new("",cx);f.text=name;f});
        self._subs.push(cx.subscribe_in(&f,window,move |v,f,ev,w,cx|match ev {
            TextFieldEvent::Submit=> {let t=f.read(cx).text.clone();v.ext.selpane.renaming=None;if let Some(i)=v.active_shapes().iter().position(|s|s.id==id) {v.rename_shape(i,&t,cx);}w.focus(&v.focus);cx.notify();}
            TextFieldEvent::Cancel=> {v.ext.selpane.renaming=None;w.focus(&v.focus);cx.notify();}
            _=>{}
        }));
        window.focus(&f.focus_handle(cx));self.ext.selpane.renaming=Some((id,f));cx.notify();
    }
    pub(super) fn selpane_focused(&self,window:&Window,cx:&App)->bool {self.ext.selpane.renaming.as_ref().is_some_and(|(_,f)|f.read(cx).is_focused(window))}

    pub(super) fn selpane_el(&mut self,cx:&mut Context<Self>)->AnyElement {
        let tr=crate::settings::tr;let accent=fluent::accent(pureoffice_opc::Family::Slides);
        let shapes:Vec<(usize,u32,String,bool,Kind,usize)>=self.active_shapes().iter().enumerate().rev().map(|(i,s)|(i,s.id,default_name(s),s.hidden,s.kind.clone(),s.children.len())).collect();
        let button=|id:&'static str,label:&'static str,icon:&'static str|div().id(id).h(px(26.)).px(px(8.)).flex().items_center().gap(px(4.)).rounded(px(4.)).cursor_pointer().text_size(px(12.)).hover(|s|s.bg(fluent::hover())).child(fluent::icon(icon,14.,fluent::text_secondary())).child(label);
        let mut list=div().id("slide-selpane-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().py(px(4.));
        if shapes.is_empty() {list=list.child(div().p(px(12.)).text_size(px(12.)).text_color(fluent::text_secondary()).child(tr("此幻灯片上没有对象。","There are no objects on this slide.")));}
        for (i,id,name,hidden,kind,kids) in shapes {
            let on=self.selected==Some(i)||self.extra_sel.contains(&i);
            let label:AnyElement=match &self.ext.selpane.renaming {
                Some((r,f)) if *r==id=>div().flex_1().min_w_0().h(px(24.)).px(px(4.)).border_1().border_color(accent).rounded(px(3.)).bg(fluent::surface()).child(f.clone()).into_any_element(),
                _=>div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().when(hidden,|d|d.text_color(fluent::text_secondary()).line_through())
                    .child(if kind==Kind::Group {format!("{name}{}",crate::localized_format!("（{} 项）"," ({} items)",kids))} else {name.clone()}).into_any_element(),
            };
            let row=div().id(("slide-selpane-row",i)).debug_selector(move ||format!("slide-selpane-row-{i}")).h(px(30.)).mx(px(4.)).px(px(8.)).flex().items_center().gap(px(6.)).rounded(px(4.)).text_size(px(13.)).cursor_pointer()
                .when(on,|d|d.bg(fluent::checked())).when(!on,|d|d.hover(|s|s.bg(fluent::hover())))
                .child(label)
                .child(div().id(("slide-selpane-eye",i)).debug_selector(move ||format!("slide-selpane-eye-{i}")).size(px(24.)).flex().items_center().justify_center().rounded(px(4.)).hover(|s|s.bg(fluent::hover()))
                    .child(div().when(hidden,|d|d.opacity(0.35)).child(fluent::icon("eye",16.,fluent::text())))
                    .on_click(cx.listener(move |v,_,w,cx| {cx.stop_propagation();v.set_shape_hidden(i,!hidden,w,cx);})))
                .on_click(cx.listener(move |v,e:&ClickEvent,w,cx| {if e.click_count()>=2 {v.start_rename(i,w,cx);} else {v.selpane_pick(i,e.modifiers().platform,w,cx);}}))
                .on_drag(Row(i,name.clone().into()),|row,_,_,cx|cx.new(|_|row.clone()))
                .drag_over::<Row>(move |s,_,_,_|s.border_t_2().border_color(accent))
                .on_drop(cx.listener(move |v,r:&Row,w,cx|v.move_shape_to(r.0,i,w,cx)));
            list=list.child(row);
        }
        div().id("slide-selpane").debug_selector(||"slide-selpane".into()).w(px(260.)).flex_none().h_full().flex().flex_col().bg(fluent::surface()).border_l_1().border_color(fluent::divider())
            .child(div().h(px(40.)).px(px(12.)).flex().items_center().justify_between().border_b_1().border_color(fluent::divider())
                .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(tr("选择","Selection")))
                .child(div().id("slide-selpane-close").size(px(24.)).flex().items_center().justify_center().rounded(px(4.)).cursor_pointer().hover(|s|s.bg(fluent::hover())).child(fluent::icon("dismiss",14.,fluent::text_secondary())).on_click(cx.listener(|v,_,_,cx|v.toggle_selpane(cx)))))
            .child(div().px(px(6.)).py(px(4.)).flex().flex_wrap().gap(px(2.)).border_b_1().border_color(fluent::divider())
                .child(button("slide-selpane-show-all",tr("全部显示","Show all"),"eye").on_click(cx.listener(|v,_,w,cx|v.set_all_hidden(false,w,cx))))
                .child(button("slide-selpane-hide-all",tr("全部隐藏","Hide all"),"dismiss").on_click(cx.listener(|v,_,w,cx|v.set_all_hidden(true,w,cx))))
                .child(button("slide-selpane-up",tr("上移一层","Bring forward"),"arrow_up").on_click(cx.listener(|v,_,w,cx|v.arrange("forward",w,cx))))
                .child(button("slide-selpane-down",tr("下移一层","Send backward"),"arrow_down").on_click(cx.listener(|v,_,w,cx|v.arrange("backward",w,cx)))))
            .child(list)
            .child(div().px(px(12.)).py(px(6.)).text_size(px(11.)).text_color(fluent::text_secondary()).child(tr("双击重命名，拖动调整叠放次序。","Double-click to rename; drag to reorder.")))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::SlidesView;
    use gpui::{Modifiers,TestAppContext,VisualTestContext};
    use pureoffice_slides::{Presentation,Shape};

    /// A deck as read from a file: a group whose children have coordinates of
    /// their own, one of them a group too, and other things in its XML.
    fn grouped()->Presentation {
        use pureoffice_slides::Kind;
        let shape=|id:u32,name:&str,x:i64|Shape::new(id,name,"rect",(x,2000,1000,1000));
        let mut inner=Shape::new(30,"Inner","rect",(7000,2000,3000,1000));inner.kind=Kind::Group;inner.children=vec![shape(31,"I1",7000),shape(32,"I2",8000),shape(33,"I3",9000)];
        let mut group=Shape::new(20,"Outer","rect",(1000,2000,9000,1000));group.kind=Kind::Group;group.children=vec![shape(21,"A",1000),shape(22,"B",3000),shape(23,"C",5000),inner];
        let mut p=Presentation::new();p.slides[0].shapes=vec![shape(10,"Below",0),group];p.slides[0].dirty=true;
        let mut pkg=pureoffice_opc::Package::read(&p.save().unwrap()).unwrap();let part=p.slides[0].part.clone();
        let xml=pkg.text(&part).unwrap().replace(r#"<a:chOff x="1000" y="2000"/><a:chExt cx="9000" cy="1000"/>"#,r#"<a:chOff x="0" y="0"/><a:chExt cx="18000" cy="4000"/>"#);
        let end=xml.rfind("</p:grpSp>").unwrap();let xml=format!("{}<!--kept--><p:extLst><p:ext uri=\"{{X}}\"/></p:extLst>{}",&xml[..end],&xml[end..]);
        assert!(xml.contains("cx=\"18000\""));pkg.put(&part,xml,None);
        Presentation::open(&pkg.write()).unwrap()
    }
    type Row=(u32,i64,i64,i64);
    fn rows(shapes:&[Shape])->Vec<(Row,Vec<Row>)> {let row=|s:&Shape|(s.id,s.x,s.w,s.h);shapes.iter().map(|s|(row(s),s.children.iter().map(row).collect())).collect()}

    /// 组合 from a file: its children in another order, fewer, grouped and
    /// ungrouped, saved and read back as they were on screen.
    #[gpui::test]
    fn changes_inside_a_group_from_a_file_are_saved(cx:&mut TestAppContext) {
        let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(grouped(),None,"Group".into(),window,cx));
        view.update_in(cx,|v,w,cx| {
            let ids=|v:&SlidesView|v.active_shapes().iter().map(|s|s.id).collect::<Vec<_>>();
            // Each step on screen is what a saved copy has, and undo takes it back.
            let same=|v:&SlidesView,what:&str| {
                let mut p=v.pres.clone();let bytes=p.save().unwrap_or_else(|e|panic!("{what}: {e}"));let back=Presentation::open(&bytes).unwrap();
                assert_eq!(rows(&back.slides[0].shapes),rows(&v.pres.slides[0].shapes),"{what}");
                let at=v.pres.slides[0].shapes[1].children.iter().position(|s|s.id==30);
                if let Some(i)=at {assert_eq!(rows(&back.slides[0].shapes[1].children)[i],rows(&v.pres.slides[0].shapes[1].children)[i],"{what}");}
                let xml=p.pkg.text(&p.slides[0].part).unwrap();assert!(xml.contains("<!--kept--><p:extLst>"),"{what}: {xml}");
                // Saving again keeps it.
                p.slides[0].shapes[0].x+=1;p.slides[0].shapes[0].dirty=true;p.slides[0].dirty=true;
                assert_eq!(rows(&Presentation::open(&p.save().unwrap()).unwrap().slides[0].shapes)[1],rows(&v.pres.slides[0].shapes)[1],"{what}, saved twice");
            };
            let start=rows(&v.pres.slides[0].shapes);
            v.group_stack=vec![1];v.selected=Some(0);
            v.move_shape_to(0,2,w,cx);assert_eq!((ids(v),v.selected),(vec![22,23,21,30],Some(2)));same(v,"dragged");
            v.arrange("front",w,cx);assert_eq!((ids(v),v.selected),(vec![22,23,30,21],Some(3)));same(v,"to the front");
            v.selected=Some(0);v.delete_shape(cx);assert_eq!(ids(v),vec![23,30,21]);same(v,"deleted");
            // In the group inside it.
            v.group_stack=vec![1,1];v.selected=Some(2);v.arrange("back",w,cx);assert_eq!(ids(v),vec![33,31,32]);same(v,"in the inner group");
            v.group_stack=vec![1];v.selected=Some(0);v.extra_sel=[2].into();v.group_selected(cx);
            assert_eq!(ids(v).len(),2);assert_eq!(v.active_shapes()[0].children.iter().map(|s|s.id).collect::<Vec<_>>(),vec![23,21]);same(v,"grouped");
            v.selected=Some(1);v.extra_sel.clear();v.ungroup_selected(cx);assert_eq!(ids(v)[1..],[33,31,32]);same(v,"ungrouped");
            for _ in 0..6 {v.undo(cx);}
            assert_eq!(rows(&v.pres.slides[0].shapes),start);assert!(v.undo.is_empty());
        });
    }

    /// A group the file has something of that can't be kept: said so, unchanged.
    #[gpui::test]
    fn a_group_that_cant_be_kept_refuses_a_new_order(cx:&mut TestAppContext) {
        let mut p=grouped();let part=p.slides[0].part.clone();
        let xml=p.pkg.text(&part).unwrap().replacen(r#" id="22""#,r#" id="21""#,1);p.pkg.put(&part,xml,None);
        let p=Presentation::open(&p.pkg.write()).unwrap();
        let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(p,None,"Group".into(),window,cx));
        view.update_in(cx,|v,w,cx| {
            let before=rows(&v.pres.slides[0].shapes);v.group_stack=vec![1];v.selected=Some(0);
            v.move_shape_to(0,2,w,cx);v.arrange("front",w,cx);v.delete_shape(cx);
            assert_eq!((rows(&v.pres.slides[0].shapes),v.selected,v.undo.len()),(before,Some(0),0));
            assert!(v.note.as_ref().is_some_and(|n|n.contains("没有改动")||n.contains("nothing was changed")),"{:?}",v.note);
            assert!(v.pres.clone().save().is_ok());
        });
    }

    /// A cell being edited is written to its own table before the order changes.
    #[gpui::test]
    fn a_cell_draft_stays_with_its_table_when_the_order_changes(cx:&mut TestAppContext) {
        for arrange in [false,true] {
            let mut p=Presentation::new();
            p.slides[0].shapes=vec![Shape::new_table(5,(0,0,1828800,914400),2,2,0x4472C4),Shape::new_table(6,(0,1828800,1828800,914400),2,2,0x4472C4)];
            let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(p,None,"Cells".into(),window,cx));
            view.update_in(cx,|v,w,cx| {
                v.begin_table_cell(0,0,0,w,cx);v.field.update(cx,|f,cx|f.set_text("草稿",cx));
                if arrange {v.arrange("forward",w,cx);} else {v.move_shape_to(0,1,w,cx);}
                v.end_edit(w,cx);
                let cells=v.pres.slides[0].shapes.iter().map(|s|(s.id,s.table[0][0].plain())).collect::<Vec<_>>();
                assert_eq!(cells,vec![(6,String::new()),(5,"草稿".into())]);assert_eq!((v.selected,v.editing),(Some(1),false));
                v.undo(cx);v.undo(cx);
                assert_eq!(v.pres.slides[0].shapes.iter().map(|s|(s.id,s.table[0][0].plain())).collect::<Vec<_>>(),vec![(5,String::new()),(6,String::new())]);
            });
        }
    }

    #[gpui::test]
    fn selection_pane_selects_renames_hides_and_reorders(cx:&mut TestAppContext) {
        let mut p=Presentation::new();
        p.slides[0].shapes=vec![Shape::new(5,"Back","rect",(0,0,914400,914400)),Shape::new(6,"Middle","ellipse",(0,0,914400,914400)),Shape::new(7,"Front","rect",(0,0,914400,914400))];
        let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(p,None,"Pane".into(),window,cx));
        cx.simulate_resize(gpui::size(gpui::px(1400.),gpui::px(900.)));
        view.update(cx,|v,cx|v.toggle_selpane(cx));
        cx.update(|window,app|window.draw(app).clear());
        // The top of the stack is the first row; clicking it selects the object.
        let front=cx.debug_bounds("slide-selpane-row-2").expect("row");let back=cx.debug_bounds("slide-selpane-row-0").expect("row");
        assert!(front.origin.y<back.origin.y,"top of the stack first");
        cx.simulate_click(front.center(),Modifiers::none());
        view.read_with(cx,|v,_|assert_eq!(v.selected,Some(2)));
        cx.simulate_click(back.center(),Modifiers::command());
        view.read_with(cx,|v,_|assert!(v.extra_sel.contains(&0)));
        // The eye hides; a hidden object leaves the selection and can't be clicked on the slide.
        let eye=cx.debug_bounds("slide-selpane-eye-2").expect("eye");cx.simulate_click(eye.center(),Modifiers::none());
        view.update_in(cx,|v,w,cx| {
            assert!(v.pres.slides[0].shapes[2].hidden);assert_eq!(v.selected,None);
            v.selpane_pick(2,false,w,cx);assert_eq!(v.selected,None,"hidden objects can't be picked");
            v.rename_shape(1,"  圆形  ",cx);assert_eq!(v.pres.slides[0].shapes[1].name,"圆形");
            v.selected=Some(0);v.extra_sel.clear();
            v.move_shape_to(0,2,w,cx);
            assert_eq!(v.pres.slides[0].shapes.iter().map(|s|s.id).collect::<Vec<_>>(),vec![6,7,5]);assert_eq!(v.selected,Some(2),"the selection follows the object");
            let saved=Presentation::open(&v.pres.clone().save().unwrap()).unwrap();
            assert_eq!(saved.slides[0].shapes.iter().map(|s|(s.id,s.name.as_str(),s.hidden)).collect::<Vec<_>>(),vec![(6,"圆形",false),(7,"Front",true),(5,"Back",false)]);
            v.undo(cx);assert_eq!(v.pres.slides[0].shapes.iter().map(|s|s.id).collect::<Vec<_>>(),vec![5,6,7]);
            v.undo(cx);assert_eq!(v.pres.slides[0].shapes[1].name,"Middle");
            v.undo(cx);assert!(!v.pres.slides[0].shapes[2].hidden);
            v.set_all_hidden(true,w,cx);assert!(v.pres.slides[0].shapes.iter().all(|s|s.hidden));
            v.undo(cx);assert!(v.pres.slides[0].shapes.iter().all(|s|!s.hidden));
        });
        // Double-click starts renaming in place.
        cx.update(|window,app|window.draw(app).clear());
        let row=cx.debug_bounds("slide-selpane-row-1").expect("row");
        cx.simulate_event(gpui::MouseDownEvent {position:row.center(),button:gpui::MouseButton::Left,modifiers:Modifiers::none(),click_count:2,first_mouse:false});
        cx.simulate_event(gpui::MouseUpEvent {position:row.center(),button:gpui::MouseButton::Left,modifiers:Modifiers::none(),click_count:2});
        view.read_with(cx,|v,_|assert!(v.ext.selpane.renaming.as_ref().is_some_and(|r|r.0==6)));
        let _:&mut VisualTestContext=cx;
    }
}
