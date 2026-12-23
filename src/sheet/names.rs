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
        if self.refuse(super::protect_ui::Guard::Structure, cx) { return; }
        if self.dlg.is_some(){return;}
        let Some(original)=self.wb.sheet_name(sheet) else {return;};
        if !self.settle(cx) { return }
        let name=cx.new(|cx|{let mut f=TextField::new(crate::settings::tr("工作表名称", "Sheet name"),cx);f.set_text(&original,cx);f.select_all_text(cx);f});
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
        div().w_full().min_w_0().flex().flex_col().gap(px(10.))
            .child(crate::fd::field(crate::settings::tr("工作表名称", "Sheet name"),crate::fd::input(&d.name)))
            .when_some(d.error.clone(),|e,error|e.child(crate::fd::error(error)))
            .into_any_element()
    }

    pub fn open_names(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if !self.settle(cx) { return }
        let name=cx.new(|cx|TextField::new(crate::settings::tr("名称","Name"),cx));
        let refers=cx.new(|cx| {let mut f=TextField::new(crate::settings::tr("引用位置","Refers to"),cx);f.set_text(&format!("={}",self.wb.selection_reference()),cx);f});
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
                if range.sheet!=self.sheet() {self.show_sheet(range.sheet);}self.select2(range.first,range.last,true,cx);
                self.name_error=false;self.note=None;window.focus(&self.field.focus_handle(cx));
            }
            Err(e)=>{self.name_error=true;self.note=Some(e.into());cx.notify();},
        }
    }

    pub(super) fn names_dialog(&self,cx:&mut Context<Self>) -> AnyElement {
        let Some(Dlg::Names(d))=&self.dlg else {return div().into_any_element();};
        let tr=crate::settings::tr;
        let sheets=self.wb.sheet_names();let current=d.scope;
        let mut scopes=vec![(None,tr("工作簿","Workbook").to_string())];scopes.extend(sheets.iter().enumerate().map(|(i,s)|(Some(i as u32),s.clone())));
        let scope=scopes.into_iter().enumerate().map(|(i,(scope,label))|crate::fd::chip(("name-scope",i),label,current==scope,Family::Sheet).on_click(cx.listener(move |v,_,_,cx|{if let Some(Dlg::Names(d))=&mut v.dlg {d.scope=scope;d.error=None;}cx.notify();})).into_any_element()).collect::<Vec<_>>();
        let entries=self.wb.defined_names();let empty=entries.is_empty();
        let editing=d.old.clone();
        let cols=|a:AnyElement,b:AnyElement,c:AnyElement,d_:AnyElement|div().w_full().min_w_0().flex().gap(px(8.)).items_center().child(div().w(px(130.)).flex_none().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(a)).child(div().w(px(90.)).flex_none().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(b)).child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(c)).child(div().w(px(64.)).flex_none().flex().justify_end().child(d_));
        let rows=entries.into_iter().enumerate().map(|(i,item)| {
            let scope=item.1.and_then(|i|sheets.get(i as usize).cloned()).unwrap_or_else(||tr("工作簿","Workbook").into());
            let on=editing.as_ref().is_some_and(|o|o.0==item.0&&o.1==item.1);
            div().id(("defined-name",i)).px(px(8.)).py(px(4.)).rounded(px(4.)).when(on,|d|d.bg(fluent::accent_soft(Family::Sheet))).hover(|s|s.bg(fluent::hover()))
                .child(cols(item.0.clone().into_any_element(),div().text_color(fluent::text_secondary()).child(scope).into_any_element(),div().text_color(fluent::text_secondary()).child(item.2.clone()).into_any_element(),crate::fd::subtle(("edit-name",i),"edit",tr("编辑","Edit")).on_click(cx.listener(move |v,_,w,cx|v.name_form(Some(item.clone()),w,cx))).into_any_element())).into_any_element()
        }).collect::<Vec<_>>();
        let head=div().px(px(8.)).text_size(px(12.)).text_color(fluent::text_secondary()).child(cols(tr("名称","Name").into_any_element(),tr("作用域","Scope").into_any_element(),tr("引用位置","Refers to").into_any_element(),div().into_any_element()));
        div().w_full().min_w_0().flex().flex_col().gap(px(10.))
            .child(div().flex().flex_col().rounded(px(4.)).border_1().border_color(fluent::divider()).py(px(4.))
                .child(head).child(crate::fd::divider().my(px(4.)))
                .child(div().id("defined-name-list").w_full().min_w_0().max_h(px(180.)).overflow_y_scroll().px(px(4.)).children(rows).when(empty,|d|d.child(div().px(px(8.)).py(px(10.)).text_color(fluent::text_secondary()).child(tr("还没有定义名称","No defined names"))))))
            .child(div().w_full().min_w_0().flex().flex_wrap().gap(px(4.)).child(crate::fd::subtle("new-name","add",tr("新建","New")).on_click(cx.listener(|v,_,w,cx|v.name_form(None,w,cx)))).when(d.old.is_some(),|e|e.child(crate::fd::subtle("delete-name","delete",tr("删除","Delete")).on_click(cx.listener(|v,_,w,cx|v.delete_name(w,cx))))))
            .child(crate::fd::section(if d.old.is_some() {tr("编辑名称","Edit name")} else {tr("新建名称","New name")}))
            .child(crate::fd::row(tr("名称","Name"),80.,crate::fd::input(&d.name)))
            .child(crate::fd::row(tr("作用域","Scope"),80.,div().flex().flex_wrap().gap(px(4.)).children(scope)))
            .child(crate::fd::row(tr("引用位置","Refers to"),80.,crate::fd::input(&d.refers)))
            .when_some(d.error.clone(),|e,error|e.child(crate::fd::error(error)))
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
