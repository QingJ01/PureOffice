use crate::{Workbook,Source};
use pureoffice_opc::{FileKind,compatibility::Report};

impl Workbook {
    pub fn has_macros(&self) -> bool { matches!(&self.source,Source::Ooxml(p) if p.has_macros()) }

    pub fn compatibility_report(&self, kind: FileKind) -> Report {
        use FileKind::*;
        let mut r=Report::default();
        if self.date1904_converted {r.add("sheet.date1904","此文件原为 1904 日期系统，已换算为 1900 系统：日期显示不变，保存后按 1900 系统存储；公式中直接写的日期序列号不会换算","This file used the 1904 date system and was converted to 1900: dates look the same and are saved in the 1900 system; serial numbers typed directly into formulas are not converted",false);}
        let pivot_warnings=crate::pivot::foreign_warnings(self);
        for warning in &pivot_warnings {r.add_detail("sheet.pivots",format!("外部透视表：{warning}"),warning.clone(),false);}
        if let Source::Legacy {filters_lost,conditional_lost}=&self.source {
            if *filters_lost {r.add("sheet.filters","源 XLS 包含未能完整读入的筛选条件；行隐藏状态保留","Source XLS contains filter criteria that could not be fully imported; hidden rows are retained",false);}
            if *conditional_lost {r.add("sheet.conditional","源 XLS 中有条件格式未能读入模型；本次保存无法恢复这些源记录","Some source XLS conditional-format records were not imported; saving cannot recover those source records",false);}
        }
        if self.has_macros()&&kind!=Xlsm {r.add("sheet.macros","宏格式或 VBA 部件必须保存为 .xlsm；不允许去掉宏","VBA or a macro-enabled workbook requires .xlsm; macro removal is blocked",true);}
        if kind==Xls&&(self.pivots.iter().any(|p|p.spec.numeric_group.is_some())||pivot_warnings.iter().any(|warning|warning.contains("Numeric range grouping"))) {r.add("sheet.pivots.numeric_group","XLS 无法保留透视表数值区间分组；请另存为 XLSX","XLS cannot preserve numeric pivot grouping; save as XLSX",true);}
        if (!self.charts.is_empty()||!self.pivots.is_empty()||crate::pivot::has_foreign_parts(self))&&!matches!(kind,Xlsx|Xlsm|Xltx) {
            r.add("sheet.objects","图表和数据透视表必须使用 XLSX 系列格式","Charts and pivot tables require XLSX; save a copy as .xlsx",true);
        }
        if self.validations.values().any(|rules|!rules.is_empty())&&!matches!(kind,Xlsx|Xlsm|Xltx) {
            r.add("sheet.data-validation","单元格数据验证规则不能写入目标格式；保存后将丢失","Cell data validation rules cannot be written to the destination format and will be lost",false);
        }
        if self.comments.values().any(|notes|!notes.is_empty())&&!matches!(kind,Xlsx|Xlsm|Xltx) {
            r.add("sheet.comments","批注不能写入目标格式；保存后将丢失","Cell comments cannot be written to the destination format and will be lost",false);
        }
        if self.has_links()&&!matches!(kind,Xlsx|Xlsm|Xltx) {
            r.add("sheet.links","超链接不能写入目标格式；保存后只保留显示文字","Hyperlinks cannot be written to the destination format; only their text is kept",false);
        }
        if kind==Xls&&(0..self.sheet_names().len() as u32).any(|s|self.tab_color(s).is_some()) {
            r.add("sheet.tab-color","XLS 不保存工作表标签颜色","XLS does not keep sheet tab colors",false);
        }
        crate::ext::compat(self,kind,&mut r);
        if !matches!(kind,Xls|Csv|Tsv) {return r;}
        let names=self.sheet_names();
        let defined=if kind==Xls {crate::xls_names::plan(self)} else {Default::default()};let name_indexes=defined.indexes();
        if kind==Xls {
            r.add("sheet.legacy","XLS 按有限模型重建；高级样式、页面设置、未知部件和工作簿元数据不能完整保留","XLS is rebuilt from a limited model; advanced styles, page settings, unknown parts and workbook metadata are not fully preserved",false);
            let (valid_fonts, font_count)=crate::xls::xls_font_compatibility(self);
            if !valid_fonts||font_count>1022 {
                r.add("sheet.fonts","有效字体名称须为 1–31 个 UTF-16 单元且不能含 NUL，字号须为 1–409 磅，字体族须为 0–5，字体表最多 1022 项；请另存为 .xlsx","Effective XLS fonts require 1–31 UTF-16 units without NUL, sizes of 1–409 points, family values of 0–5, and no more than 1022 FONT records; save as .xlsx",true);
            }
            if crate::xls::xls_color_compatibility(self).is_err() {
                r.add("sheet.colors","有效字体／填充／边框颜色必须能解析为 RGB，XLS 调色板最多容纳 56 种颜色；请另存为 .xlsx","Effective font, fill and border colors must resolve to RGB and fit the 56-color XLS palette; save as .xlsx",true);
            }
            if crate::xls_rules::filters_lost(self) {r.add("sheet.filters","部分筛选超出 BIFF8 范围、两项条件或支持的类型限制；仅写出支持的筛选，保留行隐藏状态","Some filters exceed BIFF8 bounds, two criteria, or supported types; supported criteria and hidden rows are retained",false);}
            if defined.lost {r.add("sheet.names","部分定义名称不是可写入 XLS 的引用／区域，其他名称公式及筛选等内建名称将丢失；名称不得超过 255 个 UTF-16 单元或与单元格引用冲突，无效名称会阻止保存","Some defined names are not XLS references/areas; other name formulas and filter/other built-ins are omitted. Names must fit 255 UTF-16 units and not conflict with cell references; invalid names block saving",defined.invalid);}
        } else {
            r.add("sheet.text","CSV/TSV 只保存第一张工作表的显示值（不是当前工作表）；样式、公式和工作簿结构不保留","CSV/TSV saves displayed values of the first worksheet (not the active sheet); styles, formulas and workbook structure are not retained",false);
            if names.len()>1 {r.add("sheet.extra-sheets","其他工作表不会写入目标文件","Other worksheets are omitted from the destination file",false);}
        }
        for si in 0..names.len() as u32 {
            if kind==Xls {
                let (rows,cols)=self.used(si);
                if rows>65536||cols>256 {r.add("sheet.bounds","内容超出 XLS 的 65536 行或 256 列限制；请另存为 .xlsx","Content exceeds the XLS limit of 65536 rows or 256 columns; save as .xlsx",true);}
                for loss in crate::xls_rules::cf_plan(self,si).losses {r.add_detail("sheet.conditional",loss.zh,loss.en,false);}
                if let Ok(ws)=self.model.get_model().workbook.worksheet(si) {
                    for row in &ws.rows {
                        if row.custom_height||row.hidden {
                            if !(1..=65536).contains(&row.r) {r.add("sheet.bounds","内容超出 XLS 的 65536 行或 256 列限制；请另存为 .xlsx","Content exceeds the XLS limit of 65536 rows or 256 columns; save as .xlsx",true);}
                            if row.height!=0.&&(!row.height.is_finite()||!(0.1..=409.6).contains(&row.height)) {r.add("sheet.row-height","XLS 行高须为 0.1–409.6 磅（零行高按隐藏行保存）；请另存为 .xlsx","XLS row heights must be 0.1–409.6 points (zero-height rows are saved as hidden); save as .xlsx",true);}
                        }
                    }
                    for (row,col,_) in ws.sheet_data.cells() {
                        let content=self.model.get_cell_content(si,row,col).unwrap_or_default();
                        if content.starts_with('=')&&crate::xls_formula::compile_with_names(&content,&names,&name_indexes,si as usize).is_none() {
                            r.add("sheet.formulas","部分公式无法转为 XLS，保存后只能保留计算结果","Some formulas cannot be compiled to XLS and will be saved as calculated values only",false);
                        }
                        if content.encode_utf16().count()>32767 {r.add("sheet.string-limit","单元格文本超出 XLS 的 32767 字符限制；请缩短内容","Cell text exceeds the XLS limit of 32767 characters; shorten the content",true);}
                    }
                }
            }
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cf_messages(w:&Workbook)->Vec<String> {w.compatibility_report(FileKind::Xls).issues.into_iter().filter(|i|i.code=="sheet.conditional").map(|i|i.zh).collect()}

    #[test]
    fn cf_losses_follow_current_rules_after_xlsx_import_delete_and_undo() {
        use crate::calc::{cf_types::{CfRule,CfRuleInput,ValueOperator},types::Color};
        let mut w=Workbook::new("native CF");
        w.model.add_conditional_formatting(0,"A2:C11",CfRuleInput::Formula {formula:"$C2=\"Y\"".into(),format:crate::fill_style(Some("#00FF00"),None),stop_if_true:true}).unwrap();
        w.model.add_conditional_formatting(0,"B2:B11",CfRuleInput::CellIs {operator:ValueOperator::GreaterThan,formula:"50".into(),formula2:None,format:crate::fill_style(Some("#FF0000"),None),stop_if_true:false}).unwrap();
        w.model.add_conditional_formatting(0,"D2:D11",CfRuleInput::DataBar {min:None,max:None,positive_color:Color::Rgb("#0000FF".into()),negative_color:Color::Rgb("#FF0000".into()),is_gradient:false,show_value:true}).unwrap();
        let mut w=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"imported").unwrap();
        assert!(matches!(w.source,Source::Ooxml(_)));
        let messages=cf_messages(&w);assert_eq!(messages.len(),2);
        assert!(messages.iter().any(|m|m.contains("区域 D2:D11")&&m.ends_with("数据条规则需要 CF12，XLS 导出不写入该规则。")));
        assert!(messages.iter().any(|m|m.contains("区域 B2:B11")&&m.contains("stopIfTrue=true")));
        assert!(!messages.iter().any(|m|m.contains("色阶")||m.contains("图标")||m.contains("差分")||m.contains("公式无法")));
        let mut history=crate::history::WorkbookHistory::new(&w);
        let bar=w.cf_list(0).into_iter().find(|r|matches!(r.cf_rule,CfRule::DataBar {..})).unwrap().index;
        w.cf_delete(0,bar).unwrap();assert!(history.record(&w));
        let rule=w.cf_list(0).into_iter().find(|r|r.range=="B2:B11").unwrap();
        assert_eq!(cf_messages(&w),vec![format!("工作表“Sheet1”区域 B2:B11（规则优先级 {}）：经典 CF 隐含 stopIfTrue=true；该规则的“遇真停止”关闭状态无法保留。",rule.priority)]);
        history.undo(&mut w).unwrap();assert!(cf_messages(&w).iter().any(|m|m.contains("CF12")));
        history.redo(&mut w).unwrap();assert!(!cf_messages(&w).iter().any(|m|m.contains("CF12")));
        let mut w=Workbook::open(&w.save(FileKind::Xlsx).unwrap(),FileKind::Xlsx,"deleted bar").unwrap();assert_eq!(cf_messages(&w).len(),1);
        let rule=w.cf_list(0).into_iter().find(|r|r.range=="B2:B11").unwrap();let mut edit=w.cf_edit(0,rule.index).unwrap();edit.stop_if_true=true;
        w.cf_update(0,rule.index,&rule.range,edit).unwrap();assert!(cf_messages(&w).is_empty());
        for kind in [FileKind::Xls,FileKind::Xlsx] {let back=Workbook::open(&w.save(kind).unwrap(),kind,"supported").unwrap();assert!(cf_messages(&back).is_empty());}
        while let Some(rule)=w.cf_list(0).into_iter().next() {w.cf_delete(0,rule.index).unwrap();}assert!(cf_messages(&w).is_empty());
    }

    #[test]
    fn cf12_warnings_name_only_present_kinds_and_each_range() {
        use crate::calc::{cf_types::{CfRuleInput,Cfvo,ColorScaleThreshold,IconThreshold,icon_set_icons},types::Color};
        let mut w=Workbook::new("kinds");
        for range in ["A1:A3","B1:B3"] {w.model.add_conditional_formatting(0,range,CfRuleInput::ColorScale {thresholds:vec![ColorScaleThreshold {cfvo:Cfvo::Min,color:Color::Rgb("#00FF00".into())},ColorScaleThreshold {cfvo:Cfvo::Max,color:Color::Rgb("#FF0000".into())}]}).unwrap();}
        let thresholds=icon_set_icons("3TrafficLights1").unwrap().into_iter().enumerate().map(|(i,(icon,color))|IconThreshold {icon,color,cfvo:Cfvo::Percent(i as f64*33.),is_strict:true}).collect();
        w.model.add_conditional_formatting(0,"C1:C3",CfRuleInput::IconSet {thresholds,show_value:true}).unwrap();
        let messages=cf_messages(&w);assert_eq!(messages.len(),3);assert_eq!(messages.iter().filter(|m|m.contains("色阶规则需要 CF12")).count(),2);assert_eq!(messages.iter().filter(|m|m.contains("图标规则需要 CF12")).count(),1);
        for range in ["A1:A3","B1:B3","C1:C3"] {assert!(messages.iter().any(|m|m.contains(range)));}
        assert!(!messages.iter().any(|m|m.contains("数据条")||m.contains("stopIfTrue")));
    }

    #[test]
    fn cf_formula_dxf_and_bounds_losses_are_separate_and_not_cf12() {
        use crate::calc::{cf_types::CfRuleInput,types::{Dxf,NumFmt}};
        let mut w=Workbook::new("loss reasons");
        w.model.add_conditional_formatting(0,"A1",CfRuleInput::Formula {formula:"IFERROR(A1,0)".into(),format:crate::fill_style(Some("#FFFF00"),None),stop_if_true:false}).unwrap();
        w.model.add_conditional_formatting(0,"B1",CfRuleInput::Formula {formula:"1".into(),format:Dxf {num_fmt:Some(NumFmt {num_fmt_id:164,format_code:"0.00".into()}),..Default::default()},stop_if_true:true}).unwrap();
        w.model.add_conditional_formatting(0,"IW1",CfRuleInput::Formula {formula:"1".into(),format:crate::fill_style(Some("#FFFF00"),None),stop_if_true:true}).unwrap();
        let formula=format!("SUM({})",vec![format!("\"{}\"","中".repeat(255));20].join(","));
        w.model.add_conditional_formatting(0,"D1",CfRuleInput::Formula {formula,format:crate::fill_style(Some("#FFFF00"),None),stop_if_true:true}).unwrap();
        let messages=cf_messages(&w);assert_eq!(messages.len(),4);
        assert!(messages.iter().any(|m|m.contains("区域 A1")&&m.ends_with("公式无法编译为 BIFF8，XLS 导出不写入该规则。")));
        assert!(messages.iter().any(|m|m.contains("区域 B1")&&m.ends_with("数字格式无法写入经典 CF，该差分属性将丢失。")));
        assert!(messages.iter().any(|m|m.contains("区域 IW1")&&m.contains("应用区域超出 BIFF8")));
        assert!(messages.iter().any(|m|m.contains("区域 D1")&&m.ends_with("公式无法编译为 BIFF8，XLS 导出不写入该规则。")));
        assert!(!messages.iter().any(|m|m.contains("CF12")||m.contains("stopIfTrue")));
    }

    #[test]
    fn compatibility_bounds_and_formula_values() {
        let mut w=Workbook::new("compat");
        w.model.set_user_input(0,1,1,"=IFERROR(1,0)").unwrap();
        assert!(w.compatibility_report(FileKind::Xls).has("sheet.formulas"));
        let bytes=w.save(FileKind::Xls).unwrap();
        let back=Workbook::open(&bytes,FileKind::Xls,"back").unwrap();
        assert_eq!(back.model.get_formatted_cell_value(0,1,1).unwrap(),"1");
        assert!(!back.model.get_cell_content(0,1,1).unwrap().starts_with('='));
        for (row,col) in [(65537,1),(1,257)] {
            let mut w=Workbook::new("bounds");w.model.set_user_input(0,row,col,"keep").unwrap();
            assert!(w.compatibility_report(FileKind::Xls).blocked());assert!(w.save(FileKind::Xls).is_err());
            assert_eq!(w.model.get_cell_content(0,row,col).unwrap(),"keep");
        }
    }

    #[test]
    fn xls_date_formula_matrix_roundtrips_without_formula_loss_warning() {
        let mut w=Workbook::new("date formula matrix");
        let formulas=[
            (1,1,"=DATE(1900,1,1)"),
            (1,2,"=DAY(A1)"),
            (1,3,"=MONTH(A1)"),
            (1,4,"=YEAR(A1)"),
            (1,5,"=TEXT(A1,\"yyyy-mm-dd\")"),
            (1,6,"=DATEVALUE(\"1/1/1900\")"),
            (1,7,"=WEEKNUM(1)"),
            (1,8,"=WEEKNUM(60)"),
        ];
        for (row,col,formula) in formulas {w.model.set_user_input(0,row,col,formula).unwrap();}
        w.model.evaluate();
        let values:Vec<_>=formulas.iter().map(|&(row,col,_)| (
            w.model.get_model().get_cell_value_by_index(0,row,col).unwrap(),
            w.model.get_formatted_cell_value(0,row,col).unwrap(),
        )).collect();
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.formulas"));
        let xls=w.save(FileKind::Xls).unwrap();
        let back=Workbook::open(&xls,FileKind::Xls,"date formula matrix").unwrap();
        for (i,(row,col,formula)) in formulas.iter().enumerate() {
            assert_eq!(back.model.get_cell_content(0,*row,*col).unwrap(),*formula);
            assert_eq!(back.model.get_model().get_cell_value_by_index(0,*row,*col).unwrap(),values[i].0);
            assert_eq!(back.model.get_formatted_cell_value(0,*row,*col).unwrap(),values[i].1);
        }
    }

    #[test]
    fn unsupported_and_invalid_arity_functions_still_have_xls_formula_loss_warning() {
        for formula in ["=IFERROR(1,0)","=WEEKNUM()"] {
            let mut w=Workbook::new("unsupported formula");
            w.model.set_user_input(0,1,1,formula).unwrap();
            assert!(w.compatibility_report(FileKind::Xls).has("sheet.formulas"),"{formula}");
        }
    }

    #[test]
    fn weeknum_conditional_formatting_remains_unsupported() {
        use crate::calc::cf_types::CfRuleInput;
        let mut w=Workbook::new("weeknum conditional");
        w.model.add_conditional_formatting(0,"A1",CfRuleInput::Formula {
            formula:"WEEKNUM(A1)>0".into(),format:crate::fill_style(Some("#FFFF00"),None),stop_if_true:true,
        }).unwrap();
        assert!(w.compatibility_report(FileKind::Xls).has("sheet.conditional"));
    }
    #[test]
    fn validation_loss_is_reported_for_limited_formats_only() {
        use crate::{DataValidation,DvKind};
        let mut w=Workbook::new("validation compatibility");
        w.dv_add(0,DataValidation{sqref:"A1".into(),kind:DvKind::List,formula1:Some("\"a,b\"".into()),..Default::default()}).unwrap();
        for kind in [FileKind::Xls,FileKind::Csv,FileKind::Tsv] {assert!(w.compatibility_report(kind).has("sheet.data-validation"),"{kind:?}");}
        for kind in [FileKind::Xlsx,FileKind::Xlsm,FileKind::Xltx] {assert!(!w.compatibility_report(kind).has("sheet.data-validation"),"{kind:?}");}
    }

    #[test]
    fn compatibility_macro_protection_and_safe_roundtrip() {
        let bytes=Workbook::new("macro").save(FileKind::Xlsm).unwrap();
        let mut p=pureoffice_opc::Package::read(&bytes).unwrap();
        p.put("xl/vbaProject.bin",b"opaque VBA".to_vec(),Some("application/vnd.ms-office.vbaProject"));
        let w=Workbook::open(&p.write(),FileKind::Xlsm,"macro").unwrap();
        for k in [FileKind::Xlsx,FileKind::Xls,FileKind::Csv] {assert!(w.save(k).unwrap_err().to_string().contains("VBA"));}
        let saved=w.save(FileKind::Xlsm).unwrap();
        let back=pureoffice_opc::Package::read(&saved).unwrap();
        assert_eq!(back.get("xl/vbaProject.bin"),Some(&b"opaque VBA"[..]));
        assert!(w.compatibility_report(FileKind::Xlsm).is_empty());
    }

    fn font_report(name: &str, size: i32) -> Report {
        let mut w=Workbook::new("font bounds");
        let mut style=crate::calc::types::Style::default();
        style.font.name=name.into();
        style.font.sz=size;
        w.model.set_selected_cell(1,1).unwrap();
        w.model.on_paste_styles(&[vec![style]]).unwrap();
        w.compatibility_report(FileKind::Xls)
    }

    #[test]
    fn xls_font_name_and_size_limits_are_blocking() {
        assert!(!font_report(&"a".repeat(31),12).has("sheet.fonts"));
        assert!(font_report(&"a".repeat(32),12).has("sheet.fonts"));
        assert!(!font_report(&format!("{}a","😀".repeat(15)),12).has("sheet.fonts"));
        assert!(font_report(&"😀".repeat(16),12).has("sheet.fonts"));
        assert!(font_report("",12).has("sheet.fonts"));
        assert!(font_report("bad\0font",12).has("sheet.fonts"));
        assert!(!font_report("Arial",409).has("sheet.fonts"));
        assert!(font_report("Arial",410).has("sheet.fonts"));
        assert!(font_report("Arial",410).blocked());
    }

    #[test]
    fn xls_font_bounds_ignore_unreferenced_font_pool_entries() {
        let mut w=Workbook::new("unused font");
        let mut workbook=w.model.get_model().workbook.clone();
        let mut unused=crate::calc::types::Font::default();
        unused.name="x".repeat(32);
        unused.sz=410;
        workbook.styles.fonts.push(unused);
        let model=crate::calc::Model::from_workbook(workbook,crate::LANG).unwrap();
        w.model=crate::UserModel::from_model(model);
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.fonts"));
    }

    fn workbook_with_font_metadata(has_cell: bool, row_index: i32, column_index: i32) -> Workbook {
        let mut w=Workbook::new("font metadata bounds");
        if has_cell {w.model.set_user_input(0,1,1,"1").unwrap();}
        let mut workbook=w.model.get_model().workbook.clone();
        let mut style=crate::calc::types::Style::default();
        style.font.name="x".repeat(32);
        let style_index=workbook.styles.create_new_style(&style);
        let worksheet=&mut workbook.worksheets[0];
        if let Some(row)=worksheet.rows.iter_mut().find(|r| r.r==row_index) {
            row.custom_format=true;
            row.s=style_index;
        } else {
            worksheet.rows.push(crate::calc::types::Row {
                r:row_index,height:15.0,custom_format:true,custom_height:false,s:style_index,hidden:false,
            });
        }
        worksheet.cols.push(crate::calc::types::Col {
            min:column_index,max:column_index,width:9.0,custom_width:false,hidden:false,style:Some(style_index),
        });
        let model=crate::calc::Model::from_workbook(workbook,crate::LANG).unwrap();
        w.model=crate::UserModel::from_model(model);
        w
    }

    #[test]
    fn xls_font_metadata_is_limited_to_used_row_and_column_bounds() {
        let empty=workbook_with_font_metadata(false,1,1);
        assert!(!empty.compatibility_report(FileKind::Xls).has("sheet.fonts"));
        let outside=workbook_with_font_metadata(true,2,2);
        assert!(!outside.compatibility_report(FileKind::Xls).has("sheet.fonts"));
        let inside=workbook_with_font_metadata(true,1,1);
        assert!(inside.compatibility_report(FileKind::Xls).has("sheet.fonts"));
    }

    fn workbook_with_fonts(count: usize) -> Workbook {
        let mut w=Workbook::new("font table");
        let mut matrix=vec![vec![crate::calc::types::Style::default();255];4];
        for i in 0..count {
            matrix[i/255][i%255].font.name=format!("F{i:04}");
        }
        w.model.set_selected_cell(1,1).unwrap();
        w.model.set_selected_range(1,1,4,255).unwrap();
        w.model.on_paste_styles(&matrix).unwrap();
        w
    }

    #[test]
    fn xls_font_table_accepts_limit_and_blocks_one_over() {
        let at_limit=workbook_with_fonts(1018);
        assert!(!at_limit.compatibility_report(FileKind::Xls).has("sheet.fonts"));
        let over=workbook_with_fonts(1019);
        assert!(over.compatibility_report(FileKind::Xls).has("sheet.fonts"));
        assert!(over.compatibility_report(FileKind::Xls).blocked());
    }

    fn workbook_with_palette_colors(count: usize) -> Workbook {
        use crate::calc::types::{BorderItem, BorderStyle, Color, Style};
        let mut w=Workbook::new("palette limit");
        let mut row=vec![Style::default();count];
        for (i, style) in row.iter_mut().enumerate() {
            let color=Color::Rgb(format!("#{:06X}",i+1));
            match i%3 {
                0 => style.font.color=color,
                1 => style.fill.color=color,
                _ => style.border.left=Some(BorderItem {style:BorderStyle::Thin,color}),
            }
        }
        w.model.set_selected_cell(1,1).unwrap();
        w.model.set_selected_range(1,1,1,count as i32).unwrap();
        w.model.on_paste_styles(&[row]).unwrap();
        w
    }

    #[test]
    fn xls_shared_palette_accepts_56_and_rejects_57_across_components() {
        let accepted=workbook_with_palette_colors(56);
        assert!(!accepted.compatibility_report(FileKind::Xls).has("sheet.colors"));
        assert!(accepted.save(FileKind::Xls).is_ok());
        let rejected=workbook_with_palette_colors(57);
        assert!(rejected.compatibility_report(FileKind::Xls).has("sheet.colors"));
        assert!(rejected.compatibility_report(FileKind::Xls).blocked());
        assert!(rejected.save(FileKind::Xls).is_err());
        assert!(crate::xls::export(&rejected).is_err());
    }

    #[test]
    fn xls_palette_rejects_invalid_colors_but_ignores_unused_pool_styles() {
        use crate::calc::types::{Color, Style};
        for color in [Color::Rgb("#GGGGGG".into()),Color::Rgb("bad".into()),Color::Theme(-1,0.),Color::Theme(12,0.),Color::Theme(4,1.1),Color::Theme(4,f64::NAN)] {
            let mut w=Workbook::new("invalid palette");
            let mut style=Style::default();
            style.fill.color=color;
            w.model.set_selected_cell(1,1).unwrap();
            w.model.on_paste_styles(&[vec![style]]).unwrap();
            assert!(w.compatibility_report(FileKind::Xls).has("sheet.colors"));
            assert!(w.save(FileKind::Xls).is_err());
            assert!(crate::xls::export(&w).is_err());
        }
        let mut w=Workbook::new("unused palette style");
        let mut workbook=w.model.get_model().workbook.clone();
        let mut unused=Style::default();
        unused.fill.color=Color::Rgb("bad".into());
        workbook.styles.create_new_style(&unused);
        w.model=crate::UserModel::from_model(crate::calc::Model::from_workbook(workbook,crate::LANG).unwrap());
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.colors"));
    }

    #[test]
    fn xls_font_count_deduplicates_resolved_case_and_theme_equivalent_colors() {
        use crate::calc::types::{Color, Style};
        let mut w=Workbook::new("equivalent colors");
        let accent=w.model.get_model().workbook.theme.accent1.clone();
        let mut explicit=Style::default();
        explicit.font.color=Color::Rgb(accent.to_lowercase());
        let mut themed=explicit.clone();
        themed.font.color=Color::Theme(4,0.);
        themed.fill.color=Color::Rgb(accent.to_uppercase());
        w.model.set_selected_cell(1,1).unwrap();
        w.model.set_selected_range(1,1,1,2).unwrap();
        w.model.on_paste_styles(&[vec![explicit,themed]]).unwrap();
        assert_eq!(crate::xls::xls_font_compatibility(&w),(true,5));
        assert!(!w.compatibility_report(FileKind::Xls).has("sheet.colors"));
        assert!(w.save(FileKind::Xls).is_ok());
        let mut different=Style::default();
        different.font.color=Color::Rgb("#123456".into());
        w.model.set_selected_cell(2,1).unwrap();
        w.model.on_paste_styles(&[vec![different]]).unwrap();
        assert_eq!(crate::xls::xls_font_compatibility(&w),(true,6));
    }

    #[test]
    fn xls_palette_ignores_row_and_column_colors_outside_used_bounds() {
        use crate::calc::types::{Col, Color, Row, Style};
        let with_metadata = |has_cell: bool, row: i32, col: i32| {
            let mut w=Workbook::new("color metadata bounds");
            if has_cell {w.model.set_user_input(0,1,1,"1").unwrap();}
            let mut workbook=w.model.get_model().workbook.clone();
            let mut style=Style::default();
            style.fill.color=Color::Rgb("broken".into());
            let index=workbook.styles.create_new_style(&style);
            workbook.worksheets[0].rows.push(Row {r:row,height:15.,custom_format:true,custom_height:false,s:index,hidden:false});
            workbook.worksheets[0].cols.push(Col {min:col,max:col,width:9.,custom_width:false,hidden:false,style:Some(index)});
            w.model=crate::UserModel::from_model(crate::calc::Model::from_workbook(workbook,crate::LANG).unwrap());
            w
        };
        assert!(!with_metadata(false,1,1).compatibility_report(FileKind::Xls).has("sheet.colors"));
        assert!(!with_metadata(true,2,2).compatibility_report(FileKind::Xls).has("sheet.colors"));
        assert!(with_metadata(true,1,1).compatibility_report(FileKind::Xls).has("sheet.colors"));
    }

    #[test]
    fn xls_row_height_and_metadata_bounds_are_blocking() {
        let factor=crate::calc::ROW_HEIGHT_FACTOR;
        for (height,blocked) in [(0.,false),(0.1,false),(48.,false),(409.6,false),(409.7,true),(0.05,true)] {
            let mut w=Workbook::new("row bounds");
            w.model.set_rows_height(0,1,1,height*factor).unwrap();
            assert_eq!(w.compatibility_report(FileKind::Xls).has("sheet.row-height"),blocked,"height {height}");
            if blocked {assert!(w.save(FileKind::Xls).is_err());}
        }
        let mut w=Workbook::new("empty last row");
        w.model.set_rows_height(0,65537,65537,48.*factor).unwrap();
        assert!(w.compatibility_report(FileKind::Xls).has("sheet.bounds"));
        assert!(w.save(FileKind::Xls).is_err());
    }
}
