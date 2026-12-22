use super::*;
use crate::smartart::{Layout,SmartArt};

#[test]
fn foreign_copies_include_unsaved_text_edits(){
    let mut p=open_variant("exec-snake");let index=p.slides[0].shapes.iter().position(|shape|shape.diagram_parts.is_some()).unwrap();let before=p.pkg.write();
    p.slides[0].shapes[index].set_foreign_smartart_text("Changed Alpha\nChanged Beta\nChanged Gamma").unwrap();let source=p.slides[0].shapes[index].clone();
    for copy in [p.editable_cache_copy(0,&source).unwrap(),p.execute_foreign_layout_copy(0,&source).unwrap()]{assert_eq!(copy.children.iter().map(|shape|shape.text.as_ref().unwrap().plain()).collect::<Vec<_>>(),vec!["Changed Alpha","Changed Beta","Changed Gamma"]);}
    assert_eq!(p.pkg.write(),before);
}

const IDS: [&str; 4] = [
    "{00000000-0000-0000-0000-000000000001}",
    "{00000000-0000-0000-0000-000000000002}",
    "{00000000-0000-0000-0000-000000000003}",
    "{00000000-0000-0000-0000-000000000004}",
];

#[test]
fn foreign_copy_dirty_imported_group_keeps_child_frame(){
    let mut p=Presentation::new();let mut group=Shape::new(900,"Imported parent","rect",(100,200,2000,3000));group.kind=Kind::Group;group.children.push(Shape::new(901,"Child","rect",(200,300,100,100)));p.slides[0].shapes.push(group);p.slides[0].dirty=true;let bytes=p.save().unwrap();let mut pkg=Package::read(&bytes).unwrap();let part=p.slides[0].part.clone();let xml=pkg.text(&part).unwrap();let changed=xml.replace(r#"<a:chOff x="100" y="200"/><a:chExt cx="2000" cy="3000"/>"#,r#"<a:chOff x="0" y="0"/><a:chExt cx="1000" cy="1000"/>"#);assert_ne!(xml,changed);pkg.put(&part,changed,Some("application/vnd.openxmlformats-officedocument.presentationml.slide+xml"));let mut p=Presentation::open(&pkg.write()).unwrap();let group=p.slides[0].shapes.iter_mut().find(|s|s.id==900).unwrap();group.invalidate_group_xml().unwrap();p.slides[0].dirty=true;
    for _ in 0..2{p=Presentation::open(&p.save().unwrap()).unwrap();let child=&p.slides[0].shapes.iter().find(|s|s.id==900).unwrap().children[0];assert_eq!((child.x,child.y,child.w,child.h),(500,1100,200,300));}
}
const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";

#[test]
fn foreign_copy_saved_group_snapshots_match_written_xml(){
    for imported in [false,true]{
        let mut p=Presentation::new();let mut group=Shape::new(900,"Group","rect",(0,0,1000,1000));group.kind=Kind::Group;group.children.push(Shape::new(901,"Original","rect",(10,20,30,40)));p.slides[0].shapes.push(group);p.slides[0].shapes.push(Shape::new(910,"Elsewhere","rect",(100,200,300,400)));p.slides[0].dirty=true;let bytes=p.save().unwrap();if imported{p=Presentation::open(&bytes).unwrap();}
        let group=p.slides[0].shapes.iter_mut().find(|s|s.id==900).unwrap();group.children.push(Shape::new(902,"Copy","rect",(50,60,70,80)));group.invalidate_group_xml().unwrap();p.slides[0].dirty=true;
        for _ in 0..3{
            let reopened=Presentation::open(&p.save().unwrap()).unwrap();let group=p.slides[0].shapes.iter().find(|s|s.id==900).unwrap();let written=reopened.slides[0].shapes.iter().find(|s|s.id==900).unwrap();assert_eq!(written.children.len(),2);assert_eq!(written.children[1].x,group.children[1].x);if imported{assert_eq!(group.raw,written.raw);}else{assert!(group.raw.is_empty());}
            let elsewhere=p.slides[0].shapes.iter_mut().find(|s|s.id==910).unwrap();elsewhere.x+=100;elsewhere.dirty=true;p.slides[0].dirty=true;
            if !imported{let group=p.slides[0].shapes.iter_mut().find(|s|s.id==900).unwrap();group.children[1].x+=10;group.children[1].dirty=true;}
        }
    }
}

#[test]
fn foreign_copy_group_preservation_is_empty_safe_and_rejects_loss_atomically(){
    let mut group=Shape::new(900,"Group","rect",(0,0,1000,1000));group.kind=Kind::Group;group.raw=shape_xml(&group);group.dirty=false;let raw=group.raw.clone();group.invalidate_group_xml().unwrap();assert_eq!(shape_xml(&group),raw);
    let mut child=Shape::new(901,"Sibling","rect",(10,20,30,40));child.raw=shape_xml(&child);child.dirty=false;group.children.push(child);group.raw.clear();group.raw=shape_xml(&group);group.dirty=false;
    let mut missing=group.clone();missing.children.clear();let before=format!("{missing:?}");assert!(missing.invalidate_group_xml().unwrap_err().contains("unrepresented"));assert_eq!(format!("{missing:?}"),before);
    group.raw=group.raw.replacen("<a:xfrm>","<a:xfrm unsupported=\"1\">",1).replacen(r#"<a:chExt cx="1000" cy="1000"/>"#,r#"<a:chExt cx="500" cy="500"/>"#,1);let before=format!("{group:?}");assert!(group.invalidate_group_xml().unwrap_err().contains("unsupported imported group transform"));assert_eq!(format!("{group:?}"),before);
}

#[test]
fn foreign_cache_copy_maps_all_nested_group_frames(){
    fn group(id:u32,frame:(i64,i64,i64,i64),child:(i64,i64,i64,i64),kids:&str)->String{let(x,y,w,h)=frame;let(cx,cy,cw,ch)=child;format!(r#"<dsp:grpSp><dsp:nvGrpSpPr><dsp:cNvPr id="{id}" name="Nested"/><dsp:cNvGrpSpPr/><dsp:nvPr/></dsp:nvGrpSpPr><dsp:grpSpPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/><a:chOff x="{cx}" y="{cy}"/><a:chExt cx="{cw}" cy="{ch}"/></a:xfrm></dsp:grpSpPr>{kids}</dsp:grpSp>"#)}
    let mut p=open_variant("valid");let mut source=diagram(&p,0).clone();source.x=1000;source.y=2000;source.w=6096000;source.h=3657600;let leaf=cache_shape(IDS[1],2,"Alpha",15).replace(r#"y="0"/><a:ext cx="1500000" cy="700000""#,r#"y="16"/><a:ext cx="20" cy="10""#);let nested=group(10,(100,200,2000,3000),(10,20,1000,1000),&group(11,(110,120,400,500),(5,6,200,100),&leaf));let part=source.diagram_parts.as_ref().unwrap().drawing.part.clone();let drawing=format!(r#"<dsp:drawing xmlns:dsp="{DSP}" xmlns:a="{A}"><dsp:spTree><dsp:grpSpPr><a:xfrm><a:chOff x="0" y="0"/><a:chExt cx="6096000" cy="3657600"/></a:xfrm></dsp:grpSpPr>{nested}</dsp:spTree></dsp:drawing>"#);p.pkg.put(&part,drawing,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));let copy=p.editable_cache_copy(0,&source).unwrap();let leaf=&copy.children[0].children[0].children[0];assert_eq!((leaf.x,leaf.y,leaf.w,leaf.h),(1340,2650,80,150));let id=copy.id;p.slides[0].shapes.push(copy);p.slides[0].dirty=true;
    let mut overflow=p.clone();let drawing=overflow.pkg.text(&part).unwrap().replace(r#"x="110" y="120""#,r#"x="9223372036854775807" y="120""#);overflow.pkg.put(&part,drawing,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));assert!(overflow.editable_cache_copy(0,&source).is_err());
    for _ in 0..2{p=Presentation::open(&p.save().unwrap()).unwrap();let copy=p.slides[0].shapes.iter().find(|s|s.id==id).unwrap();let leaf=&copy.children[0].children[0].children[0];assert_eq!((leaf.x,leaf.y,leaf.w,leaf.h),(1340,2650,80,150));}
}
const DSP: &str = "http://schemas.microsoft.com/office/drawing/2008/diagram";

#[test]
fn duplicate_foreign_editable_copy_remaps_connector_models(){
    for imported in [false,true]{for animated in [false,true]{
        let mut p=open_variant("connector-cache");let source=diagram(&p,0).clone();let copy=p.editable_cache_copy(0,&source).unwrap();let group_id=copy.id;let original_refs=copy.children.iter().find_map(|s|s.connector_refs).unwrap();p.slides[0].shapes.push(copy);p.slides[0].dirty=true;
        if animated{p.slides[0].animations.effects.push(animation::Animation::new(group_id,animation::Effect::Appear,false));p.slides[0].animations.dirty=true;}
        if imported{p=Presentation::open(&p.save().unwrap()).unwrap();}
        let ix=p.duplicate_slide(0);let copy=p.slides[ix].shapes.iter_mut().find(|s|s.name=="Editable cache copy").unwrap();let expected_start=copy.children.iter().find(|s|s.text.as_ref().is_some_and(|t|t.plain()=="Alpha")).unwrap().id;let expected_end=copy.children.iter().find(|s|s.text.as_ref().is_some_and(|t|t.plain()=="Beta")).unwrap().id;let refs=copy.children.iter().find_map(|s|s.connector_refs).unwrap();assert_eq!((refs.start_id,refs.end_id),(expected_start,expected_end),"imported={imported} animated={animated}");if animated{assert_ne!(refs,original_refs);}copy.dirty=true;
        for _ in 0..2{p=Presentation::open(&p.save().unwrap()).unwrap();let copy=p.slides[ix].shapes.iter().find(|s|s.name=="Editable cache copy").unwrap();assert_eq!(copy.children.iter().find_map(|s|s.connector_refs).unwrap(),refs);let original=p.slides[0].shapes.iter().find(|s|s.name=="Editable cache copy").unwrap();assert_eq!(original.children.iter().find_map(|s|s.connector_refs).unwrap(),original_refs);}
    }}
}
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

fn cache_shape(model_id: &str, shape_id: u32, text: &str, x: i64) -> String {
    format!(r#"<dsp:sp modelId="{model_id}"><dsp:nvSpPr><dsp:cNvPr id="{shape_id}" name="Cache {shape_id}"/><dsp:cNvSpPr/><dsp:nvPr/></dsp:nvSpPr><dsp:spPr><a:xfrm><a:off x="{x}" y="0"/><a:ext cx="1500000" cy="700000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill><a:ln w="12700"><a:solidFill><a:srgbClr val="203864"/></a:solidFill></a:ln></dsp:spPr><dsp:style><a:lnRef idx="2"><a:schemeClr val="accent1"/></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></dsp:style><dsp:txBody><a:bodyPr wrap="square" anchor="ctr"/><a:lstStyle/><a:p><a:pPr/><a:r><a:rPr lang="en-US" b="1"/><a:t>{text}</a:t></a:r><a:endParaRPr lang="en-US"/></a:p></dsp:txBody></dsp:sp>"#)
}

fn handwritten_fixture(variant: &str) -> Vec<u8> {
    let mut p=Presentation::new();
    let id=p.add_smart_art(0,SmartArt::sample(Layout::Process)).unwrap();
    let _=p.save().unwrap();
    let parts=p.slides[0].shapes.iter().find(|s|s.id==id).unwrap().diagram_parts.as_ref().unwrap().clone();
    let mut points=format!(r#"<dgm:pt modelId="{}" type="doc"/>"#,IDS[0]);
    for (i,text) in ["Alpha","Beta","Gamma"].iter().enumerate() {
        points.push_str(&format!(r#"<dgm:pt modelId="{}" type="node"><dgm:t><a:p><a:pPr/><a:r><a:rPr lang="en-US"/><a:t>{text}</a:t></a:r><a:endParaRPr lang="en-US"/></a:p></dgm:t></dgm:pt>"#,IDS[i+1]));
    }
    let mut connections=String::new();
    for i in 1..4 { connections.push_str(&format!(r#"<dgm:cxn modelId="{{00000000-0000-0000-0000-00000000010{i}}}" type="parOf" srcId="{}" destId="{}" srcOrd="{}" destOrd="0"/>"#,IDS[0],IDS[i],i-1)); }
    let mut data=format!(r#"<dgm:dataModel xmlns:dgm="{DGM}" xmlns:a="{A}"><dgm:ptLst>{points}</dgm:ptLst><dgm:cxnLst>{connections}</dgm:cxnLst><dgm:extLst><dgm:ext uri="{{BDB4E35D-5A8C-4E82-A77A-BB7F2D1E3E7B}}"><dgm:dataModelExt relId="{}"/></dgm:ext></dgm:extLst></dgm:dataModel>"#,parts.drawing.rel_id);
    let mut shapes=String::new();
    for i in 0..3 { shapes.push_str(&cache_shape(IDS[i+1],i as u32+2,["Alpha","Beta","Gamma"][i],i as i64*1700000)); }
    if variant=="nested-cache"{let first=cache_shape(IDS[1],2,"Alpha",0);let group=format!(r#"<dsp:grpSp><dsp:nvGrpSpPr><dsp:cNvPr id="10" name="Nested cache"/><dsp:cNvGrpSpPr/><dsp:nvPr/></dsp:nvGrpSpPr><dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="3048000" cy="3657600"/><a:chOff x="0" y="0"/><a:chExt cx="3048000" cy="3657600"/></a:xfrm></dsp:grpSpPr>{first}</dsp:grpSp>"#);shapes=format!("{group}{}{}",cache_shape(IDS[2],3,"Beta",1700000),cache_shape(IDS[3],4,"Gamma",3400000));}
    if variant=="connector-cache"{shapes.push_str(r#"<dsp:cxnSp modelId="{00000000-0000-0000-0000-000000000090}"><dsp:nvCxnSpPr><dsp:cNvPr id="90" name="Cache connector"/><dsp:cNvCxnSpPr><a:stCxn id="2" idx="0"/><a:endCxn id="3" idx="0"/></dsp:cNvCxnSpPr><dsp:nvPr/></dsp:nvCxnSpPr><dsp:spPr><a:xfrm><a:off x="1500000" y="300000"/><a:ext cx="1500000" cy="100000"/></a:xfrm><a:prstGeom prst="line"><a:avLst/></a:prstGeom><a:ln w="12700"><a:solidFill><a:srgbClr val="203864"/></a:solidFill></a:ln></dsp:spPr></dsp:cxnSp>"#);}
    if variant=="too-many-labels" {
        for i in 4..=33 {
            let id=format!("{{00000000-0000-0000-0000-{:012}}}",i+1);
            data=data.replace("</dgm:ptLst>",&format!(r#"<dgm:pt modelId="{id}" type="node"><dgm:t><a:p><a:r><a:t>Extra{i}</a:t></a:r></a:p></dgm:t></dgm:pt></dgm:ptLst>"#));
            shapes.push_str(&cache_shape(&id,i+1,&format!("Extra{i}"),i as i64*1700000));
        }
    }
    match variant {
        "duplicate" => shapes.push_str(&cache_shape(IDS[1],99,"Alpha",5200000)),
        "unmapped" => shapes.push_str(&cache_shape(IDS[0],99,"Orphan",5200000)),
        "missing-shape-id" => shapes=shapes.replacen("<dsp:cNvPr id=\"2\"","<dsp:cNvPr",1),
        "missing-source-id" => data=data.replacen(&format!("modelId=\"{}\"",IDS[1]),"",1),
        "duplicate-source-id" => data=data.replacen(&format!("modelId=\"{}\"",IDS[2]),&format!("modelId=\"{}\"",IDS[1]),1),
        "mismatch" => shapes=shapes.replacen("<a:t>Alpha</a:t>","<a:t>Other</a:t>",1),
        "multirun" => {
            let extra="<a:t>Alpha</a:t></a:r><a:r><a:t>extra</a:t>";
            data=data.replacen("<a:t>Alpha</a:t>",extra,1);
            shapes=shapes.replacen("<a:t>Alpha</a:t>",extra,1);
        }
        "bad-connection" => data=data.replacen(&format!("destId=\"{}\"",IDS[1]),"destId=\"missing\"",1),
        "self-closing-empty" => {
            data=data.replacen("<a:t>Alpha</a:t>","<a:t/>",1);
            shapes=shapes.replacen("<a:t>Alpha</a:t>","<a:t/>",1);
        }
        "literal-slash-close" => {
            data=data.replacen("<a:t>Alpha</a:t>","<a:t>Alpha /></a:t>",1);
            shapes=shapes.replacen("<a:t>Alpha</a:t>","<a:t>Alpha /></a:t>",1);
        }
        "escaped-greater" => {
            data=data.replacen("<a:t>Alpha</a:t>","<a:t>Alpha &gt;</a:t>",1);
            shapes=shapes.replacen("<a:t>Alpha</a:t>","<a:t>Alpha &gt;</a:t>",1);
        }
        "cdata" => {
            data=data.replacen("<a:t>Alpha</a:t>","<a:t><![CDATA[Alpha]]></a:t>",1);
            shapes=shapes.replacen("<a:t>Alpha</a:t>","<a:t><![CDATA[Alpha]]></a:t>",1);
        }
        "pres-assoc-id" => {
            let point=format!(r#"<dgm:pt modelId="{}" type="node">"#,IDS[1]);
            data=data.replacen(&point,&format!(r#"<dgm:pt modelId="{}" type="node" presAssocID="presentation-1">"#,IDS[1]),1);
        }
        "pr-set" => data=data.replacen("<dgm:t><a:p>","<dgm:prSet/><dgm:t><a:p>",1),
        "pres-of" => data=data.replacen("type=\"parOf\"","type=\"presOf\"",1),
        "other-connection" => data=data.replacen("type=\"parOf\"","type=\"other\"",1),
        _=>{}
    }
    if variant=="cycle" { data=data.replace("</dgm:cxnLst>",&format!(r#"<dgm:cxn modelId="{{00000000-0000-0000-0000-000000000099}}" type="parOf" srcId="{}" destId="{}"/></dgm:cxnLst>"#,IDS[1],IDS[0])); }
    let drawing=format!(r#"<dsp:drawing xmlns:dsp="{DSP}" xmlns:a="{A}"><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id="1" name=""/><dsp:cNvGrpSpPr/><dsp:nvPr/></dsp:nvGrpSpPr><dsp:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="6096000" cy="3657600"/><a:chOff x="0" y="0"/><a:chExt cx="6096000" cy="3657600"/></a:xfrm></dsp:grpSpPr>{shapes}</dsp:spTree></dsp:drawing>"#);
    let drawing=match variant {
        "scoped-child-namespace"=>drawing.replacen("<a:xfrm>",&format!("<a:xfrm xmlns:a=\"{A}\">"),1),
        "child-only-namespace"=>drawing.replace(&format!(" xmlns:a=\"{A}\""),"").replace("<dsp:grpSpPr>",&format!("<dsp:grpSpPr xmlns:a=\"{A}\">")).replace("<dsp:sp modelId=",&format!("<dsp:sp xmlns:a=\"{A}\" modelId=")),
        "alternate-prefix"=>drawing.replace("xmlns:dsp=", "xmlns:d=").replace("dsp:","d:"),
        _=>drawing,
    };
    p.pkg.put(&parts.data.part,data,Some("application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml"));
    let layout=if variant=="exec-snake"{format!(r#"<dgm:layoutDef xmlns:dgm="{DGM}" uniqueId="urn:independent:vendor:timeline"><dgm:layoutNode name="root"><dgm:varLst><dgm:dir val="norm"/></dgm:varLst><dgm:choose name="direction"><dgm:if func="var" arg="dir" op="equ" val="norm"><dgm:alg type="snake"><dgm:param type="grDir" val="tL"/><dgm:param type="flowDir" val="row"/><dgm:param type="contDir" val="revDir"/><dgm:param type="off" val="ctr"/></dgm:alg></dgm:if><dgm:else><dgm:alg type="snake"><dgm:param type="grDir" val="tR"/><dgm:param type="flowDir" val="row"/><dgm:param type="contDir" val="sameDir"/><dgm:param type="off" val="ctr"/></dgm:alg></dgm:else></dgm:choose><dgm:presOf/><dgm:constrLst><dgm:constr type="w" for="ch" forName="node" refType="w"/><dgm:constr type="h" for="ch" forName="node" refType="w" refFor="ch" refForName="node" fact="0.6"/><dgm:constr type="w" for="ch" forName="sibTrans" refType="w" refFor="ch" refForName="node" fact="0.1"/><dgm:constr type="sp" refType="w" refFor="ch" refForName="sibTrans"/><dgm:constr type="primFontSz" for="ch" forName="node" op="equ" val="65"/></dgm:constrLst><dgm:forEach name="items" axis="ch" ptType="node"><dgm:layoutNode name="node"><dgm:varLst><dgm:bulletEnabled val="1"/></dgm:varLst><dgm:alg type="tx"/><dgm:shape type="rect"/><dgm:presOf axis="self" ptType="node"/><dgm:ruleLst><dgm:rule type="primFontSz" val="5" fact="NaN" max="NaN"/></dgm:ruleLst></dgm:layoutNode></dgm:forEach><dgm:forEach name="gaps" axis="followSib" ptType="sibTrans" cnt="1"><dgm:layoutNode name="sibTrans"><dgm:alg type="sp"/><dgm:presOf/></dgm:layoutNode></dgm:forEach></dgm:layoutNode></dgm:layoutDef>"#)}else if variant=="exec-lin"{format!(r#"<dgm:layoutDef xmlns:dgm="{DGM}" uniqueId="urn:independent:vendor:linear"><dgm:layoutNode name="root"><dgm:alg type="lin"><dgm:param type="linDir" val="fromL"/></dgm:alg><dgm:shape/><dgm:presOf/><dgm:constrLst><dgm:constr type="w" for="ch" forName="node" refType="w"/><dgm:constr type="h" for="ch" forName="node" refType="w" refFor="ch" refForName="node" fact="0.6"/><dgm:constr type="primFontSz" for="ch" forName="node" op="equ" val="65"/></dgm:constrLst><dgm:forEach name="items" axis="ch" ptType="node"><dgm:layoutNode name="node"><dgm:alg type="tx"/><dgm:shape type="rect"/><dgm:presOf axis="self" ptType="node"/></dgm:layoutNode></dgm:forEach></dgm:layoutNode></dgm:layoutDef>"#)}else{format!(r#"<dgm:layoutDef xmlns:dgm="{DGM}" uniqueId="urn:independent:vendor:timeline"><dgm:title val="Vendor Timeline"/></dgm:layoutDef>"#)};
    p.pkg.put(&parts.layout.part,layout,Some("application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml"));
    p.pkg.put(&parts.quick_style.part,format!(r#"<dgm:styleDef xmlns:dgm="{DGM}" uniqueId="urn:independent:style"><dgm:title val="Vendor Style"/></dgm:styleDef>"#),Some("application/vnd.openxmlformats-officedocument.drawingml.diagramStyle+xml"));
    p.pkg.put(&parts.colors.part,format!(r#"<dgm:colorsDef xmlns:dgm="{DGM}" uniqueId="urn:independent:colors"><dgm:title val="Vendor Colors"/></dgm:colorsDef>"#),Some("application/vnd.openxmlformats-officedocument.drawingml.diagramColors+xml"));
    p.pkg.put(&parts.drawing.part,drawing,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));
    p.pkg.write()
}

fn open_variant(variant:&str)->Presentation { Presentation::open(&handwritten_fixture(variant)).unwrap() }
fn diagram(p:&Presentation, slide:usize)->&Shape { p.slides[slide].shapes.iter().find(|s|s.diagram_parts.is_some()).unwrap() }
fn diagram_mut(p:&mut Presentation, slide:usize)->&mut Shape { p.slides[slide].shapes.iter_mut().find(|s|s.diagram_parts.is_some()).unwrap() }

fn editable_geometry(shape:&Shape)->Vec<(String,i64,i64,i64,i64,String)>{fn walk(shape:&Shape,out:&mut Vec<(String,i64,i64,i64,i64,String)>){if shape.kind==Kind::Group{for child in &shape.children{walk(child,out);}}else{out.push((shape.geom.clone(),shape.x,shape.y,shape.w,shape.h,shape.text.as_ref().map(|text|text.plain()).unwrap_or_default()));}}let mut out=Vec::new();walk(shape,&mut out);out}

fn duplicate_frame_in_same_slide(bytes:&[u8])->Vec<u8> {
    let mut p=Presentation::open(bytes).unwrap();
    let part=p.slides[0].part.clone();
    let src=p.pkg.text(&part).unwrap();
    let root=crate::xml::parse(&src).unwrap();
    let tree=root.path(&["cSld","spTree"]).unwrap();
    let frame=tree.els("graphicFrame").next().unwrap();
    let id=frame.find("cNvPr").unwrap().attr("id").unwrap();
    let raw=&src[frame.span.0..frame.span.1];
    let copy=raw.replacen(&format!("id=\"{id}\""),"id=\"99\"",1);
    let at=src.rfind("</p:spTree>").unwrap();
    let mut xml=src;
    xml.insert_str(at,&copy);
    p.pkg.put(&part,xml,Some(SLIDE_CT));
    p.pkg.write()
}

fn share_diagram_parts_across_slides()->Vec<u8> {
    let mut p=open_variant("valid");
    let copy_ix=p.duplicate_slide(0);
    let original=diagram(&p,0).diagram_parts.as_ref().unwrap().clone();
    let copy_part=p.slides[copy_ix].part.clone();
    p.save().unwrap();
    let mut rels=p.pkg.rels(&copy_part);
    for rel in &mut rels {
        rel.target=match rel.short_kind() {
            "diagramData"=>original.data.part.clone(),
            "diagramDrawing"=>original.drawing.part.clone(),
            "diagramLayout"=>original.layout.part.clone(),
            "diagramQuickStyle"=>original.quick_style.part.clone(),
            "diagramColors"=>original.colors.part.clone(),
            _=>rel.target.clone(),
        };
    }
    p.pkg.set_rels(&copy_part,&rels);
    p.pkg.write()
}

#[test]
fn unknown_layout_text_edit_patches_only_text_and_roundtrips() {
    let mut p=open_variant("valid");
    let shape=diagram(&p,0);
    assert_eq!(shape.kind,Kind::Group);
    assert!(shape.smart_art.is_none());
    let parts=shape.diagram_parts.as_ref().unwrap().clone();
    let before:Vec<_>=[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing].iter().map(|part|p.pkg.get(&part.part).unwrap().to_vec()).collect();
    assert!(parts.foreign_text.as_ref().unwrap().editable());
    assert_eq!(parts.foreign_text.as_ref().unwrap().labels().iter().map(|n|n.source_id()).collect::<Vec<_>>(),IDS[1..].to_vec());
    let _=p.save().unwrap();
    for (part,raw) in [&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing].iter().zip(&before) { assert_eq!(p.pkg.get(&part.part).unwrap(),raw); }

    let baseline=p.clone();
    let shape=p.slides[0].shapes.iter_mut().find(|s|s.diagram_parts.is_some()).unwrap();
    assert!(shape.set_foreign_smartart_text("A&B <路线>\n二\nGamma >").unwrap());
    assert_eq!(shape.children.iter().map(|s|s.text.as_ref().unwrap().plain()).collect::<Vec<_>>(),["A&B <路线>","二","Gamma >"]);
    let expected_data=String::from_utf8(before[0].clone()).unwrap().replace("<a:t>Alpha</a:t>","<a:t>A&amp;B &lt;路线&gt;</a:t>").replace("<a:t>Beta</a:t>","<a:t>二</a:t>").replace("<a:t>Gamma</a:t>","<a:t>Gamma &gt;</a:t>");
    let expected_cache=String::from_utf8(before[4].clone()).unwrap().replace("<a:t>Alpha</a:t>","<a:t>A&amp;B &lt;路线&gt;</a:t>").replace("<a:t>Beta</a:t>","<a:t>二</a:t>").replace("<a:t>Gamma</a:t>","<a:t>Gamma &gt;</a:t>");
    let bytes=p.save().unwrap();
    assert_eq!(p.pkg.text(&parts.data.part).unwrap(),expected_data);
    assert_eq!(p.pkg.text(&parts.drawing.part).unwrap(),expected_cache);
    for (part,raw) in [&parts.layout,&parts.quick_style,&parts.colors].iter().zip(&before[1..4]) { assert_eq!(p.pkg.get(&part.part).unwrap(),raw); }
    let reopened=Presentation::open(&bytes).unwrap();
    let text=reopened.slides[0].shapes.iter().find(|s|s.diagram_parts.is_some()).unwrap().diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap();
    assert_eq!(text.text(),"A&B <路线>\n二\nGamma >");
    let mut undo_state=baseline.clone();
    let undo=Presentation::open(&undo_state.save().unwrap()).unwrap();
    assert_eq!(diagram(&undo,0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().text(),"Alpha\nBeta\nGamma");
    let mut redo_state=reopened.clone();
    let redo=Presentation::open(&redo_state.save().unwrap()).unwrap();
    assert_eq!(diagram(&redo,0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().text(),"A&B <路线>\n二\nGamma >");
    assert!(p.compatibility_report(pureoffice_opc::FileKind::Ppt).error().is_some());
}

#[test]
fn ambiguous_foreign_smartart_is_preserved_readonly() {
    for variant in ["duplicate","unmapped","mismatch","multirun","cycle","bad-connection","missing-shape-id","missing-source-id","duplicate-source-id","too-many-labels","pres-assoc-id","pr-set","pres-of","other-connection"] {
        let mut p=open_variant(variant);
        let shape=diagram(&p,0);
        assert_eq!(shape.kind,Kind::Group, "{variant}");
        let parts=shape.diagram_parts.as_ref().unwrap();
        let reason=parts.foreign_text.as_ref().unwrap().read_only_reason().unwrap_or("");
        assert!(!reason.is_empty(),"{variant}");
        match variant {
            "pres-assoc-id"=>assert!(reason.contains("presAssocID")),
            "pr-set"=>assert!(reason.contains("prSet")),
            "pres-of"=>assert!(reason.contains("presOf")),
            "other-connection"=>assert!(reason.contains("parOf")),
            "too-many-labels"=>assert!(reason.contains("1–32"),"{variant}: {reason}"),
            _=>{}
        }
        let original_data=p.pkg.get(&parts.data.part).unwrap().to_vec();
        let original_drawing=p.pkg.get(&parts.drawing.part).unwrap().to_vec();
        let shape=p.slides[0].shapes.iter_mut().find(|s|s.diagram_parts.is_some()).unwrap();
        assert!(shape.set_foreign_smartart_text("no\nedit\nplease").is_err(),"{variant}");
        let _=p.save().unwrap();
        let parts=diagram(&p,0).diagram_parts.as_ref().unwrap();
        assert_eq!(p.pkg.get(&parts.data.part).unwrap(),original_data,"{variant}");
        assert_eq!(p.pkg.get(&parts.drawing.part).unwrap(),original_drawing,"{variant}");
    }
}

fn assert_foreign_smartart_drawing_cache_preserved(variant:&str) {
    let mut p=open_variant(variant);
    let (drawing_part,original)={let shape=diagram(&p,0);assert_eq!(shape.kind,Kind::Group,"{variant}");assert_eq!(shape.children.len(),3,"{variant}");let part=shape.diagram_parts.as_ref().unwrap().drawing.part.clone();(part.clone(),p.pkg.get(&part).unwrap().to_vec())};
    let reopened=Presentation::open(&p.save().unwrap()).unwrap();
    assert_eq!(diagram(&reopened,0).children.len(),3,"{variant}");
    assert_eq!(reopened.pkg.get(&drawing_part),Some(original.as_slice()),"{variant}");
}

#[test]
fn foreign_smartart_drawing_cache_accepts_scoped_child_namespace() {
    assert_foreign_smartart_drawing_cache_preserved("scoped-child-namespace");
}

#[test]
fn foreign_smartart_drawing_cache_accepts_child_only_namespace() {
    assert_foreign_smartart_drawing_cache_preserved("child-only-namespace");
}

#[test]
fn foreign_smartart_drawing_cache_accepts_alternate_prefix() {
    assert_foreign_smartart_drawing_cache_preserved("alternate-prefix");
}

#[test]
fn foreign_smartart_validation_empty_labels_duplicate_and_recovery() {
    let mut p=open_variant("valid");
    let shape=p.slides[0].shapes.iter_mut().find(|s|s.diagram_parts.is_some()).unwrap();
    assert!(shape.set_foreign_smartart_text("Alpha\nBeta").is_err());
    assert!(shape.set_foreign_smartart_text("Alpha\nBeta\nGamma\nextra").is_err());
    assert!(shape.set_foreign_smartart_text("Alpha\nBeta\nBad\u{1}").is_err());
    assert_eq!(shape.diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().text(),"Alpha\nBeta\nGamma");
    shape.set_foreign_smartart_text("\nBeta\nGamma").unwrap();
    let saved=p.save().unwrap();
    assert!(p.pkg.text(&diagram(&p,0).diagram_parts.as_ref().unwrap().data.part).unwrap().contains("<a:t></a:t>"));
    let reopened=Presentation::open(&saved).unwrap();
    assert_eq!(diagram(&reopened,0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().text(),"\nBeta\nGamma");

    let mut p=open_variant("self-closing-empty");
    let shape=p.slides[0].shapes.iter_mut().find(|s|s.diagram_parts.is_some()).unwrap();
    assert!(shape.diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().editable());
    shape.set_foreign_smartart_text("Filled\nBeta\nGamma").unwrap();
    let saved=p.save().unwrap();
    assert!(p.pkg.text(&diagram(&p,0).diagram_parts.as_ref().unwrap().data.part).unwrap().contains("<a:t>Filled</a:t>"));
    assert_eq!(diagram(&Presentation::open(&saved).unwrap(),0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().text(),"Filled\nBeta\nGamma");
}

#[test]
fn foreign_smartart_literal_suffix_and_cdata_handling() {
    for (variant,old,new) in [("literal-slash-close","Alpha />","Changed />"),("escaped-greater","Alpha >","Changed >")] {
        let mut p=open_variant(variant);
        assert_eq!(diagram(&p,0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().text(),format!("{old}\nBeta\nGamma"));
        diagram_mut(&mut p,0).set_foreign_smartart_text(&format!("{new}\nBeta\nGamma")).unwrap();
        let bytes=p.save().unwrap();
        assert!(p.pkg.text(&diagram(&p,0).diagram_parts.as_ref().unwrap().data.part).unwrap().contains(if new.ends_with("/>") {"<a:t>Changed /&gt;</a:t>"} else {"<a:t>Changed &gt;</a:t>"}));
        assert_eq!(diagram(&Presentation::open(&bytes).unwrap(),0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().text(),format!("{new}\nBeta\nGamma"));
    }
    let p=open_variant("cdata");
    assert!(diagram(&p,0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().read_only_reason().unwrap().contains("CDATA"));
}

#[test]
fn duplicate_foreign_smartart_parts_are_isolated() {
    let mut p=open_variant("valid");
    let original=diagram(&p,0).diagram_parts.as_ref().unwrap().clone();
    let original_id=diagram(&p,0).id;
    let child_ids:Vec<_>=diagram(&p,0).children.iter().map(|shape|shape.id).collect();
    let mut animation=crate::animation::Animation::new(original_id,crate::animation::Effect::Fade,false);
    animation.trigger=crate::animation::Trigger::Click;
    p.slides[0].animations.effects.push(animation);
    p.slides[0].animations.dirty=true;
    p.slides[0].dirty=true;
    let copy_ix=p.duplicate_slide(0);
    let copied=diagram(&p,copy_ix).diagram_parts.as_ref().unwrap().clone();
    assert_ne!(original.data.part,copied.data.part);
    assert_ne!(diagram(&p,copy_ix).id,original_id);
    assert_eq!(diagram(&p,copy_ix).children.iter().map(|shape|shape.id).collect::<Vec<_>>(),child_ids);
    assert_eq!(p.slides[copy_ix].animations.effects[0].shape,diagram(&p,copy_ix).id);
    p.slides[copy_ix].shapes.iter_mut().find(|s|s.diagram_parts.is_some()).unwrap().set_foreign_smartart_text("Copy\nBeta\nGamma").unwrap();
    let reopened=Presentation::open(&p.save().unwrap()).unwrap();
    assert_eq!(diagram(&reopened,0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().text(),"Alpha\nBeta\nGamma");
    assert_eq!(diagram(&reopened,copy_ix).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().text(),"Copy\nBeta\nGamma");
    assert_eq!(reopened.slides[copy_ix].animations.effects[0].shape,diagram(&reopened,copy_ix).id);
}

#[test]
fn shared_foreign_diagram_parts_are_readonly_on_same_and_other_slides() {
    for bytes in [duplicate_frame_in_same_slide(&handwritten_fixture("valid")),share_diagram_parts_across_slides()] {
        let mut p=Presentation::open(&bytes).unwrap();
        let diagrams:Vec<_>=p.slides.iter().enumerate().flat_map(|(slide,s)|s.shapes.iter().enumerate().filter(|(_,shape)|shape.diagram_parts.is_some()).map(move |(index,_)|(slide,index))).collect();
        assert_eq!(diagrams.len(),2);
        let original=diagram(&p,0).diagram_parts.as_ref().unwrap().clone();
        let data=p.pkg.get(&original.data.part).unwrap().to_vec();
        let drawing=p.pkg.get(&original.drawing.part).unwrap().to_vec();
        for (slide,index) in &diagrams {
            let shape=&mut p.slides[*slide].shapes[*index];
            let reason=shape.diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().read_only_reason().unwrap();
            assert!(reason.contains("shared"));
            assert!(shape.set_foreign_smartart_text("A\nB\nC").is_err());
        }
        p.slides[0].shapes.push(Shape::new(900,"Unrelated","rect",(0,0,500,500)));
        p.slides[0].shapes.last_mut().unwrap().x+=100;
        p.slides[0].shapes.last_mut().unwrap().dirty=true;
        p.slides[0].dirty=true;
        let saved=p.save().unwrap();
        let reopened=Presentation::open(&saved).unwrap();
        assert_eq!(reopened.pkg.get(&original.data.part).unwrap(),data);
        assert_eq!(reopened.pkg.get(&original.drawing.part).unwrap(),drawing);
    }
}

#[test]
fn invalid_foreign_text_span_is_reported_without_panicking() {
    let mut p=open_variant("valid");
    let original=p.pkg.write();
    let model=diagram_mut(&mut p,0).diagram_parts.as_mut().unwrap().foreign_text.as_mut().unwrap();
    model.labels[0].text="Changed".into();
    model.labels[0].data_span.end=usize::MAX;
    assert!(p.save().is_err());
    assert_eq!(p.pkg.write(),original);
}

#[test]
fn write_native_fixture_when_requested() {
    let valid=open_variant("valid");
    assert!(diagram(&valid,0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().editable());
    let ambiguous=open_variant("duplicate");
    assert!(diagram(&ambiguous,0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().read_only_reason().is_some());
    if let Ok(path)=std::env::var("PUREOFFICE_FOREIGN_SMARTART_FIXTURE_DIR") {
        let path=std::path::Path::new(&path);
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(path.join("foreign-smartart-text.pptx"),handwritten_fixture("valid")).unwrap();
        std::fs::write(path.join("foreign-smartart-ambiguous.pptx"),handwritten_fixture("duplicate")).unwrap();
    }
}

#[test]
fn foreign_cache_copy_remaps_ids_and_roundtrips_as_editable_shapes_without_mutating_source(){
    let mut p=open_variant("valid");let source=diagram(&p,0).clone();let parts=source.diagram_parts.as_ref().unwrap().clone();let original:Vec<_>=[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing].iter().map(|part|p.pkg.get(&part.part).unwrap().to_vec()).collect();let mut copy=p.editable_cache_copy(0,&source).unwrap();assert_eq!(copy.kind,Kind::Group);assert!(copy.diagram_parts.is_none()&&copy.smart_art.is_none());assert_eq!(copy.children.len(),3);assert_eq!(copy.children[0].text.as_ref().unwrap().plain(),"Alpha");assert_eq!((copy.x,copy.y,copy.w,copy.h,copy.rot,copy.flip_h,copy.flip_v),(source.x,source.y,source.w,source.h,source.rot,source.flip_h,source.flip_v));copy.children[0].text.as_mut().unwrap().paras[0].runs[0].text="Editable copy".into();copy.children[0].x+=12000;copy.x+=5000;let copy_id=copy.id;let expected_child_x=copy.children[0].x;let mut source_ids=HashSet::new();fn gather(shape:&Shape,out:&mut HashSet<u32>){out.insert(shape.id);for child in &shape.children{gather(child,out);}}gather(&source,&mut source_ids);fn assert_new_ids(shape:&Shape,old:&HashSet<u32>,seen:&mut HashSet<u32>){assert!(!old.contains(&shape.id));assert!(seen.insert(shape.id));for child in &shape.children{assert_new_ids(child,old,seen);}}let mut ids=HashSet::new();assert_new_ids(&copy,&source_ids,&mut ids);p.slides[0].shapes.push(copy);p.slides[0].dirty=true;
    for _ in 0..2{let bytes=p.save().unwrap();p=Presentation::open(&bytes).unwrap();let reopened_source=diagram(&p,0);let reopened_parts=reopened_source.diagram_parts.as_ref().unwrap();for(part,expected)in [&reopened_parts.data,&reopened_parts.layout,&reopened_parts.quick_style,&reopened_parts.colors,&reopened_parts.drawing].iter().zip(&original){assert_eq!(p.pkg.get(&part.part).unwrap(),expected.as_slice());}let editable=p.slides[0].shapes.iter().find(|shape|shape.id==copy_id).unwrap();assert_eq!(editable.kind,Kind::Group);assert!(editable.diagram_parts.is_none()&&editable.smart_art.is_none());assert_eq!(editable.children[0].text.as_ref().unwrap().plain(),"Editable copy");assert_eq!(editable.children[0].x,expected_child_x);}
    let final_copy=p.slides[0].shapes.iter().find(|shape|shape.id==copy_id).unwrap();assert_eq!(final_copy.children[0].text.as_ref().unwrap().plain(),"Editable copy");assert_eq!(diagram(&p,0).diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().text(),"Alpha\nBeta\nGamma");
}

#[test]
fn foreign_cache_copy_preserves_nested_groups_and_remaps_connector_references(){
    let nested=open_variant("nested-cache");let nested_source=diagram(&nested,0).clone();let nested_copy=nested.editable_cache_copy(0,&nested_source).unwrap();assert_eq!(nested_copy.children[0].kind,Kind::Group);assert_eq!(nested_copy.children[0].children.len(),1);assert_eq!(nested_copy.children[0].children[0].text.as_ref().unwrap().plain(),"Alpha");
    let connectors=open_variant("connector-cache");let source=diagram(&connectors,0).clone();let old=source.children.iter().find_map(|shape|shape.connector_refs).unwrap();let copy=connectors.editable_cache_copy(0,&source).unwrap();let connector=copy.children.iter().find_map(|shape|shape.connector_refs).unwrap();assert_ne!(connector,old);let ids=copy.children.iter().map(|shape|shape.id).collect::<HashSet<_>>();assert!(ids.contains(&connector.start_id)&&ids.contains(&connector.end_id));assert!(copy.children.iter().all(|shape|shape.connector_refs.is_none()||shape.kind==Kind::Shape));
}

#[test]
fn malformed_foreign_cache_copy_fails_without_package_or_source_mutation(){
    let mut p=open_variant("valid");let source=diagram(&p,0).clone();let part=source.diagram_parts.as_ref().unwrap().drawing.part.clone();let drawing=p.pkg.text(&part).unwrap().replace("</dsp:spTree>","<dsp:graphicFrame/></dsp:spTree>");p.pkg.put(&part,drawing,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));let before=p.pkg.write();let source_before=diagram(&p,0).clone();let error=p.editable_cache_copy(0,&source).unwrap_err();assert!(error.contains("unsupported cached drawing content"),"{error}");assert_eq!(p.pkg.write(),before);let after=diagram(&p,0);assert_eq!(after.id,source_before.id);assert_eq!(after.children.iter().map(|shape|shape.id).collect::<Vec<_>>(),source_before.children.iter().map(|shape|shape.id).collect::<Vec<_>>());assert_eq!(after.diagram_parts,source_before.diagram_parts);
}

#[test]
fn foreign_cache_copy_rejects_unpreserved_content_without_mutation(){
    fn rejected(variant:&str,from:&str,to:&str,expected:&str){let mut p=open_variant(variant);let source=diagram(&p,0).clone();let part=source.diagram_parts.as_ref().unwrap().drawing.part.clone();let xml=p.pkg.text(&part).unwrap();let changed=xml.replacen(from,to,1);assert_ne!(changed,xml,"fixture mutation did not apply: {from}");p.pkg.put(&part,changed,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));let before=p.pkg.write();let error=p.editable_cache_copy(0,&source).unwrap_err();assert!(error.contains(expected),"{error}");assert_eq!(p.pkg.write(),before);}
    rejected("valid",r#"<dsp:cNvPr id="2" name="Cache 2"/>"#,r#"<dsp:cNvPr id="2" name="Cache 2" hidden="1"/>"#,"unsupported cached attribute on 'cNvPr'");rejected("valid",r#"<a:bodyPr wrap="square" anchor="ctr"/>"#,r#"<a:bodyPr wrap="square" anchor="ctr" vert="vert"/>"#,"unsupported cached attribute on 'bodyPr'");rejected("valid",r#"<a:bodyPr wrap="square" anchor="ctr"/>"#,r#"<a:bodyPr wrap="square" anchor="ctr" rot="5400000"/>"#,"unsupported cached attribute on 'bodyPr'");rejected("valid",r#"<a:rPr lang="en-US" b="1"/>"#,r#"<a:rPr lang="en-US" b="1" strike="sngStrike"/>"#,"unsupported cached attribute on 'rPr'");rejected("valid","<a:pPr/>",r#"<a:pPr><a:buChar char="*"/></a:pPr>"#,"unsupported cached paragraph spacing or bullet");rejected("valid","<a:pPr/>","<a:pPr><a:spcAft/></a:pPr>","unsupported cached paragraph spacing or bullet");rejected("valid",r#"<a:prstGeom prst="rect">"#,r#"<a:prstGeom prst="wedgeRoundRect">"#,"unsupported cached preset geometry");rejected("connector-cache",r#"<a:endCxn id="3" idx="0"/>"#,"","partial cached connector references are unsupported");
}

#[test]
fn foreign_copy_apis_reject_invalid_indices_exhausted_ids_and_extreme_transforms(){
    let p=open_variant("valid");let source=diagram(&p,0).clone();assert_eq!(p.editable_cache_copy(99,&source).unwrap_err(),"slide index is out of range");assert_eq!(p.execute_foreign_layout_copy(99,&source).unwrap_err(),"slide index is out of range");let mut exhausted=p.clone();exhausted.slides[0].shapes.push(Shape::new(u32::MAX,"Exhausted","rect",(0,0,1,1)));let before=exhausted.pkg.write();assert!(exhausted.editable_cache_copy(0,&source).unwrap_err().contains("shape ID space is exhausted"));assert_eq!(exhausted.pkg.write(),before);
    let exec=open_variant("exec-snake");let exec_source=diagram(&exec,0).clone();let mut exhausted_exec=exec.clone();exhausted_exec.slides[0].shapes.push(Shape::new(u32::MAX,"Exhausted","rect",(0,0,1,1)));assert!(exhausted_exec.execute_foreign_layout_copy(0,&exec_source).unwrap_err().contains("shape ID space is exhausted"));
    let mut extreme=p.clone();let part=source.diagram_parts.as_ref().unwrap().drawing.part.clone();let mut xml=extreme.pkg.text(&part).unwrap();let start=xml.find("<a:chExt").unwrap();let end=start+xml[start..].find("/>").unwrap()+2;xml.replace_range(start..end,r#"<a:chExt cx="1" cy="1"/>"#);extreme.pkg.put(&part,xml,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));assert!(extreme.editable_cache_copy(0,&source).unwrap_err().contains("overflows slide coordinates"));
    let mut rotated=p.clone();let mut xml=rotated.pkg.text(&part).unwrap();let start=xml.find("<dsp:grpSpPr>").unwrap();let xfrm=start+xml[start..].find("<a:xfrm>").unwrap();xml.replace_range(xfrm..xfrm+"<a:xfrm>".len(),r#"<a:xfrm rot="1">"#);rotated.pkg.put(&part,xml,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));assert!(rotated.editable_cache_copy(0,&source).unwrap_err().contains("root group rotation or flips"));
}

#[test]
fn foreign_frame_drag_moves_cache_preview_and_roundtrips(){
    let mut p=open_variant("valid");let source=diagram(&p,0).clone();let before=source.children.iter().map(|shape|(shape.x,shape.y,shape.w,shape.h)).collect::<Vec<_>>();let parts=source.diagram_parts.as_ref().unwrap();let original_parts=[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing].iter().map(|part|p.pkg.get(&part.part).unwrap().to_vec()).collect::<Vec<_>>();let frame=(source.x+913000,source.y+457000,source.w,source.h);diagram_mut(&mut p,0).set_frame(frame);p.slides[0].dirty=true;
    let moved=diagram(&p,0);assert_eq!((moved.x,moved.y,moved.w,moved.h),frame);let expected=before.iter().map(|(x,y,w,h)|(x+913000,y+457000,*w,*h)).collect::<Vec<_>>();assert_eq!(moved.children.iter().map(|shape|(shape.x,shape.y,shape.w,shape.h)).collect::<Vec<_>>(),expected);
    let roundtrip=Presentation::open(&p.save().unwrap()).unwrap();let reopened=diagram(&roundtrip,0);assert_eq!((reopened.x,reopened.y,reopened.w,reopened.h),frame);assert_eq!(reopened.children.iter().map(|shape|(shape.x,shape.y,shape.w,shape.h)).collect::<Vec<_>>(),expected);let parts=reopened.diagram_parts.as_ref().unwrap();for(part,original)in[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing].iter().zip(original_parts){assert_eq!(roundtrip.pkg.get(&part.part),Some(original.as_slice()));}
}

#[test]
fn foreign_layout_copy_executes_without_cached_geometry(){
    let bytes=handwritten_fixture("exec-snake");let p=Presentation::open(&bytes).unwrap();let source=diagram(&p,0).clone();let original=p.execute_foreign_layout_copy(0,&source).unwrap();assert_eq!(original.children.len(),3);assert_eq!(original.children.iter().map(|shape|shape.text.as_ref().unwrap().plain()).collect::<Vec<_>>(),vec!["Alpha","Beta","Gamma"]);assert!(original.diagram_parts.is_none()&&original.smart_art.is_none());let mut without_cache=p.clone();without_cache.pkg.remove(&source.diagram_parts.as_ref().unwrap().drawing.part);let no_cache=without_cache.execute_foreign_layout_copy(0,&source).unwrap();assert_eq!(editable_geometry(&original),editable_geometry(&no_cache));let cache=p.editable_cache_copy(0,&source).unwrap();assert_ne!(editable_geometry(&original),editable_geometry(&cache));
}

#[test]
fn foreign_sequence_width_factors_are_supported_or_rejected_atomically(){
    const WIDTH:&str=r#"<dgm:constr type="w" for="ch" forName="node" refType="w"/>"#;
    let with_factor=|fact:&str|format!("{} fact=\"{fact}\"/>",&WIDTH[..WIDTH.len()-2]);
    for (variant,alg) in [("exec-lin","lin"),("exec-snake","snake")] {
        let p=open_variant(variant);let source=diagram(&p,0).clone();let baseline=p.execute_foreign_layout_copy(0,&source).unwrap();assert_eq!(baseline.children.len(),3);let source_bytes=p.pkg.write();let parts=source.diagram_parts.as_ref().unwrap();let original_layout=p.pkg.text(&parts.layout.part).unwrap();assert!(original_layout.contains(WIDTH));
        let mut identity=p.clone();identity.pkg.put(&parts.layout.part,original_layout.replacen(WIDTH,&with_factor("1"),1),None);let identity_bytes=identity.pkg.write();let copy=identity.execute_foreign_layout_copy(0,&source).unwrap();assert_eq!(editable_geometry(&copy),editable_geometry(&baseline));assert_eq!(identity.pkg.write(),identity_bytes);
        for fact in ["0.25","2"]{let mut unsupported=p.clone();let changed=original_layout.replacen(WIDTH,&with_factor(fact),1);unsupported.pkg.put(&parts.layout.part,changed,None);let before=unsupported.pkg.write();let error=unsupported.execute_foreign_layout_copy(0,&source).unwrap_err();assert!(error.contains(&format!("unsupported foreign {alg} node width fact '{fact}'")),"{error}");assert_eq!(unsupported.pkg.write(),before,"rejected {alg} width factor mutated package");}
        assert_eq!(p.pkg.write(),source_bytes);
    }
}

#[test]
fn optional_external_poi_default_snake_executes_identically_with_missing_or_poisoned_cache(){
    let Ok(path)=std::env::var("PUREOFFICE_POI_SMARTART")else{return;};let bytes=std::fs::read(path).unwrap();let p=Presentation::open(&bytes).unwrap();let source=diagram(&p,0).clone();let executed=p.execute_foreign_layout_copy(0,&source).unwrap();let expected=editable_geometry(&executed);assert!(!expected.is_empty());let mut missing=p.clone();missing.pkg.remove(&source.diagram_parts.as_ref().unwrap().drawing.part);let source_missing=diagram(&missing,0).clone();assert_eq!(editable_geometry(&missing.execute_foreign_layout_copy(0,&source_missing).unwrap()),expected);
    let mut poisoned=p.clone();let part=source.diagram_parts.as_ref().unwrap().drawing.part.clone();let mut drawing=poisoned.pkg.text(&part).unwrap();let shape=drawing.find("<dsp:sp ").or_else(||drawing.find("<d:sp ")).expect("POI cache has no cached shapes");let start=shape+drawing[shape..].find("<a:off").expect("POI cached shape has no offset");let end=start+drawing[start..].find("/>").unwrap()+2;drawing.replace_range(start..end,"<a:off x=\"9000000\" y=\"9000000\"/>");poisoned.pkg.put(&part,drawing,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));let poisoned=Presentation::open(&poisoned.pkg.write()).unwrap();let poisoned_source=diagram(&poisoned,0);let executed_poison=poisoned.execute_foreign_layout_copy(0,poisoned_source).unwrap();let cached_poison=editable_geometry(poisoned_source);assert_eq!(editable_geometry(&executed_poison),expected);assert_ne!(editable_geometry(&executed_poison),cached_poison);
    let mut dragged=p.clone();let source=diagram(&dragged,0).clone();let before=source.children.iter().map(|shape|(shape.x,shape.y,shape.w,shape.h)).collect::<Vec<_>>();let frame=(source.x+913000,source.y+457000,source.w,source.h);diagram_mut(&mut dragged,0).set_frame(frame);dragged.slides[0].dirty=true;let expected_positions=before.iter().map(|(x,y,w,h)|(x+913000,y+457000,*w,*h)).collect::<Vec<_>>();assert_eq!(diagram(&dragged,0).children.iter().map(|shape|(shape.x,shape.y,shape.w,shape.h)).collect::<Vec<_>>(),expected_positions);let reopened=Presentation::open(&dragged.save().unwrap()).unwrap();assert_eq!(diagram(&reopened,0).children.iter().map(|shape|(shape.x,shape.y,shape.w,shape.h)).collect::<Vec<_>>(),expected_positions);
    println!("POI default snake produced {} editable shapes; execution is cache-independent and differs from poisoned cache geometry",expected.len());
}

#[test]
fn optional_external_libreoffice_linear_rule_reports_geometry_or_exact_unsupported_layout(){
    let Ok(path)=std::env::var("PUREOFFICE_LO_SMARTART")else{return;};let bytes=std::fs::read(path).unwrap();let p=Presentation::open(&bytes).unwrap();let source=diagram(&p,0).clone();match p.execute_foreign_layout_copy(0,&source){Err(error)=>{println!("LibreOffice hProcess3 unsupported: {error}; no geometry pass (cached shapes were not used)");assert!(!error.is_empty());},Ok(copy)=>{let shape=copy.children.iter().find(|shape|shape.name.to_ascii_lowercase().contains("background")).expect("hProcess3 execution omitted its background arrow");let width=(shape.w as f64/360.).round()as i64;let height=(shape.h as f64/360.).round()as i64;let left=(shape.x-source.x) as f64/360.;println!("LibreOffice hProcess3 background arrow: width={width} height={height} left_delta={left}");assert!(width>17500);assert!(left.abs()<=1.);assert!(height<=10092);}}
}

/// 组合 read from a file takes its children in another order, fewer, or new
/// ones between them, saved and read back; one that can't be kept stays as it was.
#[test]
fn imported_group_children_change_order_and_number_and_round_trip(){
    let child=|id:u32,x:i64|Shape::new(id,"Child","rect",(x,200,100,100));
    let mut p=Presentation::new();let mut group=Shape::new(900,"Group","rect",(100,200,2000,3000));group.kind=Kind::Group;group.children=vec![child(901,100),child(902,300),child(903,500)];p.slides[0].shapes.push(group);p.slides[0].dirty=true;
    let mut p=Presentation::open(&p.save().unwrap()).unwrap();let at=p.slides[0].shapes.iter().position(|s|s.id==900).unwrap();
    let ids=|p:&Presentation|p.slides[0].shapes[at].children.iter().map(|s|(s.id,s.x)).collect::<Vec<_>>();
    p.slides[0].shapes[at].edit_children(|v|{v.swap(0,2);v.insert(1,child(904,700));v.pop();Ok(())}).unwrap();p.slides[0].dirty=true;
    for _ in 0..2{let want=vec![(903,500),(904,700),(902,300)];assert_eq!(ids(&p),want);p=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(ids(&p),want);p.slides[0].dirty=true;}
    let group=&mut p.slides[0].shapes[at];let before=format!("{group:?}");
    assert!(group.edit_children(|v|{v.clear();Err("no".into())}).is_err());assert!(group.edit_children(|v|{let twice=v[0].clone();v.push(twice);Ok(())}).unwrap_err().contains("duplicate"));
    assert_eq!(format!("{group:?}"),before);
}
