use super::*;

pub(super) fn main_layout(p:&Presentation,layout:&str)->Option<String> {
    let master=p.master_of(layout)?;let mut id=master.strip_prefix("ppt/slideMasters/legacyMaster")?.strip_suffix(".xml")?.parse::<u32>().ok()?;let mut title=false;
    for _ in 0..16 {let bytes=p.pkg.get(&format!("pureoffice/legacy-ppt-master-{id}.bin"))?;let r=record_at(bytes,0).ok()?;match r.ty {0x03EE=>{title=true;let atom=child(bytes,&r,0x03EF).filter(|a|a.end-a.start>=24)?;id=u32_at(bytes,atom.start+12);},0x03F8 if title=>return p.pkg.rels(&format!("ppt/slideMasters/legacyMaster{id}.xml")).into_iter().find(|r|r.short_kind()=="slideLayout"&&!r.external&&p.pkg.get(&r.target).is_some()).map(|r|r.target),_=>return None}}
    None
}

#[derive(Clone,Default,Debug)]
pub(super) struct TextStyle {pub size:Option<f32>,pub bold:Option<bool>,pub color:Option<Rgb>,pub bullet:Option<bool>,pub align:Option<Align>,unsupported:bool}
impl TextStyle {
    fn over(&self,base:&Self)->Self {Self {size:self.size.or(base.size),bold:self.bold.or(base.bold),color:self.color.or(base.color),bullet:self.bullet.or(base.bullet),align:self.align.or(base.align),unsupported:self.unsupported||base.unsupported}}
}

fn take(b:&[u8],o:&mut usize,n:usize)->Result<u32,()> {let v=b.get(*o..o.checked_add(n).ok_or(())?).ok_or(())?;*o+=n;Ok(v.iter().enumerate().fold(0,|x,(i,b)|x|((*b as u32)<<(8*i))))}
fn color_value(v:u32,scheme:&[Rgb])->Option<Rgb> {if v>>24==0xFE {ofa_color(v&0xFFFFFF)} else if v<=7 {scheme.get(v as usize).copied()} else {None}}
fn pf(b:&[u8],o:&mut usize)->Result<TextStyle,()> {
    let mask=take(b,o,4)?;let mut s=TextStyle {unsupported:mask&!0x88F!=0,..Default::default()};if mask&15!=0 {let flags=take(b,o,2)?;if mask&1!=0 {s.bullet=Some(flags&1!=0);}}
    for (bit,n) in [(0x80,2),(0x10,2),(0x40,2),(0x20,4),(0x800,2),(0x1000,2),(0x2000,2),(0x4000,2),(0x100,2),(0x400,2),(0x8000,2)] {if mask&bit!=0 {let v=take(b,o,n)?;if bit==0x80&&v!=0x2022 {s.unsupported=true;}
    if bit==0x800 {s.align=Some(match v {1=>Align::Center,2=>Align::Right,3=>Align::Justify,_=>Align::Left});}}}
    if mask&0x100000!=0 {let n=take(b,o,2)? as usize;if n>256||o.checked_add(n*4).is_none_or(|e|e>b.len()) {return Err(());}*o+=n*4;}
    for bit in [0x10000,0xE0000,0x200000] {if mask&bit!=0 {take(b,o,2)?;}}Ok(s)
}
fn cf(b:&[u8],o:&mut usize,scheme:&[Rgb])->Result<TextStyle,()> {
    let mask=take(b,o,4)?;let mut s=TextStyle {unsupported:mask&!0x70001!=0,..Default::default()};if mask&0xFFFF!=0 {let flags=take(b,o,2)?;if mask&1!=0 {s.bold=Some(flags&1!=0);}}
    for bit in [0x10000,0x200000,0x400000,0x800000] {if mask&bit!=0&&take(b,o,2)?!=0 {s.unsupported=true;}}
    if mask&0x20000!=0 {let size=take(b,o,2)?;if size==0||size>4096 {return Err(());}s.size=Some(size as f32);}
    if mask&0x40000!=0 {s.color=color_value(take(b,o,4)?,scheme);if s.color.is_none() {s.unsupported=true;}}
    if mask&0x80000!=0 {take(b,o,2)?;}Ok(s)
}
fn styles(b:&[u8],r:&Rec,scheme:&[Rgb])->Result<Vec<TextStyle>,()> {
    let b=&b[r.start..r.end];let mut o=0;let n=take(b,&mut o,2)? as usize;if n==0||n>5 {return Err(());}let mut out=vec![];
    for _ in 0..n {if r.inst>=5 {take(b,&mut o,2)?;}let para=pf(b,&mut o)?;out.push(cf(b,&mut o,scheme)?.over(&para));}Ok(out)
}
pub(super) fn ph(b:&[u8],sp:&Rec)->Option<(String,Option<u32>)> {
    let r=child(b,sp,0xF011).and_then(|r|child(b,&r,0x0BC3))?;if r.end-r.start<8 {return None;}let kind=match b[r.start+4] {1|13|17=>"title",2|14|18=>"body",3|15=>"ctrTitle",4|16=>"subTitle",7=>"dt",8=>"sldNum",9=>"ftr",10=>"hdr",19=>"obj",_=>return None};let idx=u32_at(b,r.start);Some((kind.into(),(idx!=u32::MAX).then_some(idx)))
}
fn scheme(b:&[u8],r:&Rec)->Vec<Rgb> {child(b,r,0x07F0).filter(|r|r.end-r.start>=32).map(|r|(0..8).map(|i|ofa_color(u32_at(b,r.start+i*4)).unwrap_or(0)).collect()).unwrap_or_default()}
fn records_by_id(b:&[u8],r:&Rec)->HashMap<u32,Rec> {let mut sps=vec![];find_deep(b,r,0xF004,&mut sps);sps.into_iter().filter_map(|sp|child(b,&sp,0xF00A).filter(|f|f.end-f.start>=8).map(|f|(u32_at(b,f.start),sp))).collect()}

#[derive(Clone,Default)]
pub(super) struct Master {pub layout:String,shapes:Vec<Shape>,bg:Option<Shape>,styles:HashMap<u16,Vec<TextStyle>>,scheme:Vec<Rgb>,has_animations:bool}
pub(super) struct Masters {pub items:HashMap<u32,Master>}
fn text_type(kind:&str)->u16 {match kind {"title"=>0,"body"=>1,"ctrTitle"=>6,"subTitle"=>5,_=>4}}
fn normalize_colors(b:&[u8],sp:&Rec,s:&mut Shape,scheme:&[Rgb]) {if let Some(opt)=child(b,sp,0xF00B) {for i in 0..opt.inst as usize {let at=opt.start+i*6;if at+6>opt.end {break;}let key=u16_at(b,at)&0x3FFF;let value=u32_at(b,at+2);if value&0x08000000!=0&&let Some(color)=scheme.get((value&0xFF) as usize) {match key {0x181=>s.fill=Some(*color),0x1C0=>s.line=Some((*color,s.line.map_or(0.75,|l|l.1))),_=>{}}}}}}
fn apply(b:&[u8],r:&Rec,shapes:&mut [Shape],master:&Master) {
    let sources=records_by_id(b,r);fn walk(b:&[u8],ss:&mut [Shape],sources:&HashMap<u32,Rec>,m:&Master) {for s in ss {
        if let Some(sp)=sources.get(&s.id) {normalize_colors(b,sp,s,&m.scheme);
            if let Some((kind,idx))=s.ph.clone() {let hsp=child(b,sp,0xF00B).and_then(|opt|(0..opt.inst as usize).find_map(|i|{let at=opt.start+i*6;(at+6<=opt.end&&u16_at(b,at)&0x3FFF==0x301).then(||u32_at(b,at+2))}));let target=hsp.and_then(|id|m.shapes.iter().find(|p|p.id==id)).or_else(||m.shapes.iter().find(|p|p.ph.as_ref().is_some_and(|(t,i)|idx.is_some()&&*i==idx&&*t==kind))).or_else(||m.shapes.iter().find(|p|p.ph.as_ref().is_some_and(|(t,_)|*t==kind||kind=="ctrTitle"&&t=="title")));
                if (s.w<=0||s.h<=0)&&let Some(p)=target {(s.x,s.y,s.w,s.h)=(p.x,p.y,p.w,p.h);}
                if let Some(text)=&s.text {let plain=child(b,sp,0xF00D).and_then(|t|records(b,t.start,t.end).iter().find_map(|r|text_of(b,r))).unwrap_or_else(||text.plain().replace('\n',"\r"));let local=child(b,sp,0xF00D).and_then(|t|child(b,&t,0x0FA1)).map(|r|&b[r.start..r.end]);let defaults=m.styles.get(&text_type(&kind)).or_else(||m.styles.get(&if kind=="ctrTitle" {0} else {4})).map_or(&[][..],Vec::as_slice);let mut body=text_body_inherited(&plain,local,if kind=="title"||kind=="ctrTitle" {40.} else {20.},defaults);let own_anchor=child(b,sp,0xF00B).is_some_and(|opt|(0..opt.inst as usize).any(|i|{let at=opt.start+i*6;at+6<=opt.end&&u16_at(b,at)&0x3FFF==0x87}));body.anchor=if own_anchor {text.anchor}else {target.and_then(|s|s.text.as_ref()).map_or(text.anchor,|t|t.anchor)};s.text=Some(body);}
            }
        }walk(b,&mut s.children,sources,m);
    }}walk(b,shapes,&sources,master);
}

fn style_xml(styles:&HashMap<u16,Vec<TextStyle>>)->String {let mut out=String::from("<p:txStyles>");for (name,ty) in [("titleStyle",0),("bodyStyle",1),("otherStyle",4)] {out+=&format!("<p:{name}>");if let Some(levels)=styles.get(&ty) {for (i,s) in levels.iter().enumerate() {let size=s.size.map(|v|format!(" sz=\"{}\"",(v*100.) as u32)).unwrap_or_default();let bold=s.bold.map(|v|format!(" b=\"{}\"",u8::from(v))).unwrap_or_default();let color=s.color.map(|v|format!("<a:solidFill><a:srgbClr val=\"{v:06X}\"/></a:solidFill>")).unwrap_or_default();let bullet=match s.bullet {Some(true)=>"<a:buChar char=\"•\"/>",Some(false)=>"<a:buNone/>",None=>""};out+=&format!("<a:lvl{}pPr>{bullet}<a:defRPr{size}{bold}>{color}</a:defRPr></a:lvl{}pPr>",i+1,i+1);}}out+=&format!("</p:{name}>");}out+"</p:txStyles>"}

impl Masters {
    pub fn read(b:&[u8],dc:&Rec,map:&HashMap<u32,usize>,p:&mut Presentation,images:&[media::Image],warnings:&mut Vec<String>)->Self {
        let mut entries=HashMap::new();if let Some(list)=records(b,dc.start,dc.end).into_iter().find(|r|r.ty==0x0FF0&&r.inst==1) {for r in records(b,list.start,list.end) {if r.ty==0x03F3&&r.end-r.start>=20 {if entries.len()>=128 {warnings.push("母版超过 128 个；超出有界子集 / Master count exceeds 128".into());break;}let id=u32_at(b,r.start+12);if let Some(at)=map.get(&u32_at(b,r.start))&&let Ok(rec)=record_at(b,*at)&&matches!(rec.ty,0x03F8|0x03EE) {entries.insert(id,rec);}}}}
        fn resolve(id:u32,b:&[u8],entries:&HashMap<u32,Rec>,cache:&mut HashMap<u32,Master>,visiting:&mut HashSet<u32>,warnings:&mut Vec<String>)->Option<Master> {
            if let Some(m)=cache.get(&id) {return Some(m.clone());}
            if visiting.len()>=16||!visiting.insert(id) {warnings.push(format!("母版 {id} 关联循环或过深 / Cyclic or excessive master inheritance"));return None;}let Some(r)=entries.get(&id) else {warnings.push(format!("母版 {id} 的父关联无效 / Missing parent master"));visiting.remove(&id);return None;};let atom=child(b,r,0x03EF);let parent=if r.ty==0x03EE {atom.filter(|a|a.end-a.start>=24).map(|a|u32_at(b,a.start+12))} else {None};let mut m=parent.and_then(|id|resolve(id,b,entries,cache,visiting,warnings)).unwrap_or_default();m.has_animations|=super::animation_import::has_active_timing(b,r);let parent_shapes=m.shapes.clone();let sc=scheme(b,r);if !sc.is_empty() {m.scheme=sc;}
            let flags=atom.filter(|a|a.end-a.start>=24).map_or(7,|a|u16_at(b,a.start+20));if r.ty==0x03EE&&flags&1==0 {m.shapes.retain(|s|s.ph.is_some());}
            if r.ty==0x03EE&&flags&4==0 {m.bg=None;}
            let mut tx=vec![];find_deep(b,r,0x0FA3,&mut tx);for tx in tx {match styles(b,&tx,&m.scheme) {Ok(mut levels)=>{if let Some(base)=m.styles.get(&tx.inst) {for (i,s) in levels.iter_mut().enumerate() {if let Some(parent)=base.get(i) {*s=s.over(parent);}}}m.styles.insert(tx.inst,levels);},Err(())=>warnings.push(format!("母版 {id} 文字样式损坏或超过五级 / Invalid or excessive master text levels"))}}
            let mut own=child(b,r,0x040C).map(|d|read_tree(b,&d,&[],&mut 1)).unwrap_or_default();let inherited=Master {shapes:parent_shapes,..m.clone()};apply(b,r,&mut own,&inherited);let sources=records_by_id(b,r);
            for mut s in own {if m.shapes.len()>=2048 {warnings.push(format!("母版 {id} 绘图超过 2048 个 / Master shape budget exceeded"));break;}s.dirty=true;if sources.get(&s.id).and_then(|sp|child(b,sp,0xF00A)).is_some_and(|f|u32_at(b,f.start+4)&0x400!=0) {if s.image.is_some() {s.kind=Kind::Picture;}
            if r.ty==0x03F8||flags&4==0 {m.bg=Some(s);}continue;}
                if let Some(ph)=&s.ph {m.shapes.retain(|p|p.ph.as_ref()!=Some(ph));}m.shapes.push(s);
            }let remaining=16384usize.saturating_sub(cache.values().map(|m|m.shapes.len()).sum::<usize>());if m.shapes.len()>remaining {m.shapes.truncate(remaining);warnings.push(format!("母版 {id} 的有效场景超过总预算 / Effective master scene exceeds total budget"));}visiting.remove(&id);cache.insert(id,m.clone());Some(m)
        }
        let mut used:HashMap<u32,HashSet<u16>>=HashMap::new();if let Some(list)=records(b,dc.start,dc.end).into_iter().find(|r|r.ty==0x0FF0&&r.inst==0) {for e in records(b,list.start,list.end).into_iter().filter(|r|r.ty==0x03F3&&r.end-r.start>=20) {if let Some(at)=map.get(&u32_at(b,e.start))&&let Ok(sc)=record_at(b,*at)&&let Some(atom)=child(b,&sc,0x03EF).filter(|a|a.end-a.start>=24) {let mid=u32_at(b,atom.start+12);for sp in records_by_id(b,&sc).values() {if let Some((kind,_))=ph(b,sp)&&child(b,sp,0xF00D).is_some() {used.entry(mid).or_default().insert(text_type(&kind));}}}}}
        let mut cache=HashMap::new();let mut ids:Vec<_>=entries.keys().copied().collect();ids.sort_unstable();for id in ids {resolve(id,b,&entries,&mut cache,&mut HashSet::new(),warnings);}
        let mut ids:Vec<_>=cache.keys().copied().collect();ids.sort_unstable();for id in ids {let m=cache.get_mut(&id).unwrap();let source=&entries[&id];p.pkg.put(&format!("pureoffice/legacy-ppt-master-{id}.bin"),b[source.start-8..source.end].to_vec(),Some("application/octet-stream"));if m.styles.iter().any(|(ty,levels)|used.get(&id).is_some_and(|types|types.contains(ty))&&levels.iter().any(|s|s.unsupported)) {warnings.push(format!("母版 {id} 含未建模字体、项目符号细节或文字属性；源母版记录仍保留 / Unsupported master text properties; source master records retained"));}
            for (fid,sp) in records_by_id(b,source) {let Some(fsp)=child(b,&sp,0xF00A) else {continue;};if u32_at(b,fsp.start+4)&1!=0 {continue;}let unknown_geometry=!SPT.iter().any(|s|s.0==fsp.inst)&&fsp.inst!=75;let complex_fill=child(b,&sp,0xF00B).is_some_and(|opt|(0..opt.inst as usize).any(|i|{let at=opt.start+i*6;at+6<=opt.end&&u16_at(b,at)&0x3FFF==0x180&&!matches!(u32_at(b,at+2),0|3)}));let unmodeled_ph=child(b,&sp,0xF011).and_then(|cd|child(b,&cd,0x0BC3)).is_some_and(|r|r.end-r.start>=8&&b[r.start+4]!=0&&ph(b,&sp).is_none());if unknown_geometry||complex_fill||unmodeled_ph {warnings.push(format!("母版 {id} 形状 {fid} 含未支持几何、填充或占位符；保留源记录 / Unsupported master geometry, fill or placeholder; source records retained"));}}
            let owner=format!("ppt/slideMasters/legacyMaster{id}.xml");media::attach_to(p,&owner,&format!("母版 {id}"),&mut m.shapes,images,warnings);if let Some(bg)=&mut m.bg {media::attach_to(p,&owner,&format!("母版 {id} 背景"),std::slice::from_mut(bg),images,warnings);}
            let background=m.bg.as_ref().map(|s|if s.kind==Kind::Picture {s.embed.as_ref().map(|id|format!("<p:bg><p:bgPr><a:blipFill><a:blip r:embed=\"{id}\"/><a:stretch><a:fillRect/></a:stretch></a:blipFill></p:bgPr></p:bg>")).unwrap_or_default()} else {s.fill.map(|c|format!("<p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"{c:06X}\"/></a:solidFill></p:bgPr></p:bg>")).unwrap_or_default()}).unwrap_or_default();let rels=p.pkg.rels(&owner);m.layout=p.install_master(id,&m.shapes,&background,&rels,&style_xml(&m.styles));
        }Self {items:cache}
    }
    pub fn slide(&self,b:&[u8],r:&Rec,p:&mut Presentation,ix:usize,shapes:&mut Vec<Shape>,images:&[media::Image],warnings:&mut Vec<String>)->bool {
        let Some(atom)=child(b,r,0x03EF).filter(|a|a.end-a.start>=24) else {warnings.push(format!("幻灯片 {} 的 SlideAtom 损坏 / Invalid SlideAtom",ix+1));return false;};let master_id=u32_at(b,atom.start+12);let flags=u16_at(b,atom.start+20);let Some(master)=self.items.get(&master_id) else {warnings.push(format!("幻灯片 {} 母版 {master_id} 无效 / Missing master reference",ix+1));return false;};let has_animations=master.has_animations;apply(b,r,shapes,master);
        let slide=&mut p.slides[ix];slide.layout=Some(master.layout.clone());let mut rels=p.pkg.rels(&slide.part);rels.retain(|r|r.short_kind()!="slideLayout");rels.push(Rel {id:"legacyLayout".into(),kind:format!("{REL}/slideLayout"),target:master.layout.clone(),external:false});p.pkg.set_rels(&slide.part,&rels);if flags&1==0 {slide.src=slide.src.replace("<p:sld ","<p:sld showMasterSp=\"0\" ");}
        if flags&4==0 {slide.bg=Some(0xFFFFFF);}
        let sources=records_by_id(b,r);let mut background=None;shapes.retain(|s| {let bg=sources.get(&s.id).and_then(|sp|child(b,sp,0xF00A)).is_some_and(|f|u32_at(b,f.start+4)&0x400!=0);if bg {background=Some(s.clone());} !bg});
        if flags&4==0&&let Some(mut bg)=background {if bg.image.is_some() {bg.kind=Kind::Picture;media::attach(p,ix,std::slice::from_mut(&mut bg),images,warnings);if let Some(id)=bg.embed {let xml=format!("<p:bg><p:bgPr><a:blipFill><a:blip r:embed=\"{id}\"/><a:stretch><a:fillRect/></a:stretch></a:blipFill></p:bgPr></p:bg>");p.slides[ix].src=p.slides[ix].src.replace("<p:spTree>",&format!("{xml}<p:spTree>"));p.slides[ix].bg=None;}} else {p.slides[ix].bg=bg.fill.or(Some(0xFFFFFF));}}
        has_animations
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn master_text_levels_are_bounded_and_extended_types_read_indent() {
        let mut data=1u16.to_le_bytes().to_vec();data.extend(0u16.to_le_bytes());data.extend(1u32.to_le_bytes());data.extend(1u16.to_le_bytes());data.extend(0x60001u32.to_le_bytes());data.extend(1u16.to_le_bytes());data.extend(40u16.to_le_bytes());data.extend(0xFE0000FFu32.to_le_bytes());let rec=Rec {ver:0,inst:6,ty:0x0FA3,start:0,end:data.len()};let s=styles(&data,&rec,&[]).unwrap();assert_eq!(s.len(),1);assert_eq!(s[0].size,Some(40.));assert_eq!(s[0].bold,Some(true));assert_eq!(s[0].color,Some(0xFF0000));assert_eq!(s[0].bullet,Some(true));for len in 0..data.len() {let r=Rec {end:len,..rec};assert!(styles(&data,&r,&[]).is_err());}data[..2].copy_from_slice(&6u16.to_le_bytes());assert!(styles(&data,&rec,&[]).is_err());
    }
    #[test]
    fn inherited_styles_keep_explicit_false_and_utf16_run_boundaries() {
        let defaults=[TextStyle {size:Some(40.),bold:Some(true),color:Some(0xFF0000),bullet:Some(true),..Default::default()}];let mut style=4u32.to_le_bytes().to_vec();style.extend(0u16.to_le_bytes());style.extend(1u32.to_le_bytes());style.extend(0u16.to_le_bytes());style.extend(2u32.to_le_bytes());style.extend(1u32.to_le_bytes());style.extend(0u16.to_le_bytes());style.extend(2u32.to_le_bytes());style.extend(0u32.to_le_bytes());let body=text_body_inherited("😀x",Some(&style),20.,&defaults);let p=&body.paras[0];assert!(!p.bullet);assert_eq!(p.runs.len(),2);assert_eq!(p.runs[0].text,"😀");assert!(!p.runs[0].bold);assert_eq!(p.runs[1].text,"x");assert!(p.runs[1].bold);assert!(p.runs.iter().all(|r|r.size==Some(40.)&&r.color==Some(0xFF0000)));assert!(text_body_inherited("",None,20.,&defaults).plain().is_empty());
    }
}
