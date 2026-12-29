//! 表格: the spreadsheet component. The grid draws only the visible cells
//! of IronCalc's model; one hidden [`TextField`] keeps keyboard focus the
//! whole time, so typing (IME included) starts editing the active cell the
//! way Excel and WPS do, while navigation keys are caught before it.
//!
//! compile-clean 2026-11-09 (task-28 UI: 自动筛选 / 填充柄 / 条件格式 / 选择性粘贴)

mod ribbon;
mod scans;
mod analysis;
mod names;
mod errors;
mod validation_ui;
mod comments_ui;
mod format_ui;
mod functions;
mod sheets_ui;
mod tools_ui;
mod links_ui;
mod ext;
mod painter;
mod drawings_ui;
mod layout_ui;
mod protect_ui;
mod outline_ui;
mod tables_ui;
mod audit_ui;
mod whatif_ui;
mod sparklines_ui;
mod slicers_ui;
mod split_ui;
mod calc_ui;
mod pagebreak_ui;
mod spell_ui;
use protect_ui::Guard;
pub(crate) mod print;
pub(crate) mod borders;
pub(crate) mod text;
pub(crate) mod spill;
use borders::{BorderRect, BorderSide};
#[cfg(test)]
use borders::cell_border_rect;

use crate::fluent;
use crate::input::{self as field, TextField, TextFieldEvent};
use crate::office::{DocCommand, DocOpen, DocView, DocViewEvent};
use gpui::{prelude::FluentBuilder, *};
use pureoffice_opc::{Family, FileKind};
use pureoffice_sheet::{Clip, DataValidation, DvErrorStyle, Edges, Workbook, calc, column_name, history::WorkbookHistory, time_serial_input};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

const HEAD_H: f32 = 24.;
const ROW_HEAD_W: f32 = 46.;
const TABS_H: f32 = 30.;
const FORMULA_H: f32 = 30.;
fn manager_dialog_width(viewport:f32)->f32 {(viewport-80.).clamp(0.,640.)}
fn sheet_dialog_max_height(viewport_height:Pixels,_manager:bool)->Pixels {(viewport_height-px(200.)).max(px(0.))}
/// cellIs 规则的条件 (→ `ValueOperator` in apply_cf) and the 自定义筛选's;
/// the last entry is the 公式 rule (op index 6).
const CF_OPS: [(&str, &str); 9] = [("大于", ">"), ("小于", "<"), ("等于", "="), ("介于", "between"), ("大于等于", ">="), ("小于等于", "<="), ("使用公式", "Use formula"), ("不等于", "<>"), ("不介于", "not between")];
const F_OPS: [(&str, &str); 10] = [("大于", ">"), ("小于", "<"), ("等于", "="), ("大于等于", ">="), ("小于等于", "<="), ("不等于", "≠"), ("前 N 项", "Top N"), ("后 N 项", "Bottom N"), ("前 N %", "Top N %"), ("后 N %", "Bottom N %")];
/// 突出显示 presets (fill, font; Excel's light fill / dark text sets).
const CF_PRESETS: [(&str, &str, Option<u32>, Option<u32>); 4] = [
    ("浅红填充色深红色文本", "Light red fill, dark red text", Some(0xFFC7CE), Some(0x9C0006)),
    ("黄填充色深黄色文本", "Yellow fill, dark yellow text", Some(0xFFEB9C), Some(0x9C6500)),
    ("绿填充色深绿色文本", "Green fill, dark green text", Some(0xC6EFCE), Some(0x006100)),
    ("红色文本", "Red text only", None, Some(0x9C0006)),
];
/// IronCalc's default sizes in px (`constants.rs`, not re-exported).
const DEF_ROW_H: f64 = 25.;
const DEF_COL_W: f64 = 90.;

fn save_as_ext(kind: FileKind, has_macros: bool, needs_xlsx: bool) -> &'static str {
    if has_macros {"xlsm"} else if kind.writable() && !needs_xlsx {kind.ext()} else {"xlsx"}
}

fn backup_kind(has_macros: bool) -> FileKind {
    if has_macros {FileKind::Xlsm} else {FileKind::Xlsx}
}

fn backup_ext(has_macros: bool) -> &'static str {
    if has_macros {"xlsm"} else {"xlsx"}
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// The cell is selected; typing replaces it.
    Ready,
    /// Typing into the cell: arrows commit and move.
    Enter,
    /// F2 / double-click: arrows move the caret.
    Edit,
}

pub struct SheetView {
    pub wb: Workbook,
    history: WorkbookHistory,
    pub field: Entity<TextField>,
    name_field: Entity<TextField>,
    name_error: bool,
    pub mode: Mode,
    pub path: Option<PathBuf>,
    pub title: String,
    pub dirty: bool,
    saver: crate::saving::Saver,
    pub ribbon: crate::ribbon::RibbonState,
    pub zoom: f32,
    dragging: bool,
    anchor: (i32, i32),
    clip: Option<(Clip, bool)>,
    wheel: (f32, f32),
    /// The grid's visible size, from the last frame.
    grid_size: (f32, f32),
    /// A message for the status line (import notes, errors).
    pub note: Option<SharedString>,
    /// Open password for the next save (标题栏 › 加密); xlsx family only.
    pub protection: crate::crypt::ProtectionState,
    /// 查找和替换 bar: (find, replace with).
    find: Option<(Entity<TextField>, Entity<TextField>)>,
    /// The last color a 字体颜色 / 填充颜色 face applies.
    pub font_color: u32,
    pub fill_color: u32,
    /// The open 自动筛选 dropdown: the column it belongs to.
    filter_menu: Option<i32>,
    /// The open validation list dropdown: its cell.
    dv_menu: Option<(i32, i32)>,
    /// Fill-handle drag in progress: the cell under the pointer.
    filling: Option<(i32, i32)>,
    /// The open 条件格式 / 自定义筛选 dialog (fields created on open).
    dlg: Option<Dlg>,
    chart_index: Option<usize>,
    chart_drag: Option<analysis::ChartDrag>,
    grid_origin: Rc2,
    /// 批注: the author new notes get, the cell under the pointer, and
    /// 显示所有批注.
    comment_author: String,
    hover_cell: Option<(i32, i32)>,
    pub show_comments: bool,
    /// The open sheet-tab context menu: its sheet and where it opened.
    tab_menu: Option<(u32, Point<Pixels>)>,
    /// View state of the later 表格 features (格式刷, drawings, 审核 …).
    x: ext::ViewExt,
    _subs: Vec<Subscription>,
}

/// A modal dialog over the grid; its TextFields hold the rule's operands.
pub enum Dlg {
    Names(names::NamesDialog),
    RenameSheet(names::RenameSheetDialog),
    CfManager(CfManagerDialog),
    /// cellIs 规则: (条件, 值1, 值2(between only), preset index).
    CellIs(usize, Entity<TextField>, Entity<TextField>, usize, Option<SharedString>),
    /// 自定义筛选 for column i32: (op index, value field).
    Filter(i32, usize, Entity<TextField>),
    /// 页面设置 for the active sheet.
    PageSetup(PageSetupDlg),
    /// 数据验证 manager/editor.
    DataValidation(validation_ui::DataValidationDialog),
    /// Warning/information confirmation for invalid typed input.
    ValidationAlert(validation_ui::ValidationAlert),
    Pivot(analysis::PivotDialog),
    PivotDelete(String),
    Chart(analysis::ChartDialog),
    Comment(comments_ui::CommentDialog),
    Link(links_ui::LinkDialog),
    Format(format_ui::FormatDialog),
    Function(functions::FunctionDialog),
    Size(sheets_ui::SizeDialog),
    MoveSheet(sheets_ui::MoveSheetDialog),
    Unhide(sheets_ui::UnhideDialog),
    Sort(tools_ui::SortDialog),
    Split(tools_ui::SplitDialog),
    Dedupe(tools_ui::DedupeDialog),
    /// The later features' dialogs (see `ext.rs`).
    X(ext::XDialog),
}

pub struct CfManagerDialog {
    sheet:u32,
    all:bool,
    index:Option<usize>,
    op:usize,
    range:Entity<TextField>,
    formula:Entity<TextField>,
    formula2:Entity<TextField>,
    fill:Entity<TextField>,
    font:Entity<TextField>,
    bold:Option<bool>,
    italic:Option<bool>,
    stop:bool,
    error:Option<SharedString>,
}

/// 页面设置 dialog state: sel indices + the text fields (cm values).
pub struct PageSetupDlg {
    orient: usize,
    paper: usize,
    scale_mode: usize,
    scale: Entity<TextField>,
    fit_w: Entity<TextField>,
    fit_h: Entity<TextField>,
    m_top: Entity<TextField>,
    m_bottom: Entity<TextField>,
    m_left: Entity<TextField>,
    m_right: Entity<TextField>,
    m_head: Entity<TextField>,
    m_foot: Entity<TextField>,
    opts: usize, // bit0 grid, bit1 headings, bit2 hCenter, bit3 vCenter
}

const PAPERS: &[(&str, &str, i32)] = &[("A4", "A4", 9), ("A3", "A3", 8), ("Letter", "Letter", 1), ("Legal", "Legal", 5), ("B5", "B5", 13)];

pub fn bind_keys(cx: &mut App) {
    use crate::editor::keymap::{Undo,Redo};
    cx.bind_keys([
        KeyBinding::new("cmd-z",Undo,Some("Sheet")),
        KeyBinding::new("cmd-shift-z",Redo,Some("Sheet")),
        KeyBinding::new("cmd-y",Redo,Some("Sheet")),
    ]);
}
const PS_OPT: &[(&str, &str)] = &[("打印网格线", "Print gridlines"), ("打印行号列号", "Print headings"), ("水平居中", "Horiz. centered"), ("垂直居中", "Vert. centered")];

fn fmt_cm(inch: f64) -> String {
    let cm = inch * 2.54;
    if (cm * 100.).round().fract() < 1e-6 { format!("{}", (cm * 100.).round() / 100.) } else { format!("{cm:.2}") }
}

/// Icon-set CF decorations as text glyphs (no extra svg assets needed).
fn cf_icon_glyph(i: &calc::cf_types::Icon) -> &'static str {
    use calc::cf_types::Icon as I;
    match i {
        I::ArrowUp => "↑", I::ArrowRight => "→", I::ArrowDown => "↓",
        I::ArrowAngleUp => "↗", I::ArrowAngleDown => "↘",
        I::Circle => "●", I::TriangleUp | I::TriangleUpFilled => "▲",
        I::TriangleDown | I::TriangleDownFilled => "▼",
        I::FlatRectangle => "■", I::Rhombus => "◆", I::Flag => "⚑",
        I::Check => "✓", I::Cross => "✗", I::Exclamation => "!",
        I::Star => "★", I::Heart => "♥", I::ThumbsUp => "👍", I::ThumbsDown => "👎",
    }
}

/// One select-chip in the 页面设置 dialog.
fn ps_chip(i: usize, cur: usize, zh: &'static str, en: &'static str, _accent: Hsla, f: impl Fn(&mut PageSetupDlg) + 'static, cx: &mut Context<SheetView>) -> AnyElement {
    crate::fd::segment(("ps", i), crate::settings::tr(zh, en), i == cur, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::PageSetup(d)) = &mut v.dlg { f(d) } cx.notify(); })).into_any_element()
}

/// A row of palette swatches that writes `#RRGGBB` into `field` (and a
/// 无 swatch that clears it): color fields are picked, not typed.
pub(super) fn swatch_row(id: &'static str, field: &Entity<TextField>, cx: &mut Context<SheetView>) -> Div {
    let current = crate::fd::parse_hex(&field.read(cx).text);
    let clear = field.clone();
    let mut row = div().flex().flex_wrap().items_center().gap(px(2.)).child(
        div().id((id, 99usize)).h(px(20.)).px(px(6.)).flex().items_center().rounded(px(3.)).border_1().border_color(if current.is_none() { fluent::accent(Family::Sheet) } else { fluent::stroke() }).text_size(px(11.)).cursor_pointer().child(crate::settings::tr("无", "None"))
            .on_click(cx.listener(move |_, _, _, cx| { clear.update(cx, |f, cx| f.set_text("", cx)); cx.notify(); })),
    );
    for (i, c) in crate::fd::SWATCHES.iter().copied().enumerate() {
        let f = field.clone();
        row = row.child(crate::fd::swatch((id, i), c, current == Some(c), Family::Sheet).on_click(cx.listener(move |_, _, _, cx| { f.update(cx, |t, cx| t.set_text(&format!("#{c:06X}"), cx)); cx.notify(); })));
    }
    row
}

fn normalized_cell_input(wb:&Workbook,sheet:u32,row:i32,column:i32,text:&str)->Result<String,String> {
    let style=wb.model.get_cell_style(sheet,row,column)?;
    if text.trim_start().starts_with('\'') {return Ok(text.to_owned());}
    if wb.dv_at(sheet,row,column).is_some_and(|rule|matches!(rule.kind,pureoffice_sheet::DvKind::Time)) && let Some(serial)=time_serial_input(text) {return Ok(serial.to_string());}
    if !time_only_format(&style.num_fmt) {return Ok(text.to_owned());}
    match parse_clock_input(text) {
        Ok(Some(value))=>Ok(value.to_string()),
        Ok(None)=>Ok(text.to_owned()),
        Err(())=>Err(crate::settings::tr("时间格式无效","Invalid time").into()),
    }
}

fn validation_issue(wb:&Workbook,sheet:u32,row:i32,column:i32,value:&str)->Option<(DataValidation,String)> {
    let rule=wb.dv_at(sheet,row,column)?;
    if !rule.show_error {return None;}
    wb.validate_input(sheet,row,column,value).err().map(|message|{
        let message=if message=="The value does not match the data validation rule" {crate::settings::tr("输入值不符合此单元格的数据验证规则","The value does not match the data validation rule").into()} else {message};
        (rule,message)
    })
}

/// Puts what was typed into the cell and evaluates; returns the warning of its
/// 数据验证 rule.
fn submit_cell_input(wb:&mut Workbook,sheet:u32,row:i32,column:i32,text:&str)->Result<Option<String>,String> {
    let value=normalized_cell_input(wb,sheet,row,column,text)?;
    let mut warning=None;
    if let Some((rule,message))=validation_issue(wb,sheet,row,column,&value) {
        match rule.error_style {
            DvErrorStyle::Stop=>return Err(message),
            DvErrorStyle::Warning=>warning=Some(format!("{}{}",crate::settings::tr("警告：","Warning: "),message)),
            DvErrorStyle::Information=>warning=Some(format!("{}{}",crate::settings::tr("提示：","Note: "),message)),
        }
    }
    wb.evaluate_once(|w|w.model.set_user_input(sheet,row,column,&value))?;
    Ok(warning)
}

fn time_only_format(format:&str)->bool {
    let(mut quoted,mut bracketed,mut escaped,mut elapsed)=(false,false,false,false);let mut tokens=String::new();let mut bracket=String::new();
    for ch in format.chars() {
        if escaped {escaped=false;continue;}
        if ch=='\\' {escaped=true;continue;}
        if ch=='"' {quoted = !quoted;continue;}
        if quoted {continue;}
        if ch=='[' {bracketed=true;bracket.clear();continue;}
        if ch==']' {let value=bracket.to_ascii_lowercase();elapsed|=matches!(value.as_str(),"h"|"hh"|"m"|"mm"|"s"|"ss");bracketed=false;continue;}
        if bracketed {bracket.push(ch);continue;}
        tokens.push(ch.to_ascii_lowercase());
    }
    !elapsed&&!tokens.contains('y')&&!tokens.contains('d')&&(tokens.contains('h')||tokens.contains('s'))
}

fn parse_clock_input(text:&str)->Result<Option<f64>,()> {
    if text.trim_start().starts_with('\'') {return Ok(None);}
    let normalized=text.trim().replace('：',":");let parts:Vec<_>=normalized.split(':').map(str::trim).collect();
    if parts.len()<2||parts.iter().any(|part|part.is_empty()||!part.bytes().all(|byte|byte.is_ascii_digit())) {return Ok(None);}
    if parts.len()>3||parts.iter().any(|part|part.len()>2) {return Err(());}
    let (Ok(hours),Ok(minutes))=(parts[0].parse::<u32>(),parts[1].parse::<u32>()) else {return Err(());};
    if hours>23||minutes>59 {return Err(());}
    let day=crate::editor::reminder::DAY as f64;
    let fraction=if parts.len()==2 {crate::editor::reminder::parse_time(&normalized).ok_or(())? as f64/day} else {
        let seconds=parts[2].parse::<u32>().map_err(|_|())?;if seconds>59 {return Err(());}f64::from(hours*3600+minutes*60+seconds)*1000./day
    };
    Ok(Some(fraction))
}

impl SheetView {
    pub fn open_cf_manager(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) { return; }
        let mk=|cx:&mut App,ph:&'static str| cx.new(|cx|TextField::new(ph,cx));
        let range=mk(cx,crate::settings::tr("应用于","Applies to"));let formula=mk(cx,crate::settings::tr("条件或公式","Condition or formula"));let formula2=mk(cx,crate::settings::tr("第二个值","Second value"));let fill=mk(cx,"#RRGGBB");let font=mk(cx,"#RRGGBB");
        let sheet=self.sheet();let first=self.wb.cf_list(sheet).first().map(|v|v.index);self.dlg=Some(Dlg::CfManager(CfManagerDialog {sheet,all:false,index:first,op:6,range,formula,formula2,fill,font,bold:None,italic:None,stop:true,error:None}));
        if let Some(Dlg::CfManager(d))=&self.dlg {
            let fields=[d.range.clone(),d.formula.clone(),d.formula2.clone(),d.fill.clone(),d.font.clone()];
            for f in &fields {self._subs.push(cx.subscribe_in(f,window,|v,_,ev:&TextFieldEvent,w,cx|match ev {TextFieldEvent::Submit=>v.cf_manager_apply(cx),TextFieldEvent::Cancel=>v.close_dlg(w,cx),_=>{}}));}
            window.focus(&fields[0].focus_handle(cx));
        }
        self.select_cf_manager(first,cx);cx.notify();
    }

    fn select_cf_manager(&mut self,index:Option<usize>,cx:&mut Context<Self>) {
        let edit=index.and_then(|i|self.wb.cf_edit(self.sheet(),i).ok());
        if let Some(Dlg::CfManager(d))=&mut self.dlg {
            d.index=index;d.error=None;
            if let Some(e)=edit {d.range.update(cx,|f,cx|f.set_text(&e.range,cx));d.formula.update(cx,|f,cx|f.set_text(&e.formula,cx));d.formula2.update(cx,|f,cx|f.set_text(e.formula2.as_deref().unwrap_or(""),cx));d.fill.update(cx,|f,cx|f.set_text(match e.format.fill.as_ref().map(|x|&x.color) {Some(calc::types::Color::Rgb(s))=>s.as_str(),_=>""},cx));d.font.update(cx,|f,cx|f.set_text(match e.format.font.as_ref().map(|x|&x.color) {Some(calc::types::Color::Rgb(s))=>s.as_str(),_=>""},cx));d.bold=e.format.font.as_ref().and_then(|f|f.b);d.italic=e.format.font.as_ref().and_then(|f|f.i);d.stop=e.stop_if_true;d.op=e.operator.map(|o|match o {calc::cf_types::ValueOperator::GreaterThan=>0,calc::cf_types::ValueOperator::LessThan=>1,calc::cf_types::ValueOperator::Equal=>2,calc::cf_types::ValueOperator::Between=>3,calc::cf_types::ValueOperator::GreaterThanOrEqual=>4,calc::cf_types::ValueOperator::LessThanOrEqual=>5,calc::cf_types::ValueOperator::NotEqual=>7,calc::cf_types::ValueOperator::NotBetween=>8}).unwrap_or(6)} else if index.is_some() {d.error=Some(crate::settings::tr("数据条、色阶和图标规则只读，可删除或调整优先级。","Data bar, color scale and icon rules are read-only; delete or reorder them.").into());}
        }
        cx.notify();
    }

    fn cf_manager_apply(&mut self,cx:&mut Context<Self>) {
        let Some(Dlg::CfManager(d))=&self.dlg else{return};let Some(index)=d.index else{return};let (range,formula,formula2,fill,font,bold,italic,op,stop)=(d.range.read(cx).text.trim().to_string(),d.formula.read(cx).text.trim().to_string(),d.formula2.read(cx).text.trim().to_string(),d.fill.read(cx).text.trim().to_string(),d.font.read(cx).text.trim().to_string(),d.bold,d.italic,d.op,d.stop);let Ok(mut e)=self.wb.cf_edit(self.sheet(),index) else {return};
        if !fill.is_empty() && (fill.len()!=7 || !fill.starts_with('#') || u32::from_str_radix(&fill[1..],16).is_err()) {if let Some(Dlg::CfManager(d))=&mut self.dlg {d.error=Some(crate::settings::tr("填充颜色必须是 #RRGGBB。","Fill color must be #RRGGBB.").into());}cx.notify();return;}
        if !font.is_empty() && (font.len()!=7 || !font.starts_with('#') || u32::from_str_radix(&font[1..],16).is_err()) {if let Some(Dlg::CfManager(d))=&mut self.dlg {d.error=Some(crate::settings::tr("字体颜色必须是 #RRGGBB。","Font color must be #RRGGBB.").into());}cx.notify();return;}
        e.range=range;e.formula=formula;e.formula2=(op==3||op==8).then_some(formula2).filter(|x|!x.is_empty());e.stop_if_true=stop;e.operator=match op {0=>Some(calc::cf_types::ValueOperator::GreaterThan),1=>Some(calc::cf_types::ValueOperator::LessThan),2=>Some(calc::cf_types::ValueOperator::Equal),3=>Some(calc::cf_types::ValueOperator::Between),4=>Some(calc::cf_types::ValueOperator::GreaterThanOrEqual),5=>Some(calc::cf_types::ValueOperator::LessThanOrEqual),7=>Some(calc::cf_types::ValueOperator::NotEqual),8=>Some(calc::cf_types::ValueOperator::NotBetween),_=>None};let mut f=e.format.font.unwrap_or_default();f.b=bold;f.i=italic;if !font.is_empty(){f.color=calc::types::Color::Rgb(font);}e.format.font=Some(f);if !fill.is_empty(){e.format.fill=Some(calc::types::Fill {color:calc::types::Color::Rgb(fill)});}let new_range=e.range.clone();match self.wb.cf_update(self.sheet(),index,&new_range,e) {Ok(())=>{self.wb.model.evaluate();self.changed(cx);self.select_cf_manager(Some(index),cx)},Err(err)=>{if let Some(Dlg::CfManager(d))=&mut self.dlg {d.error=Some(errors::conditional(&err));}cx.notify()}}
    }

    fn cf_manager_delete(&mut self,cx:&mut Context<Self>) {let Some(Dlg::CfManager(d))=&self.dlg else{return};let Some(i)=d.index else{return};match self.wb.cf_delete(self.sheet(),i) {Ok(())=>{self.changed(cx);let n=self.wb.cf_list(self.sheet()).first().map(|v|v.index);self.select_cf_manager(n,cx)},Err(e)=>{if let Some(Dlg::CfManager(d))=&mut self.dlg {d.error=Some(errors::conditional(&e));}cx.notify()}}}
    fn cf_manager_move(&mut self,up:bool,cx:&mut Context<Self>) {let Some(Dlg::CfManager(d))=&self.dlg else{return};let Some(i)=d.index else{return};let r=if up {self.wb.cf_move_up(self.sheet(),i)} else {self.wb.cf_move_down(self.sheet(),i)};match r {Ok(())=>{self.changed(cx);self.select_cf_manager(Some(i),cx)},Err(e)=>{if let Some(Dlg::CfManager(d))=&mut self.dlg {d.error=Some(errors::conditional(&e));}cx.notify()}}}

    fn cf_manager_body(&mut self,cx:&mut Context<Self>)->AnyElement {
        let Some(Dlg::CfManager(d))=&self.dlg else{return div().into_any_element()};
        let tr=crate::settings::tr;
        let selected=d.index;let all=d.all;let sheet=d.sheet;let rules=self.wb.cf_list(sheet);
        let kind_label=|r:&calc::cf_types::CfRule|match r {calc::cf_types::CfRule::CellIs {..}=>tr("单元格值","Cell value"),calc::cf_types::CfRule::Formula {..}=>tr("公式","Formula"),calc::cf_types::CfRule::DataBar {..}=>tr("数据条","Data bar"),calc::cf_types::CfRule::ColorScale {..}=>tr("色阶","Color scale"),calc::cf_types::CfRule::IconSet {..}|calc::cf_types::CfRule::IconRating {..}=>tr("图标集","Icon set"),_=>tr("其他","Other")};
        let cols=|a:AnyElement,b:AnyElement,c:AnyElement,d_:AnyElement,e:AnyElement|div().w_full().min_w_0().flex().gap(px(8.)).items_center().child(div().w(px(36.)).flex_none().child(a)).child(div().w(px(84.)).flex_none().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(b)).child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(c)).child(div().w(px(100.)).flex_none().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(d_)).child(div().w(px(44.)).flex_none().child(e));
        let rows=rules.iter().filter(|r|all||r.range.split_whitespace().any(|s|pureoffice_sheet::autofilter::ref_range(s).is_some_and(|(a,b,c,e)|{let (r1,c1,r2,c2)=self.wb.selection();a<=r2&&c>=r1&&b<=c2&&e>=c1}))).enumerate().map(|(n,r)|{
            let i=r.index;
            let condition=match &r.cf_rule {
                calc::cf_types::CfRule::CellIs {operator,formula,formula2,..}=>format!("{:?} {}{}",operator,formula,formula2.as_deref().map(|v|format!("; {v}")).unwrap_or_default()),
                calc::cf_types::CfRule::Formula {formula,..}=>format!("={}",formula.trim_start_matches('=')),
                other=>kind_label(other).to_string(),
            };
            let format=self.wb.model.get_dxf_for_conditional_formatting(sheet,i as u32).ok().flatten();
            let mut preview=div().w(px(40.)).h(px(22.)).flex_none().flex().items_center().justify_center().rounded(px(3.)).border_1().border_color(fluent::stroke()).text_size(px(12.)).child("Aa");
            if let Some(format)=format {
                if let Some(calc::types::Fill {color:calc::types::Color::Rgb(s)})=format.fill && let Ok(c)=u32::from_str_radix(s.trim_start_matches('#'),16) {preview=preview.bg(rgb(c));}
                if let Some(font)=format.font {
                    if font.b==Some(true) {preview=preview.font_weight(FontWeight::BOLD);}
                    if font.i==Some(true) {preview=preview.italic();}
                    if let calc::types::Color::Rgb(s)=font.color && let Ok(c)=u32::from_str_radix(s.trim_start_matches('#'),16) {preview=preview.text_color(rgb(c));}
                }
            }
            div().id(("cf-manager-rule",n)).px(px(8.)).py(px(4.)).rounded(px(4.)).cursor_pointer().when(selected==Some(i),|x|x.bg(fluent::accent_soft(Family::Sheet))).hover(|s|s.bg(fluent::hover()))
                .child(cols(div().text_color(fluent::text_secondary()).child(format!("{}",r.priority)).into_any_element(),kind_label(&r.cf_rule).into_any_element(),condition.into_any_element(),div().text_color(fluent::text_secondary()).child(r.range.clone()).into_any_element(),preview.into_any_element()))
                .on_click(cx.listener(move|v,_,_,cx|v.select_cf_manager(Some(i),cx))).into_any_element()
        }).collect::<Vec<_>>();
        let empty=rows.is_empty();
        let head=div().px(px(8.)).text_size(px(12.)).text_color(fluent::text_secondary()).child(cols(tr("优先级","Order").into_any_element(),tr("类型","Type").into_any_element(),tr("条件","Condition").into_any_element(),tr("应用于","Applies to").into_any_element(),tr("格式","Format").into_any_element()));
        let chips=CF_OPS.iter().enumerate().map(|(i,(zh,en))|crate::fd::chip(("cfm-op",i),tr(zh,en),d.op==i,Family::Sheet).on_click(cx.listener(move|v,_,_,cx|{if let Some(Dlg::CfManager(d))=&mut v.dlg {d.op=i;}cx.notify()})).into_any_element()).collect::<Vec<_>>();
        let tri=|v:Option<bool>,zh:&'static str,en:&'static str|match v {None=>format!("{}：{}",tr(zh,en),tr("不变","unchanged")),Some(true)=>format!("{}：{}",tr(zh,en),tr("是","on")),Some(false)=>format!("{}：{}",tr(zh,en),tr("否","off"))};
        let (fill,font)=(d.fill.clone(),d.font.clone());
        let editor=div().w_full().min_w_0().flex().flex_col().gap(px(10.))
            .child(crate::fd::row(tr("应用于","Applies to"),96.,crate::fd::input(&d.range)))
            .child(crate::fd::row(tr("条件","Condition"),96.,div().flex().flex_wrap().gap(px(4.)).children(chips)))
            .child(crate::fd::row(if d.op==6 {tr("公式","Formula")} else {tr("值","Value")},96.,crate::fd::input(&d.formula)))
            .when(d.op==3||d.op==8,|x|x.child(crate::fd::row(tr("第二个值","Second value"),96.,crate::fd::input(&d.formula2))))
            .child(crate::fd::row(tr("填充颜色","Fill color"),96.,div().flex().flex_col().gap(px(4.)).child(swatch_row("cfm-fill",&fill,cx)).child(crate::fd::input(&fill).w(px(120.)))))
            .child(crate::fd::row(tr("字体颜色","Font color"),96.,div().flex().flex_col().gap(px(4.)).child(swatch_row("cfm-font",&font,cx)).child(crate::fd::input(&font).w(px(120.)))))
            .child(crate::fd::row(tr("字形","Font style"),96.,div().flex().flex_wrap().gap(px(6.))
                .child(crate::fd::chip("cfm-bold",tri(d.bold,"加粗","Bold"),d.bold.is_some(),Family::Sheet).on_click(cx.listener(|v,_,_,cx|{if let Some(Dlg::CfManager(d))=&mut v.dlg {d.bold=match d.bold {None=>Some(true),Some(true)=>Some(false),Some(false)=>None};}cx.notify()})))
                .child(crate::fd::chip("cfm-italic",tri(d.italic,"倾斜","Italic"),d.italic.is_some(),Family::Sheet).on_click(cx.listener(|v,_,_,cx|{if let Some(Dlg::CfManager(d))=&mut v.dlg {d.italic=match d.italic {None=>Some(true),Some(true)=>Some(false),Some(false)=>None};}cx.notify()})))))
            .child(crate::fd::checkbox("cfm-stop",tr("如果为真则停止","Stop if true"),d.stop,Family::Sheet).on_click(cx.listener(|v,_,_,cx|{if let Some(Dlg::CfManager(d))=&mut v.dlg {d.stop = ! d.stop;}cx.notify()})))
            .when_some(d.error.clone(),|x,e|x.child(crate::fd::error(e)));
        div().w_full().min_w_0().flex().flex_col().gap(px(10.))
            .child(div().flex().items_center().gap(px(8.)).child(crate::fd::label(tr("显示规则","Show rules for"))).child(crate::fd::segments().child(crate::fd::segment("cfm-scope-sel",tr("当前选区","Selection"),!all,Family::Sheet).on_click(cx.listener(|v,_,_,cx|{if let Some(Dlg::CfManager(d))=&mut v.dlg {d.all=false;}cx.notify()}))).child(crate::fd::segment("cfm-scope-all",tr("整张工作表","This sheet"),all,Family::Sheet).on_click(cx.listener(|v,_,_,cx|{if let Some(Dlg::CfManager(d))=&mut v.dlg {d.all=true;}cx.notify()})))))
            .child(div().flex().flex_col().rounded(px(4.)).border_1().border_color(fluent::divider()).py(px(4.))
                .child(head).child(crate::fd::divider().my(px(4.)))
                .child(div().id("cf-manager-list").w_full().min_w_0().max_h(px(180.)).overflow_y_scroll().px(px(4.)).children(rows).when(empty,|d|d.child(div().px(px(8.)).py(px(10.)).text_color(fluent::text_secondary()).child(tr("没有规则","No rules"))))))
            .child(div().flex().flex_wrap().gap(px(4.))
                .child(crate::fd::subtle("cfm-up","arrow_up",tr("上移","Move up")).on_click(cx.listener(|v,_,_,cx|v.cf_manager_move(true,cx))))
                .child(crate::fd::subtle("cfm-down","arrow_down",tr("下移","Move down")).on_click(cx.listener(|v,_,_,cx|v.cf_manager_move(false,cx))))
                .child(crate::fd::subtle("cfm-delete","delete",tr("删除规则","Delete rule")).on_click(cx.listener(|v,_,_,cx|v.cf_manager_delete(cx)))))
            .child(crate::fd::section(tr("编辑规则","Edit rule")))
            .child(if selected.is_some() {editor.into_any_element()} else {crate::fd::hint(tr("在上面选择一条规则后在这里修改。新建规则请用「条件格式」菜单。","Select a rule above to edit it here. Create new rules from the Conditional Formatting menu.")).into_any_element()}).into_any_element()
    }
    fn build(wb: Workbook, path: Option<PathBuf>, title: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let history = WorkbookHistory::new(&wb);
        let name_field=cx.new(|cx|TextField::new(("名称 / 地址","Name / address"),cx));
        let name_focus=cx.on_focus(&name_field.focus_handle(cx),window,|v,_,cx|v.name_field.update(cx,|f,cx|f.select_all_text(cx)));
        let name_sub=cx.subscribe_in(&name_field,window,|v,_,ev:&TextFieldEvent,w,cx|match ev {
            TextFieldEvent::Submit=>v.submit_name_box(w,cx),
            TextFieldEvent::Cancel=>{v.name_error=false;v.note=None;w.focus(&v.field.focus_handle(cx));cx.notify();},
            TextFieldEvent::Changed=>{v.name_error=false;cx.notify();},
            _=>{},
        });
        let field = cx.new(|cx| {
            let mut f = TextField::new("", cx);
            f.tab_events = true;
            f.size = 13.;
            f.spell = Some(spell_ui::editor_checks);
            f
        });
        let subs = vec![cx.subscribe_in(&field, window, |this, _f, ev: &TextFieldEvent, window, cx| this.on_field(*ev, window, cx))];
        let mut v = SheetView { protection: crate::crypt::ProtectionState::default(), wb, history, field, name_field, name_error:false, mode: Mode::Ready, path, title, dirty: false, saver: Default::default(), ribbon: Default::default(), zoom: 1., dragging: false, anchor: (1, 1), clip: None, wheel: (0., 0.), grid_size: (800., 600.), note: None, find: None, font_color: 0xC00000, fill_color: 0xFFFF00, filter_menu: None, dv_menu: None, filling: None, dlg: None, chart_index: None, chart_drag:None,grid_origin:Rc2::default(), comment_author: "Local Author".into(), hover_cell: None, show_comments: false, tab_menu: None, x: Default::default(), _subs: subs };
        v._subs.push(name_sub);
        v._subs.push(name_focus);
        v.scans_of(cx.weak_entity());
        let (_, r, c) = v.wb.model.get_selected_cell();
        v.anchor = (r, c);
        v
    }

    pub fn sheet(&self) -> u32 {
        self.wb.model.get_selected_sheet()
    }

    pub fn cursor(&self) -> (i32, i32) {
        let (_, r, c) = self.wb.model.get_selected_cell();
        (r, c)
    }

    pub fn changed(&mut self, cx: &mut Context<Self>) {
        self.x.arrows.clear();
        // Something was allowed since the last refusal.
        if self.refused().is_some() { self.note = None; }
        self.clear_input_note();
        // Manual calculation: whatever the command entered has its result.
        self.wb.sync_calc();
        // 模拟运算表 follow their inputs (IronCalc can't evaluate TABLE()).
        if self.wb.has_data_tables() && self.wb.data_tables_auto() && let Err(e) = self.wb.refresh_data_tables() { self.note = Some(errors::data_table(&e)); }
        if !self.history.record(&self.wb) {
            cx.notify();
            return;
        }
        // 图表 show what the cells say now, as part of the same step.
        if self.wb.refresh_charts() { self.history.amend(&self.wb); }
        self.notify_changed(cx);
    }

    fn notify_changed(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        cx.emit(DocViewEvent::Changed);
        cx.notify();
    }

    /// Says what is wrong with something typed (数据验证, a time that isn't one), until the next entry.
    fn note_input(&mut self, message: impl Into<SharedString>) {
        let message = message.into();
        self.x.input_note = Some(message.clone());
        self.note = Some(message);
    }

    /// Another entry, edit or sheet: what was said about the last one is over.
    fn clear_input_note(&mut self) {
        if let Some(m) = self.x.input_note.take() && self.note.as_ref() == Some(&m) { self.note = None; }
    }

    /// Shows another sheet. What was picked on the one before isn't any more.
    fn show_sheet(&mut self, sheet: u32) {
        let _ = self.wb.model.set_selected_sheet(sheet);
        self.sheet_shown();
    }

    /// After another sheet came up: its own cell is the anchor and no chart, picture, shape or slicer is picked.
    fn sheet_shown(&mut self) {
        self.chart_index = None;
        self.x.drawing = None;
        self.x.slicer = None;
        self.clear_input_note();
        let (_, r, c) = self.wb.model.get_selected_cell();
        self.anchor = (r, c);
    }

    /// Undo and redo can bring up another sheet or put objects back before the picked one.
    fn step_history(&mut self, step: impl FnOnce(&mut Self) -> Result<bool, String>) -> Result<bool, String> {
        let at = |v: &Self| (v.sheet(), v.wb.x.drawings.len(), v.wb.x.slicers.len());
        let before = at(self);
        let done = step(self)?;
        if done {
            if at(self) != before { self.sheet_shown(); }
            self.anchor = self.cursor();
            self.chart_index = None;
        }
        Ok(done)
    }

    /// Delete and Backspace over the grid: the picked slicer, picture or shape, else the cells' contents.
    fn delete_picked(&mut self, cx: &mut Context<Self>) {
        if self.slicer_selected() { self.delete_slicer(cx) } else if self.drawing_selected() { self.delete_drawing(cx) } else { self.clear_contents(cx) }
    }

    fn select(&mut self, anchor: (i32, i32), cursor: (i32, i32), cx: &mut Context<Self>) {
        self.select2(anchor, cursor, false, cx)
    }

    /// `stay` keeps the viewport on the anchor side — column/row header
    /// picks span to the sheet edge, whose far end would scroll it away.
    fn select2(&mut self, anchor: (i32, i32), cursor: (i32, i32), stay: bool, cx: &mut Context<Self>) {
        self.anchor = anchor;
        self.wb.select(anchor, cursor);
        self.history.note_navigation(&self.wb);
        // IronCalc's selection keeps the anchor as active cell; ours too.
        self.scroll_into_view(if stay { anchor } else { cursor });
        cx.notify();
    }

    fn scroll_into_view(&mut self, (r, c): (i32, i32)) {
        let v = self.wb.model.get_selected_view();
        let (rows, cols) = self.visible_counts();
        // Cells shown in a split's top / left pane count as visible there.
        let p=self.panes(); let (fr,fc)=(p.min_row()-1,p.min_col()-1);
        let (pane_r,pane_c)=(p.split && r>=p.top && r<p.top+p.fr,p.split && c>=p.left && c<p.left+p.fc);
        let (rows,cols)=(rows-if p.split {p.fr} else {0},cols-if p.split {p.fc} else {0});
        let mut top = scroll_start(v.top_row,fr,0,1_048_576);
        let mut left = scroll_start(v.left_column,fc,0,16_384);
        if !pane_r && r>fr && r < top {
            top = r;
        } else if !pane_r && r>fr && r >= top + (rows-fr).max(2) - 1 {
            top = (r - (rows-fr).max(2) + 2).max(fr+1).min(1_048_576);
        }
        if !pane_c && c>fc && c < left {
            left = c;
        } else if !pane_c && c>fc && c >= left + (cols-fc).max(2) - 1 {
            left = (c - (cols-fc).max(2) + 2).max(fc+1).min(16_384);
        }
        if (top, left) != (v.top_row, v.left_column) {
            let _ = self.wb.model.set_top_left_visible_cell(top, left);
        }
    }

    /// Rough visible rows / columns (default sizes), for scrolling.
    fn visible_counts(&self) -> (i32, i32) {
        let (w, h) = self.grid_size;
        (((h / (DEF_ROW_H as f32 * self.zoom)) as i32).max(3), ((w / (DEF_COL_W as f32 * self.zoom)) as i32).max(2))
    }

    // ---- editing ----

    fn begin_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(Guard::Cell, cx) { return }
        let (r, c) = self.cursor();
        let text = self.wb.model.get_cell_content(self.sheet(), r, c).unwrap_or_default();
        self.field.update(cx, |f, cx| f.set_text(&text, cx));
        self.mode = Mode::Edit;
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if self.mode == Mode::Ready {
            return;
        }
        self.clear_input_note();
        if self.refuse(Guard::Cell, cx) { return self.cancel(cx) }
        let text = self.field.read(cx).text.clone();
        let (r, c) = self.cursor();
        let sheet = self.sheet();
        if self.wb.data_table_at(sheet, r, c).is_some() && text != self.wb.model.get_cell_content(sheet, r, c).unwrap_or_default() {
            self.note = Some(crate::settings::tr("无法更改模拟运算表的一部分。", "Cannot change part of a data table.").into());
            return self.cancel(cx);
        }
        let before = self.wb.model.get_cell_content(sheet, r, c).unwrap_or_default();
        if text != before {
            match normalized_cell_input(&self.wb,sheet,r,c,&text) {
                Ok(value)=>{
                    if let Some((rule,message))=validation_issue(&self.wb,sheet,r,c,&value) && !matches!(rule.error_style,DvErrorStyle::Stop) {
                        self.dlg=Some(Dlg::ValidationAlert(validation_ui::ValidationAlert{sheet,row:r,column:c,value,message,warning:matches!(rule.error_style,DvErrorStyle::Warning)}));
                    } else {
                        match submit_cell_input(&mut self.wb, sheet, r, c, &text) {
                            Ok(warning) => { self.wb.grow_table_for(sheet, r, c); self.changed(cx); if let Some(warning)=warning {self.note_input(warning);cx.notify();} }
                            Err(e) => { self.note_input(e); cx.notify(); }
                        }
                    }
                }
                Err(e)=>{self.note_input(e);cx.notify();}
            }
        }
        self.cancel(cx);
    }

    /// Before a command that hides, shows or moves cells: what is being typed
    /// goes into the cell it was typed in. False while 数据验证 asks about it.
    fn settle(&mut self, cx: &mut Context<Self>) -> bool {
        self.commit(cx);
        !matches!(self.dlg, Some(Dlg::ValidationAlert(_)))
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.cancel_chart_drag(cx) { return; }
        self.mode = Mode::Ready;
        self.field.update(cx, |f, cx| f.set_text("", cx));
        cx.notify();
    }

    fn on_field(&mut self, ev: TextFieldEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            // A dialog without a focused field of its own: the cell does
            // not take typing, and Esc closes the dialog.
            TextFieldEvent::Changed if self.mode == Mode::Ready && self.dlg.is_some() => self.field.update(cx, |f, cx| f.set_text("", cx)),
            TextFieldEvent::Cancel if self.mode == Mode::Ready && self.dlg.is_some() => self.close_dlg(window, cx),
            TextFieldEvent::Changed if self.mode == Mode::Ready && !self.field.read(cx).text.is_empty() && self.refuse(Guard::Cell, cx) => self.field.update(cx, |f, cx| f.set_text("", cx)),
            TextFieldEvent::Changed if self.mode == Mode::Ready => {
                if !self.field.read(cx).text.is_empty() {
                    self.mode = Mode::Enter;
                    cx.notify();
                }
            }
            TextFieldEvent::Changed => cx.notify(),
            TextFieldEvent::Submit => {
                self.commit(cx);
                self.step(1, 0, cx);
            }
            TextFieldEvent::ShiftSubmit => {
                self.commit(cx);
                self.step(-1, 0, cx);
            }
            TextFieldEvent::Tab => {
                self.commit(cx);
                self.step(0, 1, cx);
            }
            TextFieldEvent::ShiftTab => {
                self.commit(cx);
                self.step(0, -1, cx);
            }
            TextFieldEvent::Cancel if self.mode == Mode::Ready && (self.cancel_brush(cx) || self.cancel_drawing(cx)) => {}
            TextFieldEvent::Cancel => self.cancel(cx),
            TextFieldEvent::BackspaceEmpty if self.mode == Mode::Ready => self.delete_picked(cx),
            _ => {}
        }
    }

    pub fn step(&mut self, dr: i32, dc: i32, cx: &mut Context<Self>) {
        let (r, c) = self.cursor();
        let n = ((r + dr).max(1), (c + dc).max(1));
        self.select(n, n, cx);
    }

    fn extend(&mut self, dr: i32, dc: i32, cx: &mut Context<Self>) {
        let (r1, c1, r2, c2) = self.wb.selection();
        let a = self.anchor;
        // The moving corner is the one opposite the anchor.
        let far = (if a.0 == r1 { r2 } else { r1 }, if a.1 == c1 { c2 } else { c1 });
        let to = ((far.0 + dr).max(1), (far.1 + dc).max(1));
        self.anchor = a;
        self.wb.select(a, to);
        self.history.note_navigation(&self.wb);
        self.scroll_into_view(to);
        cx.notify();
    }

    /// Keys the grid handles itself before the hidden field sees them.
    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.dlg.is_some() {
            // Esc closes a dialog even when none of its fields has focus.
            if ev.keystroke.key=="escape" { self.close_dlg(window,cx); window.prevent_default(); cx.stop_propagation(); }
            return;
        }
        if ev.keystroke.key=="escape" && (self.cancel_chart_drag(cx) || self.cancel_brush(cx) || self.cancel_drawing(cx)) { window.prevent_default(); cx.stop_propagation(); return; }
        let k = &ev.keystroke;
        let m = k.modifiers;
        let cmd = m.platform || (cfg!(not(target_os = "macos")) && m.control);
        let arrow = match k.key.as_str() {
            "up" => Some((-1, 0)),
            "down" => Some((1, 0)),
            "left" => Some((0, -1)),
            "right" => Some((0, 1)),
            _ => None,
        };
        // Keys typed into the 查找 bar are its own.
        if !self.field.focus_handle(cx).is_focused(window) {
            return;
        }
        let handled = match self.mode {
            Mode::Edit => false,
            Mode::Enter => match arrow {
                Some((dr, dc)) if !cmd && !m.shift => {
                    self.commit(cx);
                    self.step(dr, dc, cx);
                    true
                }
                _ => false,
            },
            Mode::Ready => match (k.key.as_str(), cmd, m.shift) {
                (_, false, false) if arrow.is_some() => {
                    let (dr, dc) = arrow.unwrap();
                    self.step(dr, dc, cx);
                    true
                }
                (_, false, true) if arrow.is_some() => {
                    let (dr, dc) = arrow.unwrap();
                    self.extend(dr, dc, cx);
                    true
                }
                (_, true, _) if arrow.is_some() => {
                    use calc::worksheet::NavigationDirection::*;
                    let d = match k.key.as_str() { "up" => Up, "down" => Down, "left" => Left, _ => Right };
                    let _ = self.wb.model.on_navigate_to_edge_in_direction(d);
                    let (_, r, c) = self.wb.model.get_selected_cell();
                    self.select((r, c), (r, c), cx);
                    true
                }
                ("enter", false, s) => {
                    self.step(if s { -1 } else { 1 }, 0, cx);
                    true
                }
                ("tab", false, s) => {
                    self.step(0, if s { -1 } else { 1 }, cx);
                    true
                }
                ("delete", false, _) | ("backspace", false, _) => {
                    self.delete_picked(cx);
                    true
                }
                ("f2", _, false) => {
                    self.begin_edit(window, cx);
                    true
                }
                ("pagedown", _, _) | ("pageup", _, _) => {
                    let (rows, _) = self.visible_counts();
                    self.step(if k.key == "pagedown" { rows - 1 } else { 1 - rows }, 0, cx);
                    true
                }
                ("c", true, false) => { self.copy(false, cx); true }
                ("x", true, false) => { self.copy(true, cx); true }
                ("v", true, false) => { self.paste(cx); true }
                ("z", true, false) => { self.undo(cx); true }
                ("z", true, true) | ("y", true, false) => { self.redo(cx); true }
                ("a", true, false) => {
                    let (r, c) = self.wb.used(self.sheet());
                    self.select((1, 1), (r.max(1), c.max(1)), cx);
                    true
                }
                ("1", true, false) => { self.open_format_cells(0, window, cx); true }
                ("k", true, false) => { self.open_link(window, cx); true }
                ("f2", false, true) => { self.open_comment(window, cx); true }
                ("f3", false, true) => { self.open_insert_function(window, cx); true }
                ("b", true, false) => { self.toggle_style("font.b", |s| s.font.b, cx); true }
                ("i", true, false) => { self.toggle_style("font.i", |s| s.font.i, cx); true }
                ("u", true, false) => { self.toggle_style("font.u", |s| s.font.u, cx); true }
                ("`", _, false) if m.control => { self.toggle_show_formulas(cx); true }
                ("f9", false, s) => { if s { self.recalc_sheet(cx) } else { self.recalc(cx) } true }
                ("f7", false, false) => { crate::spell::open_dialog(self, window, cx); true }
                _ => false,
            },
        };
        if handled {
            cx.stop_propagation();
        }
    }

    /// An arrow from the field's bindings: moves the grid unless the cell
    /// is in 编辑 mode (then the caret moves).
    fn grid_arrow(&mut self, dr: i32, dc: i32, extend: bool, window:&Window,cx: &mut Context<Self>) {
        if self.dlg.is_some() || !self.field.focus_handle(cx).is_focused(window) { return; }
        match self.mode {
            Mode::Edit => return,
            Mode::Enter if extend => return,
            Mode::Enter => self.commit(cx),
            Mode::Ready => {}
        }
        if extend { self.extend(dr, dc, cx) } else { self.step(dr, dc, cx) }
        cx.stop_propagation();
    }

    /// Run `f` for a field-bound key while only a cell is selected.
    fn ready(&mut self, window: &Window, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, &mut Context<Self>)) {
        if self.dlg.is_none() && self.mode == Mode::Ready && self.field.focus_handle(cx).is_focused(window) {
            f(self, cx);
            cx.stop_propagation();
        }
    }

    fn retain_input_focus(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !window.default_prevented() {
            window.focus(&self.field.focus_handle(cx));
            window.prevent_default();
        }
    }

    // ---- commands ----

    pub fn clear_contents(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Cells, cx) { return; }
        let a = self.wb.area();
        let (sheet, sel) = (self.sheet(), self.wb.selection());
        if (sel.0..=sel.2).any(|r| (sel.1..=sel.3).any(|c| self.wb.data_table_at(sheet, r, c).is_some_and(|d| !(sel.0 <= d.range.0 && sel.1 <= d.range.1 && sel.2 >= d.range.2 && sel.3 >= d.range.3)))) {
            self.note = Some(crate::settings::tr("无法更改模拟运算表的一部分。", "Cannot change part of a data table.").into());
            return cx.notify();
        }
        self.wb.drop_data_tables_in(sheet, sel);
        if self.wb.model.range_clear_contents(&a).is_ok() {
            self.changed(cx);
        }
    }

    pub fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        if cut && self.refuse(Guard::Cells, cx) { return }
        if let Some(c) = self.wb.copy() {
            crate::clipboard::write(crate::clipboard::Clip { text: Some(c.csv.clone()), html: self.wb.copied_html(&c), ..Default::default() }, cx);
            self.clip = Some((c, cut));
        }
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Cells, cx) { return; }
        let Some(text) = crate::clipboard::read_text(cx) else { return };
        let (clip, cut) = match &self.clip {
            Some((c, cut)) => (Some(c.clone()), *cut),
            None => (None, false),
        };
        match self.wb.evaluate_once(|w| w.paste(clip.as_ref(), &text, cut)) {
            Ok(()) => {
                if cut {
                    self.clip = None;
                }
                self.changed(cx);
            }
            Err(e) => self.paste_failed(e, cx),
        }
    }

    /// Why nothing was pasted.
    fn paste_failed(&mut self, e: String, cx: &mut Context<Self>) {
        if e == pureoffice_sheet::protection::LOCKED { self.refuse(Guard::Locked, cx); return }
        self.note = Some(e.into());
        cx.notify();
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.finish_chart_drag(cx);
        match self.step_history(|v| v.history.undo(&mut v.wb)) {
            Ok(true) => self.notify_changed(cx),
            Ok(false) => {}
            Err(e) => {
                self.note = Some(e.into());
                cx.notify();
            }
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.finish_chart_drag(cx);
        match self.step_history(|v| v.history.redo(&mut v.wb)) {
            Ok(true) => self.notify_changed(cx),
            Ok(false) => {}
            Err(e) => {
                self.note = Some(e.into());
                cx.notify();
            }
        }
    }

    pub fn active_style(&self) -> calc::types::Style {
        let (r, c) = self.cursor();
        self.wb.model.get_cell_style(self.sheet(), r, c).unwrap_or_default()
    }

    pub fn set_style(&mut self, path: &str, value: &str, cx: &mut Context<Self>) {
        if self.refuse(Guard::Format, cx) { return; }
        let a = self.wb.area();
        match self.wb.model.update_range_style(&a, path, value) {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    pub fn toggle_style(&mut self, path: &str, get: fn(&calc::types::Style) -> bool, cx: &mut Context<Self>) {
        if self.refuse(Guard::Format, cx) { return; }
        let on = get(&self.active_style());
        self.set_style(path, if on { "false" } else { "true" }, cx);
    }

    pub fn border(&mut self, edges: Edges, style: &str, cx: &mut Context<Self>) {
        if self.refuse(Guard::Format, cx) { return; }
        match self.wb.border(edges, style, "#000000") {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    pub fn set_font_name(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.refuse(Guard::Format, cx) { return; }
        let keep = (self.anchor, self.cursor(), self.wb.selection());
        match self.wb.set_font_name(name) {
            Ok(()) => {
                // Pasting styles reselects; put the user's selection back.
                let (_, _, (r1, c1, r2, c2)) = keep;
                self.wb.select((r1, c1), (r2, c2));
                self.anchor = keep.0;
                self.changed(cx)
            }
            Err(e) => self.note = Some(e.into()),
        }
    }

    pub fn set_color(&mut self, fill: bool, c: Option<u32>, cx: &mut Context<Self>) {
        if self.refuse(Guard::Format, cx) { return; }
        if let Some(c) = c {
            if fill { self.fill_color = c } else { self.font_color = c }
        }
        let v = c.map(|c| format!("#{c:06X}")).unwrap_or_default();
        self.set_style(if fill { "fill.color" } else { "font.color" }, &v, cx);
    }

    pub fn active_font(&self) -> String {
        let n = self.active_style().font.name;
        if n.is_empty() { "等线".into() } else { n }
    }

    pub fn filter(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Filter, cx) { return; }
        match self.wb.filter_by_active() {
            Ok(n) => {
                self.note = Some(format!("{} {n} {}", crate::settings::tr("已隐藏", "Hid"), crate::settings::tr("行", "rows")).into());
                self.changed(cx)
            }
            Err(e) => self.note = Some(e.into()),
        }
    }

    pub fn clear_filter(&mut self, cx: &mut Context<Self>) {
        if !self.settle(cx) { return }
        if self.wb.clear_filter().is_ok() {
            self.changed(cx);
        }
    }

    /// 筛选 toggle: add an autoFilter around the cursor's table, or remove
    /// the one the cursor is in.
    pub fn toggle_filter(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Filter, cx) || !self.settle(cx) { return; }
        // Inside a table the button shows / hides the table's own arrows.
        if self.current_table().is_some() { return self.table_flag(pureoffice_sheet::tables::TableFlag::Filter, cx) }
        match self.wb.toggle_filter() {
            Ok(_) => self.changed(cx),
            Err(e) => {
                self.note = Some(e.into());
                cx.notify();
            }
        }
    }

    /// Apply a value checklist to `col` (`None` = show all again).
    pub fn filter_values(&mut self, col: i32, keep: Option<std::collections::HashSet<String>>, cx: &mut Context<Self>) {
        if !self.settle(cx) { return }
        if self.wb.filter_values(col, keep).is_ok() {
            self.changed(cx);
        }
    }

    /// The distinct values a filter column lists in its dropdown.
    pub fn filter_options(&self, col: i32) -> (Vec<String>, Option<std::collections::HashSet<String>>) {
        let cur = self.wb.auto_filter(self.sheet()).and_then(|f| match f.on(col) {
            Some(pureoffice_sheet::FilterCol::Values { values, .. }) => Some(values.clone()),
            _ => None,
        });
        (self.wb.filter_column_values(col), cur)
    }

    /// Toggle one value in `col`'s checklist (`None` when every value shows).
    pub fn toggle_filter_value(&mut self, col: i32, val: String, cx: &mut Context<Self>) {
        if self.refuse(Guard::Filter, cx) { return; }
        let (vals, cur) = self.filter_options(col);
        let mut keep = cur.unwrap_or_else(|| vals.iter().cloned().collect());
        if !keep.remove(&val) {
            keep.insert(val);
        }
        let all = vals.iter().all(|v| keep.contains(v));
        self.filter_values(col, if all { None } else { Some(keep) }, cx);
    }

    /// Sort the filter's table by `col` (dropdown rows call this).
    pub fn filter_sort(&mut self, col: i32, desc: bool, cx: &mut Context<Self>) {
        if self.refuse(Guard::Sort, cx) || !self.settle(cx) { return; }
        match self.wb.sort_filter_col(col, desc) {
            Ok(()) => self.changed(cx),
            Err(e) if e == pureoffice_sheet::protection::LOCKED => { self.refuse(Guard::Locked, cx); }
            Err(e) => { self.note = Some(errors::tool(&e)); cx.notify(); }
        }
    }

    /// One of the dynamic filters (`None` clears the column's rule).
    pub fn filter_dynamic(&mut self, col: i32, kind: Option<&str>, cx: &mut Context<Self>) {
        if !self.settle(cx) { return }
        match self.wb.filter_dynamic(col, kind) {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    /// A color filter on `col`: (by_fill, "#RRGGBB"); `None` clears.
    pub fn filter_color(&mut self, col: i32, cond: Option<(bool, String)>, cx: &mut Context<Self>) {
        if !self.settle(cx) { return }
        match self.wb.filter_color(col, cond) {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    /// 选择性粘贴: `rows` is `&Clip::text` (formulas) or `&Clip::vals`
    /// (values); `formats` writes only the styles.
    pub fn paste_part(&mut self, values: bool, formulas: bool, formats: bool, cx: &mut Context<Self>) {
        if self.refuse(Guard::Cells, cx) { return; }
        let Some((clip, _)) = &self.clip else { return };
        let clip = clip.clone();
        let rows = if values { Some(&clip.vals) } else if formulas { Some(&clip.text) } else { None };
        match self.wb.evaluate_once(|w| w.paste_part(&clip, rows, formats)) {
            Ok(()) => self.changed(cx),
            Err(e) => self.paste_failed(e, cx),
        }
    }

    /// 条件格式: add a rule over the selection and re-evaluate.
    pub fn cf_add(&mut self, rule: calc::cf_types::CfRuleInput, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) { return; }
        match self.wb.evaluate_once(|w| w.cf_add(rule)) {
            Ok(()) => self.changed(cx),
            Err(e) => self.note = Some(e.into()),
        }
    }

    /// 清除规则: every rule touching the selection; returns how many.
    pub fn cf_clear(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) { return; }
        let n = self.wb.cf_clear();
        if n > 0 {
            self.note = Some(format!("{} {n} {}", crate::settings::tr("已清除", "Cleared"), crate::settings::tr("条规则", "rules")).into());
            self.changed(cx)
        } else {
            self.note = Some(crate::settings::tr("没有条件格式规则", "No conditional formatting").into());
            cx.notify();
        }
    }

    /// Open the cellIs dialog with `op` (0..5) and `preset` (0..3).
    pub fn open_cf(&mut self, op: usize, preset: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) { return; }
        let f1 = cx.new(|cx| TextField::new(("值", "Value"), cx));
        let f2 = cx.new(|cx| TextField::new(("到", "and"), cx));
        let sub = cx.subscribe_in(&f1, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
            TextFieldEvent::Submit => v.apply_cf(window, cx),
            TextFieldEvent::Cancel => v.close_dlg(window, cx),
            _ => {}
        });
        let sub2 = cx.subscribe_in(&f2, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
            TextFieldEvent::Submit => v.apply_cf(window, cx),
            TextFieldEvent::Cancel => v.close_dlg(window, cx),
            _ => {}
        });
        self._subs.extend([sub, sub2]);
        self.dlg = Some(Dlg::CellIs(op, f1.clone(), f2, preset, None));
        window.focus(&f1.focus_handle(cx));
        cx.notify();
    }

    /// Open the 自定义筛选 dialog for `col`.
    pub fn open_custom_filter(&mut self, col: i32, window: &mut Window, cx: &mut Context<Self>) {
        let f = cx.new(|cx| TextField::new(("值", "Value"), cx));
        let sub = cx.subscribe_in(&f, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
            TextFieldEvent::Submit => v.apply_custom_filter(window, cx),
            TextFieldEvent::Cancel => v.close_dlg(window, cx),
            _ => {}
        });
        self._subs.push(sub);
        self.dlg = Some(Dlg::Filter(col, 0, f.clone()));
        window.focus(&f.focus_handle(cx));
        cx.notify();
    }

    fn close_dlg(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dlg = None;
        crate::office::restore_editor_focus(window,cx.entity_id(),cx);
        cx.notify();
    }

    /// Open 页面设置 for the active sheet, seeded from `wb.page_setup`.
    pub fn open_page_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ps = self.wb.page_setup(self.sheet());
        let mk = |v: &mut Self, s: String, ph: &'static str, cx: &mut Context<Self>| {
            let f = cx.new(|cx| {
                let mut f = TextField::new(ph, cx);
                f.set_text(&s, cx);
                f
            });
            let sub = cx.subscribe_in(&f, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.apply_page_setup(window, cx),
                TextFieldEvent::Cancel => v.close_dlg(window, cx),
                _ => {}
            });
            v._subs.push(sub);
            f
        };
        let cm = |x| fmt_cm(x);
        let opts = (ps.grid as usize) | (ps.headings as usize) << 1 | (ps.h_center as usize) << 2 | (ps.v_center as usize) << 3;
        let d = PageSetupDlg {
            orient: ps.landscape as usize,
            paper: PAPERS.iter().position(|p| p.2 == ps.paper).unwrap_or(0),
            scale_mode: ps.fit as usize,
            scale: mk(self, ps.scale.to_string(), "100", cx),
            fit_w: mk(self, ps.fit_w.to_string(), "1", cx),
            fit_h: mk(self, ps.fit_h.to_string(), "1", cx),
            m_top: mk(self, cm(ps.margins[2]), crate::settings::tr("上","Top"), cx),
            m_bottom: mk(self, cm(ps.margins[3]), crate::settings::tr("下","Bottom"), cx),
            m_left: mk(self, cm(ps.margins[0]), crate::settings::tr("左","Left"), cx),
            m_right: mk(self, cm(ps.margins[1]), crate::settings::tr("右","Right"), cx),
            m_head: mk(self, cm(ps.margins[4]), crate::settings::tr("页眉","Header"), cx),
            m_foot: mk(self, cm(ps.margins[5]), crate::settings::tr("页脚","Footer"), cx),
            opts,
        };
        self.dlg = Some(Dlg::PageSetup(d));
        if let Some(Dlg::PageSetup(d)) = &self.dlg {
            window.focus(&d.scale.focus_handle(cx));
        }
        cx.notify();
    }

    /// Commit 页面设置: cm → inches, mark the sheet's print block dirty.
    fn apply_page_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::PageSetup(d)) = &self.dlg else { return };
        let num = |f: &Entity<TextField>, dflt: f64| f.read(cx).text.trim().parse::<f64>().unwrap_or(dflt);
        let mut ps = self.wb.page_setup(self.sheet());
        ps.landscape = d.orient == 1;
        ps.paper = PAPERS.get(d.paper).map(|p| p.2).unwrap_or(9);
        ps.fit = d.scale_mode == 1;
        ps.scale = num(&d.scale, 100.).round() as i32;
        ps.fit_w = num(&d.fit_w, 1.).round().max(0.) as i32;
        ps.fit_h = num(&d.fit_h, 1.).round().max(0.) as i32;
        let cm = |f: &Entity<TextField>, dflt: f64| (num(f, dflt * 2.54) / 2.54).clamp(0., 49.);
        ps.margins = [cm(&d.m_left, 0.7), cm(&d.m_right, 0.7), cm(&d.m_top, 0.75), cm(&d.m_bottom, 0.75), cm(&d.m_head, 0.3), cm(&d.m_foot, 0.3)];
        ps.grid = d.opts & 1 != 0;
        ps.headings = d.opts & 2 != 0;
        ps.h_center = d.opts & 4 != 0;
        ps.v_center = d.opts & 8 != 0;
        self.wb.set_page_setup(self.sheet(), ps);
        self.close_dlg(window, cx);
        self.changed(cx);
    }

    /// Commit the cellIs dialog into a CF rule on the selection.
    fn apply_cf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::CellIs(op, f1, f2, preset, _)) = &self.dlg else { return };
        let (op, v1, v2, preset) = (*op, f1.read(cx).text.clone(), f2.read(cx).text.clone(), *preset);
        use calc::cf_types::ValueOperator as O;
        let p = CF_PRESETS[preset];
        let format = pureoffice_sheet::fill_style(p.2.map(|c| format!("#{c:06X}")).as_deref(), p.3.map(|f| format!("#{f:06X}")).as_deref());
        let rule = if op == 6 {
            // 使用公式: evaluated per cell relative to the sqref anchor.
            calc::cf_types::CfRuleInput::Formula { formula: v1.trim().to_string(), format, stop_if_true: false }
        } else {
            let (operator, formula2) = match op {
                0 => (O::GreaterThan, None),
                1 => (O::LessThan, None),
                2 => (O::Equal, None),
                3 => (O::Between, Some(v2)),
                4 => (O::GreaterThanOrEqual, None),
                5 => (O::LessThanOrEqual, None),
                7 => (O::NotEqual, None),
                _ => (O::NotBetween, Some(v2)),
            };
            calc::cf_types::CfRuleInput::CellIs { operator, formula: v1, formula2, format, stop_if_true: false }
        };
        if let Err(e) = self.wb.evaluate_once(|w| w.cf_add(rule)) {
            if let Some(Dlg::CellIs(..,error))=&mut self.dlg {*error=Some(errors::conditional(&e));}
            cx.notify();return;
        }
        self.close_dlg(window, cx);
        self.changed(cx);
    }

    /// Commit the 自定义筛选 dialog.
    fn apply_custom_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dlg::Filter(col, op, f)) = &self.dlg else { return };
        let (col, op, val) = (*col, *op, f.read(cx).text.clone());
        use pureoffice_sheet::Cmp;
        let res = if op < 6 {
            let c = [Cmp::Gt, Cmp::Lt, Cmp::Eq, Cmp::Ge, Cmp::Le, Cmp::Ne][op];
            self.wb.filter_custom(col, Some((c, val)))
        } else {
            self.wb.filter_top10(col, Some((val.trim().parse().unwrap_or(10.), op % 2 == 0, op >= 8)))
        };
        if let Err(e) = res {
            self.note = Some(e.into());
        }
        self.close_dlg(window, cx);
        self.changed(cx);
    }

    pub fn hide(&mut self, rows: bool, hidden: bool, cx: &mut Context<Self>) {
        if self.refuse(if rows { Guard::FormatRows } else { Guard::FormatCols }, cx) || !self.settle(cx) { return }
        let (r1, c1, r2, c2) = self.wb.selection();
        let sheet = self.sheet();
        let res = if rows { self.wb.model.set_rows_hidden(sheet, r1, r2.min(r1 + 100_000), hidden) } else { self.wb.model.set_columns_hidden(sheet, c1, c2, hidden) };
        if res.is_ok() {
            self.changed(cx);
        }
    }

    /// Open (or focus) the 查找和替换 bar.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(cx);
        if self.find.is_none() {
            let f = cx.new(|cx| TextField::new(("查找内容", "Find"), cx));
            let r = cx.new(|cx| TextField::new(("替换为", "Replace with"), cx));
            let sub = cx.subscribe_in(&f, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.find_next(cx),
                TextFieldEvent::Cancel => v.close_find(window, cx),
                _ => {}
            });
            let sub2 = cx.subscribe_in(&r, window, |v, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => v.replace_all(cx),
                TextFieldEvent::Cancel => v.close_find(window, cx),
                _ => {}
            });
            self._subs.extend([sub, sub2]);
            self.find = Some((f, r));
        }
        if let Some((f, _)) = &self.find {
            window.focus(&f.focus_handle(cx));
        }
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.field.focus_handle(cx));
        cx.notify();
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) || !self.settle(cx) { return; }
        let Some((f, r)) = &self.find else { return };
        let (needle, with) = (f.read(cx).text.clone(), r.read(cx).text.clone());
        let n = self.wb.replace_all(&needle, &with);
        self.note = Some(format!("{} {n} {}", crate::settings::tr("已替换", "Replaced"), crate::settings::tr("处", "cells")).into());
        if n > 0 { self.changed(cx) } else { cx.notify() }
    }

    pub fn clear_format(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Format, cx) { return; }
        let a = self.wb.area();
        if self.wb.model.range_clear_formatting(&a).is_ok() {
            self.changed(cx);
        }
    }

    /// 合并居中 toggle: any merge intersecting the selection splits; a bare
    /// multi-cell selection merges centred (and a single cell splits the
    /// merge it's inside).
    pub fn merge_center(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Locked, cx) { return; }
        let a = self.wb.area();
        let (r1, c1, r2, c2) = self.wb.selection();
        let sheet = self.sheet();
        let overlap = self.wb.model.get_merged_cells(sheet).unwrap_or_default().iter().any(|m| {
            m.row <= r2 && m.last_row() >= r1 && m.column <= c2 && m.last_column() >= c1
        });
        let res = if a.width == 1 && a.height == 1 || overlap {
            self.wb.model.unmerge_cells(&a)
        } else if self.wb.meets_table(sheet, (r1, c1, r2, c2)) {
            Err(pureoffice_sheet::tables::MERGED.into())
        } else {
            self.wb.model.merge_cells_center(&a)
        };
        match res {
            Ok(()) => self.changed(cx),
            Err(e) => { self.note = Some(errors::engine(&e)); cx.notify(); }
        }
    }

    pub fn insert_rows(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::InsertRows, cx) || !self.settle(cx) { return; }
        let (r1, _, r2, _) = self.wb.selection();
        if self.wb.model.insert_rows(self.sheet(), r1, r2 - r1 + 1).is_ok() {
            self.wb.dv_adjust_ranges(self.sheet(), true, r1, r2 - r1 + 1, true);
            self.wb.comments_adjust(self.sheet(), true, r1, r2 - r1 + 1, true);
            self.wb.x_adjust(self.sheet(), true, r1, r2 - r1 + 1, true);
            self.changed(cx);
        }
    }

    pub fn insert_cols(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::InsertCols, cx) || !self.settle(cx) { return; }
        let (_, c1, _, c2) = self.wb.selection();
        if self.wb.model.insert_columns(self.sheet(), c1, c2 - c1 + 1).is_ok() {
            self.wb.dv_adjust_ranges(self.sheet(), false, c1, c2 - c1 + 1, true);
            self.wb.comments_adjust(self.sheet(), false, c1, c2 - c1 + 1, true);
            self.wb.x_adjust(self.sheet(), false, c1, c2 - c1 + 1, true);
            self.changed(cx);
        }
    }

    pub fn delete_rows(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::DeleteRows, cx) || !self.settle(cx) { return; }
        let (r1, _, r2, _) = self.wb.selection();
        if self.wb.delete_rows_at(self.sheet(), r1, r2 - r1 + 1).is_ok() { self.changed(cx); }
    }

    pub fn delete_cols(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::DeleteCols, cx) || !self.settle(cx) { return; }
        let (_, c1, _, c2) = self.wb.selection();
        if self.wb.model.delete_columns(self.sheet(), c1, c2 - c1 + 1).is_ok() {
            self.wb.dv_adjust_ranges(self.sheet(), false, c1, c2 - c1 + 1, false);
            self.wb.comments_adjust(self.sheet(), false, c1, c2 - c1 + 1, false);
            self.wb.x_adjust(self.sheet(), false, c1, c2 - c1 + 1, false);
            self.changed(cx);
        }
    }

    /// 自动求和 and the other quick functions: under a vertical selection,
    /// or over the run of numbers above a single cell.
    pub fn quick_function(&mut self, f: &str, cx: &mut Context<Self>) {
        if self.refuse(Guard::Cell, cx) { return; }
        let sheet = self.sheet();
        let (r1, c1, r2, c2) = self.wb.selection();
        let is_num = |w: &Workbook, r: i32, c: i32| matches!(w.model.get_model().get_cell_value_by_index(sheet, r, c), Ok(calc::cell::CellValue::Number(_)));
        let (target, range) = if r1 == r2 && c1 == c2 {
            let mut top = r1;
            while top > 1 && is_num(&self.wb, top - 1, c1) {
                top -= 1;
            }
            if top == r1 {
                // Nothing above: fall back to the run on the left.
                let mut left = c1;
                while left > 1 && is_num(&self.wb, r1, left - 1) {
                    left -= 1;
                }
                ((r1, c1), (left != c1).then(|| format!("{}{}:{}{}", column_name(left), r1, column_name(c1 - 1), r1)))
            } else {
                ((r1, c1), Some(format!("{0}{1}:{0}{2}", column_name(c1), top, r1 - 1)))
            }
        } else {
            ((r2 + 1, c1), Some(format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2)))
        };
        let formula = format!("={f}({})", range.unwrap_or_default());
        let _ = self.wb.evaluate_once(|w| w.model.set_user_input(sheet, target.0, target.1, &formula));
        self.select(target, target, cx);
        self.changed(cx);
    }

    /// 升序 / 降序 on the selected rows, keyed by the active cell's column.
    pub fn sort(&mut self, desc: bool, cx: &mut Context<Self>) {
        if self.refuse(Guard::Sort, cx) || !self.settle(cx) { return; }
        let sheet = self.sheet();
        let (r1, c1, r2, c2) = self.wb.selection();
        let (ur, uc) = self.wb.used(sheet);
        let key = self.cursor().1.clamp(c1, c2);
        match self.wb.sort_by_keys(sheet, (r1, c1, r2.min(ur), c2.min(uc)), &[pureoffice_sheet::SortKey { column: key, desc }], false) {
            Ok(()) => self.changed(cx),
            Err(e) if e == pureoffice_sheet::protection::LOCKED => { self.refuse(Guard::Locked, cx); }
            Err(e) => { self.note = Some(errors::tool(&e)); cx.notify(); }
        }
    }

    pub fn freeze(&mut self, rows: i32, cols: i32, cx: &mut Context<Self>) {
        let s = self.sheet();
        let _ = self.wb.set_split(s, None);
        let _ = self.wb.model.set_frozen_rows_count(s, rows);
        let _ = self.wb.model.set_frozen_columns_count(s, cols);
        let v=self.wb.model.get_selected_view();
        let _=self.wb.model.set_top_left_visible_cell(scroll_start(v.top_row,rows,0,1_048_576),scroll_start(v.left_column,cols,0,16_384));
        self.wheel=(0.,0.);
        self.changed(cx);
    }

    fn scroll_grid(&mut self,ev:&ScrollWheelEvent,cx:&mut Context<Self>) {
        let d=ev.delta.pixel_delta(px(20.)); self.wheel.0-=f32::from(d.y); self.wheel.1-=f32::from(d.x);
        let (rh,cw)=(DEF_ROW_H as f32*self.zoom,DEF_COL_W as f32*self.zoom);
        let (dr,dc)=((self.wheel.0/rh) as i32,(self.wheel.1/cw) as i32);
        if dr==0 && dc==0 { return; }
        self.wheel.0-=dr as f32*rh; self.wheel.1-=dc as f32*cw;
        let (dr,dc)=self.scroll_split_pane(ev.position,dr,dc);
        let view=self.wb.model.get_selected_view(); let p=self.panes();
        let _=self.wb.model.set_top_left_visible_cell(scroll_start(view.top_row,p.min_row()-1,dr,1_048_576),scroll_start(view.left_column,p.min_col()-1,dc,16_384)); cx.notify();
    }

    pub fn toggle_grid(&mut self, cx: &mut Context<Self>) {
        let s = self.sheet();
        let on = self.wb.model.get_show_grid_lines(s).unwrap_or(true);
        let _ = self.wb.model.set_show_grid_lines(s, !on);
        self.changed(cx);
    }

    pub fn set_zoom(&mut self, z: f32, cx: &mut Context<Self>) {
        self.zoom = z.clamp(0.5, 3.);
        cx.notify();
    }

    pub fn add_sheet(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Structure, cx) || !self.settle(cx) { return; }
        if self.wb.model.new_sheet().is_ok() {
            let n = self.wb.sheet_names().len() as u32;
            self.show_sheet(n - 1);
            self.changed(cx);
        }
    }

    pub fn delete_sheet(&mut self, cx: &mut Context<Self>) {
        if self.refuse(Guard::Structure, cx) || !self.settle(cx) { return; }
        let sheet = self.sheet();
        if self.wb.sheet_names().len() > 1 && (!self.wb.sheet_visible(sheet) || self.wb.visible_sheets().len() > 1) {
            match self.wb.delete_sheet(sheet) {
                Ok(()) => {
                    // Never land on a hidden sheet.
                    let now = self.sheet();
                    if !self.wb.sheet_visible(now) && let Some(&next) = self.wb.visible_sheets().iter().find(|&&s| s >= now).or(self.wb.visible_sheets().last()) { let _ = self.wb.model.set_selected_sheet(next); }
                    self.sheet_shown();
                    self.changed(cx);
                }
                Err(e) => self.note = Some(e.into()),
            }
        }
    }

    /// The dropdown under a filter arrow at grid position (x, y).
    fn filter_menu_el(&mut self, col: i32, x: f32, y: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let accent = fluent::accent(Family::Sheet);
        let vp = window.viewport_size();
        let (vals, cur) = self.filter_options(col);
        let active = self.wb.auto_filter(self.sheet()).is_some_and(|f| f.filters_column(col));
        let group: SharedString = "fl".into();
        let close = |v: &mut Self, cx: &mut Context<Self>| {
            v.filter_menu = None;
            cx.notify();
        };
        let backdrop = deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.))).child(
            div().id("fl-backdrop").occlude().w(vp.width).h(vp.height).on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| close(v, cx))),
        ))
        .with_priority(1);
        let menu_row = |id: &'static str, label: &'static str| -> Stateful<Div> { crate::ui::menu_row(id, group.clone()).child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).child(label)) };
        let mut rows: Vec<AnyElement> = vec![
            menu_row("fl-asc", crate::settings::tr("升序", "Sort A to Z")).on_click(cx.listener(move |v, _, _, cx| { v.filter_menu = None; v.filter_sort(col, false, cx); })).into_any_element(),
            menu_row("fl-desc", crate::settings::tr("降序", "Sort Z to A")).on_click(cx.listener(move |v, _, _, cx| { v.filter_menu = None; v.filter_sort(col, true, cx); })).into_any_element(),
            menu_row("fl-custom", crate::settings::tr("自定义筛选…", "Custom Filter…")).on_click(cx.listener(move |v, _, w, cx| { v.filter_menu = None; v.open_custom_filter(col, w, cx); })).into_any_element(),
        ];
        // Dynamic filters: numeric averages and date windows (Excel's
        // 数字筛选/日期筛选 entries); each is one menu row, not a submenu.
        const DYN: [(&str, &str, &str); 6] = [
            ("aboveAverage", "高于平均值", "Above Average"),
            ("belowAverage", "低于平均值", "Below Average"),
            ("today", "今天", "Today"),
            ("yesterday", "昨天", "Yesterday"),
            ("thisWeek", "本周", "This Week"),
            ("thisMonth", "本月", "This Month"),
        ];
        for (i, &(kind, zh, en)) in DYN.iter().enumerate() {
            rows.push(crate::ui::menu_row(("fl-dyn", i as u32), group.clone()).child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).child(crate::settings::tr(zh, en))).on_click(cx.listener(move |v, _, _, cx| { v.filter_menu = None; v.filter_dynamic(col, Some(kind), cx); })).into_any_element());
        }
        // Color filters: one swatch row per distinct fill / font color.
        let (fills, fonts) = self.wb.filter_column_colors(col);
        for (list, zh, en, by_fill) in [(fills, "按填充色筛选", "Filter by Fill Color", true), (fonts, "按字体颜色筛选", "Filter by Font Color", false)] {
            for (i, rgb_s) in list.iter().enumerate() {
                let c = u32::from_str_radix(rgb_s.trim_start_matches('#'), 16).unwrap_or(0);
                let rgb_s = rgb_s.clone();
                rows.push(
                    crate::ui::menu_row(("fl-c", i as u32 + if by_fill { 0 } else { 64 }), group.clone())
                        .child(div().size(px(14.)).flex_none().rounded(px(3.)).border_1().border_color(fluent::stroke()).bg(rgb(c)))
                        .child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).child(crate::settings::tr(zh, en)))
                        .on_click(cx.listener(move |v, _, _, cx| { v.filter_menu = None; v.filter_color(col, Some((by_fill, rgb_s.clone())), cx); }))
                        .into_any_element(),
                );
            }
        }
        if active {
            rows.push(menu_row("fl-clear", crate::settings::tr("清除筛选", "Clear Filter")).on_click(cx.listener(move |v, _, _, cx| { v.filter_menu = None; v.filter_values(col, None, cx); })).into_any_element());
        }
        rows.push(div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(fluent::divider()).into_any_element());
        // Checklist rows: a box + the value, whole row toggles it.
        let check = |on: bool| -> Div {
            div().size(px(16.)).flex_none().rounded(px(3.)).border_1().border_color(if on { accent } else { fluent::text_secondary() }).when(on, |d| d.bg(accent).child(fluent::icon("checkmark", 12., gpui::white()))).flex().items_center().justify_center()
        };
        let all = vals.iter().all(|v| cur.as_ref().map(|k| k.contains(v)).unwrap_or(true));
        let none_vals: std::collections::HashSet<String> = Default::default();
        rows.push(
            crate::ui::menu_row("fl-all", group.clone())
                .child(check(all))
                .child(div().text_size(px(13.)).whitespace_nowrap().text_color(fluent::text()).child(crate::settings::tr("（全选）", "(Select All)")))
                .on_click(cx.listener(move |v, _, _, cx| v.filter_values(col, if all { Some(none_vals.clone()) } else { None }, cx)))
                .into_any_element(),
        );
        let mut list = vec![];
        for (i, val) in vals.iter().enumerate() {
            let val = val.clone();
            let label = if val.is_empty() { crate::settings::tr("（空白）", "(Blanks)").to_string() } else { val.clone() };
            let on = cur.as_ref().map(|k| k.contains(&val)).unwrap_or(true);
            list.push(
                crate::ui::menu_row(("fl-v", i as u32), group.clone())
                    .child(check(on))
                    .child(div().text_size(px(13.)).whitespace_nowrap().overflow_hidden().text_color(fluent::text()).child(label))
                    .on_click(cx.listener(move |v, _, _, cx| v.toggle_filter_value(col, val.clone(), cx)))
                    .into_any_element(),
            );
        }
        let panel = deferred(anchored().snap_to_window_with_margin(px(8.)).child(
            div()
                .bg(fluent::surface())
                .border_1()
                .border_color(fluent::divider())
                .rounded(px(8.))
                .shadow_lg()
                .text_color(fluent::text())
                .id("fl-panel")
                .occlude()
                .mt(px(2.))
                .py(px(4.))
                .w(px(230.))
                .children(rows)
                .child(div().id("fl-list").max_h(px(200.)).overflow_y_scroll().children(list)),
        ))
        .with_priority(2);
        div().absolute().left(px(x)).top(px(y)).size(px(0.)).child(backdrop).child(panel).into_any_element()
    }

    /// The modal dialog for 突出显示规则 / 自定义筛选, over a scrim.
    fn dialog_el(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let accent = fluent::accent(Family::Sheet);
        let (title, body, ok) = match &self.dlg {
            Some(Dlg::Names(_)) => (crate::settings::tr("名称管理器","Name Manager"),self.names_dialog(cx),"names-ok"),
            Some(Dlg::RenameSheet(_)) => (crate::settings::tr("重命名工作表","Rename sheet"),self.rename_sheet_dialog(cx),"rename-sheet-ok"),
            Some(Dlg::CfManager(_)) => (crate::settings::tr("条件格式规则管理器","Conditional Formatting Rules Manager"),self.cf_manager_body(cx),"cfm-ok"),
            Some(Dlg::PivotDelete(_)) => (crate::settings::tr("删除透视表", "Delete pivot"),crate::fd::message(crate::fd::Tone::Warning,crate::settings::tr("将删除透视表的配置和输出区域。工作表本身和区域外的数据不受影响。","This removes the pivot and its output range. The sheet and cells outside it are kept.")).into_any_element(),"pivot-delete-ok"),
            Some(Dlg::Chart(_)) => (crate::settings::tr("图表属性", "Chart properties"), self.chart_dialog(cx), "chart-ok"),
            Some(Dlg::Pivot(_)) => (crate::settings::tr("数据透视表", "Pivot table"), self.pivot_dialog(cx), "pivot-ok"),
            Some(Dlg::DataValidation(_)) => (crate::settings::tr("数据验证", "Data Validation"), self.data_validation_dialog(cx), "dv-ok"),
            Some(Dlg::ValidationAlert(alert)) => {
                let tone=if alert.warning {crate::fd::Tone::Warning} else {crate::fd::Tone::Info};
                (crate::settings::tr("数据验证","Data Validation"),crate::fd::message(tone,alert.message.clone()).into_any_element(),"dv-alert-ok")
            }
            Some(Dlg::CellIs(op, f1, f2, preset, error)) => {
                let op = *op;
                let preset = *preset;
                let ops: Vec<AnyElement> = CF_OPS
                    .iter()
                    .enumerate()
                    .map(|(i, (zh, en))| crate::fd::chip(("cf-op", i), crate::settings::tr(zh, en), i == op, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::CellIs(o, ..)) = &mut v.dlg { *o = i } cx.notify(); })).into_any_element())
                    .collect();
                let presets: Vec<AnyElement> = CF_PRESETS
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let sel = i == preset;
                        div().id(("cf-preset", i)).h(px(28.)).px(px(10.)).flex().items_center().rounded(px(4.)).text_size(px(12.)).cursor_pointer().bg(fluent::surface()).when_some(p.2, |d, c| d.bg(rgb(c))).text_color(p.3.map(|f| rgb(f).into()).unwrap_or_else(fluent::text)).border_2().border_color(if sel { accent } else { fluent::divider() }).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::CellIs(_, _, _, pr, _)) = &mut v.dlg { *pr = i } cx.notify(); })).child(crate::settings::tr(p.0, p.1)).into_any_element()
                    })
                    .collect();
                let bx = |f: &Entity<TextField>| crate::fd::input(f).w(px(180.)).into_any_element();
                let body = div()
                    .w_full().min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(crate::fd::field(crate::settings::tr("为满足以下条件的单元格设置格式", "Format cells that are"), div().flex().flex_wrap().gap(px(6.)).children(ops)))
                    .child(crate::fd::field(crate::settings::tr("值", "Value"), div().flex().items_center().gap(px(8.)).child(bx(f1)).when(op == 3 || op == 8, |d| d.child(div().text_color(fluent::text_secondary()).child(crate::settings::tr("与", "and"))).child(bx(f2)))))
                    .child(crate::fd::field(crate::settings::tr("设置为", "With"), div().flex().flex_wrap().gap(px(6.)).children(presets)))
                    .when_some(error.clone(),|d,e|d.child(crate::fd::error(e)));
                (crate::settings::tr("突出显示单元格规则", "Highlight Cells Rules"), body.into_any_element(), "cf-ok")
            }
            Some(Dlg::Filter(col, op, f)) => {
                let _ = *col;
                let op = *op;
                let ops: Vec<AnyElement> = F_OPS
                    .iter()
                    .enumerate()
                    .map(|(i, (zh, en))| crate::fd::chip(("f-op", i), crate::settings::tr(zh, en), i == op, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::Filter(_, o, _)) = &mut v.dlg { *o = i } cx.notify(); })).into_any_element())
                    .collect();
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(crate::fd::field(crate::settings::tr("显示行，条件为", "Show rows where"), div().flex().flex_wrap().gap(px(6.)).children(ops)))
                    .child(crate::fd::field(crate::settings::tr("值", "Value"), crate::fd::input(f).w(px(220.))));
                (crate::settings::tr("自定义筛选", "Custom Filter"), body.into_any_element(), "f-ok")
            }
            Some(Dlg::PageSetup(d)) => {
                let cm = |zh: &'static str, en: &'static str, f: &Entity<TextField>| crate::fd::row(crate::settings::tr(zh, en), 44., crate::fd::input_unit(f, "cm").w(px(110.))).into_any_element();
                let orients = vec![ps_chip(0, d.orient, "纵向", "Portrait", accent, |d| d.orient = 0, cx), ps_chip(1, d.orient, "横向", "Landscape", accent, |d| d.orient = 1, cx)];
                let papers = PAPERS.iter().enumerate().map(|(i, p)| ps_chip(i + 10, d.paper + 10, p.0, p.1, accent, move |d: &mut PageSetupDlg| d.paper = i, cx)).collect::<Vec<_>>();
                let modes = vec![ps_chip(20, d.scale_mode + 20, "缩放比例", "Adjust to", accent, |d| d.scale_mode = 0, cx), ps_chip(21, d.scale_mode + 20, "调整为一页宽高", "Fit to", accent, |d| d.scale_mode = 1, cx)];
                let opts = PS_OPT.iter().enumerate().map(|(i, (zh, en))| {
                    let on = d.opts >> i & 1 == 1;
                    crate::fd::checkbox(("ps-opt", i), crate::settings::tr(zh, en), on, Family::Sheet).on_click(cx.listener(move |v, _, _, cx| { if let Some(Dlg::PageSetup(d)) = &mut v.dlg { d.opts ^= 1 << i } cx.notify(); })).into_any_element()
                }).collect::<Vec<_>>();
                let scale_row = if d.scale_mode == 0 {
                    div().flex().items_center().gap(px(8.)).child(crate::fd::input_unit(&d.scale, "%").w(px(110.))).into_any_element()
                } else {
                    div().flex().items_center().gap(px(8.)).child(crate::fd::input(&d.fit_w).w(px(64.))).child(div().text_color(fluent::text_secondary()).child(crate::settings::tr("页宽 ×", "wide ×"))).child(crate::fd::input(&d.fit_h).w(px(64.))).child(div().text_color(fluent::text_secondary()).child(crate::settings::tr("页高", "tall"))).into_any_element()
                };
                let grid = |a: AnyElement, b: AnyElement| div().flex().gap(px(16.)).child(div().flex_1().child(a)).child(div().flex_1().child(b));
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(crate::fd::field(crate::settings::tr("方向", "Orientation"), div().flex().child(crate::fd::segments().children(orients))))
                    .child(crate::fd::field(crate::settings::tr("纸张大小", "Paper size"), div().flex().child(crate::fd::segments().children(papers))))
                    .child(crate::fd::field(crate::settings::tr("缩放", "Scaling"), div().flex().flex_col().gap(px(8.)).child(div().flex().child(crate::fd::segments().children(modes))).child(scale_row)))
                    .child(crate::fd::section(crate::settings::tr("页边距", "Margins")))
                    .child(grid(cm("上", "Top", &d.m_top), cm("下", "Bottom", &d.m_bottom)))
                    .child(grid(cm("左", "Left", &d.m_left), cm("右", "Right", &d.m_right)))
                    .child(grid(cm("页眉", "Header", &d.m_head), cm("页脚", "Footer", &d.m_foot)))
                    .child(crate::fd::section(crate::settings::tr("打印", "Print")))
                    .child(div().flex().flex_wrap().gap_x(px(20.)).children(opts));
                (crate::settings::tr("页面设置", "Page Setup"), body.into_any_element(), "ps-ok")
            }
            Some(Dlg::Link(d)) => (if d.existing {crate::settings::tr("编辑超链接","Edit hyperlink")} else {crate::settings::tr("插入超链接","Insert hyperlink")},self.link_dialog(cx),"link-ok"),
            Some(Dlg::Comment(d)) => (if d.existing {crate::settings::tr("编辑批注","Edit comment")} else {crate::settings::tr("新建批注","New comment")},self.comment_dialog(cx),"comment-ok"),
            Some(Dlg::Format(_)) => (crate::settings::tr("设置单元格格式","Format Cells"),self.format_dialog(cx),"format-ok"),
            Some(Dlg::Function(_)) => (crate::settings::tr("插入函数","Insert Function"),self.function_dialog(cx),"function-ok"),
            Some(Dlg::Size(d)) => (if d.rows {crate::settings::tr("行高","Row Height")} else {crate::settings::tr("列宽","Column Width")},self.size_dialog(cx),"size-ok"),
            Some(Dlg::MoveSheet(_)) => (crate::settings::tr("移动或复制工作表","Move or Copy"),self.move_sheet_dialog(cx),"move-sheet-ok"),
            Some(Dlg::Unhide(_)) => (crate::settings::tr("取消隐藏","Unhide"),self.unhide_dialog(cx),"unhide-ok"),
            Some(Dlg::Sort(_)) => (crate::settings::tr("自定义排序","Custom Sort"),self.sort_dialog(cx),"sort-ok"),
            Some(Dlg::Split(_)) => (crate::settings::tr("分列","Text to Columns"),self.split_dialog(cx),"split-ok"),
            Some(Dlg::Dedupe(_)) => (crate::settings::tr("删除重复项","Remove Duplicates"),self.dedupe_dialog(cx),"dedupe-ok"),
            Some(Dlg::X(d)) => { let (t,id)=(d.title(),d.ok_id()); (t,self.x_dialog(cx),id) }
            None => return div().into_any_element(),
        };
        let viewport_width=f32::from(_window.viewport_size().width);
        let manager=matches!(self.dlg,Some(Dlg::Names(_)|Dlg::CfManager(_)));
        let rename_backdrop=matches!(self.dlg,Some(Dlg::RenameSheet(_)));
        let dialog_width=if manager {manager_dialog_width(viewport_width)} else {match self.dlg {Some(Dlg::Chart(_))=>(viewport_width-32.).min(720.),Some(Dlg::Pivot(_))=>680.,Some(Dlg::PageSetup(_))=>520.,Some(Dlg::DataValidation(_))=>580.,Some(Dlg::CellIs(..)|Dlg::Filter(..)|Dlg::Function(_)|Dlg::Dedupe(_))=>480.,Some(Dlg::Format(_))=>(viewport_width-32.).min(620.),Some(Dlg::Sort(_))=>(viewport_width-32.).min(640.),Some(Dlg::Split(_))=>560.,Some(Dlg::Comment(_)|Dlg::Link(_))=>440.,Some(Dlg::Size(_)|Dlg::Unhide(_))=>360.,Some(Dlg::X(ref d))=>d.width(viewport_width),_=>400.}};
        let ok_label=match self.dlg {Some(Dlg::RenameSheet(_))=>crate::settings::tr("重命名","Rename"),Some(Dlg::Names(_))=>crate::settings::tr("保存名称","Save name"),Some(Dlg::CfManager(_))=>crate::settings::tr("保存规则","Save rule"),Some(Dlg::PivotDelete(_))=>crate::settings::tr("删除","Delete"),Some(Dlg::ValidationAlert(_))=>crate::settings::tr("保留输入","Keep entry"),Some(Dlg::Function(_))=>crate::settings::tr("插入","Insert"),Some(Dlg::Sort(_))=>crate::settings::tr("排序","Sort"),Some(Dlg::Dedupe(_))=>crate::settings::tr("删除重复项","Remove"),Some(Dlg::Unhide(_))=>crate::settings::tr("取消隐藏","Unhide"),Some(Dlg::X(ref d))=>d.ok_label(),_=>crate::settings::tr("确定","OK")};
        let cancel_label=if manager {crate::settings::tr("关闭","Close")} else {crate::settings::tr("取消","Cancel")};
        let card = crate::fd::card("sheet-dlg").debug_selector(||"sheet-dialog-card".to_string())
            .w(px(dialog_width))
            .max_w(px(dialog_width))
            .max_h(sheet_dialog_max_height(_window.viewport_size().height,manager))
            .on_mouse_down(MouseButton::Left,|_,window,cx| { window.prevent_default(); cx.stop_propagation(); })
            .child(crate::fd::header(title, cx.listener(|v, _, w, cx| v.close_dlg(w, cx))).debug_selector(||"sheet-dialog-title".to_string()))
            .child(div().id("sheet-dialog-body").debug_selector(||"sheet-dialog-body".to_string()).flex_1().min_h_0().overflow_y_scroll().child(crate::fd::body().child(body)))
            .child(crate::fd::footer().debug_selector(||"sheet-dialog-footer".to_string()).children([
                crate::fd::secondary("dlg-cancel", cancel_label).debug_selector(||"sheet-dialog-cancel".to_string()).on_click(cx.listener(|v, _, w, cx| v.close_dlg(w, cx))).into_any_element(),
                crate::fd::primary(ok, ok_label, Family::Sheet).debug_selector(||"sheet-dialog-confirm".to_string()).on_click(cx.listener(|v, _, w, cx| match &v.dlg {
                    Some(Dlg::Names(_)) => v.apply_name(w,cx),
                    Some(Dlg::RenameSheet(_)) => v.apply_rename_sheet(w,cx),
                    Some(Dlg::CfManager(_)) => v.cf_manager_apply(cx),
                    Some(Dlg::CellIs(..)) => v.apply_cf(w, cx),
                    Some(Dlg::Filter(..)) => v.apply_custom_filter(w, cx),
                    Some(Dlg::PageSetup(..)) => v.apply_page_setup(w, cx),
                    Some(Dlg::DataValidation(..)) => v.apply_data_validation_public(w, cx),
                    Some(Dlg::ValidationAlert(..)) => v.accept_validation_alert(w, cx),
                    Some(Dlg::Pivot(..)) => v.apply_pivot(w, cx),
                    Some(Dlg::PivotDelete(part)) => { let part=part.clone(); v.close_dlg(w,cx); v.delete_pivot(&part,false,cx); },
                    Some(Dlg::Chart(..)) => v.apply_chart(w, cx),
                    Some(Dlg::Comment(_)) => v.apply_comment(w, cx),
                    Some(Dlg::Link(_)) => v.apply_link(w, cx),
                    Some(Dlg::Format(_)) => v.apply_format(w, cx),
                    Some(Dlg::Function(_)) => v.apply_insert_function(w, cx),
                    Some(Dlg::Size(_)) => v.apply_size(w, cx),
                    Some(Dlg::MoveSheet(_)) => v.apply_move_sheet(w, cx),
                    Some(Dlg::Unhide(_)) => v.apply_unhide(w, cx),
                    Some(Dlg::Sort(_)) => v.apply_sort(w, cx),
                    Some(Dlg::Split(_)) => v.apply_split(w, cx),
                    Some(Dlg::Dedupe(_)) => v.apply_dedupe(w, cx),
                    Some(Dlg::X(_)) => v.apply_x_dialog(w, cx),
                    None => {}
                })).into_any_element(),
            ]));
        let overlay=div().absolute().inset_0().flex().items_center().justify_center().p(px(16.)).on_scroll_wheel(|_,_,cx|cx.stop_propagation());
        if rename_backdrop {
            let backdrop=rename_backdrop_shield(cx.listener(|v,_,window,cx|{window.prevent_default();cx.stop_propagation();if matches!(v.dlg,Some(Dlg::RenameSheet(_))){v.close_dlg(window,cx);}}));
            deferred(overlay.child(backdrop).child(card)).into_any_element()
        } else {
            deferred(overlay.bg(crate::fd::scrim_color()).child(card)).into_any_element()
        }
    }

    fn save_kind(path: &std::path::Path) -> FileKind {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("xlsx");
        match FileKind::from_ext(ext) {
            k @ (FileKind::Xlsx | FileKind::Xlsm | FileKind::Xltx | FileKind::Xls | FileKind::Csv | FileKind::Tsv) => k,
            _ => FileKind::Xlsx,
        }
    }

    fn save_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        crate::compatibility::request(self,path,window,cx);
    }
}

impl crate::compatibility::CompatibleSave for SheetView {
    fn save_report(&self, path: &std::path::Path) -> pureoffice_opc::compatibility::Report {
        self.wb.compatibility_report(Self::save_kind(path))
    }

    type Extra=();
    fn saver_mut(&mut self) -> &mut crate::saving::Saver {&mut self.saver}
    fn edited(&mut self) -> &mut bool {&mut self.dirty}
    fn protection(&mut self) -> Option<&mut crate::crypt::ProtectionState> {Some(&mut self.protection)}

    fn copy_to_save(&mut self, path: &std::path::Path, _cx: &mut Context<Self>) -> Option<crate::saving::Job<()>> {
        self.note = None;
        let (wb, kind) = (self.wb.detach(), Self::save_kind(path));
        Some(crate::saving::Job { kind, protection: Some(self.protection.clone()), build: Box::new(move || wb.save(kind).map(|b| (b, ())).map_err(|e| e.to_string())) })
    }

    fn save_done(&mut self, path: PathBuf, _: (), _cx: &mut Context<Self>) {
        self.wb.kind = Self::save_kind(&path);
        self.wb.date1904_converted = false;
        self.title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.path = Some(path);
    }

    fn save_failed(&mut self, e: &str, _cx: &mut Context<Self>) {
        self.note = Some(crate::localized_format!("保存失败：{}", "Save failed: {}", e).into());
    }
}

impl Focusable for SheetView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl EventEmitter<DocViewEvent> for SheetView {}

fn sheet_modal_blocks_commands(dialog_open:bool,save_pending:bool)->bool {
    dialog_open||save_pending
}

#[cfg(test)]
mod sheet_modal_guard_tests {
    use super::sheet_modal_blocks_commands;

    #[::core::prelude::v1::test]
    fn sheet_modal_blocks_commands_while_dialog_or_save_confirmation_is_open() {
        assert!(!sheet_modal_blocks_commands(false,false));
        assert!(sheet_modal_blocks_commands(true,false));
        assert!(sheet_modal_blocks_commands(false,true));
        assert!(sheet_modal_blocks_commands(true,true));
    }
}

fn xls_open_note(date1904_converted:bool)->String {
    if date1904_converted {crate::settings::tr("XLS 兼容模式 · 1904 日期已转为 1900；保存前将提示损失","XLS compatibility mode · 1904 dates converted to 1900; losses are shown before saving").into()} else {crate::settings::tr("XLS 兼容模式：保存前会提示已识别的损失","XLS compatibility mode: identified losses are shown before saving").into()}
}

/// A file read and parsed: what [`SheetView`] opens, made on any thread.
pub(crate) struct SheetFile { path: PathBuf, opened: crate::crypt::OpenedBytes, kind: FileKind, name: String, workbook: Result<Workbook, String> }

impl SheetFile {
    /// `Err`: the file could not be read.
    pub(crate) fn read(open: &DocOpen) -> Result<Self, String> {
        let (path, opened) = crate::office::read_docopen_file(open).map_err(|e| e.to_string())?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(blank_title);
        let bytes = opened.bytes.as_slice();
        let kind = opened.kind.unwrap_or_else(|| pureoffice_opc::sniff(bytes, path.extension().and_then(|e| e.to_str()).unwrap_or("")));
        let workbook = Workbook::open(bytes, kind, &name).map_err(|e| e.to_string());
        Ok(SheetFile { path, opened, kind, name, workbook })
    }
}

fn blank_title() -> String { crate::settings::tr("工作簿1", "Book 1").to_string() }

impl SheetView {
    pub(crate) fn from_file(file: Result<SheetFile, String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let file = match file {
            Ok(file) => file,
            Err(e) => { let mut v = Self::build(Workbook::new(&blank_title()), None, blank_title(), window, cx); v.note = Some(crate::localized_format!("无法打开：{}", "Cannot open: {}", e).into()); return v; }
        };
        let SheetFile { path: p, opened, kind, name, workbook } = file;
        let decrypted = opened.protected_origin.is_some();
        match workbook {
            Ok(mut wb) => {
                let legacy = !kind.writable();
                let template_copy = kind == FileKind::Xltx;
                let title = if template_copy {
                    format!("{}.xlsx", p.file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Workbook".into()))
                } else {
                    name
                };
                if template_copy {
                    wb.kind = FileKind::Xlsx;
                }
                let mut v = Self::build(wb, (!legacy && !template_copy).then(|| p.clone()), title, window, cx);
                v.saver = crate::saving::Saver::opened(opened.fingerprint);
                v.protection=crate::crypt::ProtectionState::opened(opened.protected_origin.clone());
                if template_copy {
                    v.note = Some(crate::settings::tr("模板已作为新工作簿打开；保存将创建 .xlsx 副本，原 XLTX 不会被修改。", "Template opened as a new workbook; saving creates an .xlsx copy and leaves the original XLTX unchanged.").into());
                } else if legacy {
                    v.note = Some(crate::settings::tr("兼容模式：保存时将另存为 .xlsx（单元格格式未导入）", "Compatibility mode: saves as .xlsx (cell formatting was not imported)").into());
                } else if kind == FileKind::Xls {
                    v.note = Some(xls_open_note(v.wb.date1904_converted).into());
                } else if decrypted {
                    v.note = Some(crate::crypt::opened_note().into());
                } else if v.wb.date1904_converted {
                    v.note = Some(crate::settings::tr("此文件使用 1904 日期系统，已换算为 1900 系统显示；保存后按 1900 系统存储", "This file uses the 1904 date system and was converted to 1900; it saves in the 1900 system").into());
                }
                v
            }
            Err(e) => {
                let mut v = Self::build(Workbook::new(&name), None, name, window, cx);
                v.protection=crate::crypt::ProtectionState::opened(opened.protected_origin.clone());
                v.note = Some(crate::localized_format!("无法打开：{}", "Cannot open: {}", e).into());
                v
            }
        }
    }
}

impl DocView for SheetView {
    const FAMILY: Family = Family::Sheet;
    fn modal_open(&self, _cx: &App) -> bool { sheet_modal_blocks_commands(self.dlg.is_some()||self.x.spell.dialog.is_some(),self.saver.pending) }
    fn can_encrypt(&self, _cx: &App) -> bool {
        self.path.as_ref().and_then(|p| p.extension()).and_then(|e| e.to_str()).is_none_or(|e| matches!(e.to_ascii_lowercase().as_str(), "xlsx" | "xlsm" | "xltx"))
    }
    fn encrypted(&self, _cx: &App) -> bool { self.protection.encrypted() }
    fn recovery_sensitive(&self, _cx: &App) -> bool { self.protection.sensitive() }
    fn set_password(&mut self, password: Option<String>, cx: &mut Context<Self>) {
        if self.protection.password() != password.as_deref() {
            self.protection.set_password(password);
            self.notify_changed(cx);
        }
    }

    fn open(open: &DocOpen, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let blank = blank_title;
        match open {
            DocOpen::File(_) | DocOpen::PreparedZip { .. } | DocOpen::DecryptedFile { .. } => Self::from_file(SheetFile::read(open), window, cx),
            DocOpen::Backup(meta, bytes) => {
                let kind=pureoffice_opc::sniff(bytes,&meta.kind);
                let wb = Workbook::open(bytes, kind, &meta.title).unwrap_or_else(|_| Workbook::new(&meta.title));
                let mut v = Self::build(wb, meta.path.clone(), meta.title.clone(), window, cx);
                v.dirty = true;
                v
            }
            _ => Self::build(Workbook::new(&blank()), None, blank(), window, cx),
        }
    }

    fn title(&self, _cx: &App) -> SharedString {
        self.title.clone().into()
    }

    fn path(&self) -> Option<PathBuf> {
        self.path.clone()
    }

    fn dirty(&self, _cx: &App) -> bool {
        self.dirty || self.saver.unsaved()
    }

    fn saver(&self) -> Option<&crate::saving::Saver> { Some(&self.saver) }

    fn save(&mut self, as_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saver.pending {return;}
        self.commit(cx);
        if !as_copy && self.saver.again() {return;}
        let needs_xlsx=(!self.wb.charts.is_empty() || !self.wb.pivots.is_empty()) && !matches!(self.wb.kind,FileKind::Xlsx|FileKind::Xlsm|FileKind::Xltx);
        let protected_target=self.path.as_ref().is_some_and(|p|self.protection.is_protected_path(p)&&self.protection.output_password(Self::save_kind(p)).is_none());
        if !as_copy && !needs_xlsx && !protected_target && let Some(p) = self.path.clone() {
            return self.save_to(p, window, cx);
        }
        let stem = self.title.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| self.title.clone());
        let ext=save_as_ext(self.wb.kind,self.wb.has_macros(),needs_xlsx);
        let rx = crate::transfer::save_path(&format!("{stem}.{ext}"), cx);
        cx.spawn_in(window, async move |this, cx| {
            let path = rx.await;
            this.update_in(cx, |v, window, cx| {
                if let Some(path)=path {v.save_to(path, window, cx);}
                crate::office::restore_editor_focus(window,cx.entity_id(),cx);
            }).ok();
        })
        .detach();
    }

    fn command(&mut self, command: DocCommand, _window: &mut Window, cx: &mut Context<Self>) {
        if sheet_modal_blocks_commands(self.dlg.is_some(),self.saver.pending) {return;}
        match command {
            DocCommand::ZoomIn => self.set_zoom(self.zoom + 0.1, cx),
            DocCommand::ZoomOut => self.set_zoom(self.zoom - 0.1, cx),
            DocCommand::ZoomReset | DocCommand::ZoomPageWidth => self.set_zoom(1., cx),
            DocCommand::ClearFormat => self.clear_format(cx),
            DocCommand::Find | DocCommand::Replace => self.open_find(_window, cx),
            DocCommand::ExportPdf => {
                let stem = self.title.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| self.title.clone());
                crate::export_pdf::save(format!("{stem}.pdf"), self.path.clone(), crate::export_pdf::sheet_doc(&self.wb), _window, cx, |v: &mut Self, told| v.note = Some(told));
            }
            _ => {}
        }
    }

    /// 打印预览: the same paint ops as ExportPdf, as bytes.
    fn pdf_bytes(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Vec<u8>> {
        pureoffice_core::pdf::render(&crate::export_pdf::sheet_doc(&self.wb)).ok()
    }

    fn ribbon(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal=sheet_modal_blocks_commands(self.dlg.is_some(),self.saver.pending);
        if modal {
            self.ribbon.open_menu=None;
            self.ribbon.open_group=None;
        }
        let r = ribbon::ribbon();
        Some(div().relative().w_full().on_mouse_down(MouseButton::Left,cx.listener(Self::retain_input_focus)).child(crate::ribbon::render(&r,self,window,cx)).into_any_element())
    }

    fn ribbon_look(&mut self) -> Option<crate::ribbon::Look> { Some(ribbon::ribbon().look(self)) }

    fn backup_snapshot(&self, _cx: &App) -> Option<crate::office::Snapshot> {
        if self.protection.sensitive() { return None; }
        let (wb,kind)=(self.wb.detach(),backup_kind(self.wb.has_macros()));
        Some(Box::new(move||wb.save(kind).ok()))
    }

    fn backup_ext(&self) -> &'static str {
        backup_ext(self.wb.has_macros())
    }

    fn status_items(&self, cx: &App) -> Vec<SharedString> {
        let mut v = vec![];
        if self.x.brush.is_some() { v.push(crate::settings::tr("格式刷：选择要应用格式的单元格，按 Esc 退出","Format painter: select the cells to format, Esc to stop").into()); }
        if let Some(n) = self.current_note() {
            v.push(n.clone());
        } else {
            let (row,column)=self.cursor();
            if let Some(rule)=self.wb.dv_at(self.sheet(),row,column) && rule.show_input && !rule.prompt.is_empty() {
                let text=if rule.prompt_title.is_empty() {rule.prompt} else {format!("{}: {}",rule.prompt_title,rule.prompt)};
                v.push(text.into());
            }
        }
        let (r1, c1, r2, c2) = self.wb.selection();
        if (r1, c1) != (r2, c2) && let Some(s) = self.selection_stats(cx) && s.count > 0 {
            if s.numbers > 0 {
                v.push(crate::localized_format!("平均值: {}", "Average: {}", fmt_num(s.sum / s.numbers as f64)).into());
            }
            v.push(crate::localized_format!("计数: {}", "Count: {}", s.count).into());
            if s.numbers > 0 {
                v.push(crate::localized_format!("求和: {}", "Sum: {}", fmt_num(s.sum)).into());
            }
        }
        v
    }

    fn kind_label(&self, _cx: &App) -> &'static str {
        match self.wb.kind {
            FileKind::Xlsm => "XLSM",
            FileKind::Csv => "CSV",
            FileKind::Tsv => "TSV",
            FileKind::Xls | FileKind::Et => "XLS",
            FileKind::Ods => "ODS",
            FileKind::Xlsb => "XLSB",
            _ => "XLSX",
        }
    }

    fn commands(&self) -> Vec<crate::ribbon::CmdInfo> {
        ribbon::ribbon().infos()
    }

    fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if sheet_modal_blocks_commands(self.dlg.is_some(),self.saver.pending) {return;}
        ribbon::ribbon().run(id, self, window, cx)
    }

    fn zoom_pct(&self, _cx: &App) -> u32 {
        (self.zoom * 100.).round() as u32
    }
}

fn fmt_num(x: f64) -> String {
    if x.fract() == 0. && x.abs() < 1e15 { format!("{x:.0}") } else { format!("{:.6}", x).trim_end_matches('0').trim_end_matches('.').to_string() }
}

fn parse_color(s: &str) -> Option<Hsla> {
    let h = s.trim_start_matches('#');
    let h = if h.len() == 8 { &h[2..] } else { h };
    u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6).map(|v| rgb(v).into())
}

impl Render for SheetView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = fluent::accent(Family::Sheet);
        let z = self.zoom;
        let sheet = self.sheet();
        let view = self.wb.model.get_selected_view();
        let (r1, c1, r2, c2) = self.wb.selection();
        let (cr, cc) = (view.row, view.column);
        let vp = window.viewport_size();
        // Rows/columns that fit, frozen ones first.
        let panes = self.panes();
        let (fr, fc) = (panes.fr, panes.fc);
        // 分级显示 bars take room beside the row headers and above the column headers.
        let outline = self.wb.outline(sheet);
        let (row_bar, col_bar) = (outline_ui::bar_size(outline.max_level(true)), outline_ui::bar_size(outline.max_level(false)));
        let grid_w = f32::from(vp.width) - ROW_HEAD_W - row_bar;
        let grid_h = f32::from(vp.height) - 220. - col_bar - if self.chart_index.is_some() { 48. } else { 0. };
        self.grid_size = (grid_w, grid_h.max(100.));
        self.wb.model.set_window_width(grid_w as f64);
        self.wb.model.set_window_height(grid_h.max(100.) as f64);
        let mut cols: Vec<(i32, f32, f32)> = vec![];
        let mut x = 0.;
        for c in (panes.left..panes.left + fc).chain(view.left_column.max(panes.min_col())..) {
            if x > grid_w || c > 16384 {
                break;
            }
            if self.wb.model.get_model().is_column_hidden(sheet, c).unwrap_or(false) {
                continue;
            }
            let w = self.wb.model.get_column_width(sheet, c).unwrap_or(DEF_COL_W) as f32 * z;
            cols.push((c, x, w));
            x += w;
        }
        let mut rows: Vec<(i32, f32, f32)> = vec![];
        let mut y = 0.;
        for r in (panes.top..panes.top + fr).chain(view.top_row.max(panes.min_row())..) {
            if y > grid_h + 200. || r > 1_048_576 {
                break;
            }
            if self.wb.model.get_model().is_row_hidden(sheet, r).unwrap_or(false) {
                continue;
            }
            let h = self.wb.model.get_row_height(sheet, r).unwrap_or(DEF_ROW_H) as f32 * z;
            rows.push((r, y, h));
            y += h;
        }
        self.x.laid = (rows.clone(), cols.clone());
        let grid_lines = self.wb.model.get_show_grid_lines(sheet).unwrap_or(true);
        let line = fluent::divider();
        let font = text::font_px(11) * z;
        // Merged cells: `cover` maps every covered (non-anchor) cell to its
        // merge, `merges_at` anchors to the merge for the expanded box.
        let merges = self.wb.model.get_merged_cells(sheet).unwrap_or_default();
        let mut cover: HashMap<(i32, i32), &calc::types::MergedCell> = HashMap::new();
        let mut merges_at: HashMap<(i32, i32), &calc::types::MergedCell> = HashMap::new();
        for m in &merges {
            merges_at.insert((m.row, m.column), m);
            for r in m.row..=m.last_row() {
                for c in m.column..=m.last_column() {
                    if (r, c) != (m.row, m.column) {
                        cover.insert((r, c), m);
                    }
                }
            }
        }
        let column_width=|c|if self.wb.model.get_model().is_column_hidden(sheet,c).unwrap_or(false) {0.} else {self.wb.model.get_column_width(sheet,c).unwrap_or(DEF_COL_W) as f32*z};
        let row_height=|r|if self.wb.model.get_model().is_row_hidden(sheet,r).unwrap_or(false) {0.} else {self.wb.model.get_row_height(sheet,r).unwrap_or(DEF_ROW_H) as f32*z};
        let merge_rects:HashMap<_,_>=merges.iter().filter_map(|m|borders::merged_rect((m.row,m.column,m.last_row(),m.last_column()),&rows,&cols,column_width,row_height).map(|r|((m.row,m.column),r))).collect();
        let mut cells: Vec<AnyElement> = Vec::with_capacity(rows.len() * cols.len());
        let has_tables = !self.wb.tables_on(sheet).is_empty();
        let sheet_name = self.wb.sheet_name(sheet).unwrap_or_default();
        let has_sparks = self.wb.x.sparklines.iter().any(|g| g.sheet == sheet_name);
        let mut sparks: Vec<(Bounds<Pixels>, Vec<pureoffice_sheet::sparklines::SparkMark>)> = vec![];
        let show_formulas = self.wb.show_formulas(sheet);
        let mut strokes = vec![];
        // 拼写检查: text cells drawn with squiggles this frame (for right-click).
        let drawn = self.x.spell.drawn.clone();
        drawn.borrow_mut().clear();
        let spell_on = crate::spell::enabled();
        let editing_cell = (self.mode != Mode::Ready).then(|| self.cursor());
        // 文字溢出: text running on over the empty cells beside it, in each
        // pane by its own place on the sheet (not while its cell is edited).
        let base = window.text_style();
        let measure = |s: &calc::types::Style, bold: bool, t: &str| {
            let mut spec = base.clone();
            if s.font.b || bold { spec.font_weight = FontWeight::BOLD; }
            if s.font.i { spec.font_style = FontStyle::Italic; }
            spec.font_family = text::font_family(&s.font.name).into();
            f32::from(window.text_system().shape_line(t.to_owned().into(), px(text::font_px(s.font.sz) * z), &[spec.to_run(t.len())], None).width)
        };
        let reach = if self.page_break_preview() { spill::reach(&self.wb, sheet, self.wb.printed_extent(sheet).1, &|s, b, t| measure(s, b, t) / z) } else { 0 };
        let (left_pane, main_pane) = cols.split_at(split_ui::pane_len(&cols, panes.left, panes.fc));
        let mut spills: Vec<(i32, f32, f32, f32, f32, spill::Spill)> = vec![];
        let (mut spilled, mut crossed) = (HashSet::new(), HashSet::new());
        for &(r, ry, rh) in &rows {
            for pane in [left_pane, main_pane] {
                let (Some(&(a, ax, _)), Some(&(b, bx, bw))) = (pane.first(), pane.last()) else { continue };
                for s in spill::row_spills(&self.wb, sheet, r, &merges, (a, b), z, &column_width, &|c| spill::shown(&self.wb, sheet, r, c), &measure) {
                    if editing_cell == Some((r, s.col)) { continue; }
                    let at = |c: i32| if c >= a { ax + (a..c).map(column_width).sum::<f32>() } else { ax - (c..a).map(column_width).sum::<f32>() };
                    spilled.insert((r, s.col));
                    crossed.extend(pane.iter().filter(|c| s.crosses(c.0)).map(|c| (r, c.0)));
                    let (x0, x1) = (at(s.first.max(a)), at(s.last.min(b) + 1).min(bx + bw));
                    if x1 > x0 { spills.push((r, ry, rh, x0, x1 - x0, spill::Spill { x: at(s.col) + s.x - x0, ..s })); }
                }
            }
        }
        // A cell's font, size and color (its table style's where it keeps the automatic ones).
        let dress = |mut el: Div, s: &calc::types::Style, paint: Option<&pureoffice_sheet::tables::TablePaint>| {
            let f = &s.font;
            if f.b {
                el = el.font_weight(FontWeight::BOLD);
            }
            if f.i {
                el = el.italic();
            }
            if f.u {
                el = el.underline();
            }
            if f.strike {
                el = el.line_through();
            }
            // A table's header / dark-row text color shows where the cell keeps the automatic font color.
            if paint.is_some_and(|p| p.bold) { el = el.font_weight(FontWeight::BOLD); }
            if let Some(col) = paint.and_then(|p| self.wb.table_text(p, &f.color)) {
                el = el.text_color(rgb(col));
            } else if f.color != calc::types::Color::None && let Some(col) = parse_color(&self.wb.model.resolve_color(&f.color)) {
                el = el.text_color(col);
            }
            el = el.font_family(text::font_family(&f.name));
            if f.sz > 0 && f.sz != 11 {
                let sz = text::font_px(f.sz) * z;
                el = el.text_size(px(sz)).line_height(px(sz + 4.));
            }
            el
        };
        for &(r, ry, rh) in &rows {
            for &(c, cx_, cw) in &cols {
                // Covered cells paint only the merge's perimeter edges.
                if let Some(m) = cover.get(&(r, c)) {
                    let style = self.wb.model.get_cell_style(sheet, r, c).ok();
                    if let Some(b) = style.as_ref().map(|s| &s.border) {
                        for (side, it) in [(BorderSide::Top, &b.top), (BorderSide::Bottom, &b.bottom), (BorderSide::Left, &b.left), (BorderSide::Right, &b.right)] {
                            let on_edge = match side {
                                BorderSide::Top => r == m.row,
                                BorderSide::Bottom => r == m.last_row(),
                                BorderSide::Left => c == m.column,
                                BorderSide::Right => c == m.last_column(),
                            };
                            if !on_edge {
                                continue;
                            }
                            let Some(i) = it else { continue };
                            let color=borders::color(&self.wb.model.resolve_color(&i.color)).unwrap_or(0);
                            let rect=BorderRect {left:cx_,top:ry,width:cw,height:rh};
                            strokes.extend(borders::edge(side,rect,&i.style,color,z,self.grid_size).into_iter().map(|s|(s,None)));
                        }
                    }
                    continue;
                }
                // Extended style: conditional formatting (dxf, color scale)
                // overlays the base style; data bars and icon sets decorate.
                let ext = self.wb.model.get_extended_cell_style(sheet, r, c).ok();
                // An icon-set rule with 仅图标 suppresses the value.
                let formula = if show_formulas { self.formula_text(sheet, r, c) } else { None };
                let text = match ext.as_ref().and_then(|e| e.icon.as_ref()) {
                    _ if formula.is_some() => formula.clone().unwrap_or_default(),
                    Some(ic) if !ic.show_value => String::new(),
                    _ => self.wb.model.get_formatted_cell_value(sheet, r, c).unwrap_or_default(),
                };
                let style = ext.as_ref().map(|e| &e.style);
                // 表格 styles paint under the cell's own formatting.
                let paint = if has_tables { self.wb.table_paint(sheet, r, c) } else { None };
                let fill = style.and_then(|s| (s.fill.color != calc::types::Color::None).then(|| self.wb.model.resolve_color(&s.fill.color))).and_then(|s| parse_color(&s))
                    .or_else(|| paint.as_ref().and_then(|p| p.fill).map(|f| rgb(f).into()));
                let bordered = style.is_some_and(|s| s.border.top.is_some() || s.border.bottom.is_some() || s.border.left.is_some() || s.border.right.is_some() || s.border.diagonal.is_some());
                // A merge anchor paints over the whole merge rectangle.
                let (mut cw, mut rh) = (cw, rh);
                if let Some(rect)=merge_rects.get(&(r,c)) {
                    (cw,rh)=(rect.width,rect.height);
                }
                let bar = ext.as_ref().and_then(|e| e.data_bar.as_ref()).and_then(|b| {
                    let col = parse_color(&self.wb.model.resolve_color(&b.positive_color))?;
                    // `value` is the fill proportion of the span; `axis_position`
                    // is where zero falls (0 = all-positive range).
                    let (x, w) = if b.axis_position > 0.0 && b.value < b.axis_position {
                        ((cw - 2.) * b.axis_position as f32, (cw - 2.) * (b.axis_position - b.value) as f32)
                    } else {
                        ((cw - 2.) * b.axis_position as f32, (cw - 2.) * (b.value - b.axis_position) as f32)
                    };
                    Some((cx_ + 1. + x, w.max(1.), col))
                });
                if has_sparks && let Some(m) = self.wb.spark_marks(sheet, r, c) { sparks.push((Bounds::new(point(px(cx_ + 2.), px(ry + 2.)), size(px((cw - 4.).max(1.)), px((rh - 4.).max(1.)))), m)); }
                if text.is_empty() && fill.is_none() && !grid_lines && !bordered && bar.is_none() && paint.is_none() && !merges_at.contains_key(&(r, c)) {
                    continue;
                }
                if let Some((bx, bw, bcol)) = bar {
                    cells.push(div().absolute().left(px(bx)).top(px(ry + 3.)).w(px(bw)).h(px(rh - 6.)).bg(bcol).into_any_element());
                }
                // 显示公式 shows formulas left-aligned, like text.
                let ty = if text.is_empty() { None } else if formula.is_some() { Some(calc::types::CellType::Text) } else { self.wb.model.get_cell_type(sheet, r, c).ok() };
                let mut el = div().absolute().left(px(cx_)).top(px(ry)).w(px(cw)).h(px(rh)).px(px(3. * z)).flex().items_end().pb(px(3. * z)).overflow_hidden().whitespace_nowrap().text_size(px(font)).line_height(px(font + 4.)).text_color(fluent::text());
                if grid_lines {
                    el = el.border_b_1().border_color(line).when(!crossed.contains(&(r, c)), |d| d.border_r_1());
                }
                if let Some(f) = fill {
                    el = el.bg(f);
                }
                if let Some(s) = &style {
                    el = dress(el, s, paint.as_ref());
                    use calc::types::HorizontalAlignment as H;
                    let h = s.alignment.as_ref().map(|a| a.horizontal.clone()).unwrap_or(H::General);
                    el = match h {
                        H::Center | H::CenterContinuous => el.justify_center(),
                        H::Right => el.justify_end(),
                        H::General if matches!(ty, Some(calc::types::CellType::Number)) => el.justify_end(),
                        H::General if matches!(ty, Some(calc::types::CellType::LogicalValue | calc::types::CellType::ErrorValue)) => el.justify_center(),
                        _ => el,
                    };
                    el = align_cell_vertical(el, s.alignment.as_ref(), z);
                }
                // Icon-set rule: glyph left, value pinned right (Excel style).
                if let Some(ic) = ext.as_ref().and_then(|e| e.icon.as_ref()) {
                    let col = parse_color(&self.wb.model.resolve_color(&ic.color)).unwrap_or_else(fluent::text);
                    el = el.child(div().flex_none().mr(px(1.)).text_color(col).child(cf_icon_glyph(&ic.icon))).child(div().flex_1());
                }
                if !text.is_empty() && !spilled.contains(&(r, c)) {
                    // 拼写检查: constant text cells (not the one being edited).
                    let spell=spell_on&&formula.is_none()&&matches!(ty,Some(calc::types::CellType::Text))&&!(editing_cell==Some((r,c)))&&self.spell_cell(sheet,r,c);
                    let alignment=style.and_then(|s|s.alignment.as_ref());
                    if alignment.is_some_and(|a|a.wrap_text) {
                        let mut spec=window.text_style();let mut size=font;
                        if let Some(f)=style.map(|s|&s.font) {
                            if f.b {spec.font_weight=FontWeight::BOLD;}
                            if f.i {spec.font_style=FontStyle::Italic;}
                            spec.font_family=text::font_family(&f.name).into();
                            size=text::font_px(f.sz)*z;
                        }
                        let measure=|s:&str|f32::from(window.text_system().shape_line(s.to_owned().into(),px(size),&[spec.to_run(s.len())],None).width);
                        let icon_width=ext.as_ref().and_then(|e|e.icon.as_ref()).map(|ic|measure(cf_icon_glyph(&ic.icon))+1.).unwrap_or(0.);
                        let inset=if grid_lines {1.} else {0.};let height=(rh-inset).max(0.);
                        let layout=text::wrapped_layout(&text,cw-6.*z-icon_width-inset,height,(size+4.*z).round(),z,alignment,measure);
                        let horizontal=text::horizontal(alignment,ty);
                        let mut block=div().absolute().left(px(3.*z+icon_width)).top_0().w(px(layout.width)).h(px(height)).line_height(px(layout.line_height)).overflow_hidden();
                        let mut from=0;
                        for (y,line) in layout.visible_lines(height) {
                            // 拼写检查: each wrapped line on its own, at about its place in the text.
                            let line_el=if spell {let start=text[from..].find(line).map_or(from,|i|from+i);from=start+line.len();spell_ui::cell_line(line.to_owned(),(r,c),start,z,&drawn)} else {line.to_owned().into_any_element()};
                            let row=div().absolute().left_0().top(px(y)).w_full().h(px(layout.line_height)).flex().items_center().overflow_hidden().child(div().flex_none().child(line_el));
                            block=block.child(match horizontal {text::Horizontal::Left=>row,text::Horizontal::Center=>row.justify_center(),text::Horizontal::Right=>row.justify_end()});
                        }
                        el=el.child(block);
                    } else if spell {
                        el=el.child(spell_ui::cell_line(text::single_line(text),(r,c),0,z,&drawn));
                    } else {
                        el=el.child(text::single_line(text));
                    }
                }
                cells.push(el.into_any_element());
                if let Some(p) = paint.as_ref() {
                    let rect=BorderRect {left:cx_,top:ry,width:cw,height:rh};
                    for (side, line) in [(BorderSide::Top, p.top), (BorderSide::Bottom, p.bottom)] {
                        let Some((color, double)) = line else { continue };
                        let st = if double { calc::types::BorderStyle::Double } else { calc::types::BorderStyle::Thin };
                        strokes.extend(borders::edge(side,rect,&st,color,z,self.grid_size).into_iter().map(|s|(s,None)));
                    }
                }
                // Explicit borders paint above cell content.
                if let Some(b) = style.as_ref().map(|s| &s.border).filter(|_| bordered) {
                    let rect=BorderRect {left:cx_,top:ry,width:cw,height:rh};
                    for (side, it) in [(BorderSide::Top, &b.top), (BorderSide::Bottom, &b.bottom), (BorderSide::Left, &b.left), (BorderSide::Right, &b.right)] {
                        let Some(i) = it else { continue };
                        let color=borders::color(&self.wb.model.resolve_color(&i.color)).unwrap_or(0);
                        strokes.extend(borders::edge(side,rect,&i.style,color,z,self.grid_size).into_iter().map(|s|(s,None)));
                    }
                    if !merges_at.contains_key(&(r,c)) && let Some(i)=&b.diagonal {
                        let color=borders::color(&self.wb.model.resolve_color(&i.color)).unwrap_or(0);
                        for up in [false,true] {
                            if if up {b.diagonal_up} else {b.diagonal_down} {
                                let clip=BorderRect {left:0.,top:0.,width:grid_w,height:grid_h.max(100.)};
                                strokes.extend(borders::diagonal(rect,up,&i.style,color,z,Some(clip)).into_iter().map(|s|(s,Some(rect))));
                            }
                        }
                    }
                }
            }
        }
        for (r, ry, rh, x, w, s) in spills {
            let Ok(style) = self.wb.model.get_extended_cell_style(sheet, r, s.col).map(|e| e.style) else { continue };
            let paint = if has_tables { self.wb.table_paint(sheet, r, s.col) } else { None };
            let (text, formula) = spill::shown(&self.wb, sheet, r, s.col);
            let text = text::single_line(text);
            let text = if spell_on && !formula && self.spell_cell(sheet, r, s.col) { spell_ui::cell_line(text, (r, s.col), 0, z, &drawn) } else { text.into_any_element() };
            let el = div().absolute().left(px(x)).top(px(ry)).w(px(w)).h(px(rh)).flex().pb(px(3. * z)).overflow_hidden().whitespace_nowrap().text_size(px(font)).line_height(px(font + 4.)).text_color(fluent::text());
            let el = align_cell_vertical(dress(el, &style, paint.as_ref()), style.alignment.as_ref(), z);
            cells.push(el.debug_selector(move || format!("sheet-spill-{r}-{}", s.col)).child(div().flex_none().ml(px(s.x)).child(text)).into_any_element());
        }
        for m in &merges {
            let Some(&rect)=merge_rects.get(&(m.row,m.column)) else {continue};
            if let Ok(style)=self.wb.model.get_extended_cell_style(sheet,m.row,m.column) && let Some(i)=&style.style.border.diagonal {
                let b=&style.style.border; let color=borders::color(&self.wb.model.resolve_color(&i.color)).unwrap_or(0);
                let clip=BorderRect {left:0.,top:0.,width:grid_w,height:grid_h.max(100.)};
                for up in [false,true] {
                    if if up {b.diagonal_up} else {b.diagonal_down} {strokes.extend(borders::diagonal(rect,up,&i.style,color,z,Some(clip)).into_iter().map(|s|(s,Some(rect))));}
                }
            }
        }
        // Selection rectangle.
        let span = pagebreak_ui::screen_span;
        let sel_rect = span(r1, r2, &rows).zip(span(c1, c2, &cols));
        let arrow_lines = self.arrow_lines(sheet, &rows, &cols);
        // 批注: a red corner on each noted cell; the note card shows for the
        // cell under the pointer, the active cell, or all with 显示批注.
        let mut note_corners: Vec<(f32, f32)> = vec![];
        let mut note_cards: Vec<AnyElement> = vec![];
        let active_note = (self.mode == Mode::Ready && self.dlg.is_none()).then_some((cr, cc));
        for (i, (nr, nc)) in self.wb.comment_cells(sheet).into_iter().enumerate() {
            let Some(((y0, _), (x0, x1))) = span(nr, nr, &rows).zip(span(nc, nc, &cols)) else { continue };
            let x1 = merge_rects.get(&(nr, nc)).map_or(x1, |m| m.left + m.width);
            note_corners.push((x1, y0));
            if (self.show_comments || self.hover_cell == Some((nr, nc)) || active_note == Some((nr, nc))) && let Some(note) = self.wb.comment_at(sheet, nr, nc) {
                note_cards.push(self.comment_card(("note-card", i), note, (x0, y0, x1), grid_w));
            }
        }
        // 超链接: the address under the hovered linked cell (its note wins).
        if let Some((hr, hc)) = self.hover_cell && self.dlg.is_none() && self.wb.comment_at(sheet, hr, hc).is_none()
            && let Some(link) = self.wb.link_at(sheet, hr, hc) && let Some(((_, y1), (x0, _))) = span(hr, hr, &rows).zip(span(hc, hc, &cols)) {
            note_cards.push(self.link_card(&link, (x0, y1), grid_w));
        }
        let note_color = crate::theme::Theme::danger();
        let sel = sel_rect.map(|((y0, y1), (x0, x1))| div().absolute().left(px(x0 - 1.)).top(px(y0 - 1.)).w(px(x1 - x0 + 1.)).h(px(y1 - y0 + 1.)).border_2().border_color(accent).when((r1, c1) != (r2, c2), |d| d.bg(fluent::accent_soft(Family::Sheet))));
        // The 填充柄: a small square on the selection's bottom-right corner,
        // plus the outline of where an in-progress drag would fill to.
        let handle = sel_rect.map(|((_, y1), (_, x1))| div().absolute().left(px(x1 - 4.)).top(px(y1 - 4.)).size(px(6.)).bg(accent).border_1().border_color(gpui::white()));
        let fill_prev = self.filling.and_then(|(fr, fc)| {
            let (fy0, fy1) = span(fr.min(r1), fr.max(r2), &rows)?;
            let (fx0, fx1) = span(fc.min(c1), fc.max(c2), &cols)?;
            Some(div().absolute().left(px(fx0)).top(px(fy0)).w(px(fx1 - fx0)).h(px(fy1 - fy0)).border_1().border_color(accent).into_any_element())
        });
        // 自动筛选: one arrow per header cell of the filter's range, and the
        // dropdown of the open one (sort / checklist / 自定义筛选).
        let mut arrows: Vec<AnyElement> = vec![];
        let mut filter_panel: Option<AnyElement> = None;
        // The sheet's filter and every table's filter buttons; `owner` names the table.
        let sheet_filter = self.wb.auto_filter(sheet).cloned().map(|f| (None, f));
        let table_filters = self.wb.tables_on(sheet).into_iter().filter(|(_, t)| t.header).filter_map(|(_, t)| t.filter.clone().map(|f| (Some(t.name.clone()), f))).collect::<Vec<_>>();
        for (owner, f) in sheet_filter.into_iter().chain(table_filters) {
            for c in f.range.1..=f.range.3 {
                let Some((_, y1)) = span(f.range.0, f.range.0, &rows) else { continue };
                let Some((x0, x1)) = span(c, c, &cols) else { continue };
                let on = f.filters_column(c);
                let open = self.filter_menu == Some(c) && self.wb.filter_table == owner;
                let id: ElementId = match &owner { None => ("f-arrow", c as usize).into(), Some(_) => ("t-arrow", (f.range.0 as usize) << 16 | c as usize).into() };
                let selector = owner.as_ref().map(|_| format!("table-arrow-{}-{c}", f.range.0));
                let owner2 = owner.clone();
                arrows.push(
                    div()
                        .id(id)
                        .when_some(selector, |d, s| d.debug_selector(move || s.clone()))
                        .absolute()
                        .left(px(x1 - 16.))
                        .top(px(y1 - 17.))
                        .size(px(14.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.))
                        .occlude()
                        .cursor_pointer()
                        .bg(fluent::surface())
                        .border_1()
                        .border_color(if on { accent } else { fluent::divider() })
                        .when(open, |d| d.bg(fluent::accent_soft(Family::Sheet)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if !v.settle(cx) { return }
                            v.filter_menu = if open { None } else { Some(c) };
                            v.wb.filter_table = owner2.clone();
                            cx.notify();
                        }))
                        .child(fluent::icon("chevron_down", 9., if on { accent } else { fluent::text_secondary() }))
                        .into_any_element(),
                );
                if open {
                    filter_panel = Some(self.filter_menu_el(c, x0, y1, window, cx));
                }
            }
        }
        // 数据验证序列: the active cell gets a dropdown arrow when its rule
        // supplies choices; choosing one is ordinary typed input.
        let mut dv_panel: Option<AnyElement> = None;
        let dv_arrow = if (r1, c1) == (r2, c2) {
            let (vr, vc) = (r1, c1);
            let values = self.wb.dv_list_values(sheet, vr, vc);
            if values.is_empty() {
                None
            } else {
                let found = span(vr, vr, &rows).zip(span(vc, vc, &cols));
                found.map(|((_, y1), (x0, x1))| {
                    // Beside the cell, clear of its value and the fill handle; inside it
                    // only when the window ends there (left of a filter's arrow).
                    let filter_here = self.wb.auto_filter(sheet).is_some_and(|f| f.range.0 == vr && vc >= f.range.1 && vc <= f.range.3);
                    let left = if x1 + 18. <= self.grid_size.0 { x1 + 4. } else if filter_here { x1 - 30. } else { x1 - 16. };
                    let open = self.dv_menu == Some((vr, vc));
                    if open {
                        dv_panel = Some(self.dv_menu_el(vr, vc, x0, y1, window, cx));
                    }
                    div()
                        .id("dv-arrow")
                        .debug_selector(||"dv-arrow".to_string())
                        .absolute()
                        .left(px(left))
                        .top(px(y1 - 17.))
                        .size(px(14.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.))
                        .occlude()
                        .cursor_pointer()
                        .bg(fluent::surface())
                        .border_1()
                        .border_color(accent)
                        .when(open, |d| d.bg(fluent::accent_soft(Family::Sheet)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.dv_menu = if open { None } else { Some((vr, vc)) };
                            cx.notify();
                        }))
                        .child(fluent::icon("chevron_down", 9., accent))
                        .into_any_element()
                })
            }
        } else { None };
        // The cell editor over the active cell.
        let editing = self.mode != Mode::Ready;
        let editor = span(cr, cr, &rows).zip(span(cc, cc, &cols)).filter(|_| editing).map(|((y0, y1), (x0, x1))| {
            div().absolute().left(px(x0 - 1.)).top(px(y0 - 1.)).min_w(px(x1 - x0 + 2.)).h(px(y1 - y0 + 2.)).px(px(3.)).flex().items_center().bg(fluent::surface()).border_2().border_color(accent).shadow_md().child(self.field.clone())
        });
        // Mouse: one handler pair on the grid layer, hit-testing the layout.
        let hit = {
            let rows = rows.clone();
            let cols = cols.clone();
            move |p: Point<Pixels>, origin: Point<Pixels>| -> Option<(i32, i32)> {
                let (x, y) = (f32::from(p.x - origin.x), f32::from(p.y - origin.y));
                let r = rows.iter().find(|e| y >= e.1 && y < e.1 + e.2)?.0;
                let c = cols.iter().find(|e| x >= e.1 && x < e.1 + e.2)?.0;
                Some((r, c))
            }
        };
        let origin = Rc2::default();
        self.grid_origin=origin.clone();
        let o1 = origin.clone();
        let o2 = origin.clone();
        let drag_view=cx.entity().downgrade();
        let handle_xy = sel_rect.map(|((_, y1), (_, x1))| (x1, y1));
        let (h1, h2, h3) = (hit.clone(), hit.clone(), hit);
        let o3 = o2.clone();
        let grid = div()
            .id("sheet-grid")
            .debug_selector(||"sheet-grid".to_string())
            .relative()
            .flex_1()
            .overflow_hidden()
            .bg(fluent::surface())
            .child(canvas(move |b, _, _| o1.set(b.origin), move |_, _, window, _| {
                let view=drag_view.clone();
                window.on_mouse_event(move |ev:&MouseMoveEvent,phase,_,cx| {
                    if phase==DispatchPhase::Capture { let _=view.update(cx,|v,cx| { if v.chart_drag.is_some() { v.move_chart_drag(ev,cx); cx.stop_propagation(); } else if v.move_drawing_drag(ev,cx) { cx.stop_propagation(); } }); }
                });
                let view=drag_view.clone();
                window.on_mouse_event(move |ev:&MouseUpEvent,phase,_,cx| {
                    if phase==DispatchPhase::Capture && ev.button==MouseButton::Left { let _=view.update(cx,|v,cx| { if v.chart_drag.is_some() { v.finish_chart_drag(cx); cx.stop_propagation(); } else if v.finish_drawing_drag(cx) { cx.stop_propagation(); } }); }
                });
            }).absolute().top_0().left_0().size_full())
            .children(cells)
            .child(canvas(|_,_,_|{},move |b,_,window,_| {
                for (s,clip) in &strokes {
                    let pts=borders::polygon(*s,*clip);
                    if pts.len()<3 {continue;}
                    let mut path=PathBuilder::fill();
                    for (i,(x,y)) in pts.into_iter().enumerate() {
                        let p=b.origin+point(px(x),px(y));
                        if i==0 {path.move_to(p);} else {path.line_to(p);}
                    }
                    path.close();
                    if let Ok(path)=path.build() {window.paint_path(path,rgb(s.color));}
                }
            }).absolute().top_0().left_0().size_full())
            .child(canvas(|_,_,_|{},move |b,_,window,_| sparklines_ui::paint_sparks(&sparks,b.origin,window)).absolute().top_0().left_0().size_full())
            .child(canvas(|_,_,_|{},move |b,_,window,_| audit_ui::paint_arrows(&arrow_lines,b.origin,window)).absolute().top_0().left_0().size_full())
            .child(canvas(|_,_,_|{},move |b,_,window,_| {
                for (x,y) in &note_corners {
                    let mut path=PathBuilder::fill();
                    path.move_to(b.origin+point(px(x-6.),px(*y+1.)));path.line_to(b.origin+point(px(x-1.),px(*y+1.)));path.line_to(b.origin+point(px(x-1.),px(y+6.)));path.close();
                    if let Ok(path)=path.build() {window.paint_path(path,note_color);}
                }
            }).absolute().top_0().left_0().size_full())
            .children(self.page_overlay(&cols,&rows,grid_w,grid_h.max(100.),reach,cx))
            .children(sel)
            .children(handle)
            .children(fill_prev)
            .children(arrows)
            .children(dv_arrow)
            .children(editor)
            .children(note_cards)
            .children(self.floating_drawings(&cols,&rows,grid_w,grid_h.max(100.),cx))
            .children(self.floating_slicers(&cols,&rows,grid_w,grid_h.max(100.),cx))
            .children(self.split_bars(&cols,&rows,grid_w,grid_h.max(100.)))
            .children(self.floating_charts(&cols,&rows,grid_w,grid_h.max(100.),cx))
            .children(filter_panel)
            .children(dv_panel)
            .on_mouse_down(MouseButton::Right, cx.listener(move |v, ev: &MouseDownEvent, _, cx| v.spell_right_click(h3(ev.position, o3.get()), ev, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                // The fill handle sits over the corner cell; grab it first.
                if let Some((hx, hy)) = handle_xy {
                    let p = ev.position - o2.get();
                    if (f32::from(p.x) - hx).abs() <= 6. && (f32::from(p.y) - hy).abs() <= 6. {
                        v.filling = h1(ev.position, o2.get());
                        v.dragging = false;
                        window.focus(&v.field.focus_handle(cx));
                        cx.notify();
                        return;
                    }
                }
                let Some(cell) = h1(ev.position, o2.get()) else { return };
                v.chart_index=None;
                v.x.drawing=None;
                v.x.slicer=None;
                if v.mode != Mode::Ready {
                    v.commit(cx);
                }
                if ev.click_count >= 2 && v.x.brush.is_none() {
                    v.select(cell, cell, cx);
                    v.begin_edit(window, cx);
                    return;
                }
                if ev.modifiers.platform && !ev.modifiers.shift && v.wb.link_at(v.sheet(), cell.0, cell.1).is_some() {
                    v.select(cell, cell, cx);
                    window.focus(&v.field.focus_handle(cx));
                    v.follow_link(cell, cx);
                    return;
                }
                if ev.modifiers.shift {
                    let a = v.anchor;
                    v.wb.select(a, cell);
                    v.history.note_navigation(&v.wb);
                } else {
                    v.select(cell, cell, cx);
                }
                v.dragging = true;
                window.focus(&v.field.focus_handle(cx));
                cx.notify();
            }))
            .on_hover(cx.listener(|v, hovered: &bool, _, cx| if !*hovered && v.hover_cell.take().is_some() { cx.notify(); }))
            .on_mouse_move(cx.listener(move |v, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button.is_none() && v.filling.is_none() {
                    let cell = h2(ev.position, origin.get());
                    if cell != v.hover_cell {
                        let noted = |c: Option<(i32, i32)>| c.is_some_and(|(r, c)| v.wb.comment_at(v.sheet(), r, c).is_some() || v.wb.link_at(v.sheet(), r, c).is_some());
                        let repaint = noted(cell) || noted(v.hover_cell);
                        v.hover_cell = cell;
                        if repaint { cx.notify(); }
                    }
                }
                if v.filling.is_some() {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    if let Some(cell) = h2(ev.position, origin.get()) {
                        v.filling = Some(cell);
                        cx.notify();
                    }
                    return;
                }
                if !v.dragging || ev.pressed_button != Some(MouseButton::Left) {
                    v.dragging = false;
                    return;
                }
                if let Some(cell) = h2(ev.position, origin.get()) {
                    let a = v.anchor;
                    v.wb.select(a, cell);
                    v.history.note_navigation(&v.wb);
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, cx| {
                if std::mem::take(&mut v.dragging) && v.x.brush.is_some() { v.apply_brush(cx); }
                if let Some((r, c)) = v.filling.take() {
                    let (r1, c1, r2, c2) = v.wb.selection();
                    if v.refuse_area((r1.min(r), c1.min(c), r2.max(r), c2.max(c)), cx) { return }
                    match v.wb.fill_to(r, c) {
                        Ok(Some((a, b, x, y))) => {
                            v.wb.select((a, b), (x, y));
                            v.history.note_navigation(&v.wb);
                            v.changed(cx);
                        }
                        Ok(None) => cx.notify(),
                        Err(e) => {
                            v.note = Some(e.into());
                            cx.notify();
                        }
                    }
                }
            }))
            .on_scroll_wheel(cx.listener(|v, ev: &ScrollWheelEvent, _, cx| {
                v.scroll_grid(ev,cx);
            }));
        // Column and row headers.
        let head_bg = if crate::theme::dark() { fluent::window_bg() } else { hex(0xF5F5F5) };
        let col_heads = div().relative().h(px(HEAD_H)).flex_1().overflow_hidden().bg(head_bg).border_b_1().border_color(fluent::stroke()).children(cols.iter().map(|&(c, x, w)| {
            let on = c >= c1 && c <= c2;
            div()
                .id(("ch", c as usize))
                .absolute()
                .left(px(x))
                .w(px(w))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .border_r_1()
                .border_color(fluent::divider())
                .text_size(px(12.))
                .text_color(if on { accent } else { fluent::text_secondary() })
                .when(on, |d| d.bg(fluent::accent_soft(Family::Sheet)).border_b_2().border_color(accent))
                .cursor_pointer()
                .on_click(cx.listener(move |v, _, _, cx| if v.settle(cx) { v.select2((1, c), (1_048_576, c), true, cx) }))
                .child(column_name(c))
        }));
        let row_heads = div().relative().w(px(ROW_HEAD_W)).h_full().overflow_hidden().bg(head_bg).border_r_1().border_color(fluent::stroke()).children(rows.iter().map(|&(r, y, h)| {
            let on = r >= r1 && r <= r2;
            div()
                .id(("rh", r as usize))
                .absolute()
                .top(px(y))
                .h(px(h))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .border_b_1()
                .border_color(fluent::divider())
                .text_size(px(12.))
                .text_color(if on { accent } else { fluent::text_secondary() })
                .when(on, |d| d.bg(fluent::accent_soft(Family::Sheet)))
                .cursor_pointer()
                .on_click(cx.listener(move |v, _, _, cx| if v.settle(cx) { v.select2((r, 1), (r, 16384), true, cx) }))
                .child(r.to_string())
        }));
        // Formula bar: name box + content.
        let name = if (r1, c1) == (r2, c2) { format!("{}{}", column_name(cc), cr) } else { format!("{}{}:{}{}", column_name(c1), r1, column_name(c2), r2) };
        if !self.name_field.focus_handle(cx).is_focused(window) && self.name_field.read(cx).text!=name {self.name_field.update(cx,|f,cx|f.set_text(&name,cx));}
        let content: SharedString = if editing { self.field.read(cx).text.clone().into() } else if self.wb.formula_hidden(sheet, cr, cc) { SharedString::default() } else { self.wb.model.get_cell_content(sheet, cr, cc).unwrap_or_default().into() };
        let formula = div()
            .h(px(FORMULA_H))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .bg(fluent::surface())
            .border_b_1()
            .border_color(fluent::divider())
            .child(div().id("sheet-name-box").w(px(110.)).h(px(22.)).px(px(6.)).flex().items_center().border_1().border_color(if self.name_error {crate::theme::Theme::danger()} else {fluent::stroke()}).rounded(px(4.)).text_size(px(12.)).on_mouse_down(MouseButton::Left,cx.listener(|v,_,_,cx|{v.commit(cx);cx.stop_propagation();})).child(self.name_field.clone()))
            .child(div().text_color(fluent::text_secondary()).text_size(px(13.)).italic().child("fx"))
            .child(
                div()
                    .id("formula-content")
                    .flex_1()
                    .h(px(22.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .border_1()
                    .border_color(fluent::stroke())
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .text_color(fluent::text())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .cursor_text()
                    .on_click(cx.listener(|v, _, window, cx| {
                        if v.mode == Mode::Ready {
                            v.begin_edit(window, cx);
                        }
                    }))
                    .child(content),
            );
        // Sheet tabs: hidden sheets are left out; a tab color underlines.
        let names = self.wb.sheet_names();
        let tab_menu = self.tab_menu.map(|(s, at)| self.tab_menu_el(s, at, window, cx));
        let tab_colors: Vec<Option<u32>> = (0..names.len() as u32).map(|i| if self.wb.sheet_visible(i) { self.wb.tab_color(i) } else { Some(u32::MAX) }).collect();
        let tabs = div()
            .h(px(TABS_H))
            .flex()
            .items_center()
            .gap(px(2.))
            .px(px(8.))
            .bg(fluent::window_bg())
            .border_t_1()
            .border_color(fluent::divider())
            .children(names.into_iter().enumerate().filter(|(i, _)| tab_colors[*i] != Some(u32::MAX)).map(|(i, n)| {
                let on = i as u32 == sheet;
                let color = tab_colors[i];
                div()
                    .id(("sheet-tab", i))
                    .debug_selector(move || format!("sheet-tab-{i}"))
                    .h(px(24.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(fluent::surface()).text_color(accent).font_weight(FontWeight::SEMIBOLD).border_b_2().border_color(accent))
                    .when(!on, |d| d.text_color(fluent::text_secondary()).hover(|d| d.bg(fluent::hover())))
                    .when_some(color, |d, c| d.border_b_2().border_color(rgb(c)))
                    .on_mouse_down(MouseButton::Left,cx.listener(move |v,ev:&MouseDownEvent,window,cx|if ev.click_count>=2 {v.open_rename_sheet(i as u32,window,cx);window.prevent_default();cx.stop_propagation();}))
                    .on_mouse_down(MouseButton::Right,cx.listener(move |v,ev:&MouseDownEvent,_,cx| {
                        if v.dlg.is_some(){return;}
                        v.commit(cx);
                        v.show_sheet(i as u32);
                        v.history.note_navigation(&v.wb);
                        v.tab_menu = Some((i as u32, ev.position));
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if v.dlg.is_some(){return;}
                        v.commit(cx);
                        v.show_sheet(i as u32);
                        v.history.note_navigation(&v.wb);
                        cx.notify();
                    }))
                    .child(n)
            }))
            .child(
                div()
                    .id("sheet-add")
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|d| d.bg(fluent::hover()))
                    .on_click(cx.listener(|v, _, _, cx| if v.dlg.is_none(){v.add_sheet(cx)}))
                    .child(fluent::icon("add", 14., fluent::text_secondary())),
            )
            .children(tab_menu);
        // The field stays in the tree (it holds focus) even when hidden.
        let hidden_field = (!editing).then(|| div().absolute().size(px(1.)).overflow_hidden().opacity(0.).child(self.field.clone()));
        div()
            .size_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .key_context("Sheet")
            .on_mouse_down(MouseButton::Left,cx.listener(Self::retain_input_focus))
            .on_action(cx.listener(|v,_:&crate::editor::keymap::Undo,_,cx| { if v.dlg.is_none() { v.commit(cx); v.undo(cx); } }))
            .on_action(cx.listener(|v,_:&crate::editor::keymap::Redo,_,cx| { if v.dlg.is_none() { v.commit(cx); v.redo(cx); } }))
            .capture_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| v.on_key(ev, window, cx)))
            // The field binds these itself; while a cell is only selected
            // (or being typed into, for arrows) they belong to the grid.
            .capture_action(cx.listener(|v, _: &field::Up, w, cx| v.grid_arrow(-1, 0, false,w, cx)))
            .capture_action(cx.listener(|v, _: &field::Down, w, cx| v.grid_arrow(1, 0, false,w, cx)))
            .capture_action(cx.listener(|v, _: &field::Left, w, cx| v.grid_arrow(0, -1, false,w, cx)))
            .capture_action(cx.listener(|v, _: &field::Right, w, cx| v.grid_arrow(0, 1, false,w, cx)))
            .capture_action(cx.listener(|v, _: &field::SelectLeft, w, cx| v.grid_arrow(0, -1, true,w, cx)))
            .capture_action(cx.listener(|v, _: &field::SelectRight, w, cx| v.grid_arrow(0, 1, true,w, cx)))
            .capture_action(cx.listener(|v, _: &field::Copy, w, cx| v.ready(w, cx, |v, cx| v.copy(false, cx))))
            .capture_action(cx.listener(|v, _: &field::Cut, w, cx| v.ready(w, cx, |v, cx| v.copy(true, cx))))
            .capture_action(cx.listener(|v, _: &field::Paste, w, cx| v.ready(w, cx, |v, cx| v.paste(cx))))
            .capture_action(cx.listener(|v, _: &field::Delete, w, cx| v.ready(w, cx, |v, cx| v.delete_picked(cx))))
            .capture_action(cx.listener(|v, _: &field::Backspace, w, cx| v.ready(w, cx, |v, cx| v.delete_picked(cx))))
            .capture_action(cx.listener(|v, _: &field::SelectAll, w, cx| v.ready(w, cx, |v, cx| { let (r, c) = v.wb.used(v.sheet()); v.select((1, 1), (r.max(1), c.max(1)), cx) })))
            .capture_action(cx.listener(|v, _: &field::Home, w, cx| v.ready(w, cx, |v, cx| { let r = v.cursor().0; v.select((r, 1), (r, 1), cx) })))
            .capture_action(cx.listener(|v, _: &field::DocumentHome, w, cx| v.ready(w, cx, |v, cx| v.select((1, 1), (1, 1), cx))))
            .capture_action(cx.listener(|v, _: &field::DocumentEnd, w, cx| v.ready(w, cx, |v, cx| { let (r, c) = v.wb.used(v.sheet()); v.select((r.max(1), c.max(1)), (r.max(1), c.max(1)), cx) })))
            .capture_action(cx.listener(|v, _: &field::Undo, w, cx| v.ready(w, cx, |v, cx| v.undo(cx))))
            .capture_action(cx.listener(|v, _: &field::Redo, w, cx| v.ready(w, cx, |v, cx| v.redo(cx))))
            .child(formula)
            .children(self.find.as_ref().map(|(f, r)| {
                let bx = |e: &Entity<TextField>| div().w(px(200.)).h(px(24.)).px(px(6.)).flex().items_center().bg(fluent::surface()).border_1().border_color(fluent::stroke()).rounded(px(4.)).child(e.clone());
                let btn = |id: &'static str, label: &'static str| div().id(id).h(px(24.)).px(px(10.)).flex().items_center().rounded(px(4.)).border_1().border_color(fluent::stroke()).bg(fluent::surface()).text_size(px(12.)).text_color(fluent::text()).cursor_pointer().hover(|d| d.bg(fluent::hover())).child(crate::ui::ui_text(label));
                div()
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .bg(fluent::window_bg())
                    .border_b_1()
                    .border_color(fluent::divider())
                    .text_size(px(12.))
                    .child(fluent::icon("search", 16., fluent::text_secondary()))
                    .child(bx(f))
                    .child(btn("find-next", crate::settings::tr("查找下一个", "Find next")).on_click(cx.listener(|v, _, _, cx| v.find_next(cx))))
                    .child(bx(r))
                    .child(btn("replace-all", crate::settings::tr("全部替换", "Replace all")).on_click(cx.listener(|v, _, _, cx| v.replace_all(cx))))
                    .child(div().flex_1())
                    .child(div().id("find-close").size(px(24.)).flex().items_center().justify_center().rounded(px(4.)).cursor_pointer().hover(|d| d.bg(fluent::hover())).on_click(cx.listener(|v, _, w, cx| v.close_find(w, cx))).child(fluent::icon("dismiss", 14., fluent::text_secondary())))
            }))
            .children(self.outline_bar(false, &cols, head_bg, cx).map(|bar| div().flex().child(div().w(px(ROW_HEAD_W + row_bar)).flex().justify_end().bg(head_bg).border_r_1().border_b_1().border_color(fluent::stroke()).children(self.outline_levels(false, cx))).child(bar)))
            .child(div().flex().when(row_bar > 0., |d| d.child(div().w(px(row_bar)).h(px(HEAD_H)).bg(head_bg).border_r_1().border_b_1().border_color(fluent::stroke()).children(self.outline_levels(true, cx)))).child(div().w(px(ROW_HEAD_W)).h(px(HEAD_H)).bg(head_bg).border_r_1().border_b_1().border_color(fluent::stroke())).child(col_heads))
            .child(div().flex().flex_1().min_h_0().children(self.outline_bar(true, &rows, head_bg, cx)).child(row_heads).child(grid))
            .child(tabs)
            .when(self.chart_index.is_some(), |d| d.child(self.chart_panel(cx)))
            .when(self.current_pivot().is_some(),|d|d.child(self.pivot_panel(cx)))
            .children(hidden_field)
            .when(self.dlg.is_some(), |d| d.child(self.dialog_el(window, cx)))
            .children(self.x.spell.dialog.clone())
            .children(self.spell_menu_el(window, cx))
    }
}

fn rename_backdrop_shield(on_click:impl Fn(&ClickEvent,&mut Window,&mut App)+'static)->impl IntoElement {
    div().id("sheet-rename-backdrop").absolute().inset_0().bg(crate::fd::scrim_color())
        .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
        .on_mouse_up(MouseButton::Left,|_,_,cx|cx.stop_propagation())
        .on_click(on_click)
}

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}

fn align_cell_vertical(el:Div, alignment:Option<&calc::types::Alignment>, zoom:f32) -> Div {
    use calc::types::VerticalAlignment as V;
    match alignment.map(|a|&a.vertical) {
        Some(V::Top | V::Justify) => el.items_start().pt(px(2.*zoom)),
        Some(V::Center | V::Distributed) => el.items_center().pt(px(3.*zoom)),
        _ => el.items_end(),
    }
}

#[cfg(test)]
mod alignment_tests {
    use super::{align_cell_vertical, calc, div, AlignItems};
    use gpui::Styled;

    #[test]
    fn cell_vertical_alignment_ignores_wrap_mode() {
        use calc::types::{Alignment,VerticalAlignment as V};
        for wrap_text in [false,true] {
            for (vertical,expected) in [(V::Top,AlignItems::FlexStart),(V::Center,AlignItems::Center),(V::Bottom,AlignItems::FlexEnd)] {
                let alignment=Alignment{vertical,wrap_text,..Default::default()};
                let mut cell=align_cell_vertical(div(),Some(&alignment),1.);
                assert_eq!(cell.style().align_items,Some(expected));
            }
        }
        assert_eq!(align_cell_vertical(div(),None,1.).style().align_items,Some(AlignItems::FlexEnd));
    }
}

#[cfg(test)]
mod manager_layout_tests {
    use gpui::px;

    #[test]
    fn manager_width_stays_within_viewport_and_caps_at_640() {
        for viewport in [0.,80.,320.,480.,1024.,1600.] {
            let width=super::manager_dialog_width(viewport);
            assert!(width<=640.);
            assert!(width<=(viewport-80.).max(0.));
        }
        assert_eq!(super::manager_dialog_width(1024.),640.);
        assert_eq!(super::manager_dialog_width(1600.),640.);
        assert_eq!(super::manager_dialog_width(480.),400.);
    }

    #[test]
    fn dialog_height_stays_within_viewport_margin_policy() {
        for height in [0.,80.,200.,600.,900.,1200.] {
            for manager in [false,true] {
                let max=f32::from(super::sheet_dialog_max_height(px(height),manager));
                assert!((0. ..=height).contains(&max));
            }
        }
        assert_eq!(f32::from(super::sheet_dialog_max_height(px(900.),false)),700.);
        assert_eq!(f32::from(super::sheet_dialog_max_height(px(900.),true)),700.);
    }
}

#[cfg(test)]
mod border_geometry_tests {
    use super::{BorderSide, cell_border_rect};

    fn inside(rect: super::BorderRect, viewport: (f32, f32)) {
        assert!(rect.left >= 0., "left: {rect:?}");
        assert!(rect.top >= 0., "top: {rect:?}");
        assert!(rect.left + rect.width <= viewport.0 + 0.001, "right: {rect:?}, viewport: {viewport:?}");
        assert!(rect.top + rect.height <= viewport.1 + 0.001, "bottom: {rect:?}, viewport: {viewport:?}");
    }

    fn visible_stroke(rect: super::BorderRect, side: BorderSide, viewport: (f32, f32)) {
        match side {
            BorderSide::Top | BorderSide::Bottom => {
                assert!(rect.top >= 0. && rect.top + rect.height <= viewport.1 + 0.001, "stroke: {rect:?}");
                assert!(rect.left >= -1. && rect.left + rect.width <= viewport.0 + 0.001, "segment: {rect:?}");
            }
            BorderSide::Left | BorderSide::Right => {
                assert!(rect.left >= 0. && rect.left + rect.width <= viewport.0 + 0.001, "stroke: {rect:?}");
                assert!(rect.top >= -1. && rect.top + rect.height <= viewport.1 + 0.001, "segment: {rect:?}");
            }
        }
    }

    #[test]
    fn normal_cell_thin_and_thick_borders_stay_visible_at_each_viewport_edge_and_zoom() {
        for zoom in [0.5, 0.75, 1., 1.5, 2., 3.] {
            let viewport = (800., 600.);
            let width = 25. * zoom;
            let height = 20. * zoom;
            let cases = [
                (BorderSide::Top, 30. * zoom, 0., width, height),
                (BorderSide::Left, 0., 30. * zoom, width, height),
                (BorderSide::Bottom, 30. * zoom, viewport.1 - height, width, height),
                (BorderSide::Right, viewport.0 - width, 30. * zoom, width, height),
            ];
            for stroke in [1., 3.] {
                for (side, x, y, width, height) in cases {
                    let rect = cell_border_rect(side, x, y, width, height, stroke, viewport);
                    inside(rect, viewport);
                    match side {
                        BorderSide::Top => { assert_eq!(rect.top, 0.); assert_eq!(rect.height, stroke); }
                        BorderSide::Left => { assert_eq!(rect.left, 0.); assert_eq!(rect.width, stroke); }
                        BorderSide::Bottom => { assert!((rect.top + rect.height - viewport.1).abs() < 0.001); assert_eq!(rect.height, stroke); }
                        BorderSide::Right => { assert!((rect.left + rect.width - viewport.0).abs() < 0.001); assert_eq!(rect.width, stroke); }
                    }
                }
            }
        }
    }

    #[test]
    fn merged_perimeter_edges_stay_inside_and_interior_edges_keep_centered_geometry() {
        for zoom in [0.5, 1., 2., 3.] {
            let viewport = (800., 600.);
            let merged = (0., 0., viewport.0, viewport.1);
            for stroke in [1., 3.] {
                for side in [BorderSide::Top, BorderSide::Bottom, BorderSide::Left, BorderSide::Right] {
                    visible_stroke(cell_border_rect(side, merged.0, merged.1, merged.2, merged.3, stroke, viewport), side, viewport);
                }
                let top_left = cell_border_rect(BorderSide::Top, 0., 0., 50. * zoom, 40. * zoom, stroke, viewport);
                let top_right = cell_border_rect(BorderSide::Top, 50. * zoom, 0., 50. * zoom, 40. * zoom, stroke, viewport);
                visible_stroke(top_left, BorderSide::Top, viewport);
                visible_stroke(top_right, BorderSide::Top, viewport);
                assert_eq!(top_left.top, 0.);
                assert_eq!(top_right.top, 0.);
            }
            let interior = cell_border_rect(BorderSide::Top, 20. * zoom, 20. * zoom, 30. * zoom, 20. * zoom, 3., viewport);
            assert!((interior.top - (20. * zoom - 1.5)).abs() < 0.001);
        }
    }
}

fn scroll_start(current:i32,frozen:i32,delta:i32,limit:i32) -> i32 {
    let first=frozen.saturating_add(1).clamp(1,limit);
    current.max(first).saturating_add(delta).clamp(first,limit)
}

#[cfg(test)]
mod navigation_tests {
    use super::SheetView;
    use gpui::{px,size,Focusable};
    use pureoffice_sheet::Workbook;

    /// 查找 and 全部替换 with a cell still being typed in: it counts, and does
    /// not come back over the replacement.
    #[gpui::test]
    fn finding_and_replacing_settle_the_cell_being_typed(cx:&mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::bind_keys);
        let mut wb=Workbook::new("find");
        wb.fill(0,&[vec!["cat".into(),"a cat".into()]]).unwrap();
        let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"find".into(),window,cx));
        cx.simulate_resize(size(px(900.),px(700.)));
        let cells=|v:&SheetView|[1,2].map(|c|v.wb.model.get_cell_content(0,1,c).unwrap());
        for (typed,next) in [("big cat",(1,2)),("dog",(1,2))] {
            view.update_in(cx,|v,w,cx|{v.open_find(w,cx);let (f,r)=v.find.clone().unwrap();f.update(cx,|f,cx|f.set_text("cat",cx));r.update(cx,|f,cx|f.set_text("cow",cx));v.select((1,1),(1,1),cx);w.focus(&v.field.focus_handle(cx));});
            cx.update(|window,app|window.draw(app).clear());
            cx.simulate_input(typed);
            view.update_in(cx,|v,w,cx|{assert!(v.mode!=super::Mode::Ready);let f=v.find.clone().unwrap().0;w.focus(&f.focus_handle(cx));v.find_next(cx);});
            view.update(cx,|v,_|assert_eq!((cells(v),v.cursor(),v.mode==super::Mode::Ready),([typed.into(),"a cat".into()],next,true)));
        }
        view.update_in(cx,|v,w,cx|{v.select((1,1),(1,1),cx);w.focus(&v.field.focus_handle(cx));});
        cx.update(|window,app|window.draw(app).clear());
        cx.simulate_input("cat cat");
        view.update(cx,|v,cx|{v.replace_all(cx);assert_eq!(cells(v),["cow cow","a cow"]);assert!(v.mode==super::Mode::Ready);});
        view.update(cx,|v,cx|{v.commit(cx);assert_eq!(cells(v),["cow cow","a cow"]);v.undo(cx);assert_eq!(cells(v),["cat cat","a cat"]);});
    }

    #[gpui::test]
    fn ctrl_home_and_ctrl_end_use_sheet_bounds(cx:&mut gpui::TestAppContext) {
        cx.update(crate::input::bind_keys);
        cx.update(super::bind_keys);
        let mut wb=Workbook::new("navigation");
        let rows=(0..4).map(|r|(0..3).map(|c|format!("{r},{c}")).collect::<Vec<_>>()).collect::<Vec<_>>();
        wb.fill(0,&rows).unwrap();
        let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"navigation".into(),window,cx));
        cx.simulate_resize(size(px(900.),px(700.)));
        cx.update(|window,app|view.update(app,|v,cx|{v.wb.select((3,2),(3,2));window.focus(&v.field.focus_handle(cx));}));
        cx.update(|window,app|window.draw(app).clear());
        cx.simulate_keystrokes("ctrl-home");
        view.update(cx,|v,_|assert_eq!(v.cursor(),(1,1)));
        cx.simulate_keystrokes("ctrl-end");
        view.update(cx,|v,_|assert_eq!(v.cursor(),(4,3)));
    }
}

#[cfg(test)]
mod scroll_tests {
    #[test]
    fn frozen_scroll_has_no_dead_zone_and_stays_in_sheet() {
        use super::scroll_start;
        assert_eq!(scroll_start(1,11,1,1_048_576),13);
        assert_eq!(scroll_start(1,7,1,16_384),9);
        assert_eq!(scroll_start(12,11,-1,1_048_576),12);
        assert_eq!(scroll_start(20,11,-3,1_048_576),17);
        assert_eq!(scroll_start(1,0,-1,1_048_576),1);
        assert_eq!(scroll_start(16_384,0,i32::MAX,16_384),16_384);
    }
}

#[cfg(test)]
mod compatibility_tests {
    use super::{backup_ext,backup_kind,save_as_ext,SheetView};
    use pureoffice_opc::FileKind;

    #[test]
    fn sheet_save_targets_keep_macro_format_and_kind_fallback() {
        assert_eq!(SheetView::save_kind(std::path::Path::new("book.XLSM")),FileKind::Xlsm);
        assert_eq!(SheetView::save_kind(std::path::Path::new("book.xml")),FileKind::Xlsx);
        assert_eq!(save_as_ext(FileKind::Xlsx,true,false),"xlsm");
        assert_eq!(backup_kind(true),FileKind::Xlsm);
        assert_eq!(backup_ext(true),"xlsm");
        assert_eq!(backup_kind(false),FileKind::Xlsx);
        assert_eq!(backup_ext(false),"xlsx");
    }
}

#[cfg(test)]
mod foreign_chart_recovery_tests {
    use pureoffice_opc::{FileKind, chart::{Chart,ChartKind,Series,SeriesPlot}};
    use pureoffice_sheet::Workbook;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64,Ordering};

    struct Temp(PathBuf);
    impl Drop for Temp { fn drop(&mut self) { let _=std::fs::remove_dir_all(&self.0); } }
    static NEXT_HOME:AtomicU64=AtomicU64::new(0);
    fn recovery_home(id:&str)->Temp {
        let real_home=std::env::var_os("HOME").map(PathBuf::from).map(|home|home.join("Documents/PureOffice"));
        let configured=std::env::var_os("PURE_OFFICE_HOME").map(PathBuf::from).filter(|candidate|!real_home.as_ref().is_some_and(|real|candidate==real||candidate.canonicalize().ok().zip(real.canonicalize().ok()).is_some_and(|(candidate,real)|candidate==real)));
        let parent=configured.unwrap_or_else(std::env::temp_dir);
        let dir=Temp(parent.join(format!("{id}-{}-{}",std::process::id(),NEXT_HOME.fetch_add(1,Ordering::Relaxed))));std::fs::create_dir_all(&dir.0).unwrap();dir
    }

    #[test]
    fn refreshed_chart_survives_recovery_serialization() {
        let mut wb=Workbook::new("Chart recovery");wb.rename_sheet(0,"Data").unwrap();wb.model.new_sheet().unwrap();wb.rename_sheet(1,"Display").unwrap();
        for (row,col,value) in [(1,1,"Category"),(2,1,"A"),(3,1,"B"),(4,1,"C"),(1,2,"Sales"),(2,2,"10"),(3,2,"20"),(4,2,"30")] {wb.model.set_user_input(0,row,col,value).unwrap();}
        wb.model.evaluate();let chart=Chart{title:"Imported".into(),kind:ChartKind::Column,categories:vec!["old A".into(),"old B".into(),"old C".into()],series:vec![Series{name:"Sales".into(),values:vec![Some(1.),Some(2.),Some(3.)],category_formula:Some("'Data'!$A$2:$A$4".into()),value_formula:Some("'Data'!$B$2:$B$4".into()),plot:None,x:None}],colors:vec![]};let part=wb.add_chart(1,chart,None).unwrap();
        let opened=Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"Chart recovery").unwrap();let mut wb=opened;assert!(wb.charts[0].range.is_none());wb.model.set_user_input(0,3,2,"27").unwrap();wb.model.evaluate();wb.refresh_chart(&part).unwrap();let saved=wb.save(FileKind::Xlsx).unwrap();
        let id=format!("chart-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());let dir=recovery_home(&id);let meta=pureoffice_core::recovery::BackupMeta{id:id.clone(),title:"Chart recovery".into(),path:None,saved_at:1,kind:"xlsx".into()};pureoffice_core::recovery::write(&dir.0,&meta,&saved).unwrap();let bytes=pureoffice_core::recovery::read(&dir.0,&id).unwrap();let restored=Workbook::open(&bytes,FileKind::Xlsx,"Recovered chart").unwrap();
        assert!(restored.charts[0].range.is_none());assert_eq!(restored.charts[0].chart.categories,vec!["A","B","C"]);assert_eq!(restored.charts[0].chart.series[0].values,vec![Some(10.),Some(27.),Some(30.)]);assert_eq!(restored.charts[0].chart.series[0].value_formula.as_deref(),Some("'Data'!$B$2:$B$4"));
    }

    #[test]
    fn refreshed_combo_chart_survives_recovery_serialization() {
        let mut wb=Workbook::new("Combo recovery");wb.rename_sheet(0,"Data").unwrap();wb.model.new_sheet().unwrap();wb.rename_sheet(1,"Display").unwrap();
        for (row,col,value) in [(1,1,"Category"),(2,1,"A"),(3,1,"B"),(4,1,"C"),(1,2,"Sales"),(2,2,"10"),(3,2,"20"),(4,2,"30"),(1,3,"Profit"),(2,3,"2"),(3,3,"4"),(4,3,"6")] {wb.model.set_user_input(0,row,col,value).unwrap();}
        wb.model.evaluate();let chart=Chart {title:"Imported Combo".into(),kind:ChartKind::Combo,categories:vec!["old A".into(),"old B".into(),"old C".into()],series:vec![
            Series{name:"Sales".into(),values:vec![Some(1.),Some(2.),Some(3.)],category_formula:Some("'Data'!$A$2:$A$4".into()),value_formula:Some("'Data'!$B$2:$B$4".into()),plot:Some(SeriesPlot::Column),x:None},
            Series{name:"Profit".into(),values:vec![Some(4.),Some(5.),Some(6.)],category_formula:Some("'Data'!$A$2:$A$4".into()),value_formula:Some("'Data'!$C$2:$C$4".into()),plot:Some(SeriesPlot::Line),x:None},
        ],colors:vec![Some(0x123456),Some(0x654321)]};let part=wb.add_chart(1,chart,None).unwrap();let mut wb=Workbook::open(&wb.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"Combo recovery").unwrap();
        assert!(wb.charts[0].range.is_none());wb.model.set_user_input(0,3,3,"27").unwrap();wb.model.evaluate();wb.refresh_chart(&part).unwrap();let refreshed=wb.charts[0].chart.clone();let saved=wb.save(FileKind::Xlsx).unwrap();
        let id=format!("combo-chart-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());let dir=recovery_home(&id);let meta=pureoffice_core::recovery::BackupMeta{id:id.clone(),title:"Combo recovery".into(),path:None,saved_at:1,kind:"xlsx".into()};pureoffice_core::recovery::write(&dir.0,&meta,&saved).unwrap();let bytes=pureoffice_core::recovery::read(&dir.0,&id).unwrap();let restored=Workbook::open(&bytes,FileKind::Xlsx,"Recovered Combo chart").unwrap();
        let chart=&restored.charts[0].chart;assert!(restored.charts[0].range.is_none());assert_eq!(chart.kind,ChartKind::Combo);assert_eq!(chart.categories,refreshed.categories);assert_eq!(chart.series,refreshed.series);assert_eq!(chart.series.iter().map(|s|s.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Line)]);assert_eq!(chart.series[0].value_formula.as_deref(),Some("'Data'!$B$2:$B$4"));assert_eq!(chart.series[1].values,vec![Some(2.),Some(27.),Some(6.)]);assert_eq!(chart.colors,vec![Some(0x123456),Some(0x654321)]);
    }
}

#[cfg(test)]
mod time_input_tests {
    use super::submit_cell_input;
    use pureoffice_opc::FileKind;
    use pureoffice_sheet::{Workbook,calc::cell::CellValue,calc::expressions::types::Area,history::WorkbookHistory};

    fn workbook()->Workbook {
        let mut wb=Workbook::new("time input");wb.model.set_user_input(0,4,3,"0.5").unwrap();wb.model.set_user_input(0,4,8,"=C4").unwrap();
        for (column,format) in [(3,"h:mm"),(8,"0.00")] {wb.model.update_range_style(&Area {sheet:0,row:4,column,width:1,height:1},"num_fmt",format).unwrap();}
        wb.model.evaluate();wb
    }

    fn number(wb:&Workbook,row:i32,column:i32)->f64 {
        match wb.model.get_model().get_cell_value_by_index(0,row,column).unwrap() {CellValue::Number(value)=>value,other=>panic!("expected number, got {other:?}")}
    }

    fn cell(wb:&Workbook,row:i32,column:i32)->CellValue {
        wb.model.get_model().get_cell_value_by_index(0,row,column).unwrap()
    }

    #[test]
    fn typed_time_is_numeric_and_survives_undo_and_file_roundtrips() {
        let mut wb=workbook();let mut history=WorkbookHistory::new(&wb);
        submit_cell_input(&mut wb,0,4,3,"6:00").unwrap();assert!(history.record(&wb));
        assert_eq!(number(&wb,4,3),0.25);assert_eq!(number(&wb,4,8),0.25);assert_eq!(wb.model.get_cell_content(0,4,3).unwrap(),"6:00");assert_eq!(wb.model.get_cell_content(0,4,8).unwrap(),"=C4");
        assert_eq!(wb.model.get_cell_style(0,4,3).unwrap().num_fmt,"h:mm");assert_eq!(wb.model.get_formatted_cell_value(0,4,3).unwrap(),"6:00");assert_eq!(wb.model.get_formatted_cell_value(0,4,8).unwrap(),"0.25");
        assert!(history.undo(&mut wb).unwrap());assert_eq!(number(&wb,4,3),0.5);assert_eq!(number(&wb,4,8),0.5);assert_eq!(wb.model.get_cell_style(0,4,3).unwrap().num_fmt,"h:mm");
        assert!(history.redo(&mut wb).unwrap());assert_eq!(number(&wb,4,3),0.25);assert_eq!(number(&wb,4,8),0.25);
        for kind in [FileKind::Xlsx,FileKind::Xls] {let bytes=wb.save(kind).unwrap();let reopened=Workbook::open(&bytes,kind,"time roundtrip").unwrap();assert_eq!(number(&reopened,4,3),0.25);assert_eq!(number(&reopened,4,8),0.25);assert_eq!(reopened.model.get_cell_content(0,4,8).unwrap(),"=C4");assert_eq!(reopened.model.get_cell_style(0,4,3).unwrap().num_fmt,"h:mm");}
    }

    #[test]
    fn clock_input_boundaries_and_seconds_become_day_fractions() {
        for (text,format,expected) in [("6:00","h:mm",0.25),("00:00","h:mm",0.),("23:59","h:mm",86340./86400.),("6:00:30","h:mm:ss",21630./86400.)] {
            let mut wb=workbook();wb.model.update_range_style(&Area {sheet:0,row:4,column:3,width:1,height:1},"num_fmt",format).unwrap();
            submit_cell_input(&mut wb,0,4,3,text).unwrap();assert!((number(&wb,4,3)-expected).abs()<1e-12,"{text}");assert_eq!(wb.model.get_cell_style(0,4,3).unwrap().num_fmt,format);assert_eq!(number(&wb,4,8),expected,"dependent formula for {text}");
        }
    }

    #[test]
    fn invalid_times_are_rejected_and_text_apostrophes_and_other_formats_stay_textual() {
        let mut empty=workbook();submit_cell_input(&mut empty,0,4,3,"").unwrap();assert_eq!(empty.model.get_cell_content(0,4,3).unwrap(),"");
        for text in ["24:00","25:00","6:60","6:00:60"] {
            let mut wb=workbook();let before=wb.model.to_bytes();assert!(submit_cell_input(&mut wb,0,4,3,text).is_err(),"{text}");assert_eq!(wb.model.to_bytes(),before,"{text}");
        }
        for text in ["Meeting at 6:00","'6:00","6:00 PM"] {
            let mut wb=workbook();submit_cell_input(&mut wb,0,4,3,text).unwrap();wb.model.evaluate();assert!(!matches!(cell(&wb,4,3),CellValue::Number(_)),"{text}");
        }
        let mut wb=workbook();
        for (row,format,text) in [(5,"yyyy-mm-dd","43844"),(6,"General","6:00"),(7,"0.00","6:00"),(8,"[h]:mm","6:00"),(9,"yyyy-mm-dd h:mm","6:00")] {
            wb.model.update_range_style(&Area {sheet:0,row,column:3,width:1,height:1},"num_fmt",format).unwrap();submit_cell_input(&mut wb,0,row,3,text).unwrap();
        }
        wb.model.evaluate();assert_eq!(number(&wb,5,3),43844.);assert!(matches!(cell(&wb,6,3),CellValue::String(_)));assert!(matches!(cell(&wb,7,3),CellValue::String(_)));assert!(matches!(cell(&wb,8,3),CellValue::String(_)));assert!(matches!(cell(&wb,9,3),CellValue::String(_)));
        wb.model.update_range_style(&Area {sheet:0,row:10,column:3,width:1,height:1},"num_fmt","h:mm").unwrap();submit_cell_input(&mut wb,0,10,3,"0.5").unwrap();assert_eq!(number(&wb,10,3),0.5);
    }
}

#[cfg(test)]
mod validation_input_tests {
    use super::submit_cell_input;
    use pureoffice_sheet::{DataValidation,DvErrorStyle,DvKind,Workbook};

    fn rule(style:DvErrorStyle,show_error:bool)->DataValidation {
        DataValidation{sqref:"A1".into(),kind:DvKind::Whole,operator:pureoffice_sheet::DvOperator::Between,formula1:Some("1".into()),formula2:Some("10".into()),show_error,error_style:style,error:"bad number".into(),..Default::default()}
    }

    #[test]
    fn typed_input_follows_stop_warning_information_and_silent_error_styles() {
        let mut wb=Workbook::new("validation input");wb.dv_add(0,rule(DvErrorStyle::Stop,true)).unwrap();
        let before=wb.model.to_bytes();assert_eq!(submit_cell_input(&mut wb,0,1,1,"99").unwrap_err(),"bad number");assert_eq!(wb.model.to_bytes(),before);
        submit_cell_input(&mut wb,0,1,1,"5").unwrap();

        let mut wb=Workbook::new("validation warning");wb.dv_add(0,rule(DvErrorStyle::Warning,true)).unwrap();
        let warning=submit_cell_input(&mut wb,0,1,1,"99").unwrap();assert!(warning.is_some_and(|w|w.contains("bad number")));assert_eq!(wb.model.get_cell_content(0,1,1).unwrap(),"99");

        let mut wb=Workbook::new("validation information");wb.dv_add(0,rule(DvErrorStyle::Information,true)).unwrap();
        assert!(submit_cell_input(&mut wb,0,1,1,"99").unwrap().is_some());

        let mut wb=Workbook::new("validation silent");wb.dv_add(0,rule(DvErrorStyle::Stop,false)).unwrap();
        assert!(submit_cell_input(&mut wb,0,1,1,"99").unwrap().is_none());assert_eq!(wb.model.get_cell_content(0,1,1).unwrap(),"99");
    }

    #[test]
    fn time_validation_input_is_stored_as_a_serial_even_in_a_general_cell() {
        let mut time=rule(DvErrorStyle::Stop,true);time.kind=DvKind::Time;time.formula1=Some("TIME(9,0,0)".into());time.formula2=Some("TIME(17,0,0)".into());
        let mut wb=Workbook::new("validation time input");wb.dv_add(0,time).unwrap();
        submit_cell_input(&mut wb,0,1,1,"12:00").unwrap();wb.model.evaluate();
        assert_eq!(wb.model.get_cell_content(0,1,1).unwrap(),"0.5");
    }

    #[test]
    fn a_stop_list_accepts_its_own_dropdown_choice() {
        let mut list=rule(DvErrorStyle::Stop,true);list.kind=DvKind::List;list.formula1=Some("\"001,002\"".into());list.formula2=None;
        let mut wb=Workbook::new("validation choice");wb.dv_add(0,list).unwrap();
        let choice=wb.dv_choice_input(0,1,1,"001");
        submit_cell_input(&mut wb,0,1,1,&choice).unwrap();wb.model.evaluate();
        assert_eq!(wb.model.get_formatted_cell_value(0,1,1).unwrap(),"001");
    }
}

#[cfg(test)]
mod live_tests {
    use super::{FileKind, SheetView, Workbook};
    use gpui::{Entity, TestAppContext, px};
    use pureoffice_opc::chart::ChartKind;

    fn open(wb: Workbook, cx: &mut TestAppContext) -> (Entity<SheetView>, &mut gpui::VisualTestContext) {
        cx.update(crate::input::bind_keys); cx.update(super::bind_keys);
        let (view, cx) = cx.add_window_view(|window, cx| SheetView::build(wb, None, "live".into(), window, cx));
        cx.simulate_resize(gpui::size(px(1200.), px(800.)));
        (view, cx)
    }

    /// 图表 of a reopened file follow a sort of their cells, in the same undo step.
    #[gpui::test]
    fn sorting_the_source_redraws_the_chart(cx: &mut TestAppContext) {
        let mut wb = Workbook::new("live");
        wb.fill(0, &[vec!["月".into(), "量".into()], vec!["一".into(), "3".into()], vec!["二".into(), "1".into()], vec!["三".into(), "2".into()]]).unwrap();
        let chart = wb.chart_from_range(0, (1, 1, 4, 2), ChartKind::Column).unwrap();
        wb.add_chart(0, chart, Some((1, 1, 4, 2))).unwrap();
        let wb = Workbook::open(&wb.save(FileKind::Xlsx).unwrap(), FileKind::Xlsx, "live").unwrap();
        let (view, cx) = open(wb, cx);
        let shown = |v: &SheetView| { let c = &v.wb.charts[0].chart; (c.categories.join(""), c.series[0].values.iter().map(|v| v.unwrap()).collect::<Vec<_>>()) };
        view.update(cx, |v, cx| {
            let before = shown(v);
            // Picking cells alone doesn't make a step.
            v.select((2, 2), (4, 2), cx); v.changed(cx); assert!(!v.dirty);
            v.select((4, 2), (2, 1), cx);
            v.sort(false, cx);
            assert_eq!(shown(v), ("二三一".to_string(), vec![1., 2., 3.]));
            v.undo(cx); assert_eq!(shown(v), before);
            v.redo(cx); assert_eq!(shown(v), ("二三一".to_string(), vec![1., 2., 3.]));
        });
    }

    /// The choices' arrow stands beside the cell, not over its value.
    #[gpui::test]
    fn the_validation_arrow_is_beside_its_cell(cx: &mut TestAppContext) {
        use pureoffice_sheet::{DataValidation, DvKind, DvOperator};
        let mut wb = Workbook::new("dv");
        wb.fill(0, &[vec!["3".into()]]).unwrap();
        wb.dv_add(0, DataValidation { sqref: "A1".into(), kind: DvKind::List, operator: DvOperator::Between, formula1: Some("\"1,2,3\"".into()), in_cell_dropdown: true, ..Default::default() }).unwrap();
        let width = wb.model.get_column_width(0, 1).unwrap() as f32;
        let (view, cx) = open(wb, cx);
        cx.update(|window, app| { view.update(app, |v, cx| v.select((1, 1), (1, 1), cx)); window.draw(app).clear(); });
        let arrow = cx.debug_bounds("dv-arrow").unwrap();
        let grid = view.update(cx, |v, _| v.grid_origin.get());
        assert!(f32::from(arrow.left() - grid.x) >= width, "{arrow:?} {grid:?} {width}");
    }
}

#[cfg(test)]
mod xls_open_note_tests {
    use super::xls_open_note;

    #[test]
    fn xls_1904_note_keeps_compatibility_and_conversion_notices() {
        let note=xls_open_note(true);assert!(note.contains("XLS"));assert!(note.contains("1904"));assert!(!note.contains('\n'));assert!(!xls_open_note(false).contains("1904"));
    }
}

/// A shared, settable point: the grid layer's origin captured at paint.
#[derive(Clone, Default)]
struct Rc2(std::rc::Rc<std::cell::Cell<Point<Pixels>>>);

impl Rc2 {
    fn set(&self, p: Point<Pixels>) {
        self.0.set(p)
    }
    fn get(&self) -> Point<Pixels> {
        self.0.get()
    }
}
