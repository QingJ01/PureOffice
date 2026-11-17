use super::SlidesView;
use gpui::*;
use pureoffice_opc::chart::{Chart,ChartKind,Series};
use pureoffice_slides::{Kind,smartart::{SmartArt,Layout,Style}};
use gpui::prelude::FluentBuilder;
use crate::theme::{Theme,craft,c};

impl SlidesView {
    pub fn insert_chart(&mut self, kind: ChartKind, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window,cx); if self.editing { return; }
        if let Some(chart)=self.shape_mut().and_then(|s|s.chart.as_ref()).cloned() {
            if kind==ChartKind::Pie && (chart.series.len()!=1 || chart.series.iter().flat_map(|s|&s.values).flatten().any(|n|*n<0.)) { self.note=Some("饼图需要一个非负数值系列 / Pie needs one nonnegative series".into()); cx.notify(); return; }
            if chart.kind!=kind { self.checkpoint(); if let Some(s)=self.shape_mut() { if let Some(c)=&mut s.chart { c.kind=kind; } s.dirty=true; } self.changed(cx); }
            return;
        }
        self.checkpoint(); self.group_stack.clear();
        let chart=Chart { title:"季度销售".into(),kind,categories:vec!["第一季度".into(),"第二季度".into(),"第三季度".into()],series:vec![Series { name:"销售额".into(),values:vec![Some(10.),Some(20.),Some(15.)],category_formula:None,value_formula:None }],colors:vec![] };
        let id=self.pres.add_chart(self.current,chart); self.selected=self.pres.slides[self.current].shapes.iter().position(|s|s.id==id); self.changed(cx);
    }
    pub fn cycle_chart_colors(&mut self,window:&mut Window,cx:&mut Context<Self>) {
        self.end_edit(window,cx); if self.editing { return; }
        let Some(chart)=self.shape_mut().and_then(|s|s.chart.as_ref()).cloned() else { return };
        let n=if chart.kind==ChartKind::Pie { chart.categories.len() } else { chart.series.len() };
        let current=crate::charts::PALETTES.iter().position(|p|(0..n).all(|i|chart.colors.get(i).copied().flatten()==Some(p[i%p.len()]))).unwrap_or(0);
        let palette=crate::charts::PALETTES[(current+1)%crate::charts::PALETTES.len()];
        self.checkpoint(); if let Some(s)=self.shape_mut() { if let Some(chart)=&mut s.chart { chart.colors=(0..n).map(|i|Some(palette[i%palette.len()])).collect(); } s.dirty=true; } self.changed(cx);
    }
    pub fn insert_smartart(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        self.end_edit(window,cx); if self.editing { return; }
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
        let chart=s.chart.as_ref()?; let mut head=vec![chart.title.clone()]; head.extend(chart.series.iter().map(|s|s.name.clone()));
        let mut rows=vec![head]; for (i,cat) in chart.categories.iter().enumerate() { let mut row=vec![cat.clone()]; row.extend(chart.series.iter().map(|s|s.values.get(i).and_then(|v|*v).map(|v|v.to_string()).unwrap_or_default())); rows.push(row); }
        String::from_utf8(pureoffice_sheet::csv::write(&rows,&pureoffice_sheet::csv::TextFormat::default_for(false))).ok()
    }
    pub fn finish_diagram(&mut self, text: &str, cx: &mut Context<Self>) -> Option<Result<(),String>> {
        if self.shape_mut().and_then(|s|s.diagram_parts.as_ref()).and_then(|p|p.foreign_text.as_ref()).is_some() {
            let mut next=self.shape_mut()?.clone();
            let changed=match next.set_foreign_smartart_text(text) { Ok(changed)=>changed,Err(e)=>return Some(Err(e)) };
            if changed { self.checkpoint();if let Some(s)=self.shape_mut(){*s=next;}self.changed(cx); }
            return Some(Ok(()));
        }
        let s=self.shape_mut()?;
        if let Some(old)=&s.smart_art {
            let next=match old.with_text(text) { Ok(d)=>d,Err(e)=>return Some(Err(e)) };
            if old!=&next { self.checkpoint(); if let Some(s)=self.shape_mut() { s.smart_art=Some(next); s.dirty=true; } self.changed(cx); }
            return Some(Ok(()));
        }
        let old=s.chart.as_ref()?.clone();
        let (rows,_)=pureoffice_sheet::csv::read(text.as_bytes(),false);
        let mut wb=pureoffice_sheet::Workbook::new("Chart");
        if let Err(e)=wb.fill(0,&rows) { return Some(Err(e.to_string())); }
        let cols=rows.first().map(Vec::len).unwrap_or(0);
        if rows.iter().any(|r|r.len()!=cols) { return Some(Err("每行列数必须一致 / Every row needs the same column count".into())); }
        let next=match wb.chart_from_range(0,(1,1,rows.len() as i32,cols as i32),old.kind) { Ok(mut c)=> { for s in &mut c.series { s.category_formula=None; s.value_formula=None; } c.colors=old.colors.clone(); c },Err(e)=>return Some(Err(e.to_string())) };
        if old!=next { self.checkpoint(); if let Some(s)=self.shape_mut() { s.chart=Some(next); s.dirty=true; } self.changed(cx); }
        Some(Ok(()))
    }
    pub fn edit_diagram(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.begin_edit(window,cx); }
    pub fn diagram_hint(&self) -> &'static str {
        if self.selected.and_then(|i|self.active_shape(i)).and_then(|s|s.diagram_parts.as_ref()).and_then(|p|p.foreign_text.as_ref()).is_some_and(|text|text.editable()) { return "外来图示仅安全编辑文字；结构和布局不可转换 / Foreign diagrams support safe text editing only; structure and layout cannot be converted"; }
        match self.selected.and_then(|i|self.active_shape(i)).map(|s|&s.kind) {
            Some(Kind::Chart)=>"图表数据：首行 标题,系列名；其余行 类别,数值。点击画布保存。",
            Some(Kind::SmartArt)=>"每行一个节点；层级图每层缩进两个空格。特殊标签用双引号，换行/回车写作 \\n / \\r；文字编辑仅改现有节点；请用「节点」和「连接」入口编辑结构。",
            _=>"",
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
