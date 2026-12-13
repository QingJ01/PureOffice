use super::{Rec,records,u16_at,u32_at,i16_at};
use crate::{Direction,Kind,Shape};
use crate::animation::{Animation,Animations,Effect,Trigger};
use std::collections::HashSet;

const ANIMATION_INFO:u16=0x1014;
const ANIMATION_INFO_ATOM:u16=0x0FF1;
const HASH_CODE_ATOM:u16=0x2B00;
const EXT_TIME_NODE_CONTAINER:u16=0xF144;
const MAX_DEPTH:usize=64;
const MAX_RECORDS:usize=100_000;
/// AnimationInfoAtom has no duration field; 500 ms is this importer's rendering policy.
/// https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-ppt/4361cc1f-cd51-4e61-a451-d252bf8e1069
const LEGACY_DEFAULT_DURATION_MS:u32=500;

fn special_records(b:&[u8],root:&Rec)->Result<Vec<Rec>,()> {
    fn walk(b:&[u8],r:&Rec,depth:usize,budget:&mut usize,out:&mut Vec<Rec>)->Result<(),()> {
        if depth>MAX_DEPTH {return Err(());}
        for c in records(b,r.start,r.end) {
            if *budget==0 {return Err(());}*budget-=1;
            if matches!(c.ty,ANIMATION_INFO|ANIMATION_INFO_ATOM|HASH_CODE_ATOM|EXT_TIME_NODE_CONTAINER) {out.push(c);}
            if c.ver==15 {walk(b,&c,depth+1,budget,out)?;}
        }Ok(())
    }
    let mut out=Vec::new();let mut budget=MAX_RECORDS;walk(b,root,0,&mut budget,&mut out)?;Ok(out)
}

fn exact_children(b:&[u8],r:&Rec)->Result<Vec<Rec>,()> {
    let children=records(b,r.start,r.end);
    let size=children.iter().map(|c|c.end-c.start+8).sum::<usize>();
    if size!=r.end-r.start {return Err(());}Ok(children)
}

fn active_container(b:&[u8],container:&Rec)->Result<Rec,()> {
    if container.ver!=15||container.inst!=0 {return Err(());}
    let children=exact_children(b,container)?;
    if children.len()!=1 {return Err(());}
    let atom=children[0];
    if atom.ty!=ANIMATION_INFO_ATOM||atom.ver!=1||atom.inst!=0||atom.end-atom.start!=28 {return Err(());}
    Ok(atom)
}

fn effect(atom:&Rec,b:&[u8])->Result<(i16,Animation),&'static str> {
    let flags=u16_at(b,atom.start+4);
    for i in 0..8 {if (flags>>(i*2))&3>1 {return Err("invalid two-bit AnimationInfo flag");}}
    if flags!=0x4000 {return Err("unsupported AnimationInfo behavior flags or background participation");}
    let order=i16_at(b,atom.start+16);if order<0 {return Err("negative AnimationInfo orderID");}
    if b[atom.start+23]!=0 {return Err("unsupported AnimationInfo after-effect");}
    if b[atom.start+24]!=0 {return Err("unsupported AnimationInfo text build");}
    let raw_effect=b[atom.start+21];let raw_direction=b[atom.start+22];
    let (effect,direction,duration)=match (raw_effect,raw_direction) {
        (0,0|2)=>(Effect::Appear,Direction::Left,0),
        (6,0)=>(Effect::Fade,Direction::Left,LEGACY_DEFAULT_DURATION_MS),
        (10,0)=>(Effect::Wipe,Direction::Right,LEGACY_DEFAULT_DURATION_MS),
        (10,1)=>(Effect::Wipe,Direction::Down,LEGACY_DEFAULT_DURATION_MS),
        (10,2)=>(Effect::Wipe,Direction::Left,LEGACY_DEFAULT_DURATION_MS),
        (10,3)=>(Effect::Wipe,Direction::Up,LEGACY_DEFAULT_DURATION_MS),
        (12,0)=>(Effect::Fly,Direction::Left,LEGACY_DEFAULT_DURATION_MS),
        (12,1)=>(Effect::Fly,Direction::Up,LEGACY_DEFAULT_DURATION_MS),
        (12,2)=>(Effect::Fly,Direction::Right,LEGACY_DEFAULT_DURATION_MS),
        (12,3)=>(Effect::Fly,Direction::Down,LEGACY_DEFAULT_DURATION_MS),
        (0,_)=>return Err("unsupported Cut direction"),
        (6,_)=>return Err("unsupported Fade direction"),
        (10,_)=>return Err("unsupported Wipe direction"),
        (12,_)=>return Err("unsupported Fly direction"),
        _=>return Err("unsupported AnimationInfo effect"),
    };
    let mut a=Animation::new(0,effect,false);a.direction=direction;a.trigger=Trigger::Click;a.duration_ms=duration;a.delay_ms=0;
    Ok((order,a))
}

#[derive(Clone,Copy)]
struct SourceShape {record:Rec,id:Option<u32>,shape_type:Option<u16>,flags:u32,depth:usize,group:bool}

fn source_shapes(b:&[u8],root:&Rec)->Vec<SourceShape> {
    fn walk(b:&[u8],group:&Rec,depth:usize,out:&mut Vec<SourceShape>) {
        for r in records(b,group.start,group.end) {
            match r.ty {
                0xF004=>{
                    let fsps:Vec<_>=records(b,r.start,r.end).into_iter().filter(|c|c.ty==0xF00A).collect();
                    let fsp=if fsps.len()==1&&fsps[0].end-fsps[0].start>=8 {Some(fsps[0])}else{None};
                    let id=fsp.map(|f|u32_at(b,f.start));let flags=fsp.map_or(0,|f|u32_at(b,f.start+4));
                    out.push(SourceShape {record:r,id,shape_type:fsp.map(|f|f.inst),flags,depth,group:flags&1!=0});
                }
                0xF003=>walk(b,&r,depth+1,out),
                _=>{}
            }
        }
    }
    let mut out=Vec::new();
    for d in records(b,root.start,root.end).into_iter().filter(|r|r.ty==0x040C) {
        for drawing in records(b,d.start,d.end).into_iter().filter(|r|r.ty==0xF002) {
            for group in records(b,drawing.start,drawing.end).into_iter().filter(|r|r.ty==0xF003) {walk(b,&group,0,&mut out);}
        }
    }out
}

fn shape_animation(b:&[u8],source:&SourceShape,owned:&mut HashSet<usize>)->Result<Option<Rec>,&'static str> {
    let clients:Vec<_>=records(b,source.record.start,source.record.end).into_iter().filter(|r|r.ty==0xF011).collect();
    let mut containers=Vec::new();
    for cd in &clients {
        for child in records(b,cd.start,cd.end) {
            if child.ty==ANIMATION_INFO {owned.insert(child.start-8);containers.push(child);}
        }
    }
    if containers.is_empty() {return Ok(None);}
    if clients.len()!=1||containers.len()!=1 {return Err("duplicate AnimationInfoContainer or ClientData owner");}
    let atom=active_container(b,&containers[0]).map_err(|_|"malformed AnimationInfoContainer or AnimationInfoAtom")?;
    owned.insert(atom.start-8);Ok(Some(atom))
}

fn has_external_object(b:&[u8],source:&SourceShape)->bool {
    if source.flags&0x10!=0 {return true;}
    records(b,source.record.start,source.record.end).into_iter().filter(|r|r.ty==0xF011).any(|cd| {
        records(b,cd.start,cd.end).iter().any(|r|matches!(r.ty,0x0BC1|0x1004..=0x1013))
    })
}

fn parse_slide(b:&[u8],root:&Rec,shapes:&[Shape])->Result<Vec<Animation>,&'static str> {
    let specials=special_records(b,root).map_err(|_|"legacy PPT animation record bounds exceeded")?;
    if specials.iter().any(|r|matches!(r.ty,HASH_CODE_ATOM|EXT_TIME_NODE_CONTAINER)) {return Err("modern timing records coexist with legacy AnimationInfo");}
    let source=source_shapes(b,root);let mut owned=HashSet::new();let mut order=HashSet::new();let mut effects=Vec::new();
    for s in &source {
        let Some(atom)=shape_animation(b,s,&mut owned)? else {continue;};
        if b[atom.start+20]==0 {continue;}
        if has_external_object(b,s) {return Err("AnimationInfo target references an OLE or external media object");}
        if atom.start<8||s.depth!=0||s.group {return Err("AnimationInfo target is grouped or not a top-level shape");}
        if !s.shape_type.is_some_and(|kind|kind==202||kind!=75&&super::SPT.iter().any(|(shape_type,_)|*shape_type==kind)) {return Err("AnimationInfo target is a picture, media, OLE, or unsupported shape type");}
        let Some(id)=s.id.filter(|id|*id!=0) else {return Err("AnimationInfo target has a missing or malformed Shape ID");};
        if source.iter().filter(|other|other.id==Some(id)).count()!=1 {return Err("duplicate legacy Shape ID makes animation target ambiguous");}
        let matches:Vec<_>=shapes.iter().filter(|shape|shape.id==id).collect();
        if matches.len()!=1||matches[0].kind!=Kind::Shape||!matches[0].children.is_empty()||matches[0].image.is_some()||matches[0].embed.is_some() {
            return Err("AnimationInfo target is missing, ambiguous, or not an ordinary shape");
        }
        if b[atom.start+20]!=1 {return Err("unsupported AnimationInfo build type");}
        let (order_id,mut a)=effect(&atom,b)?;a.shape=id;
        if !order.insert(order_id) {return Err("duplicate AnimationInfo orderID");}
        effects.push((order_id,a));
        if effects.len()>512 {return Err("more than 512 legacy animation effects on one slide");}
    }
    if specials.iter().any(|r|matches!(r.ty,ANIMATION_INFO|ANIMATION_INFO_ATOM)&&!owned.contains(&(r.start-8))) {
        return Err("orphan AnimationInfo container or atom");
    }
    effects.sort_by_key(|(order,_)|*order);Ok(effects.into_iter().map(|(_,a)|a).collect())
}

pub(super) fn read_slide(b:&[u8],root:&Rec,shapes:&[Shape],inherited:bool)->Animations {
    let result=if inherited {Err("animated master relationship is unsupported")}else{parse_slide(b,root,shapes)};
    match result {
        Ok(effects)=>Animations {dirty:!effects.is_empty(),effects,media:Vec::new(),warnings:Vec::new()},
        Err(reason)=>Animations {dirty:false,effects:Vec::new(),media:Vec::new(),warnings:vec![format!("旧版 PPT 动画未导入，整页保持静态只读 / Legacy PPT animation was not imported; slide remains static and read-only: {reason}")]},
    }
}

pub(super) fn has_active_timing(b:&[u8],root:&Rec)->bool {
    let Ok(records)=special_records(b,root) else {return true;};
    if records.iter().any(|r|matches!(r.ty,HASH_CODE_ATOM|EXT_TIME_NODE_CONTAINER)) {return true;}
    let source=source_shapes(b,root);let mut owned=HashSet::new();
    for shape in &source {
        match shape_animation(b,shape,&mut owned) {
            Ok(Some(atom)) if b[atom.start+20]!=0=>return true,
            Ok(_)=>{},
            Err(_)=>return true,
        }
    }
    records.iter().any(|r|matches!(r.ty,ANIMATION_INFO|ANIMATION_INFO_ATOM)&&!owned.contains(&(r.start-8)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(ver:u16,inst:u16,ty:u16,body:&[u8])->Vec<u8> {
        let mut out=Vec::new();out.extend((ver|(inst<<4)).to_le_bytes());out.extend(ty.to_le_bytes());out.extend((body.len() as u32).to_le_bytes());out.extend(body);out
    }
    fn words(values:&[u32])->Vec<u8> {values.iter().flat_map(|v|v.to_le_bytes()).collect()}
    fn atom(order:i16,flags:u16,build:u8,effect:u8,direction:u8,after:u8,text:u8,version:u16,instance:u16,len:usize)->Vec<u8> {
        let mut body=vec![0;len.min(28)];if body.len()>=6 {body[4..6].copy_from_slice(&flags.to_le_bytes());}
        if body.len()>=16 {body[12..16].copy_from_slice(&1234i32.to_le_bytes());}
        if body.len()>=18 {body[16..18].copy_from_slice(&order.to_le_bytes());}
        if body.len()>=25 {body[20]=build;body[21]=effect;body[22]=direction;body[23]=after;body[24]=text;}
        packet(version,instance,ANIMATION_INFO_ATOM,&body)
    }
    fn container(atom:&[u8],version:u16,instance:u16,extra:&[Vec<u8>])->Vec<u8> {
        let mut body=atom.to_vec();for rec in extra {body.extend(rec);}
        packet(version,instance,ANIMATION_INFO,&body)
    }
    fn shape(id:u32,shape_type:u16,clients:&[Vec<u8>],nested:bool)->Vec<u8> {shape_with_flags(id,shape_type,0xA00,clients,nested)}
    fn shape_with_flags(id:u32,shape_type:u16,fsp_flags:u32,clients:&[Vec<u8>],nested:bool)->Vec<u8> {
        let mut body=packet(2,shape_type,0xF00A,&words(&[id,fsp_flags]));
        body.extend(packet(0,0,0xF010,&words(&[0,0,100,100])));
        for client in clients {body.extend(packet(15,0,0xF011,client));}
        let shape=packet(15,0,0xF004,&body);
        if nested {packet(15,0,0xF003,&shape)}else{shape}
    }
    fn slide(shapes:&[Vec<u8>],globals:&[Vec<u8>],nested:bool)->(Vec<u8>,Rec) {
        let mut patriarch=packet(1,0,0xF009,&[0;16]);patriarch.extend(packet(2,0,0xF00A,&words(&[1024,5])));
        let mut tree=packet(15,0,0xF004,&patriarch);
        for shape in shapes {tree.extend(shape);}
        if nested {tree=packet(15,0,0xF003,&tree);}
        let mut dg=packet(0,2,0xF008,&words(&[shapes.len() as u32+1,1024]));
        dg.extend(packet(15,0,0xF003,&tree));
        let drawing=packet(15,0,0x040C,&packet(15,0,0xF002,&dg));
        let mut body=drawing;for global in globals {body.extend(global);}
        let bytes=packet(15,0,0x03EE,&body);let root=super::super::record_at(&bytes,0).unwrap();(bytes,root)
    }
    fn info(id:u32,order:i16,flags:u16,build:u8,effect:u8,direction:u8)->Vec<u8> {
        let atom=atom(order,flags,build,effect,direction,0,0,1,0,28);let container=container(&atom,15,0,&[]);
        shape(id,202,&[container],false)
    }
    fn target(id:u32)->Shape {Shape::new(id,"Target","rect",(0,0,100,100))}
    fn outcome(shapes:&[Vec<u8>],models:&[Shape])->Animations {
        let (bytes,root)=slide(shapes,&[],false);read_slide(&bytes,&root,models,false)
    }

    #[test]
    fn legacy_effect_whitelist_maps_directions_and_ignores_manual_delay() {
        let cases=[
            (0,0,Effect::Appear,Direction::Left,0),(0,2,Effect::Appear,Direction::Left,0),
            (6,0,Effect::Fade,Direction::Left,500),
            (10,0,Effect::Wipe,Direction::Right,500),(10,1,Effect::Wipe,Direction::Down,500),
            (10,2,Effect::Wipe,Direction::Left,500),(10,3,Effect::Wipe,Direction::Up,500),
            (12,0,Effect::Fly,Direction::Left,500),(12,1,Effect::Fly,Direction::Up,500),
            (12,2,Effect::Fly,Direction::Right,500),(12,3,Effect::Fly,Direction::Down,500),
        ];
        for (effect,direction,kind,expected_dir,duration) in cases {
            let input=info(7,4,0x4000,1,effect,direction);let animations=outcome(&[input],&[target(7)]);
            assert!(animations.editable(),"{effect}:{direction} {:?}",animations.warnings);assert_eq!(animations.effects.len(),1);
            let a=&animations.effects[0];assert_eq!((a.effect,a.direction,a.duration_ms,a.delay_ms,a.trigger,a.exit),(kind,expected_dir,duration,0,Trigger::Click,false));
        }
    }

    #[test]
    fn legacy_order_is_sorted_and_duplicates_reject_the_whole_slide() {
        let a=info(7,9,0x4000,1,6,0);let b=info(8,2,0x4000,1,12,0);
        let animations=outcome(&[a,b],&[target(7),target(8)]);assert_eq!(animations.effects.iter().map(|a|a.shape).collect::<Vec<_>>(),[8,7]);
        let duplicate=info(8,9,0x4000,1,12,0);let animations=outcome(&[info(7,9,0x4000,1,6,0),duplicate],&[target(7),target(8)]);
        assert!(!animations.editable());assert!(animations.effects.is_empty());assert!(animations.warnings[0].contains("duplicate AnimationInfo orderID"));
    }

    #[test]
    fn malformed_and_unsupported_legacy_records_are_static_and_all_or_nothing() {
        let mut cases=vec![
            ("atom version",container(&atom(0,0x4000,1,6,0,0,0,2,0,28),15,0,&[])),
            ("atom instance",container(&atom(0,0x4000,1,6,0,0,0,1,1,28),15,0,&[])),
            ("short atom",container(&atom(0,0x4000,1,6,0,0,0,1,0,27),15,0,&[])),
            ("container version",container(&atom(0,0x4000,1,6,0,0,0,1,0,28),14,0,&[])),
            ("container instance",container(&atom(0,0x4000,1,6,0,0,0,1,0,28),15,1,&[])),
            ("extra sound child",container(&atom(0,0x4000,1,6,0,0,0,1,0,28),15,0,&[packet(0,0,0x1015,&[])])),
        ];
        for (name,client) in cases.drain(..) {
            let animations=outcome(&[shape(7,202,&[client],false)],&[target(7)]);
            assert!(!animations.editable(),"{name}");assert!(animations.effects.is_empty(),"{name}");
        }
        let one=container(&atom(0,0x4000,1,6,0,0,0,1,0,28),15,0,&[]);let mut two=one.clone();two.extend(&one);
        let animations=outcome(&[shape(7,202,&[two],false)],&[target(7)]);assert!(!animations.editable());assert!(animations.effects.is_empty());
        for (name,flags,build,effect,direction,after,text) in [
            ("reverse",0x4001,1,6,0,0,0),("invalid flag pair",0x4002,1,6,0,0,0),
            ("no background",0,1,6,0,0,0),("automatic",0x4004,1,6,0,0,0),
            ("master build",0x4000,0xFE,6,0,0,0),("unsupported effect",0x4000,1,9,0,0,0),
            ("unsupported direction",0x4000,1,6,1,0,0),("after-effect",0x4000,1,6,0,1,0),
            ("text build",0x4000,1,6,0,0,1),
        ] {
            let client=container(&atom(0,flags,build,effect,direction,after,text,1,0,28),15,0,&[]);
            let animations=outcome(&[shape(7,202,&[client],false)],&[target(7)]);
            assert!(!animations.editable(),"{name}");assert!(animations.effects.is_empty(),"{name}");
        }
        let mixed=outcome(&[info(7,0,0x4000,1,6,0),info(8,1,0x4004,1,12,0)],&[target(7),target(8)]);
        assert!(!mixed.editable());assert!(mixed.effects.is_empty());
    }

    #[test]
    fn unsupported_owners_targets_modern_timing_and_master_links_are_readonly() {
        let valid_shape=info(7,0,0x4000,1,6,0);
        let animations=outcome(std::slice::from_ref(&valid_shape),&[]);assert!(!animations.editable());assert!(animations.effects.is_empty());
        let animations=outcome(std::slice::from_ref(&valid_shape),&[target(7),target(7)]);assert!(!animations.editable());
        let animations=outcome(&[info(7,0,0x4000,1,6,0),info(7,1,0x4000,1,12,0)],&[target(7)]);assert!(!animations.editable());
        let no_animation=outcome(&[],&[]);assert!(no_animation.editable());assert!(no_animation.effects.is_empty());
        let nested=shape(7,202,&[container(&atom(0,0x4000,1,6,0,0,0,1,0,28),15,0,&[])],true);
        let (bytes,root)=slide(&[nested],&[],false);assert!(!read_slide(&bytes,&root,&[target(7)],false).editable());
        let table=Shape {kind:Kind::Table,..target(7)};assert!(!outcome(std::slice::from_ref(&valid_shape),&[table]).editable());
        let picture=shape(7,75,&[container(&atom(0,0x4000,1,6,0,0,0,1,0,28),15,0,&[])],false);
        assert!(!outcome(&[picture],&[target(7)]).editable());
        let ole=shape_with_flags(7,202,0x10,&[container(&atom(0,0x4000,1,6,0,0,0,1,0,28),15,0,&[])],false);
        assert!(!outcome(&[ole],&[target(7)]).editable());
        for ty in [0x0BC1,0x1004] {
            let mut client=container(&atom(0,0x4000,1,6,0,0,0,1,0,28),15,0,&[]);
            let reference=if ty==0x0BC1 {vec![0;4]} else {vec![0;8]};client.extend(packet(0,0,ty,&reference));
            assert!(!outcome(&[shape(7,202,&[client],false)],&[target(7)]).editable());
        }
        let hash=packet(0,0,HASH_CODE_ATOM,&[0;4]);let ext=packet(15,0,EXT_TIME_NODE_CONTAINER,&[]);
        for modern in [hash,ext] {let (bytes,root)=slide(std::slice::from_ref(&valid_shape),&[modern],false);let result=read_slide(&bytes,&root,&[target(7)],false);assert!(!result.editable());assert!(result.effects.is_empty());}
        let (bytes,root)=slide(std::slice::from_ref(&valid_shape),&[],false);assert!(!read_slide(&bytes,&root,&[target(7)],true).editable());
        let inherited_order=info(7,-2,0x4000,1,6,0);let (bytes,root)=slide(&[inherited_order],&[],false);assert!(has_active_timing(&bytes,&root));
        let orphan=container(&atom(0,0x4000,1,6,0,0,0,1,0,28),15,0,&[]);
        let (bytes,root)=slide(&[],&[orphan],false);assert!(!read_slide(&bytes,&root,&[],false).editable());
        let no_build=outcome(&[info(7,0,0x4000,0,6,0)],&[]);assert!(no_build.editable());assert!(no_build.effects.is_empty());
        let (bytes,root)=slide(&[info(7,0,0x4000,1,6,0)],&[],false);assert!(has_active_timing(&bytes,&root));
        let (bytes,root)=slide(&[info(7,0,0x4000,0,6,0)],&[],false);assert!(!has_active_timing(&bytes,&root));
    }

    #[test]
    fn warning_policy_caps_effects_at_512() {
        let mut shapes=Vec::new();let mut models=Vec::new();
        for id in 2..516 {shapes.push(info(id,id as i16,0x4000,1,6,0));models.push(target(id));}
        let animations=outcome(&shapes,&models);assert!(!animations.editable());assert!(animations.effects.is_empty());
    }
}
