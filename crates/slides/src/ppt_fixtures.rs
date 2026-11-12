use super::*;
use crate::animation::Effect;
use md4::Digest;
use std::io::Read;
#[path="ppt_master_fixtures.rs"]
mod master_fixtures;

fn packet(version:u16,instance:u16,kind:u16,body:&[u8])->Vec<u8> {
    let mut bytes=((instance<<4)|version).to_le_bytes().to_vec();bytes.extend_from_slice(&kind.to_le_bytes());bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());bytes.extend_from_slice(body);bytes
}

fn children(bytes:&[u8])->Vec<(u16,u16,Vec<u8>)> {
    let mut out=vec![];let mut at=0;
    while at+8<=bytes.len() {
        let vi=u16::from_le_bytes(bytes[at..at+2].try_into().unwrap());let ty=u16::from_le_bytes(bytes[at+2..at+4].try_into().unwrap());let len=u32::from_le_bytes(bytes[at+4..at+8].try_into().unwrap()) as usize;
        assert!(at+8+len<=bytes.len());out.push((vi,ty,bytes[at+8..at+8+len].to_vec()));at+=8+len;
    }out
}

fn words(values:&[u32])->Vec<u8> {values.iter().flat_map(|v|v.to_le_bytes()).collect()}

fn normalize_fixture_drawings(bytes:&[u8])->Vec<u8> {
    let mut out=vec![];for (vi,ty,mut body) in children(bytes) {
        if ty==0xF002 {let shapes=descendants(&body,0xF00A,0);let highest=shapes.iter().map(|r|le32(&r.1,0)).max().unwrap();let mut fixed=vec![];for (vi,ty,b) in children(&body) {let value=if ty==0xF008 {words(&[shapes.len() as u32,highest])} else {b};fixed.extend(packet(vi&15,vi>>4,ty,&value));}body=fixed;}
        else if vi&15==15 {body=normalize_fixture_drawings(&body);}
        out.extend(packet(vi&15,vi>>4,ty,&body));
    }out
}

fn compound(doc:&[u8],current:&[u8],pictures:&[u8])->Vec<u8> {
    let mut file=cfb::CompoundFile::create_with_version(cfb::Version::V3,std::io::Cursor::new(vec![])).unwrap();
    for (name,data) in [("/PowerPoint Document",doc),("/Current User",current),("/Pictures",pictures)] {file.create_stream(name).unwrap().write_all(data).unwrap();}
    file.flush().unwrap();file.into_inner().into_inner()
}

fn picture(spid:u32,index:u32)->Vec<u8> {
    let mut shape=packet(2,75,0xF00A,&words(&[spid,0xA00]));
    let mut props=0x4104u16.to_le_bytes().to_vec();props.extend_from_slice(&index.to_le_bytes());
    props.extend_from_slice(&0x0102u16.to_le_bytes());props.extend_from_slice(&8192u32.to_le_bytes());
    shape.extend_from_slice(&packet(3,2,0xF00B,&props));
    shape.extend_from_slice(&packet(0,0,0xF010,&words(&[576,432,2880,2160])));
    packet(15,0,0xF004,&shape)
}

fn textbox(spid:u32,ph:u8,text:&str)->Vec<u8> {
    let mut shape=packet(2,202,0xF00A,&words(&[spid,0xA00]));
    shape.extend_from_slice(&packet(0,0,0xF010,&words(&[576,576,2880,3456])));
    let mut placeholder=words(&[0]);placeholder.extend_from_slice(&[ph,0,0,0]);
    shape.extend_from_slice(&packet(15,0,0xF011,&packet(0,0,0x0BC3,&placeholder)));
    let mut text_records=packet(0,0,0x0F9F,&words(&[6]));let utf16:Vec<u8>=text.encode_utf16().flat_map(|c|c.to_le_bytes()).collect();
    text_records.extend_from_slice(&packet(0,0,0x0FA0,&utf16));shape.extend_from_slice(&packet(15,0,0xF00D,&text_records));packet(15,0,0xF004,&shape)
}

fn drawing(id:u32,shapes:&[Vec<u8>])->Vec<u8> {
    let mut patriarch=packet(1,0,0xF009,&[0;16]);patriarch.extend_from_slice(&packet(2,0,0xF00A,&words(&[id*1024,5])));
    let mut tree=packet(15,0,0xF004,&patriarch);for shape in shapes {tree.extend_from_slice(shape);}
    let count=shapes.iter().map(|s|descendants(s,0xF00A,0).len() as u32).sum::<u32>();let mut dg=packet(0,id as u16,0xF008,&words(&[count+1,id*1024+count]));dg.extend_from_slice(&packet(15,0,0xF003,&tree));packet(15,0,0x040C,&packet(15,0,0xF002,&dg))
}

fn list_entry(persist:u32,identity:u32)->Vec<u8> {packet(0,0,0x03F3,&words(&[persist,0,0,identity,0]))}

fn table_group(mut id:u32,styled:bool)->Vec<u8> {
    let mut pat=packet(1,0,0xF009,&words(&[0,0,2880,2160]));pat.extend(packet(2,0,0xF00A,&words(&[id,0xA01])));pat.extend(packet(0,0,0xF010,&[432i16,576,3456,2592].into_iter().flat_map(i16::to_le_bytes).collect::<Vec<_>>()));
    let mut props=0x039Fu16.to_le_bytes().to_vec();props.extend(1u32.to_le_bytes());props.extend(0x83A0u16.to_le_bytes());props.extend(18u32.to_le_bytes());props.extend([3,0,3,0,4,0]);props.extend(words(&[432,864,864]));pat.extend(packet(3,2,0xF122,&props));let mut tree=packet(15,0,0xF004,&pat);
    let xs=[0,864,2016,2880];let ys=[0,432,1296,2160];
    for r in 0..3 {for c in 0..3 {id+=1;let mut cell=packet(2,1,0xF00A,&words(&[id,0xA02]));let mut opt=vec![];
        let fill:u32=if styled&&r==0 {0x00B45A14} else {0x00FFFFFF};for (key,value) in [(0x0181u16,fill),(0x01BF,0x00100010),(0x01FF,0x00080000)] {opt.extend(key.to_le_bytes());opt.extend(value.to_le_bytes());}cell.extend(packet(3,3,0xF00B,&opt));cell.extend(packet(0,0,0xF00F,&words(&[xs[c],ys[r],xs[c+1],ys[r+1]])));
        let label=format!("R{}C{}",r+1,c+1);let utf:Vec<u8>=label.encode_utf16().flat_map(u16::to_le_bytes).collect();let mut tb=packet(0,0,0x0F9F,&words(&[4]));tb.extend(packet(0,0,0x0FA0,&utf));let mut st=words(&[label.len() as u32+1]);st.extend(0u16.to_le_bytes());st.extend(0x0800u32.to_le_bytes());st.extend(1u16.to_le_bytes());st.extend(words(&[label.len() as u32+1,0x60007]));st.extend((if styled&&r==0 {1u16} else if styled&&r==1 {2} else {0}).to_le_bytes());st.extend((if r==0 {20u16} else {16}).to_le_bytes());st.extend((if styled&&r==0 {0xFEFFFFFFu32} else {0xFE000000}).to_le_bytes());tb.extend(packet(0,0,0x0FA1,&st));cell.extend(packet(15,0,0xF00D,&tb));tree.extend(packet(15,0,0xF004,&cell));
        for (x1,y1,x2,y2) in [(xs[c],ys[r],xs[c],ys[r+1]),(xs[c],ys[r],xs[c+1],ys[r]),(xs[c+1],ys[r],xs[c+1],ys[r+1]),(xs[c],ys[r+1],xs[c+1],ys[r+1])] {id+=1;let mut line=packet(2,20,0xF00A,&words(&[id,0xA02]));let mut props=vec![];for (key,value) in [(0x01C0u16,0x00404040u32),(0x01CB,19050),(0x01FF,0x00080008)] {props.extend(key.to_le_bytes());props.extend(value.to_le_bytes());}line.extend(packet(3,3,0xF00B,&props));line.extend(packet(0,0,0xF00F,&words(&[x1,y1,x2,y2])));tree.extend(packet(15,0,0xF004,&line));}
    }}packet(15,0,0xF003,&tree)
}

fn bitmap(kind:u16,instance:u16,bytes:&[u8])->Vec<u8> {
    let uid=if kind==0xF01E {[0x41,0xfb,0xc6,0xe2,0x8a,0xdd,0x92,0x6a,0xa3,0x4f,0x36,0x39,0xd2,0xfb,0xb7,0xe1]} else {[0x4e,0x40,0x26,0x30,0x0d,0x7f,0xe9,0x4f,0xa9,0x17,0xfe,0xa5,0xec,0x0c,0x33,0x56]};
    let mut body=uid.to_vec();body.push(255);body.extend_from_slice(bytes);packet(0,instance,kind,&body)
}

fn bse(kind:u8,offset:u32,blip:&[u8],inline:bool)->Vec<u8> {
    let mut body=vec![kind,kind];body.extend_from_slice(&blip[8..24]);body.extend_from_slice(&255u16.to_le_bytes());body.extend_from_slice(&words(&[blip.len() as u32,1,if inline {u32::MAX} else {offset}]));body.extend_from_slice(&[0;4]);if inline {body.extend_from_slice(blip);}packet(2,u16::from(kind),0xF007,&body)
}

struct Fixture {bytes:Vec<u8>,png:Vec<u8>,jpeg:Vec<u8>,doc:Vec<u8>,current:Vec<u8>,pictures:Vec<u8>,edit:usize,directory:usize}

fn fixture(inline:bool,old_notes:bool)->Fixture {
    fixture_kind(inline,old_notes,false)
}

fn fixture_kind(inline:bool,old_notes:bool,tables:bool)->Fixture {
    fixture_layout(inline,old_notes,tables,false)
}

fn merged_group(mut id:u32,non_grid:bool)->Vec<u8> {
    let mut pat=packet(1,0,0xF009,&words(&[0,0,2880,2160]));pat.extend(packet(2,0,0xF00A,&words(&[id,0xA01])));pat.extend(packet(0,0,0xF010,&[432i16,576,3456,2592].into_iter().flat_map(i16::to_le_bytes).collect::<Vec<_>>()));
    let mut props=0x039Fu16.to_le_bytes().to_vec();props.extend(1u32.to_le_bytes());props.extend(0x83A0u16.to_le_bytes());props.extend(22u32.to_le_bytes());props.extend([4,0,4,0,4,0]);props.extend(words(&[432,576,576,576]));pat.extend(packet(3,2,0xF122,&props));let mut tree=packet(15,0,0xF004,&pat);
    for (label,mut x,y,w,h,color) in [("HEADER",0,0,2880,432,0x00B45A14u32),("VERTICAL",0,432,720,1728,0x00D0F0D0),("BLOCK 2x2",720,432,1440,1152,0x00A0E0FF),("R2C4",2160,432,720,576,0x00FFFFFF),("R3C4",2160,1008,720,576,0x00FFFFFF),("R4C2",720,1584,720,576,0x00FFFFFF),("R4C3",1440,1584,720,576,0x00FFFFFF),("R4C4",2160,1584,720,576,0x00FFFFFF)] {
        if non_grid&&label=="BLOCK 2x2" {x+=360;}id+=1;let mut cell=packet(2,1,0xF00A,&words(&[id,0xA02]));let mut opt=vec![];for (key,value) in [(0x0181u16,color),(0x01BF,0x00100010),(0x01FF,0x00080000)] {opt.extend(key.to_le_bytes());opt.extend(value.to_le_bytes());}cell.extend(packet(3,3,0xF00B,&opt));cell.extend(packet(0,0,0xF00F,&words(&[x,y,x+w,y+h])));
        let mut tb=packet(0,0,0x0F9F,&words(&[4]));tb.extend(packet(0,0,0x0FA0,&label.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()));let mut st=words(&[label.len() as u32+1]);st.extend(0u16.to_le_bytes());st.extend(0x0800u32.to_le_bytes());st.extend(1u16.to_le_bytes());st.extend(words(&[label.len() as u32+1,0x60007]));st.extend(u16::from(label=="HEADER").to_le_bytes());st.extend(14u16.to_le_bytes());st.extend((if label=="HEADER" {0xFEFFFFFFu32}else{0xFE000000}).to_le_bytes());tb.extend(packet(0,0,0x0FA1,&st));cell.extend(packet(15,0,0xF00D,&tb));tree.extend(packet(15,0,0xF004,&cell));
        for (x1,y1,x2,y2) in [(x,y,x,y+h),(x,y,x+w,y),(x+w,y,x+w,y+h),(x,y+h,x+w,y+h)] {id+=1;let mut line=packet(2,20,0xF00A,&words(&[id,0xA02]));let mut props=vec![];for (key,value) in [(0x01C0u16,0x00404040u32),(0x01CB,19050),(0x01FF,0x00080008)] {props.extend(key.to_le_bytes());props.extend(value.to_le_bytes());}line.extend(packet(3,3,0xF00B,&props));line.extend(packet(0,0,0xF00F,&words(&[x1,y1,x2,y2])));tree.extend(packet(15,0,0xF004,&line));}
    }packet(15,0,0xF003,&tree)
}

fn animation_atom(order:i16,flags:u16,build:u8,effect:u8,direction:u8)->Vec<u8> {
    let mut body=vec![0;28];body[4..6].copy_from_slice(&flags.to_le_bytes());body[12..16].copy_from_slice(&1234i32.to_le_bytes());body[16..18].copy_from_slice(&order.to_le_bytes());body[20]=build;body[21]=effect;body[22]=direction;packet(1,0,0x0FF1,&body)
}

fn animation_textbox(spid:u32,text:&str,anchor:[u32;4],atom:Vec<u8>)->Vec<u8> {
    let mut shape=packet(2,202,0xF00A,&words(&[spid,0xA00]));
    shape.extend(packet(0,0,0xF010,&words(&anchor)));
    let container=packet(15,0,0x1014,&atom);shape.extend(packet(15,0,0xF011,&container));
    let mut text_records=packet(0,0,0x0F9F,&words(&[6]));text_records.extend(packet(0,0,0x0FA0,&text.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()));
    shape.extend(packet(15,0,0xF00D,&text_records));packet(15,0,0xF004,&shape)
}

fn animation_fixture()->Fixture {fixture_layout_inner(false,false,false,false,true)}

fn fixture_layout(inline:bool,old_notes:bool,tables:bool,merged:bool)->Fixture {
    fixture_layout_inner(inline,old_notes,tables,merged,false)
}

fn fixture_layout_inner(inline:bool,old_notes:bool,tables:bool,merged:bool,animations:bool)->Fixture {
    let seed=pureoffice_opc::cfb_read::Cfb::open(include_bytes!("../assets/empty.ppt")).unwrap();let original=seed.stream("PowerPoint Document").unwrap();let top=children(&original);
    let master=top.iter().find(|r|r.1==0x03F8).unwrap();let document=top.iter().find(|r|r.1==0x03E8).unwrap();
    let mut pixmap=tiny_skia::Pixmap::new(64,64).unwrap();pixmap.fill(tiny_skia::Color::from_rgba8(35,180,90,255));
    for pixel in pixmap.data_mut().as_chunks_mut::<4>().0.iter_mut().take(1024) {pixel.copy_from_slice(&[210,50,40,255]);}
    let png=pixmap.encode_png().unwrap();let jpeg=include_bytes!("../../../assets/covers/geometry-1.jpg").to_vec();
    let first=bitmap(0xF01E,0x6E0,&png);let second=bitmap(0xF01D,0x46A,&jpeg);let mut pictures=first.clone();pictures.extend_from_slice(&second);
    let mut store=bse(6,0,&first,inline);store.extend_from_slice(&bse(5,first.len() as u32,&second,false));
    let old_group=children(&document.2).into_iter().find(|r|r.1==0x040B).unwrap();let dgg=children(&old_group.2).into_iter().find(|r|r.1==0xF000).unwrap();let mut dgg_body=vec![];
    for (vi,ty,body) in children(&dgg.2) {if ty==0xF001 {continue;}
    if ty==0xF006 {
        let get=|at|u32::from_le_bytes(body[at..at+4].try_into().unwrap());let mut fdgg=words(&[6144,if tables {6} else {get(4)+4},if tables {descendants(&master.2,0xF00A,0).len() as u32+if merged {90} else {100}} else {get(8)+10},get(12)+4]);fdgg.extend_from_slice(if tables {&body[16..24]} else {&body[16..]});for id in 2..=5 {fdgg.extend_from_slice(&words(&[id,if id<=3 {if tables {if merged {42}else{47}} else {2}} else {3}]));}dgg_body.extend_from_slice(&packet(vi&15,vi>>4,ty,&fdgg));
    } else {dgg_body.extend_from_slice(&packet(vi&15,vi>>4,ty,&body));}}
    if !tables {dgg_body.extend_from_slice(&packet(15,2,0xF001,&store));} else {pictures.clear();}
    let mut doc_body=vec![];
    for (vi,ty,mut body) in children(&document.2) {
        if ty==0x03EA||ty==0x0FF0&&matches!(vi>>4,0|2|6) {continue;}
        if ty==0x040B {doc_body.extend_from_slice(&packet(15,0,ty,&packet(15,0,0xF000,&dgg_body)));continue;}
        if ty==0x03E9 {body[24..28].copy_from_slice(&0u32.to_le_bytes());}
        doc_body.extend_from_slice(&packet(vi&15,vi>>4,ty,&body));
    }
    let mut slides=list_entry(21,401);slides.extend_from_slice(&list_entry(19,901));if animations {slides.extend_from_slice(&list_entry(23,1001));}doc_body.extend_from_slice(&packet(15,0,0x0FF0,&slides));
    if !animations&&old_notes {
        let mut list=vec![];for note in ["第一张备注：绿色与红色","第二张备注：几何图片"] {list.extend_from_slice(&packet(0,6,0x0F9F,&words(&[6])));list.extend_from_slice(&packet(0,0,0x0FA0,&note.encode_utf16().flat_map(|c|c.to_le_bytes()).collect::<Vec<_>>()));}doc_body.extend_from_slice(&packet(15,6,0x0FF0,&list));
    } else if !animations {let mut list=list_entry(55,7002);list.extend_from_slice(&list_entry(81,7001));doc_body.extend_from_slice(&packet(15,2,0x0FF0,&list));}
    doc_body.extend_from_slice(&packet(0,0,0x03EA,&[]));
    let master_body=if tables {normalize_fixture_drawings(&master.2)} else {master.2.clone()};let mut objects=vec![(1,packet(15,0,0x03E8,&doc_body)),(2,packet(master.0&15,master.0>>4,master.1,&master_body))];
    for i in 0..(if animations {3}else{2}) {
        let slide_id=match i {0=>401,1=>901,_=>1001};let note_id=if i==0 {7001} else {7002};
        let mut atom=words(&[16,0,0,0x80000000,if old_notes||animations {0} else {note_id}]);atom.extend_from_slice(&[7,0,0,0]);
        let shapes=if animations {let (text,order,flags,build,effect,direction,rect)=match i {0=>("Wipe target",0,0x4000,1,10,0,[576,576,2880,1152]),1=>("Fly target",0,0x4000,1,12,0,[2880,576,5184,1152]),_=>("Automatic target",0,0x4004,1,6,0,[576,1728,2880,2304])};vec![animation_textbox((i+2)*1024+1,text,rect,animation_atom(order,flags,build,effect,direction))]}else{vec![if tables {if merged {merged_group((i+2)*1024+1,i==1)}else{table_group((i+2)*1024+1,i==0)}} else {picture((i+2)*1024+1,i+1)}]};
        let mut slide=packet(2,0,0x03EF,&atom);slide.extend_from_slice(&drawing(i+2,&shapes));let persist=match i {0=>21,1=>19,_=>23};objects.push((persist,packet(15,0,0x03EE,&slide)));
        if !old_notes&&!animations {let mut note=packet(0,0,0x03F1,&words(&[slide_id,0]));note.extend_from_slice(&drawing(i+4,&[textbox((i+4)*1024+1,12,if i==0 {"第一张备注：绿色与红色"} else {"第二张备注：几何图片"}),textbox((i+4)*1024+2,9,"NOT THE NOTES BODY")]));objects.push((if i==0 {81} else {55},packet(15,0,0x03F0,&note)));}
    }
    objects.reverse();let mut doc=vec![];let mut offsets=vec![];
    for (id,object) in objects {offsets.push((id,doc.len() as u32));doc.extend_from_slice(&object);}
    let directory=doc.len();let mut entries=vec![];for (id,offset) in offsets {entries.extend_from_slice(&words(&[id|(1<<20),offset]));}doc.extend_from_slice(&packet(0,0,0x1772,&entries));
    let edit=doc.len();let mut ue=words(&[901,0x03000000,0,directory as u32,1,82]);ue.extend_from_slice(&[1,0,0,0]);doc.extend_from_slice(&packet(0,0,0x0FF5,&ue));
    let mut current=seed.stream("Current User").unwrap();current[16..20].copy_from_slice(&(edit as u32).to_le_bytes());let bytes=compound(&doc,&current,&pictures);Fixture {bytes,png,jpeg,doc,current,pictures,edit,directory}
}

#[test]
fn legacy_ppt_animation_subset_roundtrips_and_keeps_unknown_slide_readonly() {
    let mut p=import(&animation_fixture().bytes).unwrap();assert_eq!(p.slides.len(),3);
    assert_eq!(p.slides[0].shapes[0].text.as_ref().unwrap().plain(),"Wipe target");
    assert_eq!(p.slides[0].animations.effects.len(),1);
    assert_eq!((p.slides[0].animations.effects[0].effect,p.slides[0].animations.effects[0].direction,p.slides[0].animations.effects[0].duration_ms,p.slides[0].animations.effects[0].delay_ms),(Effect::Wipe,Direction::Right,500,0));
    assert_eq!((p.slides[1].animations.effects[0].effect,p.slides[1].animations.effects[0].direction,p.slides[1].animations.effects[0].duration_ms),(Effect::Fly,Direction::Left,500));
    assert!(p.slides[0].animations.editable()&&p.slides[1].animations.editable());
    assert!(!p.slides[2].animations.editable());assert!(p.slides[2].animations.effects.is_empty());assert!(p.slides[2].src.contains("urn:pureoffice:legacy-animation-warnings"));
    let duplicate=p.duplicate_slide(2);let bytes=p.save_as(pureoffice_opc::FileKind::Pptx).unwrap();let q=Presentation::open(&bytes).unwrap();
    assert_eq!(q.slides.len(),duplicate+1);assert_eq!(q.slides[0].animations.effects,p.slides[0].animations.effects);assert_eq!(q.slides[1].animations.effects,p.slides[1].animations.effects);
    for ix in [2,duplicate] {assert!(!q.slides[ix].animations.editable());assert!(q.slides[ix].animations.effects.is_empty());}
}

#[test]
#[ignore]
fn write_native_legacy_animation_fixture() {
    let dir=std::path::PathBuf::from(std::env::var("PURE_OFFICE_LEGACY_ANIMATION_FIXTURE_DIR").expect("fixture directory"));assert!(dir.is_dir());
    let fixture=animation_fixture();let imported=import(&fixture.bytes).unwrap();assert_eq!(imported.slides.len(),3);
    assert!(imported.slides[0].animations.editable()&&imported.slides[1].animations.editable());assert!(!imported.slides[2].animations.editable());
    let path=dir.join("legacy-animation.ppt");std::fs::write(&path,fixture.bytes).unwrap();println!("WROTE {}",path.display());
}

fn assert_import(p:&Presentation,f:&Fixture) {
    assert_eq!(p.slides.len(),2);
    for (i,expected) in [&f.png,&f.jpeg].into_iter().enumerate() {
        let s=p.slides[i].shapes.iter().find(|s|s.kind==Kind::Picture).unwrap();assert_eq!(p.media(s.image.as_deref().unwrap()).unwrap(),expected);
        assert_eq!(s.picture_crop(),Some([0.125,0.,0.,0.]));assert_eq!((s.x,s.y,s.w,s.h),(914400,685800,3657600,2743200));
        assert!(p.pkg.rels(&p.slides[i].part).iter().any(|r|r.short_kind()=="image"&&Some(&r.target)==s.image.as_ref()));
    }
    assert_eq!(p.slides[0].notes,"第一张备注：绿色与红色");assert_eq!(p.slides[1].notes,"第二张备注：几何图片");
}

fn assert_table(p:&Presentation) {
    for (i,slide) in p.slides.iter().enumerate() {let s=slide.shapes.iter().find(|s|s.kind==Kind::Table).unwrap();assert_eq!((s.x,s.y,s.w,s.h),(914400,685800,4572000,3429000));assert_eq!(s.table_rows,vec![685800,1371600,1371600]);assert_eq!(s.table_cols,vec![1371600,1828800,1371600]);assert_eq!(s.table.len(),3);assert!(s.table.iter().all(|r|r.len()==3));
        for (r,row) in s.table.iter().enumerate() {for (c,cell) in row.iter().enumerate() {assert_eq!(cell.plain(),format!("R{}C{}",r+1,c+1));let st=s.cell_style(r,c);assert_eq!(st.fill,Some(if i==0&&r==0 {0x145AB4} else {0xFFFFFF}));assert_eq!(st.borders,[Some(crate::tables::Border {color:0x404040,width:1.5});4]);let run=&cell.paras[0].runs[0];assert_eq!(run.bold,i==0&&r==0);assert_eq!(run.italic,i==0&&r==1);assert_eq!(run.size,Some(if r==0 {20.} else {16.}));assert_eq!(run.color,Some(if i==0&&r==0 {0xFFFFFF} else {0}));assert_eq!(cell.paras[0].align,Align::Center);}}
        assert!(s.table_losses.is_empty());
    }assert!(!p.compatibility_report(pureoffice_opc::FileKind::Ppt).has("slides.tables"));
}

#[test]
fn ppt_tables_independent_fixture_and_both_format_roundtrips() {
    let f=fixture_kind(false,false,true);let mut p=import(&f.bytes).unwrap();assert_table(&p);assert_export_structure(&f.bytes);
    let ppt=export(&p);assert_export_structure(&ppt);assert_table(&import(&ppt).unwrap());
    let pptx=p.save_as(pureoffice_opc::FileKind::Pptx).unwrap();let mut q=Presentation::open(&pptx).unwrap();assert_table(&q);let again=q.save_as(pureoffice_opc::FileKind::Ppt).unwrap();assert_export_structure(&again);assert_table(&import(&again).unwrap());
    let doc=pureoffice_opc::cfb_read::Cfb::open(&ppt).unwrap().stream("PowerPoint Document").unwrap();let props=descendants(&doc,0xF122,0);assert_eq!(props.len(),2);for (vi,p) in props {assert_eq!(vi>>4,2);assert_eq!(le32(&p,2),1);assert_eq!(u16::from_le_bytes(p[6..8].try_into().unwrap()),0x83A0);assert_eq!(&p[12..18],&[3,0,3,0,4,0]);assert_eq!(le32(&p,18),432);}
    for (_,shape) in descendants(&doc,0xF004,0) {let fields=children(&shape);if let Some(anchor)=fields.iter().find(|r|r.1==0xF00F) {assert_eq!(anchor.2.len(),16);}}
}

#[test]
fn ppt_tables_bounds_merges_and_unmarked_groups_are_not_silently_promoted() {
    let f=fixture_kind(false,false,true);
    let mutate=|needle:&[u8],replacement:&[u8]| {let mut doc=f.doc.clone();let at=doc.windows(needle.len()).position(|w|w==needle).unwrap();doc[at..at+needle.len()].copy_from_slice(replacement);compound(&doc,&f.current,&f.pictures)};
    let signature=[0x9F,0x03,1,0,0,0,0xA0,0x83,18,0,0,0,3,0,3,0,4,0];let mut invalid=signature;invalid[12..14].copy_from_slice(&257u16.to_le_bytes());let q=import(&mutate(&signature,&invalid)).unwrap();assert!(q.slides.iter().any(|s|s.shapes.iter().any(|s|s.kind==Kind::Group&&!s.table_losses.is_empty())));assert!(q.compatibility_report(pureoffice_opc::FileKind::Ppt).has("slides.tables"));
    let mut unmarked=signature;unmarked[2]=0;let q=import(&mutate(&signature,&unmarked)).unwrap();assert!(q.slides.iter().any(|s|s.shapes.iter().any(|s|s.kind==Kind::Group&&s.table_losses.is_empty())));
    let mut s=Shape::new(1,"Merge","rect",(0,0,100,100));s.kind=Kind::Table;let markup="<a:tbl><a:tblPr/><a:tblGrid><a:gridCol w=\"100\"/></a:tblGrid><a:tr h=\"100\"><a:tc gridSpan=\"2\"><a:txBody><a:bodyPr/><a:p/></a:txBody><a:tcPr/></a:tc></a:tr></a:tbl>";let mut p=Presentation::new();p.slides[0].shapes.clear();s.raw=format!("<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"1\" name=\"Merge\"/></p:nvGraphicFramePr><p:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"100\" cy=\"100\"/></p:xfrm><a:graphic><a:graphicData>{markup}</a:graphicData></a:graphic></p:graphicFrame>");s.dirty=false;p.slides[0].shapes.push(s);p.slides[0].dirty=true;let q=Presentation::open(&p.save().unwrap()).unwrap();assert!(q.compatibility_report(pureoffice_opc::FileKind::Ppt).issues.iter().any(|i|i.code=="slides.tables"&&i.en.contains("Merged")));
}

#[test]
fn ppt_table_edits_preserve_styles_dimensions_and_pptx_raw_table_text() {
    let mut p=import(&fixture_kind(false,false,true).bytes).unwrap();let before=p.clone();let s=&mut p.slides[0].shapes[0];let old=s.table[0][0].clone();assert!(s.table_axis(true,true,1));assert!(s.table_axis(false,true,1));assert_eq!(s.table.len(),4);assert_eq!(s.table[0].len(),4);assert_eq!(s.table_heights().iter().sum::<i64>(),s.h);assert_eq!(s.table_widths().iter().sum::<i64>(),s.w);assert!(s.table_axis(true,false,1));assert!(s.table_axis(false,false,1));assert_eq!(s.table[0][0],old);assert!(s.set_cell_fill(1,1,Some(0x00FF00)));let snapshot=s.table.clone();assert!(!s.table_axis(false,false,99));assert!(!s.set_cell_fill(99,99,None));assert_eq!(s.table,snapshot);
    s.table[0][0].paras[0].runs[0].text="Edited".into();p.slides[0].dirty=true;let bytes=p.save().unwrap();let mut q=Presentation::open(&bytes).unwrap();assert_eq!(q.slides[0].shapes[0].table[0][0].plain(),"Edited");let s=&mut q.slides[0].shapes[0];s.table[0][0].paras[0].runs[0].text="Edited again".into();s.dirty=true;q.slides[0].dirty=true;let reopened=Presentation::open(&q.save().unwrap()).unwrap();assert_eq!(reopened.slides[0].shapes[0].table[0][0].plain(),"Edited again");assert_eq!(reopened.slides[0].shapes[0].cell_style(1,1).fill,Some(0x00FF00));assert_eq!(before.slides[0].shapes[0].table[0][0].plain(),"R1C1");let mut redo=reopened.clone();let undo=before;assert_eq!(undo.slides[0].shapes[0].cell_style(1,1).fill,Some(0xFFFFFF));assert_eq!(import(&redo.save_as(pureoffice_opc::FileKind::Ppt).unwrap()).unwrap().slides[0].shapes[0].table[0][0].plain(),"Edited again");
}

#[test]
#[ignore]
fn write_native_ppt_table_fixture() {
    let path=std::env::var("PURE_OFFICE_PPT_TABLE_FIXTURE").expect("explicit output path required");let f=fixture_kind(false,false,true);assert_table(&import(&f.bytes).unwrap());assert_export_structure(&f.bytes);std::fs::write(path,f.bytes).unwrap();
}

fn assert_merged(p:&Presentation) {
    let s=&p.slides[0].shapes[0];assert_eq!(s.kind,Kind::Table);assert_eq!((s.table.len(),s.table[0].len()),(4,4));assert_eq!(s.table_spans().unwrap().len(),8);assert_eq!((s.cell_style(0,0).row_span,s.cell_style(0,0).grid_span),(1,4));assert_eq!((s.cell_style(1,0).row_span,s.cell_style(1,0).grid_span),(3,1));assert_eq!((s.cell_style(1,1).row_span,s.cell_style(1,1).grid_span),(2,2));assert_eq!(s.cell_anchor(2,2),Some((1,1)));assert_eq!(s.table[0][0].plain(),"HEADER");assert_eq!(s.table[1][0].plain(),"VERTICAL");assert_eq!(s.table[1][1].plain(),"BLOCK 2x2");assert!(s.table_losses.is_empty());assert_eq!(s.cell_style(0,0).fill,Some(0x145AB4));assert_eq!(s.cell_style(1,1).fill,Some(0xFFE0A0));assert_eq!(p.slides[1].shapes[0].kind,Kind::Group);assert!(!p.slides[1].shapes[0].table_losses.is_empty());
}

fn fixture_scene(p:&Presentation,ix:usize)->Vec<String> {
    fn text(t:&TextBody)->String {format!("{:?} {:?}",t.anchor,t.paras.iter().filter(|p|!p.text().is_empty()).map(|p|(p.align,p.level,p.bullet,p.def_size,p.runs.iter().map(|r|(&r.text,r.size.unwrap_or(p.def_size)*t.scale.max(0.3),r.bold,r.italic,r.underline,r.color.unwrap_or(t.color),&r.font)).collect::<Vec<_>>())).collect::<Vec<_>>())}
    fn shape(p:&Presentation,s:&Shape,out:&mut Vec<String>) {
        out.push(format!("{:?} {:?} {} {:?} {:?} {:?} {:?}",s.kind,(s.x,s.y,s.w,s.h),s.geom,s.fill,s.line,(s.rot,s.flip_h,s.flip_v),s.text.as_ref().map(text)));
        if s.kind==Kind::Picture {out.push(format!("{:?} {:?}",s.picture_crop(),md4::Md4::digest(p.media(s.image.as_deref().unwrap()).unwrap())));}
        for (r,row) in s.table.iter().enumerate() {for (c,body) in row.iter().enumerate() {if let Some(rect)=s.cell_rect(r,c) {out.push(format!("{rect:?} {:?} {}",s.cell_style(r,c),text(body)));}}}for child in &s.children {shape(p,child,out);}
    }
    let mut out=vec![format!("background {:X}",p.background(ix))];for s in p.background_picture(ix).into_iter().chain(p.effective_shapes(ix)) {shape(p,&s,&mut out);}out
}

fn declined_group_records(bytes:&[u8])->Vec<String> {
    let doc=pureoffice_opc::cfb_read::Cfb::open(bytes).unwrap().stream("PowerPoint Document").unwrap();let mut found=vec![];
    for (_,group) in descendants(&doc,0xF003,0) {let mut entries=vec![];
        for (_,_,body) in children(&group).into_iter().filter(|r|r.1==0xF004) {let fields=children(&body);let Some(anchor)=fields.iter().find(|r|r.1==0xF00F&&r.2.len()==16) else {continue;};let a=std::array::from_fn::<_,4,_>(|i|le32(&anchor.2,i*4) as i32);let kind=fields.iter().find(|r|r.1==0xF00A).unwrap().0>>4;let label=fields.iter().find(|r|r.1==0xF00D).map(|r|children(&r.2).iter().filter(|r|r.1==0x0FA0).map(|r|String::from_utf16_lossy(&r.2.as_chunks::<2>().0.iter().map(|c|u16::from_le_bytes(*c)).collect::<Vec<_>>())).collect::<String>());
            let props=fields.iter().find(|r|r.1==0xF00B);let prop=|key|props.and_then(|r|(0..usize::from(r.0>>4)).find_map(|i|((u16::from_le_bytes(r.2[i*6..i*6+2].try_into().unwrap())&0x3FFF)==key).then(||le32(&r.2,i*6+2))));entries.push((kind,a,label,prop(0x0181),prop(0x01C0),prop(0x01CB)));
        }
        let cells:Vec<_>=entries.iter().filter(|e|e.2.is_some()).collect();let overlaps=cells.iter().enumerate().any(|(i,a)|cells.iter().skip(i+1).any(|b|a.1[0]<b.1[2]&&b.1[0]<a.1[2]&&a.1[1]<b.1[3]&&b.1[1]<a.1[3]));if !overlaps {continue;}let x=entries.iter().map(|e|e.1[0]).min().unwrap();let y=entries.iter().map(|e|e.1[1]).min().unwrap();assert!(found.is_empty());found=entries.into_iter().map(|(kind,a,label,fill,line,width)|format!("{kind} {:?} {label:?} {fill:?} {line:?} {width:?}",(a[0]-x,a[1]-y,a[2]-a[0],a[3]-a[1]))).collect();
    }assert_eq!(found.len(),40);found
}

#[test]
fn declined_table_all_children_survive_ppt_and_pptx_without_edits() {
    let f=fixture_layout(false,false,true,true);let source=declined_group_records(&f.bytes);let mut p=import(&f.bytes).unwrap();let group=&p.slides[1].shapes[0];assert_eq!(group.children.len(),40);assert_eq!(group.children.iter().filter_map(|s|s.text.as_ref()).map(TextBody::plain).collect::<Vec<_>>(),["HEADER","VERTICAL","BLOCK 2x2","R2C4","R3C4","R4C2","R4C3","R4C4"]);let expected=(0..p.slides.len()).map(|i|fixture_scene(&p,i)).collect::<Vec<_>>();
    for format in [pureoffice_opc::FileKind::Ppt,pureoffice_opc::FileKind::Pptx] {let bytes=p.save_as(format).unwrap();let q=if format==pureoffice_opc::FileKind::Ppt {assert_export_structure(&bytes);assert_eq!(declined_group_records(&bytes),source);import(&bytes).unwrap()}else{Presentation::open(&bytes).unwrap()};for (i,scene) in expected.iter().enumerate() {assert_eq!(fixture_scene(&q,i),*scene,"format {format:?}, slide {}",i+1);}assert_eq!(q.slides[1].shapes[0].children.len(),40);assert!(!q.slides[1].shapes[0].table_losses.is_empty());}
    let cell=p.slides[1].shapes[0].children.iter_mut().find(|s|s.text.as_ref().is_some_and(|t|t.plain()=="R2C4")).unwrap();cell.text.as_mut().unwrap().paras[0].runs.clear();cell.dirty=true;p.slides[1].dirty=true;let expected=fixture_scene(&p,1);for format in [pureoffice_opc::FileKind::Ppt,pureoffice_opc::FileKind::Pptx] {let bytes=p.save_as(format).unwrap();let q=if format==pureoffice_opc::FileKind::Ppt {import(&bytes).unwrap()}else{Presentation::open(&bytes).unwrap()};assert_eq!(fixture_scene(&q,1),expected);}
}

#[test]
#[ignore]
fn native_fixture_all_slides_pptx_scene_audit() {
    let dir=std::env::var("PURE_OFFICE_PPT_FIXTURE_DIR").expect("explicit fixture directory required");let mut count=0;
    for file in ["pictures-notes.ppt","tables.ppt","masters.ppt","tables-merged.ppt"] {let bytes=std::fs::read(std::path::Path::new(&dir).join(file)).unwrap();let mut p=import(&bytes).unwrap();let expected=(0..p.slides.len()).map(|i|fixture_scene(&p,i)).collect::<Vec<_>>();let q=Presentation::open(&p.save_as(pureoffice_opc::FileKind::Pptx).unwrap()).unwrap();assert_eq!(q.slides.len(),expected.len());for (i,e) in expected.iter().enumerate() {assert_eq!(fixture_scene(&q,i),*e,"{file}, slide {}",i+1);}println!("{file}: {} slides, complete child scenes preserved",expected.len());count+=expected.len();}
    let edited=std::env::var("PURE_OFFICE_EDITED_PPT").expect("explicit read-only supplied PPT required");let edited=std::fs::read(edited).unwrap();let fixture=std::fs::read(std::path::Path::new(&dir).join("tables-merged.ppt")).unwrap();assert_eq!(declined_group_records(&edited),declined_group_records(&fixture));let p=import(&edited).unwrap();let source=import(&fixture).unwrap();assert_eq!(fixture_scene(&p,1),fixture_scene(&source,1));println!("supplied edited.ppt: all 40 non-grid child records and effective fields preserved");println!("PPTX_AUDIT_SLIDES={count}");
}

#[test]
fn pptx_paragraph_defaults_keep_explicit_smaller_runs_inherited_runs_and_empty_paragraphs() {
    let mut p=Presentation::new();let body=TextBody {scale:1.,paras:vec![Para {def_size:26.,runs:vec![Run {text:"Small".into(),size:Some(14.),..Default::default()}],..Default::default()},Para {def_size:31.,runs:vec![Run {text:"Inherited".into(),..Default::default()}],..Default::default()},Para {def_size:17.,..Default::default()}],..Default::default()};let mut s=Shape::new(71,"Defaults","rect",(0,0,3000000,2000000));s.text=Some(body.clone());p.slides[0].shapes=vec![s];p.slides[0].dirty=true;let q=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(q.slides[0].shapes[0].text.as_ref(),Some(&body));
    let part=q.slides[0].part.clone();let xml=q.pkg.text(&part).unwrap();let default="<a:defRPr sz=\"2600\"/>";assert!(xml.contains(default));let mut baseline=q.pkg.clone();baseline.put(&part,xml.replace(default,""),None);let fallback=Presentation::open(&baseline.write()).unwrap().slides[0].shapes[0].text.as_ref().unwrap().paras[0].def_size;
    for invalid in ["invalid","0","-100"] {let mut pkg=q.pkg.clone();pkg.put(&part,xml.replace(default,&format!("<a:defRPr sz=\"{invalid}\"/>")),None);let p=Presentation::open(&pkg.write()).unwrap();assert_eq!(p.slides[0].shapes[0].text.as_ref().unwrap().paras[0].def_size,fallback);}
}

#[test]
fn ppt_merged_grid_independent_fixture_all_format_roundtrips_and_hidden_tracks() {
    let f=fixture_layout(false,false,true,true);assert_export_structure(&f.bytes);let mut p=import(&f.bytes).unwrap();assert_merged(&p);
    let report=p.compatibility_report(pureoffice_opc::FileKind::Ppt);assert!(!report.blocked());assert!(!report.issues.iter().any(|i|i.code=="slides.tables"&&i.en.contains("Slide 1 ")));assert!(report.issues.iter().any(|i|i.code=="slides.tables"&&i.en.contains("non-grid")));
    let source=p.slides[0].shapes[0].clone();let bytes=p.save_as(pureoffice_opc::FileKind::Ppt).unwrap();assert_export_structure(&bytes);let mut q=import(&bytes).unwrap();assert_merged(&q);for &(r,c,_,_) in &source.table_spans().unwrap() {let a=source.cell_rect(r,c).unwrap();let b=q.slides[0].shapes[0].cell_rect(r,c).unwrap();for (a,b) in [a.0,a.1,a.2,a.3].into_iter().zip([b.0,b.1,b.2,b.3]) {assert!((a-b).abs()<4000);}assert_eq!(source.table[r][c].plain(),q.slides[0].shapes[0].table[r][c].plain());assert_eq!(source.cell_style(r,c).borders,q.slides[0].shapes[0].cell_style(r,c).borders);}
    let x=p.save_as(pureoffice_opc::FileKind::Pptx).unwrap();let mut x=Presentation::open(&x).unwrap();assert_merged(&x);let raw=x.pkg.text(&x.slides[0].part).unwrap();assert!(raw.contains("gridSpan=\"4\"")&&raw.contains("rowSpan=\"3\"")&&raw.contains("hMerge=\"1\"")&&raw.contains("vMerge=\"1\""));let back=x.save_as(pureoffice_opc::FileKind::Ppt).unwrap();assert_export_structure(&back);assert_merged(&import(&back).unwrap());
    assert!(q.slides[0].shapes[0].table_merge([0,0,3,3]));let all=q.save_as(pureoffice_opc::FileKind::Ppt).unwrap();assert_export_structure(&all);let all=import(&all).unwrap();let s=&all.slides[0].shapes[0];assert_eq!((s.table.len(),s.table[0].len()),(4,4));assert_eq!(s.table_spans().unwrap(),vec![(0,0,4,4)]);assert!(s.table[0][0].plain().contains("BLOCK 2x2"));
}

#[test]
#[ignore]
fn write_native_ppt_merged_table_fixture() {
    let path=std::env::var("PURE_OFFICE_PPT_MERGED_FIXTURE").expect("explicit output path required");let f=fixture_layout(false,false,true,true);assert_merged(&import(&f.bytes).unwrap());assert_export_structure(&f.bytes);std::fs::write(path,f.bytes).unwrap();
}

#[test]
fn ppt_table_grid_geometry_uses_stored_tracks_and_keeps_multiple_runs() {
    let mut p=import(&fixture_kind(false,false,true).bytes).unwrap();let s=&mut p.slides[0].shapes[0];assert_eq!(s.cell_at(s.x+1371601,s.y+685801),Some((1,1)));assert_eq!(s.cell_at(s.x-1,s.y),None);assert_eq!(s.cell_at(s.x+s.w,s.y+s.h),Some((2,2)));assert_eq!(s.cell_rect(1,1),Some((2286000,1371600,1828800,1371600)));
    s.table[0][0].paras[0].runs.push(Run {text:" red".into(),italic:true,size:Some(18.),color:Some(0xFF0000),..Default::default()});s.dirty=true;p.slides[0].dirty=true;
    let outputs=[export(&p),p.save_as(pureoffice_opc::FileKind::Pptx).unwrap()];for (i,bytes) in outputs.into_iter().enumerate() {let q=if i==0 {import(&bytes).unwrap()} else {Presentation::open(&bytes).unwrap()};let runs=&q.slides[0].shapes[0].table[0][0].paras[0].runs;assert_eq!(runs.len(),2);assert!(runs[0].bold);assert!(runs[1].italic);assert_eq!(runs[1].text," red");assert_eq!(runs[1].color,Some(0xFF0000));}
    let mut empty=Shape::new(1,"Empty","rect",(0,0,10,10));empty.kind=Kind::Table;assert!(empty.cell_at(0,0).is_none());assert!(!empty.table_axis(true,true,0));assert!(!empty.set_cell_fill(0,0,None));
}

#[test]
fn ppt_table_record_budget_blocks_export_without_mutating_model() {
    let mut p=Presentation::new();let mut s=Shape::new(1,"Large","rect",(0,0,4572000,3429000));s.kind=Kind::Table;s.table=vec![vec![TextBody {scale:1.,..Default::default()};80];80];p.slides[0].shapes=vec![s];let before=p.pkg.write();let report=p.compatibility_report(pureoffice_opc::FileKind::Ppt);assert!(report.blocked());assert!(report.issues.iter().any(|i|i.code=="slides.tables"&&i.en.contains("100000-record")));assert!(p.save_as(pureoffice_opc::FileKind::Ppt).is_err());assert_eq!(p.pkg.write(),before);assert!(!p.compatibility_report(pureoffice_opc::FileKind::Pptx).blocked());
}

#[test]
fn ppt_merged_table_keeps_drawable_group_and_warns() {
    let group=table_group(2049,true);let mut fields=children(&children(&group)[0].2);let mut merged=vec![];
    for (vi,ty,body) in &mut fields {let records=children(body);let cell=records.iter().find(|r|r.1==0xF00A).is_some_and(|r|r.0>>4==1);let anchor=records.iter().find(|r|r.1==0xF00F);
        if cell&&anchor.is_some_and(|r|le32(&r.2,0)==864&&le32(&r.2,4)==0) {continue;}
        let body=if cell&&anchor.is_some_and(|r|le32(&r.2,0)==0&&le32(&r.2,4)==0) {records.into_iter().flat_map(|(vi,ty,mut b)| {if ty==0xF00F {b[8..12].copy_from_slice(&2016u32.to_le_bytes());}packet(vi&15,vi>>4,ty,&b)}).collect()} else {body.clone()};merged.extend(packet(*vi&15,*vi>>4,*ty,&body));
    }
    let root=packet(15,0,0xF003,&packet(15,0,0xF003,&merged));let rec=record_at(&root,0).unwrap();let shapes=read_level(&root,&rec,&[],&mut 1);assert_eq!(shapes.len(),1);assert_eq!(shapes[0].kind,Kind::Group);assert!(!shapes[0].children.is_empty());assert!(shapes[0].table_losses.iter().any(|s|s.contains("Merged")));let mut p=Presentation::new();p.slides[0].shapes=shapes;assert!(p.compatibility_report(pureoffice_opc::FileKind::Ppt).has("slides.tables"));
}

#[test]
fn ppt_independent_pictures_and_standard_notes_to_pptx() {
    for inline in [false,true] {
        let f=fixture(inline,false);let mut p=import(&f.bytes).unwrap();assert_import(&p,&f);assert!(p.slides.iter().all(|s|s.notes_dirty));
        assert!(!p.compatibility_report(pureoffice_opc::FileKind::Ppt).has("slides.images"));assert!(!p.compatibility_report(pureoffice_opc::FileKind::Ppt).has("slides.notes"));
        let bytes=p.save_as(pureoffice_opc::FileKind::Pptx).unwrap();let q=Presentation::open(&bytes).unwrap();assert_import(&q,&f);assert!(q.compatibility_report(pureoffice_opc::FileKind::Pptx).is_empty());
        for slide in &q.slides {let note=q.pkg.rels(&slide.part).into_iter().find(|r|r.short_kind()=="notesSlide").unwrap();let back=q.pkg.rels(&note.target);assert!(back.iter().any(|r|r.short_kind()=="slide"&&r.target==slide.part));assert!(back.iter().any(|r|r.short_kind()=="notesMaster"));}
        if !inline&&let Some(path)=std::env::var_os("PUREOFFICE_PPT_FIXTURE_DIR") {let path=std::path::PathBuf::from(path);std::fs::write(path.join("pictures-notes.ppt"),&f.bytes).unwrap();std::fs::write(path.join("picture-1.png"),&f.png).unwrap();std::fs::write(path.join("picture-2.jpg"),&f.jpeg).unwrap();}
    }
}

#[test]
fn ppt_standard_notes_export_is_persisted_and_old_notes_still_read() {
    for old in [false,true] {
        let f=fixture(false,old);let mut p=import(&f.bytes).unwrap();assert_import(&p,&f);
        let ppt=export(&p);let q=import(&ppt).unwrap();assert_eq!(q.slides[0].notes,p.slides[0].notes);assert_eq!(q.slides[1].notes,p.slides[1].notes);
        assert!(!p.compatibility_report(pureoffice_opc::FileKind::Ppt).has("slides.images"));assert_import(&q,&f);assert_export_structure(&ppt);
        let c=pureoffice_opc::cfb_read::Cfb::open(&ppt).unwrap();let document=c.stream("PowerPoint Document").unwrap();let top=children(&document);assert_eq!(top.iter().filter(|r|r.1==0x03F0).count(),2);
        let dc=top.iter().find(|r|r.1==0x03E8).unwrap();assert!(children(&dc.2).iter().any(|r|r.1==0x0FF0&&r.0>>4==2));assert!(!children(&dc.2).iter().any(|r|r.1==0x0FF0&&r.0>>4==6));
        let slides=children(&dc.2).into_iter().find(|r|r.1==0x0FF0&&r.0>>4==0).unwrap();let current=c.stream("Current User").unwrap();let (map,_)=persist(&document,u32_at(&current,16) as usize).unwrap();
        for (i,entry) in children(&slides.2).iter().enumerate() {
            let slide=record_at(&document,map[&u32_at(&entry.2,0)]).unwrap();let atom=child(&document,&slide,0x03EF).unwrap();assert_eq!(u32_at(&document,atom.start+16),258+i as u32);
        }
        for (i,note) in top.iter().filter(|r|r.1==0x03F0).enumerate() {let atom=children(&note.2).into_iter().find(|r|r.1==0x03F1).unwrap();assert_eq!(u32::from_le_bytes(atom.2[0..4].try_into().unwrap()),256+i as u32);let headers=descendants(&packet(15,0,0x03F0,&note.2),0x0F9F,0);assert_eq!(headers.len(),1);assert_eq!(le32(&headers[0].1,0),2);}
        let mut q=q;let pp=q.save_as(pureoffice_opc::FileKind::Pptx).unwrap();let q=Presentation::open(&pp).unwrap();assert_eq!(q.slides[0].notes,p.slides[0].notes);assert_eq!(q.slides[1].notes,p.slides[1].notes);
        let pp=p.save_as(pureoffice_opc::FileKind::Pptx).unwrap();assert_import(&Presentation::open(&pp).unwrap(),&f);
    }
}

#[test]
fn ppt_empty_notes_do_not_shift_associations_and_reorder() {
    let f=fixture(false,false);let mut p=import(&f.bytes).unwrap();p.slides[0].notes.clear();p.slides.swap(0,1);
    let mut q=import(&export(&p)).unwrap();assert_eq!(q.slides[0].notes,"第二张备注：几何图片");assert!(q.slides[1].notes.is_empty());
    q.slides.remove(1);let q=import(&export(&q)).unwrap();assert_eq!(q.slides.len(),1);assert_eq!(q.slides[0].notes,"第二张备注：几何图片");
}

#[test]
fn ppt_malformed_bounds_and_import_loss_reporting() {
    let f=fixture(false,false);
    for mode in 0..4 {let mut doc=f.doc.clone();match mode {0=>doc[f.edit+16..f.edit+20].copy_from_slice(&(f.edit as u32).to_le_bytes()),1=>doc[f.directory+8..f.directory+12].copy_from_slice(&1u32.to_le_bytes()),2=>doc[f.directory+4..f.directory+8].copy_from_slice(&u32::MAX.to_le_bytes()),_=>{let nested=(0..66).fold(vec![],|body,_|packet(15,0,0x1234,&body));doc.extend_from_slice(&nested);}}assert!(import(&compound(&doc,&f.current,&f.pictures)).is_err(),"malformed mode {mode}");}
    let mut p=import(&compound(&f.doc,&f.current,&f.pictures[..12])).unwrap();assert!(p.compatibility_report(pureoffice_opc::FileKind::Pptx).has("slides.import"));let bytes=p.save_as(pureoffice_opc::FileKind::Pptx).unwrap();assert!(Presentation::open(&bytes).unwrap().compatibility_report(pureoffice_opc::FileKind::Pptx).has("slides.import"));
    assert!(records(&[0;7],0,7).is_empty());assert!(records(&packet(0,0,1,&[1,2]),0,8).is_empty());
    let emf=bitmap(0xF01A,0,&[0;40]);assert!(media::blip(&emf,0).unwrap_err().contains("EMF"));
    let mut twice=vec![1;32];twice.push(255);twice.extend_from_slice(&f.png);assert_eq!(media::blip(&packet(0,0x6E1,0xF01E,&twice),0).unwrap().0,f.png);
    let mut p=Presentation::new();p.slides[0].notes="Only body text".into();let q=import(&export(&p)).unwrap();assert_eq!(q.slides[0].notes,"Only body text");
}

fn le32(bytes:&[u8],at:usize)->u32 {u32::from_le_bytes(bytes[at..at+4].try_into().unwrap())}

fn strict_children(bytes:&[u8])->Vec<(u16,u16,Vec<u8>)> {
    let entries=children(bytes);assert_eq!(entries.iter().map(|r|r.2.len()+8).sum::<usize>(),bytes.len());entries
}

fn descendants(bytes:&[u8],kind:u16,depth:usize)->Vec<(u16,Vec<u8>)> {
    assert!(depth<=64);let mut out=vec![];
    for (vi,ty,body) in strict_children(bytes) {
        if ty==kind {out.push((vi,body.clone()));}
        if vi&15==15 {out.extend(descendants(&body,kind,depth+1));}
    }out
}

fn assert_export_structure(bytes:&[u8])->Vec<u32> {
    let mut file=cfb::CompoundFile::open(std::io::Cursor::new(bytes.to_vec())).unwrap();let mut doc=vec![];file.open_stream("/PowerPoint Document").unwrap().read_to_end(&mut doc).unwrap();let mut first=true;
    for (vi,ty,body) in children(&doc).into_iter().filter(|r|matches!(r.1,0x03F8|0x03EE)) {let fields=children(&body);let atom=fields.iter().find(|r|r.1==0x03EF).unwrap();let geom=le32(&atom.2,0);if ty==0x03EE&&geom!=2 {continue;}assert_eq!(vi&15,15);assert_eq!(fields[0].1,0x03EF);assert_eq!(atom.2.len(),24);assert_eq!(geom,if ty==0x03F8 {1}else {2});let scheme=fields.iter().find(|r|r.1==0x07F0&&r.0>>4==1).unwrap();assert_eq!(scheme.2.len(),32);assert!(fields.iter().any(|r|r.1==0x040C));let shapes=descendants(&packet(15,0,ty,&body),0x0BC3,0);let ids=shapes.iter().map(|r|r.1[4]).collect::<Vec<_>>();for id in if ty==0x03F8 {vec![1,2,7,8,9]}else {vec![3,4]} {assert_eq!(ids.iter().filter(|i|**i==id).count(),1);}if ty==0x03F8 {for kind in if first {vec![0,1,2]}else {vec![0,1]} {assert!(fields.iter().any(|r|r.1==0x0FA3&&r.0>>4==kind));}first=false;}}
    assert!(!first);
    assert_structure(bytes,true)
}
fn assert_structure(bytes:&[u8],masters:bool)->Vec<u32> {
    let mut file=cfb::CompoundFile::open(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut doc=vec![];file.open_stream("/PowerPoint Document").unwrap().read_to_end(&mut doc).unwrap();
    let mut current=vec![];file.open_stream("/Current User").unwrap().read_to_end(&mut current).unwrap();
    let mut pictures=vec![];if let Ok(mut stream)=file.open_stream("/Pictures") {stream.read_to_end(&mut pictures).unwrap();}
    let top=strict_children(&doc);let mut at=0;let mut offsets=HashMap::new();
    for (vi,ty,body) in &top {offsets.insert(at,(*vi,*ty,body));at+=body.len()+8;}assert_eq!(at,doc.len());
    let edit=offsets.get(&(le32(&current,16) as usize)).unwrap();assert_eq!(edit.1,0x0FF5);assert_eq!(le32(edit.2,8),0);
    let directory=offsets.get(&(le32(edit.2,12) as usize)).unwrap();assert_eq!(directory.1,0x1772);
    let mut persist=HashMap::new();let mut pos=0;
    while pos<directory.2.len() {
        let word=le32(directory.2,pos);let (id,count)=(word&0xFFFFF,word>>20);assert!(id>0&&count>0&&id+count<=0x100000);pos+=4;
        for k in 0..count {let offset=le32(directory.2,pos) as usize;assert!(offsets.contains_key(&offset));assert!(persist.insert(id+k,offset).is_none());pos+=4;}
    }
    assert_eq!(pos,directory.2.len());assert!(le32(edit.2,20)>*persist.keys().max().unwrap());
    let document=offsets.get(persist.get(&le32(edit.2,16)).unwrap()).unwrap();assert_eq!(document.1,0x03E8);
    for (vi,_,list) in strict_children(document.2).into_iter().filter(|r|r.1==0x0FF0) {
        for (_,_,entry) in strict_children(&list).into_iter().filter(|r|r.1==0x03F3) {
            let object=offsets.get(persist.get(&le32(&entry,0)).unwrap()).unwrap();
            if masters&&vi>>4==1 {assert!(matches!(object.1,0x03F8|0x03EE));}else {assert_eq!(object.1,match vi>>4 {0=>0x03EE,1=>0x03F8,2=>0x03F0,_=>panic!("unexpected slide-list instance")});}
        }
    }
    let stores=descendants(document.2,0xF001,0);assert!(stores.len()<=1);let mut references=vec![];let mut delay=0usize;
    for (vi,store) in stores {
        let entries=strict_children(&store);assert_eq!(usize::from(vi>>4),entries.len());
        for (vi,ty,bse) in entries {
            assert_eq!((vi&15,ty,bse.len()),(2,0xF007,36));assert_eq!(bse[0],bse[1]);assert_eq!(u16::from(bse[0]),vi>>4);assert_eq!(&bse[18..20],&255u16.to_le_bytes());assert_eq!(&bse[32..],&[0;4]);
            assert_eq!(le32(&bse,28) as usize,delay);let size=le32(&bse,20) as usize;let end=delay.checked_add(size).unwrap();assert!(end<=pictures.len());
            let blip=strict_children(&pictures[delay..end]);assert_eq!(blip.len(),1);let (vi,ty,data)=&blip[0];
            assert_eq!((*vi,*ty),match bse[0] {6=>(0x6E00,0xF01E),5=>(0x46A0,0xF01D),18=>(0x6E20,0xF01D),_=>panic!("unexpected picture kind")});
            assert!(data.len()>17);assert_eq!(data[16],255);assert_eq!(&bse[2..18],&data[..16]);
            let uid=md4::Md4::digest(&data[17..]);assert_eq!(&bse[2..18],uid.as_slice());
            references.push(le32(&bse,24));assert!(*references.last().unwrap()>0);delay=end;
        }
    }
    assert_eq!(delay,pictures.len());let mut actual=vec![0u32;references.len()];
    for (_,_,slide) in top.iter().filter(|r|r.1==0x03EE||masters&&r.1==0x03F8) {
        for (_,shape) in descendants(slide,0xF004,0) {
            let fields=strict_children(&shape);let fsp=fields.iter().find(|r|r.1==0xF00A).unwrap();assert_eq!(fsp.2.len(),8);
            if fsp.0>>4!=75&&!(masters&&fields.iter().filter(|r|r.1==0xF00B).any(|r|r.2.as_chunks::<6>().0.iter().any(|p|u16::from_le_bytes(p[..2].try_into().unwrap())&0x3FFF==0x186))) {continue;}
            let flags=le32(&fsp.2,4);let anchor=fields.iter().find(|r|matches!(r.1,0xF010|0xF00F)).unwrap();assert_eq!(anchor.2.len(),16);assert_eq!(anchor.1==0xF00F,flags&2!=0);
            let opt=fields.iter().find(|r|r.1==0xF00B).unwrap();assert_eq!(opt.2.len(),usize::from(opt.0>>4)*6);let mut props=HashMap::new();let mut last=0;
            for entry in opt.2.as_chunks::<6>().0 {let opid=u16::from_le_bytes(entry[..2].try_into().unwrap());let property=opid&0x3FFF;assert!(property>=last);last=property;props.insert(property,(opid,le32(entry,2)));}
            let (opid,pib)=props.get(&0x0104).or_else(||masters.then(||props.get(&0x186)).flatten()).unwrap();assert_ne!(opid&0x4000,0);assert!(*pib>0&&*pib as usize<=actual.len());actual[*pib as usize-1]+=1;
            if !masters {for property in 0x0100..=0x0103 {assert!(props.contains_key(&property));}}
        }
    }
    assert_eq!(actual,references);
    let fdgg=descendants(document.2,0xF006,0);assert_eq!(fdgg.len(),1);let f=&fdgg[0].1;let clusters:Vec<(u32,u32)>=f[16..].as_chunks::<8>().0.iter().map(|b|(le32(b,0),le32(b,4))).collect();assert_eq!(clusters.len()+1,le32(f,4) as usize);
    let drawings=descendants(&doc,0xF002,0);let mut all_ids=HashSet::new();let mut count=0;
    for (_,drawing) in &drawings {
        let atoms=descendants(drawing,0xF008,0);assert_eq!(atoms.len(),1);let dgid=atoms[0].0>>4;let atoms_body=&atoms[0].1;
        let shapes=descendants(drawing,0xF00A,0);assert_eq!(le32(atoms_body,0) as usize,shapes.len(),"drawing {dgid}");let mut highest=0;
        for (_,fsp) in &shapes {assert_eq!(fsp.len(),8);let id=le32(fsp,0);assert!(all_ids.insert(id));highest=highest.max(id);let cluster=&clusters[(id as usize>>10)-1];assert_eq!(cluster.0,u32::from(dgid));assert!(id%1024<cluster.1&&cluster.1<=1024);}
        assert_eq!(le32(atoms_body,4),highest);count+=shapes.len();
    }
    assert_eq!(le32(f,8) as usize,count);assert_eq!(le32(f,12) as usize,drawings.len());assert!(le32(f,0)>*all_ids.iter().max().unwrap());references
}

#[test]
fn ppt_picture_export_deduplicates_across_parts_slides_and_groups() {
    let f=fixture(false,false);let mut p=import(&f.bytes).unwrap();let original=p.slides[0].shapes[0].clone();
    let (part,id)=p.add_image(1,f.png.clone(),"png");let mut duplicate=original.clone();duplicate.image=Some(part);duplicate.embed=Some(id);p.slides[1].shapes.push(duplicate);
    let mut group=Shape::new(99,"Picture group","rect",(original.x,original.y,original.w,original.h));group.kind=Kind::Group;group.children.push(original);p.slides[0].shapes.push(group);
    assert!(!p.compatibility_report(pureoffice_opc::FileKind::Ppt).has("slides.images"));
    let bytes=export(&p);assert_eq!(assert_export_structure(&bytes),vec![3,1]);let q=import(&bytes).unwrap();assert_import(&q,&f);
    assert_eq!(q.slides[0].shapes.iter().find(|s|s.kind==Kind::Group).unwrap().children[0].kind,Kind::Picture);
    let again=export(&q);assert_eq!(assert_export_structure(&again),vec![3,1]);assert_import(&import(&again).unwrap(),&f);
}

#[test]
fn pptx_pictures_export_retains_bytes_fixed_crop_and_odd_anchor_units() {
    let f=fixture(false,false);let mut p=import(&f.bytes).unwrap();let mut picture=p.slides[0].shapes[0].clone();picture.x=4762;picture.y=1587;picture.rot=15.;picture.flip_h=true;
    picture.raw=picture.raw.replace("l=\"12500\"","l=\"12497\"").replace("t=\"0\"","t=\"6250\"").replace("r=\"0\"","r=\"3125\"").replace("b=\"0\"","b=\"12500\"");p.slides[0].shapes[0]=picture;
    let pptx=p.save_as(pureoffice_opc::FileKind::Pptx).unwrap();let mut p=Presentation::open(&pptx).unwrap();
    for _ in 0..3 {
        let bytes=p.save_as(pureoffice_opc::FileKind::Ppt).unwrap();assert_export_structure(&bytes);p=import(&bytes).unwrap();let s=&p.slides[0].shapes[0];
        assert_eq!((s.x,s.y,s.w,s.h),(4762,1587,3657600,2743200));assert_eq!(s.rot,15.);assert!(s.flip_h);for (actual,want) in s.picture_crop().unwrap().iter().zip([0.12497,0.0625,0.03125,0.125]) {assert!((actual-want).abs()<0.000001);}assert_eq!(p.media(s.image.as_deref().unwrap()).unwrap(),f.png);
        let c=pureoffice_opc::cfb_read::Cfb::open(&bytes).unwrap();let doc=c.stream("PowerPoint Document").unwrap();let opts=descendants(&doc,0xF00B,0);assert!(opts.iter().any(|(_,b)|b.as_chunks::<6>().0.iter().any(|v|u16::from_le_bytes(v[..2].try_into().unwrap())==0x0102&&le32(v,2)==8190)));
    }
    assert_eq!(p.slides[0].notes,"第一张备注：绿色与红色");assert_eq!(p.slides[1].notes,"第二张备注：几何图片");
}

#[test]
fn ppt_picture_export_reports_actual_unsupported_missing_and_invalid_crop() {
    let f=fixture(false,false);let mut p=Presentation::new();p.slides[0].shapes.clear();
    for (i,ext) in ["gif","bmp","svg","emf"].into_iter().enumerate() {
        let bytes=if i<2 {let mut out=std::io::Cursor::new(vec![]);image::DynamicImage::new_rgb8(2,2).write_to(&mut out,if i==0 {image::ImageFormat::Gif} else {image::ImageFormat::Bmp}).unwrap();out.into_inner()} else {b"unsupported media".to_vec()};
        let (part,id)=p.add_image(0,bytes,ext);let mut s=Shape::new(i as u32+1,"Unsupported","rect",(0,0,914400,914400));s.kind=Kind::Picture;s.image=Some(part);s.embed=Some(id);p.slides[0].shapes.push(s);
    }
    let report=p.compatibility_report(pureoffice_opc::FileKind::Ppt);let issues:Vec<_>=report.issues.iter().filter(|i|i.code=="slides.images").collect();assert_eq!(issues.len(),2);
    for (i,ext) in ["svg","emf"].into_iter().enumerate() {assert!(issues[i].en.contains(ext));assert!(issues[i].en.contains(&format!("picture {}",i+3)));}
    let bytes=export(&p);assert_eq!(assert_export_structure(&bytes),vec![2]);let converted=import(&bytes).unwrap();assert_eq!(converted.slides[0].shapes.len(),2);for s in &converted.slides[0].shapes {let png=converted.media(s.image.as_deref().unwrap()).unwrap();assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));let decoded=image::load_from_memory(png).unwrap().into_rgba8();assert_eq!(decoded.dimensions(),(2,2));assert!(decoded.pixels().all(|p|p.0==[0,0,0,255]));}
    assert!(!p.compatibility_report(pureoffice_opc::FileKind::Pptx).has("slides.images"));
    p.slides[0].shapes.clear();assert!(!p.compatibility_report(pureoffice_opc::FileKind::Ppt).has("slides.images"));
    let (part,id)=p.add_image(0,b"GIF89a".to_vec(),"gif");let mut broken=Shape::new(7,"Broken GIF","rect",(0,0,914400,914400));broken.kind=Kind::Picture;broken.image=Some(part);broken.embed=Some(id);p.slides[0].shapes.push(broken);assert!(p.compatibility_report(pureoffice_opc::FileKind::Ppt).issues.iter().any(|i|i.code=="slides.images"&&i.en.contains("PNG conversion failed")));assert!(assert_export_structure(&export(&p)).is_empty());p.slides[0].shapes.clear();
    for image in [None,Some("ppt/media/missing.png".into())] {let mut s=Shape::new(8,"Missing","rect",(0,0,914400,914400));s.kind=Kind::Picture;s.image=image;p.slides[0].shapes.push(s);}
    assert_eq!(p.compatibility_report(pureoffice_opc::FileKind::Ppt).issues.iter().filter(|i|i.code=="slides.images").count(),2);assert!(assert_export_structure(&export(&p)).is_empty());
    p.slides[0].shapes.clear();let (part,id)=p.add_image(0,f.png,"png");let mut s=Shape::new(9,"Crop","rect",(0,0,914400,914400));s.kind=Kind::Picture;s.image=Some(part);s.embed=Some(id);s.raw="<pic><srcRect l=\"NaN\"/></pic>".into();p.slides[0].shapes.push(s);
    let report=p.compatibility_report(pureoffice_opc::FileKind::Ppt);assert!(report.issues.iter().any(|i|i.code=="slides.images"&&i.en.contains("16.16")));let bytes=export(&p);assert_eq!(assert_export_structure(&bytes),vec![1]);assert_eq!(import(&bytes).unwrap().slides[0].shapes[0].picture_crop(),Some([0.;4]));
}

#[test]
fn ppt_picture_export_md4_vectors_and_multi_cluster_drawing() {
    assert_eq!(md4::Md4::digest(b"abc").as_slice(),&[0xa4,0x48,0x01,0x7a,0xaf,0x21,0xd8,0x52,0x5f,0xc1,0x0a,0xe8,0x7a,0xa6,0x72,0x9d]);
    let f=fixture(false,false);let mut p=import(&f.bytes).unwrap();p.slides.truncate(1);let shape=p.slides[0].shapes[0].clone();p.slides[0].shapes=vec![shape;1030];let bytes=export(&p);assert_eq!(assert_export_structure(&bytes),vec![1030]);assert_eq!(import(&bytes).unwrap().slides[0].shapes.len(),1030);
    let mut cmyk=vec![255,216,255,192,0,20,8,0,1,0,1,4];cmyk.extend_from_slice(&[0;12]);assert_eq!(media::jpeg_kind(&cmyk),Some(18));assert_eq!(media::jpeg_kind(&cmyk[..20]),None);
}
