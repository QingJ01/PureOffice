//! Measured cell text layout shared by the grid and PDF export; no GPUI types.

use pureoffice_sheet::calc::types::{Alignment,CellType,HorizontalAlignment as H,Style,VerticalAlignment as V};
use std::collections::BTreeMap;
use unicode_segmentation::UnicodeSegmentation;

pub fn font_px(size:i32)->f32 {(if size>0 {size} else {11}) as f32*13./11.}
pub fn font_family(name:&str)->&'static str {crate::fonts::family(name).unwrap_or(crate::theme::UI_FONT)}

pub(crate) fn fit_pivot_label_columns(wb:&mut pureoffice_sheet::Workbook,index:usize,mut measure:impl FnMut(&Style,&str)->f32) {
    let Some(pivot)=wb.pivots.get(index) else{return;};if pivot.foreign.is_some(){return;}let target=pivot.spec.target.clone();let snapshot=pivot.snapshot.clone();let spec=pivot.spec.clone();let mut witnesses=pivot.auto_fit_widths.clone();
    let Ok(table)=pureoffice_sheet::pivot::summarize(&snapshot,&spec) else{return;};let output_width=table.first().map_or(0,|row|row.len()) as i32;witnesses.retain(|column,_|column>0&&column<=output_width);
    let Some(sheet)=wb.sheet_names().iter().position(|name|name==&target).map(|index|index as u32) else{return;};let mut widths=BTreeMap::<i32,f32>::new();
    for (row,values) in table.iter().enumerate() {for (column,value) in values.iter().enumerate() {
        let Some(label)=value.as_str().filter(|label|!label.is_empty()) else{continue;};let column=column as i32+1;
        let width=wb.model.get_column_width(sheet,column).unwrap_or(90.);let is_default=pureoffice_sheet::pivot::auto_fit_width_matches(width,90.);let witnessed=witnesses.get(column).is_some_and(|expected|pureoffice_sheet::pivot::auto_fit_width_matches(width,expected));if witnesses.get(column).is_some()&&!witnessed{witnesses.remove(column);}
        if !is_default&&!witnessed {continue;}
        let style=wb.model.get_cell_style(sheet,row as i32+1,column).unwrap_or_default();let required=measure(&style,label)+6.;
        if required.is_finite()&&f64::from(required)>width {widths.entry(column).and_modify(|width|*width=width.max(required)).or_insert(required);}
    }}
    for (column,width) in widths {
        let current=wb.model.get_column_width(sheet,column).unwrap_or(90.);let is_default=pureoffice_sheet::pivot::auto_fit_width_matches(current,90.);let witnessed=witnesses.get(column).is_some_and(|expected|pureoffice_sheet::pivot::auto_fit_width_matches(current,expected));if (is_default||witnessed)&&wb.model.set_columns_width(sheet,column,column,f64::from(width)).is_ok()&&let Ok(actual)=wb.model.get_column_width(sheet,column)&&actual>current{witnesses.insert(column,actual);}
    }
    if let Some(pivot)=wb.pivots.get_mut(index){pivot.auto_fit_widths=witnesses;}
}

#[derive(Clone,Copy,Debug,PartialEq)]
pub enum Horizontal {Left,Center,Right}

pub fn horizontal(alignment:Option<&Alignment>,kind:Option<CellType>) -> Horizontal {
    match alignment.map(|a|&a.horizontal) {
        Some(H::Center|H::CenterContinuous)=>Horizontal::Center,
        Some(H::Right)=>Horizontal::Right,
        None|Some(H::General)=>match kind {Some(CellType::Number)=>Horizontal::Right,Some(CellType::LogicalValue|CellType::ErrorValue)=>Horizontal::Center,_=>Horizontal::Left},
        _=>Horizontal::Left,
    }
}

pub fn block_top(alignment:Option<&Alignment>,height:f32,block_height:f32,unit:f32) -> f32 {
    let pad=3.*unit;
    match alignment.map(|a|&a.vertical) {
        Some(V::Top|V::Justify)=>2.*unit,
        Some(V::Center|V::Distributed)=>pad+(height-2.*pad-block_height).max(0.)/2.,
        _=>(height-pad-block_height).max(0.),
    }
}

pub fn lines(text:&str,width:f32,wrap:bool,mut measure:impl FnMut(&str)->f32) -> Vec<String> {
    let mut out=vec![];
    for paragraph in text.replace("\r\n","\n").replace('\r',"\n").split('\n') {
        if !wrap {out.push(paragraph.into());continue;}
        let mut line=String::new();
        for word in paragraph.split_word_bounds() {
            if word.chars().all(char::is_whitespace) {if !line.is_empty() {line.push_str(word);}continue;}
            if !line.is_empty()&&measure(&format!("{line}{word}"))>width {out.push(line.trim_end().into());line.clear();}
            if measure(word)<=width {line.push_str(word);} else {
                for grapheme in word.graphemes(true) {
                    if !line.is_empty()&&measure(&format!("{line}{grapheme}"))>width {out.push(std::mem::take(&mut line));}
                    line.push_str(grapheme);
                }
            }
        }
        out.push(line.trim_end().into());
    }
    out
}

pub fn single_line(text:String) -> String {
    if text.contains(['\r','\n']) {text.replace("\r\n"," ").replace(['\r','\n']," ")} else {text}
}

pub struct WrappedLayout {
    pub lines:Vec<String>,
    pub width:f32,
    pub line_height:f32,
    pub top:f32,
}

impl WrappedLayout {
    pub fn visible_lines(&self,height:f32) -> impl Iterator<Item=(f32,&str)> {
        self.lines.iter().enumerate().map(|(i,s)|(self.top+i as f32*self.line_height,s.as_str()))
            .take_while(move |(y,_)|*y<height).filter(move |(y,_)|*y+self.line_height>0.)
    }
}

pub fn wrapped_layout(text:&str,width:f32,height:f32,line_height:f32,unit:f32,alignment:Option<&Alignment>,measure:impl FnMut(&str)->f32) -> WrappedLayout {
    let width=width.max(0.);let line_height=line_height.max(1.);
    let lines=lines(text,width,true,measure);
    let block_height=lines.len() as f32*line_height;
    let top=match alignment.map(|a|&a.vertical) {
        Some(V::Top|V::Justify)=>2.*unit,
        Some(V::Center|V::Distributed)=>(height-block_height)/2.,
        _=>height-3.*unit-block_height,
    };
    WrappedLayout {lines,width,line_height,top}
}

#[cfg(test)]
mod tests {
    use super::*;
    use pureoffice_opc::{chart::{Chart,ChartKind,Series},FileKind};
    use pureoffice_sheet::{history::WorkbookHistory,pivot::{Aggregate,DateBounds,DateGrouping,DateUnit,PivotSpec,PivotValue},Workbook};

    fn measure(s:&str) -> f32 {s.graphemes(true).count() as f32}

    fn source_workbook(axis:&str)->Workbook {
        let mut wb=Workbook::new("Pivot labels");wb.fill(0,&[
            vec!["Date".into(),"Amount".into(),"Region".into()],
            vec!["45350".into(),"8".into(),axis.into()],
            vec!["45351".into(),"18".into(),axis.into()],
            vec!["45352".into(),"3".into(),axis.into()],
            vec!["45353".into(),"4".into(),axis.into()],
        ]).unwrap();
        wb
    }

    fn pivot_spec(wb:&Workbook,grouped:bool)->PivotSpec {
        PivotSpec {source:wb.sheet_name(0).unwrap(),range:(1,1,5,3),rows:vec![0],columns:vec![2],values:vec![PivotValue {field:1,aggregate:Aggregate::Sum}],filters:vec![],date_group:grouped.then_some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:Some(DateBounds::Days((45350,45353))),day_interval:2}),numeric_group:None,manual_groups:vec![],target:String::new()}
    }

    fn every_n_output(axis:&str)->Workbook {let mut wb=source_workbook(axis);wb.create_pivot(pivot_spec(&wb,true)).unwrap();wb}

    fn output_sheet(wb:&Workbook)->u32 {wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap() as u32}

    fn fit_labels(wb:&mut Workbook,index:usize) {fit_pivot_label_columns(wb,index,|_,label|label.chars().count() as f32*7.);}

    #[test]
    fn pivot_label_widths_are_saved_and_chart_anchors_follow_model_coordinates() {
        let mut wb=source_workbook("A long column axis category");let mut history=WorkbookHistory::new(&wb);
        wb.create_pivot(pivot_spec(&wb,true)).unwrap();fit_labels(&mut wb,0);let witnesses=wb.pivots[0].auto_fit_widths.clone();assert!(witnesses.iter().next().is_some());assert!(history.record(&wb));
        let sheet=output_sheet(&wb);let target=wb.pivots[0].spec.target.clone();let row_width=wb.model.get_column_width(sheet,1).unwrap();let axis_width=wb.model.get_column_width(sheet,2).unwrap();
        assert!(row_width>90.);assert!(axis_width>90.);
        let bytes=wb.save(FileKind::Xlsx).unwrap();let reopened=Workbook::open(&bytes,FileKind::Xlsx,"Reloaded pivot labels").unwrap();let reopened_sheet=reopened.sheet_names().iter().position(|name|name==&target).unwrap() as u32;
        assert!((reopened.model.get_column_width(reopened_sheet,1).unwrap()-row_width).abs()<0.01);assert!((reopened.model.get_column_width(reopened_sheet,2).unwrap()-axis_width).abs()<0.01);

        assert!(history.undo(&mut wb).unwrap());assert!(wb.pivots.is_empty());assert_eq!(wb.sheet_names().len(),1);
        assert!(history.redo(&mut wb).unwrap());assert_eq!(wb.pivots[0].auto_fit_widths,witnesses);let sheet=output_sheet(&wb);assert!(wb.model.get_column_width(sheet,1).unwrap()>90.);assert!(wb.model.get_column_width(sheet,2).unwrap()>90.);
        let chart=Chart {title:"Anchored".into(),kind:ChartKind::Column,categories:vec!["A".into()],series:vec![Series {name:"Value".into(),values:vec![Some(1.)],category_formula:None,value_formula:None,plot:None,x:None}],colors:vec![]};
        let part=wb.add_chart(sheet,chart,Some((1,3,3,4))).unwrap();let object=wb.charts.iter().find(|chart|chart.part==part).unwrap();let rect=wb.chart_rect(object).unwrap();
        assert_eq!((rect.x,rect.y),wb.cell_origin(sheet,4,3).unwrap());assert!(rect.x>0.);
    }
    #[test]
    fn datetime_pivot_full_sentinel_width_is_saved_and_undone_atomically() {
        use pureoffice_sheet::pivot::datetime_serial_from_iso;
        let start=datetime_serial_from_iso("2024-02-29T00:00:00").unwrap();let end=datetime_serial_from_iso("2024-03-01T00:00:00").unwrap();let source=["2024-02-28T23:59:59","2024-02-29T00:00:00","2024-03-01T00:00:00"].map(|value|(datetime_serial_from_iso(value).unwrap() as f64/86_400.).to_string());let mut wb=Workbook::new("Date-time pivot labels");wb.fill(0,&[vec!["Date".into(),"Amount".into(),"Region".into()],vec![source[0].clone(),"8".into(),"A long datetime column title".into()],vec![source[1].clone(),"18".into(),"A long datetime column title".into()],vec![source[2].clone(),"3".into(),"A long datetime column title".into()]]).unwrap();let spec=PivotSpec {source:wb.sheet_name(0).unwrap(),range:(1,1,4,3),rows:vec![0],columns:vec![2],values:vec![PivotValue {field:1,aggregate:Aggregate::Sum}],filters:vec![],date_group:Some(DateGrouping {field:0,units:vec![DateUnit::Seconds],bounds:Some(DateBounds::Seconds((start,end))),day_interval:1}),numeric_group:None,manual_groups:vec![],target:String::new()};let mut history=WorkbookHistory::new(&wb);wb.create_pivot(spec).unwrap();fit_labels(&mut wb,0);assert!(history.record(&wb));let target=wb.pivots[0].spec.target.clone();let sheet=output_sheet(&wb);let row_width=wb.model.get_column_width(sheet,1).unwrap();let axis_width=wb.model.get_column_width(sheet,2).unwrap();assert!(row_width>90.);assert!(axis_width>90.);let bytes=wb.save(FileKind::Xlsx).unwrap();let reopened=Workbook::open(&bytes,FileKind::Xlsx,"Reloaded date-time labels").unwrap();let reopened_sheet=reopened.sheet_names().iter().position(|name|name==&target).unwrap() as u32;assert!((reopened.model.get_column_width(reopened_sheet,1).unwrap()-row_width).abs()<0.01);assert!((reopened.model.get_column_width(reopened_sheet,2).unwrap()-axis_width).abs()<0.01);
        assert!(history.undo(&mut wb).unwrap());assert!(wb.pivots.is_empty());assert_eq!(wb.sheet_names().len(),1);assert!(history.redo(&mut wb).unwrap());let sheet=output_sheet(&wb);assert!((wb.model.get_column_width(sheet,1).unwrap()-row_width).abs()<0.01);assert!((wb.model.get_column_width(sheet,2).unwrap()-axis_width).abs()<0.01);
    }

    #[test]
    fn pivot_label_widths_change_in_single_configure_and_refresh_history_steps() {
        let mut configured=source_workbook("Axis");configured.create_pivot(pivot_spec(&configured,false)).unwrap();let mut history=WorkbookHistory::new(&configured);
        let mut spec=configured.pivots[0].spec.clone();spec.date_group=pivot_spec(&configured,true).date_group;configured.configure_pivot(0,spec).unwrap();fit_labels(&mut configured,0);let configured_witnesses=configured.pivots[0].auto_fit_widths.clone();assert!(configured_witnesses.iter().next().is_some());assert!(history.record(&configured));
        let sheet=output_sheet(&configured);assert!(configured.model.get_column_width(sheet,1).unwrap()>90.);
        assert!(history.undo(&mut configured).unwrap());assert!(configured.pivots[0].spec.date_group.is_none());assert_eq!(configured.model.get_column_width(output_sheet(&configured),1).unwrap(),90.);
        assert!(history.redo(&mut configured).unwrap());assert_eq!(configured.pivots[0].auto_fit_widths,configured_witnesses);assert!(configured.model.get_column_width(output_sheet(&configured),1).unwrap()>90.);

        let mut refreshed=every_n_output("A");let sheet=output_sheet(&refreshed);fit_labels(&mut refreshed,0);let initial_witnesses=refreshed.pivots[0].auto_fit_widths.clone();let mut history=WorkbookHistory::new(&refreshed);
        for row in 2..=5 {refreshed.model.set_user_input(0,row,3,"'A much longer column axis label").unwrap();}refreshed.model.evaluate();assert!(history.record(&refreshed));
        assert_eq!(refreshed.model.get_column_width(sheet,2).unwrap(),90.);refreshed.refresh_pivot(0).unwrap();fit_labels(&mut refreshed,0);assert!(history.record(&refreshed));
        let fitted=refreshed.model.get_column_width(sheet,2).unwrap();let fitted_witnesses=refreshed.pivots[0].auto_fit_widths.clone();assert!(fitted>90.);assert!(fitted_witnesses.iter().next().is_some());
        assert!(history.undo(&mut refreshed).unwrap());assert_eq!(refreshed.model.get_column_width(sheet,2).unwrap(),90.);assert_eq!(refreshed.pivots[0].auto_fit_widths,initial_witnesses);
        assert!(history.redo(&mut refreshed).unwrap());assert_eq!(refreshed.model.get_column_width(sheet,2).unwrap(),fitted);assert_eq!(refreshed.pivots[0].auto_fit_widths,fitted_witnesses);
        refreshed.model.set_columns_width(sheet,2,2,75.).unwrap();fit_labels(&mut refreshed,0);assert_eq!(refreshed.model.get_column_width(sheet,2).unwrap(),75.);assert_eq!(refreshed.pivots[0].auto_fit_widths.get(2),None);
    }

    #[test]
    fn pivot_auto_fit_width_witness_survives_remove_and_convert_history() {
        for keep_values in [false,true] {let mut wb=every_n_output("A long category axis label");fit_labels(&mut wb,0);let sheet=output_sheet(&wb);let width=wb.model.get_column_width(sheet,2).unwrap();assert!(width>90.);let witnesses=wb.pivots[0].auto_fit_widths.clone();assert!(witnesses.iter().next().is_some());let mut history=WorkbookHistory::new(&wb);wb.remove_pivot(0,keep_values).unwrap();assert!(history.record(&wb));assert!(wb.pivots.is_empty());assert!(history.undo(&mut wb).unwrap());assert_eq!(wb.pivots[0].auto_fit_widths,witnesses);assert_eq!(wb.model.get_column_width(output_sheet(&wb),2).unwrap(),width);assert!(history.redo(&mut wb).unwrap());assert!(wb.pivots.is_empty());}
    }

    #[test]
    fn pivot_label_widths_preserve_nondefault_columns_and_leave_other_sheets_alone() {
        let mut wb=every_n_output("A long column axis category");let sheet=output_sheet(&wb);wb.model.set_columns_width(sheet,1,1,120.).unwrap();fit_labels(&mut wb,0);
        assert_eq!(wb.model.get_column_width(sheet,1).unwrap(),120.);assert!(wb.model.get_column_width(sheet,2).unwrap()>90.);
        fit_pivot_label_columns(&mut wb,99,|_,_|f32::MAX);assert_eq!(wb.model.get_column_width(0,1).unwrap(),90.);
    }

    #[test]
    fn auto_fitted_hour_width_survives_save_and_grows_for_year_axis() {
        use pureoffice_sheet::pivot::datetime_serial_from_iso;
        use pureoffice_opc::Package;
        fn best_fit_part(bytes:&[u8])->String {let pkg=Package::read(bytes).unwrap();pkg.parts.iter().filter(|(part,_)|part.starts_with("xl/worksheets/sheet")).find_map(|(part,_)|pkg.text(part).filter(|xml|xml.contains("bestFit=\"1\"")).map(|_|part.clone())).expect("owned pivot column bestFit")}
        fn has_best_fit_column(pkg:&Package,part:&str,column:u32)->bool {pkg.text(part).and_then(|xml|pureoffice_opc::xml::parse(&xml)).and_then(|root|root.child("cols").map(|cols|cols.children.iter().any(|col|matches!(col.attr("bestFit"),Some("1"|"true"))&&col.attr("min").and_then(|value|value.parse::<u32>().ok()).is_some_and(|min|min<=column)&&col.attr("max").and_then(|value|value.parse::<u32>().ok()).is_some_and(|max|column<=max)))).unwrap_or(false)}
        fn configure_ymdh(wb:&mut Workbook,start:i64,end:i64) {let group=DateGrouping {field:0,units:vec![DateUnit::Years,DateUnit::Months,DateUnit::Days,DateUnit::Hours],bounds:Some(DateBounds::Seconds((start,end))),day_interval:1};let layout=pureoffice_sheet::pivot::logical_fields(&wb.pivots[0].snapshot,Some(&group)).unwrap();let mut spec=wb.pivots[0].spec.clone();spec.date_group=Some(group.clone());spec.rows=group.units.iter().map(|unit|layout.field_for_unit(*unit).unwrap()).collect();wb.configure_pivot(0,spec).unwrap();}
        let start=datetime_serial_from_iso("2024-01-01T12:00:00").unwrap();let end=datetime_serial_from_iso("2025-01-01T12:00:00").unwrap();let values=[start,end].map(|ticks|(ticks as f64/86_400.).to_string());let mut wb=Workbook::new("Pivot width witness");wb.fill(0,&[vec!["Observation timestamp UTC".into(),"Amount".into()],vec![values[0].clone(),"1".into()],vec![values[1].clone(),"2".into()]]).unwrap();let spec=PivotSpec {source:wb.sheet_name(0).unwrap(),range:(1,1,3,2),rows:vec![0],columns:vec![],values:vec![PivotValue {field:1,aggregate:Aggregate::Sum}],filters:vec![],date_group:Some(DateGrouping {field:0,units:vec![DateUnit::Hours],bounds:Some(DateBounds::Seconds((start,end))),day_interval:1}),numeric_group:None,manual_groups:vec![],target:String::new()};wb.create_pivot(spec).unwrap();fit_pivot_label_columns(&mut wb,0,|_,label|if label.len()>20 {140.}else{60.});let target=wb.pivots[0].spec.target.clone();let sheet=output_sheet(&wb);let hour_width=wb.model.get_column_width(sheet,1).unwrap();assert!(hour_width>90.);let bytes=wb.save(FileKind::Xlsx).unwrap();let part=best_fit_part(&bytes);let mut reopened=Workbook::open(&bytes,FileKind::Xlsx,"Reopened pivot width witness").unwrap();assert!(pureoffice_sheet::pivot::auto_fit_width_matches(reopened.pivots[0].auto_fit_widths.get(1).unwrap(),hour_width));configure_ymdh(&mut reopened,start,end);fit_pivot_label_columns(&mut reopened,0,|_,label|if label.contains("(Year)") {230.}else{60.});let year_width=reopened.model.get_column_width(output_sheet(&reopened),1).unwrap();assert!(year_width>hour_width,"Year axis should grow past the saved Hours witness");assert_eq!(reopened.sheet_names().iter().position(|name|name==&target).unwrap() as u32,output_sheet(&reopened));let configured=reopened.save(FileKind::Xlsx).unwrap();let once=Workbook::open(&configured,FileKind::Xlsx,"First configured save").unwrap();assert!(once.pivots[0].auto_fit_widths.get(1).is_some_and(|width|pureoffice_sheet::pivot::auto_fit_width_matches(width,year_width)));let second=once.save(FileKind::Xlsx).unwrap();let twice=Workbook::open(&second,FileKind::Xlsx,"Second configured save").unwrap();assert!(twice.pivots[0].auto_fit_widths.get(1).is_some_and(|width|pureoffice_sheet::pivot::auto_fit_width_matches(width,year_width)));let first_pkg=Package::read(&configured).unwrap();let second_pkg=Package::read(&second).unwrap();assert_eq!(first_pkg.text("xl/pureoffice/pivots.json"),second_pkg.text("xl/pureoffice/pivots.json"));assert_eq!(first_pkg.text("xl/pivotCache/pureofficeRecords1.xml"),second_pkg.text("xl/pivotCache/pureofficeRecords1.xml"));assert!(second_pkg.text(&part).is_some_and(|xml|xml.contains("bestFit=\"1\"")));
        let mut manual=Workbook::open(&bytes,FileKind::Xlsx,"Manually resized witness").unwrap();let manual_sheet=output_sheet(&manual);let manual_width=hour_width+12.;manual.model.set_columns_width(manual_sheet,1,1,manual_width).unwrap();fit_pivot_label_columns(&mut manual,0,|_,_|230.);assert!(pureoffice_sheet::pivot::auto_fit_width_matches(manual.model.get_column_width(manual_sheet,1).unwrap(),manual_width));assert_eq!(manual.pivots[0].auto_fit_widths.get(1),None);let manual_saved=manual.save(FileKind::Xlsx).unwrap();assert!(!has_best_fit_column(&Package::read(&manual_saved).unwrap(),&part,1));let mut manual_reopen=Workbook::open(&manual_saved,FileKind::Xlsx,"Manual resize reopened").unwrap();configure_ymdh(&mut manual_reopen,start,end);fit_pivot_label_columns(&mut manual_reopen,0,|_,_|230.);assert!(pureoffice_sheet::pivot::auto_fit_width_matches(manual_reopen.model.get_column_width(output_sheet(&manual_reopen),1).unwrap(),manual_width));
        let mut legacy_pkg=Package::read(&bytes).unwrap();let xml=legacy_pkg.text(&part).unwrap().replace(" bestFit=\"1\"","");legacy_pkg.put(&part,xml,None);let legacy_bytes=legacy_pkg.write();let mut legacy=Workbook::open(&legacy_bytes,FileKind::Xlsx,"Legacy unmarked width").unwrap();assert_eq!(legacy.pivots[0].auto_fit_widths.get(1),None);configure_ymdh(&mut legacy,start,end);fit_pivot_label_columns(&mut legacy,0,|_,_|230.);assert!(pureoffice_sheet::pivot::auto_fit_width_matches(legacy.model.get_column_width(output_sheet(&legacy),1).unwrap(),hour_width));
    }

    #[test]
    fn manual_pivot_width_witness_survives_rename_refresh_and_history() {
        use pureoffice_opc::Package;
        use pureoffice_sheet::pivot::{Aggregate,ManualGroup,ManualGrouping,PivotSpec,PivotValue,summarize};
        let ungrouped="An ungrouped source item whose label remains visible";let mut wb=Workbook::new("Manual width witness");wb.fill(0,&[
            vec!["Category".into(),"Amount".into()],
            vec!["A".into(),"10".into()],
            vec!["B".into(),"20".into()],
            vec!["A".into(),"15".into()],
            vec![ungrouped.into(),"30".into()],
        ]).unwrap();
        let manual=ManualGrouping {field:0,groups:vec![ManualGroup {name:"First".into(),members:vec![serde_json::json!("A")]},ManualGroup {name:"Second".into(),members:vec![serde_json::json!("B")]}]};let spec=PivotSpec {source:wb.sheet_name(0).unwrap(),range:(1,1,5,2),rows:vec![2],columns:vec![],values:vec![PivotValue {field:1,aggregate:Aggregate::Sum},PivotValue {field:0,aggregate:Aggregate::Count}],filters:vec![],date_group:None,numeric_group:None,manual_groups:vec![manual],target:String::new()};wb.create_pivot(spec).unwrap();fit_labels(&mut wb,0);let sheet=output_sheet(&wb);let initial_width=wb.model.get_column_width(sheet,1).unwrap();let initial_witness=wb.pivots[0].auto_fit_widths.clone();assert!(initial_witness.get(1).is_some());let mut history=WorkbookHistory::new(&wb);
        let mut renamed=wb.pivots[0].spec.clone();renamed.manual_groups.first_mut().unwrap().groups[0].name="A considerably longer first manual group label that expands its fitted column".into();wb.configure_pivot(0,renamed).unwrap();fit_labels(&mut wb,0);assert!(history.record(&wb));let long_width=wb.model.get_column_width(sheet,1).unwrap();let long_witness=wb.pivots[0].auto_fit_widths.clone();assert!(long_width>initial_width);assert!(long_witness.get(1).is_some());
        assert!(history.undo(&mut wb).unwrap());assert_eq!(wb.pivots[0].spec.manual_groups.first().unwrap().groups[0].name,"First");assert!((wb.model.get_column_width(output_sheet(&wb),1).unwrap()-initial_width).abs()<0.01);assert_eq!(wb.pivots[0].auto_fit_widths,initial_witness);
        assert!(history.redo(&mut wb).unwrap());assert_eq!(wb.pivots[0].spec.manual_groups.first().unwrap().groups[0].name,"A considerably longer first manual group label that expands its fitted column");assert!((wb.model.get_column_width(output_sheet(&wb),1).unwrap()-long_width).abs()<0.01);assert_eq!(wb.pivots[0].auto_fit_widths,long_witness);
        let bytes=wb.save(FileKind::Xlsx).unwrap();let pkg=Package::read(&bytes).unwrap();let part=pkg.parts.iter().filter(|(part,_)|part.starts_with("xl/worksheets/sheet")).find_map(|(part,_)|pkg.text(part).filter(|xml|xml.contains("bestFit=\"1\"")).map(|_|part.clone())).expect("manual pivot bestFit witness in worksheet XML");assert!(pkg.text(&part).unwrap().contains("bestFit=\"1\""));let mut reopened=Workbook::open(&bytes,FileKind::Xlsx,"Reopened manual width").unwrap();let reopened_sheet=output_sheet(&reopened);assert!((reopened.model.get_column_width(reopened_sheet,1).unwrap()-long_width).abs()<0.01);assert!(reopened.pivots[0].auto_fit_widths.get(1).is_some_and(|width|pureoffice_sheet::pivot::auto_fit_width_matches(width,long_width)));
        let mut next=reopened.pivots[0].spec.clone();next.manual_groups.first_mut().unwrap().groups[1].name="An even longer second manual group label proving the reopened witness can continue growing".into();reopened.configure_pivot(0,next).unwrap();fit_labels(&mut reopened,0);let renamed_width=reopened.model.get_column_width(output_sheet(&reopened),1).unwrap();assert!(renamed_width>long_width,"reopened witness must allow a longer manual label to expand");
        let new_ungrouped="A newly refreshed ungrouped category with a substantially longer label than every saved group caption";reopened.model.set_user_input(0,4,1,new_ungrouped).unwrap();reopened.refresh_pivot(0).unwrap();fit_labels(&mut reopened,0);let refreshed_width=reopened.model.get_column_width(output_sheet(&reopened),1).unwrap();assert!(refreshed_width>renamed_width,"a newly visible ungrouped label must expand its fitted column");assert!(summarize(&reopened.pivots[0].snapshot,&reopened.pivots[0].spec).unwrap().iter().flatten().any(|value|value.as_str()==Some(new_ungrouped)));
        let mut custom=Workbook::open(&bytes,FileKind::Xlsx,"Manual narrow width").unwrap();let custom_sheet=output_sheet(&custom);custom.model.set_columns_width(custom_sheet,1,1,42.).unwrap();fit_pivot_label_columns(&mut custom,0,|_,_|500.);assert_eq!(custom.model.get_column_width(custom_sheet,1).unwrap(),42.);assert_eq!(custom.pivots[0].auto_fit_widths.get(1),None);
    }

    #[test]
    fn word_cjk_grapheme_long_word_and_hard_breaks() {
        assert_eq!(lines("alpha beta gamma",10.,true,measure),["alpha beta","gamma"]);
        assert_eq!(lines("甲乙丙丁",2.,true,measure),["甲乙","丙丁"]);
        assert_eq!(lines("a\u{301}a\u{301}",1.,true,measure),["a\u{301}","a\u{301}"]);
        assert_eq!(lines("abcdefgh",3.,true,measure),["abc","def","gh"]);
        assert_eq!(lines("one\r\n\r\ntwo\rthree",20.,true,measure),["one","","two","three"]);
        assert_eq!(lines("alpha beta",1.,false,|_|panic!("unwrapped text must not be measured")),["alpha beta"]);
        assert_eq!(single_line("one\r\ntwo\rthree\nfour".into()),"one two three four");
        assert_eq!(single_line("unwrapped 中文".into()),"unwrapped 中文");
        assert_eq!(lines("",0.,true,measure),[""]);
        assert_eq!(lines("abc",0.,true,measure),["a","b","c"]);
        assert_eq!(lines("👩‍👩‍👧‍👦X",0.,true,measure),["👩‍👩‍👧‍👦","X"]);
        assert_eq!(lines("  alpha  beta  ",12.,true,measure),["alpha  beta"]);
    }

    #[test]
    fn wrapped_cell_block_positions_zoom_merge_width_and_clipping() {
        for zoom in [0.5,1.,1.5,2.] {
            for (vertical,y) in [(V::Top,2.),(V::Justify,2.),(V::Center,10.),(V::Distributed,10.),(V::Bottom,17.)] {
                let alignment=Alignment {vertical,wrap_text:true,..Default::default()};
                let layout=wrapped_layout("alpha beta gamma delta",10.*zoom,80.*zoom,20.*zoom,zoom,Some(&alignment),|s|measure(s)*zoom);
                assert_eq!(layout.lines,["alpha beta","gamma","delta"]);
                assert!((layout.top-y*zoom).abs()<0.01);
                assert_eq!(layout.visible_lines(80.*zoom).count(),3);
            }
        }
        let narrow=wrapped_layout("alpha beta gamma",6.,100.,10.,1.,None,measure);
        let merged=wrapped_layout("alpha beta gamma",18.,100.,10.,1.,None,measure);
        assert_eq!(narrow.lines.len(),3);assert_eq!(merged.lines.len(),1);assert_eq!(merged.width,18.);
        let clipped=wrapped_layout("a b c d e f",1.,12.,10.,1.,None,measure);
        assert_eq!(clipped.visible_lines(12.).collect::<Vec<_>>(),[(-1.,"f")]);
        let centered=wrapped_layout("a b c d e f",1.,12.,10.,1.,Some(&Alignment {vertical:V::Center,..Default::default()}),measure);
        assert_eq!(centered.visible_lines(12.).collect::<Vec<_>>(),[(-4.,"c"),(6.,"d")]);
        let empty=wrapped_layout("",-1.,0.,0.,1.,None,measure);assert_eq!(empty.width,0.);assert_eq!(empty.visible_lines(0.).count(),0);
    }

    #[test]
    fn horizontal_alignment_and_default_bottom() {
        assert_eq!(block_top(None,80.,20.,1.),57.);
        for (horizontal_alignment,kind,expected) in [(H::Left,CellType::Number,Horizontal::Left),(H::Right,CellType::Text,Horizontal::Right),(H::Center,CellType::Text,Horizontal::Center),(H::CenterContinuous,CellType::Text,Horizontal::Center),(H::General,CellType::Number,Horizontal::Right),(H::General,CellType::Text,Horizontal::Left),(H::General,CellType::LogicalValue,Horizontal::Center),(H::General,CellType::ErrorValue,Horizontal::Center)] {
            let a=Alignment {horizontal:horizontal_alignment,..Default::default()};assert_eq!(horizontal(Some(&a),Some(kind)),expected);
        }
    }
}
