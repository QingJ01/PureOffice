use super::*;

pub struct NamesDialog {
    name:Entity<TextField>,
    refers:Entity<TextField>,
    scope:Option<u32>,
    old:Option<(String,Option<u32>)>,
    error:Option<SharedString>,
}

pub struct RenameSheetDialog {
    pub sheet:u32,
    pub original:String,
    pub name:Entity<TextField>,
    pub error:Option<SharedString>,
}

impl SheetView {
    pub fn open_rename_sheet(&mut self,sheet:u32,window:&mut Window,cx:&mut Context<Self>) {
        if self.dlg.is_some(){return;}
        let Some(original)=self.wb.sheet_name(sheet) else {return;};
        self.commit(cx);
        let name=cx.new(|cx|{let mut f=TextField::new(crate::settings::tr("工作表名称 / Sheet name", "Sheet name"),cx);f.set_text(&original,cx);f.select_all_text(cx);f});
        let sub=cx.subscribe_in(&name,window,|v,_,ev:&TextFieldEvent,window,cx|match ev {
            TextFieldEvent::Submit=>v.apply_rename_sheet(window,cx),
            TextFieldEvent::Cancel=>v.close_dlg(window,cx),
            TextFieldEvent::Changed=>{if let Some(Dlg::RenameSheet(d))=&mut v.dlg {d.error=None;}cx.notify();},
            _=>{},
        });
        self._subs.push(sub);self.dlg=Some(Dlg::RenameSheet(RenameSheetDialog{sheet,original,name:name.clone(),error:None}));window.focus(&name.focus_handle(cx));cx.notify();
    }

    pub(super) fn apply_rename_sheet(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(Dlg::RenameSheet(d))=&self.dlg else{return;};let (sheet,original,name)=(d.sheet,d.original.clone(),d.name.read(cx).text.clone());
        if self.wb.sheet_name(sheet).as_deref()!=Some(original.as_str()) {if let Some(Dlg::RenameSheet(d))=&mut self.dlg {d.error=Some(errors::sheet_rename("Invalid sheet index"));}cx.notify();return;}
        if name==original {self.close_dlg(window,cx);return;}
        match self.wb.rename_sheet(sheet,&name) {
            Ok(())=>{self.close_dlg(window,cx);self.changed(cx);},
            Err(e)=>{if let Some(Dlg::RenameSheet(d))=&mut self.dlg {d.error=Some(errors::sheet_rename(&e));}cx.notify();},
        }
    }

    pub(super) fn rename_sheet_dialog(&self,_cx:&mut Context<Self>)->AnyElement {
        let Some(Dlg::RenameSheet(d))=&self.dlg else{return div().into_any_element();};
        div().w_full().min_w_0().flex().flex_col().gap(px(8.)).text_size(px(12.))
            .child(div().text_color(fluent::text_secondary()).child(crate::settings::tr("工作表名称", "Sheet name")))
            .child(div().w_full().min_w_0().h(px(30.)).px(px(6.)).flex().items_center().border_1().border_color(fluent::stroke()).rounded(px(4.)).child(d.name.clone()))
            .when_some(d.error.clone(),|e,error|e.child(errors::inline(error)))
            .into_any_element()
    }

    pub fn open_names(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.commit(cx);
        let name=cx.new(|cx|TextField::new("名称 / Name",cx));
        let refers=cx.new(|cx| {let mut f=TextField::new("引用位置 / Refers to",cx);f.set_text(&format!("={}",self.wb.selection_reference()),cx);f});
        for field in [&name,&refers] {
            self._subs.push(cx.subscribe_in(field,window,|v,_,ev:&TextFieldEvent,w,cx|match ev {
                TextFieldEvent::Submit=>v.apply_name(w,cx),
                TextFieldEvent::Cancel=>v.close_dlg(w,cx),
                TextFieldEvent::Changed=>{if let Some(Dlg::Names(d))=&mut v.dlg {d.error=None;}cx.notify();},
                _=>{},
            }));
        }
        self.dlg=Some(Dlg::Names(NamesDialog {name:name.clone(),refers,scope:None,old:None,error:None}));
        window.focus(&name.focus_handle(cx));cx.notify();
    }

    fn name_form(&mut self,item:Option<(String,Option<u32>,String)>,window:&mut Window,cx:&mut Context<Self>) {
        let Some(Dlg::Names(d))=&mut self.dlg else {return;};
        let (name,scope,formula)=item.clone().unwrap_or_else(||(String::new(),None,self.wb.selection_reference()));
        d.name.update(cx,|f,cx|f.set_text(&name,cx));d.refers.update(cx,|f,cx|f.set_text(&format!("={formula}"),cx));
        d.scope=scope;d.old=item.map(|n|(n.0,n.1));d.error=None;window.focus(&d.name.focus_handle(cx));cx.notify();
    }

    pub(super) fn apply_name(&mut self,_window:&mut Window,cx:&mut Context<Self>) {
        let Some(Dlg::Names(d))=&self.dlg else {return;};
        let (name,scope,formula,old)=(d.name.read(cx).text.trim().to_string(),d.scope,d.refers.read(cx).text.clone(),d.old.clone());
        match self.wb.set_defined_name(old.as_ref().map(|n|(n.0.as_str(),n.1)),&name,scope,&formula) {
            Ok(())=>{if let Some(Dlg::Names(d))=&mut self.dlg {d.old=Some((name,scope));d.error=None;}self.changed(cx);},
            Err(e)=>{if let Some(Dlg::Names(d))=&mut self.dlg {d.error=Some(errors::defined_name(&e));}cx.notify();},
        }
    }

    fn delete_name(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(Dlg::Names(d))=&self.dlg else {return;};let Some((name,scope))=d.old.clone() else {return;};
        match self.wb.remove_defined_name(&name,scope) {
            Ok(())=>{self.changed(cx);self.name_form(None,window,cx);},
            Err(e)=>{if let Some(Dlg::Names(d))=&mut self.dlg {d.error=Some(errors::defined_name(&e));}cx.notify();},
        }
    }

    pub(super) fn submit_name_box(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let input=self.name_field.read(cx).text.clone();
        match self.wb.name_box(&input) {
            Ok((range,created))=>{
                if created {self.changed(cx);}
                let _=self.wb.model.set_selected_sheet(range.sheet);self.select2(range.first,range.last,true,cx);
                self.name_error=false;self.note=None;window.focus(&self.field.focus_handle(cx));
            }
            Err(e)=>{self.name_error=true;self.note=Some(e.into());cx.notify();},
        }
    }

    pub(super) fn names_dialog(&self,cx:&mut Context<Self>) -> AnyElement {
        let Some(Dlg::Names(d))=&self.dlg else {return div().into_any_element();};
        let sheets=self.wb.sheet_names();let current=d.scope;let accent=fluent::accent(Family::Sheet);
        let mut scopes=vec![(None,crate::settings::tr("工作簿","Workbook").to_string())];scopes.extend(sheets.iter().enumerate().map(|(i,s)|(Some(i as u32),s.clone())));
        let scope=scopes.into_iter().enumerate().map(|(i,(scope,label))|div().id(("name-scope",i)).px(px(8.)).py(px(3.)).rounded(px(4.)).border_1().border_color(if current==scope {accent} else {fluent::stroke()}).cursor_pointer().child(label).on_click(cx.listener(move |v,_,_,cx|{if let Some(Dlg::Names(d))=&mut v.dlg {d.scope=scope;d.error=None;}cx.notify();})).into_any_element()).collect::<Vec<_>>();
        let entries=self.wb.defined_names();let empty=entries.is_empty();
        let rows=entries.into_iter().enumerate().map(|(i,item)| {
            let scope=item.1.and_then(|i|sheets.get(i as usize).cloned()).unwrap_or_else(||crate::settings::tr("工作簿","Workbook").into());
            div().id(("defined-name",i)).w_full().min_w_0().flex().gap(px(8.)).items_center().border_b_1().border_color(fluent::divider()).py(px(5.))
                .child(div().w(px(120.)).flex_none().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(item.0.clone()))
                .child(div().w(px(85.)).flex_none().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(scope))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(item.2.clone()))
                .child(crate::ui::secondary_button("edit-name","编辑 / Edit").on_click(cx.listener(move |v,_,w,cx|v.name_form(Some(item.clone()),w,cx)))).into_any_element()
        }).collect::<Vec<_>>();
        let bx=|f:&Entity<TextField>|div().w_full().min_w_0().h(px(28.)).px(px(6.)).flex().items_center().border_1().border_color(fluent::stroke()).rounded(px(4.)).overflow_hidden().child(f.clone());
        let row=|title:&'static str,body:AnyElement|div().w_full().min_w_0().flex().gap(px(8.)).items_center().child(div().w(px(112.)).flex_none().text_color(fluent::text_secondary()).child(title)).child(div().flex_1().min_w_0().child(body)).into_any_element();
        div().w_full().min_w_0().flex().flex_col().gap(px(10.)).text_size(px(12.))
            .child(div().w_full().min_w_0().flex().gap(px(8.)).child(div().w(px(120.)).flex_none().child("名称 / Name")).child(div().w(px(85.)).flex_none().child("作用域 / Scope")).child(div().flex_1().min_w_0().child("引用位置 / Refers to")))
            .child(div().id("defined-name-list").w_full().min_w_0().max_h(px(180.)).overflow_y_scroll().children(rows).when(empty,|d|d.child("无定义名称 / No defined names")))
            .child(div().w_full().min_w_0().flex().flex_wrap().gap(px(8.)).child(crate::ui::secondary_button("new-name","新建 / New").on_click(cx.listener(|v,_,w,cx|v.name_form(None,w,cx)))).when(d.old.is_some(),|e|e.child(crate::ui::secondary_button("delete-name","删除 / Delete").on_click(cx.listener(|v,_,w,cx|v.delete_name(w,cx))))))
            .child(row("名称 / Name",bx(&d.name).into_any_element()))
            .child(row("作用域 / Scope",div().flex().flex_wrap().gap(px(4.)).children(scope).into_any_element()))
            .child(row("引用位置 / Refers to",bx(&d.refers).into_any_element()))
            .when_some(d.error.clone(),|e,error|e.child(errors::inline(error)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn name_manager_is_in_formulas_and_search_commands() {
        let ribbon=super::ribbon::ribbon();
        let tab=ribbon.tabs.iter().find(|t|t.zh=="公式").unwrap();
        assert!(tab.groups.iter().any(|g|g.zh=="定义名称"));
        let command=ribbon.commands().into_iter().find(|c|c.id=="sh-name-manager").unwrap();
        assert_eq!(command.zh,"名称管理器");assert_eq!(command.en,"Name Manager");
        assert!(ribbon.infos().iter().any(|c|c.id=="sh-name-manager"));
        let insert=ribbon.tabs.iter().find(|t|t.zh=="插入").unwrap();assert!(insert.groups.iter().any(|g|g.zh=="工作表"));
        let rename=ribbon.commands().into_iter().find(|c|c.id=="sh-rename-sheet").unwrap();assert_eq!(rename.en,"Rename sheet");assert!(ribbon.infos().iter().any(|c|c.id=="sh-rename-sheet"));
    }
}
