//! 字体… and 段落… dialogs: every character and paragraph setting of the
//! selected words (while editing) or text box, applied as one undo step.
//! A blank field or a mixed switch leaves that setting as each run has it.

use super::SlidesView;
use crate::{fd,fluent,input::{TextField,TextFieldEvent}};
use gpui::*;
use pureoffice_opc::Family;
use pureoffice_slides::{Align,Para,Run};

/// Font: 0 face, 1 size, 2 colour, 3 offset %, 4 spacing pt.
/// Paragraph: 0 before text, 1 special by, 2 before, 3 after, 4 line spacing.
/// `was` is what the fields opened with: one left as it was sets nothing, so
/// inherited settings (a theme font, a placeholder's size) stay inherited.
/// The same goes for 上标 / 下标 and 特殊格式 with their amounts: `script` and
/// `special` hold what is chosen now and what was at first.
pub(super) struct TextDlg {pub para:bool,fields:[Entity<TextField>;5],was:[String;5],flags:[Option<bool>;4],script:[Option<i8>;2],align:Option<Align>,special:[Option<u8>;2],pub error:Option<String>}

/// One value when all agree.
fn common<T:PartialEq>(mut it:impl Iterator<Item=T>)->Option<T> {let first=it.next()?;it.all(|v|v==first).then_some(first)}
fn num(v:f32)->String {let r=(v*100.).round()/100.;if r.fract()==0. {format!("{r:.0}")} else {format!("{r}")}}

/// The settings read off the fields; None leaves a setting alone.
#[derive(Clone,Debug,Default,PartialEq)]
pub(super) struct FontSet {pub font:Option<String>,pub size:Option<f32>,pub color:Option<u32>,pub flags:[Option<bool>;4],pub baseline:Option<i32>,pub spacing:Option<i32>}
#[derive(Clone,Debug,Default,PartialEq)]
pub(super) struct ParaSet {pub align:Option<Align>,pub indent:Option<f32>,pub first:Option<Option<f32>>,pub before:Option<f32>,pub after:Option<f32>,pub line:Option<Option<f32>>}

fn parse(s:&str,min:f32,max:f32)->Result<Option<f32>,String> {
    let s=s.trim();if s.is_empty() {return Ok(None);}
    s.parse::<f32>().ok().filter(|v|v.is_finite()&&*v>=min&&*v<=max).map(Some).ok_or_else(||crate::localized_format!("数值须在 {} 到 {} 之间","Values must be between {} and {}",min,max))
}
pub(super) fn font_values(t:[&str;5],flags:[Option<bool>;4],script:Option<i8>)->Result<FontSet,String> {
    let color=match t[2].trim().trim_start_matches('#') {""=>None,c=>Some(fd::parse_hex(c).ok_or_else(||crate::settings::tr("颜色须为六位十六进制，如 C00000","The color needs six hex digits, such as C00000"))?)};
    let offset=parse(t[3],1.,100.)?;
    let baseline=script.map(|s|match s {0=>0,s=>(offset.unwrap_or(if s>0 {30.} else {25.})*1000.).round() as i32*s as i32});
    Ok(FontSet {font:Some(t[0].trim()).filter(|f|!f.is_empty()).map(str::to_string),size:parse(t[1],1.,4000.)?,color,flags,baseline,spacing:parse(t[4],-4000.,4000.)?.map(|v|(v*100.).round() as i32)})
}
pub(super) fn para_values(t:[&str;5],align:Option<Align>,special:Option<u8>)->Result<ParaSet,String> {
    let by=parse(t[1],0.,1584.)?;
    let first=special.map(|s|match s {1=>Some(by.unwrap_or(18.)),2=>Some(-by.unwrap_or(18.)),_=>None});
    Ok(ParaSet {align,indent:parse(t[0],0.,1584.)?,first,before:parse(t[2],0.,1584.)?,after:parse(t[3],0.,1584.)?,line:parse(t[4],0.25,10.)?.map(|v|(v!=1.).then_some(v))})
}
impl FontSet {
    pub fn apply(&self,r:&mut Run) {
        let set=|to:&mut bool,v:Option<bool>| if let Some(v)=v {*to=v;};let [b,i,u,s]=self.flags;
        set(&mut r.bold,b);set(&mut r.italic,i);set(&mut r.underline,u);set(&mut r.strike,s);
        r.font=self.font.clone().or(r.font.take());r.size=self.size.or(r.size);r.color=self.color.or(r.color);
        r.baseline=self.baseline.unwrap_or(r.baseline);r.spacing=self.spacing.unwrap_or(r.spacing);
    }
}
impl ParaSet {
    pub fn apply(&self,p:&mut Para) {
        p.align=self.align.unwrap_or(p.align);p.indent=self.indent.or(p.indent);p.first_line=self.first.unwrap_or(p.first_line);
        p.space_before=self.before.or(p.space_before);p.space_after=self.after.or(p.space_after);p.line_spacing=self.line.unwrap_or(p.line_spacing);
    }
}

impl SlidesView {
    /// The runs (with their paragraph's size) and paragraphs the dialogs edit.
    fn dlg_text(&self)->Option<(Vec<(Run,f32)>,Vec<Para>)> {
        if let Some(runs)=self.rich_runs() {let d=self.rich_def_size().unwrap_or(18.);return Some((runs.into_iter().map(|r|(r,d)).collect(),self.rich_para_list().unwrap_or_default()));}
        let t=self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.text.as_ref())?;
        Some((t.paras.iter().flat_map(|p|p.runs.iter().filter(|r|r.text!="\n").map(|r|(r.clone(),p.def_size))).collect(),t.paras.clone()))
    }
    pub fn text_dlg_enabled(&self)->bool {self.rich.is_some()||self.selected.and_then(|i|self.active_shape(i)).is_some_and(|s|s.text.is_some())}

    /// 字体… (`para` false) or 段落….
    pub fn open_text_dlg(&mut self,para:bool,window:&mut Window,cx:&mut Context<Self>) {
        if self.ext.text_dlg.is_some()||!self.text_dlg_enabled() {return;}
        let Some((runs,paras))=self.dlg_text() else {return};
        let text:[String;5]=if para {
            let special=common(paras.iter().map(|p|p.first_line.unwrap_or(0.)));
            [common(paras.iter().map(|p|p.indent.unwrap_or(p.level as f32*27.))).map(num).unwrap_or_default(),special.filter(|v|*v!=0.).map(|v|num(v.abs())).unwrap_or_default(),
             common(paras.iter().map(|p|p.space_before.unwrap_or(0.))).map(num).unwrap_or_default(),common(paras.iter().map(|p|p.space_after.unwrap_or(0.))).map(num).unwrap_or_default(),
             common(paras.iter().map(|p|p.line_spacing.unwrap_or(1.))).map(num).unwrap_or_default()]
        } else {
            let theme=self.body_font();
            [common(runs.iter().map(|(r,_)|r.font.clone().unwrap_or_else(||theme.clone()))).unwrap_or_default(),common(runs.iter().map(|(r,d)|r.size.unwrap_or(*d))).map(num).unwrap_or_default(),
             common(runs.iter().map(|(r,_)|r.color)).flatten().map(|c|format!("{c:06X}")).unwrap_or_default(),common(runs.iter().map(|(r,_)|r.baseline.abs())).filter(|b|*b!=0).map(|b|num(b as f32/1000.)).unwrap_or_default(),
             common(runs.iter().map(|(r,_)|r.spacing)).map(|s|num(s as f32/100.)).unwrap_or_default()]
        };
        let flags=[common(runs.iter().map(|(r,_)|r.bold)),common(runs.iter().map(|(r,_)|r.italic)),common(runs.iter().map(|(r,_)|r.underline)),common(runs.iter().map(|(r,_)|r.strike))];
        let script=common(runs.iter().map(|(r,_)|r.baseline.signum() as i8));
        let align=common(paras.iter().map(|p|p.align));
        let special=common(paras.iter().map(|p|match p.first_line.unwrap_or(0.) {v if v>0.=>1u8,v if v<0.=>2,_=>0}));
        let fields=std::array::from_fn(|i|cx.new(|cx| {let mut f=TextField::new("",cx);f.text=text[i].clone();f}));
        for f in &fields {self._subs.push(cx.subscribe_in(f,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Submit=>v.apply_text_dlg(w,cx),TextFieldEvent::Cancel=>v.close_text_dlg(w,cx),TextFieldEvent::Changed=>cx.notify(),_=>{}}));}
        window.focus(&fields[if para {0} else {1}].focus_handle(cx));
        self.ext.text_dlg=Some(TextDlg {para,fields,was:text,flags,script:[script;2],align,special:[special;2],error:None});cx.notify();
    }
    pub(super) fn close_text_dlg(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.ext.text_dlg=None;
        match self.rich_focus() {Some(f)=>window.focus(&f),None=>window.focus(&self.focus)}
        cx.notify();
    }
    pub(super) fn apply_text_dlg(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(d)=&self.ext.text_dlg else {return};
        let t=d.fields.each_ref().map(|f|f.read(cx).text.clone());
        // The offset and the special indent go with their switch: read as they stand when
        // either changed. Otherwise (a blank one: mixed) each run or paragraph keeps its own.
        let with=if d.para {1} else {3};
        let typed=!t[with].trim().is_empty()&&t[with]!=d.was[with];
        let (script,special)=(d.script[0].filter(|_|typed||d.script[0]!=d.script[1]),d.special[0].filter(|_|typed||d.special[0]!=d.special[1]));
        let set=script.is_some()||special.is_some();
        let t:[&str;5]=std::array::from_fn(|i| {let leave=if i==with {!set&&!typed} else {t[i]==d.was[i]};if leave {""} else {t[i].as_str()}});
        if d.para {
            match para_values(t,d.align,special) {
                Ok(set)=> {self.close_text_dlg(window,cx);if set!=ParaSet::default() {self.style_paras(move |p|set.apply(p),cx);}}
                Err(e)=> {if let Some(d)=&mut self.ext.text_dlg {d.error=Some(e);}cx.notify();}
            }
        } else {
            match font_values(t,d.flags,script) {
                Ok(set)=> {self.close_text_dlg(window,cx);if set!=FontSet::default() {self.style_runs(move |r,_|set.apply(r),cx);}}
                Err(e)=> {if let Some(d)=&mut self.ext.text_dlg {d.error=Some(e);}cx.notify();}
            }
        }
    }
    pub(super) fn text_dlg_focused(&self,window:&Window,cx:&App)->bool {self.ext.text_dlg.as_ref().is_some_and(|d|d.fields.iter().any(|f|f.read(cx).is_focused(window)))}

    pub(super) fn text_dlg_el(&self,cx:&mut Context<Self>)->AnyElement {
        let Some(d)=&self.ext.text_dlg else {return div().into_any_element()};
        let tr=crate::settings::tr;const F:Family=Family::Slides;
        let num=|zh:&'static str,en:&'static str,i:usize,unit:&'static str|div().flex_1().min_w_0().child(fd::field(tr(zh,en),fd::input_unit(&d.fields[i],unit)));
        let mut body=fd::body();
        if d.para {
            let mut aligns=fd::segments();
            for (i,(a,zh,en)) in [(Align::Left,"左对齐","Left"),(Align::Center,"居中","Center"),(Align::Right,"右对齐","Right"),(Align::Justify,"两端对齐","Justify")].into_iter().enumerate() {
                aligns=aligns.child(fd::segment(("para-align",i),tr(zh,en),d.align==Some(a),F).on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.ext.text_dlg {d.align=Some(a);}cx.notify();})));
            }
            let mut special=fd::segments();
            for (i,(zh,en)) in [("无","None"),("首行缩进","First line"),("悬挂缩进","Hanging")].into_iter().enumerate() {
                special=special.child(fd::segment(("para-special",i),tr(zh,en),d.special[0]==Some(i as u8),F).on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.ext.text_dlg {d.special[0]=Some(i as u8);}cx.notify();})));
            }
            body=body.child(fd::field(tr("对齐方式","Alignment"),div().flex().child(aligns)))
                .child(fd::section(tr("缩进","Indentation")))
                .child(div().flex().gap(px(12.)).child(num("文本之前","Before text",0,"pt")).child(num("度量值","By",1,"pt")))
                .child(fd::field(tr("特殊格式","Special"),div().flex().child(special)))
                .child(fd::section(tr("间距","Spacing")))
                .child(div().flex().gap(px(12.)).child(num("段前","Before",2,"pt")).child(num("段后","After",3,"pt")))
                .child(div().flex().gap(px(12.)).child(num("行距（倍数）","Line spacing (multiple)",4,"×")).child(div().flex_1()));
        } else {
            let current=fd::parse_hex(&d.fields[2].read(cx).text);
            let mut palette=div().w(px(222.)).flex().flex_wrap().gap(px(2.));
            for (i,c) in fd::SWATCHES.iter().copied().enumerate() {
                let f=d.fields[2].clone();
                palette=palette.child(fd::swatch(("font-swatch",i),c,current==Some(c),F).on_click(cx.listener(move |_,_,_,cx| {f.update(cx,|t,cx|t.set_text(&format!("{c:06X}"),cx));cx.notify();})));
            }
            let flag=|i:usize,zh:&'static str,en:&'static str|fd::checkbox(("font-flag",i),if d.flags[i].is_none() {format!("{}{}",tr(zh,en),tr("（混合）"," (mixed)"))} else {tr(zh,en).to_string()},d.flags[i]==Some(true),F)
                .on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.ext.text_dlg {d.flags[i]=Some(d.flags[i]!=Some(true));}cx.notify();}));
            let mut script=fd::segments();
            for (i,(s,zh,en)) in [(0i8,"无","None"),(1,"上标","Superscript"),(-1,"下标","Subscript")].into_iter().enumerate() {
                script=script.child(fd::segment(("font-script",i),tr(zh,en),d.script[0]==Some(s),F).on_click(cx.listener(move |v,_,_,cx| {if let Some(d)=&mut v.ext.text_dlg {d.script[0]=Some(s);}cx.notify();})));
            }
            body=body.child(div().flex().gap(px(12.)).child(div().flex_1().min_w_0().child(fd::field(tr("字体","Font"),fd::input(&d.fields[0])))).child(div().w(px(120.)).child(fd::field(tr("字号","Size"),fd::input_unit(&d.fields[1],"pt")))))
                .child(fd::field(tr("字体颜色","Font color"),div().flex().flex_col().gap(px(8.)).child(palette).child(div().flex().items_center().gap(px(4.)).child(div().text_color(fluent::text_secondary()).child("#")).child(fd::input(&d.fields[2]).w(px(88.))))))
                .child(fd::section(tr("效果","Effects")))
                .child(div().flex().gap(px(16.)).flex_wrap().child(flag(0,"加粗","Bold")).child(flag(1,"倾斜","Italic")).child(flag(2,"下划线","Underline")).child(flag(3,"删除线","Strikethrough")))
                .child(div().flex().gap(px(12.)).items_end().child(fd::field(tr("上标 / 下标","Superscript / subscript"),div().flex().child(script))).child(div().w(px(120.)).child(fd::field(tr("偏移量","Offset"),fd::input_unit(&d.fields[3],"%")))))
                .child(fd::section(tr("字符间距","Character spacing")))
                .child(div().flex().gap(px(12.)).child(num("间距（正数加宽，负数紧缩）","Spacing (+ expand, − condense)",4,"pt")).child(div().flex_1()))
                .child(fd::hint(tr("留空或「混合」的设置保持各段文字原样。","Blank or mixed settings stay as each run has them.")));
        }
        body=body.children(d.error.as_ref().map(|e|fd::error(fd::bi(e))));
        let (id,title)=if d.para {("para-dialog",tr("段落","Paragraph"))} else {("font-dialog",tr("字体","Font"))};
        let card=fd::card(id).w(px(480.)).max_h_full()
            .child(fd::header(title,cx.listener(|v,_,w,cx|v.close_text_dlg(w,cx))))
            .child(div().id("text-dialog-body").flex_1().min_h_0().overflow_y_scroll().child(body))
            .child(fd::footer().child(fd::secondary("text-dialog-cancel",tr("取消","Cancel")).on_click(cx.listener(|v,_,w,cx|v.close_text_dlg(w,cx)))).child(fd::primary("text-dialog-apply",tr("确定","OK"),F).debug_selector(||"text-dialog-apply".into()).on_click(cx.listener(|v,_,w,cx|v.apply_text_dlg(w,cx)))));
        div().absolute().inset_0().bg(fd::scrim_color()).flex().items_center().justify_center().p(px(16.)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).child(card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{FontSet,ParaSet,SlidesView,font_values,para_values};
    use gpui::{TestAppContext,VisualTestContext};
    use pureoffice_slides::{Align,Para,Presentation,Run,Shape,TextBody};

    #[test]
    fn dialog_values_validate_and_leave_blanks_alone() {
        let f=font_values(["楷体"," 24 ","#c00000","","1.5"],[Some(true),None,None,Some(false)],Some(1)).unwrap();
        assert_eq!(f,FontSet {font:Some("楷体".into()),size:Some(24.),color:Some(0xC00000),flags:[Some(true),None,None,Some(false)],baseline:Some(30000),spacing:Some(150)});
        let sub=font_values(["","","","40",""],[None;4],Some(-1)).unwrap();assert_eq!(sub.baseline,Some(-40000));assert_eq!(sub.size,None);
        assert!(font_values(["","0","","",""],[None;4],None).is_err());assert!(font_values(["","","xyz","",""],[None;4],None).is_err());
        let mut r=Run {text:"a".into(),italic:true,baseline:-25000,..Default::default()};f.apply(&mut r);
        assert!(r.bold&&r.italic&&!r.strike);assert_eq!((r.size,r.baseline,r.spacing,r.font.as_deref()),(Some(24.),30000,150,Some("楷体")));
        let p=para_values(["36","18","6","","1.5"],Some(Align::Center),Some(2)).unwrap();
        assert_eq!(p,ParaSet {align:Some(Align::Center),indent:Some(36.),first:Some(Some(-18.)),before:Some(6.),after:None,line:Some(Some(1.5))});
        assert_eq!(para_values(["","","","","1"],None,Some(0)).unwrap().line,Some(None),"single spacing is written as inherited");
        assert!(para_values(["-3","","","",""],None,None).is_err());
    }

    #[gpui::test]
    fn font_and_paragraph_dialogs_apply_once_and_undo(cx:&mut TestAppContext) {
        let mut p=Presentation::new();
        let mut s=Shape::new(9,"Box","rect",(914400,914400,4572000,1828800));
        s.text=Some(TextBody {paras:vec![Para {runs:vec![Run {text:"Hello".into(),size:Some(20.),..Default::default()}],def_size:18.,..Default::default()}],scale:1.,..Default::default()});
        p.slides[0].shapes=vec![s];
        let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(p,None,"Dlg".into(),window,cx));
        cx.simulate_resize(gpui::size(gpui::px(1400.),gpui::px(900.)));
        view.update_in(cx,|v,w,cx| {
            v.selected=Some(0);v.open_text_dlg(false,w,cx);
            let d=v.ext.text_dlg.as_ref().unwrap();assert_eq!(d.fields[1].read(cx).text,"20");assert_eq!(d.flags,[Some(false);4]);
            let f=d.fields.clone();f[0].update(cx,|t,cx|t.set_text("黑体",cx));f[4].update(cx,|t,cx|t.set_text("2",cx));
            if let Some(d)=&mut v.ext.text_dlg {d.flags[0]=Some(true);d.script[0]=Some(1);}
            let n=v.undo.len();v.apply_text_dlg(w,cx);assert_eq!(v.undo.len(),n+1,"one undo step");assert!(v.ext.text_dlg.is_none());
            let r=v.pres.slides[0].shapes[0].text.as_ref().unwrap().paras[0].runs[0].clone();
            assert_eq!((r.font.as_deref(),r.bold,r.baseline,r.spacing,r.size),(Some("黑体"),true,30000,200,Some(20.)));
            v.open_text_dlg(true,w,cx);
            let f=v.ext.text_dlg.as_ref().unwrap().fields.clone();f[0].update(cx,|t,cx|t.set_text("36",cx));f[1].update(cx,|t,cx|t.set_text("18",cx));f[2].update(cx,|t,cx|t.set_text("12",cx));
            if let Some(d)=&mut v.ext.text_dlg {d.special[0]=Some(1);d.align=Some(Align::Right);}
            v.apply_text_dlg(w,cx);
            let q=v.pres.slides[0].shapes[0].text.as_ref().unwrap().paras[0].clone();
            assert_eq!((q.indent,q.first_line,q.space_before,q.align),(Some(36.),Some(18.),Some(12.),Align::Right));
            // Bad input keeps the dialog open with the reason.
            v.open_text_dlg(true,w,cx);let f=v.ext.text_dlg.as_ref().unwrap().fields.clone();f[4].update(cx,|t,cx|t.set_text("abc",cx));v.apply_text_dlg(w,cx);
            assert!(v.ext.text_dlg.as_ref().is_some_and(|d|d.error.is_some()));v.close_text_dlg(w,cx);
            v.undo(cx);assert_eq!(v.pres.slides[0].shapes[0].text.as_ref().unwrap().paras[0].indent,None);
            v.undo(cx);assert!(!v.pres.slides[0].shapes[0].text.as_ref().unwrap().paras[0].runs[0].bold);
        });
        cx.update(|window,app|window.draw(app).clear());
        let _:&mut VisualTestContext=cx;
    }

    /// Runs that are all superscript (or paragraphs all indented) by different
    /// amounts keep them unless the switch or the amount changes.
    #[gpui::test]
    fn mixed_offsets_and_indents_stay_unless_chosen(cx:&mut TestAppContext) {
        let run=|t:&str,b:i32|Run {text:t.into(),baseline:b,..Default::default()};
        let mut p=Presentation::new();let mut s=Shape::new(9,"Box","rect",(914400,914400,4572000,1828800));
        s.text=Some(TextBody {paras:vec![Para {runs:vec![run("a",10_000),run("b",20_000)],def_size:18.,first_line:Some(10.),..Default::default()},Para {runs:vec![run("c",33_333)],def_size:18.,first_line:Some(20.),..Default::default()}],scale:1.,..Default::default()});
        p.slides[0].shapes=vec![s];
        let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(p,None,"Dlg".into(),window,cx));
        view.update_in(cx,|v,w,cx| {
            v.selected=Some(0);
            type Set<'a>=&'a dyn Fn(&mut super::TextDlg,&mut gpui::Context<SlidesView>);
            fn go(v:&mut SlidesView,para:bool,w:&mut gpui::Window,cx:&mut gpui::Context<SlidesView>,f:Set) {
                v.selected=Some(0);v.open_text_dlg(para,w,cx);let mut d=v.ext.text_dlg.take().unwrap();f(&mut d,cx);v.ext.text_dlg=Some(d);
                v.apply_text_dlg(w,cx);assert!(v.ext.text_dlg.is_none(),"{:?}",v.ext.text_dlg.as_ref().unwrap().error);
            }
            let body=|v:&SlidesView|v.pres.slides[0].shapes[0].text.clone().unwrap();
            let offs=|v:&SlidesView|body(v).paras.iter().flat_map(|p|p.runs.iter().map(|r|r.baseline).collect::<Vec<_>>()).collect::<Vec<_>>();
            let firsts=|v:&SlidesView|body(v).paras.iter().map(|p|p.first_line).collect::<Vec<_>>();
            // OK as it is, another font, and there and back again: every offset stays.
            go(v,false,w,cx,&|_,_|{});assert_eq!(offs(v),[10_000,20_000,33_333]);
            go(v,false,w,cx,&|d,cx|d.fields[0].update(cx,|t,cx|t.set_text("黑体",cx)));assert_eq!(offs(v),[10_000,20_000,33_333]);assert!(body(v).paras[1].runs[0].font.as_deref()==Some("黑体"));
            go(v,false,w,cx,&|d,_|{d.script[0]=Some(-1);d.script[0]=Some(1);});assert_eq!(offs(v),[10_000,20_000,33_333]);
            // An amount, or the other switch, is for all of them.
            go(v,false,w,cx,&|d,cx|d.fields[3].update(cx,|t,cx|t.set_text("15",cx)));assert_eq!(offs(v),[15_000;3]);v.undo(cx);
            go(v,false,w,cx,&|d,_|d.script[0]=Some(-1));assert_eq!(offs(v),[-25_000;3]);v.undo(cx);
            go(v,false,w,cx,&|d,_|d.script[0]=Some(0));assert_eq!(offs(v),[0;3]);v.undo(cx);
            assert_eq!(offs(v),[10_000,20_000,33_333]);
            // 首行缩进 by different amounts.
            go(v,true,w,cx,&|_,_|{});assert_eq!(firsts(v),[Some(10.),Some(20.)]);
            go(v,true,w,cx,&|d,cx|d.fields[2].update(cx,|t,cx|t.set_text("6",cx)));assert_eq!((firsts(v),body(v).paras[0].space_before),(vec![Some(10.),Some(20.)],Some(6.)));
            go(v,true,w,cx,&|d,_|d.special[0]=Some(2));assert_eq!(firsts(v),[Some(-18.);2]);v.undo(cx);
            go(v,true,w,cx,&|d,cx|d.fields[1].update(cx,|t,cx|t.set_text("12",cx)));assert_eq!(firsts(v),[Some(12.);2]);
            // One amount for all, changed to the other switch, goes along.
            go(v,true,w,cx,&|d,_|d.special[0]=Some(2));assert_eq!(firsts(v),[Some(-12.);2]);
            // An odd offset shows rounded and stays exact; one too small to type is no error.
            for r in v.pres.slides[0].shapes[0].text.as_mut().unwrap().paras.iter_mut().flat_map(|p|&mut p.runs) {r.baseline=333;}
            go(v,false,w,cx,&|_,_|{});assert_eq!(offs(v),[333;3]);
        });
    }

    /// A title draws in the theme's major font: the dialog shows that one, and
    /// OK without touching it (or the size) leaves both inherited.
    #[gpui::test]
    fn font_dialog_keeps_inherited_settings_inherited(cx:&mut TestAppContext) {
        let mut p=Presentation::new();
        p.theme.major_font="黑体".into();p.theme.minor_font="宋体".into();
        let mut s=Shape::new(9,"Title","rect",(914400,914400,4572000,1828800));
        s.text=Some(TextBody {paras:vec![Para {runs:vec![Run {text:"标题".into(),..Default::default()}],def_size:44.,..Default::default()}],scale:1.,font:pureoffice_slides::Hint("黑体".into()),..Default::default()});
        p.slides[0].shapes=vec![s];
        let (view,cx)=cx.add_window_view(|window,cx|SlidesView::build(p,None,"Dlg".into(),window,cx));
        view.update_in(cx,|v,w,cx| {
            let run=|v:&SlidesView|v.pres.slides[0].shapes[0].text.as_ref().unwrap().paras[0].runs[0].clone();
            v.selected=Some(0);assert_eq!(v.font_value(),("黑体".into(),"44".into()));
            v.open_text_dlg(false,w,cx);
            let f=v.ext.text_dlg.as_ref().unwrap().fields.clone();assert_eq!((f[0].read(cx).text.as_str(),f[1].read(cx).text.as_str()),("黑体","44"));
            v.apply_text_dlg(w,cx);assert_eq!((run(v).font,run(v).size),(None,None));
            v.open_text_dlg(false,w,cx);if let Some(d)=&mut v.ext.text_dlg {d.flags[0]=Some(true);}
            v.apply_text_dlg(w,cx);assert_eq!((run(v).font,run(v).size,run(v).bold),(None,None,true));
            v.open_text_dlg(false,w,cx);let f=v.ext.text_dlg.as_ref().unwrap().fields.clone();f[0].update(cx,|t,cx|t.set_text("宋体",cx));
            v.apply_text_dlg(w,cx);assert_eq!(run(v).font.as_deref(),Some("宋体"),"a face that was picked is written");
            v.open_text_dlg(true,w,cx);v.apply_text_dlg(w,cx);
            let q=v.pres.slides[0].shapes[0].text.as_ref().unwrap().paras[0].clone();
            assert_eq!((q.indent,q.space_before,q.space_after),(None,None,None));
        });
    }
}
