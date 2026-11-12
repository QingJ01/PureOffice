use super::*;

pub(super) struct MasterPart {pub id:u32,pub parent:Option<u32>,pub shapes:Vec<Shape>,pub background:Option<Shape>,pub flags:u16,pub styles:Vec<u8>,pub scheme:Vec<u8>,pub alternates:Vec<Shape>}
pub(super) struct Plan {pub parts:Vec<MasterPart>,pub slides:Vec<u32>,pub backgrounds:Vec<Option<Shape>>,pub flags:Vec<u16>,pub losses:Vec<(String,String,bool)>}

fn visible(root:&El)->bool {!matches!(root.attr("showMasterSp"),Some("0"|"false"))}
fn background(p:&Presentation,owner:&str,root:&El)->Option<Shape> {
    let bg=root.path(&["cSld","bg","bgPr"])?;let mut s=Shape::new(0,"Background","rect",(0,0,p.size.0,p.size.1));
    if let Some(id)=bg.find("blip").and_then(|b|b.attr("r:embed")) {s.kind=Kind::Picture;s.image=p.pkg.rels(owner).into_iter().find(|r|r.id==id&&!r.external).map(|r|r.target);}else {s.fill=fill(bg,&p.theme);}
    Some(s)
}
fn styles(p:&Presentation,root:&El,losses:&mut Vec<(String,String,bool)>,part:&str)->Vec<u8> {
    let mut out=vec![];let tx=root.el("txStyles");
    for (name,ty) in [("titleStyle",0),("bodyStyle",1),("notesStyle",2),("otherStyle",4)] {let empty=El::default();let style=tx.and_then(|tx|tx.el(name)).unwrap_or(&empty);let mut data=5u16.to_le_bytes().to_vec();
        for level in 1..=5 {let pr=style.el(&format!("lvl{level}pPr"));let r=pr.and_then(|pr|pr.el("defRPr"));let size=r.and_then(|r|r.int("sz"));let bold=r.and_then(|r|r.attr("b"));let color=r.and_then(|r|fill(r,&p.theme));let bullet=pr.and_then(|pr|if pr.el("buNone").is_some() {Some(false)} else if pr.el("buChar").is_some()||pr.el("buAutoNum").is_some() {Some(true)}else {None});
            data.extend(u32::from(bullet.is_some()).to_le_bytes());if let Some(b)=bullet {data.extend(u16::from(b).to_le_bytes());}
            let mask=u32::from(bold.is_some())|if size.is_some() {0x20000}else {0}|if color.is_some() {0x40000}else {0};data.extend(mask.to_le_bytes());if let Some(b)=bold {data.extend(u16::from(matches!(b,"1"|"true")).to_le_bytes());}
            if let Some(size)=size {data.extend(((size as f64/100.).round().clamp(1.,65535.) as u16).to_le_bytes());}
            if let Some(c)=color {data.extend((bgr(c)|0xFE000000).to_le_bytes());}
        }
        if style.kids.iter().any(|e|matches!(e.local(),"lvl6pPr"|"lvl7pPr"|"lvl8pPr"|"lvl9pPr")) {losses.push((format!("母版 {part}：第 6–9 级文字样式不写入 PPT。"),format!("Master {part}: text style levels 6–9 are not written to PPT"),false));}
        if style.kids.iter().any(|e|e.el("buAutoNum").is_some()||e.el("buFont").is_some()||e.el("buChar").and_then(|b|b.attr("char")).is_some_and(|c|c!="•")||e.el("defRPr").is_some_and(|r|r.attr("i").is_some()||r.attr("u").is_some()||r.int("sz").is_some_and(|s|s%100!=0)||r.el("latin").is_some()||r.el("ea").is_some())) {losses.push((format!("母版 {part}：自定义字体、项目符号细节、斜体／下划线或小数字号超出 PPT 母版样式子集。"),format!("Master {part}: custom fonts/bullet details, italic/underline or fractional sizes exceed the PPT master style subset"),false));}
        rh(&mut out,0,ty,0x0FA3,&data);
    }out
}

pub(super) fn plan(p:&Presentation)->Plan {
    let mut plan=Plan {parts:vec![],slides:vec![],backgrounds:vec![],flags:vec![],losses:vec![]};let mut indexes=HashMap::<String,u32>::new();
    fn add(p:&Presentation,part:&str,parent:Option<u32>,indexes:&mut HashMap<String,u32>,plan:&mut Plan)->u32 {
        if let Some(id)=indexes.get(part) {return *id;}
        if plan.parts.len()>=128 {plan.losses.push(("PPT 母版／布局超过 128 个；请保存为 PPTX。".into(),"PPT master/layout count exceeds 128; save as PPTX".into(),true));return 0x80000000;}
        let parsed=p.pkg.text(part).and_then(|s|parse(&s));if !part.is_empty()&&parsed.is_none() {plan.losses.push((format!("母版／布局 {part}：部件缺失或 XML 无效，无法写出 PPT。"),format!("Master/layout {part}: missing part or invalid XML prevents PPT export"),true));}let root=parsed.unwrap_or_default();let master=if parent.is_some() {p.master_of(part)}else {Some(part.into())};let src=p.pkg.text(part).unwrap_or_default();let ctx=Ctx {theme:&p.theme,layout:None,master:master.as_ref().and_then(|m|p.phs.get(m)),styles:master.as_ref().and_then(|m|p.styles.get(m)),rels:p.pkg.rels(part),pkg:&p.pkg};
        let mut shapes:Vec<_>=root.path(&["cSld","spTree"]).map(|t|t.kids.iter().filter_map(|e|read_shape(e,&src,&ctx)).collect()).unwrap_or_default();let bg=background(p,part,&root);let id=0x80000000+plan.parts.len() as u32;let flags=2|u16::from(visible(&root))|if bg.is_none() {4}else {0};let tx=if parent.is_none() {styles(p,&root,&mut plan.losses,part)}else {vec![]};
        fn audit(ss:&[Shape],part:&str,losses:&mut Vec<(String,String,bool)>) {for s in ss {let reason=if !matches!(s.kind,Kind::Shape|Kind::Group|Kind::Picture|Kind::Table) {Some("unsupported object kind")}else if s.fill_grad.is_some()||s.shadow.is_some()||s.path.is_some()||s.freeform.is_some()||s.raw.contains("effectLst")||s.raw.contains("effectDag")||!s.table_losses.is_empty()||!s.geom.is_empty()&&!SPT.iter().any(|x|x.1==s.geom) {Some("complex geometry, fill or effect")}else if s.text.iter().chain(s.table.iter().flatten()).any(|t|t.scale!=1.||t.paras.iter().any(|p|p.level>4||p.runs.iter().any(|r|r.font.as_ref().is_some_and(|f|f!="Arial")||!r.size.unwrap_or(p.def_size).is_finite()||r.size.unwrap_or(p.def_size).fract()!=0.))) {Some("custom font family, fractional size, auto-fit or text level above five")}else if [s.x,s.y,s.x.saturating_add(s.w),s.y.saturating_add(s.h)].iter().any(|v|(*v as f64/EMU_PER_MU).abs()>32767.) {Some("anchor exceeds PPT coordinates")}else {None};if let Some(reason)=reason {losses.push((format!("母版／布局 {part} 形状 {}：{reason}；仅写入可表示的部分。",s.id),format!("Master/layout {part} shape {}: {reason}; only representable content is written",s.id),false));}audit(&s.children,part,losses);}}
        fn alternate(ss:&mut Vec<Shape>,out:&mut Vec<Shape>) {ss.retain_mut(|s|{if s.ph.as_ref().is_some_and(|(k,_)|matches!(k.as_str(),"ctrTitle"|"subTitle")) {out.push(s.clone());false}else {alternate(&mut s.children,out);true}});}
        let mut alternates=vec![];if let Some(parent)=parent {if let Some(base)=plan.parts.iter().find(|m|m.id==parent) {for shape in &base.alternates {let key=shape.ph.as_ref().unwrap().0.as_str();let exists=shapes.iter().any(|s|s.ph.as_ref().is_some_and(|(k,_)|k==key||key=="ctrTitle"&&k=="title"||key=="subTitle"&&k=="body"));if !exists {shapes.push(shape.clone());}}}}else {alternate(&mut shapes,&mut alternates);}
        fn placeholders(ss:&mut Vec<Shape>,title:bool,seen:&mut HashSet<String>,part:&str,losses:&mut Vec<(String,String,bool)>) {ss.retain_mut(|s| {if let Some((kind,_))=&s.ph {let kind=match kind.as_str() {"title"|"ctrTitle"=>if title {"ctrTitle"}else {"title"},"body"|"subTitle"=>if title {"subTitle"}else {"body"},"dt"=>"dt","ftr"=>"ftr","sldNum"=>"sldNum",_=>""};if kind.is_empty()||!seen.insert(kind.into()) {if s.w==0&&s.h==0&&s.text.is_none() {return false;}losses.push((format!("母版／布局 {part} 形状 {}：额外或未支持的占位符未写入 PPT。",s.id),format!("Master/layout {part} shape {}: extra or unsupported placeholder is omitted from PPT",s.id),false));return false;}s.ph.as_mut().unwrap().0=kind.into();}placeholders(&mut s.children,title,seen,part,losses);true});}
        let title=parent.is_some();let mut seen=HashSet::new();placeholders(&mut shapes,title,&mut seen,part,&mut plan.losses);let required=if title {vec!["ctrTitle","subTitle"]}else {vec!["title","body","dt","ftr","sldNum"]};for (i,kind) in required.into_iter().enumerate() {if !seen.contains(kind) {let mut s=Shape::new(0,"Placeholder","",(0,0,0,0));s.ph=Some((kind.into(),Some(i as u32)));shapes.push(s);}}
        let colors=["lt1","dk1","dk2","accent1","accent2","accent3","hlink","folHlink"].iter().flat_map(|name|bgr(p.theme.color(name).unwrap_or(0)).to_le_bytes()).collect::<Vec<_>>();let scheme=rec(0,1,0x07F0,&colors);
        audit(&shapes,part,&mut plan.losses);if root.path(&["cSld","bg"]).is_some_and(|bg|bg.find("gradFill").is_some()||bg.find("tile").is_some()||bg.find("srcRect").is_some()||bg.el("bgRef").is_some()) {plan.losses.push((format!("母版／布局 {part}：复杂背景仅写出纯色或拉伸图片近似。"),format!("Master/layout {part}: complex background is approximated by solid color or stretched picture"),false));}
        plan.parts.push(MasterPart {id,parent,shapes,background:bg,flags,styles:tx,scheme,alternates});indexes.insert(part.into(),id);id
    }
    for slide in &p.slides {let id=if let Some(layout)=&slide.layout {let master=p.master_of(layout).unwrap_or_default();let mid=add(p,&master,None,&mut indexes,&mut plan);add(p,layout,Some(mid),&mut indexes,&mut plan)}else {add(p,"",None,&mut indexes,&mut plan)};plan.slides.push(id);let root=parse(&slide.src).unwrap_or_default();let mut bg=background(p,&slide.part,&root);if let Some(c)=slide.bg {let mut s=Shape::new(0,"Background","rect",(0,0,p.size.0,p.size.1));s.fill=Some(c);bg=Some(s);}plan.flags.push(2|u16::from(visible(&root))|if bg.is_none() {4}else {0});plan.backgrounds.push(bg);}
    if plan.parts.is_empty() {add(p,"",None,&mut indexes,&mut plan);}
    fn count(ss:&[Shape])->usize {ss.iter().map(|s|1+count(&s.children)).sum()}
    let mut effective=HashMap::new();let mut total=0usize;for m in &plan.parts {let count=count(&m.shapes)+m.parent.and_then(|id|effective.get(&id)).copied().unwrap_or(0);effective.insert(m.id,count);total=total.saturating_add(count);if count>2048 {plan.losses.push((format!("母版 {}：有效绘图超过 2048 个；请保存为 PPTX。",m.id),format!("Master {}: effective drawing budget exceeds 2048; save as PPTX",m.id),true));}}
    if total>16384 {plan.losses.push(("有效母版场景总数超过 16384 个对象；请保存为 PPTX。".into(),"Effective master scene budget exceeds 16384 objects; save as PPTX".into(),true));}
    if p.slides.len()*2+plan.parts.len()>4095 {plan.losses.push(("PPT 绘图编号超出 4095 个；请保存为 PPTX。".into(),"PPT drawing IDs exceed 4095; save as PPTX".into(),true));}plan
}

pub(super) fn drawing(shapes:&[Shape],bg:Option<&Shape>,dgid:u32,next:&mut u32,clusters:&mut Vec<(u32,u32)>,pictures:&media::ExportPlan,master:bool)->(Vec<u8>,u32,u32) {
    let start=*next;let mut patriarch=rec(1,0,0xF009,&[0;16]);let mut fsp=start.to_le_bytes().to_vec();fsp.extend(5u32.to_le_bytes());rh(&mut patriarch,2,0,0xF00A,&fsp);let mut tree=rec(15,0,0xF004,&patriarch);let mut spid=start;let mut count=1;
    if let Some(bg)=bg {let bytes=if bg.kind==Kind::Picture {media::background(bg,spid+1,pictures)}else {Some(text_box(bg,spid+1,false,master))};if let Some(mut bytes)=bytes {let root=record_at(&bytes,0).unwrap();if let Some(fsp)=child(&bytes,&root,0xF00A) {let flags=u32_at(&bytes,fsp.start+4)|0x400;bytes[fsp.start+4..fsp.start+8].copy_from_slice(&flags.to_le_bytes());}tree.extend(bytes);spid+=1;count+=1;}}
    collect_tree(shapes,&mut tree,&mut spid,&mut count,pictures,false,master);*next=drawing_clusters(dgid,start,count,clusters);let mut fdg=count.to_le_bytes().to_vec();fdg.extend(spid.to_le_bytes());let mut dg=rec(0,dgid as u16,0xF008,&fdg);rh(&mut dg,15,0,0xF003,&tree);(rec(15,0,0x040C,&rec(15,0,0xF002,&dg)),count,spid+1)
}

pub(super) fn records(plan:&Plan,next:&mut u32,clusters:&mut Vec<(u32,u32)>,pictures:&media::ExportPlan)->(Vec<Vec<u8>>,u32,u32) {
    let mut out=vec![];let mut total=0;let mut max=0;for (i,m) in plan.parts.iter().enumerate() {let (drawing,count,highest)=drawing(&m.shapes,m.background.as_ref(),i as u32+1,next,clusters,pictures,true);total+=count;max=max.max(highest);let mut atom=(if m.parent.is_some() {2u32}else {1u32}).to_le_bytes().to_vec();atom.extend([0;8]);atom.extend(m.parent.unwrap_or(0).to_le_bytes());atom.extend(0u32.to_le_bytes());atom.extend(m.flags.to_le_bytes());atom.extend(0u16.to_le_bytes());let mut body=rec(2,0,0x03EF,&atom);
        body.extend(&m.styles);body.extend(drawing);body.extend(&m.scheme);out.push(rec(15,0,if m.parent.is_some() {0x03EE}else {0x03F8},&body));
    }(out,total,max)
}
