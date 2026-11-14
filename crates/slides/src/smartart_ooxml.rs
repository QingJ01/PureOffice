use crate::smartart::{Layout, SmartArt,Style};
use crate::{DiagramPart, DiagramParts, ForeignSmartArtLabel, ForeignSmartArtText, ForeignTextSpan, Shape};
use pureoffice_opc::xml;
#[cfg(test)]
use pureoffice_opc::xml::Node;
use pureoffice_opc::{Package, REL, Rel, next_rel_id};
use std::collections::HashSet;

const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const DSP: &str = "http://schemas.microsoft.com/office/drawing/2008/diagram";
const DRAWING_REL: &str = "http://schemas.microsoft.com/office/2007/relationships/diagramDrawing";
const DATA_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml";
const LAYOUT_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml";
const STYLE_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.diagramStyle+xml";
const COLORS_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.diagramColors+xml";
const DRAWING_CT: &str = "application/vnd.ms-office.drawingml.diagramDrawing+xml";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

fn path(stem: &str, i: usize) -> String {
    format!("ppt/diagrams/{stem}{i}.xml")
}

fn add_rel(pkg: &mut Package, slide: &str, part: &str, kind: &str) -> String {
    let mut rels = pkg.rels(slide);
    let id = next_rel_id(&rels);
    rels.push(Rel { id: id.clone(), kind: if kind == "diagramDrawing" { DRAWING_REL.into() } else { format!("{REL}/{kind}") }, target: part.into(), external: false });
    pkg.set_rels(slide, &rels);
    id
}

fn add_parts(pkg: &mut Package, slide: &str) -> DiagramParts {
    let i = (1..).find(|i| ["data", "layout", "quickStyle", "colors", "drawing"].iter().all(|s| !pkg.has(&path(s, *i)))).unwrap();
    let part = |stem: &str| path(stem, i);
    let data = part("data");
    let layout = part("layout");
    let quick_style = part("quickStyle");
    let colors = part("colors");
    let drawing = part("drawing");
    DiagramParts {
        data: DiagramPart { part: data.clone(), rel_id: add_rel(pkg, slide, &data, "diagramData") },
        layout: DiagramPart { part: layout.clone(), rel_id: add_rel(pkg, slide, &layout, "diagramLayout") },
        quick_style: DiagramPart { part: quick_style.clone(), rel_id: add_rel(pkg, slide, &quick_style, "diagramQuickStyle") },
        colors: DiagramPart { part: colors.clone(), rel_id: add_rel(pkg, slide, &colors, "diagramColors") },
        drawing: DiagramPart { part: drawing.clone(), rel_id: add_rel(pkg, slide, &drawing, "diagramDrawing") },
        foreign_text: None,
    }
}

fn relationship<'a>(rels: &'a [Rel], id: &str, kind: &str) -> Option<&'a Rel> {
    rels.iter().find(|r| r.id == id && !r.external && r.short_kind() == kind)
}

pub(super) fn resolve_parts(pkg: &Package, rels: &[Rel], frame: &crate::xml::El) -> Option<DiagramParts> {
    let ids = frame.find("relIds")?;
    let target = |attr: &str, kind: &str| -> Option<DiagramPart> {
        let id = ids.attr(attr)?;
        let rel = relationship(rels, id, kind)?;
        Some(DiagramPart { part: rel.target.clone(), rel_id: id.into() })
    };
    let data = target("dm", "diagramData")?;
    let layout = target("lo", "diagramLayout")?;
    let quick_style = target("qs", "diagramQuickStyle")?;
    let colors = target("cs", "diagramColors")?;
    let data_xml = pkg.text(&data.part)?;
    let root = xml::parse(&data_xml)?;
    let drawing_id = root.find("dataModelExt")?.attr("relId")?;
    let drawing = relationship(rels, drawing_id, "diagramDrawing")?;
    Some(DiagramParts {
        data,
        layout,
        quick_style,
        colors,
        drawing: DiagramPart { part: drawing.target.clone(), rel_id: drawing_id.into() },
        foreign_text: None,
    })
}

fn text_content_span(raw: &str, el: &crate::xml::El) -> Option<ForeignTextSpan> {
    if !el.kids.is_empty() { return None; }
    let source = raw.get(el.span.0..el.span.1)?;
    let open_end = source.find('>')? + 1;
    if source[..open_end].trim_end().ends_with("/>") { return Some(ForeignTextSpan { start: el.span.0, end: el.span.1, self_closing: true }); }
    let close = source.rfind("</")?;
    Some(ForeignTextSpan { start: el.span.0 + open_end, end: el.span.0 + close, self_closing: false })
}

fn simple_text(raw: &str, body: &crate::xml::El) -> Result<Option<(String, ForeignTextSpan)>, String> {
    let paragraphs: Vec<_> = body.kids.iter().filter(|n| n.local() == "p").collect();
    if paragraphs.len() != 1 { return Err("文字包含多个段落 / text has multiple paragraphs".into()); }
    if body.kids.iter().any(|n| !matches!(n.local(), "bodyPr"|"lstStyle"|"p")) { return Err("文字体含不支持的内容 / text body contains unsupported content".into()); }
    let p = paragraphs[0];
    if p.kids.iter().any(|n| matches!(n.local(), "fld"|"br")) { return Err("文字包含字段或换行节点 / text contains a field or break".into()); }
    if p.kids.iter().any(|n| !matches!(n.local(), "pPr"|"r"|"endParaRPr")) { return Err("段落含不支持的内容 / paragraph contains unsupported content".into()); }
    let runs: Vec<_> = p.kids.iter().filter(|n| n.local() == "r").collect();
    if runs.len() != 1 { return Err("文字必须只有一个文本运行 / text must have exactly one run".into()); }
    let texts: Vec<_> = runs[0].kids.iter().filter(|n| n.local() == "t").collect();
    if texts.len() != 1 { return Err("文字运行必须含一个文本节点 / run must contain one text node".into()); }
    if runs[0].kids.iter().any(|n| !matches!(n.local(), "rPr"|"t")) { return Err("文本运行含不支持的内容 / run contains unsupported content".into()); }
    let t = texts[0];
    let span = text_content_span(raw, t).ok_or_else(|| "文字节点结构不受支持 / unsupported text node structure".to_string())?;
    if !span.self_closing && raw.get(span.start..span.end).is_some_and(|text| text.contains("<![CDATA[")) { return Err("文字节点包含不支持的 CDATA / text node contains unsupported CDATA".into()); }
    Ok(Some((t.text.clone(), span)))
}

const MAX_WALK_NODES:usize=4096;
const MAX_WALK_DEPTH:usize=64;
const MAX_DATA_POINTS:usize=256;
const MAX_CACHE_SHAPES:usize=256;
const MAX_CONNECTIONS:usize=1024;

fn walk<'a>(node: &'a crate::xml::El, name: &str, out: &mut Vec<&'a crate::xml::El>) -> Result<(),String> {
    let mut pending=vec![(node,0usize)];
    let mut visited=0usize;
    while let Some((current,depth))=pending.pop() {
        if depth>MAX_WALK_DEPTH { return Err("XML traversal depth budget exceeded".into()); }
        visited+=1;
        if visited>MAX_WALK_NODES { return Err("XML traversal node budget exceeded".into()); }
        if current.local()==name { out.push(current); }
        if depth==MAX_WALK_DEPTH&&!current.kids.is_empty() { return Err("XML traversal depth budget exceeded".into()); }
        if visited.saturating_add(pending.len()).saturating_add(current.kids.len())>MAX_WALK_NODES { return Err("XML traversal node budget exceeded".into()); }
        pending.extend(current.kids.iter().rev().map(|child|(child,depth+1)));
    }
    Ok(())
}

fn find_bounded<'a>(node:&'a crate::xml::El,name:&str)->Result<Option<&'a crate::xml::El>,String> {
    let mut pending=vec![(node,0usize)];
    let mut visited=0usize;
    while let Some((current,depth))=pending.pop() {
        if depth>MAX_WALK_DEPTH { return Err("XML traversal depth budget exceeded".into()); }
        visited+=1;
        if visited>MAX_WALK_NODES { return Err("XML traversal node budget exceeded".into()); }
        if current.local()==name { return Ok(Some(current)); }
        if depth==MAX_WALK_DEPTH&&!current.kids.is_empty() { return Err("XML traversal depth budget exceeded".into()); }
        if visited.saturating_add(pending.len()).saturating_add(current.kids.len())>MAX_WALK_NODES { return Err("XML traversal node budget exceeded".into()); }
        pending.extend(current.kids.iter().rev().map(|child|(child,depth+1)));
    }
    Ok(None)
}

fn cache_shape_id(shape:&crate::xml::El)->Result<Option<u32>,String> {
    Ok(find_bounded(shape,"cNvPr")?.and_then(|node|node.attr("id")).and_then(|id|id.parse::<u32>().ok()).filter(|id|*id>0))
}

fn has_parent_cycle(nodes:&HashSet<String>,graph:&std::collections::HashMap<String,Vec<String>>)->bool {
    let mut incoming:std::collections::HashMap<&str,usize>=nodes.iter().map(|id|(id.as_str(),0)).collect();
    for child in graph.values().flatten() { if let Some(n)=incoming.get_mut(child.as_str()) {*n+=1;} }
    let mut ready:std::collections::VecDeque<_>=incoming.iter().filter_map(|(id,n)|(*n==0).then_some(*id)).collect();
    let mut visited=0;
    while let Some(node)=ready.pop_front() {
        visited+=1;
        for child in graph.get(node).into_iter().flatten() {
            let Some(n)=incoming.get_mut(child.as_str()) else { continue; };
            *n-=1;
            if *n==0 { ready.push_back(child); }
        }
    }
    visited!=nodes.len()
}

pub(super) fn foreign_text_model(pkg: &Package, parts: &DiagramParts, children: &[Shape]) -> ForeignSmartArtText {
    let readonly = |reason: &str| ForeignSmartArtText::readonly(reason);
    let Some(data) = pkg.text(&parts.data.part) else { return readonly("数据部件无法读取 / diagram data part is unreadable"); };
    let Some(drawing) = pkg.text(&parts.drawing.part) else { return readonly("缓存绘图部件无法读取 / cached drawing part is unreadable"); };
    if data.contains("<![CDATA[") || drawing.contains("<![CDATA[") { return readonly("图示文字含不支持的 CDATA / diagram text contains unsupported CDATA"); }
    let Some(root) = crate::xml::parse(&data) else { return readonly("数据部件 XML 无效 / diagram data XML is invalid"); };
    let point_list=match find_bounded(&root,"ptLst") {
        Ok(Some(list))=>list,
        Ok(None)=>return readonly("数据部件缺少节点列表 / diagram data has no point list"),
        Err(reason)=>return readonly(&format!("数据模型超出安全解析边界：{reason} / diagram model exceeded the safe parse budget")),
    };
    let mut properties=vec![];
    if let Err(reason)=walk(&root,"prSet",&mut properties) { return readonly(&format!("数据模型超出安全解析边界：{reason} / diagram model exceeded the safe parse budget")); }
    if !properties.is_empty() { return readonly("数据模型含 prSet 属性集 / data model contains unsupported prSet properties"); }
    let mut points = vec![];
    if let Err(reason)=walk(point_list,"pt",&mut points) { return readonly(&format!("节点列表超出安全解析边界：{reason} / point list exceeded the safe parse budget")); }
    if points.len()>MAX_DATA_POINTS { return readonly("数据节点数量超出安全解析上限 / data point count exceeds the safe limit"); }
    let mut point_ids = HashSet::new();
    let mut labels = vec![];
    for point in points {
        if point.attr("presAssocID").is_some() { return readonly("数据节点含 presAssocID 演示关联 / point contains unsupported presAssocID presentation association"); }
        let Some(id) = point.attr("modelId").map(str::to_string) else { return readonly("数据节点缺少 modelId / source point is missing modelId"); };
        if id.is_empty() { return readonly("数据节点 modelId 为空 / source point has an empty modelId"); }
        if !point_ids.insert(id.clone()) { return readonly("数据节点 modelId 重复 / duplicate source modelId"); }
        let Some(body) = point.el("t") else { continue; };
        let (text, data_span) = match simple_text(&data, body) { Ok(Some(v)) => v, Ok(None) => continue, Err(reason) => return readonly(&format!("数据节点文字不可安全编辑：{reason}")) };
        if point.attr("type") != Some("node") { if !text.is_empty() { return readonly("非节点数据含有文字 / non-node data point contains text"); } else { continue; } }
        labels.push((id, text, data_span));
        if labels.len()>32 { return readonly("仅支持 1–32 个简单文字节点 / only 1–32 simple text nodes are supported"); }
    }
    let mut parent_graph: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    let connection_list=match find_bounded(&root,"cxnLst") {
        Ok(connections)=>connections,
        Err(reason)=>return readonly(&format!("数据模型超出安全解析边界：{reason} / diagram model exceeded the safe parse budget")),
    };
    if let Some(connections)=connection_list {
        let mut cxns=vec![];
        if let Err(reason)=walk(connections,"cxn",&mut cxns) { return readonly(&format!("连接列表超出安全解析边界：{reason} / connection list exceeded the safe parse budget")); }
        if cxns.len()>MAX_CONNECTIONS { return readonly("连接数量超出安全解析上限 / connection count exceeds the safe limit"); }
        let mut connection_ids=HashSet::new();
        for cxn in cxns {
            match cxn.attr("type") {
                Some("presOf")=>return readonly("连接含 presOf 演示节点关联 / connection contains unsupported presOf presentation association"),
                Some("parOf")=>{},
                _=>return readonly("连接类型不是受支持的 parOf / connection kind is not the supported parOf relationship"),
            }
            let Some(connection_id)=cxn.attr("modelId").filter(|id|!id.is_empty()) else { return readonly("连接缺少 modelId / connection is missing modelId"); };
            if !connection_ids.insert(connection_id) { return readonly("连接 modelId 重复 / duplicate connection modelId"); }
            let (Some(src),Some(dest))=(cxn.attr("srcId"),cxn.attr("destId")) else { return readonly("连接缺少源或目标 ID / connection is missing a source or destination id"); };
            if !point_ids.contains(src)||!point_ids.contains(dest) { return readonly("连接引用了不存在的数据节点 / connection references a missing data point"); }
            parent_graph.entry(src.into()).or_default().push(dest.into());
        }
    }
    if has_parent_cycle(&point_ids,&parent_graph) { return readonly("数据节点父子连接形成循环 / parent-child connections contain a cycle"); }
    if !(1..=32).contains(&labels.len()) { return readonly("仅支持 1–32 个简单文字节点 / only 1–32 simple text nodes are supported"); }
    let Some(cache_root) = crate::xml::parse(&drawing) else { return readonly("缓存绘图 XML 无效 / cached drawing XML is invalid"); };
    let mut cache_shapes = vec![];
    if let Err(reason)=walk(&cache_root,"sp",&mut cache_shapes) { return readonly(&format!("缓存绘图超出安全解析边界：{reason} / cache drawing exceeded the safe parse budget")); }
    if cache_shapes.len()>MAX_CACHE_SHAPES { return readonly("缓存形状数量超出安全解析上限 / cache shape count exceeds the safe limit"); }
    let mut shape_ids = HashSet::new();
    let mut child_ids = HashSet::new();
    let mut by_model = std::collections::HashMap::new();
    for shape in cache_shapes {
        let child_id=match cache_shape_id(shape) {
            Ok(Some(id))=>id,
            Ok(None)=>return readonly("缓存形状缺少有效形状 ID / cache shape has no valid shape id"),
            Err(reason)=>return readonly(&format!("缓存形状超出安全解析边界：{reason} / cache shape exceeded the safe parse budget")),
        };
        if !child_ids.insert(child_id) { return readonly("缓存形状 ID 重复 / duplicate cache shape id"); }
        let model_id = shape.attr("modelId").map(str::to_string).filter(|id|!id.is_empty());
        let Some(model_id) = model_id else {
            let mut texts=vec![];
            if let Err(reason)=walk(shape,"t",&mut texts) { return readonly(&format!("缓存形状超出安全解析边界：{reason} / cache shape exceeded the safe parse budget")); }
            if texts.iter().any(|t|!t.text.is_empty()) { return readonly("缓存形状文字缺少 modelId / cache shape text has no modelId"); }
            continue;
        };
        if !shape_ids.insert(model_id.clone()) { return readonly("缓存形状 modelId 重复 / duplicate cache shape modelId"); }
        by_model.insert(model_id, shape);
    }
    let source_ids:HashSet<_>=labels.iter().map(|(id,_,_)|id.as_str()).collect();
    for (id,shape) in &by_model {
        if !source_ids.contains(id.as_str()) {
            let mut texts=vec![];
            if let Err(reason)=walk(shape,"t",&mut texts) { return readonly(&format!("缓存形状超出安全解析边界：{reason} / cache shape exceeded the safe parse budget")); }
            if texts.iter().any(|t|!t.text.is_empty()) { return readonly("存在未映射的非空缓存文字 / unmapped non-empty cache text exists"); }
        }
    }
    let mut output = vec![];
    let mut used_shapes = HashSet::new();
    for (id, source_text, data_span) in labels {
        let Some(cache_shape) = by_model.get(&id).copied() else { return readonly("数据节点没有唯一缓存形状 / source point has no cache shape with the same modelId"); };
        let child_id=match cache_shape_id(cache_shape) {
            Ok(Some(id))=>id,
            Ok(None)=>return readonly("缓存形状缺少有效形状 ID / cache shape has no valid shape id"),
            Err(reason)=>return readonly(&format!("缓存形状超出安全解析边界：{reason} / cache shape exceeded the safe parse budget")),
        };
        if !used_shapes.insert(child_id) { return readonly("多个数据节点映射到同一缓存形状 / multiple source points map to one cache shape"); }
        let Some(child) = children.iter().find(|child| child.id == child_id) else { return readonly("缓存形状未被导入为可绘制子形状 / cache shape is not an imported child"); };
        let Some(tx_body) = cache_shape.el("txBody") else { return readonly("缓存形状没有简单文字体 / cache shape has no simple text body"); };
        let (cache_text, cache_span) = match simple_text(&drawing, tx_body) { Ok(Some(v)) => v, Ok(None) => return readonly("缓存形状没有可编辑文本节点 / cache shape has no editable text node"), Err(reason) => return readonly(&format!("缓存形状文字不可安全编辑：{reason}")) };
        if cache_text != source_text || child.text.as_ref().map(|t| t.plain()).unwrap_or_default() != source_text { return readonly("数据节点与缓存形状文字不一致 / source and cached shape text differ"); }
        output.push(ForeignSmartArtLabel { source_id: id, original: source_text.clone(), text: source_text, cache_child_id: child_id, data_span, cache_span });
    }
    ForeignSmartArtText::new_editable(output, data, drawing)
}

pub(super) fn prepare_foreign_text(parts: &DiagramParts) -> Result<Option<(String, Vec<u8>, String, Vec<u8>)>, String> {
    let Some(model) = &parts.foreign_text else { return Ok(None); };
    if !model.editable() { return Ok(None); }
    model.validate()?;
    let patch = |raw: &str, cache: bool| -> Result<String, String> {
        let mut edits: Vec<_> = model.labels.iter().filter_map(|label| {
            let span = if cache { label.cache_span } else { label.data_span };
            (label.text != label.original).then_some((span, label.text.as_str()))
        }).collect();
        edits.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
        let mut output = raw.to_string();
        let mut previous = raw.len();
        for (span, text) in edits {
            let (start, end) = (span.start, span.end);
            if start > end || end > raw.len() || end > previous || !raw.is_char_boundary(start) || !raw.is_char_boundary(end) { return Err("外来图示文字 XML 偏移无效 / invalid foreign diagram XML text span".into()); }
            let old = raw.get(start..end).ok_or_else(|| "外来图示文字 XML 偏移无效 / invalid foreign diagram XML text span".to_string())?;
            let replacement = if span.self_closing {
                let slash = old.rfind("/>").ok_or_else(|| "外来图示空文字节点无效 / invalid empty text node".to_string())?;
                let opening = &old[..slash];
                let name = opening.strip_prefix('<').and_then(|s|s.split_whitespace().next()).ok_or_else(|| "外来图示空文字节点无效 / invalid empty text node".to_string())?;
                format!("{}>{}</{}>", opening, xml::esc(text), name)
            } else { xml::esc(text) };
            output.replace_range(start..end, &replacement);
            previous = start;
        }
        Ok(output)
    };
    let data = patch(&model.original_data, false)?;
    let cache = patch(&model.original_cache, true)?;
    Ok(Some((parts.data.part.clone(), data.into_bytes(), parts.drawing.part.clone(), cache.into_bytes())))
}

pub(super) fn layout(pkg: &Package, parts: &DiagramParts) -> Option<Layout> {
    let layout = xml::parse(&pkg.text(&parts.layout.part)?)?;
    let unique = layout.attr("uniqueId")?;
    match unique {
        "urn:pureoffice:process" => Some(Layout::Process),
        "urn:pureoffice:hierarchy" => Some(Layout::Hierarchy),
        "urn:pureoffice:cycle" => Some(Layout::Cycle),
        _ => None,
    }
}

pub(super) fn model(pkg: &Package, parts: &DiagramParts) -> Option<SmartArt> {
    let layout = layout(pkg, parts)?;
    let mut art=SmartArt::read(&pkg.text(&parts.data.part)?,layout)?;
    if let Some(colors)=pkg.text(&parts.colors.part).and_then(|s|xml::parse(&s)) && let Some(list)=colors.find("fillClrLst") { art.colors=list.children.iter().filter(|n|n.name=="srgbClr").filter_map(|n|n.attr("val").filter(|s|s.len()==6).and_then(|s|u32::from_str_radix(s,16).ok())).collect(); }
    if let Some(style)=pkg.text(&parts.quick_style.part).and_then(|s|xml::parse(&s)) { art.style=style.attr("uniqueId").and_then(|s|s.strip_prefix("urn:pureoffice:style:")).and_then(Style::of).unwrap_or_default(); }
    Some(art)
}

fn layout_xml(layout: Layout) -> String {
    let (alg, tree) = match layout {
        Layout::Process => (
            "lin",
            r#"<dgm:forEach axis="ch" ptType="node"><dgm:layoutNode name="node"><dgm:alg type="composite"/><dgm:presOf/><dgm:layoutNode name="shape" styleLbl="node1"><dgm:alg type="sp"/><dgm:shape type="roundRect"><dgm:adjLst/></dgm:shape><dgm:presOf axis="self"/></dgm:layoutNode><dgm:layoutNode name="text"><dgm:alg type="tx"/><dgm:presOf axis="self"/></dgm:layoutNode></dgm:layoutNode></dgm:forEach>"#,
        ),
        Layout::Hierarchy => (
            "hierRoot",
            r#"<dgm:forEach axis="ch" ptType="node"><dgm:layoutNode name="node" styleLbl="node1"><dgm:alg type="composite"/><dgm:presOf/><dgm:layoutNode name="shape"><dgm:alg type="sp"/><dgm:shape type="roundRect"><dgm:adjLst/></dgm:shape><dgm:presOf axis="self"/></dgm:layoutNode><dgm:layoutNode name="text"><dgm:alg type="tx"/><dgm:presOf axis="self"/></dgm:layoutNode><dgm:forEach axis="ch" ptType="node"><dgm:layoutNode name="child"><dgm:alg type="hierChild"/><dgm:presOf/><dgm:layoutNode name="shape" styleLbl="node1"><dgm:alg type="sp"/><dgm:shape type="roundRect"><dgm:adjLst/></dgm:shape><dgm:presOf axis="self"/></dgm:layoutNode><dgm:layoutNode name="text"><dgm:alg type="tx"/><dgm:presOf axis="self"/></dgm:layoutNode></dgm:layoutNode></dgm:forEach></dgm:layoutNode></dgm:forEach>"#,
        ),
        Layout::Cycle => (
            "cycle",
            r#"<dgm:forEach axis="ch" ptType="node"><dgm:layoutNode name="node" styleLbl="node1"><dgm:alg type="composite"/><dgm:presOf/><dgm:layoutNode name="shape"><dgm:alg type="sp"/><dgm:shape type="roundRect"><dgm:adjLst/></dgm:shape><dgm:presOf axis="self"/></dgm:layoutNode><dgm:layoutNode name="text"><dgm:alg type="tx"/><dgm:presOf axis="self"/></dgm:layoutNode></dgm:layoutNode></dgm:forEach>"#,
        ),
    };
    format!(r#"<dgm:layoutDef xmlns:dgm="{DGM}" uniqueId="urn:pureoffice:{}"><dgm:title val="{}"/><dgm:desc val="PureOffice SmartArt layout"/><dgm:layoutNode name="diagram"><dgm:alg type="{alg}"/><dgm:presOf/>{tree}</dgm:layoutNode></dgm:layoutDef>"#, layout.name(), layout.name())
}

fn node_color(art:&SmartArt,i:usize) -> String { art.color(i).map(|v|format!(r#"<a:srgbClr val="{v:06X}"/>"#)).unwrap_or_else(||r#"<a:schemeClr val="accent1"/>"#.into()) }
fn text_color(art:&SmartArt,i:usize) -> String { if art.style==Style::Outline {node_color(art,i)} else {r#"<a:schemeClr val="lt1"/>"#.into()} }
fn appearance(art:&SmartArt,i:usize) -> String {
    let color=node_color(art,i); let fill=if art.style==Style::Outline {"<a:noFill/>".into()} else {format!("<a:solidFill>{color}</a:solidFill>")};
    let shadow=if art.style==Style::Shadow {r#"<a:effectLst><a:outerShdw blurRad="0" dist="35921" dir="2700000" algn="ctr" rotWithShape="0"><a:schemeClr val="dk1"><a:alpha val="18000"/></a:schemeClr></a:outerShdw></a:effectLst>"#} else {""};
    format!(r#"{fill}<a:ln w="12700"><a:solidFill>{color}</a:solidFill></a:ln>{shadow}"#)
}

fn data_xml(art: &SmartArt, drawing_rel: &str) -> String {
    let mut points = String::from(r#"<dgm:pt modelId="0" type="doc"/>"#);
    for (i, node) in art.nodes.iter().enumerate() {
        points.push_str(&format!(
            r#"<dgm:pt modelId="{}" type="node"><dgm:prSet phldr="0"/><dgm:spPr>{}</dgm:spPr><dgm:t><a:p><a:r><a:rPr lang="en-US" dirty="0"><a:solidFill>{}</a:solidFill></a:rPr><a:t>{}</a:t></a:r><a:endParaRPr lang="en-US"/></a:p></dgm:t></dgm:pt>"#,
            i + 1,
            appearance(art,i),text_color(art,i),
            xml::esc(&node.text)
        ));
    }
    let mut connections = String::new();
    for (i, node) in art.nodes.iter().enumerate() {
        let parent = node.parent.map_or(0, |p| p + 1);
        let order = art.nodes[..i].iter().filter(|n| n.parent == node.parent).count();
        let model_id = art.nodes.len() + i + 1;
        connections.push_str(&format!(r#"<dgm:cxn modelId="{model_id}" type="parOf" srcId="{parent}" destId="{}" srcOrd="{order}" destOrd="0"/>"#, i + 1));
    }
    format!(
        r#"<dgm:dataModel xmlns:dgm="{DGM}" xmlns:a="{A}" xmlns:dsp="{DSP}"><dgm:ptLst>{points}</dgm:ptLst><dgm:cxnLst>{connections}</dgm:cxnLst><dgm:extLst><a:ext uri="{DSP}"><dsp:dataModelExt relId="{drawing_rel}" minVer="{DGM}"/></a:ext></dgm:extLst></dgm:dataModel>"#
    )
}

fn style_xml(art:&SmartArt) -> String {
    format!(
        r#"<dgm:styleDef xmlns:dgm="{DGM}" xmlns:a="{A}" uniqueId="urn:pureoffice:style:{}"><dgm:title val="PureOffice"/><dgm:desc val=""/><dgm:catLst><dgm:cat type="simple" pri="1"/></dgm:catLst><dgm:styleLbl name="node1"><dgm:style><a:lnRef idx="2"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></dgm:style></dgm:styleLbl></dgm:styleDef>"#,art.style.name()
    )
}

fn colors_xml(art:&SmartArt) -> String {
    let colors=if art.colors.is_empty() {r#"<a:schemeClr val="accent1"/>"#.into()} else {art.colors.iter().map(|v|format!(r#"<a:srgbClr val="{:06X}"/>"#,v&0xFFFFFF)).collect::<String>()};
    format!(
        r#"<dgm:colorsDef xmlns:dgm="{DGM}" xmlns:a="{A}" uniqueId="urn:pureoffice:colors"><dgm:title val="PureOffice"/><dgm:desc val=""/><dgm:catLst><dgm:cat type="accent1" pri="1"/></dgm:catLst><dgm:styleLbl name="node1"><dgm:fillClrLst meth="repeat">{colors}</dgm:fillClrLst><dgm:linClrLst meth="repeat">{colors}</dgm:linClrLst><dgm:effectClrLst/><dgm:txLinClrLst/><dgm:txFillClrLst/><dgm:txEffectClrLst/></dgm:styleLbl></dgm:colorsDef>"#
    )
}

fn emu(v: f32, extent: i64) -> i64 {
    (v.clamp(0., 1.) as f64 * extent.max(1) as f64).round() as i64
}

fn connector(id: usize, from: (f32, f32), to: (f32, f32), width: i64, height: i64,color:&str) -> String {
    let (x1, y1) = (emu(from.0, width), emu(from.1, height));
    let (x2, y2) = (emu(to.0, width), emu(to.1, height));
    let (left, top) = (x1.min(x2), y1.min(y2));
    let (cx, cy) = ((x2 - x1).abs().max(1), (y2 - y1).abs().max(1));
    let flip_h = if x2 < x1 { r#" flipH="1""# } else { "" };
    let flip_v = if y2 < y1 { r#" flipV="1""# } else { "" };
    format!(
        r#"<dsp:cxnSp><dsp:nvCxnSpPr><dsp:cNvPr id="{id}" name="Connector {id}"/><dsp:cNvCxnSpPr/><dsp:nvPr/></dsp:nvCxnSpPr><dsp:spPr><a:xfrm{flip_h}{flip_v}><a:off x="{left}" y="{top}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="line"><a:avLst/></a:prstGeom><a:ln w="19050"><a:solidFill>{color}</a:solidFill></a:ln></dsp:spPr></dsp:cxnSp>"#
    )
}

fn node_shape(id: usize, text: &str, (x, y, w, h): (f32, f32, f32, f32), width: i64, height: i64,art:&SmartArt,i:usize) -> String {
    let (x, y, w, h) = (emu(x, width), emu(y, height), emu(w, width), emu(h, height));
    format!(
        r#"<dsp:sp><dsp:nvSpPr><dsp:cNvPr id="{id}" name="SmartArt Node {id}"/><dsp:cNvSpPr/><dsp:nvPr/></dsp:nvSpPr><dsp:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom>{}</dsp:spPr><dsp:style><a:lnRef idx="2"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></dsp:style><dsp:txBody><a:bodyPr wrap="square" anchor="ctr" lIns="63500" tIns="25400" rIns="63500" bIns="25400"><a:spAutoFit/></a:bodyPr><a:lstStyle/><a:p><a:pPr algn="ctr"><a:buNone/></a:pPr><a:r><a:rPr lang="en-US" sz="1800"><a:solidFill>{}</a:solidFill></a:rPr><a:t>{}</a:t></a:r><a:endParaRPr lang="en-US"/></a:p></dsp:txBody></dsp:sp>"#,
        appearance(art,i),text_color(art,i),xml::esc(text)
    )
}

fn drawing_xml(art: &SmartArt, width: i64, height: i64) -> String {
    let boxes = art.boxes();
    let edges=art.connectors();
    let mut children = String::new();
    for (i,(from,to)) in edges.iter().enumerate() {
        children.push_str(&connector(i+2,*from,*to,width,height,&node_color(art,0)));
    }
    let id = edges.len() + 2;
    for (i, node) in art.nodes.iter().enumerate() {
        if let Some(frame) = boxes.get(i) {
            children.push_str(&node_shape(id + i, &node.text, *frame, width, height,art,i));
        }
    }
    format!(
        r#"<dsp:drawing xmlns:dsp="{DSP}" xmlns:a="{A}"><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id="1" name=""/><dsp:cNvGrpSpPr/><dsp:nvPr/></dsp:nvGrpSpPr><dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{width}" cy="{height}"/><a:chOff x="0" y="0"/><a:chExt cx="{width}" cy="{height}"/></a:xfrm></dsp:grpSpPr>{children}</dsp:spTree></dsp:drawing>"#
    )
}

pub(super) fn write(pkg: &mut Package, parts: &DiagramParts, art: &SmartArt, width: i64, height: i64) {
    pkg.put(&parts.data.part, data_xml(art, &parts.drawing.rel_id), Some(DATA_CT));
    pkg.put(&parts.layout.part, layout_xml(art.layout), Some(LAYOUT_CT));
    pkg.put(&parts.quick_style.part, style_xml(art), Some(STYLE_CT));
    pkg.put(&parts.colors.part, colors_xml(art), Some(COLORS_CT));
    pkg.put(&parts.drawing.part, drawing_xml(art, width, height), Some(DRAWING_CT));
}

pub(super) fn create(pkg: &mut Package, slide: &str, art: &SmartArt, width: i64, height: i64) -> DiagramParts {
    let parts = add_parts(pkg, slide);
    write(pkg, &parts, art, width, height);
    parts
}

pub(super) fn cache_children(xml: &str, frame: (i64, i64, i64, i64), ctx: &crate::Ctx<'_>) -> Option<Vec<Shape>> {
    let root = crate::xml::parse(xml)?;
    let tree = root.path(&["spTree"])?;
    let transform = tree.path(&["grpSpPr", "xfrm"]);
    let (cx0, cy0) = transform.and_then(|n| n.el("chOff")).map(|n| (n.int("x").unwrap_or(0), n.int("y").unwrap_or(0))).unwrap_or((0, 0));
    let (cw, ch) = transform.and_then(|n| n.el("chExt")).map(|n| (n.int("cx").unwrap_or(0), n.int("cy").unwrap_or(0))).unwrap_or((frame.2, frame.3));
    if cw <= 0 || ch <= 0 { return None; }
    let (sx, sy) = (frame.2 as f64 / cw as f64, frame.3 as f64 / ch as f64);
    let children: Vec<Shape> = tree.kids.iter().filter_map(|node| crate::read_shape(node, xml, ctx))
        .filter(|shape| matches!(shape.kind, crate::Kind::Shape | crate::Kind::Other))
        .map(|mut shape| {
            shape.x = frame.0 + ((shape.x - cx0) as f64 * sx) as i64;
            shape.y = frame.1 + ((shape.y - cy0) as f64 * sy) as i64;
            shape.w = (shape.w as f64 * sx) as i64;
            shape.h = (shape.h as f64 * sy) as i64;
            shape
        }).collect();
    (!children.is_empty()).then_some(children)
}

pub(super) fn valid_parts(pkg: &Package, parts: &DiagramParts) -> bool {
    pkg.has(&parts.data.part) && pkg.has(&parts.layout.part) && pkg.has(&parts.quick_style.part) && pkg.has(&parts.colors.part) && pkg.has(&parts.drawing.part)
}

pub(super) fn frame_xml(shape: &Shape, parts: &DiagramParts) -> String {
    format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{}" name="{}"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></p:xfrm><a:graphic><a:graphicData uri="{DGM}"><dgm:relIds xmlns:dgm="{DGM}" r:dm="{}" r:lo="{}" r:qs="{}" r:cs="{}"/></a:graphicData></a:graphic></p:graphicFrame>"#,
        shape.id, xml::esc(&shape.name), shape.x, shape.y, shape.w.max(0), shape.h.max(0),
        parts.data.rel_id, parts.layout.rel_id, parts.quick_style.rel_id, parts.colors.rel_id
    )
}

#[cfg(test)]
pub(super) fn node_texts(xml: &str) -> Vec<String> {
    let Some(root) = xml::parse(xml) else { return vec![] };
    root.find("spTree").into_iter().flat_map(|tree| &tree.children).filter_map(|node| {
        (node.name == "sp").then(|| node.find("txBody").map(Node::texts)).flatten()
    }).collect()
}

#[cfg(test)]
mod foreign_walk_tests {
    use super::{find_bounded,walk,MAX_WALK_DEPTH,MAX_WALK_NODES};

    #[test]
    fn foreign_xml_walk_stops_before_depth_and_node_budgets() {
        let depth=MAX_WALK_DEPTH+2;
        let source=format!("<root>{}<target/>{}</root>","<n>".repeat(depth),"</n>".repeat(depth));
        let root=crate::xml::parse(&source).unwrap();
        let mut found=vec![];
        assert!(walk(&root,"target",&mut found).is_err());
        assert!(found.is_empty());
        assert!(find_bounded(&root,"target").is_err());

        let source=format!("<root>{}<target/></root>","<n/>".repeat(MAX_WALK_NODES));
        let root=crate::xml::parse(&source).unwrap();
        let mut found=vec![];
        assert!(walk(&root,"target",&mut found).is_err());
        assert!(found.is_empty());
        assert!(find_bounded(&root,"target").is_err());
    }
}
