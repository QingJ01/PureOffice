use super::SlidesView;
use crate::{fd,fluent,input::{TextField,TextFieldEvent}};
use gpui::prelude::FluentBuilder;
use pureoffice_opc::Family;
use gpui::*;
use pureoffice_slides::{Kind,ShadowSpec,SHADOW_ALIGN,EMU_PER_PT};

/// Fields: color, opacity, blur, distance, angle, scale X / Y, skew X / Y.
pub(super) struct Dialog {base:Option<ShadowSpec>,inner:bool,rotate:bool,align:usize,fields:[Entity<TextField>;9],target:(usize,Vec<usize>,u32),pub error:Option<String>}

impl Dialog {
    /// The fields as the eight texts `values` validates.
    fn texts(&self,cx:&App) -> [String;8] {
        let t=|i:usize|self.fields[i].read(cx).text.trim().to_string();
        [t(0),t(1),t(2),t(3),t(4),format!("{} {}",t(5),t(6)),format!("{} {}",t(7),t(8)),SHADOW_ALIGN[self.align].to_string()]
    }
}
fn values(text:[&str;8],inner:bool,rotate:bool) -> Result<ShadowSpec,String> {
    let num=|s:&str,min:f32,max:f32|s.trim().parse::<f32>().ok().filter(|v|v.is_finite()&&(*v>=min)&&(*v<=max)).ok_or_else(||crate::localized_format!("数值须在 {} 到 {} 之间","Values must be between {} and {}",min,max));
    let color=text[0].trim().trim_start_matches('#');if color.len()!=6 {return Err(crate::settings::tr("颜色须为六位十六进制，如 404040","The color needs six hex digits, such as 404040").into());}
    let color=u32::from_str_radix(color,16).map_err(|_|crate::settings::tr("颜色无效","Invalid color"))?;
    let mut s=ShadowSpec {color,alpha:num(text[1],0.,100.)?/100.,blur:(num(text[2],0.,200.)?*EMU_PER_PT as f32).round() as i64,dist:(num(text[3],0.,2000.)?*EMU_PER_PT as f32).round() as i64,dir:num(text[4],-36000.,36000.)?.rem_euclid(360.),inner,..Default::default()};
    if !inner {
        let pair=|s:&str,min,max| -> Result<[f32;2],String> {let v=s.split_whitespace().map(|s|num(s,min,max)).collect::<Result<Vec<_>,_>>()?;v.try_into().map_err(|_|crate::settings::tr("请分别填写 X 和 Y","Enter both X and Y").into())};
        s.scale=pair(text[5],-400.,400.)?.map(|n|n/100.);s.skew=pair(text[6],-80.,80.)?;s.align=SHADOW_ALIGN.iter().position(|a|*a==text[7].trim()).ok_or(crate::settings::tr("对齐方式无效","Invalid alignment"))? as u8;s.rotate_with_shape=rotate;
    }
    if !s.renderable() {return Err(crate::settings::tr("缩放或斜切会让阴影缩成一条线，请调整","Scale or skew would flatten the shadow to nothing; adjust them").into());}Ok(s)
}

impl SlidesView {
    pub fn edit_shadow(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.shadow_dialog.is_some()||self.gradient_dialog.is_some() {return;}
        self.end_edit(window,cx);if self.editing {return;}self.finish_curve_drag();
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)).filter(|s|s.kind==Kind::Shape) else {return};
        if !pureoffice_slides::shadow::editable(s) {self.note=Some(crate::settings::tr("这个阴影较复杂（预设、多重阴影或效果组合），已原样保留，暂不能直接编辑。","This shadow is complex (a preset, several shadows or an effect graph) and is kept as is; it can't be edited here.").into());cx.notify();return;}
        let base=s.shadow;let sh=base.unwrap_or(ShadowSpec {alpha:0.6,blur:50800,dist:38100,dir:45.,align:4,..Default::default()});let target=(self.current,self.group_stack.clone(),s.id);
        let n=|v:f64|{let r=(v*100.).round()/100.;if r.fract()==0. {format!("{r:.0}")} else {format!("{r}")}};
        let text=[format!("{:06X}",sh.color),n(sh.alpha as f64*100.),n(sh.blur as f64/EMU_PER_PT),n(sh.dist as f64/EMU_PER_PT),n(sh.dir as f64),n(sh.scale[0] as f64*100.),n(sh.scale[1] as f64*100.),n(sh.skew[0] as f64),n(sh.skew[1] as f64)];
        let fields=std::array::from_fn(|i|cx.new(|cx| {let mut f=TextField::new("",cx);f.text=text[i].clone();f}));
        for f in &fields {self._subs.push(cx.subscribe_in(f,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Submit=>v.apply_shadow(w,cx),TextFieldEvent::Cancel=>v.close_shadow(w,cx),TextFieldEvent::Changed=>cx.notify(),_=>{}}));}
        window.focus(&fields[1].focus_handle(cx));self.shadow_dialog=Some(Dialog {base,inner:sh.inner,rotate:sh.rotate_with_shape,align:(sh.align as usize).min(8),fields,target,error:None});cx.notify();
    }
    pub fn remove_shadow(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.end_edit(window,cx);if self.editing {return;}
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)) else {return};
        if pureoffice_slides::shadow::has_effect_dag(s) {self.note=Some(crate::settings::tr("阴影属于一组效果，不能单独移除；已原样保留。","The shadow is part of an effect group and can't be removed on its own; it is kept as is.").into());cx.notify();return;}
        if !pureoffice_slides::shadow::present(s) {return;}
        self.restyle(|s| {s.shadow=None;s.shadow_changed=true;},cx);
    }
    pub(super) fn close_shadow(&mut self,window:&mut Window,cx:&mut Context<Self>) {self.shadow_dialog=None;window.focus(&self.focus);cx.notify();}
    fn apply_shadow(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(d)=&self.shadow_dialog else {return};
        if self.current!=d.target.0||self.group_stack!=d.target.1||self.selected.and_then(|i|self.active_shape(i)).is_none_or(|s|s.id!=d.target.2) {if let Some(d)=&mut self.shadow_dialog {d.error=Some(crate::settings::tr("所选对象已改变，请取消后重新打开","The selection changed; cancel and open again").into());}cx.notify();return;}
        let texts=d.texts(cx);
        match values(texts.each_ref().map(|t|t.as_str()),d.inner,d.rotate) {
            Ok(sh)=> {let unchanged=d.base==Some(sh);self.close_shadow(window,cx);if !unchanged {self.restyle(|s| {s.shadow=Some(sh);s.shadow_changed=true;},cx);}}
            Err(e)=> {if let Some(d)=&mut self.shadow_dialog {d.error=Some(e);}cx.notify();}
        }
    }
    pub(super) fn shadow_dialog_el(&self,cx:&mut Context<Self>) -> AnyElement {
        let Some(d)=&self.shadow_dialog else {return div().into_any_element()};
        let tr=crate::settings::tr;const F:Family=Family::Slides;
        let num=|zh:&'static str,en:&'static str,i:usize,unit:&'static str|div().flex_1().min_w_0().child(fd::field(tr(zh,en),fd::input_unit(&d.fields[i],unit)));
        let mut modes=fd::segments();
        for (i,(zh,en)) in [("外部","Outer"),("内部","Inner")].into_iter().enumerate() {modes=modes.child(fd::segment(("shadow-mode",i),tr(zh,en),d.inner==(i==1),F).on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.shadow_dialog {d.inner=i==1;}cx.notify();})));}
        let current=fd::parse_hex(&d.fields[0].read(cx).text);
        let mut palette=div().w(px(222.)).flex().flex_wrap().gap(px(2.));
        for (i,c) in fd::SWATCHES.iter().copied().enumerate() {
            let f=d.fields[0].clone();
            palette=palette.child(fd::swatch(("shadow-swatch",i),c,current==Some(c),F).on_click(cx.listener(move |_,_,_,cx| {f.update(cx,|t,cx|t.set_text(&format!("{c:06X}"),cx));cx.notify();})));
        }
        let mut body=fd::body()
            .child(fd::field(tr("类型","Type"),div().flex().child(modes)))
            .child(fd::field(tr("颜色","Color"),div().flex().flex_col().gap(px(8.)).child(palette).child(div().flex().items_center().gap(px(4.)).child(div().text_color(fluent::text_secondary()).child("#")).child(fd::input(&d.fields[0]).w(px(88.))))))
            .child(div().flex().gap(px(12.)).child(num("不透明度","Opacity",1,"%")).child(num("模糊","Blur",2,"pt")))
            .child(div().flex().gap(px(12.)).child(num("距离","Distance",3,"pt")).child(num("角度","Angle",4,"°")));
        if !d.inner {
            // 3×3 alignment grid in the order of SHADOW_ALIGN (tl t tr / l ctr r / bl b br).
            let mut grid=div().flex().flex_col().gap(px(2.)).p(px(2.)).rounded(px(4.)).border_1().border_color(fluent::divider());
            for r in 0..3 {
                let mut line=div().flex().gap(px(2.));
                for c in 0..3 {let i=r*3+c;let on=d.align==i;line=line.child(div().id(("shadow-align",i)).size(px(20.)).rounded(px(3.)).cursor_pointer().flex().items_center().justify_center().when(on,|x|x.bg(fluent::accent(F))).when(!on,|x|x.bg(fluent::window_bg()).hover(|s|s.bg(fluent::hover()))).on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.shadow_dialog {d.align=i;}cx.notify();})));}
                grid=grid.child(line);
            }
            body=body.child(fd::section(tr("透视","Perspective")))
                .child(div().flex().gap(px(12.)).child(num("水平缩放","Scale X",5,"%")).child(num("垂直缩放","Scale Y",6,"%")))
                .child(div().flex().gap(px(12.)).child(num("水平斜切","Skew X",7,"°")).child(num("垂直斜切","Skew Y",8,"°")))
                .child(fd::field(tr("对齐","Alignment"),div().flex().child(grid)))
                .child(fd::checkbox("shadow-rotate",tr("随形状旋转","Rotate with shape"),d.rotate,F).on_click(cx.listener(|v,_,_,cx| {if let Some(d)=&mut v.shadow_dialog {d.rotate = !d.rotate;}cx.notify();})));
        } else {body=body.child(fd::hint(tr("内部阴影始终随形状旋转，不使用缩放和斜切。","An inner shadow always rotates with the shape and has no scale or skew.")));}
        body=body.children(d.error.as_ref().map(|e|fd::error(fd::bi(e))));
        let card=fd::card("shadow-dialog").w(px(520.)).max_h_full()
            .child(fd::header(tr("阴影","Shadow"),cx.listener(|v,_,w,cx|v.close_shadow(w,cx))))
            .child(div().id("shadow-body").flex_1().min_h_0().overflow_y_scroll().child(body))
            .child(fd::footer().child(fd::secondary("shadow-cancel",tr("取消","Cancel")).on_click(cx.listener(|v,_,w,cx|v.close_shadow(w,cx)))).child(fd::primary("shadow-apply",tr("应用","Apply"),F).on_click(cx.listener(|v,_,w,cx|v.apply_shadow(w,cx)))));
        div().absolute().inset_0().bg(fd::scrim_color()).flex().items_center().justify_center().p(px(16.)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).child(card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::values;
    #[test]
    fn shadow_editor_validates_transforms_and_inner_schema() {
        let text=["123456","60","4","3","-45","120 80","12 0","ctr"];
        let sh=values(text,false,false).unwrap();assert_eq!(sh.color,0x123456);assert_eq!(sh.scale,[1.2,0.8]);assert_eq!(sh.dir,315.);assert_eq!(sh.blur,50800);assert!(!sh.rotate_with_shape);
        let inner=values(text,true,false).unwrap();assert!(inner.inner&&inner.rotate_with_shape);assert_eq!(inner.scale,[1.,1.]);assert_eq!(inner.skew,[0.,0.]);
        let mut bad=text;bad[5]="0 100";assert!(values(bad,false,false).is_err());bad=text;bad[1]="NaN";assert!(values(bad,false,false).is_err());
    }
}
