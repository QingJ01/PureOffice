//! 视图 › 标尺 / 网格线 / 参考线. Guides are dragged on the slide (off the
//! slide removes one), a click on a ruler adds one there, and moving an
//! object snaps its edges or centre to nearby guides, else to the grid
//! (⌥ while dragging moves freely). Guide, snap and grid changes are
//! saved in `viewProps.xml` and undo like other edits.

use super::SlidesView;
use crate::theme::{c,craft};
use gpui::*;
use pureoffice_slides::guides::Guide;

const EMU_PER_CM:i64=360_000;

#[derive(Default)]
pub(super) struct GuidesUi {pub ruler:bool,pub gridlines:bool,drag:Option<usize>,moved:bool}

/// Where a moved object may snap: guide positions and the grid, in EMU.
pub(super) struct Snap {xs:Vec<i64>,ys:Vec<i64>,grid:Option<i64>,tol:i64}
impl Snap {
    /// The frame origin after snapping its edges or centre (guides first, then the grid).
    pub fn apply(&self,x:i64,y:i64,w:i64,h:i64,free:bool)->(i64,i64) {
        if free {return (x,y);}
        let axis=|v:i64,len:i64,lines:&[i64]| {
            let best=lines.iter().flat_map(|&g|[v,v+len/2,v+len].map(|e|g-e)).filter(|d|d.abs()<=self.tol).min_by_key(|d|d.abs());
            match (best,self.grid) {(Some(d),_)=>v+d,(None,Some(g)) if g>0=>((v as f64/g as f64).round() as i64)*g,_=>v}
        };
        (axis(x,w,&self.xs),axis(y,h,&self.ys))
    }
}

impl SlidesView {
    pub(super) fn snapper(&self)->Snap {
        let v=&self.pres.view;let on=v.show_guides&&!self.master_mode;
        let lines=|horz:bool|if on {v.guides.iter().filter(|g|g.horz==horz).map(|g|g.pos).collect()} else {vec![]};
        Snap {xs:lines(false),ys:lines(true),grid:v.snap_grid.then_some(v.grid),tol:(6./self.scale.max(1e-9)) as i64}
    }

    pub fn toggle_ruler(&mut self,cx:&mut Context<Self>) {self.ext.guides.ruler ^= true;cx.notify();}
    pub fn toggle_gridlines(&mut self,cx:&mut Context<Self>) {self.ext.guides.gridlines ^= true;cx.notify();}
    /// A view setting saved with the presentation: one undo step.
    pub fn edit_view(&mut self,f:impl FnOnce(&mut pureoffice_slides::guides::View),cx:&mut Context<Self>) {
        let mut next=self.pres.view.clone();f(&mut next);next.dirty=true;
        if next.guides==self.pres.view.guides&&(next.show_guides,next.snap_grid,next.grid)==(self.pres.view.show_guides,self.pres.view.snap_grid,self.pres.view.grid) {return;}
        self.checkpoint();self.pres.view=next;self.changed(cx);
    }
    pub fn toggle_guides(&mut self,cx:&mut Context<Self>) {self.edit_view(|v|v.show_guides ^= true,cx);}
    pub fn toggle_snap_grid(&mut self,cx:&mut Context<Self>) {self.edit_view(|v|v.snap_grid ^= true,cx);}
    pub fn set_grid_spacing(&mut self,emu:i64,cx:&mut Context<Self>) {self.edit_view(|v|v.grid=emu,cx);}
    /// 添加参考线 through the slide's centre (or `at`), and shows guides.
    pub fn add_guide(&mut self,horz:bool,at:Option<i64>,cx:&mut Context<Self>) {
        let (w,h)=self.pres.size;let pos=pureoffice_slides::guides::quantize(at.unwrap_or(if horz {h/2} else {w/2}));
        self.edit_view(|v| {v.show_guides=true;v.guides.push(Guide {horz,pos});},cx);
    }
    pub fn clear_guides(&mut self,cx:&mut Context<Self>) {self.edit_view(|v|v.guides.clear(),cx);}

    /// Canvas mouse move while a guide is held (`origin`: the canvas's window position).
    pub(super) fn guide_drag_move(&mut self,pos:Point<Pixels>,origin:Point<Pixels>,cx:&mut Context<Self>)->bool {
        let Some(i)=self.ext.guides.drag else {return false};
        let s=self.scale.max(1e-9);let (w,h)=self.pres.size;
        let Some(g)=self.pres.view.guides.get_mut(i) else {return false};
        let p=if g.horz {(f32::from(pos.y-origin.y)/s) as i64} else {(f32::from(pos.x-origin.x)/s) as i64};
        g.pos=pureoffice_slides::guides::quantize(p.clamp(0,if g.horz {h} else {w}));self.pres.view.dirty=true;self.ext.guides.moved=true;cx.notify();true
    }
    /// Mouse up: a guide let go off the slide is removed.
    pub(super) fn guide_drop(&mut self,pos:Point<Pixels>,origin:Point<Pixels>,cx:&mut Context<Self>)->bool {
        let Some(i)=self.ext.guides.drag.take() else {return false};
        let s=self.scale.max(1e-9);let (w,h)=self.pres.size;
        let (x,y)=(f32::from(pos.x-origin.x)/s,f32::from(pos.y-origin.y)/s);
        let off=x<0.||y<0.||x>w as f32||y>h as f32;
        if off&&i<self.pres.view.guides.len() {self.pres.view.guides.remove(i);self.pres.view.dirty=true;self.ext.guides.moved=true;}
        if std::mem::take(&mut self.ext.guides.moved) {self.changed(cx);} else {self.undo.pop();}
        cx.notify();true
    }
    fn guide_grab(&mut self,i:usize,cx:&mut Context<Self>) {self.checkpoint();self.ext.guides.drag=Some(i);self.ext.guides.moved=false;cx.stop_propagation();cx.notify();}

    /// Gridlines, guides and rulers over the canvas (canvas px; rulers sit in the margin).
    pub(super) fn guide_overlay(&mut self,cx:&mut Context<Self>)->Vec<AnyElement> {
        let s=self.scale;let (sw,sh)=(self.pres.size.0 as f32*s,self.pres.size.1 as f32*s);let mut out=vec![];
        if self.ext.guides.gridlines {
            let g=self.pres.view.grid.max(12_700) as f32*s;let step=g*(8./g).ceil().max(1.);
            let line=c(craft::N400).opacity(0.45);
            let mut x=step;while x<sw {out.push(div().absolute().left(px(x)).top_0().w(px(1.)).h(px(sh)).bg(line).into_any_element());x+=step;}
            let mut y=step;while y<sh {out.push(div().absolute().top(px(y)).left_0().h(px(1.)).w(px(sw)).bg(line).into_any_element());y+=step;}
        }
        if self.pres.view.show_guides&&!self.master_mode {
            let held=self.ext.guides.drag;
            for (i,g) in self.pres.view.guides.iter().enumerate() {
                let at=g.pos as f32*s;let colour=if held==Some(i) {c(craft::B500)} else {c(craft::N600)};
                let band=div().id(("slide-guide",i)).debug_selector(move ||format!("slide-guide-{i}")).absolute().flex();
                let band=if g.horz {band.left_0().w(px(sw)).top(px(at-3.)).h(px(7.)).items_center().cursor(CursorStyle::ResizeUpDown).child(div().w_full().h(px(1.)).bg(colour))}
                    else {band.top_0().h(px(sh)).left(px(at-3.)).w(px(7.)).justify_center().cursor(CursorStyle::ResizeLeftRight).child(div().h_full().w(px(1.)).bg(colour))};
                out.push(band.on_mouse_down(MouseButton::Left,cx.listener(move |v,_,_,cx|v.guide_grab(i,cx))).into_any_element());
            }
        }
        if self.ext.guides.ruler {out.extend(self.rulers(sw,sh,cx));}
        out
    }

    /// Rulers in cm from the slide's centre, above and left of the slide; a click adds a guide.
    fn rulers(&self,sw:f32,sh:f32,cx:&mut Context<Self>)->Vec<AnyElement> {
        let s=self.scale;let cm=EMU_PER_CM as f32*s;let every=[1,2,5,10].into_iter().find(|n|cm*(*n as f32)>=28.).unwrap_or(20);
        let ruler=|horz:bool,len:f32| {
            let mut r=div().id(if horz {"slide-ruler-top"} else {"slide-ruler-left"}).debug_selector(move ||if horz {"slide-ruler-top".into()} else {"slide-ruler-left".into()}).absolute().bg(crate::fluent::surface()).border_1().border_color(crate::fluent::divider()).overflow_hidden().cursor_pointer();
            r=if horz {r.left_0().top(px(-22.)).w(px(sw)).h(px(18.))} else {r.top_0().left(px(-22.)).w(px(18.)).h(px(sh))};
            let mid=len/2.;let n=(mid/cm).floor() as i32;
            for k in -n..=n {
                let at=mid+k as f32*cm;let major=k%every==0;let tick=if major {8.} else {4.};
                let mark=div().absolute().bg(crate::fluent::text_secondary());
                r=r.child(if horz {mark.left(px(at)).bottom_0().w(px(1.)).h(px(tick))} else {mark.top(px(at)).right_0().h(px(1.)).w(px(tick))});
                if major&&k!=0 {let label=div().absolute().text_size(px(9.)).text_color(crate::fluent::text_secondary()).child(k.abs().to_string());r=r.child(if horz {label.left(px(at+2.)).top(px(-1.))} else {label.top(px(at+1.)).left(px(2.))});}
            }
            r
        };
        let top=ruler(true,sw).on_mouse_down(MouseButton::Left,cx.listener(|v,e:&MouseDownEvent,_,cx| {cx.stop_propagation();let x=v.ruler_pos(e.position,true);v.add_guide(false,x,cx);}));
        let left=ruler(false,sh).on_mouse_down(MouseButton::Left,cx.listener(|v,e:&MouseDownEvent,_,cx| {cx.stop_propagation();let y=v.ruler_pos(e.position,false);v.add_guide(true,y,cx);}));
        vec![top.into_any_element(),left.into_any_element()]
    }
    /// A ruler click in slide EMU (the canvas origin is the last one painted).
    fn ruler_pos(&self,pos:Point<Pixels>,horz:bool)->Option<i64> {
        let o=self.ext.canvas_origin.get();let s=self.scale.max(1e-9);
        let p=if horz {(f32::from(pos.x-o.x)/s) as i64} else {(f32::from(pos.y-o.y)/s) as i64};
        Some(p.clamp(0,if horz {self.pres.size.0} else {self.pres.size.1}))
    }
}

#[cfg(test)]
mod tests {
    use super::super::SlidesView;
    use super::Snap;
    use gpui::{Modifiers,TestAppContext,VisualTestContext,point,px};
    use pureoffice_slides::{Presentation,Shape};

    #[test]
    fn moving_snaps_to_guides_before_the_grid() {
        let s=Snap {xs:vec![1000],ys:vec![],grid:Some(100),tol:30};
        assert_eq!(s.apply(980,123,400,50,false),(1000,100),"left edge to the guide; y to the grid");
        assert_eq!(s.apply(780,0,400,50,false).0,800,"the centre snaps too");
        assert_eq!(s.apply(575,0,400,50,false).0,600,"right edge at 975 is out of reach: grid");
        assert_eq!(s.apply(980,123,400,50,true),(980,123),"⌥ moves freely");
        assert_eq!(Snap {xs:vec![],ys:vec![],grid:None,tol:30}.apply(981,7,1,1,false),(981,7));
    }

    #[gpui::test]
    fn guides_are_added_dragged_removed_and_snap_moves(cx:&mut TestAppContext) {
        let mut p=Presentation::new();p.slides[0].shapes=vec![Shape::new(5,"Box","rect",(1_000_000,1_000_000,914_400,914_400))];
        let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(p,None,"Guides".into(),window,cx));
        cx.simulate_resize(gpui::size(px(1400.),px(900.)));
        view.update(cx,|v,cx| {v.add_guide(false,Some(3_000_000),cx);v.toggle_ruler(cx);v.toggle_gridlines(cx);assert!(v.pres.view.show_guides&&v.pres.view.dirty);});
        cx.update(|window,app|window.draw(app).clear());
        // Drag the guide to the right.
        let g=cx.debug_bounds("slide-guide-0").expect("guide");let (s,canvas)=view.read_with(cx,|v,_|(v.scale,v.ext.canvas_origin.get()));
        cx.simulate_mouse_down(g.center(),gpui::MouseButton::Left,Modifiers::none());
        let to=point(canvas.x+px(4_000_000. *s),g.center().y);
        cx.simulate_mouse_move(to,Some(gpui::MouseButton::Left),Modifiers::none());
        cx.simulate_mouse_up(to,gpui::MouseButton::Left,Modifiers::none());
        view.read_with(cx,|v,_|assert!((v.pres.view.guides[0].pos-4_000_000).abs()<20_000,"{}",v.pres.view.guides[0].pos));
        // A click on the top ruler adds a vertical guide there.
        cx.update(|window,app|window.draw(app).clear());
        let top=cx.debug_bounds("slide-ruler-top").expect("ruler");
        cx.simulate_click(point(canvas.x+px(2_000_000. *s),top.center().y),Modifiers::none());
        view.read_with(cx,|v,_|assert_eq!(v.pres.view.guides.len(),2));
        // Moving a shape near a guide snaps its edge onto it; the save keeps the guides.
        view.update(cx,|v,cx| {
            let snap=v.snapper();let (x,_)=snap.apply(3_990_000,1_000_000,914_400,914_400,false);assert_eq!(x,v.pres.view.guides[0].pos);
            let back=Presentation::open(&v.pres.clone().save().unwrap()).unwrap();assert_eq!(back.view.guides,v.pres.view.guides);
            v.undo(cx);assert_eq!(v.pres.view.guides.len(),1,"adding is one undo step");
            v.undo(cx);assert!((v.pres.view.guides[0].pos-3_000_000).abs()<1000,"so is a drag");
        });
        // Dragging off the slide removes the guide.
        cx.update(|window,app|window.draw(app).clear());
        let g=cx.debug_bounds("slide-guide-0").expect("guide");
        cx.simulate_mouse_down(g.center(),gpui::MouseButton::Left,Modifiers::none());
        let out=point(canvas.x-px(10.),g.center().y);
        cx.simulate_mouse_move(point(canvas.x+px(2.),g.center().y),Some(gpui::MouseButton::Left),Modifiers::none());
        cx.simulate_mouse_up(out,gpui::MouseButton::Left,Modifiers::none());
        view.read_with(cx,|v,_|assert!(v.pres.view.guides.is_empty()));
        let _:&mut VisualTestContext=cx;
    }
}
