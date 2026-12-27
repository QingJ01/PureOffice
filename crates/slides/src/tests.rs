use super::*;
use pureoffice_opc::chart::{ChartKind, Series, SeriesPlot};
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
fn explicit_zero_and_partial_text_margins_roundtrip_with_ooxml_defaults(){
    let mut p=Presentation::new();p.slides[0].shapes.clear();let mut shape=Shape::new(12,"Zero margins","rect",(0,0,3_000_000,1_000_000));shape.text=Some(text("Zero",18.));shape.text_margins=[0;4];shape.text_margins_explicit=true;p.slides[0].shapes.push(shape);p.slides[0].dirty=true;let mut bytes=p.save().unwrap();let mut p=Presentation::open(&bytes).unwrap();let part=p.slides[0].part.clone();for _ in 0..2{let xml=p.pkg.text(&part).unwrap();assert!(xml.contains("lIns=\"0\" tIns=\"0\" rIns=\"0\" bIns=\"0\""),"{xml}");let shape=p.slides[0].shapes.iter().find(|shape|shape.id==12).unwrap();assert_eq!(shape.text_margins,[0;4]);assert!(shape.text_margins_explicit);p.slides[0].shapes.iter_mut().find(|shape|shape.id==12).unwrap().dirty=true;p.slides[0].dirty=true;bytes=p.save().unwrap();p=Presentation::open(&bytes).unwrap();}
    let mut p=Presentation::new();p.slides[0].shapes.clear();let mut shape=Shape::new(13,"Partial margins","rect",(0,0,3_000_000,1_000_000));shape.text=Some(text("Partial",18.));p.slides[0].shapes.push(shape);p.slides[0].dirty=true;let bytes=p.save().unwrap();let mut p=Presentation::open(&bytes).unwrap();let part=p.slides[0].part.clone();let xml=p.pkg.text(&part).unwrap();let changed=xml.replacen("<a:bodyPr anchor=\"t\"","<a:bodyPr anchor=\"t\" lIns=\"123\"",1);assert_ne!(changed,xml);p.pkg.put(&part,changed,None);let mut bytes=p.pkg.write();for _ in 0..2{let mut p=Presentation::open(&bytes).unwrap();let shape=p.slides[0].shapes.iter().find(|shape|shape.id==13).unwrap();assert_eq!(shape.text_margins,[123,45_720,91_440,45_720]);assert!(shape.text_margins_explicit);p.slides[0].shapes.iter_mut().find(|shape|shape.id==13).unwrap().dirty=true;p.slides[0].dirty=true;bytes=p.save().unwrap();let saved=Presentation::open(&bytes).unwrap();let xml=saved.pkg.text(&saved.slides[0].part).unwrap();assert!(xml.contains("lIns=\"123\""));assert!(!xml.contains("tIns=\"0\""));}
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
        series: vec![Series { name: "Sales".into(), values: vec![Some(2.), Some(4.)], category_formula: None, value_formula: None, plot: None, x: None }],
        colors: vec![],
    }
}

fn combo_chart() -> Chart {
    Chart { title:"Sales and margin".into(),kind:ChartKind::Combo,categories:vec!["A".into(),"B".into(),"C".into()],series:vec![
        Series{name:"Sales".into(),values:vec![Some(2.),Some(-4.),Some(6.)],category_formula:None,value_formula:None,plot:Some(SeriesPlot::Column),x:None},
        Series{name:"Margin".into(),values:vec![Some(1.),None,Some(3.)],category_formula:None,value_formula:None,plot:Some(SeriesPlot::Line),x:None},
    ],colors:vec![] }
}

fn replace_first_combo_series_tx(source:&str,replacement:&str)->String {
    let root=pureoffice_opc::xml::parse(source).unwrap();let bar=root.find("barChart").unwrap();
    let series=bar.children.iter().find(|node|node.name=="ser").unwrap();let tx=series.child("tx").unwrap();
    let mut output=source.to_string();output.replace_range(tx.span.0..tx.span.1,replacement);output
}

fn imported_combo_with_sales_name_reference() -> (Presentation,u32,String,String) {
    let mut chart=combo_chart();
    chart.series.push(Series{name:"Cost".into(),values:vec![Some(5.),Some(7.),Some(9.)],category_formula:None,value_formula:None,plot:Some(SeriesPlot::Column),x:None});
    for (index,series) in chart.series.iter_mut().enumerate(){let column=['B','C','D'][index];series.category_formula=Some("Data!$A$2:$A$4".into());series.value_formula=Some(format!("Data!${column}$2:${column}$4"));}
    let mut p=Presentation::new();let id=p.add_chart(0,chart).unwrap();
    let mut pkg=Package::read(&p.save().unwrap()).unwrap();
    let part=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.clone().unwrap();
    let mut xml=replace_first_combo_series_tx(&pkg.text(&part).unwrap(),"<c:tx><c:strRef><c:f>Data!$B$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>Sales</c:v></c:pt></c:strCache></c:strRef></c:tx>");
    xml=xml.replace("<c:idx val=\"0\"/><c:order val=\"0\"/>","<c:idx val=\"20\"/><c:order val=\"2\"/>")
        .replace("<c:idx val=\"2\"/><c:order val=\"2\"/>","<c:idx val=\"80\"/><c:order val=\"6\"/>")
        .replace("<c:idx val=\"1\"/><c:order val=\"1\"/>","<c:idx val=\"50\"/><c:order val=\"4\"/>");
    pkg.put(&part,xml.clone(),Some(CHART_CT));
    (Presentation::open(&pkg.write()).unwrap(),id,part,xml)
}

fn multi_paragraph_combo_xml(source:&str,title:bool,paragraphs:&[&str])->String {
    let paragraphs=paragraphs.iter().map(|text|if text.is_empty(){"<a:p/>".to_string()}else{format!("<a:p><a:r><a:t>{}</a:t></a:r></a:p>",pureoffice_opc::xml::esc(text))}).collect::<String>();
    let mut xml=source.to_string();
    if title {
        let scope=xml.find("<c:title>").unwrap();let start=scope+xml[scope..].find("<a:p>").unwrap();let end=start+xml[start..].find("</a:p>").unwrap()+"</a:p>".len();
        xml.replace_range(start..end,&paragraphs);
    } else {
        let scope=xml.find("<c:barChart>").unwrap();let start=scope+xml[scope..].find("<c:tx>").unwrap();let end=start+xml[start..].find("</c:tx>").unwrap()+"</c:tx>".len();
        xml.replace_range(start..end,&format!("<c:tx><c:rich><a:bodyPr/><a:lstStyle/>{paragraphs}</c:rich></c:tx>"));
    }
    xml
}

#[test]
fn chart_new_reopen_update_delete_keeps_unrelated_shapes() {
    let mut p = Presentation::new();
    let untouched = p.slides[0].shapes[0].raw.clone();
    let id = p.add_chart(0, sample_chart()).unwrap();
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
fn smartart_v4_polylines_roundtrip_save_reopen_twice(){
    fn snapshot(p:&Presentation,id:u32)->Vec<Vec<u8>>{let shape=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let parts=shape.diagram_parts.as_ref().unwrap();[&parts.data,&parts.layout,&parts.quick_style,&parts.colors,&parts.drawing].iter().map(|part|p.pkg.get(&part.part).unwrap().to_vec()).collect()}
    for layout in [Layout::Process,Layout::Grid]{let edge=Connection{source:1,target:2};let reverse=Connection{source:2,target:1};let mut art=SmartArt::from_text(layout,"A\nB").unwrap();art.set_connections(Some(vec![edge,reverse])).unwrap();art.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.7,0.6,0.2,0.2)).unwrap();let points=vec![(0.41234567,0.32),(0.6,0.66)];art.set_connection_waypoints(edge,points).unwrap();art.set_connection_route(reverse,Some(ElbowAxis::Vertical)).unwrap();let mut p=Presentation::new();let id=p.add_smart_art(0,art.clone()).unwrap();let raw=p.save().unwrap();let mut first=Presentation::open(&raw).unwrap();let shape=first.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.smart_art.as_ref(),Some(&art));let parts=shape.diagram_parts.as_ref().unwrap();let data=first.pkg.text(&parts.data.part).unwrap();let layout_xml=first.pkg.text(&parts.layout.part).unwrap();let cache=first.pkg.text(&parts.drawing.part).unwrap();assert!(data.contains("urn:pureoffice:smartart:v4")&&data.contains("version=\"4\"")&&data.contains("<po:polyline source=\"1\" target=\"2\">"));assert!(layout_xml.contains(&format!("urn:pureoffice:smartart:v4:{}",layout.name())));assert!(cache.contains("<a:custGeom>"));let bytes=snapshot(&first,id);let second_raw=first.save().unwrap();let mut second=Presentation::open(&second_raw).unwrap();assert_eq!(snapshot(&second,id),bytes);let third_raw=second.save().unwrap();let third=Presentation::open(&third_raw).unwrap();assert_eq!(snapshot(&third,id),bytes);assert_eq!(third.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().smart_art.as_ref(),Some(&art));}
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
fn malformed_v4_smartart_polylines_and_cache_stay_opaque(){
    fn change_first_number(raw:&str,marker:&str,value:&str)->String{let start=raw.find(marker).unwrap()+marker.len();let end=start+raw[start..].find('"').unwrap();let mut changed=raw.to_string();changed.replace_range(start..end,value);changed}
    let edge=Connection{source:1,target:2};let reverse=Connection{source:2,target:1};let mut art=SmartArt::from_text(Layout::Grid,"A\nB").unwrap();art.set_connections(Some(vec![edge,reverse])).unwrap();art.set_node_frame(1,Frame::new(0.1,0.1,0.2,0.2)).unwrap();art.set_node_frame(2,Frame::new(0.7,0.6,0.2,0.2)).unwrap();art.set_connection_waypoints(edge,vec![(0.4,0.32),(0.6,0.66)]).unwrap();art.set_connection_route(reverse,Some(ElbowAxis::Vertical)).unwrap();let mut source=Presentation::new();let id=source.add_smart_art(0,art).unwrap();let valid=source.save().unwrap();let polyline=r#"<po:polyline source="1" target="2"><po:point x="0.4" y="0.32"/><po:point x="0.6" y="0.66"/></po:polyline>"#;let reverse_route=r#"<po:route source="2" target="1" axis="vertical"/>"#;
    for kind in ["unknown-version","extra-point-attr","out-of-canvas","zero-points","too-many-points","duplicate-route","unsorted-routes","unknown-edge","route-namespace","wrong-port","cache-point"]{let mut damaged=Presentation::open(&valid).unwrap();let shape=damaged.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();let parts=shape.diagram_parts.as_ref().unwrap().clone();let data=damaged.pkg.text(&parts.data.part).unwrap();let cache=damaged.pkg.text(&parts.drawing.part).unwrap();match kind{"unknown-version"=>damaged.pkg.put(&parts.data.part,data.replace(r#"version="4""#,r#"version="5""#),None),"extra-point-attr"=>damaged.pkg.put(&parts.data.part,data.replace(r#"x="0.4""#,r#"x="0.4" extra="x""#),None),"out-of-canvas"=>damaged.pkg.put(&parts.data.part,data.replace(r#"x="0.4""#,r#"x="1.1""#),None),"zero-points"=>damaged.pkg.put(&parts.data.part,data.replace(r#"<po:point x="0.4" y="0.32"/><po:point x="0.6" y="0.66"/>"#,""),None),"too-many-points"=>{let points=r#"<po:point x="0.4" y="0.32"/>"#.repeat(smartart::MAX_ROUTE_WAYPOINTS+1);damaged.pkg.put(&parts.data.part,data.replace(polyline,&format!("<po:polyline source=\"1\" target=\"2\">{points}</po:polyline>")),None)},"duplicate-route"=>damaged.pkg.put(&parts.data.part,data.replace("</po:routes>",&format!("{polyline}</po:routes>")),None),"unsorted-routes"=>damaged.pkg.put(&parts.data.part,data.replace(&format!("{polyline}{reverse_route}"),&format!("{reverse_route}{polyline}")),None),"unknown-edge"=>damaged.pkg.put(&parts.data.part,data.replace(r#"<po:polyline source="1" target="2""#,r#"<po:polyline source="99" target="2""#),None),"route-namespace"=>damaged.pkg.put(&parts.data.part,data.replace("<po:routes>","<po:routes xmlns:po=\"urn:wrong\">"),None),"wrong-port"=>{let changed=cache.replace(r#"<a:stCxn id="4" idx="3"/>"#,r#"<a:stCxn id="4" idx="0"/>"#);assert_ne!(changed,cache);damaged.pkg.put(&parts.drawing.part,changed,None)},_=>damaged.pkg.put(&parts.drawing.part,change_first_number(&cache,r#"<a:moveTo><a:pt x=""#,"1"),None)}let names=[&parts.data.part,&parts.layout.part,&parts.quick_style.part,&parts.colors.part,&parts.drawing.part];let before=names.iter().map(|name|damaged.pkg.get(name.as_str()).unwrap().to_vec()).collect::<Vec<_>>();let mut reopened=Presentation::open(&damaged.pkg.write()).unwrap();let shape=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert!(shape.smart_art.is_none(),"{kind} must fail closed");assert!(shape.diagram_parts.as_ref().unwrap().foreign_text.as_ref().unwrap().read_only_reason().is_some());assert_eq!(shape.kind,crate::Kind::Group);for _ in 0..2{reopened=Presentation::open(&reopened.save().unwrap()).unwrap();for (name,bytes) in names.iter().zip(&before){assert_eq!(reopened.pkg.get(name.as_str()),Some(bytes.as_slice()),"{kind} v4 parts must remain byte-identical");}}}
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
    let mut art=SmartArt::from_text(Layout::Process,"Start\nReview\nApprove\nFinish").unwrap();art.set_node_frame(1,Frame::new(0.05,0.1,0.15,0.2)).unwrap();art.set_connections(Some(vec![Connection{source:1,target:3},Connection{source:3,target:2},Connection{source:2,target:1}])).unwrap();art.style=Style::Outline; art.colors=vec![0x112233,0xAABBCC];let art_id=p.add_smart_art(0,art.clone()).unwrap();let chart_id=p.add_chart(0,combo_chart()).unwrap();
    let mut p=Presentation::open(&p.save().unwrap()).unwrap(); let original=p.slides[0].shapes.iter().find(|shape|shape.id==art_id).unwrap().diagram_parts.clone().unwrap(); let original_xml=p.pkg.get(&original.data.part).unwrap().to_vec();
    let b=p.duplicate_slide(0); let c=p.duplicate_slide(b);
    let mut hierarchy=SmartArt::from_text(Layout::Hierarchy,"Director\n  Engineering\n  Sales").unwrap();hierarchy.style=Style::Shadow;hierarchy.set_node_frame(2,Frame::new(0.2,0.3,0.2,0.2)).unwrap();hierarchy.set_connections(Some(vec![Connection{source:1,target:2},Connection{source:2,target:1}])).unwrap();
    let mut cycle=SmartArt::from_text(Layout::Cycle,"N1\nN2\nN3\nN4\nN5\nN6").unwrap();cycle.style=Style::Flat;cycle.set_node_frame(6,Frame::new(0.6,0.2,0.2,0.2)).unwrap();cycle.set_connections(Some(vec![Connection{source:6,target:1},Connection{source:1,target:4}])).unwrap();
    p.slides[b].shapes.iter_mut().find(|shape|shape.id==art_id).unwrap().smart_art=Some(hierarchy.clone()); p.slides[c].shapes.iter_mut().find(|shape|shape.id==art_id).unwrap().smart_art=Some(cycle.clone());
    p.slides[b].shapes.iter_mut().find(|shape|shape.id==chart_id).unwrap().chart.as_mut().unwrap().title="Second".into(); p.slides[c].shapes.iter_mut().find(|shape|shape.id==chart_id).unwrap().chart.as_mut().unwrap().title="Third".into();
    let mut back=Presentation::open(&p.save().unwrap()).unwrap();
    for (i,expected) in [art,hierarchy,cycle].iter().enumerate() { assert_eq!(back.slides[i].shapes.iter().find(|shape|shape.id==art_id).unwrap().smart_art.as_ref(),Some(expected)); assert_eq!(back.slides[i].shapes.iter().find(|shape|shape.id==chart_id).unwrap().chart.as_ref().unwrap().title,["Sales and margin","Second","Third"][i]); }
    assert_eq!(back.pkg.get(&original.data.part).unwrap(),original_xml);
    let parts:Vec<_>=back.slides.iter().map(|slide|slide.shapes.iter().find(|shape|shape.id==art_id).unwrap().diagram_parts.clone().unwrap()).collect(); assert_ne!(parts[0].data.part,parts[1].data.part); assert_ne!(parts[1].data.part,parts[2].data.part);
    let chart_parts:Vec<_>=back.slides.iter().map(|slide|slide.shapes.iter().find(|shape|shape.id==chart_id).unwrap().chart_part.clone().unwrap()).collect();assert_ne!(chart_parts[0],chart_parts[1]);assert_ne!(chart_parts[1],chart_parts[2]);assert_ne!(chart_parts[0],chart_parts[2]);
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
fn new_chart_kinds_survive_pptx_round_trips() {
    for kind in [ChartKind::StackedColumn,ChartKind::PercentBar,ChartKind::StackedArea,ChartKind::Scatter,ChartKind::Doughnut,ChartKind::Radar] {
        let mut chart=sample_chart();chart.categories=vec!["1".into(),"3".into()];chart.set_kind(kind).unwrap();
        let mut p=Presentation::new();let id=p.add_chart(0,chart.clone()).unwrap();
        let reopened=Presentation::open(&p.save().unwrap()).unwrap();
        let shape=reopened.slides[0].shapes.iter().find(|s|s.id==id).unwrap();
        assert_eq!(shape.kind,Kind::Chart,"{kind:?}");assert_eq!(shape.chart.as_ref(),Some(&chart),"{kind:?}");
        let again=Presentation::open(&reopened.clone().save().unwrap()).unwrap();
        assert_eq!(again.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref(),Some(&chart),"{kind:?} twice");
    }
}

#[test]
fn unsupported_and_mixed_chart_frames_remain_other_and_verbatim() {
    let mut p = Presentation::new();
    let id = p.add_chart(0, sample_chart()).unwrap();
    let mut pkg = Package::read(&p.save().unwrap()).unwrap();
    let part = p.slides[0].shapes.iter().find(|s| s.id == id).unwrap().chart_part.as_ref().unwrap();
    pkg.put(part, sample_chart().to_xml().replace("lineChart", "bubbleChart"), None);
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
fn combo_chart_with_multiple_rich_paragraphs_stays_other_and_preserves_frame_parts() {
    let mut source=Presentation::new();let id=source.add_chart(0,combo_chart()).unwrap();let bytes=source.save().unwrap();
    let part=source.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.clone().unwrap();let slide=source.slides[0].part.clone();let rel_part=pureoffice_opc::rels_name(&slide);
    let original=Package::read(&bytes).unwrap();let source_xml=original.text(&part).unwrap();
    for title in [true,false] {
        for paragraphs in [&["first","second"][..],&["first",""][..],&["first","","second"][..]] {
            let xml=multi_paragraph_combo_xml(&source_xml,title,paragraphs);assert!(pureoffice_opc::chart::supported_chart(&xml).is_none());
            let mut package=original.clone();package.put(&part,xml.as_bytes().to_vec(),None);
            let chart_bytes=package.get(&part).unwrap().to_vec();let slide_bytes=package.get(&slide).unwrap().to_vec();let rel_bytes=package.get(&rel_part).unwrap().to_vec();
            let mut opened=Presentation::open(&package.write()).unwrap();
            let shape=opened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.kind,Kind::Other);assert!(shape.chart.is_none());
            opened.slides[0].dirty=true;
            let first=Package::read(&opened.save().unwrap()).unwrap();
            assert_eq!(first.get(&part),Some(chart_bytes.as_slice()));assert_eq!(first.get(&slide),Some(slide_bytes.as_slice()));assert_eq!(first.get(&rel_part),Some(rel_bytes.as_slice()));
            let mut reopened=Presentation::open(&first.write()).unwrap();let shape=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();assert_eq!(shape.kind,Kind::Other);assert!(shape.chart.is_none());
            reopened.slides[0].dirty=true;
            let second=Package::read(&reopened.save().unwrap()).unwrap();
            assert_eq!(second.get(&part),Some(chart_bytes.as_slice()));assert_eq!(second.get(&slide),Some(slide_bytes.as_slice()));assert_eq!(second.get(&rel_part),Some(rel_bytes.as_slice()));
        }
    }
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
fn new_transitions_and_auto_advance_round_trip() {
    for kind in [TransitionKind::Cut, TransitionKind::Cover, TransitionKind::Split, TransitionKind::Zoom] {
        let mut p = Presentation::new();
        let dir = if kind == TransitionKind::Split { Direction::Up } else if kind.directional() { Direction::Down } else { Direction::Left };
        let t = Transition { kind, speed: 1.0, dir, advance: Some(3.5) };
        p.slides[0].transition = t;
        p.slides[0].dirty = true;
        let q = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(q.slides[0].transition, t, "{kind:?} survives pptx");
        let r = crate::ppt::import(&crate::ppt::export(&q)).unwrap();
        assert_eq!(r.slides[0].transition, t, "{kind:?} survives ppt");
    }
    // Auto-advance without an effect still writes a transition element.
    let mut p = Presentation::new();
    p.slides[0].transition = Transition { advance: Some(2.), ..Transition::default() };
    p.slides[0].dirty = true;
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    assert_eq!(q.slides[0].transition.advance, Some(2.));
    assert_eq!(q.slides[0].transition.kind, TransitionKind::None);
}

#[test]
fn slide_background_replaces_and_clears() {
    let mut p = Presentation::new();
    p.slides[0].bg = Some(0x112233);
    p.slides[0].bg_dirty = true;
    p.slides[0].dirty = true;
    let mut q = Presentation::open(&p.save().unwrap()).unwrap();
    assert_eq!(q.slides[0].bg, Some(0x112233));
    q.slides[0].bg = Some(0x445566);
    q.slides[0].bg_dirty = true;
    q.slides[0].dirty = true;
    let mut r = Presentation::open(&q.save().unwrap()).unwrap();
    assert_eq!(r.slides[0].bg, Some(0x445566), "an existing p:bg is replaced");
    r.slides[0].bg = None;
    r.slides[0].bg_dirty = true;
    r.slides[0].dirty = true;
    let s = Presentation::open(&r.save().unwrap()).unwrap();
    assert_eq!(s.slides[0].bg, None, "reset drops the slide's own background");
}

#[test]
fn resize_scales_slide_shapes() {
    let mut p = Presentation::new();
    let mut r = Shape::new(90, "box", "rect", (1_219_200, 685_800, 2_438_400, 1_371_600));
    r.fill = Some(0xFF0000);
    p.slides[0].shapes.push(r);
    p.slides[0].dirty = true;
    let before: Vec<(u32, i64, i64)> = p.slides[0].shapes.iter().map(|s| (s.id, s.x + s.w / 2, s.w)).collect();
    p.resize(9_144_000, 6_858_000);
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    for (id, centre, w) in before {
        let s = q.slides[0].shapes.iter().find(|s| s.id == id).unwrap();
        assert!(((s.x + s.w / 2) - centre * 3 / 4).abs() <= 2 && (s.w - w * 3 / 4).abs() <= 2, "{} is scaled once", s.name);
    }
    assert_eq!(q.size, (9_144_000, 6_858_000));
    let b = q.slides[0].shapes.iter().find(|s| s.id == 90).unwrap();
    assert_eq!((b.x, b.y, b.w, b.h), (914_400, 685_800, 1_828_800, 1_371_600));
    for s in &q.slides[0].shapes { assert!(s.x + s.w <= 9_144_000 + 1, "{} fits the new width", s.name); }
}

#[test]
fn run_and_paragraph_formatting_round_trips() {
    let mut p = Presentation::new();
    let link = p.link_rel(0, "https://example.com/a?b=1&c=2");
    assert_eq!(p.link_rel(0, "https://example.com/a?b=1&c=2"), link, "the same address reuses its relationship");
    let mut s = Shape::new(70, "文本", "rect", (100_000, 100_000, 4_000_000, 2_000_000));
    s.text = Some(TextBody {
        paras: vec![
            Para { runs: vec![Run { text: "删除".into(), strike: true, highlight: Some(0xFFFF00), ..Default::default() }, Run { text: "2".into(), baseline: 30000, ..Default::default() }], bullet: true, numbered: true, line_spacing: Some(1.5), space_before: Some(6.), space_after: Some(12.), def_size: 18., ..Default::default() },
            Para { runs: vec![Run { text: "链接".into(), link: Some((link.clone(), "https://example.com/a?b=1&c=2".into())), baseline: -25000, ..Default::default() }], bullet: true, numbered: true, level: 1, def_size: 18., ..Default::default() },
        ],
        anchor: crate::Anchor::Top,
        scale: 1.,
        color: 0, ..Default::default()
    });
    p.slides[0].shapes.push(s);
    p.slides[0].dirty = true;
    let q = Presentation::open(&p.save().unwrap()).unwrap();
    let t = q.slides[0].shapes.iter().find(|s| s.id == 70).unwrap().text.clone().unwrap();
    let (a, b) = (&t.paras[0], &t.paras[1]);
    assert!(a.runs[0].strike && a.runs[0].highlight == Some(0xFFFF00));
    assert_eq!((a.runs[1].baseline, b.runs[0].baseline), (30000, -25000));
    assert!(a.bullet && a.numbered && b.numbered);
    assert_eq!((a.line_spacing, a.space_before, a.space_after), (Some(1.5), Some(6.), Some(12.)));
    assert_eq!(b.runs[0].link.as_ref().map(|l| l.1.as_str()), Some("https://example.com/a?b=1&c=2"));
    assert_eq!((t.marker(0).as_deref(), t.marker(1).as_deref()), (Some("1."), Some("1.")), "a deeper level starts its own count");
}

#[test]
fn legacy_ppt_reports_text_formatting_it_cannot_keep() {
    let mut p = Presentation::new();
    let mut s = Shape::new(71, "文本", "rect", (0, 0, 1_000_000, 500_000));
    s.text = Some(TextBody { paras: vec![Para { runs: vec![Run { text: "x".into(), strike: true, ..Default::default() }], line_spacing: Some(2.), def_size: 18., ..Default::default() }], anchor: crate::Anchor::Top, scale: 1., color: 0, ..Default::default() });
    p.slides[0].shapes.push(s);
    let report = p.compatibility_report(pureoffice_opc::FileKind::Ppt);
    let text = format!("{report:?}");
    assert!(text.contains("删除线") && text.contains("行距"), "{text}");
    assert!(!format!("{:?}", p.compatibility_report(pureoffice_opc::FileKind::Pptx)).contains("删除线"));
}

#[test]
fn hidden_slides_round_trip() {
    let mut p = Presentation::new();
    p.add_slide(None, None);
    p.slides[1].hidden = true;
    p.slides[1].dirty = true;
    let mut q = Presentation::open(&p.save().unwrap()).unwrap();
    assert!(!q.slides[0].hidden && q.slides[1].hidden);
    assert!(q.pkg.text(&q.slides[1].part).unwrap().contains(r#"show="0""#));
    q.slides[1].hidden = false;
    q.slides[1].dirty = true;
    let r = Presentation::open(&q.save().unwrap()).unwrap();
    assert!(!r.slides[1].hidden);
    assert!(!r.pkg.text(&r.slides[1].part).unwrap().contains(" show="), "showing drops the attribute");
}

#[test]
fn picture_crop_sets_replaces_and_clears() {
    let mut p = Presentation::new();
    let png: &[u8] = b"\x89PNG\r\n\x1a\n";
    let (part, rid) = p.add_image(0, png.to_vec(), "png");
    let mut pic = Shape::new(80, "图片", "rect", (0, 0, 1_000_000, 1_000_000));
    pic.kind = Kind::Picture;
    pic.image = Some(part);
    pic.embed = Some(rid);
    pic.set_picture_crop(Some([0.1, 0., 0.2, 0.25])).unwrap();
    p.slides[0].shapes.push(pic);
    p.slides[0].dirty = true;
    let mut q = Presentation::open(&p.save().unwrap()).unwrap();
    let got = q.slides[0].shapes.iter().find(|s| s.id == 80).unwrap().picture_crop().unwrap();
    assert!((got[0] - 0.1).abs() < 1e-4 && (got[2] - 0.2).abs() < 1e-4 && (got[3] - 0.25).abs() < 1e-4);
    let s = q.slides[0].shapes.iter_mut().find(|s| s.id == 80).unwrap();
    s.set_picture_crop(Some([0.05; 4])).unwrap();
    assert!(s.set_picture_crop(Some([0.5, 0., 0.5, 0.])).is_err(), "nothing would remain");
    q.slides[0].dirty = true;
    let mut r = Presentation::open(&q.save().unwrap()).unwrap();
    assert_eq!(r.slides[0].shapes.iter().find(|s| s.id == 80).unwrap().picture_crop().map(|c| (c[0] * 100.).round()), Some(5.));
    r.slides[0].shapes.iter_mut().find(|s| s.id == 80).unwrap().set_picture_crop(None).unwrap();
    r.slides[0].dirty = true;
    let t = Presentation::open(&r.save().unwrap()).unwrap();
    assert_eq!(t.slides[0].shapes.iter().find(|s| s.id == 80).unwrap().picture_crop(), None);
}

#[test]
fn sections_round_trip_and_follow_slide_edits() {
    let mut p = Presentation::new();
    for _ in 0..3 { p.add_slide(Some(p.slides.len() - 1), None); }
    p.set_section(1, Some("第二部分 & more"));
    p.set_section(3, Some("结尾"));
    let mut q = Presentation::open(&p.save().unwrap()).unwrap();
    let names = |p: &Presentation| p.slides.iter().map(|s| s.section.as_ref().map(|x| x.0.clone())).collect::<Vec<_>>();
    // Slide 0 comes before any named section, so it is saved into an unnamed one.
    assert_eq!(names(&q), [Some("默认节".into()), Some("第二部分 & more".into()), None, Some("结尾".into())]);
    let ids: Vec<String> = q.slides.iter().filter_map(|s| s.section.as_ref().map(|x| x.1.clone())).collect();
    assert!(ids.iter().all(|id| id.starts_with('{') && id.len() == 38), "{ids:?}");
    assert_eq!(q.section_of(2), Some((1, "第二部分 & more".into())));
    // A slide moved to the front joins the first section.
    let mut m = q.clone();
    m.move_slide(2, 0);
    assert_eq!(names(&m), [Some("默认节".into()), None, Some("第二部分 & more".into()), Some("结尾".into())]);
    // Deleting a section's first slide hands the section to the next slide.
    q.delete_slide(1);
    assert_eq!(names(&q)[1].as_deref(), Some("第二部分 & more"));
    // The only slide of a section takes it along: the model has no empty ones.
    q.move_slide(1, 2);
    assert_eq!(names(&q), [Some("默认节".into()), Some("结尾".into()), Some("第二部分 & more".into())]);
    q.move_slide(2, 0);
    assert_eq!(names(&q), [Some("第二部分 & more".into()), Some("默认节".into()), Some("结尾".into())]);
    let mut lab = Presentation::new();
    for _ in 0..2 { lab.add_slide(None, None); }
    lab.set_section(2, Some("Object Lab"));
    lab.move_slide(2, 1);
    let lab = Presentation::open(&lab.save().unwrap()).unwrap();
    assert_eq!(names(&lab), [Some("默认节".into()), Some("Object Lab".into()), None]);
    let r = Presentation::open(&q.save().unwrap()).unwrap();
    assert_eq!(names(&r), names(&q));
    assert_eq!(r.slides.iter().filter_map(|s| s.section.as_ref().map(|x| x.1.clone())).collect::<Vec<_>>(), [ids[1].clone(), ids[0].clone(), ids[2].clone()], "ids survive");
    // Removing every section drops the extension.
    let mut t = r;
    for i in 0..t.slides.len() { t.set_section(i, None); }
    let u = Presentation::open(&t.save().unwrap()).unwrap();
    assert!(u.slides.iter().all(|s| s.section.is_none()));
    assert!(!u.pkg.text("ppt/presentation.xml").unwrap().contains("sectionLst"));
    // An empty extension list takes them too.
    let mut e = Presentation::open(&t.save().unwrap()).unwrap();
    let main = e.pkg.text("ppt/presentation.xml").unwrap().replace("</p:presentation>", "<p:extLst/></p:presentation>");
    e.pkg.put("ppt/presentation.xml", main, None);
    let mut e = Presentation::open(&e.save().unwrap()).unwrap();
    assert!(e.pkg.text("ppt/presentation.xml").unwrap().contains("<p:extLst/>"));
    e.set_section(1, Some("后半"));
    let e = Presentation::open(&e.save().unwrap()).unwrap();
    assert_eq!(names(&e)[1].as_deref(), Some("后半"));
    let details = |p: &Presentation| format!("{:?}", p.compatibility_report(pureoffice_opc::FileKind::Ppt));
    assert!(details(&q).contains("Sections cannot"), "legacy PPT warns before dropping sections");
    assert!(!details(&u).contains("Sections cannot"));
}

#[test]
fn footers_and_slide_number_fields_round_trip_and_renumber() {
    let mut p = Presentation::new();
    for _ in 0..2 { p.add_slide(Some(p.slides.len() - 1), None); }
    for i in 0..3 { p.set_footer(i, "sldNum", Some("")); p.set_footer(i, "ftr", Some("机密 & 内部")); }
    p.set_footer(1, "dt", Some("2026/12/20"));
    let mut q = Presentation::open(&p.save().unwrap()).unwrap();
    assert_eq!((0..3).map(|i| q.footer(i, "sldNum")).collect::<Vec<_>>(), [Some("1".into()), Some("2".into()), Some("3".into())]);
    assert_eq!(q.footer(2, "ftr").as_deref(), Some("机密 & 内部"));
    assert_eq!((q.footer(0, "dt"), q.footer(1, "dt").as_deref()), (None, Some("2026/12/20")));
    let num = q.slides[0].shapes.iter().find(|s| s.ph.as_ref().is_some_and(|p| p.0 == "sldNum")).unwrap();
    assert_eq!(num.text.as_ref().unwrap().paras[0].runs[0].field.as_deref(), Some("slidenum"));
    assert!(q.pkg.text(&q.slides[0].part).unwrap().contains(r#"type="slidenum""#), "written as a field, not plain text");
    // Moving and deleting slides renumbers the fields.
    q.move_slide(2, 0);
    assert_eq!(q.footer(0, "sldNum").as_deref(), Some("1"));
    assert_eq!(q.footer(1, "sldNum").as_deref(), Some("2"));
    q.delete_slide(0);
    q.set_footer(0, "ftr", None);
    let r = Presentation::open(&q.save().unwrap()).unwrap();
    assert_eq!((0..2).map(|i| r.footer(i, "sldNum")).collect::<Vec<_>>(), [Some("1".into()), Some("2".into())]);
    assert_eq!((r.footer(0, "ftr"), r.footer(1, "ftr").as_deref()), (None, Some("机密 & 内部")));
}

/// 幻灯片编号起始值: numbers count from the file's `firstSlideNum`.
#[test]
fn slide_numbers_start_where_the_file_says() {
    const MAIN: &str = "ppt/presentation.xml";
    let mut p = Presentation::new();
    for _ in 0..2 { p.add_slide(Some(p.slides.len() - 1), None); }
    for i in 0..3 { p.set_footer(i, "sldNum", Some("")); }
    let saved = Presentation::open(&p.save().unwrap()).unwrap();
    let shown = |p: &Presentation| (0..p.slides.len()).map(|i| p.footer(i, "sldNum").unwrap_or_default()).collect::<Vec<_>>();
    for (attr, want) in [("10", ["10", "11", "12"]), ("0", ["0", "1", "2"]), ("x", ["1", "2", "3"])] {
        let mut q = saved.clone();
        let main = q.pkg.text(MAIN).unwrap().replacen("<p:presentation ", &format!(r#"<p:presentation firstSlideNum="{attr}" "#), 1);
        q.pkg.put(MAIN, main, None);
        let mut q = Presentation::open(&q.pkg.write()).unwrap();
        assert_eq!(shown(&q), want, "{attr}");
        // Moved, added and numbered anew, they still count from there; so does the saved file.
        q.move_slide(2, 0);
        assert_eq!(shown(&q), want, "{attr}");
        q.set_footer(1, "sldNum", None);q.set_footer(1, "sldNum", Some(""));
        assert_eq!(shown(&q), want, "{attr}");
        q.delete_slide(0);
        let back = Presentation::open(&q.save().unwrap()).unwrap();
        assert_eq!(shown(&back), want[..2], "{attr}");
        assert!(back.pkg.text(MAIN).unwrap().contains(&format!(r#"firstSlideNum="{attr}""#)));
    }
}

#[test]
fn loop_show_round_trips() {
    let mut p = Presentation::new();
    assert!(!p.loop_show());
    p.set_loop_show(true);
    let mut q = Presentation::open(&p.save().unwrap()).unwrap();
    assert!(q.loop_show());
    q.set_loop_show(true);
    assert_eq!(q.pkg.text("ppt/presProps.xml").unwrap().matches("loop=").count(), 1, "setting twice adds one attribute");
    q.set_loop_show(false);
    let r = Presentation::open(&q.save().unwrap()).unwrap();
    assert!(!r.loop_show());
    assert!(r.pkg.text("ppt/presProps.xml").unwrap().contains("showPr"), "other show settings stay");
}

#[test]
fn numbered_markers_count_runs_at_a_level() {
    let para = |level: u8, numbered: bool| Para { bullet: true, numbered, level, def_size: 18., ..Default::default() };
    let t = TextBody { paras: vec![para(0, true), para(1, true), para(0, true), para(0, false), para(0, true)], anchor: crate::Anchor::Top, scale: 1., color: 0, ..Default::default() };
    let marks: Vec<_> = (0..5).map(|i| t.marker(i).unwrap()).collect();
    assert_eq!(marks, ["1.", "1.", "2.", "•", "1."]);
}

#[test]
fn transition_round_trips() {
    let mut p = Presentation::new();
    p.slides[0].transition = Transition { kind: TransitionKind::Fade, speed: 0.45, dir: Direction::Left, advance: None };
    p.slides[0].dirty = true;
    let mut q = Presentation::open(&p.save().unwrap()).unwrap();
    assert_eq!(q.slides[0].transition, Transition { kind: TransitionKind::Fade, speed: 0.45, dir: Direction::Left, advance: None });
    q.slides[0].transition = Transition { kind: TransitionKind::Wipe, speed: 1.0, dir: Direction::Right, advance: None };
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
    p.slides[0].transition = Transition { kind: TransitionKind::Fade, speed: 0.45, dir: Direction::Left, advance: None };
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
    p.slides[w].transition = Transition { kind: TransitionKind::Wipe, speed: 0.6, dir: Direction::Down, advance: None };
    let psh = p.add_slide(None, None);
    p.slides[psh].transition = Transition { kind: TransitionKind::Push, speed: 0.6, dir: Direction::Left, advance: None };
    // Full-bleed coloured slides so the animation is visible in the harness.
    for (ix, color, label) in [(w, 0x2B6CD8, "擦除 Wipe"), (psh, 0xE81123, "推进 Push")] {
        let mut r = Shape::new(30 + ix as u32, "色块", "rect", (0, 0, p.size.0, p.size.1));
        r.fill = Some(color);
        r.text = Some(TextBody {
            paras: vec![Para { runs: vec![Run { text: label.into(), size: Some(54.), color: Some(0xFFFFFF), bold: true, ..Default::default() }], align: crate::Align::Center, def_size: 54., ..Default::default() }],
            anchor: crate::Anchor::Middle,
            scale: 1.,
            color: 0xFFFFFF, ..Default::default()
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
    p.slides[0].transition = Transition { kind: TransitionKind::Fade, speed: 0.45, dir: Direction::Left, advance: None };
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
    p.slides[0].transition = Transition { kind: TransitionKind::Fade, speed: 0.45, dir: Direction::Left, advance: None };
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

#[test]
fn chart_axes_follow_the_part_a_save_writes() {
    let presentation=Presentation::open(include_bytes!("../tests/fixtures/libreoffice-title-only-chart.pptx")).unwrap();
    let mut shape=presentation.slides[0].shapes.iter().find(|shape|shape.chart_part.is_some()).unwrap().clone();
    let source=shape.chart.clone().unwrap();assert!(!shape.chart_has_explicit_axes);
    // A changed model regenerates the part with axes; going back to the source model drops them again.
    for (kind,axes) in [(ChartKind::Line,true),(ChartKind::Bar,true),(ChartKind::Column,false)] {
        let mut chart=source.clone();chart.set_kind(kind).unwrap();shape.chart=Some(chart);shape.refresh_chart_axes(&presentation.pkg);
        assert_eq!(shape.chart_has_explicit_axes,axes,"{kind:?}");
        let mut saved=presentation.clone();saved.slides[0].shapes.iter_mut().find(|other|other.id==shape.id).unwrap().clone_from(&shape);saved.slides[0].dirty=true;
        let reopened=Presentation::open(&saved.save().unwrap()).unwrap();
        assert_eq!(reopened.slides[0].shapes.iter().find(|other|other.id==shape.id).unwrap().chart_has_explicit_axes,axes,"{kind:?} after reopening");
    }
    let mut chart=source.clone();chart.title="Retitled".into();shape.chart=Some(chart);shape.refresh_chart_axes(&presentation.pkg);assert!(shape.chart_has_explicit_axes);
}

#[test]
fn libreoffice_title_only_chart_imports_title_and_preserves_part() {
    let original=include_bytes!("../tests/fixtures/libreoffice-title-only-chart.pptx");
    let resaved=include_bytes!("../tests/fixtures/libreoffice-title-only-chart-resaved.pptx");
    for (bytes,explicit_axes) in [(original.as_slice(),false),(resaved.as_slice(),true)] {
        let presentation=Presentation::open(bytes).unwrap();
        let shape=presentation.slides[0].shapes.iter().find(|shape|shape.chart_part.is_some()).unwrap();
        assert_eq!(shape.kind,Kind::Chart);
        assert_eq!(shape.chart_has_explicit_axes,explicit_axes);
        let chart=shape.chart.as_ref().unwrap();
        assert_eq!(chart.title,"Impress sales chart");
        assert!(chart.series.is_empty());
    }
    let mut presentation=Presentation::open(original).unwrap();
    let shape=presentation.slides[0].shapes.iter().find(|shape|shape.chart_part.is_some()).unwrap();
    let part=shape.chart_part.clone().unwrap();
    let source=presentation.pkg.get(&part).unwrap().to_vec();
    let saved=presentation.save().unwrap();
    assert_eq!(Package::read(&saved).unwrap().get(&part),Some(source.as_slice()));
    presentation.slides[0].dirty=true;
    let saved=presentation.save().unwrap();
    assert_eq!(Package::read(&saved).unwrap().get(&part),Some(source.as_slice()));
}

#[test]
fn combo_chart_survives_two_pptx_roundtrips_and_unsupported_combo_stays_raw() {
    let mut p=Presentation::new();let id=p.add_chart(0,combo_chart()).unwrap();
    let mut p=Presentation::open(&p.save().unwrap()).unwrap();let part=p.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart_part.clone().unwrap();
    assert_eq!(p.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap().kind,ChartKind::Combo);
    let original=p.pkg.get(&part).unwrap().to_vec();
    for _ in 0..2 {let bytes=p.save().unwrap();p=Presentation::open(&bytes).unwrap();assert_eq!(p.pkg.get(&part),Some(original.as_slice()));}

    let mut source=Presentation::new();let id=source.add_chart(0,combo_chart()).unwrap();let part=source.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart_part.clone().unwrap();
    let mut pkg=Package::read(&source.save().unwrap()).unwrap();let unknown=pkg.text(&part).unwrap().replace("lineChart","doughnutChart");pkg.put(&part,unknown.clone(),Some(CHART_CT));
    let slide=source.slides[0].part.clone();let rel_part=pureoffice_opc::rels_name(&slide);let relationships=pkg.get(&rel_part).unwrap().to_vec();
    let mut raw=Presentation::open(&pkg.write()).unwrap();assert_eq!(raw.slides[0].shapes.iter().find(|s|s.id==id).unwrap().kind,Kind::Other);
    for _ in 0..2 {raw.slides[0].dirty=true;raw=Presentation::open(&raw.save().unwrap()).unwrap();assert_eq!(raw.pkg.get(&part),Some(unknown.as_bytes()));assert_eq!(raw.pkg.get(&rel_part),Some(relationships.as_slice()));assert_eq!(raw.slides[0].shapes.iter().find(|s|s.id==id).unwrap().kind,Kind::Other);}
}

#[test]
fn combo_chart_property_edits_keep_global_series_identity() {
    let mut chart=combo_chart();chart.series.push(Series{name:"Cost".into(),values:vec![Some(5.),Some(7.),Some(9.)],category_formula:None,value_formula:None,plot:Some(SeriesPlot::Column),x:None});chart.colors=vec![Some(0x112233),Some(0x445566),Some(0x778899)];chart.title="Edited title".into();
    let mut p=Presentation::new();let id=p.add_chart(0,chart.clone()).unwrap();let mut p=Presentation::open(&p.save().unwrap()).unwrap();let saved=p.save().unwrap();p=Presentation::open(&saved).unwrap();
    let actual=p.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(actual.title,"Edited title");assert_eq!(actual.series.iter().map(|s|s.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Margin","Cost"]);assert_eq!(actual.series.iter().map(|s|s.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Column)]);assert_eq!(actual.colors,chart.colors);
}

#[test]
fn libreoffice_combo_import_edit_and_round_trip_preserve_foreign_styles() {
    let bytes=include_bytes!("../tests/fixtures/libreoffice-four-series-combo.pptx");
    let mut presentation=Presentation::open(bytes).unwrap();
    let id=presentation.slides[0].shapes.iter().find(|shape|shape.chart.is_some()).unwrap().id;
    let part=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.clone().unwrap();
    let source=presentation.pkg.text(&part).unwrap();
    let original=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().clone();
    assert_eq!(original.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Units","Profit","Margin"]);
    assert_eq!(original.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Line)]);
    assert_eq!(pureoffice_opc::chart::global_series_order(&source),Some(vec![0,1,2,3]));
    assert_eq!(original.categories,vec!["Jan","Feb","Mar","Apr","May"]);
    assert_eq!(original.series.iter().map(|series|series.values.clone()).collect::<Vec<_>>(),vec![vec![Some(120.),Some(150.),Some(142.),Some(188.),Some(210.)],vec![Some(85.),Some(92.),Some(88.),Some(108.),Some(119.)],vec![Some(18.),Some(25.),Some(22.),Some(34.),Some(41.)],vec![Some(15.),Some(17.),Some(16.),Some(18.),Some(19.)]]);
    assert_eq!(original.colors,vec![Some(0xD94F70),Some(0x65A765),Some(0x2878B5),Some(0xED8A22)]);
    let identities=|xml:&str| {
        let root=pureoffice_opc::xml::parse(xml).unwrap();let plot=root.find("plotArea").unwrap();
        let mut values=plot.children.iter().filter(|group|group.name.ends_with("Chart")).flat_map(|group|group.children.iter().filter(|series|series.name=="ser")).map(|series| {
            (series.child("order").unwrap().attr("val").unwrap().to_string(),series.child("idx").unwrap().attr("val").unwrap().to_string())
        }).collect::<Vec<_>>();
        values.sort_by_key(|(order,_)|order.parse::<u32>().unwrap());values
    };
    let original_identities=identities(&source);
    let no_op=presentation.save().unwrap();
    assert_eq!(Package::read(&no_op).unwrap().text(&part).as_deref(),Some(source.as_str()));

    let colors=vec![Some(0x123456),Some(0x234567),Some(0x345678),Some(0x456789)];
    let slide=&mut presentation.slides[0];
    let shape=slide.shapes.iter_mut().find(|shape|shape.id==id).unwrap();
    let chart=shape.chart.as_mut().unwrap();chart.title="LibreOffice title edit".into();chart.colors=colors.clone();chart.categories[0]="Jan updated".into();chart.series[0].values[0]=Some(999.);shape.dirty=true;slide.dirty=true;
    let saved=presentation.save().unwrap();
    let edited=Package::read(&saved).unwrap().text(&part).unwrap();
    assert_eq!(pureoffice_opc::chart::global_series_order(&edited),Some(vec![0,1,2,3]));
    assert_eq!(identities(&edited),original_identities);
    for marker in ["<c:lang","<c:roundedCorners","<c:dLbls","<c:marker val=\"1\"","<c:smooth val=\"1\"","w=\"6480\"","<c:txPr"] {assert!(edited.contains(marker),"missing preserved LibreOffice style {marker}");}
    let parsed=pureoffice_opc::chart::supported_chart(&edited).unwrap();
    let mut expected=original.clone();expected.series[0].values[0]=Some(999.);
    assert_eq!(parsed.title,"LibreOffice title edit");assert_eq!(parsed.series,expected.series);assert_eq!(parsed.categories,vec!["Jan updated","Feb","Mar","Apr","May"]);assert_eq!(parsed.colors,colors);
    let reopened=Presentation::open(&saved).unwrap();
    assert_eq!(reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref(),Some(&parsed));

    let mut structural=Presentation::open(bytes).unwrap();
    let before=structural.pkg.text(&part).unwrap();
    let slide=&mut structural.slides[0];let shape=slide.shapes.iter_mut().find(|shape|shape.id==id).unwrap();shape.chart.as_mut().unwrap().series[0].plot=Some(SeriesPlot::Line);shape.dirty=true;slide.dirty=true;
    assert!(structural.save().is_err());
    assert_eq!(structural.pkg.text(&part).as_deref(),Some(before.as_str()));

    let mut count_change=Presentation::open(bytes).unwrap();
    let slide=&mut count_change.slides[0];let shape=slide.shapes.iter_mut().find(|shape|shape.id==id).unwrap();let extra=shape.chart.as_ref().unwrap().series[0].clone();shape.chart.as_mut().unwrap().series.push(extra);shape.dirty=true;slide.dirty=true;
    assert!(count_change.save().is_err());
    assert_eq!(count_change.pkg.text(&part).as_deref(),Some(before.as_str()));
}

#[test]
fn impress_resaved_combo_import_edit_and_round_trip_preserve_hidden_label_positions() {
    let bytes=include_bytes!("../tests/fixtures/impress-resaved-four-series-combo.pptx");let mut presentation=Presentation::open(bytes).unwrap();
    let id=presentation.slides[0].shapes.iter().find(|shape|shape.chart.is_some()).unwrap().id;
    let part=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.clone().unwrap();
    let source=presentation.pkg.text(&part).unwrap();
    assert_eq!(source.matches("<c:dLblPos").count(),4);assert_eq!(source.matches("<c:dLblPos val=\"outEnd\"/>").count(),2);assert_eq!(source.matches("<c:dLblPos val=\"r\"/>").count(),2);
    let original=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap().clone();
    assert_eq!(original.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Units","Profit","Margin"]);
    assert_eq!(original.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Line)]);
    assert_eq!(original.categories,vec!["Jan-QA","Feb","Mar","Apr","May"]);
    assert_eq!(original.colors,vec![Some(0xD94F70),Some(0x65A765),Some(0x2878B5),Some(0xED8A22)]);
    let formulas=|chart:&Chart|chart.series.iter().map(|series|(series.name.clone(),series.category_formula.clone(),series.value_formula.clone())).collect::<Vec<_>>();
    let original_formulas=formulas(&original);
    let no_op=presentation.save().unwrap();assert_eq!(Package::read(&no_op).unwrap().text(&part).as_deref(),Some(source.as_str()));

    let mut expected=original.clone();expected.title="Impress title edit".into();expected.colors=vec![Some(0x123456),Some(0x234567),Some(0x345678),Some(0x456789)];expected.categories[0]="Jan updated".into();expected.series[0].values[0]=Some(250.);
    let slide=&mut presentation.slides[0];let shape=slide.shapes.iter_mut().find(|shape|shape.id==id).unwrap();shape.chart=Some(expected.clone());shape.dirty=true;slide.dirty=true;
    let saved=presentation.save().unwrap();let edited=Package::read(&saved).unwrap().text(&part).unwrap();
    assert_eq!(edited.matches("<c:dLblPos").count(),4);assert_eq!(edited.matches("<c:smooth val=\"1\"/>").count(),2);assert!(edited.contains("<c:marker val=\"1\"/>"));assert!(edited.contains("w=\"19080\""));
    let parsed=pureoffice_opc::chart::supported_chart(&edited).unwrap();assert_eq!(parsed,expected);assert_eq!(formulas(&parsed),original_formulas);
    let reopened=Presentation::open(&saved).unwrap();let chart=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();assert_eq!(chart,&expected);
}

#[test]
fn impress_resaved_combo_with_date1904_and_text_fill_marker_imports() {
    let bytes=include_bytes!("../tests/fixtures/impress-resaved-four-series-combo-date1904.pptx");
    let mut presentation=Presentation::open(bytes).unwrap();
    let shape=presentation.slides[0].shapes.iter().find(|shape|shape.chart.is_some()).expect("LibreOffice-resaved combo chart should import as an editable chart");
    let part=shape.chart_part.clone().unwrap();
    let source=presentation.pkg.text(&part).unwrap();
    let chart=shape.chart.as_ref().unwrap();
    assert_eq!(chart.kind,ChartKind::Combo);
    assert_eq!(chart.title,"Quarterly operating metrics — four series");
    assert_eq!(chart.categories,vec!["Jan","Feb","Mar","Apr","May"]);
    assert_eq!(chart.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Units","Profit","Margin"]);
    assert_eq!(chart.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Line)]);
    assert_eq!(chart.series[0].values,vec![Some(120.),Some(150.),Some(142.),Some(188.),Some(210.)]);
    assert_eq!(chart.colors,vec![Some(0xD94F70),Some(0x65A765),Some(0x2878B5),Some(0xED8A22)]);
    let no_op=presentation.save().unwrap();
    assert_eq!(Package::read(&no_op).unwrap().text(&part).as_deref(),Some(source.as_str()));
}

#[test]
fn combo_chart_referenced_series_name_survives_changed_plot_and_two_roundtrips() {
    let (mut p,id,part,source_xml)=imported_combo_with_sales_name_reference();
    let source_chart=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();
    assert_eq!(source_chart.kind,ChartKind::Combo);
    assert_eq!(source_chart.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Margin","Cost"]);
    assert_eq!(pureoffice_opc::chart::global_series_order(&source_xml),Some(vec![0,2,1]));
    assert!(source_xml.contains("<c:f>Data!$B$1</c:f>"));

    let shape=p.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap();
    shape.chart.as_mut().unwrap().series[2].plot=Some(SeriesPlot::Line);shape.dirty=true;p.slides[0].dirty=true;
    let bytes=p.save().unwrap();
    let mut reopened=Presentation::open(&bytes).unwrap();
    let saved_xml=reopened.pkg.text(&part).unwrap();
    let saved_root=pureoffice_opc::xml::parse(&saved_xml).unwrap();
    let saved_series=saved_root.find("barChart").unwrap().children.iter().find(|node|node.name=="ser").unwrap();
    let saved_tx=saved_series.child("tx").unwrap();
    let saved_tx_xml=&saved_xml[saved_tx.span.0..saved_tx.span.1];
    assert!(saved_tx_xml.contains("strRef"),"changed Combo save must retain the imported series-name reference");
    assert!(saved_xml.contains("<c:f>Data!$B$1</c:f>"));
    assert!(saved_xml.contains("<c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>Sales</c:v></c:pt>"));
    assert_eq!(pureoffice_opc::chart::supported_chart(&saved_xml).unwrap().series[0].name,"Sales");
    assert_eq!(pureoffice_opc::chart::supported_chart(&saved_xml).unwrap().series[2].plot,Some(SeriesPlot::Line));
    for _ in 0..2 {let bytes=reopened.save().unwrap();reopened=Presentation::open(&bytes).unwrap();let xml=reopened.pkg.text(&part).unwrap();assert!(xml.contains("<c:f>Data!$B$1</c:f>"));assert_eq!(pureoffice_opc::chart::supported_chart(&xml).unwrap().series[2].plot,Some(SeriesPlot::Line));}
}

#[test]
fn combo_chart_name_reference_noop_preserves_original_parts_and_frame() {
    let (mut p,_id,part,_)=imported_combo_with_sales_name_reference();let slide=p.slides[0].part.clone();let rel_part=pureoffice_opc::rels_name(&slide);
    let chart_bytes=p.pkg.get(&part).unwrap().to_vec();let rel_bytes=p.pkg.get(&rel_part).unwrap().to_vec();let slide_bytes=p.pkg.get(&slide).unwrap().to_vec();
    for _ in 0..2 {p=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(p.pkg.get(&part),Some(chart_bytes.as_slice()));assert_eq!(p.pkg.get(&rel_part),Some(rel_bytes.as_slice()));assert_eq!(p.pkg.get(&slide),Some(slide_bytes.as_slice()));}
}

#[test]
fn combo_chart_name_reference_preservation_handles_namespace_forms_and_global_identity() {
    for namespace in ["alias","default","local"] {
        let (mut p,id,part,source)=imported_combo_with_sales_name_reference();
        let source=match namespace {
            "alias"=>source.replace("xmlns:c=","xmlns:q=").replace("c:","q:"),
            "default"=>source.replace("xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"","xmlns=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"").replace("<c:","<").replace("</c:","</"),
            _=>{
                let tx_start=source.find("<c:tx><c:strRef>").unwrap();let tx_end=tx_start+source[tx_start..].find("</c:tx>").unwrap()+"</c:tx>".len();
                let tx=source[tx_start..tx_end].replace("<c:tx>","<c:tx xmlns:q=\"http://schemas.openxmlformats.org/drawingml/2006/chart\">")
                    .replace("c:strRef","q:strRef").replace("c:f","q:f").replace("c:strCache","q:strCache").replace("c:ptCount","q:ptCount").replace("c:pt ","q:pt ").replace("c:pt>","q:pt>").replace("c:v","q:v");
                replace_first_combo_series_tx(&source,&tx)
            }
        };
        p.pkg.put(&part,source.clone(),Some(CHART_CT));p=Presentation::open(&p.pkg.write()).unwrap();
        let imported_shape=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap();
        assert!(imported_shape.chart.is_some(),"{namespace} namespace form was not imported; strict_supported={}",pureoffice_opc::chart::supported_chart(&source).is_some());
        let imported=imported_shape.chart.as_ref().unwrap();
        assert_eq!(imported.kind,ChartKind::Combo);assert_eq!(imported.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Margin","Cost"]);
        assert_eq!(pureoffice_opc::chart::global_series_order(&source),Some(vec![0,2,1]));
        let shape=p.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap();shape.chart.as_mut().unwrap().series[2].plot=Some(SeriesPlot::Line);shape.dirty=true;p.slides[0].dirty=true;
        p=Presentation::open(&p.save().unwrap()).unwrap();let output=p.pkg.text(&part).unwrap();let model=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();
        assert_eq!(model.series.iter().map(|series|series.name.as_str()).collect::<Vec<_>>(),vec!["Sales","Margin","Cost"]);assert_eq!(model.series.iter().map(|series|series.plot).collect::<Vec<_>>(),vec![Some(SeriesPlot::Column),Some(SeriesPlot::Line),Some(SeriesPlot::Line)]);
        assert!(output.contains("Data!$B$1"));assert!(output.contains("Sales"));assert_eq!(pureoffice_opc::chart::supported_chart(&output).unwrap(),*model);
        for _ in 0..2 {p=Presentation::open(&p.save().unwrap()).unwrap();let xml=p.pkg.text(&part).unwrap();assert!(xml.contains("Data!$B$1"));assert_eq!(pureoffice_opc::chart::supported_chart(&xml).unwrap().series[2].plot,Some(SeriesPlot::Line));}
    }
}

#[test]
fn combo_chart_name_reference_changed_in_nested_group_survives_save() {
    let (mut p,id,part,_)=imported_combo_with_sales_name_reference();let at=p.slides[0].shapes.iter().position(|shape|shape.id==id).unwrap();let chart=p.slides[0].shapes.remove(at);
    let mut group=Shape::new(id+100,"Nested chart group","rect",(0,0,1,1));group.kind=Kind::Group;group.children.push(chart);p.slides[0].shapes.push(group);
    let group=p.slides[0].shapes.iter_mut().find(|shape|shape.id==id+100).unwrap();group.children[0].chart.as_mut().unwrap().series[2].plot=Some(SeriesPlot::Line);group.children[0].dirty=true;group.dirty=true;p.slides[0].dirty=true;
    p=Presentation::open(&p.save().unwrap()).unwrap();let group=p.slides[0].shapes.iter().find(|shape|shape.id==id+100).unwrap();let chart=group.children[0].chart.as_ref().unwrap();let xml=p.pkg.text(&part).unwrap();
    assert_eq!(chart.series[2].plot,Some(SeriesPlot::Line));assert_eq!(chart.series[0].name,"Sales");assert!(xml.contains("Data!$B$1"));assert_eq!(pureoffice_opc::chart::supported_chart(&xml).unwrap().series[0].name,"Sales");
}

#[test]
fn combo_chart_name_reference_edits_reject_without_package_or_flag_changes() {
    for change in ["rename","count","kind"] {
        let (mut p,id,part,_)=imported_combo_with_sales_name_reference();
        let shape=p.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap();let chart=shape.chart.as_mut().unwrap();
        match change {
            "rename"=>chart.series[0].name="Renamed Sales".into(),
            "count"=>{chart.series.pop();},
            _=>chart.set_kind(ChartKind::Column).unwrap(),
        }
        shape.dirty=true;p.slides[0].dirty=true;
        let changed_model=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.clone();let part_bytes=p.pkg.get(&part).unwrap().to_vec();let package=p.pkg.write();let slide_dirty=p.slides[0].dirty;let shape_dirty=p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty;
        let error=p.save().unwrap_err();assert!(error.contains("Referenced series names"),"{change}: {error}");
        assert_eq!(p.pkg.write(),package);assert_eq!(p.pkg.get(&part),Some(part_bytes.as_slice()));assert_eq!(p.slides[0].dirty,slide_dirty);assert_eq!(p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty,shape_dirty);assert_eq!(p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart,changed_model);
        let error=p.save_as(FileKind::Pptx).unwrap_err();assert!(error.contains("Referenced series names"),"{change}: {error}");assert_eq!(p.pkg.write(),package);assert_eq!(p.slides[0].dirty,slide_dirty);assert_eq!(p.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().dirty,shape_dirty);
    }
}

#[test]
fn literal_combo_chart_plot_edit_still_saves_without_name_references() {
    let mut chart=combo_chart();chart.series.push(Series{name:"Cost".into(),values:vec![Some(5.),Some(7.),Some(9.)],category_formula:None,value_formula:None,plot:Some(SeriesPlot::Column),x:None});
    let mut presentation=Presentation::new();let id=presentation.add_chart(0,chart).unwrap();presentation=Presentation::open(&presentation.save().unwrap()).unwrap();
    let part=presentation.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart_part.clone().unwrap();let shape=presentation.slides[0].shapes.iter_mut().find(|shape|shape.id==id).unwrap();shape.chart.as_mut().unwrap().series[2].plot=Some(SeriesPlot::Line);shape.dirty=true;presentation.slides[0].dirty=true;
    let reopened=Presentation::open(&presentation.save().unwrap()).unwrap();let xml=reopened.pkg.text(&part).unwrap();let chart=reopened.slides[0].shapes.iter().find(|shape|shape.id==id).unwrap().chart.as_ref().unwrap();
    assert_eq!(chart.kind,ChartKind::Combo);assert_eq!(chart.series[2].plot,Some(SeriesPlot::Line));assert!(!xml.contains("strRef"));
}

#[test]
fn chart_add_and_recursive_save_preflight_are_transactional() {
    let mut p=Presentation::new();let before=p.pkg.write();let shapes=p.slides[0].shapes.len();let dirty=p.slides[0].dirty;
    let mut invalid=combo_chart();invalid.series[0].plot=None;
    assert!(p.add_chart(0,invalid).is_err());assert!(p.add_chart(usize::MAX,combo_chart()).is_err());
    assert_eq!(p.pkg.write(),before);assert_eq!(p.slides[0].shapes.len(),shapes);assert_eq!(p.slides[0].dirty,dirty);
    p.slides[0].shapes.push(Shape::new(u32::MAX,"ID overflow","rect",(0,0,1,1)));let before=p.pkg.write();let count=p.slides[0].shapes.len();assert!(p.add_chart(0,combo_chart()).is_err());assert_eq!(p.pkg.write(),before);assert_eq!(p.slides[0].shapes.len(),count);p.slides[0].shapes.pop();

    let id=p.add_chart(0,combo_chart()).unwrap();let at=p.slides[0].shapes.iter().position(|s|s.id==id).unwrap();let child=p.slides[0].shapes.remove(at);let mut group=Shape::new(id+1,"Chart group","rect",(0,0,1,1));group.kind=Kind::Group;group.children.push(child);p.slides[0].shapes.push(group);
    let parent=p.slides[0].shapes.iter_mut().find(|s|s.id==id+1).unwrap();parent.children[0].chart.as_mut().unwrap().series[0].values[0]=Some(f64::NAN);
    let model=parent.children[0].chart.clone();let package=p.pkg.write();let dirty=p.slides[0].dirty;
    assert!(p.save().is_err());assert_eq!(p.pkg.write(),package);assert_eq!(p.slides[0].dirty,dirty);let after=p.slides[0].shapes.iter().find(|s|s.id==id+1).unwrap().children[0].chart.as_ref().unwrap();assert!(after.series[0].values[0].unwrap().is_nan());let mut after=after.clone();let mut model=model.unwrap();after.series[0].values[0]=None;model.series[0].values[0]=None;assert_eq!(after,model);
    assert!(p.save_as(FileKind::Pptx).is_err());assert_eq!(p.pkg.write(),package);assert_eq!(p.slides[0].dirty,dirty);

    let mut broken=Presentation::new();let id=broken.add_chart(0,combo_chart()).unwrap();let shape=broken.slides[0].shapes.iter_mut().find(|s|s.id==id).unwrap();shape.kind=Kind::Other;let package=broken.pkg.write();assert!(broken.save().is_err());assert_eq!(broken.pkg.write(),package);
    let mut broken=Presentation::new();let id=broken.add_chart(0,combo_chart()).unwrap();broken.slides[0].shapes.iter_mut().find(|s|s.id==id).unwrap().embed=Some("rIdMissing".into());let package=broken.pkg.write();let dirty=broken.slides[0].dirty;assert!(broken.save().is_err());assert_eq!(broken.pkg.write(),package);assert_eq!(broken.slides[0].dirty,dirty);
    let mut broken=Presentation::new();let id=broken.add_chart(0,combo_chart()).unwrap();broken.slides[0].shapes.iter_mut().find(|s|s.id==id).unwrap().chart_part=Some("ppt/charts/missing.xml".into());let package=broken.pkg.write();assert!(broken.save().is_err());assert_eq!(broken.pkg.write(),package);
}

#[test]
fn in_group_child_edits_and_group_moves_persist_across_saves(){
    fn find(shapes:&[Shape],id:u32)->Option<&Shape>{shapes.iter().find_map(|s|if s.id==id{Some(s)}else{find(&s.children,id)})}
    fn find_mut(shapes:&mut [Shape],id:u32)->Option<&mut Shape>{for s in shapes{if s.id==id{return Some(s);};if let Some(found)=find_mut(&mut s.children,id){return Some(found);}}None}
    for imported in [false,true]{
        let mut p=Presentation::new();let mut g=Shape::new(102,"G","rect",(1000,1000,2500,500));g.kind=Kind::Group;g.children=vec![Shape::new(100,"A","rect",(1000,1000,500,500)),Shape::new(101,"B","rect",(3000,1000,500,500))];p.slides[0].shapes.push(g);p.slides[0].shapes.push(Shape::new(103,"Elsewhere","rect",(9000,9000,100,100)));p.slides[0].dirty=true;
        let first=p.save().unwrap();if imported{p=Presentation::open(&first).unwrap();}
        let child=find_mut(&mut p.slides[0].shapes,100).unwrap();child.x+=700;child.dirty=true;p.slides[0].dirty=true;
        let reopened=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(find(&reopened.slides[0].shapes,100).unwrap().x,1700,"imported={imported}");
        let group=find_mut(&mut p.slides[0].shapes,102).unwrap();let frame=(group.x+1000,group.y,group.w,group.h);group.set_frame(frame);p.slides[0].dirty=true;
        let elsewhere=find_mut(&mut p.slides[0].shapes,103).unwrap();elsewhere.x+=10;elsewhere.dirty=true;
        for _ in 0..2{let reopened=Presentation::open(&p.save().unwrap()).unwrap();let shapes=&reopened.slides[0].shapes;assert_eq!((find(shapes,100).unwrap().x,find(shapes,101).unwrap().x,find(shapes,102).unwrap().x,find(shapes,103).unwrap().x),(2700,4000,2000,9010),"imported={imported}");p.slides[0].dirty=true;}
    }
}

#[test]
fn restoring_original_gradient_after_an_edited_save_round_trips(){
    let original=Gradient { stops: vec![(0x2B6CD8, 0.0), (0xF2A900, 1.0)], angle: 30., radial: false, ..Default::default() };
    let mut p=Presentation::new();let mut shape=Shape::new(100,"Grad","rect",(1000,1000,500,500));shape.fill_grad=Some(original.clone());p.slides[0].shapes.push(shape);p.slides[0].dirty=true;
    let mut p=Presentation::open(&p.save().unwrap()).unwrap();let imported=p.slides[0].shapes.iter().find(|s|s.id==100).unwrap().fill_grad.clone().unwrap();
    let mut edited=imported.clone();edited.stops[0].0=0x00FF00;
    for grad in [edited,imported.clone()]{let shape=p.slides[0].shapes.iter_mut().find(|s|s.id==100).unwrap();shape.fill_grad=Some(grad);shape.dirty=true;shape.restyled=true;p.slides[0].dirty=true;p.save().unwrap();}
    let reopened=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(reopened.slides[0].shapes.iter().find(|s|s.id==100).unwrap().fill_grad.as_ref(),Some(&imported));
}

#[test]
fn selection_pane_names_hidden_objects_and_order_round_trip() {
    let mut p = Presentation::new();
    let mut a = Shape::new(5, "Box", "rect", (0, 0, 914400, 914400));a.hidden = true;
    p.slides[0].shapes = vec![a, Shape::new(6, "Oval", "ellipse", (0, 0, 914400, 914400))];p.slides[0].dirty = true;
    let mut back = Presentation::open(&p.save().unwrap()).unwrap();
    let ss = &back.slides[0].shapes;
    assert_eq!(ss.iter().map(|s| (s.id, s.name.as_str(), s.hidden)).collect::<Vec<_>>(), vec![(5, "Box", true), (6, "Oval", false)]);
    // Read shapes keep their own XML: only the name and 隐藏 of cNvPr change.
    let sl = &mut back.slides[0];
    sl.shapes[0].hidden = false;sl.shapes[0].name = "标题 \"A\" & B".into();sl.shapes[0].dirty = true;
    sl.shapes[1].hidden = true;sl.shapes[1].dirty = true;
    sl.shapes.swap(0, 1);sl.dirty = true;
    let again = Presentation::open(&back.save().unwrap()).unwrap();
    assert_eq!(again.slides[0].shapes.iter().map(|s| (s.id, s.name.as_str(), s.hidden)).collect::<Vec<_>>(), vec![(6, "Oval", true), (5, "标题 \"A\" & B", false)]);
    assert!(again.compatibility_report(FileKind::Ppt).issues.iter().any(|i| i.en.contains("hidden objects")));
    // Other cNvPr attributes and children are kept.
    let mut s = Shape::from_xml(7, "Old", r#"<p:sp><p:nvSpPr><p:cNvPr id="7" name="Old" descr="alt &quot;t&quot; &gt; x"><a:hlinkClick r:id="rId3"/></p:cNvPr><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/></p:sp>"#);
    s.name = "New".into();s.hidden = true;s.dirty = true;s.action = Some(crate::action::Action::Other);
    let xml = shape_xml(&s);
    assert!(xml.contains(r#"<p:cNvPr id="7" name="New" descr="alt &quot;t&quot; &gt; x" hidden="1"><a:hlinkClick r:id="rId3"/></p:cNvPr>"#), "{xml}");
    s.hidden = false;assert!(shape_xml(&s).contains(r#"<p:cNvPr id="7" name="New" descr="alt &quot;t&quot; &gt; x">"#));
}

/// `<p:sldIdLst />` from another program is a list already: slides and layouts go into it, not into a second one.
#[test]
fn empty_id_lists_are_filled_however_they_are_written() {
    fn swap(pkg: &mut pureoffice_opc::Package, part: &str, list: &str, new: &str) {
        let xml = pkg.text(part).unwrap();
        let (a, b) = crate::xml::child_span(&xml, list).unwrap();
        pkg.put(part, format!("{}{new}{}", &xml[..a], &xml[b..]), None);
    }
    let one = |p: &Presentation, part: &str, tag: &str| assert_eq!(p.pkg.text(part).unwrap().matches(tag).count(), 1, "{tag}");
    const MAIN: &str = "ppt/presentation.xml";
    for form in ["<X/>", "<X />", "<X></X>", "<X></X >"] {
        let mut p = Presentation::new();
        swap(&mut p.pkg, MAIN, "sldIdLst", &form.replace('X', "p:sldIdLst"));
        let mut p = Presentation::open(&p.pkg.write()).unwrap();
        p.add_slide(None, None);
        let n = p.slides.len();
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        assert_eq!(back.slides.len(), n, "{form}");
        one(&back, MAIN, "<p:sldIdLst");

        let mut p = Presentation::new();
        let master = p.slide_masters()[0].clone();
        swap(&mut p.pkg, &master, "sldLayoutIdLst", &form.replace('X', "p:sldLayoutIdLst"));
        let mut p = Presentation::open(&p.pkg.write()).unwrap();
        let layout = p.add_master_layout(&master, "新版式").unwrap();
        let back = Presentation::open(&p.save().unwrap()).unwrap();
        one(&back, &master, "<p:sldLayoutIdLst");
        assert!(back.layouts().iter().any(|l| l.0 == layout && l.1 == "新版式"), "{form}");
        assert_eq!(back.pkg.text(&master).unwrap().matches("<p:sldLayoutId ").count(), 1, "{form}");
    }
}

/// 隐藏幻灯片 and 循环放映 over attributes another program wrote in single quotes.
#[test]
fn show_and_loop_replace_single_quoted_attributes() {
    let mut p=Presentation::new();p.slides[0].hidden=true;p.slides[0].dirty=true;p.set_loop_show(true);p.save().unwrap();
    let props=p.pkg.parts.iter().map(|(n,_)|n).find(|n|n.ends_with("presProps.xml")).unwrap().clone();let slide=p.slides[0].part.clone();
    for (part,from,to) in [(&props," loop=\"1\""," loop = '1'"),(&slide," show=\"0\""," show='0'")] { let xml=p.pkg.text(part).unwrap();assert_eq!(xml.matches(from).count(),1,"{xml}");p.pkg.put(part,xml.replace(from,to),None); }
    let mut q=Presentation::open(&p.pkg.write()).unwrap();assert!(q.loop_show()&&q.slides[0].hidden);
    for on in [true,false] {
        q.set_loop_show(on);q.slides[0].hidden=on;q.slides[0].dirty=true;
        q=Presentation::open(&q.save().unwrap()).unwrap();assert_eq!((q.loop_show(),q.slides[0].hidden),(on,on));
        for (part,name) in [(&props,"loop"),(&slide,"show")] { let xml=q.pkg.text(part).unwrap();assert_eq!(xml.matches(&format!(" {name}=")).count()+xml.matches(&format!(" {name} =")).count(),usize::from(on),"{xml}"); }
    }
}

/// An imported scatter chart whose series each have X values of their own keeps them through an edit.
#[test]
fn imported_scatter_series_keep_their_own_x_values() {
    let mut p=Presentation::new();let id=p.add_chart(0,sample_chart()).unwrap();let mut pkg=Package::read(&p.save().unwrap()).unwrap();
    let part=p.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart_part.clone().unwrap();
    let ser=|i:usize,name:&str,col:&str,xs:[&str;2],ys:[&str;2]| { let cache=|v:[&str;2]|format!("<c:numCache><c:formatCode>General</c:formatCode><c:ptCount val='2'/><c:pt idx='0'><c:v>{}</c:v></c:pt><c:pt idx='1'><c:v>{}</c:v></c:pt></c:numCache>",v[0],v[1]);
        format!("<c:ser><c:idx val='{i}'/><c:order val='{i}'/><c:tx><c:v>{name}</c:v></c:tx><c:xVal><c:numRef><c:f>Sheet1!${col}$2:${col}$3</c:f>{}</c:numRef></c:xVal><c:yVal><c:numRef><c:f>Sheet1!$Z$2:$Z$3</c:f>{}</c:numRef></c:yVal></c:ser>",cache(xs),cache(ys)) };
    pkg.put(&part,format!("<?xml version='1.0'?><c:chartSpace xmlns:c='http://schemas.openxmlformats.org/drawingml/2006/chart' xmlns:a='http://schemas.openxmlformats.org/drawingml/2006/main'><c:chart><c:plotArea><c:scatterChart><c:scatterStyle val='lineMarker'/>{}{}<c:axId val='1'/><c:axId val='2'/></c:scatterChart></c:plotArea></c:chart></c:chartSpace>",ser(0,"A","A",["1","2"],["3","4"]),ser(1,"B","C",["100","200"],["5","6"])),None);
    let mut p=Presentation::open(&pkg.write()).unwrap();
    let chart=|p:&Presentation|p.slides[0].shapes.iter().find(|s|s.id==id).unwrap().chart.clone().unwrap();
    let mut want=chart(&p);assert_eq!((want.kind,want.categories.clone(),want.series[0].x.clone(),want.series[1].x.clone()),(ChartKind::Scatter,vec!["1".into(),"2".into()],None,Some(vec!["100".into(),"200".into()])));
    want.title="Edited".into();want.series[1].values[0]=Some(9.);
    let shape=p.slides[0].shapes.iter_mut().find(|s|s.id==id).unwrap();shape.chart=Some(want.clone());shape.dirty=true;p.slides[0].dirty=true;
    let back=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(chart(&back),want);
    let xml=back.pkg.text(&part).unwrap();assert!(xml.contains("Sheet1!$C$2:$C$3</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"2\"/><c:pt idx=\"0\"><c:v>100</c:v>"),"{xml}");
}

/// 保存 writes a copy of the deck, so the open one never learns what was
/// written. Whatever was edited and saved before, its file says the same as
/// that of a deck saved in place.
#[test]
fn saving_copies_writes_the_same_decks_as_saving_in_place() {
    fn shapes(shapes: &[Shape]) -> Vec<String> {
        shapes.iter().map(|s| format!("{} {} {:?} {:?} {} {} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}", s.id, s.name, s.kind, (s.x, s.y, s.w, s.h), s.rot, s.geom, s.fill, s.line, s.text, s.ph, s.image, s.chart, s.smart_art, s.table, s.hidden, shapes_of(s))).collect()
    }
    fn shapes_of(s: &Shape) -> Vec<String> { shapes(&s.children) }
    fn says(bytes: &[u8]) -> Vec<String> {
        let p = Presentation::open(bytes).unwrap();
        let mut all = vec![format!("{:?}", p.size)];
        for s in &p.slides {
            let media: Vec<_> = s.shapes.iter().filter_map(|s| p.media(s.image.as_ref()?)).collect();
            all.push(format!("{:?} {:?} {:?} {:?} {} {:?} {media:?} {:?}", s.layout, s.bg, s.notes, s.hidden, s.section.is_some(), s.transition, s.comments));
            all.extend(shapes(&s.shapes));
        }
        all
    }
    fn edit(p: &mut Presentation, op: usize, r: usize) {
        let ix = r % p.slides.len();
        let n = p.slides[ix].shapes.len();
        match op {
            0 => { p.add_slide(Some(ix), None); }
            1 => { p.duplicate_slide(ix); }
            2 if p.slides.len() > 2 => p.delete_slide(ix),
            3 => { let to = r / 7 % p.slides.len(); p.move_slide(ix, to); }
            4 => { let s = &mut p.slides[ix]; s.notes = format!("备注 {r}\n二"); s.notes_dirty = true; }
            5 => { let s = &mut p.slides[ix]; s.bg = Some(r as u32 & 0xFFFFFF); s.bg_dirty = true; s.dirty = true; }
            6 => { let s = &mut p.slides[ix]; s.hidden = !s.hidden; s.dirty = true; }
            7 => {
                let (part, rid) = p.add_image(ix, format!("picture {r}").into_bytes(), "png");
                let mut pic = Shape::new(p.next_shape_id(ix), "图片", "rect", (r as i64, 0, 914400, 914400));
                (pic.kind, pic.image, pic.embed) = (Kind::Picture, Some(part), Some(rid));
                p.slides[ix].shapes.push(pic);
                p.slides[ix].dirty = true;
            }
            8 => { p.add_chart(ix, sample_chart()).unwrap(); }
            9 => { p.add_smart_art(ix, SmartArt::sample(Layout::Process)).unwrap(); }
            10 => {
                let mut g = Shape::new(p.next_shape_id(ix), "组合", "rect", (1000000, 500000, 3000000, 2000000));
                g.kind = Kind::Group;
                g.children = vec![Shape::new(g.id + 1, "a", "rect", (1200000, 700000, 800000, 600000)), Shape::new(g.id + 2, "b", "ellipse", (2200000, 900000, 900000, 700000))];
                p.slides[ix].shapes.push(g);
                p.slides[ix].dirty = true;
            }
            11 => {
                let mut t = Shape::new(p.next_shape_id(ix), "表格", "rect", (0, 0, 4000000, 2000000));
                t.kind = Kind::Table;
                t.table = vec![vec![text("A", 18.), text("B", 18.)], vec![text("1", 18.), text(&r.to_string(), 18.)]];
                p.slides[ix].shapes.push(t);
                p.slides[ix].dirty = true;
            }
            12 => p.set_section(ix, (!r.is_multiple_of(3)).then_some("节")),
            13 => p.set_footer(ix, "ftr", (!r.is_multiple_of(3)).then_some("页脚")),
            14 if n > 0 => { p.slides[ix].shapes.remove(r / 5 % n); p.slides[ix].dirty = true; }
            _ if n > 0 => {
                let s = &mut p.slides[ix].shapes[r / 5 % n];
                s.set_frame((r as i64 * 100, 200, s.w + 100, s.h));
                match s.kind {
                    Kind::Shape => { s.text = Some(text(&format!("文字 {r}"), 20.)); s.fill = Some(r as u32 & 0xFFFF); s.restyled = true; }
                    Kind::Chart => if let Some(c) = &mut s.chart { c.title = format!("图 {r}"); },
                    Kind::Table => s.table[0][0] = text(&format!("格 {r}"), 18.),
                    _ => {}
                }
                s.dirty = true;
                p.slides[ix].dirty = true;
            }
            _ => {}
        }
    }
    let rounds = std::env::var("SAVE_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
    for seed in 0..rounds {
        let mut state = seed as u64 * 0x9E37_79B9 + 1;
        let mut next = |n: usize| { state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (state >> 33) as usize % n };
        let mut open = Presentation::new();
        for step in 0..4 { edit(&mut open, 15 * (step % 2), step); }
        let mut open = Presentation::open(&open.save().unwrap()).unwrap();
        let mut in_place = open.clone();
        for step in 0..12 {
            for _ in 0..1 + next(3) {
                let (op, r) = (next(22), next(100_000));
                edit(&mut open, op, r);
                edit(&mut in_place, op, r);
            }
            let (copy, settled) = (open.clone().save().unwrap(), in_place.save().unwrap());
            let (copy, settled) = (says(&copy), says(&settled));
            for (a, b) in copy.iter().zip(&settled) { assert_eq!(a, b, "seed {seed}, save {step}"); }
            assert_eq!(copy.len(), settled.len());
        }
    }
}

/// Copies share what they have in common: a change copies its slide, and
/// saving only the ones it writes.
#[test]
fn copies_share_the_slides_and_parts_that_did_not_change() {
    let mut p = Presentation::new();
    for i in 0..7 { p.add_slide(Some(i), None); }
    p.save().unwrap();
    let own = |a: &Presentation, b: &Presentation| a.slides.iter().zip(&b.slides).enumerate().filter(|(_, (a, b))| !Shared::same(a, b)).map(|(i, _)| i).collect::<Vec<_>>();
    let before = p.clone();
    let (_, text) = (p.slides[3].shapes.len(), p.slides[3].notes.clone());
    assert!(own(&before, &p).is_empty(), "reading copies nothing");
    p.slides[3].hidden = true;
    p.slides[3].dirty = true;
    p.refresh_fields();
    assert_eq!(own(&before, &p), [3]);
    assert!(!before.slides[3].hidden && before.slides[3].notes == text);
    // What is saved is a copy, and leaves the rest shared as well.
    let mut written = p.clone();
    written.save().unwrap();
    assert_eq!(own(&before, &written), [3]);
    let parts = |a: &Presentation, b: &Presentation| a.pkg.parts.iter().filter(|(n, x)| b.pkg.parts.iter().any(|(m, y)| n == m && !std::sync::Arc::ptr_eq(x, y))).map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert!(parts(&before, &written).contains(&p.slides[3].part));
    let slides = parts(&before, &written).iter().filter(|n| p.slides.iter().any(|s| s.part == **n)).count();
    assert_eq!(slides, 1, "{:?}", parts(&before, &written));
    // A slide that moves is the same slide, whatever number it shows.
    p.move_slide(0, 6);
    let kept = p.slides.iter().filter(|s| before.slides.iter().any(|b| Shared::same(s, b))).count();
    assert!(kept >= 6, "{kept}");
}
