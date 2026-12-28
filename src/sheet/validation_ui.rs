//! 数据验证 dialog and its in-cell list dropdown.

use super::*;
use pureoffice_sheet::{DataValidation, DvErrorStyle, DvKind, DvOperator};

const DV_KINDS: [(&str,&str,DvKind);8]=[
    ("任何值","Any value",DvKind::Any),
    ("整数","Whole number",DvKind::Whole),
    ("小数","Decimal",DvKind::Decimal),
    ("序列","List",DvKind::List),
    ("日期","Date",DvKind::Date),
    ("时间","Time",DvKind::Time),
    ("文本长度","Text length",DvKind::TextLength),
    ("自定义","Custom",DvKind::Custom),
];
const DV_OPS: [(&str,&str,DvOperator);8]=[
    ("介于","between",DvOperator::Between),
    ("不介于","not between",DvOperator::NotBetween),
    ("等于","equal to",DvOperator::Equal),
    ("不等于","not equal to",DvOperator::NotEqual),
    ("大于","greater than",DvOperator::GreaterThan),
    ("小于","less than",DvOperator::LessThan),
    ("大于等于","greater than or equal to",DvOperator::GreaterThanOrEqual),
    ("小于等于","less than or equal to",DvOperator::LessThanOrEqual),
];
const DV_ERRS: [(&str,&str,DvErrorStyle);3]=[
    ("停止","Stop",DvErrorStyle::Stop),
    ("警告","Warning",DvErrorStyle::Warning),
    ("信息","Information",DvErrorStyle::Information),
];

pub struct ValidationAlert {
    pub sheet:u32,
    pub row:i32,
    pub column:i32,
    pub value:String,
    pub message:String,
    pub warning:bool,
}

pub struct DataValidationDialog {
    sheet:u32,
    index:Option<usize>,
    kind:usize,
    op:usize,
    error_style:usize,
    sqref:Entity<TextField>,
    formula1:Entity<TextField>,
    formula2:Entity<TextField>,
    prompt_title:Entity<TextField>,
    prompt:Entity<TextField>,
    error_title:Entity<TextField>,
    error_text:Entity<TextField>,
    allow_blank:bool,
    in_cell_dropdown:bool,
    show_input:bool,
    show_error:bool,
    error:Option<SharedString>,
}

fn kind_index(kind:DvKind)->usize {DV_KINDS.iter().position(|k|k.2==kind).unwrap_or(0)}
fn op_index(op:DvOperator)->usize {DV_OPS.iter().position(|o|o.2==op).unwrap_or(0)}
fn error_index(style:DvErrorStyle)->usize {DV_ERRS.iter().position(|e|e.2==style).unwrap_or(0)}
fn operand_kind(kind:DvKind)->bool {!matches!(kind,DvKind::Any)}
fn operator_used(kind:DvKind)->bool {!matches!(kind,DvKind::Any|DvKind::List|DvKind::Custom)}

fn selection_sqref(wb:&Workbook)->String {
    let (r1,c1,r2,c2)=wb.selection();
    if (r1,c1)==(r2,c2) {format!("{}{}",column_name(c1),r1)} else {format!("{}{}:{}{}",column_name(c1),r1,column_name(c2),r2)}
}

impl SheetView {
    pub fn open_data_validation(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.refuse(super::protect_ui::Guard::Locked, cx) { return; }
        if self.dlg.is_some(){return;}
        if !self.settle(cx) { return }
        let mk=|v:&mut Self,placeholder:&'static str,window:&mut Window,cx:&mut Context<Self>| {
            let f=cx.new(|cx|TextField::new(placeholder,cx));
            let sub=cx.subscribe_in(&f,window,|v,_,ev:&TextFieldEvent,window,cx|match ev {
                TextFieldEvent::Submit=>v.apply_data_validation_public(window,cx),
                TextFieldEvent::Cancel=>v.close_dlg(window,cx),
                TextFieldEvent::Changed=>{if let Some(Dlg::DataValidation(d))=&mut v.dlg {d.error=None;}cx.notify();},
                _=>{},
            });
            v._subs.push(sub);
            f
        };
        let sheet=self.sheet();
        let d=DataValidationDialog {
            sheet,
            index:None,
            kind:1,
            op:0,
            error_style:0,
            sqref:mk(self,"A1:B10",window,cx),
            formula1:mk(self,crate::settings::tr("值或公式","Value or formula"),window,cx),
            formula2:mk(self,crate::settings::tr("第二个值","Second value"),window,cx),
            prompt_title:mk(self,crate::settings::tr("标题","Title"),window,cx),
            prompt:mk(self,crate::settings::tr("输入信息","Input message"),window,cx),
            error_title:mk(self,crate::settings::tr("标题","Title"),window,cx),
            error_text:mk(self,crate::settings::tr("错误信息","Error message"),window,cx),
            allow_blank:true,
            in_cell_dropdown:true,
            show_input:false,
            show_error:true,
            error:None,
        };
        self.dlg=Some(Dlg::DataValidation(d));
        let selected=self.wb.dv_for_selection();
        if let Some((index,rule))=selected {self.dv_form(Some((index,rule)),window,cx);} else {self.dv_form(None,window,cx);}
        cx.notify();
    }

    fn dv_form(&mut self,item:Option<(usize,DataValidation)>,window:&mut Window,cx:&mut Context<Self>) {
        let Some(Dlg::DataValidation(d))=&mut self.dlg else{return;};
        let selection=selection_sqref(&self.wb);
        let rule=item.as_ref().map(|(_,r)|r.clone()).unwrap_or_else(||DataValidation{sqref:selection,kind:DvKind::Whole,formula1:Some("".into()),formula2:Some("".into()),allow_blank:true,show_error:true,..Default::default()});
        d.index=item.map(|(i,_)|i);
        d.kind=kind_index(rule.kind);d.op=op_index(rule.operator);d.error_style=error_index(rule.error_style);
        d.allow_blank=rule.allow_blank;d.in_cell_dropdown=rule.in_cell_dropdown;d.show_input=rule.show_input;d.show_error=rule.show_error;d.error=None;
        for (field,text) in [
            (&d.sqref,rule.sqref),
            (&d.formula1,rule.formula1.unwrap_or_default()),
            (&d.formula2,rule.formula2.unwrap_or_default()),
            (&d.prompt_title,rule.prompt_title),
            (&d.prompt,rule.prompt),
            (&d.error_title,rule.error_title),
            (&d.error_text,rule.error),
        ] {field.update(cx,|f,cx|f.set_text(&text,cx));}
        window.focus(&d.formula1.focus_handle(cx));cx.notify();
    }

    fn dv_rule_from_form(&self,d:&DataValidationDialog,cx:&App)->DataValidation {
        let kind=DV_KINDS[d.kind].2;
        let operator=DV_OPS[d.op].2;
        let text=|f:&Entity<TextField>|f.read(cx).text.trim().to_string();
        let opt=|f:&Entity<TextField>|{let s=text(f);(!s.is_empty()).then_some(s)};
        DataValidation{
            sqref:text(&d.sqref),
            kind,
            operator,
            formula1:if operand_kind(kind){opt(&d.formula1)}else{None},
            formula2:if operand_kind(kind)&&operator_used(kind)&&operator.needs_two(){opt(&d.formula2)}else{None},
            allow_blank:d.allow_blank,
            in_cell_dropdown:d.in_cell_dropdown,
            show_input:d.show_input,
            prompt_title:text(&d.prompt_title),
            prompt:text(&d.prompt),
            show_error:d.show_error,
            error_style:DV_ERRS[d.error_style].2,
            error_title:text(&d.error_title),
            error:text(&d.error_text),
        }
    }

    pub(super) fn apply_data_validation_public(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(Dlg::DataValidation(d))=&self.dlg else{return;};
        let (sheet,index)=(d.sheet,d.index);
        let rule=self.dv_rule_from_form(d,cx);
        let result=match index {
            Some(index)=>self.wb.dv_update(sheet,index,rule),
            None=>self.wb.dv_add(sheet,rule),
        };
        match result {
            Ok(())=>{self.close_dlg(window,cx);self.changed(cx);},
            Err(e)=>{if let Some(Dlg::DataValidation(d))=&mut self.dlg {d.error=Some(errors::data_validation(&e));}cx.notify();},
        }
    }

    fn delete_data_validation(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(Dlg::DataValidation(d))=&self.dlg else{return;};
        let Some(index)=d.index else{return;};
        let sheet=d.sheet;
        match self.wb.dv_delete(sheet,index) {
            Ok(())=>{self.close_dlg(window,cx);self.changed(cx);},
            Err(e)=>{if let Some(Dlg::DataValidation(d))=&mut self.dlg {d.error=Some(errors::data_validation(&e));}cx.notify();},
        }
    }

    pub fn clear_data_validation(&mut self,cx:&mut Context<Self>) {
        let removed=self.wb.dv_clear_selection();
        if removed>0 {
            if let Some(Dlg::DataValidation(d))=&mut self.dlg {d.index=None;}
            self.note=Some(crate::localized_format!("已清除 {} 条数据验证","Cleared {} data validation rules",removed).into());
            self.changed(cx);
        } else {
            self.note=Some(crate::settings::tr("所选区域没有数据验证","No data validation in the selection").into());
            cx.notify();
        }
    }

    pub(super) fn data_validation_dialog(&self,cx:&mut Context<Self>)->AnyElement {
        let Some(Dlg::DataValidation(d))=&self.dlg else{return div().into_any_element();};
        let tr=crate::settings::tr;
        let kind=DV_KINDS[d.kind].2;
        let op=DV_OPS[d.op].2;
        let kind_chips=DV_KINDS.iter().enumerate().map(|(i,(zh,en,_))|crate::fd::chip(("dv-kind",i),tr(zh,en),i==d.kind,Family::Sheet).debug_selector(move ||format!("dv-kind-{i}")).on_click(cx.listener(move |v,_,_,cx|{if let Some(Dlg::DataValidation(d))=&mut v.dlg {d.kind=i;d.error=None;}cx.notify();})).into_any_element()).collect::<Vec<_>>();
        let op_chips=DV_OPS.iter().enumerate().map(|(i,(zh,en,_))|crate::fd::chip(("dv-op",i),tr(zh,en),i==d.op,Family::Sheet).debug_selector(move ||format!("dv-op-{i}")).on_click(cx.listener(move |v,_,_,cx|{if let Some(Dlg::DataValidation(d))=&mut v.dlg {d.op=i;d.error=None;}cx.notify();})).into_any_element()).collect::<Vec<_>>();
        let err_chips=DV_ERRS.iter().enumerate().map(|(i,(zh,en,_))|crate::fd::segment(("dv-error-style",i),tr(zh,en),i==d.error_style,Family::Sheet).debug_selector(move ||format!("dv-error-style-{i}")).on_click(cx.listener(move |v,_,_,cx|{if let Some(Dlg::DataValidation(d))=&mut v.dlg {d.error_style=i;}cx.notify();})).into_any_element()).collect::<Vec<_>>();
        let checkbox=|id:&'static str,zh:&'static str,en:&'static str,on:bool,bit:u8| {
            crate::fd::checkbox((id,bit as usize),tr(zh,en),on,Family::Sheet).debug_selector(move ||format!("{id}-{bit}")).on_click(cx.listener(move |v,_,_,cx|{
                if let Some(Dlg::DataValidation(d))=&mut v.dlg {
                    match bit {0=>d.allow_blank= !d.allow_blank,1=>d.in_cell_dropdown= !d.in_cell_dropdown,2=>d.show_input= !d.show_input,3=>d.show_error= !d.show_error,_=>{}}
                }
                cx.notify();
            })).into_any_element()
        };
        let rules=self.wb.dv_list(d.sheet);
        let editing=d.index;
        let rows=rules.iter().cloned().enumerate().map(|(i,rule)| {
            let clicked=rule.clone();
            let on=editing==Some(i);
            let kind_label=tr(DV_KINDS[kind_index(rule.kind)].0,DV_KINDS[kind_index(rule.kind)].1).to_string();
            div().id(("dv-rule",i)).px(px(8.)).py(px(5.)).rounded(px(4.)).cursor_pointer().when(on,|d|d.bg(fluent::accent_soft(Family::Sheet))).hover(|s|s.bg(fluent::hover()))
                .on_click(cx.listener(move |v,_,w,cx|v.dv_form(Some((i,clicked.clone())),w,cx)))
                .child(div().flex().items_center().gap(px(8.)).min_w_0()
                    .child(div().w(px(130.)).flex_none().overflow_hidden().whitespace_nowrap().text_ellipsis().child(rule.sqref.clone()))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(fluent::text_secondary()).child(kind_label)))
                .into_any_element()
        }).collect::<Vec<_>>();
        let mut body=div().w_full().min_w_0().flex().flex_col().gap(px(12.))
            .child(crate::fd::section(tr("已有规则","Existing rules")))
            .child(div().flex().flex_col().rounded(px(4.)).border_1().border_color(fluent::divider()).py(px(4.)).max_h(px(120.)).id("dv-rules").overflow_y_scroll().children(rows).when(rules.is_empty(),|d|d.child(div().px(px(8.)).py(px(8.)).text_color(fluent::text_secondary()).child(tr("这张工作表还没有数据验证","No data validation on this sheet")))))
            .child(div().flex().flex_wrap().gap(px(4.))
                .child(crate::fd::subtle("dv-new","add",tr("新建","New")).on_click(cx.listener(|v,_,w,cx|v.dv_form(None,w,cx))))
                .child(crate::fd::subtle("dv-delete","delete",tr("删除所选规则","Delete selected")).debug_selector(||"dv-delete".to_string()).when(d.index.is_some(),|b|b.on_click(cx.listener(|v,_,w,cx|v.delete_data_validation(w,cx)))).when(d.index.is_none(),|b|b.opacity(0.45)))
                .child(crate::fd::subtle("dv-clear-selection","dismiss",tr("清除所选区域","Clear selection")).on_click(cx.listener(|v,_,_,cx|v.clear_data_validation(cx)))))
            .child(crate::fd::section(tr("验证条件","Validation criteria")))
            .child(crate::fd::row(tr("应用范围","Applies to"),80.,crate::fd::input(&d.sqref)))
            .child(crate::fd::field(tr("允许","Allow"),div().flex().flex_wrap().gap(px(5.)).children(kind_chips)))
            .when(operand_kind(kind),|e|e.child(crate::fd::row(if matches!(kind,DvKind::List){tr("来源","Source")}else if matches!(kind,DvKind::Custom){tr("公式","Formula")}else{tr("值 / 公式","Value / formula")},80.,crate::fd::input(&d.formula1))))
            .when(operator_used(kind),|e|e.child(crate::fd::field(tr("条件","Operator"),div().flex().flex_wrap().gap(px(5.)).children(op_chips))))
            .when(operator_used(kind)&&op.needs_two(),|e|e.child(crate::fd::row(tr("第二个值","Second value"),80.,crate::fd::input(&d.formula2))))
            .child(div().flex().flex_wrap().gap_x(px(18.)).gap_y(px(4.)).child(checkbox("dv-allow-blank","允许空白","Allow blank",d.allow_blank,0)).when(matches!(kind,DvKind::List),|e|e.child(checkbox("dv-dropdown","提供单元格下拉箭头","In-cell dropdown",d.in_cell_dropdown,1))))
            .child(crate::fd::hint(if matches!(kind,DvKind::List){tr("序列来源可用英文逗号分隔的字面量（\"红,蓝\"）或单元格区域（$D$1:$D$4）。","Use a comma-separated literal list (\"red,blue\") or a cell range ($D$1:$D$4).")}else if matches!(kind,DvKind::Custom){tr("自定义公式按应用区域左上角单元格书写，其余单元格按相对引用偏移。","Write the custom formula for the top-left cell of the range; other cells shift relative references.")}else{tr("值可直接输入，也可输入以 = 开头的公式。日期用 yyyy-mm-dd，时间用 h:mm。","Enter values directly, or formulas starting with =. Use yyyy-mm-dd dates and h:mm times.")}))
            .child(crate::fd::section(tr("输入信息","Input message")))
            .child(checkbox("dv-show-input","选定单元格时显示输入信息","Show input message when cell is selected",d.show_input,2))
            .when(d.show_input,|e| {
                e.child(crate::fd::row(tr("标题","Title"),80.,crate::fd::input(&d.prompt_title)))
                    .child(crate::fd::row(tr("内容","Message"),80.,crate::fd::input(&d.prompt)))
            })
            .child(crate::fd::section(tr("出错警告","Error alert")))
            .child(checkbox("dv-show-error","输入无效数据时显示出错警告","Show error alert after invalid data is entered",d.show_error,3))
            .when(d.show_error,|e| {
                e.child(crate::fd::field(tr("样式","Style"),div().flex().child(crate::fd::segments().children(err_chips))))
                    .child(crate::fd::row(tr("标题","Title"),80.,crate::fd::input(&d.error_title)))
                    .child(crate::fd::row(tr("内容","Message"),80.,crate::fd::input(&d.error_text)))
            })
            .when_some(d.error.clone(),|e,error|e.child(crate::fd::error(error)));
        body=body.child(crate::fd::hint(tr("“停止”拒绝输入；“警告”和“信息”会询问是否保留输入。","Stop rejects input; Warning and Information ask whether to keep the entry.")));
        body.into_any_element()
    }

    /// The list choices under a validation dropdown arrow at grid position.
    pub(super) fn dv_menu_el(&mut self,row:i32,col:i32,x:f32,y:f32,window:&mut Window,cx:&mut Context<Self>)->AnyElement {
        let vp=window.viewport_size();
        let values=self.wb.dv_list_values(self.sheet(),row,col);
        let group:SharedString="dv".into();
        let backdrop=deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.),px(0.))).child(
            div().id("dv-backdrop").occlude().w(vp.width).h(vp.height).on_mouse_down(MouseButton::Left,cx.listener(|v,_,_,cx|{v.dv_menu=None;cx.notify();})),
        )).with_priority(1);
        let rows=values.into_iter().enumerate().map(|(i,value)| {
            crate::ui::menu_row(("dv-value",i as u32),group.clone()).child(div().text_size(px(13.)).whitespace_nowrap().overflow_hidden().text_color(fluent::text()).child(value.clone()))
                .on_click(cx.listener(move |v,_,_,cx|v.choose_dv_value(row,col,value.clone(),cx))).into_any_element()
        }).collect::<Vec<_>>();
        let panel=deferred(anchored().snap_to_window_with_margin(px(8.)).child(
            div().bg(fluent::surface()).border_1().border_color(fluent::divider()).rounded(px(8.)).shadow_lg().text_color(fluent::text()).id("dv-panel").occlude().mt(px(2.)).py(px(4.)).w(px(190.)).child(div().id("dv-list").max_h(px(220.)).overflow_y_scroll().children(rows)),
        )).with_priority(2);
        div().absolute().left(px(x)).top(px(y)).size(px(0.)).child(backdrop).child(panel).into_any_element()
    }

    pub(super) fn accept_validation_alert(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(Dlg::ValidationAlert(alert))=&self.dlg else{return;};
        let (sheet,row,column,value,message)=(alert.sheet,alert.row,alert.column,alert.value.clone(),alert.message.clone());
        self.close_dlg(window,cx);
        match self.wb.evaluate_once(|w|w.model.set_user_input(sheet,row,column,&value)) {
            Ok(())=>{self.changed(cx);self.note_input(message);},
            Err(e)=>self.note_input(e),
        }
        cx.notify();
    }

    fn choose_dv_value(&mut self,row:i32,col:i32,value:String,cx:&mut Context<Self>) {
        self.dv_menu=None;
        let sheet=self.sheet();
        let value=self.wb.dv_choice_input(sheet,row,col,&value);
        match submit_cell_input(&mut self.wb,sheet,row,col,&value) {
            Ok(warning)=>{self.changed(cx);if let Some(warning)=warning {self.note_input(warning);}},
            Err(e)=>self.note_input(e),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{DV_KINDS,error_index,kind_index,op_index,operator_used};
    use pureoffice_sheet::{DvErrorStyle,DvKind,DvOperator};

    #[test]
    fn localized_kind_and_operator_tables_cover_ooxml_kinds() {
        assert_eq!(DV_KINDS.len(),8);
        assert_eq!(kind_index(DvKind::TextLength),6);
        assert_eq!(op_index(DvOperator::NotBetween),1);
        assert_eq!(error_index(DvErrorStyle::Information),2);
        assert!(!operator_used(DvKind::List));
        assert!(operator_used(DvKind::Whole));
    }

    /// What was said about a refused value goes with the next accepted one, or another sheet.
    #[gpui::test]
    fn a_refusal_goes_once_a_value_is_accepted(cx:&mut gpui::TestAppContext) {
        use gpui::Focusable as _;
        cx.update(crate::input::bind_keys);cx.update(super::super::bind_keys);
        let mut wb=pureoffice_sheet::Workbook::new("dv");wb.model.new_sheet().unwrap();wb.model.set_selected_sheet(0).unwrap();
        wb.dv_add(0,pureoffice_sheet::DataValidation {sqref:"A1".into(),kind:DvKind::Whole,operator:DvOperator::Between,formula1:Some("1".into()),formula2:Some("3".into()),show_error:true,..Default::default()}).unwrap();
        let (view,cx)=cx.add_window_view(|window,cx|super::super::SheetView::build(wb,None,"dv".into(),window,cx));
        cx.simulate_resize(gpui::size(gpui::px(1000.),gpui::px(700.)));
        let enter=|cx:&mut gpui::VisualTestContext,text:&str| {
            cx.update(|window,app|view.update(app,|v,cx| {v.wb.select((1,1),(1,1));window.focus(&v.field.focus_handle(cx));}));
            cx.update(|window,app|window.draw(app).clear());
            cx.simulate_input(text);cx.simulate_keystrokes("enter");
            view.read_with(cx,|v,_|(v.note.is_some(),v.wb.model.get_formatted_cell_value(0,1,1).unwrap()))
        };
        assert_eq!(enter(cx,"4"),(true,String::new()));
        assert_eq!(enter(cx,"2"),(false,"2".into()));
        assert!(enter(cx,"4").0);
        view.update(cx,|v,_| {v.show_sheet(1);assert!(v.note.is_none());v.show_sheet(0);assert!(v.note.is_none());
            v.note=Some("别的 / other".into());v.show_sheet(1);assert!(v.note.is_some(),"only what was said about the entry goes");});
    }
}
