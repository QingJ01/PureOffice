//! 页眉和页脚 (插入 tab): date, slide number and footer text placeholders.

use super::SlidesView;
use crate::{fd,input::{TextField,TextFieldEvent}};
use gpui::*;
use pureoffice_opc::Family;

pub(super) struct Dialog {date:bool,number:bool,footer:bool,skip_title:bool,text:Entity<TextField>,date_text:Entity<TextField>}

/// Today in local time, as 2026/12/20.
fn today()->String {
    let (y,m,d,_,_)=crate::time::civil(crate::time::now());
    format!("{y:04}/{m:02}/{d:02}")
}

impl SlidesView {
    pub fn open_footer_dialog(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.footer_dialog.is_some()||self.show.is_some()||self.master_mode_blocked(cx) {return;}
        self.end_edit(window,cx);if self.editing {return;}
        let i=self.current;let p=&self.pres;
        let existing_text=p.footer(i,"ftr").or_else(||(0..p.slides.len()).find_map(|j|p.footer(j,"ftr"))).unwrap_or_default();
        let existing_date=p.footer(i,"dt").unwrap_or_else(today);
        let text=cx.new(|cx| {let mut f=TextField::new(crate::settings::tr("页脚文字","Footer text"),cx);f.text=existing_text;f});
        let date_text=cx.new(|cx| {let mut f=TextField::new("2026/01/01",cx);f.text=existing_date;f});
        for f in [&text,&date_text] {self._subs.push(cx.subscribe_in(f,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Submit=>v.apply_footer(false,w,cx),TextFieldEvent::Cancel=>v.close_footer(w,cx),TextFieldEvent::Changed=>cx.notify(),_=>{}}));}
        self.footer_dialog=Some(Dialog {date:p.footer(i,"dt").is_some(),number:p.footer(i,"sldNum").is_some(),footer:p.footer(i,"ftr").is_some(),skip_title:true,text,date_text});
        cx.notify();
    }

    pub(super) fn close_footer(&mut self,window:&mut Window,cx:&mut Context<Self>) {self.footer_dialog=None;window.focus(&self.focus);cx.notify();}

    /// 应用 (this slide) or 全部应用 (every slide; 标题幻灯片 skipped when asked).
    fn apply_footer(&mut self,all:bool,window:&mut Window,cx:&mut Context<Self>) {
        let Some(d)=&self.footer_dialog else {return};
        let (date,number,footer,skip)=(d.date,d.number,d.footer,d.skip_title);
        let (text,date_text)=(d.text.read(cx).text.trim().to_string(),d.date_text.read(cx).text.trim().to_string());
        self.close_footer(window,cx);
        self.checkpoint();
        let targets:Vec<usize>=if all {(0..self.pres.slides.len()).collect()} else {vec![self.current]};
        for i in targets {
            let title=skip&&self.pres.slides[i].shapes.iter().any(|s|s.ph.as_ref().is_some_and(|p|p.0=="ctrTitle"));
            self.pres.set_footer(i,"dt",(date&&!title&&!date_text.is_empty()).then_some(date_text.as_str()));
            self.pres.set_footer(i,"sldNum",(number&&!title).then_some(""));
            self.pres.set_footer(i,"ftr",(footer&&!title&&!text.is_empty()).then_some(text.as_str()));
        }
        self.dirty=true;cx.emit(crate::office::DocViewEvent::Changed);cx.notify();
    }

    pub(super) fn footer_dialog_el(&self,cx:&mut Context<Self>)->AnyElement {
        let Some(d)=&self.footer_dialog else {return div().into_any_element()};
        let tr=crate::settings::tr;const F:Family=Family::Slides;
        fn toggle(f:fn(&mut Dialog)->&mut bool)->impl Fn(&mut SlidesView,&ClickEvent,&mut Window,&mut Context<SlidesView>) {move |v,_,_,cx| {if let Some(d)=&mut v.footer_dialog {let b=f(d);*b = !*b;}cx.notify();}}
        let body=fd::body()
            .child(fd::checkbox("footer-date",tr("日期和时间","Date and time"),d.date,F).on_click(cx.listener(toggle(|d|&mut d.date))))
            .child(fd::field(tr("日期","Date"),fd::input(&d.date_text).w(px(200.))))
            .child(fd::checkbox("footer-number",tr("幻灯片编号","Slide number"),d.number,F).on_click(cx.listener(toggle(|d|&mut d.number))))
            .child(fd::checkbox("footer-text",tr("页脚","Footer"),d.footer,F).on_click(cx.listener(toggle(|d|&mut d.footer))))
            .child(fd::field(tr("页脚文字","Footer text"),fd::input(&d.text).w(px(320.))))
            .child(fd::checkbox("footer-skip-title",tr("标题幻灯片中不显示","Don't show on title slide"),d.skip_title,F).on_click(cx.listener(toggle(|d|&mut d.skip_title))))
            .child(fd::hint(tr("幻灯片编号随增删、移动幻灯片自动更新。","Slide numbers follow when slides are added, deleted or moved.")));
        let card=fd::card("footer-dialog").w(px(440.))
            .child(fd::header(tr("页眉和页脚","Header and Footer"),cx.listener(|v,_,w,cx|v.close_footer(w,cx))))
            .child(body)
            .child(fd::footer()
                .child(fd::secondary("footer-cancel",tr("取消","Cancel")).on_click(cx.listener(|v,_,w,cx|v.close_footer(w,cx))))
                .child(fd::secondary("footer-apply",tr("应用","Apply")).on_click(cx.listener(|v,_,w,cx|v.apply_footer(false,w,cx))))
                .child(fd::primary("footer-apply-all",tr("全部应用","Apply to all"),F).on_click(cx.listener(|v,_,w,cx|v.apply_footer(true,w,cx)))));
        div().absolute().inset_0().bg(fd::scrim_color()).flex().items_center().justify_center().p(px(16.)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).child(card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn today_is_a_calendar_date() {
        let t=super::today();
        let parts:Vec<u32>=t.split('/').map(|p|p.parse().unwrap()).collect();
        assert!(parts[0]>=2024&&(1..=12).contains(&parts[1])&&(1..=31).contains(&parts[2]),"{t}");
    }
}
