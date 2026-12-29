use super::SlidesView;
use gpui::*;
use pureoffice_opc::chart::{Chart,ChartKind,Series};
use pureoffice_slides::{Kind,Shape,smartart::{SmartArt,Layout,Style}};
use gpui::prelude::FluentBuilder;
use crate::theme::{Theme,craft,c};

fn shape_at_path_mut<'a>(shapes:&'a mut [Shape],path:&[usize])->Option<&'a mut Shape>{
    let (&last,parents)=path.split_last()?;let mut list=shapes;for index in parents{list=&mut list.get_mut(*index)?.children;}list.get_mut(last)
}

fn shape_vec_at_path_mut<'a>(shapes:&'a mut Vec<Shape>,path:&[usize])->Result<&'a mut Vec<Shape>,String>{let mut list=shapes;for index in path{let group=list.get_mut(*index).ok_or_else(||"Copy target group no longer exists".to_string())?;group.invalidate_group_xml()?;list=&mut group.children;}Ok(list)}

fn validate_chart_csv(text:&str)->Result<(),String>{
    let text=text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut chars=text.chars().peekable();let mut quoted=false;let mut closed=false;let mut field_start=true;
    while let Some(ch)=chars.next(){
        if quoted {if ch=='"'{if chars.peek()==Some(&'"'){chars.next();}else{quoted=false;closed=true;}}continue;}
        if closed {match ch{','=>{field_start=true;closed=false},'\r'|'\n'=>{field_start=true;closed=false},_=>return Err("CSV 引号后有无效内容 / Invalid content after a quoted CSV field".into())}continue;}
        if field_start&&ch=='"'{quoted=true;field_start=false;continue;}
        if ch=='"'{return Err("CSV 引号位置无效 / CSV quote is misplaced".into());}
        field_start=matches!(ch,','|'\r'|'\n');
    }
    if quoted {Err("CSV 引号未闭合 / CSV quoted field is not closed".into())}else{Ok(())}
}

fn combo_csv_labels_unchanged(old:&Chart,rows:&[Vec<String>])->bool{
    let Some(header)=rows.first()else{return false;};let columns=old.series.len()+1;
    rows.len()==old.categories.len()+1&&header.len()==columns&&rows.iter().all(|row|row.len()==columns)
        &&old.series.iter().enumerate().all(|(index,series)|header.get(index+1)==Some(&series.name))
        &&old.categories.iter().enumerate().all(|(index,category)|rows.get(index+1).and_then(|row|row.first())==Some(category))
}

fn combo_csv_series_identity_unchanged(old:&Chart,rows:&[Vec<String>])->bool{
    let Some(header)=rows.first()else{return false;};let columns=old.series.len()+1;
    rows.len()==old.categories.len()+1&&header.len()==columns&&rows.iter().all(|row|row.len()==columns)
        &&old.series.iter().enumerate().all(|(index,series)|header.get(index+1)==Some(&series.name))
}

fn combo_csv_value(value:&str)->Option<Option<f64>>{
    if value.is_empty(){return Some(None);}
    if pureoffice_sheet::csv::cell_input(value)!=value{return None;}
    value.trim().parse::<f64>().ok().filter(|number|number.is_finite()).map(Some)
}

fn combo_csv_data_unchanged(old:&Chart,rows:&[Vec<String>])->Option<bool>{
    if !combo_csv_labels_unchanged(old,rows){return Some(false);}
    for (series_index,series) in old.series.iter().enumerate(){for (row_index,row) in rows.iter().skip(1).enumerate(){
        let value=combo_csv_value(&row[series_index+1])?;
        if value!=series.values.get(row_index).copied().flatten(){return Some(false);}
    }}
    Some(true)
}

fn combo_csv_values_from_workbook(wb:&pureoffice_sheet::Workbook,rows:&[Vec<String>])->Result<Vec<Vec<Option<f64>>>,String>{
    rows.iter().enumerate().skip(1).map(|(row_index,row)|row.iter().enumerate().skip(1).map(|(column_index,text)|{
        if text.is_empty(){return Ok(None);}
        match wb.model.get_model().get_cell_value_by_index(0,row_index as i32+1,column_index as i32+1).map_err(|error|error.to_string())? {
            pureoffice_sheet::calc::cell::CellValue::Number(number) if number.is_finite()=>Ok(Some(number)),
            _=>Err("图表数值必须是有限数字或空白 / Chart values must be finite numbers or blank".into()),
        }
    }).collect()).collect()
}

fn combo_csv_data_unchanged_from_values(old:&Chart,rows:&[Vec<String>],values:&[Vec<Option<f64>>])->bool{
    combo_csv_labels_unchanged(old,rows)&&values.len()==old.categories.len()&&values.iter().all(|row|row.len()==old.series.len())
        &&old.series.iter().enumerate().all(|(series_index,series)|values.iter().enumerate().all(|(row_index,row)|row.get(series_index).copied().flatten()==series.values.get(row_index).copied().flatten()))
}

impl SlidesView {
    fn selected_chart_has_opaque_combo_styles(&self)->bool{
        let part=self.selected.and_then(|index|self.active_shape(index)).filter(|shape|shape.chart.as_ref().is_some_and(|chart|chart.kind==ChartKind::Combo)).and_then(|shape|shape.chart_part.clone());
        part.as_deref().and_then(|part|self.pres.pkg.text(part)).is_some_and(|source|pureoffice_opc::chart::has_opaque_combo_styles(&source))
    }

    pub fn insert_chart(&mut self, kind: ChartKind, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window,cx); if self.editing || self.master_mode_blocked(cx) { return; }
        if let Some((chart,target_id))=self.shape_mut().and_then(|shape|shape.chart.as_ref().map(|chart|(chart.clone(),shape.id))) {
            let mut candidate=chart.clone();if let Err(error)=candidate.set_kind(kind){self.note=Some(crate::charts::refusal(error).into());cx.notify();return;}
            if candidate==chart{return;}
            let Some(index)=self.selected else {self.note=Some("所选图表已改变 / The selected chart changed".into());cx.notify();return;};let mut path=self.group_stack.clone();path.push(index);let mut preflight=self.pres.clone();
            let Some(slide)=preflight.slides.get_mut(self.current) else {self.note=Some("幻灯片不存在 / The slide no longer exists".into());cx.notify();return;};
            let Some(shape)=shape_at_path_mut(&mut slide.shapes,&path) else {self.note=Some("图表目标不存在 / The chart target no longer exists".into());cx.notify();return;};
            if shape.id!=target_id||shape.chart.as_ref()!=Some(&chart){self.note=Some("图表模型已改变 / The chart model changed".into());cx.notify();return;}
            shape.chart=Some(candidate.clone());shape.refresh_chart_axes(&preflight.pkg);let axes=shape.chart_has_explicit_axes;shape.dirty=true;slide.dirty=true;
            if let Err(error)=preflight.save(){self.note=Some(error.into());cx.notify();return;}
            self.checkpoint();if let Some(s)=self.shape_mut(){s.chart=Some(candidate);s.chart_has_explicit_axes=axes;s.dirty=true;}self.changed(cx);
            return;
        }
        // The classic four keep their one-series example; stacks, areas, rings and the rest need two to show.
        let series=if !matches!(kind,ChartKind::Column|ChartKind::Bar|ChartKind::Line|ChartKind::Pie) {vec![
            Series{name:"销售额".into(),values:vec![Some(10.),Some(20.),Some(15.)],category_formula:None,value_formula:None,plot:None,x:None},
            Series{name:"利润".into(),values:vec![Some(3.),Some(7.),Some(5.)],category_formula:None,value_formula:None,plot:None,x:None},
        ]}else{vec![Series { name:"销售额".into(),values:vec![Some(10.),Some(20.),Some(15.)],category_formula:None,value_formula:None,plot:None,x:None }]};
        let mut chart=Chart { title:"季度销售".into(),kind:if kind==ChartKind::Combo{ChartKind::Column}else{kind},categories:vec!["第一季度".into(),"第二季度".into(),"第三季度".into()],series,colors:vec![] };
        if kind==ChartKind::Combo&& let Err(error)=chart.set_kind(kind){self.note=Some(crate::charts::refusal(error).into());cx.notify();return;}
        let mut candidate=self.pres.clone();let id=match candidate.add_chart(self.current,chart){Ok(id)=>id,Err(error)=>{self.note=Some(error.into());cx.notify();return;}};
        self.checkpoint();self.pres=candidate;self.group_stack.clear();self.selected=self.pres.slides[self.current].shapes.iter().position(|s|s.id==id);self.changed(cx);
    }
    pub fn cycle_chart_colors(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.end_edit(window,cx); if self.editing { return; }
        let Some((chart,target_id))=self.shape_mut().and_then(|shape|shape.chart.as_ref().map(|chart|(chart.clone(),shape.id))) else { return };
        let n=if chart.kind.point_colors() { chart.categories.len() } else { chart.series.len() };
        let current=crate::charts::PALETTES.iter().position(|p|(0..n).all(|i|chart.colors.get(i).copied().flatten()==Some(p[i%p.len()]))).unwrap_or(0);
        let palette=crate::charts::PALETTES[(current+1)%crate::charts::PALETTES.len()];
        let mut candidate=chart.clone();candidate.colors=(0..n).map(|i|Some(palette[i%palette.len()])).collect();
        let Some(index)=self.selected else {return};let mut path=self.group_stack.clone();path.push(index);let mut preflight=self.pres.clone();
        let Some(slide)=preflight.slides.get_mut(self.current) else {self.note=Some("幻灯片不存在 / The slide no longer exists".into());cx.notify();return};
        let Some(shape)=shape_at_path_mut(&mut slide.shapes,&path) else {self.note=Some("图表目标不存在 / The chart target no longer exists".into());cx.notify();return};
        if shape.id!=target_id||shape.chart.as_ref()!=Some(&chart){self.note=Some("图表模型已改变 / The chart model changed".into());cx.notify();return;}
        shape.chart=Some(candidate.clone());shape.refresh_chart_axes(&preflight.pkg);let axes=shape.chart_has_explicit_axes;shape.dirty=true;slide.dirty=true;
        if let Err(error)=preflight.save(){self.note=Some(error.into());cx.notify();return;}
        self.checkpoint();if let Some(shape)=self.shape_mut(){shape.chart=Some(candidate);shape.chart_has_explicit_axes=axes;shape.dirty=true;}self.changed(cx);
    }
    pub fn insert_smartart(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window,cx); if self.editing || self.master_mode_blocked(cx) { return; }
        if self.shape_mut().is_some_and(|s|s.diagram_parts.as_ref().and_then(|p|p.foreign_text.as_ref()).is_some()) { self.note=Some("外来图示布局不可转换 / Foreign diagram layout cannot be converted".into());cx.notify();return; }
        if let Some(mut art)=self.shape_mut().and_then(|s|s.smart_art.clone()) { if let Err(error)=art.set_layout(layout){self.note=Some(error.into());cx.notify();return;}

            if self.shape_mut().and_then(|s|s.smart_art.as_ref())==Some(&art){return;}self.checkpoint();if let Some(s)=self.shape_mut(){s.smart_art=Some(art);s.dirty=true;} }
        else { let mut candidate=self.pres.clone();let mut art=SmartArt::sample(layout);art.colors=crate::charts::PALETTES[0].to_vec();let id=match candidate.add_smart_art(self.current,art){Ok(id)=>id,Err(error)=>{self.note=Some(error.into());cx.notify();return;}};self.checkpoint();self.pres=candidate;self.selected=self.pres.slides[self.current].shapes.iter().position(|s|s.id==id);self.extra_sel.clear();self.group_stack.clear(); }
        self.changed(cx);
    }
    pub fn cycle_smartart_colors(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.end_edit(window,cx); if self.editing { return; }
        let Some(art)=self.shape_mut().and_then(|s|s.smart_art.as_ref()).cloned() else { return };
        let at=crate::charts::PALETTES.iter().position(|p|art.colors.as_slice()==p).unwrap_or(0);
        self.checkpoint(); if let Some(s)=self.shape_mut() { if let Some(art)=&mut s.smart_art { art.colors=crate::charts::PALETTES[(at+1)%crate::charts::PALETTES.len()].to_vec(); } s.dirty=true; } self.changed(cx);
    }
    pub fn smartart_style(&mut self,style:Style,window:&mut Window,cx:&mut Context<Self>) {
        self.end_edit(window,cx); if self.editing { return; }
        let Some(art)=self.shape_mut().and_then(|s|s.smart_art.as_ref()) else { return }; if art.style==style { return; }
        self.checkpoint(); if let Some(s)=self.shape_mut() { if let Some(art)=&mut s.smart_art { art.style=style; if art.colors.is_empty() {art.colors=crate::charts::PALETTES[0].to_vec();} } s.dirty=true; } self.changed(cx);
    }
    pub fn diagram_text(&mut self) -> Option<String> {
        let s=self.shape_mut()?;
        if let Some(d)=&s.smart_art { return Some(d.text()); }
        if let Some(text)=s.diagram_parts.as_ref().and_then(|p|p.foreign_text.as_ref()).filter(|text|text.editable()) { return Some(text.text()); }
        let chart=s.chart.as_ref()?; let (zh,en)=pureoffice_opc::chart::X_HEAD; let rows=chart.data_rows(&chart.title,crate::settings::tr(zh,en));
        String::from_utf8(pureoffice_sheet::csv::write(&rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).ok()
    }
    pub fn finish_diagram(&mut self, text: &str, cx: &mut Context<Self>) -> Option<Result<(),String>> {
        if self.shape_mut().and_then(|s|s.diagram_parts.as_ref()).and_then(|p|p.foreign_text.as_ref()).is_some() {
            let mut next=self.shape_mut()?.clone();
            let changed=match next.set_foreign_smartart_text(text) { Ok(changed)=>changed,Err(e)=>return Some(Err(e)) };
            if changed { self.checkpoint();if let Some(s)=self.shape_mut(){*s=next;}self.changed(cx); }
            return Some(Ok(()));
        }
        if let Some(old)=self.shape_mut()?.smart_art.clone() {
            let next=match old.with_text(text) { Ok(d)=>d,Err(e)=>return Some(Err(e)) };
            if old!=next { self.checkpoint(); if let Some(s)=self.shape_mut() { s.smart_art=Some(next); s.dirty=true; } self.changed(cx); }
            return Some(Ok(()));
        }
        let (target_id,old)={let s=self.shape_mut()?;(s.id,s.chart.as_ref()?.clone())};
        let foreign_combo=old.kind==ChartKind::Combo&&self.selected_chart_has_opaque_combo_styles();
        if let Err(error)=validate_chart_csv(text){return Some(Err(error));}
        // The editor writes comma CSV: a lone title holding `;` or `|` must not be split by
        // delimiter sniffing. Pasted data (tabs from a sheet) still goes through `read`.
        let lone_title=(old.categories.is_empty()&&old.series.is_empty()).then(||pureoffice_sheet::csv::parse(text.strip_prefix('\u{FEFF}').unwrap_or(text),',')).filter(|rows|rows.len()==1&&rows[0].len()==1);
        let mut rows=lone_title.unwrap_or_else(||pureoffice_sheet::csv::read(text.as_bytes(),false).0);
        let cols=rows.first().map(Vec::len).unwrap_or(0);
        if rows.iter().any(|r|r.len()!=cols) { return Some(Err("每行列数必须一致 / Every row needs the same column count".into())); }
        let own_x=Chart::take_x_columns(&mut rows); let cols=rows.first().map(Vec::len).unwrap_or(0);
        let (Ok(row_count),Ok(col_count))=(i32::try_from(rows.len()),i32::try_from(cols))else{return Some(Err("图表数据范围过大 / Chart data range is too large".into()));};
        if old.kind==ChartKind::Combo&&(row_count<=1||col_count<=1||row_count>1_048_576||col_count>16_384||i64::from(row_count)*i64::from(col_count)>10_000){return Some(Err("Select headers, categories and numeric series (maximum 10000 cells)".into()));}
        let direct_unchanged=old.kind==ChartKind::Combo&&combo_csv_data_unchanged(&old,&rows)==Some(true);
        if foreign_combo&&!combo_csv_series_identity_unchanged(&old,&rows){return Some(Err("外来图表系列名称、数量或类别点数修改无法安全保留原始样式 / This imported chart edit changes its series names, count, or category point count and cannot safely preserve the original styles".into()));}
        let next=if old.categories.is_empty()&&old.series.is_empty()&&rows.len()==1&&cols==1 {
            let mut preserved=old.clone();preserved.title=rows[0][0].clone();preserved
        } else if foreign_combo {
            if direct_unchanged {let mut preserved=old.clone();preserved.title=rows[0][0].clone();preserved}
            else {
                let mut wb=pureoffice_sheet::Workbook::new("Chart");if let Err(error)=wb.fill(0,&rows){return Some(Err(error.to_string()));}
                let values=match combo_csv_values_from_workbook(&wb,&rows){Ok(values)=>values,Err(error)=>return Some(Err(error))};
                let mut preserved=old.clone();preserved.title=rows[0][0].clone();preserved.categories=rows.iter().skip(1).map(|row|row[0].clone()).collect();
                for (series_index,series) in preserved.series.iter_mut().enumerate(){series.values=values.iter().map(|row|row[series_index]).collect();}
                preserved
            }
        } else if direct_unchanged {
            let mut preserved=old.clone();preserved.title=rows[0][0].clone();preserved
        } else {
            let mut wb=pureoffice_sheet::Workbook::new("Chart");if let Err(e)=wb.fill(0,&rows){return Some(Err(e.to_string()));}
            if old.kind==ChartKind::Combo {
                let values=match combo_csv_values_from_workbook(&wb,&rows){Ok(values)=>values,Err(error)=>return Some(Err(error))};
                if combo_csv_data_unchanged_from_values(&old,&rows,&values){let mut preserved=old.clone();preserved.title=rows[0][0].clone();preserved}
                else {let mut candidate=match wb.chart_from_range(0,(1,1,row_count,col_count),old.kind){Ok(c)=>c,Err(e)=>return Some(Err(e.to_string()))};
                    if old.series.len()==candidate.series.len(){for (next,previous) in candidate.series.iter_mut().zip(&old.series){next.plot=previous.plot;next.category_formula=None;next.value_formula=None;}}
                    else {for series in &mut candidate.series{series.category_formula=None;series.value_formula=None;}}
                    candidate.colors=old.colors.clone();if old.series.len()!=candidate.series.len(){candidate.colors.truncate(candidate.series.len());}candidate
                }
            } else {
                let mut candidate=match wb.chart_from_range(0,(1,1,row_count,col_count),old.kind){Ok(c)=>c,Err(e)=>return Some(Err(e.to_string()))};
                for series in &mut candidate.series{series.category_formula=None;series.value_formula=None;}
                candidate.set_own_x(own_x);candidate.colors=old.colors.clone();candidate
            }
        };
        if let Err(error)=next.validate(){return Some(Err(error.into()));}
        if old!=next {
            let Some(index)=self.selected else{return Some(Err("所选图表已改变 / The selected chart changed".into()));};let mut path=self.group_stack.clone();path.push(index);
            let mut candidate=self.pres.clone();let Some(slide)=candidate.slides.get_mut(self.current)else{return Some(Err("幻灯片不存在 / The slide no longer exists".into()));};slide.dirty=true;
            let Some(shape)=shape_at_path_mut(&mut slide.shapes,&path)else{return Some(Err("图表目标不存在 / The chart target no longer exists".into()));};
            if shape.id!=target_id||shape.chart.as_ref()!=Some(&old){return Some(Err("图表模型已改变 / The chart model changed".into()));}
            shape.chart=Some(next.clone());shape.dirty=true;
            shape.refresh_chart_axes(&candidate.pkg);let explicit_axes=shape.chart_has_explicit_axes;
            if let Err(error)=candidate.save(){return Some(Err(error));}
            self.checkpoint();if let Some(s)=self.shape_mut(){s.chart=Some(next);s.chart_has_explicit_axes=explicit_axes;s.dirty=true;}self.changed(cx);
        }
        Some(Ok(()))
    }
    pub fn edit_diagram(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.begin_edit(window,cx); }
    pub fn editable_cache_copy(&mut self,window:&mut Window,cx:&mut Context<Self>){self.copy_foreign_smartart(false,window,cx);}
    pub fn execute_layout_copy(&mut self,window:&mut Window,cx:&mut Context<Self>){self.copy_foreign_smartart(true,window,cx);}
    fn copy_foreign_smartart(&mut self,execute:bool,_window:&mut Window,cx:&mut Context<Self>){
        if self.editing{return;}let Some(index)=self.selected else{return;};let Some(source)=self.active_shape(index).cloned().filter(|s|s.smart_art.is_none()&&s.diagram_parts.is_some())else{return;};
        let result=if execute{self.pres.execute_foreign_layout_copy(self.current,&source)}else{self.pres.editable_cache_copy(self.current,&source)};
        let copy=match result{Ok(copy)=>copy,Err(error)=>{self.note=Some(if execute{format!("Unsupported foreign layout: {error}").into()}else{format!("Unsupported cached content: {error}").into()});cx.notify();return;}};
        let id=copy.id;let mut candidate=self.pres.clone();let Some(slide)=candidate.slides.get_mut(self.current)else{self.note=Some("Slide no longer exists".into());cx.notify();return;};let path=self.group_stack.clone();let shapes=match shape_vec_at_path_mut(&mut slide.shapes,&path){Ok(shapes)=>shapes,Err(error)=>{self.note=Some(format!("Copy cannot preserve imported content: {error}").into());cx.notify();return;}};if index>=shapes.len()||shapes[index].id!=source.id{self.note=Some("Copy target changed".into());cx.notify();return;}let insert=(index+1).min(shapes.len());shapes.insert(insert,copy.clone());slide.dirty=true;let prepared_shapes=slide.shapes.clone();
        let bytes=match candidate.save(){Ok(bytes)=>bytes,Err(error)=>{self.note=Some(format!("Copy is not save-valid: {error}").into());cx.notify();return;}};let reopened=match pureoffice_slides::Presentation::open(&bytes){Ok(p)=>p,Err(error)=>{self.note=Some(format!("Copy could not be reopened: {error}").into());cx.notify();return;}};
        fn find(shapes:&[Shape],id:u32)->Option<&Shape>{for shape in shapes{if shape.id==id{return Some(shape);}
            if let Some(found)=find(&shape.children,id){return Some(found);}}None}
        if reopened.slides.get(self.current).and_then(|s|find(&s.shapes,id)).is_none_or(|shape|shape.kind!=Kind::Group||shape.diagram_parts.is_some()||shape.smart_art.is_some()){self.note=Some("Validated copy did not remain an ordinary editable group".into());cx.notify();return;}
        self.note=None;self.checkpoint();self.pres.slides[self.current].shapes=prepared_shapes;self.set_sel(vec![insert]);self.changed(cx);
    }
    pub fn diagram_hint(&self) -> SharedString {
        if self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.diagram_parts.as_ref()).and_then(|p|p.foreign_text.as_ref()).is_some_and(|text|text.editable()) { return crate::settings::tr("外来图示仅安全编辑文字；结构和布局不可转换","Foreign diagrams support safe text editing only; structure and layout cannot be converted").into(); }
        match self.selected.and_then(|i|self.active_shape(i)).map(|s|&s.kind) {
            Some(Kind::Chart) if self.selected_chart_has_opaque_combo_styles()=>crate::settings::tr("外来组合图保留原始样式：可修改标题、类别和数值缓存；必须保持系列名称、数量和类别点数不变。系列来源引用会保留。","This imported Combo chart preserves its source formulas and styles when editing title, categories, or values. Keep series names, series count, and category point count unchanged.").into(),
            Some(Kind::Chart) if self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.chart.as_ref()).is_some_and(|chart|chart.kind==ChartKind::Combo)
                && self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.chart_part.as_deref()).is_some_and(|part|super::chart_editor::has_referenced_series_names(&self.pres,part))=>crate::settings::tr("此组合图含引用的系列名称：可以编辑类别或数值，但不能更改系列名称、数量或图表类型。手动修改类别或数值会脱离相应来源引用。","This Combo chart has referenced series names: you may edit categories or values, but cannot change series names, series count, or chart type. Manual category or value edits detach their corresponding source references.").into(),
            Some(Kind::Chart) if self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.chart.as_ref()).is_some_and(|chart|chart.kind==ChartKind::Combo)=>crate::settings::tr("组合图数据：首行 标题,系列名；其余行 类别,数值。手动修改系列名、类别或数值会脱离类别/数值来源引用；仅改标题保留现有引用。改变系列列数会将前 N−1 个系列重置为柱形，末系列重置为折线。点击画布保存。","Combo chart data: the first row is title and series names; remaining rows are categories and values. Manual edits to series names, categories, or values detach category/value source references; title-only edits preserve them. Changing the number of series resets the first N−1 to columns and the last to a line. Click the canvas to apply.").into(),
            Some(Kind::Chart)=>crate::settings::tr("图表数据：首行 标题,系列名；其余行 类别,数值。点击画布保存。","Chart data: the first row is title and series names; remaining rows are categories and values. Click the canvas to apply.").into(),
            Some(Kind::SmartArt)=>crate::settings::tr("每行一个节点；层级图每层缩进两个空格。特殊标签用双引号，换行/回车写作 \\n / \\r；文字编辑仅改现有节点；请用「节点」和「连接」入口编辑结构。","One node per row; indent each hierarchy level by two spaces. Quote special labels; write line breaks as \\n / \\r. Text editing changes existing nodes only; use Nodes and Connections to edit structure.").into(),
            _=>SharedString::default(),
        }
    }
    pub fn diagram_read_only_reason(&self) -> Option<String> {
        self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.diagram_parts.as_ref()).and_then(|p|p.foreign_text.as_ref()).and_then(|text|text.read_only_reason()).map(str::to_string)
    }
}

pub fn smartart_view(d: &SmartArt, width: f32, height: f32) -> AnyElement {
    let boxes=d.boxes(); let nodes=d.nodes.clone(); let paths=d.connector_paths();
    let line=d.color(0).unwrap_or(craft::B500);
    let mut root=div().relative().size_full().overflow_hidden();
    root=root.child(canvas(|_,_,_|{},move |b,_,window,_| {
        let at=|(x,y):(f32,f32)|point(b.left()+px(x*width),b.top()+px(y*height));
        for path in &paths {
            if path.len()<2{continue;}let mut p=PathBuilder::stroke(px(2.));p.move_to(at(path[0]));for &point in path.iter().skip(1){p.line_to(at(point));}if let Ok(p)=p.build(){window.paint_path(p,c(line));}
        }
    }).absolute().size_full());
    for (i,(n,(x,y,w,h))) in nodes.iter().zip(boxes).enumerate() {
        let color=d.color(i); let ink=if d.style==Style::Outline {c(color.unwrap_or(craft::B500))} else if color.is_some() {c(craft::N00)} else {Theme::text()};
        root=root.child(div().absolute().left(px(x*width)).top(px(y*height)).w(px(w*width)).h(px(h*height)).rounded(px((w*width).min(h*height)*0.1667)).p(px(4.)).flex().items_center().justify_center().overflow_hidden().when(d.style!=Style::Outline,|e|e.bg(c(color.unwrap_or(craft::B100)))).when(d.style==Style::Shadow,|e|e.shadow(crate::theme::shadow_document())).border_1().border_color(c(color.unwrap_or(craft::B500))).text_color(ink).text_size(px(SmartArt::font_size(width,w*width,h*height))).child(n.text.clone()));
    }
    root.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::SlidesView;
    use gpui::TestAppContext;
    use crate::office::DocView;
    use pureoffice_opc::chart::{Chart,ChartKind,Series,SeriesPlot};
    use pureoffice_slides::{Kind,Shape,Presentation,smartart::{Layout,SmartArt}};

    fn foreign_fixture()->Presentation{
        const D:&str="http://schemas.openxmlformats.org/drawingml/2006/diagram";const DSP:&str="http://schemas.microsoft.com/office/drawing/2008/diagram";const A:&str="http://schemas.openxmlformats.org/drawingml/2006/main";let mut p=Presentation::new();let id=p.add_smart_art(0,SmartArt::sample(Layout::Process)).unwrap();let source=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().clone();let parts=source.diagram_parts.unwrap();let mut pkg=pureoffice_opc::Package::read(&p.save().unwrap()).unwrap();let data=format!(r#"<dgm:dataModel xmlns:dgm="{D}" xmlns:a="{A}"><dgm:ptLst><dgm:pt modelId="doc" type="doc"/><dgm:pt modelId="node"><dgm:t><a:p><a:r><a:t>A</a:t></a:r></a:p></dgm:t></dgm:pt></dgm:ptLst><dgm:cxnLst><dgm:cxn modelId="edge" type="parOf" srcId="doc" destId="node" srcOrd="0"/></dgm:cxnLst><dgm:extLst><dgm:ext uri="{{BDB4E35D-5A8C-4E82-A77A-BB7F2D1E3E7B}}"><dgm:dataModelExt relId="{}"/></dgm:ext></dgm:extLst></dgm:dataModel>"#,parts.drawing.rel_id);let layout=format!(r#"<dgm:layoutDef xmlns:dgm="{D}" uniqueId="urn:fixture:snake"><dgm:layoutNode name="root"><dgm:alg type="snake"><dgm:param type="grDir" val="tL"/><dgm:param type="flowDir" val="row"/><dgm:param type="contDir" val="sameDir"/><dgm:param type="off" val="ctr"/></dgm:alg><dgm:presOf/><dgm:forEach axis="ch" ptType="node"><dgm:layoutNode name="node"><dgm:alg type="tx"/><dgm:shape type="rect"/><dgm:presOf axis="self" ptType="node"/></dgm:layoutNode></dgm:forEach></dgm:layoutNode></dgm:layoutDef>"#);let drawing=format!(r#"<dsp:drawing xmlns:dsp="{DSP}" xmlns:a="{A}"><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id="1" name=""/><dsp:cNvGrpSpPr/><dsp:nvPr/></dsp:nvGrpSpPr><dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="6096000" cy="3657600"/><a:chOff x="0" y="0"/><a:chExt cx="6096000" cy="3657600"/></a:xfrm></dsp:grpSpPr><dsp:sp modelId="node"><dsp:nvSpPr><dsp:cNvPr id="2" name="Cached A"/><dsp:cNvSpPr/><dsp:nvPr/></dsp:nvSpPr><dsp:spPr><a:xfrm><a:off x="1000000" y="1000000"/><a:ext cx="1000000" cy="700000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill></dsp:spPr><dsp:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr/><a:t>A</a:t></a:r></a:p></dsp:txBody></dsp:sp></dsp:spTree></dsp:drawing>"#);pkg.put(&parts.data.part,data,Some("application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml"));pkg.put(&parts.layout.part,layout,Some("application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml"));pkg.put(&parts.drawing.part,drawing,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));Presentation::open(&pkg.write()).unwrap()
    }

    fn nested_foreign_fixture()->Presentation{let mut p=foreign_fixture();let foreign=p.slides[0].shapes.pop().unwrap();let mut outer=Shape::new(900,"Nested target","rect",(0,0,6096000,3657600));outer.kind=Kind::Group;outer.children.push(foreign);p.slides[0].shapes.push(outer);p}

    #[gpui::test]
    fn foreign_copy_preserves_imported_group_effects_and_sibling_fields(cx:&mut TestAppContext){
        foreign_copy_preservation_cycles(cx,false);
    }

    #[gpui::test]
    fn foreign_copy_survives_repeated_saves_without_reopening(cx:&mut TestAppContext){
        foreign_copy_preservation_cycles(cx,true);
    }

    fn foreign_copy_preservation_cycles(cx:&mut TestAppContext,retain_presentation:bool){
        const EFFECT:&str=r#"<a:effectLst><a:glow rad="12700"><a:srgbClr val="FF0000"/></a:glow></a:effectLst>"#;
        const SIBLING:&str=r#"<p:sp><p:nvSpPr><p:cNvPr id="901" name="Unrelated sibling"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="200" y="300"/><a:ext cx="400" cy="500"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr><a:hlinkClick r:id="rIdSiblingLink"/></a:rPr><a:t>Linked text</a:t></a:r><a:fld id="{00000000-0000-0000-0000-000000000001}" type="slidenum"><a:rPr lang="en-US"/><a:t>7</a:t></a:fld></a:p></p:txBody></p:sp>"#;
        for execute in [false,true]{for scaled in [false,true]{
            let mut p=nested_foreign_fixture();p.slides[0].shapes.push(Shape::new(910,"Elsewhere","rect",(10,20,100,100)));p.slides[0].dirty=true;let mut pkg=pureoffice_opc::Package::read(&p.save().unwrap()).unwrap();let part=p.slides[0].part.clone();let mut xml=pkg.text(&part).unwrap().replace("</p:grpSpPr>",&format!("{EFFECT}</p:grpSpPr>")).replace("</p:grpSp>",&format!("{SIBLING}</p:grpSp>"));if scaled{xml=xml.replace(r#"<a:chOff x="0" y="0"/><a:chExt cx="6096000" cy="3657600"/>"#,r#"<a:chOff x="100" y="200"/><a:chExt cx="3048000" cy="1828800"/>"#);}pkg.put(&part,xml,None);let mut rels=pkg.rels(&part);rels.push(pureoffice_opc::Rel{id:"rIdSiblingLink".into(),kind:"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink".into(),target:"https://example.invalid/preserved".into(),external:true});pkg.set_rels(&part,&rels);let p=Presentation::open(&pkg.write()).unwrap();let group=p.slides[0].shapes.iter().position(|s|s.id==900).unwrap();let source=&p.slides[0].shapes[group].children[0];let frame=(source.x,source.y,source.w,source.h);
            let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(p,None,"Preserved siblings".into(),window,cx));
            cx.update(|window,app|view.update(app,|v,cx|{v.group_stack=vec![group];v.selected=Some(0);v.copy_foreign_smartart(execute,window,cx);assert_eq!(v.pres.slides[0].shapes[group].children.len(),3,"copy failed: {:?}",v.note);for cycle in 0..3{if cycle>0{let elsewhere=v.pres.slides[0].shapes.iter_mut().find(|s|s.id==910).unwrap();elsewhere.x+=100;elsewhere.dirty=true;v.pres.slides[0].dirty=true;}let bytes=v.pres.save().unwrap();let reopened=Presentation::open(&bytes).unwrap();let xml=reopened.pkg.text(&part).unwrap();let sibling=if scaled{&SIBLING[SIBLING.find("<p:txBody>").unwrap()..SIBLING.find("</p:txBody>").unwrap()+11]}else{SIBLING};assert!(xml.contains(sibling),"unrelated hyperlink/field sibling was rewritten");assert!(xml.contains(EFFECT),"group effects were dropped");assert!(reopened.pkg.rels(&part).iter().any(|rel|rel.id=="rIdSiblingLink"&&rel.target=="https://example.invalid/preserved"&&rel.external));assert_eq!(reopened.slides[0].shapes[group].children.len(),3,"cycle={cycle} execute={execute} scaled={scaled}");let copy=&reopened.slides[0].shapes[group].children[1];assert!(copy.diagram_parts.is_none());assert_eq!((copy.x,copy.y,copy.w,copy.h),frame);if !retain_presentation{v.pres=reopened;}}}));
        }}
    }

    #[gpui::test]
    fn foreign_copy_inside_imported_group_survives_save_and_history(cx:&mut TestAppContext){
        for execute in [false,true]{
            let mut p=nested_foreign_fixture();p.slides[0].dirty=true;let bytes=p.save().unwrap();let p=Presentation::open(&bytes).unwrap();let group=p.slides[0].shapes.iter().position(|shape|shape.id==900).unwrap();
            let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(p,None,"Imported foreign group".into(),window,cx));
            cx.update(|window,app|view.update(app,|v,cx|{v.group_stack=vec![group];v.selected=Some(0);v.copy_foreign_smartart(execute,window,cx);assert_eq!(v.pres.slides[0].shapes[group].children.len(),2,"copy failed: {:?}",v.note);assert_eq!(v.selected,Some(1));assert_eq!(v.undo.len(),1);let bytes=v.pres.save().unwrap();let reopened=Presentation::open(&bytes).unwrap();assert_eq!(reopened.slides[0].shapes[group].children.len(),2);assert!(reopened.slides[0].shapes[group].children[0].diagram_parts.is_some());v.undo(cx);assert_eq!(v.pres.slides[0].shapes[group].children.len(),1);v.redo(cx);assert_eq!(v.pres.slides[0].shapes[group].children.len(),2);}));
        }
    }

    #[gpui::test]
    fn foreign_copy_inside_app_created_group_survives_edit_save_cycles(cx:&mut TestAppContext){
        for execute in [false,true]{for inner_edit in [false,true]{
            let mut p=foreign_fixture();p.slides[0].shapes.push(Shape::new(910,"Sibling","rect",(10,20,100,100)));p.slides[0].shapes.push(Shape::new(920,"Elsewhere","rect",(5000,20,100,100)));p.slides[0].dirty=true;let p=Presentation::open(&p.save().unwrap()).unwrap();let foreign=p.slides[0].shapes.iter().position(|s|s.diagram_parts.is_some()).unwrap();let sibling=p.slides[0].shapes.iter().position(|s|s.id==910).unwrap();
            let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(p,None,"App group".into(),window,cx));
            cx.update(|window,app|view.update(app,|v,cx|{v.set_sel(vec![foreign,sibling]);v.group_selected(cx);let group=v.pres.slides[0].shapes.iter().position(|s|s.kind==Kind::Group).unwrap();let gid=v.pres.slides[0].shapes[group].id;let at=v.pres.slides[0].shapes[group].children.iter().position(|s|s.diagram_parts.is_some()).unwrap();v.group_stack=vec![group];v.selected=Some(at);v.copy_foreign_smartart(execute,window,cx);assert_eq!(v.pres.slides[0].shapes[group].children.len(),3,"copy failed: {:?}",v.note);
                for cycle in 0..3{if cycle>0{if inner_edit{let g=v.pres.slides[0].shapes.iter_mut().find(|s|s.id==gid).unwrap();let s=g.children.iter_mut().find(|s|s.id==910).unwrap();let frame=(s.x+100,s.y,s.w,s.h);s.set_frame(frame);}else{let s=v.pres.slides[0].shapes.iter_mut().find(|s|s.id==920).unwrap();s.x+=100;s.dirty=true;}v.pres.slides[0].dirty=true;}
                    let bytes=v.pres.save().unwrap();let reopened=Presentation::open(&bytes).unwrap();let g=reopened.slides[0].shapes.iter().find(|s|s.id==gid).unwrap();assert_eq!(g.children.len(),3,"cycle={cycle} execute={execute} inner={inner_edit}");assert!(g.children.iter().any(|c|c.kind==Kind::Group&&c.diagram_parts.is_none()));if inner_edit{assert_eq!(g.children.iter().find(|s|s.id==910).unwrap().x,10+100*cycle as i64);}}
            }));
        }}
    }

    #[gpui::test]
    fn foreign_cache_copy_targets_nested_group_and_undo_redo_is_atomic(cx:&mut TestAppContext){
        let p=nested_foreign_fixture();let group=p.slides[0].shapes.iter().position(|shape|shape.id==900).unwrap();let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(p,None,"Foreign SmartArt nested copy".into(),window,cx));
        cx.update(|window,app|view.update(app,|v,cx|{v.group_stack=vec![group];v.selected=Some(0);let original_id=v.active_shape(0).unwrap().id;let parts=v.active_shape(0).unwrap().diagram_parts.as_ref().unwrap().clone();let original=v.pres.pkg.get(&parts.drawing.part).unwrap().to_vec();let package=v.pres.pkg.write();let history=v.undo.len();v.editable_cache_copy(window,cx);assert_eq!(v.group_stack,vec![group]);assert_eq!(v.selected,Some(1));assert_eq!(v.active_shape(1).unwrap().kind,Kind::Group);assert!(v.active_shape(1).unwrap().diagram_parts.is_none());assert_eq!(v.undo.len(),history+1);assert_eq!(v.pres.pkg.get(&parts.drawing.part).unwrap(),original);assert_eq!(v.pres.pkg.write(),package);assert_eq!(v.active_shape(0).unwrap().id,original_id);v.undo(cx);assert_eq!(v.pres.slides[0].shapes[group].children.len(),1);v.redo(cx);assert_eq!(v.pres.slides[0].shapes[group].children.len(),2);v.group_stack=vec![group];v.selected=Some(0);v.run_command("sl-smartart-layout-copy",window,cx);assert_eq!(v.pres.slides[0].shapes[group].children.len(),3);assert!(v.pres.slides[0].shapes[group].children[1].diagram_parts.is_none());assert!(v.pres.slides[0].shapes[group].children[2].diagram_parts.is_none());}));
    }

    #[gpui::test]
    fn foreign_copy_errors_leave_document_and_history_unchanged(cx:&mut TestAppContext){
        let mut p=foreign_fixture();let index=p.slides[0].shapes.iter().position(|shape|shape.diagram_parts.is_some()).unwrap();let id=p.slides[0].shapes[index].id;let parts=p.slides[0].shapes[index].diagram_parts.as_ref().unwrap().clone();let bad=p.pkg.text(&parts.layout.part).unwrap().replace("type=\"snake\"","type=\"unsupportedAlg\"");p.pkg.put(&parts.layout.part,bad,Some("application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml"));let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(p,None,"Foreign SmartArt error copy".into(),window,cx));
        cx.update(|window,app|view.update(app,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());let package=v.pres.pkg.write();let undo=v.undo.len();let redo=v.redo.len();let shapes=v.pres.slides[0].shapes.len();v.run_command("sl-smartart-layout-copy",window,cx);assert_eq!(v.undo.len(),undo);assert_eq!(v.redo.len(),redo);assert_eq!(v.pres.slides[0].shapes.len(),shapes);assert_eq!(v.pres.pkg.write(),package);assert!(v.note.as_deref().unwrap().contains("Unsupported foreign layout"));}));
    }

    #[gpui::test]
    fn foreign_layout_success_clears_rejected_status(cx:&mut TestAppContext){
        let mut p=foreign_fixture();let index=p.slides[0].shapes.iter().position(|shape|shape.diagram_parts.is_some()).unwrap();let id=p.slides[0].shapes[index].id;let parts=p.slides[0].shapes[index].diagram_parts.as_ref().unwrap().clone();let valid=p.pkg.text(&parts.layout.part).unwrap().replacen("<dgm:presOf/>",r#"<dgm:presOf/><dgm:constrLst><dgm:constr type="w" for="ch" forName="node" refType="w" fact="1"/></dgm:constrLst>"#,1);let unsupported=valid.replacen("fact=\"1\"","fact=\"0.25\"",1);assert_ne!(unsupported,valid);p.pkg.put(&parts.layout.part,unsupported,Some("application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml"));let shapes=p.slides[0].shapes.len();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(p,None,"Foreign SmartArt status".into(),window,cx));
        cx.update(|window,app|view.update(app,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());v.run_command("sl-smartart-layout-copy",window,cx);assert!(v.note.as_deref().unwrap().contains("unsupported foreign snake node width fact '0.25'"));v.pres.pkg.put(&parts.layout.part,valid,Some("application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml"));v.run_command("sl-smartart-layout-copy",window,cx);assert_eq!(v.pres.slides[0].shapes.len(),shapes+1,"copy failed: {:?}",v.note);assert!(v.note.is_none(),"stale status after successful layout copy: {:?}",v.note);}));
    }

    fn combo_chart()->Chart {
        Chart{title:"Combo".into(),kind:ChartKind::Combo,categories:vec!["A".into(),"B".into(),"C".into()],series:vec![
            Series{name:"Sales".into(),values:vec![Some(10.),Some(20.),Some(15.)],category_formula:None,value_formula:None,plot:Some(SeriesPlot::Column),x:None},
            Series{name:"Margin".into(),values:vec![Some(3.),Some(7.),Some(5.)],category_formula:None,value_formula:None,plot:Some(SeriesPlot::Line),x:None},
            Series{name:"Cost".into(),values:vec![Some(4.),Some(8.),Some(6.)],category_formula:None,value_formula:None,plot:Some(SeriesPlot::Column),x:None},
        ],colors:vec![Some(0x123456),Some(0x234567),Some(0x345678)]}
    }

    fn imported_referenced_combo()->(Presentation,u32,String){
        let mut chart=combo_chart();for (index,series) in chart.series.iter_mut().enumerate(){let column=['B','C','D'][index];series.category_formula=Some("Data!$A$2:$A$4".into());series.value_formula=Some(format!("Data!${column}$2:${column}$4"));}
        let mut presentation=Presentation::new();let id=presentation.add_chart(0,chart).unwrap();let mut package=pureoffice_opc::Package::read(&presentation.save().unwrap()).unwrap();
        let part=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.clone().unwrap();let mut xml=package.text(&part).unwrap();let root=pureoffice_opc::xml::parse(&xml).unwrap();let series=root.find("barChart").unwrap().children.iter().find(|node|node.name=="ser").unwrap();let tx=series.child("tx").unwrap();
        xml.replace_range(tx.span.0..tx.span.1,"<c:tx><c:strRef><c:f>Data!$B$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>Sales</c:v></c:pt></c:strCache></c:strRef></c:tx>");
        xml=xml.replace("<c:idx val=\"0\"/><c:order val=\"0\"/>","<c:idx val=\"17\"/><c:order val=\"2\"/>")
            .replace("<c:idx val=\"2\"/><c:order val=\"2\"/>","<c:idx val=\"88\"/><c:order val=\"6\"/>")
            .replace("<c:idx val=\"1\"/><c:order val=\"1\"/>","<c:idx val=\"5\"/><c:order val=\"4\"/>");
        package.put(&part,xml.clone(),Some("application/vnd.openxmlformats-officedocument.drawingml.chart+xml"));let presentation=Presentation::open(&package.write()).unwrap();assert!(presentation.slides[0].shapes.iter().find(|shape|shape.id==id).and_then(|shape|shape.chart.as_ref()).is_some(),"referenced Combo fixture must import as editable; strict_supported={}",pureoffice_opc::chart::supported_chart(&xml).is_some());(presentation,id,part)
    }

    fn quoted_csv_chart()->Chart {
        Chart{title:"Revenue, \"net\"\nactual".into(),kind:ChartKind::Combo,categories:vec!["Q1, \"early\"\nJan".into(),"Q2".into()],series:vec![
            Series{name:"Sales, \"gross\"".into(),values:vec![Some(1.5),Some(2.5)],category_formula:None,value_formula:None,plot:Some(SeriesPlot::Column),x:None},
            Series{name:"Margin\npercent".into(),values:vec![Some(0.25),Some(0.5)],category_formula:None,value_formula:None,plot:Some(SeriesPlot::Line),x:None},
        ],colors:vec![]}
    }

    fn source_bound_short_combo_chart()->Chart {
        Chart{title:"Source, \"bound\"\nchart".into(),kind:ChartKind::Combo,categories:vec!["001".into(),"002".into(),"003".into()],series:vec![
            Series{name:"Sales".into(),values:vec![Some(1.5),Some(2.5)],category_formula:Some("Data!$A$2:$A$4".into()),value_formula:Some("Data!$B$2:$B$4".into()),plot:Some(SeriesPlot::Column),x:None},
            Series{name:"Margin".into(),values:vec![Some(0.25),Some(0.5),Some(0.75)],category_formula:Some("Data!$A$2:$A$4".into()),value_formula:Some("Data!$C$2:$C$4".into()),plot:Some(SeriesPlot::Line),x:None},
        ],colors:vec![Some(0x123456),Some(0x234567)]}
    }

    fn all_none_combo_fixture(referenced_name:bool)->(Presentation,u32,String,Chart,String){
        let chart=Chart{title:"All-none source".into(),kind:ChartKind::Combo,categories:vec!["001".into(),"002".into(),"003".into()],series:vec![
            Series{name:"Sales".into(),values:vec![None,None,None],category_formula:Some("Data!$A$2:$A$4".into()),value_formula:Some("Data!$B$2:$B$4".into()),plot:Some(SeriesPlot::Column),x:None},
            Series{name:"Margin".into(),values:vec![None,None,None],category_formula:Some("Data!$A$2:$A$4".into()),value_formula:Some("Data!$C$2:$C$4".into()),plot:Some(SeriesPlot::Line),x:None},
        ],colors:vec![Some(0x123456),Some(0x234567)]};
        assert_eq!(chart.validate(),Ok(()));
        let mut presentation=Presentation::new();let id=presentation.add_chart(0,chart.clone()).unwrap();let bytes=presentation.save().unwrap();
        let part=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.clone().unwrap();let mut package=pureoffice_opc::Package::read(&bytes).unwrap();
        if referenced_name {
            let mut xml=package.text(&part).unwrap().to_string();let root=pureoffice_opc::xml::parse(&xml).unwrap();let series=root.find("barChart").unwrap().children.iter().find(|node|node.name=="ser").unwrap();let tx=series.child("tx").unwrap();
            xml.replace_range(tx.span.0..tx.span.1,"<c:tx><c:strRef><c:f>Data!$B$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>Sales</c:v></c:pt></c:strCache></c:strRef></c:tx>");
            package.put(&part,xml,Some("application/vnd.openxmlformats-officedocument.drawingml.chart+xml"));
        }
        let source=Presentation::open(&package.write()).unwrap();let source_xml=source.pkg.text(&part).unwrap().to_string();let supported=pureoffice_opc::chart::supported_chart(&source_xml).expect("saved all-none Combo must remain supported");
        let opened_chart=source.slides[0].shapes.iter().find(|shape|shape.id==id).and_then(|shape|shape.chart.as_ref()).expect("saved all-none Combo must reopen as editable");
        assert_eq!(supported,chart);assert_eq!(opened_chart,&chart);assert!(opened_chart.series.iter().all(|series|series.values.iter().all(Option::is_none)));
        (source,id,part,chart,source_xml)
    }

    fn title_only_view(cx:&mut TestAppContext)->(gpui::Entity<SlidesView>,&mut gpui::VisualTestContext,u32){
        let presentation=Presentation::open(include_bytes!("../../crates/slides/tests/fixtures/libreoffice-title-only-chart.pptx")).unwrap();
        let id=presentation.slides[0].shapes.iter().find(|shape|shape.chart.is_some()).unwrap().id;
        let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Title-only chart".into(),window,cx));
        view.update(cx,|v,_|v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap()));(view,cx,id)
    }

    #[gpui::test]
    fn title_only_chart_title_with_semicolons_pipes_and_lines_stays_one_cell(cx:&mut TestAppContext){
        let (view,cx,id)=title_only_view(cx);
        view.update(cx,|v,cx|{
            let csv=|title:&str|String::from_utf8(pureoffice_sheet::csv::write(&[vec![title.to_string()]],&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();
            let shape=|v:&SlidesView|v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().clone();
            // Closing the editor on the title the import produced changes nothing.
            for title in ["销售额;利润","A|B;C|D","Sales\n2026;Q1"] {
                let history=v.undo.len();
                assert_eq!(v.finish_diagram(&csv(title),cx).unwrap(),Ok(()),"{title:?}");
                let chart=shape(v).chart.unwrap();assert_eq!(chart.title,title);assert!(chart.series.is_empty()&&chart.categories.is_empty());assert_eq!(v.undo.len(),history+1);
                let generated=v.diagram_text().unwrap();assert_eq!(v.finish_diagram(&generated,cx).unwrap(),Ok(()),"unchanged {title:?}");assert_eq!(v.undo.len(),history+1);
            }
            let reopened=Presentation::open(&v.pres.clone().save().unwrap()).unwrap();
            assert_eq!(reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().title,"Sales\n2026;Q1","a multi-line title survives saving");
            // Pasted tab-separated data still becomes a chart, with the axes its part declares.
            assert_eq!(v.finish_diagram("Title\tSales\nQ1\t3\nQ2\t5",cx).unwrap(),Ok(()));
            let pasted=shape(v);let chart=pasted.chart.as_ref().unwrap();assert_eq!((chart.title.as_str(),chart.categories.len(),chart.series.len()),("Title",2,1));assert!(pasted.chart_has_explicit_axes);
        });
    }

    #[gpui::test]
    fn title_only_chart_kind_change_shows_the_axes_it_saves(cx:&mut TestAppContext){
        let (view,cx,id)=title_only_view(cx);
        cx.update(|window,app|view.update(app,|v,cx|v.insert_chart(ChartKind::Line,window,cx)));
        view.update(cx,|v,cx|{
            let shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.chart.as_ref().unwrap().kind,ChartKind::Line);
            assert!(shape.chart_has_explicit_axes,"the regenerated part has axes, so the canvas and PDF draw them");
            let reopened=Presentation::open(&v.pres.clone().save().unwrap()).unwrap();assert!(reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_has_explicit_axes);
            v.undo(cx);let shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.chart.as_ref().unwrap().kind,ChartKind::Column);assert!(!shape.chart_has_explicit_axes);
        });
    }

    #[gpui::test]
    fn title_only_chart_csv_noop_and_title_edit(cx:&mut TestAppContext){
        let presentation=Presentation::open(include_bytes!("../../crates/slides/tests/fixtures/libreoffice-title-only-chart.pptx")).unwrap();
        let shape=presentation.slides[0].shapes.iter().find(|shape|shape.chart.is_some()).unwrap();let id=shape.id;let chart=shape.chart.clone().unwrap();assert!(chart.series.is_empty());
        let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Title-only chart CSV".into(),window,cx));
        view.update(cx,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());let history=v.undo.len();let flags=(v.dirty,v.pres.slides[0].dirty,v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty);let package_before=v.pres.pkg.write();let generated=v.diagram_text().unwrap();
            assert!(v.finish_diagram(&generated,cx).unwrap().is_ok());let shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.chart.as_ref(),Some(&chart));assert!(!shape.chart_has_explicit_axes);assert_eq!((v.dirty,v.pres.slides[0].dirty,shape.dirty),flags);assert_eq!(v.undo.len(),history);assert_eq!(v.pres.pkg.write(),package_before);
            let (mut rows,_)=pureoffice_sheet::csv::read(generated.as_bytes(),false);rows[0][0]="Edited title-only chart".into();let edited=String::from_utf8(pureoffice_sheet::csv::write(&rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(v.finish_diagram(&edited,cx).unwrap().is_ok());
            let shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let updated=shape.chart.as_ref().unwrap();assert_eq!(updated.title,"Edited title-only chart");assert!(updated.series.is_empty());assert!(shape.chart_has_explicit_axes);assert_eq!(v.undo.len(),history+1);
            let mut saved=v.pres.clone();let reopened=Presentation::open(&saved.save().unwrap()).unwrap();let shape=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let roundtrip=shape.chart.as_ref().unwrap();assert_eq!(roundtrip.title,"Edited title-only chart");assert!(roundtrip.series.is_empty());assert!(shape.chart_has_explicit_axes);
        });
    }

    fn assert_all_none_combo_csv_noop_and_title(cx:&mut TestAppContext,referenced_name:bool){
        let (presentation,id,part,chart,source_xml)=all_none_combo_fixture(referenced_name);assert_eq!(source_xml.contains("Data!$B$1"),referenced_name);
        let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"All-none CSV regression".into(),window,cx));
        view.update(cx,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());let history=v.undo.len();let flags=(v.dirty,v.pres.slides[0].dirty,v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty);let package_before=v.pres.pkg.write();let generated=v.diagram_text().unwrap();let(noop_rows,_)=pureoffice_sheet::csv::read(generated.as_bytes(),false);
            assert!(v.finish_diagram(&generated,cx).unwrap().is_ok());let noop_shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(noop_shape.chart.as_ref(),Some(&chart));assert_eq!((v.dirty,v.pres.slides[0].dirty,noop_shape.dirty),flags);assert_eq!(v.undo.len(),history);assert_eq!(v.pres.pkg.text(&part).unwrap(),source_xml);assert_eq!(v.pres.pkg.write(),package_before);
            let title="All-none title-only edit";let mut title_rows=noop_rows;title_rows[0][0]=title.into();let title_csv=String::from_utf8(pureoffice_sheet::csv::write(&title_rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(v.finish_diagram(&title_csv,cx).unwrap().is_ok());let mut expected=chart.clone();expected.title=title.into();let title_shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(title_shape.chart.as_ref(),Some(&expected));assert_eq!(v.undo.len(),history+1);assert_eq!((v.dirty,v.pres.slides[0].dirty,title_shape.dirty),(true,true,true));assert_eq!(v.pres.pkg.text(&part).unwrap(),source_xml);assert_eq!(v.pres.pkg.write(),package_before);
            let mut saved=v.pres.clone();let reopened=Presentation::open(&saved.save().unwrap()).unwrap();let reopened_xml=reopened.pkg.text(&part).unwrap();let reopened_chart=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(pureoffice_opc::chart::supported_chart(&reopened_xml),Some(expected.clone()));assert_eq!(reopened_chart,&expected);assert_eq!(reopened_chart.categories,chart.categories);assert_eq!(reopened_chart.series,chart.series);
            if referenced_name{assert!(reopened_xml.contains("Data!$B$1"));assert!(reopened_xml.contains("<c:v>Sales</c:v>"));}else{assert!(!reopened_xml.contains("Data!$B$1"));}
            v.undo(cx);let undone=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(undone,&chart);assert_eq!(v.undo.len(),history);assert_eq!(v.redo.len(),1);
            v.redo(cx);let redone=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(redone,&expected);assert_eq!(v.undo.len(),history+1);assert!(v.redo.is_empty());
        });
    }

    fn assert_value_only_label_csv_preserved(cx:&mut TestAppContext,chart:Chart){
        assert_eq!(chart.validate(),Ok(()));let mut presentation=Presentation::new();let id=presentation.add_chart(0,chart.clone()).unwrap();let bytes=presentation.save().unwrap();let presentation=Presentation::open(&bytes).unwrap();let original=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().clone();assert_eq!(original,chart);
        let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"CSV label regression".into(),window,cx));
        view.update(cx,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());let history=v.undo.len();let generated=v.diagram_text().unwrap();let(mut rows,_)=pureoffice_sheet::csv::read(generated.as_bytes(),false);
            assert_eq!(rows[0][1],original.series[0].name);assert_eq!(rows[0][2],original.series[1].name);assert_eq!(rows[1][0],original.categories[0]);rows[1][1]="9.5".into();let edited=String::from_utf8(pureoffice_sheet::csv::write(&rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(v.finish_diagram(&edited,cx).unwrap().is_ok());
            let updated=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().clone();let mut expected_values=original.series[0].values.clone();expected_values[0]=Some(9.5);while expected_values.len()<original.categories.len(){expected_values.push(None);}
            assert_eq!(updated.categories,original.categories);assert_eq!(updated.series.iter().map(|series|series.name.clone()).collect::<Vec<_>>(),original.series.iter().map(|series|series.name.clone()).collect::<Vec<_>>());assert_eq!(updated.series[0].values,expected_values);assert_eq!(updated.series[1].values,original.series[1].values);assert!(updated.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));assert_eq!(v.undo.len(),history+1);assert_eq!((v.dirty,v.pres.slides[0].dirty,v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty),(true,true,true));
            let mut saved=v.pres.clone();let reopened=Presentation::open(&saved.save().unwrap()).unwrap();let reopened_chart=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(reopened_chart.categories,original.categories);assert_eq!(reopened_chart.series.iter().map(|series|series.name.clone()).collect::<Vec<_>>(),original.series.iter().map(|series|series.name.clone()).collect::<Vec<_>>());assert_eq!(reopened_chart.series[0].values,expected_values);assert_eq!(reopened_chart.series[1].values,original.series[1].values);assert!(reopened_chart.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));
        });
    }

    #[gpui::test]
    fn new_combo_chart_uses_default_series_plots(cx:&mut TestAppContext){
        let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(Presentation::new(),None,"Combo chart insertion".into(),window,cx));
        cx.update(|window,app|view.update(app,|v,cx|{v.insert_chart(ChartKind::Combo,window,cx);let chart=v.pres.slides[0].shapes.iter().find_map(|s|s.chart.as_ref()).unwrap();assert_eq!(chart.series.len(),2);assert_eq!(chart.series.iter().map(|s|s.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Line)]);assert_eq!(chart.series[0].name,"销售额");assert_eq!(chart.series[1].name,"利润");}));
    }

    #[gpui::test]
    fn legacy_chart_example_is_unchanged(cx:&mut TestAppContext){
        let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(Presentation::new(),None,"Legacy chart insertion".into(),window,cx));
        cx.update(|window,app|view.update(app,|v,cx|{v.insert_chart(ChartKind::Line,window,cx);let chart=v.pres.slides[0].shapes.iter().find_map(|s|s.chart.as_ref()).unwrap();assert_eq!(chart.series.len(),1);assert_eq!(chart.series[0].name,"销售额");assert_eq!(chart.series[0].values,vec![Some(10.),Some(20.),Some(15.)]);assert_eq!(chart.series[0].plot,None);}));
    }

    #[gpui::test]
    fn selected_combo_chart_type_changes_validate_before_history(cx:&mut TestAppContext){
        let mut pres=Presentation::new();let id=pres.add_chart(0,combo_chart()).unwrap();let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(pres,None,"Combo chart type test".into(),window,cx));
        cx.update(|window,app|view.update(app,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|s|s.id==id).unwrap());let original=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.clone().unwrap();let history=v.undo.len();
            v.insert_chart(ChartKind::Combo,window,cx);assert_eq!(v.undo.len(),history);assert_eq!(v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref(),Some(&original));
            v.insert_chart(ChartKind::Pie,window,cx);assert_eq!(v.undo.len(),history);assert_eq!(v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref(),Some(&original));
            v.insert_chart(ChartKind::Line,window,cx);assert_eq!(v.undo.len(),history+1);assert!(v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap().series.iter().all(|s|s.plot.is_none()));
            v.insert_chart(ChartKind::Combo,window,cx);let chart=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(chart.series.iter().map(|s|s.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Column),Some(SeriesPlot::Line)]);assert_eq!(v.undo.len(),history+2);assert!(v.diagram_hint().contains("N−1"));
        }));
    }

    #[gpui::test]
    fn combo_chart_csv_edits_preserve_or_reset_plots_transactionally_with_undo_redo(cx:&mut TestAppContext){
        let mut pres=Presentation::new();let id=pres.add_chart(0,combo_chart()).unwrap();let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(pres,None,"Combo chart CSV test".into(),window,cx));
        view.update(cx,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|s|s.id==id).unwrap());let chart=v.pres.slides[0].shapes[v.selected.unwrap()].chart.as_mut().unwrap();chart.series[0].category_formula=Some("Data!$A$2:$A$4".into());chart.series[0].value_formula=Some("Data!$B$2:$B$4".into());chart.series[2].category_formula=Some("Data!$A$2:$A$4".into());let original=chart.clone();let same_count="Updated,Sales,Margin,Cost\nA,11,2,5\nB,21,4,8\nC,16,3,6";assert!(v.finish_diagram(same_count,cx).unwrap().is_ok());let updated=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap().clone();assert_eq!(updated.series.iter().map(|s|s.plot).collect::<Vec<_>>(),original.series.iter().map(|s|s.plot).collect::<Vec<_>>());assert_eq!(updated.colors,original.colors);assert!(updated.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));assert_eq!(v.undo.len(),1);
            let no_op=v.diagram_text().unwrap();assert!(v.finish_diagram(&no_op,cx).unwrap().is_ok());assert_eq!(v.undo.len(),1);
            for invalid in ["Broken,\"Open\nA,1,2\nB,3,4","Too few,Only\nA,1\nB,2"] {let before=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.clone();assert!(v.finish_diagram(invalid,cx).unwrap().is_err());assert_eq!(v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart,before);assert_eq!(v.undo.len(),1);}
            let fewer="Reduced,Sales,Margin\nA,11,2\nB,21,4\nC,16,3";assert!(v.finish_diagram(fewer,cx).unwrap().is_ok());let reduced=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap().clone();assert_eq!(reduced.series.len(),2);assert_eq!(reduced.series.iter().map(|s|s.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Line)]);assert_eq!(reduced.colors.as_slice(),&original.colors[..2]);assert!(reduced.series.iter().all(|s|s.category_formula.is_none()&&s.value_formula.is_none()));assert_eq!(v.undo.len(),2);
            v.undo(cx);let undone=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(undone.series.len(),3);assert_eq!(undone.series.iter().map(|s|s.plot).collect::<Vec<_>>(),original.series.iter().map(|s|s.plot).collect::<Vec<_>>());assert!(undone.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));
            v.redo(cx);let redone=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(redone.series.len(),2);assert_eq!(redone.colors.as_slice(),&original.colors[..2]);assert!(redone.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));
        });
    }

    #[gpui::test]
    fn combo_chart_csv_protects_referenced_name_and_detaches_data_on_apply(cx:&mut TestAppContext){
        let(presentation,id,part)=imported_referenced_combo();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Referenced Combo CSV".into(),window,cx));
        view.update(cx,|view,cx|{view.selected=Some(view.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());let original=view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().clone();let package=view.pres.pkg.write();let flags=(view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty);let hint=view.diagram_hint();assert!(hint.contains("series names"));
            let no_op=view.diagram_text().unwrap();assert!(view.finish_diagram(&no_op,cx).unwrap().is_ok());assert_eq!(view.undo.len(),0);assert_eq!((view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty),flags);
            let(generated,_)=pureoffice_sheet::csv::read(no_op.as_bytes(),false);let mut renamed=generated.clone();renamed[0][1]="Sales renamed".into();let renamed=String::from_utf8(pureoffice_sheet::csv::write(&renamed,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(view.finish_diagram(&renamed,cx).unwrap().is_err());assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&original));assert_eq!(view.pres.pkg.write(),package);assert_eq!(view.undo.len(),0);assert_eq!((view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty),flags);
            let mut fewer=generated.clone();for row in &mut fewer{row.pop();}let fewer=String::from_utf8(pureoffice_sheet::csv::write(&fewer,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(view.finish_diagram(&fewer,cx).unwrap().is_err());assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&original));assert_eq!(view.pres.pkg.write(),package);assert_eq!(view.undo.len(),0);assert_eq!((view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty),flags);

            let mut changed=generated;changed[1][1]="99".into();let changed=String::from_utf8(pureoffice_sheet::csv::write(&changed,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(view.finish_diagram(&changed,cx).unwrap().is_ok());let updated=view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().clone();assert_eq!(updated.series[0].name,"Sales");assert_eq!(updated.series[0].values[0],Some(99.));assert_eq!(updated.series.iter().map(|series|series.plot).collect::<Vec<_>>(),original.series.iter().map(|series|series.plot).collect::<Vec<_>>());assert_eq!(updated.colors,original.colors);assert!(updated.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));assert_eq!(view.undo.len(),1);
            let mut saved=view.pres.clone();let bytes=saved.save().unwrap();let reopened=Presentation::open(&bytes).unwrap();let xml=reopened.pkg.text(&part).unwrap();assert!(xml.contains("Data!$B$1"));assert!(xml.contains("<c:v>Sales</c:v>"));assert!(!xml.contains("Data!$A$2:$A$4"));assert!(!xml.contains("Data!$B$2:$B$4"));assert_eq!(pureoffice_opc::chart::supported_chart(&xml).unwrap().series[0].name,"Sales");
            view.undo(cx);let undone=view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(undone,&original);view.redo(cx);let redone=view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(redone,&updated);assert!(redone.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));
        });
    }

    #[gpui::test]
    fn chart_csv_leading_bom_roundtrips_quoted_cells_and_keeps_true_noop_clean(cx:&mut TestAppContext){
        let mut pres=Presentation::new();let chart=quoted_csv_chart();let id=pres.add_chart(0,chart.clone()).unwrap();let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(pres,None,"CSV BOM regression".into(),window,cx));
        view.update(cx,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|s|s.id==id).unwrap());let undo_before=v.undo.len();let dirty_before=v.dirty;let slide_dirty_before=v.pres.slides[0].dirty;let generated=v.diagram_text().unwrap();
            let csv=generated.strip_prefix('\u{FEFF}').expect("diagram_text emits a leading UTF-8 BOM");assert!(csv.starts_with('"'));let (rows,_)=pureoffice_sheet::csv::read(generated.as_bytes(),false);assert_eq!(rows[0][0],chart.title);assert_eq!(rows[0][1],chart.series[0].name);assert_eq!(rows[0][2],chart.series[1].name);assert_eq!(rows[1][0],chart.categories[0]);
            let result=v.finish_diagram(&generated,cx).unwrap();assert!(result.is_ok(),"leading BOM must allow the generated quoted CSV to finish: {result:?}");
            let unchanged=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(unchanged,&chart);assert_eq!(v.undo.len(),undo_before);assert_eq!(v.dirty,dirty_before);assert_eq!(v.pres.slides[0].dirty,slide_dirty_before);
            let mut edited_rows=rows;edited_rows[1][1]="9.5".into();let edited=String::from_utf8(pureoffice_sheet::csv::write(&edited_rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(v.finish_diagram(&edited,cx).unwrap().is_ok());
            let updated=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(updated.title,chart.title);assert_eq!(updated.categories,chart.categories);assert_eq!(updated.series[0].name,chart.series[0].name);assert_eq!(updated.series[1].name,chart.series[1].name);assert_eq!(updated.series[0].values[0],Some(9.5));assert!(updated.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));assert_eq!(v.undo.len(),undo_before+1);assert!(v.dirty);
        });
    }

    /// The data sheet of a scatter chart shows and keeps the X values a series has to itself.
    #[gpui::test]
    fn scatter_csv_keeps_the_x_values_of_each_series(cx:&mut TestAppContext){
        let series=|name:&str,values:&[f64],x:Option<&[&str]>|Series{name:name.into(),values:values.iter().map(|v|Some(*v)).collect(),category_formula:None,value_formula:None,plot:None,x:x.map(|x|x.iter().map(|x|x.to_string()).collect())};
        let chart=Chart{title:"Trials".into(),kind:ChartKind::Scatter,categories:vec!["1".into(),"2".into()],series:vec![series("A",&[3.,4.],None),series("B",&[5.,6.,7.],Some(&["100","200","300"]))],colors:vec![]};
        let mut pres=Presentation::new();let id=pres.add_chart(0,chart.clone()).unwrap();let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(pres,None,"Scatter CSV".into(),window,cx));
        view.update(cx,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|s|s.id==id).unwrap());
            let live=|v:&SlidesView|v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.clone().unwrap();
            let text=v.diagram_text().unwrap();let undo=v.undo.len();v.finish_diagram(&text,cx).unwrap().unwrap();assert_eq!((live(v),v.undo.len()),(chart.clone(),undo),"nothing edited, nothing changed");
            v.finish_diagram(&text.replacen("200","250",1),cx).unwrap().unwrap();let mut want=chart.clone();want.series[1].x.as_mut().unwrap()[1]="250".into();assert_eq!(live(v),want);
            let reopened=Presentation::open(&v.pres.clone().save().unwrap()).unwrap();assert_eq!(reopened.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref(),Some(&want));
        });
    }

    #[gpui::test]
    fn source_bound_combo_chart_csv_data_edit_requires_detaching_references(cx:&mut TestAppContext){
        let mut pres=Presentation::new();let chart=source_bound_short_combo_chart();let id=pres.add_chart(0,chart.clone()).unwrap();let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(pres,None,"Source-bound CSV regression".into(),window,cx));
        view.update(cx,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|s|s.id==id).unwrap());let generated=v.diagram_text().unwrap();let (mut rows,_)=pureoffice_sheet::csv::read(generated.as_bytes(),false);assert_eq!(rows[1][0],"001");
            rows[0][1]="Sales renamed".into();rows[1][0]="Q1 updated".into();rows[1][1]="9.5".into();let edited=String::from_utf8(pureoffice_sheet::csv::write(&rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(v.finish_diagram(&edited,cx).unwrap().is_ok());assert_eq!(v.undo.len(),1);
            let live=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap().clone();assert_eq!(live.categories[0],"Q1 updated");assert_eq!(live.series[0].name,"Sales renamed");assert_eq!(live.series[0].values[0],Some(9.5));assert_eq!(live.colors,chart.colors);assert_eq!(live.series.iter().map(|series|series.plot).collect::<Vec<_>>(),chart.series.iter().map(|series|series.plot).collect::<Vec<_>>());assert!(live.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));
            let mut saved=v.pres.clone();let bytes=saved.save().unwrap();let reopened=Presentation::open(&bytes).unwrap();let updated=reopened.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(updated.categories[0],"Q1 updated");assert_eq!(updated.series[0].name,"Sales renamed");assert_eq!(updated.series[0].values,vec![Some(9.5),Some(2.5),None]);assert!(updated.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));
            v.undo(cx);let undone=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(undone,&chart);
            v.redo(cx);let redone=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(redone.categories[0],"Q1 updated");assert!(redone.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));
        });
    }

    #[gpui::test]
    fn source_bound_combo_chart_csv_noop_and_title_only_preserve_short_cached_data(cx:&mut TestAppContext){
        let mut pres=Presentation::new();let mut chart=source_bound_short_combo_chart();chart.series[1].values.push(Some(0.9));let id=pres.add_chart(0,chart.clone()).unwrap();let bytes=pres.save().unwrap();let pres=Presentation::open(&bytes).unwrap();let chart=pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().clone();assert_eq!(chart.series[0].values.len(),2);assert_eq!(chart.series[1].values.len(),4);let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(pres,None,"Source-bound no-op and title edit".into(),window,cx));
        view.update(cx,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|s|s.id==id).unwrap());let history=v.undo.len();let flags=(v.dirty,v.pres.slides[0].dirty,v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().dirty);let package_before=v.pres.pkg.write();let text=v.diagram_text().unwrap();let(mut rows,_)=pureoffice_sheet::csv::read(text.as_bytes(),false);assert_eq!(rows[1][0],"001");rows[1][1]="1.50".into();let equivalent=String::from_utf8(pureoffice_sheet::csv::write(&rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();
            assert!(v.finish_diagram(&equivalent,cx).unwrap().is_ok());let unchanged=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap();assert_eq!(unchanged.chart.as_ref(),Some(&chart));assert_eq!(v.undo.len(),history);assert_eq!((v.dirty,v.pres.slides[0].dirty,unchanged.dirty),flags);assert_eq!(v.pres.pkg.write(),package_before);
            let title="Revised, \"title\"\nline";rows[0][0]=title.into();let title_csv=String::from_utf8(pureoffice_sheet::csv::write(&rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(v.finish_diagram(&title_csv,cx).unwrap().is_ok());let mut expected=chart.clone();expected.title=title.into();let updated=v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap().clone();assert_eq!(updated,expected);assert_eq!(v.undo.len(),history+1);assert_eq!((v.dirty,v.pres.slides[0].dirty,v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().dirty),(true,true,true));
            let mut saved=v.pres.clone();let reopened=Presentation::open(&saved.save().unwrap()).unwrap();let chart_part=reopened.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart_part.as_deref().unwrap();let xml=reopened.pkg.text(chart_part).unwrap();let roundtrip=reopened.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(pureoffice_opc::chart::supported_chart(&xml),Some(expected.clone()));assert_eq!(roundtrip,&expected);assert_eq!(roundtrip.series[0].values.len(),2);assert_eq!(roundtrip.series[1].values.len(),4);
            v.undo(cx);assert_eq!(v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap(),&chart);assert_eq!(v.redo.len(),1);v.redo(cx);assert_eq!(v.pres.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap(),&expected);
        });
    }

    #[gpui::test]
    fn chart_csv_all_none_literal_name_noop_and_title_only(cx:&mut TestAppContext){assert_all_none_combo_csv_noop_and_title(cx,false);}

    #[gpui::test]
    fn chart_csv_all_none_referenced_name_noop_and_title_only(cx:&mut TestAppContext){assert_all_none_combo_csv_noop_and_title(cx,true);}

    #[gpui::test]
    fn chart_csv_value_only_preserves_numeric_categories_001_002_003(cx:&mut TestAppContext){assert_value_only_label_csv_preserved(cx,source_bound_short_combo_chart());}

    #[gpui::test]
    fn chart_csv_value_only_preserves_numeric_and_formula_like_labels(cx:&mut TestAppContext){let mut chart=source_bound_short_combo_chart();chart.series[0].name="001".into();chart.series[1].name="=1+1".into();chart.categories[1]="=1+1".into();assert_value_only_label_csv_preserved(cx,chart);}

    #[gpui::test]
    fn chart_csv_invalid_values_and_shapes_reject_atomically(cx:&mut TestAppContext){
        let mut presentation=Presentation::new();let chart=source_bound_short_combo_chart();let id=presentation.add_chart(0,chart).unwrap();let bytes=presentation.save().unwrap();let presentation=Presentation::open(&bytes).unwrap();let part=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.clone().unwrap();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"CSV invalid input".into(),window,cx));
        view.update(cx,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());let original=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().clone();let history=(v.undo.len(),v.redo.len());let flags=(v.dirty,v.pres.slides[0].dirty,v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty);let package=v.pres.pkg.write();let xml=v.pres.pkg.text(&part).unwrap().to_string();let note=v.note.clone();let generated=v.diagram_text().unwrap();let(rows,_)=pureoffice_sheet::csv::read(generated.as_bytes(),false);
            for invalid in ["bad","NaN","inf","=1+1","1e9999"]{let mut invalid_rows=rows.clone();invalid_rows[3][1]=invalid.into();let csv=String::from_utf8(pureoffice_sheet::csv::write(&invalid_rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(v.finish_diagram(&csv,cx).unwrap().is_err(),"invalid cached-None value {invalid:?} must be rejected");let shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.chart.as_ref(),Some(&original));assert_eq!((v.undo.len(),v.redo.len()),history);assert_eq!((v.dirty,v.pres.slides[0].dirty,shape.dirty),flags);assert_eq!(v.pres.pkg.write(),package);assert_eq!(v.pres.pkg.text(&part).unwrap(),xml);assert_eq!(v.note,note);}
            let mut extra_row=rows.clone();extra_row.push(vec!["004".into()]);let malformed=String::from_utf8(pureoffice_sheet::csv::write(&extra_row,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(v.finish_diagram(&malformed,cx).unwrap().is_err());
            let mut extra_column=rows.clone();extra_column[1].push("4".into());let malformed=String::from_utf8(pureoffice_sheet::csv::write(&extra_column,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(v.finish_diagram(&malformed,cx).unwrap().is_err());
            let bad_quote=generated.replacen(",Sales,",",Sales\",",1);assert_ne!(bad_quote,generated);assert!(v.finish_diagram(&bad_quote,cx).unwrap().is_err());
            let shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.chart.as_ref(),Some(&original));assert_eq!((v.undo.len(),v.redo.len()),history);assert_eq!((v.dirty,v.pres.slides[0].dirty,shape.dirty),flags);assert_eq!(v.pres.pkg.write(),package);assert_eq!(v.pres.pkg.text(&part).unwrap(),xml);assert_eq!(v.note,note);
        });
    }

    #[gpui::test]
    fn chart_csv_complete_added_row_and_column_rebuilds_data(cx:&mut TestAppContext){
        let mut presentation=Presentation::new();let chart=source_bound_short_combo_chart();let id=presentation.add_chart(0,chart).unwrap();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"CSV expanded range".into(),window,cx));
        view.update(cx,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());let mut rows=pureoffice_sheet::csv::read(v.diagram_text().unwrap().as_bytes(),false).0;rows[0].push("Extra".into());for(row,value)in rows.iter_mut().skip(1).zip(["10","20","30"]){row.push(value.into());}rows.push(vec!["004".into(),"4.5".into(),"1.25".into(),"40".into()]);let csv=String::from_utf8(pureoffice_sheet::csv::write(&rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).unwrap();assert!(v.finish_diagram(&csv,cx).unwrap().is_ok());let updated=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(updated.categories,vec!["001","002","003","004"]);assert_eq!(updated.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Margin","Extra"]);assert_eq!(updated.series[0].values,vec![Some(1.5),Some(2.5),None,Some(4.5)]);assert_eq!(updated.series[1].values,vec![Some(0.25),Some(0.5),Some(0.75),Some(1.25)]);assert_eq!(updated.series[2].values,vec![Some(10.0),Some(20.0),Some(30.0),Some(40.0)]);assert_eq!(updated.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Column),Some(SeriesPlot::Line)]);assert!(updated.series.iter().all(|series|series.category_formula.is_none()&&series.value_formula.is_none()));assert_eq!(v.undo.len(),1);assert!(v.dirty);});
    }

    #[gpui::test]
    fn insert_chart_kind_change_rejects_referenced_combo_with_redo_atomically(cx:&mut TestAppContext){
        let(presentation,id,part)=imported_referenced_combo();let original=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().clone();let source_xml=presentation.pkg.text(&part).unwrap().to_string();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Referenced chart kind preflight".into(),window,cx));
        cx.update(|window,app|view.update(app,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());v.cycle_chart_colors(window,cx);v.undo(cx);assert_eq!(v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&original));assert_eq!(v.redo.len(),1);v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());let history=(v.undo.len(),v.redo.len());let flags=(v.dirty,v.pres.slides[0].dirty,v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty);let package_before=v.pres.pkg.write();let note_before=v.note.clone();
            v.insert_chart(ChartKind::Line,window,cx);let shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.chart.as_ref(),Some(&original));assert_eq!((v.undo.len(),v.redo.len()),history);assert_eq!((v.dirty,v.pres.slides[0].dirty,shape.dirty),flags);assert_eq!(v.pres.pkg.write(),package_before);assert_eq!(v.pres.pkg.text(&part).unwrap(),source_xml);assert_ne!(v.note,note_before);
            let mut saved=v.pres.clone();let bytes=saved.save().unwrap();let reopened=Presentation::open(&bytes).unwrap();let xml=reopened.pkg.text(&part).unwrap();assert!(xml.contains("Data!$B$1"));assert!(xml.contains("<c:v>Sales</c:v>"));assert_eq!(pureoffice_opc::chart::supported_chart(&xml),Some(original.clone()));assert_eq!(reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&original));
        }));
    }

    #[gpui::test]
    fn insert_chart_kind_change_allows_literal_combo_conversion_and_roundtrips(cx:&mut TestAppContext){
        let mut presentation=Presentation::new();let chart=combo_chart();let id=presentation.add_chart(0,chart).unwrap();let bytes=presentation.save().unwrap();let presentation=Presentation::open(&bytes).unwrap();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Literal chart kind conversion".into(),window,cx));
        cx.update(|window,app|view.update(app,|v,cx|{v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());let history=v.undo.len();let redo=v.redo.len();v.insert_chart(ChartKind::Line,window,cx);let chart=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).and_then(|shape|shape.chart.as_ref()).unwrap();assert_eq!(chart.kind,ChartKind::Line);assert_eq!(v.undo.len(),history+1);assert_eq!(redo,0);assert_eq!(v.redo.len(),redo);assert!(v.dirty);let mut saved=v.pres.clone();let reopened=Presentation::open(&saved.save().unwrap()).unwrap();let saved_chart=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).and_then(|shape|shape.chart.as_ref()).unwrap();assert_eq!(saved_chart.kind,ChartKind::Line);assert!(pureoffice_opc::chart::supported_chart(&reopened.pkg.text(reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.as_deref().unwrap()).unwrap()).is_some());}));
    }

    #[gpui::test]
    fn cycle_chart_colors_rejects_unserializable_foreign_combo_atomically(cx:&mut TestAppContext){
        let bytes=include_bytes!("../../crates/slides/tests/fixtures/libreoffice-four-series-combo.pptx");let mut package=pureoffice_opc::Package::read(bytes).unwrap();
        let part="ppt/charts/chart1.xml";let mut xml=package.text(part).unwrap();let root=pureoffice_opc::xml::parse(&xml).unwrap();let series=root.find("barChart").unwrap().children.iter().find(|node|node.name=="ser").unwrap();let properties=series.child("spPr").unwrap();xml.replace_range(properties.span.0..properties.span.1,"");package.put(part,xml,Some("application/vnd.openxmlformats-officedocument.drawingml.chart+xml"));
        let presentation=Presentation::open(&package.write()).unwrap();let id=presentation.slides[0].shapes.iter().find(|shape|shape.chart.is_some()).unwrap().id;let part=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.clone().unwrap();
        let (view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Foreign combo palette preflight".into(),window,cx));
        cx.update(|window,app|view.update(app,|v,cx|{
            v.selected=Some(v.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());
            let shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let original=shape.chart.clone().unwrap();assert_eq!(original.colors[0],None);
            let source=v.pres.pkg.text(&part).unwrap().to_string();let package_before=v.pres.pkg.write();let history=(v.undo.len(),v.redo.len());let flags=(v.dirty,v.pres.slides[0].dirty,shape.dirty);let note=v.note.clone();
            v.cycle_chart_colors(window,cx);
            let shape=v.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.chart.as_ref(),Some(&original));assert_eq!((v.undo.len(),v.redo.len()),history);assert_eq!((v.dirty,v.pres.slides[0].dirty,shape.dirty),flags);assert_eq!(v.pres.pkg.write(),package_before);assert_eq!(v.pres.pkg.text(&part).unwrap(),source);assert_ne!(v.note,note);
        }));
    }

    #[test]
    fn chart_csv_rejects_unclosed_quotes_without_touching_the_generic_parser(){
        assert!(super::validate_chart_csv("\u{FEFF}\"Title, \"\"quoted\"\"\nvalue\",Series\nA,1").is_ok());
        assert!(super::validate_chart_csv("\u{FEFF}Title,\u{FEFF}\"misplaced\"\nA,1").is_err());
        assert!(super::validate_chart_csv("\u{FEFF}Title,\"unclosed\nA,1").is_err());
        assert!(super::validate_chart_csv("\u{FEFF}Title,\"closed\"x\nA,1").is_err());
        assert!(super::validate_chart_csv("Title,\"escaped \"\" quote\"\nA,1").is_ok());
    }
}
