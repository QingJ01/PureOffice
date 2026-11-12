use super::SlidesView;
use crate::{fluent,ui,input::{TextField,TextFieldEvent}};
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

pub(super) struct Dialog {base:Gradient,mode:usize,scaled:bool,rotate:bool,fields:[Entity<TextField>;3],initial:[String;3],target:(usize,Vec<usize>,u32),error:Option<String>}

fn values(base:&Gradient,mode:usize,scaled:bool,rotate:bool,text:[&str;3]) -> Result<Gradient,String> {
    let number=|s:&str|s.trim().trim_end_matches('%').parse::<f32>().ok().filter(|v|v.is_finite());
    let mut g=base.clone();g.stops.clear();g.alpha.clear();g.unsupported=false;g.radial=mode!=0;g.path_kind=if mode==2 {"rect"} else {"circle"}.into();g.scaled=scaled;g.rotate_with_shape=rotate;
    for (i,line) in text[0].lines().filter(|l|!l.trim().is_empty()).enumerate() {
        let a=line.split_whitespace().collect::<Vec<_>>();
        let valid=(|| {if a.len()!=3 {return None;}let p=number(a[0])?;let hex=a[1].trim_start_matches('#');if hex.len()!=6 {return None;}let color=u32::from_str_radix(hex,16).ok()?;let alpha=number(a[2])?;if !(0. ..=100.).contains(&p)||!(0. ..=100.).contains(&alpha) {return None;}Some((p/100.,color,alpha/100.))})();
        let Some((p,c,a))=valid else {return Err(format!("第 {} 行：位置% #RRGGBB 不透明度% / Invalid stop",i+1));};g.stops.push((c,p));g.alpha.push(a);
    }
    if !(2..=64).contains(&g.stops.len()) {return Err("请输入 2–64 个色标 / Enter 2–64 stops".into());}
    g.angle=number(text[1]).ok_or("角度必须是数字 / Invalid angle")?.rem_euclid(360.);
    let focus=text[2].split_whitespace().map(number).collect::<Option<Vec<_>>>().filter(|v|v.len()==4&&v.iter().all(|x|(0. ..=100.).contains(x))).ok_or("焦点须为四个 0–100 的边距 / Four inset percentages required")?;
    g.focus=std::array::from_fn(|i|focus[i]/100.);if g.focus[0]+g.focus[2]>1.00001||g.focus[1]+g.focus[3]>1.00001 {return Err("相对边距之和不能超过 100% / Opposing insets must total at most 100%".into());}
    Ok(g)
}

impl SlidesView {
    pub fn edit_gradient(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.gradient_dialog.is_some()||self.shadow_dialog.is_some() {return;}
        self.end_edit(window,cx);if self.editing {return;}self.finish_curve_drag();
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)).filter(|s|s.kind==Kind::Shape) else {return};
        let base=s.fill_grad.clone().unwrap_or_else(||Gradient {stops:vec![(s.fill.unwrap_or(self.last_fill),0.),(0xFFFFFF,1.)],..Default::default()});
        if !base.renderable() {self.note=Some("复杂渐变保留原始数据，暂不支持直接编辑；可先改为纯色再新建渐变 / Complex gradient preserved; replace with solid fill before creating a new gradient".into());cx.notify();return;}
        let target=(self.current,self.group_stack.clone(),s.id);
        let initial=[base.stops.iter().enumerate().map(|(i,(c,p))|format!("{} #{c:06X} {}",p*100.,base.alpha.get(i).copied().unwrap_or(1.)*100.)).collect::<Vec<_>>().join("\n"),base.angle.to_string(),base.focus.iter().map(|v|(v*100.).to_string()).collect::<Vec<_>>().join(" ")];
        let fields=std::array::from_fn(|i|cx.new(|cx| {let mut f=TextField::new("",cx);f.text=initial[i].clone();f.multiline=i==0;f}));
        for f in &fields {self._subs.push(cx.subscribe_in(f,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Submit=>v.apply_gradient(w,cx),TextFieldEvent::Cancel=>v.close_gradient(w,cx),_=>{}}));}
        window.focus(&fields[0].focus_handle(cx));let mode=if !base.radial {0} else if base.path_kind=="rect" {2} else {1};
        self.gradient_dialog=Some(Dialog {mode,scaled:base.scaled,rotate:base.rotate_with_shape,base,fields,initial,target,error:None});cx.notify();
    }
    pub(super) fn close_gradient(&mut self,window:&mut Window,cx:&mut Context<Self>) {self.gradient_dialog=None;window.focus(&self.focus);cx.notify();}
    pub(super) fn gradient_pending(&mut self,cx:&mut Context<Self>) -> bool {
        if let Some(d)=&mut self.shadow_dialog {d.error=Some("请先应用或取消阴影设置 / Apply or cancel shadow settings first".into());cx.notify();return true;}
        if let Some(d)=&mut self.gradient_dialog {d.error=Some("请先应用或取消渐变设置 / Apply or cancel gradient settings first".into());cx.notify();true} else {false}
    }
    fn apply_gradient(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(d)=&self.gradient_dialog else {return};
        if self.current!=d.target.0||self.group_stack!=d.target.1||self.selected.and_then(|i|self.active_shape(i)).is_none_or(|s|s.id!=d.target.2) {if let Some(d)=&mut self.gradient_dialog {d.error=Some("对象已改变，请取消后重新打开 / Selection changed; cancel and reopen".into());}cx.notify();return;}
        let original_mode=if !d.base.radial {0} else if d.base.path_kind=="rect" {2} else {1};
        let unchanged=d.fields.iter().zip(&d.initial).all(|(f,t)|f.read(cx).text==*t)&&d.mode==original_mode&&d.scaled==d.base.scaled&&d.rotate==d.base.rotate_with_shape;
        if unchanged&&self.selected.and_then(|i|self.active_shape(i)).is_some_and(|s|s.fill_grad.is_some()) {self.close_gradient(window,cx);return;}
        let text=d.fields.each_ref().map(|f|f.read(cx).text.as_str());
        match values(&d.base,d.mode,d.scaled,d.rotate,text) {Ok(g)=> {self.close_gradient(window,cx);self.restyle(move |s|s.fill_grad=Some(g.clone()),cx);},Err(e)=> {if let Some(d)=&mut self.gradient_dialog {d.error=Some(e);}cx.notify();}}
    }
    pub(super) fn gradient_dialog_el(&self,cx:&mut Context<Self>) -> AnyElement {
        let Some(d)=&self.gradient_dialog else {return div().into_any_element()};
        let field=|label:&'static str,f:&Entity<TextField>,h:f32|div().flex().flex_col().gap(px(4.)).child(label).child(div().h(px(h)).flex_none().px(px(6.)).border_1().border_color(fluent::stroke()).rounded(px(4.)).child(f.clone()));
        let mut modes=div().flex().gap(px(8.));for (i,label) in ["线性 / Linear","径向 / Radial","矩形 / Rectangular"].into_iter().enumerate() {
            modes=modes.child(div().id(("gradient-mode",i)).p(px(6.)).rounded(px(4.)).border_1().border_color(fluent::stroke()).bg(if d.mode==i {fluent::hover()} else {fluent::surface()}).cursor_pointer().child(label).on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.gradient_dialog {d.mode=i;}cx.notify();})));
        }
        let toggle=|id:&'static str,label:&'static str,on:bool,which:bool|ui::secondary_button(id,label).child(if on {" ☑"} else {" ☐"}).on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.gradient_dialog {if which {d.rotate = !d.rotate;} else {d.scaled = !d.scaled;}}cx.notify();}));
        let body=ui::dialog("gradient-dialog").w(px(520.)).max_h_full().overflow_y_scroll().p(px(16.)).flex().flex_col().gap(px(10.)).text_size(px(12.)).text_color(fluent::text())
            .child(div().text_size(px(18.)).child("渐变设置 / Gradient settings"))
            .child(div().text_color(fluent::text_secondary()).child("应用后修改文稿；取消不改变内容 / Changes apply only when confirmed"))
            .child(modes).child(field("每行：位置% #RRGGBB 不透明度% / Position, RGB, opacity",&d.fields[0],140.))
            .child(field("线性角度（顺时针）/ Linear angle, clockwise",&d.fields[1],28.))
            .child(field("径向焦点边距：左 上 右 下 % / Focus insets L T R B",&d.fields[2],28.))
            .child(div().flex().gap(px(8.)).child(toggle("gradient-scaled","随宽高缩放 / Scale bands",d.scaled,false)).child(toggle("gradient-rotate","随形状旋转 / Rotate with shape",d.rotate,true)))
            .children(d.error.as_ref().map(|e|div().text_color(crate::theme::Theme::danger()).child(e.clone())))
            .child(div().flex().justify_end().gap(px(8.)).child(ui::secondary_button("gradient-cancel","取消 / Cancel").on_click(cx.listener(|v,_,w,cx|v.close_gradient(w,cx)))).child(ui::primary_button("gradient-apply","应用 / Apply").on_click(cx.listener(|v,_,w,cx|v.apply_gradient(w,cx)))));
        div().absolute().inset_0().bg(black().opacity(0.25)).flex().items_center().justify_center().p(px(12.)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).child(body).into_any_element()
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
