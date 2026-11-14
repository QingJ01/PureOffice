use super::*;
use md4::{Digest,Md4};
use std::borrow::Cow;

pub(super) type Image=Result<(Vec<u8>,&'static str),String>;

pub(super) fn blip(bytes:&[u8],offset:usize)->Image {
    let r=record_at(bytes,offset).map_err(|_|"图片 BLIP 记录被截断 / Truncated picture BLIP".to_string())?;
    let (ext,instance)=match r.ty {0xF01E=>("png",0x6E0),0xF01D|0xF02A=>("jpg",if r.inst>=0x6E2 {0x6E2} else {0x46A}),0xF01A|0xF01B=>return Err("EMF／WMF 图片暂不支持导入 / EMF/WMF picture import is unsupported".into()),_=>return Err("不支持的图片 BLIP 类型 / Unsupported picture BLIP type".into())};
    if r.inst!=instance&&r.inst!=instance+1 {return Err("不支持的图片 BLIP 变体 / Unsupported picture BLIP variant".into());}
    let skip=if r.inst==instance {17} else {33};
    let data=bytes.get(r.start+skip..r.end).filter(|d|d.len()<=32*1024*1024).ok_or("图片 BLIP 大小无效 / Invalid picture BLIP size")?;
    if (ext=="png"&&(!data.starts_with(b"\x89PNG\r\n\x1a\n")||data.len()<33))||(ext=="jpg"&&(!data.starts_with(&[255,216])||!data.ends_with(&[255,217]))) {return Err("图片数据被截断或签名无效 / Truncated or invalid picture data".into());}
    Ok((data.to_vec(),ext))
}

pub(super) fn read(doc:&[u8],dc:&Rec,pictures:&[u8])->Vec<Image> {
    let mut stores=vec![];
    if let Some(group)=child(doc,dc,0x040B) {find_deep(doc,&group,0xF001,&mut stores);}
    let mut out=vec![];let mut total=0usize;
    for store in stores {
        for entry in records(doc,store.start,store.end) {
            if out.len()>=4096 {return out;}
            if total>=64*1024*1024 {out.push(Err("图片总大小超限 / Picture memory limit".into()));continue;}
            let image=if entry.ty!=0xF007||entry.end-entry.start<36 {Err("图片存储项无效 / Invalid picture store entry".into())} else {
                let offset=u32_at(doc,entry.start+28) as usize;
                let inline=entry.start+36+usize::from(doc[entry.start+33]);
                if inline<entry.end {blip(&doc[..entry.end],inline)} else if inline==entry.end {blip(pictures,offset)} else {Err("图片存储名称被截断 / Truncated picture store name".into())}
            };
            let image=match image {Ok((bytes,ext))=>{total+=bytes.len();if total>64*1024*1024 {Err("图片总大小超限 / Picture memory limit".into())} else {Ok((bytes,ext))}},e=>e};out.push(image);
        }
    }out
}

pub(super) fn attach(p:&mut Presentation,ix:usize,shapes:&mut [Shape],images:&[Image],warnings:&mut Vec<String>) {
    let owner=p.slides[ix].part.clone();attach_to(p,&owner,&format!("幻灯片 {}",ix+1),shapes,images,warnings);
}

pub(super) fn attach_to(p:&mut Presentation,owner:&str,label:&str,shapes:&mut [Shape],images:&[Image],warnings:&mut Vec<String>) {
    for s in shapes {
        if s.kind==Kind::Picture {
            let source=s.image.take().and_then(|v|v.strip_prefix("legacy-ppt:").and_then(|n|n.parse::<usize>().ok()));
            match source.and_then(|v|v.checked_sub(1)).and_then(|i|images.get(i)) {
                Some(Ok((bytes,ext)))=>{
                    let part=p.pkg.free_name("ppt/media","image",ext);p.pkg.default_type(ext,if *ext=="png" {"image/png"} else {"image/jpeg"});p.pkg.put(&part,bytes.clone(),None);let id=crate::inheritance::add_rel(&mut p.pkg,owner,"image",&part);let crop=std::mem::take(&mut s.raw);let crop=if crop.is_empty() {"<a:srcRect l=\"0\" t=\"0\" r=\"0\" b=\"0\"/>".into()}else {crop};
                    s.raw=format!("<p:pic xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><p:nvPicPr><p:cNvPr id=\"{}\" name=\"Picture\"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"{id}\"/>{crop}<a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",s.id,xfrm_xml(s));
                    s.image=Some(part);s.embed=Some(id);
                    if s.picture_crop().is_none() {warnings.push(format!("{label} 图片 {}：裁剪超出可显示范围，源裁剪值仍保留在 PPTX / Crop cannot be displayed; source crop remains in PPTX",s.id));}
                },
                error=>{s.raw.clear();warnings.push(format!("{label} 图片 {}：{}",s.id,match error {Some(Err(e))=>e.as_str(),_=>"图片引用缺失或越界 / Missing or out-of-range picture reference"}));},
            }
        }
        attach_to(p,owner,label,&mut s.children,images,warnings);
    }
}

pub(super) fn warnings(p:&mut Presentation,warnings:&[String]) {
    if warnings.is_empty() {return;}
    let xml=format!("<losses>{}</losses>",warnings.iter().map(|w|format!("<loss>{}</loss>",esc(w))).collect::<String>());
    p.pkg.put("pureoffice/legacy-ppt-losses.xml",xml,Some("application/xml"));
}

struct ExportImage<'a> {bytes:Cow<'a,[u8]>,kind:u8,uid:[u8;16],references:u32}
struct ImageStore<'a> {images:Vec<ExportImage<'a>>,digests:HashMap<[u8;16],Vec<usize>>,total:usize}

enum ConversionError {Unsupported,Invalid}

fn convert_png(bytes:&[u8])->Result<Vec<u8>,ConversionError> {
    let mut reader=image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|_|ConversionError::Invalid)?;
    let mut limits=image::Limits::default();limits.max_image_width=Some(16384);limits.max_image_height=Some(16384);limits.max_alloc=Some(64*1024*1024);reader.limits(limits);
    let decoded=reader.decode().map_err(|e|if matches!(e,image::ImageError::Unsupported(_)) {ConversionError::Unsupported} else {ConversionError::Invalid})?;
    let pixels=u64::from(decoded.width())*u64::from(decoded.height());if pixels>16*1024*1024 {return Err(ConversionError::Invalid);}
    let mut output=std::io::Cursor::new(vec![]);image::DynamicImage::ImageRgba8(decoded.into_rgba8()).write_to(&mut output,image::ImageFormat::Png).map_err(|_|ConversionError::Invalid)?;Ok(output.into_inner())
}

pub(super) fn jpeg_kind(bytes:&[u8])->Option<u8> {
    if !bytes.starts_with(&[255,216]) {return None;}let mut at=2;
    while at<bytes.len() {
        if bytes[at]!=255 {return None;}while bytes.get(at)==Some(&255) {at+=1;}
        let marker=*bytes.get(at)?;at+=1;
        if matches!(marker,0|0xD8|0xD9|0xDA) {return None;}
        if marker==1||(0xD0..=0xD7).contains(&marker) {continue;}
        let length=u16::from_be_bytes(bytes.get(at..at+2)?.try_into().ok()?) as usize;
        if length<2||at.checked_add(length)?>bytes.len() {return None;}
        if matches!(marker,0xC0..=0xC3|0xC5..=0xC7|0xC9..=0xCB|0xCD..=0xCF) {
            if length<8 {return None;}let components=bytes[at+7];if length<8+usize::from(components)*3 {return None;}
            return match components {1|3=>Some(5),4=>Some(18),_=>None};
        }
        at+=length;
    }None
}

pub(super) struct ExportPlan {
    pub store:Vec<u8>,
    pub pictures:Vec<u8>,
    pub losses:Vec<(String,String)>,
    indexes:HashMap<String,u32>,
}

fn picture_anchor(s:&Shape)->Option<[i32;4]> {
    if s.w<=0||s.h<=0 {return None;}
    let mut anchor=[0;4];
    for (i,value) in [s.x,s.y,s.x.checked_add(s.w)?,s.y.checked_add(s.h)?].into_iter().enumerate() {
        let mu=(value as f64/EMU_PER_MU).round();
        if mu<f64::from(i32::MIN)||mu>f64::from(i32::MAX) {return None;}anchor[i]=mu as i32;
    }(anchor[2]>anchor[0]&&anchor[3]>anchor[1]).then_some(anchor)
}

fn picture_crop(s:&Shape)->Option<[i32;4]> {
    let mut crop=[0;4];
    if s.raw.is_empty() {return Some(crop);}
    let root=parse(&s.raw)?;
    if let Some(rect)=root.find("srcRect") {
        for (i,key) in ["t","b","l","r"].into_iter().enumerate() {
            let value=rect.attr(key).unwrap_or("0");
            let fraction=if let Some(percent)=value.strip_suffix('%') {percent.parse::<f64>().ok()?/100.} else {value.parse::<f64>().ok()?/100000.};
            let fixed=(fraction*65536.).round();
            if !fixed.is_finite()||fixed<f64::from(i32::MIN)||fixed>f64::from(i32::MAX) {return None;}crop[i]=fixed as i32;
        }
    }Some(crop)
}

pub(super) fn export_plan(p:&Presentation)->ExportPlan {export_with_masters(p,&master_export::plan(p))}

pub(super) fn export_with_masters(p:&Presentation,masters:&master_export::Plan)->ExportPlan {
    let mut plan=ExportPlan {store:vec![],pictures:vec![],losses:vec![],indexes:HashMap::new()};
    let mut store=ImageStore {images:vec![],digests:HashMap::new(),total:0};
    fn walk<'a>(p:&'a Presentation,shapes:&[Shape],label:(&str,&str),ordinal:&mut usize,plan:&mut ExportPlan,store:&mut ImageStore<'a>) {
        for s in shapes {
            if s.kind==Kind::Group {walk(p,&s.children,label,ordinal,plan,store);continue;}
            if s.kind!=Kind::Picture {continue;}*ordinal+=1;
            let loss=|plan:&mut ExportPlan,zh:&str,en:&str|plan.losses.push((format!("{} 图片 {}（{}，ID {}）：{}",label.0,ordinal,s.name,s.id,zh),format!("{} picture {} ({}, ID {}): {}",label.1,ordinal,s.name,s.id,en)));
            if picture_anchor(s).is_none() {loss(plan,"图片位置或尺寸超出 PPT 锚点范围，未写入该图片。","Position or size exceeds PPT anchor limits; this picture is omitted.");continue;}
            let Some(part)=s.image.as_deref() else {loss(plan,"图片引用缺失，未写入该图片。","Missing image reference; this picture is omitted.");continue;};
            let index=if let Some(index)=plan.indexes.get(part) {*index} else {
                let Some(source)=p.media(part) else {loss(plan,"图片数据缺失，未写入该图片。","Missing image data; this picture is omitted.");continue;};
                if source.len()>32*1024*1024 {loss(plan,"图片超过 32 MiB，未写入该图片。","Image exceeds 32 MiB; this picture is omitted.");continue;}
                let mut bytes=Cow::Borrowed(source);
                let kind=if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {6} else if bytes.starts_with(&[255,216]) {
                    let Some(kind)=jpeg_kind(&bytes) else {loss(plan,"JPEG 帧头无效，未写入该图片。","Invalid JPEG frame header; this picture is omitted.");continue;};kind
                } else {
                    match convert_png(source) {
                        Ok(png)=>{bytes=Cow::Owned(png);6}
                        Err(ConversionError::Unsupported)=>{let ext=part.rsplit('.').next().unwrap_or("unknown");loss(plan,&format!("不支持的媒体类型 {ext}；引擎没有该格式的 PNG 转换解码器，未写入该图片。"),&format!("Unsupported media type {ext}; no PNG conversion decoder is available in the engine, so this picture is omitted."));continue;}
                        Err(ConversionError::Invalid)=>{loss(plan,"图片转换为 PNG 失败（数据无效或超出解码限制），未写入该图片。","PNG conversion failed (invalid data or decoder limits exceeded); this picture is omitted.");continue;}
                    }
                };
                if bytes.len()>32*1024*1024||kind==6&&bytes.len()<33||kind!=6&&!bytes.ends_with(&[255,217]) {loss(plan,"图片数据被截断或超过 32 MiB，未写入该图片。","Truncated image data or image exceeds 32 MiB; this picture is omitted.");continue;}
                let uid:[u8;16]=Md4::digest(bytes.as_ref()).into();
                let existing=store.digests.get(&uid).and_then(|candidates|candidates.iter().copied().find(|i|store.images[*i].bytes.as_ref()==bytes.as_ref()));
                let index=if let Some(index)=existing {index} else {
                    if store.images.len()>=4095||store.total+bytes.len()>64*1024*1024 {loss(plan,"图片存储数量或总大小超限，未写入该图片。","Picture-store count or total size limit exceeded; this picture is omitted.");continue;}
                    let index=store.images.len();store.total+=bytes.len();store.images.push(ExportImage {bytes,kind,uid,references:0});store.digests.entry(uid).or_default().push(index);index
                };
                let index=index as u32+1;plan.indexes.insert(part.into(),index);index
            };
            store.images[index as usize-1].references+=1;
            if picture_crop(s).is_none() {loss(plan,"裁剪无法编码为 16.16 定点数；图片已写入，但裁剪未保留。","Crop cannot be encoded as 16.16 fixed point; picture is written without crop.");}
        }
    }
    for (slide,s) in p.slides.iter().enumerate() {let zh=format!("幻灯片 {}",slide+1);let en=format!("Slide {}",slide+1);walk(p,&s.shapes,(&zh,&en),&mut 0,&mut plan,&mut store);if let Some(bg)=&masters.backgrounds[slide] {walk(p,std::slice::from_ref(bg),(&zh,&en),&mut 0,&mut plan,&mut store);}}
    for m in &masters.parts {let zh=format!("母版 {}",m.id);let en=format!("Master {}",m.id);walk(p,&m.shapes,(&zh,&en),&mut 0,&mut plan,&mut store);if let Some(bg)=&m.background {walk(p,std::slice::from_ref(bg),(&zh,&en),&mut 0,&mut plan,&mut store);}}
    let mut entries=vec![];
    for image in &store.images {
        let offset=plan.pictures.len() as u32;let mut body=image.uid.to_vec();body.push(255);body.extend_from_slice(image.bytes.as_ref());
        let instance=match image.kind {6=>0x6E0,18=>0x6E2,_=>0x46A};
        let blip=rec(0,instance,if image.kind==6 {0xF01E} else {0xF01D},&body);
        let mut bse=vec![image.kind,image.kind];bse.extend_from_slice(&image.uid);bse.extend_from_slice(&255u16.to_le_bytes());
        bse.extend_from_slice(&(blip.len() as u32).to_le_bytes());bse.extend_from_slice(&image.references.to_le_bytes());bse.extend_from_slice(&offset.to_le_bytes());bse.extend_from_slice(&[0;4]);
        rh(&mut entries,2,u16::from(image.kind),0xF007,&bse);plan.pictures.extend_from_slice(&blip);
    }
    if !store.images.is_empty() {plan.store=rec(15,store.images.len() as u16,0xF001,&entries);}plan
}

pub(super) fn picture(s:&Shape,spid:u32,child_shape:bool,plan:&ExportPlan)->Option<Vec<u8>> {
    let index=*plan.indexes.get(s.image.as_deref()?)?;let anchor=picture_anchor(s)?;
    let flags:u32=0xA00|if child_shape {2} else {0}|if s.flip_h {0x40} else {0}|if s.flip_v {0x80} else {0};
    let mut fsp=spid.to_le_bytes().to_vec();fsp.extend_from_slice(&flags.to_le_bytes());let mut body=rec(2,75,0xF00A,&fsp);
    let mut props:Vec<(u16,u32)>=vec![(0x0004,(s.rot*65536.).round() as i32 as u32)];
    for (i,value) in picture_crop(s).unwrap_or([0;4]).into_iter().enumerate() {props.push((0x0100+i as u16,value as u32));}props.push((0x4104,index));
    if let Some((color,width))=s.line {props.extend_from_slice(&[(0x01C0,bgr(color)),(0x01CB,(width*EMU_PER_PT as f32).round() as u32),(0x01FF,0x0008_0008)]);} else {props.push((0x01FF,0x0008_0000));}
    let bytes:Vec<u8>=props.iter().flat_map(|(key,value)|key.to_le_bytes().into_iter().chain(value.to_le_bytes())).collect();
    rh(&mut body,3,props.len() as u16,0xF00B,&bytes);
    let anchor:Vec<u8>=anchor.iter().flat_map(|v|v.to_le_bytes()).collect();rh(&mut body,0,0,if child_shape {0xF00F} else {0xF010},&anchor);
    Some(rec(15,0,0xF004,&body))
}

pub(super) fn background(s:&Shape,spid:u32,plan:&ExportPlan)->Option<Vec<u8>> {
    let index=*plan.indexes.get(s.image.as_deref()?)?;let anchor=picture_anchor(s)?;let mut fsp=spid.to_le_bytes().to_vec();fsp.extend(0xE00u32.to_le_bytes());let mut body=rec(2,1,0xF00A,&fsp);let mut props=0x180u16.to_le_bytes().to_vec();props.extend(3u32.to_le_bytes());props.extend(0x4186u16.to_le_bytes());props.extend(index.to_le_bytes());rh(&mut body,3,2,0xF00B,&props);let anchor:Vec<_>=anchor.into_iter().flat_map(i32::to_le_bytes).collect();rh(&mut body,0,0,0xF010,&anchor);Some(rec(15,0,0xF004,&body))
}
