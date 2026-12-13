use crate::{Direction,MediaKind,Shape,xml::{El,parse}};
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

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Effect {Appear,Fade,Fly,Wipe,Zoom}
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
}
impl Animation {
    pub fn new(shape:u32,effect:Effect,exit:bool) -> Self {Self {shape,effect,exit,direction:Direction::Left,trigger:Trigger::Click,duration_ms:500,delay_ms:0}}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct MediaTiming {
    pub shape:u32,
    pub kind:MediaKind,
    pub volume:u32,
    pub mute:bool,
    pub num_slides:u32,
    pub show_when_stopped:bool,
    pub full_screen:bool,
}
impl MediaTiming {
    pub fn new(shape:u32,kind:MediaKind)->Self {Self {shape,kind,volume:80000,mute:false,num_slides:1,show_when_stopped:true,full_screen:false}}
}
#[derive(Clone,Debug,Default,PartialEq)]
pub struct Animations {
    pub effects:Vec<Animation>,
    /// Click-to-play audio/video nodes kept editable beside object animations.
    pub media:Vec<MediaTiming>,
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
        Ok(())
    }
    pub fn replace(&mut self,effects:Vec<Animation>,shapes:&[Shape]) -> Result<(),String> {self.validate(&effects,shapes)?;if effects!=self.effects {self.effects=effects;self.dirty=true;}Ok(())}
    pub fn reconcile(&mut self,shapes:&[Shape]) {
        if !self.editable() {return;}
        let mut known=HashSet::new();ids(shapes,&mut known);let before=(self.effects.len(),self.media.len());self.effects.retain(|a|known.contains(&a.shape));self.media.retain(|m|known.contains(&m.shape));self.dirty|=before!=(self.effects.len(),self.media.len());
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
    pub fn final_visible(&self,shape:u32) -> bool {self.effects.iter().rev().find(|a|a.shape==shape).is_none_or(|a|!a.exit)}
    pub fn frame(&self,shape:u32,build:usize,time:u64) -> Frame {
        let mut f=Frame::default();if let Some(a)=self.effects.iter().find(|a|a.shape==shape) {f.visible=a.exit;}
        for (a,s) in self.effects.iter().zip(self.schedule()) {
            if a.shape!=shape||s.build>build {continue;}
            if s.build==build&&time<s.start {continue;}
            let p=if s.build<build||s.end==s.start {1.} else {(time.saturating_sub(s.start) as f32/(s.end-s.start) as f32).clamp(0.,1.)};
            f=Frame::default();
            if p>=1. {f.visible= !a.exit;continue;}
            f.visible=true;let amount=if a.exit {1.-p}else{p};
            match a.effect {
                Effect::Appear=>f.visible= !a.exit,
                Effect::Fade=>f.opacity=amount,
                Effect::Fly=> {let d=1.-amount;match a.direction {Direction::Left=>f.dx= -d,Direction::Right=>f.dx=d,Direction::Up=>f.dy= -d,Direction::Down=>f.dy=d}},
                Effect::Wipe=> {f.clip=amount;f.direction=a.direction;},
                Effect::Zoom=>f.scale=amount,
            }
        }
        f
    }
}
#[derive(Clone,Copy,Debug,PartialEq)]
pub struct Scheduled {pub build:usize,pub start:u64,pub end:u64}
#[derive(Clone,Copy,Debug)]
pub struct Frame {pub visible:bool,pub opacity:f32,pub dx:f32,pub dy:f32,pub scale:f32,pub clip:f32,pub direction:Direction}
impl Default for Frame {fn default()->Self {Self {visible:true,opacity:1.,dx:0.,dy:0.,scale:1.,clip:1.,direction:Direction::Left}}}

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
fn truth(v:Option<&str>)->bool {matches!(v,Some("1"|"true"|"on"))}
fn boolean(v:&str)->Option<bool> {match v {"1"|"true"=>Some(true),"0"|"false"=>Some(false),_=>None}}
fn media_node(e:&El)->Option<MediaTiming> {
    let kind=match e.local() {"video"=>MediaKind::Video,"audio"=>MediaKind::Audio,_=>return None};
    if e.kids.len()!=1||e.attrs.iter().any(|(k,_)|k!="fullScrn") {return None;}
    let full_screen=kind==MediaKind::Video&&truth(e.attr("fullScrn"));
    let media=e.el("cMediaNode")?;
    if media.kids.len()!=2||media.els("cTn").count()!=1||media.els("tgtEl").count()!=1||media.attrs.iter().any(|(k,_)|!matches!(k.as_str(),"vol"|"mute"|"numSld"|"showWhenStopped")) {return None;}
    let volume=match media.attr("vol") {Some(v)=>v.parse().ok()?,None=>80000};
    let mute=media.attr("mute").map(boolean).unwrap_or(Some(false))?;
    let num_slides=match media.attr("numSld") {Some(v)=>v.parse().ok()?,None=>1};
    let show_when_stopped=media.attr("showWhenStopped").map(boolean).unwrap_or(Some(true))?;
    if volume>100000||num_slides==0 {return None;}
    let ctn=media.el("cTn")?;
    if ctn.attr("id").and_then(|v|v.parse::<u32>().ok()).is_none()||ctn.attr("fill")!=Some("hold")||ctn.attr("display").is_some_and(|v|v!="0")||ctn.attr("masterRel").is_some_and(|v|v!="sameClick")||ctn.attrs.iter().any(|(k,_)|!matches!(k.as_str(),"id"|"fill"|"display"|"masterRel")) {return None;}
    let start=ctn.el("stCondLst")?;
    if ctn.kids.len()!=1||start.kids.len()!=1 {return None;}
    let cond=start.kids.first()?;
    if cond.local()!="cond"||cond.attr("delay")!=Some("indefinite")||cond.attrs.len()!=1||!cond.kids.is_empty() {return None;}
    let target=media.el("tgtEl")?;
    if target.kids.len()!=1 {return None;}
    let sp=target.kids.first()?;
    if sp.local()!="spTgt"||sp.attrs.len()!=1||!sp.kids.is_empty() {return None;}
    let shape=number(sp,"spid")?;
    Some(MediaTiming {shape,kind,volume,mute,num_slides,show_when_stopped,full_screen})
}
fn direction(n:u32)->Option<Direction> {match n {8=>Some(Direction::Left),2=>Some(Direction::Right),1=>Some(Direction::Up),4=>Some(Direction::Down),_=>None}}
fn subtype(d:Direction)->u32 {match d {Direction::Left=>8,Direction::Right=>2,Direction::Up=>1,Direction::Down=>4}}
fn effect_nodes<'a>(e:&'a El,offset:u64,out:&mut Vec<(&'a El,u64)>) {
    let offset=offset.saturating_add(if e.local()=="cTn" {e.path(&["stCondLst","cond"]).and_then(|c|number(c,"delay")).unwrap_or(0) as u64}else{0});
    if e.local()=="cTn"&&e.attr("presetClass").is_some() {out.push((e,offset));return;}
    for k in &e.kids {effect_nodes(k,offset,out);}
}
pub(crate) fn read(root:&El,shapes:&[Shape])->Animations {
    let warnings=legacy_warnings(root);
    if !warnings.is_empty() {return Animations {effects:Vec::new(),media:Vec::new(),warnings,dirty:false};}
    let Some(timing)=root.el("timing") else {return Animations::default();};
    let mut all=vec![];let bounded=walk(timing,&mut all);let mut out=Animations::default();
    let mut warn=|s:&str|out.warnings.push(s.to_string());
    if !bounded {warn("时间树超出节点／深度预算 / Timing tree exceeds node/depth budget");return out;}
    let mut ids_seen=HashSet::new();
    let mut media_covered=HashSet::new();
    for e in &all {
        if let Some(media)=media_node(e) {
            out.media.push(media);
            let mut descendants=vec![];walk(e,&mut descendants);
            media_covered.extend(descendants.into_iter().map(|n|n as *const _ as usize));
        }
    }
    for e in &all {
        if e.local()=="cTn"&&let Some(id)=number(e,"id")&&!ids_seen.insert(id) {warn("重复的时间节点 ID / Duplicate timing node ID");}
        if media_covered.contains(&(*e as *const El as usize)) {continue;}
        match e.local() {
            "animMotion"=>warn("运动路径 / Motion paths"),
            "audio"|"video"|"sndTgt"|"sndAc"=>warn("声音或媒体时间节点 / Sound or media timing"),
            "iterate"|"txEl"=>warn("逐字／逐段文字动画 / Text-by-letter or paragraph animation"),
            "animRot"|"animScale"|"animClr"|"cmd"=>warn("未支持的强调或命令行为 / Unsupported emphasis or command behavior"),
            _=>{}
        }
        if !matches!(e.local(),"timing"|"tnLst"|"par"|"seq"|"cTn"|"stCondLst"|"endCondLst"|"cond"|"tgtEl"|"sldTgt"|"tn"|"childTnLst"|"prevCondLst"|"nextCondLst"|"animEffect"|"cBhvr"|"attrNameLst"|"attrName"|"spTgt"|"set"|"to"|"strVal"|"anim"|"from"|"tavLst"|"tav"|"val"|"fltVal"|"bldLst"|"bldP"|"endSync") {warn(&format!("未支持的时间节点 / Unsupported timing node: {}",e.local()));}
        let attrs:&[&str]=match e.local() {"cTn"=>&["id","dur","presetID","presetClass","presetSubtype","nodeType","fill","restart","grpId"],"seq"=>&["concurrent","nextAc","prevAc"],"cond"=>&["evt","delay"],"animEffect"=>&["transition","filter"],"cBhvr"=>&["additive","override"],"spTgt"|"tn"|"strVal"|"fltVal"=>&["spid","val"],"anim"=>&["calcmode","valueType"],"tav"=>&["tm"],"bldP"=>&["spid","grpId","uiExpand","build"],"endSync"=>&["evt"],_=>&[]};
        for (key,_) in &e.attrs {if !key.starts_with("xmlns")&&!attrs.contains(&key.as_str()) {warn(&format!("未支持的时间属性 / Unsupported timing attribute: {}@{key}",e.local()));}}
        if e.attrs.iter().any(|(k,_)|matches!(k.as_str(),"repeatCount"|"repeatDur"|"autoRev"|"accel"|"decel")) {warn("重复、反向或变速 / Repeat, reverse or easing");}
        if e.local()=="cond"&&e.find("spTgt").is_some() {warn("形状触发 / Shape triggers");}
        if e.attr("nodeType")==Some("interactiveSeq") {warn("交互时间序列 / Interactive sequence");}
        if e.local()=="bldLst"||e.local()=="bldP" {warn("文字构建 / Text builds");}
        if e.attr("fill").is_some_and(|v|v!="hold") {warn("未支持的时间填充模式 / Unsupported timing fill mode");}
        if e.local()=="cTn"&&e.attr("nodeType").is_some_and(|v|!matches!(v,"tmRoot"|"mainSeq"|"clickEffect"|"withEffect"|"afterEffect")) {warn("未支持的时间节点类型 / Unsupported time-node type");}
        if e.local()=="cond"&&e.attr("evt").is_some_and(|v|!matches!(v,"onNext"|"onPrev")) {warn("未支持的触发事件 / Unsupported trigger event");}
        if e.local()=="anim"&&e.attr("calcmode").is_some_and(|v|v!="lin") {warn("非线性运动 / Nonlinear animation");}
        if e.local()=="attrName"&&!matches!(e.text.as_str(),"style.visibility"|"ppt_x"|"ppt_y") {warn("未支持的动画属性 / Unsupported animation attribute");}
        if e.local()=="stCondLst"&&e.kids.len()>1 {warn("多个开始条件 / Multiple start conditions");}
        if matches!(e.local(),"endCondLst") {warn("自定义结束条件 / Custom end conditions");}
        if e.local()=="endSync"&&e.attr("evt")!=Some("all") {warn("自定义结束同步 / Custom end synchronization");}
        if e.local()=="seq"&&(e.attr("concurrent")==Some("0")||e.attr("nextAc").is_some_and(|v|v!="seek")) {warn("自定义顺序播放 / Custom sequence playback");}
        if e.local()=="cBhvr"&&(e.attr("additive").is_some_and(|v|v!="base")||e.attr("override").is_some_and(|v|v!="childStyle")) {warn("累积或覆盖行为 / Accumulating or overriding behavior");}
        if e.local()=="tavLst"&&e.kids.len()!=2 {warn("多关键帧 / Multiple animation keyframes");}
        if e.local()=="strVal"&&e.attr("val").is_some_and(|v|!matches!(v,"visible"|"hidden"|"#ppt_x"|"#ppt_y"|"-#ppt_w/2"|"-#ppt_h/2"|"1+#ppt_w/2"|"1+#ppt_h/2")&&v.parse::<f64>().ok().is_none_or(|n|!n.is_finite()||!(-2. ..=2.).contains(&n))) {warn("自定义动画表达式 / Custom animation expression");}
        if e.local()=="cond"&&e.attr("delay").is_some_and(|v|v!="indefinite"&&v.parse::<u32>().is_err()) {warn("格式错误的时间值 / Malformed timing value: cond@delay");}
        if e.local()=="cTn"&&e.attr("id").is_some_and(|v|v.parse::<u32>().is_err()) {warn("格式错误的时间值 / Malformed timing value: cTn@id");}
        if e.local()=="cTn"&&e.attr("dur").is_some_and(|v|v!="indefinite"&&v.parse::<u32>().is_err()) {warn("格式错误的时间值 / Malformed timing value: cTn@dur");}
    }
    let mut nodes=vec![];effect_nodes(timing,0,&mut nodes);
    if nodes.len()>512 {out.warnings.push("每页超过 512 个效果 / More than 512 effects".into());}
    let (mut prev_start,mut prev_end,mut previous_id)=(0u64,0u64,None);
    for (e,absolute) in nodes.into_iter().take(512) {
        let exit=match e.attr("presetClass") {Some("entr")=>false,Some("exit")=>true,_=> {out.warnings.push("未支持的效果类别 / Unsupported preset class".into());continue;}};
        let effect=match number(e,"presetID") {Some(1)=>Effect::Appear,Some(10)=>Effect::Fade,Some(2)=>Effect::Fly,Some(22)=>Effect::Wipe,Some(23)=>Effect::Zoom,_=> {out.warnings.push("未支持的预设效果 / Unsupported preset".into());continue;}};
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
        let dir=if matches!(effect,Effect::Fly|Effect::Wipe) {match number(e,"presetSubtype").and_then(direction) {Some(d)=>d,None=> {out.warnings.push("未支持的效果方向 / Unsupported effect direction".into());continue;}}}else{Direction::Left};
        let expected_subtype=match effect {Effect::Fly|Effect::Wipe=>subtype(dir),Effect::Zoom=>16,Effect::Appear|Effect::Fade=>0};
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
        out.effects.push(Animation {shape,effect,exit,direction:dir,trigger,duration_ms:dur,delay_ms:delay});
    }
    if out.effects.is_empty()&&out.media.is_empty() {out.warnings.push("未识别的时间树 / Unrecognized timing tree".into());}
    let mut known=HashSet::new();ids(shapes,&mut known);
    if out.effects.iter().any(|a|!known.contains(&a.shape)||a.duration_ms>60_000||a.delay_ms>60_000)||out.media.iter().any(|m|!known.contains(&m.shape)) {out.warnings.push("目标无效或时间超界 / Invalid target or timing limit".into());}
    out.warnings.sort();out.warnings.dedup();if !out.editable() {out.effects.clear();}out
}

fn media_xml(media:&MediaTiming,index:usize)->String {
    let tag=match media.kind {MediaKind::Video=>"video",MediaKind::Audio=>"audio"};
    let full=if media.full_screen {r#" fullScrn="1""#} else {""};
    let mute=if media.mute {r#" mute="1""#} else {""};
    let slides=if media.num_slides!=1 {format!(r#" numSld="{}""#,media.num_slides)} else {String::new()};
    let stopped=if media.show_when_stopped {""} else {r#" showWhenStopped="0""#};
    format!(r#"<p:{tag}{full}><p:cMediaNode vol="{}"{mute}{slides}{stopped}><p:cTn id="{}" fill="hold" display="0"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst></p:cTn><p:tgtEl><p:spTgt spid="{}"/></p:tgtEl></p:cMediaNode></p:{tag}>"#,media.volume,20000+index*2,media.shape)
}

pub(crate) fn write(set:&Animations)->String {
    if set.effects.is_empty()&&set.media.is_empty() {return String::new();}
    let mut xml=String::from(r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst>"#);
    for (i,media) in set.media.iter().enumerate() {xml.push_str(&media_xml(media,i));}
    if !set.effects.is_empty() {
        xml.push_str(r#"<p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst>"#);
        let schedule=set.schedule();let mut group=None;
        for (i,a) in set.effects.iter().enumerate() {
            if group!=Some(schedule[i].build) {
                if group.is_some() {xml.push_str("</p:childTnLst></p:cTn></p:par>");}
                let delay=if schedule[i].build==0 {"0"}else{"indefinite"};
                xml.push_str(&format!(r#"<p:par><p:cTn id="{}" fill="hold"><p:stCondLst><p:cond delay="{delay}"/></p:stCondLst><p:childTnLst>"#,6000+schedule[i].build));group=Some(schedule[i].build);
            }
            let id=10+i*10;let (preset,filter)=match a.effect {Effect::Appear=>(1,""),Effect::Fade=>(10,"fade"),Effect::Fly=>(2,""),Effect::Wipe=>(22,"wipe"),Effect::Zoom=>(23,"zoom")};
            let class=if a.exit {"exit"}else{"entr"};let node=match a.trigger {Trigger::Click=>"clickEffect",Trigger::WithPrevious=>"withEffect",Trigger::AfterPrevious=>"afterEffect"};
            let condition=format!(r#"<p:cond delay="{}"/>"#,schedule[i].start);
            let sub=if matches!(a.effect,Effect::Fly|Effect::Wipe) {subtype(a.direction)}else if a.effect==Effect::Zoom {16}else{0};
            xml.push_str(&format!(r#"<p:par><p:cTn id="{id}" presetID="{preset}" presetClass="{class}" presetSubtype="{sub}" nodeType="{node}" dur="{}" fill="hold"><p:stCondLst>{condition}</p:stCondLst><p:childTnLst>"#,a.duration_ms));
            let target=format!(r#"<p:tgtEl><p:spTgt spid="{}"/></p:tgtEl>"#,a.shape);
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
        xml.push_str("</p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn><p:prevCondLst><p:cond evt=\"onPrev\" delay=\"0\"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:prevCondLst><p:nextCondLst><p:cond evt=\"onNext\" delay=\"0\"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:nextCondLst></p:seq>");
    }
    xml.push_str("</p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>");xml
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
