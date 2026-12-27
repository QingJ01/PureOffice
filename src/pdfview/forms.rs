use super::*;

#[derive(Clone)]
pub(super) struct ActiveForm {
    pub page:usize,
    pub field:FormId,
    pub widget:FormId,
    pub original:String,
    pub checkpointed:bool,
}

/// Fillable widgets per page, parsed in one pass over the document.
pub(super) fn collect(pdf:&Pdf)->HashMap<usize,Vec<FormField>> {
    let mut out:HashMap<usize,Vec<FormField>>=HashMap::new();
    for f in pdf.all_forms() {out.entry(f.page).or_default().push(f);}
    out
}

/// The scroll offset (distance from the top) that brings the span
/// `top..bottom` into a `pane`-high viewport now at `view`, moving as little
/// as possible; `None` when it is already fully visible.
pub(super) fn reveal_offset(top:f32,bottom:f32,view:f32,pane:f32)->Option<f32> {
    if top>=view&&bottom<=view+pane {return None;}
    // Too tall to fit, or above the viewport: align its top.
    Some((if top<view||bottom-top>pane-2.*GAP {top-GAP} else {bottom+GAP-pane}).max(0.))
}

impl PdfView {
    pub(super) fn form_at(&self,page:usize,id:FormId)->Option<FormField> {
        self.forms.get(&page)?.iter().find(|f|f.widget==id||f.field==id).cloned()
    }

    fn set_form_value(&mut self,field:FormId,widget:FormId,value:FormValue,cx:&mut Context<Self>) {
        for fields in self.forms.values_mut() {
            for f in fields.iter_mut().filter(|f|f.field==field) {f.value=value.clone();}
        }
        self.form_edits.insert(field,FormEdit {field,widget,value});
        self.changed=true;self.note=None;
        cx.emit(DocViewEvent::Changed);cx.notify();
    }

    pub(super) fn open_form_text(&mut self,page:usize,id:FormId,window:&mut Window,cx:&mut Context<Self>) {
        if self.active_form.as_ref().is_some_and(|a|a.page==page&&a.widget==id) {return;}
        self.close_form_editor(window,cx);
        let Some(form)=self.form_at(page,id) else {return};
        if !form.editable||form.readonly {self.note=Some(crate::settings::tr("这个表单域是只读的","This form field is read-only").into());cx.notify();return;}
        let (value,multiline,password,max_len)=match (&form.kind,&form.value) {
            (FormKind::Text {multiline,password,max_len},FormValue::Text(value))=>(value.clone(),*multiline,*password,*max_len),
            (FormKind::Choice {editable:true,..},FormValue::Choice(value))=>(value.clone(),false,false,None),
            _=>return,
        };
        self.active_form=Some(ActiveForm {page,field:form.field,widget:form.widget,original:value.clone(),checkpointed:false});
        let z=self.zoom;
        self.form_input.update(cx,|input,cx|{
            input.multiline=multiline;input.wrap=multiline;input.scroll_y=multiline;
            input.mask=password;input.max_len=max_len;input.tab_events=true;input.history_events=true;
            input.size=(form.rect.3*z*0.62).clamp(9.,15.);
            input.line_height=input.size*1.25;
            input.set_text(&value,cx);input.select_all_text(cx);
            let focus=input.focus_handle(cx);window.focus(&focus);
        });
        cx.notify();
    }

    pub(super) fn close_form_editor(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.active_form.take().is_some() {window.focus(&self.focus);}
        self.form_menu=None;
        cx.notify();
    }

    pub(super) fn cancel_form_editor(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.active_form.as_ref().is_some_and(|a|a.checkpointed) {self.history(false,cx);}
        self.close_form_editor(window,cx);
    }

    pub(super) fn form_text_changed(&mut self,cx:&mut Context<Self>) {
        let Some(mut active)=self.active_form.clone() else {return};
        let text=self.form_input.read(cx).text.clone();
        if !active.checkpointed&&text!=active.original {
            self.checkpoint();active.checkpointed=true;self.active_form=Some(active.clone());
        }
        if text!=active.original||active.checkpointed {
            let value=if self.form_at(active.page,active.widget).is_some_and(|f|matches!(f.kind,FormKind::Choice {..})) {FormValue::Choice(text)} else {FormValue::Text(text)};
            self.set_form_value(active.field,active.widget,value,cx);
        }
    }

    pub(super) fn toggle_form(&mut self,page:usize,id:FormId,window:&mut Window,cx:&mut Context<Self>) {
        self.close_form_editor(window,cx);
        let Some(form)=self.form_at(page,id) else {return};
        if !form.editable||form.readonly {self.note=Some(crate::settings::tr("这个表单域是只读的","This form field is read-only").into());cx.notify();return;}
        let value=match (&form.kind,&form.value) {
            (FormKind::Checkbox {..},FormValue::Checked(on))=>FormValue::Checked(!on),
            (FormKind::Radio {export},_)=>FormValue::Selected(export.clone()),
            _=>return,
        };
        self.checkpoint();
        self.set_form_value(form.field,form.widget,value,cx);
    }

    pub(super) fn choose_form(&mut self,page:usize,id:FormId,value:String,cx:&mut Context<Self>) {
        let Some(form)=self.form_at(page,id) else {return};
        if !form.editable||form.readonly {return;}
        self.form_menu=None;
        self.checkpoint();
        self.set_form_value(form.field,form.widget,FormValue::Choice(value),cx);
    }

    pub(super) fn step_form(&mut self,back:bool,window:&mut Window,cx:&mut Context<Self>) {
        let mut all:Vec<(usize,usize,FormField)>=vec![];
        for (vix,(page,_,_)) in self.vis().iter().enumerate() {
            for f in self.forms.get(page).into_iter().flatten() {
                if f.editable&&!f.readonly&&matches!(f.kind,FormKind::Text {..}) {all.push((vix,*page,f.clone()));}
            }
        }
        all.sort_by_key(|a|(a.0,a.2.rect.1 as i32,a.2.rect.0 as i32));
        if all.is_empty() {return;}
        let at=self.active_form.as_ref().and_then(|a|all.iter().position(|(_,page,f)|*page==a.page&&f.widget==a.widget));
        let next=match (at,back) {
            (Some(i),false)=>(i+1)%all.len(),
            (Some(i),true)=>(i+all.len()-1)%all.len(),
            (None,false)=>0,
            (None,true)=>all.len()-1,
        };
        let (_,page,form)=all[next].clone();
        // Overlays only mount on pages near the viewport, so scroll first.
        let z=self.zoom;let top=self.y_of(page)+form.rect.1*z;
        if let Some(y)=reveal_offset(top,top+form.rect.3*z,-f32::from(self.scroll.offset().y),self.pane_h.get()) {self.scroll.set_offset(point(px(0.),px(-y)));}
        self.open_form_text(page,form.widget,window,cx);
    }

    pub(super) fn rotate_forms(&mut self,page:usize,w:f32,h:f32) {
        if let Some(fields)=self.forms.get_mut(&page) {
            for f in fields {f.rect=Self::rot_rect(f.rect,90,w,h);}
        }
        self.active_form=None;self.form_menu=None;
    }

    pub(super) fn form_marks(&self,page:usize,z:f32,cx:&mut Context<Self>)->Vec<AnyElement> {
        let mut out=vec![];
        for f in self.forms.get(&page).into_iter().flatten() {
            let (x,y,w,h)=f.rect;
            let id=f.widget;let accent=fluent::accent(Family::Pdf);
            let active=self.active_form.as_ref().is_some_and(|a|a.widget==id);
            let base=div().id(SharedString::from(format!("pdf-form-{page}-{}-{}",id.obj,id.generation)))
                .absolute().left(px(x*z)).top(px(y*z)).w(px(w*z)).h(px(h*z))
                .overflow_hidden().bg(gpui::white()).border_1().border_color(if active {accent} else {fluent::stroke()})
                .rounded(px(2.)).text_size(px((h*z*0.55).clamp(9.,14.))).text_color(fluent::text());
            let el=match &f.kind {
                FormKind::Text {..}|FormKind::Choice {..} if active=>base.child(div().size_full().child(self.form_input.clone()))
                    .on_mouse_down(MouseButton::Left,cx.listener(|_,_,_,cx|cx.stop_propagation())).into_any_element(),
                FormKind::Text {password,..}=>{
                    let text=match &f.value {FormValue::Text(v) if *password=>"•".repeat(v.chars().count()),FormValue::Text(v)=>v.clone(),_=>String::new()};
                    base.px(px(3.)).flex().items_center().cursor_text().child(div().min_w_0().overflow_hidden().whitespace_nowrap().child(text))
                        .on_mouse_down(MouseButton::Left,cx.listener(move |v,_,window,cx|{cx.stop_propagation();v.open_form_text(page,id,window,cx);})).into_any_element()
                }
                FormKind::Checkbox {..}|FormKind::Radio {..}=>{
                    let radio=matches!(f.kind,FormKind::Radio {..});
                    let on=match (&f.kind,&f.value) {
                        (FormKind::Checkbox {..},FormValue::Checked(on))=>*on,
                        (FormKind::Radio {export},FormValue::Selected(v))=>v==export,
                        _=>false,
                    };
                    let box_side=(w.min(h)*z).clamp(10.,18.);
                    let mark=if radio {
                        div().size(px(box_side)).rounded(px(box_side/2.)).border_1().border_color(if on {accent} else {fluent::stroke()}).flex().items_center().justify_center()
                            .when(on,|d|d.child(div().size(px(box_side*0.48)).rounded(px(box_side*0.24)).bg(accent))).into_any_element()
                    } else {
                        div().size(px(box_side)).rounded(px(2.)).border_1().border_color(if on {accent} else {fluent::stroke()}).when(on,|d|d.bg(accent)).flex().items_center().justify_center()
                            .when(on,|d|d.child(fluent::icon("checkmark",(box_side*0.72).max(8.),gpui::white()))).into_any_element()
                    };
                    base.flex().items_center().justify_center().cursor_pointer().child(mark)
                        .on_mouse_down(MouseButton::Left,cx.listener(move |v,_,window,cx|{cx.stop_propagation();v.toggle_form(page,id,window,cx);})).into_any_element()
                }
                FormKind::Choice {options,combo,..}=>{
                    let value=match &f.value {FormValue::Choice(v)=>v.clone(),_=>String::new()};
                    let label=options.iter().find(|o|o.export==value).map(|o|o.label.clone()).unwrap_or(value);
                    base.px(px(3.)).flex().items_center().cursor_pointer()
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(label))
                        .when(*combo,|d|d.child(fluent::icon("chevron_down",10.,fluent::text_secondary())))
                        .on_mouse_down(MouseButton::Left,cx.listener(move |v,ev:&MouseDownEvent,window,cx|{cx.stop_propagation();v.close_form_editor(window,cx);v.form_menu=Some((page,id,ev.position));cx.notify();})).into_any_element()
                }
            };
            out.push(el);
        }
        out
    }

    pub(super) fn choice_menu(&self,cx:&mut Context<Self>)->Option<AnyElement> {
        let (page,id,pos)=self.form_menu?;
        let form=self.form_at(page,id)?;
        let FormKind::Choice {options,editable,..}=&form.kind else {return None};
        let current=match &form.value {FormValue::Choice(v)=>v.clone(),_=>String::new()};
        let mut menu=crate::ui::popover().id("pdf-choice-menu").occlude().w(px(190.)).max_h(px(260.)).overflow_y_scroll().p(px(5.))
            .on_mouse_down_out(cx.listener(|v,_,_,cx|{v.form_menu=None;cx.notify();}));
        for (i,o) in options.iter().enumerate() {
            let value=o.export.clone();let selected=value==current;
            menu=menu.child(div().id(("pdf-form-choice",i)).h(px(28.)).px(px(8.)).flex().items_center().gap(px(6.)).rounded(px(4.)).cursor_pointer().text_size(px(13.)).text_color(fluent::text()).when(selected,|d|d.bg(fluent::accent_soft(Family::Pdf))).hover(|d|d.bg(fluent::hover()))
                .child(div().w(px(14.)).when(selected,|d|d.child(fluent::icon("checkmark",12.,fluent::accent(Family::Pdf)))))
                .child(o.label.clone())
                .on_click(cx.listener(move |v,_,_,cx|v.choose_form(page,id,value.clone(),cx))));
        }
        if *editable {
            menu=menu.child(div().id("pdf-form-choice-custom").h(px(28.)).px(px(8.)).flex().items_center().rounded(px(4.)).cursor_pointer().text_size(px(12.)).text_color(fluent::text_secondary()).hover(|d|d.bg(fluent::hover()))
                .child(crate::settings::tr("输入自定义值…","Enter a custom value…"))
                .on_click(cx.listener(move |v,_,window,cx|{v.form_menu=None;v.open_form_text(page,id,window,cx);cx.notify();})));
        }
        Some(deferred(anchored().position(pos).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(3).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: its glob of gpui would turn `#[test]` into `gpui::test`.
    use super::reveal_offset;
    use super::super::{GAP,PdfView,split_files};
    use crate::office::{DocOpen,DocView};
    use gpui::{Entity,TestAppContext,VisualTestContext,px,size};
    use pureoffice_pdf::{FormValue,Pdf};
    use std::collections::HashSet;

    /// Two 600×900 pt pages, each with a text field near its bottom; page
    /// one also carries a highlight.
    fn form_pdf()->Vec<u8> {
        let objects=[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm 5 0 R >>",
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 900] /Resources << >> /Annots [6 0 R 10 0 R] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 900] /Resources << >> /Annots [7 0 R] >>",
            "<< /Fields [8 0 R 9 0 R] >>",
            "<< /Type /Annot /Subtype /Widget /Rect [40 40 300 62] /Parent 8 0 R >>",
            "<< /Type /Annot /Subtype /Widget /Rect [40 40 300 62] /Parent 9 0 R >>",
            "<< /FT /Tx /T (first) /V (one) >>",
            "<< /FT /Tx /T (second) /V (two) >>",
            "<< /Type /Annot /Subtype /Highlight /Rect [40 700 300 720] /QuadPoints [40 720 300 720 40 700 300 700] /C [1 1 0] >>",
        ];
        let mut out=b"%PDF-1.7\n".to_vec();let mut offsets=vec![];
        for (i,o) in objects.iter().enumerate() {offsets.push(out.len());out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n",i+1).as_bytes());}
        let xref=out.len();out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n",objects.len()+1).as_bytes());
        for o in offsets {out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());}
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",objects.len()+1).as_bytes());out
    }

    fn open(cx:&mut TestAppContext,open:DocOpen)->(Entity<PdfView>,&mut VisualTestContext) {
        let (view,cx)=cx.add_window_view(move|window,cx|PdfView::open(&open,window,cx));
        cx.simulate_resize(size(px(900.),px(640.)));cx.update(|window,app|window.draw(app).clear());
        (view,cx)
    }

    fn file(bytes:&[u8])->DocOpen {
        let dir=std::env::temp_dir().join(format!("pureoffice-pdf-forms-{}",uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();let path=dir.join("form.pdf");std::fs::write(&path,bytes).unwrap();
        DocOpen::File(path)
    }

    /// The value either as generated appearance text or as the UTF-16 /V string.
    fn carries(bytes:&[u8],value:&str)->bool {
        let hex:String=value.encode_utf16().map(|u|format!("{u:04X}")).collect();
        [value.as_bytes(),hex.as_bytes()].iter().any(|n|bytes.windows(n.len()).any(|w|w==*n))
    }

    #[gpui::test]
    fn extract_and_split_leave_out_form_values_of_other_pages(cx:&mut TestAppContext) {
        let (view,cx)=open(cx,file(&form_pdf()));
        view.update(cx,|v,cx|{
            let (a,b)=(v.forms[&0][0].clone(),v.forms[&1][0].clone());
            v.set_form_value(a.field,a.widget,FormValue::Text("kept-on-page-one".into()),cx);
            v.set_form_value(b.field,b.widget,FormValue::Text("typed-on-page-two".into()),cx);
            let all=v.snapshot().unwrap();
            assert!(carries(&all,"kept-on-page-one")&&carries(&all,"typed-on-page-two"),"a save keeps every value");
            let extracted=v.snapshot_of(&HashSet::from([0])).unwrap();
            assert!(carries(&extracted,"kept-on-page-one"));
            assert!(!carries(&extracted,"typed-on-page-two"),"page two is left out, so is its new value");
            let files=split_files(&v.split_sources().unwrap()).unwrap();
            assert_eq!(files.len(),2);
            assert!(carries(&files[0],"kept-on-page-one")&&!carries(&files[0],"typed-on-page-two"));
            assert!(carries(&files[1],"typed-on-page-two")&&!carries(&files[1],"kept-on-page-one"));
            assert_eq!(Pdf::open(files[1].clone()).unwrap().forms(0)[0].value,FormValue::Text("typed-on-page-two".into()));
        });
    }

    /// The click that places a note opens its dialog: typing goes there, not to
    /// the page that was clicked.
    #[gpui::test]
    fn a_placed_note_takes_the_typing(cx:&mut TestAppContext) {
        cx.update(crate::input::bind_keys);
        let (view,cx)=open(cx,file(&form_pdf()));
        view.update(cx,|v,cx|v.set_tool(super::super::annotations::Tool::Note,cx));
        cx.update(|window,app|window.draw(app).clear());
        cx.simulate_click(gpui::point(px(500.),px(300.)),gpui::Modifiers::default());
        cx.update(|window,app|window.draw(app).clear());
        assert!(view.read_with(cx,|v,cx|v.dialogs.read(cx).active.is_some()),"the click opens the note");
        cx.simulate_input("看这里");
        cx.update(|window,app|window.draw(app).clear());
        let ok=cx.debug_bounds("dlg-ok").unwrap();
        cx.simulate_click(ok.center(),gpui::Modifiers::default());
        view.read_with(cx,|v,cx|{
            assert!(v.dialogs.read(cx).active.is_none());
            assert!(v.annots.values().flatten().any(|a|a.kind==pureoffice_pdf::AnnoKind::Text("看这里".into())));
        });
    }

    #[gpui::test]
    fn tab_scrolls_the_next_form_field_into_view(cx:&mut TestAppContext) {
        let (view,cx)=open(cx,file(&form_pdf()));
        for page in [0,1] {
            cx.update(|window,app|view.update(app,|v,cx|v.step_form(false,window,cx)));
            cx.update(|window,app|window.draw(app).clear());
            view.update(cx,|v,_|{
                let active=v.active_form.clone().expect("Tab opens the next field");
                assert_eq!(active.page,page);
                let f=v.form_at(page,active.widget).unwrap();
                let top=v.y_of(page)+f.rect.1*v.zoom;let view_top=-f32::from(v.scroll.offset().y);
                assert!(top>=view_top&&top+f.rect.3*v.zoom<=view_top+v.pane_h.get(),"field {page} at {top} outside the viewport from {view_top} ({})",v.pane_h.get());
            });
        }
        assert_eq!(reveal_offset(100.,120.,0.,600.),None);
        assert_eq!(reveal_offset(700.,720.,0.,600.),Some(720.+GAP-600.));
        assert_eq!(reveal_offset(100.,120.,500.,600.),Some(100.-GAP));
        assert_eq!(reveal_offset(100.,900.,500.,600.),Some(100.-GAP),"a field taller than the pane aligns its top");
    }

    /// The status bar names the page 查找 went to, also when the match sits at
    /// its foot and the next page fills the window; scrolling on, the page shown.
    #[gpui::test]
    fn a_match_in_a_page_footer_counts_as_that_page(cx:&mut TestAppContext) {
        use pureoffice_core::{palette::hex,pdf::{Item,PagePaint,PdfAlign,PdfDoc,Span}};
        let footer=|i:usize| {
            let span=Span {text:format!("Phase 4 footer {i}"),font:"Arial".into(),size:12.,bold:false,italic:false,color:hex(0),bg:None,underline:false,strike:false};
            PagePaint {items:vec![Item::Text {x:80.,y:1060.,w:400.,align:PdfAlign::Left,line:0.,spans:vec![span]}],size:None}
        };
        let doc=PdfDoc {w:595.,h:842.,scale:0.75,pages:(1..=3).map(footer).collect()};
        let (view,cx)=open(cx,file(&pureoffice_core::pdf_portable::render(&doc).unwrap()));
        for n in [0,1,2,0] {
            view.update(cx,|v,cx| {
                v.step(1,"Phase 4 footer".into(),cx);
            });
            cx.run_until_parked();
            view.update(cx,|v,_|assert_eq!((v.hits.len(),v.hit,v.current()),(3,n,n)));
            cx.update(|window,app|window.draw(app).clear());
            view.update(cx,|v,cx| {
                assert_eq!(v.current(),n,"after drawing");
                assert!(v.status_items(cx).last().unwrap().contains(&(n+1).to_string()));
            });
        }
        view.update(cx,|v,cx| {v.go(2,cx);assert_eq!(v.current(),2);v.go(1,cx);assert_eq!(v.current(),1);});
    }

    #[gpui::test]
    fn print_preview_draws_native_appearances_only(cx:&mut TestAppContext) {
        let bytes=form_pdf();
        let (editor,cx)=open(cx,file(&bytes));
        editor.update(cx,|v,_|assert!(!v.annots.is_empty()&&!v.forms.is_empty()));
        let (preview,cx)=open(cx,DocOpen::Preview {title:"preview".into(),bytes});
        preview.update(cx,|v,_|assert!(v.preview&&v.annots.is_empty()&&v.forms.is_empty(),"the preview bitmap already has these; overlays would draw them twice"));
    }
}
