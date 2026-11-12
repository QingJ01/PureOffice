use super::SlidesView;
use crate::{fd,fluent,input::{TextField,TextFieldEvent}};
use gpui::prelude::FluentBuilder;
use pureoffice_opc::Family;
use gpui::*;
use pureoffice_slides::{Gradient,Kind};
use std::{collections::VecDeque,sync::{Arc,Mutex,OnceLock}};

type ImageCache=VecDeque<(Arc<Vec<u8>>,Arc<RenderImage>,usize)>;
pub(super) fn layer_image(layer:&pureoffice_slides::paint::Layer) -> AnyElement {
    match image(&layer.png) {Some(image)=>img(ImageSource::Render(image)).absolute().left(px(layer.x)).top(px(layer.y)).w(px(layer.w)).h(px(layer.h)).into_any_element(),None=>div().into_any_element()}
}
pub(super) fn image(png:&Arc<Vec<u8>>) -> Option<Arc<RenderImage>> {
    static CACHE:OnceLock<Mutex<ImageCache>>=OnceLock::new();let cache=CACHE.get_or_init(Default::default);
    if let Ok(mut c)=cache.lock()&&let Some(i)=c.iter().position(|(p,_,_)|Arc::ptr_eq(p,png)) {let e=c.remove(i)?;let image=e.1.clone();c.push_back(e);return Some(image);}
    let mut rgba=::image::load_from_memory(png).ok()?.into_rgba8();let size=rgba.len();for p in rgba.pixels_mut() {p.0.swap(0,2);}
    let image=Arc::new(RenderImage::new(vec![::image::Frame::new(rgba)]));
    if let Ok(mut c)=cache.lock() {c.push_back((png.clone(),image.clone(),size));while c.len()>32||c.iter().map(|e|e.2).sum::<usize>()>64_000_000 {c.pop_front();}}
    Some(image)
}

/// One color stop row of the editor: its color (picked from the palette or
/// typed as hex) and position / opacity fields.
pub(super) struct Stop {color:u32,pos:Entity<TextField>,alpha:Entity<TextField>}
pub(super) struct Dialog {base:Gradient,mode:usize,scaled:bool,rotate:bool,stops:Vec<Stop>,sel:usize,hex:Entity<TextField>,angle:Entity<TextField>,focus:[Entity<TextField>;4],initial:[String;3],target:(usize,Vec<usize>,u32),error:Option<String>}

impl Dialog {
    /// The editor as the three texts `values` validates: stop lines, angle,
    /// focus insets.
    fn texts(&self,cx:&App) -> [String;3] {
        let stops=self.stops.iter().map(|s|format!("{} #{:06X} {}",s.pos.read(cx).text.trim().trim_end_matches('%'),s.color,s.alpha.read(cx).text.trim().trim_end_matches('%'))).collect::<Vec<_>>().join("\n");
        [stops,self.angle.read(cx).text.clone(),self.focus.iter().map(|f|f.read(cx).text.trim().to_string()).collect::<Vec<_>>().join(" ")]
    }
}

fn values(base:&Gradient,mode:usize,scaled:bool,rotate:bool,text:[&str;3]) -> Result<Gradient,String> {
    let number=|s:&str|s.trim().trim_end_matches('%').parse::<f32>().ok().filter(|v|v.is_finite());
    let mut g=base.clone();g.stops.clear();g.alpha.clear();g.unsupported=false;g.radial=mode!=0;g.path_kind=if mode==2 {"rect"} else {"circle"}.into();g.scaled=scaled;g.rotate_with_shape=rotate;
    for (i,line) in text[0].lines().filter(|l|!l.trim().is_empty()).enumerate() {
        let a=line.split_whitespace().collect::<Vec<_>>();
        let valid=(|| {if a.len()!=3 {return None;}let p=number(a[0])?;let hex=a[1].trim_start_matches('#');if hex.len()!=6 {return None;}let color=u32::from_str_radix(hex,16).ok()?;let alpha=number(a[2])?;if !(0. ..=100.).contains(&p)||!(0. ..=100.).contains(&alpha) {return None;}Some((p/100.,color,alpha/100.))})();
        let Some((p,c,a))=valid else {return Err(crate::localized_format!("色标 {} 无效：位置和不透明度须为 0–100 的数字","Stop {} is invalid: position and opacity must be numbers from 0 to 100",i+1));};g.stops.push((c,p));g.alpha.push(a);
    }
    if !(2..=64).contains(&g.stops.len()) {return Err(crate::settings::tr("渐变需要 2 到 64 个色标","A gradient needs 2 to 64 stops").into());}
    g.angle=number(text[1]).ok_or(crate::settings::tr("角度须为数字","The angle must be a number"))?.rem_euclid(360.);
    let focus=text[2].split_whitespace().map(number).collect::<Option<Vec<_>>>().filter(|v|v.len()==4&&v.iter().all(|x|(0. ..=100.).contains(x))).ok_or(crate::settings::tr("中心位置须为四个 0–100 的百分比","The center needs four percentages from 0 to 100"))?;
    g.focus=std::array::from_fn(|i|focus[i]/100.);if g.focus[0]+g.focus[2]>1.00001||g.focus[1]+g.focus[3]>1.00001 {return Err(crate::settings::tr("相对两边的距离之和不能超过 100%","Opposite insets can add up to 100% at most").into());}
    Ok(g)
}

impl SlidesView {
    pub fn edit_gradient(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.gradient_dialog.is_some()||self.shadow_dialog.is_some() {return;}
        self.end_edit(window,cx);if self.editing {return;}self.finish_curve_drag();
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)).filter(|s|s.kind==Kind::Shape) else {return};
        let base=s.fill_grad.clone().unwrap_or_else(||Gradient {stops:vec![(s.fill.unwrap_or(self.last_fill),0.),(0xFFFFFF,1.)],..Default::default()});
        if !base.renderable() {self.note=Some(crate::settings::tr("这个渐变较复杂，已原样保留，暂不能直接编辑。可以先改成纯色填充，再新建渐变。","This gradient is complex and is kept as is; it can't be edited here. Switch to a solid fill first, then create a new gradient.").into());cx.notify();return;}
        let target=(self.current,self.group_stack.clone(),s.id);
        let num=|v:f32|{let r=(v*100.).round()/100.;if r.fract()==0. {format!("{r:.0}")} else {format!("{r}")}};
        let stops=base.stops.iter().enumerate().map(|(i,(c,p))|self.gradient_stop(*c,num(p*100.),num(base.alpha.get(i).copied().unwrap_or(1.)*100.),window,cx)).collect::<Vec<_>>();
        let angle=self.gradient_field(num(base.angle),window,cx);
        let focus=std::array::from_fn(|i|self.gradient_field(num(base.focus[i]*100.),window,cx));
        let hex=self.gradient_field(format!("{:06X}",base.stops.first().map(|s|s.0).unwrap_or(0)),window,cx);
        self._subs.push(cx.subscribe_in(&hex,window,|v,f,ev,_,cx|if matches!(ev,TextFieldEvent::Changed)&&let Some(c)=fd::parse_hex(&f.read(cx).text)&&let Some(d)=&mut v.gradient_dialog&&let Some(s)=d.stops.get_mut(d.sel) {s.color=c;cx.notify();}));
        let mode=if !base.radial {0} else if base.path_kind=="rect" {2} else {1};
        let mut d=Dialog {mode,scaled:base.scaled,rotate:base.rotate_with_shape,base,stops,sel:0,hex,angle,focus,initial:Default::default(),target,error:None};
        d.initial=d.texts(cx);
        if let Some(s)=d.stops.first() {window.focus(&s.pos.focus_handle(cx));}
        self.gradient_dialog=Some(d);cx.notify();
    }
    fn gradient_field(&mut self,text:String,window:&mut Window,cx:&mut Context<Self>) -> Entity<TextField> {
        let f=cx.new(|cx| {let mut f=TextField::new("",cx);f.text=text;f});
        self._subs.push(cx.subscribe_in(&f,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Submit=>v.apply_gradient(w,cx),TextFieldEvent::Cancel=>v.close_gradient(w,cx),_=>{}}));
        f
    }
    fn gradient_stop(&mut self,color:u32,pos:String,alpha:String,window:&mut Window,cx:&mut Context<Self>) -> Stop {
        Stop {color,pos:self.gradient_field(pos,window,cx),alpha:self.gradient_field(alpha,window,cx)}
    }
    fn add_gradient_stop(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(d)=&self.gradient_dialog else {return};
        if d.stops.len()>=64 {return;}
        // Halfway between the selected stop and the next one, in its color.
        let at=|s:&Stop|s.pos.read(cx).text.trim().trim_end_matches('%').parse::<f32>().unwrap_or(0.);
        let (cur,next)=(d.stops.get(d.sel).map(at).unwrap_or(0.),d.stops.get(d.sel+1).map(at).unwrap_or(100.));
        let color=d.stops.get(d.sel).map(|s|s.color).unwrap_or(0xFFFFFF);let at_ix=d.sel+1;
        let pos=format!("{}",((cur+next)/2.).round());
        let stop=self.gradient_stop(color,pos,"100".into(),window,cx);
        if let Some(d)=&mut self.gradient_dialog {d.stops.insert(at_ix.min(d.stops.len()),stop);d.sel=at_ix.min(d.stops.len()-1);d.error=None;}
        self.sync_gradient_hex(cx);
    }
    fn sync_gradient_hex(&mut self,cx:&mut Context<Self>) {
        if let Some(d)=&self.gradient_dialog {let c=d.stops.get(d.sel).map(|s|s.color).unwrap_or(0);d.hex.update(cx,|f,cx|f.set_text(&format!("{c:06X}"),cx));}
        cx.notify();
    }
    pub(super) fn close_gradient(&mut self,window:&mut Window,cx:&mut Context<Self>) {self.gradient_dialog=None;window.focus(&self.focus);cx.notify();}
    pub(super) fn gradient_pending(&mut self,cx:&mut Context<Self>) -> bool {
        if let Some(d)=&mut self.shadow_dialog {d.error=Some(crate::settings::tr("请先应用或取消阴影设置","Apply or cancel the shadow settings first").into());cx.notify();return true;}
        if let Some(d)=&mut self.gradient_dialog {d.error=Some(crate::settings::tr("请先应用或取消渐变设置","Apply or cancel the gradient settings first").into());cx.notify();true} else {false}
    }
    fn apply_gradient(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(d)=&self.gradient_dialog else {return};
        if self.current!=d.target.0||self.group_stack!=d.target.1||self.selected.and_then(|i|self.active_shape(i)).is_none_or(|s|s.id!=d.target.2) {if let Some(d)=&mut self.gradient_dialog {d.error=Some(crate::settings::tr("所选对象已改变，请取消后重新打开","The selection changed; cancel and open again").into());}cx.notify();return;}
        let original_mode=if !d.base.radial {0} else if d.base.path_kind=="rect" {2} else {1};
        let texts=d.texts(cx);
        let unchanged=texts==d.initial&&d.mode==original_mode&&d.scaled==d.base.scaled&&d.rotate==d.base.rotate_with_shape;
        if unchanged&&self.selected.and_then(|i|self.active_shape(i)).is_some_and(|s|s.fill_grad.is_some()) {self.close_gradient(window,cx);return;}
        match values(&d.base,d.mode,d.scaled,d.rotate,texts.each_ref().map(|t|t.as_str())) {Ok(g)=> {self.close_gradient(window,cx);self.restyle(move |s|s.fill_grad=Some(g.clone()),cx);},Err(e)=> {if let Some(d)=&mut self.gradient_dialog {d.error=Some(e);}cx.notify();}}
    }
    pub(super) fn gradient_dialog_el(&self,cx:&mut Context<Self>) -> AnyElement {
        let Some(d)=&self.gradient_dialog else {return div().into_any_element()};
        let tr=crate::settings::tr;const F:Family=Family::Slides;
        let mut modes=fd::segments();
        for (i,(zh,en)) in [("线性","Linear"),("径向","Radial"),("矩形","Rectangular")].into_iter().enumerate() {
            modes=modes.child(fd::segment(("gradient-mode",i),tr(zh,en),d.mode==i,F).on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.gradient_dialog {d.mode=i;}cx.notify();})));
        }
        // A preview strip: the stops in order, each band its color.
        let preview=div().h(px(18.)).flex().rounded(px(3.)).overflow_hidden().border_1().border_color(fluent::stroke()).children(d.stops.iter().map(|s|div().flex_1().h_full().bg(rgb(s.color))));
        let many=d.stops.len()>2;
        let rows=d.stops.iter().enumerate().map(|(i,s)| {
            let on=i==d.sel;
            div().id(("gradient-stop",i)).flex().items_center().gap(px(8.)).px(px(6.)).py(px(4.)).rounded(px(4.)).cursor_pointer().when(on,|r|r.bg(fluent::accent_soft(F))).hover(|r|r.bg(fluent::hover()))
                .on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.gradient_dialog {d.sel=i;}v.sync_gradient_hex(cx);}))
                .child(div().size(px(22.)).flex_none().rounded(px(4.)).bg(rgb(s.color)).border_1().border_color(fluent::stroke()))
                .child(div().w(px(56.)).flex_none().text_color(fluent::text_secondary()).child(crate::localized_format!("色标 {}","Stop {}",i+1)))
                .child(div().flex().items_center().gap(px(4.)).child(fd::label(tr("位置","Position"))).child(fd::input_unit(&s.pos,"%").w(px(84.))))
                .child(div().flex().items_center().gap(px(4.)).child(fd::label(tr("不透明度","Opacity"))).child(fd::input_unit(&s.alpha,"%").w(px(84.))))
                .child(div().flex_1())
                .when(many,|r|r.child(fd::icon_button(("gradient-stop-remove",i),"delete","Remove").size(px(28.)).on_click(cx.listener(move |v,_,_,cx| {cx.stop_propagation();if let Some(d)=&mut v.gradient_dialog&&d.stops.len()>2 {d.stops.remove(i);d.sel=d.sel.min(d.stops.len()-1);d.error=None;}v.sync_gradient_hex(cx);}))))
        }).collect::<Vec<_>>();
        let sel_color=d.stops.get(d.sel).map(|s|s.color);
        let mut palette=div().w(px(222.)).flex().flex_wrap().gap(px(2.));
        for (i,c) in fd::SWATCHES.iter().copied().enumerate() {
            palette=palette.child(fd::swatch(("gradient-swatch",i),c,sel_color==Some(c),F).on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.gradient_dialog&&let Some(s)=d.stops.get_mut(d.sel) {s.color=c;}v.sync_gradient_hex(cx);})));
        }
        let mut body=fd::body()
            .child(fd::field(tr("类型","Type"),div().flex().child(modes)))
            .child(fd::field(tr("色标","Color stops"),div().flex().flex_col().gap(px(6.)).child(preview).child(div().flex().flex_col().children(rows)).child(div().flex().child(fd::subtle("gradient-stop-add","add",tr("添加色标","Add stop")).on_click(cx.listener(|v,_,w,cx|v.add_gradient_stop(w,cx)))))))
            .child(fd::field(crate::localized_format!("色标 {} 的颜色","Color of stop {}",d.sel+1),div().flex().flex_col().gap(px(8.)).child(palette).child(div().flex().items_center().gap(px(4.)).child(div().text_color(fluent::text_secondary()).child("#")).child(fd::input(&d.hex).w(px(88.))))));
        if d.mode==0 {body=body.child(fd::field(tr("角度（顺时针）","Angle (clockwise)"),fd::input_unit(&d.angle,"°").w(px(120.))));}
        else {
            let mut row=div().flex().gap(px(8.));
            for (i,(zh,en)) in [("左","Left"),("上","Top"),("右","Right"),("下","Bottom")].into_iter().enumerate() {row=row.child(div().flex_1().min_w_0().child(fd::field(tr(zh,en),fd::input_unit(&d.focus[i],"%"))));}
            body=body.child(fd::field(tr("中心位置（距各边）","Center inset from each edge"),row));
        }
        body=body.child(div().flex().flex_wrap().gap_x(px(20.))
                .child(fd::checkbox("gradient-rotate",tr("随形状旋转","Rotate with shape"),d.rotate,F).on_click(cx.listener(|v,_,_,cx| {if let Some(d)=&mut v.gradient_dialog {d.rotate = !d.rotate;}cx.notify();})))
                .child(fd::checkbox("gradient-scaled",tr("随形状缩放","Scale with shape"),d.scaled,F).on_click(cx.listener(|v,_,_,cx| {if let Some(d)=&mut v.gradient_dialog {d.scaled = !d.scaled;}cx.notify();}))))
            .children(d.error.as_ref().map(|e|fd::error(fd::bi(e))));
        let card=fd::card("gradient-dialog").w(px(560.)).max_h_full()
            .child(fd::header(tr("渐变填充","Gradient fill"),cx.listener(|v,_,w,cx|v.close_gradient(w,cx))))
            .child(div().id("gradient-body").flex_1().min_h_0().overflow_y_scroll().child(body))
            .child(fd::footer().child(fd::secondary("gradient-cancel",tr("取消","Cancel")).on_click(cx.listener(|v,_,w,cx|v.close_gradient(w,cx)))).child(fd::primary("gradient-apply",tr("应用","Apply"),F).on_click(cx.listener(|v,_,w,cx|v.apply_gradient(w,cx)))));
        div().absolute().inset_0().bg(fd::scrim_color()).flex().items_center().justify_center().p(px(16.)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).child(card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::values;
    use pureoffice_slides::Gradient;
    #[test]
    fn gradient_editor_validates_and_preserves_every_stop() {
        let g=values(&Gradient::default(),2,false,false,["0 #FF0000 100\n40 #00FF00 60\n100 #0000FF 0","-45","20 30 80 70"]).unwrap();
        assert_eq!(g.stops.len(),3);assert_eq!(g.alpha,vec![1.,0.6,0.]);assert_eq!(g.angle,315.);assert!(g.radial);assert_eq!(g.path_kind,"rect");assert!(!g.rotate_with_shape);
        assert!(values(&g,0,true,true,["0 bad 100\n100 #FFFFFF 100","0","50 50 50 50"]).is_err());
        assert!(values(&g,0,true,true,["0 #FF0000 100\n100 #FFFFFF NaN","0","50 50 50 50"]).is_err());
    }
}
