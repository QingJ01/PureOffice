use crate::{Presentation,Shape,Kind};
use pureoffice_opc::{FileKind,compatibility::Report};

impl Presentation {
    pub fn has_macros(&self) -> bool {self.pkg.has_macros()}
    pub fn compatibility_report(&self, kind: FileKind) -> Report {
        let mut r=Report::default();
        for (i,s) in self.slides.iter().enumerate() {
            for warning in &s.animations.warnings {r.add_detail("slides.animations",format!("幻灯片 {} 动画保持只读：{warning}",i+1),format!("Slide {} animations preserved read-only: {warning}",i+1),false);}
            if !s.animations.effects.is_empty() {
                if let Err(e)=s.animations.validate(&s.animations.effects,&s.shapes) {r.add_detail("slides.animations",e.clone(),e,true);}
                if kind==FileKind::Ppt {r.add_detail("slides.animations",format!("幻灯片 {}：对象动画不能写入旧 PPT；请保存为 PPTX",i+1),format!("Slide {}: object animations cannot be written to legacy PPT; save as PPTX",i+1),false);}
            }
        }
        if kind==FileKind::Ppt {
            // 旧 PPT 写出只保留粗体、斜体、下划线、颜色与字号；这些段落／文字格式会丢失。
            fn text_losses(ss:&[Shape],out:&mut Vec<&'static str>) {
                for s in ss {
                    if let Some(t)=&s.text {
                        if t.art.is_some()||t.warp.as_deref().is_some_and(|w|w!="textNoShape") {out.push("艺术字效果 / WordArt effects");}
                        if t.vert!=crate::art::Vert::Horz {out.push("文字方向 / text direction");}
                    }
                    for p in s.text.iter().flat_map(|t|&t.paras) {
                        if p.numbered {out.push("编号 / numbering");}
                        if p.line_spacing.is_some()||p.space_before.is_some()||p.space_after.is_some() {out.push("行距与段间距 / line and paragraph spacing");}
                        if p.indent.is_some()||p.first_line.is_some() {out.push("段落缩进 / paragraph indents");}
                        for r in &p.runs {
                            if r.strike {out.push("删除线 / strikethrough");}
                            if r.baseline!=0 {out.push("上标与下标 / superscript and subscript");}
                            if r.highlight.is_some() {out.push("突出显示 / highlight");}
                            if r.spacing!=0 {out.push("字符间距 / character spacing");}
                            if r.link.is_some() {out.push("超链接 / hyperlinks");}
                        }
                    }
                    text_losses(&s.children,out);
                }
            }
            if self.slides.iter().any(|s|s.section.is_some()) {r.add_detail("slides.text","节不能写入旧 PPT".to_string(),"Sections cannot be written to legacy PPT".to_string(),false);}
            fn media(ss:&[Shape])->usize {ss.iter().map(|s|usize::from(s.media.is_some())+media(&s.children)).sum()}
            let clips=self.slides.iter().map(|s|media(&s.shapes)).sum::<usize>();
            if clips>0 {r.add_detail("slides.images",format!("{clips} 个音频和视频只保留海报图片，不能写入旧 PPT"),format!("{clips} audio and video clips keep only their poster pictures in legacy PPT"),false);}
            if !self.view.guides.is_empty() {r.add_detail("slides.text","参考线不能写入旧 PPT".to_string(),"Guides cannot be written to legacy PPT".to_string(),false);}
            if !self.custom_shows.is_empty() {r.add_detail("slides.text",format!("{} 个自定义放映不能写入旧 PPT",self.custom_shows.len()),format!("Custom shows ({}) cannot be written to legacy PPT",self.custom_shows.len()),false);}
            fn acts(ss:&[Shape])->usize {ss.iter().map(|s|usize::from(s.action.is_some())+acts(&s.children)).sum()}
            let acted=self.slides.iter().map(|s|acts(&s.shapes)).sum::<usize>();
            if acted>0 {r.add_detail("slides.text",format!("{acted} 个对象的动作设置和缩放定位不能写入旧 PPT"),format!("{acted} object click actions and zooms cannot be written to legacy PPT"),false);}
            fn hidden(ss:&[Shape])->usize {ss.iter().map(|s|usize::from(s.hidden)+hidden(&s.children)).sum()}
            let unseen=self.slides.iter().map(|s|hidden(&s.shapes)).sum::<usize>();
            if unseen>0 {r.add_detail("slides.text",format!("{unseen} 个隐藏的对象在旧 PPT 中会显示出来"),format!("{unseen} hidden objects become visible in legacy PPT"),false);}
            let notes=self.slides.iter().map(|s|s.comments.iter().map(|c|1+c.replies.len()).sum::<usize>()).sum::<usize>();
            if notes>0 {r.add_detail("slides.text",format!("{notes} 条批注不能写入旧 PPT"),format!("{notes} comments cannot be written to legacy PPT"),false);}
            if self.loop_show() {r.add_detail("slides.text","循环放映设置不能写入旧 PPT".to_string(),"The loop-until-Esc setting cannot be written to legacy PPT".to_string(),false);}
            for (i,s) in self.slides.iter().enumerate() {
                if s.hidden {r.add_detail("slides.text",format!("幻灯片 {}：隐藏状态不能写入旧 PPT",i+1),format!("Slide {}: the hidden state cannot be written to legacy PPT",i+1),false);}
                let mut l=vec![];text_losses(&s.shapes,&mut l);l.sort();l.dedup();
                for loss in l {let (zh,en)=loss.split_once(" / ").unwrap_or((loss,loss));r.add_detail("slides.text",format!("幻灯片 {}：{zh}不能写入旧 PPT",i+1),format!("Slide {}: {en} cannot be written to legacy PPT",i+1),false);}
            }
        }
        if let Some(xml)=self.pkg.text("pureoffice/legacy-ppt-losses.xml")&&let Some(root)=crate::xml::parse(&xml) {
            for loss in root.els("loss") {let text=loss.text.clone();r.add_detail("slides.import",text.clone(),text,false);}
        }
        if self.has_macros()&&kind!=FileKind::Pptm {r.add("slides.macros","宏格式或 VBA 部件必须保存为 .pptm；不允许去掉宏","This presentation contains VBA or is macro-enabled; save as .pptm to preserve it",true);}
        fn tables(ss:&[Shape],slide:usize,kind:FileKind,r:&mut Report,budget:&mut usize) {
            for s in ss {let mut losses=s.table_losses.clone();
                if s.kind==Kind::Table {
                    let rows=s.table.len();let cols=s.table.first().map_or(0,Vec::len);
                    if kind==FileKind::Ppt {*budget=budget.saturating_add(6+cols*4);for (ri,row) in s.table.iter().enumerate() {for ci in 0..row.len() {if s.cell_rect(ri,ci).is_some() {*budget=budget.saturating_add(8+s.cell_style(ri,ci).borders.iter().filter(|b|b.is_some()).count()*4);}else if !row[ci].plain().is_empty() {losses.push("续接格中的隐藏文字 / Hidden text in continuation cells".into());}}}
                        if *budget>=100_000 {r.add_detail("slides.tables",format!("幻灯片 {slide} 表格“{}”：表格展开后超出 PPT 的 100000 条记录预算；请保存为 PPTX。",s.name),format!("Slide {slide} table '{}': expanded tables exceed the 100000-record PPT budget; save as PPTX",s.name),true);}
                    }
                    if rows==0||cols==0||s.table.iter().any(|row|row.len()!=cols)||s.w<=0||s.h<=0||kind==FileKind::Ppt&&(rows>256||cols>256) {r.add_detail("slides.tables",format!("幻灯片 {slide} 表格“{}”：空、非规则或超出 PPT 256×256 网格限制；请先修正表格。",s.name),format!("Slide {slide} table '{}': empty, irregular or exceeds the PPT 256×256 grid limit",s.name),true);}
                    if s.table_spans().is_none() {r.add_detail("slides.tables",format!("幻灯片 {slide} 表格“{}”：合并拓扑超界、重叠或缺口。",s.name),format!("Slide {slide} table '{}': invalid merged topology (bounds, overlaps or gaps)",s.name),true);}
                    if kind==FileKind::Ppt {for (ri,row) in s.table.iter().enumerate() {for ci in 0..row.len() {if let Some((r,c))=s.cell_anchor(ri,ci)&&(r,c)!=(ri,ci) {let st=s.cell_style(ri,ci);let anchor=s.cell_style(r,c);if st.fill.is_some()&&st.fill!=anchor.fill||st.borders.iter().any(Option::is_some)&&st.borders!=anchor.borders {losses.push("续接格中的独立格式 / Independent continuation-cell formatting".into());}}}}}
                    if s.rot!=0.||s.flip_h||s.flip_v {losses.push("旋转或翻转表格 / Rotated or flipped table".into());}
                    if kind==FileKind::Ppt&&[s.x,s.y,s.x.saturating_add(s.w),s.y.saturating_add(s.h)].iter().any(|v|!(-32768. ..=32767.).contains(&(*v as f64/(914400./576.)).round())) {r.add_detail("slides.tables",format!("幻灯片 {slide} 表格“{}”：超出 PPT 锚点坐标范围。",s.name),format!("Slide {slide} table '{}': exceeds PPT anchor coordinates",s.name),true);}
                    if kind==FileKind::Ppt {for row in &s.table {for cell in row {for para in &cell.paras {for run in &para.runs {if let Some(font)=&run.font&&font!="Arial" {losses.push(format!("字体族 {font} / Font family {font}"));}}}}}}
                    for (ri,row) in s.table.iter().enumerate() {for ci in 0..row.len() {let st=s.cell_style(ri,ci);if kind==FileKind::Ppt&&(ci+1<cols&&st.borders[2]!=s.cell_style(ri,ci+1).borders[0]||ri+1<rows&&st.borders[3]!=s.cell_style(ri+1,ci).borders[1]) {losses.push("相邻单元格冲突边框 / Conflicting shared borders".into());}
                        if st.borders.iter().flatten().any(|b|!b.width.is_finite()||b.width<0.) {r.add_detail("slides.tables",format!("幻灯片 {slide} 表格“{}”：第 {} 行第 {} 列的边框宽度无效。",s.name,ri+1,ci+1),format!("Slide {slide} table '{}': invalid border width at row {}, column {}",s.name,ri+1,ci+1),true);}
                        if kind==FileKind::Ppt {let cell=&row[ci];if cell.anchor!=crate::Anchor::Top {losses.push("单元格垂直对齐 / Cell vertical alignment".into());}
                            if cell.paras.iter().any(|p|p.runs.iter().any(|r|r.size.unwrap_or(p.def_size).fract()!=0.)) {losses.push("小数字号需取整 / Fractional font sizes are rounded".into());}}
                    }}
                }
                losses.sort();losses.dedup();for loss in losses {r.add_detail("slides.tables",format!("幻灯片 {slide} 表格“{}”：{loss}；仅支持规则网格、纯色填充、实线边框与文字格式。",s.name),format!("Slide {slide} table '{}': {loss}; only regular grids, solid fills/borders and text formatting are modeled",s.name),false);}tables(&s.children,slide,kind,r,budget);
            }
        }
        let mut table_budget=0;for (i,s) in self.slides.iter().enumerate() {tables(&s.shapes,i+1,kind,&mut r,&mut table_budget);}
        fn diagrams(ss:&[Shape],slide:usize,r:&mut Report) {
            for s in ss {
                if let Some(text)=s.diagram_parts.as_ref().and_then(|p|p.foreign_text.as_ref()) {
                    if let Some(reason)=text.read_only_reason() { r.add_detail("slides.smartart",format!("幻灯片 {slide}：外来 SmartArt 文字只读：{reason}"),format!("Slide {slide}: foreign SmartArt text is read-only: {reason}"),false); }
                    else { r.add_detail("slides.smartart",format!("幻灯片 {slide}：外来 SmartArt 仅支持文字编辑；布局、节点与样式保持原样。"),format!("Slide {slide}: foreign SmartArt supports text-only edits; layout, nodes and styling remain unchanged."),false); }
                }
                diagrams(&s.children,slide,r);
            }
        }
        for (i,s) in self.slides.iter().enumerate() { diagrams(&s.shapes,i+1,&mut r); }
        if kind!=FileKind::Ppt {return r;}
        for (zh,en,blocked) in crate::ppt::master_losses(self) {r.add_detail("slides.masters",zh,en,blocked);}
        if self.slides.len()>2047 {r.add("slides.count","PPT 绘图编号不足以同时写出超过 2047 页及其备注；请保存为 PPTX","PPT drawing IDs cannot encode more than 2047 slides with notes; save as PPTX",true);}
        r.add("slides.legacy","PPT 按有限模型重建；动画及未知记录不能完整保留","PPT is rebuilt from a limited model; animations and unknown records are not fully preserved",false);
        for (zh,en) in crate::ppt::picture_losses(self) {r.add_detail("slides.images",zh,en,false);}
        fn shapes(ss: &[Shape], r: &mut Report) {
            for s in ss {
                match s.kind {
                    Kind::Chart|Kind::SmartArt=>r.add("slides.diagrams","图表和 SmartArt 必须保存为 PPTX 系列格式","Charts and SmartArt require a PPTX-family format",true),
                    _=>{}
                }
                if s.diagram_parts.is_some() { r.add("slides.diagrams","含图示部件的演示必须保存为 PPTX 系列格式","Presentations with diagram parts require a PPTX-family format",true); }
                if s.fill_grad.is_some()||s.shadow.is_some()||s.path.is_some()||s.freeform.is_some()||s.raw.contains("effectLst")||s.raw.contains("effectDag") {
                    r.add("slides.effects","渐变、阴影、复杂效果和自由曲线不能完整保留","Gradients, shadows, complex effects and freeform geometry are not fully preserved",false);
                }
                shapes(&s.children,r);
            }
        }
        for s in &self.slides {
            shapes(&s.shapes,&mut r);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compatibility_nested_shapes_and_no_mutation_on_block() {
        let mut p=Presentation::new();
        let mut group=Shape::new(900,"group","rect",(0,0,10,10));group.kind=Kind::Group;
        let mut picture=Shape::new(901,"picture","rect",(0,0,10,10));picture.kind=Kind::Picture;
        let mut table=picture.clone();table.kind=Kind::Table;table.table=vec![vec![crate::TextBody {scale:1.,..Default::default()}]];
        group.children=vec![picture,table];p.slides[0].shapes.push(group);
        let r=p.compatibility_report(FileKind::Ppt);
        assert!(r.has("slides.images")&&!r.has("slides.tables")&&!r.blocked());
        assert!(p.compatibility_report(FileKind::Pptx).is_empty());
        p.slides[0].shapes.last_mut().unwrap().children[0].kind=Kind::Chart;
        let before=p.pkg.write();assert!(p.save_as(FileKind::Ppt).is_err());assert_eq!(p.pkg.write(),before);
    }
}
