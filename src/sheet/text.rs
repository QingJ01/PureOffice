//! Measured cell text layout shared by the grid and PDF export; no GPUI types.

use pureoffice_sheet::calc::types::{Alignment,CellType,HorizontalAlignment as H,Style,VerticalAlignment as V};
use std::collections::BTreeMap;
use unicode_segmentation::UnicodeSegmentation;

pub fn font_px(size:i32)->f32 {(if size>0 {size} else {11}) as f32*13./11.}
pub fn font_family(name:&str)->&'static str {crate::fonts::family(name).unwrap_or(crate::theme::UI_FONT)}

pub(crate) fn fit_pivot_label_columns(wb:&mut pureoffice_sheet::Workbook,index:usize,mut measure:impl FnMut(&Style,&str)->f32) {
    let Some(pivot)=wb.pivots.get(index) else{return;};if pivot.foreign.is_some(){return;}
    let target=pivot.spec.target.clone();let Ok(table)=pureoffice_sheet::pivot::summarize(&pivot.snapshot,&pivot.spec) else{return;};
    let Some(sheet)=wb.sheet_names().iter().position(|name|name==&target).map(|index|index as u32) else{return;};
    let mut widths=BTreeMap::<i32,f32>::new();
    for (row,values) in table.iter().enumerate() {for (column,value) in values.iter().enumerate() {
        let Some(label)=value.as_str().filter(|label|!label.is_empty()) else{continue;};let column=column as i32+1;
        let width=wb.model.get_column_width(sheet,column).unwrap_or(90.);if (width-90.).abs()>f64::EPSILON {continue;}
        let style=wb.model.get_cell_style(sheet,row as i32+1,column).unwrap_or_default();let required=measure(&style,label)+6.;
        if required.is_finite()&&required>90. {widths.entry(column).and_modify(|width|*width=width.max(required)).or_insert(required);}
    }}
    for (column,width) in widths {
        if wb.model.get_column_width(sheet,column).is_ok_and(|width|(width-90.).abs()<=f64::EPSILON) {
            let _=wb.model.set_columns_width(sheet,column,column,f64::from(width));
        }
    }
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
    use pureoffice_sheet::{history::WorkbookHistory,pivot::{Aggregate,DateGrouping,DateUnit,PivotSpec,PivotValue},Workbook};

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
        PivotSpec {source:wb.sheet_name(0).unwrap(),range:(1,1,5,3),rows:vec![0],columns:vec![2],values:vec![PivotValue {field:1,aggregate:Aggregate::Sum}],filters:vec![],date_group:grouped.then_some(DateGrouping {field:0,units:vec![DateUnit::Days],bounds:Some((45350,45353)),day_interval:2}),numeric_group:None,target:String::new()}
    }

    fn every_n_output(axis:&str)->Workbook {let mut wb=source_workbook(axis);wb.create_pivot(pivot_spec(&wb,true)).unwrap();wb}

    fn output_sheet(wb:&Workbook)->u32 {wb.sheet_names().iter().position(|name|name==&wb.pivots[0].spec.target).unwrap() as u32}

    fn fit_labels(wb:&mut Workbook,index:usize) {fit_pivot_label_columns(wb,index,|_,label|label.chars().count() as f32*7.);}

    #[test]
    fn pivot_label_widths_are_saved_and_chart_anchors_follow_model_coordinates() {
        let mut wb=source_workbook("A long column axis category");let mut history=WorkbookHistory::new(&wb);
        wb.create_pivot(pivot_spec(&wb,true)).unwrap();fit_labels(&mut wb,0);assert!(history.record(&wb));
        let sheet=output_sheet(&wb);let target=wb.pivots[0].spec.target.clone();let row_width=wb.model.get_column_width(sheet,1).unwrap();let axis_width=wb.model.get_column_width(sheet,2).unwrap();
        assert!(row_width>90.);assert!(axis_width>90.);
        let bytes=wb.save(FileKind::Xlsx).unwrap();let reopened=Workbook::open(&bytes,FileKind::Xlsx,"Reloaded pivot labels").unwrap();let reopened_sheet=reopened.sheet_names().iter().position(|name|name==&target).unwrap() as u32;
        assert!((reopened.model.get_column_width(reopened_sheet,1).unwrap()-row_width).abs()<0.01);assert!((reopened.model.get_column_width(reopened_sheet,2).unwrap()-axis_width).abs()<0.01);

        assert!(history.undo(&mut wb).unwrap());assert!(wb.pivots.is_empty());assert_eq!(wb.sheet_names().len(),1);
        assert!(history.redo(&mut wb).unwrap());let sheet=output_sheet(&wb);assert!(wb.model.get_column_width(sheet,1).unwrap()>90.);assert!(wb.model.get_column_width(sheet,2).unwrap()>90.);
        let chart=Chart {title:"Anchored".into(),kind:ChartKind::Column,categories:vec!["A".into()],series:vec![Series {name:"Value".into(),values:vec![Some(1.)],category_formula:None,value_formula:None}],colors:vec![]};
        let part=wb.add_chart(sheet,chart,Some((1,3,3,4))).unwrap();let object=wb.charts.iter().find(|chart|chart.part==part).unwrap();let rect=wb.chart_rect(object).unwrap();
        assert_eq!((rect.x,rect.y),wb.cell_origin(sheet,4,3).unwrap());assert!(rect.x>0.);
    }

    #[test]
    fn pivot_label_widths_change_in_single_configure_and_refresh_history_steps() {
        let mut configured=source_workbook("Axis");configured.create_pivot(pivot_spec(&configured,false)).unwrap();let mut history=WorkbookHistory::new(&configured);
        let mut spec=configured.pivots[0].spec.clone();spec.date_group=pivot_spec(&configured,true).date_group;configured.configure_pivot(0,spec).unwrap();fit_labels(&mut configured,0);assert!(history.record(&configured));
        let sheet=output_sheet(&configured);assert!(configured.model.get_column_width(sheet,1).unwrap()>90.);
        assert!(history.undo(&mut configured).unwrap());assert!(configured.pivots[0].spec.date_group.is_none());assert_eq!(configured.model.get_column_width(output_sheet(&configured),1).unwrap(),90.);
        assert!(history.redo(&mut configured).unwrap());assert!(configured.model.get_column_width(output_sheet(&configured),1).unwrap()>90.);

        let mut refreshed=every_n_output("A");let sheet=output_sheet(&refreshed);fit_labels(&mut refreshed,0);let mut history=WorkbookHistory::new(&refreshed);
        for row in 2..=5 {refreshed.model.set_user_input(0,row,3,"'A much longer column axis label").unwrap();}refreshed.model.evaluate();assert!(history.record(&refreshed));
        assert_eq!(refreshed.model.get_column_width(sheet,2).unwrap(),90.);refreshed.refresh_pivot(0).unwrap();fit_labels(&mut refreshed,0);assert!(history.record(&refreshed));
        let fitted=refreshed.model.get_column_width(sheet,2).unwrap();assert!(fitted>90.);
        assert!(history.undo(&mut refreshed).unwrap());assert_eq!(refreshed.model.get_column_width(sheet,2).unwrap(),90.);
        assert!(history.redo(&mut refreshed).unwrap());assert_eq!(refreshed.model.get_column_width(sheet,2).unwrap(),fitted);
        refreshed.model.set_columns_width(sheet,2,2,75.).unwrap();fit_labels(&mut refreshed,0);assert_eq!(refreshed.model.get_column_width(sheet,2).unwrap(),75.);
    }

    #[test]
    fn pivot_label_widths_preserve_nondefault_columns_and_leave_other_sheets_alone() {
        let mut wb=every_n_output("A long column axis category");let sheet=output_sheet(&wb);wb.model.set_columns_width(sheet,1,1,120.).unwrap();fit_labels(&mut wb,0);
        assert_eq!(wb.model.get_column_width(sheet,1).unwrap(),120.);assert!(wb.model.get_column_width(sheet,2).unwrap()>90.);
        fit_pivot_label_columns(&mut wb,99,|_,_|f32::MAX);assert_eq!(wb.model.get_column_width(0,1).unwrap(),90.);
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
