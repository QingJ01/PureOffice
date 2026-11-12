use super::SlidesView;
use crate::{fluent,ui,input::{TextField,TextFieldEvent}};
use gpui::*;
use pureoffice_slides::{Kind,ShadowSpec,SHADOW_ALIGN,EMU_PER_PT};

pub(super) struct Dialog {base:Option<ShadowSpec>,inner:bool,rotate:bool,fields:[Entity<TextField>;8],target:(usize,Vec<usize>,u32),pub error:Option<String>}
fn values(text:[&str;8],inner:bool,rotate:bool) -> Result<ShadowSpec,String> {
    let num=|s:&str,min:f32,max:f32|s.trim().parse::<f32>().ok().filter(|v|v.is_finite()&&(*v>=min)&&(*v<=max)).ok_or_else(||format!("数字必须在 {min}–{max} 范围内 / Value out of range"));
    let color=text[0].trim().trim_start_matches('#');if color.len()!=6 {return Err("颜色须为六位 RGB / Six-digit RGB required".into());}
    let color=u32::from_str_radix(color,16).map_err(|_|"颜色无效 / Invalid RGB")?;
    let mut s=ShadowSpec {color,alpha:num(text[1],0.,100.)?/100.,blur:(num(text[2],0.,200.)?*EMU_PER_PT as f32).round() as i64,dist:(num(text[3],0.,2000.)?*EMU_PER_PT as f32).round() as i64,dir:num(text[4],-36000.,36000.)?.rem_euclid(360.),inner,..Default::default()};
    if !inner {
        let pair=|s:&str,min,max| -> Result<[f32;2],String> {let v=s.split_whitespace().map(|s|num(s,min,max)).collect::<Result<Vec<_>,_>>()?;v.try_into().map_err(|_|"请输入 X Y 两个数字 / Enter two values X Y".into())};
        s.scale=pair(text[5],-400.,400.)?.map(|n|n/100.);s.skew=pair(text[6],-80.,80.)?;s.align=SHADOW_ALIGN.iter().position(|a|*a==text[7].trim()).ok_or("对齐须为 tl t tr l ctr r bl b br / Invalid alignment")? as u8;s.rotate_with_shape=rotate;
    }
    if !s.renderable() {return Err("阴影变换不能折叠为零面积 / Shadow transform must have nonzero area".into());}Ok(s)
}

impl SlidesView {
    pub fn edit_shadow(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.shadow_dialog.is_some()||self.gradient_dialog.is_some() {return;}
        self.end_edit(window,cx);if self.editing {return;}self.finish_curve_drag();
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)).filter(|s|s.kind==Kind::Shape) else {return};
        if !pureoffice_slides::shadow::editable(s) {self.note=Some("复杂阴影保持原始数据；预设／多阴影可先移除再新建，效果图暂不可编辑 / Complex shadows preserved; effect graphs cannot be edited".into());cx.notify();return;}
        let base=s.shadow;let sh=base.unwrap_or(ShadowSpec {alpha:0.6,blur:50800,dist:38100,dir:45.,align:4,..Default::default()});let target=(self.current,self.group_stack.clone(),s.id);
        let text=[format!("{:06X}",sh.color),(sh.alpha*100.).to_string(),(sh.blur as f64/EMU_PER_PT).to_string(),(sh.dist as f64/EMU_PER_PT).to_string(),sh.dir.to_string(),format!("{} {}",sh.scale[0]*100.,sh.scale[1]*100.),format!("{} {}",sh.skew[0],sh.skew[1]),SHADOW_ALIGN[sh.align as usize].to_string()];
        let fields=std::array::from_fn(|i|cx.new(|cx| {let mut f=TextField::new("",cx);f.text=text[i].clone();f}));
        for f in &fields {self._subs.push(cx.subscribe_in(f,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Submit=>v.apply_shadow(w,cx),TextFieldEvent::Cancel=>v.close_shadow(w,cx),_=>{}}));}
        window.focus(&fields[0].focus_handle(cx));self.shadow_dialog=Some(Dialog {base,inner:sh.inner,rotate:sh.rotate_with_shape,fields,target,error:None});cx.notify();
    }
    pub fn remove_shadow(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.end_edit(window,cx);if self.editing {return;}
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)) else {return};
        if pureoffice_slides::shadow::has_effect_dag(s) {self.note=Some("不能单独移除效果图中的阴影；原始效果保留 / Effect graph preserved".into());cx.notify();return;}
        if !pureoffice_slides::shadow::present(s) {return;}
        self.restyle(|s| {s.shadow=None;s.shadow_changed=true;},cx);
    }
    pub(super) fn close_shadow(&mut self,window:&mut Window,cx:&mut Context<Self>) {self.shadow_dialog=None;window.focus(&self.focus);cx.notify();}
    fn apply_shadow(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(d)=&self.shadow_dialog else {return};
        if self.current!=d.target.0||self.group_stack!=d.target.1||self.selected.and_then(|i|self.active_shape(i)).is_none_or(|s|s.id!=d.target.2) {if let Some(d)=&mut self.shadow_dialog {d.error=Some("对象已改变，请取消后重开 / Selection changed; cancel and reopen".into());}cx.notify();return;}
        match values(d.fields.each_ref().map(|f|f.read(cx).text.as_str()),d.inner,d.rotate) {
            Ok(sh)=> {let unchanged=d.base==Some(sh);self.close_shadow(window,cx);if !unchanged {self.restyle(|s| {s.shadow=Some(sh);s.shadow_changed=true;},cx);}}
            Err(e)=> {if let Some(d)=&mut self.shadow_dialog {d.error=Some(e);}cx.notify();}
        }
    }
    pub(super) fn shadow_dialog_el(&self,cx:&mut Context<Self>) -> AnyElement {
        let Some(d)=&self.shadow_dialog else {return div().into_any_element()};
        let labels=["颜色 RGB / Color","不透明度 % / Opacity","模糊 pt / Blur","距离 pt / Distance","顺时针角度 / Direction","比例 X Y % / Scale","斜切 X Y ° / Skew","对齐 / Align: tl t tr l ctr r bl b br"];
        let field=|i:usize|div().flex_1().min_w_0().flex().flex_col().gap(px(4.)).child(labels[i]).child(div().h(px(28.)).flex_none().px(px(6.)).border_1().border_color(fluent::stroke()).rounded(px(4.)).child(d.fields[i].clone()));
        let mut modes=div().flex().gap(px(8.));for (i,label) in ["外阴影 / Outer","内阴影 / Inner"].into_iter().enumerate() {modes=modes.child(div().id(("shadow-mode",i)).p(px(6.)).border_1().border_color(fluent::stroke()).bg(if d.inner==(i==1) {fluent::hover()} else {fluent::surface()}).cursor_pointer().child(label).on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.shadow_dialog {d.inner=i==1;}cx.notify();})));}
        let mut body=ui::dialog("shadow-dialog").w(px(540.)).max_h_full().overflow_y_scroll().p(px(16.)).flex().flex_col().gap(px(12.)).text_size(px(12.)).text_color(fluent::text())
            .child(div().text_size(px(18.)).child("阴影设置 / Shadow settings")).child("应用后修改文稿；取消不改变内容 / Apply to confirm changes").child(modes)
            .child(div().flex().gap(px(12.)).child(field(0)).child(field(1))).child(div().flex().gap(px(12.)).child(field(2)).child(field(3))).child(field(4));
        if !d.inner {body=body.child(div().flex().gap(px(12.)).child(field(5)).child(field(6))).child(field(7)).child(ui::secondary_button("shadow-rotate","随形状旋转 / Rotate with shape").child(if d.rotate {" ☑"} else {" ☐"}).on_click(cx.listener(|v,_,_,cx| {if let Some(d)=&mut v.shadow_dialog {d.rotate = !d.rotate;}cx.notify();})));}
        else {body=body.child("内阴影随形状旋转，不使用比例／斜切 / Inner shadow follows the shape");}
        body=body.children(d.error.as_ref().map(|e|div().p(px(6.)).bg(fluent::hover()).child(e.clone())))
            .child(div().flex().justify_end().gap(px(8.)).child(ui::secondary_button("shadow-cancel","取消 / Cancel").on_click(cx.listener(|v,_,w,cx|v.close_shadow(w,cx)))).child(ui::primary_button("shadow-apply","应用 / Apply").on_click(cx.listener(|v,_,w,cx|v.apply_shadow(w,cx)))));
        div().absolute().inset_0().bg(black().opacity(0.25)).flex().items_center().justify_center().p(px(12.)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).child(body).into_any_element()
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
