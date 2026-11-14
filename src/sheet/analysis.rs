use super::{SheetView,Dlg};
use super::text;
use crate::fluent;
use gpui::prelude::FluentBuilder;
use gpui::*;
use pureoffice_opc::chart::ChartKind;
use pureoffice_sheet::pivot::{self,PivotSpec,Aggregate,PivotValue,PivotFilter,DateGrouping,DateBounds,DateUnit,NumericGrouping};
use pureoffice_sheet::{ChartRect,ChartAnchor,column_name};
use crate::input::{TextField,TextFieldEvent};
use std::collections::BTreeSet;

pub struct PivotDialog { pub spec:PivotSpec,headers:Vec<String>,raw_headers:Vec<String>,layout:pivot::LogicalFields,group_base:usize,mode:DateGroupMode,time_units:Vec<DateUnit>,numeric_group_allowed:bool,day_interval_allowed:bool,numeric_start:Entity<TextField>,numeric_end:Entity<TextField>,numeric_interval:Entity<TextField>,day_start:Entity<TextField>,day_end:Entity<TextField>,day_interval:Entity<TextField>,data:Vec<Vec<serde_json::Value>>,edit:Option<String>,source:Entity<TextField>,range:Entity<TextField>,search:Entity<TextField>,fields_search:Entity<TextField>,error:Option<String> }
pub struct ChartDialog { part:String,title:Entity<TextField>,range:Entity<TextField>,colors:Entity<TextField>,colors_text:String,kind:ChartKind,frame:Option<[Entity<TextField>;4]>,frame_text:Option<[String;4]>,error:Option<String> }
pub struct ChartDrag { part:String,start:(f64,f64),rect:ChartRect,anchor:Option<ChartAnchor>,resize:bool }

fn chart_range(text:&str) -> Result<Option<(i32,i32,i32,i32)>,String> { parse_range(text,true) }
fn parse_range(text:&str,needs_value_col:bool) -> Result<Option<(i32,i32,i32,i32)>,String> {
    let text=text.trim(); if text.is_empty() { return Ok(None); }
    let cell=|s:&str| -> Option<(i32,i32)> {
        let s=s.trim().replace('$',""); let at=s.find(|c:char|c.is_ascii_digit())?;
        let (letters,digits)=s.split_at(at); if letters.is_empty() || letters.len()>3 || !letters.bytes().all(|b|b.is_ascii_alphabetic()) || !digits.bytes().all(|b|b.is_ascii_digit()) { return None; }
        let col=letters.bytes().fold(0i32,|n,b|n*26+i32::from(b.to_ascii_uppercase()-b'A'+1));
        let row=digits.parse::<i32>().ok()?; ((1..=1_048_576).contains(&row) && (1..=16_384).contains(&col)).then_some((row,col))
    };
    let (a,b)=text.split_once(':').ok_or("请输入 A1:C5 形式的数据范围 / Use A1:C5")?;
    let (r1,c1)=cell(a).ok_or("起始单元格无效 / Invalid start cell")?; let (r2,c2)=cell(b).ok_or("结束单元格无效 / Invalid end cell")?;
    if r2<=r1 || c2<c1 || (needs_value_col && c2==c1) { return Err("范围需要标题行和数据 / Include headers and data".into()); }
    Ok(Some((r1,c1,r2,c2)))
}
fn chart_colors(text:&str) -> Result<Vec<Option<u32>>,String> {
    if text.trim().is_empty() { return Ok(vec![]); }
    text.split(',').map(|s| { let s=s.trim().trim_start_matches('#'); if s.is_empty() { return Ok(None); } else if s.len()==6 && let Ok(c)=u32::from_str_radix(s,16) { return Ok(Some(c)); } Err("配色须为六位 RGB，用逗号分隔 / Use comma-separated six-digit RGB colors".into()) }).collect()
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum DateGroupMode { None,Year,Quarter,Month,Day,YearMonth,YearQuarter,QuarterMonth,YearDay,QuarterDay,MonthDay,YearQuarterMonth,YearQuarterDay,YearMonthDay,QuarterMonthDay,YearQuarterMonthDay,EveryN,Numeric,DateAndTime }
const DATE_GROUP_MODES:[DateGroupMode;19]=[DateGroupMode::None,DateGroupMode::Year,DateGroupMode::Quarter,DateGroupMode::Month,DateGroupMode::Day,DateGroupMode::YearMonth,DateGroupMode::YearQuarter,DateGroupMode::QuarterMonth,DateGroupMode::YearDay,DateGroupMode::QuarterDay,DateGroupMode::MonthDay,DateGroupMode::YearQuarterMonth,DateGroupMode::YearQuarterDay,DateGroupMode::YearMonthDay,DateGroupMode::QuarterMonthDay,DateGroupMode::YearQuarterMonthDay,DateGroupMode::EveryN,DateGroupMode::Numeric,DateGroupMode::DateAndTime];
impl DateGroupMode {
    fn units(self)->Option<Vec<DateUnit>> { Some(match self {
        Self::None=>return None,Self::Year=>vec![DateUnit::Years],Self::Quarter=>vec![DateUnit::Quarters],Self::Month=>vec![DateUnit::Months],Self::Day=>vec![DateUnit::Days],
        Self::YearMonth=>vec![DateUnit::Years,DateUnit::Months],Self::YearQuarter=>vec![DateUnit::Years,DateUnit::Quarters],
        Self::QuarterMonth=>vec![DateUnit::Quarters,DateUnit::Months],Self::YearDay=>vec![DateUnit::Years,DateUnit::Days],Self::QuarterDay=>vec![DateUnit::Quarters,DateUnit::Days],Self::MonthDay=>vec![DateUnit::Months,DateUnit::Days],
        Self::YearQuarterMonth=>vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Months],Self::YearQuarterDay=>vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Days],Self::YearMonthDay=>vec![DateUnit::Years,DateUnit::Months,DateUnit::Days],Self::QuarterMonthDay=>vec![DateUnit::Quarters,DateUnit::Months,DateUnit::Days],Self::YearQuarterMonthDay=>vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Months,DateUnit::Days],Self::EveryN|Self::Numeric|Self::DateAndTime=>return None,
    }) }
    fn from_spec(spec:&PivotSpec)->Self {
        if spec.numeric_group.is_some(){return Self::Numeric;}
        if spec.date_group.as_ref().is_some_and(|group|group.day_interval>1){return Self::EveryN;}
        if spec.date_group.as_ref().is_some_and(|group|group.units.iter().any(|unit|matches!(unit,DateUnit::Hours|DateUnit::Minutes|DateUnit::Seconds))){return Self::DateAndTime;}
        match spec.date_group.as_ref().map(|g|g.units.as_slice()) {
        None=>Self::None,Some([DateUnit::Years])=>Self::Year,Some([DateUnit::Quarters])=>Self::Quarter,Some([DateUnit::Months])=>Self::Month,
        Some([DateUnit::Days])=>Self::Day,Some([DateUnit::Years,DateUnit::Months])=>Self::YearMonth,Some([DateUnit::Years,DateUnit::Quarters])=>Self::YearQuarter,
        Some([DateUnit::Quarters,DateUnit::Months])=>Self::QuarterMonth,Some([DateUnit::Years,DateUnit::Days])=>Self::YearDay,Some([DateUnit::Quarters,DateUnit::Days])=>Self::QuarterDay,Some([DateUnit::Months,DateUnit::Days])=>Self::MonthDay,
        Some([DateUnit::Years,DateUnit::Quarters,DateUnit::Months])=>Self::YearQuarterMonth,Some([DateUnit::Years,DateUnit::Quarters,DateUnit::Days])=>Self::YearQuarterDay,Some([DateUnit::Years,DateUnit::Months,DateUnit::Days])=>Self::YearMonthDay,Some([DateUnit::Quarters,DateUnit::Months,DateUnit::Days])=>Self::QuarterMonthDay,Some([DateUnit::Years,DateUnit::Quarters,DateUnit::Months,DateUnit::Days])=>Self::YearQuarterMonthDay,_=>Self::None,
        }
    }
    fn label(self)->&'static str { match self {
        Self::None=>"无 / None",Self::Year=>"年 / Year",Self::Quarter=>"季度 / Quarter",Self::Month=>"月 / Month",
        Self::Day=>"日（月-日）/ Day (month-day)",Self::YearMonth=>"年→月 / Year → Month",Self::YearQuarter=>"年→季度 / Year → Quarter",Self::QuarterMonth=>"季度→月 / Quarter → Month",
        Self::YearDay=>"年→日（月-日）/ Year → Day (month-day)",Self::QuarterDay=>"季度→日（月-日）/ Quarter → Day (month-day)",Self::MonthDay=>"月→日（月-日）/ Month → Day (month-day)",
        Self::YearQuarterMonth=>"年→季度→月 / Year → Quarter → Month",Self::YearQuarterDay=>"年→季度→日（月-日）/ Year → Quarter → Day (month-day)",Self::YearMonthDay=>"年→月→日（月-日）/ Year → Month → Day (month-day)",Self::QuarterMonthDay=>"季度→月→日（月-日）/ Quarter → Month → Day (month-day)",Self::YearQuarterMonthDay=>"年→季度→月→日（月-日）/ Year → Quarter → Month → Day (month-day)",Self::EveryN=>"每N天 / Every N days",Self::Numeric=>"数值区间 / Numeric ranges",Self::DateAndTime=>"日期与时间 / Date and time",
    } }
}
fn replace_axis_fields(axis:&mut Vec<usize>,remove:&BTreeSet<usize>,insert:&[usize])->bool {
    let Some(at)=axis.iter().position(|field|remove.contains(field)) else {return false};axis.retain(|field|!remove.contains(field));axis.splice(at..at,insert.iter().copied());true
}
fn hierarchy_fields(group:Option<&DateGrouping>,layout:&pivot::LogicalFields)->Result<Vec<usize>,String> {
    group.map(|g|g.units.iter().map(|unit|layout.field_for_unit(*unit).ok_or_else(||"Date group field layout is incomplete / 日期分组字段不完整".to_string())).collect()).unwrap_or_else(||Ok(vec![]))
}
fn effective_date_bounds(data:&[Vec<serde_json::Value>],field:usize,explicit:Option<DateBounds>)->Option<(String,String)> {
    let explicit=match explicit {Some(DateBounds::Days(bounds))=>Some(bounds),Some(DateBounds::Seconds(_))=>return None,None=>None};
    let (start,end)=explicit.or_else(||{let mut serials=data.iter().skip(1).filter_map(|row|{let value=row.get(field)?.as_f64()?;if !value.is_finite()||value.fract()!=0.||value<1.||value>2_958_465. {return None;}let serial=value as i32;pivot::date_serial_iso(serial).map(|_|serial)});let first=serials.next()?;Some(serials.fold((first,first),|(min,max),serial|(min.min(serial),max.max(serial))))})?;
    Some((pivot::date_serial_iso(start)?,pivot::date_serial_iso(end)?))
}
fn date_interval_error_message(error:&str)->String {if error.contains("crossing fictitious serial 60"){"跨虚构日期 1900-02-29 的多日范围暂不支持 / Multi-day ranges crossing fictitious serial 60 are not currently supported".into()}else if error.contains("start before end"){"每N天分组要求起始日早于结束日；自动范围相同，请设置固定非空范围 / Every-N-days grouping requires start before end; equal automatic bounds require a fixed nonempty range".into()}else{error.to_string()}}
fn parse_every_n_fields(start:&str,end:&str,interval:&str)->Result<(Option<(i32,i32)>,u16),String> {
    let bounds=match (start.trim().is_empty(),end.trim().is_empty()) {(true,true)=>None,(false,false)=>Some((pivot::date_serial_from_iso(start).ok_or_else(||"起止日期必须是有效的 YYYY-MM-DD 真实日期 / Both dates must be valid real YYYY-MM-DD dates".to_string())?,pivot::date_serial_from_iso(end).ok_or_else(||"起止日期必须是有效的 YYYY-MM-DD 真实日期 / Both dates must be valid real YYYY-MM-DD dates".to_string())?)),_=>return Err("起始日和结束日必须同时填写，或同时留空使用自动范围 / Enter both dates or leave both blank for automatic bounds".into())};
    let interval=interval.trim().parse::<u16>().ok().filter(|n|(2..=32767).contains(n)).ok_or_else(||"天数必须是 2 到 32767 的整数 / Days must be an integer from 2 through 32767".to_string())?;Ok((bounds,interval))
}
fn parse_datetime_fields(start:&str,end:&str)->Result<Option<DateBounds>,String> {
    match (start.is_empty(),end.is_empty()) {(true,true)=>Ok(None),(false,false)=>{let start=pivot::datetime_serial_from_iso(start).ok_or_else(||"起止日期时间必须是有效的 YYYY-MM-DDTHH:mm:ss 真实整秒 / Both bounds must be valid real whole-second YYYY-MM-DDTHH:mm:ss values".to_string())?;let end=pivot::datetime_serial_from_iso(end).ok_or_else(||"起止日期时间必须是有效的 YYYY-MM-DDTHH:mm:ss 真实整秒 / Both bounds must be valid real whole-second YYYY-MM-DDTHH:mm:ss values".to_string())?;if start>=end{return Err("时间范围要求起始时刻早于结束时刻 / Time bounds require start before end".into());}Ok(Some(DateBounds::Seconds((start,end))))},_=>Err("起始和结束日期时间必须同时填写，或同时留空使用自动范围 / Enter both datetimes or leave both blank for automatic bounds".into())}
}
fn replace_date_group(spec:&PivotSpec,raw_headers:&[String],data:&[Vec<serde_json::Value>],base:usize,date_group:Option<DateGrouping>)->Result<(PivotSpec,pivot::LogicalFields),String> {
    if base>=raw_headers.len() {return Err("所选源字段已不存在 / Selected source header is missing".into());}
    if date_group.as_ref().is_some_and(|group|group.field!=base) {return Err("所选日期分组字段与草稿不一致 / Draft date-group field does not match the selected source field".into());}
    if date_group.is_some()&&(spec.values.iter().any(|v|v.field==base)||spec.filters.iter().any(|f|f.field==base)) {return Err("请先移除此字段的值或报告筛选，再启用分组 / Remove this field from Values or Report filters before grouping".into());}
    let old_layout=pivot::logical_fields_for_spec(data,spec).map_err(|e|e.to_string())?;let old_base=old_layout.group_base;let old_fields=old_layout.group_fields();
    let mut next=spec.clone();next.date_group=date_group;next.numeric_group=None;
    let new_layout=pivot::logical_fields_for_spec(data,&next).map_err(|e|e.to_string())?;let new_hierarchy=hierarchy_fields(next.date_group.as_ref(),&new_layout)?;
    let mut rows=next.rows.clone();let mut columns=next.columns.clone();
    if let Some(old)=old_base {
        let row_has=rows.iter().any(|field|old_fields.contains(field));let col_has=columns.iter().any(|field|old_fields.contains(field));
        if row_has&&col_has {return Err("分组字段分散在行和列中，无法安全替换；请先将它们放到同一轴 / Group fields are split across Rows and Columns; move them to one axis before changing the grouping".into());}
        if old==base {
            let replacement=if next.date_group.is_some(){new_hierarchy.as_slice()}else{std::slice::from_ref(&old)};
            if row_has {replace_axis_fields(&mut rows,&old_fields,replacement);} else if col_has {replace_axis_fields(&mut columns,&old_fields,replacement);} else if next.date_group.is_some(){rows.extend_from_slice(replacement);}
        } else {
            let base_field=[old];
            if row_has {replace_axis_fields(&mut rows,&old_fields,&base_field);} else if col_has {replace_axis_fields(&mut columns,&old_fields,&base_field);}
            if next.date_group.is_some() {
                let row_base=rows.contains(&base);let col_base=columns.contains(&base);
                if row_base&&col_base {return Err("所选源字段同时位于行和列 / Selected source field is on both Rows and Columns".into());}
                if row_base {replace_axis_fields(&mut rows,&BTreeSet::from([base]),&new_hierarchy);} else if col_base {replace_axis_fields(&mut columns,&BTreeSet::from([base]),&new_hierarchy);} else {rows.extend_from_slice(&new_hierarchy);}
            }
        }
    } else if next.date_group.is_some() {
        let row_base=rows.contains(&base);let col_base=columns.contains(&base);
        if row_base&&col_base {return Err("所选源字段同时位于行和列 / Selected source field is on both Rows and Columns".into());}
        if row_base {replace_axis_fields(&mut rows,&BTreeSet::from([base]),&new_hierarchy);} else if col_base {replace_axis_fields(&mut columns,&BTreeSet::from([base]),&new_hierarchy);} else {rows.extend_from_slice(&new_hierarchy);}
    }
    next.rows=rows;next.columns=columns;Ok((next,new_layout))
}
fn change_date_group(spec:&PivotSpec,raw_headers:&[String],data:&[Vec<serde_json::Value>],base:usize,mode:DateGroupMode)->Result<(PivotSpec,pivot::LogicalFields),String> {
    if matches!(mode,DateGroupMode::Numeric|DateGroupMode::EveryN|DateGroupMode::DateAndTime){return Err("请先应用分组参数再切换模式 / Apply grouping parameters before changing the mode".into());}
    let bounds=spec.date_group.as_ref().filter(|group|group.field==base).and_then(|group|match group.bounds {Some(DateBounds::Days(bounds))=>Some(DateBounds::Days(bounds)),_=>None});
    let date_group=mode.units().map(|units|DateGrouping {field:base,units,bounds,day_interval:1});
    replace_date_group(spec,raw_headers,data,base,date_group)
}
fn change_numeric_group(spec:&PivotSpec,raw_headers:&[String],data:&[Vec<serde_json::Value>],group:NumericGrouping)->Result<(PivotSpec,pivot::LogicalFields),String> {
    let base=group.field;if spec.values.iter().any(|v|v.field==base)||spec.filters.iter().any(|f|f.field==base){return Err("请先从值或报表筛选中移除此字段 / Remove this field from Values or Report filters first".into());}
    let (mut next,_)=change_date_group(spec,raw_headers,data,base,DateGroupMode::None)?;next.numeric_group=Some(group);let layout=pivot::logical_fields_for_spec(data,&next).map_err(|e|e.to_string())?;
    let fields=layout.group_fields();let row_has=next.rows.iter().any(|f|fields.contains(f));let col_has=next.columns.iter().any(|f|fields.contains(f));
    if row_has&&col_has{return Err("数值分组字段分散在行和列中，无法安全替换 / Numeric grouping fields are split across Rows and Columns and cannot be safely replaced".into());}
    if !row_has&&!col_has {next.rows.push(base);}
    Ok((next,layout))
}
fn numeric_error_message(message:&str)->String {
    let (zh,en)=match message {
        "Numeric grouping accepts decimal values up to 128 characters"=>("数值分组仅接受最多 128 个字符的十进制数。","Numeric grouping accepts decimal values up to 128 characters."),
        "Invalid decimal exponent"=>("十进制指数格式无效。","The decimal exponent is invalid."),
        "Numeric grouping requires a plain decimal number"=>("数值分组要求有效的十进制数。","Numeric grouping requires a valid decimal number."),
        "Invalid decimal value"=>("十进制数值无效。","The decimal value is invalid."),
        "Numeric grouping needs at least one numeric source value"=>("数值分组需要至少一个数值源单元格。","Numeric grouping needs at least one numeric source cell."),
        "Numeric grouping needs a nonempty source"=>("数值分组源不能为空。","Numeric grouping requires a nonempty source."),
        "Numeric grouping base field is out of range"=>("数值分组字段超出源数据范围。","The numeric grouping field is outside the source range."),
        "Numeric grouping interval must be greater than zero"=>("数值分组步长必须大于零。","Numeric grouping interval must be greater than zero."),
        "Numeric grouping start must be less than end"=>("数值分组起点必须小于终点。","Numeric grouping start must be less than end."),
        "Automatic numeric grouping needs at least two distinct values; set fixed start and end"=>("自动边界相等；请设置固定起点和终点，且起点小于终点。","Automatic bounds are equal; set fixed start and end with start less than end."),
        "Numeric grouping start and end collapse to the same OOXML double"=>("起点和终点在 XLSX 数值精度下无法区分。","The start and end cannot be distinguished at XLSX numeric precision."),
        "Numeric grouping boundary cannot round-trip through an OOXML double"=>("分组边界无法通过 XLSX 数值精度往返；请降低精度。","A grouping boundary cannot round-trip at XLSX numeric precision; reduce its precision."),
        "Adjacent numeric grouping boundaries cannot be distinguished as OOXML doubles"=>("相邻分组边界在 XLSX 数值精度下无法区分；请增大步长。","Adjacent grouping boundaries cannot be distinguished at XLSX numeric precision; increase the interval."),
        "Numeric grouping requires numeric cells only; blanks, booleans and text are not supported"=>("分组源只能包含数值；不支持空白、布尔值或文本。","Grouping requires numeric cells; blanks, booleans and text are not supported."),
        "Numeric grouping supports at most 18 decimal places"=>("数值分组最多支持 18 位小数。","Numeric grouping supports at most 18 decimal places."),
        "Numeric grouping supports decimal exponents from -18 to 100"=>("数值分组只支持 -18 到 100 的十进制指数。","Numeric grouping supports decimal exponents from -18 to 100."),
        "Numeric grouping exceeds 100000 logical cells including group metadata"=>("数值分组超过 100000 个逻辑单元格和分组元数据的预算。","Numeric grouping exceeds the 100000 logical-cell and grouping-metadata budget."),
        "Numeric grouping expands beyond the 100000-cell pivot budget"=>("数值分组超出 100000 个单元格的透视表预算。","Numeric grouping exceeds the 100000-cell pivot budget."),
        "Numeric grouping bucket count is out of range"=>("数值分组桶数超出实现范围。","Numeric grouping bucket count is outside the supported range."),
        "Numeric grouping bucket count overflow"=>("数值分组桶数溢出。","Numeric grouping bucket count overflowed."),
        "Numeric grouping bucket index overflow"=>("数值分组桶索引溢出。","Numeric grouping bucket index overflowed."),
        _=>return message.to_string(),
    };crate::settings::tr(zh,en).to_string()
}
fn time_group_error_message(message:&str)->String {
    let (zh,en)=match message {
        "Time grouping requires real-date serials with whole-second precision (excluding serial 60 and pure times)"=>("日期与时间分组仅支持真实日期和整秒；不支持纯时刻、小数秒或虚构的 1900-02-29。","Date-and-time grouping requires real dates at whole-second precision; pure times, fractional seconds, and the fictitious 1900-02-29 are unsupported."),
        "Time grouping requires at least one source date"=>("分组范围内至少需要一个有效日期。","The grouping range must contain at least one valid date."),
        "Time grouping requires start before end; set fixed bounds when automatic source times are equal"=>("自动范围的起止时刻相同；请设置起点早于终点的固定范围。","Automatic bounds are equal; set fixed bounds with start before end."),
        _=>return message.to_string(),
    };crate::settings::tr(zh,en).to_string()
}
fn rebind_pivot_fields(spec:&PivotSpec,old_raw_headers:&[String],old_layout:&pivot::LogicalFields,old_group_base:usize,new_data:&[Vec<serde_json::Value>])->Result<(PivotSpec,pivot::LogicalFields,usize),String> {
    let new_raw_headers=new_data.first().ok_or_else(||"新范围缺少标题行 / New range has no header row".to_string())?.iter().map(pivot::label).collect::<Vec<_>>();
    let map_raw=|field:usize|->Result<usize,String>{let header=old_raw_headers.get(field).ok_or_else(||"原字段索引无效 / Old source field index is invalid".to_string())?;new_raw_headers.iter().position(|candidate|candidate==header).ok_or_else(||format!("所选字段标题“{header}”已不存在，请恢复标题或重新配置 / Selected header “{header}” is missing; restore it or reconfigure the pivot"))};
    let mut next=spec.clone();
    let new_group_base=if let Some(old)=&spec.date_group {let field=map_raw(old.field)?;next.date_group=Some(DateGrouping {field,units:old.units.clone(),bounds:old.bounds,day_interval:old.day_interval});field} else if let Some(old)=&spec.numeric_group {let field=map_raw(old.field)?;next.numeric_group=Some(NumericGrouping {field,interval:old.interval.clone(),start:old.start.clone(),end:old.end.clone()});field} else {old_raw_headers.get(old_group_base).and_then(|header|new_raw_headers.iter().position(|candidate|candidate==header)).unwrap_or(0)};
    let new_layout=pivot::logical_fields_for_spec(new_data,&next).map_err(|e|e.to_string())?;
    let map_axis=|field:usize|->Result<usize,String>{if let Some(unit)=old_layout.unit_for_field(field){new_layout.field_for_unit(unit).ok_or_else(||format!("{unit:?} 分组字段无法重新绑定 / Cannot rebind {unit:?} group field"))}else{map_raw(field)}};
    next.rows=spec.rows.iter().map(|field|map_axis(*field)).collect::<Result<_,_>>()?;
    next.columns=spec.columns.iter().map(|field|map_axis(*field)).collect::<Result<_,_>>()?;
    next.values=spec.values.iter().map(|value|map_raw(value.field).map(|field|PivotValue {field,aggregate:value.aggregate})).collect::<Result<_,_>>()?;
    next.filters=spec.filters.iter().map(|filter|map_raw(filter.field).map(|field|PivotFilter {field,included:filter.included.clone()})).collect::<Result<_,_>>()?;
    if !next.rows.is_empty()&&!next.values.is_empty(){pivot::validate_spec(new_data,&next).map_err(|e|e.to_string())?;}
    Ok((next,new_layout,new_group_base))
}
fn toggle_pivot_field(spec:&mut PivotSpec,field:usize,axis:usize,layout:&pivot::LogicalFields)->Result<(),String> {
    if field>=layout.headers.len()||axis>3 {return Err("字段或轴无效 / Invalid field or axis".into());}
    if axis>=2&&layout.is_group_field(field){return Err("分组字段只能放在行或列，不能作为值或报告筛选 / Group fields can only be Rows or Columns, not Values or Report filters".into());}
    if axis==2 {if spec.values.iter().any(|value|value.field==field){spec.values.retain(|value|value.field!=field);}else{spec.values.push(PivotValue {field,aggregate:Aggregate::Sum});}}
    else {let active=match axis{0=>spec.rows.contains(&field),1=>spec.columns.contains(&field),_=>spec.filters.iter().any(|filter|filter.field==field)};spec.rows.retain(|&value|value!=field);spec.columns.retain(|&value|value!=field);spec.filters.retain(|filter|filter.field!=field);if !active {match axis{0=>spec.rows.push(field),1=>spec.columns.push(field),_=>spec.filters.push(PivotFilter {field,included:None})}}}
    Ok(())
}
fn date_unit_title(unit:DateUnit)->&'static str { match unit {DateUnit::Years=>"年 / Year",DateUnit::Quarters=>"季度 / Quarter",DateUnit::Months=>"月 / Month",DateUnit::Days=>"日（月-日）/ Day (month-day)",DateUnit::Hours=>"小时 / Hour",DateUnit::Minutes=>"分钟 / Minute",DateUnit::Seconds=>"秒 / Second"} }
fn pivot_field_title(field:usize,headers:&[String],raw_headers:&[String],layout:&pivot::LogicalFields,day_interval:u16)->String {
    layout.unit_for_field(field).map(|unit|{let title=if unit==DateUnit::Days&&day_interval>1{format!("每{day_interval}天 / Every {day_interval} days")}else{date_unit_title(unit).into()};format!("{} · {}",title,layout.group_base.and_then(|base|raw_headers.get(base)).map(String::as_str).unwrap_or("Date"))}).or_else(||(layout.numeric_field==Some(field)).then(||format!("Numeric range · {}",layout.group_base.and_then(|base|raw_headers.get(base)).map(String::as_str).unwrap_or("Value")))).unwrap_or_else(||headers.get(field).cloned().unwrap_or_default())
}
impl SheetView {
    pub fn edit_chart(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.finish_chart_drag(cx); self.commit(cx);
        let Some(obj)=self.chart_index.and_then(|i|self.wb.charts.get(i)).cloned() else { return };
        let field=|text:String,cx:&mut Context<Self>|cx.new(|cx| { let mut f=TextField::new("",cx); f.text=text; f });
        let title=field(obj.chart.title.clone(),cx);
        let range=field(obj.range.map(|(r1,c1,r2,c2)|format!("{}{}:{}{}",column_name(c1),r1,column_name(c2),r2)).unwrap_or_default(),cx);
        let colors_text=obj.chart.colors.iter().map(|c|c.map(|c|format!("{c:06X}")).unwrap_or_default()).collect::<Vec<_>>().join(","); let colors=field(colors_text.clone(),cx);
        let frame_text=self.wb.chart_rect(&obj).map(|r|[r.x,r.y,r.width,r.height].map(|v|format!("{v:.2}")));
        let frame=frame_text.as_ref().map(|values|values.clone().map(|value|field(value,cx)));
        for f in [&title,&range,&colors].into_iter().chain(frame.iter().flatten()) {
            self._subs.push(cx.subscribe_in(f,window,|v,_,ev,w,cx|match ev { TextFieldEvent::Submit=>v.apply_chart(w,cx),TextFieldEvent::Cancel=>v.close_dlg(w,cx),_=>{} }));
        }
        self.dlg=Some(Dlg::Chart(ChartDialog { part:obj.part,title:title.clone(),range,colors,colors_text,kind:obj.chart.kind,frame,frame_text,error:None }));
        window.focus(&title.focus_handle(cx)); cx.notify();
    }
    pub(super) fn apply_chart(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        let Some(Dlg::Chart(d))=&self.dlg else { return };
        let part=d.part.clone(); let title=d.title.read(cx).text.clone(); let kind=d.kind;
        let parsed=(|| -> Result<_,String> {
            let range=chart_range(&d.range.read(cx).text)?; let colors=if d.colors.read(cx).text==d.colors_text { None } else { Some(chart_colors(&d.colors.read(cx).text)?) };
            let frame=if let Some(fields)=&d.frame && fields.iter().enumerate().any(|(i,f)|d.frame_text.as_ref().is_some_and(|v|v[i]!=f.read(cx).text)) { let mut values=[0.;4]; for (i,f) in fields.iter().enumerate() { values[i]=f.read(cx).text.trim().parse::<f64>().map_err(|_|"位置和尺寸须为数字 / Invalid position or size")?; } Some(ChartRect { x:values[0],y:values[1],width:values[2],height:values[3] }) } else { None };
            Ok((range,colors,frame))
        })();
        let result=parsed.and_then(|(range,colors,frame)| {
            let i=self.wb.charts.iter().position(|c|c.part==part).ok_or("图表已不存在 / Chart no longer exists")?; let old=self.wb.charts[i].clone();
            let result=self.wb.configure_chart(&part,title,kind,range).and_then(|_| {
                if let Some(r)=frame { self.wb.set_chart_rect(&part,r)?; }
                if let Some(colors)=colors {
                    let count=if kind==ChartKind::Pie {self.wb.charts[i].chart.categories.len()}else{self.wb.charts[i].chart.series.len()};
                    let palette=if colors.is_empty(){vec![]}else{(0..count).map(|index|colors[index%colors.len()]).collect()};
                    self.wb.set_chart_colors(&part,palette)?;
                }
                Ok(())
            });
            if let Err(e)=result {self.wb.charts[i]=old;return Err(e.to_string());}
            Ok(())
        });
        match result { Ok(())=> { self.close_dlg(window,cx); self.changed(cx); },Err(e)=> { if let Some(Dlg::Chart(d))=&mut self.dlg { d.error=Some(e); } cx.notify(); } }
    }
    pub(super) fn chart_dialog(&self,cx:&mut Context<Self>) -> AnyElement {
        let Some(Dlg::Chart(d))=&self.dlg else { return div().into_any_element() };
        let tr=crate::settings::tr; let fam=pureoffice_opc::Family::Sheet;
        let mut kinds=crate::fd::segments();
        for (i,(kind,zh,en)) in [(ChartKind::Column,"柱形图","Column"),(ChartKind::Bar,"条形图","Bar"),(ChartKind::Line,"折线图","Line"),(ChartKind::Pie,"饼图","Pie")].into_iter().enumerate() {
            kinds=kinds.child(crate::fd::segment(("chart-kind",i),tr(zh,en),d.kind==kind,fam).on_click(cx.listener(move |v,_,_,cx| { if let Some(Dlg::Chart(d))=&mut v.dlg { d.kind=kind; } cx.notify(); })));
        }
        let current=d.colors.read(cx).text.clone();
        let mut palettes=div().flex().flex_wrap().gap(px(8.));
        for (i,(zh,en)) in [("标准","Standard"),("冷色","Cool"),("暖色","Warm")].into_iter().enumerate() {
            let text=crate::charts::PALETTES[i].iter().map(|c|format!("{c:06X}")).collect::<Vec<_>>().join(",");
            let on=current.eq_ignore_ascii_case(&text);
            let strip=div().flex().gap(px(1.)).children(crate::charts::PALETTES[i].iter().take(6).map(|&c|div().size(px(10.)).rounded(px(2.)).bg(rgb(c))));
            palettes=palettes.child(crate::fd::chip(["chart-palette-standard","chart-palette-cool","chart-palette-warm"][i],tr(zh,en),on,fam).child(strip).on_click(cx.listener(move |v,_,_,cx| { if let Some(Dlg::Chart(d))=&v.dlg { d.colors.update(cx,|f,cx|f.set_text(&text,cx)); } cx.notify(); })));
        }
        let mut body=div().flex().flex_col().gap(px(12.))
            .child(crate::fd::field(tr("标题","Title"),crate::fd::input(&d.title)))
            .child(crate::fd::field(tr("图表类型","Chart type"),div().flex().child(kinds)))
            .child(crate::fd::field(tr("数据区域","Data range"),crate::fd::input(&d.range))).child(crate::fd::hint(tr("同一工作表中的区域，如 A1:C12。留空则保留当前数据。","A range on this sheet, such as A1:C12. Leave blank to keep the current data.")))
            .child(crate::fd::field(tr("配色","Colors"),palettes))
            .child(crate::fd::field(tr("自定义配色","Custom colors"),crate::fd::input(&d.colors))).child(crate::fd::hint(tr("用逗号分隔的 RGB 值，依次循环使用；留空使用默认配色。","Comma-separated RGB values, used in turn. Leave blank for the default colors.")));
        if let Some(fields)=&d.frame {
            let mut row=div().flex().gap(px(8.));
            for ((zh,en),f) in [("左","X"),("上","Y"),("宽","Width"),("高","Height")].into_iter().zip(fields) { row=row.child(div().flex_1().min_w_0().child(crate::fd::field(tr(zh,en),crate::fd::input_unit(f,"px")))); }
            body=body.child(crate::fd::section(tr("位置和大小","Position and size"))).child(row);
        } else { body=body.child(crate::fd::message(crate::fd::Tone::Info,tr("此图表的锚点无法编辑，保存时保留原始位置。","This chart's anchor can't be edited; its original position is kept."))); }
        body.children(d.error.as_ref().map(|e|crate::fd::error(crate::fd::bi(e)))).into_any_element()
    }
    fn choose_chart(&mut self,i:usize,cx:&mut Context<Self>) {
        let Some(obj)=self.wb.charts.get(i) else { return }; self.chart_index=Some(i);
        let start=match obj.anchor {
            Some(ChartAnchor::OneCell { from,.. }|ChartAnchor::TwoCell { from,.. })=>Some((from.row as i32+1,from.col as i32+1)),
            _=>self.wb.chart_rect(obj).map(|rect| {
                let index=|horizontal:bool,pos:f64| { let (mut lo,mut hi)=(1,if horizontal {16_384} else {1_048_576}); while lo<hi { let mid=lo+(hi-lo+1)/2; let at=self.wb.cell_origin(self.sheet(),if horizontal {1} else {mid},if horizontal {mid} else {1}).unwrap_or_default(); if (if horizontal {at.0} else {at.1})<=pos { lo=mid; } else { hi=mid-1; } } lo };
                (index(false,rect.y),index(true,rect.x))
            }),
        };
        if let Some((row,col))=start { let _=self.wb.model.set_top_left_visible_cell(row,col); } cx.notify();
    }
    fn chart_world_point(&self,position:Point<Pixels>) -> (f64,f64) {
        let p=position-self.grid_origin.get(); let (x,y)=(f64::from(f32::from(p.x)/self.zoom),f64::from(f32::from(p.y)/self.zoom));
        let fr=self.wb.model.get_frozen_rows_count(self.sheet()).unwrap_or(0); let fc=self.wb.model.get_frozen_columns_count(self.sheet()).unwrap_or(0); let view=self.wb.model.get_selected_view();
        let (fx,fy)=self.wb.cell_origin(self.sheet(),(fr+1).min(1_048_576),(fc+1).min(16_384)).unwrap_or_default();
        let (sx,sy)=self.wb.cell_origin(self.sheet(),view.top_row.max(fr+1).min(1_048_576),view.left_column.max(fc+1).min(16_384)).unwrap_or_default();
        (if x<fx {x} else {sx+x-fx},if y<fy {y} else {sy+y-fy})
    }
    fn begin_chart_drag(&mut self,i:usize,resize:bool,position:Point<Pixels>,window:&mut Window,cx:&mut Context<Self>) {
        self.commit(cx); let Some(obj)=self.wb.charts.get(i) else { return }; let Some(rect)=self.wb.chart_rect(obj) else { return };
        self.chart_drag=Some(ChartDrag { part:obj.part.clone(),start:self.chart_world_point(position),rect,anchor:obj.anchor,resize }); self.chart_index=Some(i); self.dragging=false;
        window.focus(&self.field.focus_handle(cx)); window.prevent_default(); cx.stop_propagation(); cx.notify();
    }
    pub(super) fn move_chart_drag(&mut self,ev:&MouseMoveEvent,cx:&mut Context<Self>) {
        if ev.pressed_button!=Some(MouseButton::Left) { self.finish_chart_drag(cx); return; }
        let Some(d)=&self.chart_drag else { return }; let p=self.chart_world_point(ev.position); let (dx,dy)=(p.0-d.start.0,p.1-d.start.1); let mut r=d.rect;
        if d.resize { r.width=(r.width+dx).max(120.); r.height=(r.height+dy).max(80.); } else { r.x=(r.x+dx).max(0.); r.y=(r.y+dy).max(0.); }
        if let Err(e)=self.wb.set_chart_rect(&d.part,r) { self.note=Some(e.to_string().into()); } cx.notify();
    }
    pub(super) fn finish_chart_drag(&mut self,cx:&mut Context<Self>) { if self.chart_drag.take().is_some() { self.changed(cx); } }
    pub(super) fn cancel_chart_drag(&mut self,cx:&mut Context<Self>) -> bool { let Some(d)=self.chart_drag.take() else { return false }; if let Some(obj)=self.wb.charts.iter_mut().find(|c|c.part==d.part) { obj.anchor=d.anchor; } cx.notify(); true }
    pub(super) fn floating_charts(&self,cols:&[(i32,f32,f32)],rows:&[(i32,f32,f32)],width:f32,height:f32,cx:&mut Context<Self>) -> Vec<AnyElement> {
        let sheet=self.sheet(); let name=self.wb.sheet_name(sheet).unwrap_or_default(); let view=self.wb.model.get_selected_view(); let z=self.zoom;
        let fr=self.wb.model.get_frozen_rows_count(sheet).unwrap_or(0); let fc=self.wb.model.get_frozen_columns_count(sheet).unwrap_or(0);
        let fw=cols.iter().filter(|c|c.0<=fc).map(|c|c.2).sum::<f32>().min(width); let fh=rows.iter().filter(|r|r.0<=fr).map(|r|r.2).sum::<f32>().min(height);
        let (sx,sy)=self.wb.cell_origin(sheet,view.top_row.max(fr+1).min(1_048_576),view.left_column.max(fc+1).min(16_384)).unwrap_or_default();
        let mut panes=vec![];
        for (q,(left,top,w,h,wx,wy)) in [(0.,0.,fw,fh,0.,0.),(fw,0.,width-fw,fh,sx,0.),(0.,fh,fw,height-fh,0.,sy),(fw,fh,width-fw,height-fh,sx,sy)].into_iter().enumerate() {
            if w<=0. || h<=0. { continue; }
            let mut charts=vec![];
            for (i,obj) in self.wb.charts.iter().enumerate().filter(|(_,c)|c.sheet==name) {
                let Some(r)=self.wb.chart_rect(obj) else { continue }; let (x,y,cw,ch)=(((r.x-wx) as f32)*z,((r.y-wy) as f32)*z,r.width as f32*z,r.height as f32*z);
                if x+cw<=0. || y+ch<=0. || x>=w || y>=h { continue; }
                let selected=self.chart_index==Some(i);
                charts.push(div().id(("floating-chart",i*4+q)).absolute().left(px(x)).top(px(y)).w(px(cw)).h(px(ch)).occlude().border_1().border_color(if selected {fluent::accent(pureoffice_opc::Family::Sheet)} else {fluent::stroke()}).child(crate::charts::view(&obj.chart,z))
                    .on_scroll_wheel(cx.listener(|v,ev,_,cx| { v.scroll_grid(ev,cx); cx.stop_propagation(); }))
                    .on_mouse_down(MouseButton::Left,cx.listener(move |v,ev:&MouseDownEvent,window,cx| { if ev.click_count>=2 { v.chart_index=Some(i); v.edit_chart(window,cx); window.prevent_default(); cx.stop_propagation(); } else { v.begin_chart_drag(i,false,ev.position,window,cx); } }))
                    .when(selected,|d|d.child(div().id(("chart-resize",i*4+q)).absolute().right_0().bottom_0().size(px(12.)).bg(fluent::accent(pureoffice_opc::Family::Sheet)).cursor_pointer().on_mouse_down(MouseButton::Left,cx.listener(move |v,ev:&MouseDownEvent,window,cx|v.begin_chart_drag(i,true,ev.position,window,cx)))))
                    .into_any_element());
            }
            if !charts.is_empty() { panes.push(div().absolute().left(px(left)).top(px(top)).w(px(w)).h(px(h)).overflow_hidden().children(charts).into_any_element()); }
        }
        panes
    }
    pub fn open_pivot(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.commit(cx); let range=self.wb.selection(); let source=self.wb.sheet_name(self.sheet()).unwrap_or_default();
        let data=match pivot::source_data(&self.wb,&source,range) { Ok(data)=>data,Err(e)=> { self.note=Some(e.to_string().into()); cx.notify(); return; } };
        let field=(0..data[0].len()).rev().find(|&i|data.iter().skip(1).any(|r|r[i].is_number())).unwrap_or(data[0].len()-1);
        let aggregate=if data[0].len()>1 && data.iter().skip(1).any(|r|r[field].is_number()) {Aggregate::Sum} else {Aggregate::Count};
        self.set_pivot_dialog(PivotSpec { source,range,rows:vec![0],columns:vec![],values:vec![PivotValue { field,aggregate }],filters:vec![],date_group:None,numeric_group:None,target:String::new() },data,None,window,cx);
    }
    fn set_pivot_dialog(&mut self,spec:PivotSpec,data:Vec<Vec<serde_json::Value>>,edit:Option<String>,window:&mut Window,cx:&mut Context<Self>) {
        let field=|text:String,cx:&mut Context<Self>|cx.new(|cx| { let mut f=TextField::new("",cx); f.set_text(&text,cx); f });
        let source=field(spec.source.clone(),cx); let (r1,c1,r2,c2)=spec.range; let range=field(format!("{}{}:{}{}",column_name(c1),r1,column_name(c2),r2),cx); let search=field(String::new(),cx);
        let fields_search=field(String::new(),cx);
        let numeric_start=field(spec.numeric_group.as_ref().and_then(|g|g.start.clone()).unwrap_or_default(),cx);let numeric_end=field(spec.numeric_group.as_ref().and_then(|g|g.end.clone()).unwrap_or_default(),cx);let numeric_interval=field(spec.numeric_group.as_ref().map(|g|g.interval.clone()).unwrap_or_else(||"1".into()),cx);
        let start_text=spec.date_group.as_ref().and_then(|group|group.bounds.and_then(|bounds|match bounds {DateBounds::Days((start,_)) if group.day_interval>1=>pivot::date_serial_iso(start),DateBounds::Seconds((start,_))=>pivot::datetime_iso_from_ticks(start),_=>None})).unwrap_or_default();let end_text=spec.date_group.as_ref().and_then(|group|group.bounds.and_then(|bounds|match bounds {DateBounds::Days((_,end)) if group.day_interval>1=>pivot::date_serial_iso(end),DateBounds::Seconds((_,end))=>pivot::datetime_iso_from_ticks(end),_=>None})).unwrap_or_default();let day_start=field(start_text,cx);let day_end=field(end_text,cx);let day_interval=field(spec.date_group.as_ref().filter(|g|g.day_interval>1).map(|g|g.day_interval.to_string()).unwrap_or_else(||"7".into()),cx);
        for f in [&source,&range,&search,&fields_search] { self._subs.push(cx.subscribe_in(f,window,|v,_,ev,w,cx|match ev { TextFieldEvent::Cancel=>v.close_dlg(w,cx),TextFieldEvent::Changed=>cx.notify(),TextFieldEvent::Submit=>v.apply_pivot(w,cx),_=>{} })); }
        for f in [&numeric_start,&numeric_end,&numeric_interval] {self._subs.push(cx.subscribe_in(f,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Cancel=>v.close_dlg(w,cx),TextFieldEvent::Changed=>cx.notify(),TextFieldEvent::Submit=>v.apply_numeric_group_draft(cx),_=>{}}));}
        for f in [&day_start,&day_end,&day_interval] {self._subs.push(cx.subscribe_in(f,window,|v,_,ev,w,cx|match ev {TextFieldEvent::Cancel=>v.close_dlg(w,cx),TextFieldEvent::Changed=>cx.notify(),TextFieldEvent::Submit=>v.apply_group_draft(cx),_=>{}}));}
        let numeric_group_allowed=edit.as_ref().and_then(|part|self.wb.pivots.iter().find(|p|&p.part==part)).is_none_or(|p|p.foreign.is_none());
        let day_interval_allowed=numeric_group_allowed;
        let raw_headers=data[0].iter().map(pivot::label).collect::<Vec<_>>();
        let layout=match pivot::logical_fields_for_spec(&data,&spec) {Ok(layout)=>layout,Err(e)=>{self.note=Some(e.to_string().into());cx.notify();return;}};
        let headers=layout.headers.clone();let group_base=spec.date_group.as_ref().map(|g|g.field).or_else(||spec.numeric_group.as_ref().map(|g|g.field)).unwrap_or(0).min(raw_headers.len().saturating_sub(1));let mode=DateGroupMode::from_spec(&spec);let time_units=spec.date_group.as_ref().filter(|group|group.units.iter().any(|unit|matches!(unit,DateUnit::Hours|DateUnit::Minutes|DateUnit::Seconds))).map(|group|group.units.clone()).unwrap_or_else(||vec![DateUnit::Hours]);
        self.dlg=Some(Dlg::Pivot(PivotDialog { spec,headers,raw_headers,layout,group_base,mode,time_units,numeric_group_allowed,day_interval_allowed,numeric_start,numeric_end,numeric_interval,day_start,day_end,day_interval,data,edit,source:source.clone(),range,search,fields_search,error:None })); window.focus(&source.focus_handle(cx)); cx.notify();
    }
    pub fn current_pivot(&self) -> Option<usize> {let name=self.wb.sheet_name(self.sheet())?;let matches=self.wb.pivots.iter().enumerate().filter(|(_,p)|p.spec.target==name).collect::<Vec<_>>();if matches.len()==1 {return Some(matches[0].0);}let (_,row,col)=self.wb.model.get_selected_cell();matches.into_iter().find(|(_,p)|p.foreign.as_ref().is_some_and(|f|row>=f.origin.0&&col>=f.origin.1&&row<f.origin.0+f.extent.0 as i32&&col<f.origin.1+f.extent.1 as i32)).map(|(i,_)|i)}
    pub fn edit_pivot(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.commit(cx); let Some(p)=self.current_pivot().and_then(|i|self.wb.pivots.get(i)).cloned() else { return };
        self.set_pivot_dialog(p.spec,p.snapshot,Some(p.part),window,cx);
    }
    fn load_pivot_fields(&mut self,cx:&mut Context<Self>) {
        let Some(Dlg::Pivot(d))=&self.dlg else { return };
        let source=d.source.read(cx).text.trim().to_string();let range_text=d.range.read(cx).text.clone();let spec=d.spec.clone();let old_raw_headers=d.raw_headers.clone();let old_layout=d.layout.clone();let old_group_base=d.group_base;
        let result=parse_range(&range_text,false).and_then(|r|r.ok_or("请选择数据范围 / Select a data range".into())).and_then(|range|pivot::source_data(&self.wb,&source,range).map(|data|(range,data)).map_err(|e|e.to_string())).and_then(|(range,data)|rebind_pivot_fields(&spec,&old_raw_headers,&old_layout,old_group_base,&data).map(|(mut spec,layout,group_base)|{spec.source=source.clone();spec.range=range;let raw_headers=data[0].iter().map(pivot::label).collect();(spec,layout,group_base,raw_headers,data)}));
        if let Some(Dlg::Pivot(d))=&mut self.dlg { match result {
            Err(e)=>d.error=Some(time_group_error_message(&e)),Ok((spec,layout,group_base,raw_headers,data))=> {
                d.headers=layout.headers.clone();d.layout=layout;d.raw_headers=raw_headers;d.data=data;d.spec=spec;d.group_base=group_base;
                if !matches!(d.mode,DateGroupMode::Numeric|DateGroupMode::EveryN|DateGroupMode::DateAndTime) {
                    d.mode=DateGroupMode::from_spec(&d.spec);
                }
                if d.mode==DateGroupMode::EveryN && let Some(group)=d.spec.date_group.as_ref().filter(|group|group.day_interval>1) {
                    d.day_start.update(cx,|field,cx|field.set_text(&group.bounds.and_then(|bounds|match bounds {DateBounds::Days((start,_))=>pivot::date_serial_iso(start),_=>None}).unwrap_or_default(),cx));
                    d.day_end.update(cx,|field,cx|field.set_text(&group.bounds.and_then(|bounds|match bounds {DateBounds::Days((_,end))=>pivot::date_serial_iso(end),_=>None}).unwrap_or_default(),cx));
                    d.day_interval.update(cx,|field,cx|field.set_text(&group.day_interval.to_string(),cx));
                }
                d.error=None;
            }
        } } cx.notify();
    }
    fn apply_numeric_group_draft(&mut self,cx:&mut Context<Self>) {
        let Some(Dlg::Pivot(d))=&self.dlg else {return};if d.mode!=DateGroupMode::Numeric||!d.numeric_group_allowed{return;}let group=NumericGrouping {field:d.group_base,interval:d.numeric_interval.read(cx).text.trim().to_string(),start:match d.numeric_start.read(cx).text.trim(){""=>None,value=>Some(value.into())},end:match d.numeric_end.read(cx).text.trim(){""=>None,value=>Some(value.into())}};
        let result=change_numeric_group(&d.spec,&d.raw_headers,&d.data,group);
        if let Some(Dlg::Pivot(d))=&mut self.dlg {match result {Ok((spec,layout))=>{d.headers=layout.headers.clone();d.layout=layout;d.spec=spec;d.mode=DateGroupMode::Numeric;d.error=None;},Err(e)=>d.error=Some(numeric_error_message(&e))}}cx.notify();
    }
    fn apply_day_interval_draft(&mut self,cx:&mut Context<Self>) {
        let Some(Dlg::Pivot(d))=&self.dlg else {return};if d.mode!=DateGroupMode::EveryN||!d.day_interval_allowed{return;}
        let start=d.day_start.read(cx).text.clone();let end=d.day_end.read(cx).text.clone();let interval=d.day_interval.read(cx).text.clone();
        let result=parse_every_n_fields(&start,&end,&interval).and_then(|(bounds,interval)|{let group=DateGrouping {field:d.group_base,units:vec![DateUnit::Days],bounds:bounds.map(DateBounds::Days),day_interval:interval};replace_date_group(&d.spec,&d.raw_headers,&d.data,d.group_base,Some(group)).map_err(|error|date_interval_error_message(&error))});
        if let Some(Dlg::Pivot(d))=&mut self.dlg {match result {Ok((spec,layout))=>{d.headers=layout.headers.clone();d.layout=layout;d.spec=spec;d.mode=DateGroupMode::EveryN;d.error=None;},Err(error)=>d.error=Some(error)}}cx.notify();
    }
    fn apply_time_group_draft(&mut self,cx:&mut Context<Self>) {
        let Some(Dlg::Pivot(d))=&self.dlg else{return};if d.mode!=DateGroupMode::DateAndTime||!d.numeric_group_allowed{return;}
        let start=d.day_start.read(cx).text.clone();let end=d.day_end.read(cx).text.clone();let units=d.time_units.clone();
        let result:Result<_,String>=(||{if units.is_empty()||units.windows(2).any(|pair|pair[0]>=pair[1])||!units.iter().any(|unit|matches!(unit,DateUnit::Hours|DateUnit::Minutes|DateUnit::Seconds)){return Err("至少选择一个小时、分钟或秒周期 / Select at least one hour, minute, or second period".to_string());}
            let bounds=parse_datetime_fields(&start,&end)?;let group=DateGrouping {field:d.group_base,units,bounds,day_interval:1};replace_date_group(&d.spec,&d.raw_headers,&d.data,d.group_base,Some(group))})();
        if let Some(Dlg::Pivot(d))=&mut self.dlg {match result {Ok((spec,layout))=>{d.headers=layout.headers.clone();d.layout=layout;d.spec=spec;d.mode=DateGroupMode::DateAndTime;if let Some(DateGrouping {bounds:Some(DateBounds::Seconds((start,end))),..})=d.spec.date_group.as_ref(){let start=pivot::datetime_iso_from_ticks(*start).unwrap_or_default();let end=pivot::datetime_iso_from_ticks(*end).unwrap_or_default();d.day_start.update(cx,|field,cx|field.set_text(&start,cx));d.day_end.update(cx,|field,cx|field.set_text(&end,cx));}d.error=None;},Err(error)=>d.error=Some(time_group_error_message(&error))}}cx.notify();
    }
    fn apply_group_draft(&mut self,cx:&mut Context<Self>) {if matches!(self.dlg.as_ref(),Some(Dlg::Pivot(d)) if d.mode==DateGroupMode::DateAndTime){self.apply_time_group_draft(cx);}else{self.apply_day_interval_draft(cx);}}
    fn toggle_time_unit(&mut self,unit:DateUnit,cx:&mut Context<Self>) {
        if let Some(Dlg::Pivot(d))=&mut self.dlg && d.mode==DateGroupMode::DateAndTime {
            if let Some(index)=d.time_units.iter().position(|selected|*selected==unit){d.time_units.remove(index);}else{d.time_units.push(unit);d.time_units.sort();}
        }
        cx.notify();
    }
    fn fit_pivot_output_columns(&mut self,index:usize,window:&Window) {
        let base=window.text_style();let text_system=window.text_system().clone();
        text::fit_pivot_label_columns(&mut self.wb,index,|style,label|{
            let mut spec=base.clone();
            if style.font.b {spec.font_weight=FontWeight::BOLD;}
            if style.font.i {spec.font_style=FontStyle::Italic;}
            spec.font_family=text::font_family(&style.font.name).into();
            let size=text::font_px(style.font.sz);f32::from(text_system.shape_line(label.to_owned().into(),px(size),&[spec.to_run(label.len())],None).width)
        });
    }
    pub fn apply_pivot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.dlg.as_ref(),Some(Dlg::Pivot(d)) if d.mode==DateGroupMode::Numeric) {self.apply_numeric_group_draft(cx);if matches!(self.dlg.as_ref(),Some(Dlg::Pivot(d)) if d.error.is_some()){return;}}
        if matches!(self.dlg.as_ref(),Some(Dlg::Pivot(d)) if d.mode==DateGroupMode::EveryN) {self.apply_day_interval_draft(cx);if matches!(self.dlg.as_ref(),Some(Dlg::Pivot(d)) if d.error.is_some()){return;}}
        if matches!(self.dlg.as_ref(),Some(Dlg::Pivot(d)) if d.mode==DateGroupMode::DateAndTime) {self.apply_time_group_draft(cx);if matches!(self.dlg.as_ref(),Some(Dlg::Pivot(d)) if d.error.is_some()){return;}}
        let Some(Dlg::Pivot(d))=&self.dlg else { return };
        let creating=d.edit.is_none(); let spec=d.spec.clone(); let part=d.edit.clone();
        let result:Result<usize,String>=if d.source.read(cx).text.trim()!=spec.source || parse_range(&d.range.read(cx).text,false).ok().flatten()!=Some(spec.range) { Err("源或范围已修改，请先点击读取字段 / Reload fields before applying".into()) }
        else if let Some(part)=part { self.wb.pivots.iter().position(|p|p.part==part).ok_or_else(||"透视表已不存在 / Pivot no longer exists".to_string()).and_then(|i|self.wb.configure_pivot(i,spec).map(|_|i).map_err(|e|e.to_string())) }
        else { self.wb.create_pivot(spec).map_err(|e|e.to_string()) };
        match result { Ok(i)=> { self.fit_pivot_output_columns(i,window);if creating { self.chart_index=None; self.anchor=(1,1); self.wb.select((1,1),(1,1)); } self.close_dlg(window,cx); self.changed(cx); },Err(e)=> { if let Some(Dlg::Pivot(d))=&mut self.dlg { d.error=Some(time_group_error_message(&e)); } cx.notify(); } }
    }
    pub fn delete_pivot(&mut self,part:&str,keep_values:bool,cx:&mut Context<Self>) {
        self.commit(cx);
        let Some(i)=self.wb.pivots.iter().position(|p|p.part==part) else { return };
        match self.wb.remove_pivot(i,keep_values) { Ok(())=>self.changed(cx),Err(e)=> { self.note=Some(e.to_string().into()); cx.notify(); } }
    }
    pub fn refresh_pivots(&mut self,window:&mut Window,cx: &mut Context<Self>) {
        let name=self.wb.sheet_name(self.sheet()).unwrap_or_default(); let ids: Vec<usize>=self.wb.pivots.iter().enumerate().filter(|(_,p)| p.spec.source==name || p.spec.target==name).map(|(i,_)|i).collect();
        if ids.is_empty() { self.note=Some("当前工作表没有可刷新透视表 / No editable pivot".into()); cx.notify(); return; }
        match self.wb.refresh_pivots(&ids) { Ok(())=>{for &i in &ids {self.fit_pivot_output_columns(i,window);}self.changed(cx)},Err(e)=> { self.note=Some(time_group_error_message(&e.to_string()).into()); cx.notify(); } }
    }
    pub fn pivot_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(Dlg::Pivot(d))=&self.dlg else { return div().into_any_element() };
        let tr=crate::settings::tr; let bi=crate::fd::bi; let fam=pureoffice_opc::Family::Sheet;
        let mut body=div().flex().flex_col().gap(px(12.))
            .child(crate::fd::message(crate::fd::Tone::Info,if d.edit.is_some() {crate::localized_format!("编辑输出到「{}」的透视表","Editing the pivot that outputs to “{}”",d.spec.target)} else {tr("将在新工作表中创建透视表","The pivot will be created on a new sheet").to_string()}))
            .child(div().flex().items_end().gap(px(8.)).child(div().flex_1().min_w_0().child(crate::fd::field(tr("源工作表","Source sheet"),crate::fd::input(&d.source)))).child(div().flex_1().min_w_0().child(crate::fd::field(tr("数据区域（含标题行）","Range (with headers)"),crate::fd::input(&d.range)))).child(crate::fd::secondary("pivot-load-fields",tr("读取字段","Reload fields")).debug_selector(||"pivot-load-fields".to_string()).on_click(cx.listener(|v,_,_,cx|v.load_pivot_fields(cx)))))
            .child(crate::fd::field(tr("搜索字段","Find fields"),crate::fd::input(&d.fields_search)));
        let field_query=d.fields_search.read(cx).text.to_lowercase();let selected_mode=d.mode;let mut modes=div().flex().flex_wrap().gap(px(4.));
        for (i,mode) in DATE_GROUP_MODES.into_iter().enumerate() {
            let selected=mode==selected_mode;let disabled=(mode==DateGroupMode::Numeric&&!d.numeric_group_allowed)||(mode==DateGroupMode::EveryN&&!d.day_interval_allowed)||(mode==DateGroupMode::DateAndTime&&!d.numeric_group_allowed);
            let chip=crate::fd::chip(("pivot-group-mode",i),bi(mode.label()),selected,fam).debug_selector(||format!("pivot-group-mode-{i}")).when(!disabled,|c|c.on_click(cx.listener(move |v,_,_,cx| {
                if let Some(Dlg::Pivot(d))=&mut v.dlg {match mode {
                    DateGroupMode::Numeric=>{d.mode=mode;d.error=None;}
                    DateGroupMode::EveryN=>{let group=d.spec.date_group.as_ref().filter(|group|group.field==d.group_base);let bounds=group.and_then(|group|group.bounds);let interval=group.filter(|group|group.day_interval>1).map(|group|group.day_interval).unwrap_or(7);d.mode=mode;d.day_start.update(cx,|field,cx|field.set_text(&bounds.and_then(|bounds|match bounds {DateBounds::Days((start,_))=>pivot::date_serial_iso(start),_=>None}).unwrap_or_default(),cx));d.day_end.update(cx,|field,cx|field.set_text(&bounds.and_then(|bounds|match bounds {DateBounds::Days((_,end))=>pivot::date_serial_iso(end),_=>None}).unwrap_or_default(),cx));d.day_interval.update(cx,|field,cx|field.set_text(&interval.to_string(),cx));d.error=None;}
                    DateGroupMode::DateAndTime=>{if d.mode!=mode {let group=d.spec.date_group.as_ref().filter(|group|group.field==d.group_base&&group.units.iter().any(|unit|matches!(unit,DateUnit::Hours|DateUnit::Minutes|DateUnit::Seconds)));if let Some(group)=group {d.time_units=group.units.clone();let start=group.bounds.and_then(|bounds|match bounds {DateBounds::Seconds((start,_))=>pivot::datetime_iso_from_ticks(start),_=>None}).unwrap_or_default();let end=group.bounds.and_then(|bounds|match bounds {DateBounds::Seconds((_,end))=>pivot::datetime_iso_from_ticks(end),_=>None}).unwrap_or_default();d.day_start.update(cx,|field,cx|field.set_text(&start,cx));d.day_end.update(cx,|field,cx|field.set_text(&end,cx));}else{d.time_units=vec![DateUnit::Hours];d.day_start.update(cx,|field,cx|field.set_text("",cx));d.day_end.update(cx,|field,cx|field.set_text("",cx));}}d.mode=mode;d.error=None;}
                    _=>match change_date_group(&d.spec,&d.raw_headers,&d.data,d.group_base,mode) {Ok((spec,layout))=>{d.headers=layout.headers.clone();d.layout=layout;d.spec=spec;d.mode=mode;d.error=None;},Err(error)=>d.error=Some(error)},
                }}
                cx.notify();
            }))).when(disabled,|c|c.opacity(0.5));modes=modes.child(chip);
        }
        let matching_bases=d.raw_headers.iter().enumerate().filter(|(_,header)|header.to_lowercase().contains(&field_query)).map(|(i,_)|i).collect::<Vec<_>>();let mut base_indices=Vec::new();
        if d.group_base<d.raw_headers.len() {base_indices.push(d.group_base);}
        base_indices.extend(matching_bases.iter().copied().filter(|&i|i!=d.group_base).take(150usize.saturating_sub(base_indices.len())));
        let visible_matches=matching_bases.iter().filter(|i|base_indices.contains(i)).count();let hidden_matches=matching_bases.len().saturating_sub(visible_matches);
        let mut bases=div().flex().flex_wrap().gap(px(4.));
        for i in base_indices {let header=d.raw_headers[i].clone();let selected=d.group_base==i;
            bases=bases.child(crate::fd::chip(("pivot-group-base",i),header,selected,fam).debug_selector(move ||format!("pivot-group-base-{i}")).on_click(cx.listener(move |v,_,_,cx| {
                if let Some(Dlg::Pivot(d))=&mut v.dlg {
                    if matches!(d.mode,DateGroupMode::Numeric|DateGroupMode::EveryN|DateGroupMode::DateAndTime) {d.group_base=i;d.error=None;}
                    else {match change_date_group(&d.spec,&d.raw_headers,&d.data,i,d.mode) {Ok((spec,layout))=>{d.headers=layout.headers.clone();d.layout=layout;d.spec=spec;d.group_base=i;d.error=None;},Err(e)=>d.error=Some(e)}}
                }
                cx.notify();
            })));
        }
        let base_notice=(hidden_matches>0).then(||crate::localized_format!("另有 {} 个匹配字段未显示，请用搜索缩小范围","{} more matching fields not shown; narrow the search",hidden_matches));
        let mut grouping=div().flex().flex_col().gap(px(8.)).p(px(12.)).rounded(px(4.)).border_1().border_color(fluent::divider())
            .child(crate::fd::field(if d.mode==DateGroupMode::Numeric{tr("数值字段","Numeric field")}else if d.mode==DateGroupMode::DateAndTime{tr("日期时间字段","Date and time field")}else{tr("日期字段","Date field")},bases)).children(base_notice.map(crate::fd::hint))
            .child(crate::fd::field(tr("分组方式","Group by"),modes))
            .child(crate::fd::hint(if d.mode==DateGroupMode::Numeric{tr("数值必须为有限十进制数；空白起点/终点分别自动取源最小值/最大值。桶为左闭右开，最后一桶包含终点。","Values must be finite decimals. Blank start/end use the source minimum/maximum independently. Buckets are left-closed/right-open; the final bucket includes the end.")}else if d.mode==DateGroupMode::EveryN{tr("每N天以起始日锚定，日期范围闭区间；两个日期必须同时填写或同时留空。仅支持真实的 1900 系统整数日期，不跨虚构序列 60；这不是 ISO 周。","N-day buckets are anchored at the start and use a closed date range. Enter both dates or leave both blank. Only whole 1900-system dates are supported; ranges crossing fictitious serial 60 are rejected. This is not an ISO week.")}else if d.mode==DateGroupMode::DateAndTime{tr("只支持真实日期与整秒，使用 1900 日期系统；纯时刻和小数秒暂不支持。时间周期按小时、分钟、秒分量跨日合并，加入日期周期可区分日期。","Supports real dates at whole-second precision in the 1900 date system. Pure times and fractional seconds are not supported. Time buckets merge matching clock components across dates; add date periods to distinguish dates.")}else{tr("仅支持 1900 日期系统的整数日期，不支持空白、带时间的值和虚构日期 1900-02-29。日（月-日）会合并不同年份的相同月日，可加年份区分。","Only whole dates in the 1900 date system; no blanks, times or fictitious 1900-02-29. Day (month-day) combines the same month/day across years; add Year to distinguish them.")}));
        if !d.numeric_group_allowed {grouping=grouping.child(crate::fd::hint(tr("外来透视表暂不支持数值区间分组；请从源数据新建透视表。","Numeric grouping is not supported for imported pivots yet; create a new pivot from source data.")));}
        if !d.day_interval_allowed {grouping=grouping.child(crate::fd::hint(tr("外来透视表不能添加每N天分组；请从源数据新建透视表。","Every-N-days grouping cannot be added to imported pivots; create a new pivot from source data.")));}
        if !d.numeric_group_allowed {grouping=grouping.child(crate::fd::hint(tr("外来透视表不能添加日期与时间分组；请从源数据新建透视表。","Date and time grouping cannot be added to imported pivots; create a new pivot from source data.")));}
        if d.mode==DateGroupMode::Numeric {
            grouping=grouping.child(div().flex().flex_wrap().gap(px(8.)).child(div().flex_1().min_w_0().child(crate::fd::field(tr("起点（空=自动）","Start (blank=auto)"),crate::fd::input(&d.numeric_start)))).child(div().flex_1().min_w_0().child(crate::fd::field(tr("终点（空=自动）","End (blank=auto)"),crate::fd::input(&d.numeric_end)))).child(div().flex_1().min_w_0().child(crate::fd::field(tr("步长","Interval"),crate::fd::input(&d.numeric_interval)))));
            grouping=grouping.child(crate::fd::secondary("pivot-apply-numeric-group",tr("应用分组参数","Apply grouping parameters")).on_click(cx.listener(|v,_,_,cx|v.apply_numeric_group_draft(cx))));
            let bounds=(d.layout.group_base==Some(d.group_base)).then_some(d.layout.numeric_bounds.as_ref()).flatten().map(|(start,end)|crate::localized_format!("当前有效范围：{} 至 {}；范围外值进入小于起点/大于终点桶。","Current effective bounds: {} to {}; out-of-range values enter underflow/overflow buckets.",start,end)).unwrap_or_else(||tr("应用参数后显示有效范围；范围外值进入小于起点/大于终点桶。","Apply the parameters to show effective bounds; out-of-range values enter underflow/overflow buckets.").to_string());grouping=grouping.child(crate::fd::hint(bounds));
        }
        if d.mode==DateGroupMode::EveryN {
            grouping=grouping.child(crate::fd::hint(tr("字段标签反映当前已应用布局；应用参数或确认后才会更新。","Field labels reflect the currently applied layout until you apply these parameters or confirm.")));
            let field=d.group_base;let start=d.day_start.read(cx).text.clone();let end=d.day_end.read(cx).text.clone();let interval_text=d.day_interval.read(cx).text.clone();let (bounds,interval)=match parse_every_n_fields(&start,&end,&interval_text){Ok((draft_bounds,interval))=>(effective_date_bounds(&d.data,field,draft_bounds.map(DateBounds::Days)).map(|(start,end)|format!("{start} – {end}")).unwrap_or_else(||tr("范围尚未应用","Bounds not available yet").into()),interval.to_string()),Err(_)=>(tr("输入无效，修正后显示范围","Invalid draft; correct inputs to preview bounds").into(),interval_text)};
            grouping=grouping.child(div().flex().flex_wrap().gap(px(8.))
                .child(div().flex_1().min_w_0().child(crate::fd::field(tr("起始日（YYYY-MM-DD）","Start date (YYYY-MM-DD)"),crate::fd::input(&d.day_start))))
                .child(div().flex_1().min_w_0().child(crate::fd::field(tr("结束日（YYYY-MM-DD）","End date (YYYY-MM-DD)"),crate::fd::input(&d.day_end))))
                .child(div().w(px(150.)).min_w_0().child(crate::fd::field(tr("天数（2–32767）","Days (2–32767)"),crate::fd::input(&d.day_interval)))));
            grouping=grouping.child(div().flex().flex_wrap().items_center().gap(px(8.)).child(crate::fd::secondary("pivot-apply-day-interval",tr("应用分组参数","Apply grouping parameters")).on_click(cx.listener(|v,_,_,cx|v.apply_day_interval_draft(cx)))).child(crate::fd::subtle("pivot-day-interval-auto","arrow_sync",tr("改用自动范围","Use automatic bounds")).debug_selector(||"pivot-day-interval-auto".to_string()).on_click(cx.listener(|v,_,_,cx|{if let Some(Dlg::Pivot(d))=&mut v.dlg {d.day_start.update(cx,|field,cx|field.set_text("",cx));d.day_end.update(cx,|field,cx|field.set_text("",cx));}v.apply_day_interval_draft(cx);}))).child(crate::fd::hint(crate::localized_format!("有效范围：{}；每 {} 天，末桶截到范围终点。","Effective bounds: {}; every {} days, with the last bucket clipped at the range end.",bounds,interval))));
        }
        if d.mode==DateGroupMode::DateAndTime {
            let mut units=div().flex().flex_wrap().gap(px(4.));
            for (i,(unit,zh,en)) in [(DateUnit::Years,"年","Year"),(DateUnit::Quarters,"季度","Quarter"),(DateUnit::Months,"月","Month"),(DateUnit::Days,"日","Day"),(DateUnit::Hours,"小时","Hour"),(DateUnit::Minutes,"分钟","Minute"),(DateUnit::Seconds,"秒","Second")].into_iter().enumerate() {
                let selected=d.time_units.contains(&unit);let label=tr(zh,en);
                units=units.child(crate::fd::checkbox(("pivot-time-unit",i),label,selected,fam).debug_selector(||format!("pivot-time-unit-{i}")).on_click(cx.listener(move |v,_,_,cx|v.toggle_time_unit(unit,cx))));
            }
            grouping=grouping.child(crate::fd::field(tr("周期","Periods"),units))
                .child(div().flex().flex_wrap().gap(px(8.)).child(div().flex_1().min_w_0().child(crate::fd::field(tr("起始日期时间（YYYY-MM-DDTHH:mm:ss）","Start datetime (YYYY-MM-DDTHH:mm:ss)"),crate::fd::input(&d.day_start)))).child(div().flex_1().min_w_0().child(crate::fd::field(tr("结束日期时间（YYYY-MM-DDTHH:mm:ss）","End datetime (YYYY-MM-DDTHH:mm:ss)"),crate::fd::input(&d.day_end)))))
                .child(div().flex().flex_wrap().items_center().gap(px(8.)).child(crate::fd::secondary("pivot-apply-time-group",tr("应用分组参数","Apply grouping parameters")).debug_selector(||"pivot-apply-time-group".to_string()).on_click(cx.listener(|v,_,_,cx|v.apply_time_group_draft(cx)))).child(crate::fd::subtle("pivot-time-bounds-auto","arrow_sync",tr("改用自动范围","Use automatic bounds")).debug_selector(||"pivot-time-bounds-auto".to_string()).on_click(cx.listener(|v,_,_,cx|{if let Some(Dlg::Pivot(d))=&mut v.dlg {d.day_start.update(cx,|field,cx|field.set_text("",cx));d.day_end.update(cx,|field,cx|field.set_text("",cx));}v.apply_time_group_draft(cx);}))))
                .child(crate::fd::hint(tr("自动范围取源中最早和最晚的整秒时刻，要求不同；固定范围必须严格递增。输入可用 T 或空格分隔日期与时间。","Automatic bounds use the earliest/latest distinct whole-second source times; fixed bounds must be increasing. Use T or a space between date and time."))).child(crate::fd::hint(tr("字段标签反映当前已应用布局；应用参数或确认后才会更新。","Field labels reflect the currently applied layout until you apply these parameters or confirm.")));
        }
        if d.mode!=DateGroupMode::Numeric&&d.mode!=DateGroupMode::EveryN&&d.mode!=DateGroupMode::DateAndTime&&let Some(group)=d.spec.date_group.as_ref() {
            let bounds=group.bounds.and_then(|bounds|match bounds {DateBounds::Days((start,end))=>Some(format!("{} – {}",pivot::date_serial_iso(start)?,pivot::date_serial_iso(end)?)),DateBounds::Seconds((start,end))=>Some(format!("{} – {}",pivot::datetime_iso_from_ticks(start)?,pivot::datetime_iso_from_ticks(end)?))}).unwrap_or_else(||tr("自动","Automatic").into());
            let mut line=div().flex().flex_wrap().items_center().gap(px(8.)).child(div().text_color(fluent::text_secondary()).child(crate::localized_format!("范围：{}","Bounds: {}",bounds)));
            if group.bounds.is_some() {line=line.child(crate::fd::subtle("pivot-group-auto-bounds","arrow_sync",tr("改用自动范围","Use automatic bounds")).on_click(cx.listener(|v,_,_,cx|{if let Some(Dlg::Pivot(d))=&mut v.dlg {let mut spec=d.spec.clone();if let Some(group)=&mut spec.date_group {group.bounds=None;}match pivot::logical_fields(&d.data,spec.date_group.as_ref()){Ok(layout)=>{d.headers=layout.headers.clone();d.layout=layout;d.spec=spec;d.error=None;},Err(e)=>d.error=Some(e.to_string())}}cx.notify();}))); }
            grouping=grouping.child(line);
        }
        body=body.child(crate::fd::section(tr("分组设置","Grouping"))).child(grouping);
        for (axis,zh,en) in [(0,"行","Rows"),(1,"列","Columns"),(2,"值","Values"),(3,"报表筛选","Report filters")] {
            let mut row=div().flex().flex_wrap().gap(px(4.));
            let day_interval=d.spec.date_group.as_ref().map(|group|group.day_interval).unwrap_or(1);
            for (i,_) in d.headers.iter().enumerate().filter(|(i,_)|pivot_field_title(*i,&d.headers,&d.raw_headers,&d.layout,day_interval).to_lowercase().contains(&field_query)).take(150) {
                let label=pivot_field_title(i,&d.headers,&d.raw_headers,&d.layout,day_interval);
                let order=match axis { 0=>d.spec.rows.iter().position(|&f|f==i),1=>d.spec.columns.iter().position(|&f|f==i),2=>d.spec.values.iter().position(|v|v.field==i),_=>d.spec.filters.iter().position(|f|f.field==i) };
                let disabled=axis>=2&&d.layout.is_group_field(i);
                let label=order.filter(|_|!disabled).map(|n|format!("{} {}",n+1,bi(&label))).unwrap_or_else(||bi(&label));
                let chip=crate::fd::chip(("pivot-field",axis*(d.headers.len()+1)+i),label,order.is_some()&&!disabled,fam).when(disabled,|c|c.opacity(0.45).cursor_default());
                row=row.child(chip.on_click(cx.listener(move |v,_,_,cx| {if let Some(Dlg::Pivot(d))=&mut v.dlg {if axis>=2&&d.layout.is_group_field(i){d.error=Some(tr("分组字段只能放在行或列。","Grouped fields can only go in Rows or Columns.").into());}else{match toggle_pivot_field(&mut d.spec,i,axis,&d.layout){Ok(())=>d.error=None,Err(e)=>d.error=Some(e)}}}cx.notify();})));
            }
            let hint=match axis {0=>tr("按点选顺序形成层次","Order of clicks sets the hierarchy"),2=>tr("同一字段可添加多个汇总方式","A field can have several summaries"),_=>""};
            if axis==3 {row=row.debug_selector(||"sheet-dialog-content-marker".to_string());}body=body.child(div().flex().flex_col().gap(px(6.)).child(div().flex().items_baseline().gap(px(8.)).child(crate::fd::section(tr(zh,en))).child(crate::fd::hint(hint))).child(row));
        }
        for (vi,value) in d.spec.values.iter().enumerate() {
            let mut aggs=crate::fd::segments();
            for (ai,(a,zh,en)) in [(Aggregate::Sum,"求和","Sum"),(Aggregate::Count,"计数","Count"),(Aggregate::Average,"平均值","Average"),(Aggregate::Min,"最小值","Min"),(Aggregate::Max,"最大值","Max")].into_iter().enumerate() {
                aggs=aggs.child(crate::fd::segment(("pivot-aggregate",vi*5+ai),tr(zh,en),value.aggregate==a,fam).on_click(cx.listener(move |v,_,_,cx| { if let Some(Dlg::Pivot(d))=&mut v.dlg { d.spec.values[vi].aggregate=a; d.error=None; } cx.notify(); })));
            }
            let row=div().flex().flex_wrap().items_center().gap(px(8.)).child(div().w(px(120.)).flex_none().overflow_hidden().whitespace_nowrap().text_ellipsis().child(format!("{}. {}",vi+1,d.raw_headers.get(value.field).cloned().unwrap_or_default()))).child(aggs)
                .child(crate::fd::subtle(("pivot-add-measure",vi),"add",tr("再加一个汇总","Add summary")).on_click(cx.listener(move |v,_,_,cx| { if let Some(Dlg::Pivot(d))=&mut v.dlg { let field=d.spec.values[vi].field; if let Some(a)=[Aggregate::Sum,Aggregate::Count,Aggregate::Average,Aggregate::Min,Aggregate::Max].into_iter().find(|a|!d.spec.values.iter().any(|v|v.field==field && &v.aggregate==a)) { d.spec.values.push(PivotValue { field,aggregate:a }); } } cx.notify(); })))
                .child(crate::fd::subtle(("pivot-remove-measure",vi),"delete",tr("移除","Remove")).on_click(cx.listener(move |v,_,_,cx| { if let Some(Dlg::Pivot(d))=&mut v.dlg { d.spec.values.remove(vi); } cx.notify(); })));
            body=body.child(row);
        }
        if !d.spec.filters.is_empty() { body=body.child(crate::fd::section(tr("筛选项","Filter items"))).child(crate::fd::field(tr("搜索筛选项","Search items"),crate::fd::input(&d.search))); }
        let query=d.search.read(cx).text.to_lowercase();
        for (fi,filter) in d.spec.filters.iter().enumerate() {
            let mut values=pivot::filter_values(&d.data,filter.field); for old in filter.included.iter().flatten() { if !values.iter().any(|v|pivot::same_value(v,old)) { values.push(old.clone()); } }
            let all=std::rc::Rc::new(values.clone());
            let mut row=div().flex().flex_wrap().gap(px(2.)).child(crate::fd::checkbox(("pivot-filter-all",fi),crate::localized_format!("{}：全部","{}: all",d.raw_headers.get(filter.field).cloned().unwrap_or_default()),filter.included.is_none(),fam).mr(px(12.)).on_click(cx.listener(move |v,_,_,cx| { if let Some(Dlg::Pivot(d))=&mut v.dlg { d.spec.filters[fi].included=None; } cx.notify(); })));
            for (vi,value) in values.into_iter().enumerate().filter(|(_,v)|pivot::label(v).to_lowercase().contains(&query)).take(150) {
                let selected=filter.included.as_ref().is_none_or(|items|items.iter().any(|v|pivot::same_value(v,&value))); let options=all.clone(); let label=if value.is_null() || value.as_str()==Some("") {pivot::label(&value)} else {value.to_string()};
                row=row.child(crate::fd::checkbox(("pivot-filter-item",fi*100001+vi),label,selected,fam).mr(px(12.)).on_click(cx.listener(move |v,_,_,cx| { if let Some(Dlg::Pivot(d))=&mut v.dlg { let f=&mut d.spec.filters[fi]; let mut items=f.included.clone().unwrap_or_else(||options.as_ref().clone()); if selected { items.retain(|v|!pivot::same_value(v,&value)); } else { items.push(value.clone()); } f.included=if items.len()==options.len() {None} else {Some(items)}; } cx.notify(); })));
            }
            body=body.child(row);
        }
        body.children(d.error.as_ref().map(|e|crate::fd::error(bi(e)))).into_any_element()
    }
    pub fn pivot_panel(&self,cx:&mut Context<Self>) -> AnyElement {
        let Some(i)=self.current_pivot() else { return div().into_any_element() }; let part=self.wb.pivots[i].part.clone(); let convert=part.clone();
        let tr=crate::settings::tr;
        div().flex().flex_wrap().flex_none().items_center().gap(px(2.)).px(px(8.)).py(px(4.)).bg(fluent::surface()).border_t_1().border_color(fluent::divider()).text_color(fluent::text()).text_size(px(12.))
            .child(div().flex().items_center().gap(px(6.)).pr(px(8.)).child(fluent::icon("table",16.,fluent::accent(pureoffice_opc::Family::Sheet))).child(div().font_weight(FontWeight::SEMIBOLD).child(tr("数据透视表","Pivot table"))))
            .child(crate::fd::subtle("pivot-edit","edit",tr("编辑","Edit")).debug_selector(||"pivot-edit".to_string()).on_click(cx.listener(|v,_,w,cx|v.edit_pivot(w,cx))))
            .child(crate::fd::subtle("pivot-refresh","arrow_sync",tr("刷新","Refresh")).on_click(cx.listener(|v,_,window,cx|v.refresh_pivots(window,cx))))
            .child(crate::fd::subtle("pivot-convert","document_text",tr("转换为数值","Convert to values")).on_click(cx.listener(move |v,_,_,cx|v.delete_pivot(&convert,true,cx))))
            .child(crate::fd::subtle("pivot-delete","delete",tr("删除","Delete")).on_click(cx.listener(move |v,_,w,cx| { v.dlg=Some(Dlg::PivotDelete(part.clone())); w.focus(&v.field.focus_handle(cx)); cx.notify(); }))).into_any_element()
    }
    pub fn insert_chart(&mut self, kind: ChartKind, cx: &mut Context<Self>) {
        let range=self.wb.selection(); let sheet=self.sheet();
        match self.wb.chart_from_range(sheet,range,kind) {
            Ok(chart) => { if let Some(part)=self.wb.add_chart(sheet,chart,Some(range)) { self.chart_index=self.wb.charts.iter().position(|c|c.part==part); self.changed(cx); } },
            Err(e) => { self.note=Some(e.to_string().into()); cx.notify(); }
        }
    }
    pub fn show_chart(&mut self, cx: &mut Context<Self>) {
        let name=self.wb.sheet_name(self.sheet()).unwrap_or_default(); self.chart_index=self.wb.charts.iter().position(|c|c.sheet==name);
        if let Some(i)=self.chart_index { self.choose_chart(i,cx); } else { self.note=Some("当前工作表没有可编辑图表 / No editable charts".into()); } cx.notify();
    }
    pub fn refresh_chart(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        let Some(i)=self.chart_index else { return }; let Some(obj)=self.wb.charts.get(i) else { return };
        let part=obj.part.clone(); match self.wb.refresh_chart(&part) { Ok(())=>self.changed(cx),Err(e)=> { self.note=Some(e.to_string().into()); cx.notify(); } }
    }
    pub fn chart_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(i)=self.chart_index else { return div().into_any_element() }; let Some(obj)=self.wb.charts.get(i) else { return div().into_any_element() };
        let tr=crate::settings::tr; let fam=pureoffice_opc::Family::Sheet;
        let name=obj.sheet.clone();
        let indices:Vec<usize>=self.wb.charts.iter().enumerate().filter(|(_,c)|c.sheet==name).map(|(i,_)|i).collect();
        let mut bar=div().flex().flex_wrap().items_center().gap(px(2.)).px(px(8.)).py(px(4.)).bg(fluent::surface()).text_color(fluent::text()).text_size(px(12.))
            .child(div().flex().items_center().gap(px(6.)).pr(px(8.)).child(fluent::icon("data_bar_vertical",16.,fluent::accent(fam))).child(div().font_weight(FontWeight::SEMIBOLD).child(tr("图表","Chart"))));
        if indices.len()>1 { let mut tabs=crate::fd::segments().mr(px(8.)); for j in indices { tabs=tabs.child(crate::fd::segment(("chart-select",j),crate::localized_format!("图表 {}","Chart {}",j+1),j==i,fam).on_click(cx.listener(move |v,_,_,cx|v.choose_chart(j,cx)))); } bar=bar.child(tabs); }
        bar=bar.child(crate::fd::subtle("chart-properties","settings",tr("属性","Properties")).on_click(cx.listener(|v,_,w,cx|v.edit_chart(w,cx))))
            .child(crate::fd::subtle("chart-refresh","arrow_sync",tr("刷新","Refresh")).on_click(cx.listener(|v,_,_,cx|v.refresh_chart(cx))))
            .child(crate::fd::subtle("chart-delete","delete",tr("删除","Delete")).on_click(cx.listener(move |v,_,_,cx| { if i<v.wb.charts.len() { v.wb.charts.remove(i); v.chart_index=None; v.changed(cx); } })))
            .child(div().flex_1())
            .child(crate::fd::icon_button("chart-close","dismiss","Close").size(px(28.)).on_click(cx.listener(|v,_,_,cx| { v.chart_index=None; cx.notify(); })));
        div().id("chart-panel").max_h(px(86.)).overflow_y_scroll().flex_none().border_t_1().border_color(fluent::divider()).child(bar).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{chart_range,chart_colors,change_date_group,change_numeric_group,replace_date_group,parse_every_n_fields,parse_datetime_fields,rebind_pivot_fields,toggle_pivot_field,time_group_error_message,DateGroupMode,Dlg,DATE_GROUP_MODES,pivot};
    use pureoffice_sheet::pivot::{PivotSpec,DateBounds,DateGrouping,DateUnit,NumericGrouping,Aggregate,PivotValue,PivotFilter};
    use serde_json::json;
    fn pivot_spec()->PivotSpec {PivotSpec {source:"Data".into(),range:(1,1,4,3),rows:vec![0],columns:vec![],values:vec![PivotValue {field:1,aggregate:Aggregate::Sum}],filters:vec![],date_group:None,numeric_group:None,target:"Pivot".into()}}
    fn pivot_data()->Vec<Vec<serde_json::Value>> {vec![vec![json!("Date"),json!("Amount"),json!("Region")],vec![json!(45292),json!(10),json!("East")],vec![json!(45323),json!(20),json!("West")],vec![json!(45658),json!(30),json!("East")]]}
    fn raw_headers(data:&[Vec<serde_json::Value>])->Vec<String> {data[0].iter().map(pivot::label).collect()}
    fn click_dialog_control(cx:&mut gpui::VisualTestContext,selector:&'static str,fallback_y:f32) {
        use gpui::{point,px,Modifiers,ScrollDelta,ScrollWheelEvent};
        let inside=|button:gpui::Bounds<gpui::Pixels>,clip:gpui::Bounds<gpui::Pixels>|button.left()>=clip.left()&&button.right()<=clip.right()&&button.top()>=clip.top()&&button.bottom()<=clip.bottom();
        for _ in 0..16 {cx.update(|window,app|window.draw(app).clear());let clip=cx.debug_bounds("sheet-dialog-body").expect("dialog body should be visible");let button=cx.debug_bounds(selector);if let Some(button)=button&&inside(button,clip){cx.simulate_click(button.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());return;}let delta_y=button.map(|button|if button.bottom()<clip.top(){160.}else if button.top()>clip.bottom(){-160.}else if button.top()<clip.top(){160.}else{-160.}).unwrap_or(fallback_y);cx.simulate_event(ScrollWheelEvent {position:point(clip.left()+clip.size.width/2.,clip.top()+clip.size.height/2.),delta:ScrollDelta::Pixels(point(px(0.),px(delta_y))),..Default::default()});}
        panic!("{selector} did not become clickable inside the dialog clip");
    }
    #[test]
    fn chart_ui_validates_ranges_and_custom_colors() {
        assert_eq!(chart_range(" $A$1 : C12 ").unwrap(),Some((1,1,12,3))); assert_eq!(chart_range("").unwrap(),None);
        for bad in ["A1:A3","A3:B1","XFE1:XFF4","A0:C3","A1:B1048577","外1:C3","A1:B2:C3"] { assert!(chart_range(bad).is_err(),"{bad}"); }
        assert_eq!(chart_colors("#123456,,ABCDEF").unwrap(),vec![Some(0x123456),None,Some(0xABCDEF)]); assert!(chart_colors("00gg00").is_err());
    }
    #[test]
    fn date_group_modes_insert_ordered_units_and_clear_to_raw_base() {
        let data=pivot_data();let headers=raw_headers(&data);let mut spec=pivot_spec();spec.rows=vec![0,2];
        let (grouped,layout)=change_date_group(&spec,&headers,&data,0,DateGroupMode::YearMonth).unwrap();
        assert_eq!(grouped.rows,vec![3,0,2]);assert_eq!(grouped.date_group.as_ref().unwrap().bounds,None);assert_eq!(layout.field_for_unit(DateUnit::Years),Some(3));assert_eq!(layout.field_for_unit(DateUnit::Months),Some(0));
        let (hierarchy,layout)=change_date_group(&grouped,&headers,&data,0,DateGroupMode::YearQuarterMonth).unwrap();assert_eq!(hierarchy.rows,vec![4,3,0,2]);assert_eq!(layout.unit_for_field(4),Some(DateUnit::Years));assert_eq!(layout.unit_for_field(3),Some(DateUnit::Quarters));
        let (cleared,layout)=change_date_group(&hierarchy,&headers,&data,0,DateGroupMode::None).unwrap();assert_eq!(cleared.rows,vec![0,2]);assert!(cleared.date_group.is_none());assert_eq!(layout.headers,headers);
        let mut unselected=pivot_spec();unselected.rows=vec![2];let (appended,_)=change_date_group(&unselected,&headers,&data,0,DateGroupMode::Year).unwrap();assert_eq!(appended.rows,vec![2,0]);
        let mut empty=pivot_spec();empty.rows.clear();empty.values.clear();let (draft,layout)=change_date_group(&empty,&headers,&data,0,DateGroupMode::YearMonth).unwrap();assert!(draft.rows.contains(&0));assert!(draft.values.is_empty());assert_eq!(layout.headers.len(),4);
        let mut fixed=pivot_spec();fixed.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years],bounds:Some(DateBounds::Days((45292,45658))),day_interval:1});let (fixed_mode,_)=change_date_group(&fixed,&headers,&data,0,DateGroupMode::YearQuarterMonth).unwrap();assert_eq!(fixed_mode.date_group.unwrap().bounds,Some(DateBounds::Days((45292,45658))));
        let mut base_change=pivot_spec();base_change.values=vec![PivotValue {field:2,aggregate:Aggregate::Count}];let (old_group,_)=change_date_group(&base_change,&headers,&data,0,DateGroupMode::YearMonth).unwrap();let (new_group,_)=change_date_group(&old_group,&headers,&data,1,DateGroupMode::Year).unwrap();assert_eq!(new_group.rows,vec![0,1]);assert_eq!(new_group.date_group.unwrap().bounds,None);
    }
    #[test]
    fn switching_from_time_to_calendar_does_not_reuse_seconds_bounds() {
        let start=pivot::datetime_serial_from_iso("2024-01-01T12:00:00").unwrap();let end=pivot::datetime_serial_from_iso("2024-01-02T12:00:00").unwrap();let data=vec![vec![json!("Date"),json!("Amount")],vec![json!(start as f64/86_400.),json!(1)],vec![json!(end as f64/86_400.),json!(2)]];let headers=raw_headers(&data);let mut spec=pivot_spec();spec.rows=vec![0];spec.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Hours],bounds:Some(DateBounds::Seconds((start,end))),day_interval:1});let before=spec.clone();assert!(change_date_group(&spec,&headers,&data,0,DateGroupMode::Day).is_err());assert_eq!(spec,before);let (raw,layout)=change_date_group(&spec,&headers,&data,0,DateGroupMode::None).unwrap();assert!(raw.date_group.is_none());assert_eq!(layout.headers,headers);assert_eq!(raw.rows,vec![0]);
    }
    #[test]
    fn quarter_month_group_mode_is_selected_for_imported_specs() {
        let mut spec=pivot_spec();spec.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Quarters,DateUnit::Months],bounds:None,day_interval:1});
        assert_eq!(DateGroupMode::from_spec(&spec),DateGroupMode::QuarterMonth);assert!(DATE_GROUP_MODES.contains(&DateGroupMode::QuarterMonth));assert_eq!(DateGroupMode::QuarterMonth.units(),Some(vec![DateUnit::Quarters,DateUnit::Months]));
    }
    #[test]
    fn date_group_mode_mappings_cover_every_engine_hierarchy() {
        let modes=DATE_GROUP_MODES.iter().copied().filter(|mode|mode.units().is_some()).collect::<Vec<_>>();assert_eq!(modes.len(),15);
        for mode in modes {let units=mode.units().unwrap();let mut spec=pivot_spec();spec.date_group=Some(DateGrouping {field:0,units:units.clone(),bounds:None,day_interval:1});assert_eq!(DateGroupMode::from_spec(&spec),mode,"{units:?}");}
        let mut every_n=pivot_spec();every_n.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:None,day_interval:7});assert_eq!(DateGroupMode::from_spec(&every_n),DateGroupMode::EveryN);assert_eq!(DateGroupMode::EveryN.units(),None);assert_eq!(DateGroupMode::EveryN.label(),"每N天 / Every N days");assert_eq!(DATE_GROUP_MODES.len(),19);assert_eq!(DATE_GROUP_MODES[16],DateGroupMode::EveryN);assert_eq!(DATE_GROUP_MODES[17],DateGroupMode::Numeric);assert_eq!(DATE_GROUP_MODES[18],DateGroupMode::DateAndTime);
        let mut time=pivot_spec();time.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Hours],bounds:Some(DateBounds::Seconds((1_704_110_400,1_704_110_401))),day_interval:1});assert_eq!(DateGroupMode::from_spec(&time),DateGroupMode::DateAndTime);assert_eq!(DateGroupMode::DateAndTime.units(),None);
        assert_eq!(DateGroupMode::Day.label(),"日（月-日）/ Day (month-day)");assert_eq!(DateGroupMode::MonthDay.units(),Some(vec![DateUnit::Months,DateUnit::Days]));assert_eq!(DateGroupMode::YearMonthDay.units(),Some(vec![DateUnit::Years,DateUnit::Months,DateUnit::Days]));assert_eq!(DateGroupMode::YearQuarterMonthDay.units(),Some(vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Months,DateUnit::Days]));
    }
    #[test]
    fn datetime_engine_errors_have_localized_ui_messages() {
        let cases=[
            ("Time grouping requires real-date serials with whole-second precision (excluding serial 60 and pure times)","日期与时间分组仅支持真实日期和整秒；不支持纯时刻、小数秒或虚构的 1900-02-29。","Date-and-time grouping requires real dates at whole-second precision; pure times, fractional seconds, and the fictitious 1900-02-29 are unsupported."),
            ("Time grouping requires at least one source date","分组范围内至少需要一个有效日期。","The grouping range must contain at least one valid date."),
            ("Time grouping requires start before end; set fixed bounds when automatic source times are equal","自动范围的起止时刻相同；请设置起点早于终点的固定范围。","Automatic bounds are equal; set fixed bounds with start before end."),
        ];
        for (message,zh,en) in cases {assert!([zh,en].contains(&time_group_error_message(message).as_str()),"unmapped time error: {message}");}
        assert_eq!(time_group_error_message("Legacy engine error"),"Legacy engine error");
    }
    #[test]
    fn every_n_ui_helper_uses_final_interval_under_budget_and_reedits() {
        let mut data=Vec::with_capacity(49_901);data.push(vec![json!("Date"),json!("Amount")]);
        for index in 0..49_900 {data.push(vec![json!(45_292+(index%7) as i64),json!(10)]);}
        let headers=raw_headers(&data);let mut spec=pivot_spec();spec.range=(1,1,49_901,2);spec.rows=vec![0];
        assert!(change_date_group(&spec,&headers,&data,0,DateGroupMode::Day).is_err(),"Calendar Days must exceed the grouping budget for 49,900×2 source cells");
        let applied_group=DateGrouping {field:0,units:vec![DateUnit::Days],bounds:None,day_interval:7};
        let (applied,layout)=replace_date_group(&spec,&headers,&data,0,Some(applied_group)).expect("the short seven-day Every-N domain should fit");
        assert_eq!(applied.date_group.as_ref().unwrap().day_interval,7);assert_eq!(layout.group_base,Some(0));
        let edited_group=DateGrouping {field:0,units:vec![DateUnit::Days],bounds:Some(DateBounds::Days((45_292,45_298))),day_interval:2};
        let (edited,layout)=replace_date_group(&applied,&headers,&data,0,Some(edited_group)).expect("an applied Every-N group should re-edit against its final interval");
        assert_eq!(edited.date_group.as_ref().unwrap().day_interval,2);assert_eq!(edited.date_group.as_ref().unwrap().bounds,Some(DateBounds::Days((45_292,45_298))));assert_eq!(layout.group_base,Some(0));
    }
    #[test]
    fn every_n_date_draft_parser_accepts_auto_and_fixed_ranges_only() {
        assert_eq!(parse_every_n_fields("","","7").unwrap(),(None,7));assert_eq!(parse_every_n_fields("2024-01-01","2024-01-03","2").unwrap(),(Some((45292,45294)),2));assert_eq!(parse_every_n_fields(" "," ","32767").unwrap(),(None,32767));
        assert!(parse_every_n_fields("2024-01-01","","7").unwrap_err().contains("同时填写"));assert!(parse_every_n_fields("","2024-01-03","7").is_err());
        for date in ["1900-02-29","2024-02-30","2024-2-29","2024-02-29 "] {assert!(parse_every_n_fields(date,"2024-03-01","7").unwrap_err().contains("YYYY-MM-DD"),"accepted {date:?}");}
        for interval in ["0","1","32768","-1","1.5","days"] {assert!(parse_every_n_fields("","",interval).unwrap_err().contains("2 到 32767"),"accepted interval {interval:?}");}
    }
    #[test]
    fn date_and_time_draft_parser_requires_both_valid_increasing_bounds() {
        assert_eq!(parse_datetime_fields("",""),Ok(None));let start=pivot::datetime_serial_from_iso("2024-02-29T00:00:00").unwrap();let end=pivot::datetime_serial_from_iso("2024-02-29T00:00:01").unwrap();assert_eq!(parse_datetime_fields("2024-02-29 00:00:00","2024-02-29T00:00:01"),Ok(Some(DateBounds::Seconds((start,end)))));
        for (start_text,end_text) in [("2024-01-01T00:00:00",""),("","2024-01-01T00:00:00"),("2024-02-30T00:00:00","2024-03-01T00:00:00"),("2024-01-01T00:00:00Z","2024-01-02T00:00:00"),("2024-01-01T00:00:00","2024-01-01T00:00:00"),("2024-01-02T00:00:00","2024-01-01T00:00:00")] {assert!(parse_datetime_fields(start_text,end_text).is_err(),"accepted {start_text:?} .. {end_text:?}");}
    }
    #[gpui::test]
    fn date_and_time_window_clicks_auto_and_confirm_consumes_latest_units(cx:&mut gpui::TestAppContext) {
        use super::super::{Dlg,SheetView};use gpui::{point,px,size,Modifiers,ScrollDelta,ScrollWheelEvent};use pureoffice_sheet::Workbook;
        cx.update(super::super::bind_keys);let mut wb=Workbook::new("Date and time UI");wb.fill(0,&[vec!["Date".into(),"Amount".into(),"Date alt".into(),"Amount alt".into()],vec!["45292".into(),"10".into(),"45293".into(),"100".into()],vec!["45293".into(),"20".into(),"45294".into(),"200".into()]]).unwrap();let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"Date and time UI".into(),window,cx));cx.simulate_resize(size(px(1500.),px(1000.)));cx.update(|window,app|window.draw(app).clear());cx.update(|window,app|view.update(app,|v,cx|{v.wb.select((1,1),(3,4));v.open_pivot(window,cx);}));cx.update(|window,app|window.draw(app).clear());
        let mode=cx.debug_bounds("pivot-group-mode-18").expect("Date and time selector should be visible");cx.simulate_click(mode.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());let baseline=view.update(cx,|v,_|(v.wb.model.to_bytes(),v.wb.pivots.clone()));view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("time grouping dialog closed")};assert_eq!(d.time_units,vec![DateUnit::Hours]);assert!(d.day_start.read(cx).text.is_empty());assert!(d.day_end.read(cx).text.is_empty());});let base=cx.debug_bounds("pivot-group-base-2").expect("second date source field should be visible");cx.simulate_click(base.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert_eq!(v.wb.model.to_bytes(),baseline.0);assert_eq!(v.wb.pivots,baseline.1);let Some(Dlg::Pivot(d))=&v.dlg else{panic!("time grouping dialog closed")};assert_eq!(d.group_base,2);assert!(d.spec.date_group.is_none());});
        let inside=|button:gpui::Bounds<gpui::Pixels>,clip:gpui::Bounds<gpui::Pixels>|button.left()>=clip.left()&&button.right()<=clip.right()&&button.top()>=clip.top()&&button.bottom()<=clip.bottom();
        for selector in ["pivot-time-bounds-auto","pivot-time-unit-4","pivot-time-unit-5"] {for _ in 0..8 {cx.update(|window,app|window.draw(app).clear());let button=cx.debug_bounds(selector).expect("time grouping control should be rendered");let clip=cx.debug_bounds("sheet-dialog-body").unwrap();if inside(button,clip){break;}cx.simulate_event(ScrollWheelEvent {position:point(clip.left()+clip.size.width/2.,clip.top()+clip.size.height/2.),delta:ScrollDelta::Pixels(point(px(0.),px(-160.))),..Default::default()});}let button=cx.debug_bounds(selector).unwrap();let clip=cx.debug_bounds("sheet-dialog-body").unwrap();assert!(inside(button,clip),"{selector} must be inside the visible dialog clip: {button:?} vs {clip:?}");cx.simulate_click(button.center(),Modifiers::default());}
        cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,cx|{assert_eq!(v.wb.model.to_bytes(),baseline.0);assert_eq!(v.wb.pivots,baseline.1);let Some(Dlg::Pivot(d))=&v.dlg else{panic!("time grouping dialog closed")};assert_eq!(d.group_base,2);assert_eq!(d.time_units,vec![DateUnit::Minutes]);assert!(d.day_start.read(cx).text.is_empty());assert!(d.day_end.read(cx).text.is_empty());assert!(d.error.is_none(),"time grouping error: {:?}",d.error);});
        let confirm=cx.debug_bounds("sheet-dialog-confirm").expect("confirm button should be visible");cx.simulate_click(confirm.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert!(v.dlg.is_none());assert_eq!(v.wb.pivots.len(),1);let group=v.wb.pivots[0].spec.date_group.as_ref().unwrap();assert_eq!(group.field,2);assert_eq!(group.units,vec![DateUnit::Minutes]);assert_eq!(group.bounds,None);assert_eq!(group.day_interval,1);assert!(v.history.undo(&mut v.wb).unwrap());assert!(v.wb.pivots.is_empty(),"time grouping create and fitted widths must be one history step");assert_eq!(v.wb.sheet_names().len(),1);});
    }
    #[gpui::test]
    fn invalid_date_and_time_draft_is_preserved_until_escape(cx:&mut gpui::TestAppContext) {
        use super::super::{Dlg,SheetView};use gpui::{point,px,size,Focusable,Modifiers,ScrollDelta,ScrollWheelEvent};use pureoffice_sheet::Workbook;
        cx.update(super::super::bind_keys);let mut wb=Workbook::new("Invalid date-time UI");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"10".into()],vec!["45293".into(),"20".into()]]).unwrap();let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"Invalid date-time UI".into(),window,cx));cx.simulate_resize(size(px(1500.),px(1000.)));cx.update(|window,app|window.draw(app).clear());cx.update(|window,app|view.update(app,|v,cx|{v.wb.select((1,1),(3,2));v.open_pivot(window,cx);}));cx.update(|window,app|window.draw(app).clear());let mode=cx.debug_bounds("pivot-group-mode-18").unwrap();cx.simulate_click(mode.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());let before=view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&mut v.dlg else{panic!("time dialog closed")};d.day_start.update(cx,|f,cx|f.set_text("not a datetime",cx));d.day_end.update(cx,|f,cx|f.set_text("2024-02-30T00:00:00",cx));(v.wb.model.to_bytes(),v.wb.pivots.clone(),d.day_start.focus_handle(cx))});
        for _ in 0..8 {cx.update(|window,app|window.draw(app).clear());let button=cx.debug_bounds("pivot-apply-time-group").unwrap();let clip=cx.debug_bounds("sheet-dialog-body").unwrap();if button.left()>=clip.left()&&button.right()<=clip.right()&&button.top()>=clip.top()&&button.bottom()<=clip.bottom(){break;}cx.simulate_event(ScrollWheelEvent {position:point(clip.left()+clip.size.width/2.,clip.top()+clip.size.height/2.),delta:ScrollDelta::Pixels(point(px(0.),px(-160.))),..Default::default()});}let apply=cx.debug_bounds("pivot-apply-time-group").unwrap();let clip=cx.debug_bounds("sheet-dialog-body").unwrap();assert!(apply.left()>=clip.left()&&apply.right()<=clip.right()&&apply.top()>=clip.top()&&apply.bottom()<=clip.bottom());cx.simulate_click(apply.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("invalid draft closed the dialog")};assert!(d.error.is_some());assert_eq!(d.day_start.read(cx).text,"not a datetime");assert_eq!(d.day_end.read(cx).text,"2024-02-30T00:00:00");assert_eq!(v.wb.model.to_bytes(),before.0);assert_eq!(v.wb.pivots,before.1);});
        cx.update(|window,app|{view.update(app,|_,_|window.focus(&before.2));});cx.simulate_keystrokes("escape");cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert!(v.dlg.is_none());assert_eq!(v.wb.model.to_bytes(),before.0);assert_eq!(v.wb.pivots,before.1);});
    }
    #[gpui::test]
    fn datetime_source_reload_is_draft_only_until_confirm(cx:&mut gpui::TestAppContext) {
        use super::super::{Dlg,SheetView};use gpui::{px,size,Focusable,Modifiers};use pureoffice_sheet::Workbook;
        cx.update(super::super::bind_keys);let mut wb=Workbook::new("Date-time source draft");wb.rename_sheet(0,"Data").unwrap();wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"10".into()],vec!["45293".into(),"20".into()]]).unwrap();wb.model.new_sheet().unwrap();wb.rename_sheet(1,"Other").unwrap();wb.fill(1,&[vec!["Date".into(),"Amount".into()],vec!["45300".into(),"30".into()],vec!["45301".into(),"40".into()]]).unwrap();let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"Date-time source draft".into(),window,cx));cx.simulate_resize(size(px(1500.),px(1000.)));cx.update(|window,app|window.draw(app).clear());cx.update(|window,app|view.update(app,|v,cx|{v.wb.model.set_selected_sheet(0).unwrap();v.wb.select((1,1),(3,2));v.open_pivot(window,cx);}));cx.update(|window,app|window.draw(app).clear());let mode=cx.debug_bounds("pivot-group-mode-18").unwrap();cx.simulate_click(mode.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());let before=view.update(cx,|v,_|v.wb.model.to_bytes());view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&mut v.dlg else{panic!("time dialog closed")};d.source.update(cx,|field,cx|field.set_text("Other",cx));d.range.update(cx,|field,cx|field.set_text("A1:B3",cx));});cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,cx|v.load_pivot_fields(cx));cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,cx|{assert_eq!(v.wb.model.to_bytes(),before);assert!(v.wb.pivots.is_empty());let Some(Dlg::Pivot(d))=&v.dlg else{panic!("source reload closed dialog")};assert_eq!(d.mode,DateGroupMode::DateAndTime);assert_eq!(d.spec.source,"Other");assert_eq!(d.source.read(cx).text,"Other");assert_eq!(d.time_units,vec![DateUnit::Hours]);assert!(d.day_start.read(cx).text.is_empty());assert!(d.day_end.read(cx).text.is_empty());assert!(d.error.is_none(),"source reload error: {:?}",d.error);});let focus=view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("time dialog closed")};d.source.focus_handle(cx)});cx.update(|window,_|window.focus(&focus));cx.simulate_keystrokes("escape");cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert!(v.dlg.is_none());assert_eq!(v.wb.model.to_bytes(),before);assert!(v.wb.pivots.is_empty());});
    }
    #[gpui::test]
    fn datetime_existing_pivot_reload_preserves_invalid_time_draft_until_confirm(cx:&mut gpui::TestAppContext) {
        use super::super::{Dlg,SheetView};use gpui::{px,size,Modifiers};use pureoffice_opc::FileKind;use pureoffice_sheet::Workbook;
        cx.update(super::super::bind_keys);let start=pivot::datetime_serial_from_iso("2024-01-01T00:00:00").unwrap();let end=pivot::datetime_serial_from_iso("2024-01-05T00:00:00").unwrap();let mut wb=Workbook::new("Existing date-time pivot");wb.rename_sheet(0,"Data").unwrap();wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"10".into()],vec!["45293".into(),"20".into()]]).unwrap();wb.model.new_sheet().unwrap();wb.rename_sheet(1,"Other").unwrap();wb.fill(1,&[vec!["Amount".into(),"Date".into()],vec!["30".into(),"45300".into()],vec!["40".into(),"45301".into()]]).unwrap();wb.create_pivot(PivotSpec {source:"Data".into(),range:(1,1,3,2),rows:vec![0],columns:vec![],values:vec![PivotValue {field:1,aggregate:Aggregate::Sum}],filters:vec![],date_group:Some(DateGrouping {field:0,units:vec![DateUnit::Hours],bounds:Some(DateBounds::Seconds((start,end))),day_interval:1}),numeric_group:None,target:String::new()}).unwrap();let bytes=wb.save(FileKind::Xlsx).unwrap();let wb=Workbook::open(&bytes,FileKind::Xlsx,"Reload existing v7 date-time pivot").unwrap();assert_eq!(wb.pivots[0].spec.date_group.as_ref().unwrap().units,vec![DateUnit::Hours]);let original=wb.pivots[0].clone();let target=original.spec.target.clone();let target_sheet=wb.sheet_names().iter().position(|name|name==&target).unwrap() as u32;let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"Existing date-time pivot".into(),window,cx));cx.simulate_resize(size(px(1500.),px(1000.)));cx.update(|window,app|window.draw(app).clear());cx.update(|window,app|view.update(app,|v,cx|{v.wb.model.set_selected_sheet(target_sheet).unwrap();v.wb.select((1,1),(1,1));v.edit_pivot(window,cx);}));cx.update(|window,app|window.draw(app).clear());assert!(!view.update(cx,|v,_|v.history.can_undo()),"opening an existing pivot must not create history");view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("existing pivot dialog closed")};assert_eq!(d.mode,DateGroupMode::DateAndTime);assert_eq!(d.time_units,vec![DateUnit::Hours]);assert_eq!(d.day_start.read(cx).text,"2024-01-01T00:00:00");assert_eq!(d.day_end.read(cx).text,"2024-01-05T00:00:00");});
        click_dialog_control(cx,"pivot-time-unit-4",-160.);click_dialog_control(cx,"pivot-time-unit-5",-160.);view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&mut v.dlg else{panic!("edit dialog closed")};assert_eq!(d.time_units,vec![DateUnit::Minutes]);d.day_start.update(cx,|f,cx|f.set_text("invalid draft bound",cx));d.day_end.update(cx,|f,cx|f.set_text("2024-01-06T00:00:00",cx));d.source.update(cx,|f,cx|f.set_text("Other",cx));d.range.update(cx,|f,cx|f.set_text("A1:B3",cx));});let before=view.update(cx,|v,_|(v.wb.model.to_bytes(),v.wb.pivots.clone(),v.history.can_undo()));assert!(!before.2);click_dialog_control(cx,"pivot-load-fields",160.);view.update(cx,|v,cx|{assert_eq!(v.wb.model.to_bytes(),before.0);assert_eq!(v.wb.pivots,before.1);assert!(!v.history.can_undo());let Some(Dlg::Pivot(d))=&v.dlg else{panic!("successful reload closed dialog")};assert_eq!(d.spec.source,"Other");assert_eq!(d.group_base,1);assert_eq!(d.raw_headers,vec!["Amount","Date"]);assert_eq!(d.time_units,vec![DateUnit::Minutes]);assert_eq!(d.day_start.read(cx).text,"invalid draft bound");assert_eq!(d.day_end.read(cx).text,"2024-01-06T00:00:00");assert!(d.error.is_none());});
        let confirm=cx.debug_bounds("sheet-dialog-confirm").expect("confirm button should be visible");cx.simulate_click(confirm.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,cx|{assert_eq!(v.wb.model.to_bytes(),before.0);assert_eq!(v.wb.pivots,before.1);assert!(!v.history.can_undo());let Some(Dlg::Pivot(d))=&v.dlg else{panic!("invalid confirm closed dialog")};assert_eq!(d.time_units,vec![DateUnit::Minutes]);assert_eq!(d.day_start.read(cx).text,"invalid draft bound");assert!(d.error.is_some());d.source.update(cx,|f,cx|f.set_text("Missing",cx));});click_dialog_control(cx,"pivot-load-fields",160.);view.update(cx,|v,cx|{assert_eq!(v.wb.model.to_bytes(),before.0);assert_eq!(v.wb.pivots,before.1);assert!(!v.history.can_undo());let Some(Dlg::Pivot(d))=&mut v.dlg else{panic!("invalid reload closed dialog")};assert_eq!(d.time_units,vec![DateUnit::Minutes]);assert_eq!(d.day_start.read(cx).text,"invalid draft bound");assert_eq!(d.day_end.read(cx).text,"2024-01-06T00:00:00");assert!(d.error.is_some());d.source.update(cx,|f,cx|f.set_text("Other",cx));d.day_start.update(cx,|f,cx|f.set_text("2024-01-08T00:00:00",cx));d.day_end.update(cx,|f,cx|f.set_text("2024-01-11T00:00:00",cx));});let new_start=pivot::datetime_serial_from_iso("2024-01-08T00:00:00").unwrap();let new_end=pivot::datetime_serial_from_iso("2024-01-11T00:00:00").unwrap();let confirm=cx.debug_bounds("sheet-dialog-confirm").unwrap();cx.simulate_click(confirm.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert!(v.dlg.is_none());assert_eq!(v.wb.pivots.len(),1);let pivot=&v.wb.pivots[0];assert_eq!(pivot.spec.source,"Other");let group=pivot.spec.date_group.as_ref().unwrap();assert_eq!(group.field,1);assert_eq!(group.units,vec![DateUnit::Minutes]);assert_eq!(group.bounds,Some(DateBounds::Seconds((new_start,new_end))));assert!(v.history.can_undo());assert!(v.history.undo(&mut v.wb).unwrap());assert_eq!(v.wb.pivots[0].spec,original.spec);assert_eq!(v.wb.pivots[0].snapshot,original.snapshot);assert!(v.history.redo(&mut v.wb).unwrap());assert_eq!(v.wb.pivots[0].spec.source,"Other");assert_eq!(v.wb.pivots[0].spec.date_group.as_ref().unwrap().units,vec![DateUnit::Minutes]);assert_eq!(v.wb.pivots[0].spec.date_group.as_ref().unwrap().bounds,Some(DateBounds::Seconds((new_start,new_end))));});
    }
    #[test]
    fn date_group_mode_split_axes_and_measure_base_are_rejected_atomically() {
        let data=pivot_data();let headers=raw_headers(&data);let mut spec=pivot_spec();spec.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Months],bounds:Some(DateBounds::Days((45292,45658))),day_interval:1});spec.rows=vec![0];spec.columns=vec![3];
        let before=spec.clone();assert!(change_date_group(&spec,&headers,&data,0,DateGroupMode::Year).unwrap_err().contains("split across Rows"));assert_eq!(spec,before);
        let mut measure=pivot_spec();measure.values=vec![PivotValue {field:0,aggregate:Aggregate::Count}];let before=measure.clone();assert!(change_date_group(&measure,&headers,&data,0,DateGroupMode::Year).unwrap_err().contains("Remove this field"));assert_eq!(measure,before);
        let mut filtered=pivot_spec();filtered.filters=vec![PivotFilter {field:0,included:None}];assert!(change_date_group(&filtered,&headers,&data,0,DateGroupMode::Month).is_err());
    }
    #[test]
    fn numeric_group_ui_helper_preserves_axes_and_rebinds_after_reload() {
        let data=vec![vec![json!("Amount"),json!("Sales"),json!("Region"),json!("Channel")],vec![json!(0.1),json!(1),json!("East"),json!("A")],vec![json!(0.2),json!(2),json!("West"),json!("B")],vec![json!(0.3),json!(3),json!("East"),json!("A")]];let headers=raw_headers(&data);let mut spec=pivot_spec();spec.range=(1,1,4,4);spec.rows=vec![0];spec.columns=vec![2];spec.filters=vec![PivotFilter {field:3,included:Some(vec![json!("A")])}];
        let group=NumericGrouping {field:0,interval:"0.1".into(),start:Some("0".into()),end:Some("0.3".into())};let (grouped,layout)=change_numeric_group(&spec,&headers,&data,group.clone()).unwrap();assert_eq!(grouped.rows,vec![0]);assert_eq!(grouped.columns,spec.columns);assert_eq!(grouped.filters,spec.filters);assert_eq!(layout.numeric_field,Some(0));assert_eq!(layout.numeric_bounds,Some(("0".into(),"0.3".into())));assert!(layout.is_group_field(0));assert_eq!(DateGroupMode::from_spec(&grouped),DateGroupMode::Numeric);assert!(DATE_GROUP_MODES.contains(&DateGroupMode::Numeric));
        let before=grouped.clone();let mut invalid=group.clone();invalid.start=Some("0.3".into());invalid.end=Some("0.1".into());assert!(change_numeric_group(&grouped,&headers,&data,invalid).is_err());assert_eq!(grouped,before);
        let (cleared,raw)=change_date_group(&grouped,&headers,&data,0,DateGroupMode::None).unwrap();assert!(cleared.numeric_group.is_none());assert_eq!(cleared.rows,vec![0]);assert_eq!(raw.numeric_field,None);
        let old_layout=pivot::logical_fields_for_spec(&data,&grouped).unwrap();let reordered=vec![vec![json!("Region"),json!("Amount"),json!("Channel"),json!("Sales")],vec![json!("East"),json!(0.1),json!("A"),json!(1)],vec![json!("West"),json!(0.2),json!("B"),json!(2)],vec![json!("East"),json!(0.3),json!("A"),json!(3)]];let (next,new_layout,base)=rebind_pivot_fields(&grouped,&headers,&old_layout,0,&reordered).unwrap();assert_eq!(base,1);assert_eq!(next.numeric_group.as_ref().unwrap().field,1);assert_eq!(next.rows,vec![1]);assert_eq!(next.columns,vec![0]);assert_eq!(next.values[0].field,3);assert_eq!(next.filters[0].field,2);assert_eq!(new_layout.numeric_field,Some(1));
    }
    #[test]
    fn reload_rebinds_every_n_interval_and_bounds_with_the_source_header() {
        let data=pivot_data();let headers=raw_headers(&data);let mut spec=pivot_spec();spec.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:Some(DateBounds::Days((45292,45658))),day_interval:7});spec.rows=vec![0];let layout=pivot::logical_fields_for_spec(&data,&spec).unwrap();let reordered=vec![vec![json!("Region"),json!("Date"),json!("Amount")],vec![json!("East"),json!(45292),json!(10)],vec![json!("West"),json!(45323),json!(20)],vec![json!("East"),json!(45658),json!(30)]];let (rebound,_,base)=rebind_pivot_fields(&spec,&headers,&layout,0,&reordered).unwrap();let group=rebound.date_group.unwrap();assert_eq!(base,1);assert_eq!(group.field,1);assert_eq!(group.units,vec![DateUnit::Days]);assert_eq!(group.bounds,Some(DateBounds::Days((45292,45658))));assert_eq!(group.day_interval,7);assert_eq!(rebound.rows,vec![1]);
    }
    #[gpui::test]
    fn numeric_pivot_window_submit_uses_latest_draft_and_escape_keeps_workbook_safe(cx:&mut gpui::TestAppContext) {
        use super::super::{Dlg,SheetView};use gpui::{px,size,Focusable,VisualTestContext};use pureoffice_sheet::Workbook;
        fn submit_source(view:&gpui::Entity<SheetView>,cx:&mut VisualTestContext){view.update(cx,|v,cx|if let Some(Dlg::Pivot(d))=&v.dlg {d.source.update(cx,|_,cx|cx.emit(super::TextFieldEvent::Submit));});cx.update(|w,a|w.draw(a).clear());}
        fn submit_numeric(view:&gpui::Entity<SheetView>,cx:&mut VisualTestContext){view.update(cx,|v,cx|if let Some(Dlg::Pivot(d))=&v.dlg {d.numeric_start.update(cx,|_,cx|cx.emit(super::TextFieldEvent::Submit));});cx.update(|w,a|w.draw(a).clear());}
        cx.update(super::super::bind_keys);let mut wb=Workbook::new("Pivot UI");wb.fill(0,&[vec!["Amount".into(),"Sales".into()],vec!["0.1".into(),"1".into()],vec!["0.3".into(),"2".into()]]).unwrap();
        let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"Pivot UI".into(),window,cx));cx.simulate_resize(size(px(1500.),px(1000.)));cx.update(|w,a|w.draw(a).clear());cx.update(|w,a|view.update(a,|v,cx|{v.wb.select((1,1),(3,2));v.open_pivot(w,cx);}));cx.update(|w,a|w.draw(a).clear());assert!(view.update(cx,|v,_|v.dlg.is_some()),"pivot dialog did not open: {:?}",view.update(cx,|v,_|v.wb.selection()));
        view.update(cx,|v,cx|if let Some(Dlg::Pivot(d))=&mut v.dlg {d.mode=DateGroupMode::Numeric;d.numeric_start.update(cx,|f,cx|f.set_text("0",cx));d.numeric_end.update(cx,|f,cx|f.set_text("0.3",cx));d.numeric_interval.update(cx,|f,cx|f.set_text("0.1",cx));});submit_source(&view,cx);
        assert_eq!(view.update(cx,|v,_|v.wb.pivots[0].spec.numeric_group.clone().unwrap()),NumericGrouping {field:0,interval:"0.1".into(),start:Some("0".into()),end:Some("0.3".into())});
        cx.update(|w,a|view.update(a,|v,cx|{v.wb.model.set_selected_sheet(0).unwrap();v.wb.select((1,1),(3,2));v.open_pivot(w,cx);}));cx.update(|w,a|w.draw(a).clear());assert!(view.update(cx,|v,_|v.dlg.is_some()),"second pivot dialog did not open");let prior=view.update(cx,|v,_|(v.wb.model.to_bytes(),v.wb.pivots.clone()));
        view.update(cx,|v,cx|if let Some(Dlg::Pivot(d))=&mut v.dlg {d.mode=DateGroupMode::Numeric;d.numeric_start.update(cx,|f,cx|f.set_text("0.3",cx));d.numeric_end.update(cx,|f,cx|f.set_text("0.1",cx));d.numeric_interval.update(cx,|f,cx|f.set_text("0.1",cx));});submit_source(&view,cx);
        view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("invalid final confirmation closed dialog")};assert!(d.error.as_deref().is_some_and(|e|e.contains("起点")||e.contains("start must be less than end")),"unexpected numeric error: {:?}",d.error);assert_eq!(d.numeric_start.read(cx).text,"0.3");assert_eq!(v.wb.model.to_bytes(),prior.0);assert_eq!(v.wb.pivots,prior.1);});
        cx.update(|w,a|view.update(a,|v,cx|if let Some(Dlg::Pivot(d))=&v.dlg {w.focus(&d.numeric_start.focus_handle(cx));}));cx.simulate_keystrokes("escape");cx.update(|w,a|w.draw(a).clear());view.update(cx,|v,_|{assert!(v.dlg.is_none());assert_eq!(v.wb.model.to_bytes(),prior.0);assert_eq!(v.wb.pivots,prior.1);});
        cx.update(|w,a|view.update(a,|v,cx|{v.wb.model.set_selected_sheet(0).unwrap();v.wb.select((1,1),(3,2));v.open_pivot(w,cx);}));cx.update(|w,a|w.draw(a).clear());assert!(view.update(cx,|v,_|v.dlg.is_some()),"third pivot dialog did not open");cx.update(|w,a|{view.update(a,|v,cx|{if let Some(Dlg::Pivot(d))=&mut v.dlg {d.mode=DateGroupMode::Numeric;d.numeric_start.update(cx,|f,cx|f.set_text("0",cx));d.numeric_end.update(cx,|f,cx|f.set_text("0.3",cx));d.numeric_interval.update(cx,|f,cx|f.set_text("0.1",cx));w.focus(&d.numeric_start.focus_handle(cx));}});});cx.update(|w,a|w.draw(a).clear());view.update(cx,|v,_|if let Some(Dlg::Pivot(d))=&mut v.dlg {let (spec,layout)=change_date_group(&d.spec,&d.raw_headers,&d.data,d.group_base,DateGroupMode::None).unwrap();d.spec=spec;d.layout=layout;d.mode=DateGroupMode::None;});cx.update(|w,a|w.draw(a).clear());
        submit_numeric(&view,cx);view.update(cx,|v,_|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("hidden-field submit closed dialog")};assert_eq!(d.mode,DateGroupMode::None);assert!(d.spec.numeric_group.is_none());});submit_source(&view,cx);assert!(view.update(cx,|v,_|v.wb.pivots.last().unwrap().spec.numeric_group.is_none()));
    }
    #[gpui::test]
    fn calendar_day_group_window_modes_error_and_escape_are_safe(cx:&mut gpui::TestAppContext) {
        use super::super::{Dlg,SheetView};use gpui::{px,size,Focusable,Modifiers,VisualTestContext};use pureoffice_sheet::Workbook;
        fn selector(mode:DateGroupMode)->&'static str {match mode {DateGroupMode::None=>"pivot-group-mode-0",DateGroupMode::Day=>"pivot-group-mode-4",DateGroupMode::MonthDay=>"pivot-group-mode-10",DateGroupMode::YearMonthDay=>"pivot-group-mode-13",DateGroupMode::YearQuarterMonthDay=>"pivot-group-mode-15",_=>panic!("unexpected mode {mode:?}")}}
        fn click_mode(cx:&mut VisualTestContext,mode:DateGroupMode){let bounds=cx.debug_bounds(selector(mode)).unwrap_or_else(||panic!("missing visible {mode:?} chip"));cx.simulate_click(bounds.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());}
        cx.update(super::super::bind_keys);let mut wb=Workbook::new("Calendar day UI");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"10".into()],vec!["45350".into(),"20".into()],vec!["45351".into(),"30".into()],vec!["45352".into(),"40".into()]]).unwrap();let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"Calendar day UI".into(),window,cx));cx.simulate_resize(size(px(1500.),px(1000.)));cx.update(|window,app|window.draw(app).clear());cx.update(|window,app|view.update(app,|v,cx|{v.wb.select((1,1),(5,2));v.open_pivot(window,cx);}));cx.update(|window,app|window.draw(app).clear());
        for mode in [DateGroupMode::Day,DateGroupMode::MonthDay,DateGroupMode::YearMonthDay,DateGroupMode::YearQuarterMonthDay] {let b=cx.debug_bounds(selector(mode)).unwrap_or_else(||panic!("missing {mode:?} chip"));assert!(b.origin.x>=px(0.)&&b.origin.y>=px(0.)&&b.origin.x+b.size.width<=px(1500.)&&b.origin.y+b.size.height<=px(1000.),"{mode:?} chip is clipped: {b:?}");}
        click_mode(cx,DateGroupMode::Day);view.update(cx,|v,_|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("day switch closed dialog")};assert_eq!(d.spec.date_group.as_ref().unwrap().units,vec![DateUnit::Days]);assert_eq!(d.mode,DateGroupMode::Day);});click_mode(cx,DateGroupMode::MonthDay);view.update(cx,|v,_|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("month-day switch closed dialog")};assert_eq!(d.spec.date_group.as_ref().unwrap().units,vec![DateUnit::Months,DateUnit::Days]);assert_eq!(d.mode,DateGroupMode::MonthDay);});click_mode(cx,DateGroupMode::YearMonthDay);view.update(cx,|v,_|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("year-month-day switch closed dialog")};assert_eq!(d.spec.date_group.as_ref().unwrap().units,vec![DateUnit::Years,DateUnit::Months,DateUnit::Days]);assert_eq!(d.mode,DateGroupMode::YearMonthDay);});click_mode(cx,DateGroupMode::YearQuarterMonthDay);view.update(cx,|v,_|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("four-level switch closed dialog")};assert_eq!(d.spec.date_group.as_ref().unwrap().units,vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Months,DateUnit::Days]);assert_eq!(d.mode,DateGroupMode::YearQuarterMonthDay);});click_mode(cx,DateGroupMode::None);
        view.update(cx,|v,cx|{v.wb.model.set_user_input(0,2,1,"60").unwrap();v.load_pivot_fields(cx);});cx.update(|window,app|window.draw(app).clear());click_mode(cx,DateGroupMode::Day);let before_cancel=view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("invalid day group closed dialog")};assert!(d.error.as_deref().is_some_and(|e|e.contains("fictitious")||e.contains("integer")),"unexpected day-group error: {:?}",d.error);assert!(d.spec.date_group.is_none());(v.wb.model.to_bytes(),v.wb.pivots.clone(),d.source.focus_handle(cx))});assert!(before_cancel.1.is_empty());cx.update(|window,_app|{window.focus(&before_cancel.2);});cx.simulate_keystrokes("escape");cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert!(v.dlg.is_none());assert_eq!(v.wb.model.to_bytes(),before_cancel.0);assert_eq!(v.wb.pivots,before_cancel.1);});
    }
    #[gpui::test]
    fn every_n_base_chip_is_draft_only_and_confirm_applies_selected_date_field(cx:&mut gpui::TestAppContext) {
        use super::super::{Dlg,SheetView};use gpui::{point,px,size,Modifiers,ScrollDelta,ScrollWheelEvent};use pureoffice_sheet::Workbook;
        cx.update(super::super::bind_keys);let mut wb=Workbook::new("Every N base draft");wb.fill(0,&[vec!["Date A".into(),"Date B".into(),"Amount".into()],vec!["45292".into(),"45292".into(),"10".into()],vec!["45294".into(),"45294".into(),"20".into()]]).unwrap();
        let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"Every N base draft".into(),window,cx));cx.simulate_resize(size(px(1500.),px(1000.)));cx.update(|window,app|window.draw(app).clear());cx.update(|window,app|view.update(app,|v,cx|{v.wb.select((1,1),(3,3));v.open_pivot(window,cx);}));cx.update(|window,app|window.draw(app).clear());
        let mode=cx.debug_bounds("pivot-group-mode-16").expect("Every N mode chip should be visible");cx.simulate_click(mode.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());
        let before=view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("Every N dialog closed")};d.day_start.update(cx,|field,cx|field.set_text("2024-01-01",cx));d.day_end.update(cx,|field,cx|field.set_text("2024-01-03",cx));d.day_interval.update(cx,|field,cx|field.set_text("2",cx));(d.spec.clone(),d.layout.headers.clone(),d.layout.group_base,d.layout.group_fields(),d.day_start.read(cx).text.clone(),d.day_end.read(cx).text.clone())});
        let mut base=cx.debug_bounds("pivot-group-base-1").expect("second date-field chip should be visible");let mut clip=cx.debug_bounds("sheet-dialog-body").expect("dialog scroll clip should be visible");let inside=|button:gpui::Bounds<gpui::Pixels>,clip:gpui::Bounds<gpui::Pixels>|button.left()>=clip.left()&&button.right()<=clip.right()&&button.top()>=clip.top()&&button.bottom()<=clip.bottom();
        if !inside(base,clip){cx.simulate_event(ScrollWheelEvent {position:point(clip.left()+clip.size.width/2.,clip.top()+clip.size.height/2.),delta:ScrollDelta::Pixels(point(px(0.),px(-120.))),..Default::default()});cx.update(|window,app|window.draw(app).clear());base=cx.debug_bounds("pivot-group-base-1").unwrap();clip=cx.debug_bounds("sheet-dialog-body").unwrap();}
        assert!(inside(base,clip),"base chip must be inside the visible scroll clip before clicking");cx.simulate_click(base.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());
        view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("base click closed dialog")};assert_eq!(d.group_base,1);assert_eq!(d.spec,before.0);assert_eq!(d.layout.headers,before.1);assert_eq!(d.layout.group_base,before.2);assert_eq!(d.layout.group_fields(),before.3);assert_eq!(d.day_start.read(cx).text,before.4);assert_eq!(d.day_end.read(cx).text,before.5);});
        let confirm=cx.debug_bounds("sheet-dialog-confirm").expect("confirm button should be visible");cx.simulate_click(confirm.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert!(v.dlg.is_none());let group=v.wb.pivots.last().unwrap().spec.date_group.as_ref().unwrap();assert_eq!(group.field,1);assert_eq!(group.day_interval,2);assert_eq!(group.bounds,Some(DateBounds::Days((45_292,45_294))));});
    }
    #[gpui::test]
    fn every_n_days_window_uses_latest_fields_and_keeps_invalid_draft_atomic(cx:&mut gpui::TestAppContext) {
        use super::super::{Dlg,SheetView};use gpui::{px,size,Focusable,Modifiers,VisualTestContext};use pureoffice_sheet::Workbook;
        fn click_every_n(cx:&mut VisualTestContext){let bounds=cx.debug_bounds("pivot-group-mode-16").expect("Every N days chip should be visible");cx.simulate_click(bounds.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());}
        fn submit_source(view:&gpui::Entity<SheetView>,cx:&mut VisualTestContext){view.update(cx,|v,cx|if let Some(Dlg::Pivot(d))=&v.dlg {d.source.update(cx,|_,cx|cx.emit(super::TextFieldEvent::Submit));});cx.update(|window,app|window.draw(app).clear());}
        cx.update(super::super::bind_keys);let mut wb=Workbook::new("Every N days UI");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"10".into()],vec!["45294".into(),"20".into()]]).unwrap();let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"Every N days UI".into(),window,cx));cx.simulate_resize(size(px(1500.),px(1000.)));cx.update(|window,app|window.draw(app).clear());cx.update(|window,app|view.update(app,|v,cx|{v.wb.select((1,1),(3,2));v.open_pivot(window,cx);}));cx.update(|window,app|window.draw(app).clear());click_every_n(cx);
        let before=view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("Every N days mode closed dialog")};assert_eq!(d.mode,DateGroupMode::EveryN);assert_eq!(d.day_interval.read(cx).text,"7");d.day_start.update(cx,|field,cx|field.set_text("2024-01-01",cx));d.day_end.update(cx,|field,cx|field.set_text("",cx));(v.wb.model.to_bytes(),v.wb.pivots.clone(),d.day_start.focus_handle(cx))});submit_source(&view,cx);
        view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("single-bound validation closed dialog")};assert!(d.error.as_deref().is_some_and(|error|error.contains("同时填写")));assert_eq!(d.day_start.read(cx).text,"2024-01-01");assert_eq!(v.wb.model.to_bytes(),before.0);assert_eq!(v.wb.pivots,before.1);});cx.update(|window,_app|window.focus(&before.2));cx.simulate_keystrokes("escape");cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert!(v.dlg.is_none());assert_eq!(v.wb.model.to_bytes(),before.0);assert_eq!(v.wb.pivots,before.1);});
        cx.update(|window,app|view.update(app,|v,cx|{v.wb.model.set_selected_sheet(0).unwrap();v.wb.select((1,1),(3,2));v.open_pivot(window,cx);}));cx.update(|window,app|window.draw(app).clear());click_every_n(cx);view.update(cx,|v,cx|if let Some(Dlg::Pivot(d))=&mut v.dlg {d.day_start.update(cx,|field,cx|field.set_text("2024-01-01",cx));d.day_end.update(cx,|field,cx|field.set_text("2024-01-03",cx));d.day_interval.update(cx,|field,cx|field.set_text("2",cx));});submit_source(&view,cx);view.update(cx,|v,_|{assert!(v.dlg.is_none(),"valid latest draft did not submit");let group=v.wb.pivots[0].spec.date_group.as_ref().unwrap();assert_eq!(group.day_interval,2);assert_eq!(group.bounds,Some(DateBounds::Days((45292,45294))));});
    }
    #[gpui::test]
    fn every_n_auto_bounds_button_clears_both_draft_fields(cx:&mut gpui::TestAppContext) {
        use super::super::{Dlg,SheetView};use gpui::{point,px,size,Modifiers,ScrollDelta,ScrollWheelEvent};use pureoffice_sheet::Workbook;
        cx.update(super::super::bind_keys);let mut wb=Workbook::new("Every N auto bounds");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"10".into()],vec!["45294".into(),"20".into()]]).unwrap();let (view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"Every N auto bounds".into(),window,cx));cx.simulate_resize(size(px(1500.),px(1000.)));cx.update(|window,app|window.draw(app).clear());cx.update(|window,app|view.update(app,|v,cx|{v.wb.select((1,1),(3,2));v.open_pivot(window,cx);}));cx.update(|window,app|window.draw(app).clear());let mode=cx.debug_bounds("pivot-group-mode-16").unwrap();cx.simulate_click(mode.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,cx|if let Some(Dlg::Pivot(d))=&mut v.dlg {d.day_start.update(cx,|field,cx|field.set_text("2024-02-01",cx));d.day_end.update(cx,|field,cx|field.set_text("2024-02-08",cx));});cx.update(|window,app|window.draw(app).clear());let initial_auto=cx.debug_bounds("pivot-day-interval-auto").unwrap();let initial_clip=cx.debug_bounds("sheet-dialog-body").unwrap();let inside=|button:gpui::Bounds<gpui::Pixels>,clip:gpui::Bounds<gpui::Pixels>|button.left()>=clip.left()&&button.right()<=clip.right()&&button.top()>=clip.top()&&button.bottom()<=clip.bottom();if !inside(initial_auto,initial_clip){let scroll_position=point(initial_clip.left()+initial_clip.size.width/2.,initial_clip.top()+initial_clip.size.height/2.);cx.simulate_event(ScrollWheelEvent {position:scroll_position,delta:ScrollDelta::Pixels(point(px(0.),px(-120.))),..Default::default()});cx.update(|window,app|window.draw(app).clear());}let auto=cx.debug_bounds("pivot-day-interval-auto").unwrap();let body=cx.debug_bounds("sheet-dialog-body").unwrap();assert!(inside(auto,body),"Every N auto-bounds control must be scrolled into the visible dialog clip before clicking: control={auto:?}, clip={body:?}");let (allowed,editing)=view.update(cx,|v,_|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("Every N dialog closed")};(d.day_interval_allowed,d.edit.is_some())});assert!(allowed);assert!(!editing);cx.simulate_click(auto.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,cx|{let Some(Dlg::Pivot(d))=&v.dlg else{panic!("automatic bounds closed dialog")};assert_eq!(d.mode,DateGroupMode::EveryN);assert!(d.day_start.read(cx).text.is_empty());assert!(d.day_end.read(cx).text.is_empty());assert!(d.error.is_none(),"automatic bounds failed: {:?}",d.error);let group=d.spec.date_group.as_ref().unwrap();assert_eq!(group.bounds,None);assert_eq!(group.day_interval,7);assert!(v.wb.pivots.is_empty());});let confirm=cx.debug_bounds("sheet-dialog-confirm").expect("pivot confirmation button should be visible");cx.simulate_click(confirm.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert!(v.dlg.is_none(),"valid automatic Every N grouping did not confirm");assert_eq!(v.wb.pivots.len(),1);let pivot=&v.wb.pivots[0];let group=pivot.spec.date_group.as_ref().unwrap();assert_eq!(group.day_interval,7);assert_eq!(group.bounds,None);let target=v.wb.sheet_names().iter().position(|name|name==&pivot.spec.target).unwrap() as u32;assert_eq!(v.wb.model.get_formatted_cell_value(target,2,1).unwrap(),"2024-01-01 – 2024-01-03");});
    }
    #[test]
    fn reload_rebinds_group_units_and_raw_selections_by_header() {
        let data=pivot_data();let old_headers=raw_headers(&data);let mut spec=pivot_spec();spec.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Months],bounds:Some(DateBounds::Days((45292,45658))),day_interval:1});spec.rows=vec![3,0];spec.filters=vec![PivotFilter {field:2,included:Some(vec![json!("East")])}];
        let old_layout=pivot::logical_fields(&data,spec.date_group.as_ref()).unwrap();
        let reordered=vec![vec![json!("Region"),json!("Date"),json!("Amount")],vec![json!("East"),json!(45292),json!(10)],vec![json!("West"),json!(45323),json!(20)],vec![json!("East"),json!(45658),json!(30)]];
        let (next,layout,base)=rebind_pivot_fields(&spec,&old_headers,&old_layout,0,&reordered).unwrap();
        assert_eq!(base,1);assert_eq!(next.date_group.as_ref().unwrap().field,1);assert_eq!(next.date_group.as_ref().unwrap().bounds,Some(DateBounds::Days((45292,45658))));assert_eq!(next.rows,vec![3,1]);assert_eq!(next.values[0].field,2);assert_eq!(next.filters[0].field,0);assert_eq!(next.filters[0].included,spec.filters[0].included);assert_eq!(layout.field_for_unit(DateUnit::Months),Some(1));assert_eq!(layout.field_for_unit(DateUnit::Years),Some(3));
    }
    #[test]
    fn reload_missing_selected_or_group_header_returns_error_without_mutation() {
        let data=pivot_data();let headers=raw_headers(&data);let mut spec=pivot_spec();spec.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years],bounds:None,day_interval:1});spec.rows=vec![0];spec.filters=vec![PivotFilter {field:2,included:None}];let layout=pivot::logical_fields(&data,spec.date_group.as_ref()).unwrap();let before=(spec.clone(),data.clone());
        let missing_region=vec![vec![json!("Date"),json!("Amount")],vec![json!(45292),json!(10)],vec![json!(45323),json!(20)],vec![json!(45658),json!(30)]];
        assert!(rebind_pivot_fields(&spec,&headers,&layout,0,&missing_region).unwrap_err().contains("Region"));assert_eq!((spec.clone(),data.clone()),before);
        let missing_date=vec![vec![json!("Amount"),json!("Region")],vec![json!(10),json!("East")],vec![json!(20),json!("West")],vec![json!(30),json!("East")]];
        assert!(rebind_pivot_fields(&spec,&headers,&layout,0,&missing_date).unwrap_err().contains("Date"));assert_eq!((spec.clone(),data.clone()),before);
        let raw_layout=pivot::logical_fields(&data,None).unwrap();let no_group=pivot_spec();let (rebound,_,base)=rebind_pivot_fields(&no_group,&headers,&raw_layout,2,&missing_region).unwrap();assert_eq!(base,0);assert_eq!(rebound.rows,no_group.rows);assert_eq!(rebound.values,no_group.values);
        let mut selected_missing=no_group.clone();selected_missing.filters=vec![PivotFilter {field:2,included:None}];assert!(rebind_pivot_fields(&selected_missing,&headers,&raw_layout,2,&missing_region).unwrap_err().contains("Region"));assert_eq!(selected_missing.filters[0].field,2);
    }
    #[test]
    fn group_fields_are_guarded_from_values_and_filters_but_raw_pivot_toggles_remain() {
        let data=pivot_data();let headers=raw_headers(&data);let grouped=pivot::logical_fields(&data,Some(&DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Months],bounds:None,day_interval:1})).unwrap();let mut spec=pivot_spec();let before=spec.clone();
        assert!(toggle_pivot_field(&mut spec,3,2,&grouped).is_err());assert_eq!(spec,before);assert!(toggle_pivot_field(&mut spec,0,3,&grouped).is_err());assert!(toggle_pivot_field(&mut spec,3,3,&grouped).is_err());assert_eq!(spec,before);
        let raw=pivot::logical_fields(&data,None).unwrap();toggle_pivot_field(&mut spec,2,1,&raw).unwrap();assert_eq!(spec.columns,vec![2]);toggle_pivot_field(&mut spec,2,3,&raw).unwrap();assert!(spec.columns.is_empty());assert_eq!(spec.filters[0].field,2);assert_eq!(spec.rows,vec![0]);assert_eq!(raw.headers,headers);
    }
    #[gpui::test]
    fn pivot_modal_wheel_containment_is_window_scoped_for_seven_unit_pivots(cx:&mut gpui::TestAppContext) {
        use super::super::SheetView;use gpui::{point,px,size,Modifiers,ScrollDelta,ScrollWheelEvent};use pureoffice_sheet::{pivot::{DateGrouping,DateUnit,PivotSpec,PivotValue,Aggregate},Workbook};
        cx.update(super::super::bind_keys);
        for (width,height,cancel) in [(640.,480.,true),(640.,480.,false),(1500.,1000.,true),(1500.,1000.,false)] {
            let mut wb=Workbook::new("Seven-unit modal wheel");let mut headers=(0..40).map(|i|format!("Field {i}")).collect::<Vec<_>>();headers[0]="Date".into();headers[1]="Amount".into();let mut rows=vec![headers];rows.extend((0..12).map(|r|(0..40).map(|c|match c {0=>(45292+r).to_string(),1=>"1".into(),_=>format!("r{r}c{c}")}).collect()));wb.fill(0,&rows).unwrap();let source=wb.sheet_name(0).unwrap();wb.create_pivot(PivotSpec {source,range:(1,1,13,40),rows:vec![0],columns:vec![],values:vec![PivotValue {field:1,aggregate:Aggregate::Sum}],filters:vec![],date_group:Some(DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Months,DateUnit::Days,DateUnit::Hours,DateUnit::Minutes,DateUnit::Seconds],bounds:None,day_interval:1}),numeric_group:None,target:String::new()}).unwrap();let target=wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap() as u32;let(view,cx)=cx.add_window_view(|window,cx|SheetView::build(wb,None,"Seven-unit modal wheel".into(),window,cx));cx.simulate_resize(size(px(width),px(height)));cx.update(|window,app|window.draw(app).clear());cx.update(|_window,app|view.update(app,|v,_cx|{v.wb.model.set_selected_sheet(target).unwrap();v.wb.select((1,1),(1,1));}));cx.update(|window,app|window.draw(app).clear());let wheel=|cx:&mut gpui::VisualTestContext,p,delta:f32|{cx.simulate_event(ScrollWheelEvent {position:p,delta:ScrollDelta::Pixels(point(px(0.),px(delta))),..Default::default()});cx.update(|window,app|window.draw(app).clear());};let grid=cx.debug_bounds("sheet-grid").expect("background grid bounds");assert!(grid.left()>=px(0.)&&grid.top()>=px(0.)&&grid.right()<=px(width)&&grid.bottom()<=px(height));for _ in 0..4 {wheel(cx,grid.center(),-120.);if view.update(cx,|v,_|v.wb.model.get_selected_view().top_row)>=7 {break;}}let baseline_row=view.update(cx,|v,_|v.wb.model.get_selected_view().top_row);assert!(baseline_row>1,"background must start below row 1 so upward leakage is observable");let edit=cx.debug_bounds("pivot-edit").expect("existing pivot Edit control");assert!(edit.left()>=px(0.)&&edit.top()>=px(0.)&&edit.right()<=px(width)&&edit.bottom()<=px(height));let (baseline_bytes,baseline_pivots,baseline_undo)=view.update(cx,|v,_|(v.wb.model.to_bytes(),v.wb.pivots.clone(),v.history.can_undo()));cx.simulate_click(edit.center(),Modifiers::default());cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert_eq!(v.wb.model.to_bytes(),baseline_bytes);assert_eq!(v.wb.pivots,baseline_pivots);assert_eq!(v.history.can_undo(),baseline_undo);assert_eq!(v.wb.model.get_selected_view().top_row,baseline_row);assert!(matches!(v.dlg,Some(Dlg::Pivot(ref d)) if d.mode==DateGroupMode::DateAndTime));assert_eq!(v.wb.pivots[0].spec.date_group.as_ref().unwrap().units.len(),7);});
            let card=cx.debug_bounds("sheet-dialog-card").expect("dialog card bounds");let body=cx.debug_bounds("sheet-dialog-body").expect("dialog body clip bounds");let title=cx.debug_bounds("sheet-dialog-title").expect("dialog title bounds");let footer=cx.debug_bounds("sheet-dialog-footer").expect("dialog footer bounds");assert!(card.left()>=px(0.)&&card.top()>=px(0.)&&card.right()<=px(width)&&card.bottom()<=px(height));assert!(body.left()>=card.left()&&body.right()<=card.right()&&body.top()>=card.top()&&body.bottom()<=footer.top());assert!(title.left()>=card.left()&&title.right()<=card.right()&&title.top()>=card.top()&&title.bottom()<=card.bottom());assert!(footer.left()>=card.left()&&footer.right()<=card.right()&&footer.top()>=card.top()&&footer.bottom()<=card.bottom());let marker=cx.debug_bounds("sheet-dialog-content-marker").expect("long field row marker");assert!(marker.bottom()>body.bottom(),"field marker must start beyond the body clip to prove overflow");let unit=cx.debug_bounds("pivot-time-unit-6").expect("seconds checkbox");
            wheel(cx,body.center(),-120.);let moved=cx.debug_bounds("sheet-dialog-content-marker").unwrap();assert!(moved.top()<marker.top(),"DateAndTime content marker did not move: {marker:?} -> {moved:?}");assert_eq!(view.update(cx,|v,_|v.wb.model.get_selected_view().top_row),baseline_row);
            let scrolled_marker=cx.debug_bounds("sheet-dialog-content-marker").unwrap();let right=(card.right()+px(width))/2.;assert!(right>card.right()&&right<px(width));wheel(cx,point(right,card.top()+card.size.height/2.),-120.);assert_eq!(view.update(cx,|v,_|v.wb.model.get_selected_view().top_row),baseline_row,"outside-card scrim wheel reached the sheet");assert_eq!(cx.debug_bounds("sheet-dialog-content-marker").unwrap(),scrolled_marker,"scrim wheel moved dialog content");
            for p in [title.center(),footer.center()] {let before=cx.debug_bounds("sheet-dialog-content-marker").unwrap();wheel(cx,p,-120.);assert_eq!(view.update(cx,|v,_|v.wb.model.get_selected_view().top_row),baseline_row);assert_eq!(cx.debug_bounds("sheet-dialog-content-marker").unwrap(),before,"title/footer wheel moved dialog content");}
            for _ in 0..24 {wheel(cx,body.center(),-800.);}let bottom=cx.debug_bounds("sheet-dialog-content-marker").unwrap();assert_eq!(view.update(cx,|v,_|v.wb.model.get_selected_view().top_row),baseline_row);wheel(cx,body.center(),-800.);assert_eq!(cx.debug_bounds("sheet-dialog-content-marker").unwrap(),bottom,"body bottom should clamp its offset");assert_eq!(view.update(cx,|v,_|v.wb.model.get_selected_view().top_row),baseline_row);
            for _ in 0..24 {wheel(cx,body.center(),800.);}let top=cx.debug_bounds("pivot-time-unit-6").unwrap();assert_eq!(top,unit,"body top should restore the DateAndTime control marker");wheel(cx,body.center(),800.);assert_eq!(cx.debug_bounds("pivot-time-unit-6").unwrap(),top);assert_eq!(view.update(cx,|v,_|v.wb.model.get_selected_view().top_row),baseline_row);
            assert_eq!(view.update(cx,|v,_|(v.wb.model.to_bytes(),v.wb.pivots.clone(),v.history.can_undo())),(baseline_bytes.clone(),baseline_pivots.clone(),baseline_undo));if cancel {let b=cx.debug_bounds("sheet-dialog-cancel").unwrap();assert!(b.left()>=card.left()&&b.right()<=card.right()&&b.top()>=footer.top()&&b.bottom()<=footer.bottom());cx.simulate_click(b.center(),Modifiers::default());}else{cx.simulate_keystrokes("escape");}cx.update(|window,app|window.draw(app).clear());view.update(cx,|v,_|{assert!(v.dlg.is_none());assert_eq!(v.wb.model.get_selected_view().top_row,baseline_row);assert_eq!(v.wb.model.to_bytes(),baseline_bytes);assert_eq!(v.wb.pivots,baseline_pivots);assert_eq!(v.history.can_undo(),baseline_undo);});let grid=cx.debug_bounds("sheet-grid").unwrap();wheel(cx,grid.center(),-120.);assert_ne!(view.update(cx,|v,_|v.wb.model.get_selected_view().top_row),baseline_row,"ordinary background wheel should work after close");
        }
    }
}
