//! 段落 / 超链接: paragraph commands on the selected text box and the link dialog.

use super::SlidesView;
use crate::{fd,input::{TextField,TextFieldEvent}};
use gpui::*;
use pureoffice_opc::Family;
use pureoffice_slides::Para;

/// The 超链接 dialog, or (`section`) the 节名称 dialog for the section starting at `target.0`.
pub(super) struct Dialog {field:Entity<TextField>,target:(usize,u32),pub error:Option<String>,section:bool}

/// Accepts what a hyperlink may point at: web, mail and local file URLs.
pub(super) fn normalize_url(text:&str)->Result<String,&'static str> {
    let t=text.trim();
    if t.is_empty() {return Err("请输入链接地址 / Enter an address");}
    if t.chars().any(|c|c.is_control()||c==' ') {return Err("链接地址不能包含空格 / The address can't contain spaces");}
    let lower=t.to_ascii_lowercase();
    if ["http://","https://","mailto:","file://"].iter().any(|p|lower.starts_with(p)) {return Ok(t.into());}
    if lower.contains("://")||lower.starts_with("javascript:") {return Err("只支持 http、https、mailto 和 file 链接 / Only http, https, mailto and file links");}
    if t.contains('@')&&!t.contains('/') {return Ok(format!("mailto:{t}"));}
    Ok(format!("https://{t}"))
}

impl SlidesView {
    fn text_selected(&self)->bool {self.selected.and_then(|i|self.active_shape(i)).is_some_and(|s|s.text.is_some())}

    /// Applies `f` to every paragraph of the selected text box (one undo step).
    pub fn style_paras(&mut self,f:impl Fn(&mut Para),cx:&mut Context<Self>) {
        if self.rich.is_some() {return self.rich_paras(f,cx);}
        if !self.text_selected() {return;}
        self.checkpoint();
        if let Some(s)=self.shape_mut()&&let Some(t)=&mut s.text {for p in &mut t.paras {f(p);}s.dirty=true;}
        self.changed(cx);
    }

    pub fn paras_all(&self,get:fn(&Para)->bool)->bool {
        if let Some(ps)=self.rich_para_list() {return !ps.is_empty()&&ps.iter().all(get);}
        let Some(t)=self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.text.as_ref()) else {return false};
        !t.paras.is_empty()&&t.paras.iter().all(get)
    }

    /// 编号: numbered paragraphs on, or back to none.
    pub fn toggle_numbering(&mut self,cx:&mut Context<Self>) {
        let on=!self.paras_all(|p|p.bullet&&p.numbered);
        self.style_paras(move |p| {p.bullet=on;p.numbered=on;},cx);
    }

    /// 项目符号 (replaces the old all-or-nothing toggle so numbering turns off too).
    pub fn toggle_bullet_marks(&mut self,cx:&mut Context<Self>) {
        let on=!self.paras_all(|p|p.bullet&&!p.numbered);
        self.style_paras(move |p| {p.bullet=on;p.numbered=false;},cx);
    }

    /// 增加 / 减少缩进 (list level 0..=8).
    pub fn indent_paras(&mut self,deeper:bool,cx:&mut Context<Self>) {
        // The level's own indent again, as a dialog-set one would hide the change.
        self.style_paras(move |p| {p.level=if deeper {(p.level+1).min(8)} else {p.level.saturating_sub(1)};p.indent=None;},cx);
    }

    pub fn line_spacing(&self)->Option<f32> {
        if let Some(ps)=self.rich_para_list() {return ps.first().and_then(|p|p.line_spacing);}
        self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.text.as_ref()).and_then(|t|t.paras.first()).and_then(|p|p.line_spacing)
    }

    pub fn picture_selected(&self)->bool {self.selected.and_then(|i|self.active_shape(i)).is_some_and(|s|s.kind==pureoffice_slides::Kind::Picture)}

    /// 裁剪: `Some(aspect)` keeps the largest centred part of the picture with
    /// that width:height, `None` restores the whole picture. The scale stays,
    /// so the frame shrinks or grows around its centre.
    pub fn crop_picture(&mut self,aspect:Option<f32>,cx:&mut Context<Self>) {
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)).filter(|s|s.kind==pureoffice_slides::Kind::Picture) else {return};
        let Some((crop,frame))=crop_frame(s.picture_crop().unwrap_or([0.;4]),(s.x,s.y,s.w,s.h),aspect) else {return};
        let mut next=s.clone();
        if let Err(e)=next.set_picture_crop(crop) {self.note=Some(crate::localized_format!("无法裁剪：{}","Can't crop: {}",e).into());cx.notify();return;}
        next.set_frame(frame);
        self.restyle_frame(move |s|*s=next,cx);
    }

    /// 超链接…: asks for an address for the selected text box's text.
    pub fn open_link_dialog(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.link_dialog.is_some()||self.master_mode_blocked(cx) {return;}
        self.end_edit(window,cx);if self.editing {return;}
        let Some(s)=self.selected.and_then(|i|self.active_shape(i)).filter(|s|s.text.as_ref().is_some_and(|t|!t.plain().trim().is_empty())) else {
            self.note=Some(crate::settings::tr("请先选中含文字的文本框或形状","Select a text box or shape with text first").into());cx.notify();return;
        };
        let current=s.text.as_ref().and_then(|t|t.paras.iter().flat_map(|p|&p.runs).find_map(|r|r.link.as_ref().map(|l|l.1.clone()))).unwrap_or_default();
        let target=(self.current,s.id);
        let field=cx.new(|cx| {let mut f=TextField::new("https://",cx);f.text=current;f});
        self._subs.push(cx.subscribe_in(&field,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Submit=>v.apply_link(false,w,cx),TextFieldEvent::Cancel=>v.close_link(w,cx),TextFieldEvent::Changed=>cx.notify(),_=>{}}));
        window.focus(&field.focus_handle(cx));
        self.link_dialog=Some(Dialog {field,target,error:None,section:false});cx.notify();
    }

    /// 新增节 / 重命名节: asks for the name of the section that starts at the current slide.
    pub fn open_section_dialog(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.link_dialog.is_some()||self.show.is_some()||self.master_mode_blocked(cx) {return;}
        self.end_edit(window,cx);if self.editing {return;}
        let current=self.pres.slides.get(self.current).and_then(|s|s.section.as_ref()).map(|s|s.0.clone());
        let n=self.pres.slides.iter().filter(|s|s.section.is_some()).count();
        let field=cx.new(|cx| {let mut f=TextField::new(crate::settings::tr("节名称","Section name"),cx);f.text=current.unwrap_or_else(||crate::localized_format!("第 {} 节","Section {}",n+1));f.select_all_text(cx);f});
        self._subs.push(cx.subscribe_in(&field,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Submit=>v.apply_link(false,w,cx),TextFieldEvent::Cancel=>v.close_link(w,cx),TextFieldEvent::Changed=>cx.notify(),_=>{}}));
        window.focus(&field.focus_handle(cx));
        self.link_dialog=Some(Dialog {field,target:(self.current,0),error:None,section:true});cx.notify();
    }

    /// 删除节: the slides join the section before (the slides stay).
    pub fn remove_section(&mut self,cx:&mut Context<Self>) {
        if self.master_mode_blocked(cx) {return;}
        let Some((at,_))=self.pres.section_of(self.current) else {return};
        self.checkpoint();self.pres.set_section(at,None);self.dirty=true;cx.emit(crate::office::DocViewEvent::Changed);cx.notify();
    }

    /// The web or mail address under `pos` while 放映 slide `i` fills `vp`
    /// (topmost shape whose text carries a link); file links are not opened.
    pub(super) fn link_at(&self,i:usize,pos:Point<Pixels>,vp:Size<Pixels>)->Option<String> {
        let (sw,sh)=(self.pres.size.0 as f32,self.pres.size.1 as f32);
        let s=(f32::from(vp.width)/sw).min(f32::from(vp.height)/sh);if !(s.is_finite()&&s>0.) {return None;}
        let x=(f32::from(pos.x)-(f32::from(vp.width)-sw*s)/2.)/s;let y=(f32::from(pos.y)-(f32::from(vp.height)-sh*s)/2.)/s;
        fn find(shapes:&[pureoffice_slides::Shape],x:f32,y:f32)->Option<String> {
            shapes.iter().rev().find_map(|sh| {
                if !(x>=sh.x as f32&&x<=(sh.x+sh.w) as f32&&y>=sh.y as f32&&y<=(sh.y+sh.h) as f32) {return None;}
                find(&sh.children,x,y).or_else(||sh.text.as_ref()?.paras.iter().flat_map(|p|&p.runs).find_map(|r|r.link.as_ref().map(|l|l.1.clone())))
            })
        }
        find(&self.pres.slides.get(i)?.shapes,x,y).filter(|u|{let l=u.to_ascii_lowercase();l.starts_with("http://")||l.starts_with("https://")||l.starts_with("mailto:")})
    }

    pub(super) fn close_link(&mut self,window:&mut Window,cx:&mut Context<Self>) {self.link_dialog=None;window.focus(&self.focus);cx.notify();}

    fn apply_link(&mut self,remove:bool,window:&mut Window,cx:&mut Context<Self>) {
        let Some(d)=&self.link_dialog else {return};
        if d.section {
            let (at,name)=(d.target.0,d.field.read(cx).text.trim().to_string());
            if remove||at>=self.pres.slides.len() {self.close_link(window,cx);return;}
            if name.is_empty() {if let Some(d)=&mut self.link_dialog {d.error=Some(crate::settings::tr("请输入节名称","Enter a section name").into());}cx.notify();return;}
            self.close_link(window,cx);self.checkpoint();self.pres.set_section(at,Some(&name));self.dirty=true;cx.emit(crate::office::DocViewEvent::Changed);cx.notify();return;
        }
        if self.current!=d.target.0||self.selected.and_then(|i|self.active_shape(i)).is_none_or(|s|s.id!=d.target.1) {
            if let Some(d)=&mut self.link_dialog {d.error=Some(crate::settings::tr("所选对象已改变，请取消后重新打开","The selection changed; cancel and open again").into());}cx.notify();return;
        }
        let link=if remove {None} else {
            match normalize_url(&d.field.read(cx).text) {
                Ok(url)=> {let id=self.pres.link_rel(self.current,&url);Some((id,url))}
                Err(e)=> {if let Some(d)=&mut self.link_dialog {d.error=Some(e.into());}cx.notify();return;}
            }
        };
        self.close_link(window,cx);
        self.style_runs(move |r,_|r.link=link.clone(),cx);
    }

    pub(super) fn link_dialog_el(&self,cx:&mut Context<Self>)->AnyElement {
        let Some(d)=&self.link_dialog else {return div().into_any_element()};
        let tr=crate::settings::tr;const F:Family=Family::Slides;
        if d.section {
            let card=fd::card("section-dialog").w(px(400.))
                .child(fd::header(tr("节","Section"),cx.listener(|v,_,w,cx|v.close_link(w,cx))))
                .child(fd::body().child(fd::field(tr("节名称","Section name"),fd::input(&d.field).w(px(320.)))).child(fd::hint(tr("节从当前幻灯片开始，到下一节之前结束。","The section starts at this slide and runs to the next section.")))
                    .children(d.error.as_ref().map(|e|fd::error(fd::bi(e)))))
                .child(fd::footer()
                    .child(fd::secondary("section-cancel",tr("取消","Cancel")).on_click(cx.listener(|v,_,w,cx|v.close_link(w,cx))))
                    .child(fd::primary("section-apply",tr("确定","OK"),F).on_click(cx.listener(|v,_,w,cx|v.apply_link(false,w,cx)))));
            return div().absolute().inset_0().bg(fd::scrim_color()).flex().items_center().justify_center().p(px(16.)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).child(card).into_any_element();
        }
        let body=fd::body().child(fd::field(tr("地址","Address"),fd::input(&d.field).w(px(360.)))).child(fd::hint(tr("放映时单击该文字会打开此地址。可填写网址或电子邮件地址。","Clicking the text during a slide show opens this address. Enter a web or email address.")))
            .children(d.error.as_ref().map(|e|fd::error(fd::bi(e))));
        let card=fd::card("link-dialog").w(px(440.))
            .child(fd::header(tr("超链接","Hyperlink"),cx.listener(|v,_,w,cx|v.close_link(w,cx))))
            .child(body)
            .child(fd::footer()
                .child(fd::secondary("link-remove",tr("删除链接","Remove link")).on_click(cx.listener(|v,_,w,cx|v.apply_link(true,w,cx))))
                .child(fd::secondary("link-cancel",tr("取消","Cancel")).on_click(cx.listener(|v,_,w,cx|v.close_link(w,cx))))
                .child(fd::primary("link-apply",tr("确定","OK"),F).on_click(cx.listener(|v,_,w,cx|v.apply_link(false,w,cx)))));
        div().absolute().inset_0().bg(fd::scrim_color()).flex().items_center().justify_center().p(px(16.)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).child(card).into_any_element()
    }
}

/// The crop and frame for `aspect` (see `crop_picture`), from the current
/// crop and frame; None if the picture has no size.
pub(super) fn crop_frame(crop:[f32;4],(x,y,w,h):(i64,i64,i64,i64),aspect:Option<f32>)->Option<(Option<[f32;4]>,(i64,i64,i64,i64))> {
    let (vw,vh)=(1.-crop[0]-crop[2],1.-crop[1]-crop[3]);
    if w<=0||h<=0||vw<=0.||vh<=0. {return None;}
    let (fw,fh)=(w as f32/vw,h as f32/vh);
    let (cx,cy)=(x as f32+w as f32/2.,y as f32+h as f32/2.);
    let (new,nw,nh)=match aspect.filter(|a|a.is_finite()&&*a>0.) {
        None=>(None,fw,fh),
        Some(a) if fw/fh>a=> {let keep=fh*a;let side=(1.-keep/fw)/2.;(Some([side,0.,side,0.]),keep,fh)}
        Some(a)=> {let keep=fw/a;let side=(1.-keep/fh)/2.;(Some([0.,side,0.,side]),fw,keep)}
    };
    Some((new,((cx-nw/2.).round() as i64,(cy-nh/2.).round() as i64,nw.round() as i64,nh.round() as i64)))
}

#[cfg(test)]
mod tests {
    use super::{crop_frame,normalize_url};

    #[test]
    fn crop_to_aspect_keeps_scale_and_centre() {
        // A 400×200 picture cropped square keeps 200×200 around the centre.
        let (crop,frame)=crop_frame([0.;4],(0,0,400,200),Some(1.)).unwrap();
        assert_eq!(crop,Some([0.25,0.,0.25,0.]));assert_eq!(frame,(100,0,200,200));
        // Reset from that crop brings back the full 400×200.
        let (crop,frame)=crop_frame([0.25,0.,0.25,0.],(100,0,200,200),None).unwrap();
        assert_eq!(crop,None);assert_eq!(frame,(0,0,400,200));
        assert!(crop_frame([0.;4],(0,0,0,10),Some(1.)).is_none());
    }
    #[test]
    fn link_addresses_are_normalized_and_screened() {
        assert_eq!(normalize_url(" example.com/a ").unwrap(),"https://example.com/a");
        assert_eq!(normalize_url("me@example.com").unwrap(),"mailto:me@example.com");
        assert_eq!(normalize_url("HTTP://x.org").unwrap(),"HTTP://x.org");
        assert!(normalize_url("javascript:alert(1)").is_err());
        assert!(normalize_url("ftp://x").is_err());
        assert!(normalize_url("a b").is_err());
        assert!(normalize_url("").is_err());
    }
}
