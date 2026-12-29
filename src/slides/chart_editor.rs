use super::SlidesView;
use crate::{fd,fluent};
use gpui::*;
use gpui::prelude::FluentBuilder;
use pureoffice_opc::{Family,chart::{Chart,ChartKind,SeriesPlot}};
use pureoffice_slides::{Kind,Shape};

pub(super) struct Dialog {
    target:(usize,Vec<usize>,u32),
    base:Chart,
    draft:Chart,
    protected_names:bool,
    pub(super) error:Option<String>,
}

fn shape_at_path_mut<'a>(shapes:&'a mut [Shape],path:&[usize])->Option<&'a mut Shape>{
    let (&last,parents)=path.split_last()?;let mut list=shapes;for index in parents{list=&mut list.get_mut(*index)?.children;}list.get_mut(last)
}

pub(super) fn has_referenced_series_names(presentation:&pureoffice_slides::Presentation,part:&str)->bool{
    let Some(source)=presentation.pkg.text(part)else{return false};
    if pureoffice_opc::chart::supported_chart(&source).is_none_or(|chart|chart.kind!=ChartKind::Combo){return false;}
    let Some(root)=pureoffice_opc::xml::parse(&source)else{return false};let Some(plot)=root.find("plotArea")else{return false};
    plot.children.iter().filter(|node|node.name.ends_with("Chart")).flat_map(|group|group.children.iter().filter(|node|node.name=="ser"))
        .any(|series|series.child("tx").is_some_and(|tx|tx.find("strRef").is_some()))
}

fn kind_label(kind:ChartKind)->(&'static str,&'static str){match kind{ChartKind::Column=>("柱形","Column"),ChartKind::Bar=>("条形","Bar"),ChartKind::Line=>("折线","Line"),ChartKind::Pie=>("饼图","Pie"),ChartKind::Combo=>("组合图","Combo"),other=>other.label()}}

impl SlidesView {
    pub fn edit_chart_series(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.chart_editor.is_some()||self.gradient_dialog.is_some()||self.shadow_dialog.is_some()||self.smartart_editor.is_some(){return;}
        self.end_edit(window,cx);if self.editing{return;}
        let Some(index)=self.selected else{return};
        let Some(shape)=self.active_shape(index).filter(|shape|shape.kind==Kind::Chart) else{return};
        let shape_id=shape.id;let Some(base)=shape.chart.clone() else{return};let chart_part=shape.chart_part.clone();
        let protected_names=chart_part.as_deref().is_some_and(|part|has_referenced_series_names(&self.pres,part));
        self.ribbon.open_group=None;
        self.chart_editor=Some(Dialog{target:(self.current,self.group_stack.clone(),shape_id),draft:base.clone(),base,protected_names,error:None});
        window.focus(&self.focus);cx.notify();
    }

    pub(super) fn close_chart_editor(&mut self,window:&mut Window,cx:&mut Context<Self>){self.chart_editor=None;window.focus(&self.focus);cx.notify();}

    pub(super) fn chart_editor_pending(&mut self,cx:&mut Context<Self>)->bool{
        if let Some(dialog)=&mut self.chart_editor{dialog.error=Some(crate::settings::tr("请先应用或取消系列设置","Apply or cancel the series settings first").into());cx.notify();true}else{false}
    }

    fn chart_editor_change_kind(&mut self,kind:ChartKind,cx:&mut Context<Self>){
        let Some(dialog)=&mut self.chart_editor else{return};let mut candidate=dialog.draft.clone();
        match candidate.set_kind(kind){Ok(())=>{dialog.draft=candidate;dialog.error=None;},Err(error)=>dialog.error=Some(crate::charts::refusal(error))}cx.notify();
    }

    fn chart_editor_set_plot(&mut self,index:usize,plot:SeriesPlot,cx:&mut Context<Self>){
        let Some(dialog)=&mut self.chart_editor else{return};if dialog.draft.kind!=ChartKind::Combo{return;}
        let Some(series)=dialog.draft.series.get_mut(index)else{return};series.plot=Some(plot);dialog.error=None;cx.notify();
    }

    pub(super) fn apply_chart_editor(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let Some(dialog)=&self.chart_editor else{return};let (target,base,draft)=(dialog.target.clone(),dialog.base.clone(),dialog.draft.clone());
        let target_matches=target.0==self.current&&target.1==self.group_stack&&self.selected.and_then(|index|self.active_shape(index)).is_some_and(|shape|shape.id==target.2&&shape.kind==Kind::Chart);
        if !target_matches{if let Some(dialog)=&mut self.chart_editor{dialog.error=Some(crate::settings::tr("图表目标已改变，请取消后重新打开","The chart target changed; cancel and reopen the editor").into());}cx.notify();return;}
        if let Err(error)=draft.validate(){if let Some(dialog)=&mut self.chart_editor{dialog.error=Some(crate::charts::refusal(error));}cx.notify();return;}
        let Some(shape_index)=self.selected else{return};let path=target.1.iter().copied().chain(std::iter::once(shape_index)).collect::<Vec<_>>();
        let mut candidate=self.pres.clone();let Some(slide)=candidate.slides.get_mut(target.0)else{return};
        let Some(shape)=shape_at_path_mut(&mut slide.shapes,&path)else{return};
        if shape.id!=target.2||shape.chart.as_ref()!=Some(&base){if let Some(dialog)=&mut self.chart_editor{dialog.error=Some(crate::settings::tr("图表模型已改变，请取消后重新打开","The chart model changed; cancel and reopen the editor").into());}cx.notify();return;}
        shape.chart=Some(draft.clone());shape.refresh_chart_axes(&candidate.pkg);let axes=shape.chart_has_explicit_axes;shape.dirty=true;slide.dirty=true;
        if let Err(error)=candidate.save(){if let Some(dialog)=&mut self.chart_editor{dialog.error=Some(error);}cx.notify();return;}
        if draft==base{self.close_chart_editor(window,cx);return;}
        self.checkpoint();let Some(slide)=self.pres.slides.get_mut(target.0)else{return};let Some(shape)=shape_at_path_mut(&mut slide.shapes,&path)else{return};
        shape.chart=Some(draft);shape.chart_has_explicit_axes=axes;shape.dirty=true;slide.dirty=true;self.close_chart_editor(window,cx);self.changed(cx);
    }

    pub(super) fn chart_editor_escape(&mut self,window:&mut Window,cx:&mut Context<Self>){self.close_chart_editor(window,cx);}

    pub(super) fn chart_editor_el(&self,window:&Window,cx:&mut Context<Self>)->AnyElement{
        let Some(dialog)=&self.chart_editor else{return div().into_any_element()};let tr=crate::settings::tr;const F:Family=Family::Slides;
        let viewport=window.viewport_size();let width=(f32::from(viewport.width)-32.).clamp(0.,480.);
        let title=tr("图表系列设置","Chart series settings");
        let mut kinds=fd::segments();
        for kind in ChartKind::ALL{let id=format!("{kind:?}").to_lowercase();
            let (zh,en)=kind_label(kind);let selector=format!("slides-chart-kind-{id}");let mut button=fd::segment(SharedString::from(selector.clone()),tr(zh,en),dialog.draft.kind==kind,F).debug_selector(move||selector.clone());
            button=button.on_click(cx.listener(move|view,_,_,cx|view.chart_editor_change_kind(kind,cx)));kinds=kinds.child(button);
        }
        let warning=if dialog.protected_names{tr("此组合图含引用的系列名称；可以编辑类别和数值，但不能更改系列名称、数量或图表类型。","This Combo chart has referenced series names. You may edit categories and values, but cannot change series names, series count, or chart type.")}else{tr("未建模的图表格式可能会在应用时规范化。","Unmodeled chart formatting may be normalized when applied.")};
        let mut body=div().flex().flex_col().gap(px(12.)).child(div().debug_selector(||"slides-chart-editor-warning".to_string()).text_size(px(12.)).text_color(fluent::text_secondary()).child(warning)).child(div().flex().flex_wrap().gap(px(6.)).child(kinds));
        for (index,series) in dialog.draft.series.iter().enumerate(){
            let mut plots=fd::segments();
            for (id,plot,label) in [("column",SeriesPlot::Column,("柱形","Column")),("line",SeriesPlot::Line,("折线","Line"))]{
                let selector=format!("slides-chart-series-{index}-{id}");let mut button=fd::segment(SharedString::from(selector.clone()),tr(label.0,label.1),series.plot==Some(plot),F).debug_selector(move||selector.clone()).when(dialog.draft.kind!=ChartKind::Combo,|button|button.opacity(0.45));
                if dialog.draft.kind==ChartKind::Combo{button=button.on_click(cx.listener(move|view,_,_,cx|view.chart_editor_set_plot(index,plot,cx)));}plots=plots.child(button);
            }
            body=body.child(div().id(("slides-chart-series-card",index)).flex().flex_col().gap(px(8.)).border_1().border_color(fluent::divider()).rounded(px(8.)).p(px(10.)).flex_none().debug_selector(move||format!("slides-chart-series-card-{index}")).child(div().text_size(px(13.)).child(if series.name.is_empty(){tr("（未命名系列）","(Unnamed series)").to_string()}else{series.name.clone()})).child(div().flex().flex_wrap().gap(px(6.)).child(plots)));
        }
        if dialog.draft.series.is_empty(){body=body.child(div().text_size(px(13.)).child(tr("没有可编辑的系列。","There are no editable series.")));}
        if let Some(error)=&dialog.error{body=body.child(fd::error(fd::bi(error)));}
        let card=fd::card("slides-chart-editor-card").debug_selector(||"slides-chart-editor-card".to_string()).w(px(width)).max_h_full().flex().flex_col().occlude()
            .child(fd::header(title,cx.listener(|view,_,window,cx|view.close_chart_editor(window,cx))).debug_selector(||"slides-chart-editor-header".to_string()))
            .child(div().id("slides-chart-editor-body").debug_selector(||"slides-chart-editor-body".to_string()).flex_1().min_h_0().overflow_y_scroll().child(body.flex_none()))
            .child(fd::footer().debug_selector(||"slides-chart-editor-footer".to_string()).child(fd::secondary("slides-chart-editor-cancel",tr("取消","Cancel")).debug_selector(||"slides-chart-editor-cancel".to_string()).on_click(cx.listener(|view,_,window,cx|view.close_chart_editor(window,cx))))
                .child(fd::primary("slides-chart-editor-apply",tr("应用","Apply"),F).debug_selector(||"slides-chart-editor-apply".to_string()).on_click(cx.listener(|view,_,window,cx|view.apply_chart_editor(window,cx)))));
        div().id("slides-chart-editor-overlay").debug_selector(||"slides-chart-editor-overlay".to_string()).absolute().inset_0().flex().items_center().justify_center().p(px(10.)).bg(fluent::surface().opacity(0.5))
            .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).occlude().child(div().absolute().inset_0().on_scroll_wheel(|_,_,cx|cx.stop_propagation()).occlude()).child(card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::SlidesView;
    use crate::office::DocView;
    use gpui::{Bounds,Entity,Modifiers,Pixels,Point,TestAppContext,VisualTestContext,point,px,size};
    use gpui::{AppContext,Context,IntoElement,Render,Window,div};
    use gpui::prelude::*;
    use pureoffice_opc::chart::{Chart,ChartKind,Series,SeriesPlot};

    fn combo_chart(count:usize)->Chart{
        let series=(0..count).map(|index|Series{name:format!("Series {index}"),values:vec![Some(index as f64+1.),None,Some(index as f64+3.)],category_formula:None,value_formula:None,plot:Some(if index+1==count{SeriesPlot::Line}else{SeriesPlot::Column}),x:None}).collect();
        Chart{title:"Series editor".into(),kind:ChartKind::Combo,categories:vec!["A".into(),"B".into(),"C".into()],series,colors:vec![]}
    }
    fn referenced_name_presentation()->(pureoffice_slides::Presentation,u32,String){
        let mut chart=combo_chart(3);chart.series[0].name="Sales".into();chart.series[1].name="Margin".into();chart.series[1].plot=Some(SeriesPlot::Line);chart.series[2].name="Cost".into();chart.series[2].plot=Some(SeriesPlot::Column);
        for (index,series) in chart.series.iter_mut().enumerate(){let column=['B','C','D'][index];series.category_formula=Some("Data!$A$2:$A$4".into());series.value_formula=Some(format!("Data!${column}$2:${column}$4"));}
        let mut presentation=pureoffice_slides::Presentation::new();let id=presentation.add_chart(0,chart).unwrap();
        let mut package=pureoffice_opc::Package::read(&presentation.save().unwrap()).unwrap();let part=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.clone().unwrap();
        let mut xml=package.text(&part).unwrap();let root=pureoffice_opc::xml::parse(&xml).unwrap();let series=root.find("barChart").unwrap().children.iter().find(|node|node.name=="ser").unwrap();let tx=series.child("tx").unwrap();
        xml.replace_range(tx.span.0..tx.span.1,"<c:tx><c:strRef><c:f>Data!$B$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>Sales</c:v></c:pt></c:strCache></c:strRef></c:tx>");
        xml=xml.replace("<c:idx val=\"0\"/><c:order val=\"0\"/>","<c:idx val=\"17\"/><c:order val=\"2\"/>")
            .replace("<c:idx val=\"2\"/><c:order val=\"2\"/>","<c:idx val=\"88\"/><c:order val=\"6\"/>")
            .replace("<c:idx val=\"1\"/><c:order val=\"1\"/>","<c:idx val=\"5\"/><c:order val=\"4\"/>");
        package.put(&part,xml,Some("application/vnd.openxmlformats-officedocument.drawingml.chart+xml"));
        (pureoffice_slides::Presentation::open(&package.write()).unwrap(),id,part)
    }
    fn draw(cx:&mut VisualTestContext){cx.update(|window,app|window.draw(app).clear());}
    fn scroll_at(cx:&mut VisualTestContext,position:Point<Pixels>,delta:f32){cx.simulate_event(gpui::ScrollWheelEvent{position,delta:gpui::ScrollDelta::Pixels(point(px(0.),px(delta))),..Default::default()});draw(cx);}
    fn inside(bounds:Bounds<Pixels>,clip:Bounds<Pixels>)->bool{bounds.left()>=clip.left()&&bounds.right()<=clip.right()&&bounds.top()>=clip.top()&&bounds.bottom()<=clip.bottom()}
    fn scroll_body(cx:&mut VisualTestContext,delta:f32){let body=cx.debug_bounds("slides-chart-editor-body").expect("chart editor body");scroll_at(cx,body.center(),delta);}
    fn scroll_to_control(cx:&mut VisualTestContext,selector:&'static str)->Bounds<Pixels>{for _ in 0..24{draw(cx);let body=cx.debug_bounds("slides-chart-editor-body").unwrap();let control=cx.debug_bounds(selector).unwrap();if inside(control,body){return control;}scroll_body(cx,if control.bottom()>body.bottom(){-160.}else{160.});}panic!("{selector} could not be scrolled into the chart editor body: body={:?}, control={:?}",cx.debug_bounds("slides-chart-editor-body"),cx.debug_bounds(selector))}
    fn click_control(cx:&mut VisualTestContext,selector:&'static str){let control=scroll_to_control(cx,selector);let body=cx.debug_bounds("slides-chart-editor-body").unwrap();assert!(inside(control,body),"clicks must be clipped to the visible editor body");cx.simulate_click(control.center(),Modifiers::default());draw(cx);}
    fn select_chart(view:&Entity<SlidesView>,cx:&mut VisualTestContext,id:u32){view.update(cx,|view,_|{view.current=0;view.group_stack.clear();view.selected=Some(view.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());});}
    fn open_editor(view:&Entity<SlidesView>,cx:&mut VisualTestContext,id:u32){select_chart(view,cx,id);cx.update(|window,app|view.update(app,|view,cx|view.edit_chart_series(window,cx)));draw(cx);}

    struct RibbonHost { slides:Entity<SlidesView> }

    impl Render for RibbonHost {
        fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
            let ribbon=self.slides.update(cx,|view,cx|view.ribbon(window,cx).expect("Slides ribbon"));let slides=self.slides.clone();
            div().id("chart-editor-test-root").size_full().flex().flex_col()
                .child(div().h(px(64.)).flex_none())
                .child(ribbon)
                .child(div().id("chart-editor-test-content").debug_selector(||"chart-editor-test-content".to_string()).flex_1().min_h_0().child(slides))
                .child(div().h(px(24.)).flex_none())
        }
    }

    #[gpui::test]
    fn chart_series_editor_real_clicks_scroll_clamps_and_modal_isolation(cx:&mut TestAppContext){
        cx.update(crate::input::bind_keys);
        let mut presentation=pureoffice_slides::Presentation::new();let shape_id=presentation.add_chart(0,combo_chart(24)).unwrap();
        let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Series editor test".into(),window,cx));
        view.update(cx,|view,cx|{while view.pres.slides.len()<20{view.new_slide(cx);}view.current=0;view.selected=Some(view.pres.slides[0].shapes.iter().position(|shape|shape.id==shape_id).unwrap());view.dirty=false;view.undo.clear();view.redo.clear();});
        let original=view.update(cx,|view,_|view.pres.slides[0].shapes.iter().find(|shape|shape.id==shape_id).unwrap().chart.clone().unwrap());
        for (width,height) in [(480.,480.),(1500.,1000.)]{
            cx.simulate_resize(size(px(width),px(height)));open_editor(&view,cx,shape_id);
            let card=cx.debug_bounds("slides-chart-editor-card").unwrap();let header=cx.debug_bounds("slides-chart-editor-header").unwrap();let footer=cx.debug_bounds("slides-chart-editor-footer").unwrap();let body=cx.debug_bounds("slides-chart-editor-body").unwrap();let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();
            assert!(card.size.width<=px(width-32.)&&card.size.width<=px(480.)&&card.top()>=px(0.)&&card.bottom()<=px(height),"the editor card is clamped to the viewport");assert!(header.top()>=px(0.)&&footer.bottom()<=px(height)&&apply.bottom()<=px(height),"header and footer remain reachable");assert!(body.size.height>px(0.));
            click_control(cx,"slides-chart-series-0-line");assert_eq!(view.update(cx,|view,_|view.chart_editor.as_ref().unwrap().draft.series[0].plot),Some(SeriesPlot::Line));
            let first=cx.debug_bounds("slides-chart-series-0-column").unwrap();
            scroll_body(cx,-1200.);assert_ne!(cx.debug_bounds("slides-chart-series-0-column").unwrap(),first,"wheel over the body scrolls its series list at {width}x{height}; body={body:?}, card={card:?}, last={:?}",cx.debug_bounds("slides-chart-series-23-column"));assert_eq!(cx.debug_bounds("slides-chart-editor-header").unwrap(),header);assert_eq!(cx.debug_bounds("slides-chart-editor-footer").unwrap(),footer);for _ in 0..8{scroll_body(cx,-1200.);}let bottom=cx.debug_bounds("slides-chart-series-0-column").unwrap();scroll_body(cx,-1200.);assert_eq!(cx.debug_bounds("slides-chart-series-0-column").unwrap(),bottom,"the bottom scroll position is clamped");
            click_control(cx,"slides-chart-series-23-column");click_control(cx,"slides-chart-series-23-line");for _ in 0..8{scroll_body(cx,1200.);}assert_eq!(cx.debug_bounds("slides-chart-series-0-column").unwrap(),first,"body wheel returns to its top position");scroll_body(cx,1200.);assert_eq!(cx.debug_bounds("slides-chart-series-0-column").unwrap(),first,"the top scroll position is clamped");
            let first_again=cx.debug_bounds("slides-chart-series-0-column").unwrap();let header_point=header.center();let footer_point=footer.center();scroll_at(cx,header_point,-240.);scroll_at(cx,footer_point,-240.);scroll_at(cx,point(px(5.),px(5.)),-240.);assert_eq!(cx.debug_bounds("slides-chart-series-0-column").unwrap(),first_again,"header, footer, and scrim wheel events do not reach the body");
            let rail_before=view.update(cx,|view,_|view.rail_scroll.offset());assert!(view.update(cx,|view,_|view.rail_scroll.max_offset().height>px(0.)),"the rail could scroll");let rail_point=if width>1000.{point(px(80.),px(height/2.))}else{point(px(5.),px(height/2.))};scroll_at(cx,rail_point,-900.);assert_eq!(view.update(cx,|view,_|view.rail_scroll.offset()),rail_before,"wheel events do not scroll the background slide rail");
            let selected=view.update(cx,|view,_|view.selected);let current=view.update(cx,|view,_|view.current);let slide=cx.debug_bounds("slide-thumb-0").unwrap();cx.simulate_click(slide.center(),Modifiers::default());cx.simulate_keystrokes("cmd-z");cx.simulate_keystrokes("delete");draw(cx);
            cx.update(|window,app|view.update(app,|view,cx|{assert_eq!(view.selected,selected);assert_eq!(view.current,current);assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==shape_id).unwrap().chart.as_ref(),Some(&original));assert!(view.undo.is_empty());assert!(view.modal_open(cx));view.run_command("sl-new",window,cx);assert_eq!(view.pres.slides.len(),20);view.save(false,window,cx);assert!(view.pending_editor_close(window,cx));assert!(view.chart_editor.is_some());}));
            let cancel=cx.debug_bounds("slides-chart-editor-cancel").unwrap();cx.simulate_click(cancel.center(),Modifiers::default());draw(cx);
            assert!(view.update(cx,|view,_|view.chart_editor.is_none()));
        }
    }

    #[gpui::test]
    fn series_settings_kind_change_shows_the_axes_it_saves(cx:&mut TestAppContext){
        cx.update(crate::input::bind_keys);
        let presentation=pureoffice_slides::Presentation::open(include_bytes!("../../crates/slides/tests/fixtures/libreoffice-title-only-chart.pptx")).unwrap();
        let id=presentation.slides[0].shapes.iter().find(|shape|shape.chart.is_some()).unwrap().id;
        let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Series settings axes".into(),window,cx));
        cx.simulate_resize(size(px(1200.),px(900.)));draw(cx);open_editor(&view,cx,id);
        click_control(cx,"slides-chart-kind-bar");let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);
        view.update(cx,|view,_|{
            assert!(view.chart_editor.is_none());let shape=view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.chart.as_ref().unwrap().kind,ChartKind::Bar);
            assert!(shape.chart_has_explicit_axes,"the regenerated part has axes, so the canvas and PDF draw them");
            let reopened=pureoffice_slides::Presentation::open(&view.pres.clone().save().unwrap()).unwrap();assert!(reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_has_explicit_axes);
        });
    }

    #[gpui::test]
    fn chart_series_editor_fits_available_content_and_closes_folded_ribbon(cx:&mut TestAppContext){
        cx.update(crate::input::bind_keys);let mut presentation=pureoffice_slides::Presentation::new();let id=presentation.add_chart(0,combo_chart(24)).unwrap();
        let(host,cx)=cx.add_window_view(move|window,cx|{
            let slides=cx.new(|cx|SlidesView::build(presentation,None,"Series editor host layout".into(),window,cx));
            slides.update(cx,|view,_|{view.ribbon.tab=crate::slides::ribbon::ribbon().tabs.iter().position(|t|t.id=="sl-format").unwrap();view.selected=Some(view.pres.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap());view.dirty=false;view.undo.clear();view.redo.clear();});
            RibbonHost{slides}
        });
        let slides=host.update(cx,|host,_|host.slides.clone());
        cx.simulate_resize(size(px(480.),px(480.)));draw(cx);slides.update(cx,|view,_|view.ribbon.open_group=Some(0));draw(cx);
        assert_eq!(slides.update(cx,|view,_|view.ribbon.open_group),Some(0));let settings=cx.debug_bounds("sl-chart-series-settings").expect("series settings command is visible");cx.simulate_click(settings.center(),Modifiers::default());draw(cx);
        assert_eq!(slides.update(cx,|view,_|(view.chart_editor.is_some(),view.ribbon.open_group)),(true,None),"series settings opens the editor and dismisses the folded-group popover");
        let content=cx.debug_bounds("chart-editor-test-content").unwrap();let overlay=cx.debug_bounds("slides-chart-editor-overlay").unwrap();let card=cx.debug_bounds("slides-chart-editor-card").unwrap();let header=cx.debug_bounds("slides-chart-editor-header").unwrap();let body=cx.debug_bounds("slides-chart-editor-body").unwrap();let footer=cx.debug_bounds("slides-chart-editor-footer").unwrap();let cancel=cx.debug_bounds("slides-chart-editor-cancel").unwrap();let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();
        assert!(inside(overlay,content)&&inside(card,overlay),"dialog is bounded by the available content area: content={content:?}, overlay={overlay:?}, card={card:?}");
        let warning=cx.debug_bounds("slides-chart-editor-warning").unwrap();assert!(inside(header,card)&&inside(body,card)&&inside(warning,body)&&inside(footer,card)&&inside(cancel,footer)&&inside(apply,footer)&&body.size.height>px(0.),"header, warning, scrolling body, and both footer actions stay reachable");
        let initial=cx.debug_bounds("slides-chart-series-0-column").unwrap();scroll_body(cx,-1200.);assert_ne!(cx.debug_bounds("slides-chart-series-0-column").unwrap(),initial,"series list scrolls within the constrained body");assert_eq!(cx.debug_bounds("slides-chart-editor-footer").unwrap(),footer,"footer remains fixed while the body scrolls");
        cx.simulate_click(cancel.center(),Modifiers::default());draw(cx);slides.update(cx,|view,_|{assert!(view.chart_editor.is_none());assert!(view.undo.is_empty());assert!(!view.dirty);});

        cx.simulate_resize(size(px(1200.),px(900.)));draw(cx);open_editor(&slides,cx,id);
        let content=cx.debug_bounds("chart-editor-test-content").unwrap();let overlay=cx.debug_bounds("slides-chart-editor-overlay").unwrap();let card=cx.debug_bounds("slides-chart-editor-card").unwrap();let footer=cx.debug_bounds("slides-chart-editor-footer").unwrap();let cancel=cx.debug_bounds("slides-chart-editor-cancel").unwrap();let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();
        assert!(inside(overlay,content)&&inside(card,overlay)&&inside(cancel,footer)&&inside(apply,footer),"wide layout also keeps both footer actions inside the available area");
        cx.simulate_click(apply.center(),Modifiers::default());draw(cx);slides.update(cx,|view,_|{assert!(view.chart_editor.is_none());assert!(view.undo.is_empty(),"no-op Apply does not add history");assert!(!view.dirty);});
        open_editor(&slides,cx,id);click_control(cx,"slides-chart-series-0-line");let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);
        slides.update(cx,|view,_|{assert!(view.chart_editor.is_none());assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().series[0].plot,Some(SeriesPlot::Line));assert_eq!(view.undo.len(),1);assert!(view.dirty);});
    }

    #[gpui::test]
    fn chart_series_editor_noop_invalid_apply_cancel_escape_and_history(cx:&mut TestAppContext){
        cx.update(crate::input::bind_keys);let mut presentation=pureoffice_slides::Presentation::new();let id=presentation.add_chart(0,combo_chart(3)).unwrap();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Series editor apply test".into(),window,cx));cx.simulate_resize(size(px(900.),px(700.)));let base=view.update(cx,|view,_|view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.clone().unwrap());
        open_editor(&view,cx,id);let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);view.update(cx,|view,_|{assert!(view.chart_editor.is_none());assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&base));assert!(view.undo.is_empty());assert!(!view.dirty);});
        open_editor(&view,cx,id);click_control(cx,"slides-chart-series-0-line");let cancel=cx.debug_bounds("slides-chart-editor-cancel").unwrap();cx.simulate_click(cancel.center(),Modifiers::default());draw(cx);view.update(cx,|view,_|{assert!(view.chart_editor.is_none());assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&base));assert!(view.undo.is_empty());assert!(!view.dirty);});
        open_editor(&view,cx,id);click_control(cx,"slides-chart-series-0-line");cx.simulate_keystrokes("escape");draw(cx);view.update(cx,|view,_|{assert!(view.chart_editor.is_none());assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&base));assert!(view.undo.is_empty());});
        open_editor(&view,cx,id);click_control(cx,"slides-chart-series-2-column");let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);view.update(cx,|view,_|{let dialog=view.chart_editor.as_ref().expect("invalid Apply leaves the draft open");assert!(dialog.error.is_some());assert!(dialog.draft.series.iter().all(|series|series.plot==Some(SeriesPlot::Column)));assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&base));assert!(view.undo.is_empty());});
        click_control(cx,"slides-chart-series-2-line");click_control(cx,"slides-chart-series-0-line");let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);let updated=view.update(cx,|view,_|{assert!(view.chart_editor.is_none());assert_eq!(view.undo.len(),1);assert!(view.dirty);view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.clone().unwrap()});assert_ne!(updated,base);
        cx.simulate_keystrokes("cmd-z");draw(cx);view.update(cx,|view,_|{assert_eq!(view.redo.len(),1);assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&base));});cx.simulate_keystrokes("cmd-shift-z");draw(cx);view.update(cx,|view,_|assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&updated)));
    }

    #[gpui::test]
    fn chart_series_editor_preserves_referenced_names_and_rejects_kind_change(cx:&mut TestAppContext){
        cx.update(crate::input::bind_keys);let(presentation,id,part)=referenced_name_presentation();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Referenced series names".into(),window,cx));cx.simulate_resize(size(px(900.),px(700.)));
        open_editor(&view,cx,id);view.update(cx,|view,_|{assert!(view.chart_editor.as_ref().unwrap().protected_names);let hint=view.diagram_hint();assert!(hint.contains("series names"));});
        click_control(cx,"slides-chart-series-2-line");let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);
        let changed=view.update(cx,|view,_|{let chart=view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(chart.series[2].plot,Some(SeriesPlot::Line));assert_eq!(view.undo.len(),1);assert!(view.dirty);chart.clone()});
        let mut saved=view.update(cx,|view,_|view.pres.clone());let bytes=saved.save().unwrap();let reopened=pureoffice_slides::Presentation::open(&bytes).unwrap();let xml=reopened.pkg.text(&part).unwrap();assert!(xml.contains("Data!$B$1"));assert!(xml.contains("<c:v>Sales</c:v>"));assert_eq!(pureoffice_opc::chart::supported_chart(&xml).unwrap().series[2].plot,Some(SeriesPlot::Line));

        let package_before=view.update(cx,|view,_|view.pres.pkg.write());let flags_before=view.update(cx,|view,_|(view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty,view.undo.len()));
        open_editor(&view,cx,id);click_control(cx,"slides-chart-kind-column");let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);
        view.update(cx,|view,_|{let dialog=view.chart_editor.as_ref().expect("rejected kind change leaves the editor open");assert!(dialog.protected_names);assert!(dialog.error.as_ref().is_some_and(|error|error.contains("Referenced series names")));assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&changed));assert_eq!(view.pres.pkg.write(),package_before);assert_eq!((view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty,view.undo.len()),flags_before);});
        let cancel=cx.debug_bounds("slides-chart-editor-cancel").unwrap();cx.simulate_click(cancel.center(),Modifiers::default());draw(cx);
    }

    #[gpui::test]
    fn chart_series_editor_rejects_foreign_type_change_before_document_mutation(cx:&mut TestAppContext){
        cx.update(crate::input::bind_keys);let bytes=include_bytes!("../../crates/slides/tests/fixtures/libreoffice-four-series-combo.pptx");
        let presentation=pureoffice_slides::Presentation::open(bytes).unwrap();let id=presentation.slides[0].shapes.iter().find(|shape|shape.kind==pureoffice_slides::Kind::Chart).unwrap().id;
        let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Foreign combo type preflight".into(),window,cx));cx.simulate_resize(size(px(900.),px(700.)));
        view.update(cx,|view,_|{view.dirty=false;view.undo.clear();view.redo.clear();for slide in &mut view.pres.slides{slide.dirty=false;for shape in &mut slide.shapes{shape.dirty=false;}}});
        let(base,package_before,state_before)=view.update(cx,|view,_|{
            let chart=view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.clone().unwrap();
            let package=view.pres.pkg.write();
            let state=(view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty,view.undo.len(),view.redo.len());
            (chart,package,state)
        });
        open_editor(&view,cx,id);click_control(cx,"slides-chart-kind-column");let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);
        view.update(cx,|view,_|{
            let dialog=view.chart_editor.as_ref().expect("rejected type change leaves the editor open");
            assert_eq!(dialog.draft.kind,ChartKind::Column);
            assert_eq!(dialog.error.as_deref(),Some("外来图表结构或图型修改无法安全保留原始样式 / This imported chart edit would change its series structure or plot assignment and cannot safely preserve the original styles"));
            assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&base));
            assert_eq!(view.pres.pkg.write(),package_before);
            assert_eq!((view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty,view.undo.len(),view.redo.len()),state_before);
        });
        let cancel=cx.debug_bounds("slides-chart-editor-cancel").unwrap();cx.simulate_click(cancel.center(),Modifiers::default());draw(cx);
    }

    #[gpui::test]
    fn chart_series_editor_rejects_stale_target_and_base(cx:&mut TestAppContext){
        cx.update(crate::input::bind_keys);let mut presentation=pureoffice_slides::Presentation::new();let id=presentation.add_chart(0,combo_chart(3)).unwrap();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Series editor stale test".into(),window,cx));cx.simulate_resize(size(px(900.),px(700.)));
        open_editor(&view,cx,id);view.update(cx,|view,_|{let chart=view.pres.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap().chart.as_mut().unwrap();chart.title="Changed behind draft".into();});let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);view.update(cx,|view,_|{assert!(view.chart_editor.as_ref().unwrap().error.as_deref().is_some_and(|error|error.contains("model changed")));assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().title,"Changed behind draft");assert!(view.undo.is_empty());});
        let cancel=cx.debug_bounds("slides-chart-editor-cancel").unwrap();cx.simulate_click(cancel.center(),Modifiers::default());draw(cx);open_editor(&view,cx,id);view.update(cx,|view,_|view.selected=None);let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);view.update(cx,|view,_|{assert!(view.chart_editor.as_ref().unwrap().error.as_deref().is_some_and(|error|error.contains("target changed")));assert!(view.undo.is_empty());});
    }

    #[gpui::test]
    fn chart_series_entry_finishes_csv_edit_or_keeps_invalid_csv_open(cx:&mut TestAppContext){
        cx.update(crate::input::bind_keys);let mut presentation=pureoffice_slides::Presentation::new();let id=presentation.add_chart(0,combo_chart(3)).unwrap();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Series editor CSV entry test".into(),window,cx));cx.simulate_resize(size(px(900.),px(700.)));
        select_chart(&view,cx,id);cx.update(|window,app|view.update(app,|view,cx|view.edit_diagram(window,cx)));view.update(cx,|view,cx|view.field.update(cx,|field,cx|field.set_text("Updated,Sales,Margin,Cost\nA,11,2,3\nB,21,3,4\nC,16,4,5",cx)));cx.update(|window,app|view.update(app,|view,cx|view.edit_chart_series(window,cx)));draw(cx);
        view.update(cx,|view,_|{assert!(!view.editing);assert!(view.chart_editor.is_some());assert_eq!(view.undo.len(),1);assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().series[0].values,vec![Some(11.),Some(21.),Some(16.)]);});let cancel=cx.debug_bounds("slides-chart-editor-cancel").unwrap();cx.simulate_click(cancel.center(),Modifiers::default());draw(cx);
        select_chart(&view,cx,id);cx.update(|window,app|view.update(app,|view,cx|view.edit_diagram(window,cx)));view.update(cx,|view,cx|view.field.update(cx,|field,cx|field.set_text("Broken,\"Open\nA,1,2\nB,3,4",cx)));cx.update(|window,app|view.update(app,|view,cx|view.edit_chart_series(window,cx)));draw(cx);
        view.update(cx,|view,_|{assert!(view.editing);assert!(view.chart_editor.is_none());assert!(view.note.is_some());assert_eq!(view.undo.len(),1);});
    }

    #[gpui::test]
    fn chart_series_entry_preserves_foreign_combo_sources_through_edit_and_escape(cx:&mut TestAppContext){
        cx.update(crate::input::bind_keys);let bytes=include_bytes!("../../crates/slides/tests/fixtures/libreoffice-four-series-combo.pptx");
        let presentation=pureoffice_slides::Presentation::open(bytes).unwrap();let shape=presentation.slides[0].shapes.iter().find(|shape|shape.kind==pureoffice_slides::Kind::Chart).unwrap();let id=shape.id;let part=shape.chart_part.clone().unwrap();let original=shape.chart.clone().unwrap();let source_xml=presentation.pkg.text(&part).unwrap();
        assert!(pureoffice_opc::chart::has_opaque_combo_styles(&source_xml));
        let formulas=|xml:&str|xml.split("<c:f>").skip(1).filter_map(|field|field.split_once("</c:f>").map(|(formula,_)|formula.to_string())).collect::<Vec<_>>();
        let style_tags=|xml:&str|xml.split('<').filter_map(|field|field.split('>').next()).filter(|tag|tag.starts_with("c:marker")||tag.starts_with("c:smooth")||tag.starts_with("a:ln")).map(str::to_string).collect::<Vec<_>>();
        assert!(!formulas(&source_xml).is_empty());assert!(!style_tags(&source_xml).is_empty());
        let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Foreign combo CSV edit".into(),window,cx));cx.simulate_resize(size(px(900.),px(700.)));
        view.update(cx,|view,_|{view.dirty=false;view.undo.clear();view.redo.clear();for slide in &mut view.pres.slides{slide.dirty=false;for shape in &mut slide.shapes{shape.dirty=false;}}});
        let package_before=view.update(cx,|view,_|view.pres.pkg.write());let state_before=view.update(cx,|view,_|(view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty,view.undo.len(),view.redo.len()));
        let csv="LO Retest Slides,Sales,Units,Profit,Margin\nJan,250,85,18,15\nFeb,150,92,25,17\nMar,142,88,22,16\nApr,188,108,34,18\nMay,210,119,41,19";
        let renamed=csv.replace("LO Retest Slides,Sales,Units","LO Retest Slides,Sales renamed,Units");let fewer="LO Retest Slides,Sales,Units,Profit\nJan,250,85,18\nFeb,150,92,25\nMar,142,88,22\nApr,188,108,34\nMay,210,119,41";
        select_chart(&view,cx,id);view.update(cx,|view,_|assert!(view.diagram_hint().contains("preserves its source formulas and styles")));cx.update(|window,app|view.update(app,|view,cx|view.edit_diagram(window,cx)));
        for invalid in [renamed.as_str(),fewer,""]{
            view.update(cx,|view,cx|view.field.update(cx,|field,cx|field.set_text(invalid,cx)));
            cx.update(|window,app|view.update(app,|view,cx|view.edit_chart_series(window,cx)));draw(cx);
            view.update(cx,|view,_|{assert!(view.editing);assert!(view.chart_editor.is_none());assert!(view.note.is_some());assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&original));assert_eq!(view.pres.pkg.write(),package_before);assert_eq!((view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty,view.undo.len(),view.redo.len()),state_before);});
        }
        view.update(cx,|view,cx|view.field.update(cx,|field,cx|field.set_text(csv,cx)));
        cx.update(|window,app|view.update(app,|view,cx|view.edit_chart_series(window,cx)));draw(cx);
        let mut expected=original.clone();expected.title="LO Retest Slides".into();expected.series[0].values[0]=Some(250.);
        view.update(cx,|view,_|{assert!(!view.editing);assert!(view.chart_editor.is_some());assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&expected));assert_eq!(view.undo.len(),1);assert!(view.dirty);});
        cx.simulate_keystrokes("escape");draw(cx);view.update(cx,|view,_|{assert!(view.chart_editor.is_none());assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&expected));assert_eq!(view.undo.len(),1);});
        let mut saved=view.update(cx,|view,_|view.pres.clone());let reopened=pureoffice_slides::Presentation::open(&saved.save().unwrap()).unwrap();let reopened_chart=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();let edited_xml=reopened.pkg.text(&part).unwrap();
        assert_eq!(reopened_chart,&expected);assert_eq!(formulas(&edited_xml),formulas(&source_xml));assert_eq!(style_tags(&edited_xml),style_tags(&source_xml));
        let package_before_plot=view.update(cx,|view,_|view.pres.pkg.write());let state_before_plot=view.update(cx,|view,_|(view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty,view.undo.len(),view.redo.len()));
        open_editor(&view,cx,id);click_control(cx,"slides-chart-series-0-line");let apply=cx.debug_bounds("slides-chart-editor-apply").unwrap();cx.simulate_click(apply.center(),Modifiers::default());draw(cx);
        view.update(cx,|view,_|{let dialog=view.chart_editor.as_ref().expect("unsafe plot edit is rejected before document mutation");assert!(dialog.error.as_deref().is_some_and(|error|error.contains("plot assignment")));assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&expected));assert_eq!(view.pres.pkg.write(),package_before_plot);assert_eq!((view.dirty,view.pres.slides[0].dirty,view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty,view.undo.len(),view.redo.len()),state_before_plot);});
        cx.simulate_keystrokes("escape");draw(cx);
    }

    /// Data without its rows is refused in the interface's language, not as a damaged spreadsheet.
    #[gpui::test]
    fn chart_data_without_rows_is_refused_in_words(cx:&mut TestAppContext){
        cx.update(crate::input::bind_keys);let mut presentation=pureoffice_slides::Presentation::new();
        let mut chart=combo_chart(2);chart.kind=ChartKind::Column;for series in &mut chart.series{series.plot=None;}
        let id=presentation.add_chart(0,chart).unwrap();let(view,cx)=cx.add_window_view(move|window,cx|SlidesView::build(presentation,None,"Chart data".into(),window,cx));
        select_chart(&view,cx,id);let before=view.update(cx,|view,_|view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.clone());
        for (text,refusal) in [("Chart,A,B\n","Select headers, categories and numeric series (maximum 10000 cells)"),("Chart,A\nx,none\n","The selected data contains no numeric values")]{
            cx.update(|window,app|view.update(app,|view,cx|{view.begin_edit(window,cx);view.field.update(cx,|field,cx|field.set_text(text,cx));view.end_edit(window,cx);}));
            view.update(cx,|view,_|{
                let note=view.note.clone().unwrap();assert!(note==crate::charts::refusal(refusal)&&note.starts_with(crate::settings::tr("图表数据",""))&&!note.contains("damaged"),"{text:?}: {note}");
                assert!(view.editing);assert_eq!(view.pres.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart,before);
            });
        }
    }
}
