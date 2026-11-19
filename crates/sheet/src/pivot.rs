//! Refreshable tabular pivots with multiple axes, measures and native OOXML caches.
use crate::{Workbook, UserModel, Error, calc, column_name};
use pureoffice_opc::{Package, Rel, REL, next_rel_id, xml::{self, esc}};
use num_bigint::{BigInt, Sign};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const MANIFEST: &str = "xl/pureoffice/pivots.json";
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
#[path="pivot_foreign.rs"]
mod foreign;
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Aggregate { Sum, Count, Average, Min, Max }
impl Aggregate {
    pub fn name(self) -> &'static str { match self { Self::Sum => "sum", Self::Count => "count", Self::Average => "average", Self::Min => "min", Self::Max => "max" } }
    pub fn of(s: &str) -> Option<Self> { Some(match s { "sum" => Self::Sum, "count" => Self::Count, "average" => Self::Average, "min" => Self::Min, "max" => Self::Max, _ => return None }) }
}
#[derive(Clone, Debug, PartialEq)]
pub struct PivotSpec { pub source:String,pub range:(i32,i32,i32,i32),pub rows:Vec<usize>,pub columns:Vec<usize>,pub values:Vec<PivotValue>,pub filters:Vec<PivotFilter>,pub date_group:Option<DateGrouping>,pub numeric_group:Option<NumericGrouping>,pub manual_groups:Vec<ManualGrouping>,pub target:String }
#[derive(Clone, Debug, PartialEq)]
pub struct PivotValue { pub field:usize,pub aggregate:Aggregate }
#[derive(Clone, Debug, PartialEq)]
pub struct PivotFilter { pub field:usize,pub included:Option<Vec<Value>> }
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DateUnit { Years, Quarters, Months, Days, Hours, Minutes, Seconds }
impl DateUnit {
    fn ooxml(self)->&'static str { match self {Self::Years=>"years",Self::Quarters=>"quarters",Self::Months=>"months",Self::Days=>"days",Self::Hours=>"hours",Self::Minutes=>"minutes",Self::Seconds=>"seconds"} }
    pub fn label(self)->&'static str { match self {Self::Years=>"Year",Self::Quarters=>"Quarter",Self::Months=>"Month",Self::Days=>"Day",Self::Hours=>"Hour",Self::Minutes=>"Minute",Self::Seconds=>"Second"} }
    fn rank(self)->u8 { match self {Self::Years=>0,Self::Quarters=>1,Self::Months=>2,Self::Days=>3,Self::Hours=>4,Self::Minutes=>5,Self::Seconds=>6} }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateBounds { Days((i32,i32)), Seconds((i64,i64)) }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateGrouping { pub field:usize,pub units:Vec<DateUnit>,pub bounds:Option<DateBounds>,pub day_interval:u16 }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NumericGrouping { pub field:usize,pub interval:String,pub start:Option<String>,pub end:Option<String> }
#[derive(Clone, Debug, PartialEq)]
pub struct ManualGrouping { pub field:usize,pub groups:Vec<ManualGroup> }
#[derive(Clone, Debug, PartialEq)]
pub struct ManualGroup { pub name:String,pub members:Vec<Value> }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct LogicalFields { pub headers:Vec<String>,pub raw_width:usize,pub group_base:Option<usize>,pub unit_fields:BTreeMap<DateUnit,usize>,pub numeric_field:Option<usize>,pub numeric_bounds:Option<(String,String)>,pub manual_fields:BTreeMap<usize,usize> }
impl LogicalFields {
    pub fn field_for_unit(&self,unit:DateUnit)->Option<usize> { self.unit_fields.get(&unit).copied() }
    pub fn unit_for_field(&self,field:usize)->Option<DateUnit> { self.unit_fields.iter().find_map(|(unit,index)|(*index==field).then_some(*unit)) }
    pub fn manual_field_for_base(&self,base:usize)->Option<usize> { self.manual_fields.get(&base).copied() }
    pub fn manual_base_for_field(&self,field:usize)->Option<usize> { self.manual_fields.iter().find_map(|(base,generated)|(*generated==field).then_some(*base)) }
    pub fn is_group_field(&self,field:usize)->bool { self.unit_for_field(field).is_some()||self.numeric_field==Some(field)||self.manual_fields.values().any(|generated|*generated==field) }
    pub fn group_fields(&self)->BTreeSet<usize> { self.unit_fields.values().copied().chain(self.numeric_field).chain(self.manual_fields.values().copied()).collect() }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Pivot { pub part: String, pub spec: PivotSpec, pub snapshot: Vec<Vec<Value>>, pub foreign:Option<Foreign>, pub auto_fit_widths:PivotAutoFitWidths }
#[derive(Clone,Debug,Default,PartialEq)]
pub struct PivotAutoFitWidths(BTreeMap<i32,f64>);
impl PivotAutoFitWidths {
    pub fn get(&self,column:i32)->Option<f64> { self.0.get(&column).copied() }
    pub fn insert(&mut self,column:i32,width_px:f64) { self.0.insert(column,width_px); }
    pub fn remove(&mut self,column:i32) { self.0.remove(&column); }
    pub fn retain(&mut self,mut keep:impl FnMut(i32,f64)->bool) { self.0.retain(|column,width|keep(*column,*width)); }
    pub fn iter(&self)->impl Iterator<Item=(i32,f64)>+'_ { self.0.iter().map(|(column,width)|(*column,*width)) }
}
#[derive(Clone,Debug,PartialEq)]
pub struct Foreign {
    pub origin:(i32,i32),pub extent:(usize,usize),pub name:String,pub total_caption:String,pub captions:Vec<String>,pub field_captions:Vec<Option<String>>,
    pub row_grand:bool,pub col_grand:bool,pub excluded:Vec<(usize,Vec<Value>)>,pub formats:Vec<u32>,pub data_formats:Vec<Option<u32>>,
    pub warnings:Vec<String>,pub dirty:bool,
}
#[derive(Default)]
struct Acc { sum: f64, count: usize, numbers: usize, min: f64, max: f64,mean:f64 }
impl Acc {
    fn add(&mut self, v: &Value) {
        if !v.is_null() && v.as_str() != Some("") { self.count += 1; }
        if let Some(n) = v.as_f64().filter(|n| n.is_finite()) {
            if self.numbers == 0 { self.min = n; self.max = n; }
            self.numbers += 1; self.sum += n; self.min = self.min.min(n); self.max = self.max.max(n);
            self.mean=self.mean*((self.numbers-1) as f64/self.numbers as f64)+n/self.numbers as f64;
        }
    }
    fn value(&self, a: Aggregate) -> Value { match a {
        Aggregate::Count => json!(self.count), Aggregate::Sum => json!(self.sum),
        _ if self.numbers == 0 => Value::Null,
        Aggregate::Average => json!(if self.sum.is_finite() {self.sum/self.numbers as f64} else {self.mean}), Aggregate::Min => json!(self.min), Aggregate::Max => json!(self.max),
    } }
}
fn fail(s: &str) -> Error { Error::Corrupt(s.into()) }
#[derive(Clone,Debug,PartialEq,Eq)]
struct ExactDecimal { coefficient:BigInt,scale:u32 }
impl ExactDecimal {
    fn parse(input:&str)->Result<Self,Error> {
        let text=input.trim();if text.is_empty()||text.len()>128{return Err(fail("Numeric grouping accepts decimal values up to 128 characters"));}
        let exp_at=text.find(['e','E']);let (mantissa,exponent)=if let Some(at)=exp_at {if text[at+1..].chars().any(|c|c=='e'||c=='E'){return Err(fail("Invalid decimal exponent"));}(&text[..at],text[at+1..].parse::<i32>().map_err(|_|fail("Invalid decimal exponent"))?)}else{(text,0)};
        if !(-18..=100).contains(&exponent){return Err(fail("Numeric grouping supports decimal exponents from -18 to 100"));}
        let (negative,mantissa)=if let Some(s)=mantissa.strip_prefix('-'){(true,s)}else if let Some(s)=mantissa.strip_prefix('+'){(false,s)}else{(false,mantissa)};
        let (whole,fraction)=mantissa.split_once('.').unwrap_or((mantissa,""));
        if whole.is_empty()&&fraction.is_empty()||!whole.bytes().all(|b|b.is_ascii_digit())||!fraction.bytes().all(|b|b.is_ascii_digit())||whole.len()+fraction.len()>128{return Err(fail("Numeric grouping requires a plain decimal number"));}
        let digits=format!("{whole}{fraction}");let mut coefficient=digits.parse::<BigInt>().map_err(|_|fail("Invalid decimal value"))?;
        let scale_i=fraction.len() as i32-exponent;
        let scale=if scale_i<0 {coefficient*=BigInt::from(10u8).pow((-scale_i) as u32);0}else if scale_i>18{return Err(fail("Numeric grouping supports at most 18 decimal places"));}else{scale_i as u32};
        if negative&&coefficient!=BigInt::from(0u8){coefficient = -coefficient;}
        let mut value=Self {coefficient,scale};value.normalize();Ok(value)
    }
    fn from_value(value:&Value)->Result<Self,Error> { if !value.is_number(){return Err(fail("Numeric grouping requires numeric cells only; blanks, booleans and text are not supported"));}Self::parse(&value.to_string()) }
    fn normalize(&mut self) {let ten=BigInt::from(10u8);while self.scale>0&&&self.coefficient%&ten==BigInt::from(0u8){self.coefficient/=&ten;self.scale-=1;}}
    fn scaled(&self,scale:u32)->BigInt {&self.coefficient*BigInt::from(10u8).pow(scale-self.scale)}
    fn compare(&self,other:&Self)->std::cmp::Ordering {let scale=self.scale.max(other.scale);self.scaled(scale).cmp(&other.scaled(scale))}
    fn at_scale(coefficient:BigInt,scale:u32)->Self {let mut value=Self {coefficient,scale};value.normalize();value}
    fn text(&self)->String {
        let negative=self.coefficient.sign()==Sign::Minus;let digits=(if negative {-self.coefficient.clone()}else{self.coefficient.clone()}).to_string();
        let number=if self.scale==0{digits}else if digits.len()<=self.scale as usize{format!("0.{}{}","0".repeat(self.scale as usize-digits.len()),digits)}else{let at=digits.len()-self.scale as usize;format!("{}.{}",&digits[..at],&digits[at..])};
        if negative{format!("-{number}")}else{number}
    }
}
fn canonical_decimal(input:&str)->Result<String,Error> {Ok(ExactDecimal::parse(input)?.text())}
fn ooxml_double(value:&ExactDecimal)->Result<f64,Error> {
    let number=value.text().parse::<f64>().map_err(|_|fail("Numeric grouping boundary is not representable as an OOXML double"))?;
    if !number.is_finite()||ExactDecimal::parse(&number.to_string())?!=*value{return Err(fail("Numeric grouping boundary cannot round-trip through an OOXML double"));}Ok(number)
}
fn normalize_numeric_group(group:&mut NumericGrouping)->Result<(),Error> {
    group.interval=canonical_decimal(&group.interval)?;
    for bound in [&mut group.start,&mut group.end] {if let Some(value)=bound.as_ref() {if value.trim().is_empty(){*bound=None;}else{*bound=Some(canonical_decimal(value)?);}}}
    Ok(())
}
const MAX_PIVOT_BUDGET:usize=100_000;
fn xml_char_is_valid(c:char)->bool { matches!(c,'\u{9}'|'\u{a}'|'\u{d}')||('\u{20}'..='\u{d7ff}').contains(&c)||('\u{e000}'..='\u{fffd}').contains(&c)||('\u{10000}'..='\u{10ffff}').contains(&c) }
fn manual_scalar(value:&Value)->bool {value.is_null()||value.is_boolean()||value.as_str().is_some()||value.as_f64().is_some_and(f64::is_finite)}
fn preflight_manual_shape(group:&ManualGrouping)->Result<(usize,usize),Error> {
    if group.groups.is_empty(){return Err(fail("Manual grouping requires at least one named group"));}
    let mut count=0usize;
    for item in &group.groups {
        if item.name.is_empty()||item.name.trim()!=item.name||!item.name.chars().all(xml_char_is_valid){return Err(fail("Manual group names must be nonempty, trimmed, and valid XML text"));}
        if item.members.is_empty(){return Err(fail("Manual groups must contain at least one member"));}
        count=count.checked_add(item.members.len()).ok_or_else(||fail("Manual grouping exceeds 100000-item budget"))?;
        if count>MAX_PIVOT_BUDGET{return Err(fail("Manual grouping exceeds 100000-item budget"));}
        for value in &item.members {
            if !manual_scalar(value)||value.as_str().is_some_and(|text|!text.chars().all(xml_char_is_valid)){return Err(fail("Manual group members must be finite numbers, strings, booleans, or blanks with valid XML text"));}
        }
    }
    Ok((group.groups.len(),count))
}
fn normalize_spec(spec:&mut PivotSpec)->Result<(),Error> {
    if (spec.date_group.is_some()&&spec.numeric_group.is_some())||((spec.date_group.is_some()||spec.numeric_group.is_some())&&!spec.manual_groups.is_empty()){return Err(fail("Date, numeric, and manual grouping are mutually exclusive"));}
    if let Some(group)=&mut spec.numeric_group{normalize_numeric_group(group)?;}
    for group in &spec.manual_groups{preflight_manual_shape(group)?;}
    Ok(())
}
fn budget_add(total:usize,amount:usize)->Result<usize,Error> {let next=total.checked_add(amount).ok_or_else(||fail("Manual grouping exceeds 100000-item budget"))?;if next>MAX_PIVOT_BUDGET{return Err(fail("Manual grouping exceeds 100000-cell/group/member/domain/map budget"));}Ok(next)}
fn prepare_manual_group(data:&[Vec<Value>],manual:&ManualGrouping,filters:&[PivotFilter],parent_domain:Option<&[Value]>,cost:&mut usize)->Result<PreparedManualGroup,Error> {
    let (group_count,member_count)=preflight_manual_shape(manual)?;let raw_width=data[0].len();if manual.field>=raw_width{return Err(fail("Manual grouping base field is out of range"));}
    *cost=budget_add(*cost,group_count)?;*cost=budget_add(*cost,member_count)?;
    let group_title=format!("{} (Group)",data[0][manual.field].as_str().unwrap());if data[0].iter().any(|header|label(header)==group_title){return Err(fail("Generated manual-group field name collides with a source header"));}
    *cost=budget_add(*cost,group_count)?;let mut names=BTreeSet::new();for group in &manual.groups {if !names.insert(group.name.as_str()){return Err(fail("Manual group names must be unique"));}}
    let mut member_groups=BTreeMap::new();
    for (index,group) in manual.groups.iter().enumerate(){for member in &group.members {let member_key=key(member);if member_groups.contains_key(&member_key){return Err(fail("A manual-group member can appear only once across all groups"));}*cost=budget_add(*cost,1)?;member_groups.insert(member_key,index);}}
    let mut cache_items=BTreeMap::new();
    let mut add_cache_value=|value:&Value|->Result<(),Error>{
        if !manual_scalar(value)||value.as_str().is_some_and(|text|!text.chars().all(xml_char_is_valid)){return Err(fail("Manual grouping cache items must be finite scalar values with valid XML text"));}
        let value_key=key(value);if let std::collections::btree_map::Entry::Vacant(entry)=cache_items.entry(value_key){*cost=budget_add(*cost,1)?;entry.insert(value.clone());}Ok(())
    };
    for row in data.iter().skip(1){add_cache_value(&row[manual.field])?;}
    for filter in filters.iter().filter(|filter|filter.field==manual.field){for value in filter.included.iter().flatten(){add_cache_value(value)?;}}
    if let Some(parent_domain)=parent_domain{for value in parent_domain{add_cache_value(value)?;}}
    for group in &manual.groups{for value in &group.members{add_cache_value(value)?;}}
    drop(add_cache_value);
    if cache_items.iter().any(|(value_key,value)|!member_groups.contains_key(value_key)&&names.contains(manual_display_label(value).as_str())){return Err(fail("A manual group name matches an ungrouped item label; rename the group to avoid ambiguity"));}
    let ungrouped_count=cache_items.iter().filter(|(value_key,_)|!member_groups.contains_key(*value_key)).count();let domain_count=group_count.checked_add(ungrouped_count).ok_or_else(||fail("Manual grouping exceeds 100000-item budget"))?;
    *cost=budget_add(*cost,domain_count.checked_mul(2).ok_or_else(||fail("Manual grouping exceeds 100000-item budget"))?)?;*cost=budget_add(*cost,cache_items.len())?;
    let mut domain=Vec::with_capacity(domain_count);let mut domain_positions=BTreeMap::new();
    for group in &manual.groups {let value=Value::String(group.name.clone());let value_key=key(&value);let index=domain.len();domain.push(value);domain_positions.insert(value_key,index);}
    for (value_key,value) in &cache_items {if !member_groups.contains_key(value_key){let index=domain.len();domain.push(value.clone());domain_positions.insert(value_key.clone(),index);}}
    let mut cache_positions=BTreeMap::new();
    for value_key in cache_items.keys() {let index=if let Some(group)=member_groups.get(value_key){*group}else{*domain_positions.get(value_key).ok_or_else(||fail("Manual grouping cache item has no discrete domain mapping"))?};cache_positions.insert(value_key.clone(),index);}
    Ok(PreparedManualGroup {field:manual.field,logical_field:raw_width,member_groups,domain,domain_positions,cache_positions})
}
pub fn label(v: &Value) -> String { match v { Value::Null => "(空白)".into(), Value::String(s) if s.is_empty() => "(空白)".into(), Value::String(s) => s.clone(), _ => v.to_string() } }
fn manual_display_label(v:&Value)->String {if let Some(number)=v.as_f64(){crate::calc::number_format::format_number(number,"General",crate::LOCALE).text}else if let Some(boolean)=v.as_bool(){if boolean{"TRUE".into()}else{"FALSE".into()}}else{label(v)}}
fn typed_item_xml(value:&Value)->String {match value {Value::Null=>"<m/>".into(),Value::String(value) if value.is_empty()=>"<m/>".into(),Value::String(value)=>format!("<s v=\"{}\"/>",esc(value)),Value::Bool(value)=>format!("<b v=\"{}\"/>",u8::from(*value)),_=>format!("<n v=\"{value}\"/>")}}
fn key(v: &Value) -> String {
    if v.is_null() || v.as_str()==Some("") { return "null".into(); }
    if let Some(n)=v.as_f64() { let bits=(if n==0. {0.} else {n}).to_bits(); let ordered=if bits>>63==1 { !bits } else { bits^(1<<63) }; return format!("n:{ordered:016x}"); }
    v.to_string()
}
fn accepts(row:&[Value],s:&PivotSpec) -> bool { s.filters.iter().all(|f|f.included.as_ref().is_none_or(|values|values.iter().any(|v|key(v)==key(&row[f.field])))) }
pub fn value_key(value:&Value)->String {key(value)}
pub fn filter_values(data:&[Vec<Value>],field:usize) -> Vec<Value> { data.iter().skip(1).filter_map(|r|r.get(field)).map(|v|(key(v),v.clone())).collect::<BTreeMap<_,_>>().into_values().collect() }
pub fn same_value(a:&Value,b:&Value) -> bool { key(a)==key(b) }
fn header_rows(s:&PivotSpec) -> usize { (s.columns.len()+usize::from(s.values.len()>1)).max(1) }
fn filter_rows(s:&PivotSpec) -> usize { if s.filters.is_empty() {0} else {s.filters.len()+1} }
fn extent(p:&Pivot)->Result<(usize,usize),Error> {if let Some(f)=&p.foreign {Ok(f.extent)}else{let table=summarize(&p.snapshot,&p.spec)?;Ok((table.len(),table[0].len()))}}
fn bounds(p:&Pivot)->Range {let origin=p.foreign.as_ref().map_or((1,1),|f|f.origin);let size=extent(p).unwrap_or((1048576,16384));(origin.0,origin.1,origin.0+size.0 as i32-1,origin.1+size.1 as i32-1)}
type Range=(i32,i32,i32,i32);
fn intersects(a:Range,b:Range)->bool {a.0<=b.2&&b.0<=a.2&&a.1<=b.3&&b.1<=a.3}
fn depends(a:&Pivot,b:&Pivot)->bool {a.spec.source==b.spec.target&&intersects(a.spec.range,bounds(b))}
fn guard(wb:&Workbook,index:usize,p:&Pivot,table:&[Vec<Value>])->Result<(),Error> {
    let origin=p.foreign.as_ref().map_or((1,1),|f|f.origin);let area=(origin.0,origin.1,origin.0+table.len() as i32-1,origin.1+table[0].len() as i32-1);
    if p.spec.source==p.spec.target&&intersects(area,p.spec.range) {return Err(fail("Pivot output would overwrite its source range"));}
    if wb.pivots.iter().enumerate().any(|(i,other)|i!=index&&other.spec.target==p.spec.target&&intersects(area,bounds(other))) {return Err(fail("Pivot output would overwrite another pivot"));}
    if let crate::Source::Ooxml(pkg)=&wb.source&&foreign::locations(pkg).iter().any(|(sheet,part,r)|sheet==&p.spec.target&&part!=&p.part&&intersects(area,*r)) {return Err(fail("Pivot output would overwrite a preserved pivot"));}
    Ok(())
}
fn caption(data:&[Vec<Value>],v:&PivotValue) -> String { format!("{}: {}",v.aggregate.name(),label(&data[0][v.field])) }

pub fn source_data(wb:&Workbook,source:&str,range:(i32,i32,i32,i32)) -> Result<Vec<Vec<Value>>,Error> {
    let sheet = wb.sheet_names().iter().position(|n| n == source).ok_or_else(|| fail("Source sheet is missing"))? as u32;
    let (r1, c1, r2, c2) = range;
    if r1 < 1 || c1 < 1 || r2 <= r1 || c2 < c1 || r2 > 1_048_576 || c2 > 16384 || i64::from(r2-r1+1)*i64::from(c2-c1+1) > 100_000 { return Err(fail("Select a header and data range (maximum 100000 cells)")); }
    let mut out = vec![];
    for r in r1..=r2 {
        let mut row = vec![];
        for c in c1..=c2 {
            let value = if r == r1 { Value::String(wb.model.get_formatted_cell_value(sheet, r, c).map_err(Error::Corrupt)?) }
            else { match wb.model.get_model().get_cell_value_by_index(sheet, r, c).map_err(Error::Corrupt)? {
                calc::cell::CellValue::None => Value::Null, calc::cell::CellValue::String(s) => Value::String(s), calc::cell::CellValue::Boolean(b) => Value::Bool(b), calc::cell::CellValue::Number(n) => json!(n),
            } }; row.push(value);
        }
        out.push(row);
    }
    validate_headers(&out)?;
    Ok(out)
}
pub fn snapshot(wb:&Workbook,spec:&PivotSpec) -> Result<Vec<Vec<Value>>,Error> { let data=source_data(wb,&spec.source,spec.range)?; prepare(&data,spec)?; Ok(data) }
fn snapshot_prepared(wb:&Workbook,spec:&PivotSpec)->Result<(Vec<Vec<Value>>,Prepared),Error> {
    let data=source_data(wb,&spec.source,spec.range)?;let prepared=prepare(&data,spec)?;Ok((data,prepared))
}
fn rebind_manual_spec(old_data:&[Vec<Value>],new_data:&[Vec<Value>],spec:&mut PivotSpec)->Result<(),Error> {
    if spec.manual_groups.is_empty(){return Ok(());}validate_headers(old_data)?;validate_headers(new_data)?;
    let old_width=old_data[0].len();let new_width=new_data[0].len();let mut fields=spec.rows.iter().chain(&spec.columns).copied().filter(|field|*field!=old_width).collect::<BTreeSet<_>>();
    fields.extend(spec.values.iter().map(|value|value.field));fields.extend(spec.filters.iter().map(|filter|filter.field));fields.extend(spec.manual_groups.iter().map(|group|group.field));
    let mut mapped=BTreeMap::new();for field in fields.into_iter().filter(|field|*field<old_width) {let header=old_data[0].get(field).and_then(Value::as_str).ok_or_else(||fail("Manual pivot field is outside its previous source headers"))?;let old_matches=old_data[0].iter().filter(|value|value.as_str()==Some(header)).count();if old_matches!=1{return Err(fail("Manual pivot source header is ambiguous in its previous snapshot"));}let matches=new_data[0].iter().enumerate().filter(|(_,value)|value.as_str()==Some(header)).map(|(index,_)|index).collect::<Vec<_>>();let index=match matches.as_slice(){[]=>return Err(fail("Manual pivot source header is missing after refresh")),[index]=>*index,_=>return Err(fail("Manual pivot source header is ambiguous after refresh"))};mapped.insert(field,index);}
    let manual_count=spec.manual_groups.len();let remap=|field:usize|if field<old_width {mapped.get(&field).copied().ok_or_else(||fail("Manual pivot field could not be rebound by header"))}else if field<old_width+manual_count{Ok(new_width+field-old_width)}else{Err(fail("Manual pivot generated field is outside its grouping chain"))};
    for field in &mut spec.rows {*field=remap(*field)?;}for field in &mut spec.columns {*field=remap(*field)?;}for value in &mut spec.values {value.field=remap(value.field)?;}for filter in &mut spec.filters {filter.field=remap(filter.field)?;}for group in &mut spec.manual_groups{group.field=remap(group.field)?;}
    Ok(())
}
fn validate_headers(data:&[Vec<Value>]) -> Result<(),Error> {
    let headers = data.first().ok_or_else(|| fail("No source data"))?;
    if headers.is_empty() || headers.iter().any(|v| v.as_str().is_none_or(|s| s.trim().is_empty())) || headers.iter().map(Value::to_string).collect::<BTreeSet<_>>().len() != headers.len() { return Err(fail("Headers must be nonempty and unique")); }
    Ok(())
}
const MAX_DATE_SERIAL:i32=2_958_465;
fn valid_date_serial(n:f64)->Option<i32> { if !n.is_finite()||n.fract()!=0.||n<1.||n>f64::from(MAX_DATE_SERIAL) {return None;}let n=n as i32;(n!=60).then_some(n) }
fn date_parts(serial:i32)->(u16,u8,u8) { let (y,m,d,_,_,_,_)=calamine::ExcelDateTime::new(f64::from(serial),calamine::ExcelDateTimeType::DateTime,false).to_ymd_hms_milli();(y,m,d) }
fn iso_date(serial:i32)->String { let (y,m,d)=date_parts(serial);format!("{y:04}-{m:02}-{d:02}") }
pub fn date_serial_iso(serial:i32)->Option<String> { valid_date_serial(f64::from(serial)).map(iso_date) }
pub fn date_serial_from_iso(value:&str)->Option<i32> {
    let bytes=value.as_bytes();if bytes.len()!=10||bytes[4]!=b'-'||bytes[7]!=b'-'||bytes.iter().enumerate().any(|(i,b)|i!=4&&i!=7&&!b.is_ascii_digit()){return None;}
    let year=value[..4].parse::<u16>().ok()?;let month=value[5..7].parse::<u8>().ok()?;let day=value[8..10].parse::<u8>().ok()?;
    if year<1900||month==0||month>12{return None;}
    let leap=year%4==0&&(year%100!=0||year%400==0);let days=[31,if leap{29}else{28},31,30,31,30,31,31,30,31,30,31];if day==0||day>days[usize::from(month-1)]{return None;}
    let target=(year,month,day);let (mut low,mut high)=if target<(1900,3,1){(1,59)}else{(61,MAX_DATE_SERIAL)};
    while low<=high {let mid=low+(high-low)/2;match date_parts(mid).cmp(&target){std::cmp::Ordering::Less=>low=mid+1,std::cmp::Ordering::Greater=>high=mid-1,std::cmp::Ordering::Equal=>return Some(mid)}}None
}
pub fn datetime_serial_from_iso(value:&str)->Option<i64> {
    let normalized=value.replace(' ',"T");let bytes=normalized.as_bytes();
    if bytes.len()!=19||bytes[10]!=b'T'||bytes[13]!=b':'||bytes[16]!=b':'||bytes.iter().enumerate().any(|(i,b)|![4,7,10,13,16].contains(&i)&&!b.is_ascii_digit()){return None;}
    let serial=date_serial_from_iso(&normalized[..10])?;let hour=normalized[11..13].parse::<u8>().ok()?;let minute=normalized[14..16].parse::<u8>().ok()?;let second=normalized[17..19].parse::<u8>().ok()?;
    if hour>23||minute>59||second>59{return None;}
    Some(i64::from(serial)*86_400+i64::from(hour)*3_600+i64::from(minute)*60+i64::from(second))
}
pub fn datetime_iso_from_ticks(ticks:i64)->Option<String> {
    let serial=i32::try_from(ticks.div_euclid(86_400)).ok()?;valid_date_serial(f64::from(serial))?;
    let within=ticks.rem_euclid(86_400);Some(format!("{}T{:02}:{:02}:{:02}",iso_date(serial),within/3_600,within/60%60,within%60))
}
fn next_float_up(value:f64)->f64 { if value==0. {f64::from_bits(1)}else{f64::from_bits(value.to_bits()+1)} }
fn next_float_down(value:f64)->f64 { f64::from_bits(value.to_bits()-1) }
pub fn date_time_serial_to_ticks(value:f64)->Option<i64> {
    if !value.is_finite()||value<1.||value>=f64::from(MAX_DATE_SERIAL)+1. {return None;}
    let day=value.floor() as i32;if day==60{return None;}
    let ticks=(value*86_400.).round();if !ticks.is_finite()||ticks<0.||ticks>i64::MAX as f64{return None;}
    let ticks=ticks as i64;let candidate=ticks as f64/86_400.;
    if value<next_float_down(candidate)||value>next_float_up(candidate){return None;}
    let rounded_day=i32::try_from(ticks.div_euclid(86_400)).ok()?;
    if !(1..=MAX_DATE_SERIAL).contains(&rounded_day)||rounded_day==60{return None;}
    Some(ticks)
}
fn is_time_unit(unit:DateUnit)->bool {matches!(unit,DateUnit::Hours|DateUnit::Minutes|DateUnit::Seconds)}
fn group_items(unit:DateUnit,bounds:DateBounds)->Vec<String> {
    let (start,end)=match bounds {DateBounds::Days((start,end))=>(start,end),DateBounds::Seconds((start,end))=>((start/86_400) as i32,(end/86_400) as i32)};
    let mut out=vec![match bounds {DateBounds::Days(_)=>format!("<{}",iso_date(start)),DateBounds::Seconds((start,_))=>format!("<{}",datetime_iso_from_ticks(start).unwrap())}];
    match unit {
        DateUnit::Years=>for year in date_parts(start).0..=date_parts(end).0 {out.push(format!("{year:04}"));},
        DateUnit::Quarters=>out.extend((1..=4).map(|n|format!("Q{n}"))),
        DateUnit::Months=>out.extend((1..=12).map(|n|format!("{n:02}"))),
        DateUnit::Days=>for (month,count) in [31,29,31,30,31,30,31,31,30,31,30,31].into_iter().enumerate() {for day in 1..=count {out.push(format!("{:02}-{day:02}",month+1));}},
        DateUnit::Hours=>out.extend((0..24).map(|n|format!("{n:02}"))),
        DateUnit::Minutes|DateUnit::Seconds=>out.extend((0..60).map(|n|format!("{n:02}"))),
    }
    out.push(match bounds {DateBounds::Days(_)=>format!(">{}",iso_date(end)),DateBounds::Seconds((_,end))=>format!(">{}",datetime_iso_from_ticks(end).unwrap())});out
}
fn day_interval_bucket(serial:i32,bounds:(i32,i32),interval:u16)->String {
    let offset=i64::from(serial)-i64::from(bounds.0);let lower=i64::from(bounds.0)+(offset/i64::from(interval))*i64::from(interval);let upper=(lower+i64::from(interval)-1).min(i64::from(bounds.1));format!("{} – {}",iso_date(lower as i32),iso_date(upper as i32))
}
fn day_interval_items(bounds:(i32,i32),interval:u16,count:usize)->Vec<String> {
    let mut items=Vec::with_capacity(count);items.push(format!("<{}",iso_date(bounds.0)));
    for index in 0..count-2 {let lower=i64::from(bounds.0)+index as i64*i64::from(interval);let upper=(lower+i64::from(interval)-1).min(i64::from(bounds.1));items.push(format!("{} – {}",iso_date(lower as i32),iso_date(upper as i32)));}
    items.push(format!(">{}",iso_date(bounds.1)));items
}
fn date_group_item_count(unit:DateUnit,bounds:DateBounds,interval:u16)->Result<usize,Error> {
    if unit==DateUnit::Days&&interval>1 {let DateBounds::Days((start,end))=bounds else{return Err(fail("Every-N-days grouping requires day bounds"));};let span=i64::from(end)-i64::from(start);let buckets=usize::try_from(span/i64::from(interval)+1).map_err(|_|fail("Date grouping bucket count overflow"))?;return buckets.checked_add(2).ok_or_else(||fail("Date grouping bucket count overflow"));}
    let (start,end)=match bounds {DateBounds::Days((start,end))=>(start,end),DateBounds::Seconds((start,end))=>((start/86_400) as i32,(end/86_400) as i32)};
    let count=match unit {DateUnit::Years=>usize::from((date_parts(end).0-date_parts(start).0)+1)+2,DateUnit::Quarters=>6,DateUnit::Months=>14,DateUnit::Days=>368,DateUnit::Hours=>26,DateUnit::Minutes|DateUnit::Seconds=>62};Ok(count)
}
#[derive(Clone,Copy)]
enum DateValue { Days(i32), Seconds(i64) }
fn date_bucket(value:DateValue,unit:DateUnit,bounds:DateBounds,interval:u16)->Result<String,Error> {
    match (value,bounds) {
        (DateValue::Days(serial),DateBounds::Days((start,end)))=>{
            if serial<start{return Ok(format!("<{}",iso_date(start)));}
            if serial>end{return Ok(format!(">{}",iso_date(end)));}
            if unit==DateUnit::Days&&interval>1{return Ok(day_interval_bucket(serial,(start,end),interval));}
            let (year,month,day)=date_parts(serial);Ok(match unit {DateUnit::Years=>format!("{year:04}"),DateUnit::Quarters=>format!("Q{}",(month-1)/3+1),DateUnit::Months=>format!("{month:02}"),DateUnit::Days=>format!("{month:02}-{day:02}"),_=>return Err(fail("Time units require seconds bounds"))})
        }
        (DateValue::Seconds(ticks),DateBounds::Seconds((start,end)))=>{
            if ticks<start{return Ok(format!("<{}",datetime_iso_from_ticks(start).ok_or_else(||fail("Invalid time grouping start"))?));}
            if ticks>end{return Ok(format!(">{}",datetime_iso_from_ticks(end).ok_or_else(||fail("Invalid time grouping end"))?));}
            let serial=i32::try_from(ticks/86_400).map_err(|_|fail("Time grouping date is out of range"))?;let (year,month,day)=date_parts(serial);let within=ticks%86_400;
            Ok(match unit {DateUnit::Years=>format!("{year:04}"),DateUnit::Quarters=>format!("Q{}",(month-1)/3+1),DateUnit::Months=>format!("{month:02}"),DateUnit::Days=>format!("{month:02}-{day:02}"),DateUnit::Hours=>format!("{:02}",within/3_600),DateUnit::Minutes=>format!("{:02}",within/60%60),DateUnit::Seconds=>format!("{:02}",within%60)})
        }
        _=>Err(fail("Date grouping bounds do not match their precision")),
    }
}
fn numeric_group_bucket(value:&ExactDecimal,group:&PreparedNumericGroup)->Result<String,Error> {
    if value.compare(&group.start)==std::cmp::Ordering::Less {return Ok(group.items[0].clone());}
    if value.compare(&group.end)==std::cmp::Ordering::Greater {return Ok(group.items[group.items.len()-1].clone());}
    let scale=value.scale.max(group.start.scale).max(group.end.scale).max(group.interval.scale);
    let start=group.start.scaled(scale);let step=group.interval.scaled(scale);let number=value.scaled(scale);
    let index=((number-start)/step).to_string().parse::<usize>().map_err(|_|fail("Numeric grouping bucket index overflow"))?.min(group.bucket_count-1);
    Ok(group.items[index+1].clone())
}
fn prepare_numeric_group(data:&[Vec<Value>],group:&NumericGrouping,source_cells:usize)->Result<(PreparedNumericGroup,Vec<ExactDecimal>),Error> {
    if group.field>=data[0].len(){return Err(fail("Numeric grouping base field is out of range"));}
    if data.len()<2{return Err(fail("Numeric grouping needs at least one numeric source value"));}
    let interval=ExactDecimal::parse(&group.interval)?;if interval.coefficient<=BigInt::from(0u8){return Err(fail("Numeric grouping interval must be greater than zero"));}
    let values=data.iter().skip(1).map(|r|ExactDecimal::from_value(&r[group.field])).collect::<Result<Vec<_>,_>>()?;
    let min=values.iter().min_by(|a,b|a.compare(b)).cloned().ok_or_else(||fail("Numeric grouping needs a nonempty source"))?;
    let max=values.iter().max_by(|a,b|a.compare(b)).cloned().ok_or_else(||fail("Numeric grouping needs a nonempty source"))?;
    let start_auto=group.start.as_deref().is_none_or(|s|s.trim().is_empty());let end_auto=group.end.as_deref().is_none_or(|s|s.trim().is_empty());
    if start_auto&&end_auto&&min.compare(&max)==std::cmp::Ordering::Equal{return Err(fail("Automatic numeric grouping needs at least two distinct values; set fixed start and end"));}
    let start=if start_auto{min}else{ExactDecimal::parse(group.start.as_deref().unwrap_or_default())?};
    let end=if end_auto{max}else{ExactDecimal::parse(group.end.as_deref().unwrap_or_default())?};
    if start.compare(&end)!=std::cmp::Ordering::Less{return Err(fail("Numeric grouping start must be less than end"));}
    let start_double=ooxml_double(&start)?;let end_double=ooxml_double(&end)?;ooxml_double(&interval)?;
    if start_double>=end_double{return Err(fail("Numeric grouping start and end collapse to the same OOXML double"));}
    let scale=values.iter().map(|v|v.scale).chain([start.scale,end.scale,interval.scale]).max().unwrap_or(0);
    let start_i=start.scaled(scale);let end_i=end.scaled(scale);let step_i=interval.scaled(scale);let difference=&end_i-&start_i;
    let quotient=&difference/&step_i;let remainder=&difference%&step_i;let count=if remainder==BigInt::from(0u8){quotient}else{quotient+BigInt::from(1u8)};
    if count<=BigInt::from(0u8)||count>BigInt::from(100_000u32){return Err(fail("Numeric grouping expands beyond the 100000-cell pivot budget"));}
    let bucket_count=count.to_string().parse::<usize>().map_err(|_|fail("Numeric grouping bucket count is out of range"))?;
    let item_count=bucket_count.checked_add(2).ok_or_else(||fail("Numeric grouping bucket count overflow"))?;
    if source_cells.checked_add(item_count).is_none_or(|cells|cells>100_000){return Err(fail("Numeric grouping exceeds 100000 logical cells including group metadata"));}
    let mut items=Vec::with_capacity(item_count);items.push(format!("<{}",start.text()));
    for index in 0..bucket_count {
        let lower=&start_i+&step_i*BigInt::from(index);let upper=(&lower+&step_i).min(end_i.clone());
        let lower=ExactDecimal::at_scale(lower,scale);let upper=ExactDecimal::at_scale(upper,scale);let lower_double=ooxml_double(&lower)?;let upper_double=ooxml_double(&upper)?;
        if lower_double>=upper_double{return Err(fail("Adjacent numeric grouping boundaries cannot be distinguished as OOXML doubles"));}
        let lower=lower.text();let upper=upper.text();
        items.push(if index+1==bucket_count{format!("[{lower},{upper}]")}else{format!("[{lower},{upper})")});
    }
    items.push(format!(">{}",end.text()));let positions=items.iter().enumerate().map(|(i,s)|(s.clone(),i)).collect();
    Ok((PreparedNumericGroup {field:group.field,start,end,interval,start_auto,end_auto,bucket_count,items,positions},values))
}
fn prepare_fields(data:&[Vec<Value>],group:Option<&DateGrouping>,numeric:Option<&NumericGrouping>)->Result<Prepared,Error> {prepare_fields_with_manual(data,group,numeric,&[],&[])}
fn prepare_fields_with_manual(data:&[Vec<Value>],group:Option<&DateGrouping>,numeric:Option<&NumericGrouping>,manual:&[ManualGrouping],filters:&[PivotFilter])->Result<Prepared,Error> {
    validate_headers(data)?;let headers=&data[0];let raw_width=headers.len();
    if data.iter().any(|r|r.len()!=raw_width) {return Err(fail("Pivot source rows have inconsistent widths"));}
    if data.len()>1_048_576||raw_width>16_384{return Err(fail("Pivot source exceeds worksheet bounds"));}
    if (group.is_some()&&numeric.is_some())||((group.is_some()||numeric.is_some())&&!manual.is_empty()){return Err(fail("Date, numeric, and manual grouping are mutually exclusive"));}
    let extra=if let Some(g)=group {
        if g.field>=raw_width {return Err(fail("Date grouping base field is out of range"));}
        let has_time=g.units.iter().any(|unit|is_time_unit(*unit));
        if g.units.is_empty()||g.units.len()>7||g.units.windows(2).any(|w|w[0].rank()>=w[1].rank())||(!has_time&&g.units.len()>4) {return Err(fail("Date grouping units must be unique and ordered Year, Quarter, Month, Day, Hour, Minute, Second"));}
        if !(1..=32767).contains(&g.day_interval) {return Err(fail("Date grouping interval must be from 1 through 32767"));}
        if has_time&&g.day_interval!=1 {return Err(fail("Time grouping requires a day interval of 1"));}
        if g.day_interval>1&&g.units.as_slice()!=[DateUnit::Days] {return Err(fail("Intervals greater than one require Days as the only date grouping unit"));}
        match (has_time,g.bounds) {
            (true,Some(DateBounds::Days(_)))|(false,Some(DateBounds::Seconds(_)))=>return Err(fail("Date grouping bounds do not match their precision")),
            (true,Some(DateBounds::Seconds((start,end)))) if datetime_iso_from_ticks(start).is_none()||datetime_iso_from_ticks(end).is_none()||start>=end=>return Err(fail("Time grouping bounds must be valid whole-second values with start before end")),
            (false,Some(DateBounds::Days((start,end)))) if valid_date_serial(f64::from(start)).is_none()||valid_date_serial(f64::from(end)).is_none()||start>end=>return Err(fail("Date grouping bounds must be valid inclusive 1900-system dates")),
            _=>(),
        }
        g.units.len()-1
    }else{0};
    let mut manual_bases=BTreeSet::new();for (index,g) in manual.iter().enumerate(){if g.field>=raw_width+index{return Err(fail("Manual grouping base must be a raw field or an earlier generated field"));}
        if !manual_bases.insert(g.field){return Err(fail("Each manual grouping base can have only one generated child field"));}preflight_manual_shape(g)?;}
    let extra=extra.checked_add(manual.len()).ok_or_else(||fail("Pivot grouping exceeds pivot budget"))?;
    let logical_width=raw_width.checked_add(extra).ok_or_else(||fail("Pivot grouping exceeds pivot budget"))?;
    if logical_width>16_384 {return Err(fail("Expanded pivot grouping exceeds worksheet width"));}
    let source_cells=data.len().checked_mul(logical_width).ok_or_else(||fail("Pivot logical-cell budget overflow"))?;
    if (group.is_some()||numeric.is_some()||!manual.is_empty())&&source_cells>100_000{return Err(fail("Grouped pivot exceeds 100000 logical cells"));}
    let mut prepared_group=None;let mut date_values=None;let mut prepared_numeric_group=None;let mut numeric_values=None;
    if let Some(g)=group {
        let has_time=g.units.iter().any(|unit|is_time_unit(*unit));
        let (values,bounds)=if has_time {
            let seconds=data.iter().skip(1).map(|r|r[g.field].as_f64().and_then(date_time_serial_to_ticks).map(DateValue::Seconds).ok_or_else(||fail("Time grouping requires real-date serials with whole-second precision (excluding serial 60 and pure times)"))).collect::<Result<Vec<_>,_>>()?;
            let ticks=seconds.iter().filter_map(|v|if let DateValue::Seconds(ticks)=v{Some(*ticks)}else{None}).collect::<Vec<_>>();let Some(&min)=ticks.iter().min() else{return Err(fail("Time grouping requires at least one source date"));};let max=*ticks.iter().max().unwrap_or(&min);
            let bounds=match g.bounds {Some(DateBounds::Seconds(bounds))=>bounds,None=>(min,max),_=>return Err(fail("Time grouping requires seconds bounds"))};
            if datetime_iso_from_ticks(bounds.0).is_none()||datetime_iso_from_ticks(bounds.1).is_none()||bounds.0>=bounds.1{return Err(fail("Time grouping requires start before end; set fixed bounds when automatic source times are equal"));}
            (seconds,DateBounds::Seconds(bounds))
        }else{
            let serials=data.iter().skip(1).map(|r|r[g.field].as_f64().and_then(valid_date_serial).map(DateValue::Days).ok_or_else(||fail("Date grouping requires nonblank 1900-system integer date serials (excluding fictitious 60)"))).collect::<Result<Vec<_>,_>>()?;
            let serials=serials.iter().filter_map(|v|if let DateValue::Days(serial)=v{Some(*serial)}else{None}).collect::<Vec<_>>();let Some(&min)=serials.iter().min() else{return Err(fail("Date grouping requires at least one source date"));};let max=*serials.iter().max().unwrap_or(&min);
            let bounds=match g.bounds {Some(DateBounds::Days(bounds))=>bounds,None=>(min,max),_=>return Err(fail("Date grouping requires day bounds"))};
            if g.day_interval>1 {
                if bounds.0>=bounds.1{return Err(fail("Every-N-days grouping requires start before end; set a fixed nonempty range when automatic source bounds are equal"));}
                if bounds.0<60&&bounds.1>60{return Err(fail("Every-N-days ranges crossing fictitious serial 60 are not supported"));}
            }
            (serials.into_iter().map(DateValue::Days).collect(),DateBounds::Days(bounds))
        };
        let mut unit_fields=BTreeMap::new();unit_fields.insert(*g.units.last().unwrap(),g.field);
        for (index,unit) in (raw_width..).zip(g.units.iter().take(g.units.len()-1).rev()) {unit_fields.insert(*unit,index);}
        let base=headers[g.field].as_str().unwrap();
        let mut names=headers.iter().map(|v|v.as_str().unwrap().to_string()).collect::<BTreeSet<_>>();
        for unit in g.units.iter().take(g.units.len()-1).rev() {let name=format!("{base} ({})",unit.label());if !names.insert(name) {return Err(fail("Generated date-group field name collides with a source header"));}}
        let counts=g.units.iter().map(|unit|date_group_item_count(*unit,bounds,g.day_interval)).collect::<Result<Vec<_>,_>>()?;
        let item_count=counts.iter().try_fold(0usize,|total,count|total.checked_add(*count)).ok_or_else(||fail("Date grouping exceeds pivot budget"))?;
        let logical_cells=source_cells.checked_add(item_count).ok_or_else(||fail("Date grouping exceeds pivot budget"))?;
        if logical_cells>100_000 {return Err(fail("Expanded date grouping exceeds 100000-cell pivot budget"));}
        let items=g.units.iter().zip(counts).map(|(unit,count)|(*unit,if *unit==DateUnit::Days&&g.day_interval>1 {let DateBounds::Days(bounds)=bounds else{unreachable!()};day_interval_items(bounds,g.day_interval,count)}else{group_items(*unit,bounds)})).collect::<BTreeMap<_,_>>();
        let positions=items.iter().map(|(unit,values)|(*unit,values.iter().enumerate().map(|(index,value)|(value.clone(),index)).collect())).collect();
        prepared_group=Some(PreparedGroup {field:g.field,units:g.units.clone(),bounds,day_interval:g.day_interval,unit_fields,items,positions});
        date_values=Some(values);
    }
    if let Some(g)=numeric {let (prepared,values)=prepare_numeric_group(data,g,source_cells)?;prepared_numeric_group=Some(prepared);numeric_values=Some(values);}
    let mut logical=data.to_vec();
    if let (Some(g),Some(serials))=(prepared_group.as_ref(),date_values) {
        for (i,row) in logical.iter_mut().enumerate().skip(1) {let value=serials[i-1];row[g.field]=json!(date_bucket(value,*g.units.last().unwrap(),g.bounds,g.day_interval)?);for unit in g.units.iter().take(g.units.len()-1).rev(){row.push(json!(date_bucket(value,*unit,g.bounds,1)?));}}
        let base=headers[g.field].as_str().unwrap();for unit in g.units.iter().take(g.units.len()-1).rev(){logical[0].push(json!(format!("{base} ({})",unit.label())));}
    }
    if let (Some(g),Some(values))=(prepared_numeric_group.as_ref(),numeric_values) {for (row,value) in logical.iter_mut().skip(1).zip(values){row[g.field]=json!(numeric_group_bucket(&value,g)?);}}
    let mut prepared_manual_groups:Vec<PreparedManualGroup>=Vec::new();
    if !manual.is_empty(){let raw_cells=data.len().checked_mul(raw_width).ok_or_else(||fail("Pivot source-cell budget overflow"))?;let mut cost=budget_add(raw_cells,source_cells)?;
        for g in manual {let parent_domain=prepared_manual_groups.iter().find(|prior|prior.logical_field==g.field).map(|prior|prior.domain.as_slice());if g.field>=raw_width&&parent_domain.is_none(){return Err(fail("Manual grouping base must be a raw field or an earlier generated field"));}
            if parent_domain.is_some_and(|domain|g.groups.iter().flat_map(|group|&group.members).any(|member|!domain.iter().any(|value|key(value)==key(member)))){return Err(fail("Nested manual-group members must exist in the parent field domain"));}let prepared=prepare_manual_group(&logical,g,filters,parent_domain,&mut cost)?;let base=logical[0][g.field].as_str().unwrap().to_string();logical[0].push(json!(format!("{base} (Group)")));
            for row in logical.iter_mut().skip(1){let value=row[g.field].clone();let value_key=key(&value);row.push(prepared.member_groups.get(&value_key).map(|index|json!(g.groups[*index].name)).unwrap_or(value));}
            prepared_manual_groups.push(prepared);
        }
    }
    Ok(Prepared {logical,group:prepared_group,numeric_group:prepared_numeric_group,manual_groups:prepared_manual_groups,raw_width})
}
pub fn logical_fields(data:&[Vec<Value>],group:Option<&DateGrouping>)->Result<LogicalFields,Error> {
    logical_fields_for_groups(data,group,None)
}
pub fn logical_fields_for_spec(data:&[Vec<Value>],spec:&PivotSpec)->Result<LogicalFields,Error> {logical_fields_for_definition(data,spec.date_group.as_ref(),spec.numeric_group.as_ref(),&spec.manual_groups,&spec.filters)}
fn logical_fields_for_groups(data:&[Vec<Value>],group:Option<&DateGrouping>,numeric:Option<&NumericGrouping>)->Result<LogicalFields,Error> {
    logical_fields_for_definition(data,group,numeric,&[],&[])
}
fn logical_fields_for_definition(data:&[Vec<Value>],group:Option<&DateGrouping>,numeric:Option<&NumericGrouping>,manual:&[ManualGrouping],filters:&[PivotFilter])->Result<LogicalFields,Error> {
    let prepared=if manual.is_empty()&&filters.is_empty(){prepare_fields(data,group,numeric)?}else{prepare_fields_with_manual(data,group,numeric,manual,filters)?};
    let numeric_bounds=prepared.numeric_group.as_ref().map(|g|(g.start.text(),g.end.text()));
    let raw_width=prepared.raw_width;let group_base=prepared.group.as_ref().map(|g|g.field).or_else(||prepared.numeric_group.as_ref().map(|g|g.field)).or_else(||prepared.manual_groups.first().map(|g|g.field));let manual_fields=prepared.manual_groups.iter().map(|g|(g.field,g.logical_field)).collect();
    Ok(LogicalFields {headers:prepared.logical[0].iter().map(label).collect(),raw_width,group_base,unit_fields:prepared.group.map_or_else(BTreeMap::new,|g|g.unit_fields),numeric_field:prepared.numeric_group.map(|g|g.field),numeric_bounds,manual_fields})
}
pub fn validate_spec(data:&[Vec<Value>],s:&PivotSpec)->Result<(),Error> { prepare(data,s).map(|_|()) }
fn prepare(data:&[Vec<Value>],s:&PivotSpec)->Result<Prepared,Error> {
    prepare_with_exclusions(data,s,&[])
}
fn prepare_with_exclusions(data:&[Vec<Value>],s:&PivotSpec,excluded:&[(usize,Vec<Value>)])->Result<Prepared,Error> {
    let mut cache_filters=s.filters.clone();cache_filters.extend(excluded.iter().map(|(field,items)|PivotFilter {field:*field,included:Some(items.clone())}));let prepared=prepare_fields_with_manual(data,s.date_group.as_ref(),s.numeric_group.as_ref(),&s.manual_groups,&cache_filters)?;let raw_width=prepared.raw_width;let logical_width=prepared.logical[0].len();
    let rows=s.rows.iter().chain(&s.columns).copied().collect::<Vec<_>>();
    if s.rows.is_empty()||s.values.is_empty()||rows.iter().any(|&i|i>=logical_width)||rows.iter().collect::<BTreeSet<_>>().len()!=rows.len() {return Err(fail("Choose distinct row and column fields within the logical pivot fields"));}
    if s.values.iter().any(|v|v.field>=raw_width)||s.values.iter().map(|v|(v.field,v.aggregate)).collect::<BTreeSet<_>>().len()!=s.values.len() {return Err(fail("Pivot measures must reference distinct raw source fields"));}
    if s.date_group.is_some() {
        if s.values.iter().any(|v|prepared.group.as_ref().is_some_and(|p|p.unit_fields.values().any(|i|*i==v.field))) {return Err(fail("Date-group fields cannot be measures"));}
        if s.filters.iter().any(|f|prepared.group.as_ref().is_some_and(|p|p.unit_fields.values().any(|i|*i==f.field))) {return Err(fail("Date-group fields cannot be report filters"));}
    }
    if let Some(group)=prepared.numeric_group.as_ref() {
        if s.values.iter().any(|v|v.field==group.field){return Err(fail("Numeric-group fields cannot be measures"));}
        if s.filters.iter().any(|f|f.field==group.field){return Err(fail("Numeric-group fields cannot be report filters"));}
    }
    if s.filters.iter().any(|f|f.field>=logical_width||f.included.as_ref().is_some_and(|v|v.is_empty()||v.iter().any(|v|v.is_array()||v.is_object()))) {return Err(fail("Report filters must use pivot fields and select at least one scalar item"));}
    let filter_axes=s.filters.iter().map(|f|f.field).collect::<Vec<_>>();
    let axes=s.rows.iter().chain(&s.columns).copied().chain(filter_axes).collect::<Vec<_>>();
    if axes.iter().collect::<BTreeSet<_>>().len()!=axes.len() {return Err(fail("Row, column and filter fields must be distinct"));}
    Ok(prepared)
}
fn validate(data:&[Vec<Value>],s:&PivotSpec)->Result<(),Error> {prepare(data,s).map(|_|())}
type Groups=BTreeMap<Vec<String>,Vec<Value>>;
struct PreparedGroup { field:usize,units:Vec<DateUnit>,bounds:DateBounds,day_interval:u16,unit_fields:BTreeMap<DateUnit,usize>,items:BTreeMap<DateUnit,Vec<String>>,positions:BTreeMap<DateUnit,BTreeMap<String,usize>> }
struct PreparedNumericGroup { field:usize,start:ExactDecimal,end:ExactDecimal,interval:ExactDecimal,start_auto:bool,end_auto:bool,bucket_count:usize,items:Vec<String>,positions:BTreeMap<String,usize> }
struct PreparedManualGroup { field:usize,logical_field:usize,member_groups:BTreeMap<String,usize>,domain:Vec<Value>,domain_positions:BTreeMap<String,usize>,cache_positions:BTreeMap<String,usize> }
struct Prepared { logical:Vec<Vec<Value>>,group:Option<PreparedGroup>,numeric_group:Option<PreparedNumericGroup>,manual_groups:Vec<PreparedManualGroup>,raw_width:usize }
fn group_key(v:&Value,field:usize,group:Option<&PreparedGroup>,numeric:Option<&PreparedNumericGroup>,manual:&[PreparedManualGroup])->String {
    if let Some(g)=manual.iter().find(|g|g.logical_field==field){let index=g.domain_positions[&key(v)];return format!("g:{index:06}");}
    if let Some(g)=group && let Some((unit,_))=g.unit_fields.iter().find(|(_,i)|**i==field) {
        let value=label(v);let index=g.positions[unit].get(&value).copied().unwrap_or(0);return format!("g:{index:06}");
    }
    if let Some(g)=numeric.filter(|g|g.field==field){let index=g.positions.get(&label(v)).copied().unwrap_or(0);return format!("g:{index:06}");}
    key(v)
}
fn groups(data: &[Vec<Value>], s: &PivotSpec,group:Option<&PreparedGroup>,numeric:Option<&PreparedNumericGroup>,manual:&[PreparedManualGroup]) -> (Groups,Groups) {
    let mut rows = BTreeMap::new(); let mut cols = BTreeMap::new();
    for r in data.iter().skip(1).filter(|r|accepts(r,s)) {
        let row_key=s.rows.iter().map(|&i|group_key(&r[i],i,group,numeric,manual)).collect::<Vec<_>>();
        let column_key=s.columns.iter().map(|&i|group_key(&r[i],i,group,numeric,manual)).collect::<Vec<_>>();
        rows.insert(row_key,s.rows.iter().map(|&i|r[i].clone()).collect());
        cols.insert(column_key,s.columns.iter().map(|&i|r[i].clone()).collect());
    }
    if s.columns.is_empty() { cols.insert(vec![],vec![]); }
    (rows, cols)
}
pub fn summarize(data: &[Vec<Value>], s: &PivotSpec) -> Result<Vec<Vec<Value>>, Error> {
    let prepared=prepare(data,s)?;summary_prepared(&prepared,s,None)
}
fn summary_prepared(prepared:&Prepared,s:&PivotSpec,foreign:Option<&Foreign>)->Result<Vec<Vec<Value>>,Error> {
    if foreign.is_some_and(|f|f.excluded.iter().any(|(field,_)|*field>=prepared.logical[0].len())) {return Err(fail("Foreign pivot exclusion is out of bounds"));}
    let data=if let Some(f)=foreign {prepared.logical.iter().enumerate().filter(|(i,r)|*i==0||f.excluded.iter().all(|(field,items)|!items.iter().any(|v|same_value(v,&r[*field])))).map(|(_,r)|r.clone()).collect::<Vec<_>>()}else{prepared.logical.clone()};let data=&data;
    let row_grand=foreign.is_none_or(|f|f.row_grand);let col_grand=foreign.is_none_or(|f|f.col_grand);let caption=|i:usize|foreign.and_then(|f|f.captions.get(i)).filter(|s|!s.is_empty()).cloned().unwrap_or_else(||caption(data,&s.values[i]));
    let (rows, cols) = groups(data,s,prepared.group.as_ref(),prepared.numeric_group.as_ref(),&prepared.manual_groups);
    let width=(s.rows.len()+(cols.len()+usize::from(!s.columns.is_empty()&&row_grand)).saturating_mul(s.values.len())).max(if s.filters.is_empty() {1}else{2});let total_caption=foreign.map(|f|f.total_caption.as_str()).unwrap_or("总计");
    let height=filter_rows(s)+header_rows(s)+rows.len()+usize::from(col_grand);
    if width>16_384 || height.saturating_mul(width)>100_000 { return Err(fail("Pivot result exceeds 100000 cells or worksheet width")); }
    type Cell=(Option<Vec<String>>,Option<Vec<String>>,usize);
    let mut cells:BTreeMap<Cell,Acc>=BTreeMap::new();
    for r in data.iter().skip(1).filter(|r|accepts(r,s)) {
        let rk=s.rows.iter().map(|&i|group_key(&r[i],i,prepared.group.as_ref(),prepared.numeric_group.as_ref(),&prepared.manual_groups)).collect::<Vec<_>>(); let ck=s.columns.iter().map(|&i|group_key(&r[i],i,prepared.group.as_ref(),prepared.numeric_group.as_ref(),&prepared.manual_groups)).collect::<Vec<_>>();
        for (vi,v) in s.values.iter().enumerate() { for (row,col) in [(Some(rk.clone()),Some(ck.clone())),(Some(rk.clone()),None),(None,Some(ck.clone())),(None,None)] { cells.entry((row,col,vi)).or_default().add(&r[v.field]); } }
    }
    if cells.iter().any(|((_,_,i),a)|match s.values[*i].aggregate { Aggregate::Sum=>!a.sum.is_finite(),Aggregate::Average=>!a.sum.is_finite() && !a.mean.is_finite(),_=>false }) { return Err(fail("Numeric overflow in pivot aggregate")); }
    let val=|r:Option<Vec<String>>,c:Option<Vec<String>>,i:usize|cells.get(&(r,c,i)).map(|a|a.value(s.values[i].aggregate)).unwrap_or_else(||Acc::default().value(s.values[i].aggregate));
    let depth=header_rows(s); let mut head=vec![vec![Value::Null;width];depth];
    for (i,&field) in s.rows.iter().enumerate() { head[depth-1][i]=foreign.and_then(|f|f.field_captions.get(field)).and_then(|s|s.as_ref()).map(|s|json!(s)).unwrap_or_else(||data[0][field].clone()); }
    let axis_label=|field:usize,v:&Value|if prepared.manual_groups.iter().any(|g|g.logical_field==field){json!(manual_display_label(v))}else if v.is_null() || v.as_str()==Some("") {json!(label(v))} else {v.clone()};
    for (ci,labels) in cols.values().enumerate() { for vi in 0..s.values.len() { let c=s.rows.len()+ci*s.values.len()+vi; for (r,label_) in labels.iter().enumerate() { head[r][c]=axis_label(s.columns[r],label_); } if s.values.len()>1 || s.columns.is_empty() { head[depth-1][c]=json!(caption(vi)); } } }
    if !s.columns.is_empty()&&row_grand { for vi in 0..s.values.len() { let c=s.rows.len()+cols.len()*s.values.len()+vi; head[0][c]=json!(total_caption); if s.values.len()>1 { head[depth-1][c]=json!(caption(vi)); } } }
    let mut out=vec![];
    for f in &s.filters { let mut row=vec![Value::Null;width]; row[0]=data[0][f.field].clone(); row[1]=json!(f.included.as_ref().map(|v|v.iter().map(label).collect::<Vec<_>>().join(", ")).unwrap_or_else(||"(全部)".into())); out.push(row); }
    if !s.filters.is_empty() { out.push(vec![Value::Null;width]); } out.extend(head);
    for (rk, rv) in &rows {
        let mut row=rv.iter().enumerate().map(|(i,value)|axis_label(s.rows[i],value)).collect::<Vec<_>>();
        for ck in cols.keys() { row.extend((0..s.values.len()).map(|i|val(Some(rk.clone()),Some(ck.clone()),i))); }
        if !s.columns.is_empty()&&row_grand { row.extend((0..s.values.len()).map(|i|val(Some(rk.clone()),None,i))); }
        out.push(row);
    }
    let mut total=vec![Value::Null;s.rows.len()]; total[0]=json!(total_caption);
    for ck in cols.keys() { total.extend((0..s.values.len()).map(|i|val(None,Some(ck.clone()),i))); }
    if !s.columns.is_empty()&&row_grand { total.extend((0..s.values.len()).map(|i|val(None,None,i))); }
    if col_grand {out.push(total);}for row in &mut out {row.resize(width,Value::Null);} Ok(out)
}
fn manual_level_identity(prepared:&Prepared,field:usize)->Option<(String,usize)> {let mut level=prepared.manual_groups.iter().find(|group|group.logical_field==field)?;let mut depth=0;loop{depth+=1;if level.field<prepared.raw_width{return Some((prepared.logical.first()?.get(level.field)?.as_str()?.to_string(),depth));}level=prepared.manual_groups.iter().find(|group|group.logical_field==level.field)?;}}
fn manual_raw_field_map(old:&Prepared,new:&Prepared,field:usize)->Option<usize> {let header=old.logical.first()?.get(field)?.as_str()?;new.logical.first()?.iter().take(new.raw_width).position(|candidate|candidate.as_str()==Some(header))}
fn manual_group_membership_identity(spec:&PivotSpec,raw_width:usize,level_index:usize,group_name:&str,stack:&mut BTreeSet<usize>)->Option<Vec<String>> {
    if !stack.insert(level_index){return None;}let level=spec.manual_groups.get(level_index)?;let group=level.groups.iter().find(|group|group.name==group_name)?;let mut members=Vec::with_capacity(group.members.len());
    for member in &group.members {let identity=if level.field<raw_width {format!("value:{}",value_key(member))}else{let parent_index=level.field.checked_sub(raw_width)?;let parent=spec.manual_groups.get(parent_index)?;if let Some(parent_group)=parent.groups.iter().find(|parent_group|member.as_str()==Some(parent_group.name.as_str())){let identity=manual_group_membership_identity(spec,raw_width,parent_index,&parent_group.name,stack)?;format!("group:{identity:?}")}else{format!("value:{}",value_key(member))}};members.push(identity);}
    stack.remove(&level_index);members.sort();Some(members)
}
fn remap_manual_excluded_value(value:&Value,old_spec:&PivotSpec,old:&Prepared,old_field:usize,new_spec:&PivotSpec,new:&Prepared,new_field:usize)->Result<Value,Error> {
    let old_index=old_field.checked_sub(old.raw_width).ok_or_else(||fail("Hidden manual pivot field has no previous grouping level"))?;let new_index=new_field.checked_sub(new.raw_width).ok_or_else(||fail("Hidden manual pivot field has no current grouping level"))?;let old_level=old_spec.manual_groups.get(old_index).ok_or_else(||fail("Hidden manual pivot field has no previous grouping definition"))?;let new_level=new_spec.manual_groups.get(new_index).ok_or_else(||fail("Hidden manual pivot field has no current grouping definition"))?;
    if let Some(name)=value.as_str()&&let Some(old_group)=old_level.groups.iter().find(|group|group.name==name) {let identity=manual_group_membership_identity(old_spec,old.raw_width,old_index,&old_group.name,&mut BTreeSet::new()).ok_or_else(||fail("Hidden manual pivot group identity could not be resolved"))?;let matching=new_level.groups.iter().filter(|group|manual_group_membership_identity(new_spec,new.raw_width,new_index,&group.name,&mut BTreeSet::new()).as_ref()==Some(&identity)).collect::<Vec<_>>();let target=matching.iter().copied().find(|group|group.name==old_group.name).or_else(||if matching.len()==1{matching.first().copied()}else{None});return target.map(|group|json!(group.name)).ok_or_else(||fail("Cannot preserve a hidden manual pivot group after its membership changed"));}
    if value.as_str().is_some_and(|name|new_level.groups.iter().any(|group|group.name==name)){return Err(fail("Cannot preserve a hidden manual pivot value that became a group label"));}
    let domain=new.manual_groups.iter().find(|group|group.logical_field==new_field).map(|group|&group.domain).ok_or_else(||fail("Hidden manual pivot field is missing from the prepared domain"))?;if domain.iter().any(|candidate|same_value(candidate,value)){Ok(value.clone())}else{Err(fail("Cannot preserve a hidden manual pivot value absent from the refreshed domain"))}
}
fn remap_foreign_fields(f:&mut Foreign,old:&Prepared,new:&Prepared,old_spec:&PivotSpec,spec:&PivotSpec)->Result<(),Error> {
    let axes=|field:&usize|spec.rows.contains(field)||spec.columns.contains(field);let same_group_base=old.group.as_ref().zip(new.group.as_ref()).is_some_and(|(a,b)|a.field==b.field);let new_groups=new.group.as_ref().map(|g|g.unit_fields.values().copied().collect::<BTreeSet<_>>()).unwrap_or_default();let manual_fields=!old.manual_groups.is_empty()||!new.manual_groups.is_empty();let mut mapped=vec![];
    for (field,items) in std::mem::take(&mut f.excluded) {
        let old_unit=old.group.as_ref().and_then(|g|g.unit_fields.iter().find(|(_,index)|**index==field).map(|(unit,_)|*unit));
        if let Some(unit)=old_unit {if same_group_base&&let Some(group)=new.group.as_ref()&&let Some(new_field)=group.unit_fields.get(&unit).copied()&&axes(&new_field) {let domain=&group.items[&unit];let values=items.iter().filter_map(|v|{let label=v.as_str()?;let target=if label.starts_with('<'){domain.first()}else if label.starts_with('>'){domain.last()}else{domain.iter().find(|item|item.as_str()==label)};target.map(|s|json!(s))}).collect::<Vec<_>>();if !values.is_empty(){mapped.push((new_field,values));}}}
        else if let Some(identity)=manual_level_identity(old,field) {if let Some(group)=new.manual_groups.iter().find(|group|manual_level_identity(new,group.logical_field).as_ref()==Some(&identity))&&axes(&group.logical_field) {let values=items.iter().map(|value|remap_manual_excluded_value(value,old_spec,old,field,spec,new,group.logical_field)).collect::<Result<Vec<_>,_>>()?;if !values.is_empty(){mapped.push((group.logical_field,values));}}}
        else {let new_field=if manual_fields{manual_raw_field_map(old,new,field)}else if field<old.raw_width&&field<new.raw_width{Some(field)}else{None};if let Some(new_field)=new_field&&axes(&new_field)&&!new_groups.contains(&new_field){mapped.push((new_field,items));}}
    }
    f.excluded=mapped;
    let mut formats=vec![0;new.logical[0].len()];let mut captions=vec![None;new.logical[0].len()];
    for old_field in 0..old.logical[0].len() {let old_unit=old.group.as_ref().and_then(|g|g.unit_fields.iter().find(|(_,index)|**index==old_field).map(|(unit,_)|*unit));let old_manual=manual_level_identity(old,old_field);let new_field=if let Some(unit)=old_unit {if same_group_base {new.group.as_ref().and_then(|g|g.unit_fields.get(&unit).copied())}else{None}}else if let Some(identity)=old_manual {new.manual_groups.iter().find(|group|manual_level_identity(new,group.logical_field).as_ref()==Some(&identity)).map(|group|group.logical_field)}else if old_field<old.raw_width&&old_field<new.raw_width&&!new_groups.contains(&old_field){if manual_fields{manual_raw_field_map(old,new,old_field)}else{Some(old_field)}}else{None};if let Some(new_field)=new_field {if let Some(format)=f.formats.get(old_field){formats[new_field] = *format;}
            if let Some(caption)=f.field_captions.get(old_field){captions[new_field]=caption.clone();}}}
    f.formats=formats;f.field_captions=captions;Ok(())
}

impl Workbook {
    pub fn create_pivot(&mut self, spec: PivotSpec) -> Result<usize, Error> {
        let before = crate::history::WorkbookSnapshot::capture(self);
        match self.create_pivot_inner(spec) {
            Ok(index) => Ok(index),
            Err(error) => Err(rollback(error, &before, self)),
        }
    }

    fn create_pivot_inner(&mut self, mut spec: PivotSpec) -> Result<usize, Error> {
        normalize_spec(&mut spec)?;
        let (data,prepared)=snapshot_prepared(self,&spec)?;let table=summary_prepared(&prepared,&spec,None)?;
        self.model.new_sheet().map_err(Error::Corrupt)?;
        let target = self.sheet_names().len() as u32 - 1; spec.target = self.sheet_name(target).unwrap_or_default();
        let part = (1..).map(|i| format!("xl/pivotTables/pureofficePivot{i}.xml")).find(|p| !self.pivots.iter().any(|v| &v.part == p) && !matches!(&self.source, crate::Source::Ooxml(pkg) if pkg.has(p))).unwrap();
        write_cells(self, target, &table, (0,0))?;
        self.pivots.push(Pivot { part, spec, snapshot: data,foreign:None,auto_fit_widths:PivotAutoFitWidths::default() });
        self.model.set_selected_sheet(target).map_err(Error::Corrupt)?;
        Ok(self.pivots.len()-1)
    }

    pub fn refresh_pivot(&mut self, index: usize) -> Result<(), Error> {
        self.refresh_pivots(&[index])
    }

    pub fn refresh_pivots(&mut self,indices:&[usize]) -> Result<(),Error> {
        let before = crate::history::WorkbookSnapshot::capture(self);
        let result=(|| {
            if indices.iter().any(|&i|i>=self.pivots.len()) { return Err(fail("Pivot not found")); }
            let mut pending=indices.iter().copied().collect::<BTreeSet<_>>();
            while !pending.is_empty() {
                let index=pending.iter().find(|&&i|!pending.iter().any(|&other|depends(&self.pivots[i],&self.pivots[other]))).copied().ok_or_else(||fail("Cyclic pivot sources"))?;
                self.refresh_pivot_inner(index)?; pending.remove(&index);
            }
            Ok(())
        })(); result.map_err(|e|rollback(e,&before,self))
    }

    fn refresh_pivot_inner(&mut self, index: usize) -> Result<(), Error> {
        let old=self.pivots.get(index).cloned().ok_or_else(||fail("Pivot not found"))?;
        let (data,prepared,spec)=if !old.spec.manual_groups.is_empty(){let data=source_data(self,&old.spec.source,old.spec.range).map_err(|error|match error {Error::Corrupt(message) if message=="Headers must be nonempty and unique"=>fail("Manual pivot refresh requires unique source headers; duplicate headers are ambiguous"),error=>error})?;let mut spec=old.spec.clone();rebind_manual_spec(&old.snapshot,&data,&mut spec)?;let prepared=prepare(&data,&spec)?;(data,prepared,spec)}else{let (data,prepared)=snapshot_prepared(self,&old.spec)?;(data,prepared,old.spec.clone())};let mut foreign=old.foreign.clone();if let Some(f)=&mut foreign {let old_prepared=prepare(&old.snapshot,&old.spec)?;remap_foreign_fields(f,&old_prepared,&prepared,&old.spec,&spec)?;}
        let prepared=if let Some(f)=&foreign{prepare_with_exclusions(&data,&spec,&f.excluded)?}else{prepared};let table=summary_prepared(&prepared,&spec,foreign.as_ref())?;
        guard(self,index,&old,&table)?;let origin=old.foreign.as_ref().map_or((1,1),|f|f.origin);let extent=extent(&old)?;
        let target = self.sheet_names().iter().position(|n| n == &spec.target).ok_or_else(|| fail("Pivot sheet is missing"))? as u32;
        write_at(self,target,&table,extent,origin)?;
        if let Some(f)=&mut foreign {f.dirty=true;f.extent=(table.len(),table[0].len());}
        self.pivots[index].spec=spec;
        self.pivots[index].foreign=foreign;
        self.pivots[index].snapshot = data;
        Ok(())
    }

    pub fn configure_pivot(&mut self,index:usize,mut spec:PivotSpec) -> Result<(),Error> {
        let before=crate::history::WorkbookSnapshot::capture(self);
        let result=(|| {
            normalize_spec(&mut spec)?;
            let old=self.pivots.get(index).ok_or_else(||fail("Pivot not found"))?;
            if old.foreign.is_some()&&spec.numeric_group.is_some(){return Err(fail("Numeric grouping is supported only for PureOffice-created pivots; create a new pivot from source data"));}
            if old.foreign.is_some()&&old.spec.manual_groups.is_empty()&&!spec.manual_groups.is_empty(){return Err(fail("Manual grouping is supported only for recognized discrete-group pivots; create a new pivot from source data"));}
            if old.foreign.is_some()&&spec.date_group.as_ref().is_some_and(|group|group.units.iter().any(|unit|is_time_unit(*unit))){return Err(fail("Date and time grouping is supported only for new PureOffice pivots; create a new pivot from source data"));}
            if old.foreign.is_some()&&spec.date_group.as_ref().is_some_and(|group|group.day_interval>1){return Err(fail("Every-N-days grouping is supported only for new PureOffice pivots; create a new pivot from source data"));}
            if !spec.target.is_empty() && spec.target!=old.spec.target { return Err(fail("A pivot must stay on its output sheet")); }
            spec.target=old.spec.target.clone();
            let (data,prepared)=snapshot_prepared(self,&spec)?;let mut foreign=old.foreign.clone();if let Some(f)=&mut foreign {if spec.values!=old.spec.values {f.captions.clear();f.data_formats.clear();}
                if spec.source!=old.spec.source||spec.range!=old.spec.range {f.excluded.clear();f.formats.clear();f.field_captions.clear();}else{let old_prepared=prepare(&old.snapshot,&old.spec)?;remap_foreign_fields(f,&old_prepared,&prepared,&old.spec,&spec)?;}}
            let prepared=if let Some(f)=&foreign{prepare_with_exclusions(&data,&spec,&f.excluded)?}else{prepared};let table=summary_prepared(&prepared,&spec,foreign.as_ref())?;let origin=foreign.as_ref().map_or((1,1),|f|f.origin);let extent=extent(old)?;
            let candidate=Pivot {part:old.part.clone(),spec:spec.clone(),snapshot:data.clone(),foreign:foreign.clone(),auto_fit_widths:if old.foreign.is_none(){old.auto_fit_widths.clone()}else{PivotAutoFitWidths::default()}};guard(self,index,&candidate,&table)?;let mut pivots=self.pivots.clone();pivots[index]=candidate;let mut remaining=(0..pivots.len()).collect::<BTreeSet<_>>();while !remaining.is_empty() {let i=remaining.iter().find(|&&i|!remaining.iter().any(|&j|depends(&pivots[i],&pivots[j]))).copied().ok_or_else(||fail("A pivot cannot depend on its own output"))?;remaining.remove(&i);}
            let target=self.sheet_names().iter().position(|n|n==&spec.target).ok_or_else(||fail("Pivot sheet is missing"))? as u32;
            write_at(self,target,&table,extent,origin)?;
            if let Some(f)=&mut foreign {f.dirty=true;f.extent=(table.len(),table[0].len());}
            self.pivots[index].spec=spec; self.pivots[index].snapshot=data;self.pivots[index].foreign=foreign; Ok(())
        })();
        result.map_err(|e|rollback(e,&before,self))
    }

    pub fn remove_pivot(&mut self,index:usize,keep_values:bool) -> Result<(),Error> {
        let before=crate::history::WorkbookSnapshot::capture(self);
        let result=(|| {
            let p=self.pivots.get(index).ok_or_else(||fail("Pivot not found"))?;
            if !keep_values {
                if self.pivots.iter().enumerate().any(|(i,other)|i!=index && other.spec.source==p.spec.target) { return Err(fail("Another pivot uses this output; convert it to values instead")); }
                let target=self.sheet_names().iter().position(|n|n==&p.spec.target).ok_or_else(||fail("Pivot sheet is missing"))? as u32;
                write_at(self,target,&[vec![Value::Null]],extent(p)?,p.foreign.as_ref().map_or((1,1),|f|f.origin))?;
            }
            self.pivots.remove(index); Ok(())
        })();
        result.map_err(|e|rollback(e,&before,self))
    }
}

fn rollback(error: Error, before: &crate::history::WorkbookSnapshot, wb: &mut Workbook) -> Error {
    match before.restore(wb) {
        Ok(()) => error,
        Err(restore) => Error::Corrupt(format!("{error}; rollback failed: {restore}")),
    }
}

fn write_cells(wb: &mut Workbook, sheet: u32, rows: &[Vec<Value>], old: (usize,usize)) -> Result<(),Error> {
    write_at(wb,sheet,rows,old,(1,1))
}
fn write_at(wb:&mut Workbook,sheet:u32,rows:&[Vec<Value>],old:(usize,usize),origin:(i32,i32))->Result<(),Error> {
    if origin.0<1||origin.1<1||i64::from(origin.0)+rows.len().max(old.0) as i64-1>1048576||i64::from(origin.1)+rows[0].len().max(old.1) as i64-1>16384 {return Err(fail("Pivot output exceeds worksheet bounds"));}
    let model=wb.model.get_model();
    for r in 0..rows.len() { for c in 0..rows[0].len() {
        if r<old.0 && c<old.1 { continue; }
        let (row,col)=(r as i32+origin.0,c as i32+origin.1);
        if !matches!(model.get_cell_value_by_index(sheet,row,col).map_err(Error::Corrupt)?,calc::cell::CellValue::None) || model.get_cell_formula(sheet,row,col).map_err(Error::Corrupt)?.is_some() { return Err(fail(&format!("Pivot expansion would overwrite {}{row} outside its previous output",column_name(col)))); }
    } }
    wb.model.pause_evaluation();
    let result = (|| {
        for r in 0..rows.len().max(old.0) { for c in 0..rows[0].len().max(old.1) {
            if (r>=old.0 || c>=old.1) && (r>=rows.len() || c>=rows[0].len()) { continue; }
            let value = rows.get(r).and_then(|row| row.get(c)).unwrap_or(&Value::Null);
            let input = match value { Value::String(s) => format!("'{s}"), Value::Null => String::new(), _ => value.to_string() };
            wb.model.set_user_input(sheet, r as i32+origin.0, c as i32+origin.1, &input).map_err(Error::Corrupt)?;
        } } Ok(())
    })(); wb.model.resume_evaluation(); wb.model.evaluate(); result
}

pub fn read(pkg: &Package,model:&UserModel<'_>) -> Vec<Pivot> {
    let mut pivots=read_parts(pkg);restore_auto_fit_widths(pkg,model,&mut pivots);pivots
}
fn read_parts(pkg:&Package)->Vec<Pivot> {let mut owned=read_manifest(pkg);let (imported,_)=foreign::read(pkg);for p in imported {if !owned.iter().any(|o|o.part==p.part) {owned.push(p);}}owned}
pub fn auto_fit_width_matches(a:f64,b:f64)->bool { a.is_finite()&&b.is_finite()&&a>=0.&&b>=0.&&a.to_bits().abs_diff(b.to_bits())<=4 }
#[derive(Clone,Copy)]
struct ColumnBand {min:u32,max:u32,width:Option<f64>,best_fit:bool}
fn column_bands(sheet_xml:&str)->Option<Vec<ColumnBand>> {
    let root=xml::parse(sheet_xml)?;let cols=root.children.iter().filter(|node|node.name=="cols").collect::<Vec<_>>();if cols.len()>1{return None;}let Some(cols)=cols.first() else{return Some(vec![])};let mut bands=Vec::new();
    for node in &cols.children {if node.name!="col"||!node.children.is_empty(){return None;}let min=node.attr("min")?.parse::<u32>().ok()?;let max=node.attr("max")?.parse::<u32>().ok()?;if min==0||min>max||max>16_384{return None;}let width=node.attr("width").and_then(|value|value.parse::<f64>().ok());bands.push(ColumnBand {min,max,width,best_fit:matches!(node.attr("bestFit"),Some("1"|"true"))});}
    let mut ordered=bands.iter().map(|band|(band.min,band.max)).collect::<Vec<_>>();ordered.sort_unstable();if ordered.windows(2).any(|pair|pair[0].1>=pair[1].0){return None;}Some(bands)
}
fn output_width(pivot:&Pivot)->Option<u32> {let table=summarize(&pivot.snapshot,&pivot.spec).ok()?;let width=u32::try_from(table.first()?.len()).ok()?;(width>0&&width<=16_384).then_some(width)}
fn restore_auto_fit_widths(pkg:&Package,model:&UserModel<'_>,pivots:&mut [Pivot]) {
    let Some(main)=pkg.main_part() else{return};let sheets=crate::preserve::sheet_parts(pkg,&main);let mut ownership=BTreeMap::<(String,u32),usize>::new();let mut locations=vec![None;pivots.len()];
    for (index,pivot) in pivots.iter().enumerate().filter(|(_,pivot)|pivot.foreign.is_none()) {let Some(width)=output_width(pivot) else{continue};let Some((_,part))=sheets.iter().find(|(name,_)|name==&pivot.spec.target) else{continue};let Some(sheet)=sheets.iter().position(|(name,_)|name==&pivot.spec.target) else{continue};locations[index]=Some((part.clone(),sheet as u32,width));for column in 1..=width{*ownership.entry((part.clone(),column)).or_default()+=1;}}
    let mut parsed=BTreeMap::<String,Option<Vec<ColumnBand>>>::new();
    for (index,pivot) in pivots.iter_mut().enumerate().filter(|(_,pivot)|pivot.foreign.is_none()) {let Some((part,sheet,width))=locations[index].as_ref() else{continue};if !parsed.contains_key(part){parsed.insert(part.clone(),pkg.text(part).and_then(|xml|column_bands(&xml)));}let Some(Some(bands))=parsed.get(part) else{continue};
        for band in bands {if !band.best_fit{continue;}let Some(xml_width)=band.width.filter(|width|width.is_finite()&&*width>0.) else{continue};let start=band.min;let end=band.max.min(*width);if start>end{continue;}for column in start..=end {if ownership.get(&(part.clone(),column))!=Some(&1){continue;}let Ok(model_width)=model.get_column_width(*sheet,column as i32) else{continue};if model_width.is_finite()&&model_width>0.&&auto_fit_width_matches(xml_width*calc::COLUMN_WIDTH_FACTOR,model_width){pivot.auto_fit_widths.insert(column as i32,model_width);}}}
    }
}
fn read_manifest(pkg:&Package)->Vec<Pivot> {
    let Some(v) = pkg.text(MANIFEST).and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return vec![] };
    let Some(entries)=v.as_array() else {return vec![]};let mut part_counts=BTreeMap::new();for entry in entries {if let Some(part)=entry["part"].as_str(){*part_counts.entry(part.to_string()).or_insert(0usize)+=1;}}
    entries.iter().filter_map(|p| {
        let part=p["part"].as_str()?;if part_counts.get(part)!=Some(&1){return None;}
        let a = p["range"].as_array()?; if a.len() != 4 { return None; }
        let range = (i32::try_from(a[0].as_i64()?).ok()?, i32::try_from(a[1].as_i64()?).ok()?, i32::try_from(a[2].as_i64()?).ok()?, i32::try_from(a[3].as_i64()?).ok()?);
        let index=|v:&Value|usize::try_from(v.as_u64()?).ok();
        let (rows,columns,values,filters)=if p.get("version").is_some() {
            if !matches!(p["version"].as_u64(),Some(2..=9)) { return None; }
            if p["version"].as_u64()!=Some(8)&&p.get("manual_group").is_some()||p["version"].as_u64()!=Some(9)&&p.get("manual_groups").is_some(){return None;}
            let fields=|v:&Value|v.as_array()?.iter().map(index).collect::<Option<Vec<_>>>();
            let values=p["values"].as_array()?.iter().map(|v|Some(PivotValue { field:index(&v["field"])?,aggregate:Aggregate::of(v["aggregate"].as_str()?)? })).collect::<Option<Vec<_>>>()?;
            let filters=p["filters"].as_array()?.iter().map(|v|Some(PivotFilter { field:index(&v["field"])?,included:if v["included"].is_null() { None } else { Some(v["included"].as_array()?.clone()) } })).collect::<Option<Vec<_>>>()?;
            (fields(&p["rows"])?,fields(&p["columns"])?,values,filters)
        } else { (vec![index(&p["row"])?],index(&p["column"]).into_iter().collect(),vec![PivotValue { field:index(&p["value"])?,aggregate:Aggregate::of(p["aggregate"].as_str()?)? }],vec![]) };
        if p["version"].as_u64()==Some(4)&&p.get("date_group").is_some_and(|v|!v.is_null()){return None;}
        let date_group=match p["version"].as_u64() {
            Some(3)=>{let v=p.get("date_group")?;if v.is_null(){None}else{Some(parse_date_group(v,3)?)}},
            Some(5)=>{let allowed=["version","part","source","target","range","rows","columns","values","filters","date_group","snapshot"];if p.as_object()?.keys().any(|key|!allowed.contains(&key.as_str()))||p.get("numeric_group").is_some(){return None;}let group=parse_date_group(p.get("date_group")?,5)?;if !group.units.contains(&DateUnit::Days){return None;}Some(group)},
            Some(6)=>{let allowed=["version","part","source","target","range","rows","columns","values","filters","date_group","snapshot"];if p.as_object()?.keys().any(|key|!allowed.contains(&key.as_str()))||p.get("numeric_group").is_some(){return None;}Some(parse_date_group(p.get("date_group")?,6)?)},
            Some(7)=>{let allowed=["version","part","source","target","range","rows","columns","values","filters","date_group","snapshot"];if p.as_object()?.keys().any(|key|!allowed.contains(&key.as_str()))||p.get("numeric_group").is_some(){return None;}let group=parse_date_group(p.get("date_group")?,7)?;if !group.units.iter().any(|unit|is_time_unit(*unit)){return None;}Some(group)},
            Some(8)=>{let allowed=["version","part","source","target","range","rows","columns","values","filters","snapshot","manual_group"];if p.as_object()?.keys().any(|key|!allowed.contains(&key.as_str()))||p.get("date_group").is_some()||p.get("numeric_group").is_some(){return None;}None},
            Some(9)=>{let allowed=["version","part","source","target","range","rows","columns","values","filters","snapshot","manual_groups"];if p.as_object()?.keys().any(|key|!allowed.contains(&key.as_str()))||p.get("date_group").is_some()||p.get("numeric_group").is_some(){return None;}None},
            _=>None,
        };
        let numeric_group=if p["version"].as_u64()==Some(4) {Some(parse_numeric_group(p.get("numeric_group")?)?)}else{None};
        if p.get("version").is_none()&&(p.get("manual_group").is_some()||p.get("manual_groups").is_some()){return None;}
        if p["version"].as_u64()==Some(4)&&date_group.is_some()||matches!(p["version"].as_u64(),Some(5..=8))&&numeric_group.is_some(){return None;}
        let manual_groups=match p["version"].as_u64(){Some(8)=>vec![parse_manual_group(p.get("manual_group")?)?],Some(9)=>p.get("manual_groups")?.as_array()?.iter().map(parse_manual_group).collect::<Option<Vec<_>>>()?,_=>vec![]};
        let mut spec=PivotSpec { source:p["source"].as_str()?.into(),target:p["target"].as_str()?.into(),range,rows,columns,values,filters,date_group,numeric_group,manual_groups };
        normalize_spec(&mut spec).ok()?;
        let snapshot: Vec<Vec<Value>> = serde_json::from_value(p["snapshot"].clone()).ok()?;
        validate(&snapshot, &spec).ok()?;
        let part = p["part"].as_str()?.to_string(); if !pkg.has(&part) || owned_id(&part).is_none() { return None; }
        Some(Pivot { part, spec, snapshot,foreign:None,auto_fit_widths:PivotAutoFitWidths::default() })
    }).collect()
}
pub(super) fn manifest_claims(pkg:&Package)->(BTreeSet<String>,BTreeSet<String>,bool) {
    let valid=read_manifest(pkg).into_iter().map(|pivot|pivot.part).collect::<BTreeSet<_>>();if !pkg.has(MANIFEST){return (valid,BTreeSet::new(),false);}
    let Some(text)=pkg.text(MANIFEST) else {return (valid,BTreeSet::new(),true)};let Ok(value)=serde_json::from_str::<Value>(&text) else {return (valid,BTreeSet::new(),true)};let Some(entries)=value.as_array() else {return (valid,BTreeSet::new(),true)};
    let mut invalid=BTreeSet::new();let mut unlocatable=false;for entry in entries {if let Some(part)=entry.get("part").and_then(Value::as_str){if !valid.contains(part){invalid.insert(part.to_string());}}else{unlocatable=true;}}
    (valid,invalid,unlocatable)
}
fn parse_date_group(v:&Value,version:u64)->Option<DateGrouping> {
    if version==5&&v.as_object()?.len()!=3{return None;}
    if version==6 {let allowed=["field","units","bounds","day_interval"];let object=v.as_object()?;if object.len()!=4||object.keys().any(|key|!allowed.contains(&key.as_str())){return None;}}
    if version==7 {let allowed=["field","units","bounds_seconds"];let object=v.as_object()?;if object.len()!=3||object.keys().any(|key|!allowed.contains(&key.as_str())){return None;}}
    let field=usize::try_from(v.get("field")?.as_u64()?).ok()?;
    let units=v.get("units")?.as_array()?.iter().map(|u|match u.as_str()? {"years"=>Some(DateUnit::Years),"quarters"=>Some(DateUnit::Quarters),"months"=>Some(DateUnit::Months),"days" if version>=5=>Some(DateUnit::Days),"hours" if version==7=>Some(DateUnit::Hours),"minutes" if version==7=>Some(DateUnit::Minutes),"seconds" if version==7=>Some(DateUnit::Seconds),_=>None}).collect::<Option<Vec<_>>>()?;
    let bounds=if version==7 {let value=v.get("bounds_seconds")?;if value.is_null(){None}else{let a=value.as_array()?;if a.len()!=2{return None;}Some(DateBounds::Seconds((a[0].as_i64()?,a[1].as_i64()?)))}}else if v.get("bounds")?.is_null(){None}else{let a=v["bounds"].as_array()?;if a.len()!=2{return None;}Some(DateBounds::Days((i32::try_from(a[0].as_i64()?).ok()?,i32::try_from(a[1].as_i64()?).ok()?)))};
    let day_interval=if version==6 {u16::try_from(v.get("day_interval")?.as_u64()?).ok()?}else{1};
    if version==6&&(!(2..=32767).contains(&day_interval)||units.as_slice()!=[DateUnit::Days]){return None;}
    if version==7&&(!units.iter().any(|unit|is_time_unit(*unit))||day_interval!=1){return None;}
    Some(DateGrouping {field,units,bounds,day_interval})
}
fn parse_numeric_group(v:&Value)->Option<NumericGrouping> {
    Some(NumericGrouping {field:usize::try_from(v.get("field")?.as_u64()?).ok()?,interval:v.get("interval")?.as_str()?.into(),start:if v.get("start")?.is_null(){None}else{Some(v["start"].as_str()?.into())},end:if v.get("end")?.is_null(){None}else{Some(v["end"].as_str()?.into())}})
}
fn parse_manual_group(v:&Value)->Option<ManualGrouping> {
    let object=v.as_object()?;if object.len()!=2||object.keys().any(|key|!matches!(key.as_str(),"field"|"groups")){return None;}
    let groups=v.get("groups")?.as_array()?.iter().map(|group|{let object=group.as_object()?;if object.len()!=2||object.keys().any(|key|!matches!(key.as_str(),"name"|"members")){return None;}Some(ManualGroup {name:group.get("name")?.as_str()?.into(),members:group.get("members")?.as_array()?.clone()})}).collect::<Option<Vec<_>>>()?;
    Some(ManualGrouping {field:usize::try_from(v.get("field")?.as_u64()?).ok()?,groups})
}
fn owned_id(part:&str) -> Option<&str> { part.strip_prefix("xl/pivotTables/pureofficePivot").and_then(|s|s.strip_suffix(".xml")).filter(|s|!s.is_empty() && s.bytes().all(|b|b.is_ascii_digit())) }

fn remove_deleted(pkg:&mut Package,keep:&BTreeSet<&str>) {
    let old=read_parts(pkg); let Some(main)=pkg.main_part() else { return };
    for p in old.iter().filter(|p|!keep.contains(p.part.as_str())) {
        let id=owned_id(&p.part);let cache=id.map(|id|format!("xl/pivotCache/pureofficeCache{id}.xml"));let records=id.map(|id|format!("xl/pivotCache/pureofficeRecords{id}.xml"));
        pkg.remove(&p.part); pkg.remove(&pureoffice_opc::rels_name(&p.part));
        let sources=pkg.parts.iter().filter(|(n,_)|n.ends_with(".xml")).map(|(n,_)|n.clone()).collect::<Vec<_>>();
        for source in &sources { let mut rels=pkg.rels(source); let len=rels.len(); rels.retain(|r|r.target!=p.part); if len!=rels.len() { pkg.set_rels(source,&rels); } }
        if p.foreign.is_some() {continue;}let (Some(cache),Some(records))=(cache,records) else {continue;};
        if sources.iter().any(|s|s!=&main && pkg.rels(s).iter().any(|r|r.target==cache)) { continue; }
        let mut rels=pkg.rels(&main); let removed=rels.iter().filter(|r|r.target==cache).map(|r|r.id.clone()).collect::<BTreeSet<_>>(); rels.retain(|r|r.target!=cache); pkg.set_rels(&main,&rels);
        if let Some(book)=pkg.text(&main) && let Some(root)=xml::parse(&book) && let Some(caches)=root.child("pivotCaches") {
            let body=caches.children.iter().filter(|n|!n.attr("id").is_some_and(|id|removed.contains(id))).map(|n|&book[n.span.0..n.span.1]).collect::<String>();
            let node=(!body.is_empty()).then(||format!("<pivotCaches>{body}</pivotCaches>"));
            pkg.put(&main,crate::preserve::set_child(&book,"pivotCaches",crate::preserve::BOOK_ORDER,node.as_deref()),None);
        }
        pkg.remove(&cache); pkg.remove(&pureoffice_opc::rels_name(&cache)); pkg.remove(&records);
    }
}
fn set_attr(attrs:&mut Vec<(String,String)>,name:&str,value:Option<String>) {
    attrs.retain(|(key,_)|key.rsplit(':').next()!=Some(name));if let Some(value)=value{attrs.push((name.into(),value));}
}
fn render_col(attrs:&[(String,String)])->String {format!("<col{}/>",attrs.iter().map(|(key,value)|format!(" {key}=\"{}\"",esc(value).replace('"',"&quot;"))).collect::<String>())}
fn patch_best_fit(pkg:&mut Package,part:&str,updates:&BTreeMap<u32,bool>,model_sheet:u32,model:&UserModel<'_>) {
    if updates.is_empty(){return;}let Some(sheet_xml)=pkg.text(part) else{return};let Some(root)=xml::parse(&sheet_xml) else{return};let cols=root.children.iter().filter(|node|node.name=="cols").collect::<Vec<_>>();if cols.len()!=1{return;}let Some(bands)=column_bands(&sheet_xml) else{return};let cols=cols[0];let mut coverage=BTreeMap::<u32,usize>::new();for band in &bands{for column in band.min..=band.max{if updates.contains_key(&column){*coverage.entry(column).or_default()+=1;}}}
    let mut replacements=Vec::<(usize,usize,String)>::new();
    for (node,band) in cols.children.iter().zip(&bands){let mut segments=Vec::<(u32,u32,Option<bool>)>::new();let mut start=band.min;let mut state=None;for column in band.min..=band.max{let mut next=if coverage.get(&column)==Some(&1){updates.get(&column).copied()}else{None};if next==Some(true){let xml_px=band.width.filter(|width|width.is_finite()&&*width>0.).map(|width|width*calc::COLUMN_WIDTH_FACTOR);let model_px=model.get_column_width(model_sheet,column as i32).ok();if !xml_px.zip(model_px).is_some_and(|(xml,actual)|actual.is_finite()&&actual>0.&&auto_fit_width_matches(xml,actual)){next=None;}}
            if column==band.min{state=next;}else if next!=state{segments.push((start,column-1,state));start=column;state=next;}}
        segments.push((start,band.max,state));if segments.iter().all(|(_,_,value)|value.is_none()){continue;}let mut rendered=String::new();for (min,max,value) in segments{let mut attrs=node.attrs.clone();set_attr(&mut attrs,"min",Some(min.to_string()));set_attr(&mut attrs,"max",Some(max.to_string()));if let Some(mark)=value{set_attr(&mut attrs,"bestFit",mark.then(||"1".into()));}rendered.push_str(&render_col(&attrs));}replacements.push((node.span.0,node.span.1,rendered));}
    if replacements.is_empty(){return;}let mut updated=sheet_xml;for (start,end,replacement) in replacements.into_iter().rev(){updated.replace_range(start..end,&replacement);}pkg.put(part,updated,None);
}
fn apply_best_fit_widths(pkg:&mut Package,wb:&Workbook,previous:&[Pivot]) {
    let Some(main)=pkg.main_part() else{return};let sheets=crate::preserve::sheet_parts(pkg,&main);let mut updates=BTreeMap::<String,BTreeMap<u32,bool>>::new();let mut owner_counts=BTreeMap::<(String,u32),usize>::new();
    for pivot in wb.pivots.iter().filter(|pivot|pivot.foreign.is_none()){let Some(width)=output_width(pivot) else{continue};let Some((_,part))=sheets.iter().find(|(name,_)|name==&pivot.spec.target) else{continue};for column in 1..=width{*owner_counts.entry((part.clone(),column)).or_default()+=1;}}
    for pivot in previous.iter().filter(|pivot|pivot.foreign.is_none()){let Some(width)=output_width(pivot) else{continue};let Some((_,part))=sheets.iter().find(|(name,_)|name==&pivot.spec.target) else{continue};let update=updates.entry(part.clone()).or_default();for column in 1..=width{update.insert(column,false);}}
    for pivot in wb.pivots.iter().filter(|pivot|pivot.foreign.is_none()){let Some(width)=output_width(pivot) else{continue};let Some((_,part))=sheets.iter().find(|(name,_)|name==&pivot.spec.target) else{continue};let sheet=sheets.iter().position(|(name,_)|name==&pivot.spec.target).unwrap() as u32;let update=updates.entry(part.clone()).or_default();for column in 1..=width{let marked=owner_counts.get(&(part.clone(),column))==Some(&1)&&pivot.auto_fit_widths.get(column as i32).is_some_and(|witness|wb.model.get_column_width(sheet,column as i32).is_ok_and(|actual|auto_fit_width_matches(witness,actual)));update.insert(column,marked);}for (column,_) in pivot.auto_fit_widths.iter(){if column>0&&column as u32>width{update.insert(column as u32,false);}}}
    for (part,marks) in updates {let Some(sheet)=sheets.iter().position(|(_,candidate)|candidate==&part) else{continue};patch_best_fit(pkg,&part,&marks,sheet as u32,&wb.model);}
}
fn relate(pkg: &mut Package, source: &str, target: &str, kind: &str) -> String {
    let mut rels = pkg.rels(source);
    if let Some(r) = rels.iter().find(|r| r.target == target && r.short_kind() == kind) { return r.id.clone(); }
    let id = next_rel_id(&rels); rels.push(Rel { id:id.clone(), kind:format!("{REL}/{kind}"), target:target.into(), external:false }); pkg.set_rels(source,&rels); id
}
pub fn apply(pkg: &mut Package, wb: &Workbook) {
    let previous=read_manifest(pkg);let known=read_parts(pkg).into_iter().map(|p|p.part).collect::<BTreeSet<_>>();
    if known.is_empty() && wb.pivots.is_empty() { return; }
    let mut manifest=pkg.text(MANIFEST).and_then(|s|serde_json::from_str::<Value>(&s).ok()).and_then(|v|v.as_array().cloned()).unwrap_or_default().into_iter().filter(|p|!p["part"].as_str().is_some_and(|part|known.contains(part) || wb.pivots.iter().any(|p|p.part==part))).collect::<Vec<_>>();
    remove_deleted(pkg,&wb.pivots.iter().map(|p|p.part.as_str()).collect());
    if wb.pivots.is_empty() { if manifest.is_empty() { pkg.remove(MANIFEST); } else { pkg.put(MANIFEST,json!(manifest).to_string(),Some("application/json")); }apply_best_fit_widths(pkg,wb,&previous); return; }
    let Some(main) = pkg.main_part() else { return };
    let sheets = crate::preserve::sheet_parts(pkg,&main);
    for p in &wb.pivots {
        if p.foreign.as_ref().is_some_and(|f|!f.dirty) {continue;}
        let Some((_, target)) = sheets.iter().find(|(n,_)| n == &p.spec.target) else { continue };
        let Ok(prepared)=prepare_with_exclusions(&p.snapshot,&p.spec,p.foreign.as_ref().map(|f|f.excluded.as_slice()).unwrap_or_default()) else {continue};let Ok(table)=summary_prepared(&prepared,&p.spec,p.foreign.as_ref()) else {continue};
        let id=if p.foreign.is_some() {format!("Imported_{}",p.part.bytes().map(|b|format!("{b:02x}")).collect::<String>())}else{owned_id(&p.part).unwrap_or("1").into()};
        let cache = format!("xl/pivotCache/pureofficeCache{id}.xml"); let records = format!("xl/pivotCache/pureofficeRecords{id}.xml");
        let rid = relate(pkg,&main,&cache,"pivotCacheDefinition");
        let rec_id = relate(pkg,&cache,&records,"pivotCacheRecords");let mut rels=pkg.rels(&p.part);rels.retain(|r|r.short_kind()!="pivotCacheDefinition");pkg.set_rels(&p.part,&rels);relate(pkg,&p.part,&cache,"pivotCacheDefinition"); relate(pkg,target,&p.part,"pivotTable");
        let Some(mut book) = pkg.text(&main) else { continue };
        let root = xml::parse(&book); let existing = root.as_ref().and_then(|n| n.child("pivotCaches"));
        let cache_id = existing.and_then(|n| n.children.iter().find(|n| n.attr("id") == Some(rid.as_str()))).and_then(|n| n.attr("cacheId")).and_then(|s| s.parse::<u32>().ok()).unwrap_or_else(|| {let used=existing.into_iter().flat_map(|n|&n.children).filter_map(|n|n.attr("cacheId").and_then(|s|s.parse::<u32>().ok())).collect::<BTreeSet<_>>();(1..=u32::MAX).find(|id|!used.contains(id)).unwrap_or(0)});
        if !existing.is_some_and(|n| n.children.iter().any(|n| n.attr("id") == Some(rid.as_str()))) {
            let entry = format!("<pivotCache cacheId=\"{cache_id}\" xmlns:r=\"{REL}\" r:id=\"{rid}\"/>");
            let body = existing.map(|n| n.children.iter().map(|c| &book[c.span.0..c.span.1]).collect::<String>()).unwrap_or_default();
            book = crate::preserve::set_child(&book,"pivotCaches", &["fileVersion","fileSharing","workbookPr","workbookProtection","bookViews","sheets","functionGroups","externalReferences","definedNames","calcPr","oleSize","customWorkbookViews","pivotCaches","smartTagPr","smartTagTypes","webPublishing","fileRecoveryPr","webPublishObjects","extLst"],Some(&format!("<pivotCaches>{body}{entry}</pivotCaches>"))); pkg.put(&main,book,None);
        }
        let (definition, rec, pivot) = if prepared.group.is_some()||prepared.numeric_group.is_some()||!prepared.manual_groups.is_empty(){native_grouped(p,cache_id,&rec_id,&table,&prepared)}else{native_standard(p,cache_id,&rec_id,&table)};let definition=if p.foreign.is_some() {foreign::merge_root(foreign::cache_text(pkg,&p.part).as_deref(),&definition,false)}else{definition};
        pkg.put(&cache,definition,Some("application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml"));
        pkg.put(&records,rec,Some("application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheRecords+xml"));
        let pivot=if p.foreign.is_some() {foreign::merge_root(pkg.text(&p.part).as_deref(),&pivot,true)}else{pivot};pkg.put(&p.part,pivot,Some("application/vnd.openxmlformats-officedocument.spreadsheetml.pivotTable+xml"));
        if p.foreign.is_some() {continue;}
        let s = &p.spec;let has_time=s.date_group.as_ref().is_some_and(|g|g.units.iter().any(|unit|is_time_unit(*unit)));let version=if !s.manual_groups.is_empty(){9}else if has_time{7}else if s.numeric_group.is_some(){4}else if s.date_group.as_ref().is_some_and(|g|g.day_interval>1){6}else if s.date_group.as_ref().is_some_and(|g|g.units.contains(&DateUnit::Days)){5}else if s.date_group.is_some(){3}else{2};let mut entry=json!({"version":version,"part":p.part,"source":s.source,"target":s.target,"range":[s.range.0,s.range.1,s.range.2,s.range.3],"rows":s.rows,"columns":s.columns,"values":s.values.iter().map(|v|json!({"field":v.field,"aggregate":v.aggregate.name()})).collect::<Vec<_>>(),"filters":s.filters.iter().map(|f|json!({"field":f.field,"included":f.included})).collect::<Vec<_>>(),"snapshot":p.snapshot});if let Some(g)=&s.date_group {entry["date_group"]=if has_time {json!({"field":g.field,"units":g.units.iter().map(|u|u.ooxml()).collect::<Vec<_>>(),"bounds_seconds":g.bounds.and_then(|bounds|if let DateBounds::Seconds((start,end))=bounds {Some(vec![start,end])}else{None})})}else if g.day_interval>1 {json!({"field":g.field,"units":g.units.iter().map(|u|u.ooxml()).collect::<Vec<_>>(),"bounds":g.bounds.and_then(|bounds|if let DateBounds::Days((start,end))=bounds {Some(vec![start,end])}else{None}),"day_interval":g.day_interval})}else{json!({"field":g.field,"units":g.units.iter().map(|u|u.ooxml()).collect::<Vec<_>>(),"bounds":g.bounds.and_then(|bounds|if let DateBounds::Days((start,end))=bounds {Some(vec![start,end])}else{None})})};}
        if let Some(g)=&s.numeric_group {entry["numeric_group"]=json!({"field":g.field,"interval":g.interval,"start":g.start,"end":g.end});}manifest.push(entry);
        if !s.manual_groups.is_empty() {manifest.last_mut().unwrap()["manual_groups"]=json!(s.manual_groups.iter().map(|g|json!({"field":g.field,"groups":g.groups.iter().map(|group|json!({"name":group.name,"members":group.members})).collect::<Vec<_>>()})).collect::<Vec<_>>());}
    }
    if manifest.is_empty() {pkg.remove(MANIFEST);}else{pkg.put(MANIFEST,json!(manifest).to_string(),Some("application/json"));}apply_best_fit_widths(pkg,wb,&previous);
}
pub fn foreign_warnings(wb:&Workbook)->Vec<String> {foreign::warnings(wb)}
pub fn has_foreign_parts(wb:&Workbook)->bool {foreign::has_parts(wb)}
struct NativeMetadata<'a> { pivot:&'a Pivot,cache_id:u32 }
impl NativeMetadata<'_> {
    fn foreign(&self)->Option<&Foreign> {self.pivot.foreign.as_ref()}
    fn origin(&self)->(i32,i32) {self.foreign().map_or((1,1),|f|f.origin)}
    fn name(&self)->String {self.foreign().map(|f|f.name.clone()).unwrap_or_else(||format!("PureOfficePivot{}",self.cache_id))}
    fn total_caption(&self)->&str {self.foreign().map(|f|f.total_caption.as_str()).unwrap_or("总计")}
    fn row_grand(&self)->bool {self.foreign().is_none_or(|f|f.row_grand)}
    fn col_grand(&self)->bool {self.foreign().is_none_or(|f|f.col_grand)}
    fn cache_format(&self,index:usize,default:u32)->u32 {self.foreign().and_then(|f|f.formats.get(index)).copied().unwrap_or(default)}
    fn field_caption(&self,index:usize)->String {self.foreign().and_then(|f|f.field_captions.get(index)).and_then(Option::as_ref).map(|n|format!(" name=\"{}\"",esc(n))).unwrap_or_default()}
    fn hidden(&self,field:usize,value:&Value)->bool {self.foreign().is_some_and(|f|f.excluded.iter().any(|(i,items)|*i==field&&items.iter().any(|v|same_value(v,value))))}
    fn data_fields(&self,data:&[Vec<Value>])->String {self.pivot.spec.values.iter().enumerate().map(|(i,v)|{let name=self.foreign().and_then(|f|f.captions.get(i)).filter(|s|!s.is_empty()).cloned().unwrap_or_else(||caption(data,v));let format=self.foreign().and_then(|f|f.data_formats.get(i)).copied().flatten().map(|n|format!(" numFmtId=\"{n}\"")).unwrap_or_default();format!("<dataField name=\"{}\" fld=\"{}\" subtotal=\"{}\"{format} baseField=\"0\" baseItem=\"0\"/>",esc(&name),v.field,v.aggregate.name())}).collect()}
    fn location(&self,s:&PivotSpec,table:&[Vec<Value>])->String {let origin=self.origin();format!("<location ref=\"{}{}:{}{}\" firstHeaderRow=\"0\" firstDataRow=\"{}\" firstDataCol=\"{}\" rowPageCount=\"{}\" colPageCount=\"{}\"/>",column_name(origin.1),origin.0+filter_rows(s) as i32,column_name(origin.1+table[0].len() as i32-1),origin.0+table.len() as i32-1,header_rows(s),s.rows.len(),s.filters.len(),usize::from(!s.filters.is_empty()))}
}
struct NativePivotParts<'a> {field_count:usize,fields:&'a str,row_fields:&'a str,row_items:&'a str,row_item_count:usize,column_items:&'a str,page_fields:&'a str,data_fields:&'a str}
fn native_pivot_xml(meta:&NativeMetadata<'_>,table:&[Vec<Value>],parts:NativePivotParts<'_>)->String {
    let s=&meta.pivot.spec;let name=meta.name();format!("<?xml version=\"1.0\"?><pivotTableDefinition xmlns=\"{NS}\" name=\"{}\" cacheId=\"{}\" dataCaption=\"Values\" grandTotalCaption=\"{}\" dataOnRows=\"0\" dataPosition=\"{}\" compact=\"0\" compactData=\"0\" outline=\"0\" gridDropZones=\"1\" rowGrandTotals=\"{}\" colGrandTotals=\"{}\" createdVersion=\"6\" updatedVersion=\"6\" minRefreshableVersion=\"3\">{}<pivotFields count=\"{}\">{}</pivotFields><rowFields count=\"{}\">{}</rowFields><rowItems count=\"{}\">{}</rowItems>{}{}<dataFields count=\"{}\">{}</dataFields><pivotTableStyleInfo name=\"PivotStyleLight16\" showRowHeaders=\"1\" showColHeaders=\"1\" showRowStripes=\"0\" showColStripes=\"0\" showLastColumn=\"1\"/></pivotTableDefinition>",esc(&name),meta.cache_id,esc(meta.total_caption()),s.columns.len(),u8::from(meta.row_grand()),u8::from(meta.col_grand()),meta.location(s,table),parts.field_count,parts.fields,s.rows.len(),parts.row_fields,parts.row_item_count,parts.row_items,parts.column_items,parts.page_fields,s.values.len(),parts.data_fields)
}
fn native_standard(p: &Pivot, cache_id: u32, rec_id: &str, table: &[Vec<Value>]) -> (String,String,String) {
    let s = &p.spec; let data = &p.snapshot;let meta=NativeMetadata {pivot:p,cache_id};
    let mut shared = vec![BTreeMap::<String,usize>::new(); data[0].len()]; let mut values = vec![vec![]; data[0].len()];
    let mut records = String::new();
    for row in data.iter().skip(1) { records.push_str("<r>"); for (i,v) in row.iter().enumerate() {
        let n = *shared[i].entry(key(v)).or_insert_with(|| { let n=values[i].len(); values[i].push(v.clone()); n }); records.push_str(&format!("<x v=\"{n}\"/>"));
    } records.push_str("</r>"); }
    for f in &s.filters { for v in f.included.iter().flatten() { shared[f.field].entry(key(v)).or_insert_with(|| { let n=values[f.field].len(); values[f.field].push(v.clone()); n }); } }
    for (field,items) in p.foreign.iter().flat_map(|f|&f.excluded) {for v in items {shared[*field].entry(key(v)).or_insert_with(|| {let n=values[*field].len();values[*field].push(v.clone());n});}}
    let mut cache_fields=String::new(); let mut fields=String::new();
    for (i,vs) in values.iter().enumerate() {
        let items: String = vs.iter().map(|v| match v { Value::Null => "<m/>".into(), Value::String(v) if v.is_empty() => "<m/>".into(), Value::String(v) => format!("<s v=\"{}\"/>",esc(v)), Value::Bool(b) => format!("<b v=\"{}\"/>",u8::from(*b)), _ => format!("<n v=\"{v}\"/>") }).collect();
        cache_fields.push_str(&format!("<cacheField name=\"{}\" numFmtId=\"{}\"><sharedItems count=\"{}\" containsBlank=\"{}\" containsString=\"{}\" containsNumber=\"{}\" containsMixedTypes=\"1\" containsSemiMixedTypes=\"1\">{items}</sharedItems></cacheField>",esc(&label(&data[0][i])),meta.cache_format(i,0),vs.len(),u8::from(vs.iter().any(|v| v.is_null() || v.as_str()==Some(""))),u8::from(vs.iter().any(Value::is_string)),u8::from(vs.iter().any(Value::is_number))));
        let filter=s.filters.iter().find(|f|f.field==i);
        let axis=if s.rows.contains(&i) { " axis=\"axisRow\"" } else if s.columns.contains(&i) { " axis=\"axisCol\"" } else if filter.is_some() { " axis=\"axisPage\"" } else { "" };
        let flag=if s.values.iter().any(|v|v.field==i) { " dataField=\"1\"" } else { "" };
        let multiple=if filter.is_some_and(|f|f.included.is_some()) { " multipleItemSelectionAllowed=\"1\"" } else { "" };
        let items=vs.iter().enumerate().map(|(n,v)| { let hide=filter.and_then(|f|f.included.as_ref()).is_some_and(|items|!items.iter().any(|x|key(x)==key(v)))||meta.hidden(i,v); format!("<item x=\"{n}\"{}/>",if hide {" h=\"1\""} else {""}) }).collect::<String>();
        let its=if axis.is_empty() { String::new() } else { format!("<items count=\"{}\">{items}{}</items>",vs.len()+usize::from(filter.is_none()),if filter.is_none() {"<item t=\"default\"/>"} else {""}) };
        let name=meta.field_caption(i);fields.push_str(&format!("<pivotField{axis}{flag}{multiple}{name} defaultSubtotal=\"0\" subtotalTop=\"0\" compact=\"0\" outline=\"0\" showAll=\"0\">{its}</pivotField>"));
    }
    let range = format!("{}{}:{}{}",column_name(s.range.1),s.range.0,column_name(s.range.3),s.range.2);
    let def = format!("<?xml version=\"1.0\"?><pivotCacheDefinition xmlns=\"{NS}\" xmlns:r=\"{REL}\" r:id=\"{rec_id}\" recordCount=\"{}\" refreshOnLoad=\"0\" createdVersion=\"6\" refreshedVersion=\"6\" minRefreshableVersion=\"3\"><cacheSource type=\"worksheet\"><worksheetSource ref=\"{range}\" sheet=\"{}\"/></cacheSource><cacheFields count=\"{}\">{cache_fields}</cacheFields></pivotCacheDefinition>",data.len()-1,esc(&s.source),data[0].len());
    let rec = format!("<?xml version=\"1.0\"?><pivotCacheRecords xmlns=\"{NS}\" count=\"{}\">{records}</pivotCacheRecords>",data.len()-1);
    let filtered=data.iter().enumerate().filter(|(i,r)|*i==0||meta.foreign().is_none_or(|f|f.excluded.iter().all(|(field,items)|r.get(*field).is_none_or(|value|!items.iter().any(|v|same_value(v,value)))))).map(|(_,r)|r.clone()).collect::<Vec<_>>();let (rows,cols)=groups(&filtered,s,None,None,&[]);let row_grand=meta.row_grand();let col_grand=meta.col_grand();
    let axis_items=|fields:&[usize],keys:&[String]|fields.iter().zip(keys).map(|(&i,k)|format!("<x v=\"{}\"/>",shared[i][k])).collect::<String>();
    let rf=s.rows.iter().map(|i|format!("<field x=\"{i}\"/>")).collect::<String>();
    let mut ri=rows.keys().map(|k|format!("<i>{}</i>",axis_items(&s.rows,k))).collect::<String>();
    if col_grand {ri.push_str(&format!("<i t=\"grand\">{}</i>","<x/>".repeat(s.rows.len())));}
    let multi=s.values.len()>1; let mut ci=String::new();
    if !s.columns.is_empty() || multi {
        let mut cf=s.columns.iter().map(|i|format!("<field x=\"{i}\"/>")).collect::<String>(); if multi { cf.push_str("<field x=\"-2\"/>"); }
        let mut items=String::new();
        for keys in cols.keys() { for vi in 0..s.values.len() { items.push_str(&format!("<i i=\"{vi}\">{}{}</i>",axis_items(&s.columns,keys),if multi {format!("<x v=\"{vi}\"/>")} else {String::new()})); } }
        if !s.columns.is_empty()&&row_grand { for vi in 0..s.values.len() { items.push_str(&format!("<i t=\"grand\" i=\"{vi}\">{}{}</i>","<x/>".repeat(s.columns.len()),if multi {format!("<x v=\"{vi}\"/>")} else {String::new()})); } }
        ci=format!("<colFields count=\"{}\">{cf}</colFields><colItems count=\"{}\">{items}</colItems>",s.columns.len()+usize::from(multi),(cols.len()+usize::from(!s.columns.is_empty()&&row_grand))*s.values.len());
    }
    let pf=if s.filters.is_empty() { String::new() } else { format!("<pageFields count=\"{}\">{}</pageFields>",s.filters.len(),s.filters.iter().map(|f|format!("<pageField fld=\"{}\" hier=\"-1\"/>",f.field)).collect::<String>()) };
    let df=meta.data_fields(data);
    let pivot=native_pivot_xml(&meta,table,NativePivotParts {field_count:data[0].len(),fields:&fields,row_fields:&rf,row_items:&ri,row_item_count:rows.len()+usize::from(col_grand),column_items:&ci,page_fields:&pf,data_fields:&df});
    (def,rec,pivot)
}
fn native_grouped(p:&Pivot,cache_id:u32,rec_id:&str,table:&[Vec<Value>],prepared:&Prepared)->(String,String,String) {
    let s=&p.spec;let data=&p.snapshot;let raw_width=data[0].len();let logical_width=prepared.logical[0].len();let g=prepared.group.as_ref();let ng=prepared.numeric_group.as_ref();let mg=&prepared.manual_groups;let group_field=g.map(|g|g.field).or_else(||ng.map(|g|g.field)).or_else(||mg.first().map(|g|g.field)).unwrap_or(0);let meta=NativeMetadata {pivot:p,cache_id};
    let mut shared=vec![BTreeMap::<String,usize>::new();raw_width];let mut values=vec![vec![];raw_width];let mut records=String::new();
    for row in data.iter().skip(1) {records.push_str("<r>");for (i,v) in row.iter().enumerate(){let n=*shared[i].entry(key(v)).or_insert_with(||{let n=values[i].len();values[i].push(v.clone());n});records.push_str(&format!("<x v=\"{n}\"/>"));}records.push_str("</r>");}
    for filter in &s.filters {if filter.field<raw_width {for value in filter.included.iter().flatten(){shared[filter.field].entry(key(value)).or_insert_with(||{let n=values[filter.field].len();values[filter.field].push(value.clone());n});}}}
    for (field,items) in meta.foreign().into_iter().flat_map(|f|&f.excluded) {if *field<raw_width&&!g.is_some_and(|g|g.unit_fields.values().any(|i|i==field))&&ng.is_none_or(|g|g.field!=*field){for value in items {shared[*field].entry(key(value)).or_insert_with(||{let n=values[*field].len();values[*field].push(value.clone());n});}}}
    for grouping in &s.manual_groups {if grouping.field<raw_width{for value in grouping.groups.iter().flat_map(|group|&group.members){shared[grouping.field].entry(key(value)).or_insert_with(||{let n=values[grouping.field].len();values[grouping.field].push(value.clone());n});}}}
    let mut domains=values.clone();domains.resize_with(logical_width,Vec::new);
    if let Some(g)=g {for (unit,index) in &g.unit_fields {domains[*index]=g.items[unit].iter().map(|v|json!(v)).collect();}}
    if let Some(g)=ng {domains[g.field]=g.items.iter().map(|v|json!(v)).collect();}
    for g in mg {domains[g.logical_field]=g.domain.clone();}
    let mut maps=vec![BTreeMap::<String,usize>::new();logical_width];
    for (i,vs) in domains.iter().enumerate(){for (n,v) in vs.iter().enumerate(){maps[i].insert(key(v),n);}}
    let mut cache_fields=String::new();let mut fields=String::new();
    for i in 0..logical_width {
        let grouped=g.and_then(|g|g.unit_fields.iter().find(|(_,index)|**index==i).map(|(u,_)|*u));
        let numeric_group=ng.filter(|g|g.field==i);let is_base=i==group_field;let name=label(&prepared.logical[0][i]);
        if let Some(unit)=grouped {
            let g=g.unwrap();let parent=if is_base&&g.units.len()>1 {format!(" par=\"{}\"",g.unit_fields[&g.units[0]])}else{String::new()};
            let is_time_group=g.units.iter().any(|unit|is_time_unit(*unit));
            let dates=if is_base {let items=values[i].iter().map(|v|if is_time_group {let ticks=date_time_serial_to_ticks(v.as_f64().unwrap_or(f64::NAN)).unwrap();format!("<d v=\"{}\"/>",datetime_iso_from_ticks(ticks).unwrap())}else{format!("<d v=\"{}T00:00:00\"/>",iso_date(valid_date_serial(v.as_f64().unwrap_or(f64::NAN)).unwrap()))}).collect::<String>();let mixed=if is_time_group{" containsMixedTypes=\"0\" containsSemiMixedTypes=\"0\""}else{""};format!("<sharedItems count=\"{}\" containsDate=\"1\" containsString=\"0\" containsNumber=\"0\" containsBlank=\"0\"{mixed}>{items}</sharedItems>",values[i].len())}else{String::new()};
            let item_xml=g.items[&unit].iter().map(|v|format!("<s v=\"{}\"/>",esc(v))).collect::<String>();
            let fixed=s.date_group.as_ref().and_then(|d|d.bounds).is_some();let interval=if g.day_interval>1 {format!(" groupInterval=\"{}\"",g.day_interval)}else{String::new()};let (start_date,end_date)=match g.bounds {DateBounds::Days((start,end))=>(format!("{}T00:00:00",iso_date(start)),format!("{}T00:00:00",iso_date(end))),DateBounds::Seconds((start,end))=>(datetime_iso_from_ticks(start).unwrap(),datetime_iso_from_ticks(end).unwrap())};let rg=format!("<rangePr groupBy=\"{}\"{} autoStart=\"{}\" autoEnd=\"{}\" startDate=\"{}\" endDate=\"{}\"/>",unit.ooxml(),interval,u8::from(!fixed),u8::from(!fixed),start_date,end_date);
            cache_fields.push_str(&format!("<cacheField name=\"{}\" numFmtId=\"{}\"{}>{dates}<fieldGroup base=\"{}\"{parent}>{rg}<groupItems count=\"{}\">{item_xml}</groupItems></fieldGroup></cacheField>",esc(&name),meta.cache_format(i,if is_base {if is_time_group{22}else{14}}else{0}),if is_base{String::new()}else{" databaseField=\"0\"".into()},g.field,g.items[&unit].len()));
        }else if let Some(g)=numeric_group {
            let raw=values[i].iter().map(|v|format!("<n v=\"{}\"/>",v)).collect::<String>();let items=g.items.iter().map(|v|format!("<s v=\"{}\"/>",esc(v))).collect::<String>();
            let shared_items=format!("<sharedItems count=\"{}\" containsBlank=\"0\" containsString=\"0\" containsNumber=\"1\" containsMixedTypes=\"0\" containsSemiMixedTypes=\"0\">{raw}</sharedItems>",values[i].len());
            let range=format!("<rangePr groupBy=\"range\" startNum=\"{}\" endNum=\"{}\" groupInterval=\"{}\" autoStart=\"{}\" autoEnd=\"{}\"/>",g.start.text(),g.end.text(),g.interval.text(),u8::from(g.start_auto),u8::from(g.end_auto));
            cache_fields.push_str(&format!("<cacheField name=\"{}\" numFmtId=\"{}\">{shared_items}<fieldGroup base=\"{}\">{range}<groupItems count=\"{}\">{items}</groupItems></fieldGroup></cacheField>",esc(&name),meta.cache_format(i,0),i,g.items.len()));
        }else if let Some(g)=mg.iter().find(|g|g.logical_field==i) {
            let item_xml=g.domain.iter().map(typed_item_xml).collect::<String>();let discrete=domains[g.field].iter().map(|value|format!("<x v=\"{}\"/>",g.cache_positions[&key(value)])).collect::<String>();let child=mg.iter().find(|child|child.field==i).map(|child|format!(" par=\"{}\"",child.logical_field)).unwrap_or_default();cache_fields.push_str(&format!("<cacheField name=\"{}\" databaseField=\"0\"><fieldGroup base=\"{}\"{child}><discretePr count=\"{}\">{discrete}</discretePr><groupItems count=\"{}\">{item_xml}</groupItems></fieldGroup></cacheField>",esc(&name),g.field,domains[g.field].len(),g.domain.len()));
        }else{
            let vs=&values[i];let item_xml=vs.iter().map(|v|match v {Value::Null=>"<m/>".into(),Value::String(v) if v.is_empty()=>"<m/>".into(),Value::String(v)=>format!("<s v=\"{}\"/>",esc(v)),Value::Bool(b)=>format!("<b v=\"{}\"/>",u8::from(*b)),_=>format!("<n v=\"{v}\"/>")}).collect::<String>();
            let parent=mg.iter().find(|g|g.field==i).map(|g|format!("<fieldGroup par=\"{}\"/>",g.logical_field)).unwrap_or_default();cache_fields.push_str(&format!("<cacheField name=\"{}\" numFmtId=\"{}\"><sharedItems count=\"{}\" containsBlank=\"{}\" containsString=\"{}\" containsNumber=\"{}\" containsMixedTypes=\"1\" containsSemiMixedTypes=\"1\">{item_xml}</sharedItems>{parent}</cacheField>",esc(&name),meta.cache_format(i,0),vs.len(),u8::from(vs.iter().any(|v|v.is_null()||v.as_str()==Some(""))),u8::from(vs.iter().any(Value::is_string)),u8::from(vs.iter().any(Value::is_number))));
        }
        let filter=s.filters.iter().find(|f|f.field==i);let axis=if s.rows.contains(&i){" axis=\"axisRow\""}else if s.columns.contains(&i){" axis=\"axisCol\""}else if filter.is_some(){" axis=\"axisPage\""}else{""};
        let flag=if s.values.iter().any(|v|v.field==i){" dataField=\"1\""}else{""};let multiple=if filter.is_some_and(|f|f.included.is_some()){" multipleItemSelectionAllowed=\"1\""}else{""};let items=domains[i].iter().enumerate().map(|(n,v)|{let hide=filter.and_then(|f|f.included.as_ref()).is_some_and(|xs|!xs.iter().any(|x|key(x)==key(v)))||meta.hidden(i,v);format!("<item x=\"{n}\"{}/>",if hide{" h=\"1\""}else{""})}).collect::<String>();
        let default=if filter.is_none(){"<item t=\"default\"/>"}else{""};let its=if axis.is_empty(){String::new()}else{format!("<items count=\"{}\">{items}{default}</items>",domains[i].len()+usize::from(filter.is_none()))};let field_name=meta.field_caption(i);fields.push_str(&format!("<pivotField{axis}{flag}{multiple}{field_name} defaultSubtotal=\"0\" subtotalTop=\"0\" compact=\"0\" outline=\"0\" showAll=\"0\">{its}</pivotField>"));
    }
    let range=format!("{}{}:{}{}",column_name(s.range.1),s.range.0,column_name(s.range.3),s.range.2);
    let def=format!("<?xml version=\"1.0\"?><pivotCacheDefinition xmlns=\"{NS}\" xmlns:r=\"{REL}\" r:id=\"{rec_id}\" recordCount=\"{}\" refreshOnLoad=\"0\" createdVersion=\"6\" refreshedVersion=\"6\" minRefreshableVersion=\"3\"><cacheSource type=\"worksheet\"><worksheetSource ref=\"{range}\" sheet=\"{}\"/></cacheSource><cacheFields count=\"{logical_width}\">{cache_fields}</cacheFields></pivotCacheDefinition>",data.len()-1,esc(&s.source));
    let rec=format!("<?xml version=\"1.0\"?><pivotCacheRecords xmlns=\"{NS}\" count=\"{}\">{records}</pivotCacheRecords>",data.len()-1);
    let filtered=prepared.logical.iter().enumerate().filter(|(i,r)|*i==0||meta.foreign().is_none_or(|f|f.excluded.iter().all(|(field,items)|r.get(*field).is_none_or(|value|!items.iter().any(|v|same_value(v,value)))))).map(|(_,r)|r.clone()).collect::<Vec<_>>();let (rows,cols)=groups(&filtered,s,g,ng,mg);let row_grand=meta.row_grand();let col_grand=meta.col_grand();let axis_items=|fs:&[usize],ks:&[String]|fs.iter().zip(ks).map(|(&i,k)|{let date_grouped=g.is_some_and(|g|g.unit_fields.values().any(|&field|field==i));let manual_grouped=mg.iter().any(|g|g.logical_field==i);let n=if manual_grouped{k.strip_prefix("g:").and_then(|n|n.parse::<usize>().ok()).expect("prepared manual domain index is valid")}else if date_grouped||ng.is_some_and(|g|g.field==i){k.strip_prefix("g:").and_then(|n|n.parse::<usize>().ok()).unwrap_or(0)}else{maps[i][k]};format!("<x v=\"{n}\"/>")}).collect::<String>();
    let rf=s.rows.iter().map(|i|format!("<field x=\"{i}\"/>" )).collect::<String>();let mut ri=rows.keys().map(|k|format!("<i>{}</i>",axis_items(&s.rows,k))).collect::<String>();if col_grand{ri.push_str(&format!("<i t=\"grand\">{}</i>","<x/>".repeat(s.rows.len())));}
    let df=meta.data_fields(data);
    let multi=s.values.len()>1;let mut col_fields=s.columns.iter().map(|i|format!("<field x=\"{i}\"/>" )).collect::<String>();if multi{col_fields.push_str("<field x=\"-2\"/>");}
    let mut col_items=String::new();for keys in cols.keys(){for vi in 0..s.values.len(){col_items.push_str(&format!("<i i=\"{vi}\">{}{}</i>",axis_items(&s.columns,keys),if multi{format!("<x v=\"{vi}\"/>")}else{String::new()}));}}
    if !s.columns.is_empty()&&row_grand{for vi in 0..s.values.len(){col_items.push_str(&format!("<i t=\"grand\" i=\"{vi}\">{}{}</i>","<x/>".repeat(s.columns.len()),if multi{format!("<x v=\"{vi}\"/>")}else{String::new()}));}}
    let ci=if !s.columns.is_empty()||multi{format!("<colFields count=\"{}\">{col_fields}</colFields><colItems count=\"{}\">{col_items}</colItems>",s.columns.len()+usize::from(multi),(cols.len()+usize::from(!s.columns.is_empty()&&row_grand))*s.values.len())}else{String::new()};
    let pf=if s.filters.is_empty(){String::new()}else{format!("<pageFields count=\"{}\">{}</pageFields>",s.filters.len(),s.filters.iter().map(|f|format!("<pageField fld=\"{}\" hier=\"-1\"/>",f.field)).collect::<String>())};
    let pivot=native_pivot_xml(&meta,table,NativePivotParts {field_count:logical_width,fields:&fields,row_fields:&rf,row_items:&ri,row_item_count:rows.len()+usize::from(col_grand),column_items:&ci,page_fields:&pf,data_fields:&df});
    (def,rec,pivot)
}

#[cfg(test)]
#[path="pivot_foreign_fixtures.rs"]
mod foreign_fixtures;
#[cfg(test)]
mod tests {
    use super::*;
    fn spec() -> PivotSpec { PivotSpec { source:"Sheet1".into(),range:(1,1,5,3),rows:vec![0],columns:vec![1],values:vec![PivotValue { field:2,aggregate:Aggregate::Sum }],filters:vec![],date_group:None,numeric_group:None,manual_groups:vec![],target:String::new() } }
    #[test]
    fn manual_cache_exclusions_share_budget_without_filtering_rows() {
        let data=vec![vec![json!("Category"),json!("Amount")],vec![json!("East"),json!(10)]];let mut s=spec();s.rows=vec![2];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Eastern".into(),members:vec![json!("East")]}]}];let empty=prepare_with_exclusions(&data,&s,&[]).unwrap();let prepared=prepare_with_exclusions(&data,&s,&[(0,vec![json!(7)])]).unwrap();assert!(prepared.manual_groups[0].cache_positions.contains_key(&key(&json!(7))));assert_eq!(summary_prepared(&empty,&s,None).unwrap(),summary_prepared(&prepared,&s,None).unwrap());assert!(prepare_with_exclusions(&data,&s,&[(0,vec![json!({"invalid":true})])]).is_err());let values=(0..30_000).map(|value|json!(value)).collect();assert!(prepare_with_exclusions(&data,&s,&[(0,values)]).is_err_and(|error|error.to_string().contains("budget")));
    }
    #[test]
    fn manual_grouping_keeps_typed_members_unassigned_values_and_filter_cache_mapping() {
        let data=vec![vec![json!("Category"),json!("Sales"),json!("Region")],vec![json!(1),json!(10),json!("E")],vec![json!("1"),json!(20),json!("E")],vec![json!(true),json!(30),json!("W")],vec![Value::Null,json!(40),json!("W")],vec![json!("(空白)"),json!(50),json!("W")]];
        let manual=ManualGrouping {field:0,groups:vec![ManualGroup {name:"Number".into(),members:vec![json!(1.0)]},ManualGroup {name:"Boolean".into(),members:vec![json!(true)]}]};
        let filter=PivotFilter {field:0,included:Some(vec![json!(1),json!(7)])};let mut s=spec();s.rows=vec![3];s.columns=vec![2];s.values=vec![PivotValue {field:0,aggregate:Aggregate::Sum},PivotValue {field:1,aggregate:Aggregate::Sum}];s.filters=vec![filter.clone()];s.manual_groups=vec![manual.clone()];
        let prepared=prepare_fields_with_manual(&data,None,None,std::slice::from_ref(&manual),&[filter]).unwrap();assert_eq!(prepared.logical[0][3],json!("Category (Group)"));assert_eq!(prepared.logical[1][3],json!("Number"));assert_eq!(prepared.logical[2][3],json!("1"));assert_eq!(prepared.logical[3][3],json!("Boolean"));assert!(prepared.manual_groups.first().unwrap().cache_positions.contains_key(&key(&json!(7))));
        let table=summary_prepared(&prepared,&s,None).unwrap();let pivot=Pivot {part:"xl/pivotTables/pureofficePivot1.xml".into(),spec:s,snapshot:data.clone(),foreign:None,auto_fit_widths:PivotAutoFitWidths::default()};let (definition,records,_)=native_grouped(&pivot,1,"rId1",&table,&prepared);
        assert!(definition.contains("<fieldGroup par=\"3\"/>"));assert!(definition.contains("<fieldGroup base=\"0\"><discretePr count=\"6\">"));assert!(definition.contains("<groupItems count=\"6\"><s v=\"Number\"/><s v=\"Boolean\"/>"));assert!(definition.contains("<n v=\"7\"/>"));assert_eq!(records.matches("<r>").count(),5);assert_eq!(records.matches("<x v=").count(),15);
        let mut duplicate=manual.clone();duplicate.groups[1].members.push(json!(1));assert!(prepare_fields_with_manual(&data,None,None,std::slice::from_ref(&duplicate),&[]).is_err_and(|error|error.to_string().contains("only once")));
        let mut conflict=manual.clone();conflict.groups[0].name="1".into();assert!(prepare_fields_with_manual(&data,None,None,std::slice::from_ref(&conflict),&[]).is_err_and(|error|error.to_string().contains("rename")));
        let mut invalid=manual;invalid.groups[0].members.push(json!({"not":"scalar"}));assert!(prepare_fields_with_manual(&data,None,None,std::slice::from_ref(&invalid),&[]).is_err());
    }
    #[test]
    fn nested_manual_groups_serialize_complete_parent_domain_across_reopens() {
        let mut wb=Workbook::new("Nested manual cache domain");wb.fill(0,&[vec!["Category".into(),"Sales".into()],vec!["A".into(),"10".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,2,2);s.rows=vec![3];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Assigned".into(),members:vec![json!("A")]},ManualGroup {name:"Absent".into(),members:vec![json!("B")]}]},ManualGrouping {field:2,groups:vec![ManualGroup {name:"Nested assigned".into(),members:vec![json!("Assigned")]},ManualGroup {name:"Nested absent".into(),members:vec![json!("Absent")]}]}];wb.create_pivot(s.clone()).unwrap();
        let first=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let package=Package::read(&first).unwrap();let cache=xml::parse(&package.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let fields=&cache.child("cacheFields").unwrap().children;let nested=fields[3].child("fieldGroup").unwrap();let mapping=&nested.child("discretePr").unwrap().children;assert_eq!(mapping.len(),2);assert_eq!(mapping.iter().map(|item|item.attr("v")).collect::<Vec<_>>(),vec![Some("0"),Some("1")]);
        let opened=Workbook::open(&first,pureoffice_opc::FileKind::Xlsx,"Nested manual reopened").unwrap();assert_eq!(opened.pivots[0].spec.manual_groups,s.manual_groups);let second=opened.save(pureoffice_opc::FileKind::Xlsx).unwrap();let reopened=Workbook::open(&second,pureoffice_opc::FileKind::Xlsx,"Nested manual reopened twice").unwrap();assert_eq!(reopened.pivots[0].spec.manual_groups,s.manual_groups);
    }
    #[test]
    fn ordered_manual_levels_group_independent_sources_and_nested_totals() {
        let data=vec![vec![json!("Category"),json!("Region"),json!("Amount"),json!("Territory")],vec![json!("A"),json!("W"),json!(10),json!("T1")],vec![json!("B"),json!("W"),json!(20),json!("T2")],vec![json!("C"),json!("E"),json!(30),json!("T1")]];
        let levels=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Alpha".into(),members:vec![json!("A"),json!("B")]},ManualGroup {name:"Beta".into(),members:vec![json!("C")]}]},ManualGrouping {field:1,groups:vec![ManualGroup {name:"West".into(),members:vec![json!("W")]},ManualGroup {name:"East".into(),members:vec![json!("E")]}]},ManualGrouping {field:4,groups:vec![ManualGroup {name:"Consolidated".into(),members:vec![json!("Alpha")]},ManualGroup {name:"Other".into(),members:vec![json!("Beta")]}]}];
        let mut s=spec();s.rows=vec![4,6,5];s.columns.clear();s.values=vec![PivotValue {field:2,aggregate:Aggregate::Sum}];let prepared=prepare_fields_with_manual(&data,None,None,&levels,&[]).unwrap();let table=summary_prepared(&prepared,&s,None).unwrap();assert!(table.contains(&vec![json!("Alpha"),json!("Consolidated"),json!("West"),json!(30.0)]),"{table:?}");assert!(table.contains(&vec![json!("Beta"),json!("Other"),json!("East"),json!(30.0)]),"{table:?}");assert_eq!(prepared.logical[0][4],json!("Category (Group)"));assert_eq!(prepared.logical[0][5],json!("Region (Group)"));assert_eq!(prepared.logical[0][6],json!("Category (Group) (Group)"));
        let duplicate=vec![levels[0].clone(),ManualGrouping {field:0,groups:levels[1].groups.clone()}];assert!(prepare_fields_with_manual(&data,None,None,&duplicate,&[]).is_err());
    }
    #[test]
    fn manual_display_label_collision_uses_public_numeric_source_values_atomically() {
        fn base(wb:&Workbook,end:i32,name:&str)->PivotSpec {let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,end,2);s.rows=vec![2];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:name.into(),members:vec![json!(1),json!(2)]},ManualGroup {name:"Group 2".into(),members:vec![json!(3),json!(4)]}]}];s}
        let mut wb=Workbook::new("Manual display collision");wb.fill(0,&[vec!["DateSerial".into(),"Amount".into()],vec!["1".into(),"2".into()],vec!["2".into(),"3".into()],vec!["3".into(),"5".into()],vec!["4".into(),"7".into()],vec!["5".into(),"11".into()]]).unwrap();let source=wb.sheet_name(0).unwrap();let data=source_data(&wb,&source,(1,1,6,2)).unwrap();assert_eq!(data[5][0].as_f64(),Some(5.));assert_eq!(label(&data[5][0]),"5.0");assert_eq!(manual_display_label(&data[5][0]),"5");assert_eq!(wb.model.get_formatted_cell_value(0,6,1).unwrap(),"5");let mut scalars=Workbook::new("Manual scalar display");scalars.fill(0,&[vec!["Value".into()],vec!["1.25".into()],vec!["0".into()],vec!["-0".into()],vec!["TRUE".into()],vec!["".into()],vec!["(空白)".into()]]).unwrap();let scalar_source=scalars.sheet_name(0).unwrap();let scalar_data=source_data(&scalars,&scalar_source,(1,1,7,1)).unwrap();for row in [1usize,2,3,4] {let value=&scalar_data[row][0];assert_eq!(manual_display_label(value),scalars.model.get_formatted_cell_value(0,row as i32+1,1).unwrap(),"row {row} value {value}");}assert!(scalar_data[4][0].is_boolean());assert_eq!(manual_display_label(&json!(1.25)),"1.25");assert_eq!(manual_display_label(&json!(0.0)),"0");assert_eq!(manual_display_label(&json!(-0.0)),"0");assert_eq!(manual_display_label(&json!(true)),"TRUE");assert_eq!(manual_display_label(&json!(false)),"FALSE");assert_eq!(manual_display_label(&Value::Null),"(空白)");assert_eq!(manual_display_label(&json!("")),"(空白)");assert_eq!(manual_display_label(&json!("(空白)")),"(空白)");
        let mut invalid=base(&wb,6,"5");let before=wb.model.to_bytes();assert!(wb.create_pivot(invalid.clone()).unwrap_err().to_string().contains("ungrouped item label"));assert_eq!(wb.model.to_bytes(),before);assert!(wb.pivots.is_empty());
        invalid=base(&wb,6,"Group 1");wb.create_pivot(invalid).unwrap();let mut changed=wb.pivots[0].spec.clone();changed.manual_groups.first_mut().unwrap().groups[0].name="5".into();let before=wb.model.to_bytes();let pivots=wb.pivots.clone();assert!(wb.configure_pivot(0,changed).unwrap_err().to_string().contains("ungrouped item label"));assert_eq!(wb.model.to_bytes(),before);assert_eq!(wb.pivots,pivots);
        let mut refresh=Workbook::new("Manual display refresh");refresh.fill(0,&[vec!["DateSerial".into(),"Amount".into()],vec!["1".into(),"2".into()],vec!["2".into(),"3".into()],vec!["3".into(),"5".into()],vec!["4".into(),"7".into()]]).unwrap();let mut refresh_spec=base(&refresh,6,"5");refresh_spec.range=(1,1,6,2);refresh.create_pivot(refresh_spec).unwrap();refresh.model.set_user_input(0,6,1,"5").unwrap();refresh.model.set_user_input(0,6,2,"11").unwrap();let before=refresh.model.to_bytes();let pivots=refresh.pivots.clone();assert!(refresh.refresh_pivot(0).unwrap_err().to_string().contains("ungrouped item label"));assert_eq!(refresh.model.to_bytes(),before);assert_eq!(refresh.pivots,pivots);
        let mut grouped=Workbook::new("Manual grouped same label");grouped.fill(0,&[vec!["DateSerial".into(),"Amount".into()],vec!["1".into(),"2".into()],vec!["2".into(),"3".into()],vec!["3".into(),"5".into()],vec!["4".into(),"7".into()],vec!["5".into(),"11".into()]]).unwrap();let mut legal=base(&grouped,6,"Group 1");legal.manual_groups.first_mut().unwrap().groups.push(ManualGroup {name:"5".into(),members:vec![json!(5)]});grouped.create_pivot(legal).unwrap();assert_eq!(grouped.pivots.len(),1);
    }

    #[test]
    fn manual_display_collision_matrix_matches_ironcalc_general_pivot_labels() {
        for input in ["1e20","1e-9","1.2345678901234567","1.25","0","-0","TRUE","FALSE","","(空白)"] {
            let mut wb=Workbook::new("Manual General display matrix");wb.fill(0,&[vec!["Value".into(),"Amount".into()],vec!["member".into(),"1".into()],vec![input.into(),"2".into()]]).unwrap();let source=wb.sheet_name(0).unwrap();let data=source_data(&wb,&source,(1,1,3,2)).unwrap();let value=&data[2][0];let display=manual_display_label(value);let mut s=spec();s.source=source;s.range=(1,1,3,2);s.rows=vec![2];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Held".into(),members:vec![json!("member")]}]}];wb.create_pivot(s).unwrap();let pivot=&wb.pivots[0];let table=summarize(&pivot.snapshot,&pivot.spec).unwrap();let target=wb.sheet_names().iter().position(|name|name==&pivot.spec.target).unwrap() as u32;let labels=(1..=table.len() as i32).map(|row|wb.model.get_formatted_cell_value(target,row,1).unwrap()).collect::<Vec<_>>();assert!(labels.contains(&display),"pivot label mismatch for {input}: expected {display:?}, saw {labels:?}");let mut changed=wb.pivots[0].spec.clone();changed.manual_groups.first_mut().unwrap().groups[0].name=display.clone();let before=wb.model.to_bytes();let pivots=wb.pivots.clone();assert!(wb.configure_pivot(0,changed).unwrap_err().to_string().contains("ungrouped item label"),"{input}: {display}");assert_eq!(wb.model.to_bytes(),before);assert_eq!(wb.pivots,pivots);
        }
    }

    #[test]
    fn manual_group_base_field_remains_a_measure_and_report_filter_through_public_apis() {
        let data=vec![vec![json!("Category"),json!("Sales")],vec![json!(1),json!(10)],vec![json!(2),json!(20)]];let mut s=spec();s.rows=vec![2];s.columns.clear();s.values=vec![PivotValue {field:0,aggregate:Aggregate::Sum},PivotValue {field:1,aggregate:Aggregate::Sum}];s.filters=vec![PivotFilter {field:0,included:Some(vec![json!(1),json!(9)])}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"One".into(),members:vec![json!(1)]}]}];assert!(validate_spec(&data,&s).is_ok());
        let mut wb=Workbook::new("Manual base measure");wb.fill(0,&[vec!["Category".into(),"Sales".into()],vec!["1".into(),"10".into()],vec!["2".into(),"20".into()]]).unwrap();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,3,2);let index=wb.create_pivot(s).unwrap();let mut configured=wb.pivots[index].spec.clone();configured.manual_groups.first_mut().unwrap().groups[0].name="Renamed".into();wb.configure_pivot(index,configured).unwrap();assert_eq!(wb.pivots[index].spec.values.len(),2);assert_eq!(wb.pivots[index].spec.filters[0].field,0);assert_eq!(wb.pivots[index].spec.manual_groups.first().unwrap().groups[0].name,"Renamed");
    }
    #[test]
    fn manual_group_refresh_keeps_absent_definitions_and_reassigns_values() {
        let mut wb=Workbook::new("Manual refresh");wb.fill(0,&[vec!["Category".into(),"Sales".into()],vec!["A".into(),"10".into()],vec!["B".into(),"20".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,3,2);s.rows=vec![2];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Group A".into(),members:vec![json!("A")]},ManualGroup {name:"Group B".into(),members:vec![json!("B")]},ManualGroup {name:"Group C".into(),members:vec![json!("C")]}]}];wb.create_pivot(s).unwrap();let summary=|wb:&Workbook|summarize(&wb.pivots[0].snapshot,&wb.pivots[0].spec).unwrap();assert!(summary(&wb).iter().all(|row|row.first()!=Some(&json!("Group C"))));
        wb.model.set_user_input(0,2,1,"B").unwrap();wb.model.set_user_input(0,3,1,"C").unwrap();wb.refresh_pivot(0).unwrap();let refreshed=summary(&wb);assert!(refreshed.iter().all(|row|row.first()!=Some(&json!("Group A"))));assert!(refreshed.iter().any(|row|row.first()==Some(&json!("Group B"))));assert!(refreshed.iter().any(|row|row.first()==Some(&json!("Group C"))));let mut configured=wb.pivots[0].spec.clone();configured.manual_groups.first_mut().unwrap().groups[1].name="Renamed B".into();configured.manual_groups.first_mut().unwrap().groups[2].members=vec![json!("D")];wb.configure_pivot(0,configured.clone()).unwrap();let changed=summary(&wb);assert!(changed.iter().any(|row|row.first()==Some(&json!("Renamed B"))));assert!(changed.iter().any(|row|row.first()==Some(&json!("C"))));assert!(changed.iter().all(|row|row.first()!=Some(&json!("Group C"))));
        wb.model.set_user_input(0,2,1,"A").unwrap();wb.model.set_user_input(0,3,1,"D").unwrap();wb.refresh_pivot(0).unwrap();let returned=summary(&wb);assert!(returned.iter().any(|row|row.first()==Some(&json!("Group A"))));assert!(returned.iter().any(|row|row.first()==Some(&json!("Group C"))));let bytes=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let reopened=Workbook::open(&bytes,pureoffice_opc::FileKind::Xlsx,"Manual reopened").unwrap();assert_eq!(reopened.pivots[0].spec.manual_groups,wb.pivots[0].spec.manual_groups);
    }
    #[test]
    fn manual_refresh_batch_rolls_back_prior_pivot_when_new_value_conflicts_with_group_name() {
        let mut wb=Workbook::new("Manual batch rollback");wb.fill(0,&[vec!["Category".into(),"Sales".into()],vec!["A".into(),"10".into()],vec!["B".into(),"20".into()]]).unwrap();let mut ordinary=spec();ordinary.source=wb.sheet_name(0).unwrap();ordinary.range=(1,1,3,2);ordinary.rows=vec![0];ordinary.columns.clear();ordinary.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];let first=wb.create_pivot(ordinary).unwrap();let mut manual=spec();manual.source=wb.sheet_name(0).unwrap();manual.range=(1,1,3,2);manual.rows=vec![2];manual.columns.clear();manual.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];manual.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Alpha".into(),members:vec![json!("A")]}]}];let second=wb.create_pivot(manual).unwrap();assert_eq!((first,second),(0,1));let old_pivots=wb.pivots.clone();let old_model=wb.model.to_bytes();wb.model.set_user_input(0,3,1,"Alpha").unwrap();let changed_model=wb.model.to_bytes();assert!(wb.refresh_pivots(&[0,1]).is_err());assert_eq!(wb.pivots,old_pivots);assert_eq!(wb.model.to_bytes(),changed_model);assert_ne!(changed_model,old_model);
    }
    #[test]
    fn manual_group_blank_and_zero_members_keep_existing_value_identity() {
        let data=vec![vec![json!("Value")],vec![json!(-0.0)],vec![json!("")],vec![json!("0")]];let manual=ManualGrouping {field:0,groups:vec![ManualGroup {name:"Blank and zero".into(),members:vec![json!(0.0),Value::Null]}]};let prepared=prepare_fields_with_manual(&data,None,None,std::slice::from_ref(&manual),&[]).unwrap();assert_eq!(prepared.logical[1][1],json!("Blank and zero"));assert_eq!(prepared.logical[2][1],json!("Blank and zero"));assert_eq!(prepared.logical[3][1],json!("0"));
        let duplicates=ManualGrouping {field:0,groups:vec![ManualGroup {name:"A".into(),members:vec![json!(0.0),json!(-0.0)]}]};assert!(prepare_fields_with_manual(&data,None,None,std::slice::from_ref(&duplicates),&[]).is_err());let blank_duplicates=ManualGrouping {field:0,groups:vec![ManualGroup {name:"A".into(),members:vec![Value::Null,json!("")]}]};assert!(prepare_fields_with_manual(&data,None,None,std::slice::from_ref(&blank_duplicates),&[]).is_err());
    }
    #[test]
    fn manual_group_budget_preflights_expanded_cells_maps_and_logical_width() {
        let manual=ManualGrouping {field:0,groups:vec![ManualGroup {name:"A".into(),members:vec![json!("A")]}]};let make_data=|len:usize|{let mut data=Vec::with_capacity(len);data.push(vec![json!("Category"),json!("Sales")]);data.extend((1..len).map(|_|vec![json!("A"),json!(1)]));data};
        assert!(prepare_fields_with_manual(&make_data(19_998),None,None,std::slice::from_ref(&manual),&[]).is_ok());assert!(prepare_fields_with_manual(&make_data(19_999),None,None,std::slice::from_ref(&manual),&[]).is_err());let mut s=spec();s.rows=vec![2];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.manual_groups=vec![manual.clone()];assert!(validate_spec(&make_data(19_998),&s).is_ok());assert!(validate_spec(&make_data(19_999),&s).is_err());
        let headers=(0..16_384).map(|index|json!(format!("Field {index}"))).collect::<Vec<_>>();assert!(prepare_fields_with_manual(&[headers],None,None,std::slice::from_ref(&manual),&[]).is_err_and(|error|error.to_string().contains("worksheet width")));
    }
    #[test]
    fn manual_groups_manifest_v9_round_trips_twice_and_reads_v8() {
        let mut wb=Workbook::new("Manual groups");wb.fill(0,&[vec!["Category".into(),"Sales".into()],vec!["1".into(),"10".into()],vec!["2".into(),"20".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,3,2);s.rows=vec![2];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Primary".into(),members:vec![json!(1)]},ManualGroup {name:"Secondary".into(),members:vec![json!(2)]}]}];wb.create_pivot(s.clone()).unwrap();
        let first=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let pkg=Package::read(&first).unwrap();let manifest=serde_json::from_str::<Value>(&pkg.text(MANIFEST).unwrap()).unwrap();assert_eq!(manifest[0]["version"],json!(9));assert!(!manifest[0].as_object().unwrap().contains_key("date_group"));assert!(!manifest[0].as_object().unwrap().contains_key("numeric_group"));assert_eq!(manifest[0]["manual_groups"][0]["groups"][0]["members"],json!([1]));assert!(!manifest[0].as_object().unwrap().contains_key("manual_group"));
        let cache=xml::parse(&pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let fields=&cache.child("cacheFields").unwrap().children;assert_eq!(fields.len(),3);assert_eq!(fields[0].child("fieldGroup").unwrap().attr("par"),Some("2"));assert_eq!(fields[0].child("sharedItems").unwrap().children.iter().map(|item|item.attr("v")).collect::<Vec<_>>(),vec![Some("1.0"),Some("2.0")]);let discrete=fields[2].child("fieldGroup").unwrap();assert_eq!(discrete.attr("base"),Some("0"));assert_eq!(discrete.child("discretePr").unwrap().attr("count"),Some("2"));assert_eq!(discrete.child("discretePr").unwrap().children.iter().map(|item|item.attr("v")).collect::<Vec<_>>(),vec![Some("0"),Some("1")]);assert_eq!(discrete.child("groupItems").unwrap().children.len(),2);
        let records=xml::parse(&pkg.text("xl/pivotCache/pureofficeRecords1.xml").unwrap()).unwrap();assert_eq!(records.children.iter().filter(|n|n.name=="r").count(),2);assert!(records.children.iter().filter(|n|n.name=="r").all(|row|row.children.len()==2));
        let back=Workbook::open(&first,pureoffice_opc::FileKind::Xlsx,"Manual back").unwrap();assert_eq!(back.pivots[0].spec.manual_groups,s.manual_groups);let second=back.save(pureoffice_opc::FileKind::Xlsx).unwrap();let twice=Workbook::open(&second,pureoffice_opc::FileKind::Xlsx,"Manual twice").unwrap();assert_eq!(twice.pivots[0].spec.manual_groups,s.manual_groups);assert_eq!(twice.pivots[0].snapshot,back.pivots[0].snapshot);
        let mut legacy=manifest.clone();legacy[0]["version"]=json!(8);legacy[0]["manual_group"]=legacy[0]["manual_groups"][0].clone();legacy[0].as_object_mut().unwrap().remove("manual_groups");let mut legacy_pkg=Package::read(&first).unwrap();legacy_pkg.put(MANIFEST,serde_json::to_string(&legacy).unwrap(),None);let legacy_wb=Workbook::open(&legacy_pkg.write(),pureoffice_opc::FileKind::Xlsx,"Manual v8 compatibility").unwrap();assert_eq!(legacy_wb.pivots[0].spec.manual_groups,s.manual_groups);
        for (version,field) in [(7,None),(8,Some("date_group")),(8,Some("bad_group_key")),(9,Some("manual_group"))] {let mut damaged=if version==8 {legacy.clone()}else{manifest.clone()};damaged[0]["version"]=json!(version);if version==7{damaged[0]["manual_group"]=legacy[0]["manual_group"].clone();}else if let Some(field)=field{if field=="date_group"{damaged[0][field]=Value::Null;}else if field=="bad_group_key"{damaged[0]["manual_group"]["unexpected"]=json!(true);}else{damaged[0][field]=legacy[0]["manual_group"].clone();}}let mut bad=Package::read(&first).unwrap();bad.put(MANIFEST,serde_json::to_string(&damaged).unwrap(),None);assert!(read_manifest(&bad).is_empty(),"version={version} field={field:?}");}
        let mut opaque=Package::read(&first).unwrap();opaque.remove(MANIFEST);let cache_part="xl/pivotCache/pureofficeCache1.xml";let original=opaque.get(cache_part).unwrap().to_vec();let reopened=Workbook::open(&opaque.write(),pureoffice_opc::FileKind::Xlsx,"Opaque discrete fixture").unwrap();let preserved=Package::read(&reopened.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();assert_eq!(preserved.get(cache_part),Some(original.as_slice()));
    }
    fn manual_cache_value(item:&xml::Node)->Value {match item.name.as_str(){"m"=>Value::Null,"s"=>json!(item.attr("v").unwrap()),"n"=>json!(item.attr("v").unwrap().parse::<f64>().unwrap()),"b"=>json!(matches!(item.attr("v"),Some("1"|"true"))),_=>panic!("unexpected manual item {}",item.name)}}
    #[test]
    fn manual_group_public_cache_axes_and_external_filter_round_trip() {
        let mut wb=Workbook::new("Manual typed cache");wb.fill(0,&[vec!["Category".into(),"Region".into(),"Sales".into(),"Units".into()],vec!["1".into(),"East".into(),"10".into(),"1".into()],vec!["1".into(),"West".into(),"20".into(),"2".into()],vec!["TRUE".into(),"East".into(),"30".into(),"3".into()],vec!["".into(),"West".into(),"40".into(),"4".into()],vec!["(空白)".into(),"East".into(),"50".into(),"5".into()],vec!["0".into(),"West".into(),"60".into(),"6".into()],vec!["A".into(),"East".into(),"70".into(),"7".into()]]).unwrap();wb.model.set_user_input(0,3,1,"'1").unwrap();wb.model.set_user_input(0,4,1,"TRUE").unwrap();wb.model.set_user_input(0,7,1,"-0").unwrap();
        let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,8,4);s.rows=vec![4];s.columns=vec![1];s.values=vec![PivotValue {field:0,aggregate:Aggregate::Sum},PivotValue {field:2,aggregate:Aggregate::Sum},PivotValue {field:3,aggregate:Aggregate::Count}];s.filters=vec![PivotFilter {field:0,included:Some(vec![json!(1),json!("1"),json!(true),Value::Null,json!("(空白)"),json!(0.0),json!("A"),json!(7)])}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Numeric one".into(),members:vec![json!(1.0)]},ManualGroup {name:"Text one".into(),members:vec![json!("1")]},ManualGroup {name:"Boolean".into(),members:vec![json!(true)]},ManualGroup {name:"Blank".into(),members:vec![Value::Null]},ManualGroup {name:"Zero".into(),members:vec![json!(0.0)]}]}];
        let snapshot=source_data(&wb,&s.source,s.range).unwrap();assert_eq!(snapshot[1][0].as_f64(),Some(1.));assert_eq!(snapshot[2][0].as_str(),Some("1"));assert_eq!(snapshot[3][0].as_bool(),Some(true));assert!(snapshot[4][0].is_null());assert_eq!(snapshot[5][0].as_str(),Some("(空白)"));assert_eq!(snapshot[6][0].as_f64(),Some(0.));
        let index=wb.create_pivot(s.clone()).unwrap();let first=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let pkg=Package::read(&first).unwrap();let manifest=serde_json::from_slice::<Value>(pkg.get(MANIFEST).unwrap()).unwrap();let pivot_part=manifest[0]["part"].as_str().unwrap();let cache_part=pkg.rels(pivot_part).into_iter().find(|rel|rel.short_kind()=="pivotCacheDefinition").unwrap().target;let records_part=pkg.rels(&cache_part).into_iter().find(|rel|rel.short_kind()=="pivotCacheRecords").unwrap().target;let cache=xml::parse(&pkg.text(&cache_part).unwrap()).unwrap();let fields=&cache.child("cacheFields").unwrap().children;assert_eq!(fields.len(),5);assert_eq!(fields[0].child("fieldGroup").unwrap().attr("par"),Some("4"));
        let group=fields[4].child("fieldGroup").unwrap();assert_eq!(group.attr("base"),Some("0"));assert!(group.child("rangePr").is_none());let raw_items=&fields[0].child("sharedItems").unwrap().children;let discrete=&group.child("discretePr").unwrap().children;let domain=group.child("groupItems").unwrap().children.iter().map(manual_cache_value).collect::<Vec<_>>();assert_eq!(discrete.len(),raw_items.len());assert_eq!(group.child("discretePr").unwrap().attr("count").unwrap().parse::<usize>().unwrap(),raw_items.len());assert_eq!(&domain[..5],&s.manual_groups.first().unwrap().groups.iter().map(|group|json!(group.name)).collect::<Vec<_>>());
        for (item,mapping) in raw_items.iter().zip(discrete) {let raw=manual_cache_value(item);let group_index=s.manual_groups.first().unwrap().groups.iter().position(|group|group.members.iter().any(|member|same_value(member,&raw)));let logical=group_index.map(|group|json!(s.manual_groups.first().unwrap().groups[group].name)).unwrap_or(raw.clone());let expected=domain.iter().position(|item|same_value(item,&logical)).unwrap();assert_eq!(mapping.attr("v").unwrap().parse::<usize>().unwrap(),expected,"shared item {raw}");}
        assert!(raw_items.iter().any(|item|same_value(&manual_cache_value(item),&json!(7))));let records=xml::parse(&pkg.text(&records_part).unwrap()).unwrap();let rows=records.children.iter().filter(|node|node.name=="r").collect::<Vec<_>>();assert_eq!(rows.len(),7);assert!(rows.iter().all(|row|row.children.len()==4));
        let pivot=xml::parse(&pkg.text(pivot_part).unwrap()).unwrap();let indices=|name:&str|pivot.child(name).unwrap().children.iter().filter_map(|field|field.attr("x").and_then(|value|value.parse::<i32>().ok())).collect::<Vec<_>>();assert_eq!(indices("rowFields"),vec![4]);assert_eq!(&indices("colFields")[..1],&[1]);assert_eq!(pivot.child("pageFields").unwrap().children[0].attr("fld"),Some("0"));assert_eq!(pivot.child("dataFields").unwrap().children.iter().map(|field|field.attr("fld").unwrap().parse::<usize>().unwrap()).collect::<Vec<_>>(),vec![0,2,3]);assert_eq!(pivot.child("pivotFields").unwrap().children.len(),5);
        assert_eq!(manifest[0]["snapshot"].as_array().unwrap().len(),snapshot.len());assert!(manifest[0]["snapshot"].as_array().unwrap().iter().all(|row|row.as_array().unwrap().len()==4));let reopened=Workbook::open(&first,pureoffice_opc::FileKind::Xlsx,"Manual typed reopen").unwrap();assert_eq!(reopened.pivots[index].snapshot,snapshot);assert_eq!(reopened.pivots[index].spec.manual_groups,s.manual_groups);let second=reopened.save(pureoffice_opc::FileKind::Xlsx).unwrap();let twice=Workbook::open(&second,pureoffice_opc::FileKind::Xlsx,"Manual typed twice").unwrap();assert_eq!(twice.pivots[index].snapshot,snapshot);assert_eq!(twice.pivots[index].spec.rows,vec![4]);assert_eq!(twice.pivots[index].spec.columns,vec![1]);
    }
    #[test]
    fn manual_refresh_rebinds_unique_headers_and_rejects_missing_or_ambiguous_headers() {
        let mut wb=Workbook::new("Manual header rebind");wb.fill(0,&[vec!["Category".into(),"Region".into(),"Sales".into()],vec!["1".into(),"East".into(),"10".into()],vec!["2".into(),"West".into(),"20".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,3,3);s.rows=vec![3,0];s.columns=vec![1];s.values=vec![PivotValue {field:0,aggregate:Aggregate::Sum},PivotValue {field:2,aggregate:Aggregate::Sum}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"One".into(),members:vec![json!(1)]},ManualGroup {name:"Two".into(),members:vec![json!(2)]}]}];wb.create_pivot(s).unwrap();
        for (row,values) in [["Region","Sales","Category"],["East","10","1"],["West","20","2"]].iter().enumerate(){for (column,value) in values.iter().enumerate(){wb.model.set_user_input(0,row as i32+1,column as i32+1,value).unwrap();}}
        wb.refresh_pivot(0).unwrap();let rebound=&wb.pivots[0].spec;assert_eq!(rebound.manual_groups.first().unwrap().field,2);assert_eq!(rebound.rows,vec![3,2]);assert_eq!(rebound.columns,vec![0]);assert_eq!(rebound.values.iter().map(|value|value.field).collect::<Vec<_>>(),vec![2,1]);
        wb.model.set_user_input(0,1,3,"Kind").unwrap();let before_model=wb.model.to_bytes();let before_pivots=wb.pivots.clone();let error=wb.refresh_pivot(0).unwrap_err().to_string();assert!(error.contains("missing"));assert_eq!(wb.model.to_bytes(),before_model);assert_eq!(wb.pivots,before_pivots);
        wb.model.set_user_input(0,1,3,"Category").unwrap();wb.model.set_user_input(0,1,1,"Category").unwrap();let before_model=wb.model.to_bytes();let before_pivots=wb.pivots.clone();let error=wb.refresh_pivot(0).unwrap_err().to_string();assert!(error.contains("ambiguous"));assert_eq!(wb.model.to_bytes(),before_model);assert_eq!(wb.pivots,before_pivots);
    }
    #[test]
    fn manual_group_history_tracks_create_configure_refresh_delete_and_convert() {
        use crate::history::WorkbookHistory;
        let mut wb=Workbook::new("Manual history");wb.fill(0,&[vec!["Category".into(),"Sales".into()],vec!["A".into(),"10".into()],vec!["B".into(),"20".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,3,2);s.rows=vec![2];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Group A".into(),members:vec![json!("A")]},ManualGroup {name:"Group B".into(),members:vec![json!("B")]}]}];let mut history=WorkbookHistory::new(&wb);wb.create_pivot(s).unwrap();assert!(history.record(&wb));assert!(history.undo(&mut wb).unwrap());assert!(wb.pivots.is_empty());assert!(history.redo(&mut wb).unwrap());assert_eq!(wb.pivots.len(),1);
        let mut configured=wb.pivots[0].spec.clone();configured.manual_groups.first_mut().unwrap().groups[0].name="Renamed A".into();wb.configure_pivot(0,configured).unwrap();assert!(history.record(&wb));assert!(history.undo(&mut wb).unwrap());assert_eq!(wb.pivots[0].spec.manual_groups.first().unwrap().groups[0].name,"Group A");assert!(history.redo(&mut wb).unwrap());assert_eq!(wb.pivots[0].spec.manual_groups.first().unwrap().groups[0].name,"Renamed A");
        wb.model.set_user_input(0,3,1,"C").unwrap();wb.model.set_user_input(0,3,2,"30").unwrap();wb.refresh_pivot(0).unwrap();assert!(history.record(&wb));assert!(wb.pivots[0].snapshot.iter().any(|row|row.first()==Some(&json!("C"))));assert!(history.undo(&mut wb).unwrap());assert!(wb.pivots[0].snapshot.iter().any(|row|row.first()==Some(&json!("B"))));assert!(history.redo(&mut wb).unwrap());assert!(wb.pivots[0].snapshot.iter().any(|row|row.first()==Some(&json!("C"))));
        wb.remove_pivot(0,false).unwrap();assert!(history.record(&wb));assert!(wb.pivots.is_empty());assert!(history.undo(&mut wb).unwrap());assert_eq!(wb.pivots.len(),1);assert!(history.redo(&mut wb).unwrap());assert!(wb.pivots.is_empty());assert!(history.undo(&mut wb).unwrap());let target=wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap() as u32;let output=wb.model.get_cell_content(target,2,1).unwrap();wb.remove_pivot(0,true).unwrap();assert!(history.record(&wb));assert!(wb.pivots.is_empty());assert_eq!(wb.model.get_cell_content(target,2,1).unwrap(),output);assert!(history.undo(&mut wb).unwrap());assert_eq!(wb.pivots.len(),1);assert!(history.redo(&mut wb).unwrap());assert!(wb.pivots.is_empty());assert_eq!(wb.model.get_cell_content(target,2,1).unwrap(),output);
    }
    #[test]
    fn manual_group_expansion_collision_rolls_back_refresh() {
        let mut wb=Workbook::new("Manual expansion collision");wb.fill(0,&[vec!["Category".into(),"Visibility".into(),"Sales".into()],vec!["A".into(),"Keep".into(),"10".into()],vec!["B".into(),"Keep".into(),"20".into()],vec!["".into(),"Skip".into(),"0".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,4,3);s.rows=vec![3];s.columns.clear();s.values=vec![PivotValue {field:2,aggregate:Aggregate::Sum}];s.filters=vec![PivotFilter {field:1,included:Some(vec![json!("Keep")])}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Group A".into(),members:vec![json!("A")]},ManualGroup {name:"Group B".into(),members:vec![json!("B")]}]}];wb.create_pivot(s).unwrap();let target=wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap() as u32;let (old_rows,_)=extent(&wb.pivots[0]).unwrap();wb.model.set_user_input(target,old_rows as i32+1,1,"occupied").unwrap();wb.model.set_user_input(0,4,1,"C").unwrap();wb.model.set_user_input(0,4,2,"Keep").unwrap();wb.model.set_user_input(0,4,3,"30").unwrap();let before_model=wb.model.to_bytes();let before_pivots=wb.pivots.clone();let error=wb.refresh_pivot(0).unwrap_err().to_string();assert!(error.contains("overwrite"));assert_eq!(wb.model.to_bytes(),before_model);assert_eq!(wb.pivots,before_pivots);
    }
    #[test]
    fn manual_group_configuration_can_remove_members_and_groups_without_losing_source_values() {
        let mut wb=Workbook::new("Manual remove definitions");wb.fill(0,&[vec!["Category".into(),"Sales".into()],vec!["A".into(),"10".into()],vec!["A2".into(),"15".into()],vec!["B".into(),"20".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,4,2);s.rows=vec![2];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Group A".into(),members:vec![json!("A"),json!("A2")]},ManualGroup {name:"Group B".into(),members:vec![json!("B")]}]}];wb.create_pivot(s).unwrap();let mut configured=wb.pivots[0].spec.clone();configured.manual_groups.first_mut().unwrap().groups[0].members=vec![json!("A2")];configured.manual_groups.first_mut().unwrap().groups.remove(1);wb.configure_pivot(0,configured).unwrap();let table=summarize(&wb.pivots[0].snapshot,&wb.pivots[0].spec).unwrap();let labels=table.iter().filter_map(|row|row.first().and_then(Value::as_str)).collect::<Vec<_>>();assert!(labels.contains(&"Group A"));assert!(labels.contains(&"A"));assert!(labels.contains(&"B"));assert!(!labels.contains(&"Group B"));assert_eq!(wb.pivots[0].spec.manual_groups.first().unwrap().groups,vec![ManualGroup {name:"Group A".into(),members:vec![json!("A2")] }]);assert_eq!(source_data(&wb,&wb.pivots[0].spec.source,wb.pivots[0].spec.range).unwrap()[1][0],json!("A"));
    }
    #[test]
    fn manual_group_public_validation_matrix_and_budget_fail_atomically() {
        let mut wb=Workbook::new("Manual validation");wb.fill(0,&[vec!["Category".into(),"Sales".into(),"Other".into()],vec!["A".into(),"10".into(),"x".into()]]).unwrap();let mut base=spec();base.source=wb.sheet_name(0).unwrap();base.range=(1,1,2,3);base.rows=vec![3];base.columns.clear();base.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];base.manual_groups=vec![ManualGrouping {field:0,groups:vec![ManualGroup {name:"Group A".into(),members:vec![json!("A")]}]}];
        let mut cases=vec![];let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups.clear();cases.push(("no groups",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups[0].members.clear();cases.push(("empty members",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups.push(ManualGroup {name:"Group A".into(),members:vec![json!("x")]});cases.push(("duplicate names",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups.push(ManualGroup {name:"Other group".into(),members:vec![json!(1.0)]});bad.manual_groups.first_mut().unwrap().groups[0].members=vec![json!(1)];cases.push(("duplicate typed members",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups[0].name=" Group A".into();cases.push(("untrimmed name",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups[0].name="bad\u{1}".into();cases.push(("invalid XML name",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups[0].members=vec![json!("bad\u{1}")];cases.push(("invalid XML member",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups[0].members=vec![json!(["A"])];cases.push(("array member",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups[0].members=vec![json!({"A":1})];cases.push(("object member",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups[0].name="A".into();bad.manual_groups.first_mut().unwrap().groups[0].members=vec![json!("missing")];cases.push(("ungrouped label conflict",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups[0].members=vec![json!(0),json!(-0.0)];cases.push(("zero duplicate",bad));let mut bad=base.clone();bad.manual_groups.first_mut().unwrap().groups[0].members=vec![Value::Null,json!("")];cases.push(("blank duplicate",bad));
        for (name,bad) in cases {let model=wb.model.to_bytes();let pivots=wb.pivots.clone();assert!(wb.create_pivot(bad).is_err(),"{name}");assert_eq!(wb.model.to_bytes(),model,"{name}");assert_eq!(wb.pivots,pivots,"{name}");}
        let mut collision=Workbook::new("Manual generated header collision");collision.fill(0,&[vec!["Category".into(),"Sales".into(),"Category (Group)".into()],vec!["A".into(),"10".into(),"x".into()]]).unwrap();base.source=collision.sheet_name(0).unwrap();base.range=(1,1,2,3);assert!(collision.create_pivot(base.clone()).is_err());assert!(collision.pivots.is_empty());
        let mut large=base.clone();large.source=wb.sheet_name(0).unwrap();large.range=(1,1,2,3);large.manual_groups.first_mut().unwrap().groups=vec![ManualGroup {name:"Large".into(),members:(0..100_000).map(|index|json!(index)).collect()}];let before=wb.model.to_bytes();assert!(wb.create_pivot(large).is_err());assert_eq!(wb.model.to_bytes(),before);assert!(wb.pivots.is_empty());
    }
    #[test]
    fn pivot_aggregates_and_grand_totals() {
        let data=vec![vec![json!("Region"),json!("Product"),json!("Sales")],vec![json!("East"),json!("A"),json!(10)],vec![json!("East"),json!("A"),json!(20)],vec![json!("West"),json!("B"),json!(-6)],vec![json!("East"),json!("B"),json!("text")]];
        let mut s=spec(); let out=summarize(&data,&s).unwrap(); assert_eq!(out[1],vec![json!("East"),json!(30.),json!(0.),json!(30.)]); assert_eq!(out.last().unwrap().last().unwrap(),&json!(24.));
        s.values[0].aggregate=Aggregate::Average; assert_eq!(summarize(&data,&s).unwrap().last().unwrap().last().unwrap(),&json!(8.));
        s.values[0].aggregate=Aggregate::Count; assert_eq!(summarize(&data,&s).unwrap().last().unwrap().last().unwrap(),&json!(4));
        s.values[0].aggregate=Aggregate::Min; assert_eq!(summarize(&data,&s).unwrap().last().unwrap().last().unwrap(),&json!(-6.));
        s.values[0].aggregate=Aggregate::Max; assert_eq!(summarize(&data,&s).unwrap().last().unwrap().last().unwrap(),&json!(20.));
    }
    #[test]
    fn pivot_native_round_trip_and_refresh() {
        let mut wb=Workbook::new("Pivot"); wb.fill(0,&[vec!["Region".into(),"Product".into(),"Sales".into()],vec!["East".into(),"A".into(),"10".into()],vec!["East".into(),"B".into(),"20".into()]]).unwrap();
        let mut s=spec(); s.source=wb.sheet_name(0).unwrap(); s.range.2=3; wb.create_pivot(s).unwrap();
        assert!(wb.save(pureoffice_opc::FileKind::Csv).is_err());
        let bytes=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap(); let pkg=Package::read(&bytes).unwrap(); assert!(pkg.text(&wb.pivots[0].part).unwrap().contains("pivotTableDefinition"));
        let mut back=Workbook::open(&bytes,pureoffice_opc::FileKind::Xlsx,"Pivot").unwrap(); assert_eq!(back.pivots.len(),1); assert_eq!(back.model.get_formatted_cell_value(1,3,4).unwrap(),"30");
        back.model.set_user_input(0,2,3,"40").unwrap(); back.refresh_pivot(0).unwrap(); assert_eq!(back.model.get_formatted_cell_value(1,3,4).unwrap(),"60");
        let again=Workbook::open(&back.save(pureoffice_opc::FileKind::Xlsx).unwrap(),pureoffice_opc::FileKind::Xlsx,"Again").unwrap(); assert_eq!(again.pivots.len(),1); assert_eq!(again.model.get_formatted_cell_value(1,3,4).unwrap(),"60");
    }

    #[test]
    fn failed_pivot_operations_restore_model_and_metadata() {
        let mut wb=Workbook::new("Pivot"); wb.fill(0,&[vec!["Region".into(),"Product".into(),"Sales".into()],vec!["East".into(),"A".into(),"10".into()],vec!["East".into(),"B".into(),"20".into()]]).unwrap();
        let mut s=spec(); s.source=wb.sheet_name(0).unwrap(); s.range.2=3; wb.create_pivot(s).unwrap();
        let model=wb.model.get_model().workbook.clone(); let pivots=wb.pivots.clone(); let sheets=wb.sheet_names();
        assert!(wb.refresh_pivot(99).is_err());
        assert_eq!(wb.model.get_model().workbook,model); assert_eq!(wb.pivots,pivots); assert_eq!(wb.sheet_names(),sheets);
        let mut bad=spec(); bad.source="missing".into();
        assert!(wb.create_pivot(bad).is_err());
        assert_eq!(wb.model.get_model().workbook,model); assert_eq!(wb.pivots,pivots); assert_eq!(wb.sheet_names(),sheets);
    }

    fn multi() -> (Vec<Vec<Value>>,PivotSpec) {
        let data=vec![vec![json!("Region"),json!("City"),json!("Year"),json!("Product"),json!("Revenue"),json!("Units"),json!("Channel")],vec![json!("East"),json!("A"),json!(2025),json!("P"),json!(10),json!(1),json!("Retail")],vec![json!("East"),json!("A"),json!(2025),json!("P"),json!(20),json!(2),json!("Retail")],vec![json!("East"),json!("A"),json!(2025),json!("Q"),json!(30),json!(3),json!("Online")],vec![json!("East"),json!("B"),json!(2026),json!("P"),json!(40),json!(4),json!("Retail")],vec![json!("West"),json!("C"),json!(2025),json!("P"),json!(-5),json!(1),json!("Retail")],vec![json!("West"),json!("C"),json!(2026),json!("Q"),Value::Null,json!(2),json!("Retail")]];
        let spec=PivotSpec { source:"Sheet1".into(),range:(1,1,7,7),rows:vec![0,1],columns:vec![2,3],values:vec![PivotValue { field:4,aggregate:Aggregate::Sum },PivotValue { field:4,aggregate:Aggregate::Average },PivotValue { field:5,aggregate:Aggregate::Count }],filters:vec![PivotFilter { field:6,included:Some(vec![json!("Retail")]) }],date_group:None,numeric_group:None,manual_groups:vec![],target:String::new() }; (data,spec)
    }
    #[test]
    fn pivot_multi_axis_measures_and_typed_filters() {
        let (data,s)=multi(); let out=summarize(&data,&s).unwrap();
        assert_eq!((out.len(),out[0].len()),(9,14)); assert_eq!(out[0][1],json!("Retail"));
        assert_eq!(&out[5][..5],&[json!("East"),json!("A"),json!(30.),json!(15.),json!(2)]);
        assert_eq!(&out[8][11..],&[json!(65.),json!(16.25),json!(5)]);
        assert!((out[8][3].as_f64().unwrap()-25./3.).abs()<1e-12);
        let mut huge=vec![vec![json!("Group"),json!("Number")],vec![json!("X"),json!(1e308)],vec![json!("X"),json!(1e308)]];
        let mut s=PivotSpec { source:String::new(),range:(1,1,3,2),rows:vec![0],columns:vec![],values:vec![PivotValue { field:1,aggregate:Aggregate::Average }],filters:vec![],date_group:None,numeric_group:None,manual_groups:vec![],target:String::new() };
        assert_eq!(summarize(&huge,&s).unwrap()[1][1],json!(1e308)); s.values[0].aggregate=Aggregate::Sum; assert!(summarize(&huge,&s).is_err());
        huge[1][0]=json!(2); huge[2][0]=json!(10); s.values[0].aggregate=Aggregate::Count; assert_eq!(summarize(&huge,&s).unwrap()[1][0],json!(2));
    }
    #[test]
    fn pivot_configuration_round_trip_and_native_multi_fields() {
        let (data,mut s)=multi(); let mut wb=Workbook::new("Multi");
        let cells=data.iter().map(|r|r.iter().map(|v|if v.is_null() {String::new()} else {match v {Value::String(s)=>s.clone(),_=>v.to_string()}}).collect::<Vec<_>>()).collect::<Vec<_>>(); wb.fill(0,&cells).unwrap(); s.source=wb.sheet_name(0).unwrap(); wb.create_pivot(s).unwrap();
        let bytes=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap(); let pkg=Package::read(&bytes).unwrap(); let xml=pkg.text(&wb.pivots[0].part).unwrap(); let n=xml::parse(&xml).unwrap();
        assert_eq!(n.child("rowFields").unwrap().attr("count"),Some("2")); assert_eq!(n.child("colFields").unwrap().children[2].attr("x"),Some("-2")); assert_eq!(n.child("dataFields").unwrap().children.len(),3); assert_eq!(n.child("pageFields").unwrap().children[0].attr("fld"),Some("6"));
        assert_eq!(n.child("location").unwrap().attr("ref"),Some("A3:N9")); assert_eq!(n.child("location").unwrap().attr("firstDataRow"),Some("3"));
        assert_eq!(n.child("rowItems").unwrap().children.len(),4); assert_eq!(n.child("colItems").unwrap().children.len(),12);
        let mut back=Workbook::open(&bytes,pureoffice_opc::FileKind::Xlsx,"Multi").unwrap(); assert_eq!(back.pivots,wb.pivots);
        let mut next=back.pivots[0].spec.clone(); next.columns.clear(); next.filters.clear(); next.values=vec![PivotValue { field:4,aggregate:Aggregate::Sum }];
        back.configure_pivot(0,next).unwrap(); assert_eq!(back.model.get_cell_content(1,5,3).unwrap(),"95"); assert_eq!(back.model.get_cell_content(1,9,14).unwrap(),"");
        let before=back.model.get_model().workbook.clone(); let pivots=back.pivots.clone(); let mut bad=pivots[0].spec.clone(); bad.rows.push(99); assert!(back.configure_pivot(0,bad).is_err()); assert_eq!(before,back.model.get_model().workbook); assert_eq!(pivots,back.pivots);
        let again=Workbook::open(&back.save(pureoffice_opc::FileKind::Xlsx).unwrap(),pureoffice_opc::FileKind::Xlsx,"Again").unwrap(); assert_eq!(again.pivots,back.pivots);
    }
    #[test]
    fn pivot_deletion_cleans_only_owned_parts_and_keeps_external_content() {
        let mut wb=Workbook::new("Delete"); wb.fill(0,&[vec!["Row".into(),"Column".into(),"Value".into()],vec!["A".into(),"X".into(),"10".into()]]).unwrap(); let mut s=spec(); s.range.2=2; wb.create_pivot(s).unwrap();
        let mut pkg=Package::read(&wb.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap(); pkg.put("xl/pivotTables/foreign.xml","<opaque/>",None); pkg.put("customXml/foreign.xml","<retained/>",None);
        let mut wb=Workbook::open(&pkg.write(),pureoffice_opc::FileKind::Xlsx,"Delete").unwrap(); let part=wb.pivots[0].part.clone(); wb.model.set_user_input(1,12,12,"untouched").unwrap();
        wb.remove_pivot(0,false).unwrap(); assert_eq!(wb.model.get_cell_content(1,2,2).unwrap(),""); assert_eq!(wb.model.get_cell_content(1,12,12).unwrap(),"untouched");
        let bytes=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap(); let pkg=Package::read(&bytes).unwrap(); assert!(!pkg.has(&part)); assert!(!pkg.has(MANIFEST)); assert!(pkg.has("xl/pivotTables/foreign.xml")); assert!(pkg.has("customXml/foreign.xml"));
        assert!(!pkg.parts.iter().any(|(n,_)|n.contains("pureofficeCache") || n.contains("pureofficeRecords")));
        for (source,_) in pkg.parts.iter().filter(|(n,_)|n.ends_with(".xml")) { assert!(!pkg.rels(source).iter().any(|r|r.target==part)); }
        assert!(Workbook::open(&bytes,pureoffice_opc::FileKind::Xlsx,"Deleted").unwrap().pivots.is_empty());
    }
    #[test]
    fn pivot_expansion_preserves_cells_outside_old_and_new_output() {
        let mut wb=Workbook::new("Collision"); wb.model.set_user_input(0,4,4,"outside").unwrap();
        write_cells(&mut wb,0,&vec![vec![json!(2);2];4],(2,4)).unwrap(); assert_eq!(wb.model.get_cell_content(0,4,4).unwrap(),"outside");
        let before=wb.model.get_model().workbook.clone(); assert!(write_cells(&mut wb,0,&vec![vec![json!(3);4];4],(4,2)).is_err()); assert_eq!(wb.model.get_model().workbook,before);
    }
    #[test]
    fn pivot_legacy_manifest_and_configuration_history() {
        let mut wb=Workbook::new("Legacy"); wb.fill(0,&[vec!["Row".into(),"Column".into(),"Value".into()],vec!["A".into(),"X".into(),"10".into()]]).unwrap(); let mut s=spec(); s.range.2=2; wb.create_pivot(s).unwrap();
        let p=&wb.pivots[0]; let mut pkg=Package::read(&wb.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();
        pkg.put(MANIFEST,json!([{"part":p.part,"source":p.spec.source,"target":p.spec.target,"range":[1,1,2,3],"row":0,"column":1,"value":2,"aggregate":"sum","snapshot":p.snapshot}]).to_string(),Some("application/json"));
        let mut wb=Workbook::open(&pkg.write(),pureoffice_opc::FileKind::Xlsx,"Legacy").unwrap(); let initial=wb.pivots.clone(); let mut history=crate::history::WorkbookHistory::new(&wb);
        let mut spec=wb.pivots[0].spec.clone(); spec.columns.clear(); spec.values[0].aggregate=Aggregate::Count; wb.configure_pivot(0,spec).unwrap(); history.record(&wb); let edited=wb.pivots.clone();
        wb.remove_pivot(0,true).unwrap(); history.record(&wb); assert_eq!(wb.model.get_cell_content(1,2,2).unwrap(),"1");
        history.undo(&mut wb).unwrap(); assert_eq!(wb.pivots,edited); history.undo(&mut wb).unwrap(); assert_eq!(wb.pivots,initial);
        history.redo(&mut wb).unwrap(); assert_eq!(wb.pivots,edited);
    }
    #[test]
    fn pivot_filters_keep_number_and_text_distinct() {
        let data=vec![vec![json!("Row"),json!("Filter"),json!("Value")],vec![json!("A"),json!(1),json!(10)],vec![json!("A"),json!("1"),json!(20)]];
        let mut s=spec(); s.columns.clear(); s.filters=vec![PivotFilter {field:1,included:Some(vec![json!(1.0)])}];
        assert_eq!(summarize(&data,&s).unwrap().last().unwrap()[1],json!(10.)); s.filters[0].included=Some(vec![json!("1")]); assert_eq!(summarize(&data,&s).unwrap().last().unwrap()[1],json!(20.));
        assert!(same_value(&Value::Null,&json!(""))); assert!(same_value(&json!(0),&json!(-0.0)));
    }
    #[test]
    fn pivot_expand_after_reopen_ignores_blank_quote_styles_but_protects_formulas() {
        let (data,mut spec)=multi(); let mut wb=Workbook::new("Expand");
        let cells=data.iter().map(|r|r.iter().map(|v|match v {Value::Null=>String::new(),Value::String(s)=>s.clone(),_=>v.to_string()}).collect::<Vec<_>>()).collect::<Vec<_>>(); wb.fill(0,&cells).unwrap(); spec.source=wb.sheet_name(0).unwrap(); wb.create_pivot(spec).unwrap();
        let full=wb.pivots[0].spec.clone(); let mut compact=full.clone(); compact.columns.clear(); compact.filters.clear(); compact.values.truncate(1); wb.configure_pivot(0,compact).unwrap();
        let mut wb=Workbook::open(&wb.save(pureoffice_opc::FileKind::Xlsx).unwrap(),pureoffice_opc::FileKind::Xlsx,"Expand").unwrap();
        assert_eq!(wb.model.get_cell_content(1,4,4).unwrap(),"'"); assert!(matches!(wb.model.get_model().get_cell_value_by_index(1,4,4).unwrap(),calc::cell::CellValue::None));
        wb.model.set_user_input(1,12,16,"outside").unwrap(); wb.model.set_user_input(1,9,14,"sentinel").unwrap(); assert!(wb.configure_pivot(0,full.clone()).is_err()); assert_eq!(wb.model.get_cell_content(1,9,14).unwrap(),"sentinel");
        wb.model.set_user_input(1,9,14,"=\"\"").unwrap(); assert!(wb.configure_pivot(0,full.clone()).is_err()); assert_eq!(wb.model.get_cell_content(1,9,14).unwrap(),"=\"\"");
        wb.model.set_user_input(1,9,14,"").unwrap(); wb.configure_pivot(0,full).unwrap(); assert_eq!(wb.model.get_cell_content(1,9,14).unwrap(),"5"); assert_eq!(wb.model.get_cell_content(1,12,16).unwrap(),"outside");
    }
    #[test]
    fn date_serial_boundaries_and_empty_sources_are_checked() {
        assert_eq!(date_parts(59),(1900,2,28));assert_eq!(date_parts(61),(1900,3,1));assert_eq!(date_parts(45351),(2024,2,29));assert_eq!(date_parts(MAX_DATE_SERIAL),(9999,12,31));
        assert!(valid_date_serial(60.).is_none());assert_eq!(valid_date_serial(1.),Some(1));assert_eq!(valid_date_serial(f64::from(MAX_DATE_SERIAL)),Some(MAX_DATE_SERIAL));
        let data=vec![vec![json!("Date"),json!("Amount")]];let mut s=spec();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.columns.clear();s.rows=vec![0];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years],bounds:None,day_interval:1});assert!(summarize(&data,&s).is_err());
        let mut wb=Workbook::new("Invalid grouped pivot");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["60".into(),"1".into()]]).unwrap();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,2,2);let before=wb.model.get_model().workbook.clone();assert!(wb.create_pivot(s).is_err());assert!(wb.pivots.is_empty());assert_eq!(wb.sheet_names().len(),1);assert_eq!(wb.model.get_model().workbook,before);
    }
    #[test]
    fn date_group_refresh_and_configuration_are_in_history() {
        let mut wb=Workbook::new("Grouped history");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"10".into()],vec!["45351".into(),"20".into()]]).unwrap();
        let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,3,2);s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.rows=vec![0];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years],bounds:None,day_interval:1});wb.create_pivot(s).unwrap();
        let initial=wb.pivots[0].snapshot.clone();let mut history=crate::history::WorkbookHistory::new(&wb);wb.model.set_user_input(0,2,1,"45658").unwrap();wb.model.set_user_input(0,3,1,"45659").unwrap();wb.refresh_pivot(0).unwrap();history.record(&wb);assert_eq!(wb.pivots[0].snapshot[1][0],json!(45658.));assert_eq!(wb.model.get_formatted_cell_value(1,2,1).unwrap(),"2025");
        let dynamic_pkg=Package::read(&wb.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();let dynamic_xml=dynamic_pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap();let dynamic_root=xml::parse(&dynamic_xml).unwrap();let dynamic_range=dynamic_root.child("cacheFields").unwrap().children[0].child("fieldGroup").unwrap().child("rangePr").unwrap();assert_eq!(dynamic_range.attr("startDate"),Some("2025-01-01T00:00:00"));assert_eq!(dynamic_range.attr("endDate"),Some("2025-01-02T00:00:00"));
        history.undo(&mut wb).unwrap();assert_eq!(wb.pivots[0].snapshot,initial);assert_eq!(wb.model.get_formatted_cell_value(1,2,1).unwrap(),"2024");history.redo(&mut wb).unwrap();assert_eq!(wb.pivots[0].snapshot[1][0],json!(45658.));assert_eq!(wb.model.get_formatted_cell_value(1,2,1).unwrap(),"2025");
        let old=wb.pivots[0].spec.clone();let mut changed=old.clone();changed.date_group.as_mut().unwrap().bounds=Some(DateBounds::Days((45658,45659)));wb.configure_pivot(0,changed).unwrap();history.record(&wb);history.undo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec.date_group,old.date_group);history.redo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec.date_group.as_ref().unwrap().bounds,Some(DateBounds::Days((45658,45659))));
        let pkg=Package::read(&wb.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();let cache=xml::parse(&pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let date_range=cache.child("cacheFields").unwrap().children[0].child("fieldGroup").unwrap().child("rangePr").unwrap();assert_eq!(date_range.attr("startDate"),Some("2025-01-01T00:00:00"));assert_eq!(date_range.attr("endDate"),Some("2025-01-02T00:00:00"));
    }
    #[test]
    fn date_group_year_quarter_month_summary_is_chronological() {
        let data=vec![vec![json!("Date"),json!("Amount")],vec![json!(45291),json!(10)],vec![json!(45292),json!(20)],vec![json!(45351),json!(30)],vec![json!(45383),json!(40)],vec![json!(45658),json!(60)]];
        let mut s=spec();s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Months],bounds:None,day_interval:1});s.rows=vec![3,2,0];
        let out=summarize(&data,&s).unwrap();assert_eq!(&out[1][..],&[json!("2023"),json!("Q4"),json!("12"),json!(10.)]);assert_eq!(&out[2][..],&[json!("2024"),json!("Q1"),json!("01"),json!(20.)]);assert_eq!(&out[3][..],&[json!("2024"),json!("Q1"),json!("02"),json!(30.)]);assert_eq!(&out[4][..],&[json!("2024"),json!("Q2"),json!("04"),json!(40.)]);assert_eq!(&out[5][..],&[json!("2025"),json!("Q1"),json!("01"),json!(60.)]);
        s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Months],bounds:None,day_interval:1});s.rows=vec![0];assert_eq!(summarize(&data,&s).unwrap()[1],vec![json!("01"),json!(80.)]);
    }
    #[test]
    fn every_n_day_domains_use_closed_anchor_ranges_and_clip_the_last_bucket() {
        let date=|value:&str|date_serial_from_iso(value).unwrap();
        assert_eq!(date_serial_iso(MAX_DATE_SERIAL).as_deref(),Some("9999-12-31"));assert_eq!(date_serial_from_iso("1900-02-29"),None);assert_eq!(date_serial_from_iso("2024-02-30"),None);assert_eq!(date_serial_from_iso("2024-2-29"),None);
        let year_end=(date("2024-12-29"),date("2025-01-10"));let items=day_interval_items(year_end,7,date_group_item_count(DateUnit::Days,DateBounds::Days(year_end),7).unwrap());assert_eq!(items,vec!["<2024-12-29","2024-12-29 – 2025-01-04","2025-01-05 – 2025-01-10",">2025-01-10"]);
        let leap=(date("2024-02-28"),date("2024-03-03"));let items=day_interval_items(leap,2,date_group_item_count(DateUnit::Days,DateBounds::Days(leap),2).unwrap());assert_eq!(items,vec!["<2024-02-28","2024-02-28 – 2024-02-29","2024-03-01 – 2024-03-02","2024-03-03 – 2024-03-03",">2024-03-03"]);
        let aligned=(date("2024-02-28"),date("2024-03-03"));assert_eq!(date_group_item_count(DateUnit::Days,DateBounds::Days(aligned),2).unwrap(),5);assert_eq!(day_interval_bucket(date("2024-03-03"),aligned,2),"2024-03-03 – 2024-03-03");
        let largest=(date("2024-01-01"),date("2024-01-01")+32767);let items=day_interval_items(largest,32767,date_group_item_count(DateUnit::Days,DateBounds::Days(largest),32767).unwrap());assert_eq!(items.len(),4);assert_eq!(items[2],format!("{} – {}",iso_date(largest.1),iso_date(largest.1)));
        assert_eq!(date_bucket(DateValue::Days(59),DateUnit::Days,DateBounds::Days((61,64)),7).unwrap(),"<1900-03-01");assert_eq!(date_bucket(DateValue::Days(65),DateUnit::Days,DateBounds::Days((61,64)),7).unwrap(),">1900-03-04");assert_eq!(group_items(DateUnit::Days,DateBounds::Days((date("2024-01-01"),date("2025-01-01")))).len(),368);
    }
    #[test]
    fn every_n_day_grouping_rejects_invalid_ranges_and_preflights_budget() {
        let date=|value:&str|date_serial_from_iso(value).unwrap();let data=vec![vec![json!("Date"),json!("Amount")],vec![json!(date("2024-01-01")),json!(1)]];
        let mut group=DateGrouping {field:0,units:vec![DateUnit::Days],bounds:None,day_interval:7};assert!(logical_fields(&data,Some(&group)).unwrap_err().to_string().contains("start before end"));
        group.bounds=Some(DateBounds::Days((date("2024-01-01"),date("2024-01-01"))));assert!(logical_fields(&data,Some(&group)).is_err());
        for interval in [0,32768] {group.day_interval=interval;group.bounds=Some(DateBounds::Days((date("2024-01-01"),date("2024-01-08"))));assert!(logical_fields(&data,Some(&group)).is_err());}
        group.day_interval=2;group.units=vec![DateUnit::Years,DateUnit::Days];assert!(logical_fields(&data,Some(&group)).unwrap_err().to_string().contains("only date grouping unit"));group.units=vec![DateUnit::Days];
        group.bounds=Some(DateBounds::Days((59,61)));assert!(logical_fields(&data,Some(&group)).unwrap_err().to_string().contains("crossing fictitious serial 60"));
        for bad in [0,60] {group.bounds=Some(DateBounds::Days((bad,61)));assert!(logical_fields(&data,Some(&group)).is_err());}
        group.bounds=Some(DateBounds::Days((date("2024-01-01"),date("2024-01-08"))));for value in [json!(0),json!(60),json!(45292.5),json!("45292"),Value::Null] {let mut invalid=data.clone();invalid[1][0]=value;assert!(logical_fields(&invalid,Some(&group)).is_err());}
        let outside=vec![vec![json!("Date"),json!("Amount")],vec![json!(59),json!(4)],vec![json!(65),json!(5)]];group.bounds=Some(DateBounds::Days((61,64)));let mut spec=spec();spec.rows=vec![0];spec.columns.clear();spec.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];spec.date_group=Some(group.clone());let output=summarize(&outside,&spec).unwrap();assert!(output.iter().any(|row|row.first()==Some(&json!("<1900-03-01"))));assert!(output.iter().any(|row|row.first()==Some(&json!(">1900-03-04"))));
        let huge=vec![vec![json!("Date"),json!("Amount")],vec![json!(61),json!(1)],vec![json!(MAX_DATE_SERIAL),json!(2)]];group.bounds=Some(DateBounds::Days((61,MAX_DATE_SERIAL)));group.day_interval=2;let error=logical_fields(&huge,Some(&group)).unwrap_err().to_string();assert!(error.contains("100000-cell"),"{error}");
    }
    #[test]
    fn calendar_day_groups_use_the_full_month_day_domain() {
        let data=vec![vec![json!("Date"),json!("Amount"),json!("Region")],vec![json!(44927),json!(2),json!("A")],vec![json!(45292),json!(3),json!("A")],vec![json!(45350),json!(5),json!("B")],vec![json!(45351),json!(7),json!("B")],vec![json!(45352),json!(11),json!("A")],vec![json!(44986),json!(13),json!("B")],vec![json!(45658),json!(17),json!("A")]];
        let domain=group_items(DateUnit::Days,DateBounds::Days((1,MAX_DATE_SERIAL)));assert_eq!(domain.len(),368);assert_eq!(domain[1],"01-01");assert_eq!(domain[59],"02-28");assert_eq!(domain[60],"02-29");assert_eq!(domain[61],"03-01");assert_eq!(domain[366],"12-31");assert!(domain[0].starts_with('<')&&domain[367].starts_with('>'));
        assert_eq!(date_bucket(DateValue::Days(44927),DateUnit::Days,DateBounds::Days((1,MAX_DATE_SERIAL)),1).unwrap(),"01-01");assert_eq!(date_bucket(DateValue::Days(45292),DateUnit::Days,DateBounds::Days((1,MAX_DATE_SERIAL)),1).unwrap(),"01-01");assert_eq!(date_bucket(DateValue::Days(45658),DateUnit::Days,DateBounds::Days((1,MAX_DATE_SERIAL)),1).unwrap(),"01-01");assert_eq!(date_bucket(DateValue::Days(45351),DateUnit::Days,DateBounds::Days((1,MAX_DATE_SERIAL)),1).unwrap(),"02-29");assert_eq!(date_bucket(DateValue::Days(44986),DateUnit::Days,DateBounds::Days((1,MAX_DATE_SERIAL)),1).unwrap(),"03-01");assert_eq!(date_bucket(DateValue::Days(45352),DateUnit::Days,DateBounds::Days((1,MAX_DATE_SERIAL)),1).unwrap(),"03-01");assert_eq!(date_bucket(DateValue::Days(59),DateUnit::Days,DateBounds::Days((1,MAX_DATE_SERIAL)),1).unwrap(),"02-28");assert_eq!(valid_date_serial(60.),None);assert_eq!(date_bucket(DateValue::Days(61),DateUnit::Days,DateBounds::Days((1,MAX_DATE_SERIAL)),1).unwrap(),"03-01");assert_eq!(date_bucket(DateValue::Days(MAX_DATE_SERIAL),DateUnit::Days,DateBounds::Days((1,MAX_DATE_SERIAL)),1).unwrap(),"12-31");assert_eq!(date_bucket(DateValue::Days(45350),DateUnit::Days,DateBounds::Days((45351,45352)),1).unwrap(),"<2024-02-29");assert_eq!(date_bucket(DateValue::Days(45353),DateUnit::Days,DateBounds::Days((45351,45352)),1).unwrap(),">2024-03-01");
        let mut s=spec();s.range=(1,1,8,3);s.columns.clear();s.rows=vec![0];s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum},PivotValue {field:1,aggregate:Aggregate::Count}];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:None,day_interval:1});let out=summarize(&data,&s).unwrap();let jan=out.iter().find(|row|row.first()==Some(&json!("01-01"))).unwrap();assert_eq!(jan[1],json!(22.));assert_eq!(jan[2],json!(3));let feb28=out.iter().find(|row|row.first()==Some(&json!("02-28"))).unwrap();assert_eq!(feb28[1],json!(5.));let feb29=out.iter().find(|row|row.first()==Some(&json!("02-29"))).unwrap();assert_eq!(feb29[1],json!(7.));let mar1=out.iter().find(|row|row.first()==Some(&json!("03-01"))).unwrap();assert_eq!(mar1[1],json!(24.));let mut fractional=data.clone();fractional[2][0]=json!(45351.5);assert_eq!(valid_date_serial(45351.5),None);assert!(summarize(&fractional,&s).is_err());
        s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Months,DateUnit::Days],bounds:None,day_interval:1});s.rows=vec![4,3,0];let hierarchical=summarize(&data,&s).unwrap();assert!(hierarchical.iter().any(|r|r.first()==Some(&json!("2024"))&&r[1]==json!("01")&&r[2]==json!("01-01")&&r[3]==json!(3.)),"{hierarchical:?}");assert!(hierarchical.iter().any(|r|r.first()==Some(&json!("2025"))&&r[1]==json!("01")&&r[2]==json!("01-01")&&r[3]==json!(17.)),"{hierarchical:?}");
        s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Months,DateUnit::Days],bounds:None,day_interval:1});s.rows=vec![5,4,3,0];let fields=logical_fields(&data,s.date_group.as_ref()).unwrap();assert_eq!(fields.field_for_unit(DateUnit::Days),Some(0));assert_eq!(fields.field_for_unit(DateUnit::Months),Some(3));assert_eq!(fields.field_for_unit(DateUnit::Quarters),Some(4));assert_eq!(fields.field_for_unit(DateUnit::Years),Some(5));s.rows=vec![2];s.columns=vec![5,4,3,0];assert!(summarize(&data,&s).is_ok());let mut invalid=s.clone();invalid.values=vec![PivotValue {field:0,aggregate:Aggregate::Count}];assert!(summarize(&data,&invalid).is_err());invalid=s.clone();invalid.filters=vec![PivotFilter {field:5,included:None}];assert!(summarize(&data,&invalid).is_err());
    }
    #[test]
    fn calendar_day_manifest_v5_round_trips_raw_cache_and_row_item_indices() {
        let mut wb=Workbook::new("Calendar days");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["44927".into(),"2".into()],vec!["45292".into(),"3".into()],vec!["45350".into(),"5".into()],vec!["45351".into(),"7".into()],vec!["45352".into(),"11".into()],vec!["44986".into(),"13".into()],vec!["45658".into(),"17".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,8,2);s.rows=vec![0];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:None,day_interval:1});wb.create_pivot(s.clone()).unwrap();
        let first=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let pkg=Package::read(&first).unwrap();let manifest=serde_json::from_str::<Value>(&pkg.text(MANIFEST).unwrap()).unwrap();assert_eq!(manifest[0]["version"],json!(5));assert_eq!(manifest[0]["date_group"]["units"],json!(["days"]));let cache=xml::parse(&pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let fields=cache.child("cacheFields").unwrap();let date_field=&fields.children[0];let shared=date_field.child("sharedItems").unwrap();assert_eq!(shared.attr("count"),Some("7"));assert_eq!(shared.children.iter().filter(|n|n.name=="d").count(),7);let group=date_field.child("fieldGroup").unwrap();let range=group.child("rangePr").unwrap();assert_eq!(range.attr("groupBy"),Some("days"));assert_eq!(range.attr("groupInterval"),None);let items=group.child("groupItems").unwrap();assert_eq!(items.attr("count"),Some("368"));assert_eq!(items.children[60].attr("v"),Some("02-29"));assert_eq!(items.children[61].attr("v"),Some("03-01"));let records=xml::parse(&pkg.text("xl/pivotCache/pureofficeRecords1.xml").unwrap()).unwrap();assert_eq!(records.children.len(),7);assert!(records.children.iter().all(|record|record.children.len()==2));let pivot=xml::parse(&pkg.text("xl/pivotTables/pureofficePivot1.xml").unwrap()).unwrap();let row_items=pivot.child("rowItems").unwrap();let refs=row_items.children.iter().flat_map(|item|item.children.iter()).filter_map(|item|item.attr("v")).collect::<BTreeSet<_>>();assert!(refs.contains("1"));assert!(refs.contains("60"));let item_refs=pivot.child("pivotFields").unwrap().children[0].child("items").unwrap().children.iter().filter_map(|item|item.attr("x")).collect::<BTreeSet<_>>();assert!(item_refs.contains("1"));assert!(item_refs.contains("60"));
        let back=Workbook::open(&first,pureoffice_opc::FileKind::Xlsx,"Calendar days").unwrap();assert_eq!(back.pivots[0].spec.date_group,s.date_group);let second=back.save(pureoffice_opc::FileKind::Xlsx).unwrap();let twice=Workbook::open(&second,pureoffice_opc::FileKind::Xlsx,"Calendar days twice").unwrap();assert_eq!(twice.pivots[0].spec.date_group,s.date_group);assert_eq!(twice.pivots[0].snapshot,back.pivots[0].snapshot);
    }
    #[test]
    fn every_n_day_manifest_v6_round_trips_cache_domain_and_raw_records() {
        let mut wb=Workbook::new("Every N days");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"2".into()],vec!["45294".into(),"3".into()],vec!["45299".into(),"5".into()],vec!["45301".into(),"7".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,5,2);s.rows=vec![0];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:Some(DateBounds::Days((45292,45301))),day_interval:7});wb.create_pivot(s.clone()).unwrap();
        let first=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let pkg=Package::read(&first).unwrap();let manifest=serde_json::from_str::<Value>(&pkg.text(MANIFEST).unwrap()).unwrap();assert_eq!(manifest[0]["version"],json!(6));assert_eq!(manifest[0]["date_group"],json!({"field":0,"units":["days"],"bounds":[45292,45301],"day_interval":7}));
        let cache=xml::parse(&pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let cache_fields=cache.child("cacheFields").unwrap();assert_eq!(cache_fields.attr("count"),Some("2"));let date_field=&cache_fields.children[0];let raw=date_field.child("sharedItems").unwrap();assert_eq!(raw.children.iter().map(|node|node.attr("v").unwrap()).collect::<Vec<_>>(),vec!["2024-01-01T00:00:00","2024-01-03T00:00:00","2024-01-08T00:00:00","2024-01-10T00:00:00"]);let field_group=date_field.child("fieldGroup").unwrap();let range=field_group.child("rangePr").unwrap();assert_eq!(range.attr("groupBy"),Some("days"));assert_eq!(range.attr("groupInterval"),Some("7"));assert_eq!(range.attr("autoStart"),Some("0"));assert_eq!(range.attr("autoEnd"),Some("0"));assert_eq!(range.attr("startDate"),Some("2024-01-01T00:00:00"));assert_eq!(range.attr("endDate"),Some("2024-01-10T00:00:00"));let domain=field_group.child("groupItems").unwrap();assert_eq!(domain.children.iter().map(|node|node.attr("v").unwrap()).collect::<Vec<_>>(),vec!["<2024-01-01","2024-01-01 – 2024-01-07","2024-01-08 – 2024-01-10",">2024-01-10"]);
        let records=xml::parse(&pkg.text("xl/pivotCache/pureofficeRecords1.xml").unwrap()).unwrap();assert_eq!(records.children.len(),4);assert!(records.children.iter().all(|record|record.children.len()==2));let pivot=xml::parse(&pkg.text("xl/pivotTables/pureofficePivot1.xml").unwrap()).unwrap();let refs=pivot.child("rowItems").unwrap().children.iter().flat_map(|item|item.children.iter()).filter_map(|item|item.attr("v")).collect::<BTreeSet<_>>();assert!(refs.contains("1"));assert!(refs.contains("2"));let field_refs=pivot.child("pivotFields").unwrap().children[0].child("items").unwrap().children.iter().filter_map(|item|item.attr("x")).collect::<BTreeSet<_>>();assert!(field_refs.contains("1"));assert!(field_refs.contains("2"));
        let back=Workbook::open(&first,pureoffice_opc::FileKind::Xlsx,"Every N days").unwrap();assert_eq!(back.pivots[0].spec.date_group,s.date_group);let second=back.save(pureoffice_opc::FileKind::Xlsx).unwrap();let second_pkg=Package::read(&second).unwrap();let second_manifest=serde_json::from_str::<Value>(&second_pkg.text(MANIFEST).unwrap()).unwrap();assert_eq!(second_manifest[0]["version"],json!(6));assert_eq!(second_manifest[0]["date_group"]["day_interval"],json!(7));let twice=Workbook::open(&second,pureoffice_opc::FileKind::Xlsx,"Every N days twice").unwrap();assert_eq!(twice.pivots[0].spec.date_group,s.date_group);assert_eq!(twice.pivots[0].snapshot,back.pivots[0].snapshot);
    }
    #[test]
    fn every_n_day_configure_refresh_history_and_conversion_are_atomic() {
        let mut wb=Workbook::new("Every N days mutations");wb.fill(0,&[vec!["Date".into(),"Amount".into(),"Region".into()],vec!["45292".into(),"10".into(),"East".into()],vec!["45295".into(),"20".into(),"West".into()],vec!["45300".into(),"30".into(),"East".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,4,3);s.rows=vec![0];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:None,day_interval:1});wb.create_pivot(s.clone()).unwrap();let mut n_days=s.clone();n_days.date_group.as_mut().unwrap().bounds=Some(DateBounds::Days((45292,45303)));n_days.date_group.as_mut().unwrap().day_interval=7;wb.configure_pivot(0,n_days.clone()).unwrap();s=n_days;let v6=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let v6_manifest=Package::read(&v6).unwrap();assert_eq!(serde_json::from_str::<Value>(&v6_manifest.text(MANIFEST).unwrap()).unwrap()[0]["version"],json!(6));wb=Workbook::open(&v6,pureoffice_opc::FileKind::Xlsx,"Calendar Days to N days").unwrap();assert_eq!(wb.pivots[0].spec.date_group,s.date_group);
        wb.model.set_user_input(0,3,1,"60").unwrap();let unchanged=(wb.model.get_model().workbook.clone(),wb.pivots.clone());assert!(wb.refresh_pivot(0).is_err());assert_eq!(wb.model.get_model().workbook,unchanged.0);assert_eq!(wb.pivots,unchanged.1);wb.model.set_user_input(0,3,1,"45300").unwrap();wb.model.set_user_input(0,3,2,"31").unwrap();wb.refresh_pivot(0).unwrap();assert_eq!(wb.pivots[0].snapshot[2][1],json!(31.));
        let mut history=crate::history::WorkbookHistory::new(&wb);let mut columns=wb.pivots[0].spec.clone();columns.rows=vec![2];columns.columns=vec![0];columns.values.push(PivotValue {field:1,aggregate:Aggregate::Count});wb.configure_pivot(0,columns.clone()).unwrap();history.record(&wb);assert_eq!(wb.pivots[0].spec.values.len(),2);assert_eq!(wb.pivots[0].spec.columns,vec![0]);history.undo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec.date_group,s.date_group);assert_eq!(wb.pivots[0].spec.rows,vec![0]);history.redo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec.columns,vec![0]);
        let mut invalid=wb.pivots[0].spec.clone();invalid.date_group.as_mut().unwrap().bounds=Some(DateBounds::Days((45292,45292)));let before=(wb.model.get_model().workbook.clone(),wb.pivots.clone());assert!(wb.configure_pivot(0,invalid).is_err());assert_eq!(wb.model.get_model().workbook,before.0);assert_eq!(wb.pivots,before.1);
        let mut calendar=wb.pivots[0].spec.clone();calendar.date_group.as_mut().unwrap().day_interval=1;wb.configure_pivot(0,calendar).unwrap();assert_eq!(wb.pivots[0].spec.date_group.as_ref().unwrap().day_interval,1);let mut year_month=wb.pivots[0].spec.clone();year_month.date_group.as_mut().unwrap().units=vec![DateUnit::Years,DateUnit::Months];year_month.rows=vec![2];year_month.columns=vec![3,0];wb.configure_pivot(0,year_month).unwrap();assert_eq!(wb.pivots[0].spec.date_group.as_ref().unwrap().units,vec![DateUnit::Years,DateUnit::Months]);let mut none=wb.pivots[0].spec.clone();none.date_group=None;none.columns=vec![0];wb.configure_pivot(0,none).unwrap();assert!(wb.pivots[0].spec.date_group.is_none());
        let mut deletion=crate::history::WorkbookHistory::new(&wb);wb.remove_pivot(0,true).unwrap();deletion.record(&wb);assert!(wb.pivots.is_empty());deletion.undo(&mut wb).unwrap();assert!(wb.pivots[0].spec.date_group.is_none());deletion.redo(&mut wb).unwrap();assert!(wb.pivots.is_empty());
    }
    #[test]
    fn calendar_day_pivot_mutations_are_atomic_and_history_restorable() {
        let mut wb=Workbook::new("Calendar day history");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"10".into()],vec!["45351".into(),"20".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,3,2);s.rows=vec![0];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:None,day_interval:1});wb.create_pivot(s.clone()).unwrap();
        let mut invalid=s.clone();invalid.values=vec![PivotValue {field:0,aggregate:Aggregate::Count}];let model=wb.model.get_model().workbook.clone();let pivots=wb.pivots.clone();assert!(wb.configure_pivot(0,invalid).is_err());assert_eq!(wb.model.get_model().workbook,model);assert_eq!(wb.pivots,pivots);
        wb.model.set_user_input(0,3,1,"60").unwrap();let failed_model=wb.model.get_model().workbook.clone();let failed_pivots=wb.pivots.clone();assert!(wb.refresh_pivot(0).is_err());assert_eq!(wb.model.get_model().workbook,failed_model);assert_eq!(wb.pivots,failed_pivots);wb.model.set_user_input(0,3,1,"45351").unwrap();
        let mut history=crate::history::WorkbookHistory::new(&wb);let mut changed=wb.pivots[0].spec.clone();changed.date_group.as_mut().unwrap().units=vec![DateUnit::Years,DateUnit::Months,DateUnit::Days];changed.rows=vec![3,2,0];wb.configure_pivot(0,changed).unwrap();history.record(&wb);history.undo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec.date_group,s.date_group);history.redo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec.date_group.as_ref().unwrap().units,vec![DateUnit::Years,DateUnit::Months,DateUnit::Days]);
        let mut bad=Workbook::new("Invalid day create");bad.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["60".into(),"1".into()]]).unwrap();let before=bad.model.get_model().workbook.clone();let mut bad_spec=s.clone();bad_spec.source=bad.sheet_name(0).unwrap();bad_spec.range=(1,1,2,2);assert!(bad.create_pivot(bad_spec).is_err());assert!(bad.pivots.is_empty());assert_eq!(bad.sheet_names().len(),1);assert_eq!(bad.model.get_model().workbook,before);
        let mut deletion=crate::history::WorkbookHistory::new(&wb);wb.remove_pivot(0,true).unwrap();deletion.record(&wb);assert!(wb.pivots.is_empty());let converted=wb.model.get_cell_content(1,2,2).unwrap();assert!(!converted.is_empty());deletion.undo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec.date_group.as_ref().unwrap().units,vec![DateUnit::Years,DateUnit::Months,DateUnit::Days]);deletion.redo(&mut wb).unwrap();assert!(wb.pivots.is_empty());assert_eq!(wb.model.get_cell_content(1,2,2).unwrap(),converted);
    }
    #[test]
    fn four_level_date_group_respects_logical_cell_budget() {
        let mut data=Vec::with_capacity(19_001);data.push(vec![json!("Date"),json!("Amount")]);for _ in 0..18_999 {data.push(vec![json!(1),json!(1)]);}data.push(vec![json!(MAX_DATE_SERIAL),json!(1)]);let group=DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Months,DateUnit::Days],bounds:None,day_interval:1};assert!(logical_fields(&data,Some(&group)).unwrap_err().to_string().contains("100000"));
    }
    #[test]
    fn logical_fields_expose_group_units_without_axis_validation() {
        let data=vec![vec![json!("Date"),json!("Amount")],vec![json!(45292),json!(10)]];
        let grouping=DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Months],bounds:None,day_interval:1};
        let fields=logical_fields(&data,Some(&grouping)).unwrap();
        assert_eq!(fields.headers,["Date","Amount","Date (Year)"]);assert_eq!(fields.group_base,Some(0));
        assert_eq!(fields.field_for_unit(DateUnit::Months),Some(0));assert_eq!(fields.field_for_unit(DateUnit::Years),Some(2));
        assert_eq!(fields.unit_for_field(0),Some(DateUnit::Months));assert_eq!(fields.unit_for_field(2),Some(DateUnit::Years));assert!(fields.is_group_field(0));assert!(!fields.is_group_field(1));
        assert_eq!(date_serial_iso(45292).as_deref(),Some("2024-01-01"));assert_eq!(date_serial_iso(60),None);
    }
    #[test]
    fn datetime_v7_engine_mutation_matrix() {
        let first=datetime_serial_from_iso("2024-01-01T12:34:56").unwrap();let second=datetime_serial_from_iso("2024-01-02T12:34:56").unwrap();let third=datetime_serial_from_iso("2024-01-03T12:34:56").unwrap();let last=datetime_serial_from_iso("2024-01-03T12:34:57").unwrap();
        let mut wb=Workbook::new("Date-time v7 mutations");wb.fill(0,&[vec!["Date".into(),"Amount".into(),"Region".into()],vec![(first as f64/86_400.).to_string(),"10".into(),"East".into()],vec![(second as f64/86_400.).to_string(),"20".into(),"West".into()],vec![(third as f64/86_400.).to_string(),"30".into(),"East".into()],vec![(last as f64/86_400.).to_string(),"5".into(),"West".into()]]).unwrap();
        let source=wb.sheet_name(0).unwrap();let mut s=spec();s.source=source.clone();s.range=(1,1,5,3);s.rows=vec![0];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Seconds],bounds:Some(DateBounds::Seconds((first,last))),day_interval:1});
        let data=source_data(&wb,&source,s.range).unwrap();wb.create_pivot(s.clone()).unwrap();
        let merged=summarize(&data,&s).unwrap();assert!(merged.contains(&vec![json!("56"),json!(60.)]),"{merged:?}");assert!(merged.contains(&vec![json!("57"),json!(5.)]),"{merged:?}");assert_eq!(merged.iter().filter(|row|row.contains(&json!("56"))).count(),1);
        let mut with_day=s.clone();with_day.date_group.as_mut().unwrap().units=vec![DateUnit::Days,DateUnit::Seconds];let layout=logical_fields_for_spec(&data,&with_day).unwrap();with_day.rows=vec![layout.field_for_unit(DateUnit::Days).unwrap(),layout.field_for_unit(DateUnit::Seconds).unwrap()];wb.configure_pivot(0,with_day.clone()).unwrap();
        let separated=summarize(&data,&with_day).unwrap();for expected in [vec![json!("01-01"),json!("56"),json!(10.)],vec![json!("01-02"),json!("56"),json!(20.)],vec![json!("01-03"),json!("56"),json!(30.)],vec![json!("01-03"),json!("57"),json!(5.)]] {assert!(separated.contains(&expected),"{expected:?} missing from {separated:?}");}
        let mut history=crate::history::WorkbookHistory::new(&wb);let mut columns=with_day.clone();columns.rows=vec![2];columns.columns=with_day.rows.clone();wb.configure_pivot(0,columns.clone()).unwrap();history.record(&wb);assert_eq!(wb.pivots[0].spec.columns,columns.columns);history.undo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec.rows,with_day.rows);history.redo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec.columns,columns.columns);assert_eq!(wb.pivots[0].spec.rows,vec![2]);
        let original_snapshot=wb.pivots[0].snapshot.clone();let mut refresh_history=crate::history::WorkbookHistory::new(&wb);wb.model.set_user_input(0,3,2,"24").unwrap();wb.refresh_pivot(0).unwrap();refresh_history.record(&wb);assert_eq!(wb.pivots[0].snapshot[2][1].as_f64(),Some(24.));refresh_history.undo(&mut wb).unwrap();assert_eq!(wb.pivots[0].snapshot,original_snapshot);refresh_history.redo(&mut wb).unwrap();assert_eq!(wb.pivots[0].snapshot[2][1].as_f64(),Some(24.));
        let valid_second=(second as f64/86_400.).to_string();let subsecond=(second as f64/86_400.+0.5/86_400.).to_string();for bad in [subsecond,"60.5".into()] {wb.model.set_user_input(0,3,1,&bad).unwrap();let baseline=(wb.model.get_model().workbook.clone(),wb.pivots.clone());assert!(wb.refresh_pivot(0).is_err());assert_eq!(wb.model.get_model().workbook,baseline.0);assert_eq!(wb.pivots,baseline.1);}wb.model.set_user_input(0,3,1,&valid_second).unwrap();
        let original=wb.pivots[0].clone();let mut removal=crate::history::WorkbookHistory::new(&wb);wb.remove_pivot(0,false).unwrap();removal.record(&wb);assert!(wb.pivots.is_empty());removal.undo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec,original.spec);assert_eq!(wb.pivots[0].snapshot,original.snapshot);removal.redo(&mut wb).unwrap();assert!(wb.pivots.is_empty());removal.undo(&mut wb).unwrap();
        let target=wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap() as u32;let converted_values=wb.model.get_model().workbook.clone();let mut conversion=crate::history::WorkbookHistory::new(&wb);wb.remove_pivot(0,true).unwrap();conversion.record(&wb);assert!(wb.pivots.is_empty());assert_eq!(wb.model.get_model().workbook,converted_values);conversion.undo(&mut wb).unwrap();assert_eq!(wb.pivots[0].spec,original.spec);assert_eq!(wb.pivots[0].snapshot,original.snapshot);conversion.redo(&mut wb).unwrap();assert!(wb.pivots.is_empty());assert_eq!(wb.model.get_model().workbook,converted_values);assert!(target<wb.sheet_names().len() as u32);

        let manifest_version=|wb:&Workbook|{let pkg=Package::read(&wb.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();serde_json::from_str::<Value>(&pkg.text(MANIFEST).unwrap()).unwrap()[0]["version"].as_u64().unwrap()};
        let mut transitions=Workbook::new("Integer date-group conversions");transitions.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"1".into()],vec!["45293".into(),"2".into()],vec!["45295".into(),"3".into()]]).unwrap();let mut legacy=spec();legacy.source=transitions.sheet_name(0).unwrap();legacy.range=(1,1,4,2);legacy.rows=vec![0];legacy.columns.clear();legacy.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];legacy.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:None,day_interval:1});transitions.create_pivot(legacy.clone()).unwrap();assert_eq!(manifest_version(&transitions),5);
        let every_n=DateGrouping {field:0,units:vec![DateUnit::Days],bounds:Some(DateBounds::Days((45292,45296))),day_interval:7};legacy.date_group=Some(every_n.clone());transitions.configure_pivot(0,legacy.clone()).unwrap();assert_eq!(manifest_version(&transitions),6);
        legacy.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Hours],bounds:Some(DateBounds::Seconds((45292*86_400,45296*86_400))),day_interval:1});transitions.configure_pivot(0,legacy.clone()).unwrap();assert_eq!(manifest_version(&transitions),7);assert_eq!(transitions.pivots[0].snapshot[1][0].as_f64(),Some(45292.));
        legacy.date_group=Some(every_n);transitions.configure_pivot(0,legacy.clone()).unwrap();assert_eq!(manifest_version(&transitions),6);legacy.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Months],bounds:Some(DateBounds::Days((45292,45296))),day_interval:1});transitions.configure_pivot(0,legacy.clone()).unwrap();assert_eq!(manifest_version(&transitions),3);legacy.date_group=None;transitions.configure_pivot(0,legacy).unwrap();assert_eq!(manifest_version(&transitions),2);

        let calendar_first=datetime_serial_from_iso("2024-02-28T23:59:59").unwrap();let calendar_last=datetime_serial_from_iso("2024-03-01T00:00:01").unwrap();let time_data=vec![vec![json!("Date"),json!("Amount")],vec![json!(calendar_first as f64/86_400.),json!(1)],vec![json!(calendar_last as f64/86_400.),json!(2)]];let all_units=vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Months,DateUnit::Days,DateUnit::Hours,DateUnit::Minutes,DateUnit::Seconds];let all=DateGrouping {field:0,units:all_units.clone(),bounds:Some(DateBounds::Seconds((calendar_first,calendar_last))),day_interval:1};assert_eq!(logical_fields(&time_data,Some(&all)).unwrap().headers.len(),8);let mut duplicate=all.clone();duplicate.units.push(DateUnit::Seconds);assert!(logical_fields(&time_data,Some(&duplicate)).is_err());let mut unordered=all.clone();unordered.units.swap(1,2);assert!(logical_fields(&time_data,Some(&unordered)).is_err());
        let mut budget_data=Vec::with_capacity(12_501);budget_data.push(time_data[0].clone());budget_data.extend((0..12_500).map(|_|vec![json!(calendar_first as f64/86_400.),json!(1)]));let budget_error=logical_fields(&budget_data,Some(&all)).unwrap_err().to_string();assert!(budget_error.contains("100000"),"{budget_error}");
    }

    #[test]
    fn datetime_helpers_and_domains_enforce_real_whole_second_dates() {
        let midnight=datetime_serial_from_iso("2024-02-29T00:00:00").unwrap();let last=datetime_serial_from_iso("2024-02-29 23:59:59").unwrap();
        assert_eq!(datetime_iso_from_ticks(midnight).as_deref(),Some("2024-02-29T00:00:00"));assert_eq!(datetime_iso_from_ticks(last).as_deref(),Some("2024-02-29T23:59:59"));
        assert_eq!(datetime_serial_from_iso("2024-02-30T00:00:00"),None);assert_eq!(datetime_serial_from_iso("1900-02-29T00:00:00"),None);
        for bad in ["2024-01-01","2024-01-01T24:00:00","2024-01-01T00:60:00","2024-01-01T00:00:60","2024-01-01T00:00:00.1","2024-01-01T00:00:00Z","2024-01-01 12:00 AM"] {assert_eq!(datetime_serial_from_iso(bad),None,"{bad}");}
        for bad in [0.,0.5,60.,60.5,MAX_DATE_SERIAL as f64+1.,f64::NAN,f64::INFINITY] {assert_eq!(date_time_serial_to_ticks(bad),None,"{bad}");}
        let serial=last as f64/86_400.;assert_eq!(date_time_serial_to_ticks(serial),Some(last));assert_eq!(date_time_serial_to_ticks(next_float_up(serial)),Some(last));assert_eq!(date_time_serial_to_ticks(next_float_up(next_float_up(serial))),None);assert_eq!(date_time_serial_to_ticks(serial+0.5/86_400.),None);let next_midnight=datetime_serial_from_iso("2024-03-01T00:00:00").unwrap();let midnight_serial=next_midnight as f64/86_400.;assert_eq!(date_time_serial_to_ticks(next_float_down(midnight_serial)),Some(next_midnight));assert_eq!(date_time_serial_to_ticks(next_float_up(midnight_serial)),Some(next_midnight));assert_eq!(date_time_serial_to_ticks(next_float_down(60.)),None);
        let maximum=datetime_serial_from_iso("9999-12-31T23:59:59").unwrap();assert_eq!(datetime_iso_from_ticks(maximum).as_deref(),Some("9999-12-31T23:59:59"));assert_eq!(date_time_serial_to_ticks(maximum as f64/86_400.),Some(maximum));
        let bounds=DateBounds::Seconds((midnight,last));assert_eq!(group_items(DateUnit::Hours,bounds).len(),26);assert_eq!(group_items(DateUnit::Minutes,bounds).len(),62);assert_eq!(group_items(DateUnit::Seconds,bounds).len(),62);assert_eq!(group_items(DateUnit::Seconds,bounds).first().unwrap(),"<2024-02-29T00:00:00");assert_eq!(group_items(DateUnit::Seconds,bounds).last().unwrap(),">2024-02-29T23:59:59");
        assert_eq!(date_bucket(DateValue::Seconds(midnight-1),DateUnit::Seconds,bounds,1).unwrap(),"<2024-02-29T00:00:00");assert_eq!(date_bucket(DateValue::Seconds(last+1),DateUnit::Seconds,bounds,1).unwrap(),">2024-02-29T23:59:59");
        assert_eq!(date_bucket(DateValue::Seconds(midnight),DateUnit::Seconds,bounds,1).unwrap(),"00");assert_eq!(date_bucket(DateValue::Seconds(last),DateUnit::Hours,bounds,1).unwrap(),"23");
        let same_clock=datetime_serial_from_iso("2025-03-01T12:34:56").unwrap();let other_day=datetime_serial_from_iso("2024-02-28T12:34:56").unwrap();let clock_bounds=DateBounds::Seconds((other_day,same_clock));for unit in [DateUnit::Hours,DateUnit::Minutes,DateUnit::Seconds] {assert_eq!(date_bucket(DateValue::Seconds(other_day),unit,clock_bounds,1).unwrap(),date_bucket(DateValue::Seconds(same_clock),unit,clock_bounds,1).unwrap());}assert_ne!(date_bucket(DateValue::Seconds(other_day),DateUnit::Days,clock_bounds,1).unwrap(),date_bucket(DateValue::Seconds(same_clock),DateUnit::Days,clock_bounds,1).unwrap());
        let serial_59=datetime_serial_from_iso("1900-02-28T23:59:59").unwrap();let serial_61=datetime_serial_from_iso("1900-03-01T00:00:01").unwrap();let across_60=DateBounds::Seconds((serial_59,serial_61));assert!(date_bucket(DateValue::Seconds(serial_59),DateUnit::Seconds,across_60,1).is_ok());assert!(date_bucket(DateValue::Seconds(serial_61),DateUnit::Seconds,across_60,1).is_ok());
    }

    #[test]
    fn time_grouping_rejects_invalid_precision_bounds_and_unit_variants() {
        let tick=datetime_serial_from_iso("2024-01-01T12:00:00").unwrap();let serial=tick as f64/86_400.;let group=DateGrouping {field:0,units:vec![DateUnit::Hours],bounds:None,day_interval:1};let same=vec![vec![json!("Date"),json!("Amount")],vec![json!(serial),json!(1)],vec![json!(serial),json!(2)]];assert!(logical_fields(&same,Some(&group)).unwrap_err().to_string().contains("start before end"));
        let mut fixed=group.clone();fixed.bounds=Some(DateBounds::Seconds((tick,tick)));assert!(logical_fields(&same,Some(&fixed)).is_err());fixed.bounds=Some(DateBounds::Days((45292,45293)));assert!(logical_fields(&same,Some(&fixed)).is_err());fixed.bounds=Some(DateBounds::Seconds((tick+1,tick)));assert!(logical_fields(&same,Some(&fixed)).is_err());fixed.bounds=None;fixed.day_interval=2;assert!(logical_fields(&same,Some(&fixed)).is_err());
        for bad in [json!(0),json!(0.5),json!(60.5),json!(serial+0.5/86_400.),json!("date"),json!(true),Value::Null] {let invalid=vec![vec![json!("Date"),json!("Amount")],vec![bad,json!(1)],vec![json!(serial+1.),json!(2)]];assert!(logical_fields(&invalid,Some(&group)).is_err());}
        let mut days=group.clone();days.units=vec![DateUnit::Days];days.bounds=Some(DateBounds::Seconds((tick,tick+1)));assert!(logical_fields(&same,Some(&days)).is_err());
    }

    #[test]
    fn date_group_fixed_bounds_make_sentinel_buckets_and_validate_source() {
        let data=vec![vec![json!("Date"),json!("Amount")],vec![json!(45291),json!(1)],vec![json!(45351),json!(2)],vec![json!(45383),json!(3)]];
        let mut s=spec();s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.rows=vec![0];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Months],bounds:Some(DateBounds::Days((45323,45382))),day_interval:1});
        let out=summarize(&data,&s).unwrap();assert_eq!(out[1][0],json!("<2024-02-01"));assert_eq!(out[2][0],json!("02"));assert_eq!(out[3][0],json!(">2024-03-31"));
        for bad in [Value::Null,json!("2024-01-01"),json!(true),json!(1.5),json!(0),json!(60),json!(2_958_466)] {let mut d=data.clone();d[1][0]=bad;assert!(summarize(&d,&s).is_err());}
        let mut filtered=s.clone();filtered.filters=vec![PivotFilter {field:1,included:Some(vec![json!(2)])}];let mut d=data.clone();d[1][0]=Value::Null;assert!(summarize(&d,&filtered).is_err());
        let mut bad=s.clone();bad.date_group.as_mut().unwrap().units=vec![DateUnit::Months,DateUnit::Years];assert!(summarize(&data,&bad).is_err());
        bad=s.clone();bad.values[0].field=0;assert!(summarize(&data,&bad).is_err());bad=s.clone();bad.filters=vec![PivotFilter {field:0,included:None}];assert!(summarize(&data,&bad).is_err());
        bad=s.clone();bad.date_group.as_mut().unwrap().field=2;assert!(summarize(&data,&bad).is_err());
        for bounds in [(60,61),(61,60),(0,61),(1,2_958_466)] {let mut bad=s.clone();bad.date_group.as_mut().unwrap().bounds=Some(DateBounds::Days(bounds));assert!(summarize(&data,&bad).is_err());}
        let collision=vec![vec![json!("Date"),json!("Date (Year)"),json!("Amount")],vec![json!(45351),json!("x"),json!(1)]];let mut bad=s.clone();bad.values[0].field=2;bad.date_group.as_mut().unwrap().units=vec![DateUnit::Years,DateUnit::Months];assert!(summarize(&collision,&bad).is_err());
    }
    fn numeric_sample()->(Vec<Vec<Value>>,PivotSpec) {
        let data=vec![vec![json!("Amount"),json!("Sales")],vec![json!(-0.3),json!(7)],vec![json!(-0.2),json!(1)],vec![json!(-0.1),json!(2)],vec![json!(0.0),json!(3)],vec![json!(0.1),json!(4)],vec![json!(0.2),json!(5)],vec![json!(0.3),json!(6)],vec![json!(0.30000000000000004),json!(8)]];
        let mut s=spec();s.rows=vec![0];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.numeric_group=Some(NumericGrouping {field:0,interval:"0.1".into(),start:Some("-0.2".into()),end:Some("0.3".into())});s.range=(1,1,data.len() as i32,2);(data,s)
    }
    #[test]
    fn numeric_group_uses_exact_decimal_buckets_and_stable_order() {
        let (data,s)=numeric_sample();let out=summarize(&data,&s).unwrap();let buckets=out.iter().skip(1).filter_map(|r|r[0].as_str().map(|s|(s,r[1].as_f64().unwrap()))).collect::<Vec<_>>();
        assert_eq!(buckets,vec![("<-0.2",7.),("[-0.2,-0.1)",1.),("[-0.1,0)",2.),("[0,0.1)",3.),("[0.1,0.2)",4.),("[0.2,0.3]",11.),(">0.3",8.),("总计",36.)]);
        let mut non_divisible=data.clone();non_divisible.retain(|r|r[0].as_f64().is_some_and(|v|(-0.2..=0.2).contains(&v))||r[0].as_str().is_some());non_divisible.push(vec![json!(0.25),json!(9)]);
        let mut fixed=s.clone();fixed.numeric_group.as_mut().unwrap().start=Some("-0.2".into());fixed.numeric_group.as_mut().unwrap().end=Some("0.25".into());fixed.range.2=non_divisible.len() as i32;
        let non_divisible_summary=summarize(&non_divisible,&fixed).unwrap();let labels=non_divisible_summary.iter().skip(1).filter_map(|r|r[0].as_str()).collect::<Vec<_>>();assert_eq!(labels,&["[-0.2,-0.1)","[-0.1,0)","[0,0.1)","[0.1,0.2)","[0.2,0.25]","总计"]);
        let columns=vec![vec![json!("Amount"),json!("Region"),json!("Sales")],vec![json!(-0.1),json!("East"),json!(2)],vec![json!(0.1),json!("West"),json!(3)],vec![json!(0.3),json!("East"),json!(4)],vec![json!(0.31),json!("West"),json!(5)]];let mut column_spec=spec();column_spec.rows=vec![1];column_spec.columns=vec![0];column_spec.values=vec![PivotValue {field:2,aggregate:Aggregate::Sum}];column_spec.numeric_group=Some(NumericGrouping {field:0,interval:"0.1".into(),start:Some("0".into()),end:Some("0.3".into())});let column_summary=summarize(&columns,&column_spec).unwrap();let labels=column_summary.iter().flat_map(|r|r.iter()).filter_map(Value::as_str).collect::<Vec<_>>();assert!(labels.contains(&"<0")&&labels.contains(&"[0.2,0.3]")&&labels.contains(&">0.3"));assert!(column_summary.iter().flat_map(|r|r.iter()).any(|v|v.as_f64()==Some(14.)));
    }
    #[test]
    fn numeric_group_auto_bounds_validation_precision_and_budgets() {
        let mut data=vec![vec![json!("Amount"),json!("Sales")],vec![json!(-0.2),json!(1)],vec![json!(0.3),json!(2)]];let mut s=spec();s.rows=vec![0];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.numeric_group=Some(NumericGrouping {field:0,interval:"0.1".into(),start:Some("0".into()),end:None});
        let out=summarize(&data,&s).unwrap();assert_eq!(out[1][0],json!("<0"));assert!(out.iter().any(|r|r[0]==json!("[0.2,0.3]")));
        s.numeric_group.as_mut().unwrap().start=None;s.numeric_group.as_mut().unwrap().end=Some("0".into());assert!(summarize(&data,&s).unwrap().iter().any(|r|r[0]==json!(">0")));
        s.numeric_group.as_mut().unwrap().start=None;s.numeric_group.as_mut().unwrap().end=None;data[2][0]=json!(-0.2);assert!(summarize(&data,&s).unwrap_err().to_string().contains("fixed start and end"));
        data[2][0]=json!(0.3);
        for invalid in [Value::Null,json!(true),json!("0.3"),json!("")] {let mut bad=data.clone();bad[2][0]=invalid;assert!(summarize(&bad,&s).is_err());}
        for (interval,start,end) in [("0","0","1"),("-0.1","0","1"),("1e-19","0","1"),("1e101","0","1"),("0.1234567890123456789","0","1"),("0.1","1","1"),("0.1","2","1"),("0.000001","0","1"),("NaN","0","1"),("0.1","0","Inf")] {let mut bad=s.clone();bad.numeric_group=Some(NumericGrouping {field:0,interval:interval.into(),start:Some(start.into()),end:Some(end.into())});assert!(summarize(&data,&bad).is_err());}
        for (interval,start,end) in [("0.000000000000000001","1.000000000000000001","1.000000000000000002"),("1","10000000000000000","10000000000000004")] {let mut bad=s.clone();bad.numeric_group=Some(NumericGrouping {field:0,interval:interval.into(),start:Some(start.into()),end:Some(end.into())});assert!(summarize(&data,&bad).unwrap_err().to_string().contains("OOXML double"));}
        let large_auto=vec![vec![json!("Amount"),json!("Sales")],vec![json!(9_007_199_254_740_993u64),json!(1)],vec![json!(9_007_199_254_740_995u64),json!(2)]];let mut auto=s.clone();auto.numeric_group=Some(NumericGrouping {field:0,interval:"1".into(),start:None,end:None});assert!(summarize(&large_auto,&auto).unwrap_err().to_string().contains("OOXML double"));
        assert_eq!(ooxml_double(&ExactDecimal::parse("0.1").unwrap()).unwrap().to_string(),"0.1");assert_eq!(ooxml_double(&ExactDecimal::parse("0.3").unwrap()).unwrap().to_string(),"0.3");
        let mut negative_zero=s.clone();negative_zero.numeric_group=Some(NumericGrouping {field:0,interval:"0.1".into(),start:Some("-0".into()),end:Some("0.3".into())});normalize_spec(&mut negative_zero).unwrap();assert_eq!(negative_zero.numeric_group.as_ref().unwrap().start.as_deref(),Some("0"));
        let empty=vec![vec![json!("Amount"),json!("Sales")]];s.numeric_group=Some(NumericGrouping {field:0,interval:"1".into(),start:Some("0".into()),end:Some("2".into())});assert!(summarize(&empty,&s).is_err());
        let mut budget=Vec::with_capacity(50_001);budget.push(vec![json!("Amount"),json!("Sales")]);budget.extend((0..50_000).map(|i|vec![json!(i),json!(1)]));s.numeric_group=Some(NumericGrouping {field:0,interval:"1".into(),start:Some("0".into()),end:Some("1".into())});assert!(summarize(&budget,&s).unwrap_err().to_string().contains("100000"));
        let mut metadata_budget=Vec::with_capacity(33_333);metadata_budget.push(vec![json!("Amount"),json!("Sales"),json!("Extra")]);metadata_budget.extend((0..33_332).map(|_|vec![json!(0.5),json!(1),json!("x")]));let mut grouped=spec();grouped.rows=vec![0];grouped.columns.clear();grouped.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];grouped.numeric_group=Some(NumericGrouping {field:0,interval:"1".into(),start:Some("0".into()),end:Some("1".into())});assert!(summarize(&metadata_budget,&grouped).unwrap_err().to_string().contains("including group metadata"));
        let too_wide=vec![vec![json!("Amount");16_385],vec![json!(1);16_385]];assert!(logical_fields_for_spec(&too_wide,&s).is_err());
    }
    #[test]
    fn numeric_group_negative_zero_and_decimal_xml_roundtrip_twice() {
        let mut wb=Workbook::new("Numeric double edges");wb.fill(0,&[vec!["Amount".into(),"Sales".into()],vec!["0.1".into(),"1".into()],vec!["0.3".into(),"2".into()]]).unwrap();let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,3,2);s.rows=vec![0];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.numeric_group=Some(NumericGrouping {field:0,interval:"0.1".into(),start:Some("-0".into()),end:Some("0.3".into())});wb.create_pivot(s).unwrap();
        for bytes in [wb.save(pureoffice_opc::FileKind::Xlsx).unwrap(),Workbook::open(&wb.save(pureoffice_opc::FileKind::Xlsx).unwrap(),pureoffice_opc::FileKind::Xlsx,"first roundtrip").unwrap().save(pureoffice_opc::FileKind::Xlsx).unwrap()] {let pkg=Package::read(&bytes).unwrap();let cache=xml::parse(&pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let field=&cache.child("cacheFields").unwrap().children[0];let range=field.child("fieldGroup").unwrap().child("rangePr").unwrap();assert_eq!(range.attr("startNum"),Some("0"));assert_eq!(range.attr("endNum"),Some("0.3"));assert_eq!(range.attr("groupInterval"),Some("0.1"));let items=field.child("fieldGroup").unwrap().child("groupItems").unwrap();assert_eq!(items.children.iter().map(|n|n.attr("v").unwrap()).collect::<Vec<_>>(),vec!["<0","[0,0.1)","[0.1,0.2)","[0.2,0.3]",">0.3"]);}
    }
    #[test]
    fn numeric_group_native_double_round_trip_and_foreign_read_only_preservation() {
        let (data,mut s)=numeric_sample();let mut wb=Workbook::new("Numeric grouping");let cells=data.iter().map(|r|r.iter().map(|v|match v{Value::String(s)=>s.clone(),_=>v.to_string()}).collect::<Vec<_>>()).collect::<Vec<_>>();wb.fill(0,&cells).unwrap();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,cells.len() as i32,2);wb.create_pivot(s.clone()).unwrap();
        let first=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let pkg=Package::read(&first).unwrap();let manifest=serde_json::from_str::<Value>(&pkg.text(MANIFEST).unwrap()).unwrap();assert_eq!(manifest[0]["version"],json!(4));assert_eq!(manifest[0]["numeric_group"]["interval"],json!("0.1"));
        let cache=xml::parse(&pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let fields=cache.child("cacheFields").unwrap();let record_count=(data.len()-1).to_string();assert_eq!(cache.attr("recordCount"),Some(record_count.as_str()));assert_eq!(fields.attr("count"),Some("2"));let source=fields.children[0].child("sharedItems").unwrap();let shared_count=source.children.len().to_string();assert_eq!(source.attr("count"),Some(shared_count.as_str()));assert_eq!(source.attr("containsString"),Some("0"));assert_eq!(source.attr("containsMixedTypes"),Some("0"));assert_eq!(source.attr("containsSemiMixedTypes"),Some("0"));assert_eq!(source.attr("containsNumber"),Some("1"));assert!(source.children.iter().all(|n|n.name=="n"));
        let grouped=fields.children[0].child("fieldGroup").unwrap();assert_eq!(grouped.attr("base"),Some("0"));let range=grouped.child("rangePr").unwrap();assert_eq!(range.attr("groupBy"),Some("range"));assert_eq!(range.attr("startNum"),Some("-0.2"));assert_eq!(range.attr("endNum"),Some("0.3"));assert_eq!(range.attr("groupInterval"),Some("0.1"));assert_eq!(range.attr("autoStart"),Some("0"));assert_eq!(range.attr("autoEnd"),Some("0"));assert!(range.attr("startDate").is_none()&&range.attr("endDate").is_none());
        let items=grouped.child("groupItems").unwrap();assert_eq!(items.children.iter().map(|n|n.attr("v").unwrap()).collect::<Vec<_>>(),vec!["<-0.2","[-0.2,-0.1)","[-0.1,0)","[0,0.1)","[0.1,0.2)","[0.2,0.3]",">0.3"]);
        let records=xml::parse(&pkg.text("xl/pivotCache/pureofficeRecords1.xml").unwrap()).unwrap();assert_eq!(records.attr("count"),Some(record_count.as_str()));assert_eq!(records.children.len(),data.len()-1);assert!(records.children.iter().all(|r|r.children.len()==2&&r.children.iter().all(|n|n.name=="x")));assert!(!pkg.text("xl/pivotCache/pureofficeRecords1.xml").unwrap().contains("[-0.2"));
        let back=Workbook::open(&first,pureoffice_opc::FileKind::Xlsx,"Numeric back").unwrap();assert_eq!(back.pivots[0].spec.numeric_group,spec_numeric(&s));assert_eq!(back.pivots[0].snapshot,wb.pivots[0].snapshot);let second=back.save(pureoffice_opc::FileKind::Xlsx).unwrap();let twice=Workbook::open(&second,pureoffice_opc::FileKind::Xlsx,"Numeric twice").unwrap();assert_eq!(twice.pivots[0].spec.numeric_group,back.pivots[0].spec.numeric_group);assert_eq!(twice.pivots[0].snapshot,back.pivots[0].snapshot);
        for invalid_date in [json!({"field":0,"units":["years"],"bounds":null}),json!("malformed date grouping")] {let mut mixed=Package::read(&first).unwrap();let mut manifest=serde_json::from_str::<Value>(&mixed.text(MANIFEST).unwrap()).unwrap();manifest[0]["date_group"]=invalid_date;mixed.put(MANIFEST,manifest.to_string(),Some("application/json"));let names=["xl/pivotTables/pureofficePivot1.xml","xl/pivotCache/pureofficeCache1.xml","xl/pivotCache/pureofficeRecords1.xml"];let raw=names.map(|name|(name,mixed.text(name).unwrap().to_string()));let readonly=Workbook::open(&mixed.write(),pureoffice_opc::FileKind::Xlsx,"Mixed numeric manifest").unwrap();assert!(readonly.pivots.is_empty());assert!(foreign_warnings(&readonly).iter().any(|w|w.contains("PureOffice pivot manifest")&&w.contains("preserved read-only")));let saved=Package::read(&readonly.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();for (name,xml) in raw {assert_eq!(saved.text(name).as_deref(),Some(xml.as_str()),"{name}");}}
        let mut foreign_pkg=Package::read(&first).unwrap();foreign_pkg.remove(MANIFEST);let cache_name="xl/pivotCache/pureofficeCache1.xml";let cache=foreign_pkg.text(cache_name).unwrap().replace(" groupBy=\"range\"","");foreign_pkg.put(cache_name,cache.into_bytes(),None);let parts=["xl/pivotTables/pureofficePivot1.xml",cache_name,"xl/pivotCache/pureofficeRecords1.xml"].map(|name|(name,foreign_pkg.text(name).unwrap().to_string()));let readonly=Workbook::open(&foreign_pkg.write(),pureoffice_opc::FileKind::Xlsx,"Numeric foreign").unwrap();assert!(readonly.pivots.is_empty());let warnings=foreign_warnings(&readonly);assert!(warnings.iter().any(|w|w.contains("Numeric range grouping")&&w.contains("read-only")),"foreign pivot warnings: {warnings:?}");
        let saved=Package::read(&readonly.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();for (name,xml) in parts{assert_eq!(saved.text(name).as_deref(),Some(xml.as_str()));}
        assert!(readonly.compatibility_report(pureoffice_opc::FileKind::Xls).issues.iter().any(|i|i.code=="sheet.pivots.numeric_group"));
        let loss=wb.compatibility_report(pureoffice_opc::FileKind::Xls);assert!(loss.issues.iter().any(|i|i.code=="sheet.pivots.numeric_group"));
        let mut automatic=Workbook::new("Automatic bounds");automatic.fill(0,&[vec!["Amount".into(),"Sales".into()],vec!["0.1".into(),"1".into()],vec!["0.3".into(),"2".into()]]).unwrap();let mut auto_spec=spec();auto_spec.source=automatic.sheet_name(0).unwrap();auto_spec.range=(1,1,3,2);auto_spec.rows=vec![0];auto_spec.columns.clear();auto_spec.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];auto_spec.numeric_group=Some(NumericGrouping {field:0,interval:"0.1".into(),start:Some("0".into()),end:None});automatic.create_pivot(auto_spec.clone()).unwrap();
        let auto_pkg=Package::read(&automatic.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();let auto_cache=xml::parse(&auto_pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let auto_range=auto_cache.child("cacheFields").unwrap().children[0].child("fieldGroup").unwrap().child("rangePr").unwrap();assert_eq!(auto_range.attr("autoStart"),Some("0"));assert_eq!(auto_range.attr("autoEnd"),Some("1"));assert_eq!(auto_range.attr("startNum"),Some("0"));assert_eq!(auto_range.attr("endNum"),Some("0.3"));
        auto_spec.numeric_group.as_mut().unwrap().start=None;auto_spec.numeric_group.as_mut().unwrap().end=Some("0.3".into());automatic.configure_pivot(0,auto_spec).unwrap();let auto_pkg=Package::read(&automatic.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();let auto_cache=xml::parse(&auto_pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let auto_range=auto_cache.child("cacheFields").unwrap().children[0].child("fieldGroup").unwrap().child("rangePr").unwrap();assert_eq!(auto_range.attr("autoStart"),Some("1"));assert_eq!(auto_range.attr("autoEnd"),Some("0"));assert_eq!(auto_range.attr("startNum"),Some("0.1"));assert_eq!(auto_range.attr("endNum"),Some("0.3"));
    }
    fn spec_numeric(s:&PivotSpec)->Option<NumericGrouping>{s.numeric_group.clone()}
    #[test]
    fn date_group_native_cache_uses_raw_records_and_v3_manifest() {
        let mut wb=Workbook::new("Grouped");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec!["45292".into(),"10".into()],vec!["45351".into(),"20".into()]]).unwrap();
        let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,3,2);s.columns.clear();s.rows=vec![2,0];s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Months],bounds:None,day_interval:1});wb.create_pivot(s).unwrap();
        assert_eq!(wb.pivots[0].snapshot[1][0],json!(45292.));let bytes=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let pkg=Package::read(&bytes).unwrap();let cache=xml::parse(&pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let fields=cache.child("cacheFields").unwrap();assert_eq!(fields.attr("count"),Some("3"));assert_eq!(fields.children[0].child("fieldGroup").unwrap().child("groupItems").unwrap().attr("count"),Some("14"));assert!(fields.children[2].attr("databaseField")==Some("0"));
        let records=xml::parse(&pkg.text("xl/pivotCache/pureofficeRecords1.xml").unwrap()).unwrap();assert!(records.children.iter().all(|r|r.children.len()==2));let base=fields.children[0].child("sharedItems").unwrap();assert_eq!(base.attr("containsDate"),Some("1"));assert_eq!(base.children[0].attr("v"),Some("2024-01-01T00:00:00"));assert_eq!(fields.children[0].child("fieldGroup").unwrap().attr("par"),Some("2"));
        let pivot_xml=pkg.text(&wb.pivots[0].part).unwrap();let pivot=xml::parse(&pivot_xml).unwrap();assert_eq!(pivot.child("rowFields").unwrap().children[0].attr("x"),Some("2"));let row_items=pivot.child("rowItems").unwrap();assert_eq!(row_items.children[0].children[0].attr("v"),Some("1"));assert_eq!(row_items.children[0].children[1].attr("v"),Some("1"));assert_eq!(row_items.children[1].children[1].attr("v"),Some("2"));
        let base_group=fields.children[0].child("fieldGroup").unwrap();let range=base_group.child("rangePr").unwrap();assert_eq!(range.attr("groupBy"),Some("months"));assert_eq!(range.attr("autoStart"),Some("1"));assert_eq!(range.attr("startDate"),Some("2024-01-01T00:00:00"));assert_eq!(range.attr("endDate"),Some("2024-02-29T00:00:00"));assert_eq!(fields.children[2].child("fieldGroup").unwrap().attr("base"),Some("0"));
        assert!(pkg.text(MANIFEST).unwrap().contains("\"version\":3"));
        let back=Workbook::open(&bytes,pureoffice_opc::FileKind::Xlsx,"Grouped").unwrap();assert_eq!(back.pivots[0].spec.date_group,wb.pivots[0].spec.date_group);assert_eq!(back.pivots[0].snapshot,wb.pivots[0].snapshot);
        let mut without_manifest=Package::read(&bytes).unwrap();without_manifest.remove(MANIFEST);let mut standard_read=Workbook::open(&without_manifest.write(),pureoffice_opc::FileKind::Xlsx,"Grouped without manifest").unwrap();assert_eq!(standard_read.pivots.len(),1);assert_eq!(standard_read.pivots[0].spec.date_group,wb.pivots[0].spec.date_group);standard_read.refresh_pivot(0).unwrap();let refreshed=standard_read.save(pureoffice_opc::FileKind::Xlsx).unwrap();let reopened=Workbook::open(&refreshed,pureoffice_opc::FileKind::Xlsx,"Grouped refreshed without manifest").unwrap();assert_eq!(reopened.pivots.len(),1);assert_eq!(reopened.pivots[0].spec.date_group,wb.pivots[0].spec.date_group);assert_eq!(reopened.pivots[0].snapshot,wb.pivots[0].snapshot);
        let manifest=serde_json::from_str::<Value>(&pkg.text(MANIFEST).unwrap()).unwrap();for grouping in [json!({"field":0,"units":["months","years"],"bounds":null}),json!({"field":0,"units":["years"],"bounds":[61,60]})] {let mut invalid=Package::read(&bytes).unwrap();let mut entry=manifest.clone();entry[0]["date_group"]=grouping;invalid.put(MANIFEST,entry.to_string(),Some("application/json"));assert!(read_manifest(&invalid).is_empty());}
    }
    #[test]
    fn datetime_group_native_cache_v7_records_and_two_saves_are_stable() {
        let starts=[datetime_serial_from_iso("2024-02-28T23:59:59").unwrap(),datetime_serial_from_iso("2024-02-29T00:00:00").unwrap(),datetime_serial_from_iso("2024-03-01T00:00:01").unwrap()];
        let mut wb=Workbook::new("Date and time");wb.fill(0,&[vec!["Date".into(),"Amount".into()],vec![(starts[0] as f64/86_400.).to_string(),"10".into()],vec![(starts[1] as f64/86_400.).to_string(),"20".into()],vec![(starts[2] as f64/86_400.).to_string(),"30".into()]]).unwrap();
        let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,4,2);s.rows=vec![0];s.columns.clear();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Quarters,DateUnit::Months,DateUnit::Days,DateUnit::Hours,DateUnit::Minutes,DateUnit::Seconds],bounds:Some(DateBounds::Seconds((starts[0],starts[2]))),day_interval:1});
        wb.create_pivot(s).unwrap();assert_eq!(wb.pivots[0].snapshot[1][0].as_f64(),Some(starts[0] as f64/86_400.));let layout=logical_fields_for_spec(&wb.pivots[0].snapshot,&wb.pivots[0].spec).unwrap();assert_eq!(layout.headers.len(),8);assert_eq!(layout.field_for_unit(DateUnit::Seconds),Some(0));assert_eq!(layout.field_for_unit(DateUnit::Minutes),Some(2));assert_eq!(layout.field_for_unit(DateUnit::Hours),Some(3));assert_eq!(layout.field_for_unit(DateUnit::Years),Some(7));
        let first=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let pkg=Package::read(&first).unwrap();let manifest=serde_json::from_str::<Value>(&pkg.text(MANIFEST).unwrap()).unwrap();assert_eq!(manifest[0]["version"],json!(7));let group=manifest[0]["date_group"].as_object().unwrap();let mut keys=group.keys().map(String::as_str).collect::<Vec<_>>();keys.sort_unstable();assert_eq!(keys,vec!["bounds_seconds","field","units"]);assert_eq!(group["bounds_seconds"],json!([starts[0],starts[2]]));
        let cache=xml::parse(&pkg.text("xl/pivotCache/pureofficeCache1.xml").unwrap()).unwrap();let fields=&cache.child("cacheFields").unwrap().children;assert_eq!(fields.len(),8);let base=&fields[0];let shared=base.child("sharedItems").unwrap();assert_eq!(shared.attr("containsDate"),Some("1"));for flag in ["containsNumber","containsString","containsBlank","containsSemiMixedTypes","containsMixedTypes"] {assert_eq!(shared.attr(flag),Some("0"),"{flag}");}assert_eq!(shared.children.iter().map(|item|item.attr("v").unwrap()).collect::<Vec<_>>(),vec!["2024-02-28T23:59:59","2024-02-29T00:00:00","2024-03-01T00:00:01"]);
        let field_group=base.child("fieldGroup").unwrap();assert_eq!(field_group.attr("base"),Some("0"));assert_eq!(field_group.attr("par"),Some("7"));let range=field_group.child("rangePr").unwrap();assert_eq!(range.attr("groupBy"),Some("seconds"));assert_eq!(range.attr("startDate"),Some("2024-02-28T23:59:59"));assert_eq!(range.attr("endDate"),Some("2024-03-01T00:00:01"));assert_eq!(range.attr("autoStart"),Some("0"));assert_eq!(range.attr("autoEnd"),Some("0"));assert!(range.attr("groupInterval").is_none());assert_eq!(field_group.child("groupItems").unwrap().children.len(),62);assert_eq!(field_group.child("groupItems").unwrap().children[0].attr("v"),Some("<2024-02-28T23:59:59"));assert_eq!(field_group.child("groupItems").unwrap().children[61].attr("v"),Some(">2024-03-01T00:00:01"));
        assert_eq!(fields[3].child("fieldGroup").unwrap().child("groupItems").unwrap().children.len(),26);assert_eq!(fields[2].child("fieldGroup").unwrap().child("groupItems").unwrap().children.len(),62);assert_eq!(fields[2].child("fieldGroup").unwrap().child("rangePr").unwrap().attr("groupBy"),Some("minutes"));assert_eq!(fields[2].child("fieldGroup").unwrap().attr("base"),Some("0"));
        let records=xml::parse(&pkg.text("xl/pivotCache/pureofficeRecords1.xml").unwrap()).unwrap();assert!(records.children.iter().all(|record|record.children.len()==2));let second=Workbook::open(&first,pureoffice_opc::FileKind::Xlsx,"Date and time roundtrip").unwrap().save(pureoffice_opc::FileKind::Xlsx).unwrap();let second_pkg=Package::read(&second).unwrap();for part in ["xl/pivotCache/pureofficeCache1.xml","xl/pivotCache/pureofficeRecords1.xml",MANIFEST] {assert_eq!(second_pkg.text(part),pkg.text(part),"{part}");}
        let mut reopened=Workbook::open(&second,pureoffice_opc::FileKind::Xlsx,"Date and time reopened").unwrap();assert_eq!(reopened.pivots[0].spec.date_group,wb.pivots[0].spec.date_group);assert_eq!(reopened.pivots[0].snapshot,wb.pivots[0].snapshot);reopened.model.set_user_input(0,2,2,"40").unwrap();reopened.refresh_pivot(0).unwrap();assert_eq!(reopened.pivots[0].snapshot[1][0],wb.pivots[0].snapshot[1][0]);
        let original=Package::read(&first).unwrap();let parts=original.parts.iter().map(|(name,_)|name).filter(|name|name.starts_with("xl/pivotTables/")||name.starts_with("xl/pivotCache/")||name.as_str()==MANIFEST).cloned().collect::<Vec<_>>();
        for variant in ["legacy bounds","extra interval","date extra","no time unit","future version"] {let mut invalid=original.clone();let mut manifest=serde_json::from_str::<Value>(&invalid.text(MANIFEST).unwrap()).unwrap();match variant {"legacy bounds"=>{manifest[0]["date_group"].as_object_mut().unwrap().remove("bounds_seconds");manifest[0]["date_group"]["bounds"]=Value::Null;},"extra interval"=>manifest[0]["date_group"]["day_interval"]=json!(1),"date extra"=>manifest[0]["date_group"]["extra"]=json!(true),"no time unit"=>manifest[0]["date_group"]["units"]=json!(["years"]),"future version"=>manifest[0]["version"]=json!(99),_=>unreachable!()};invalid.put(MANIFEST,manifest.to_string(),Some("application/json"));let before=Package::read(&invalid.write()).unwrap();let readonly=Workbook::open(&before.write(),pureoffice_opc::FileKind::Xlsx,"Malformed date-time manifest").unwrap();assert!(readonly.pivots.is_empty(),"{variant} was not fail-closed");assert!(foreign_warnings(&readonly).iter().any(|warning|warning.contains("preserved read-only")),"missing fail-closed warning for {variant}: {:?}",foreign_warnings(&readonly));let after=Package::read(&readonly.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();for part in &parts {assert_eq!(after.get(part),before.get(part),"{variant} changed {part}");}}
    }
    #[test]
    fn owned_pivot_auto_fit_width_witness_round_trips_best_fit_and_rejects_manual_change() {
        let mut wb=Workbook::new("Auto-fit width witness");wb.fill(0,&[vec!["Region".into(),"Amount".into()],vec!["East".into(),"10".into()],vec!["West".into(),"20".into()]]).unwrap();let source=wb.sheet_name(0).unwrap();let mut spec=spec();spec.source=source;spec.range=(1,1,3,2);spec.rows=vec![0];spec.columns.clear();spec.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];wb.create_pivot(spec).unwrap();let target=wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap() as u32;wb.model.set_columns_width(target,1,2,150.).unwrap();let fitted=wb.model.get_column_width(target,1).unwrap();wb.pivots[0].auto_fit_widths.insert(1,fitted);
        let first=wb.save(pureoffice_opc::FileKind::Xlsx).unwrap();let mut pkg=Package::read(&first).unwrap();let main=pkg.main_part().unwrap();let part=crate::preserve::sheet_parts(&pkg,&main).into_iter().find(|(name,_)|name==&wb.pivots[0].spec.target).unwrap().1;let original=pkg.text(&part).unwrap();let root=xml::parse(&original).unwrap();let cols=root.child("cols").unwrap();let width=fitted/calc::COLUMN_WIDTH_FACTOR;let band=format!("<cols><col min=\"1\" max=\"2\" width=\"{width:.17}\" customWidth=\"1\" style=\"0\" hidden=\"0\" bestFit=\"1\"/></cols>");let mut altered=original;altered.replace_range(cols.span.0..cols.span.1,&band);pkg.put(&part,altered,None);let source_with_band=pkg.write();
        let mut split=Package::read(&source_with_band).unwrap();let split_xml=split.text(&part).unwrap().replace("style=\"0\"","style=\"5\"");split.put(&part,split_xml,None);let model_sheet=wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap() as u32;patch_best_fit(&mut split,&part,&BTreeMap::from([(1,true),(2,false)]),model_sheet,&wb.model);let split_xml=split.text(&part).unwrap();let split_root=xml::parse(&split_xml).unwrap();let split_bands=split_root.child("cols").unwrap();assert_eq!(split_bands.children.len(),2);for (band,min,max,marker) in [(&split_bands.children[0],"1","1",Some("1")),(&split_bands.children[1],"2","2",None)] {assert_eq!(band.attr("min"),Some(min));assert_eq!(band.attr("max"),Some(max));assert_eq!(band.attr("style"),Some("5"));assert_eq!(band.attr("hidden"),Some("0"));assert_eq!(band.attr("bestFit"),marker);}
        for (kind,columns_xml) in [("overlap",format!("<cols><col min=\"1\" max=\"2\" width=\"{width:.17}\" bestFit=\"1\"/><col min=\"1\" max=\"1\" width=\"{width:.17}\" bestFit=\"1\"/></cols>")),("missing-width","<cols><col min=\"1\" max=\"2\" bestFit=\"1\"/></cols>".to_string())] {let mut malformed=Package::read(&source_with_band).unwrap();let mut sheet_xml=malformed.text(&part).unwrap();let root=xml::parse(&sheet_xml).unwrap();let cols=root.child("cols").unwrap();sheet_xml.replace_range(cols.span.0..cols.span.1,&columns_xml);malformed.put(&part,sheet_xml,None);let invalid=Workbook::open(&malformed.write(),pureoffice_opc::FileKind::Xlsx,"Ambiguous auto-fit columns").unwrap();assert_eq!(invalid.pivots[0].auto_fit_widths.get(1),None,"{kind} band granted a witness");}
        let mut unknown=Package::read(&source_with_band).unwrap();let mut entries=serde_json::from_str::<Value>(&unknown.text(MANIFEST).unwrap()).unwrap();entries[0]["version"]=json!(99);unknown.put(MANIFEST,entries.to_string(),Some("application/json"));let unknown=Workbook::open(&unknown.write(),pureoffice_opc::FileKind::Xlsx,"Unknown pivot manifest with bestFit").unwrap();assert!(unknown.pivots.iter().all(|pivot|pivot.auto_fit_widths.iter().next().is_none()));
        let mut reopened=Workbook::open(&source_with_band,pureoffice_opc::FileKind::Xlsx,"Auto-fit witness reopened").unwrap();let imported_width=reopened.model.get_column_width(target,1).unwrap();assert!(reopened.pivots[0].auto_fit_widths.get(1).is_some_and(|width|auto_fit_width_matches(width,fitted)),"map={:?}, model width={imported_width}, expected={fitted}, target={}, part={}, cols={}",reopened.pivots[0].auto_fit_widths.get(1),reopened.pivots[0].spec.target,part,Package::read(&source_with_band).unwrap().text(&part).unwrap_or_default());assert!(reopened.pivots[0].auto_fit_widths.get(2).is_some_and(|width|auto_fit_width_matches(width,fitted)));reopened.pivots[0].auto_fit_widths.remove(2);let second=reopened.save(pureoffice_opc::FileKind::Xlsx).unwrap();let second_pkg=Package::read(&second).unwrap();let second_root=xml::parse(&second_pkg.text(&part).unwrap()).unwrap();let columns=&second_root.child("cols").unwrap().children;let col1=columns.iter().find(|col|col.attr("min")==Some("1")&&col.attr("max")==Some("1")).unwrap();let col2=columns.iter().find(|col|col.attr("min")==Some("2")&&col.attr("max")==Some("2")).unwrap();assert_eq!(col1.attr("bestFit"),Some("1"));assert_ne!(col2.attr("bestFit"),Some("1"));for column in [col1,col2]{assert!(column.attr("style").is_none_or(|value|value=="0"));assert!(column.attr("hidden").is_none_or(|value|value=="0"));assert!(column.attr("width").and_then(|width|width.parse::<f64>().ok()).is_some_and(|width|auto_fit_width_matches(width*calc::COLUMN_WIDTH_FACTOR,fitted)));}
        let twice=Workbook::open(&second,pureoffice_opc::FileKind::Xlsx,"Auto-fit witness saved twice").unwrap();assert!(twice.pivots[0].auto_fit_widths.get(1).is_some_and(|width|auto_fit_width_matches(width,fitted)));assert_eq!(twice.pivots[0].auto_fit_widths.get(2),None);reopened.model.set_columns_width(target,1,1,120.).unwrap();let changed=reopened.save(pureoffice_opc::FileKind::Xlsx).unwrap();let changed_pkg=Package::read(&changed).unwrap();let changed_root=xml::parse(&changed_pkg.text(&part).unwrap()).unwrap();let changed_col=changed_root.child("cols").unwrap().children.iter().find(|col|col.attr("min").and_then(|v|v.parse::<u32>().ok()).is_some_and(|min|min<=1)&&col.attr("max").and_then(|v|v.parse::<u32>().ok()).is_some_and(|max|1<=max)).unwrap();assert_ne!(changed_col.attr("bestFit"),Some("1"));let manual=Workbook::open(&changed,pureoffice_opc::FileKind::Xlsx,"Manual width reopened").unwrap();assert_eq!(manual.pivots[0].auto_fit_widths.get(1),None);
    }
    #[test]
    fn auto_fit_width_restore_rejects_invalid_band_metadata() {
        use pureoffice_opc::Package;
        let mut wb=Workbook::new("Invalid auto-fit band metadata");wb.fill(0,&[vec!["Region".into(),"Amount".into()],vec!["East".into(),"10".into()],vec!["West".into(),"20".into()]]).unwrap();let mut spec=spec();spec.source=wb.sheet_name(0).unwrap();spec.range=(1,1,3,2);spec.rows=vec![0];spec.columns.clear();spec.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];wb.create_pivot(spec).unwrap();let target=wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap() as u32;wb.model.set_columns_width(target,1,2,150.).unwrap();let fitted=wb.model.get_column_width(target,1).unwrap();wb.pivots[0].auto_fit_widths.insert(1,fitted);let mut pkg=Package::read(&wb.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();let main=pkg.main_part().unwrap();let part=crate::preserve::sheet_parts(&pkg,&main).into_iter().find(|(name,_)|name==&wb.pivots[0].spec.target).unwrap().1;let original=pkg.text(&part).unwrap();let root=xml::parse(&original).unwrap();let cols=root.child("cols").unwrap();let width=fitted/calc::COLUMN_WIDTH_FACTOR;let valid= format!("<cols><col min=\"1\" max=\"2\" width=\"{width:.17}\" bestFit=\"1\"/></cols>");let mut valid_xml=original;valid_xml.replace_range(cols.span.0..cols.span.1,&valid);pkg.put(&part,valid_xml,None);let source=pkg.write();let replace_cols=|pkg:&mut Package,columns:&str|{let mut sheet_xml=pkg.text(&part).unwrap();let root=xml::parse(&sheet_xml).unwrap();let cols=root.child("cols").unwrap();sheet_xml.replace_range(cols.span.0..cols.span.1,columns);pkg.put(&part,sheet_xml,None);};
        let cases=[("nan","<cols><col min=\"1\" max=\"2\" width=\"NaN\" bestFit=\"1\"/></cols>".to_string()),("infinity","<cols><col min=\"1\" max=\"2\" width=\"inf\" bestFit=\"1\"/></cols>".to_string()),("negative",format!("<cols><col min=\"1\" max=\"2\" width=\"{}\" bestFit=\"1\"/></cols>",-width)),("zero","<cols><col min=\"1\" max=\"2\" width=\"0\" bestFit=\"1\"/></cols>".to_string()),("missing width","<cols><col min=\"1\" max=\"2\" bestFit=\"1\"/></cols>".to_string()),("missing bestFit",format!("<cols><col min=\"1\" max=\"2\" width=\"{width:.17}\"/></cols>")),("min zero",format!("<cols><col min=\"0\" max=\"1\" width=\"{width:.17}\" bestFit=\"1\"/></cols>")),("max out of range",format!("<cols><col min=\"1\" max=\"16385\" width=\"{width:.17}\" bestFit=\"1\"/></cols>")),("min out of range",format!("<cols><col min=\"16385\" max=\"16385\" width=\"{width:.17}\" bestFit=\"1\"/></cols>")),("reversed range",format!("<cols><col min=\"2\" max=\"1\" width=\"{width:.17}\" bestFit=\"1\"/></cols>")),("overlap",format!("<cols><col min=\"1\" max=\"2\" width=\"{width:.17}\" bestFit=\"1\"/><col min=\"2\" max=\"2\" width=\"{width:.17}\" bestFit=\"1\"/></cols>")),("duplicate",format!("<cols><col min=\"1\" max=\"2\" width=\"{width:.17}\" bestFit=\"1\"/><col min=\"1\" max=\"2\" width=\"{width:.17}\" bestFit=\"1\"/></cols>"))];
        for (kind,columns) in cases {let mut invalid=Package::read(&source).unwrap();replace_cols(&mut invalid,&columns);let mut pivots=read_parts(&invalid);restore_auto_fit_widths(&invalid,&wb.model,&mut pivots);assert!(pivots[0].auto_fit_widths.iter().next().is_none(),"{kind} metadata granted a witness");let before=invalid.text(&part).unwrap().to_owned();patch_best_fit(&mut invalid,&part,&BTreeMap::from([(1,true)]),target,&wb.model);if kind!="missing bestFit"{assert_eq!(invalid.text(&part).unwrap(),before,"writer changed {kind} metadata");}}
        let mut zero=Package::read(&source).unwrap();replace_cols(&mut zero,"<cols><col min=\"1\" max=\"2\" width=\"0\" bestFit=\"1\"/></cols>");wb.model.set_columns_width(target,1,1,0.).unwrap();let mut pivots=read_parts(&zero);restore_auto_fit_widths(&zero,&wb.model,&mut pivots);assert!(pivots[0].auto_fit_widths.iter().next().is_none(),"zero model width granted a witness");
    }

    #[test]
    fn column_band_preflight_handles_maximum_single_column_bands() {
        use std::fmt::Write as _;
        let mut worksheet=String::from("<worksheet><cols>");for column in 1..=16_384 {write!(&mut worksheet,"<col min=\"{column}\" max=\"{column}\" width=\"8\" bestFit=\"1\"/>").unwrap();}worksheet.push_str("</cols></worksheet>");let bands=column_bands(&worksheet).unwrap();assert_eq!(bands.len(),16_384);assert_eq!((bands[0].min,bands[0].max),(1,1));assert_eq!((bands[16_383].min,bands[16_383].max),(16_384,16_384));
        let unsorted=column_bands("<worksheet><cols><col min=\"2\" max=\"2\"/><col min=\"1\" max=\"1\"/></cols></worksheet>").unwrap();assert_eq!(unsorted.iter().map(|band|(band.min,band.max)).collect::<Vec<_>>(),vec![(2,2),(1,1)]);assert!(column_bands("<worksheet><cols><col min=\"1\" max=\"2\"/><col min=\"2\" max=\"3\"/></cols></worksheet>").is_none());assert!(column_bands("<worksheet><cols><col min=\"1\" max=\"16385\"/></cols></worksheet>").is_none());
    }

    #[test]
    fn grouped_native_writer_keeps_ordinary_filter_and_column_items() {
        let mut wb=Workbook::new("Grouped filter");wb.fill(0,&[vec!["Date".into(),"Amount".into(),"Region".into(),"Channel".into()],vec!["45292".into(),"10".into(),"East".into(),"A".into()],vec!["45351".into(),"20".into(),"West".into(),"B".into()]]).unwrap();
        let mut s=spec();s.source=wb.sheet_name(0).unwrap();s.range=(1,1,3,4);s.rows=vec![0];s.columns=vec![2];s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.filters=vec![PivotFilter {field:3,included:Some(vec![json!("A")])}];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years],bounds:None,day_interval:1});wb.create_pivot(s).unwrap();
        let pkg=Package::read(&wb.save(pureoffice_opc::FileKind::Xlsx).unwrap()).unwrap();let records=xml::parse(&pkg.text("xl/pivotCache/pureofficeRecords1.xml").unwrap()).unwrap();assert!(records.children.iter().all(|r|r.children.len()==4));
        let pivot=xml::parse(&pkg.text(&wb.pivots[0].part).unwrap()).unwrap();assert!(pivot.child("location").unwrap().attr("ref").unwrap().starts_with("A3:"));assert_eq!(pivot.child("pageFields").unwrap().children[0].attr("fld"),Some("3"));let columns=pivot.child("colItems").unwrap();assert_eq!(columns.attr("count"),Some("2"));assert!(columns.children.last().unwrap().attr("t")==Some("grand"));let channel=&pivot.child("pivotFields").unwrap().children[3];assert_eq!(channel.attr("axis"),Some("axisPage"));assert_eq!(channel.attr("multipleItemSelectionAllowed"),Some("1"));assert_eq!(channel.child("items").unwrap().children[1].attr("h"),Some("1"));assert!(pivot.child("pivotTableStyleInfo").is_some());
    }
    #[test]
    fn date_group_fixed_year_range_and_expansion_budget_are_bounded() {
        assert_eq!(group_items(DateUnit::Years,DateBounds::Days((1,MAX_DATE_SERIAL))).len(),8_102);
        let mut data=Vec::with_capacity(25_000);data.push(vec![json!("Date"),json!("Amount"),json!("A"),json!("B")]);data.extend((0..24_999).map(|_|vec![json!(45292),json!(1),json!("x"),json!("y")]));
        let mut s=spec();s.values=vec![PivotValue {field:1,aggregate:Aggregate::Sum}];s.columns.clear();s.rows=vec![0];s.date_group=Some(DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Months],bounds:None,day_interval:1});assert!(summarize(&data,&s).is_err());
    }
}
