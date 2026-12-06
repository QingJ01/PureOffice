use crate::smartart::{Connection, ConnectionRoute, ElbowAxis, Frame, Layout, RoutedGeometry, SmartArt,Style,MAX_ROUTE_WAYPOINTS};
use crate::{DiagramPart, DiagramParts, ForeignSmartArtLabel, ForeignSmartArtText, ForeignTextSpan, Shape};
use pureoffice_opc::xml;
use quick_xml::{Reader,events::Event};
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;
#[cfg(test)]
use pureoffice_opc::xml::Node;
use pureoffice_opc::{Package, REL, Rel, next_rel_id};
use std::collections::{HashMap,HashSet};

const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const DSP: &str = "http://schemas.microsoft.com/office/drawing/2008/diagram";
const DRAWING_REL: &str = "http://schemas.microsoft.com/office/2007/relationships/diagramDrawing";
const DATA_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml";
const LAYOUT_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml";
const STYLE_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.diagramStyle+xml";
const COLORS_CT: &str = "application/vnd.openxmlformats-officedocument.drawingml.diagramColors+xml";
const DRAWING_CT: &str = "application/vnd.ms-office.drawingml.diagramDrawing+xml";
const V2_EXT_URI: &str = "urn:pureoffice:smartart:v2";
const V3_EXT_URI: &str = "urn:pureoffice:smartart:v3";
const V4_EXT_URI: &str = "urn:pureoffice:smartart:v4";
const MAX_V3_CACHE_EXTENT:i64=1_000_000_000;
const MAX_ROUTE_SITE_SNAP_EMU:i64=2;
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const MAX_NATIVE_XML_BYTES:usize=1_048_576;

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
    let native_marked=[V2_EXT_URI,V3_EXT_URI,V4_EXT_URI].iter().any(|uri|data_xml.contains(uri)||pkg.text(&layout.part).is_some_and(|text|text.contains(uri)));
    if native_marked&&!bounded_xml_loose(&data_xml,"dgm:dataModel"){return None;}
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

fn scan_element(e:&quick_xml::events::BytesStart<'_>,empty:bool,root_name:&str,required_ns:Option<&[(&str,&str)]>,allow_optional_po:bool,validate_ns:bool,depth:&mut usize,root_seen:&mut bool,root_closed:&mut bool,nodes:&mut usize,namespaces:&mut HashMap<String,String>,v2_extensions:&mut usize,v2_models:&mut usize)->bool{
    let name_bytes=e.name();let Ok(name)=std::str::from_utf8(name_bytes.as_ref())else{return false;};
    if *depth==0{if *root_seen||*root_closed||name!=root_name{return false;}*root_seen=true;}else if *root_closed{return false;}
    let mut seen=HashSet::new();let mut attributes=HashMap::new();
    for attr in e.attributes().with_checks(true){let Ok(attr)=attr else{return false;};let Ok(key)=std::str::from_utf8(attr.key.as_ref())else{return false;};let Ok(value)=attr.unescape_value()else{return false;};if !seen.insert(key.to_string()){return false;}let value=value.into_owned();
        if let Some(prefix)=key.strip_prefix("xmlns:"){if *depth!=0||namespaces.insert(prefix.to_string(),value.clone()).is_some(){return false;}attributes.insert(key.to_string(),value);continue;}
        if key=="xmlns"{return false;}
        if let Some((prefix,_))=key.split_once(':')&&prefix!="xml"&&!namespaces.contains_key(prefix){return false;}
        attributes.insert(key.to_string(),value);
    }
    if *depth==0{
        if let Some(required_ns)=required_ns&&required_ns.iter().any(|(prefix,uri)|namespaces.get(*prefix).map(String::as_str)!=Some(*uri)){return false;}
        if validate_ns&&required_ns.is_some_and(|required_ns|namespaces.iter().any(|(prefix,uri)|!required_ns.iter().any(|(p,u)|prefix==p&&uri==u)&&!(allow_optional_po&&prefix=="po"&&(uri==V2_EXT_URI||uri==V3_EXT_URI||uri==V4_EXT_URI)))){return false;}
    }else if e.attributes().any(|attr|attr.ok().is_some_and(|attr|attr.key.as_ref().starts_with(b"xmlns"))){return false;}
    let Some((prefix,_))=name.split_once(':')else{return false;};if !namespaces.contains_key(prefix){return false;}
    *nodes+=1;if *nodes>MAX_WALK_NODES{return false;}
    if name=="dgm:ext"&&attributes.get("uri").is_some_and(|uri|uri==V2_EXT_URI||uri==V3_EXT_URI||uri==V4_EXT_URI){*v2_extensions+=1;}
    if name=="po:smartArt"{let version=match namespaces.get("po").map(String::as_str){Some(V2_EXT_URI)=>"2",Some(V3_EXT_URI)=>"3",Some(V4_EXT_URI)=>"4",_=>return false};if validate_ns&&attributes.get("version").map(String::as_str)!=Some(version){return false;}*v2_models+=1;}
    if !empty{*depth+=1;if *depth>MAX_WALK_DEPTH{return false;}}else if *depth==0{*root_closed=true;}
    true
}

fn bounded_xml(raw:&str,root_name:&str,required_ns:&[(&str,&str)],allow_optional_po:bool,require_v2:bool)->bool{
    if raw.len()>MAX_NATIVE_XML_BYTES{return false;}
    let mut reader=Reader::from_str(raw);reader.config_mut().check_end_names=true;let mut depth=0usize;let mut root_seen=false;let mut root_closed=false;let mut nodes=0usize;let mut namespaces=HashMap::new();let mut v2_extensions=0usize;let mut v2_models=0usize;
    loop{match reader.read_event(){Ok(Event::Start(e))=>if !scan_element(&e,false,root_name,Some(required_ns),allow_optional_po,true,&mut depth,&mut root_seen,&mut root_closed,&mut nodes,&mut namespaces,&mut v2_extensions,&mut v2_models){return false;},Ok(Event::Empty(e))=>if !scan_element(&e,true,root_name,Some(required_ns),allow_optional_po,true,&mut depth,&mut root_seen,&mut root_closed,&mut nodes,&mut namespaces,&mut v2_extensions,&mut v2_models){return false;},Ok(Event::End(_))=>{if depth==0{return false;}depth-=1;if depth==0{root_closed=true;}},Ok(Event::Text(text))=>{let Ok(text)=text.unescape()else{return false;};if depth==0&&!text.trim().is_empty(){return false;}},Ok(Event::CData(text))=>{let bytes:&[u8]=text.as_ref();if depth==0&&!bytes.iter().all(|byte|byte.is_ascii_whitespace()){return false;}},Ok(Event::DocType(_))=>return false,Ok(Event::Eof)=>return depth==0&&root_seen&&root_closed&&(!require_v2||(v2_extensions==1&&v2_models==1)),Ok(_)=>{},Err(_)=>return false}}
}

fn bounded_xml_loose(raw:&str,root_name:&str)->bool{
    if raw.len()>MAX_NATIVE_XML_BYTES{return false;}
    let Some((root_prefix,root_local))=root_name.split_once(':')else{return false;};let root_uri=match root_prefix{"dsp"=>DSP,"dgm"=>DGM,_=>return false};
    let mut reader=NsReader::from_str(raw);reader.config_mut().check_end_names=true;
    let mut depth=0usize;let mut root_seen=false;let mut root_closed=false;let mut nodes=0usize;
    loop{match reader.read_event(){
        Ok(Event::Start(e))=>{
            if root_closed||depth==0&&root_seen{return false;}
            let (namespace,local)=reader.resolve_element(e.name());let ResolveResult::Bound(namespace)=namespace else{return false;};
            if namespace.as_ref().is_empty()||depth==0&&(namespace.as_ref()!=root_uri.as_bytes()||local.as_ref()!=root_local.as_bytes()){return false;}
            let mut expanded_attributes=HashSet::new();
            for attr in e.attributes().with_checks(true){let Ok(attr)=attr else{return false;};let key=attr.key.as_ref();
                if key!=b"xmlns"&&!key.starts_with(b"xmlns:"){
                    let (namespace,local)=reader.resolve_attribute(attr.key);let uri=match namespace{ResolveResult::Bound(namespace)=>namespace.as_ref().to_vec(),ResolveResult::Unbound if !key.contains(&b':')=>Vec::new(),_=>return false};
                    if !expanded_attributes.insert((uri,local.as_ref().to_vec())){return false;}
                }
                if attr.unescape_value().is_err(){return false;}
            }
            root_seen=true;nodes+=1;if nodes>MAX_WALK_NODES{return false;}depth+=1;if depth>MAX_WALK_DEPTH{return false;}
        },
        Ok(Event::Empty(e))=>{
            if root_closed||depth==0&&root_seen{return false;}
            let (namespace,local)=reader.resolve_element(e.name());let ResolveResult::Bound(namespace)=namespace else{return false;};
            if namespace.as_ref().is_empty()||depth==0&&(namespace.as_ref()!=root_uri.as_bytes()||local.as_ref()!=root_local.as_bytes()){return false;}
            let mut expanded_attributes=HashSet::new();
            for attr in e.attributes().with_checks(true){let Ok(attr)=attr else{return false;};let key=attr.key.as_ref();
                if key!=b"xmlns"&&!key.starts_with(b"xmlns:"){
                    let (namespace,local)=reader.resolve_attribute(attr.key);let uri=match namespace{ResolveResult::Bound(namespace)=>namespace.as_ref().to_vec(),ResolveResult::Unbound if !key.contains(&b':')=>Vec::new(),_=>return false};
                    if !expanded_attributes.insert((uri,local.as_ref().to_vec())){return false;}
                }
                if attr.unescape_value().is_err(){return false;}
            }
            root_seen=true;nodes+=1;if nodes>MAX_WALK_NODES{return false;}
            if depth==0{root_closed=true;}
        },
        Ok(Event::End(_))=>{if depth==0{return false;}depth-=1;if depth==0{root_closed=true;}},
        Ok(Event::Text(text))=>{let Ok(text)=text.unescape()else{return false;};if depth==0&&!text.trim().is_empty(){return false;}},
        Ok(Event::CData(text))=>{let bytes:&[u8]=text.as_ref();if depth==0&&!bytes.iter().all(|byte|byte.is_ascii_whitespace()){return false;}},
        Ok(Event::DocType(_))=>return false,
        Ok(Event::Eof)=>return depth==0&&root_seen&&root_closed,
        Ok(_)=>{},Err(_)=>return false
    }}
}

fn parse_bounded(raw:&str,root_name:&str,required_ns:&[(&str,&str)],allow_optional_po:bool,require_v2:bool)->Option<xml::Node>{bounded_xml(raw,root_name,required_ns,allow_optional_po,require_v2).then(||xml::parse(raw)).flatten()}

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

fn layout_version(pkg:&Package,parts:&DiagramParts)->Option<(Layout,u8)> {
    let layout_text=pkg.text(&parts.layout.part)?;let layout = parse_bounded(&layout_text,"dgm:layoutDef",&[("dgm",DGM)],true,false)?;
    let unique = layout.attr("uniqueId")?;
    let found=match unique {
        "urn:pureoffice:process" => Some((Layout::Process,1)),
        "urn:pureoffice:hierarchy" => Some((Layout::Hierarchy,1)),
        "urn:pureoffice:cycle" => Some((Layout::Cycle,1)),
        "urn:pureoffice:smartart:v2:process" => Some((Layout::Process,2)),
        "urn:pureoffice:smartart:v2:hierarchy" => Some((Layout::Hierarchy,2)),
        "urn:pureoffice:smartart:v2:cycle" => Some((Layout::Cycle,2)),
        "urn:pureoffice:smartart:v2:list" => Some((Layout::List,2)),
        "urn:pureoffice:smartart:v2:grid" => Some((Layout::Grid,2)),
        "urn:pureoffice:smartart:v2:radial" => Some((Layout::Radial,2)),
        "urn:pureoffice:smartart:v2:pyramid" => Some((Layout::Pyramid,2)),
        "urn:pureoffice:smartart:v3:process" => Some((Layout::Process,3)),
        "urn:pureoffice:smartart:v3:hierarchy" => Some((Layout::Hierarchy,3)),
        "urn:pureoffice:smartart:v3:cycle" => Some((Layout::Cycle,3)),
        "urn:pureoffice:smartart:v3:list" => Some((Layout::List,3)),
        "urn:pureoffice:smartart:v3:grid" => Some((Layout::Grid,3)),
        "urn:pureoffice:smartart:v3:radial" => Some((Layout::Radial,3)),
        "urn:pureoffice:smartart:v3:pyramid" => Some((Layout::Pyramid,3)),
        "urn:pureoffice:smartart:v4:process" => Some((Layout::Process,4)),
        "urn:pureoffice:smartart:v4:hierarchy" => Some((Layout::Hierarchy,4)),
        "urn:pureoffice:smartart:v4:cycle" => Some((Layout::Cycle,4)),
        "urn:pureoffice:smartart:v4:list" => Some((Layout::List,4)),
        "urn:pureoffice:smartart:v4:grid" => Some((Layout::Grid,4)),
        "urn:pureoffice:smartart:v4:radial" => Some((Layout::Radial,4)),
        "urn:pureoffice:smartart:v4:pyramid" => Some((Layout::Pyramid,4)),
        _ => None,
    }?;
    if found.1==2&&layout_text!=layout_xml(found.0){return None;}
    if found.1==3&&layout_text!=layout_xml_v3(found.0){return None;}
    if found.1==4&&layout_text!=layout_xml_v4(found.0){return None;}
    if found.1==2&&matches!(found.0,Layout::List|Layout::Grid|Layout::Radial|Layout::Pyramid){let ext=layout.child("extLst")?;if ext.children.len()!=1{return None;}let item=&ext.children[0];let marker=item.child("cacheLayoutOnly")?;if item.name!="ext"||item.attr("uri")!=Some(V2_EXT_URI)||item.children.len()!=1||marker.attr("version")? != "2"||marker.attr("geometry")? != "normalized-cache"||!marker.children.is_empty()||marker.attrs.len()!=2||!attrs_allowed(marker,&["version","geometry"]){return None;}}
    if found.1==4&&matches!(found.0,Layout::List|Layout::Grid|Layout::Radial|Layout::Pyramid){let ext=layout.child("extLst")?;if ext.children.len()!=1{return None;}let item=&ext.children[0];let marker=item.child("cacheLayoutOnly")?;if item.name!="ext"||item.attr("uri")!=Some(V4_EXT_URI)||item.children.len()!=1||marker.attr("version")? != "4"||marker.attr("geometry")? != "normalized-cache"||!marker.children.is_empty()||marker.attrs.len()!=2||!attrs_allowed(marker,&["version","geometry"]){return None;}}
    Some(found)
}

pub(super) fn layout(pkg:&Package,parts:&DiagramParts)->Option<Layout>{layout_version(pkg,parts).map(|(layout,_)|layout)}

pub(super) fn opaque_v2_reason(pkg:&Package,parts:&DiagramParts)->Option<&'static str>{let layout_marked=pkg.text(&parts.layout.part).is_some_and(|text|text.contains("urn:pureoffice:smartart:v"));let data_marked=pkg.text(&parts.data.part).is_some_and(|data|data.contains("urn:pureoffice:smartart:v"));(layout_marked||data_marked).then_some("未知或损坏的自有 SmartArt 扩展，保留原部件为只读 / unsupported or malformed native SmartArt extension; preserved read-only")}

fn stable_model_id(id:u32)->String{format!("{{00000000-0000-0000-0000-{id:012X}}}")}
fn attrs_allowed(node:&xml::Node,allowed:&[&str])->bool{let mut seen=HashSet::new();node.attrs.iter().all(|(name,_)|allowed.contains(&name.as_str())&&seen.insert(name.as_str()))}
fn escape_text(text:&str)->String{xml::esc(text).replace('\r',"&#13;")}

fn collect_nodes<'a>(root:&'a xml::Node,name:&str)->Option<Vec<&'a xml::Node>>{
    let mut pending=vec![(root,0usize)];let mut found=vec![];let mut visited=0usize;
    while let Some((node,depth))=pending.pop(){
        if depth>MAX_WALK_DEPTH{return None;}
        visited+=1;
        if visited>MAX_WALK_NODES{return None;}
        if node.name==name{found.push(node);}
        if depth==MAX_WALK_DEPTH&&!node.children.is_empty(){return None;}
        if visited.saturating_add(pending.len()).saturating_add(node.children.len())>MAX_WALK_NODES{return None;}
        pending.extend(node.children.iter().rev().map(|child|(child,depth+1)));
    }
    Some(found)
}
fn integer(node:&xml::Node,key:&str)->Option<i64>{node.attr(key)?.parse().ok()}
fn near_coordinate(value:i64,total:i64,expected:f32)->bool{total>0&&value>=0&&((value as f64/total as f64)-expected as f64).abs()<=(2.0/total as f64).max(1e-6)}
fn contained_extent(offset:i64,size:i64,total:i64)->Option<i64>{if offset<0||size<=0||total<=0{return None;}let end=offset.checked_add(size)?;(end<=total).then_some(end)}

fn validate_v2_cache(raw:&str,art:&SmartArt)->Option<()>{
    let root=parse_bounded(raw,"dsp:drawing",&[("dsp",DSP),("a",A)],false,false)?;let tree=root.child("spTree")?;let children=&tree.children;if children.len()!=art.nodes.len()+art.edge_ids().len()+2||children.first()?.name!="nvGrpSpPr"||children.get(1)?.name!="grpSpPr"{return None;}
    let group=children[1].child("xfrm")?;let group_off=group.child("off")?;let ch_off=group.child("chOff")?;let group_ext=group.child("ext")?;let ch_ext=group.child("chExt")?;let total_x=integer(ch_ext,"cx")?;let total_y=integer(ch_ext,"cy")?;if total_x<=0||total_y<=0||integer(group_off,"x")?!=0||integer(group_off,"y")?!=0||integer(ch_off,"x")?!=0||integer(ch_off,"y")?!=0||integer(group_ext,"cx")?!=total_x||integer(group_ext,"cy")?!=total_y{return None;}
    let edges=art.edge_ids();let index_edges=art.edges();let connectors=art.connectors();if edges.len()!=index_edges.len()||edges.len()!=connectors.len(){return None;}
    let mut nodes=HashMap::new();let mut cached_edges=HashMap::new();let mut model_ids=HashSet::new();let mut shape_ids=HashSet::new();
    for shape in &children[2..]{let node=shape.name=="sp";if !node&&shape.name!="cxnSp"{return None;}let model_id=shape.attr("modelId")?;if model_id.is_empty()||!model_ids.insert(model_id.to_string()){return None;}let props=shape.child(if node{"nvSpPr"}else{"nvCxnSpPr"})?;let c_nv=props.child("cNvPr")?;let id=integer(c_nv,"id")?;if id<=0||!shape_ids.insert(id){return None;}let duplicate=if node{nodes.insert(model_id.to_string(),(shape,id)).is_some()}else{cached_edges.insert(model_id.to_string(),(shape,id)).is_some()};if duplicate{return None;}}
    if nodes.len()!=art.nodes.len()||cached_edges.len()!=edges.len(){return None;}
    let boxes=art.boxes();let node_shape_id=|index:usize|edges.len()+2+index;
    for (i,node) in art.nodes.iter().enumerate(){let (shape,id)=nodes.get(&stable_model_id(node.id)).copied()?;if id!=node_shape_id(i) as i64{return None;}let tx=shape.child("txBody")?;let text_nodes=collect_nodes(tx,"t")?;if text_nodes.len()!=1||tx.texts()!=node.text{return None;}let frame=*boxes.get(i)?;let xfrm=shape.child("spPr")?.child("xfrm")?;let off=xfrm.child("off")?;let ext=xfrm.child("ext")?;let x=integer(off,"x")?;let y=integer(off,"y")?;let w=integer(ext,"cx")?;let h=integer(ext,"cy")?;contained_extent(x,w,total_x)?;contained_extent(y,h,total_y)?;if !near_coordinate(x,total_x,frame.0)||!near_coordinate(y,total_y,frame.1)||!near_coordinate(w,total_x,frame.2)||!near_coordinate(h,total_y,frame.3){return None;}}
    for (i,edge) in edges.iter().enumerate(){let (shape,id)=cached_edges.get(&connection_model_id(*edge)).copied()?;if id!=i as i64+2{return None;}let (from,to)=*index_edges.get(i)?;let nv=shape.child("nvCxnSpPr")?.child("cNvCxnSpPr")?;let start=nv.child("stCxn")?;let end=nv.child("endCxn")?;if integer(start,"id")?!=node_shape_id(from) as i64||integer(end,"id")?!=node_shape_id(to) as i64||start.attr("idx")? != "0"||end.attr("idx")? != "0"{return None;}let (from,to)=*connectors.get(i)?;let xfrm=shape.child("spPr")?.child("xfrm")?;let from_x=emu(from.0,total_x);let to_x=emu(to.0,total_x);let from_y=emu(from.1,total_y);let to_y=emu(to.1,total_y);if (xfrm.attr("flipH")==Some("1"))!=(to_x<from_x)||(xfrm.attr("flipV")==Some("1"))!=(to_y<from_y){return None;}let off=xfrm.child("off")?;let ext=xfrm.child("ext")?;let x=integer(off,"x")?;let y=integer(off,"y")?;let w=integer(ext,"cx")?;let h=integer(ext,"cy")?;let expected_x=from.0.min(to.0);let expected_y=from.1.min(to.1);let expected_w=(to.0-from.0).abs();let expected_h=(to.1-from.1).abs();contained_extent(x,w,total_x)?;contained_extent(y,h,total_y)?;if !near_coordinate(x,total_x,expected_x)||!near_coordinate(y,total_y,expected_y)||!near_coordinate(w,total_x,expected_w)||!near_coordinate(h,total_y,expected_h){return None;}}
    if drawing_xml(art,total_x,total_y)!=raw{return None;}Some(())
}

fn validate_v3_cache(raw:&str,art:&SmartArt)->Option<()>{
    let root=parse_bounded(raw,"dsp:drawing",&[("dsp",DSP),("a",A)],false,false)?;let tree=root.child("spTree")?;let children=&tree.children;if children.len()!=art.nodes.len()+art.edge_ids().len()+2||children.first()?.name!="nvGrpSpPr"||children.get(1)?.name!="grpSpPr"{return None;}
    let group=children[1].child("xfrm")?;let off=group.child("off")?;let ext=group.child("ext")?;let ch_off=group.child("chOff")?;let ch_ext=group.child("chExt")?;let width=integer(ch_ext,"cx")?;let height=integer(ch_ext,"cy")?;
    if width<=0||height<=0||width>MAX_V3_CACHE_EXTENT||height>MAX_V3_CACHE_EXTENT||integer(off,"x")?!=0||integer(off,"y")?!=0||integer(ch_off,"x")?!=0||integer(ch_off,"y")?!=0||integer(ext,"cx")?!=width||integer(ext,"cy")?!=height{return None;}
    for shape in &children[2..]{if !matches!(shape.name.as_str(),"sp"|"cxnSp"){return None;}let xfrm=shape.child("spPr")?.child("xfrm")?;let off=xfrm.child("off")?;let ext=xfrm.child("ext")?;contained_extent(integer(off,"x")?,integer(ext,"cx")?,width)?;contained_extent(integer(off,"y")?,integer(ext,"cy")?,height)?;}
    (drawing_xml_v3(art,width,height).ok()?.as_str()==raw).then_some(())
}

fn validate_v4_cache(raw:&str,art:&SmartArt)->Option<()>{
    let root=parse_bounded(raw,"dsp:drawing",&[("dsp",DSP),("a",A)],false,false)?;let tree=root.child("spTree")?;let children=&tree.children;if children.len()!=art.nodes.len()+art.edge_ids().len()+2||children.first()?.name!="nvGrpSpPr"||children.get(1)?.name!="grpSpPr"{return None;}
    let group=children[1].child("xfrm")?;let off=group.child("off")?;let ext=group.child("ext")?;let ch_off=group.child("chOff")?;let ch_ext=group.child("chExt")?;let width=integer(ch_ext,"cx")?;let height=integer(ch_ext,"cy")?;
    if width<=0||height<=0||width>MAX_V3_CACHE_EXTENT||height>MAX_V3_CACHE_EXTENT||integer(off,"x")?!=0||integer(off,"y")?!=0||integer(ch_off,"x")?!=0||integer(ch_off,"y")?!=0||integer(ext,"cx")?!=width||integer(ext,"cy")?!=height{return None;}
    for shape in &children[2..]{if !matches!(shape.name.as_str(),"sp"|"cxnSp"){return None;}let xfrm=shape.child("spPr")?.child("xfrm")?;let off=xfrm.child("off")?;let ext=xfrm.child("ext")?;contained_extent(integer(off,"x")?,integer(ext,"cx")?,width)?;contained_extent(integer(off,"y")?,integer(ext,"cy")?,height)?;}
    (drawing_xml_v4(art,width,height).ok()?.as_str()==raw).then_some(())
}

fn read_native_extension(data:&str,art:&mut SmartArt,drawing_rel:&str,version:u8,namespace:&str)->Option<()> {
    let root=parse_bounded(data,"dgm:dataModel",&[("dgm",DGM),("a",A),("dsp",DSP),("po",namespace)],false,version==2)?;let ext_list=root.child("extLst")?;
    let expected_version=match version{2=>"2",3=>"3",4=>"4",_=>return None};
    if ext_list.children.len()!=2||ext_list.children.iter().any(|node|node.name!="ext"||node.attr("uri").is_none_or(|uri|uri!=namespace&&uri!=DSP)){return None;}
    let dsp=ext_list.children.iter().find(|node|node.name=="ext"&&node.attr("uri")==Some(DSP))?;if ext_list.children.iter().filter(|node|node.name=="ext"&&node.attr("uri")==Some(DSP)).count()!=1||dsp.children.len()!=1||!attrs_allowed(dsp,&["uri"]){return None;}
    let data_ext=dsp.child("dataModelExt")?;if !data_ext.children.is_empty()||!attrs_allowed(data_ext,&["relId","minVer"])||data_ext.attr("relId")?!=drawing_rel||data_ext.attr("minVer")?!=DGM{return None;}
    let ext=ext_list.children.iter().find(|node|node.name=="ext"&&node.attr("uri")==Some(namespace))?;if !attrs_allowed(ext,&["uri"])||ext.children.len()!=1{return None;}
    let model=ext.child("smartArt")?;if model.attr("version")?!=expected_version||!attrs_allowed(model,&["version","nextNodeId"]){return None;}let next=model.attr("nextNodeId")?.parse::<u32>().ok()?;
    let entries:Vec<_>=model.children.iter().filter(|node|node.name=="node").collect();if entries.len()!=art.nodes.len(){return None;}
    let points=root.find("ptLst")?;let standard:Vec<_>=points.children.iter().filter(|node|node.name=="pt"&&node.attr("type")==Some("node")).collect();if standard.len()!=art.nodes.len(){return None;}
    let mut ids=HashSet::new();
    for (ix,(entry,point)) in entries.iter().zip(&standard).enumerate(){if !entry.children.is_empty()||!attrs_allowed(entry,&["id","modelId","x","y","w","h"]){return None;}let id=entry.attr("id")?.parse::<u32>().ok()?;let model_id=entry.attr("modelId")?;if id==0||!ids.insert(id)||model_id!=stable_model_id(id)||point.attr("modelId")!=Some(model_id){return None;}
        let vals=[entry.attr("x"),entry.attr("y"),entry.attr("w"),entry.attr("h")];let count=vals.iter().filter(|v|v.is_some()).count();if count!=0&&count!=4{return None;}let frame=if count==4{Some(Frame::new(vals[0]?.parse().ok()?,vals[1]?.parse().ok()?,vals[2]?.parse().ok()?,vals[3]?.parse().ok()?))}else{None};art.nodes[ix].id=id;art.nodes[ix].frame=frame;}
    art.next_node_id=next;
    let mut lists=model.children.iter().filter(|node|node.name=="connections");art.connections=if let Some(list)=lists.next(){if lists.next().is_some()||list.children.len()>MAX_CONNECTIONS||list.children.iter().any(|node|node.name!="connection"||!node.children.is_empty()||!attrs_allowed(node,&["modelId","source","target"]))||!attrs_allowed(list,&[]){return None;}Some(list.children.iter().map(|node|{let edge=Connection{source:node.attr("source")?.parse().ok()?,target:node.attr("target")?.parse().ok()?};if node.attr("modelId")?!=connection_model_id(edge){return None;}Some(edge)}).collect::<Option<Vec<_>>>()?)}else{None};
    let route_lists=model.children.iter().filter(|node|node.name=="routes").collect::<Vec<_>>();let mut routes=Vec::new();let mut polylines=Vec::new();
    if version==3{if route_lists.len()!=1{return None;}let list=route_lists[0];if !attrs_allowed(list,&[])||list.children.is_empty()||list.children.len()>MAX_CONNECTIONS||list.children.iter().any(|node|node.name!="route"){return None;}let mut previous=None;for node in &list.children{if !node.children.is_empty()||!attrs_allowed(node,&["source","target","axis"]){return None;}let edge=Connection{source:node.attr("source")?.parse().ok()?,target:node.attr("target")?.parse().ok()?};let axis=match node.attr("axis")?{"horizontal"=>ElbowAxis::Horizontal,"vertical"=>ElbowAxis::Vertical,_=>return None};let key=(edge.source,edge.target);if previous.is_some_and(|previous|previous>=key){return None;}previous=Some(key);routes.push(ConnectionRoute{edge,axis});}}
    else if version==4{if route_lists.len()!=1{return None;}let list=route_lists[0];if !attrs_allowed(list,&[])||list.children.is_empty()||list.children.len()>MAX_CONNECTIONS{return None;}let mut previous=None;for node in &list.children{let edge=Connection{source:node.attr("source")?.parse().ok()?,target:node.attr("target")?.parse().ok()?};let key=(edge.source,edge.target);if previous.is_some_and(|previous|previous>=key){return None;}previous=Some(key);match node.name.as_str(){"route"=>{if !node.children.is_empty()||!attrs_allowed(node,&["source","target","axis"]){return None;}let axis=match node.attr("axis")?{"horizontal"=>ElbowAxis::Horizontal,"vertical"=>ElbowAxis::Vertical,_=>return None};routes.push(ConnectionRoute{edge,axis});},"polyline"=>{if !attrs_allowed(node,&["source","target"])||node.children.is_empty()||node.children.len()>MAX_ROUTE_WAYPOINTS||node.children.iter().any(|point|point.name!="point"||!point.children.is_empty()||!attrs_allowed(point,&["x","y"])) {return None;}let points=node.children.iter().map(|point|Some((point.attr("x")?.parse::<f32>().ok()?,point.attr("y")?.parse::<f32>().ok()?))).collect::<Option<Vec<_>>>()?;polylines.push(crate::smartart::ConnectionPolyline{edge,points});},_=>return None,}}if polylines.is_empty(){return None;}}
    else if !route_lists.is_empty(){return None;}
    if model.children.len()>MAX_DATA_POINTS||model.children.iter().any(|node|node.name!="node"&&node.name!="connections"&&node.name!="routes"){return None;}art.routes=routes;art.polylines=polylines;art.validate().ok()?;Some(())
}

fn read_v2_extension(data:&str,art:&mut SmartArt,drawing_rel:&str)->Option<()>{read_native_extension(data,art,drawing_rel,2,V2_EXT_URI)}
fn read_v3_extension(data:&str,art:&mut SmartArt,drawing_rel:&str)->Option<()>{read_native_extension(data,art,drawing_rel,3,V3_EXT_URI)}
fn read_v4_extension(data:&str,art:&mut SmartArt,drawing_rel:&str)->Option<()>{read_native_extension(data,art,drawing_rel,4,V4_EXT_URI)}

pub(super) fn model(pkg: &Package, parts: &DiagramParts) -> Option<SmartArt> {
    let (layout,version)=layout_version(pkg, parts)?;let data=pkg.text(&parts.data.part)?;let data_ns=match version{2=>&[("dgm",DGM),("a",A),("dsp",DSP),("po",V2_EXT_URI)][..],3=>&[("dgm",DGM),("a",A),("dsp",DSP),("po",V3_EXT_URI)][..],4=>&[("dgm",DGM),("a",A),("dsp",DSP),("po",V4_EXT_URI)][..],_=>&[("dgm",DGM),("a",A),("dsp",DSP)][..]};if !bounded_xml(&data,"dgm:dataModel",data_ns,version==1,version==2){return None;}let mut art=SmartArt::read(&data,layout)?;
    match version{1=>{let root=parse_bounded(&data,"dgm:dataModel",data_ns,true,false)?;if root.child("extLst").is_some_and(|e|e.children.iter().any(|n|n.name!="ext"||n.attr("uri")!=Some(DSP))){return None;}},2=>read_v2_extension(&data,&mut art,&parts.drawing.rel_id)?,3=>read_v3_extension(&data,&mut art,&parts.drawing.rel_id)?,4=>read_v4_extension(&data,&mut art,&parts.drawing.rel_id)?,_=>return None}
    let color_text=pkg.text(&parts.colors.part)?;let colors=parse_bounded(&color_text,"dgm:colorsDef",&[("dgm",DGM),("a",A)],false,false)?;let list=colors.find("fillClrLst")?;art.colors=list.children.iter().filter(|n|n.name=="srgbClr").filter_map(|n|n.attr("val").filter(|s|s.len()==6).and_then(|s|u32::from_str_radix(s,16).ok())).collect();
    let style_text=pkg.text(&parts.quick_style.part)?;let style=parse_bounded(&style_text,"dgm:styleDef",&[("dgm",DGM),("a",A)],false,false)?;art.style=style.attr("uniqueId")?.strip_prefix("urn:pureoffice:style:").and_then(Style::of)?;
    art.validate().ok()?;if version==2{if data_xml(&art,&parts.drawing.rel_id)!=data||style_xml(&art)!=style_text||colors_xml(&art)!=color_text{return None;}let cache=pkg.text(&parts.drawing.part)?;validate_v2_cache(&cache,&art)?;}else if version==3{if data_xml_v3(&art,&parts.drawing.rel_id)!=data||style_xml(&art)!=style_text||colors_xml(&art)!=color_text{return None;}let cache=pkg.text(&parts.drawing.part)?;validate_v3_cache(&cache,&art)?;}else if version==4{if data_xml_v4(&art,&parts.drawing.rel_id)!=data||style_xml(&art)!=style_text||colors_xml(&art)!=color_text{return None;}let cache=pkg.text(&parts.drawing.part)?;validate_v4_cache(&cache,&art)?;}Some(art)
}

fn layout_xml(layout: Layout) -> String {
    let cache_only=matches!(layout,Layout::List|Layout::Grid|Layout::Radial|Layout::Pyramid);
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
        Layout::List|Layout::Grid|Layout::Radial|Layout::Pyramid => (
            "lin",
            r#"<dgm:forEach axis="ch" ptType="node"><dgm:layoutNode name="node" styleLbl="node1"><dgm:alg type="composite"/><dgm:presOf/><dgm:layoutNode name="shape"><dgm:alg type="sp"/><dgm:shape type="roundRect"><dgm:adjLst/></dgm:shape><dgm:presOf axis="self"/></dgm:layoutNode><dgm:layoutNode name="text"><dgm:alg type="tx"/><dgm:presOf axis="self"/></dgm:layoutNode></dgm:layoutNode></dgm:forEach>"#,
        ),
    };
    let namespace=if cache_only{format!(r#" xmlns:po="{V2_EXT_URI}""#)}else{String::new()};let marker=if cache_only{format!(r#"<dgm:extLst><dgm:ext uri="{V2_EXT_URI}"><po:cacheLayoutOnly version="2" geometry="normalized-cache"/></dgm:ext></dgm:extLst>"#)}else{String::new()};
    format!(r#"<dgm:layoutDef xmlns:dgm="{DGM}"{namespace} uniqueId="urn:pureoffice:smartart:v2:{}"><dgm:title val="{}"/><dgm:desc val="PureOffice SmartArt layout"/><dgm:layoutNode name="diagram"><dgm:alg type="{alg}"/><dgm:presOf/>{tree}</dgm:layoutNode>{marker}</dgm:layoutDef>"#, layout.name(), layout.name())
}

fn node_color(art:&SmartArt,i:usize) -> String { art.color(i).map(|v|format!(r#"<a:srgbClr val="{v:06X}"/>"#)).unwrap_or_else(||r#"<a:schemeClr val="accent1"/>"#.into()) }
fn text_color(art:&SmartArt,i:usize) -> String { if art.style==Style::Outline {node_color(art,i)} else {r#"<a:schemeClr val="lt1"/>"#.into()} }
fn appearance(art:&SmartArt,i:usize) -> String {
    let color=node_color(art,i); let fill=if art.style==Style::Outline {"<a:noFill/>".into()} else {format!("<a:solidFill>{color}</a:solidFill>")};
    let shadow=if art.style==Style::Shadow {r#"<a:effectLst><a:outerShdw blurRad="0" dist="35921" dir="2700000" algn="ctr" rotWithShape="0"><a:schemeClr val="dk1"><a:alpha val="18000"/></a:schemeClr></a:outerShdw></a:effectLst>"#} else {""};
    format!(r#"{fill}<a:ln w="12700"><a:solidFill>{color}</a:solidFill></a:ln>{shadow}"#)
}

fn layout_xml_v3(layout:Layout)->String{
    let mut raw=layout_xml(layout).replace(V2_EXT_URI,V3_EXT_URI).replace("version=\"2\"","version=\"3\"");
    if !raw.contains("cacheLayoutOnly"){
        raw=raw.replace(&format!(r#"xmlns:dgm="{DGM}""#),&format!(r#"xmlns:dgm="{DGM}" xmlns:po="{V3_EXT_URI}""#));
        raw=raw.replace("</dgm:layoutDef>",&format!(r#"<dgm:extLst><dgm:ext uri="{V3_EXT_URI}"><po:cacheLayoutOnly version="3" geometry="normalized-cache"/></dgm:ext></dgm:extLst></dgm:layoutDef>"#));
    }
    raw
}

fn layout_xml_v4(layout:Layout)->String{
    let mut raw=layout_xml(layout).replace(V2_EXT_URI,V4_EXT_URI).replace("version=\"2\"","version=\"4\"");
    if !raw.contains("cacheLayoutOnly"){
        raw=raw.replace(&format!(r#"xmlns:dgm="{DGM}""#),&format!(r#"xmlns:dgm="{DGM}" xmlns:po="{V4_EXT_URI}""#));
        raw=raw.replace("</dgm:layoutDef>",&format!(r#"<dgm:extLst><dgm:ext uri="{V4_EXT_URI}"><po:cacheLayoutOnly version="4" geometry="normalized-cache"/></dgm:ext></dgm:extLst></dgm:layoutDef>"#));
    }
    raw
}

fn data_xml_with_version(art:&SmartArt,drawing_rel:&str,version:&str,namespace:&str,include_routes:bool)->String{
    let mut points = String::from(r#"<dgm:pt modelId="0" type="doc"/>"#);
    for (i, node) in art.nodes.iter().enumerate() {
        points.push_str(&format!(
            r#"<dgm:pt modelId="{}" type="node"><dgm:prSet phldr="0"/><dgm:spPr>{}</dgm:spPr><dgm:t><a:p><a:r><a:rPr lang="en-US" dirty="0"><a:solidFill>{}</a:solidFill></a:rPr><a:t>{}</a:t></a:r><a:endParaRPr lang="en-US"/></a:p></dgm:t></dgm:pt>"#,
            stable_model_id(node.id),
            appearance(art,i),text_color(art,i),
            escape_text(&node.text)
        ));
    }
    let mut connections = String::new();
    for (i, node) in art.nodes.iter().enumerate() {
        let parent = node.parent.map_or_else(||"0".into(), |p| stable_model_id(art.nodes[p].id));
        let order = art.nodes[..i].iter().filter(|n| n.parent == node.parent).count();
        let model_id = art.nodes.len() + i + 1;
        connections.push_str(&format!(r#"<dgm:cxn modelId="{model_id}" type="parOf" srcId="{parent}" destId="{}" srcOrd="{order}" destOrd="0"/>"#, stable_model_id(node.id)));
    }
    let mut ext_nodes=String::new();for node in &art.nodes {let frame=node.frame.map(|f|format!(" x=\"{}\" y=\"{}\" w=\"{}\" h=\"{}\"",f.x,f.y,f.w,f.h)).unwrap_or_default();ext_nodes.push_str(&format!(r#"<po:node id="{}" modelId="{}"{}/>"#,node.id,stable_model_id(node.id),frame));}
    let explicit=art.connections.as_ref().map(|edges|format!(r#"<po:connections>{}</po:connections>"#,edges.iter().map(|e|format!(r#"<po:connection modelId="{}" source="{}" target="{}"/>"#,connection_model_id(*e),e.source,e.target)).collect::<String>())).unwrap_or_default();
    let routes=if include_routes{routes_xml(&art.routes)}else{String::new()};
    format!(
        r#"<dgm:dataModel xmlns:dgm="{DGM}" xmlns:a="{A}" xmlns:dsp="{DSP}" xmlns:po="{namespace}"><dgm:ptLst>{points}</dgm:ptLst><dgm:cxnLst>{connections}</dgm:cxnLst><dgm:extLst><a:ext uri="{DSP}"><dsp:dataModelExt relId="{drawing_rel}" minVer="{DGM}"/></a:ext><dgm:ext uri="{namespace}"><po:smartArt version="{version}" nextNodeId="{}">{ext_nodes}{explicit}{routes}</po:smartArt></dgm:ext></dgm:extLst></dgm:dataModel>"#,
        art.next_node_id
    )
}

fn data_xml(art:&SmartArt,drawing_rel:&str)->String{data_xml_with_version(art,drawing_rel,"2",V2_EXT_URI,false)}

fn routes_xml(routes:&[ConnectionRoute])->String{
    let entries=routes.iter().map(|route|format!(r#"<po:route source="{}" target="{}" axis="{}"/>"#,route.edge.source,route.edge.target,match route.axis{ElbowAxis::Horizontal=>"horizontal",ElbowAxis::Vertical=>"vertical"})).collect::<String>();
    format!("<po:routes>{entries}</po:routes>")
}

fn data_xml_v3(art:&SmartArt,drawing_rel:&str)->String{data_xml_with_version(art,drawing_rel,"3",V3_EXT_URI,true)}

fn routes_xml_v4(art:&SmartArt)->String{
    let mut entries=art.routes.iter().map(|route|((route.edge.source,route.edge.target),format!(r#"<po:route source="{}" target="{}" axis="{}"/>"#,route.edge.source,route.edge.target,match route.axis{ElbowAxis::Horizontal=>"horizontal",ElbowAxis::Vertical=>"vertical"}))).collect::<Vec<_>>();
    for route in &art.polylines{let points=route.points.iter().map(|(x,y)|format!(r#"<po:point x="{x:?}" y="{y:?}"/>"#)).collect::<String>();entries.push(((route.edge.source,route.edge.target),format!(r#"<po:polyline source="{}" target="{}">{points}</po:polyline>"#,route.edge.source,route.edge.target)));}
    entries.sort_by_key(|(edge,_)|*edge);format!("<po:routes>{}</po:routes>",entries.into_iter().map(|(_,entry)|entry).collect::<String>())
}

fn data_xml_v4(art:&SmartArt,drawing_rel:&str)->String{
    let mut raw=data_xml_with_version(art,drawing_rel,"4",V4_EXT_URI,false);raw=raw.replace("</po:smartArt>",&format!("{}</po:smartArt>",routes_xml_v4(art)));raw
}

fn style_xml(art:&SmartArt) -> String {
    format!(
        r#"<dgm:styleDef xmlns:dgm="{DGM}" xmlns:a="{A}" uniqueId="urn:pureoffice:style:{}"><dgm:title val="PureOffice"/><dgm:desc val=""/><dgm:catLst><dgm:cat type="simple" pri="1"/></dgm:catLst><dgm:styleLbl name="node1"><dgm:style><a:lnRef idx="2"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></dgm:style></dgm:styleLbl></dgm:styleDef>"#,art.style.name()
    )
}

fn colors_xml(art:&SmartArt) -> String {
    let colors=if art.colors.is_empty() {r#"<a:schemeClr val="accent1"/>"#.into()} else {art.colors.iter().map(|v|format!(r#"<a:srgbClr val="{v:06X}"/>"#)).collect::<String>()};
    format!(
        r#"<dgm:colorsDef xmlns:dgm="{DGM}" xmlns:a="{A}" uniqueId="urn:pureoffice:colors"><dgm:title val="PureOffice"/><dgm:desc val=""/><dgm:catLst><dgm:cat type="accent1" pri="1"/></dgm:catLst><dgm:styleLbl name="node1"><dgm:fillClrLst meth="repeat">{colors}</dgm:fillClrLst><dgm:linClrLst meth="repeat">{colors}</dgm:linClrLst><dgm:effectClrLst/><dgm:txLinClrLst/><dgm:txFillClrLst/><dgm:txEffectClrLst/></dgm:styleLbl></dgm:colorsDef>"#
    )
}

fn emu(v: f32, extent: i64) -> i64 {
    (v.clamp(0., 1.) as f64 * extent.max(1) as f64).round() as i64
}

fn emu_v3(v:f32,extent:i64)->Option<i64>{if extent<=0||extent>MAX_V3_CACHE_EXTENT||!v.is_finite()||!(0.0..=1.0).contains(&v){return None;}let scaled=(v as f64)*(extent as f64);if !scaled.is_finite()||scaled<0.||scaled>extent as f64{return None;}let rounded=scaled.round();(rounded>=0.&&rounded<=extent as f64).then_some(rounded as i64)}
fn emu_v3_f64(v:f64,extent:i64)->Option<i64>{if extent<=0||extent>MAX_V3_CACHE_EXTENT||!v.is_finite()||!(0.0..=1.0).contains(&v){return None;}let scaled=v*(extent as f64);if !scaled.is_finite()||scaled<0.||scaled>extent as f64{return None;}let rounded=scaled.round();(rounded>=0.&&rounded<=extent as f64).then_some(rounded as i64)}

fn connection_model_id(edge:Connection)->String{let value=(u64::from(edge.source)<<32)|u64::from(edge.target);format!("{{00000000-0000-0000-{:04X}-{:012X}}}",(value>>48)as u16,value&0x0000_FFFF_FFFF_FFFF)}

fn connector(id: usize,model_id:&str,from_id:usize,to_id:usize, from: (f32, f32), to: (f32, f32), width: i64, height: i64,color:&str) -> String {
    let (x1, y1) = (emu(from.0, width), emu(from.1, height));
    let (x2, y2) = (emu(to.0, width), emu(to.1, height));
    let (left, top) = (x1.min(x2), y1.min(y2));
    let (cx, cy) = ((x2 - x1).abs().max(1), (y2 - y1).abs().max(1));
    let flip_h = if x2 < x1 { r#" flipH="1""# } else { "" };
    let flip_v = if y2 < y1 { r#" flipV="1""# } else { "" };
    format!(
        r#"<dsp:cxnSp modelId="{model_id}"><dsp:nvCxnSpPr><dsp:cNvPr id="{id}" name="Connector {id}"/><dsp:cNvCxnSpPr><a:stCxn id="{from_id}" idx="0"/><a:endCxn id="{to_id}" idx="0"/></dsp:cNvCxnSpPr><dsp:nvPr/></dsp:nvCxnSpPr><dsp:spPr><a:xfrm{flip_h}{flip_v}><a:off x="{left}" y="{top}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="line"><a:avLst/></a:prstGeom><a:ln w="19050"><a:solidFill>{color}</a:solidFill></a:ln></dsp:spPr></dsp:cxnSp>"#
    )
}

fn round_rect_site(frame:(f32,f32,f32,f32),idx:usize,width:i64,height:i64)->Option<(i64,i64)>{
    let (x,right)=v3_frame_axis(frame.0,frame.2,width)?;let (y,bottom)=v3_frame_axis(frame.1,frame.3,height)?;let w=right.checked_sub(x)?;let h=bottom.checked_sub(y)?;
    match idx{0=>Some((x.checked_add(w/2)?,y)),1=>Some((x,y.checked_add(h/2)?)),2=>Some((x.checked_add(w/2)?,bottom)),3=>Some((right,y.checked_add(h/2)?)),_=>None}
}

fn v3_frame_axis(start:f32,size:f32,total:i64)->Option<(i64,i64)>{
    if !start.is_finite()||!size.is_finite()||start<0.||size<=0.||start+size>1.0{return None;}
    let offset=emu_v3(start,total)?;let end=if start+size==1.0{total}else{offset.checked_add(emu_v3(size,total)?)?};
    let extent=end.checked_sub(offset)?;contained_extent(offset,extent,total)?;Some((offset,end))
}

fn v3_frame_bounds(frame:(f32,f32,f32,f32),width:i64,height:i64)->Option<(i64,i64,i64,i64)>{
    let (x,right)=v3_frame_axis(frame.0,frame.2,width)?;let (y,bottom)=v3_frame_axis(frame.1,frame.3,height)?;
    Some((x,y,right.checked_sub(x)?,bottom.checked_sub(y)?))
}

fn route_point_near(a:(i64,i64),b:(i64,i64))->bool{a.0.abs_diff(b.0)<=MAX_ROUTE_SITE_SNAP_EMU as u64&&a.1.abs_diff(b.1)<=MAX_ROUTE_SITE_SNAP_EMU as u64}

fn route_points_within_snap(model:&[(i64,i64)],cached:&[(i64,i64)])->bool{!model.is_empty()&&!cached.is_empty()&&model.iter().all(|point|cached.iter().any(|candidate|route_point_near(*point,*candidate)))&&cached.iter().all(|point|model.iter().any(|candidate|route_point_near(*point,*candidate)))}

fn snapped_route_points(geometry:RoutedGeometry,start:(i64,i64),end:(i64,i64),width:i64,height:i64)->Result<Vec<(i64,i64)>,String>{
    let model=geometry.points_f64().into_iter().map(|(x,y)|Some((emu_v3_f64(x,width)?,emu_v3_f64(y,height)?))).collect::<Option<Vec<_>>>().ok_or_else(||"SmartArt 路由几何超出 EMU 安全范围 / SmartArt route geometry exceeds the safe EMU range".to_string())?;
    if model.is_empty(){return Err("SmartArt 连接路径不能为空 / SmartArt connector path cannot be empty".into());}
    let points=geometry.integer_points(start,end).ok_or_else(||"SmartArt 路由中点溢出 / SmartArt route midpoint overflow".to_string())?;
    if points.is_empty(){return Err("SmartArt 连接路径不能为空 / SmartArt connector path cannot be empty".into());}
    if !route_points_within_snap(&model,&points){return Err("SmartArt 路由端口与共享路径相差超过 2 EMU / SmartArt route ports differ from the shared path by more than 2 EMU".into());}Ok(points)
}

fn cache_axis_bounds(min:i64,max:i64,total:i64)->Option<(i64,i64)>{if total<=0||min<0||max<min||max>total{return None;}let (offset,extent)=if min==max{if min<total{(min,1)}else{(min.checked_sub(1)?,1)}}else{(min,max.checked_sub(min)?)};contained_extent(offset,extent,total).map(|_|(offset,extent))}

fn routed_connector(id:usize,model_id:&str,from_id:usize,to_id:usize,path:&[(f32,f32)],geometry:Option<RoutedGeometry>,sites:Option<((i64,i64),(i64,i64))>,port_indices:Option<(usize,usize)>,precise_path:Option<&[(f64,f64)]>,width:i64,height:i64,color:&str)->Result<String,String>{
    if geometry.is_some()&&precise_path.is_some(){return Err("SmartArt connector cannot have two route geometries".into());}
    let (start_idx,end_idx)=port_indices.or_else(||geometry.map(|geometry|(geometry.source_site,geometry.target_site))).unwrap_or((0,0));
    let mut points=match (geometry,sites){
        (Some(geometry),Some((start,end)))=>snapped_route_points(geometry,start,end,width,height)?,
        (Some(_),None)=>return Err("SmartArt 路由端口缺失 / SmartArt route ports are missing".into()),
        (None,Some((start,end)))=>{let converted=if let Some(precise_path)=precise_path{precise_path.iter().map(|&(x,y)|Some((emu_v3_f64(x,width)?,emu_v3_f64(y,height)?))).collect::<Option<Vec<_>>>()}else{path.iter().map(|&(x,y)|Some((emu_v3(x,width)?,emu_v3(y,height)?))).collect::<Option<Vec<_>>>()};let points=converted.ok_or_else(||"SmartArt 路由几何超出 EMU 安全范围 / SmartArt route geometry exceeds the safe EMU range".to_string())?;if !points.first().is_some_and(|point|route_point_near(*point,start))||!points.last().is_some_and(|point|route_point_near(*point,end)){return Err("SmartArt 自由折线路由端口与共享路径不匹配 / SmartArt polyline ports do not match the shared path".into());}points},
        (None,None)=>path.iter().map(|&(x,y)|Some((emu_v3(x,width)?,emu_v3(y,height)?))).collect::<Option<Vec<_>>>().ok_or_else(||"SmartArt 路由几何超出 EMU 安全范围 / SmartArt route geometry exceeds the safe EMU range".to_string())?,
    };
    if points.is_empty(){return Err("SmartArt 连接路径不能为空 / SmartArt connector path cannot be empty".into());}
    points.dedup();let min_x=points.iter().map(|p|p.0).min().ok_or_else(||"SmartArt 连接路径不能为空 / SmartArt connector path cannot be empty".to_string())?;let max_x=points.iter().map(|p|p.0).max().unwrap();let min_y=points.iter().map(|p|p.1).min().unwrap();let max_y=points.iter().map(|p|p.1).max().unwrap();let (left,cx)=cache_axis_bounds(min_x,max_x,width).ok_or_else(||"SmartArt 连接缓存超出页面范围 / SmartArt connector cache exceeds the drawing bounds".to_string())?;let (top,cy)=cache_axis_bounds(min_y,max_y,height).ok_or_else(||"SmartArt 连接缓存超出页面范围 / SmartArt connector cache exceeds the drawing bounds".to_string())?;
    let mut commands=String::new();for (index,(x,y)) in points.iter().enumerate(){let x=x.checked_sub(left).ok_or_else(||"SmartArt 连接缓存坐标溢出 / SmartArt connector cache coordinate overflow".to_string())?;let y=y.checked_sub(top).ok_or_else(||"SmartArt 连接缓存坐标溢出 / SmartArt connector cache coordinate overflow".to_string())?;if index==0{commands.push_str(&format!(r#"<a:moveTo><a:pt x="{x}" y="{y}"/></a:moveTo>"#));}else{commands.push_str(&format!(r#"<a:lnTo><a:pt x="{x}" y="{y}"/></a:lnTo>"#));}}
    let visible=geometry.map(|geometry|geometry.points_f32().len()>1&&points.len()>1).unwrap_or(points.len()>1);
    let line=if visible{format!(r#"<a:ln w="19050"><a:solidFill>{color}</a:solidFill></a:ln>"#)}else{r#"<a:ln><a:noFill/></a:ln>"#.into()};
    Ok(format!(r#"<dsp:cxnSp modelId="{model_id}"><dsp:nvCxnSpPr><dsp:cNvPr id="{id}" name="Connector {id}"/><dsp:cNvCxnSpPr><a:stCxn id="{from_id}" idx="{start_idx}"/><a:endCxn id="{to_id}" idx="{end_idx}"/></dsp:cNvCxnSpPr><dsp:nvPr/></dsp:nvCxnSpPr><dsp:spPr><a:xfrm><a:off x="{left}" y="{top}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l="l" t="t" r="r" b="b"/><a:pathLst><a:path w="{cx}" h="{cy}" fill="none" stroke="1">{commands}</a:path></a:pathLst></a:custGeom>{line}</dsp:spPr></dsp:cxnSp>"#))
}

fn node_shape_emu(id:usize,model_id:&str,text:&str,(x,y,w,h):(i64,i64,i64,i64),art:&SmartArt,i:usize)->String{
    format!(
        r#"<dsp:sp modelId="{model_id}"><dsp:nvSpPr><dsp:cNvPr id="{id}" name="SmartArt Node {id}"/><dsp:cNvSpPr/><dsp:nvPr/></dsp:nvSpPr><dsp:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom>{}</dsp:spPr><dsp:style><a:lnRef idx="2"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></dsp:style><dsp:txBody><a:bodyPr wrap="square" anchor="ctr" lIns="63500" tIns="25400" rIns="63500" bIns="25400"><a:spAutoFit/></a:bodyPr><a:lstStyle/><a:p><a:pPr algn="ctr"><a:buNone/></a:pPr><a:r><a:rPr lang="en-US" sz="1800"><a:solidFill>{}</a:solidFill></a:rPr><a:t>{}</a:t></a:r><a:endParaRPr lang="en-US"/></a:p></dsp:txBody></dsp:sp>"#,
        appearance(art,i),text_color(art,i),escape_text(text)
    )
}

fn node_shape(id:usize,model_id:&str,text:&str,frame:(f32,f32,f32,f32),width:i64,height:i64,art:&SmartArt,i:usize)->String{
    let(x,y,w,h)=frame;node_shape_emu(id,model_id,text,(emu(x,width),emu(y,height),emu(w,width),emu(h,height)),art,i)
}

fn node_shape_v3(id:usize,model_id:&str,text:&str,frame:(f32,f32,f32,f32),width:i64,height:i64,art:&SmartArt,i:usize)->Result<String,String>{
    let bounds=v3_frame_bounds(frame,width,height).ok_or_else(||"SmartArt 节点尺寸无效或小于一个 EMU / SmartArt node bounds are invalid or below one EMU".to_string())?;
    Ok(node_shape_emu(id,model_id,text,bounds,art,i))
}

fn drawing_xml(art: &SmartArt, width: i64, height: i64) -> String {
    let boxes = art.boxes();
    let paths=art.connector_paths();
    let mut children = String::new();
    let edge_ids=art.edge_ids();let index_edges=art.edges();
    let node_shape_id=|index:usize|edge_ids.len()+2+index;
    for (i,((edge,(source,target)),path)) in edge_ids.iter().zip(&index_edges).zip(&paths).enumerate() {
        let (Some(from),Some(to))=(path.first().copied(),path.last().copied()) else{continue;};
        children.push_str(&connector(i+2,&connection_model_id(*edge),node_shape_id(*source),node_shape_id(*target),from,to,width,height,&node_color(art,0)));
    }
    let id = edge_ids.len() + 2;
    for (i, node) in art.nodes.iter().enumerate() {
        if let Some(frame) = boxes.get(i) {
            children.push_str(&node_shape(id + i, &stable_model_id(node.id), &node.text, *frame, width, height,art,i));
        }
    }
    format!(
        r#"<dsp:drawing xmlns:dsp="{DSP}" xmlns:a="{A}"><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id="1" name=""/><dsp:cNvGrpSpPr/><dsp:nvPr/></dsp:nvGrpSpPr><dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{width}" cy="{height}"/><a:chOff x="0" y="0"/><a:chExt cx="{width}" cy="{height}"/></a:xfrm></dsp:grpSpPr>{children}</dsp:spTree></dsp:drawing>"#
    )
}

fn drawing_xml_v3(art:&SmartArt,width:i64,height:i64)->Result<String,String>{
    if width<=0||height<=0||width>MAX_V3_CACHE_EXTENT||height>MAX_V3_CACHE_EXTENT{return Err("SmartArt 缓存尺寸超出安全 EMU 范围 / SmartArt cache extent exceeds the safe EMU range".into());}
    let boxes=art.boxes();let edges=art.edge_ids();let index_edges=art.edges();let paths=art.connector_paths();let node_shape_id=|index:usize|edges.len()+2+index;let mut children=String::new();
    for (i,((edge,(source,target)),path)) in edges.iter().zip(&index_edges).zip(&paths).enumerate(){
        let model_id=connection_model_id(*edge);let from_id=node_shape_id(*source);let to_id=node_shape_id(*target);
        let (geometry,sites)=if let Some(route)=art.routes.iter().find(|route|route.edge==*edge){let geometry=art.routed_geometry(*edge,route.axis).ok_or_else(||"SmartArt 路由端点无效 / SmartArt route endpoints are invalid".to_string())?;let from=*boxes.get(*source).ok_or_else(||"SmartArt 源节点不存在 / SmartArt source node is missing".to_string())?;let to=*boxes.get(*target).ok_or_else(||"SmartArt 目标节点不存在 / SmartArt target node is missing".to_string())?;(Some(geometry),Some((round_rect_site(from,geometry.source_site,width,height).ok_or_else(||"SmartArt 源端口溢出 / SmartArt source port overflow".to_string())?,round_rect_site(to,geometry.target_site,width,height).ok_or_else(||"SmartArt 目标端口溢出 / SmartArt target port overflow".to_string())?)))}else{(None,None)};
        children.push_str(&routed_connector(i+2,&model_id,from_id,to_id,path,geometry,sites,None,None,width,height,&node_color(art,0))?);
    }
    let id=edges.len()+2;
    for (i,node) in art.nodes.iter().enumerate(){if let Some(frame)=boxes.get(i){children.push_str(&node_shape_v3(id+i,&stable_model_id(node.id),&node.text,*frame,width,height,art,i)?);}}
    Ok(format!(r#"<dsp:drawing xmlns:dsp="{DSP}" xmlns:a="{A}"><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id="1" name=""/><dsp:cNvGrpSpPr/><dsp:nvPr/></dsp:nvGrpSpPr><dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{width}" cy="{height}"/><a:chOff x="0" y="0"/><a:chExt cx="{width}" cy="{height}"/></a:xfrm></dsp:grpSpPr>{children}</dsp:spTree></dsp:drawing>"#))
}

fn drawing_xml_v4(art:&SmartArt,width:i64,height:i64)->Result<String,String>{
    if width<=0||height<=0||width>MAX_V3_CACHE_EXTENT||height>MAX_V3_CACHE_EXTENT{return Err("SmartArt 缓存尺寸超出安全 EMU 范围 / SmartArt cache extent exceeds the safe EMU range".into());}
    let boxes=art.boxes();let edges=art.edge_ids();let index_edges=art.edges();let paths=art.connector_paths();let node_shape_id=|index:usize|edges.len()+2+index;let mut children=String::new();
    for (i,((edge,(source,target)),path)) in edges.iter().zip(&index_edges).zip(&paths).enumerate(){
        let model_id=connection_model_id(*edge);let from_id=node_shape_id(*source);let to_id=node_shape_id(*target);
        let (geometry,sites,port_indices,precise_path)=if let Some(route)=art.routes.iter().find(|route|route.edge==*edge){let geometry=art.routed_geometry(*edge,route.axis).ok_or_else(||"SmartArt 路由端点无效 / SmartArt route endpoints are invalid".to_string())?;let from=*boxes.get(*source).ok_or_else(||"SmartArt 源节点不存在 / SmartArt source node is missing".to_string())?;let to=*boxes.get(*target).ok_or_else(||"SmartArt 目标节点不存在 / SmartArt target node is missing".to_string())?;(Some(geometry),Some((round_rect_site(from,geometry.source_site,width,height).ok_or_else(||"SmartArt 源端口溢出 / SmartArt source port overflow".to_string())?,round_rect_site(to,geometry.target_site,width,height).ok_or_else(||"SmartArt 目标端口溢出 / SmartArt target port overflow".to_string())?)),None,None)}else if let Some(route)=art.polylines.iter().find(|route|route.edge==*edge){let geometry=art.polyline_geometry(*edge,&route.points).ok_or_else(||"SmartArt 自由折线路由端点无效 / SmartArt polyline endpoints are invalid".to_string())?;if geometry.points_f32().as_slice()!=path.as_slice(){return Err("SmartArt cache polyline differs from shared connector_paths".into());}let from=*boxes.get(*source).ok_or_else(||"SmartArt 源节点不存在 / SmartArt source node is missing".to_string())?;let to=*boxes.get(*target).ok_or_else(||"SmartArt 目标节点不存在 / SmartArt target node is missing".to_string())?;(None,Some((round_rect_site(from,geometry.source_site,width,height).ok_or_else(||"SmartArt 源端口溢出 / SmartArt source port overflow".to_string())?,round_rect_site(to,geometry.target_site,width,height).ok_or_else(||"SmartArt 目标端口溢出 / SmartArt target port overflow".to_string())?)),Some((geometry.source_site,geometry.target_site)),Some(geometry.points))}else{(None,None,None,None)};
        children.push_str(&routed_connector(i+2,&model_id,from_id,to_id,path,geometry,sites,port_indices,precise_path.as_deref(),width,height,&node_color(art,0))?);
    }
    let id=edges.len()+2;
    for (i,node) in art.nodes.iter().enumerate(){if let Some(frame)=boxes.get(i){children.push_str(&node_shape_v3(id+i,&stable_model_id(node.id),&node.text,*frame,width,height,art,i)?);}}
    Ok(format!(r#"<dsp:drawing xmlns:dsp="{DSP}" xmlns:a="{A}"><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id="1" name=""/><dsp:cNvGrpSpPr/><dsp:nvPr/></dsp:nvGrpSpPr><dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{width}" cy="{height}"/><a:chOff x="0" y="0"/><a:chExt cx="{width}" cy="{height}"/></a:xfrm></dsp:grpSpPr>{children}</dsp:spTree></dsp:drawing>"#))
}

struct GeneratedParts { data:String,layout:String,style:String,colors:String,drawing:String }

fn generated_parts(art:&SmartArt,drawing_rel:&str,width:i64,height:i64)->Result<GeneratedParts,String>{
    art.validate()?;
    if width<=0||height<=0{return Err("SmartArt drawing extent must be positive".into());}
    let text_bytes=art.nodes.iter().try_fold(0usize,|total,node|total.checked_add(node.text.len()).ok_or_else(||"SmartArt text size overflow".to_string()))?;
    if text_bytes>MAX_NATIVE_XML_BYTES{return Err("SmartArt node text exceeds the native XML size budget".into());}
    if art.routes.is_empty()&&art.polylines.is_empty(){for (x,y,w,h) in art.boxes(){let(x,y,w,h)=(emu(x,width),emu(y,height),emu(w,width),emu(h,height));if contained_extent(x,w,width).is_none()||contained_extent(y,h,height).is_none(){return Err("SmartArt node frame is outside the drawing extent or rounds below one EMU".into());}}}
    else{if width>MAX_V3_CACHE_EXTENT||height>MAX_V3_CACHE_EXTENT{return Err("SmartArt 缓存尺寸超过安全 EMU 上限 / SmartArt cache extent exceeds the safe EMU limit".into());}for frame in art.boxes(){if v3_frame_bounds(frame,width,height).is_none(){return Err("SmartArt 节点尺寸无效或小于一个 EMU / SmartArt node bounds are invalid or below one EMU".into());}}}
    let generated=if art.polylines.is_empty()&&art.routes.is_empty(){GeneratedParts{data:data_xml(art,drawing_rel),layout:layout_xml(art.layout),style:style_xml(art),colors:colors_xml(art),drawing:drawing_xml(art,width,height)}}else if art.polylines.is_empty(){GeneratedParts{data:data_xml_v3(art,drawing_rel),layout:layout_xml_v3(art.layout),style:style_xml(art),colors:colors_xml(art),drawing:drawing_xml_v3(art,width,height)?}}else{GeneratedParts{data:data_xml_v4(art,drawing_rel),layout:layout_xml_v4(art.layout),style:style_xml(art),colors:colors_xml(art),drawing:drawing_xml_v4(art,width,height)?}};
    for (name,raw) in [("data",generated.data.as_str()),("layout",generated.layout.as_str()),("style",generated.style.as_str()),("colors",generated.colors.as_str()),("drawing",generated.drawing.as_str())]{if raw.len()>MAX_NATIVE_XML_BYTES{return Err(format!("Generated SmartArt {name} XML exceeds the 1 MiB native limit"));}}
    let data_ns=if art.polylines.is_empty()&&art.routes.is_empty(){&[("dgm",DGM),("a",A),("dsp",DSP),("po",V2_EXT_URI)][..]}else if art.polylines.is_empty(){&[("dgm",DGM),("a",A),("dsp",DSP),("po",V3_EXT_URI)][..]}else{&[("dgm",DGM),("a",A),("dsp",DSP),("po",V4_EXT_URI)][..]};
    if !bounded_xml(&generated.data,"dgm:dataModel",data_ns,false,art.routes.is_empty()&&art.polylines.is_empty()){return Err("Generated SmartArt data XML exceeds native depth/node limits or is structurally invalid".into());}
    if !bounded_xml(&generated.layout,"dgm:layoutDef",&[("dgm",DGM)],true,false){return Err("Generated SmartArt layout XML exceeds native depth/node limits or is structurally invalid".into());}
    if !bounded_xml(&generated.style,"dgm:styleDef",&[("dgm",DGM),("a",A)],false,false){return Err("Generated SmartArt style XML exceeds native depth/node limits or is structurally invalid".into());}
    if !bounded_xml(&generated.colors,"dgm:colorsDef",&[("dgm",DGM),("a",A)],false,false){return Err("Generated SmartArt color XML exceeds native depth/node limits or is structurally invalid".into());}
    if !bounded_xml(&generated.drawing,"dsp:drawing",&[("dsp",DSP),("a",A)],false,false){return Err("Generated SmartArt drawing XML exceeds native depth/node limits or is structurally invalid".into());}
    Ok(generated)
}

fn put_generated(pkg:&mut Package,parts:&DiagramParts,generated:GeneratedParts){pkg.put(&parts.data.part,generated.data,Some(DATA_CT));pkg.put(&parts.layout.part,generated.layout,Some(LAYOUT_CT));pkg.put(&parts.quick_style.part,generated.style,Some(STYLE_CT));pkg.put(&parts.colors.part,generated.colors,Some(COLORS_CT));pkg.put(&parts.drawing.part,generated.drawing,Some(DRAWING_CT));}

pub(super) fn prepare_write(pkg:&mut Package,parts:&DiagramParts,art:&SmartArt,width:i64,height:i64)->Result<(),String>{
    let generated=generated_parts(art,&parts.drawing.rel_id,width,height)?;put_generated(pkg,parts,generated);
    let Some(reopened)=model(pkg,parts)else{return Err("Generated SmartArt parts do not pass bounded read-back validation".into());};
    if &reopened!=art{return Err("Generated SmartArt parts do not preserve the complete model".into());}Ok(())
}

pub(super) fn create(pkg: &mut Package, slide: &str, art: &SmartArt, width: i64, height: i64) -> Result<DiagramParts,String> {
    let mut candidate=pkg.clone();let parts=add_parts(&mut candidate,slide);prepare_write(&mut candidate,&parts,art,width,height)?;*pkg=candidate;
    Ok(parts)
}

pub(super) fn cache_children(xml: &str, frame: (i64, i64, i64, i64), ctx: &crate::Ctx<'_>) -> Option<Vec<Shape>> {
    if !bounded_xml_loose(xml,"dsp:drawing"){return None;}
    let root = crate::xml::parse(xml)?;
    let tree = root.path(&["spTree"])?;
    let transform = tree.path(&["grpSpPr", "xfrm"]);
    let (cx0, cy0) = transform.and_then(|n| n.el("chOff")).map(|n| (n.int("x").unwrap_or(0), n.int("y").unwrap_or(0))).unwrap_or((0, 0));
    let (cw, ch) = transform.and_then(|n| n.el("chExt")).map(|n| (n.int("cx").unwrap_or(0), n.int("cy").unwrap_or(0))).unwrap_or((frame.2, frame.3));
    if cw <= 0 || ch <= 0 { return None; }
    let (sx, sy) = (frame.2 as f64 / cw as f64, frame.3 as f64 / ch as f64);
    let children: Vec<Shape> = tree.kids.iter().filter_map(|node| crate::read_shape(node, xml, ctx))
        .filter(|shape| matches!(shape.kind, crate::Kind::Shape | crate::Kind::Group | crate::Kind::Other))
        .map(|mut shape| {
            shape.x = frame.0 + ((shape.x - cx0) as f64 * sx) as i64;
            shape.y = frame.1 + ((shape.y - cy0) as f64 * sy) as i64;
            shape.w = (shape.w as f64 * sx) as i64;
            shape.h = (shape.h as f64 * sy) as i64;
            shape
        }).collect();
    (!children.is_empty()).then_some(children)
}

pub(super) fn cache_children_strict(xml:&str,frame:(i64,i64,i64,i64),ctx:&crate::Ctx<'_>)->Result<Vec<Shape>,String>{
    if !bounded_xml_loose(xml,"dsp:drawing"){return Err("foreign cached drawing XML is malformed or exceeds limits".into());}
    let root=crate::xml::parse(xml).ok_or_else(||"foreign cached drawing XML is malformed".to_string())?;let tree=root.path(&["spTree"]).ok_or_else(||"foreign cached drawing has no shape tree".to_string())?;
    let transform=tree.path(&["grpSpPr","xfrm"]);let (cx0,cy0)=transform.and_then(|n|n.el("chOff")).map(|n|(n.int("x").unwrap_or(0),n.int("y").unwrap_or(0))).unwrap_or((0,0));let (cw,ch)=transform.and_then(|n|n.el("chExt")).map(|n|(n.int("cx").unwrap_or(0),n.int("cy").unwrap_or(0))).unwrap_or((frame.2,frame.3));
    if transform.is_some_and(|x|x.attr("rot").is_some_and(|v|v!="0")||x.attr("flipH").is_some_and(|v|!matches!(v,"0"|"false"))||x.attr("flipV").is_some_and(|v|!matches!(v,"0"|"false"))){return Err("foreign cache root group rotation or flips are unsupported".into());}
    if frame.2<=0||frame.3<=0||cw<=0||ch<=0{return Err("foreign cached drawing has invalid transform extents".into());}
    fn validate(node:&crate::xml::El)->Result<(),String>{let name=node.local();let allowed:&[&str]=match name{"drawing"=>&["spTree"],"spTree"|"grpSp"=>&["nvGrpSpPr","grpSpPr","sp","cxnSp","grpSp"],"sp"=>&["nvSpPr","spPr","style","txBody"],"cxnSp"=>&["nvCxnSpPr","spPr","style","txBody"],"nvGrpSpPr"=>&["cNvPr","cNvGrpSpPr","nvPr"],"nvSpPr"=>&["cNvPr","cNvSpPr","nvPr"],"nvCxnSpPr"=>&["cNvPr","cNvCxnSpPr","nvPr"],"cNvCxnSpPr"=>&["stCxn","endCxn"],"spPr"|"grpSpPr"=>&["xfrm","prstGeom","solidFill","noFill","gradFill","ln","effectLst"],"xfrm"=>&["off","ext","chOff","chExt"],"prstGeom"=>&["avLst"],"solidFill"|"gs"=>&["srgbClr","schemeClr"],"gradFill"=>&["gsLst","lin"],"gsLst"=>&["gs"],"ln"=>&["solidFill","noFill","tailEnd"],"tailEnd"=>&[],"effectLst"=>&["outerShdw"],"outerShdw"=>&["srgbClr","schemeClr"],"style"=>&["lnRef","fillRef","effectRef","fontRef"],"lnRef"|"fillRef"|"effectRef"|"fontRef"=>&["srgbClr","schemeClr"],"txBody"=>&["bodyPr","lstStyle","p"],"bodyPr"=>&["normAutofit"],"lstStyle"=>&["defPPr","lvl1pPr","lvl2pPr","lvl3pPr","lvl4pPr","lvl5pPr","lvl6pPr","lvl7pPr","lvl8pPr","lvl9pPr"],"p"=>&["pPr","r","endParaRPr"],"pPr"|"defPPr"|"lvl1pPr"|"lvl2pPr"|"lvl3pPr"|"lvl4pPr"|"lvl5pPr"|"lvl6pPr"|"lvl7pPr"|"lvl8pPr"|"lvl9pPr"=>&["lnSpc","spcBef","spcAft","buChar","buNone","buAutoNum","tabLst","defRPr"],"r"=>&["rPr","t"],"rPr"|"endParaRPr"=>&["solidFill","latin","ea","cs"],"normAutofit"|"off"|"ext"|"chOff"|"chExt"|"avLst"|"cNvPr"|"cNvGrpSpPr"|"cNvSpPr"|"nvPr"|"srgbClr"|"schemeClr"|"noFill"|"lin"|"headEnd"|"buChar"|"buNone"|"buAutoNum"|"tabLst"|"lnSpc"|"spcBef"|"spcAft"|"defRPr"|"latin"|"ea"|"cs"|"t"|"stCxn"|"endCxn"=>&[],other=>return Err(format!("unsupported cached drawing content '{other}'"))};
        let attrs=&node.attrs;let allowed_attrs:&[&str]=match name{"cNvPr"=>&["id","name"],"sp"|"cxnSp"=>&["modelId"],"xfrm"=>&["rot","flipH","flipV"],"off"=>&["x","y"],"ext"=>&["cx","cy"],"chOff"=>&["x","y"],"chExt"=>&["cx","cy"],"prstGeom"=>&["prst"],"bodyPr"=>&["wrap","anchor","lIns","tIns","rIns","bIns"],"ln"=>&["w"],"lnRef"|"fillRef"|"effectRef"|"fontRef"=>&["idx"],"rPr"|"endParaRPr"=>&["lang","b","i","u","sz"],"pPr"|"defPPr"|"lvl1pPr"|"lvl2pPr"|"lvl3pPr"|"lvl4pPr"|"lvl5pPr"|"lvl6pPr"|"lvl7pPr"|"lvl8pPr"|"lvl9pPr"=>&["algn","lvl"],"buChar"=>&["char"],"stCxn"|"endCxn"=>&["id","idx"],"tailEnd"=>&["type"],"srgbClr"|"schemeClr"=>&["val"],_=>&[]};if attrs.iter().any(|(attr,_)|!allowed_attrs.contains(&attr.as_str())&&!attr.starts_with("xmlns:")){return Err(format!("unsupported cached attribute on '{name}'"));}
        if name=="prstGeom"{if node.find("avLst").is_some_and(|list|!list.kids.is_empty()){return Err("cached preset geometry adjustments are not editable without loss".into());}
        if !matches!(node.attr("prst"),Some("rect"|"roundRect"|"ellipse"|"line"|"triangle"|"rtTriangle"|"parallelogram"|"trapezoid"|"diamond"|"hexagon"|"pentagon"|"chevron"|"rightArrow"|"leftArrow"|"upArrow"|"downArrow"|"flowChartProcess"|"flowChartAlternateProcess"|"flowChartTerminator"|"flowChartConnector")){return Err("unsupported cached preset geometry".into());}}
        if name=="bodyPr"&&node.attr("wrap").is_some_and(|v|v!="square"){return Err("unsupported cached text wrapping".into());}
        if matches!(name,"rPr"|"endParaRPr")&&(node.attr("b").is_some_and(|v|!matches!(v,"0"|"1"|"false"|"true"))||node.attr("i").is_some_and(|v|!matches!(v,"0"|"1"|"false"|"true"))||node.attr("u").is_some_and(|v|!matches!(v,"none"|"single"))){return Err("unsupported cached run formatting".into());}
        if matches!(name,"pPr"|"defPPr"|"lvl1pPr"|"lvl2pPr"|"lvl3pPr"|"lvl4pPr"|"lvl5pPr"|"lvl6pPr"|"lvl7pPr"|"lvl8pPr"|"lvl9pPr")&&(node.kids.iter().any(|c|matches!(c.local(),"lnSpc"|"spcBef"|"spcAft"|"buAutoNum"|"tabLst"))||node.kids.iter().find(|c|c.local()=="buChar").is_some_and(|c|c.attr("char")!=Some("•"))){return Err("unsupported cached paragraph spacing or bullet".into());}
        if name=="cNvPr"&&node.attr("hidden").is_some(){return Err("hidden cached shapes are unsupported".into());}
        if name=="cNvCxnSpPr"{let start=node.els("stCxn").next();let end=node.els("endCxn").next();if start.is_some()!=end.is_some()||node.els("stCxn").count()>1||node.els("endCxn").count()>1{return Err("partial cached connector references are unsupported".into());}for reference in [start,end].into_iter().flatten(){if reference.attr("id").and_then(|v|v.parse::<u32>().ok()).is_none_or(|id|id==0)||reference.attr("idx").and_then(|v|v.parse::<u32>().ok()).is_none(){return Err("malformed cached connector reference".into());}}}
        if name=="tailEnd"&&node.attr("type").is_some_and(|kind|kind!="triangle"){return Err("unsupported cached connector arrowhead".into());}
        if name=="solidFill"&&node.kids.len()!=1{return Err("unsupported cached solid fill".into());}
        if matches!(name,"schemeClr"|"srgbClr")&&!node.kids.is_empty(){return Err("cached color transforms are not editable without loss".into());}
        for child in &node.kids{if !allowed.contains(&child.local()){return Err(format!("unsupported cached drawing content '{}' inside '{name}'",child.local()));}validate(child)?;}Ok(())}
    validate(&root)?;let (sx,sy)=(frame.2 as f64/cw as f64,frame.3 as f64/ch as f64);
    fn convert(value:f64)->Result<i64,String>{if !value.is_finite()||value < -(MAX_V3_CACHE_EXTENT as f64)||value>MAX_V3_CACHE_EXTENT as f64{return Err("foreign cached transform overflows slide coordinates".into());}Ok(value as i64)}
    fn scale_pos(value:i64,origin:i64,scale:f64,offset:i64)->Result<i64,String>{let delta=(value as i128-origin as i128) as f64;let scaled=convert((delta*scale).round())?;(offset as i128).checked_add(scaled as i128).and_then(|v|i64::try_from(v).ok()).ok_or_else(||"foreign cached transform overflows slide coordinates".into())}
    fn scale_len(value:i64,scale:f64)->Result<i64,String>{convert((value as f64*scale).round())}
    fn scale(shape:&mut Shape,cx0:i64,cy0:i64,sx:f64,sy:f64,ox:i64,oy:i64)->Result<(),String>{shape.x=scale_pos(shape.x,cx0,sx,ox)?;shape.y=scale_pos(shape.y,cy0,sy,oy)?;shape.w=scale_len(shape.w,sx)?;shape.h=scale_len(shape.h,sy)?;if shape.w<=0||shape.h<=0{return Err("foreign cached shape has invalid geometry".into());}for child in &mut shape.children{scale(child,cx0,cy0,sx,sy,ox,oy)?;}Ok(())}
    fn complete(node:&crate::xml::El,shape:&Shape)->bool{if node.local()!="grpSp"{return true;}let children=node.kids.iter().filter(|child|matches!(child.local(),"sp"|"cxnSp"|"grpSp")).collect::<Vec<_>>();children.len()==shape.children.len()&&children.into_iter().zip(&shape.children).all(|(node,shape)|complete(node,shape))}
    let mut shapes=Vec::new();for node in &tree.kids{if matches!(node.local(),"nvGrpSpPr"|"grpSpPr"){continue;}let mut shape=crate::read_shape(node,xml,ctx).ok_or_else(||format!("unsupported cached drawing element '{}'",node.local()))?;if !complete(node,&shape){return Err("cached group contains unrepresentable child geometry".into());}scale(&mut shape,cx0,cy0,sx,sy,frame.0,frame.1)?;shapes.push(shape);}
    if shapes.is_empty(){return Err("foreign cached drawing has no editable shapes".into());}Ok(shapes)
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

#[cfg(test)]
mod native_xml_scan_tests {
    use super::{bounded_xml,MAX_NATIVE_XML_BYTES,MAX_WALK_DEPTH,MAX_WALK_NODES,DGM,A,DSP,V2_EXT_URI};

    #[test]
    fn smartart_native_xml_scan_enforces_structure_and_resource_budgets(){
        let valid=format!(r#"<dgm:dataModel xmlns:dgm="{DGM}" xmlns:a="{A}" xmlns:dsp="{DSP}" xmlns:po="{V2_EXT_URI}"><dgm:extLst><dgm:ext uri="{V2_EXT_URI}"><po:smartArt version="2"/></dgm:ext></dgm:extLst></dgm:dataModel>"#);let namespaces=[("dgm",DGM),("a",A),("dsp",DSP),("po",V2_EXT_URI)];assert!(bounded_xml(&valid,"dgm:dataModel",&namespaces,false,true));assert!(!bounded_xml(&valid.replace("version=\"2\"","version=\"3\""),"dgm:dataModel",&namespaces,false,true));assert!(!bounded_xml(&valid.replace(V2_EXT_URI,"urn:wrong"),"dgm:dataModel",&namespaces,false,true));assert!(!bounded_xml(&valid.replace("</dgm:dataModel>",&format!("</dgm:dataModel>{valid}")),"dgm:dataModel",&namespaces,false,true));
        let duplicate=valid.replace("</dgm:extLst>",&format!("<dgm:ext uri=\"{V2_EXT_URI}\"><po:smartArt version=\"2\"/></dgm:ext></dgm:extLst>"));assert!(!bounded_xml(&duplicate,"dgm:dataModel",&namespaces,false,true));let doctype=valid.replace("<dgm:dataModel","<!DOCTYPE dgm:dataModel [<!ENTITY x \"x\">]><dgm:dataModel");assert!(!bounded_xml(&doctype,"dgm:dataModel",&namespaces,false,true));
        let depth=MAX_WALK_DEPTH+2;let deep=format!(r#"<dgm:dataModel xmlns:dgm="{DGM}" xmlns:a="{A}" xmlns:dsp="{DSP}" xmlns:po="{V2_EXT_URI}"><dgm:extLst>{}<dgm:ext uri="{V2_EXT_URI}"><po:smartArt version="2"/></dgm:ext>{}</dgm:extLst></dgm:dataModel>"#,"<dgm:n>".repeat(depth),"</dgm:n>".repeat(depth));assert!(!bounded_xml(&deep,"dgm:dataModel",&namespaces,false,true));let many=format!(r#"<dgm:dataModel xmlns:dgm="{DGM}" xmlns:a="{A}" xmlns:dsp="{DSP}" xmlns:po="{V2_EXT_URI}">{}<dgm:extLst><dgm:ext uri="{V2_EXT_URI}"><po:smartArt version="2"/></dgm:ext></dgm:extLst></dgm:dataModel>"#,"<dgm:n/>".repeat(MAX_WALK_NODES));assert!(!bounded_xml(&many,"dgm:dataModel",&namespaces,false,true));assert!(!bounded_xml(&format!("{valid}{}"," ".repeat(MAX_NATIVE_XML_BYTES)),"dgm:dataModel",&namespaces,false,true));
    }
}

#[cfg(test)]
mod foreign_xml_scan_tests {
    use super::{bounded_xml_loose,MAX_NATIVE_XML_BYTES,MAX_WALK_DEPTH,MAX_WALK_NODES,DSP};

    #[test]
    fn foreign_xml_scan_keeps_root_and_resource_limits(){
        let valid=format!(r#"<dsp:drawing xmlns:dsp="{DSP}"><dsp:spTree/></dsp:drawing>"#);assert!(bounded_xml_loose(&valid,"dsp:drawing"));assert!(!bounded_xml_loose(&valid.replace(DSP,"urn:wrong"),"dsp:drawing"));
        let unbound=format!(r#"<dsp:drawing xmlns:dsp="{DSP}"><missing:sp/></dsp:drawing>"#);assert!(!bounded_xml_loose(&unbound,"dsp:drawing"));let doctype=format!(r#"<!DOCTYPE dsp:drawing [<!ENTITY x "x">]>{valid}"#);assert!(!bounded_xml_loose(&doctype,"dsp:drawing"));
        let deep=format!(r#"<dsp:drawing xmlns:dsp="{DSP}">{}</dsp:drawing>"#,"<dsp:n>".repeat(MAX_WALK_DEPTH));assert!(!bounded_xml_loose(&deep,"dsp:drawing"));let many=format!(r#"<dsp:drawing xmlns:dsp="{DSP}">{}{}</dsp:drawing>"#,"<dsp:n/>".repeat(MAX_WALK_NODES),"");assert!(!bounded_xml_loose(&many,"dsp:drawing"));assert!(!bounded_xml_loose(&format!("{valid}{}"," ".repeat(MAX_NATIVE_XML_BYTES)),"dsp:drawing"));
    }

    #[test]
    fn foreign_xml_scan_checks_namespace_rebinding_and_expanded_attribute_names(){
        let rebound=format!(r#"<dsp:drawing xmlns:dsp="{DSP}" xmlns:a="urn:outer"><dsp:sp a:value="outer"/><dsp:sp xmlns:a="urn:inner" a:value="inner"><dsp:sp a:value="inner-child"/></dsp:sp><dsp:sp a:value="outer-again"/></dsp:drawing>"#);assert!(bounded_xml_loose(&rebound,"dsp:drawing"));
        let unbound_attribute=format!(r#"<dsp:drawing xmlns:dsp="{DSP}" missing:value="x"/>"#);assert!(!bounded_xml_loose(&unbound_attribute,"dsp:drawing"));
        let duplicate_expanded=format!(r#"<dsp:drawing xmlns:dsp="{DSP}" xmlns:a="urn:duplicate" xmlns:b="urn:duplicate" a:value="one" b:value="two"/>"#);assert!(!bounded_xml_loose(&duplicate_expanded,"dsp:drawing"));
        let duplicate_qname=format!(r#"<dsp:drawing xmlns:dsp="{DSP}" xmlns:a="urn:duplicate" a:value="one" a:value="two"/>"#);assert!(!bounded_xml_loose(&duplicate_qname,"dsp:drawing"));
    }
}

#[cfg(test)]
mod v2_model_tests {
    use super::*;

    #[test]
    fn v3_routes_serialize_the_shared_model_points_and_safe_degenerate_bounds(){
        fn cached_path(raw:&str,edge:Connection)->Vec<(i64,i64)>{let root=xml::parse(raw).unwrap();let shape=root.child("spTree").unwrap().children.iter().find(|node|node.name=="cxnSp"&&node.attr("modelId")==Some(connection_model_id(edge).as_str())).unwrap();let xfrm=shape.child("spPr").unwrap().child("xfrm").unwrap();let off=xfrm.child("off").unwrap();let left=integer(off,"x").unwrap();let top=integer(off,"y").unwrap();shape.child("spPr").unwrap().child("custGeom").unwrap().child("pathLst").unwrap().child("path").unwrap().children.iter().map(|segment|{let point=segment.child("pt").unwrap();(left+integer(point,"x").unwrap(),top+integer(point,"y").unwrap())}).collect()}
        fn verify(art:&SmartArt,width:i64,height:i64)->String{
            let raw=drawing_xml_v3(art,width,height).unwrap();assert!(validate_v3_cache(&raw,art).is_some());let root=xml::parse(&raw).unwrap();
            for edge in art.edge_ids(){let cached=cached_path(&raw,edge);if let Some(route)=art.routes.iter().find(|route|route.edge==edge){let geometry=art.routed_geometry(edge,route.axis).unwrap();let model=geometry.points_f64().into_iter().map(|(x,y)|(emu_v3_f64(x,width).unwrap(),emu_v3_f64(y,height).unwrap())).collect::<Vec<_>>();assert!(route_points_within_snap(&model,&cached),"route cache differs from shared f64 geometry: {model:?} vs {cached:?}");let boxes=art.boxes();let source=art.nodes.iter().position(|node|node.id==edge.source).unwrap();let target=art.nodes.iter().position(|node|node.id==edge.target).unwrap();let start=round_rect_site(boxes[source],geometry.source_site,width,height).unwrap();let end=round_rect_site(boxes[target],geometry.target_site,width,height).unwrap();assert_eq!(cached,geometry.integer_points(start,end).unwrap());assert_eq!(cached.first().copied(),Some(start));assert_eq!(cached.last().copied(),Some(end));let connector=root.child("spTree").unwrap().children.iter().find(|node|node.name=="cxnSp"&&node.attr("modelId")==Some(connection_model_id(edge).as_str())).unwrap();let cxn=connector.child("nvCxnSpPr").unwrap().child("cNvCxnSpPr").unwrap();assert_eq!(cxn.child("stCxn").unwrap().attr("idx").unwrap().parse::<usize>().unwrap(),geometry.source_site);assert_eq!(cxn.child("endCxn").unwrap().attr("idx").unwrap().parse::<usize>().unwrap(),geometry.target_site);}else{let paths=art.connector_paths();let path=&paths[art.edge_ids().iter().position(|candidate|*candidate==edge).unwrap()];let model=path.iter().map(|&(x,y)|(emu_v3(x,width).unwrap(),emu_v3(y,height).unwrap())).collect::<Vec<_>>();assert_eq!(cached,model);}for segment in cached.windows(2){assert!(segment[0].0==segment[1].0||segment[0].1==segment[1].1,"non-orthogonal segment {segment:?}");}}
            raw
        }
        let (width,height)=(1001,1003);
        let first=Connection{source:1,target:2};let second=Connection{source:2,target:1};
        for layout in [Layout::Process,Layout::Hierarchy,Layout::Cycle,Layout::List,Layout::Grid,Layout::Radial,Layout::Pyramid]{let mut scaled=SmartArt::from_text(layout,"A\nB").unwrap();scaled.set_connections(Some(vec![first,second])).unwrap();scaled.set_node_frame(1,Frame::new(0.,0.,0.4,0.4)).unwrap();scaled.set_node_frame(2,Frame::new(0.6,0.6,0.4,0.4)).unwrap();scaled.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();scaled.set_connection_route(second,Some(ElbowAxis::Vertical)).unwrap();for (width,height) in [(1001,1003),(1003,1001),(50_000_000,50_000_000),(MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT)]{verify(&scaled,width,height);}}
        let mut art=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();art.set_connections(Some(vec![first,second])).unwrap();art.set_node_frame(1,Frame::new(0.,0.,0.4,0.4)).unwrap();art.set_node_frame(2,Frame::new(0.6,0.6,0.4,0.4)).unwrap();art.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();art.set_connection_route(second,Some(ElbowAxis::Vertical)).unwrap();
        for (width,height) in [(1001,1003),(1003,1001),(50_000_000,50_000_000),(MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT)]{verify(&art,width,height);}
        for axis in [ElbowAxis::Horizontal,ElbowAxis::Vertical]{let mut bidirectional=art.clone();bidirectional.set_connection_route(first,Some(axis)).unwrap();bidirectional.set_connection_route(second,Some(axis)).unwrap();verify(&bidirectional,width,height);}
        let mut same_horizontal=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();same_horizontal.set_connections(Some(vec![first,second])).unwrap();same_horizontal.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();same_horizontal.set_node_frame(2,Frame::new(0.6,0.1,0.2,0.2)).unwrap();same_horizontal.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();same_horizontal.set_connection_route(second,Some(ElbowAxis::Horizontal)).unwrap();let raw=verify(&same_horizontal,width,height);assert_eq!(cached_path(&raw,first).len(),3,"same-axis middle bend should merge");
        let mut same_vertical=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();same_vertical.set_connections(Some(vec![first,second])).unwrap();same_vertical.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();same_vertical.set_node_frame(2,Frame::new(0.1,0.6,0.2,0.2)).unwrap();same_vertical.set_connection_route(first,Some(ElbowAxis::Vertical)).unwrap();same_vertical.set_connection_route(second,Some(ElbowAxis::Vertical)).unwrap();let raw=verify(&same_vertical,width,height);assert_eq!(cached_path(&raw,first).len(),3,"same-axis middle bend should merge");
        let mut merged=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();merged.set_connections(Some(vec![first])).unwrap();merged.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();merged.set_node_frame(2,Frame::new(0.3,0.5,0.2,0.2)).unwrap();merged.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();let raw=verify(&merged,width,height);let merged_path=cached_path(&raw,first);assert_eq!(merged_path.len(),2,"touching horizontal ports should merge the horizontal bends");assert!(merged_path.iter().all(|point|point.0==merged_path[0].0));
        let mut touching=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();touching.set_connections(Some(vec![first])).unwrap();touching.set_node_frame(1,Frame::new(0.1,0.2,0.2,0.2)).unwrap();touching.set_node_frame(2,Frame::new(0.3,0.2,0.2,0.2)).unwrap();touching.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();let cache=verify(&touching,width,height);let geometry=touching.routed_geometry(first,ElbowAxis::Horizontal).unwrap();let boxes=touching.boxes();let start=round_rect_site(boxes[0],geometry.source_site,width,height).unwrap();let end=round_rect_site(boxes[1],geometry.target_site,width,height).unwrap();let points=cached_path(&cache,first);let model=geometry.points_f64().into_iter().map(|(x,y)|(emu_v3_f64(x,width).unwrap(),emu_v3_f64(y,height).unwrap())).collect::<Vec<_>>();assert_eq!(points,geometry.integer_points(start,end).unwrap());assert!(route_points_within_snap(&model,&points));assert_eq!(points.first().copied(),Some(start));assert_eq!(points.last().copied(),Some(end));let root=xml::parse(&cache).unwrap();let cxn=root.child("spTree").unwrap().children.iter().find(|node|node.name=="cxnSp").unwrap();assert!(cxn.child("spPr").unwrap().child("ln").unwrap().child("noFill").is_some());
        let tiny=Connection{source:1,target:2};let mut collapsed=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();collapsed.set_connections(Some(vec![tiny])).unwrap();collapsed.set_node_frame(1,Frame::new(0.5,0.5,0.000000001,0.000000001)).unwrap();collapsed.set_node_frame(2,Frame::new(0.5,0.5,0.000000001,0.000000001)).unwrap();collapsed.set_connection_route(tiny,Some(ElbowAxis::Horizontal)).unwrap();let geometry=collapsed.routed_geometry(tiny,ElbowAxis::Horizontal).unwrap();assert_eq!(geometry.points_f32().len(),1);assert!(geometry.points_f64().iter().any(|point|*point!=geometry.points_f64()[0]));assert_eq!(collapsed.connector_paths()[0].len(),1);let cache=verify(&collapsed,MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT);let points=cached_path(&cache,tiny);let boxes=collapsed.boxes();let start=round_rect_site(boxes[0],geometry.source_site,MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT).unwrap();let end=round_rect_site(boxes[1],geometry.target_site,MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT).unwrap();assert_eq!(points,geometry.integer_points(start,end).unwrap());assert!(points.len()>1);let root=xml::parse(&cache).unwrap();let cxn=root.child("spTree").unwrap().children.iter().find(|node|node.name=="cxnSp").unwrap();assert!(cxn.child("spPr").unwrap().child("ln").unwrap().child("noFill").is_some());
        let mut exact=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();exact.set_connections(Some(vec![first])).unwrap();exact.set_node_frame(1,Frame::new(0.125,0.2,0.25,0.2)).unwrap();exact.set_node_frame(2,Frame::new(0.375,0.2,0.25,0.2)).unwrap();exact.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();let geometry=exact.routed_geometry(first,ElbowAxis::Horizontal).unwrap();assert!(geometry.points_f64().windows(2).all(|pair|pair[0]==pair[1]));let cache=verify(&exact,MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT);assert_eq!(cached_path(&cache,first).len(),1);let root=xml::parse(&cache).unwrap();let cxn=root.child("spTree").unwrap().children.iter().find(|node|node.name=="cxnSp").unwrap();assert!(cxn.child("spPr").unwrap().child("ln").unwrap().child("noFill").is_some());
    }

    #[test]
    fn v4_polyline_cache_uses_shared_points_and_border_ports(){
        let edge=Connection{source:1,target:2};let mut art=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();art.set_connections(Some(vec![edge])).unwrap();art.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.7,0.6,0.2,0.2)).unwrap();art.set_connection_waypoints(edge,vec![(0.4,0.32),(0.6,0.66)]).unwrap();let path=art.connector_paths()[0].clone();let geometry=art.polyline_geometry(edge,&art.polylines[0].points).unwrap();assert_eq!(geometry.points_f32(),path);let raw=drawing_xml_v4(&art,MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT).unwrap();assert!(validate_v4_cache(&raw,&art).is_some());let root=xml::parse(&raw).unwrap();let connector=root.child("spTree").unwrap().children.iter().find(|node|node.name=="cxnSp").unwrap();let connection=connector.child("nvCxnSpPr").unwrap().child("cNvCxnSpPr").unwrap();assert_eq!(connection.child("stCxn").unwrap().attr("idx"),Some("3"));assert_eq!(connection.child("endCxn").unwrap().attr("idx"),Some("1"));let xfrm=connector.child("spPr").unwrap().child("xfrm").unwrap();let left=integer(xfrm.child("off").unwrap(),"x").unwrap();let top=integer(xfrm.child("off").unwrap(),"y").unwrap();let cached=connector.child("spPr").unwrap().child("custGeom").unwrap().child("pathLst").unwrap().child("path").unwrap().children.iter().map(|segment|{let point=segment.child("pt").unwrap();(left+integer(point,"x").unwrap(),top+integer(point,"y").unwrap())}).collect::<Vec<_>>();let shared=geometry.points.iter().map(|&(x,y)|(emu_v3_f64(x,MAX_V3_CACHE_EXTENT).unwrap(),emu_v3_f64(y,MAX_V3_CACHE_EXTENT).unwrap())).collect::<Vec<_>>();assert_eq!(cached,shared);let boxes=art.boxes();assert!(route_point_near(cached[0],round_rect_site(boxes[0],geometry.source_site,MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT).unwrap()));assert!(route_point_near(*cached.last().unwrap(),round_rect_site(boxes[1],geometry.target_site,MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT).unwrap()));
    }

    #[test]
    fn v3_round_rect_sites_cover_all_directions_and_id_ties(){
        fn sites(art:&SmartArt,edge:Connection,axis:ElbowAxis)->(usize,usize){let geometry=art.routed_geometry(edge,axis).unwrap();(geometry.source_site,geometry.target_site)}
        let mut art=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();let edge=Connection{source:1,target:2};
        art.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.6,0.6,0.2,0.2)).unwrap();assert_eq!(sites(&art,edge,ElbowAxis::Horizontal),(3,1));assert_eq!(sites(&art,edge,ElbowAxis::Vertical),(2,0));
        art.set_node_frame(1,Frame::new(0.6,0.6,0.2,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.1,0.1,0.2,0.2)).unwrap();assert_eq!(sites(&art,edge,ElbowAxis::Horizontal),(1,3));assert_eq!(sites(&art,edge,ElbowAxis::Vertical),(0,2));
        art.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.1,0.7,0.2,0.2)).unwrap();assert_eq!(sites(&art,edge,ElbowAxis::Horizontal),(3,1));assert_eq!(sites(&art,Connection{source:2,target:1},ElbowAxis::Horizontal),(1,3));
        art.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.7,0.1,0.2,0.2)).unwrap();assert_eq!(sites(&art,edge,ElbowAxis::Vertical),(2,0));assert_eq!(sites(&art,Connection{source:2,target:1},ElbowAxis::Vertical),(0,2));
        let reverse=Connection{source:2,target:1};let mut near=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();near.set_connections(Some(vec![edge,reverse])).unwrap();near.set_node_frame(1,Frame::new(0.2,0.2,0.2,0.2)).unwrap();near.set_node_frame(2,Frame::new(0.20000003,0.20000003,0.2,0.2)).unwrap();near.set_connection_route(edge,Some(ElbowAxis::Horizontal)).unwrap();near.set_connection_route(reverse,Some(ElbowAxis::Horizontal)).unwrap();assert_eq!(sites(&near,edge,ElbowAxis::Horizontal),(3,1));assert_eq!(sites(&near,reverse,ElbowAxis::Horizontal),(1,3));near.set_connection_route(edge,Some(ElbowAxis::Vertical)).unwrap();near.set_connection_route(reverse,Some(ElbowAxis::Vertical)).unwrap();assert_eq!(sites(&near,edge,ElbowAxis::Vertical),(2,0));assert_eq!(sites(&near,reverse,ElbowAxis::Vertical),(0,2));
    }

    #[test]
    fn v3_f32_collapsed_routes_keep_exact_ports_and_cache(){
        fn cached_path(raw:&str,edge:Connection)->Vec<(i64,i64)>{let root=xml::parse(raw).unwrap();let shape=root.child("spTree").unwrap().children.iter().find(|node|node.name=="cxnSp"&&node.attr("modelId")==Some(connection_model_id(edge).as_str())).unwrap();let xfrm=shape.child("spPr").unwrap().child("xfrm").unwrap();let off=xfrm.child("off").unwrap();let left=integer(off,"x").unwrap();let top=integer(off,"y").unwrap();shape.child("spPr").unwrap().child("custGeom").unwrap().child("pathLst").unwrap().child("path").unwrap().children.iter().map(|segment|{let point=segment.child("pt").unwrap();(left+integer(point,"x").unwrap(),top+integer(point,"y").unwrap())}).collect()}
        fn check(art:&SmartArt,edge:Connection,axis:ElbowAxis,width:i64,height:i64)->(String,Vec<(i64,i64)>){
            let geometry=art.routed_geometry(edge,axis).unwrap();let boxes=art.boxes();let source=art.nodes.iter().position(|node|node.id==edge.source).unwrap();assert!(round_rect_site(boxes[source],geometry.source_site,width,height).is_some(),"source={:?} site={} size={width}x{height}",boxes[source],geometry.source_site);
            let raw=drawing_xml_v3(art,width,height).unwrap_or_else(|error|panic!("{width}x{height} {axis:?} {edge:?}: {error}"));let geometry=art.routed_geometry(edge,axis).unwrap();let cached=cached_path(&raw,edge);let shared=geometry.points_f64().into_iter().map(|(x,y)|(emu_v3_f64(x,width).unwrap(),emu_v3_f64(y,height).unwrap())).collect::<Vec<_>>();assert!(route_points_within_snap(&shared,&cached));let boxes=art.boxes();let source=art.nodes.iter().position(|node|node.id==edge.source).unwrap();let target=art.nodes.iter().position(|node|node.id==edge.target).unwrap();let start=round_rect_site(boxes[source],geometry.source_site,width,height).unwrap();let end=round_rect_site(boxes[target],geometry.target_site,width,height).unwrap();assert_eq!(cached,geometry.integer_points(start,end).unwrap());assert_eq!(cached.first().copied(),Some(start));if cached.len()>1{assert_eq!(cached.last().copied(),Some(end));}for segment in cached.windows(2){assert!(segment[0].0==segment[1].0||segment[0].1==segment[1].1);}
            let root=xml::parse(&raw).unwrap();let connector=root.child("spTree").unwrap().children.iter().find(|node|node.name=="cxnSp"&&node.attr("modelId")==Some(connection_model_id(edge).as_str())).unwrap();let cxn=connector.child("nvCxnSpPr").unwrap().child("cNvCxnSpPr").unwrap();assert_eq!(cxn.child("stCxn").unwrap().attr("idx").unwrap().parse::<usize>().unwrap(),geometry.source_site);assert_eq!(cxn.child("endCxn").unwrap().attr("idx").unwrap().parse::<usize>().unwrap(),geometry.target_site);let no_fill=connector.child("spPr").unwrap().child("ln").unwrap().child("noFill").is_some();assert_eq!(no_fill,geometry.points_f32().len()==1);(raw,cached)
        }
        fn save_twice(art:SmartArt,routes:&[(Connection,ElbowAxis)]){
            fn snapshot(p:&crate::Presentation,id:u32)->Vec<Vec<u8>>{let shape=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let parts=shape.diagram_parts.as_ref().unwrap();[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing].iter().map(|part|p.pkg.get(&part.part).unwrap().to_vec()).collect()}
            let frames=art.nodes.iter().filter_map(|node|node.frame.map(|frame|(node.id,frame))).collect::<Vec<_>>();let mut seed=art;seed.routes.clear();for node in &mut seed.nodes{node.frame=None;}let mut p=crate::Presentation::new();let id=p.add_smart_art(0,seed).unwrap();let shape=p.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap();shape.w=MAX_V3_CACHE_EXTENT;shape.h=MAX_V3_CACHE_EXTENT;for (node,frame) in frames{shape.smart_art.as_mut().unwrap().set_node_frame(node,frame).unwrap();}for &(edge,axis) in routes{shape.smart_art.as_mut().unwrap().set_connection_route(edge,Some(axis)).unwrap();}
            let first_raw=p.save().unwrap();let mut first=crate::Presentation::open(&first_raw).unwrap();let shape=first.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let model=shape.smart_art.as_ref().unwrap();let parts=shape.diagram_parts.as_ref().unwrap();let cache=first.pkg.text(&parts.drawing.part).unwrap();assert!(validate_v3_cache(&cache,model).is_some());let root=xml::parse(&cache).unwrap();
            for &(edge,axis) in routes{
                let geometry=model.routed_geometry(edge,axis).unwrap();let boxes=model.boxes();let source=model.nodes.iter().position(|node|node.id==edge.source).unwrap();let target=model.nodes.iter().position(|node|node.id==edge.target).unwrap();let start=round_rect_site(boxes[source],geometry.source_site,MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT).unwrap();let end=round_rect_site(boxes[target],geometry.target_site,MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT).unwrap();let cached=cached_path(&cache,edge);let shared=geometry.points_f64().into_iter().map(|(x,y)|(emu_v3_f64(x,MAX_V3_CACHE_EXTENT).unwrap(),emu_v3_f64(y,MAX_V3_CACHE_EXTENT).unwrap())).collect::<Vec<_>>();
                assert!(route_points_within_snap(&shared,&cached),"{edge:?} {axis:?} shared={shared:?} cached={cached:?} boxes={boxes:?}");assert_eq!(cached,geometry.integer_points(start,end).unwrap());assert_eq!(cached.first().copied(),Some(start));assert_eq!(cached.last().copied(),Some(end));for segment in cached.windows(2){assert!(segment[0].0==segment[1].0||segment[0].1==segment[1].1);}
                let connector=root.child("spTree").unwrap().children.iter().find(|node|node.name=="cxnSp"&&node.attr("modelId")==Some(connection_model_id(edge).as_str())).unwrap();let cxn=connector.child("nvCxnSpPr").unwrap().child("cNvCxnSpPr").unwrap();assert_eq!(cxn.child("stCxn").unwrap().attr("idx").unwrap().parse::<usize>().unwrap(),geometry.source_site);assert_eq!(cxn.child("endCxn").unwrap().attr("idx").unwrap().parse::<usize>().unwrap(),geometry.target_site);assert!(connector.child("spPr").unwrap().child("ln").unwrap().child("noFill").is_some());
            }
            let first_parts=snapshot(&first,id);let second_raw=first.save().unwrap();let second=crate::Presentation::open(&second_raw).unwrap();assert_eq!(snapshot(&second,id),first_parts);
        }
        let edge=Connection{source:1,target:2};let mut touching=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();touching.set_connections(Some(vec![edge])).unwrap();touching.set_node_frame(1,Frame::new(0.1,0.2,0.2,0.2)).unwrap();touching.set_node_frame(2,Frame::new(0.3,0.2,0.2,0.2)).unwrap();touching.set_connection_route(edge,Some(ElbowAxis::Horizontal)).unwrap();
        for (width,height) in [(1001,1003),(1003,1001),(50_000_000,50_000_000),(MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT)]{let(_,cached)=check(&touching,edge,ElbowAxis::Horizontal,width,height);if width==MAX_V3_CACHE_EXTENT{assert!(cached.len()>1);}}save_twice(touching.clone(),&[(edge,ElbowAxis::Horizontal)]);
        let forward=edge;let reverse=Connection{source:2,target:1};let mut tiny=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();tiny.set_connections(Some(vec![forward,reverse])).unwrap();tiny.set_node_frame(1,Frame::new(0.5,0.5,0.00000001,0.00000001)).unwrap();tiny.set_node_frame(2,Frame::new(0.5,0.5,0.00000001,0.00000001)).unwrap();
        for axis in [ElbowAxis::Horizontal,ElbowAxis::Vertical]{tiny.set_connection_route(forward,Some(axis)).unwrap();tiny.set_connection_route(reverse,Some(axis)).unwrap();for (width,height) in [(100_000_000,100_000_000),(200_000_000,200_000_000),(MAX_V3_CACHE_EXTENT,MAX_V3_CACHE_EXTENT)]{let(_,forward_cache)=check(&tiny,forward,axis,width,height);let(_,reverse_cache)=check(&tiny,reverse,axis,width,height);if width==MAX_V3_CACHE_EXTENT{assert!(forward_cache.len()>1);assert!(reverse_cache.len()>1);}}save_twice(tiny.clone(),&[(forward,axis),(reverse,axis)]);}
    }

    #[test]
    fn process_18_node_horizontal_50m_route_saves_twice(){
        fn cached_path(raw:&str,edge:Connection)->Vec<(i64,i64)>{let root=xml::parse(raw).unwrap();let shape=root.child("spTree").unwrap().children.iter().find(|node|node.name=="cxnSp"&&node.attr("modelId")==Some(connection_model_id(edge).as_str())).unwrap();let xfrm=shape.child("spPr").unwrap().child("xfrm").unwrap();let off=xfrm.child("off").unwrap();let left=integer(off,"x").unwrap();let top=integer(off,"y").unwrap();shape.child("spPr").unwrap().child("custGeom").unwrap().child("pathLst").unwrap().child("path").unwrap().children.iter().map(|segment|{let point=segment.child("pt").unwrap();(left+integer(point,"x").unwrap(),top+integer(point,"y").unwrap())}).collect()}
        fn snapshot(p:&crate::Presentation,id:u32)->Vec<Vec<u8>>{let shape=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let parts=shape.diagram_parts.as_ref().unwrap();[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing].iter().map(|part|p.pkg.get(&part.part).unwrap().to_vec()).collect()}
        let text=(1..=18).map(|id|format!("N{id}")).collect::<Vec<_>>().join("\n");let art=SmartArt::from_text(Layout::Process,&text).unwrap();let edge=Connection{source:12,target:13};let (width,height)=(50_000_000,50_000_000);let mut p=crate::Presentation::new();let id=p.add_smart_art(0,art).unwrap();let shape=p.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap();shape.w=width;shape.h=height;shape.smart_art.as_mut().unwrap().set_connection_route(edge,Some(ElbowAxis::Horizontal)).unwrap();
        let first_raw=p.save().unwrap();let mut first=crate::Presentation::open(&first_raw).unwrap();let shape=first.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let geometry=shape.smart_art.as_ref().unwrap().routed_geometry(edge,ElbowAxis::Horizontal).unwrap();let parts=shape.diagram_parts.as_ref().unwrap();let cache=first.pkg.text(&parts.drawing.part).unwrap();let cached=cached_path(&cache,edge);let (source,target)=(shape.smart_art.as_ref().unwrap().nodes.iter().position(|node|node.id==edge.source).unwrap(),shape.smart_art.as_ref().unwrap().nodes.iter().position(|node|node.id==edge.target).unwrap());let boxes=shape.smart_art.as_ref().unwrap().boxes();let start=round_rect_site(boxes[source],geometry.source_site,width,height).unwrap();let end=round_rect_site(boxes[target],geometry.target_site,width,height).unwrap();let midpoint=start.0.checked_add(end.0).unwrap().checked_div(2).unwrap();assert_eq!((geometry.source_site,geometry.target_site),(3,1));assert_eq!(cached.first().copied(),Some(start));assert_eq!(cached.last().copied(),Some(end));assert!(cached.iter().all(|point|point.0==midpoint||*point==start||*point==end));for segment in cached.windows(2){assert!(segment[0].0==segment[1].0||segment[0].1==segment[1].1,"non-orthogonal segment {segment:?}");}
        let shared=geometry.points_f64().into_iter().map(|(x,y)|(emu_v3_f64(x,width).unwrap(),emu_v3_f64(y,height).unwrap())).collect::<Vec<_>>();assert!(route_points_within_snap(&shared,&cached),"cache must remain within 2 EMU of shared f64 geometry");let first_parts=snapshot(&first,id);let second_raw=first.save().unwrap();let second=crate::Presentation::open(&second_raw).unwrap();assert_eq!(snapshot(&second,id),first_parts);assert_eq!(second.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art.as_ref().unwrap().routes,vec![ConnectionRoute{edge,axis:ElbowAxis::Horizontal}]);
    }

    #[test]
    fn smartart_v2_generated_model_and_cache_stay_consistent(){
        fn check(art:SmartArt){let mut p=crate::Presentation::new();let id=p.add_smart_art(0,art.clone()).unwrap();let shape=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let parts=shape.diagram_parts.as_ref().unwrap();let raw=p.pkg.text(&parts.layout.part).unwrap();let parsed=parse_bounded(&raw,"dgm:layoutDef",&[("dgm",DGM)],true,false).unwrap_or_else(||panic!("layout XML rejected: {raw}"));assert_eq!(raw,layout_xml(art.layout),"layout canonical XML");assert!(parsed.attr("uniqueId").is_some(),"layout uniqueId");if matches!(art.layout,Layout::List|Layout::Grid|Layout::Radial|Layout::Pyramid){let ext=parsed.child("extLst").unwrap_or_else(||panic!("layout extension absent: {raw}"));assert_eq!(ext.children.len(),1,"layout extension children");let item=&ext.children[0];assert_eq!(item.name,"ext");assert_eq!(item.attr("uri"),Some(V2_EXT_URI));assert_eq!(item.children.len(),1);let marker=item.child("cacheLayoutOnly").unwrap_or_else(||panic!("layout marker absent: {raw}"));assert_eq!(marker.attrs.len(),2);assert_eq!(marker.attr("version"),Some("2"));assert_eq!(marker.attr("geometry"),Some("normalized-cache"));}assert!(layout_version(&p.pkg,parts).is_some(),"layout {:?}",art.layout);assert_eq!(model(&p.pkg,parts),Some(art.clone()),"model {:?}",art.layout);}
        for layout in [Layout::Process,Layout::List,Layout::Grid,Layout::Radial,Layout::Pyramid]{check(SmartArt::from_text(layout,"A\nB\nC").unwrap());}
        let mut art=SmartArt::from_text(Layout::Radial,"A\nB\nC").unwrap();art.set_node_frame(2,Frame::new(0.1,0.2,0.25,0.2)).unwrap();art.set_connections(Some(vec![Connection{source:1,target:2},Connection{source:2,target:1}])).unwrap();art.remove_node(3).unwrap();art.add_node("D",None).unwrap();check(art);
    }
}
