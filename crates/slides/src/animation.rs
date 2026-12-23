use crate::{Direction,Rgb,Shape,xml::{El,parse}};
use std::collections::{HashMap,HashSet};

const LEGACY_WARNING_URI:&str="urn:pureoffice:legacy-animation-warnings";
const PRESENTATION_NS:&str="http://schemas.openxmlformats.org/presentationml/2006/main";
const LEGACY_WARNING_LIMIT:usize=32;
const LEGACY_WARNING_TEXT_LIMIT:usize=512;
const MALFORMED_LEGACY_WARNING:&str="Malformed legacy animation warning marker; slide remains read-only";

type Namespaces=HashMap<String,String>;

fn scoped(el:&El,parent:&Namespaces)->Namespaces {
    let mut scope=parent.clone();
    for (key,value) in &el.attrs {
        if key=="xmlns" {scope.insert(String::new(),value.clone());}
        else if let Some(prefix)=key.strip_prefix("xmlns:") {scope.insert(prefix.to_string(),value.clone());}
    }scope
}

fn named(el:&El,scope:&Namespaces,namespace:&str,local:&str)->bool {
    let (prefix,name)=el.name.split_once(':').unwrap_or(("",el.name.as_str()));
    name==local&&scope.get(prefix).is_some_and(|uri|uri==namespace)
}

fn extension_lists(root:&El)->Option<Vec<(&El,Namespaces)>> {
    let scope=scoped(root,&Namespaces::new());
    if !named(root,&scope,PRESENTATION_NS,"sld") {return None;}
    Some(root.kids.iter().filter_map(|list| {
        let list_scope=scoped(list,&scope);
        named(list,&list_scope,PRESENTATION_NS,"extLst").then_some((list,list_scope))
    }).collect())
}

fn marker_extensions(root:&El)->Option<Vec<(&El,Namespaces)>> {
    let mut found=Vec::new();
    for (list,list_scope) in extension_lists(root)? {
        for ext in &list.kids {
            let ext_scope=scoped(ext,&list_scope);
            if named(ext,&ext_scope,PRESENTATION_NS,"ext")
                &&ext.attrs.iter().any(|(key,value)|key=="uri"&&value==LEGACY_WARNING_URI) {
                found.push((ext,ext_scope));
            }
        }
    }Some(found)
}

fn marker_messages(ext:&El,ext_scope:&Namespaces)->Option<Vec<String>> {
    if !ext.text.trim().is_empty()||ext.kids.len()!=1 {return None;}
    let payload=&ext.kids[0];let payload_scope=scoped(payload,ext_scope);
    if !named(payload,&payload_scope,LEGACY_WARNING_URI,"legacyAnimationWarnings")||!payload.text.trim().is_empty()||payload.kids.is_empty() {return None;}
    let mut messages=Vec::new();
    for warning in &payload.kids {
        let warning_scope=scoped(warning,&payload_scope);
        if !named(warning,&warning_scope,LEGACY_WARNING_URI,"warning")||!warning.kids.is_empty() {return None;}
        messages.push(warning.text.clone());
    }
    let messages=bounded_warnings(messages);(!messages.is_empty()).then_some(messages)
}

fn bounded_warnings(warnings:impl IntoIterator<Item=String>)->Vec<String> {
    let mut out=Vec::new();let mut seen=HashSet::new();
    for warning in warnings {
        let warning:String=warning.chars().take(LEGACY_WARNING_TEXT_LIMIT).collect();
        if !warning.is_empty()&&seen.insert(warning.clone()) {out.push(warning);if out.len()==LEGACY_WARNING_LIMIT {break;}}
    }out
}

fn legacy_warnings(root:&El)->Vec<String> {
    let mut warnings=Vec::new();
    for (ext,scope) in marker_extensions(root).unwrap_or_default() {
        match marker_messages(ext,&scope) {Some(values)=>warnings.extend(values),None=>warnings.push(MALFORMED_LEGACY_WARNING.into())}
    }bounded_warnings(warnings)
}

fn xml_text(s:&str)->String {
    s.replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;").replace('\'',"&apos;")
}

fn legacy_warning_xml(warnings:&[String])->String {
    let values=bounded_warnings(warnings.iter().cloned()).into_iter().map(|w|format!("<po:warning>{}</po:warning>",xml_text(&w))).collect::<String>();
    format!("<p:ext xmlns:p=\"{PRESENTATION_NS}\" uri=\"{LEGACY_WARNING_URI}\"><po:legacyAnimationWarnings xmlns:po=\"{LEGACY_WARNING_URI}\">{values}</po:legacyAnimationWarnings></p:ext>")
}

pub(crate) fn set_legacy_warnings(xml:&str,warnings:&[String])->Option<String> {
    let warnings=bounded_warnings(warnings.iter().cloned());if warnings.is_empty() {return Some(xml.into());}
    let root=parse(xml)?;let lists=extension_lists(&root)?;let mut spans=marker_extensions(&root)?.into_iter().map(|(e,_)|e.span).collect::<Vec<_>>();
    let marker=legacy_warning_xml(&warnings);
    let mut out=xml.to_string();
    if !spans.is_empty() {
        spans.sort_unstable();
        for (i,span) in spans.iter().enumerate().rev() {out.replace_range(span.0..span.1,if i==0 {&marker}else{""});}
        return Some(out);
    }
    if let Some((list,_))=lists.first() {
        let close=xml[list.span.0..list.span.1].rfind("</")?+list.span.0;
        out.insert_str(close,&marker);
    }else {
        let close=xml[..root.span.1].rfind("</")?;
        out.insert_str(close,&format!("<p:extLst xmlns:p=\"{PRESENTATION_NS}\">{marker}</p:extLst>"));
    }Some(out)
}

/// Entrances and exits (`exit` picks which), 强调 emphasis effects, and motion paths.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Effect {Appear,Fade,Fly,Wipe,Zoom,Pulse,Grow,Spin,Transparency,Color,Path}
impl Effect {
    pub fn emphasis(self)->bool {matches!(self,Effect::Pulse|Effect::Grow|Effect::Spin|Effect::Transparency|Effect::Color)}
    /// Neither entrance nor exit: the shape stays visible.
    pub fn lasting(self)->bool {self.emphasis()||self==Effect::Path}
    /// Grow: scale; Spin: degrees; Transparency: resulting opacity; Pulse: peak scale.
    pub fn default_amount(self)->f32 {match self {Effect::Pulse=>1.05,Effect::Grow=>1.5,Effect::Spin=>360.,Effect::Transparency=>0.5,_=>0.}}
    fn preset(self)->u32 {match self {Effect::Appear=>1,Effect::Fade=>10,Effect::Fly=>2,Effect::Wipe=>22,Effect::Zoom=>23,Effect::Pulse=>26,Effect::Grow=>6,Effect::Spin=>8,Effect::Transparency=>9,Effect::Color=>1,Effect::Path=>0}}
}
/// Motion-path presets: names, presetID, points (fractions of the slide, from the shape) and whether they are cubic segments.
pub fn motion_presets()->Vec<(&'static str,&'static str,u32,Vec<(f32,f32)>,bool)> {vec![
    ("直线向下","Line down",42,vec![(0.,0.),(0.,0.25)],false),
    ("直线向上","Line up",64,vec![(0.,0.),(0.,-0.25)],false),
    ("直线向左","Line left",35,vec![(0.,0.),(-0.25,0.)],false),
    ("直线向右","Line right",63,vec![(0.,0.),(0.25,0.)],false),
    ("弧形","Arc",37,vec![(0.,0.),(0.,0.2),(0.25,0.2),(0.25,0.)],true),
    ("锯齿","Zigzag",0,vec![(0.,0.),(0.08,-0.1),(0.16,0.),(0.24,-0.1),(0.32,0.)],false),
]}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Trigger {Click,WithPrevious,AfterPrevious}
#[derive(Clone,Debug,PartialEq)]
pub struct Animation {
    pub shape:u32,
    pub effect:Effect,
    pub exit:bool,
    pub direction:Direction,
    pub trigger:Trigger,
    pub duration_ms:u32,
    pub delay_ms:u32,
    /// See [`Effect::default_amount`].
    pub amount:f32,
    /// Color change: the new fill.
    pub color:Rgb,
    /// Motion path points; with `curve`, a start and then three points per cubic segment.
    pub path:Vec<(f32,f32)>,
    pub curve:bool,
    /// presetID of a motion path (it names the path in other editors).
    pub preset:u32,
    /// Ease in / ease out, 1/1000 %.
    pub accel:u32,
    pub decel:u32,
}
impl Animation {
    pub fn new(shape:u32,effect:Effect,exit:bool) -> Self {
        let (preset,path,curve)=if effect==Effect::Path {let (_,_,id,p,c)=motion_presets().swap_remove(3);(id,p,c)}else{(0,vec![],false)};
        let duration_ms=if effect.lasting()&&effect!=Effect::Pulse {2000}else{500};
        Self {shape,effect,exit:exit&&!effect.lasting(),direction:Direction::Left,trigger:Trigger::Click,duration_ms,delay_ms:0,amount:effect.default_amount(),color:0xC00000,path,curve,preset,accel:0,decel:0}
    }
    /// A motion path from [`motion_presets`].
    pub fn motion(shape:u32,preset:usize) -> Self {
        let mut a=Self::new(shape,Effect::Path,false);
        if let Some((_,_,id,p,c))=motion_presets().into_iter().nth(preset) {a.preset=id;a.path=p;a.curve=c;}a
    }
    fn valid(&self)->bool {
        let path_ok=self.path.len()>=2&&self.path.iter().all(|(x,y)|x.is_finite()&&y.is_finite()&&x.abs()<=4.&&y.abs()<=4.)&&(!self.curve||(self.path.len()-1).is_multiple_of(3));
        let amount_ok=self.amount.is_finite()&&match self.effect {Effect::Pulse=>(1.0..=3.).contains(&self.amount),Effect::Grow=>(0.05..=10.).contains(&self.amount),Effect::Spin=>self.amount.abs()<=3600.,Effect::Transparency=>(0. ..=1.).contains(&self.amount),_=>true};
        amount_ok&&self.color<=0xFFFFFF&&self.accel.saturating_add(self.decel)<=100_000&&(!self.effect.lasting()||!self.exit)&&(self.effect!=Effect::Path||path_ok)&&(self.effect==Effect::Path||self.path.is_empty())
    }
    /// The motion offset (fractions of the slide) at progress `p`.
    pub fn path_at(&self,p:f32)->(f32,f32) {
        let pts=&self.path;if pts.len()<2 {return (0.,0.);}
        if self.curve {
            let n=(pts.len()-1)/3;if n==0 {return pts[0];}
            let t=p.clamp(0.,1.)*n as f32;let i=(t.floor() as usize).min(n-1);let t=t-i as f32;let [a,b,c,d]=[pts[3*i],pts[3*i+1],pts[3*i+2],pts[3*i+3]];let u=1.-t;
            let f=|a:f32,b:f32,c:f32,d:f32|u*u*u*a+3.*u*u*t*b+3.*u*t*t*c+t*t*t*d;
            return (f(a.0,b.0,c.0,d.0),f(a.1,b.1,c.1,d.1));
        }
        let lens:Vec<f32>=pts.windows(2).map(|w|((w[1].0-w[0].0).powi(2)+(w[1].1-w[0].1).powi(2)).sqrt()).collect();let total:f32=lens.iter().sum();
        if total<=0. {return pts[0];}
        let mut left=p.clamp(0.,1.)*total;
        for (i,l) in lens.iter().enumerate() {if left<=*l||i==lens.len()-1 {let t=if *l>0. {(left/l).min(1.)}else{1.};return (pts[i].0+(pts[i+1].0-pts[i].0)*t,pts[i].1+(pts[i+1].1-pts[i].1)*t);}left-=l;}
        pts[pts.len()-1]
    }
}
/// Ease-in/out of linear progress `p` (piecewise: accelerate, cruise, decelerate).
fn ease(p:f32,accel:u32,decel:u32)->f32 {
    let (a,d)=(accel as f32/100_000.,decel as f32/100_000.);if a+d<=0. {return p;}
    let v=1./(1.-a/2.-d/2.);
    if p<a {v*p*p/(2.*a)} else if p<=1.-d {v*(p-a/2.)} else {let r=1.-p;1.-v*r*r/(2.*d)}
}
fn path_text(pts:&[(f32,f32)],curve:bool)->String {
    let mut out=format!("M {} {}",pts[0].0,pts[0].1);
    for (i,(x,y)) in pts.iter().enumerate().skip(1) {if !curve {out.push_str(" L");}else if (i-1)%3==0 {out.push_str(" C");}out.push_str(&format!(" {x} {y}"));}
    out.push_str(" E");out
}
fn parse_path(s:&str)->Option<(Vec<(f32,f32)>,bool)> {
    let mut t=s.split_whitespace().peekable();if t.next()?!="M" {return None;}
    let num=|t:&mut std::iter::Peekable<std::str::SplitWhitespace>|->Option<f32> {t.next()?.parse::<f32>().ok().filter(|v|v.is_finite())};
    let mut pts=vec![(num(&mut t)?,num(&mut t)?)];let mut kind=None;
    while let Some(cmd)=t.next() {
        match cmd {
            "E"=>{if t.next().is_some() {return None;}break;}
            "L"|"C"=>{if kind.is_some_and(|k|k!=cmd) {return None;}kind=Some(cmd);for _ in 0..if cmd=="C" {3}else{1} {pts.push((num(&mut t)?,num(&mut t)?));}}
            _=>return None,
        }
    }
    (pts.len()>=2).then_some((pts,kind==Some("C")))
}
#[derive(Clone,Debug,Default,PartialEq)]
pub struct Animations {
    pub effects:Vec<Animation>,
    pub warnings:Vec<String>,
    pub dirty:bool,
}
fn ids(shapes:&[Shape],out:&mut HashSet<u32>) {for s in shapes {out.insert(s.id);ids(&s.children,out);}}
impl Animations {
    pub fn editable(&self) -> bool {self.warnings.is_empty()}
    pub fn validate(&self,effects:&[Animation],shapes:&[Shape]) -> Result<(),String> {
        if !self.editable() {return Err("不支持的时间树保留只读 / Unsupported timing tree is read-only".into());}
        let mut known=HashSet::new();ids(shapes,&mut known);
        if effects.len()>512 {return Err("每页最多 512 个效果 / At most 512 effects per slide".into());}
        if effects.iter().any(|a|!known.contains(&a.shape)||a.duration_ms>60_000||a.delay_ms>60_000||!matches!(a.effect,Effect::Fly|Effect::Wipe)&&a.direction!=Direction::Left) {return Err("目标、方向无效或时间超出 0–60 秒 / Invalid target/direction or time outside 0–60 seconds".into());}
        if effects.iter().any(|a|!a.valid()) {return Err("效果参数无效 / Invalid effect settings".into());}
        Ok(())
    }
    pub fn replace(&mut self,effects:Vec<Animation>,shapes:&[Shape]) -> Result<(),String> {self.validate(&effects,shapes)?;if effects!=self.effects {self.effects=effects;self.dirty=true;}Ok(())}
    pub fn reconcile(&mut self,shapes:&[Shape]) {
        if !self.editable() {return;}
        let mut known=HashSet::new();ids(shapes,&mut known);let before=self.effects.len();self.effects.retain(|a|known.contains(&a.shape));self.dirty|=before!=self.effects.len();
    }
    pub fn schedule(&self) -> Vec<Scheduled> {
        let mut out=vec![];let (mut build,mut start,mut end)=(0,0u64,0u64);
        for a in &self.effects {
            match a.trigger {Trigger::Click=> {build+=1;start=0;},Trigger::WithPrevious=>{},Trigger::AfterPrevious=>start=end}
            let begin=start+u64::from(a.delay_ms);end=begin+u64::from(a.duration_ms);start=begin;out.push(Scheduled {build,start:begin,end});
        }
        out
    }
    pub fn builds(&self) -> usize {self.effects.iter().filter(|a|a.trigger==Trigger::Click).count()}
    pub fn build_duration(&self,build:usize) -> u64 {self.schedule().iter().filter(|s|s.build==build).map(|s|s.end).max().unwrap_or(0)}
    pub fn final_visible(&self,shape:u32) -> bool {self.effects.iter().rev().find(|a|a.shape==shape&&!a.effect.lasting()).is_none_or(|a|!a.exit)}
    pub fn frame(&self,shape:u32,build:usize,time:u64) -> Frame {
        let mut f=Frame::default();if let Some(a)=self.effects.iter().find(|a|a.shape==shape&&!a.effect.lasting()) {f.visible=a.exit;}
        // What finished emphasis effects and paths leave behind.
        let (mut scale,mut rot,mut alpha,mut tint,mut at)=(1f32,0f32,1f32,None,(0f32,0f32));
        for (a,s) in self.effects.iter().zip(self.schedule()) {
            if a.shape!=shape||s.build>build {continue;}
            if s.build==build&&time<s.start {continue;}
            let p=if s.build<build||s.end==s.start {1.} else {(time.saturating_sub(s.start) as f32/(s.end-s.start) as f32).clamp(0.,1.)};
            let p=ease(p,a.accel,a.decel);
            if a.effect.lasting() {
                match a.effect {
                    Effect::Pulse=>scale*=1.+(a.amount-1.)*(p*std::f32::consts::PI).sin(),
                    Effect::Grow=>scale*=1.+(a.amount-1.)*p,
                    Effect::Spin=>rot+=a.amount*p,
                    Effect::Transparency=>alpha+=(a.amount-alpha)*p,
                    Effect::Color=>tint=Some((a.color,p)),
                    _=>{let (x,y)=a.path_at(p);at=(at.0+x,at.1+y);}
                }
                continue;
            }
            f=Frame::default();
            if p>=1. {f.visible= !a.exit;continue;}
            f.visible=true;let amount=if a.exit {1.-p}else{p};
            match a.effect {
                Effect::Appear=>f.visible= !a.exit,
                Effect::Fade=>f.opacity=amount,
                Effect::Fly=> {let d=1.-amount;match a.direction {Direction::Left=>f.dx= -d,Direction::Right=>f.dx=d,Direction::Up=>f.dy= -d,Direction::Down=>f.dy=d}},
                Effect::Wipe=> {f.clip=amount;f.direction=a.direction;},
                Effect::Zoom=>f.scale=amount,
                _=>{}
            }
        }
        f.scale*=scale;f.rot=rot;f.opacity*=alpha;f.tint=tint;f.mx=at.0;f.my=at.1;
        f
    }
}
#[derive(Clone,Copy,Debug,PartialEq)]
pub struct Scheduled {pub build:usize,pub start:u64,pub end:u64}
#[derive(Clone,Copy,Debug)]
pub struct Frame {pub visible:bool,pub opacity:f32,pub dx:f32,pub dy:f32,pub scale:f32,pub clip:f32,pub direction:Direction,
    /// Spin, degrees clockwise.
    pub rot:f32,
    /// Color change: the new fill and how far it has blended in.
    pub tint:Option<(Rgb,f32)>,
    /// Motion path offset, fractions of the slide.
    pub mx:f32,pub my:f32}
impl Default for Frame {fn default()->Self {Self {visible:true,opacity:1.,dx:0.,dy:0.,scale:1.,clip:1.,direction:Direction::Left,rot:0.,tint:None,mx:0.,my:0.}}}

fn walk<'a>(e:&'a El,out:&mut Vec<&'a El>)->bool {
    let mut pending=vec![(e,0)];
    while let Some((e,depth))=pending.pop() {
        if depth>64||out.len()>=32768 {return false;}
        out.push(e);
        if out.len().saturating_add(pending.len()).saturating_add(e.kids.len())>32768 {return false;}
        pending.extend(e.kids.iter().rev().map(|k|(k,depth+1)));
    }
    true
}
fn number(e:&El,key:&str)->Option<u32> {e.attr(key)?.parse().ok()}
fn direction(n:u32)->Option<Direction> {match n {8=>Some(Direction::Left),2=>Some(Direction::Right),1=>Some(Direction::Up),4=>Some(Direction::Down),_=>None}}
fn subtype(d:Direction)->u32 {match d {Direction::Left=>8,Direction::Right=>2,Direction::Up=>1,Direction::Down=>4}}
fn effect_nodes<'a>(e:&'a El,offset:u64,out:&mut Vec<(&'a El,u64)>) {
    let offset=offset.saturating_add(if e.local()=="cTn" {e.path(&["stCondLst","cond"]).and_then(|c|number(c,"delay")).unwrap_or(0) as u64}else{0});
    if e.local()=="cTn"&&e.attr("presetClass").is_some() {out.push((e,offset));return;}
    for k in &e.kids {effect_nodes(k,offset,out);}
}
pub(crate) fn read(root:&El,shapes:&[Shape])->Animations {
    let warnings=legacy_warnings(root);
    if !warnings.is_empty() {return Animations {effects:Vec::new(),warnings,dirty:false};}
    let Some(timing)=root.el("timing") else {return Animations::default();};
    let mut all=vec![];let bounded=walk(timing,&mut all);let mut out=Animations::default();
    let mut warn=|s:&str|out.warnings.push(s.to_string());
    if !bounded {warn("时间树超出节点／深度预算 / Timing tree exceeds node/depth budget");return out;}
    let mut ids_seen=HashSet::new();let mut eased=0usize;let mut eased_ok=0usize;let (mut behaviours,mut behaviours_ok)=(0usize,0usize);
    for e in &all {
        if e.local()=="cTn"&&let Some(id)=number(e,"id")&&!ids_seen.insert(id) {warn("重复的时间节点 ID / Duplicate timing node ID");}
        match e.local() {
            "audio"|"video"|"sndTgt"|"sndAc"=>warn("声音或媒体时间节点 / Sound or media timing"),
            "iterate"|"txEl"=>warn("逐字／逐段文字动画 / Text-by-letter or paragraph animation"),
            "cmd"=>warn("未支持的命令行为 / Unsupported command behavior"),
            _=>{}
        }
        if !matches!(e.local(),"timing"|"tnLst"|"par"|"seq"|"cTn"|"stCondLst"|"endCondLst"|"cond"|"tgtEl"|"sldTgt"|"tn"|"childTnLst"|"prevCondLst"|"nextCondLst"|"animEffect"|"cBhvr"|"attrNameLst"|"attrName"|"spTgt"|"set"|"to"|"strVal"|"anim"|"from"|"tavLst"|"tav"|"val"|"fltVal"|"bldLst"|"bldP"|"endSync"|"animMotion"|"animRot"|"animScale"|"animClr"|"by"|"srgbClr"|"rCtr") {warn(&format!("未支持的时间节点 / Unsupported timing node: {}",e.local()));}
        let attrs:&[&str]=match e.local() {"cTn"=>&["id","dur","presetID","presetClass","presetSubtype","nodeType","fill","restart","grpId","accel","decel","autoRev"],"animMotion"=>&["origin","path","pathEditMode","rAng","ptsTypes"],"animRot"=>&["by"],"animClr"=>&["clrSpc","dir"],"by"|"rCtr"=>&["x","y"],"srgbClr"=>&["val"],"seq"=>&["concurrent","nextAc","prevAc"],"cond"=>&["evt","delay"],"animEffect"=>&["transition","filter","prLst"],"cBhvr"=>&["additive","override","rctx"],"spTgt"|"tn"|"strVal"|"fltVal"=>&["spid","val"],"anim"=>&["calcmode","valueType"],"tav"=>&["tm"],"bldP"=>&["spid","grpId","uiExpand","build"],"endSync"=>&["evt"],_=>&[]};
        for (key,_) in &e.attrs {if !key.starts_with("xmlns")&&!attrs.contains(&key.as_str()) {warn(&format!("未支持的时间属性 / Unsupported timing attribute: {}@{key}",e.local()));}}
        if e.attrs.iter().any(|(k,_)|matches!(k.as_str(),"repeatCount"|"repeatDur")) {warn("重复、反向或变速 / Repeat, reverse or easing");}
        if matches!(e.local(),"animMotion"|"animRot"|"animScale"|"animClr") {behaviours+=1;}
        eased+=e.attrs.iter().filter(|(k,_)|matches!(k.as_str(),"autoRev"|"accel"|"decel")).count();
        if e.local()=="cond"&&e.find("spTgt").is_some() {warn("形状触发 / Shape triggers");}
        if e.attr("nodeType")==Some("interactiveSeq") {warn("交互时间序列 / Interactive sequence");}
        if e.local()=="bldLst"||e.local()=="bldP" {warn("文字构建 / Text builds");}
        if e.attr("fill").is_some_and(|v|v!="hold") {warn("未支持的时间填充模式 / Unsupported timing fill mode");}
        if e.local()=="cTn"&&e.attr("nodeType").is_some_and(|v|!matches!(v,"tmRoot"|"mainSeq"|"clickEffect"|"withEffect"|"afterEffect")) {warn("未支持的时间节点类型 / Unsupported time-node type");}
        if e.local()=="cond"&&e.attr("evt").is_some_and(|v|!matches!(v,"onNext"|"onPrev")) {warn("未支持的触发事件 / Unsupported trigger event");}
        if e.local()=="anim"&&e.attr("calcmode").is_some_and(|v|v!="lin") {warn("非线性运动 / Nonlinear animation");}
        if e.local()=="attrName"&&!matches!(e.text.as_str(),"style.visibility"|"ppt_x"|"ppt_y"|"r"|"style.opacity"|"fillcolor"|"fill.type"|"fill.on") {warn("未支持的动画属性 / Unsupported animation attribute");}
        if e.local()=="stCondLst"&&e.kids.len()>1 {warn("多个开始条件 / Multiple start conditions");}
        if matches!(e.local(),"endCondLst") {warn("自定义结束条件 / Custom end conditions");}
        if e.local()=="endSync"&&e.attr("evt")!=Some("all") {warn("自定义结束同步 / Custom end synchronization");}
        if e.local()=="seq"&&(e.attr("concurrent")==Some("0")||e.attr("nextAc").is_some_and(|v|v!="seek")) {warn("自定义顺序播放 / Custom sequence playback");}
        if e.local()=="cBhvr"&&(e.attr("additive").is_some_and(|v|v!="base")||e.attr("override").is_some_and(|v|v!="childStyle")) {warn("累积或覆盖行为 / Accumulating or overriding behavior");}
        if e.local()=="tavLst"&&e.kids.len()!=2 {warn("多关键帧 / Multiple animation keyframes");}
        if e.local()=="strVal"&&e.attr("val").is_some_and(|v|!matches!(v,"visible"|"hidden"|"#ppt_x"|"#ppt_y"|"-#ppt_w/2"|"-#ppt_h/2"|"1+#ppt_w/2"|"1+#ppt_h/2"|"solid"|"true")&&v.parse::<f64>().ok().is_none_or(|n|!n.is_finite()||!(-2. ..=2.).contains(&n))) {warn("自定义动画表达式 / Custom animation expression");}
        if e.local()=="cond"&&e.attr("delay").is_some_and(|v|v!="indefinite"&&v.parse::<u32>().is_err()) {warn("格式错误的时间值 / Malformed timing value: cond@delay");}
        if e.local()=="cTn"&&e.attr("id").is_some_and(|v|v.parse::<u32>().is_err()) {warn("格式错误的时间值 / Malformed timing value: cTn@id");}
        if e.local()=="cTn"&&e.attr("dur").is_some_and(|v|v!="indefinite"&&v.parse::<u32>().is_err()) {warn("格式错误的时间值 / Malformed timing value: cTn@dur");}
    }
    let mut nodes=vec![];effect_nodes(timing,0,&mut nodes);
    if nodes.len()>512 {out.warnings.push("每页超过 512 个效果 / More than 512 effects".into());}
    let (mut prev_start,mut prev_end,mut previous_id)=(0u64,0u64,None);
    for (e,absolute) in nodes.into_iter().take(512) {
        let class=e.attr("presetClass").unwrap_or("");
        let exit=match class {"entr"|"emph"|"path"=>false,"exit"=>true,_=> {out.warnings.push("未支持的效果类别 / Unsupported preset class".into());continue;}};
        let effect=match (class,number(e,"presetID")) {
            ("emph",Some(26))=>Effect::Pulse,("emph",Some(6))=>Effect::Grow,("emph",Some(8))=>Effect::Spin,("emph",Some(9))=>Effect::Transparency,("emph",Some(1))=>Effect::Color,("path",_)=>Effect::Path,("emph",_)=> {out.warnings.push("未支持的效果类别或强调效果 / Unsupported preset class or emphasis".into());continue;}
            (_,Some(1))=>Effect::Appear,(_,Some(10))=>Effect::Fade,(_,Some(2))=>Effect::Fly,(_,Some(22))=>Effect::Wipe,(_,Some(23))=>Effect::Zoom,_=> {out.warnings.push("未支持的预设效果 / Unsupported preset".into());continue;}};
        let (accel,decel)=(number(e,"accel").unwrap_or(0),number(e,"decel").unwrap_or(0));eased_ok+=usize::from(e.attr("accel").is_some())+usize::from(e.attr("decel").is_some());
        let Some(shape)=e.find("spTgt").and_then(|s|number(s,"spid")) else {out.warnings.push("缺少形状目标 / Missing shape target".into());continue;};
        let mut descendants=vec![];walk(e,&mut descendants);
        let targets:HashSet<_>=descendants.iter().filter(|s|s.local()=="spTgt").filter_map(|s|number(s,"spid")).collect();
        if targets.len()!=1||!targets.contains(&shape) {out.warnings.push("效果目标无法表示 / Unrepresentable animation target".into());}
        let trigger=match e.attr("nodeType") {Some("clickEffect")=>Trigger::Click,Some("withEffect")=>Trigger::WithPrevious,Some("afterEffect")=>Trigger::AfterPrevious,_=> {out.warnings.push("未支持的触发节点 / Unsupported trigger node".into());continue;}};
        let relative=match trigger {Trigger::Click=>0,Trigger::WithPrevious=>prev_start,Trigger::AfterPrevious=>prev_end};
        let direct=e.path(&["stCondLst","cond"]).is_some_and(|c|c.el("tn").is_some());
        if direct&&trigger==Trigger::Click {out.warnings.push("Click effect has a timing dependency".into());}
        if direct&&e.path(&["stCondLst","cond","tn"]).and_then(|t|number(t,"val"))!=previous_id {out.warnings.push("非相邻时间依赖 / Nonadjacent timing dependency".into());}
        let starts=e.path(&["stCondLst"]).map(|n|n.kids.iter().filter(|n|n.local()=="cond").collect::<Vec<_>>()).unwrap_or_default();
        if starts.len()!=1 {out.warnings.push("开始条件无法表示 / Unrepresentable start condition".into());}
        if starts.first().and_then(|c|c.attr("delay")).and_then(|v|v.parse::<u32>().ok()).is_none() {out.warnings.push("格式错误的时间值 / Malformed timing value: effect cond@delay".into());}
        if starts.first().is_some_and(|c|c.attr("evt").is_some()||c.kids.iter().any(|n|n.local()!="tn")) {out.warnings.push("效果开始条件无法表示 / Unrepresentable effect start condition".into());}
        let delay=if direct {e.path(&["stCondLst","cond"]).and_then(|c|number(c,"delay")).unwrap_or(0) as u64}else if let Some(d)=absolute.checked_sub(relative) {d}else {out.warnings.push("时间依赖不能线性化 / Timing dependencies cannot be linearized".into());continue;};
        let Ok(delay)=u32::try_from(delay) else {out.warnings.push("延迟超界 / Delay out of range".into());continue;};
        let duration=number(e,"dur").or_else(||descendants.iter().filter(|c|c.local()=="cTn").filter_map(|c|number(c,"dur")).max());
        if duration.is_none() {out.warnings.push("缺少效果时长 / Missing effect duration".into());}
        let dur=duration.unwrap_or(0);
        if effect.lasting() {
            match read_lasting(e,effect,dur) {
                Ok((amount,color,path,curve,autorev))=> {
                    eased_ok+=autorev;behaviours_ok+=e.path(&["childTnLst"]).map_or(0,|n|n.kids.iter().filter(|k|matches!(k.local(),"animMotion"|"animRot"|"animScale"|"animClr")).count());prev_start=relative+u64::from(delay);prev_end=prev_start+u64::from(dur);previous_id=number(e,"id");
                    let preset=if effect==Effect::Path {number(e,"presetID").unwrap_or(0)}else{0};
                    out.effects.push(Animation {shape,effect,exit,direction:Direction::Left,trigger,duration_ms:dur,delay_ms:delay,amount,color,path,curve,preset,accel,decel});
                }
                Err(w)=>out.warnings.push(w.into()),
            }
            continue;
        }
        let dir=if matches!(effect,Effect::Fly|Effect::Wipe) {match number(e,"presetSubtype").and_then(direction) {Some(d)=>d,None=> {out.warnings.push("未支持的效果方向 / Unsupported effect direction".into());continue;}}}else{Direction::Left};
        let expected_subtype=match effect {Effect::Fly|Effect::Wipe=>subtype(dir),Effect::Zoom=>16,_=>0};
        if number(e,"presetSubtype")!=Some(expected_subtype) {out.warnings.push("未支持的效果变体 / Unsupported preset subtype".into());}
        if e.attr("dur")==Some("indefinite") {out.warnings.push("效果时长不能表示为 indefinite / Effect duration cannot be indefinite".into());}
        for behavior in descendants.iter().filter(|n|n.local()=="animEffect") {
            let filter=behavior.attr("filter").unwrap_or("");
            let supported=match effect {Effect::Fade=>filter=="fade",Effect::Zoom=>filter==if exit {"zoom(out)"}else{"zoom(in)"},Effect::Wipe=>matches!(filter,"wipe(left)"|"wipe(right)"|"wipe(up)"|"wipe(down)"),_=>false};
            if !supported {out.warnings.push("未支持的过渡滤镜 / Unsupported animation filter".into());}
            if behavior.attr("transition").unwrap_or("in")!=if exit {"out"}else{"in"} {out.warnings.push("效果类别与行为不一致 / Preset/behavior mismatch".into());}
        }
        let behavior_nodes=e.path(&["childTnLst"]).map(|n|n.kids.iter().collect::<Vec<_>>()).unwrap_or_default();
        let sets=behavior_nodes.iter().copied().filter(|n|n.local()=="set").collect::<Vec<_>>();
        let transitions=behavior_nodes.iter().copied().filter(|n|matches!(n.local(),"animEffect"|"anim")).collect::<Vec<_>>();
        if sets.len()>1||transitions.len()!=(usize::from(effect!=Effect::Appear))||behavior_nodes.iter().any(|n|!matches!(n.local(),"set"|"animEffect"|"anim")) {out.warnings.push("效果行为无法表示 / Unrepresentable effect behavior".into());}
        if effect==Effect::Appear&&sets.len()!=1 {out.warnings.push("Appear requires visibility behavior".into());}
        if effect!=Effect::Appear&&sets.first().is_some_and(|s|s.find("strVal").and_then(|v|v.attr("val"))!=Some("visible")) {out.warnings.push("可见性行为与进入／退出不一致 / Visibility behavior mismatch".into());}
        if descendants.iter().any(|n|n.local()=="cTn"&&n.path(&["stCondLst"]).is_some()&&!std::ptr::eq(*n,e)) {out.warnings.push("子行为带有延迟时间 / Delayed child behavior".into());}
        let child_targets=descendants.iter().filter(|n|n.local()=="spTgt").filter_map(|n|number(n,"spid")).collect::<Vec<_>>();
        if child_targets.iter().any(|target|*target!=shape)||child_targets.is_empty() {out.warnings.push("子行为目标不一致 / Child target mismatch".into());}
        for child in &sets {
            let value=child.find("strVal").and_then(|v|v.attr("val"));
            if child.find("attrName").is_none_or(|n|n.text!="style.visibility") {out.warnings.push("Visibility attribute mismatch".into());}
            if effect==Effect::Appear&&value!=Some(if exit {"hidden"}else{"visible"}) {out.warnings.push("可见性行为与进入／退出不一致 / Visibility behavior mismatch".into());}
            if effect!=Effect::Appear&&value!=Some("visible") {out.warnings.push("可见性行为与进入／退出不一致 / Visibility behavior mismatch".into());}
            if child.find("cTn").and_then(|n|number(n,"dur"))!=Some(1) {out.warnings.push("Visibility behavior timing mismatch".into());}
        }
        if let Some(child)=transitions.first()&&child.find("cTn").and_then(|n|number(n,"dur"))!=Some(dur) {out.warnings.push("Effect behavior duration mismatch".into());}
        if number(e,"dur").is_some_and(|value|value!=dur) {out.warnings.push("Effect node duration mismatch".into());}
        if let Some(child)=transitions.first() {match (effect,child.local()) {
            (Effect::Fly,"anim") => {
                let attr=child.find("attrName").map(|n|n.text.as_str());
                let expected_attr=if matches!(dir,Direction::Left|Direction::Right) {"ppt_x"}else{"ppt_y"};
                let off=if matches!(dir,Direction::Left|Direction::Up) {"-1"}else{"2"};
                let from=child.path(&["from","strVal"]).and_then(|v|v.attr("val"));
                let to=child.path(&["to","strVal"]).and_then(|v|v.attr("val"));
                let base=format!("#{expected_attr}");
                let (expected_from,expected_to)=if exit {(base.as_str(),off)}else{(off,base.as_str())};
                if attr!=Some(expected_attr)||from!=Some(expected_from)||to!=Some(expected_to) {out.warnings.push("Fly 端点或轴向无法表示 / Unrepresentable Fly endpoints or axis".into());}
            }
            (Effect::Fly,_) => out.warnings.push("Fly requires motion behavior".into()),
            (Effect::Fade,"animEffect") => if child.attr("filter")!=Some("fade") {out.warnings.push("Fade filter mismatch".into())},
            (Effect::Zoom,"animEffect") => if child.attr("filter")!=Some(if exit {"zoom(out)"}else{"zoom(in)"}) {out.warnings.push("Zoom filter mismatch".into())},
            (Effect::Wipe,"animEffect") => {
                let expected=match dir {Direction::Left=>"wipe(left)",Direction::Right=>"wipe(right)",Direction::Up=>"wipe(up)",Direction::Down=>"wipe(down)"};
                if child.attr("filter")!=Some(expected) {out.warnings.push("Wipe filter direction mismatch".into());}
            }
            (Effect::Fade|Effect::Zoom|Effect::Wipe,_) => out.warnings.push("Effect requires transition behavior".into()),
            _=>{}
        }}
        prev_start=relative+u64::from(delay);prev_end=prev_start+u64::from(dur);
        previous_id=number(e,"id");
        out.effects.push(Animation {direction:dir,trigger,duration_ms:dur,delay_ms:delay,accel,decel,..Animation::new(shape,effect,exit)});
    }
    if eased!=eased_ok {out.warnings.push("重复、反向或变速 / Repeat, reverse or easing".into());}
    if behaviours!=behaviours_ok {out.warnings.push("运动路径或强调行为无法表示 / Motion paths or emphasis behaviors cannot be represented".into());}
    if out.effects.iter().any(|a|!a.valid()) {out.warnings.push("效果参数无效 / Invalid effect settings".into());}
    if out.effects.is_empty() {out.warnings.push("未识别的时间树 / Unrecognized timing tree".into());}
    let mut known=HashSet::new();ids(shapes,&mut known);
    if out.effects.iter().any(|a|!known.contains(&a.shape)||a.duration_ms>60_000||a.delay_ms>60_000) {out.warnings.push("目标无效或时间超界 / Invalid target or timing limit".into());}
    out.warnings.sort();out.warnings.dedup();if !out.editable() {out.effects.clear();}out
}

/// An emphasis effect or motion path as this writer stores it: (amount, color, path, curve, autoRev attributes seen).
fn read_lasting(e:&El,effect:Effect,dur:u32)->Result<(f32,Rgb,Vec<(f32,f32)>,bool,usize),&'static str> {
    const BAD:&str="效果行为无法表示 / Unrepresentable effect behavior";
    let kids=e.path(&["childTnLst"]).map(|n|n.kids.iter().collect::<Vec<_>>()).unwrap_or_default();
    let names:Vec<&str>=kids.iter().map(|k|k.local()).collect();
    let timing=|k:&El|k.path(&["cBhvr","cTn"]).and_then(|c|number(c,"dur"));
    let attr_name=|k:&El|k.find("attrName").map(|n|n.text.clone()).unwrap_or_default();
    if kids.iter().any(|k|k.find("cTn").and_then(|c|c.attr("autoRev")).is_some()&&effect!=Effect::Pulse) {return Err(BAD);}
    let one=|name:&str|(names==[name]).then(||kids[0]).ok_or(BAD);
    let scale=|k:&El|->Result<f32,&'static str> {let by=k.el("by").ok_or(BAD)?;let (x,y)=(by.int("x").ok_or(BAD)?,by.int("y").ok_or(BAD)?);if x!=y {return Err(BAD);}Ok(x as f32/100_000.)};
    match effect {
        Effect::Pulse=> {let k=one("animScale")?;let c=k.path(&["cBhvr","cTn"]).ok_or(BAD)?;if c.attr("autoRev")!=Some("1")||number(c,"dur").is_none_or(|d|d.abs_diff(dur/2)>1) {return Err(BAD);}Ok((scale(k)?,0xC00000,vec![],false,1))}
        Effect::Grow=> {let k=one("animScale")?;if timing(k)!=Some(dur) {return Err(BAD);}Ok((scale(k)?,0xC00000,vec![],false,0))}
        Effect::Spin=> {let k=one("animRot")?;if timing(k)!=Some(dur)||attr_name(k)!="r" {return Err(BAD);}Ok((k.attr("by").and_then(|v|v.parse::<i64>().ok()).ok_or(BAD)? as f32/60_000.,0xC00000,vec![],false,0))}
        Effect::Transparency=> {
            // style.opacity, and the image filter other editors add beside it.
            let k=kids.first().filter(|k|k.local()=="set").ok_or(BAD)?;if attr_name(k)!="style.opacity"||timing(k)!=Some(dur) {return Err(BAD);}
            let v=k.path(&["to","strVal"]).and_then(|v|v.attr("val")).and_then(|v|v.parse::<f32>().ok()).ok_or(BAD)?;
            let image=format!("opacity: {v}");
            if !(names==["set"]||names==["set","animEffect"]&&kids[1].attr("filter")==Some("image")&&kids[1].attr("prLst")==Some(image.as_str())&&timing(kids[1])==Some(dur)) {return Err(BAD);}
            Ok((v,0xC00000,vec![],false,0))
        }
        Effect::Color=> {
            let k=kids.iter().find(|k|k.local()=="animClr").ok_or(BAD)?;
            if names.iter().filter(|n|**n=="animClr").count()!=1||kids.iter().any(|k|k.local()=="set"&&!matches!((attr_name(k).as_str(),k.path(&["to","strVal"]).and_then(|v|v.attr("val"))),("fill.type",Some("solid"))|("fill.on",Some("true"))))||names.iter().any(|n|!matches!(*n,"animClr"|"set")) {return Err(BAD);}
            if attr_name(k)!="fillcolor"||timing(k)!=Some(dur) {return Err(BAD);}
            let c=k.path(&["to","srgbClr"]).and_then(|c|c.attr("val")).and_then(|v|u32::from_str_radix(v,16).ok()).ok_or(BAD)?;Ok((0.,c,vec![],false,0))
        }
        _=> {
            let k=one("animMotion")?;if timing(k)!=Some(dur)||k.attr("origin").is_some_and(|o|o!="layout")||k.attr("pathEditMode").is_some_and(|m|m!="relative") {return Err(BAD);}
            let (p,c)=k.attr("path").and_then(parse_path).ok_or("未支持的运动路径 / Unsupported motion path")?;Ok((0.,0xC00000,p,c,0))
        }
    }
}

pub(crate) fn write(set:&Animations)->String {
    if set.effects.is_empty() {return String::new();}
    let mut xml=String::from(r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst><p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst>"#);
    let schedule=set.schedule();let mut group=None;
    for (i,a) in set.effects.iter().enumerate() {
        if group!=Some(schedule[i].build) {
            if group.is_some() {xml.push_str("</p:childTnLst></p:cTn></p:par>");}
            let delay=if schedule[i].build==0 {"0"}else{"indefinite"};
            xml.push_str(&format!(r#"<p:par><p:cTn id="{}" fill="hold"><p:stCondLst><p:cond delay="{delay}"/></p:stCondLst><p:childTnLst>"#,6000+schedule[i].build));group=Some(schedule[i].build);
        }
        let id=10+i*10;let preset=if a.effect==Effect::Path {a.preset}else{a.effect.preset()};let filter=match a.effect {Effect::Fade=>"fade",Effect::Wipe=>"wipe",Effect::Zoom=>"zoom",_=>""};
        let class=if a.effect==Effect::Path {"path"}else if a.effect.emphasis() {"emph"}else if a.exit {"exit"}else{"entr"};let node=match a.trigger {Trigger::Click=>"clickEffect",Trigger::WithPrevious=>"withEffect",Trigger::AfterPrevious=>"afterEffect"};
        let condition=format!(r#"<p:cond delay="{}"/>"#,schedule[i].start);
        let sub=if matches!(a.effect,Effect::Fly|Effect::Wipe) {subtype(a.direction)}else if a.effect==Effect::Zoom {16}else{0};
        let ease=format!("{}{}",if a.accel>0 {format!(r#" accel="{}""#,a.accel)}else{String::new()},if a.decel>0 {format!(r#" decel="{}""#,a.decel)}else{String::new()});
        xml.push_str(&format!(r#"<p:par><p:cTn id="{id}" presetID="{preset}" presetClass="{class}" presetSubtype="{sub}"{ease} nodeType="{node}" dur="{}" fill="hold"><p:stCondLst>{condition}</p:stCondLst><p:childTnLst>"#,a.duration_ms));
        let target=format!(r#"<p:tgtEl><p:spTgt spid="{}"/></p:tgtEl>"#,a.shape);
        if a.effect.lasting() {
            let bhvr=|n:usize,dur:u32,extra:&str,attr:&str|format!(r#"<p:cBhvr{extra}><p:cTn id="{}" dur="{dur}" fill="hold"/>{target}{}</p:cBhvr>"#,id+n,if attr.is_empty() {String::new()}else{format!("<p:attrNameLst><p:attrName>{attr}</p:attrName></p:attrNameLst>")});
            let d=a.duration_ms;let by=(a.amount*100_000.).round() as i64;
            xml.push_str(&match a.effect {
                Effect::Pulse=>format!(r#"<p:animScale><p:cBhvr><p:cTn id="{}" dur="{}" autoRev="1" fill="hold"/>{target}</p:cBhvr><p:by x="{by}" y="{by}"/></p:animScale>"#,id+1,d/2),
                Effect::Grow=>format!(r#"<p:animScale>{}<p:by x="{by}" y="{by}"/></p:animScale>"#,bhvr(1,d,"","")),
                Effect::Spin=>format!(r#"<p:animRot by="{}">{}</p:animRot>"#,(a.amount*60_000.).round() as i64,bhvr(1,d,"","r")),
                Effect::Transparency=>format!(r#"<p:set>{}<p:to><p:strVal val="{}"/></p:to></p:set><p:animEffect filter="image" prLst="opacity: {}">{}</p:animEffect>"#,bhvr(1,d,"","style.opacity"),a.amount,a.amount,bhvr(2,d,r#" rctx="IE""#,"")),
                Effect::Color=>format!(r#"<p:animClr clrSpc="rgb" dir="cw">{}<p:to><a:srgbClr xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" val="{:06X}"/></p:to></p:animClr><p:set>{}<p:to><p:strVal val="solid"/></p:to></p:set><p:set>{}<p:to><p:strVal val="true"/></p:to></p:set>"#,bhvr(1,d,r#" override="childStyle""#,"fillcolor"),a.color,bhvr(2,d,"","fill.type"),bhvr(3,d,"","fill.on")),
                _=>format!(r#"<p:animMotion origin="layout" path="{}" pathEditMode="relative" rAng="0">{}</p:animMotion>"#,path_text(&a.path,a.curve),bhvr(1,d,"","ppt_x</p:attrName><p:attrName>ppt_y")),
            });
            xml.push_str("</p:childTnLst></p:cTn></p:par>");
            continue;
        }
        let visibility=if a.exit&&a.effect==Effect::Appear {"hidden"}else{"visible"};
        xml.push_str(&format!(r#"<p:set><p:cBhvr><p:cTn id="{}" dur="1" fill="hold"/>{target}<p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="{visibility}"/></p:to></p:set>"#,id+1));
        if a.effect==Effect::Fly {
            let (attr,off)=match a.direction {Direction::Left=>("ppt_x","-1"),Direction::Right=>("ppt_x","2"),Direction::Up=>("ppt_y","-1"),Direction::Down=>("ppt_y","2")};let base=format!("#{attr}");
            let (from,to)=if a.exit {(base.as_str(),off)}else{(off,base.as_str())};
            xml.push_str(&format!(r#"<p:anim calcmode="lin" valueType="num"><p:cBhvr additive="base"><p:cTn id="{}" dur="{}" fill="hold"/>{target}<p:attrNameLst><p:attrName>{attr}</p:attrName></p:attrNameLst></p:cBhvr><p:from><p:strVal val="{from}"/></p:from><p:to><p:strVal val="{to}"/></p:to></p:anim>"#,id+2,a.duration_ms));
        } else if a.effect!=Effect::Appear {
            let direction=match a.direction {Direction::Left=>"left",Direction::Right=>"right",Direction::Up=>"up",Direction::Down=>"down"};let filter=if a.effect==Effect::Wipe {format!("{filter}({direction})")}else if a.effect==Effect::Zoom {if a.exit {"zoom(out)"}else{"zoom(in)"}.into()}else{filter.into()};
            xml.push_str(&format!(r#"<p:animEffect transition="{}" filter="{filter}"><p:cBhvr><p:cTn id="{}" dur="{}" fill="hold"/>{target}</p:cBhvr></p:animEffect>"#,if a.exit {"out"}else{"in"},id+2,a.duration_ms));
        }
        xml.push_str("</p:childTnLst></p:cTn></p:par>");
    }
    xml.push_str("</p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn><p:prevCondLst><p:cond evt=\"onPrev\" delay=\"0\"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:prevCondLst><p:nextCondLst><p:cond evt=\"onNext\" delay=\"0\"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:nextCondLst></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>");xml
}
pub(crate) fn apply(xml:&mut String,set:&Animations) {
    if !set.dirty||!set.editable() {return;}
    let Some(root)=parse(xml) else {return;};let new=write(set);
    if let Some(old)=root.el("timing") {xml.replace_range(old.span.0..old.span.1,&new);}
    else if let Some(at)=xml.rfind("</") {xml.insert_str(at,&new);}
}
pub(crate) fn remap_xml(xml:&str,map:&HashMap<u32,u32>)->String {
    let Some(root)=parse(xml) else {return xml.into();};let mut all=vec![];walk(&root,&mut all);let mut edits=vec![];
    for e in all {
        let attr=match e.local() {"cNvPr"|"stCxn"|"endCxn"=>"id","spTgt"|"bldP"|"bldGraphic"|"bldDgm"|"bldOleChart"=>"spid",_=>continue};
        if let Some(old)=number(e,attr)&&let Some(new)=map.get(&old)&&let Some(end)=xml[e.span.0..].find('>') {
            let tag=&xml[e.span.0..e.span.0+end+1];let changed=tag.replace(&format!(r#"{attr}="{old}""#),&format!(r#"{attr}="{new}""#)).replace(&format!("{attr}='{old}'"),&format!("{attr}='{new}'"));edits.push((e.span.0,e.span.0+end+1,changed));
        }
    }
    let mut out=xml.to_string();for (start,end,new) in edits.into_iter().rev() {out.replace_range(start..end,&new);}out
}
