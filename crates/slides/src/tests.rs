use super::*;
use pureoffice_opc::chart::{ChartKind, Series};
use crate::smartart::{Connection, ElbowAxis, Frame, Layout, SmartArt};

fn set_central_uncompressed_size(bytes: &mut [u8], name: &[u8], size: u32) {
    let eocd = bytes.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    let mut pos = u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(bytes[eocd + 10..eocd + 12].try_into().unwrap());
    for _ in 0..count {
        assert_eq!(&bytes[pos..pos + 4], b"PK\x01\x02");
        let name_len = u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().unwrap()) as usize;
        let extra_len = u16::from_le_bytes(bytes[pos + 30..pos + 32].try_into().unwrap()) as usize;
        let comment_len = u16::from_le_bytes(bytes[pos + 32..pos + 34].try_into().unwrap()) as usize;
        if &bytes[pos + 46..pos + 46 + name_len] == name {
            bytes[pos + 24..pos + 28].copy_from_slice(&size.to_le_bytes());
            return;
        }
        pos += 46 + name_len + extra_len + comment_len;
    }
    panic!("missing ZIP entry {}", String::from_utf8_lossy(name));
}

fn text(t: &str, size: f32) -> TextBody {
    TextBody { paras: vec![Para { runs: vec![Run { text: t.into(), size: Some(size), bold: true, ..Default::default() }], ..Default::default() }], scale: 1., ..Default::default() }
}

#[test]
fn presentation_open_round_trips_and_rejects_oversized_parts() {
    let mut source = Presentation::new();
    let valid = source.save().unwrap();
    let opened = Presentation::open(&valid).unwrap();
    assert_eq!(opened.slides.len(), source.slides.len());

    let mut package = pureoffice_opc::Package::read(&valid).unwrap();
    package.put("ppt/oversized.xml", "<x/>", Some("application/xml"));
    let mut oversized = package.write();
    set_central_uncompressed_size(&mut oversized, b"ppt/oversized.xml", 64 * 1024 * 1024 + 1);
    let before = oversized.clone();
    assert!(Presentation::open(&oversized).is_err());
    assert_eq!(oversized, before);
}

#[test]
fn save_as_checks_content_types_after_applying_target_override() {
    let mut presentation=Presentation::new();
    let main=presentation.pkg.main_part().unwrap();
    presentation.pkg.content_types.overrides.remove(&main);
    let padding="pureoffice/test-padding".to_string();
    presentation.pkg.content_types.overrides.insert(padding.clone(),String::new());
    let limit=pureoffice_opc::ZipLimits::default().max_part_bytes as usize;
    let target_len=limit-1;
    let current_len=presentation.pkg.content_types.to_xml().len();
    assert!(current_len<target_len);
    presentation.pkg.content_types.overrides.insert(padding,"x".repeat(target_len-current_len));
    assert_eq!(presentation.pkg.content_types.to_xml().len(),target_len);

    let saved=presentation.save_as(pureoffice_opc::FileKind::Pptx);
    if let Ok(bytes)=&saved {
        assert!(matches!(pureoffice_opc::ValidatedZip::new(bytes),Err(pureoffice_opc::Error::Limit {kind:pureoffice_opc::LimitKind::PartBytes,..})));
    }
    assert!(saved.is_err(),"target content type must be included in checked serialization");
    assert!(!presentation.pkg.content_types.overrides.contains_key(&main));
}

fn sample_chart() -> Chart {
    Chart {
        title: "Quarterly".into(),
        kind: ChartKind::Line,
        categories: vec!["Q1".into(), "Q2".into()],
        series: vec![Series { name: "Sales".into(), values: vec![Some(2.), Some(4.)], category_formula: None, value_formula: None }],
        colors: vec![],
    }
}

#[test]
fn chart_new_reopen_update_delete_keeps_unrelated_shapes() {
    let mut p = Presentation::new();
    let untouched = p.slides[0].shapes[0].raw.clone();
    let id = p.add_chart(0, sample_chart());
    let original = p.save().unwrap();
    let mut p = Presentation::open(&original).unwrap();
    let shape = p.slides[0].shapes.iter().find(|s| s.id == id).unwrap();
    assert_eq!(shape.kind, Kind::Chart);
    let part = shape.chart_part.clone().unwrap();
    let rid = shape.embed.clone().unwrap();
    assert_eq!(shape.chart.as_ref().unwrap(), &sample_chart());
    assert_eq!(p.pkg.content_type(&part), Some(CHART_CT));
    assert_eq!(p.pkg.target(&p.slides[0].part, &rid).unwrap().target, part);
    assert_eq!(p.slides[0].shapes[0].raw, untouched);
    let original_part = p.pkg.get(&part).unwrap().to_vec();
    p.save().unwrap();
    assert_eq!(p.pkg.get(&part).unwrap(), original_part, "an untouched chart part remains unchanged");
    p.slides[0].shapes.iter_mut().find(|s| s.id == id).unwrap().chart.as_mut().unwrap().title = "Revised".into();
    let mut edited = Presentation::open(&p.save().unwrap()).unwrap();
    assert_eq!(edited.slides[0].shapes.iter().find(|s| s.id == id).unwrap().chart.as_ref().unwrap().title, "Revised");
    assert_ne!(edited.pkg.get(&part).unwrap(), &original_part);
    assert_eq!(edited.slides[0].shapes[0].raw, untouched);
    assert!(edited.remove_chart(0, id));
    assert!(!edited.remove_chart(0, id));
    let deleted = Presentation::open(&edited.save().unwrap()).unwrap();
    assert_eq!(deleted.slides[0].shapes.len(), 2);
    assert_eq!(deleted.slides[0].shapes[0].raw, untouched);
    assert!(!deleted.pkg.has(&part));
    assert!(deleted.pkg.target(&deleted.slides[0].part, &rid).is_none());
}

#[test]
fn smartart_process_hierarchy_cycle_native_roundtrip_edit() {
    for layout in [Layout::Process, Layout::Hierarchy, Layout::Cycle] {
        let mut p = Presentation::new();
        let untouched = p.slides[0].shapes[0].raw.clone();
        let model = SmartArt::sample(layout);
        let id = p.add_smart_art(0, model.clone()).unwrap();
        let mut p = Presentation::open(&p.save().unwrap()).unwrap();
        let shape = p.slides[0].shapes.iter().find(|s| s.id == id).unwrap();
        assert_eq!(shape.kind, Kind::SmartArt);
        assert_eq!(shape.smart_art.as_ref(), Some(&model));
        assert_eq!(p.slides[0].shapes[0].raw, untouched);

        let parts = shape.diagram_parts.clone().unwrap();
        for (part, kind, content_type) in [
            (&parts.data, "diagramData", "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml"),
            (&parts.layout, "diagramLayout", "application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml"),
            (&parts.quick_style, "diagramQuickStyle", "application/vnd.openxmlformats-officedocument.drawingml.diagramStyle+xml"),
            (&parts.colors, "diagramColors", "application/vnd.openxmlformats-officedocument.drawingml.diagramColors+xml"),
            (&parts.drawing, "diagramDrawing", "application/vnd.ms-office.drawingml.diagramDrawing+xml"),
        ] {
            assert_eq!(p.pkg.content_type(&part.part), Some(content_type));
            let rel = p.pkg.target(&p.slides[0].part, &part.rel_id).unwrap();
            assert_eq!(rel.short_kind(), kind);
            assert_eq!(rel.target, part.part);
        }
        let data = p.pkg.text(&parts.data.part).unwrap();
        assert!(data.contains(r#"<dgm:pt modelId="0" type="doc"/>"#));
        assert!(data.contains(r#"type="parOf" srcId="0""#));
        assert!(data.contains("<dgm:t><a:p><a:r>"));
        let layout_xml = p.pkg.text(&parts.layout.part).unwrap();
        assert!(layout_xml.contains(&format!(r#"uniqueId="urn:pureoffice:smartart:v2:{}""#, layout.name())));
        let cache = p.pkg.text(&parts.drawing.part).unwrap();
        assert!(cache.contains("<dsp:spTree>"));
        assert!(cache.contains("<a:prstGeom prst=\"roundRect\">"));
        assert!(smartart_ooxml::node_texts(&cache).contains(&"开始".to_string()));
        assert!(data.contains(&format!(r#"relId="{}""#, parts.drawing.rel_id)));
        let original_data = p.pkg.get(&parts.data.part).unwrap().to_vec();
        let original_cache = p.pkg.get(&parts.drawing.part).unwrap().to_vec();
        p.save().unwrap();
        assert_eq!(p.pkg.get(&parts.data.part).unwrap(), original_data);
        assert_eq!(p.pkg.get(&parts.drawing.part).unwrap(), original_cache);

        let shape = p.slides[0].shapes.iter_mut().find(|s| s.id == id).unwrap();
        shape.smart_art.as_mut().unwrap().nodes[0].text = "Revised".into();
        shape.x += 100;
        shape.dirty = true;
        p.slides[0].dirty = true;
        let edited = Presentation::open(&p.save().unwrap()).unwrap();
        let shape = edited.slides[0].shapes.iter().find(|s| s.id == id).unwrap();
        assert_eq!(shape.kind, Kind::SmartArt);
        assert_eq!(shape.smart_art.as_ref().unwrap().nodes[0].text, "Revised");
        assert_eq!(shape.diagram_parts.as_ref().unwrap(), &parts);
        assert_eq!(edited.slides[0].shapes[0].raw, untouched);
        assert_eq!(shape.x, 1524100);
        assert!(edited.pkg.text(&parts.data.part).unwrap().contains("<a:t>Revised</a:t>"));
        assert!(smartart_ooxml::node_texts(&edited.pkg.text(&parts.drawing.part).unwrap()).contains(&"Revised".to_string()));
    }
}

#[test]
fn unsupported_smartart_keeps_frame_parts_and_cached_shapes() {
    let mut source = Presentation::new();
    let id = source.add_smart_art(0, SmartArt::sample(Layout::Process)).unwrap();
    let mut p = Presentation::open(&source.save().unwrap()).unwrap();
    let parts = p.slides[0].shapes.iter().find(|s| s.id == id).unwrap().diagram_parts.clone().unwrap();
    let original_layout=p.pkg.text(&parts.layout.part).unwrap();
    let layout = original_layout.replace("urn:pureoffice:smartart:v2:process", "urn:external:unknown-layout");
    assert_ne!(layout,original_layout);
    p.pkg.put(&parts.layout.part, layout, Some("application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml"));
    let mut p = Presentation::open(&p.pkg.write()).unwrap();
    let shape = p.slides[0].shapes.iter().find(|s| s.id == id).unwrap();
    assert_eq!(shape.kind, Kind::Group);
    assert_eq!(shape.smart_art, None);
    assert_eq!(shape.children.iter().filter(|s| s.text.is_some()).count(), 3);
    assert!(shape.children.iter().any(|s| s.text.as_ref().is_some_and(|t| t.paras.iter().flat_map(|p| &p.runs).any(|r| r.text == "开始"))));
    let frame = shape.raw.clone();
    let data = p.pkg.get(&parts.data.part).unwrap().to_vec();
    let layout = p.pkg.get(&parts.layout.part).unwrap().to_vec();
    let rels = p.pkg.rels(&p.slides[0].part);

    p.slides[0].shapes[0].x += 1;
    p.slides[0].shapes[0].dirty = true;
    p.slides[0].dirty = true;
    let reopened = Presentation::open(&p.save().unwrap()).unwrap();
    let shape = reopened.slides[0].shapes.iter().find(|s| s.id == id).unwrap();
    assert_eq!(shape.kind, Kind::Group);
    assert_eq!(shape.raw, frame);
    assert_eq!(reopened.pkg.get(&parts.data.part).unwrap(), data);
    assert_eq!(reopened.pkg.get(&parts.layout.part).unwrap(), layout);
    assert_eq!(reopened.pkg.rels(&reopened.slides[0].part), rels);
    assert!(reopened.pkg.text(&reopened.slides[0].part).unwrap().contains("<dgm:relIds"));
    assert!(!reopened.pkg.text(&reopened.slides[0].part).unwrap().contains("<p:grpSp>"));
}

#[test]
fn smartart_palette_styles_native_data_cache_and_round_trip() {
    use crate::smartart::Style;
    for style in [Style::Flat,Style::Outline,Style::Shadow] {
        let mut p=Presentation::new(); let mut art=SmartArt::sample(Layout::Hierarchy); art.colors=vec![0x112233,0xAABBCC]; art.style=style;
        let id=p.add_smart_art(0,art.clone()).unwrap(); let mut back=Presentation::open(&p.save().unwrap()).unwrap(); let shape=back.slides[0].shapes.iter().find(|s|s.id==id).unwrap(); assert_eq!(shape.smart_art.as_ref(),Some(&art));
        let parts=shape.diagram_parts.clone().unwrap(); let data=back.pkg.text(&parts.data.part).unwrap(); let cache=back.pkg.text(&parts.drawing.part).unwrap();
        for xml in [&data,&cache] { assert!(xml.contains("112233") && xml.contains("AABBCC")); assert_eq!(xml.contains("outerShdw"),style==Style::Shadow); assert_eq!(xml.contains("<a:noFill/>"),style==Style::Outline); }
        let original=back.pkg.get(&parts.drawing.part).unwrap().to_vec(); back.save().unwrap(); assert_eq!(back.pkg.get(&parts.drawing.part).unwrap(),original);
        let mut edited=art.with_text("Director\n  Engineering\n  Sales").unwrap();edited.add_node("Support",Some(1)).unwrap();
        let shape=back.slides[0].shapes.iter_mut().find(|s|s.id==id).unwrap(); shape.smart_art=Some(edited); shape.dirty=true; back.slides[0].dirty=true;
        let edited=Presentation::open(&back.save().unwrap()).unwrap(); let shape=edited.slides[0].shapes.iter().find(|s|s.id==id).unwrap(); assert_eq!(shape.smart_art.as_ref().unwrap().colors,art.colors); assert_eq!(shape.smart_art.as_ref().unwrap().style,style); assert_eq!(shape.smart_art.as_ref().unwrap().nodes.len(),4); assert_eq!(shape.diagram_parts.as_ref(),Some(&parts));
    }
}

#[test]
fn smartart_v2_identity_frames_and_explicit_cycles_survive_two_round_trips(){
    let mut art=SmartArt::from_text(Layout::Radial,"A\nB\nC").unwrap();art.set_node_text(1,"A\rline").unwrap();
    art.set_node_frame(2,Frame::new(0.1,0.2,0.25,0.2)).unwrap();
    art.set_connections(Some(vec![Connection{source:1,target:2},Connection{source:2,target:1}])).unwrap();
    art.remove_node(3).unwrap();let new_id=art.add_node("D",None).unwrap();assert_eq!(new_id,4);
    let mut p=Presentation::new();let shape_id=p.add_smart_art(0,art.clone()).unwrap();
    let first=Presentation::open(&p.save().unwrap()).unwrap();
    assert_eq!(first.slides[0].shapes.iter().find(|shape|shape.id==shape_id).unwrap().smart_art.as_ref(),Some(&art));
    let second=Presentation::open(&first.clone().save().unwrap()).unwrap();
    assert_eq!(second.slides[0].shapes.iter().find(|shape|shape.id==shape_id).unwrap().smart_art.as_ref(),Some(&art));
    let parts=second.slides[0].shapes.iter().find(|shape|shape.id==shape_id).unwrap().diagram_parts.as_ref().unwrap();
    let data=second.pkg.text(&parts.data.part).unwrap();let cache=second.pkg.text(&parts.drawing.part).unwrap();
    assert!(data.contains("urn:pureoffice:smartart:v2")&&data.contains("nextNodeId=\"5\""));
    assert!(data.contains("<po:connections>")&&cache.contains("modelId=\"{00000000-0000-0000-0000-000000000002}\""));
    assert!(cache.contains("<a:stCxn")&&cache.contains("<a:endCxn"));
}

#[test]
fn smartart_special_labels_survive_two_round_trips(){
    let mut art=SmartArt::from_text(Layout::Hierarchy,"Root\n  First\n  Last").unwrap();
    art.set_node_text(1,"").unwrap();
    for label in ["","middle\nline","tail\n","carriage\rreturn","\ttab\t","  padded  ","\"quoted\" \\ slash",""]{art.add_node(label,Some(2)).unwrap();}
    let expected=art.clone();let mut p=Presentation::new();let id=p.add_smart_art(0,art).unwrap();
    for _ in 0..2{p=Presentation::open(&p.save().unwrap()).unwrap();let actual=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art.as_ref();assert_eq!(actual,Some(&expected));}
}

#[test]
fn smartart_new_layouts_round_trip_with_exact_v2_urns(){
    for layout in [Layout::List,Layout::Grid,Layout::Radial,Layout::Pyramid]{let mut p=Presentation::new();let mut art=SmartArt::from_text(layout,"A\nB\nC").unwrap();if layout==Layout::Grid{art.set_connections(Some(vec![])).unwrap();}let id=p.add_smart_art(0,art.clone()).unwrap();let reopened=Presentation::open(&p.save().unwrap()).unwrap();let shape=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.smart_art.as_ref(),Some(&art));let parts=shape.diagram_parts.as_ref().unwrap();let layout_xml=reopened.pkg.text(&parts.layout.part).unwrap();assert!(layout_xml.contains(&format!("urn:pureoffice:smartart:v2:{}",layout.name())));assert!(layout_xml.contains("cacheLayoutOnly"));}
}

#[test]
fn smartart_v2_five_part_bytes_match_dc6cc1cf_golden(){
    fn fingerprint(bytes:&[u8])->u64{bytes.iter().fold(14_695_981_039_346_656_037u64,|hash,byte|(hash^u64::from(*byte)).wrapping_mul(1_099_511_628_211))}
    let golden:[ [&str;5];14 ]=[
        ["2661:fbf392abf32139f0","685:76570f94db64a869","604:ee84e1fec69df859","569:8901d9ebd0589381","3660:4ca0e63c369f0fda"],
        ["2835:458f126558fe077c","685:76570f94db64a869","604:ee84e1fec69df859","569:8901d9ebd0589381","4608:e89d30aeae23f1a6"],
        ["2661:fbf392abf32139f0","1082:d06b32d5c27434cd","604:ee84e1fec69df859","569:8901d9ebd0589381","3659:32d82e5aca1e14d1"],
        ["2835:458f126558fe077c","1082:d06b32d5c27434cd","604:ee84e1fec69df859","569:8901d9ebd0589381","4607:05d90f6bdf684725"],
        ["2661:fbf392abf32139f0","683:b83ec469160e65e4","604:ee84e1fec69df859","569:8901d9ebd0589381","3658:1e5119a7795e906d"],
        ["2835:458f126558fe077c","683:b83ec469160e65e4","604:ee84e1fec69df859","569:8901d9ebd0589381","4606:c0f75651d50faed1"],
        ["2661:fbf392abf32139f0","855:9457c5a5a6acabce","604:ee84e1fec69df859","569:8901d9ebd0589381","3659:6670e408e38d522c"],
        ["2835:458f126558fe077c","855:9457c5a5a6acabce","604:ee84e1fec69df859","569:8901d9ebd0589381","4607:2cb02a32841d2a88"],
        ["2661:fbf392abf32139f0","855:93ed8dbfebcf14fe","604:ee84e1fec69df859","569:8901d9ebd0589381","3659:e36c3ffa6ad6c96e"],
        ["2835:458f126558fe077c","855:93ed8dbfebcf14fe","604:ee84e1fec69df859","569:8901d9ebd0589381","4607:74adbf40cda32a22"],
        ["2661:fbf392abf32139f0","859:59a5b69bff23586a","604:ee84e1fec69df859","569:8901d9ebd0589381","3657:309d4bba46811026"],
        ["2835:458f126558fe077c","859:59a5b69bff23586a","604:ee84e1fec69df859","569:8901d9ebd0589381","4605:cfefdc99b7f9c76a"],
        ["2661:fbf392abf32139f0","861:d26ac30bda795b96","604:ee84e1fec69df859","569:8901d9ebd0589381","3660:ef008cfe886c0542"],
        ["2835:458f126558fe077c","861:d26ac30bda795b96","604:ee84e1fec69df859","569:8901d9ebd0589381","4608:3648fa6e9c9828de"],
    ];
    let mut row=0;for layout in [Layout::Process,Layout::Hierarchy,Layout::Cycle,Layout::List,Layout::Grid,Layout::Radial,Layout::Pyramid]{for (name,edges) in [("empty",vec![]),("bidirectional",vec![Connection{source:1,target:2},Connection{source:2,target:1}])]{let mut art=SmartArt::from_text(layout,"A\nB\nC").unwrap();art.set_node_text(1,"urn:pureoffice:smartart:v2 urn:pureoffice:smartart:v3 version=\"3\" <tag> & 中文").unwrap();art.set_node_frame(1,Frame::new(0.1,0.2,0.25,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.6,0.6,0.2,0.2)).unwrap();art.set_connections(Some(edges)).unwrap();assert!(art.routes.is_empty());let mut p=Presentation::new();let id=p.add_smart_art(0,art).unwrap();p.save().unwrap();let shape=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let parts=shape.diagram_parts.as_ref().unwrap();let actual=[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing].iter().map(|part|{let bytes=p.pkg.get(&part.part).unwrap();format!("{}:{:016x}",bytes.len(),fingerprint(bytes))}).collect::<Vec<_>>();assert_eq!(actual,golden[row].iter().map(|value|value.to_string()).collect::<Vec<_>>(),"{layout:?}/{name} v2 parts differ from dc6cc1cf");row+=1;}}
}

#[test]
fn smartart_v3_routes_roundtrip_and_empty_routes_return_to_v2(){
    fn snapshot(p:&Presentation,id:u32)->Vec<Vec<u8>>{let shape=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let parts=shape.diagram_parts.as_ref().unwrap();[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing].iter().map(|part|p.pkg.get(&part.part).unwrap().to_vec()).collect()}
    for layout in [Layout::Process,Layout::Hierarchy,Layout::Cycle,Layout::List,Layout::Grid,Layout::Radial,Layout::Pyramid]{
        let first=Connection{source:1,target:2};let second=Connection{source:2,target:1};let mut art=SmartArt::from_text(layout,"A\nB\nC").unwrap();art.set_connections(Some(vec![first,second])).unwrap();art.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.6,0.6,0.2,0.2)).unwrap();art.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();art.set_connection_route(second,Some(ElbowAxis::Vertical)).unwrap();
        let mut p=Presentation::new();let id=p.add_smart_art(0,art.clone()).unwrap();let raw=p.save().unwrap();let mut first_save=Presentation::open(&raw).unwrap();let shape=first_save.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.smart_art.as_ref(),Some(&art));let parts=shape.diagram_parts.as_ref().unwrap();let data=first_save.pkg.text(&parts.data.part).unwrap();let layout_xml=first_save.pkg.text(&parts.layout.part).unwrap();let cache=first_save.pkg.text(&parts.drawing.part).unwrap();assert!(data.contains("urn:pureoffice:smartart:v3")&&data.contains("version=\"3\"")&&data.contains("<po:routes><po:route source=\"1\" target=\"2\" axis=\"horizontal\"/><po:route source=\"2\" target=\"1\" axis=\"vertical\"/></po:routes>"));assert!(layout_xml.contains(&format!("urn:pureoffice:smartart:v3:{}",layout.name()))&&layout_xml.contains("cacheLayoutOnly version=\"3\""));assert!(cache.contains("<a:custGeom>"));assert!(cache.contains("<a:stCxn id=\"4\" idx=\"3\"/><a:endCxn id=\"5\" idx=\"1\"/>"));assert!(cache.contains("<a:stCxn id=\"5\" idx=\"0\"/><a:endCxn id=\"4\" idx=\"2\"/>"));let bytes=snapshot(&first_save,id);let second_raw=first_save.save().unwrap();let mut second_save=Presentation::open(&second_raw).unwrap();assert_eq!(snapshot(&second_save,id),bytes);let third_raw=second_save.save().unwrap();let third_save=Presentation::open(&third_raw).unwrap();assert_eq!(snapshot(&third_save,id),bytes);
    }
    let first=Connection{source:1,target:2};let second=Connection{source:2,target:1};let mut art=SmartArt::from_text(Layout::Process,"A\nB").unwrap();art.set_connections(Some(vec![first,second])).unwrap();art.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();let mut p=Presentation::new();let id=p.add_smart_art(0,art).unwrap();let mut saved=Presentation::open(&p.save().unwrap()).unwrap();saved.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap().smart_art.as_mut().unwrap().set_connection_route(first,None).unwrap();let raw=saved.save().unwrap();let mut v2=Presentation::open(&raw).unwrap();let shape=v2.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let parts=shape.diagram_parts.as_ref().unwrap();assert!(v2.pkg.text(&parts.data.part).unwrap().contains("urn:pureoffice:smartart:v2"));assert!(!v2.pkg.text(&parts.data.part).unwrap().contains("po:routes"));assert!(v2.pkg.text(&parts.layout.part).unwrap().contains("urn:pureoffice:smartart:v2:process"));let bytes=snapshot(&v2,id);let next=Presentation::open(&v2.save().unwrap()).unwrap();assert_eq!(snapshot(&next,id),bytes);
}

#[test]
fn malformed_v3_smartart_stays_opaque_and_preserves_all_parts(){
    fn change_number_from(raw:&str,after:&str,marker:&str,value:&str)->String{let base=raw.find(after).unwrap();let start=base+raw[base..].find(marker).unwrap()+marker.len();let end=start+raw[start..].find('"').unwrap();let mut changed=raw.to_string();changed.replace_range(start..end,value);changed}
    fn change_first_number(raw:&str,marker:&str,value:&str)->String{change_number_from(raw,"",marker,value)}
    fn without_element(raw:&str,open:&str,close:&str)->String{let start=raw.find(open).unwrap();let end=start+raw[start..].find(close).unwrap()+close.len();format!("{}{}",&raw[..start],&raw[end..])}
    let first=Connection{source:1,target:2};let second=Connection{source:2,target:1};let mut art=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();art.set_connections(Some(vec![first,second])).unwrap();art.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();art.set_connection_route(second,Some(ElbowAxis::Vertical)).unwrap();let mut source=Presentation::new();let id=source.add_smart_art(0,art).unwrap();let valid=source.save().unwrap();
    let route_a=r#"<po:route source="1" target="2" axis="horizontal"/>"#;let route_b=r#"<po:route source="2" target="1" axis="vertical"/>"#;
    for kind in ["namespace","unknown-version","extra-route-attr","duplicate-routes","unsorted-routes","missing-connections","unknown-edge","route-namespace","wrong-port","cache-point","extreme-extent","offset-overflow"]{
        let mut damaged=Presentation::open(&valid).unwrap();let shape=damaged.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let parts=shape.diagram_parts.as_ref().unwrap().clone();let data=damaged.pkg.text(&parts.data.part).unwrap();let cache=damaged.pkg.text(&parts.drawing.part).unwrap();
        match kind{
            "namespace"=>damaged.pkg.put(&parts.data.part,data.replace(r#"xmlns:po="urn:pureoffice:smartart:v3""#,r#"xmlns:po="urn:wrong:smartart""#),None),
            "unknown-version"=>damaged.pkg.put(&parts.data.part,data.replace(r#"version="3""#,r#"version="4""#),None),
            "extra-route-attr"=>damaged.pkg.put(&parts.data.part,data.replace(r#"axis="horizontal""#,r#"axis="horizontal" extra="x""#),None),
            "duplicate-routes"=>damaged.pkg.put(&parts.data.part,data.replace("</po:smartArt>",&format!("<po:routes>{route_a}</po:routes></po:smartArt>")),None),
            "unsorted-routes"=>damaged.pkg.put(&parts.data.part,data.replace(&format!("{route_a}{route_b}"),&format!("{route_b}{route_a}")),None),
            "missing-connections"=>damaged.pkg.put(&parts.data.part,without_element(&data,"<po:connections>","</po:connections>"),None),
            "unknown-edge"=>damaged.pkg.put(&parts.data.part,data.replace(r#"<po:route source="1" target="2""#,r#"<po:route source="99" target="2""#),None),
            "route-namespace"=>damaged.pkg.put(&parts.data.part,data.replace("<po:routes>","<po:routes xmlns:po=\"urn:wrong\">"),None),
            "wrong-port"=>damaged.pkg.put(&parts.drawing.part,cache.replace(r#"<a:stCxn id="4" idx="3"/>"#,r#"<a:stCxn id="4" idx="0"/>"#),None),
            "cache-point"=>damaged.pkg.put(&parts.drawing.part,change_first_number(&cache,r#"<a:moveTo><a:pt x=""#,"1"),None),
            "extreme-extent"=>damaged.pkg.put(&parts.drawing.part,change_first_number(&cache,r#"<a:chExt cx=""#,"9223372036854775807"),None),
            _=>damaged.pkg.put(&parts.drawing.part,change_number_from(&cache,"<dsp:sp ",r#"<a:off x=""#,"9223372036854775807"),None),
        }
        let names=[&parts.data.part,&parts.layout.part,&parts.quick_style.part,&parts.colors.part,&parts.drawing.part];let before=names.iter().map(|name|damaged.pkg.get(name.as_str()).unwrap().to_vec()).collect::<Vec<_>>();let mut reopened=Presentation::open(&damaged.pkg.write()).unwrap();let shape=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert!(shape.smart_art.is_none(),"{kind} must fail closed");assert!(shape.diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().read_only_reason().is_some());assert_eq!(shape.kind,crate::Kind::Group);
        for _ in 0..2{reopened=Presentation::open(&reopened.save().unwrap()).unwrap();for (name,bytes) in names.iter().zip(&before){assert_eq!(reopened.pkg.get(name.as_str()),Some(bytes.as_slice()),"{kind} v3 parts must remain byte-identical");}}
    }
}

#[test]
fn smartart_v3_roundtrips_protocol_like_text_without_rewriting_it(){
    for layout in [Layout::Process,Layout::Hierarchy,Layout::Cycle,Layout::List,Layout::Grid,Layout::Radial,Layout::Pyramid]{
        let first=Connection{source:1,target:2};let second=Connection{source:2,target:1};let mut art=SmartArt::from_text(layout,"A\nB\nC").unwrap();art.set_node_text(1,"urn:pureoffice:smartart:v2 urn:pureoffice:smartart:v3 version=\"3\" <node> & 中文").unwrap();art.set_node_text(2,"").unwrap();art.set_node_text(3,"引号 \" & <标签> 中文").unwrap();art.set_connections(Some(vec![first,second])).unwrap();art.set_connection_route(first,Some(ElbowAxis::Horizontal)).unwrap();art.set_connection_route(second,Some(ElbowAxis::Vertical)).unwrap();
        let mut p=Presentation::new();let id=p.add_smart_art(0,art.clone()).unwrap();for _ in 0..2{p=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art.as_ref(),Some(&art));}
    }
}

#[test]
fn routed_smartart_rejects_unsafe_emu_extents_atomically(){
    let edge=Connection{source:1,target:2};let mut art=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();art.set_connections(Some(vec![edge])).unwrap();art.set_connection_route(edge,Some(ElbowAxis::Horizontal)).unwrap();
    for width in [1,1_000_000_001,i64::MAX]{let mut p=Presentation::new();let id=p.add_smart_art(0,art.clone()).unwrap();let package=p.pkg.write();let shape=p.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap();shape.w=width;shape.dirty=true;shape.smart_art.as_mut().unwrap().set_node_text(1,"extent test").unwrap();let before=shape.smart_art.clone();assert!(p.save().is_err(),"extent {width} must be rejected");assert_eq!(p.pkg.write(),package,"extent {width} must not modify package parts");assert_eq!(p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art,before);}
}

#[test]
fn smartart_legacy_v1_package_reads_without_upgrade_then_upgrades_on_edit(){
    for layout in [Layout::Process,Layout::Hierarchy,Layout::Cycle] {
        let mut source=Presentation::new();
        let art=SmartArt::sample(layout);
        let id=source.add_smart_art(0,art.clone()).unwrap();
        let saved=source.save().unwrap();
        let mut p=Presentation::open(&saved).unwrap();
        let parts=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().diagram_parts.clone().unwrap();
        let mut data=p.pkg.text(&parts.data.part).unwrap();
        for node_id in 1..=art.nodes.len() {
            let stable=format!("{{00000000-0000-0000-0000-{node_id:012X}}}");
            data=data.replace(&stable,&node_id.to_string());
        }
        let start=data.find("<dgm:ext uri=\"urn:pureoffice:smartart:v2\">").unwrap();
        let end=start+data[start..].find("</dgm:ext>").unwrap()+"</dgm:ext>".len();
        data.replace_range(start..end,"");
        p.pkg.put(&parts.data.part,data,None);
        let v1_uri=format!("urn:pureoffice:{}",layout.name());
        let v2_uri=format!("urn:pureoffice:smartart:v2:{}",layout.name());
        let current_layout=p.pkg.text(&parts.layout.part).unwrap();
        let layout_xml=current_layout.replace(&v2_uri,&v1_uri);
        assert_ne!(layout_xml,current_layout);
        p.pkg.put(&parts.layout.part,layout_xml,None);
        let mut reopened=Presentation::open(&p.pkg.write()).unwrap();
        assert_eq!(reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art.as_ref(),Some(&art));
        let untouched=Presentation::open(&reopened.save().unwrap()).unwrap();
        assert!(untouched.pkg.text(&parts.layout.part).unwrap().contains(&v1_uri));
        reopened=untouched;
        reopened.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap().smart_art.as_mut().unwrap().set_node_frame(1,Frame::new(0.1,0.2,0.3,0.25)).unwrap();
        let upgraded=Presentation::open(&reopened.save().unwrap()).unwrap();
        let shape=upgraded.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();
        assert_eq!(shape.smart_art.as_ref().unwrap().nodes[0].frame,Some(Frame::new(0.1,0.2,0.3,0.25)));
        assert!(upgraded.pkg.text(&parts.layout.part).unwrap().contains(&v2_uri));
    }
}
#[test]
fn smartart_invalid_save_and_untrusted_v2_parts_fail_closed(){
    let mut source=Presentation::new();
    let id=source.add_smart_art(0,SmartArt::sample(Layout::Process)).unwrap();
    let original=source.save().unwrap();
    let mut p=Presentation::open(&original).unwrap();
    let parts=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().diagram_parts.clone().unwrap();
    let original_package=p.pkg.write();
    p.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap().smart_art.as_mut().unwrap().nodes[0].frame=Some(Frame::new(f32::NAN,0.1,0.2,0.2));
    assert!(p.save().is_err());
    assert_eq!(p.pkg.write(),original_package);
    let mut nested=Presentation::open(&original).unwrap();
    let index=nested.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap();
    let mut child=nested.slides[0].shapes.remove(index);child.smart_art.as_mut().unwrap().nodes[0].frame=Some(Frame::new(f32::NAN,0.1,0.2,0.2));
    let mut group=Shape::new(99,"nested","rect",(0,0,100,100));group.kind=Kind::Group;group.children.push(child);nested.slides[0].shapes.push(group);
    let nested_original=nested.pkg.write();assert!(nested.save().is_err());assert_eq!(nested.pkg.write(),nested_original);
    let part_list=[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing];
    let mut damaged_base=Presentation::open(&original).unwrap();
    let data=damaged_base.pkg.text(&parts.data.part).unwrap().replace("nextNodeId=\"4\"","nextNodeId=\"2\"");
    damaged_base.pkg.put(&parts.data.part,data,None);
    let damaged=damaged_base.pkg.write();
    let damaged_parts:Vec<_>=part_list.iter().map(|part|damaged_base.pkg.get(&part.part).unwrap().to_vec()).collect();
    let mut read=Presentation::open(&damaged).unwrap();
    assert!(read.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art.is_none());
    read.save().unwrap();
    for (part,bytes) in part_list.iter().zip(&damaged_parts){assert_eq!(read.pkg.get(&part.part),Some(bytes.as_slice()));}
    let mut mismatch_base=Presentation::open(&original).unwrap();
    let old_layout=mismatch_base.pkg.text(&parts.layout.part).unwrap();
    let layout=old_layout.replace("urn:pureoffice:smartart:v2:process","urn:pureoffice:process");
    assert_ne!(layout,old_layout);mismatch_base.pkg.put(&parts.layout.part,layout,None);
    let mismatch=mismatch_base.pkg.write();
    let mismatch_parts:Vec<_>=part_list.iter().map(|part|mismatch_base.pkg.get(&part.part).unwrap().to_vec()).collect();
    let mut read=Presentation::open(&mismatch).unwrap();
    let shape=read.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();
    assert!(shape.smart_art.is_none());
    assert!(shape.diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().read_only_reason().is_some());
    read.save().unwrap();
    for (part,bytes) in part_list.iter().zip(&mismatch_parts){assert_eq!(read.pkg.get(&part.part),Some(bytes.as_slice()));}
    let mut future_base=Presentation::open(&original).unwrap();
    let old_layout=future_base.pkg.text(&parts.layout.part).unwrap();
    let layout=old_layout.replace("urn:pureoffice:smartart:v2:process","urn:pureoffice:smartart:v3:process");
    assert_ne!(layout,old_layout);future_base.pkg.put(&parts.layout.part,layout,None);
    let future=future_base.pkg.write();
    let future_parts:Vec<_>=part_list.iter().map(|part|future_base.pkg.get(&part.part).unwrap().to_vec()).collect();
    let mut read=Presentation::open(&future).unwrap();
    assert!(read.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art.is_none());
    read.save().unwrap();
    for (part,bytes) in part_list.iter().zip(&future_parts){assert_eq!(read.pkg.get(&part.part),Some(bytes.as_slice()));}
    let mut corrupt_base=Presentation::open(&original).unwrap();
    corrupt_base.pkg.put(&parts.layout.part,"<broken",None);
    let corrupt=corrupt_base.pkg.write();
    let corrupt_parts:Vec<_>=part_list.iter().map(|part|corrupt_base.pkg.get(&part.part).unwrap().to_vec()).collect();
    let mut read=Presentation::open(&corrupt).unwrap();
    assert!(read.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art.is_none());
    read.save().unwrap();
    for (part,bytes) in part_list.iter().zip(&corrupt_parts){assert_eq!(read.pkg.get(&part.part),Some(bytes.as_slice()));}
}

#[test]
fn smartart_v2_cache_and_namespace_mismatches_remain_opaque(){
    let mut source=Presentation::new();let id=source.add_smart_art(0,SmartArt::sample(Layout::Process)).unwrap();let original=source.save().unwrap();let opened=Presentation::open(&original).unwrap();let parts=opened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().diagram_parts.clone().unwrap();let part_list=[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing];
    let base=Presentation::open(&original).unwrap();let stable="{00000000-0000-0000-0000-000000000001}";
    let mut bad_model_id=base.clone();let cache=bad_model_id.pkg.text(&parts.drawing.part).unwrap();let changed=cache.replace(&format!(r#"<dsp:sp modelId="{stable}""#),r#"<dsp:sp modelId="not-the-node""#);assert_ne!(changed,cache);bad_model_id.pkg.put(&parts.drawing.part,changed,None);
    let mut bad_text=base.clone();let cache=bad_text.pkg.text(&parts.drawing.part).unwrap();let changed=cache.replace("<a:t>开始</a:t>","<a:t>changed</a:t>");assert_ne!(changed,cache);bad_text.pkg.put(&parts.drawing.part,changed,None);
    let mut bad_geometry=base.clone();let cache=bad_geometry.pkg.text(&parts.drawing.part).unwrap();let node_tag=format!(r#"<dsp:sp modelId="{stable}""#);let shape_at=cache.find(&node_tag).unwrap();let off_at=shape_at+cache[shape_at..].find("<a:off x=\"").unwrap();let off_end=off_at+cache[off_at..].find("/>").unwrap()+2;let changed_off=cache[off_at..off_end].replacen("x=\"","x=\"1",1);let changed=format!("{}{}{}",&cache[..off_at],changed_off,&cache[off_end..]);assert_ne!(changed,cache);bad_geometry.pkg.put(&parts.drawing.part,changed,None);
    let mut bad_effect=base.clone();let cache=bad_effect.pkg.text(&parts.drawing.part).unwrap();let shape_at=cache.find(&format!(r#"<dsp:sp modelId="{stable}""#)).unwrap();let close=shape_at+cache[shape_at..].find("</dsp:spPr>").unwrap();let changed=format!("{}<a:effectLst><a:outerShdw blurRad=\"1\"/></a:effectLst>{}",&cache[..close],&cache[close..]);assert_ne!(changed,cache);bad_effect.pkg.put(&parts.drawing.part,changed,None);
    let mut bad_rotation=base.clone();let cache=bad_rotation.pkg.text(&parts.drawing.part).unwrap();let shape_at=cache.find(&format!(r#"<dsp:sp modelId="{stable}""#)).unwrap();let xfrm_at=shape_at+cache[shape_at..].find("<a:xfrm>").unwrap();let changed=cache.replacen(&cache[xfrm_at..xfrm_at+8],"<a:xfrm rot=\"5400000\">",1);assert_ne!(changed,cache);bad_rotation.pkg.put(&parts.drawing.part,changed,None);
    let mut bad_style=base.clone();let cache=bad_style.pkg.text(&parts.drawing.part).unwrap();let shape_at=cache.find(&format!(r#"<dsp:sp modelId="{stable}""#)).unwrap();let tail=&cache[shape_at..];let changed=format!("{}{}",&cache[..shape_at],tail.replacen("schemeClr val=\"accent1\"","schemeClr val=\"accent2\"",1));assert_ne!(changed,cache);bad_style.pkg.put(&parts.drawing.part,changed,None);
    let mut bad_overflow=base.clone();let cache=bad_overflow.pkg.text(&parts.drawing.part).unwrap();let node_tag=format!(r#"<dsp:sp modelId="{stable}""#);let shape_at=cache.find(&node_tag).unwrap();let off_at=shape_at+cache[shape_at..].find("<a:off x=\"").unwrap();let off_end=off_at+cache[off_at..].find("/>").unwrap()+2;let changed_off=cache[off_at..off_end].replacen("x=\"","x=\"1",1);let cache=format!("{}{}{}",&cache[..off_at],changed_off,&cache[off_end..]);let ext_at=shape_at+cache[shape_at..].find("<a:ext cx=\"").unwrap();let ext_end=ext_at+cache[ext_at..].find("/>").unwrap()+2;let old_ext=&cache[ext_at..ext_end];let value_start=old_ext.find("cx=\"").unwrap()+4;let value_end=value_start+old_ext[value_start..].find('"').unwrap();let mut changed_ext=old_ext.to_string();changed_ext.replace_range(value_start..value_end,&i64::MAX.to_string());let changed=format!("{}{}{}",&cache[..ext_at],changed_ext,&cache[ext_end..]);assert_ne!(changed,cache);bad_overflow.pkg.put(&parts.drawing.part,changed,None);
    let mut bad_namespace=base.clone();let data=bad_namespace.pkg.text(&parts.data.part).unwrap();let changed=data.replace(r#"xmlns:po="urn:pureoffice:smartart:v2""#,r#"xmlns:po="urn:wrong:namespace""#);assert_ne!(changed,data);bad_namespace.pkg.put(&parts.data.part,changed,None);
    let mut bad_version=base.clone();let data=bad_version.pkg.text(&parts.data.part).unwrap();let changed=data.replace("po:smartArt version=\"2\"","po:smartArt version=\"99\"");assert_ne!(changed,data);bad_version.pkg.put(&parts.data.part,changed,None);
    for damaged in [bad_model_id,bad_text,bad_geometry,bad_overflow,bad_effect,bad_rotation,bad_style,bad_namespace,bad_version]{let package=damaged.pkg.write();let before:Vec<_>=part_list.iter().map(|part|damaged.pkg.get(&part.part).unwrap().to_vec()).collect();let mut read=Presentation::open(&package).unwrap();let shape=read.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert!(shape.smart_art.is_none());assert!(shape.diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().read_only_reason().is_some());read.save().unwrap();for (part,bytes) in part_list.iter().zip(&before){assert_eq!(read.pkg.get(&part.part),Some(bytes.as_slice()));}}
}

#[test]
fn smartart_add_rejects_invalid_models_without_package_or_slide_mutation(){let mut p=Presentation::new();let before=p.pkg.write();let shapes=p.slides[0].shapes.len();let mut art=SmartArt::sample(Layout::Process);art.nodes[0].id=0;assert!(p.add_smart_art(0,art).is_err());assert!(p.add_smart_art(9,SmartArt::sample(Layout::Process)).is_err());assert_eq!(p.slides[0].shapes.len(),shapes);assert_eq!(p.pkg.write(),before);p.slides[0].shapes.push(Shape::new(u32::MAX,"full","rect",(0,0,100,100)));let overflow_package=p.pkg.write();let overflow_shapes=p.slides[0].shapes.len();assert!(p.add_smart_art(0,SmartArt::sample(Layout::Process)).is_err());assert_eq!(p.slides[0].shapes.len(),overflow_shapes);assert_eq!(p.pkg.write(),overflow_package);}

#[test]
fn smartart_generated_parts_preflight_is_atomic_and_roundtrips_within_budgets(){
    let mut large=SmartArt::sample(Layout::Process);large.nodes[0].text="x".repeat(500_000);let large_expected=large.clone();let mut p=Presentation::new();let large_id=p.add_smart_art(0,large).unwrap();for _ in 0..2{let bytes=p.save().unwrap();p=Presentation::open(&bytes).unwrap();assert_eq!(p.slides[0].shapes.iter().find(|shape|shape.id==large_id).unwrap().smart_art.as_ref(),Some(&large_expected));}
    let mut oversized=SmartArt::sample(Layout::Process);oversized.nodes[0].text="x".repeat(1_048_577);let mut rejected=Presentation::new();let package=rejected.pkg.write();let shape_count=rejected.slides[0].shapes.len();assert!(rejected.add_smart_art(0,oversized.clone()).is_err());assert_eq!(rejected.pkg.write(),package);assert_eq!(rejected.slides[0].shapes.len(),shape_count);
    let mut save_text=Presentation::new();let text_id=save_text.add_smart_art(0,SmartArt::sample(Layout::Process)).unwrap();let package=save_text.pkg.write();let shape=save_text.slides[0].shapes.iter_mut().find(|shape|shape.id==text_id).unwrap();shape.smart_art.as_mut().unwrap().nodes[0].text=oversized.nodes[0].text.clone();let text_before=shape.smart_art.clone();assert!(save_text.save().is_err());assert_eq!(save_text.pkg.write(),package);assert_eq!(save_text.slides[0].shapes.iter().find(|shape|shape.id==text_id).unwrap().smart_art,text_before);
    let tiny_frame=Frame::new(0.1,0.1,f32::MIN_POSITIVE,0.2);let mut tiny=SmartArt::sample(Layout::Process);tiny.set_node_frame(1,tiny_frame).unwrap();let mut rejected=Presentation::new();let package=rejected.pkg.write();let shape_count=rejected.slides[0].shapes.len();assert!(rejected.add_smart_art(0,tiny.clone()).is_err());assert_eq!(rejected.pkg.write(),package);assert_eq!(rejected.slides[0].shapes.len(),shape_count);
    let mut save_tiny=Presentation::new();let tiny_id=save_tiny.add_smart_art(0,SmartArt::sample(Layout::Process)).unwrap();let package=save_tiny.pkg.write();save_tiny.slides[0].shapes.iter_mut().find(|shape|shape.id==tiny_id).unwrap().smart_art.as_mut().unwrap().set_node_frame(1,tiny_frame).unwrap();assert!(save_tiny.save().is_err());assert_eq!(save_tiny.pkg.write(),package);
    let dense_edges=(1..=32u32).flat_map(|source|(1..=32u32).filter(move|target|*target!=source).map(move|target|Connection{source,target})).collect::<Vec<_>>();let mut dense=SmartArt::from_text(Layout::Grid,&(1..=32).map(|i|format!("N{i}")).collect::<Vec<_>>().join("\n")).unwrap();dense.set_connections(Some(dense_edges.clone())).unwrap();let mut rejected=Presentation::new();let package=rejected.pkg.write();let shape_count=rejected.slides[0].shapes.len();assert!(rejected.add_smart_art(0,dense.clone()).is_err());assert_eq!(rejected.pkg.write(),package);assert_eq!(rejected.slides[0].shapes.len(),shape_count);
    let mut multiple=Presentation::new();let multiple_art=SmartArt::from_text(Layout::Grid,&(1..=32).map(|i|format!("N{i}")).collect::<Vec<_>>().join("\n")).unwrap();let first=multiple.add_smart_art(0,multiple_art).unwrap();let second=multiple.add_smart_art(0,SmartArt::sample(Layout::Hierarchy)).unwrap();let package=multiple.pkg.write();let first_shape=multiple.slides[0].shapes.iter_mut().find(|shape|shape.id==first).unwrap();first_shape.smart_art.as_mut().unwrap().set_connections(Some(dense_edges)).unwrap();let second_shape=multiple.slides[0].shapes.iter_mut().find(|shape|shape.id==second).unwrap();second_shape.smart_art.as_mut().unwrap().set_node_text(1,"changed").unwrap();let first_before=multiple.slides[0].shapes.iter().find(|shape|shape.id==first).unwrap().smart_art.clone();let second_before=multiple.slides[0].shapes.iter().find(|shape|shape.id==second).unwrap().smart_art.clone();assert!(multiple.save().is_err());assert_eq!(multiple.pkg.write(),package);assert_eq!(multiple.slides[0].shapes.iter().find(|shape|shape.id==first).unwrap().smart_art,first_before);assert_eq!(multiple.slides[0].shapes.iter().find(|shape|shape.id==second).unwrap().smart_art,second_before);
    let mut near_min=SmartArt::sample(Layout::Process);near_min.set_node_frame(1,Frame::new(0.1,0.1,1.1/6_096_000.0,1.1/3_657_600.0)).unwrap();let near_expected=near_min.clone();let mut p=Presentation::new();let id=p.add_smart_art(0,near_min).unwrap();for _ in 0..2{let bytes=p.save().unwrap();p=Presentation::open(&bytes).unwrap();assert_eq!(p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art.as_ref(),Some(&near_expected));}
}

#[test]
fn duplicate_slide_isolates_editable_chart_and_smartart_parts() {
    use crate::smartart::Style;
    let mut p=Presentation::new(); p.slides[0].shapes.clear();
    let mut art=SmartArt::from_text(Layout::Process,"Start\nReview\nApprove\nFinish").unwrap();art.set_node_frame(1,Frame::new(0.05,0.1,0.15,0.2)).unwrap();art.set_connections(Some(vec![Connection{source:1,target:3},Connection{source:3,target:2},Connection{source:2,target:1}])).unwrap();art.style=Style::Outline; art.colors=vec![0x112233,0xAABBCC];let art_id=p.add_smart_art(0,art.clone()).unwrap();let chart_id=p.add_chart(0,sample_chart());
    let mut p=Presentation::open(&p.save().unwrap()).unwrap(); let original=p.slides[0].shapes.iter().find(|shape|shape.id==art_id).unwrap().diagram_parts.clone().unwrap(); let original_xml=p.pkg.get(&original.data.part).unwrap().to_vec();
    let b=p.duplicate_slide(0); let c=p.duplicate_slide(b);
    let mut hierarchy=SmartArt::from_text(Layout::Hierarchy,"Director\n  Engineering\n  Sales").unwrap();hierarchy.style=Style::Shadow;hierarchy.set_node_frame(2,Frame::new(0.2,0.3,0.2,0.2)).unwrap();hierarchy.set_connections(Some(vec![Connection{source:1,target:2},Connection{source:2,target:1}])).unwrap();
    let mut cycle=SmartArt::from_text(Layout::Cycle,"N1\nN2\nN3\nN4\nN5\nN6").unwrap();cycle.style=Style::Flat;cycle.set_node_frame(6,Frame::new(0.6,0.2,0.2,0.2)).unwrap();cycle.set_connections(Some(vec![Connection{source:6,target:1},Connection{source:1,target:4}])).unwrap();
    p.slides[b].shapes.iter_mut().find(|shape|shape.id==art_id).unwrap().smart_art=Some(hierarchy.clone()); p.slides[c].shapes.iter_mut().find(|shape|shape.id==art_id).unwrap().smart_art=Some(cycle.clone());
    p.slides[b].shapes.iter_mut().find(|shape|shape.id==chart_id).unwrap().chart.as_mut().unwrap().title="Second".into(); p.slides[c].shapes.iter_mut().find(|shape|shape.id==chart_id).unwrap().chart.as_mut().unwrap().title="Third".into();
    let mut back=Presentation::open(&p.save().unwrap()).unwrap();
    for (i,expected) in [art,hierarchy,cycle].iter().enumerate() { assert_eq!(back.slides[i].shapes.iter().find(|shape|shape.id==art_id).unwrap().smart_art.as_ref(),Some(expected)); assert_eq!(back.slides[i].shapes.iter().find(|shape|shape.id==chart_id).unwrap().chart.as_ref().unwrap().title,["Quarterly","Second","Third"][i]); }
    assert_eq!(back.pkg.get(&original.data.part).unwrap(),original_xml);
    let parts:Vec<_>=back.slides.iter().map(|slide|slide.shapes.iter().find(|shape|shape.id==art_id).unwrap().diagram_parts.clone().unwrap()).collect(); assert_ne!(parts[0].data.part,parts[1].data.part); assert_ne!(parts[1].data.part,parts[2].data.part);
    for (slide,parts) in back.slides.iter().zip(&parts) { for part in [&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing] {assert_eq!(back.pkg.target(&slide.part,&part.rel_id).unwrap().target,part.part);} }
    let again=Presentation::open(&back.save().unwrap()).unwrap(); for (a,b) in back.slides.iter().zip(&again.slides) {assert_eq!(a.shapes.iter().find(|shape|shape.id==art_id).unwrap().smart_art,b.shapes.iter().find(|shape|shape.id==art_id).unwrap().smart_art);}
}

#[test]
fn duplicate_slide_isolates_v3_smartart_route_parts(){
    let edge=Connection{source:1,target:2};let mut art=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();art.set_connections(Some(vec![edge])).unwrap();art.set_connection_route(edge,Some(ElbowAxis::Horizontal)).unwrap();let mut p=Presentation::new();let id=p.add_smart_art(0,art).unwrap();p=Presentation::open(&p.save().unwrap()).unwrap();let source=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().diagram_parts.as_ref().unwrap().clone();let source_bytes=[&source.data,&source.layout,&source.quick_style,&source.colors,&source.drawing].map(|part|p.pkg.get(&part.part).unwrap().to_vec());let copy=p.duplicate_slide(0);p.slides[copy].shapes.iter_mut().find(|shape|shape.id==id).unwrap().smart_art.as_mut().unwrap().set_connection_route(edge,Some(ElbowAxis::Vertical)).unwrap();
    for _ in 0..2{p=Presentation::open(&p.save().unwrap()).unwrap();let original=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let duplicated=p.slides[1].shapes.iter().find(|shape|shape.id==id).unwrap();let original_parts=original.diagram_parts.as_ref().unwrap();let copied_parts=duplicated.diagram_parts.as_ref().unwrap();let original_parts=[&original_parts.data,&original_parts.layout,&original_parts.quick_style,&original_parts.colors,&original_parts.drawing];let copied_parts=[&copied_parts.data,&copied_parts.layout,&copied_parts.quick_style,&copied_parts.colors,&copied_parts.drawing];for (index,(a,b)) in original_parts.iter().zip(copied_parts).enumerate(){assert_ne!(a.part,b.part);assert_eq!(p.pkg.get(&a.part).unwrap(),source_bytes[index]);if index==0||index==4{assert_ne!(p.pkg.get(&a.part),p.pkg.get(&b.part));}}assert_eq!(duplicated.smart_art.as_ref().unwrap().routes[0].axis,ElbowAxis::Vertical);}
}

#[test]
fn duplicate_slide_preserves_unknown_diagram_parts_verbatim() {
    let mut p=Presentation::new(); p.slides[0].shapes.clear(); let id=p.add_smart_art(0,SmartArt::sample(Layout::Process)).unwrap();let original=p.save().unwrap();let mut p=Presentation::open(&original).unwrap();let parts=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().diagram_parts.clone().unwrap();
    let old_layout=p.pkg.text(&parts.layout.part).unwrap();let layout=old_layout.replace("urn:pureoffice:smartart:v2:process","urn:foreign:complex");assert_ne!(layout,old_layout);p.pkg.put(&parts.layout.part,layout,None);
    let mut p=Presentation::open(&p.pkg.write()).unwrap(); assert!(p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art.is_none()); p.duplicate_slide(0);
    let q=Presentation::open(&p.save().unwrap()).unwrap(); let copy=q.slides[1].shapes.iter().find(|shape|shape.id==id).unwrap().diagram_parts.as_ref().unwrap();
    for (a,b) in [(&parts.data,&copy.data),(&parts.layout,&copy.layout),(&parts.quick_style,&copy.quick_style),(&parts.colors,&copy.colors),(&parts.drawing,&copy.drawing)] { assert_ne!(a.part,b.part); assert_eq!(q.pkg.get(&a.part),q.pkg.get(&b.part)); }
    assert_eq!(q.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().raw,q.slides[1].shapes.iter().find(|shape|shape.id==id).unwrap().raw);
}

#[test]
fn presentation_snapshot_restores_parts_order_and_size_after_save() {
    let mut p=Presentation::new(); p.add_smart_art(0,SmartArt::sample(Layout::Process)).unwrap(); let before=p.clone(); let size=p.size;
    let other=p.duplicate_slide(0); p.slides[other].shapes.iter_mut().find_map(|s|s.smart_art.as_mut()).unwrap().nodes[0].text="Copy".into(); p.set_size(size.0+12700,size.1+12700);
    let recovery=Presentation::open(&p.clone().save().unwrap()).unwrap(); assert_eq!(recovery.slides.len(),2); assert_eq!(recovery.size,p.size);
    p.save().unwrap(); let after=p.clone(); p=before; let undo=Presentation::open(&p.save().unwrap()).unwrap(); assert_eq!(undo.slides.len(),1); assert_eq!(undo.size,size);
    p=after; let redo=Presentation::open(&p.save().unwrap()).unwrap(); assert_eq!(redo.slides.len(),2); assert_eq!(redo.slides[1].shapes.iter().find_map(|s|s.smart_art.as_ref()).unwrap().nodes[0].text,"Copy");
    let before_delete=p.clone(); p.delete_slide(0); p.save().unwrap(); p=before_delete; let back=Presentation::open(&p.save().unwrap()).unwrap(); assert_eq!(back.slides.len(),2); assert!(back.slides[0].shapes.iter().any(|s|s.smart_art.is_some()));
}

#[test]
fn unsupported_and_mixed_chart_frames_remain_other_and_verbatim() {
    let mut p = Presentation::new();
    let id = p.add_chart(0, sample_chart());
    let mut pkg = Package::read(&p.save().unwrap()).unwrap();
    let part = p.slides[0].shapes.iter().find(|s| s.id == id).unwrap().chart_part.as_ref().unwrap();
    pkg.put(part, sample_chart().to_xml().replace("lineChart", "doughnutChart"), None);
    let mut reopened = Presentation::open(&pkg.write()).unwrap();
    assert_eq!(reopened.slides[0].shapes.iter().find(|s| s.id == id).unwrap().kind, Kind::Other);
    let original_part = reopened.pkg.get(part).unwrap().to_vec();
    reopened.slides[0].dirty = true;
    let saved = Presentation::open(&reopened.save().unwrap()).unwrap();
    assert_eq!(saved.pkg.get(part), Some(original_part.as_slice()));
    assert_eq!(saved.slides[0].shapes.iter().find(|s| s.id == id).unwrap().kind, Kind::Other);
    let mut mixed_pkg = saved.pkg;
    let mixed = sample_chart().to_xml().replace("</c:plotArea>", "<c:doughnutChart/></c:plotArea>");
    mixed_pkg.put(part, mixed.clone(), None);
    let mut mixed_deck = Presentation::open(&mixed_pkg.write()).unwrap();
    assert_eq!(mixed_deck.slides[0].shapes.iter().find(|s| s.id == id).unwrap().kind, Kind::Other);
    mixed_deck.slides[0].dirty = true;
    let roundtrip = Presentation::open(&mixed_deck.save().unwrap()).unwrap();
    assert_eq!(roundtrip.pkg.text(part).as_deref(), Some(mixed.as_str()));
}

#[test]
fn blank_deck_reads_with_inherited_placeholders() {
    let p = Presentation::new();
    assert_eq!(p.size, (12192000, 6858000));
    assert_eq!(p.slides.len(), 1);
    let title = &p.slides[0].shapes[0];
    // No xfrm on the slide: the frame and the 60pt size come from the layout.
    assert_eq!((title.x, title.y, title.w, title.h), (1524000, 1122363, 9144000, 2387600));
    assert_eq!(title.text.as_ref().unwrap().paras[0].def_size, 60.);
    assert_eq!(title.text.as_ref().unwrap().paras[0].align, Align::Center);
    assert_eq!(pureoffice_opc::sniff(&template::blank(), "pptx"), pureoffice_opc::FileKind::Pptx);
    assert_eq!(p.layouts().iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["标题幻灯片", "标题和内容", "节标题", "两栏内容", "仅标题", "空白"]);
    // A two-column slide gets both content placeholders.
    let mut p = p;
    let two = p.layouts()[3].0.clone();
    let at = p.add_slide(None, Some(&two));
    assert_eq!(p.slides[at].shapes.len(), 3);
    let blank = p.layouts()[5].0.clone();
    let at = p.add_slide(None, Some(&blank));
    assert!(p.slides[at].shapes.is_empty());
    assert_eq!(Presentation::open(&p.save().unwrap()).unwrap().slides.len(), 3);
}

#[test]
fn edits_round_trip_and_untouched_shapes_stay_verbatim() {
    let mut p = Presentation::new();
    let at = p.add_slide(None, None);
    assert_eq!(at, 1);
    // Title and body placeholders came from 标题和内容.
    assert_eq!(p.slides[1].shapes.len(), 2);
    let body_raw = p.slides[1].shapes[1].raw.clone();
    {
        let s = &mut p.slides[1];
        let t = &mut s.shapes[0];
        t.text = Some(text("季度总结 & <计划>", 40.));
        t.dirty = true;
        s.dirty = true;
    }
    let id = p.next_shape_id(1);
    let mut box_ = Shape::new(id, "TextBox 9", "rect", (100, 200, 3000000, 600000));
    box_.text = Some(text("备注", 18.));
    box_.fill = Some(0xFFF2CC);
    p.slides[1].shapes.push(box_);
    p.slides[1].dirty = true;
    let bytes = p.save().unwrap();
    let q = Presentation::open(&bytes).unwrap();
    assert_eq!(q.slides.len(), 2);
    let s = &q.slides[1];
    assert_eq!(s.shapes[0].text.as_ref().unwrap().plain(), "季度总结 & <计划>");
    assert!(s.shapes[0].text.as_ref().unwrap().paras[0].runs[0].bold);
    assert_eq!(s.shapes[1].raw, body_raw, "the untouched placeholder is byte-identical");
    let b = &s.shapes[2];
    assert_eq!((b.x, b.y, b.w, b.h), (100, 200, 3000000, 600000));
    assert_eq!(b.fill, Some(0xFFF2CC));
    assert_eq!(b.text.as_ref().unwrap().plain(), "备注");
}

#[test]
fn reorder_duplicate_delete() {
    let mut p = Presentation::new();
    p.slides[0].shapes[0].text = Some(text("一", 40.));
    p.slides[0].shapes[0].dirty = true;
    p.slides[0].dirty = true;
    p.add_slide(None, None);
    p.duplicate_slide(0);
    assert_eq!(p.slides.len(), 3);
    p.move_slide(2, 0);
    p.delete_slide(1);
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    assert_eq!(q.slides.len(), 2);
    assert_eq!(q.slides[1].shapes[0].text.as_ref().unwrap().plain(), "一");
    // The deleted slide's part is gone from the package.
    let parts: Vec<_> = q.pkg.parts.iter().filter(|(n, _)| n.starts_with("ppt/slides/slide") && n.ends_with(".xml")).collect();
    assert_eq!(parts.len(), 2);
}

#[test]
fn pictures_and_theme_colors() {
    let mut p = Presentation::new();
    let mut png = vec![];
    {
        let mut e = std::io::Cursor::new(&mut png);
        // 1×1 red PNG.
        let raw: &[u8] = &[0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        e.get_mut().extend_from_slice(raw);
    }
    let (part, rid) = p.add_image(0, png.clone(), "png");
    let mut pic = Shape::new(p.next_shape_id(0), "Picture 5", "rect", (0, 0, 914400, 914400));
    pic.kind = Kind::Picture;
    pic.image = Some(part.clone());
    pic.embed = Some(rid);
    p.slides[0].shapes.push(pic);
    p.slides[0].dirty = true;
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    let s = q.slides[0].shapes.iter().find(|s| s.kind == Kind::Picture).unwrap();
    assert_eq!(s.image.as_deref(), Some(part.as_str()));
    assert_eq!(q.media(&part), Some(&png[..]));
    assert_eq!(q.theme.colors.get("accent1"), Some(&0x2B6CD8));
    assert_eq!(color(&parse(r#"<a:x xmlns:a="a"><a:schemeClr val="accent1"><a:lumMod val="50000"/></a:schemeClr></a:x>"#).unwrap(), &q.theme).map(|c| c >> 16 < 0x2B), Some(true));
}

#[test]
fn restyled_shapes_presets_and_fonts_round_trip() {
    let mut p = Presentation::new();
    // Restyle the existing title placeholder: its spPr is rewritten.
    let t = &mut p.slides[0].shapes[0];
    t.fill = Some(0x4472C4);
    t.line = Some((0x000000, 1.5));
    t.rot = 15.;
    t.restyled = true;
    t.dirty = true;
    t.text = Some(TextBody { paras: vec![Para { runs: vec![Run { text: "标题".into(), font: Some("黑体".into()), ..Default::default() }], ..Default::default() }], scale: 1., ..Default::default() });
    let mut a = Shape::new(50, "Arrow 50", "line", (0, 0, 2000000, 500000));
    a.line = Some((0xC00000, 3.));
    a.arrow = true;
    a.flip_v = true;
    p.slides[0].shapes.push(a);
    p.slides[0].shapes.push(Shape::new(51, "Shape 51", "chevron", (10, 10, 1000, 1000)));
    p.slides[0].dirty = true;
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    let s = &q.slides[0].shapes;
    assert_eq!((s[0].fill, s[0].line.map(|l| l.0), s[0].rot), (Some(0x4472C4), Some(0), 15.));
    assert_eq!(s[0].text.as_ref().unwrap().paras[0].runs[0].font.as_deref(), Some("黑体"));
    let a = s.iter().find(|x| x.name == "Arrow 50").unwrap();
    assert!(a.arrow && a.flip_v && a.geom == "line");
    assert!(s.iter().any(|x| x.geom == "chevron"));
}

#[test]
fn speaker_notes_round_trip() {
    let mut p = Presentation::new();
    p.slides[0].notes = "开场白\n提到 <预算> & 进度".into();
    p.slides[0].notes_dirty = true;
    let at = p.add_slide(None, None);
    let bytes = p.save().unwrap();
    let mut q = Presentation::open(&bytes).unwrap();
    assert_eq!(q.slides[0].notes, "开场白\n提到 <预算> & 进度");
    assert_eq!(q.slides[at].notes, "");
    // A notes master and its own theme were added once.
    assert!(q.pkg.text("ppt/presentation.xml").unwrap().contains("notesMasterIdLst"));
    // Editing existing notes rewrites only that page's body; a duplicate
    // carries its notes into a page of its own.
    q.slides[0].notes = "改过的备注".into();
    q.slides[0].notes_dirty = true;
    let d = q.duplicate_slide(0);
    let r = Presentation::open(&q.save().unwrap()).unwrap();
    assert_eq!(r.slides[0].notes, "改过的备注");
    assert_eq!(r.slides[d].notes, "改过的备注");
    let masters = r.pkg.parts.iter().filter(|(n, _)| n.starts_with("ppt/notesMasters/") && n.ends_with(".xml")).count();
    assert_eq!(masters, 1);
    let pages: Vec<_> = r.pkg.parts.iter().filter(|(n, _)| n.starts_with("ppt/notesSlides/") && n.ends_with(".xml")).collect();
    assert_eq!(pages.len(), 2, "the duplicate has its own notes page");
    // Deleting a slide removes its notes page as well.
    let mut r = r;
    r.delete_slide(0);
    let t = Presentation::open(&r.save().unwrap()).unwrap();
    assert_eq!(t.pkg.parts.iter().filter(|(n, _)| n.starts_with("ppt/notesSlides/") && n.ends_with(".xml")).count(), 1);
}

#[test]
fn transition_round_trips() {
    let mut p = Presentation::new();
    p.slides[0].transition = Transition { kind: TransitionKind::Fade, speed: 0.45, dir: Direction::Left };
    p.slides[0].dirty = true;
    let mut q = Presentation::open(&p.save().unwrap()).unwrap();
    assert_eq!(q.slides[0].transition, Transition { kind: TransitionKind::Fade, speed: 0.45, dir: Direction::Left });
    q.slides[0].transition = Transition { kind: TransitionKind::Wipe, speed: 1.0, dir: Direction::Right };
    q.slides[0].dirty = true;
    let r = Presentation::open(&q.save().unwrap()).unwrap();
    assert_eq!(r.slides[0].transition.kind, TransitionKind::Wipe);
    assert_eq!(r.slides[0].transition.dir, Direction::Right, "wipe direction survives");
    // Clearing writes no transition element at all.
    let mut r = r;
    r.slides[0].transition = Transition::default();
    r.slides[0].dirty = true;
    let s = Presentation::open(&r.save().unwrap()).unwrap();
    assert_eq!(s.slides[0].transition.kind, TransitionKind::None);
}

#[test]
fn group_round_trips() {
    let mut p = Presentation::new();
    let mut g = Shape::new(2, "组合 1", "rect", (1000000, 500000, 3000000, 2000000));
    g.kind = Kind::Group;
    g.children = vec![
        Shape::new(3, "a", "rect", (1200000, 700000, 800000, 600000)),
        Shape::new(4, "b", "ellipse", (2200000, 900000, 900000, 700000)),
    ];
    p.slides[0].shapes.push(g);
    p.slides[0].dirty = true;
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    let g = q.slides[0].shapes.iter().find(|s| s.kind == Kind::Group).expect("group survives");
    assert_eq!(g.kind, Kind::Group);
    assert_eq!(g.children.len(), 2);
    // chOff/chExt = the group's origin/size, so child coordinates survive.
    assert_eq!((g.children[0].x, g.children[0].y), (1200000, 700000));
    assert_eq!(g.children[1].geom, "ellipse");
}

#[test]
fn table_round_trips() {
    let mut p = Presentation::new();
    let mut t = Shape::new(2, "表格 1", "rect", (1000000, 1000000, 4000000, 2000000));
    t.kind = Kind::Table;
    t.table = vec![vec![text("A", 18.), text("B", 18.)], vec![text("1", 18.), text("2", 18.)]];
    p.slides[0].shapes.push(t);
    let mut grad = Shape::new(41, "渐变椭圆", "ellipse", (6_400_000, 1_400_000, 3_400_000, 1_600_000));
    grad.fill_grad = Some(Gradient { stops: vec![(0x2B6CD8, 0.0), (0xF2A900, 1.0)], angle: 30., radial: false, ..Default::default() });
    grad.shadow = Some(ShadowSpec { color: 0x000000, blur: 60000, dist: 45000, dir: 45., ..Default::default() });
    grad.rot = 20.;
    p.slides[0].shapes.push(grad);
    let tri = r#"<p:sp><p:nvSpPr><p:cNvPr id="61" name="自由曲线 1"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="6000000" y="3200000"/><a:ext cx="3600000" cy="2250000"/></a:xfrm><a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l="0" t="0" r="0" b="0"/><a:pathLst><a:path w="3600000" h="2250000"><a:moveTo><a:pt x="1800000" y="0"/></a:moveTo><a:lnTo><a:pt x="3600000" y="2250000"/></a:lnTo><a:lnTo><a:pt x="0" y="2250000"/></a:lnTo><a:close/></a:path></a:pathLst></a:custGeom><a:solidFill><a:srgbClr val="00A86B"/></a:solidFill></p:spPr></p:sp>"#;
    p.slides[0].shapes.push(Shape::from_xml(61, "自由曲线 1", tri));
    p.slides[0].dirty = true;
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    let t = q.slides[0].shapes.iter().find(|s| s.kind == Kind::Table).expect("table survives");
    assert_eq!(t.kind, Kind::Table);
    assert_eq!((t.x, t.y, t.w, t.h), (1000000, 1000000, 4000000, 2000000));
    assert_eq!(t.table.len(), 2);
    assert_eq!(t.table[0][1].plain(), "B");
    assert_eq!(t.table[1][0].plain(), "1");
}

#[test]
fn potx_template_copy_normalizes_the_presentation_main_content_type() {
    const POTX_CT: &str = "application/vnd.openxmlformats-officedocument.presentationml.template.main+xml";
    const PPTX_CT: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml";
    let mut template = Presentation::new();
    let main = template.pkg.main_part().unwrap();
    template.pkg.content_types.overrides.insert(main.clone(), POTX_CT.into());
    let template_bytes = template.save().unwrap();
    assert_eq!(pureoffice_opc::sniff(&template_bytes, "pptx"), pureoffice_opc::FileKind::Potx);

    let mut copy = Presentation::open(&template_bytes).unwrap();
    assert_eq!(copy.pkg.main_part().as_deref(), Some(main.as_str()));
    assert_eq!(copy.pkg.content_type(&main), Some(POTX_CT));
    copy.copy_from_template();
    let saved = copy.save().unwrap();
    let reopened = Presentation::open(&saved).unwrap();
    assert_eq!(reopened.pkg.main_part().as_deref(), Some(main.as_str()));
    assert_eq!(reopened.pkg.content_type(&main), Some(PPTX_CT));
    assert_eq!(pureoffice_opc::sniff(&saved, "potx"), pureoffice_opc::FileKind::Pptx);
}

#[test]
fn save_as_normalizes_supported_formats_exports_ppt_and_rejects_odp_without_mutating() {
    let cases = [
        (pureoffice_opc::FileKind::Pptx, "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"),
        (pureoffice_opc::FileKind::Pptm, "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml"),
        (pureoffice_opc::FileKind::Potx, "application/vnd.openxmlformats-officedocument.presentationml.template.main+xml"),
        (pureoffice_opc::FileKind::Ppsx, "application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml"),
    ];
    for (kind, expected_type) in cases {
        let mut presentation = Presentation::new();
        let bytes = presentation.save_as(kind).unwrap();
        let package = Package::read(&bytes).unwrap();
        let main = package.main_part().unwrap();
        assert_eq!(package.content_type(&main), Some(expected_type));
        assert_eq!(pureoffice_opc::sniff(&bytes, kind.ext()), kind);
    }

    let mut legacy = Presentation::new();
    let ppt = legacy.save_as(pureoffice_opc::FileKind::Ppt).unwrap();
    assert_eq!(pureoffice_opc::sniff(&ppt, "ppt"), pureoffice_opc::FileKind::Ppt);

    let mut odp = Presentation::new();
    odp.pkg.put("ppt/pureoffice/source.odp", b"opaque ODP".to_vec(), Some("application/vnd.oasis.opendocument.presentation"));
    let before = odp.pkg.write();
    assert!(odp.save_as(pureoffice_opc::FileKind::Odp).unwrap_err().contains("Unsupported"));
    assert_eq!(odp.pkg.write(), before);
}

#[test]
fn save_as_preserves_vba_and_rejects_non_macro_outputs() {
    const PPTM_CT: &str = "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml";
    let mut source = Presentation::new();
    let main = source.pkg.main_part().unwrap();
    source.pkg.content_types.overrides.insert(main.clone(), PPTM_CT.into());
    source.pkg.put("ppt/vbaProject.bin", b"opaque VBA".to_vec(), Some("application/vnd.ms-office.vbaProject"));
    let mut rels = source.pkg.rels(&main);
    rels.push(pureoffice_opc::Rel {
        id: pureoffice_opc::next_rel_id(&rels),
        kind: "http://schemas.microsoft.com/office/2006/relationships/vbaProject".into(),
        target: "ppt/vbaProject.bin".into(),
        external: false,
    });
    source.pkg.set_rels(&main, &rels);

    let mut opened = Presentation::open(&source.pkg.write()).unwrap();
    let before = opened.pkg.write();
    assert!(opened.save_as(pureoffice_opc::FileKind::Pptx).unwrap_err().contains("VBA"));
    assert_eq!(opened.pkg.write(), before);

    let saved = opened.save_as(pureoffice_opc::FileKind::Pptm).unwrap();
    let reopened = Package::read(&saved).unwrap();
    let main = reopened.main_part().unwrap();
    assert_eq!(reopened.content_type(&main), Some(PPTM_CT));
    assert_eq!(reopened.get("ppt/vbaProject.bin"), Some(&b"opaque VBA"[..]));
}

/// Writes a small demo deck for the harness (groups, a table, transitions):
/// `SLIDES_DEMO_DECK=/tmp/demo.pptx cargo test --release -p pureoffice_slides write_demo_deck -- --ignored`
#[test]
#[ignore]
fn write_demo_deck() {
    let Ok(path) = std::env::var("SLIDES_DEMO_DECK") else { return };
    let mut p = Presentation::new();
    p.slides[0].transition = Transition { kind: TransitionKind::Fade, speed: 0.45, dir: Direction::Left };
    let mut g = Shape::new(10, "组合 1", "rect", (900_000, 1_400_000, 4_200_000, 1_600_000));
    g.kind = Kind::Group;
    let mut a = Shape::new(11, "矩形 2", "roundRect", (1_000_000, 1_500_000, 1_800_000, 1_300_000));
    a.fill = Some(0x2B6CD8);
    let mut b = Shape::new(12, "椭圆 3", "ellipse", (3_100_000, 1_600_000, 1_700_000, 1_200_000));
    b.fill = Some(0xE81123);
    g.children = vec![a, b];
    p.slides[0].shapes.push(g);
    let mut t = Shape::new(20, "表格 1", "rect", (900_000, 3_600_000, 5_600_000, 2_100_000));
    t.kind = Kind::Table;
    t.table = vec![
        vec![text("指标", 16.), text("完成率", 16.)],
        vec![text("营业收入", 16.), text("98%", 16.)],
        vec![text("利润总额", 16.), text("102%", 16.)],
    ];
    p.slides[0].shapes.push(t);
    let mut grad = Shape::new(41, "渐变椭圆", "ellipse", (6_400_000, 1_400_000, 3_400_000, 1_600_000));
    grad.fill_grad = Some(Gradient { stops: vec![(0x2B6CD8, 0.0), (0xF2A900, 1.0)], angle: 30., radial: false, ..Default::default() });
    grad.shadow = Some(ShadowSpec { color: 0x000000, blur: 60000, dist: 45000, dir: 45., ..Default::default() });
    grad.rot = 20.;
    p.slides[0].shapes.push(grad);
    let tri = r#"<p:sp><p:nvSpPr><p:cNvPr id="61" name="自由曲线 1"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="6000000" y="3200000"/><a:ext cx="3600000" cy="2250000"/></a:xfrm><a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l="0" t="0" r="0" b="0"/><a:pathLst><a:path w="3600000" h="2250000"><a:moveTo><a:pt x="1800000" y="0"/></a:moveTo><a:lnTo><a:pt x="3600000" y="2250000"/></a:lnTo><a:lnTo><a:pt x="0" y="2250000"/></a:lnTo><a:close/></a:path></a:pathLst></a:custGeom><a:solidFill><a:srgbClr val="00A86B"/></a:solidFill></p:spPr></p:sp>"#;
    p.slides[0].shapes.push(Shape::from_xml(61, "自由曲线 1", tri));
    p.slides[0].dirty = true;
    let w = p.add_slide(None, None);
    p.slides[w].transition = Transition { kind: TransitionKind::Wipe, speed: 0.6, dir: Direction::Down };
    let psh = p.add_slide(None, None);
    p.slides[psh].transition = Transition { kind: TransitionKind::Push, speed: 0.6, dir: Direction::Left };
    // Full-bleed coloured slides so the animation is visible in the harness.
    for (ix, color, label) in [(w, 0x2B6CD8, "擦除 Wipe"), (psh, 0xE81123, "推进 Push")] {
        let mut r = Shape::new(30 + ix as u32, "色块", "rect", (0, 0, p.size.0, p.size.1));
        r.fill = Some(color);
        r.text = Some(TextBody {
            paras: vec![Para { runs: vec![Run { text: label.into(), size: Some(54.), color: Some(0xFFFFFF), bold: true, ..Default::default() }], align: crate::Align::Center, def_size: 54., ..Default::default() }],
            anchor: crate::Anchor::Middle,
            scale: 1.,
            color: 0xFFFFFF,
        });
        p.slides[ix].shapes.push(r);
        p.slides[ix].dirty = true;
    }
    std::fs::write(&path, p.save().unwrap()).expect("write deck");
}

#[test]
fn ppt_notes_round_trip() {
    let mut p = Presentation::new();
    p.slides[0].notes = "讲稿第一页：开场".into();
    let at = p.add_slide(None, None);
    p.slides[at].notes = "讲稿第二页：数据".into();
    let bytes = ppt::export(&p);
    let q = ppt::import(&bytes).expect("ppt import");
    assert!(q.slides.len() >= 2);
    assert_eq!(q.slides[0].notes, "讲稿第一页：开场");
    assert_eq!(q.slides[1].notes, "讲稿第二页：数据");
}

#[test]
fn table_column_widths_round_trip() {
    let mut p = Presentation::new();
    let mut t = Shape::new(2, "表格 1", "rect", (1_000_000, 1_000_000, 6_000_000, 2_000_000));
    t.kind = Kind::Table;
    t.table = vec![vec![text("A", 16.), text("B", 16.), text("C", 16.)]];
    t.table_cols = vec![1_000_000, 2_000_000, 3_000_000];
    p.slides[0].shapes.push(t);
    let mut grad = Shape::new(41, "渐变椭圆", "ellipse", (6_400_000, 1_400_000, 3_400_000, 1_600_000));
    grad.fill_grad = Some(Gradient { stops: vec![(0x2B6CD8, 0.0), (0xF2A900, 1.0)], angle: 30., radial: false, ..Default::default() });
    grad.shadow = Some(ShadowSpec { color: 0x000000, blur: 60000, dist: 45000, dir: 45., ..Default::default() });
    grad.rot = 20.;
    p.slides[0].shapes.push(grad);
    p.slides[0].dirty = true;
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    let t = q.slides[0].shapes.iter().find(|s| s.kind == Kind::Table).expect("table");
    assert_eq!(t.table_cols, vec![1_000_000, 2_000_000, 3_000_000]);
}

#[test]
fn nested_groups_round_trip() {
    let mut p = Presentation::new();
    let mut inner = Shape::new(30, "内组", "rect", (1_100_000, 1_100_000, 2_000_000, 1_200_000));
    inner.kind = Kind::Group;
    inner.children = vec![Shape::new(31, "a", "ellipse", (1_200_000, 1_200_000, 700_000, 700_000))];
    let mut outer = Shape::new(20, "外组", "rect", (1_000_000, 1_000_000, 3_000_000, 2_000_000));
    outer.kind = Kind::Group;
    outer.children = vec![inner, Shape::new(32, "b", "rect", (2_000_000, 2_000_000, 600_000, 500_000))];
    p.slides[0].shapes.push(outer);
    p.slides[0].dirty = true;
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    let g = q.slides[0].shapes.iter().find(|s| s.kind == Kind::Group).expect("outer group");
    assert_eq!(g.children.len(), 2);
    let inner = g.children.iter().find(|s| s.kind == Kind::Group).expect("inner group");
    assert_eq!(inner.children.len(), 1);
    assert_eq!(inner.children[0].geom, "ellipse");
}

#[test]
fn gradient_and_shadow_round_trip() {
    let mut p = Presentation::new();
    let mut s = Shape::new(40, "渐变形状", "roundRect", (1_000_000, 1_000_000, 3_000_000, 2_000_000));
    s.fill = Some(0x2B6CD8);
    s.fill_grad = Some(Gradient { stops: vec![(0x2B6CD8, 0.0), (0xE81123, 1.0)], angle: 45., radial: false, ..Default::default() });
    s.shadow = Some(ShadowSpec { color: 0x000000, blur: 40000, dist: 30000, dir: 45., ..Default::default() });
    p.slides[0].shapes.push(s);
    p.slides[0].dirty = true;
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    let s = q.slides[0].shapes.iter().find(|s| s.name == "渐变形状").expect("shape");
    let g = s.fill_grad.as_ref().expect("gradient survives");
    assert_eq!(g.stops.len(), 2);
    assert_eq!(g.stops[0].0, 0x2B6CD8);
    assert_eq!(g.stops[1].0, 0xE81123);
    assert!((g.angle - 45.).abs() < 0.1, "angle {}", g.angle);
    assert!(!g.radial);
    let sh = s.shadow.expect("shadow survives");
    assert_eq!((sh.blur, sh.dist), (40000, 30000));
}

#[test]
fn freeform_cust_geom_round_trips() {
    // A triangle drawn with a:custGeom, kept verbatim on save and read back
    // into the model's polyline.
    let raw = r#"<p:sp><p:nvSpPr><p:cNvPr id="60" name="自由曲线 1"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="1000000" y="1000000"/><a:ext cx="3000000" cy="2000000"/></a:xfrm><a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l="0" t="0" r="0" b="0"/><a:pathLst><a:path w="3000000" h="2000000"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="3000000" y="0"/></a:lnTo><a:lnTo><a:pt x="1500000" y="2000000"/></a:lnTo><a:close/></a:path></a:pathLst></a:custGeom><a:solidFill><a:srgbClr val="2B6CD8"/></a:solidFill></p:spPr></p:sp>"#;
    let mut p = Presentation::new();
    p.slides[0].shapes.push(Shape::from_xml(60, "自由曲线 1", raw));
    p.slides[0].dirty = true;
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    let s = q.slides[0].shapes.iter().find(|s| s.name == "自由曲线 1").expect("freeform");
    let path = s.path.as_ref().expect("custGeom path");
    assert_eq!(path.len(), 4, "triangle + closing point: {path:?}");
    assert!((path[0].0).abs() < 0.001 && (path[0].1).abs() < 0.001);
    assert!((path[1].0 - 1.0).abs() < 0.001);
    assert!((path[3].0).abs() < 0.001, "closes back to the start");
}

#[test]
fn freeform_geometry_edits_round_trip_and_unsupported_cust_geom_survives_restyle() {
    use crate::freeform::{Geometry, Path, Segment};
    let geometry = Geometry { paths: vec![
        Path { segments: vec![Segment::Move((0.1, 0.5)), Segment::Cubic((0.2, 0.1), (0.8, 0.1), (0.9, 0.5)), Segment::Quad((0.5, 0.9), (0.1, 0.5)), Segment::Close], fill: true, stroke: true },
        Path { segments: vec![Segment::Move((0.2, 0.2)), Segment::Line((0.8, 0.8))], fill: false, stroke: true },
    ] };
    let mut p = Presentation::new();
    let mut shape = Shape::new(61, "Bezier", "custom", (1_000_000, 1_000_000, 3_000_000, 2_000_000));
    shape.freeform = Some(geometry.clone());
    shape.fill = Some(0x2B6CD8);
    shape.line = Some((0x000000, 2.25));
    p.slides[0].shapes.push(shape);
    p.slides[0].dirty = true;
    let mut loaded = Presentation::open(&p.save().unwrap()).unwrap();
    let s = loaded.slides[0].shapes.iter().find(|s| s.id == 61).unwrap();
    assert_eq!(s.freeform.as_ref(), Some(&geometry));
    assert_eq!(s.freeform.as_ref().unwrap().paths.len(), 2);
    let mut edited = geometry.clone();
    let mut handle = edited.handles().into_iter().find(|h| h.control).unwrap();
    handle.position = (0.24, 0.36);
    assert!(edited.move_handle(handle, handle.position));
    let s = loaded.slides[0].shapes.iter_mut().find(|s| s.id == 61).unwrap();
    s.freeform = Some(edited.clone());
    s.rot = 27.;
    s.restyled = true;
    s.dirty = true;
    loaded.slides[0].dirty = true;
    let loaded = Presentation::open(&loaded.save().unwrap()).unwrap();
    let s = loaded.slides[0].shapes.iter().find(|s| s.id == 61).unwrap();
    assert_eq!(s.freeform.as_ref(), Some(&edited));
    assert!((s.rot - 27.).abs() < 0.001);

    let raw = r#"<p:sp><p:nvSpPr><p:cNvPr id="62" name="Opaque curve"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="1000000" y="1000000"/><a:ext cx="3000000" cy="2000000"/></a:xfrm><a:custGeom><a:avLst/><a:gdLst><a:gd name="guide" fmla="val 100"/></a:gdLst><a:ahLst/><a:cxnLst/><a:rect l="l" t="t" r="r" b="b"/><a:pathLst><a:path w="3000000" h="2000000"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:arcTo wR="1000000" hR="1000000" stAng="0" swAng="10800000"/></a:path></a:pathLst></a:custGeom></p:spPr></p:sp>"#;
    let formula_raw = raw
        .replace(r#"<a:arcTo wR="1000000" hR="1000000" stAng="0" swAng="10800000"/>"#, r#"<a:lnTo><a:pt x="3000000" y="2000000"/></a:lnTo>"#)
        .replace("id=\"62\"", "id=\"63\"")
        .replace("Opaque curve", "Formula curve");
    let mut p = Presentation::new();
    p.slides[0].shapes.push(Shape::from_xml(62, "Opaque curve", raw));
    p.slides[0].shapes.push(Shape::from_xml(63, "Formula curve", &formula_raw));
    p.slides[0].dirty = true;
    let mut loaded = Presentation::open(&p.save().unwrap()).unwrap();
    for s in loaded.slides[0].shapes.iter_mut().filter(|s| matches!(s.id, 62 | 63)) {
        assert!(s.freeform.is_none());
        s.fill = Some(0xE81123);
        s.restyled = true;
        s.dirty = true;
    }
    loaded.slides[0].dirty = true;
    let loaded = Presentation::open(&loaded.save().unwrap()).unwrap();
    let s = loaded.slides[0].shapes.iter().find(|s| s.id == 62).unwrap();
    assert!(s.freeform.is_none());
    assert!(s.raw.contains(r#"<a:gd name="guide" fmla="val 100"/>"#));
    assert!(s.raw.contains("<a:arcTo"));
    let s = loaded.slides[0].shapes.iter().find(|s| s.id == 63).unwrap();
    assert!(s.freeform.is_none(), "custom geometry with formula guides stays opaque");
    assert!(s.raw.contains(r#"<a:gd name="guide" fmla="val 100"/>"#));
}

#[test]
fn ppt_keeps_table_cell_text() {
    let mut p = Presentation::new();
    let mut t = Shape::new(2, "表格 1", "rect", (1_000_000, 1_000_000, 4_000_000, 2_000_000));
    t.kind = Kind::Table;
    t.table = vec![vec![text("指标", 16.), text("完成率", 16.)], vec![text("营业收入", 16.), text("98%", 16.)]];
    p.slides[0].shapes.push(t);
    p.slides[0].dirty = true;
    let q = ppt::import(&ppt::export(&p)).expect("ppt import");
    let all: String = q.slides[0]
        .shapes
        .iter()
        .filter(|s|s.kind==Kind::Table)
        .flat_map(|s|s.table.iter().flatten())
        .map(|t| t.plain())
        .collect::<Vec<_>>()
        .join("\n");
    for cell in ["指标", "完成率", "营业收入", "98%"] {
        assert!(all.contains(cell), "cell {cell} lost: {all}");
    }
}

#[test]
fn ppt_keeps_transitions_and_groups() {
    let mut p = Presentation::new();
    p.slides[0].transition = Transition { kind: TransitionKind::Fade, speed: 0.45, dir: Direction::Left };
    let mut g = Shape::new(10, "组合 1", "rect", (1_000_000, 1_000_000, 4_000_000, 2_000_000));
    g.kind = Kind::Group;
    let mut a = Shape::new(11, "a", "rect", (1_100_000, 1_100_000, 1_500_000, 1_000_000));
    a.fill = Some(0x2B6CD8);
    let mut b = Shape::new(12, "b", "ellipse", (3_000_000, 1_200_000, 1_200_000, 900_000));
    b.fill = Some(0xE81123);
    g.children = vec![a, b];
    p.slides[0].shapes.push(g);
    p.slides[0].dirty = true;
    let q = ppt::import(&ppt::export(&p)).expect("ppt import");
    assert_eq!(q.slides[0].transition.kind, TransitionKind::Fade, "transition written");
    let groups: Vec<&Shape> = q.slides[0].shapes.iter().filter(|s| s.kind == Kind::Group).collect();
    assert_eq!(groups.len(), 1, "group container preserved");
    assert_eq!(groups[0].children.len(), 2);
    let rect = groups[0].children.iter().find(|c| c.geom == "rect").expect("rect child");
    assert!((rect.x - 1_100_000).abs() < 5000, "child offset kept: {}", rect.x);
}

/// Writes a .ppt fixture for the QuickLook check:
/// `SLIDES_DEMO_PPT=/tmp/demo.ppt cargo test --release -p pureoffice_slides write_demo_ppt -- --ignored`
#[test]
#[ignore]
fn write_demo_ppt() {
    let Ok(path) = std::env::var("SLIDES_DEMO_PPT") else { return };
    let mut p = Presentation::new();
    p.slides[0].transition = Transition { kind: TransitionKind::Fade, speed: 0.45, dir: Direction::Left };
    let mut g = Shape::new(10, "组合 1", "rect", (1_000_000, 1_400_000, 4_200_000, 1_600_000));
    g.kind = Kind::Group;
    let mut a = Shape::new(11, "矩形 2", "roundRect", (1_100_000, 1_500_000, 1_800_000, 1_300_000));
    a.fill = Some(0x2B6CD8);
    let mut b = Shape::new(12, "椭圆 3", "ellipse", (3_100_000, 1_600_000, 1_700_000, 1_200_000));
    b.fill = Some(0xE81123);
    g.children = vec![a, b];
    p.slides[0].shapes.push(g);
    let mut t = Shape::new(20, "表格 1", "rect", (900_000, 3_600_000, 5_600_000, 2_100_000));
    t.kind = Kind::Table;
    t.table = vec![vec![text("指标", 16.), text("完成率", 16.)], vec![text("营业收入", 16.), text("98%", 16.)]];
    p.slides[0].shapes.push(t);
    p.slides[0].dirty = true;
    std::fs::write(&path, ppt::export(&p)).expect("write ppt");
}
