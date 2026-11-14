//! Logical nodes and layout of editable diagrams.
use pureoffice_opc::xml;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Layout { Process, Hierarchy, Cycle }
impl Layout {
    pub fn name(self) -> &'static str { match self { Self::Process=>"process",Self::Hierarchy=>"hierarchy",Self::Cycle=>"cycle" } }
    pub fn of(s: &str) -> Option<Self> { let s=s.to_ascii_lowercase(); if s.contains("hierarchy") || s.contains("orgchart") { Some(Self::Hierarchy) } else if s.contains("cycle") { Some(Self::Cycle) } else if s.contains("process") { Some(Self::Process) } else { None } }
}
#[derive(Clone,Debug,PartialEq)]
pub struct Node { pub text: String, pub parent: Option<usize> }
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub enum Style { #[default] Flat,Outline,Shadow }
impl Style {
    pub fn name(self) -> &'static str { match self {Self::Flat=>"flat",Self::Outline=>"outline",Self::Shadow=>"shadow"} }
    pub fn of(s:&str) -> Option<Self> { match s {"flat"=>Some(Self::Flat),"outline"=>Some(Self::Outline),"shadow"=>Some(Self::Shadow),_=>None} }
}
#[derive(Clone,Debug,PartialEq)]
pub struct SmartArt { pub layout: Layout, pub nodes: Vec<Node>,pub colors:Vec<u32>,pub style:Style }
impl SmartArt {
    pub fn sample(layout: Layout) -> Self { Self { layout,nodes:vec![Node { text:"开始".into(),parent:None },Node { text:"处理".into(),parent:(layout==Layout::Hierarchy).then_some(0) },Node { text:"完成".into(),parent:(layout==Layout::Hierarchy).then_some(0) }],colors:vec![],style:Style::Flat } }
    pub fn color(&self,i:usize) -> Option<u32> { (!self.colors.is_empty()).then(||self.colors[i%self.colors.len()]&0xFFFFFF) }
    pub fn font_size(width:f32,node_width:f32,node_height:f32) -> f32 { (width/40.).min((node_width-8.).max(4.)).min((node_height-8.).max(4.)/1.2).clamp(4.,22.) }
    pub fn text(&self) -> String { self.nodes.iter().enumerate().map(|(i,n)| format!("{}{}","  ".repeat(self.depth(i)),n.text)).collect::<Vec<_>>().join("\n") }
    pub fn from_text(layout: Layout, text: &str) -> Result<Self,String> {
        let mut nodes:Vec<Node>=vec![]; let mut levels:Vec<usize>=vec![];
        for line in text.lines().filter(|s|!s.trim().is_empty()) {
            let spaces=line.chars().take_while(|c|*c==' ').count();
            if !spaces.is_multiple_of(2) { return Err("每层缩进两个空格 / Use two spaces per level".into()); }
            let depth=if layout==Layout::Hierarchy { spaces/2 } else { 0 };
            if depth>levels.len() { return Err("层级不能跳级 / Missing parent level".into()); }
            let parent=depth.checked_sub(1).map(|d|levels[d]); levels.truncate(depth); levels.push(nodes.len());
            nodes.push(Node { text:line.trim().into(),parent });
        }
        if nodes.is_empty() || nodes.len()>32 { return Err("请输入 1–32 个节点 / Enter 1–32 nodes".into()); }
        Ok(Self { layout,nodes,colors:vec![],style:Style::Flat })
    }
    pub fn with_text(&self,text:&str) -> Result<Self,String> { let mut next=Self::from_text(self.layout,text)?; next.colors=self.colors.clone(); next.style=self.style; Ok(next) }
    fn depth(&self, i: usize) -> usize {
        let mut depth=0; let mut at=i;
        while let Some(p)=self.nodes.get(at).and_then(|n|n.parent) { if p>=at { break; } depth+=1; at=p; } depth
    }
    /// Normalized frames, used by both the native cache and the editor.
    pub fn boxes(&self) -> Vec<(f32,f32,f32,f32)> {
        let n=self.nodes.len().max(1);
        match self.layout {
            Layout::Process => (0..n).map(|i| (0.03+i as f32*0.94/n as f32,0.3,0.8/n as f32,0.4)).collect(),
            Layout::Cycle => (0..n).map(|i| { let a=std::f32::consts::TAU*i as f32/n as f32-std::f32::consts::FRAC_PI_2; let size=if n==1 {0.2} else {(0.384*(std::f32::consts::PI/n as f32).sin()).min(0.2)}; (0.5+0.32*a.cos()-size/2.,0.5+0.32*a.sin()-size/2.,size,size) }).collect(),
            Layout::Hierarchy => { let depths:Vec<_>=(0..n).map(|i|self.depth(i)).collect(); let levels=depths.iter().max().copied().unwrap_or(0)+1;
                let mut children=vec![vec![];n]; let mut roots=vec![];
                for i in 0..n { if let Some(p)=self.nodes.get(i).and_then(|v|v.parent).filter(|p|*p<i) {children[p].push(i);} else {roots.push(i);} }
                fn place(i:usize,children:&[Vec<usize>],next:&mut usize,spans:&mut [(usize,usize)]) { let start=*next; if children[i].is_empty() {*next+=1;} else { for &child in &children[i] {place(child,children,next,spans);} } spans[i]=(start,*next); }
                let mut spans=vec![(0,0);n]; let mut leaves=0; for i in roots {place(i,&children,&mut leaves,&mut spans);}
                (0..n).map(|i| { let (a,b)=spans[i]; let width=(0.8*(b-a) as f32/leaves.max(1) as f32).min(0.28); let center=0.03+0.94*(a+b) as f32/(2*leaves.max(1)) as f32; (center-width/2.,0.04+depths[i] as f32*0.92/levels as f32,width,0.55/levels as f32) }).collect()
            }
        }
    }
    pub fn edges(&self) -> Vec<(usize,usize)> { match self.layout { Layout::Hierarchy=>self.nodes.iter().enumerate().filter_map(|(i,n)|n.parent.filter(|p|*p<i).map(|p|(p,i))).collect(), Layout::Process=>(1..self.nodes.len()).map(|i|(i-1,i)).collect(), Layout::Cycle=>(0..self.nodes.len()).filter(|_|self.nodes.len()>1).map(|i|(i,(i+1)%self.nodes.len())).collect() } }
    pub fn connectors(&self) -> Vec<((f32,f32),(f32,f32))> {
        let frames=self.boxes(); self.edges().into_iter().filter_map(|(a,b)| {
            let (ax,ay,aw,ah)=*frames.get(a)?; let (bx,by,bw,bh)=*frames.get(b)?; let (ac,bc)=((ax+aw/2.,ay+ah/2.),(bx+bw/2.,by+bh/2.)); let (dx,dy)=(bc.0-ac.0,bc.1-ac.1);
            if dx.abs()+dy.abs()<f32::EPSILON {return None;}
            let t=((aw/2.)/dx.abs()).min((ah/2.)/dy.abs()).min(0.5); let u=((bw/2.)/dx.abs()).min((bh/2.)/dy.abs()).min(0.5);
            Some(((ac.0+dx*t,ac.1+dy*t),(bc.0-dx*u,bc.1-dy*u)))
        }).collect()
    }
    pub fn read(data: &str, layout: Layout) -> Option<Self> {
        let root=xml::parse(data)?; let points=root.find("ptLst")?;
        let pts:Vec<_>=points.children.iter().filter(|n|n.name=="pt" && n.attr("type").is_none_or(|t|t=="node")).collect();
        if pts.is_empty() || pts.len()>32 { return None; }
        let mut nodes:Vec<_>=pts.iter().map(|n| Node { text:n.find("t").map(|n|n.texts()).unwrap_or_default(),parent:None }).collect();
        if let Some(cxns)=root.find("cxnLst") { for c in &cxns.children { if c.attr("type").is_none_or(|t|t=="parOf") {
            let from=pts.iter().position(|p|p.attr("modelId")==c.attr("srcId")); let to=pts.iter().position(|p|p.attr("modelId")==c.attr("destId"));
            if let (Some(a),Some(b))=(from,to) { if a>=b { return None; } nodes[b].parent=Some(a); }
        } } }
        Some(Self { layout,nodes,colors:vec![],style:Style::Flat })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smartart_hierarchy_text_and_frames() {
        let d=SmartArt::from_text(Layout::Hierarchy,"总经理\n  研发\n    工程\n  销售").unwrap(); assert_eq!(d.nodes[2].parent,Some(1)); assert_eq!(d.nodes[3].parent,Some(0)); assert_eq!(SmartArt::from_text(Layout::Hierarchy,&d.text()).unwrap(),d);
        assert!(SmartArt::from_text(Layout::Hierarchy,"  orphan").is_err()); assert!(SmartArt::from_text(Layout::Process,"").is_err());
        for (x,y,w,h) in d.boxes() { assert!(x>=0. && y>=0. && x+w<=1. && y+h<=1.); }
    }
    #[test]
    fn smartart_dense_cycles_and_branch_centers() {
        for n in 1..=32 { let text=(0..n).map(|i|format!("Node {i}")).collect::<Vec<_>>().join("\n"); let art=SmartArt::from_text(Layout::Cycle,&text).unwrap(); let frames=art.boxes();
            for (i,&(x,y,w,h)) in frames.iter().enumerate() { assert!(x>=0. && y>=0. && x+w<=1. && y+h<=1.); for &(xx,yy,ww,hh) in frames.iter().skip(i+1) { assert!(x+w<=xx || xx+ww<=x || y+h<=yy || yy+hh<=y,"overlap in {n} nodes"); } }
        }
        let art=SmartArt::from_text(Layout::Hierarchy,"Root\n  Left\n    One\n    Two\n  Right\nOther").unwrap(); let frames=art.boxes(); let center=|i:usize|frames[i].0+frames[i].2/2.;
        assert!((center(1)-(center(2)+center(3))/2.).abs()<1e-6); assert!(center(4)<center(5));
    }
    #[test]
    fn smartart_text_edit_keeps_palette_and_style() {
        let mut art=SmartArt::sample(Layout::Process); art.colors=vec![0x112233,0xAABBCC]; art.style=Style::Shadow;
        let edited=art.with_text("First\nSecond\nThird\nFourth").unwrap(); assert_eq!(edited.style,Style::Shadow); assert_eq!(edited.colors,art.colors); assert_eq!(edited.color(3),Some(0xAABBCC));
        assert!(art.with_text("").is_err()); assert_eq!(art.nodes.len(),3);
        let frames=art.boxes(); let edge=art.connectors()[0]; assert!((edge.0.0-(frames[0].0+frames[0].2)).abs()<1e-6); assert!((edge.1.0-frames[1].0).abs()<1e-6);
    }
}
