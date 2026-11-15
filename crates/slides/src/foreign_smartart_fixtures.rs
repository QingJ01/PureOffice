use super::*;
use crate::smartart::{Layout,SmartArt};

const IDS: [&str; 4] = [
    "{00000000-0000-0000-0000-000000000001}",
    "{00000000-0000-0000-0000-000000000002}",
    "{00000000-0000-0000-0000-000000000003}",
    "{00000000-0000-0000-0000-000000000004}",
];
const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const DSP: &str = "http://schemas.microsoft.com/office/drawing/2008/diagram";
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
    p.pkg.put(&parts.layout.part,format!(r#"<dgm:layoutDef xmlns:dgm="{DGM}" uniqueId="urn:independent:vendor:timeline"><dgm:title val="Vendor Timeline"/></dgm:layoutDef>"#),Some("application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml"));
    p.pkg.put(&parts.quick_style.part,format!(r#"<dgm:styleDef xmlns:dgm="{DGM}" uniqueId="urn:independent:style"><dgm:title val="Vendor Style"/></dgm:styleDef>"#),Some("application/vnd.openxmlformats-officedocument.drawingml.diagramStyle+xml"));
    p.pkg.put(&parts.colors.part,format!(r#"<dgm:colorsDef xmlns:dgm="{DGM}" uniqueId="urn:independent:colors"><dgm:title val="Vendor Colors"/></dgm:colorsDef>"#),Some("application/vnd.openxmlformats-officedocument.drawingml.diagramColors+xml"));
    p.pkg.put(&parts.drawing.part,drawing,Some("application/vnd.ms-office.drawingml.diagramDrawing+xml"));
    p.pkg.write()
}

fn open_variant(variant:&str)->Presentation { Presentation::open(&handwritten_fixture(variant)).unwrap() }
fn diagram(p:&Presentation, slide:usize)->&Shape { p.slides[slide].shapes.iter().find(|s|s.diagram_parts.is_some()).unwrap() }
fn diagram_mut(p:&mut Presentation, slide:usize)->&mut Shape { p.slides[slide].shapes.iter_mut().find(|s|s.diagram_parts.is_some()).unwrap() }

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
