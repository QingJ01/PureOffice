//! Logical nodes and layout of editable diagrams.
use pureoffice_opc::xml;
use quick_xml::{Reader,events::Event};
use std::collections::HashSet;

pub const MAX_NODES: usize = 32;
pub const MAX_ROUTE_WAYPOINTS:usize=64;
const MAX_TOTAL_ROUTE_WAYPOINTS:usize=2048;
const MAX_COLORS:usize=256;
const MAX_NATIVE_XML_BYTES:usize=1_048_576;
const MAX_NATIVE_XML_DEPTH:usize=64;
const MAX_NATIVE_XML_NODES:usize=4096;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Layout { Process, Hierarchy, Cycle, List, Grid, Radial, Pyramid }
impl Layout {
    pub fn name(self) -> &'static str { match self { Self::Process=>"process",Self::Hierarchy=>"hierarchy",Self::Cycle=>"cycle",Self::List=>"list",Self::Grid=>"grid",Self::Radial=>"radial",Self::Pyramid=>"pyramid" } }
    pub fn of(s: &str) -> Option<Self> { match s.to_ascii_lowercase().as_str() { "hierarchy"=>Some(Self::Hierarchy),"cycle"=>Some(Self::Cycle),"process"=>Some(Self::Process),"list"=>Some(Self::List),"grid"=>Some(Self::Grid),"radial"=>Some(Self::Radial),"pyramid"=>Some(Self::Pyramid),_=>None } }
}

#[derive(Clone,Copy,Debug,PartialEq)]
pub struct Frame { pub x:f32,pub y:f32,pub w:f32,pub h:f32 }
impl Frame {
    pub fn new(x:f32,y:f32,w:f32,h:f32)->Self { Self{x,y,w,h} }
    fn tuple(self)->(f32,f32,f32,f32) { (self.x,self.y,self.w,self.h) }
    fn valid(self)->bool { self.x.is_finite()&&self.y.is_finite()&&self.w.is_finite()&&self.h.is_finite()&&self.x>=0.&&self.y>=0.&&self.w>0.&&self.h>0.&&self.x+self.w<=1.&&self.y+self.h<=1. }
}

#[derive(Clone,Debug,PartialEq)]
pub struct Node { pub id:u32,pub text:String,pub parent:Option<usize>,pub frame:Option<Frame> }

#[derive(Clone,Copy,Debug,PartialEq,Eq,Hash)]
pub struct Connection { pub source:u32,pub target:u32 }

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ElbowAxis { Horizontal,Vertical }

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ConnectionRoute { pub edge:Connection,pub axis:ElbowAxis }

#[derive(Clone,Debug,PartialEq)]
pub struct ConnectionPolyline { pub edge:Connection,pub points:Vec<(f32,f32)> }

#[derive(Clone,Copy,Debug,PartialEq)]
pub(crate) struct RoutedGeometry { pub axis:ElbowAxis,pub source_site:usize,pub target_site:usize,points:[(f64,f64);4] }
impl RoutedGeometry {
    pub(crate) fn points_f64(self)->Vec<(f64,f64)>{self.points.to_vec()}
    pub(crate) fn points_f32(self)->Vec<(f32,f32)>{let mut points=Vec::with_capacity(4);for (x,y) in self.points{push_path_point(&mut points,(x as f32,y as f32));}points}
    pub(crate) fn integer_points(self,start:(i64,i64),end:(i64,i64))->Option<Vec<(i64,i64)>>{
        let midpoint=|a:i64,b:i64|a.checked_add(b)?.checked_div(2);
        let full=match self.axis{
            ElbowAxis::Horizontal=>{let x=midpoint(start.0,end.0)?;[start,(x,start.1),(x,end.1),end]},
            ElbowAxis::Vertical=>{let y=midpoint(start.1,end.1)?;[start,(start.0,y),(end.0,y),end]},
        };
        let mut points=full.to_vec();points.dedup();Some(points)
    }
}

#[derive(Clone,Debug,PartialEq)]
pub(crate) struct PolylineGeometry { pub source_site:usize,pub target_site:usize,pub points:Vec<(f64,f64)> }
impl PolylineGeometry {
    pub(crate) fn points_f32(&self)->Vec<(f32,f32)>{let mut points=Vec::with_capacity(self.points.len());for &(x,y) in &self.points{push_path_point(&mut points,(x as f32,y as f32));}points}
}

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum Style { #[default] Flat,Outline,Shadow }
impl Style {
    pub fn name(self) -> &'static str { match self {Self::Flat=>"flat",Self::Outline=>"outline",Self::Shadow=>"shadow"} }
    pub fn of(s:&str) -> Option<Self> { match s {"flat"=>Some(Self::Flat),"outline"=>Some(Self::Outline),"shadow"=>Some(Self::Shadow),_=>None} }
}

#[derive(Clone,Debug,PartialEq)]
pub struct SmartArt { pub layout:Layout,pub nodes:Vec<Node>,pub colors:Vec<u32>,pub style:Style,pub next_node_id:u32,pub connections:Option<Vec<Connection>>,pub routes:Vec<ConnectionRoute>,pub polylines:Vec<ConnectionPolyline> }

fn valid_xml_text(text:&str)->bool { text.chars().all(|c|matches!(c as u32,0x9|0xA|0xD|0x20..=0xD7FF|0xE000..=0xFFFD|0x10000..=0x10FFFF)) }
fn push_path_point(path:&mut Vec<(f32,f32)>,point:(f32,f32)){if path.last().copied()!=Some(point){path.push(point);}}
fn border_toward(frame:(f64,f64,f64,f64),target:(f64,f64),fallback:(f64,f64),tie:(f64,f64))->Option<(usize,(f64,f64))>{
    let (left,top,right,bottom)=frame;let center=((left+right)/2.0,(top+bottom)/2.0);let mut dx=target.0-center.0;let mut dy=target.1-center.1;
    if dx==0.0&&dy==0.0{(dx,dy)=fallback;}
    if dx==0.0&&dy==0.0{(dx,dy)=tie;}
    if dx==0.0&&dy==0.0{return None;}
    if dx.abs()>=dy.abs(){if dx>=0.0{Some((3,(right,center.1)))}else{Some((1,(left,center.1)))}}
    else if dy>=0.0{Some((2,(center.0,bottom)))}else{Some((0,(center.0,top)))}
}
fn decode_label(text:&str)->Result<String,String> { if text.starts_with('"') { serde_json::from_str::<String>(text).map_err(|_|"Quoted SmartArt node text must be a JSON string".to_string()) } else { Ok(text.to_string()) } }

fn scan_data_element(name_bytes:&[u8],empty:bool,depth:&mut usize,root_seen:&mut bool,root_closed:&mut bool,nodes:&mut usize)->bool{
    let Ok(name)=std::str::from_utf8(name_bytes)else{return false;};
    if *depth==0{if *root_seen||*root_closed||name.rsplit(':').next()!=Some("dataModel"){return false;}*root_seen=true;}else if *root_closed{return false;}
    *nodes+=1;if *nodes>MAX_NATIVE_XML_NODES{return false;}
    if empty{if *depth==0{*root_closed=true;}}else{*depth+=1;if *depth>MAX_NATIVE_XML_DEPTH{return false;}}
    true
}

fn bounded_data_xml(raw:&str)->bool{
    if raw.len()>MAX_NATIVE_XML_BYTES{return false;}
    let mut reader=Reader::from_str(raw);reader.config_mut().check_end_names=true;let mut depth=0usize;let mut root_seen=false;let mut root_closed=false;let mut nodes=0usize;
    loop{match reader.read_event(){
        Ok(Event::Start(e))=>{let name=e.name();if !scan_data_element(name.as_ref(),false,&mut depth,&mut root_seen,&mut root_closed,&mut nodes){return false;}},
        Ok(Event::Empty(e))=>{let name=e.name();if !scan_data_element(name.as_ref(),true,&mut depth,&mut root_seen,&mut root_closed,&mut nodes){return false;}},
        Ok(Event::End(_))=>{if depth==0{return false;}depth-=1;if depth==0{root_closed=true;}},
        Ok(Event::Text(text))=>{let Ok(text)=text.unescape()else{return false;};if depth==0&&!text.trim().is_empty(){return false;}},
        Ok(Event::CData(text))=>{let bytes:&[u8]=text.as_ref();if depth==0&&!bytes.iter().all(|byte|byte.is_ascii_whitespace()){return false;}},
        Ok(Event::DocType(_))=>return false,
        Ok(Event::Decl(_)) if root_seen=>return false,
        Ok(Event::Eof)=>return depth==0&&root_seen&&root_closed,
        Ok(_)=>{},Err(_)=>return false,
    }}
}

impl SmartArt {
    pub fn sample(layout: Layout) -> Self { let text=if layout==Layout::Hierarchy {"开始\n  处理\n  完成"}else{"开始\n处理\n完成"};Self::from_text(layout,text).expect("built-in SmartArt sample is valid") }
    pub fn color(&self,i:usize) -> Option<u32> { (!self.colors.is_empty()).then(||self.colors[i%self.colors.len()]) }
    pub fn font_size(width:f32,node_width:f32,node_height:f32) -> f32 { (width/40.).min((node_width-8.).max(4.)).min((node_height-8.).max(4.)/1.2).clamp(4.,22.) }
    pub fn text(&self) -> String { self.nodes.iter().enumerate().map(|(i,n)| {let label=if n.text.is_empty()||n.text.contains('\n')||n.text.contains('\r')||n.text.trim()!=n.text.as_str()||n.text.starts_with('"'){serde_json::to_string(&n.text).expect("SmartArt node text is serializable as JSON")}else{n.text.clone()};format!("{}{}","  ".repeat(self.depth(i)),label)}).collect::<Vec<_>>().join("\n") }
    pub fn from_text(layout: Layout, text: &str) -> Result<Self,String> {
        let mut nodes:Vec<Node>=vec![]; let mut levels:Vec<usize>=vec![];
        for line in text.lines() {
            if line.trim().is_empty() { continue; }
            if nodes.len()==MAX_NODES { return Err("请输入 1–32 个节点 / Enter 1–32 nodes".into()); }
            if !valid_xml_text(line) { return Err("节点文字含无效 XML 字符 / Node text contains invalid XML characters".into()); }
            let spaces=line.chars().take_while(|c|*c==' ').count();
            if !spaces.is_multiple_of(2) { return Err("每层缩进两个空格 / Use two spaces per level".into()); }
            let depth=if layout==Layout::Hierarchy { spaces/2 } else { 0 };
            if depth>levels.len() { return Err("层级不能跳级 / Missing parent level".into()); }
            let parent=depth.checked_sub(1).map(|d|levels[d]); levels.truncate(depth); levels.push(nodes.len());
            let label=decode_label(line.trim())?;
            if !valid_xml_text(&label) { return Err("节点文字含无效 XML 字符 / Node text contains invalid XML characters".into()); }
            nodes.push(Node { id:(nodes.len()+1) as u32,text:label,parent,frame:None });
        }
        if nodes.is_empty() || nodes.len()>MAX_NODES { return Err("请输入 1–32 个节点 / Enter 1–32 nodes".into()); }
        let next_node_id=(nodes.len()+1) as u32;
        let art=Self {layout,nodes,colors:vec![],style:Style::Flat,next_node_id,connections:None,routes:vec![],polylines:vec![]};
        art.validate()?;Ok(art)
    }

    pub fn validate(&self)->Result<(),String> {
        if self.nodes.is_empty()||self.nodes.len()>MAX_NODES { return Err("SmartArt must contain 1–32 nodes".into()); }
        if self.colors.len()>MAX_COLORS||self.colors.iter().any(|color|*color>0xFFFFFF) { return Err("SmartArt colors must be 24-bit RGB values and at most 256 entries".into()); }
        let mut ids=HashSet::new();
        for (i,node) in self.nodes.iter().enumerate() {
            if node.id==0||!ids.insert(node.id) { return Err("SmartArt node IDs must be unique positive integers".into()); }
            if !valid_xml_text(&node.text) { return Err("SmartArt node text contains invalid XML characters".into()); }
            if node.parent.is_some_and(|p|p>=i) { return Err("SmartArt parent indices must refer to an earlier node".into()); }
            if node.frame.is_some_and(|frame|!frame.valid()) { return Err("SmartArt node frame must be finite, positive, and inside the normalized canvas".into()); }
        }
        if self.next_node_id==0||ids.iter().any(|id|self.next_node_id<=*id) { return Err("SmartArt next node ID must exceed every existing ID".into()); }
        if let Some(connections)=&self.connections {
            if connections.len()>MAX_NODES*(MAX_NODES-1) { return Err("SmartArt 有向连接超过安全上限 / SmartArt connections exceed the directed edge limit".into()); }
            let mut unique=HashSet::new();
            for edge in connections {
                if edge.source==edge.target||!ids.contains(&edge.source)||!ids.contains(&edge.target) { return Err("SmartArt connection endpoints must be distinct existing node IDs".into()); }
                if !unique.insert(*edge) { return Err("SmartArt connections must not contain duplicate directed edges".into()); }
            }
        }
        let Some(connections)=self.connections.as_ref() else { if self.routes.is_empty()&&self.polylines.is_empty(){return Ok(());}return Err("SmartArt 折线路由需要显式连接 / SmartArt routes require explicit connections".into()); };
        if self.routes.len()>connections.len() { return Err("SmartArt 折线路由数不能超过显式连接数 / SmartArt routes cannot exceed explicit connections".into()); }
        let mut previous=None;
        for route in &self.routes {
            let key=(route.edge.source,route.edge.target);
            if previous.is_some_and(|previous|previous>=key) { return Err("SmartArt 折线路由必须按有向边唯一排序 / SmartArt routes must be uniquely sorted by directed edge".into()); }
            if !connections.contains(&route.edge) { return Err("SmartArt 折线路由必须引用现存显式连接 / SmartArt routes must reference existing explicit connections".into()); }
            previous=Some(key);
        }
        if self.polylines.len()>connections.len() { return Err("SmartArt 自由折线路由数不能超过显式连接数 / SmartArt polylines cannot exceed the explicit connection count".into()); }
        if self.routes.len().checked_add(self.polylines.len()).is_none_or(|count|count>connections.len()) { return Err("SmartArt route count cannot exceed the explicit connection count".into()); }
        let total_waypoints=self.polylines.iter().try_fold(0usize,|total,route|total.checked_add(route.points.len())).ok_or_else(||"SmartArt waypoint count overflow".to_string())?;
        if total_waypoints>MAX_TOTAL_ROUTE_WAYPOINTS { return Err("SmartArt 总路径点数超过安全上限 / SmartArt total waypoint count exceeds the safe limit".into()); }
        let mut previous=None;
        for route in &self.polylines {
            let key=(route.edge.source,route.edge.target);
            if previous.is_some_and(|previous|previous>=key) { return Err("SmartArt 自由折线路由必须按有向边唯一排序 / SmartArt polylines must be uniquely sorted by directed edge".into()); }
            if !connections.contains(&route.edge)||self.routes.iter().any(|existing|existing.edge==route.edge) { return Err("SmartArt 自由折线路由必须引用无重复的现存连接 / SmartArt polylines must reference existing unrouted edges".into()); }
            if route.points.is_empty()||route.points.len()>MAX_ROUTE_WAYPOINTS { return Err("SmartArt waypoint count must be between 1 and 64".into()); }
            if route.points.iter().any(|(x,y)|!x.is_finite()||!y.is_finite()||!(0.0..=1.0).contains(x)||!(0.0..=1.0).contains(y)) { return Err("SmartArt waypoints must be finite points inside the normalized canvas".into()); }
            previous=Some(key);
        }
        Ok(())
    }

    fn transact(&mut self,edit:impl FnOnce(&mut Self)->Result<(),String>)->Result<(),String> {
        let mut candidate=self.clone();edit(&mut candidate)?;candidate.validate()?;*self=candidate;Ok(())
    }

    pub fn add_node(&mut self,text:impl Into<String>,parent:Option<u32>)->Result<u32,String> {
        let text=text.into();let id=self.next_node_id;
        self.transact(|candidate|{
            let next=id.checked_add(1).ok_or_else(||"SmartArt node ID space is exhausted".to_string())?;
            if !valid_xml_text(&text) { return Err("SmartArt node text contains invalid XML characters".into()); }
            let parent=match parent {Some(id)=>Some(candidate.nodes.iter().position(|n|n.id==id).ok_or_else(||"Unknown SmartArt parent node ID".to_string())?),None=>None};
            candidate.nodes.push(Node{id,text,parent,frame:None});candidate.next_node_id=next;Ok(())
        })?;Ok(id)
    }

    pub fn remove_node(&mut self,id:u32)->Result<(),String> {
        self.transact(|candidate|{
            let removed=candidate.nodes.iter().position(|n|n.id==id).ok_or_else(||"Unknown SmartArt node ID".to_string())?;
            let promoted_parent=match candidate.nodes[removed].parent{Some(ix)=>Some(candidate.nodes.get(ix).ok_or_else(||"Invalid SmartArt parent index".to_string())?.id),None=>None};
            let old=candidate.nodes.clone();
            candidate.nodes=old.iter().enumerate().filter_map(|(ix,node)|(ix!=removed).then_some(node.clone())).collect();
            let indices:std::collections::HashMap<_,_>=candidate.nodes.iter().enumerate().map(|(ix,node)|(node.id,ix)).collect();
            for node in &mut candidate.nodes {
                let old_parent=match node.parent{Some(ix)=>Some(old.get(ix).ok_or_else(||"Invalid SmartArt parent index".to_string())?.id),None=>None};
                let parent=if old_parent==Some(id) {promoted_parent}else{old_parent};
                node.parent=parent.and_then(|parent_id|indices.get(&parent_id).copied());
            }
            if let Some(edges)=&mut candidate.connections { edges.retain(|edge|edge.source!=id&&edge.target!=id); }
            candidate.routes.retain(|route|route.edge.source!=id&&route.edge.target!=id);
            candidate.polylines.retain(|route|route.edge.source!=id&&route.edge.target!=id);
            Ok(())
        })
    }

    pub fn reorder_node(&mut self,id:u32,new_index:usize)->Result<(),String> {
        self.transact(|candidate|{
            let old_index=candidate.nodes.iter().position(|n|n.id==id).ok_or_else(||"Unknown SmartArt node ID".to_string())?;
            if new_index>=candidate.nodes.len() { return Err("SmartArt reorder index is out of range".into()); }
            let old=candidate.nodes.clone();let mut reordered=old.clone();let node=reordered.remove(old_index);reordered.insert(new_index,node);
            let indices:std::collections::HashMap<_,_>=reordered.iter().enumerate().map(|(ix,node)|(node.id,ix)).collect();
            for item in &mut reordered { if let Some(parent)=item.parent { let parent_id=old.get(parent).ok_or_else(||"Invalid SmartArt parent index".to_string())?.id;item.parent=Some(*indices.get(&parent_id).ok_or_else(||"SmartArt parent node disappeared".to_string())?); } }
            candidate.nodes=reordered;Ok(())
        })
    }

    pub fn set_node_text(&mut self,id:u32,text:impl Into<String>)->Result<(),String> {
        let text=text.into();self.transact(|candidate|{let node=candidate.nodes.iter_mut().find(|n|n.id==id).ok_or_else(||"Unknown SmartArt node ID".to_string())?;node.text=text;if !valid_xml_text(&node.text){return Err("SmartArt node text contains invalid XML characters".into());}Ok(())})
    }

    pub fn set_node_parent(&mut self,id:u32,parent:Option<u32>)->Result<(),String> {
        self.transact(|candidate|{
            let child=candidate.nodes.iter().position(|n|n.id==id).ok_or_else(||"Unknown SmartArt node ID".to_string())?;
            let parent_index=match parent {Some(parent)=>Some(candidate.nodes.iter().position(|n|n.id==parent).ok_or_else(||"Unknown SmartArt parent node ID".to_string())?),None=>None};
            candidate.nodes[child].parent=parent_index;Ok(())
        })
    }

    pub fn set_node_frame(&mut self,id:u32,frame:Frame)->Result<(),String> {
        self.transact(|candidate|{let node=candidate.nodes.iter_mut().find(|n|n.id==id).ok_or_else(||"Unknown SmartArt node ID".to_string())?;node.frame=Some(frame);Ok(())})
    }

    pub fn reset_node_frame(&mut self,id:u32)->Result<(),String> {
        self.transact(|candidate|{let node=candidate.nodes.iter_mut().find(|n|n.id==id).ok_or_else(||"Unknown SmartArt node ID".to_string())?;node.frame=None;Ok(())})
    }

    pub fn set_layout(&mut self,layout:Layout)->Result<(),String> { self.transact(|candidate|{candidate.layout=layout;Ok(())}) }
    pub fn reset_auto_layout(&mut self)->Result<(),String> { self.transact(|candidate|{for node in &mut candidate.nodes {node.frame=None;}Ok(())}) }
    pub fn set_connections(&mut self,connections:Option<Vec<Connection>>)->Result<(),String> { self.transact(|candidate|{if let Some(edges)=&connections{candidate.routes.retain(|route|edges.contains(&route.edge));candidate.polylines.retain(|route|edges.contains(&route.edge));}else{candidate.routes.clear();candidate.polylines.clear();}candidate.connections=connections;Ok(())}) }
    pub fn reset_connections(&mut self)->Result<(),String> { self.set_connections(None) }

    pub fn set_connection_route(&mut self,edge:Connection,axis:Option<ElbowAxis>)->Result<bool,String>{
        self.validate()?;
        if !self.edge_ids().contains(&edge){return Err("未知 SmartArt 连接边 / Unknown SmartArt connection edge".into());}
        let Some(axis)=axis else {
            if !self.routes.iter().any(|route|route.edge==edge)&&!self.polylines.iter().any(|route|route.edge==edge){return Ok(false);}
            let mut candidate=self.clone();candidate.routes.retain(|route|route.edge!=edge);candidate.polylines.retain(|route|route.edge!=edge);candidate.validate()?;*self=candidate;return Ok(true);
        };
        let mut candidate=self.clone();
        if candidate.connections.is_none(){candidate.connections=Some(candidate.edge_ids());}
        candidate.routes.retain(|route|route.edge!=edge);candidate.polylines.retain(|route|route.edge!=edge);candidate.routes.push(ConnectionRoute{edge,axis});candidate.routes.sort_by_key(|route|(route.edge.source,route.edge.target));
        candidate.validate()?;if candidate==*self{return Ok(false);}*self=candidate;Ok(true)
    }

    pub fn set_connection_waypoints(&mut self,edge:Connection,points:Vec<(f32,f32)>)->Result<bool,String>{
        self.validate()?;
        if !self.edge_ids().contains(&edge){return Err("未知 SmartArt 连接边 / Unknown SmartArt connection edge".into());}
        if points.is_empty()||points.len()>MAX_ROUTE_WAYPOINTS{return Err("SmartArt waypoint count must be between 1 and 64".into());}
        if points.iter().any(|(x,y)|!x.is_finite()||!y.is_finite()||!(0.0..=1.0).contains(x)||!(0.0..=1.0).contains(y)){return Err("SmartArt waypoints must be finite points inside the normalized canvas".into());}
        let mut candidate=self.clone();
        if candidate.connections.is_none(){candidate.connections=Some(candidate.edge_ids());}
        candidate.routes.retain(|route|route.edge!=edge);candidate.polylines.retain(|route|route.edge!=edge);candidate.polylines.push(ConnectionPolyline{edge,points});candidate.polylines.sort_by_key(|route|(route.edge.source,route.edge.target));
        candidate.validate()?;if candidate==*self{return Ok(false);}*self=candidate;Ok(true)
    }

    pub fn with_text(&self,text:&str)->Result<Self,String> {
        let normalized=text.replace("\r\n","\n");let lines=normalized.split('\n').collect::<Vec<_>>();
        if lines.len()!=self.nodes.len() { return Err("Changing SmartArt node structure requires structural node operations".into()); }
        let mut next=self.clone();for (i,(node,line)) in next.nodes.iter_mut().zip(lines).enumerate() {
            let indent="  ".repeat(self.depth(i));let Some(label)=line.strip_prefix(&indent)else{return Err("Changing SmartArt node structure requires structural node operations".into());};
            let label=decode_label(label)?;
            if !valid_xml_text(&label) { return Err("SmartArt node text contains invalid XML characters".into()); }
            node.text=label;
        }
        next.validate()?;Ok(next)
    }

    pub fn edges(&self)->Vec<(usize,usize)> {
        self.edge_ids().iter().filter_map(|edge|Some((self.nodes.iter().position(|n|n.id==edge.source)?,self.nodes.iter().position(|n|n.id==edge.target)?))).collect()
    }

    pub fn edge_ids(&self)->Vec<Connection> {
        if let Some(edges)=&self.connections { return edges.clone(); }
        match self.layout {
            Layout::Process=>(1..self.nodes.len()).map(|i|Connection{source:self.nodes[i-1].id,target:self.nodes[i].id}).collect(),
            Layout::Hierarchy|Layout::Pyramid=>self.nodes.iter().filter_map(|n|n.parent.and_then(|parent|self.nodes.get(parent).map(|p|Connection{source:p.id,target:n.id}))).collect(),
            Layout::Cycle=>(0..self.nodes.len()).filter(|_|self.nodes.len()>1).map(|i|Connection{source:self.nodes[i].id,target:self.nodes[(i+1)%self.nodes.len()].id}).collect(),
            Layout::Radial=>self.nodes.get(1..).unwrap_or_default().iter().map(|n|Connection{source:self.nodes[0].id,target:n.id}).collect(),
            Layout::List|Layout::Grid=>vec![],
        }
    }

    pub fn boxes(&self)->Vec<(f32,f32,f32,f32)> {
        let automatic=self.auto_boxes();self.nodes.iter().zip(automatic).map(|(node,frame)|node.frame.unwrap_or(frame).tuple()).collect()
    }

    fn auto_boxes(&self)->Vec<Frame> {
        let n=self.nodes.len();if n==0{return vec![];}
        match self.layout {
            Layout::Process=>{let gap=0.01;let w=(0.92-gap*(n.saturating_sub(1) as f32))/n as f32;(0..n).map(|i|Frame::new(0.04+i as f32*(w+gap),0.32,w,0.36)).collect()}
            Layout::List=>{let gap=0.008;let h=(0.92-gap*(n.saturating_sub(1) as f32))/n as f32;(0..n).map(|i|Frame::new(0.15,0.04+i as f32*(h+gap),0.70,h)).collect()}
            Layout::Grid=>{let cols=(n as f32).sqrt().ceil() as usize;let rows=n.div_ceil(cols);let gap=0.02;let w=(0.92-gap*(cols.saturating_sub(1) as f32))/cols as f32;let h=(0.92-gap*(rows.saturating_sub(1) as f32))/rows as f32;(0..n).map(|i|{let col=i%cols;let row=i/cols;Frame::new(0.04+col as f32*(w+gap),0.04+row as f32*(h+gap),w,h)}).collect()}
            Layout::Cycle=>{if n==1{vec![Frame::new(0.4,0.4,0.2,0.2)]}else{let radius=0.38f32;let chord=2.0*radius*(std::f32::consts::PI/n as f32).sin();let size=(chord*0.68).min(0.18);(0..n).map(|i|{let angle=-std::f32::consts::FRAC_PI_2+std::f32::consts::TAU*i as f32/n as f32;let center_x=0.5+radius*angle.cos();let center_y=0.5+radius*angle.sin();Frame::new(center_x-size/2.,center_y-size/2.,size,size)}).collect()}}
            Layout::Hierarchy=>self.hierarchy_boxes(),
            Layout::Radial=>{let radius=0.35;if n==1{return vec![Frame::new(0.41,0.41,0.18,0.18)];}let spokes=n-1;let size=if spokes==1{0.12}else{(2.*radius*(std::f32::consts::PI/spokes as f32).sin()*0.68).min(0.15)};let mut frames=vec![Frame::new(0.41,0.41,0.18,0.18)];for i in 0..spokes{let angle=std::f32::consts::TAU*i as f32/spokes as f32;frames.push(Frame::new(0.5+radius*angle.cos()-size/2.,0.5+radius*angle.sin()-size/2.,size,size));}frames}
            Layout::Pyramid=>{let mut rows=1usize;while rows*(rows+1)/2<n {rows+=1;}let mut frames=Vec::with_capacity(n);let mut at=0;for row in 0..rows{let count=(row+1).min(n-at);let span=0.28+0.64*(row+1) as f32/rows as f32;let gap=0.008;let w=(span-gap*(count.saturating_sub(1) as f32))/count as f32;let h=0.72*0.90/rows as f32;let left=(1.-span)/2.;for col in 0..count{frames.push(Frame::new(left+col as f32*(w+gap),0.05+row as f32*0.90/rows as f32,w,h));}at+=count;}frames}
        }
    }

    fn hierarchy_boxes(&self)->Vec<Frame> {
        let n=self.nodes.len();let depths:Vec<_>=(0..n).map(|i|self.depth(i)).collect();let levels=depths.iter().max().copied().unwrap_or(0)+1;
        let mut children=vec![vec![];n];let mut roots=vec![];for i in 0..n{if let Some(p)=self.nodes[i].parent.filter(|p|*p<i){children[p].push(i);}else{roots.push(i);}}
        fn place(i:usize,children:&[Vec<usize>],next:&mut usize,spans:&mut[(usize,usize)]){let start=*next;if children[i].is_empty(){*next+=1;}else{for &child in &children[i]{place(child,children,next,spans);}}spans[i]=(start,*next);}
        let mut spans=vec![(0,0);n];let mut leaves=0;for root in roots{place(root,&children,&mut leaves,&mut spans);}let leaves=leaves.max(1);
        (0..n).map(|i|{let(a,b)=spans[i];let width=0.88*(b-a) as f32/leaves as f32;let center=0.06+0.88*(a+b) as f32/(2.*leaves as f32);let row=0.92/levels as f32;Frame::new(center-width/2.,0.04+depths[i] as f32*row,width,0.72*row)}).collect()
    }

    fn depth(&self,i:usize)->usize{let mut depth=0;let mut at=i;while let Some(parent)=self.nodes.get(at).and_then(|n|n.parent){if parent>=at{break;}depth+=1;at=parent;}depth}

    pub fn connectors(&self)->Vec<((f32,f32),(f32,f32))>{
        let frames=self.boxes();self.edges().into_iter().filter_map(|(a,b)|{
            let (ax,ay,aw,ah)=*frames.get(a)?;let(bx,by,bw,bh)=*frames.get(b)?;let(ac,bc)=((ax+aw/2.,ay+ah/2.),(bx+bw/2.,by+bh/2.));let(dx,dy)=(bc.0-ac.0,bc.1-ac.1);if dx.abs()+dy.abs()<f32::EPSILON{return Some((ac,bc));}
            let tx=if dx==0.{f32::INFINITY}else{(aw/2.)/dx.abs()};let ty=if dy==0.{f32::INFINITY}else{(ah/2.)/dy.abs()};let ux=if dx==0.{f32::INFINITY}else{(bw/2.)/dx.abs()};let uy=if dy==0.{f32::INFINITY}else{(bh/2.)/dy.abs()};let t=tx.min(ty).min(0.5);let u=ux.min(uy).min(0.5);Some(((ac.0+dx*t,ac.1+dy*t),(bc.0-dx*u,bc.1-dy*u)))
        }).collect()
    }

    fn precise_frame_edges(frame:Frame)->Option<(f64,f64,f64,f64)>{
        if !frame.valid(){return None;}
        let (left,top,width,height)=(frame.x as f64,frame.y as f64,frame.w as f64,frame.h as f64);
        let right=if frame.x+frame.w==1.0{1.0}else{left+width};let bottom=if frame.y+frame.h==1.0{1.0}else{top+height};
        (right.is_finite()&&bottom.is_finite()&&right>=left&&bottom>=top&&right<=1.0&&bottom<=1.0).then_some((left,top,right,bottom))
    }

    pub(crate) fn routed_geometry(&self,edge:Connection,axis:ElbowAxis)->Option<RoutedGeometry>{
        let source=self.nodes.iter().find(|node|node.id==edge.source)?.frame.or_else(||self.nodes.iter().position(|node|node.id==edge.source).and_then(|index|self.boxes().get(index).copied().map(|(x,y,w,h)|Frame::new(x,y,w,h))))?;
        let target=self.nodes.iter().find(|node|node.id==edge.target)?.frame.or_else(||self.nodes.iter().position(|node|node.id==edge.target).and_then(|index|self.boxes().get(index).copied().map(|(x,y,w,h)|Frame::new(x,y,w,h))))?;
        let (sx,sy,sr,sb)=Self::precise_frame_edges(source)?;let(tx,ty,tr,tb)=Self::precise_frame_edges(target)?;
        let (scx,scy)=((sx+sr)/2.,(sy+sb)/2.);let(tcx,tcy)=((tx+tr)/2.,(ty+tb)/2.);
        let (source_site,target_site,points)=match axis{
            ElbowAxis::Horizontal=>{
                let right=tcx>scx||(tcx==scx&&edge.source<edge.target);
                let (start,end,sites)=if right{((sr,scy),(tx,tcy),(3,1))}else{((sx,scy),(tr,tcy),(1,3))};
                let mid=(start.0+end.0)/2.;(sites.0,sites.1,[start,(mid,start.1),(mid,end.1),end])
            }
            ElbowAxis::Vertical=>{
                let bottom=tcy>scy||(tcy==scy&&edge.source<edge.target);
                let (start,end,sites)=if bottom{((scx,sb),(tcx,ty),(2,0))}else{((scx,sy),(tcx,tb),(0,2))};
                let mid=(start.1+end.1)/2.;(sites.0,sites.1,[start,(start.0,mid),(end.0,mid),end])
            }
        };
        Some(RoutedGeometry{axis,source_site,target_site,points})
    }

    pub(crate) fn polyline_geometry(&self,edge:Connection,waypoints:&[(f32,f32)])->Option<PolylineGeometry>{
        if waypoints.is_empty(){return None;}
        let frames=self.boxes();let source_ix=self.nodes.iter().position(|node|node.id==edge.source)?;let target_ix=self.nodes.iter().position(|node|node.id==edge.target)?;
        let source=Self::precise_frame_edges(Frame::new(frames.get(source_ix)?.0,frames[source_ix].1,frames[source_ix].2,frames[source_ix].3))?;
        let target=Self::precise_frame_edges(Frame::new(frames.get(target_ix)?.0,frames[target_ix].1,frames[target_ix].2,frames[target_ix].3))?;
        let center=|(left,top,right,bottom):(f64,f64,f64,f64)|((left+right)/2.0,(top+bottom)/2.0);
        let source_center=center(source);let target_center=center(target);let first=waypoints.first().map(|(x,y)|(*x as f64,*y as f64))?;let last=waypoints.last().map(|(x,y)|(*x as f64,*y as f64))?;
        let fallback=if edge.source<edge.target{(1.0,0.0)}else{(-1.0,0.0)};
        let (source_site,start)=border_toward(source,first,((target_center.0-source_center.0),(target_center.1-source_center.1)),fallback)?;
        let (target_site,end)=border_toward(target,last,((source_center.0-target_center.0),(source_center.1-target_center.1)),(-fallback.0,-fallback.1))?;
        let mut points=Vec::with_capacity(waypoints.len()+2);points.push(start);for &(x,y) in waypoints{let point=(x as f64,y as f64);if points.last().copied()!=Some(point){points.push(point);}}if points.last().copied()!=Some(end){points.push(end);}
        Some(PolylineGeometry{source_site,target_site,points})
    }

    pub fn connector_paths(&self)->Vec<Vec<(f32,f32)>>{
        let edges=self.edge_ids();let straight=self.connectors();let mut paths=Vec::with_capacity(edges.len());
        for (edge,(from,to)) in edges.into_iter().zip(straight){
            if let Some(route)=self.polylines.iter().find(|route|route.edge==edge){let Some(geometry)=self.polyline_geometry(edge,&route.points)else{continue;};paths.push(geometry.points_f32());continue;}
            let route=self.routes.binary_search_by_key(&(edge.source,edge.target),|route|(route.edge.source,route.edge.target)).ok().map(|index|self.routes[index].axis);
            let mut path=Vec::with_capacity(4);
            if let Some(axis)=route {
                let Some(geometry)=self.routed_geometry(edge,axis) else {continue};path=geometry.points_f32();
            }else{push_path_point(&mut path,from);push_path_point(&mut path,to);}
            paths.push(path);
        }
        paths
    }

    pub fn read(data:&str,layout:Layout)->Option<Self>{
        if !bounded_data_xml(data){return None;}let root=xml::parse(data)?;if root.children.iter().filter(|node|node.name=="ptLst").count()!=1||root.children.iter().filter(|node|node.name=="cxnLst").count()!=1||root.children.iter().filter(|node|node.name=="extLst").count()>1||root.children.iter().any(|node|!matches!(node.name.as_str(),"ptLst"|"cxnLst"|"extLst")){return None;}let point_list=root.child("ptLst")?;if point_list.children.iter().any(|point|point.name!="pt"){return None;}let points:Vec<_>=point_list.children.iter().collect();if points.len()>MAX_NODES+1||points.iter().any(|p|!matches!(p.attr("type"),Some("doc"|"node"))){return None;}let docs:HashSet<_>=points.iter().filter(|p|p.attr("type")==Some("doc")).filter_map(|p|p.attr("modelId")).collect();if docs.len()!=1||docs.iter().any(|id|id.is_empty())||points.iter().filter(|p|p.attr("type")==Some("doc")).count()!=1{return None;}let node_points:Vec<_>=points.iter().copied().filter(|p|p.attr("type")==Some("node")).collect();if node_points.is_empty()||node_points.len()>MAX_NODES{return None;}
        let mut by_model=std::collections::HashMap::new();let mut nodes=Vec::with_capacity(node_points.len());
        for (i,point) in node_points.iter().enumerate(){let id=point.attr("modelId")?;if id.is_empty()||docs.contains(id)||by_model.insert(id.to_string(),i).is_some(){return None;}let text=point.find("t").map(|t|t.texts()).unwrap_or_default();nodes.push(Node{id:(i+1) as u32,text,parent:None,frame:None});}
        let mut incoming=vec![false;nodes.len()];if let Some(list)=root.find("cxnLst"){if list.children.len()>1024||list.children.iter().any(|node|node.name!="cxn"){return None;}let mut connection_ids=HashSet::new();for cxn in &list.children{
            if cxn.attr("type")!=Some("parOf"){return None;}let connection_id=cxn.attr("modelId")?;if connection_id.is_empty()||docs.contains(connection_id)||by_model.contains_key(connection_id)||!connection_ids.insert(connection_id){return None;}let src=cxn.attr("srcId")?;let dest=cxn.attr("destId")?;let to=*by_model.get(dest)?;if incoming[to]{return None;}incoming[to]=true;
            if docs.contains(src){continue;}let from=*by_model.get(src)?;if from>=to{return None;}nodes[to].parent=Some(from);
        }}
        if incoming.iter().any(|has_parent|!*has_parent){return None;}
        let art=Self{layout,nodes,colors:vec![],style:Style::Flat,next_node_id:(node_points.len()+1) as u32,connections:None,routes:vec![],polylines:vec![]};art.validate().ok()?;Some(art)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample_hierarchy()->SmartArt{SmartArt::from_text(Layout::Hierarchy,"Root\n  A\n    A1\n  B\nOther").unwrap()}
    fn overlaps(a:Frame,b:Frame)->bool{a.x+1e-6<b.x+b.w&&b.x+1e-6<a.x+a.w&&a.y+1e-6<b.y+b.h&&b.y+1e-6<a.y+a.h}

    #[test]
    fn smartart_hierarchy_text_and_frames(){let d=SmartArt::from_text(Layout::Hierarchy,"总经理\n  研发\n    工程\n  销售").unwrap();assert_eq!(d.nodes[2].parent,Some(1));assert_eq!(d.nodes[3].parent,Some(0));assert_eq!(SmartArt::from_text(Layout::Hierarchy,&d.text()).unwrap(),d);assert!(SmartArt::from_text(Layout::Hierarchy,"  orphan").is_err());assert!(SmartArt::from_text(Layout::Hierarchy,"Root\n    Skipped").is_err());}
    #[test]
    fn smartart_dense_cycles_and_branch_centers(){for n in 1..=MAX_NODES{let text=(0..n).map(|i|format!("Node {i}")).collect::<Vec<_>>().join("\n");let art=SmartArt::from_text(Layout::Cycle,&text).unwrap();let frames=art.boxes();assert_eq!(frames.len(),n);assert!(frames.iter().all(|(x,y,w,h)|[x,y,w,h].iter().all(|v|v.is_finite())&&*x>=0.&&*y>=0.&&*w>0.&&*h>0.&&x+w<=1.&&y+h<=1.));for i in 0..n{for j in i+1..n{assert!(!overlaps(Frame::new(frames[i].0,frames[i].1,frames[i].2,frames[i].3),Frame::new(frames[j].0,frames[j].1,frames[j].2,frames[j].3)),"n={n} {i} {j}");}}}let art=SmartArt::from_text(Layout::Hierarchy,"Root\n  Left\n    One\n    Two\n  Right\nOther").unwrap();let frames=art.boxes();let center=|i:usize|frames[i].0+frames[i].2/2.;assert!((center(1)-(center(2)+center(3))/2.).abs()<1e-6);assert!(center(4)<center(5));}
    #[test]
    fn cycle_layout_is_circular_and_evenly_spaced_for_three_and_five_nodes(){for n in [3usize,5]{let text=(0..n).map(|i|format!("N{i}")).collect::<Vec<_>>().join("\n");let frames=SmartArt::from_text(Layout::Cycle,&text).unwrap().boxes();let centers:Vec<_>=frames.iter().map(|(x,y,w,h)|((x+w/2.) as f64,(y+h/2.) as f64)).collect();let radii:Vec<_>=centers.iter().map(|(x,y)|((x-0.5).powi(2)+(y-0.5).powi(2)).sqrt()).collect();assert!(radii.iter().all(|radius|(radius-0.38).abs()<1e-6),"n={n} radii={radii:?}");let mut angles:Vec<_>=centers.iter().map(|(x,y)|(y-0.5).atan2(x-0.5).rem_euclid(std::f64::consts::TAU)).collect();angles.sort_by(f64::total_cmp);let gap=std::f64::consts::TAU/n as f64;for i in 0..n{let next=if i+1<n{angles[i+1]}else{angles[0]+std::f64::consts::TAU};assert!((next-angles[i]-gap).abs()<1e-5,"n={n} angles={angles:?}");}}}
    #[test]
fn all_auto_layouts_are_finite_bounded_and_nonoverlapping(){for layout in [Layout::Process,Layout::Hierarchy,Layout::Cycle,Layout::List,Layout::Grid,Layout::Radial,Layout::Pyramid]{for n in 1..=MAX_NODES{let hierarchy=(0..n).map(|i|format!("{}N{i}","  ".repeat(i))).collect::<Vec<_>>().join("\n");let mut art=SmartArt::from_text(Layout::Hierarchy,&hierarchy).unwrap();art.set_layout(layout).unwrap();let expected=match layout{Layout::Process|Layout::Hierarchy|Layout::Pyramid=>n.saturating_sub(1),Layout::Cycle=>if n>1{n}else{0},Layout::Radial=>n.saturating_sub(1),Layout::List|Layout::Grid=>0};assert_eq!(art.edge_ids().len(),expected);art.set_connections(Some((1..n as u32).map(|id|Connection{source:id,target:id+1}).collect())).unwrap();let frames=art.boxes();assert_eq!(frames.len(),n);for &(x,y,w,h) in &frames{assert!([x,y,w,h].iter().all(|v|v.is_finite())&&x>=0.&&y>=0.&&w>0.&&h>0.&&x+w<=1.&&y+h<=1.,"{layout:?} {n}: {x},{y},{w},{h}");}for i in 0..n{for j in i+1..n{assert!(!overlaps(Frame::new(frames[i].0,frames[i].1,frames[i].2,frames[i].3),Frame::new(frames[j].0,frames[j].1,frames[j].2,frames[j].3)),"{layout:?} n={n} {i} {j}");}}assert_eq!(art.connectors().len(),art.edges().len());assert!(art.connectors().iter().flat_map(|(a,b)|[a.0,a.1,b.0,b.1]).all(|v|v.is_finite()&&(0.0..=1.0).contains(&v)));}}}
    #[test]
    fn smartart_text_edit_keeps_palette_and_style_and_identity(){let mut d=SmartArt::from_text(Layout::Process,"A\nB").unwrap();d.colors=vec![0x112233];d.style=Style::Outline;d.set_node_frame(2,Frame::new(0.2,0.2,0.3,0.2)).unwrap();d.set_connections(Some(vec![])).unwrap();let changed=d.with_text("X\nY").unwrap();assert_eq!(changed.nodes.iter().map(|n|n.id).collect::<Vec<_>>(),[1,2]);assert_eq!(changed.nodes[1].frame,d.nodes[1].frame);assert_eq!(changed.connections,Some(vec![]));assert_eq!(changed.colors,d.colors);assert_eq!(changed.style,d.style);assert!(d.with_text("X\nY\nZ").is_err());assert_eq!(d.with_text("Root\n  Child").unwrap().nodes[1].text,"  Child");let mut tree=SmartArt::from_text(Layout::Process,"Root\nChild").unwrap();tree.set_node_parent(2,Some(1)).unwrap();assert_eq!(tree.with_text("Root\n  Renamed").unwrap().nodes[1].parent,Some(0));}
    #[test]
    fn bulk_text_edit_preserves_non_preorder_parentage(){
        let mut art=SmartArt::from_text(Layout::Hierarchy,"Root\n  First\n  Last").unwrap();let child=art.add_node("Child",Some(2)).unwrap();assert_eq!(child,4);let text=art.text();assert_eq!(text,"Root\n  First\n  Last\n    Child");
        let unchanged=art.with_text(&text).unwrap();assert_eq!(unchanged.nodes.iter().map(|node|node.parent).collect::<Vec<_>>(),art.nodes.iter().map(|node|node.parent).collect::<Vec<_>>());let changed=art.with_text("Root\n  First renamed\n  Last renamed\n    Child renamed").unwrap();assert_eq!(changed.nodes.iter().map(|node|node.text.as_str()).collect::<Vec<_>>(),["Root","First renamed","Last renamed","Child renamed"]);
        let mut empty=SmartArt::from_text(Layout::Hierarchy,"Root\n  First\n  Last").unwrap();empty.set_node_text(3,"").unwrap();assert_eq!(empty.with_text(&empty.text()).unwrap().nodes[2].text,"");assert!(art.with_text("Root\n First\n  Last\n    Child").is_err());
    }
    #[test]
    fn smartart_text_codec_preserves_special_labels_without_changing_structure(){
        let mut art=SmartArt::from_text(Layout::Hierarchy,"Root\n  First\n  Last").unwrap();
        for label in ["","middle\nline","tail\n","carriage\rreturn","\ttab\t","  padded  ","\"quoted\" \\ slash",""]{art.add_node(label,Some(2)).unwrap();}
        let encoded=art.text();assert_eq!(encoded.split('\n').count(),art.nodes.len());assert!(encoded.starts_with("Root\n  First\n  Last\n    \"\"\n    \"middle\\nline\""));assert_eq!(art.with_text(&encoded).unwrap(),art);
        let plain=SmartArt::from_text(Layout::Hierarchy,"Root\n  Child").unwrap();assert_eq!(plain.text(),"Root\n  Child");
        let invalid=SmartArt::from_text(Layout::Process,"safe").unwrap();assert!(invalid.with_text(r#""\u0001""#).unwrap_err().contains("invalid XML characters"));
    }
    #[test]
    fn smartart_from_text_round_trips_special_labels_and_keeps_manual_blank_lines_ignored(){
        let mut quoted=SmartArt::from_text(Layout::Hierarchy,"Root\n  Child").unwrap();quoted.set_node_text(2,"\"quoted\"").unwrap();
        let parsed_quoted=SmartArt::from_text(Layout::Hierarchy,&quoted.text()).unwrap();
        assert_eq!(parsed_quoted.nodes.iter().map(|node|node.text.as_str()).collect::<Vec<_>>(),quoted.nodes.iter().map(|node|node.text.as_str()).collect::<Vec<_>>());
        let mut art=SmartArt::from_text(Layout::Hierarchy,"Root\n  First\n  Last").unwrap();
        art.set_node_text(1,"").unwrap();art.set_node_text(2,"").unwrap();
        for label in ["middle\nline","tail\n","carriage\rreturn","\ttab\t","  padded  ","\"quoted\" \\ slash"]{art.add_node(label,Some(2)).unwrap();}
        art.add_node("",Some(2)).unwrap();
        let parsed=SmartArt::from_text(Layout::Hierarchy,&art.text()).unwrap();
        assert_eq!(parsed.nodes.len(),art.nodes.len());
        assert_eq!(parsed.nodes.iter().map(|node|node.text.as_str()).collect::<Vec<_>>(),art.nodes.iter().map(|node|node.text.as_str()).collect::<Vec<_>>());
        let manual=SmartArt::from_text(Layout::Process,"first\n\nlast").unwrap();
        assert_eq!(manual.nodes.iter().map(|node|node.text.as_str()).collect::<Vec<_>>(),["first","last"]);
        assert!(SmartArt::from_text(Layout::Process,"\"unterminated").is_err());
        assert!(SmartArt::from_text(Layout::Process,r#""\u0001""#).unwrap_err().contains("invalid XML characters"));
    }
    #[test]
fn smartart_structure_mutations_are_stable_and_atomic(){let mut branches=sample_hierarchy();branches.remove_node(1).unwrap();assert_eq!(branches.nodes.iter().map(|n|n.id).collect::<Vec<_>>(),vec![2,3,4,5]);assert_eq!(branches.nodes[0].parent,None);assert_eq!(branches.nodes[1].parent,Some(0));assert_eq!(branches.nodes[2].parent,None);let mut art=sample_hierarchy();let before=art.clone();assert!(art.add_node("bad\u{1}",None).is_err());assert_eq!(art,before);assert!(art.set_node_text(1,"bad\u{1}").is_err());assert_eq!(art,before);assert!(art.reorder_node(1,4).is_err());assert_eq!(art,before);assert!(art.set_node_parent(2,Some(3)).is_err());assert_eq!(art,before);assert!(art.set_node_frame(1,Frame::new(0.9,0.1,0.2,0.2)).is_err());assert_eq!(art,before);art.reorder_node(4,2).unwrap();assert_eq!(art.nodes[2].id,4);art.set_node_parent(4,Some(2)).unwrap();assert_eq!(art.nodes[2].parent,Some(1));art.set_node_parent(4,Some(1)).unwrap();art.set_node_text(3,"renamed").unwrap();let id=art.add_node("new",Some(1)).unwrap();assert_eq!(id,6);art.set_connections(Some(vec![Connection{source:1,target:2},Connection{source:2,target:1}])).unwrap();art.remove_node(2).unwrap();assert_eq!(art.nodes.iter().find(|n|n.id==3).unwrap().parent,Some(0));assert!(!art.edge_ids().iter().any(|e|e.source==2||e.target==2));let removed=art.nodes.iter().map(|n|n.id).collect::<Vec<_>>();assert_eq!(removed,vec![1,4,3,5,6]);assert!(!removed.contains(&2));assert_eq!(art.next_node_id,7);let fresh=art.add_node("after",None).unwrap();assert_eq!(fresh,7);art.reset_connections().unwrap();assert_eq!(art.connections,None);art.set_connections(Some(vec![])).unwrap();let before=art.clone();assert!(art.set_connections(Some(vec![Connection{source:1,target:1}])).is_err());assert_eq!(art,before);art.set_layout(Layout::Radial).unwrap();assert_eq!(art.nodes.iter().map(|n|n.id).collect::<Vec<_>>(),vec![1,4,3,5,6,7]);assert_eq!(art.connections,before.connections);art.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();let frame=art.nodes[0].frame;art.set_layout(Layout::Grid).unwrap();assert_eq!(art.nodes[0].frame,frame);art.reset_node_frame(1).unwrap();assert!(art.nodes[0].frame.is_none());art.reset_auto_layout().unwrap();assert!(art.nodes.iter().all(|n|n.frame.is_none()));}
    #[test]
fn smartart_validation_rejects_bad_ids_frames_text_colors_and_connections(){let mut art=SmartArt::sample(Layout::Process);art.nodes[1].id=art.nodes[0].id;assert!(art.validate().is_err());let mut art=SmartArt::sample(Layout::Process);art.nodes[0].frame=Some(Frame::new(f32::NAN,0.,0.2,0.2));assert!(art.validate().is_err());let mut art=SmartArt::sample(Layout::Process);art.nodes[0].frame=Some(Frame::new(f32::INFINITY,0.,0.2,0.2));assert!(art.validate().is_err());let mut art=SmartArt::sample(Layout::Process);art.nodes[0].text="bad\u{1}".into();assert!(art.validate().is_err());let mut art=SmartArt::sample(Layout::Process);art.nodes[0].frame=Some(Frame::new(0.9,0.2,0.2,0.2));assert!(art.validate().is_err());let mut art=SmartArt::sample(Layout::Process);art.colors=vec![0x1000000];assert!(art.validate().is_err());let mut art=SmartArt::sample(Layout::Process);art.colors=vec![0;MAX_COLORS+1];assert!(art.validate().is_err());let mut art=SmartArt::sample(Layout::Process);art.connections=Some(vec![Connection{source:1,target:99}]);assert!(art.validate().is_err());let mut art=SmartArt::sample(Layout::Process);art.connections=Some(vec![Connection{source:1,target:2},Connection{source:1,target:2}]);assert!(art.validate().is_err());let mut art=SmartArt::sample(Layout::Process);art.connections=Some(vec![Connection{source:1,target:2},Connection{source:2,target:1}]);assert!(art.validate().is_ok());let mut art=SmartArt::sample(Layout::Process);art.next_node_id=2;assert!(art.validate().is_err());let mut art=SmartArt::sample(Layout::Process);art.nodes.clear();assert!(art.validate().is_err());let too_many=(0..=MAX_NODES).map(|i|format!("Node {i}")).collect::<Vec<_>>().join("\n");assert!(SmartArt::from_text(Layout::Process,&too_many).is_err());}
    #[test]
    fn legacy_three_layout_data_keeps_implicit_node_identity(){let data=r#"<dgm:dataModel><dgm:ptLst><dgm:pt modelId="0" type="doc"/><dgm:pt modelId="1" type="node"><dgm:t><a:t>A</a:t></dgm:t></dgm:pt><dgm:pt modelId="2" type="node"><dgm:t><a:t>B</a:t></dgm:t></dgm:pt></dgm:ptLst><dgm:cxnLst><dgm:cxn modelId="3" type="parOf" srcId="0" destId="1"/><dgm:cxn modelId="4" type="parOf" srcId="1" destId="2"/></dgm:cxnLst></dgm:dataModel>"#;for layout in [Layout::Process,Layout::Hierarchy,Layout::Cycle]{let art=SmartArt::read(data,layout).unwrap();assert_eq!(art.nodes.iter().map(|node|node.id).collect::<Vec<_>>(),[1,2]);assert_eq!(art.nodes[1].parent,Some(0));assert_eq!(art.next_node_id,3);}}
    #[test]
    fn smartart_reader_rejects_duplicate_or_inconsistent_standard_references(){let data=r#"<dgm:dataModel><dgm:ptLst><dgm:pt modelId="0" type="doc"/><dgm:pt modelId="1" type="node"><dgm:t><a:t>A</a:t></dgm:t></dgm:pt><dgm:pt modelId="2" type="node"><dgm:t><a:t>B</a:t></dgm:t></dgm:pt></dgm:ptLst><dgm:cxnLst><dgm:cxn modelId="3" type="parOf" srcId="0" destId="1"/><dgm:cxn modelId="4" type="parOf" srcId="1" destId="2"/></dgm:cxnLst></dgm:dataModel>"#;let duplicate_node=data.replace("modelId=\"2\" type=\"node\"","modelId=\"1\" type=\"node\"");assert!(SmartArt::read(&duplicate_node,Layout::Process).is_none());let duplicate_connection=data.replace("modelId=\"4\" type=\"parOf\"","modelId=\"3\" type=\"parOf\"");assert!(SmartArt::read(&duplicate_connection,Layout::Process).is_none());let invalid_endpoint=data.replace("destId=\"2\"","destId=\"99\"");assert!(SmartArt::read(&invalid_endpoint,Layout::Process).is_none());}
    #[test]
    fn smartart_reader_bounds_namespace_free_xml_before_tree_construction(){let valid=r#"<dataModel><ptLst><pt modelId="0" type="doc"/><pt modelId="1" type="node"><t><a>A</a></t></pt></ptLst><cxnLst><cxn modelId="2" type="parOf" srcId="0" destId="1"/></cxnLst></dataModel>"#;assert!(SmartArt::read(valid,Layout::Process).is_some());assert!(SmartArt::read(&format!("{valid}{valid}"),Layout::Process).is_none());assert!(SmartArt::read(&valid.replace("<dataModel>","<!DOCTYPE dataModel><dataModel>"),Layout::Process).is_none());assert!(SmartArt::read(&format!("<dataModel>{}{valid}</dataModel>","<n>".repeat(MAX_NATIVE_XML_DEPTH)),Layout::Process).is_none());assert!(SmartArt::read(&format!("<dataModel>{}{valid}</dataModel>","<n/>".repeat(MAX_NATIVE_XML_NODES)),Layout::Process).is_none());assert!(SmartArt::read(&format!("<dataModel>{}</dataModel>"," ".repeat(MAX_NATIVE_XML_BYTES)),Layout::Process).is_none());assert!(SmartArt::read("<dataModel><ptLst>",Layout::Process).is_none());}

    #[test]
    fn smartart_routes_are_sorted_explicit_and_transactional(){
        let mut automatic=SmartArt::from_text(Layout::Process,"A\nB\nC").unwrap();let first=Connection{source:1,target:2};
        assert!(!automatic.set_connection_route(first,None).unwrap());assert!(automatic.connections.is_none());
        let before=automatic.clone();assert!(automatic.set_connection_route(Connection{source:1,target:99},None).is_err());assert_eq!(automatic,before);
        assert!(automatic.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap());assert_eq!(automatic.connections,Some(vec![first,Connection{source:2,target:3}]));
        assert!(!automatic.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap());assert!(automatic.set_connection_route(first,None).unwrap());assert!(automatic.routes.is_empty());assert_eq!(automatic.connections,Some(vec![first,Connection{source:2,target:3}]));
        let mut art=SmartArt::from_text(Layout::Grid,"A\nB\nC").unwrap();let edges=[Connection{source:3,target:1},Connection{source:1,target:2},Connection{source:2,target:3}];art.set_connections(Some(edges.to_vec())).unwrap();
        for edge in [edges[0],edges[2],edges[1]]{assert!(art.set_connection_route(edge,Some(ElbowAxis::Vertical)).unwrap());}
        assert_eq!(art.routes.iter().map(|route|(route.edge.source,route.edge.target)).collect::<Vec<_>>(),vec![(1,2),(2,3),(3,1)]);
        let mut invalid=art.clone();invalid.routes.push(invalid.routes[0]);assert!(invalid.validate().is_err());
        let mut invalid=art.clone();invalid.routes[0].edge=Connection{source:1,target:3};assert!(invalid.validate().is_err());
    }

    #[test]
    fn smartart_route_paths_follow_hv_ports_ties_and_degenerate_geometry(){
        let mut horizontal=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();horizontal.set_connections(Some(vec![Connection{source:1,target:2}])).unwrap();horizontal.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();horizontal.set_node_frame(2,Frame::new(0.6,0.6,0.2,0.2)).unwrap();horizontal.set_connection_route(Connection{source:1,target:2},Some(ElbowAxis::Horizontal)).unwrap();
        let expected=vec![(0.3,0.2),(0.45,0.2),(0.45,0.7),(0.6,0.7)];let actual=horizontal.connector_paths();assert_eq!(actual[0].len(),4);for (a,b) in actual[0].iter().zip(expected){assert!((a.0-b.0).abs()<1e-6&&(a.1-b.1).abs()<1e-6);}
        let mut vertical=horizontal.clone();vertical.set_connection_route(Connection{source:1,target:2},Some(ElbowAxis::Vertical)).unwrap();let expected=vec![(0.2,0.3),(0.2,0.45),(0.7,0.45),(0.7,0.6)];let actual=vertical.connector_paths();assert_eq!(actual[0].len(),4);for (a,b) in actual[0].iter().zip(expected){assert!((a.0-b.0).abs()<1e-6&&(a.1-b.1).abs()<1e-6);}
        let mut tie=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();tie.set_connections(Some(vec![Connection{source:1,target:2}])).unwrap();tie.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();tie.set_node_frame(2,Frame::new(0.1,0.7,0.2,0.2)).unwrap();tie.set_connection_route(Connection{source:1,target:2},Some(ElbowAxis::Horizontal)).unwrap();let path=&tie.connector_paths()[0];assert!((path[0].0-0.3).abs()<1e-6&&(path[0].1-0.2).abs()<1e-6);assert!((path[3].0-0.1).abs()<1e-6&&(path[3].1-0.8).abs()<1e-6);
        let mut vertical_tie=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();vertical_tie.set_connections(Some(vec![Connection{source:1,target:2}])).unwrap();vertical_tie.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();vertical_tie.set_node_frame(2,Frame::new(0.6,0.1,0.2,0.2)).unwrap();vertical_tie.set_connection_route(Connection{source:1,target:2},Some(ElbowAxis::Vertical)).unwrap();let path=&vertical_tie.connector_paths()[0];assert!((path[0].0-0.2).abs()<1e-6&&(path[0].1-0.3).abs()<1e-6);assert!((path[3].0-0.7).abs()<1e-6&&(path[3].1-0.1).abs()<1e-6);
        let mut touching=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();touching.set_connections(Some(vec![Connection{source:1,target:2}])).unwrap();touching.set_node_frame(1,Frame::new(0.1,0.2,0.2,0.2)).unwrap();touching.set_node_frame(2,Frame::new(0.3,0.2,0.2,0.2)).unwrap();touching.set_connection_route(Connection{source:1,target:2},Some(ElbowAxis::Horizontal)).unwrap();assert_eq!(touching.connector_paths(),vec![vec![(0.3,0.3)]]);
        let straight=horizontal.clone();let expected=straight.connectors().into_iter().map(|(a,b)|vec![a,b]).collect::<Vec<_>>();let mut unroute=straight;unroute.set_connection_route(Connection{source:1,target:2},None).unwrap();assert_eq!(unroute.connector_paths(),expected);
    }

    #[test]
    fn smartart_polyline_routes_are_transactional_bounded_and_node_anchored(){
        let edge=Connection{source:1,target:2};let mut art=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();art.set_connections(Some(vec![edge])).unwrap();art.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.7,0.6,0.2,0.2)).unwrap();
        let points=vec![(0.4,0.32),(0.6,0.66)];assert!(art.set_connection_waypoints(edge,points.clone()).unwrap());assert!(art.routes.is_empty());assert_eq!(art.polylines[0].points,points);let path=art.connector_paths();assert_eq!(&path[0][..3],&[(0.3,0.2),points[0],points[1]]);assert!((path[0][3].0-0.7).abs()<1e-6&&(path[0][3].1-0.7).abs()<1e-6);
        let mut moved=art.clone();moved.set_node_frame(1,Frame::new(0.1,0.3,0.2,0.2)).unwrap();let path=moved.connector_paths();assert!((path[0][0].0-0.3).abs()<1e-6&&(path[0][0].1-0.4).abs()<1e-6);assert_eq!(&path[0][1..3],points.as_slice());assert!((path[0][3].0-0.7).abs()<1e-6&&(path[0][3].1-0.7).abs()<1e-6);
        let before=art.clone();for invalid in [vec![],vec![(f32::NAN,0.5)],vec![(f32::INFINITY,0.5)],vec![(-0.01,0.5)],vec![(0.5,1.01)],vec![(0.5,0.5);MAX_ROUTE_WAYPOINTS+1]]{assert!(art.set_connection_waypoints(edge,invalid).is_err());assert_eq!(art,before);}
        assert!(art.set_connection_route(edge,Some(ElbowAxis::Horizontal)).unwrap());assert!(art.polylines.is_empty());assert!(art.set_connection_waypoints(edge,points).unwrap());assert!(art.routes.is_empty());assert!(art.set_connection_route(edge,None).unwrap());assert!(art.polylines.is_empty());
        let mut malformed=before.clone();malformed.polylines[0].points[0].0=f32::NAN;assert!(malformed.validate().is_err());let mut malformed=before.clone();malformed.polylines[0].points.push((0.2,0.2));assert!(malformed.validate().is_ok());while malformed.polylines[0].points.len()<=MAX_ROUTE_WAYPOINTS{malformed.polylines[0].points.push((0.2,0.2));}assert!(malformed.validate().is_err());let mut invalid=art.clone();invalid.colors.push(0x1000000);let snapshot=invalid.clone();assert!(invalid.set_connection_waypoints(edge,vec![(0.5,0.5)]).is_err());assert_eq!(invalid,snapshot);
        let mut deleted=before;deleted.remove_node(1).unwrap();assert!(deleted.polylines.is_empty());assert!(deleted.connections.as_ref().unwrap().is_empty());
    }

    #[test]
    fn smartart_edge_mutations_clear_routes_but_layout_changes_keep_them(){
        let first=Connection{source:1,target:2};let second=Connection{source:2,target:1};let mut art=SmartArt::from_text(Layout::Process,"A\nB").unwrap();art.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();art.set_layout(Layout::Grid).unwrap();assert_eq!(art.routes.len(),1);
        art.set_connections(Some(vec![second])).unwrap();assert!(art.routes.is_empty());assert!(!art.set_connection_route(second,None).unwrap());art.set_connection_route(second,Some(ElbowAxis::Vertical)).unwrap();art.remove_node(1).unwrap();assert!(art.routes.is_empty());
        let mut reset=SmartArt::from_text(Layout::Process,"A\nB").unwrap();reset.set_connection_route(first,Some(ElbowAxis::Vertical)).unwrap();reset.reset_connections().unwrap();assert!(reset.routes.is_empty());assert!(reset.connections.is_none());
        let mut invalid=SmartArt::from_text(Layout::Process,"A\nB").unwrap();invalid.colors.push(0x1000000);let before=invalid.clone();assert!(invalid.set_connection_route(first,Some(ElbowAxis::Horizontal)).is_err());assert_eq!(invalid,before);
    }

    #[test]
    fn smartart_routes_validate_for_every_layout_and_node_count(){
        for layout in [Layout::Process,Layout::Hierarchy,Layout::Cycle,Layout::List,Layout::Grid,Layout::Radial,Layout::Pyramid]{for n in 1..=MAX_NODES{let text=(0..n).map(|i|format!("N{i}")).collect::<Vec<_>>().join("\n");let mut art=SmartArt::from_text(layout,&text).unwrap();let edges=(1..n as u32).map(|id|Connection{source:id,target:id+1}).collect::<Vec<_>>();art.set_connections(Some(edges.clone())).unwrap();for (index,edge) in edges.iter().copied().enumerate(){art.set_connection_route(edge,Some(if index%2==0{ElbowAxis::Horizontal}else{ElbowAxis::Vertical})).unwrap();}art.validate().unwrap();let paths=art.connector_paths();assert_eq!(paths.len(),edges.len(),"{layout:?} {n}");assert!(paths.iter().all(|path|!path.is_empty()&&path.len()<=4),"{layout:?} {n}");}}
    }

    #[test]
    fn reconnecting_an_edge_removes_its_old_route(){
        let old=Connection{source:1,target:2};let other=Connection{source:2,target:3};let replacement=Connection{source:1,target:3};let mut art=SmartArt::from_text(Layout::Grid,"A\nB\nC").unwrap();art.set_connections(Some(vec![old,other])).unwrap();art.set_connection_route(old,Some(ElbowAxis::Horizontal)).unwrap();art.set_connections(Some(vec![replacement,other])).unwrap();assert!(art.routes.is_empty());assert_eq!(art.connections,Some(vec![replacement,other]));let(from,to)=art.connectors()[0];assert_eq!(art.connector_paths()[0],vec![from,to]);
    }

    #[test]
    fn reconnecting_an_edge_removes_its_old_polyline(){
        let old=Connection{source:1,target:2};let other=Connection{source:2,target:3};let replacement=Connection{source:1,target:3};let mut art=SmartArt::from_text(Layout::Grid,"A\nB\nC").unwrap();art.set_connections(Some(vec![old,other])).unwrap();art.set_connection_waypoints(old,vec![(0.4,0.4)]).unwrap();art.set_connections(Some(vec![replacement,other])).unwrap();assert!(art.polylines.is_empty());assert_eq!(art.connections,Some(vec![replacement,other]));let(from,to)=art.connectors()[0];assert_eq!(art.connector_paths()[0],vec![from,to]);
    }
}
