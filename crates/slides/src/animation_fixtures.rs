use crate::{*,animation::{Animation,Animations,Effect,Trigger}};

fn rel(id:&str,kind:&str,target:&str)->Rel {Rel {id:id.into(),kind:format!("{REL}/{kind}"),target:target.into(),external:false}}
fn shape(id:u32,label:&str,x:i64,y:i64,color:&str)->String {
    format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{label}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="1905000" cy="762000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="{color}"/></a:solidFill></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr sz="1800"/><a:t>{label}</a:t></a:r></a:p></p:txBody></p:sp>"#)
}
const GROUP:&str=r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#;
const HEAD:&str=r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst><p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst>"#;
const TAIL:&str=r#"</p:childTnLst></p:cTn><p:prevCondLst><p:cond evt="onPrev" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:prevCondLst><p:nextCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:nextCondLst></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#;
fn timing()->String {
    let click1=r##"<p:par><p:cTn id="3" fill="hold"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst><p:childTnLst>
<p:par><p:cTn id="10" presetID="10" presetClass="entr" presetSubtype="0" nodeType="clickEffect" fill="hold"><p:stCondLst><p:cond delay="100"/></p:stCondLst><p:childTnLst><p:animEffect transition="in" filter="fade"><p:cBhvr><p:cTn id="11" dur="600" fill="hold"/><p:tgtEl><p:spTgt spid="2"/></p:tgtEl></p:cBhvr></p:animEffect></p:childTnLst></p:cTn></p:par>
<p:par><p:cTn id="20" presetID="2" presetClass="entr" presetSubtype="8" nodeType="withEffect" fill="hold"><p:stCondLst><p:cond delay="300"/></p:stCondLst><p:childTnLst><p:anim calcmode="lin" valueType="num"><p:cBhvr additive="base"><p:cTn id="21" dur="800" fill="hold"/><p:tgtEl><p:spTgt spid="3"/></p:tgtEl><p:attrNameLst><p:attrName>ppt_x</p:attrName></p:attrNameLst></p:cBhvr><p:from><p:strVal val="-1"/></p:from><p:to><p:strVal val="#ppt_x"/></p:to></p:anim></p:childTnLst></p:cTn></p:par>
<p:par><p:cTn id="30" presetID="22" presetClass="exit" presetSubtype="2" nodeType="afterEffect" fill="hold"><p:stCondLst><p:cond delay="1150"/></p:stCondLst><p:childTnLst><p:animEffect transition="out" filter="wipe(right)"><p:cBhvr><p:cTn id="31" dur="500" fill="hold"/><p:tgtEl><p:spTgt spid="2"/></p:tgtEl></p:cBhvr></p:animEffect></p:childTnLst></p:cTn></p:par>
</p:childTnLst></p:cTn></p:par>"##;
    let click2=r#"<p:par><p:cTn id="4" fill="hold"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst><p:childTnLst>
<p:par><p:cTn id="40" presetID="23" presetClass="entr" presetSubtype="16" nodeType="clickEffect" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:animEffect transition="in" filter="zoom(in)"><p:cBhvr><p:cTn id="41" dur="1000" fill="hold"/><p:tgtEl><p:spTgt spid="4"/></p:tgtEl></p:cBhvr></p:animEffect></p:childTnLst></p:cTn></p:par>
<p:par><p:cTn id="50" presetID="1" presetClass="exit" presetSubtype="0" nodeType="afterEffect" dur="1" fill="hold"><p:stCondLst><p:cond delay="1100"/></p:stCondLst><p:childTnLst><p:set><p:cBhvr><p:cTn id="51" dur="1" fill="hold"/><p:tgtEl><p:spTgt spid="3"/></p:tgtEl><p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="hidden"/></p:to></p:set></p:childTnLst></p:cTn></p:par>
<p:par><p:cTn id="60" presetID="1" presetClass="entr" presetSubtype="0" nodeType="withEffect" dur="1" fill="hold"><p:stCondLst><p:cond delay="1100"/></p:stCondLst><p:childTnLst><p:set><p:cBhvr><p:cTn id="61" dur="1" fill="hold"/><p:tgtEl><p:spTgt spid="5"/></p:tgtEl><p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="visible"/></p:to></p:set></p:childTnLst></p:cTn></p:par>
</p:childTnLst></p:cTn></p:par>"#;
    format!("{HEAD}{click1}{click2}{TAIL}")
}
fn fixture()->Package {
    let mut p=Package::new();let main="ppt/presentation.xml";p.set_rels("",&[rel("main","officeDocument",main)]);
    p.put(main,format!(r#"<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="master"/></p:sldMasterIdLst><p:sldIdLst><p:sldId id="256" r:id="s1"/><p:sldId id="257" r:id="s2"/></p:sldIdLst><p:sldSz cx="9144000" cy="5143500"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#),Some("application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"));
    p.set_rels(main,&[rel("master","slideMaster","ppt/slideMasters/master.xml"),rel("s1","slide","ppt/slides/slide1.xml"),rel("s2","slide","ppt/slides/slide2.xml")]);
    let colors=r#"accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" bg1="lt1" bg2="lt2" tx1="dk1" tx2="dk2" hlink="hlink" folHlink="folHlink""#;
    p.put("ppt/slideMasters/master.xml",format!(r#"<p:sldMaster {NS}><p:cSld><p:spTree>{GROUP}</p:spTree></p:cSld><p:clrMap {colors}/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="layout"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle/><p:bodyStyle/><p:otherStyle/></p:txStyles></p:sldMaster>"#),Some("application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"));
    p.set_rels("ppt/slideMasters/master.xml",&[rel("layout","slideLayout","ppt/slideLayouts/layout.xml"),rel("theme","theme","ppt/theme/theme.xml")]);
    p.put("ppt/slideLayouts/layout.xml",format!(r#"<p:sldLayout {NS} type="blank" preserve="1"><p:cSld name="Blank"><p:spTree>{GROUP}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#),Some("application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"));
    p.set_rels("ppt/slideLayouts/layout.xml",&[rel("master","slideMaster","ppt/slideMasters/master.xml")]);
    let scheme=[("dk1","000000"),("lt1","FFFFFF"),("dk2","202020"),("lt2","EEEEEE"),("accent1","4472C4"),("accent2","ED7D31"),("accent3","A5A5A5"),("accent4","FFC000"),("accent5","5B9BD5"),("accent6","70AD47"),("hlink","0000FF"),("folHlink","800080")].into_iter().map(|(n,c)|format!("<a:{n}><a:srgbClr val=\"{c}\"/></a:{n}>")).collect::<String>();
    let fill=r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#.repeat(3);let line=r#"<a:ln w="9525" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/></a:ln>"#.repeat(3);let effects="<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    p.put("ppt/theme/theme.xml",format!(r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Independent"><a:themeElements><a:clrScheme name="Independent">{scheme}</a:clrScheme><a:fontScheme name="Independent"><a:majorFont><a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme><a:fmtScheme name="Independent"><a:fillStyleLst>{fill}</a:fillStyleLst><a:lnStyleLst>{line}</a:lnStyleLst><a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#),Some("application/vnd.openxmlformats-officedocument.theme+xml"));
    let shapes=[shape(2,"FADE THEN WIPE",635000,635000,"4472C4"),shape(3,"FLY THEN EXIT",3175000,635000,"ED7D31"),shape(4,"ZOOM IN",635000,2286000,"70AD47"),shape(5,"APPEAR",3175000,2286000,"FFC000")].join("");
    let unsupported=r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" repeatCount="2000" nodeType="tmRoot"><p:childTnLst><p:animMotion origin="layout" path="M 0 0 L .5 .5 E"><p:cBhvr><p:cTn id="2" dur="1000"/><p:tgtEl><p:spTgt spid="2"/></p:tgtEl></p:cBhvr></p:animMotion></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#;
    for (i,timing) in [timing(),unsupported.into()].into_iter().enumerate() {let part=format!("ppt/slides/slide{}.xml",i+1);p.put(&part,format!(r#"<p:sld {NS}><p:cSld name="Animation fixture {}"><p:bg><p:bgPr><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill></p:bgPr></p:bg><p:spTree>{GROUP}{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>{timing}</p:sld>"#,i+1),Some(SLIDE_CT));p.set_rels(&part,&[rel("layout","slideLayout","ppt/slideLayouts/layout.xml")]);}
    p
}
fn open(p:&Package)->Presentation {Presentation::open(&p.write()).unwrap()}
/// The fixture with slide 1's timing replaced.
fn fixture_with(timing_xml:&str)->Package {let mut p=fixture();let part="ppt/slides/slide1.xml";let xml=p.text(part).unwrap().replace(&timing(),timing_xml);p.put(part,xml,None);p}
fn timing_part(p:&Package,part:&str)->String {let src=p.text(part).unwrap();let root=xml::parse(&src).unwrap();root.el("timing").map(|e|src[e.span.0..e.span.1].to_string()).unwrap_or_default()}

#[test]
fn independent_standard_timing_reads_order_delays_and_preserves_opaque() {
    let original=fixture();let mut p=open(&original);let a=&p.slides[0].animations;assert!(a.editable(),"{:?}",a.warnings);assert_eq!(a.effects.len(),6);assert_eq!(a.builds(),2);
    assert_eq!(a.effects.iter().map(|a|a.delay_ms).collect::<Vec<_>>(),[100,200,50,0,100,0]);
    assert_eq!(a.effects.iter().map(|a|a.duration_ms).collect::<Vec<_>>(),[600,800,500,1000,1,1]);
    assert_eq!(a.build_duration(1),1650);assert_eq!(a.build_duration(2),1101);
    assert!(!a.frame(2,0,0).visible);assert!(!a.frame(5,1,99999).visible);assert!(a.frame(2,1,400).opacity>0.4);assert!(!a.frame(2,1,1650).visible);assert!(a.frame(4,2,500).scale>0.4);assert!(!a.frame(3,2,1101).visible);assert!(a.frame(5,2,1101).visible);
    assert!(!p.slides[1].animations.editable());assert!(p.slides[1].animations.warnings.iter().any(|w|w.contains("Motion paths")));assert!(p.slides[1].animations.warnings.iter().any(|w|w.contains("Repeat")));
    let saved=Package::read(&p.save().unwrap()).unwrap();for i in 1..=2 {let part=format!("ppt/slides/slide{i}.xml");assert_eq!(saved.get(&part),original.get(&part));}
    let before=timing_part(&original,&p.slides[1].part);p.slides[1].shapes[0].fill=Some(0xFF0000);p.slides[1].shapes[0].dirty=true;p.slides[1].dirty=true;let saved=Package::read(&p.save().unwrap()).unwrap();assert_eq!(timing_part(&saved,&p.slides[1].part),before);
    let s=&mut *p.slides[1];assert!(s.animations.replace(vec![],&s.shapes).is_err());assert!(p.compatibility_report(FileKind::Pptx).has("slides.animations"));
}

#[test]
fn every_supported_effect_direction_and_trigger_roundtrips() {
    let mut p=open(&fixture());let mut effects=vec![];
    for exit in [false,true] {for effect in [Effect::Appear,Effect::Fade,Effect::Fly,Effect::Wipe,Effect::Zoom] {for dir in [Direction::Left,Direction::Right,Direction::Up,Direction::Down] {
        if !matches!(effect,Effect::Fly|Effect::Wipe)&&dir!=Direction::Left {continue;}
        for trigger in [Trigger::Click,Trigger::WithPrevious,Trigger::AfterPrevious] {let mut a=Animation::new(2,effect,exit);a.direction=dir;a.trigger=trigger;a.duration_ms=if effects.len()%2==0 {125}else{0};a.delay_ms=23;effects.push(a);}
    }}}
    let s=&mut *p.slides[0];s.animations.replace(effects.clone(),&s.shapes).unwrap();let mut q=Presentation::open(&p.save().unwrap()).unwrap();assert!(q.slides[0].animations.editable(),"{:?}",q.slides[0].animations.warnings);assert_eq!(q.slides[0].animations.effects,effects);assert_eq!(Presentation::open(&q.save().unwrap()).unwrap().slides[0].animations.effects,effects);
}

#[test]
fn emphasis_effects_and_motion_paths_roundtrip() {
    let mut p=open(&fixture());let mut effects=vec![];
    for effect in [Effect::Pulse,Effect::Grow,Effect::Spin,Effect::Transparency,Effect::Color] {for trigger in [Trigger::Click,Trigger::AfterPrevious] {let mut a=Animation::new(2,effect,false);a.trigger=trigger;effects.push(a);}}
    effects[3].amount=0.5;effects[5].amount = -180.;effects[7].amount=0.25;effects[9].color=0x00B050;
    for i in 0..animation::motion_presets().len() {effects.push(Animation::motion(3,i));}
    let mut custom=Animation::new(3,Effect::Path,false);custom.path=vec![(0.,0.),(0.1,-0.05),(0.125,0.3)];custom.accel=50_000;custom.decel=50_000;custom.duration_ms=1500;effects.push(custom);
    let s=&mut *p.slides[0];s.animations.replace(effects.clone(),&s.shapes).unwrap();
    let mut q=Presentation::open(&p.save().unwrap()).unwrap();
    assert!(q.slides[0].animations.editable(),"{:?}",q.slides[0].animations.warnings);assert_eq!(q.slides[0].animations.effects,effects);
    let xml=q.pkg.text(&q.slides[0].part).unwrap();
    for needle in [r#"presetID="26" presetClass="emph""#,r#"<p:animRot by="-10800000">"#,r#"<p:by x="50000" y="50000"/>"#,r#"prLst="opacity: 0.25""#,r#"val="00B050""#,r#"path="M 0 0 L 0 0.25 E""#,r#"path="M 0 0 C 0 0.2 0.25 0.2 0.25 0 E""#,r#"accel="50000" decel="50000""#] {assert!(xml.contains(needle),"{needle}");}
    assert_eq!(Presentation::open(&q.save().unwrap()).unwrap().slides[0].animations.effects,effects);
}

#[test]
fn powerpoint_style_paths_with_easing_and_rotation_centre_stay_editable() {
    let body=format!(r#"{HEAD}<p:par><p:cTn id="3" fill="hold"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="5" presetID="42" presetClass="path" presetSubtype="0" accel="50000" decel="50000" fill="hold" nodeType="clickEffect"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:animMotion origin="layout" path="M -4.58333E-6 -4.07407E-6 L -4.58333E-6 0.24722 E" pathEditMode="relative" rAng="0" ptsTypes="AA"><p:cBhvr><p:cTn id="6" dur="2000" fill="hold"/><p:tgtEl><p:spTgt spid="2"/></p:tgtEl><p:attrNameLst><p:attrName>ppt_x</p:attrName><p:attrName>ppt_y</p:attrName></p:attrNameLst></p:cBhvr><p:rCtr x="0" y="12361"/></p:animMotion></p:childTnLst></p:cTn></p:par><p:par><p:cTn id="7" presetID="6" presetClass="emph" presetSubtype="0" fill="hold" nodeType="withEffect"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:animScale><p:cBhvr><p:cTn id="8" dur="2000" fill="hold"/><p:tgtEl><p:spTgt spid="2"/></p:tgtEl></p:cBhvr><p:by x="150000" y="150000"/></p:animScale></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par>{TAIL}"#);
    let p=open(&fixture_with(&body));let a=&p.slides[0].animations;
    assert!(a.editable(),"{:?}",a.warnings);
    assert_eq!((a.effects[0].effect,a.effects[0].preset,a.effects[0].accel,a.effects[0].duration_ms),(Effect::Path,42,50_000,2000));
    assert!((a.effects[0].path[1].1-0.24722).abs()<1e-6);assert_eq!((a.effects[1].effect,a.effects[1].amount),(Effect::Grow,1.5));
    // Eased: slower than linear at the start, at the end of the path when done.
    let early=a.frame(2,1,200);assert!(early.my>0.&&early.my<0.24722*0.1,"{}",early.my);
    let done=a.frame(2,1,2000);assert!((done.my-0.24722).abs()<1e-4&&(done.scale-1.5).abs()<1e-4&&done.visible);
}

#[test]
fn emphasis_plays_and_holds_while_the_shape_stays_visible() {
    let shapes=[Shape::new(2,"Target","rect",(0,0,10,10))];let mut set=Animations::default();
    let mut grow=Animation::new(2,Effect::Grow,false);grow.duration_ms=1000;
    let mut spin=Animation::new(2,Effect::Spin,false);spin.duration_ms=1000;spin.amount=90.;
    let mut fade=Animation::new(2,Effect::Transparency,false);fade.duration_ms=1000;
    let mut color=Animation::new(2,Effect::Color,false);color.duration_ms=1000;color.color=0x123456;color.trigger=Trigger::WithPrevious;
    let mut pulse=Animation::new(2,Effect::Pulse,false);pulse.amount=1.2;
    let path=Animation::motion(2,3);
    let mut out=Animation::new(2,Effect::Fade,true);out.duration_ms=1000;
    set.replace(vec![grow,spin,fade,color,pulse,path,out],&shapes).unwrap();
    let f=set.frame(2,0,0);assert!(f.visible&&f.scale==1.&&f.rot==0.,"visible before its emphasis");
    assert!((set.frame(2,1,500).scale-1.25).abs()<1e-4);
    let f=set.frame(2,2,500);assert!((f.scale-1.5).abs()<1e-4&&(f.rot-45.).abs()<1e-3,"grow holds while spin plays");
    let f=set.frame(2,3,500);assert!((f.opacity-0.75).abs()<1e-4&&f.tint.is_some_and(|(c,p)|c==0x123456&&(p-0.5).abs()<1e-4));
    let f=set.frame(2,4,250);assert!((f.scale-1.5*1.2).abs()<1e-3,"pulse peaks halfway");assert!((set.frame(2,4,500).scale-1.5).abs()<1e-3,"and comes back");
    let f=set.frame(2,5,2000);assert!((f.mx-0.25).abs()<1e-4&&f.my==0.);
    assert!(set.frame(2,6,500).visible&&!set.frame(2,6,1000).visible&&!set.final_visible(2));
    let mut bad=Animation::motion(2,0);bad.path.truncate(1);assert!(set.replace(vec![bad],&shapes).is_err());
    let mut bad=Animation::new(2,Effect::Spin,false);bad.exit=true;assert!(set.replace(vec![bad],&shapes).is_err());
}

struct RecoveryTemp(std::path::PathBuf);
impl RecoveryTemp {
    fn new()->Self {
        let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path=std::env::temp_dir().join(format!("pureoffice-slides-recovery-{}-{stamp}",std::process::id()));
        std::fs::create_dir_all(&path).unwrap();Self(path)
    }
}
impl Drop for RecoveryTemp {fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}

#[test]
fn recovery_record_preserves_modeled_animation_and_opaque_timing() {
    let mut p=open(&fixture());let unsupported_part=p.slides[1].part.clone();let mut effects=vec![];
    for exit in [false,true] {for effect in [Effect::Appear,Effect::Fade,Effect::Fly,Effect::Wipe,Effect::Zoom] {for dir in [Direction::Left,Direction::Right,Direction::Up,Direction::Down] {
        if !matches!(effect,Effect::Fly|Effect::Wipe)&&dir!=Direction::Left {continue;}
        for trigger in [Trigger::Click,Trigger::WithPrevious,Trigger::AfterPrevious] {
            let mut a=Animation::new([2,3,4,5][effects.len()%4],effect,exit);a.direction=dir;a.trigger=trigger;a.duration_ms=if effects.len()%2==0 {0}else{125};a.delay_ms=(effects.len()%7) as u32*23;effects.push(a);
        }
    }}}
    let s=&mut *p.slides[0];s.animations.replace(effects.clone(),&s.shapes).unwrap();
    let duplicate=p.duplicate_slide(0);let duplicate_effects=p.slides[duplicate].animations.effects.clone();
    assert_eq!(duplicate_effects.len(),effects.len());
    for (old,new) in effects.iter().zip(&duplicate_effects) {
        assert_ne!(old.shape,new.shape);assert!(p.slides[duplicate].shapes.iter().any(|shape|shape.id==new.shape));
        assert_eq!((old.effect,old.exit,old.direction,old.trigger,old.duration_ms,old.delay_ms),(new.effect,new.exit,new.direction,new.trigger,new.duration_ms,new.delay_ms));
    }
    let deleted_target=duplicate_effects[0].shape;p.slides[duplicate].shapes.retain(|shape|shape.id!=deleted_target);p.slides[duplicate].dirty=true;
    let expected_duplicate:Vec<_>=duplicate_effects.into_iter().filter(|animation|animation.shape!=deleted_target).collect();
    let unsupported_index=p.slides.iter().position(|slide|slide.part==unsupported_part).unwrap();
    let warnings=p.slides[unsupported_index].animations.warnings.clone();assert!(!warnings.is_empty());assert!(!p.slides[unsupported_index].animations.editable());
    let snapshot=p.save().unwrap();let package=Package::read(&snapshot).unwrap();
    let opaque_timing=timing_part(&package,&unsupported_part);assert!(!opaque_timing.is_empty());

    let temp=RecoveryTemp::new();let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let meta=pureoffice_core::recovery::BackupMeta {id:format!("slides-{}-{stamp}",std::process::id()),title:"animation recovery".into(),path:None,saved_at:1,kind:"pptx".into()};
    pureoffice_core::recovery::write(&temp.0,&meta,&snapshot).unwrap();
    assert_eq!(pureoffice_core::recovery::list(&temp.0).iter().map(|entry|entry.id.as_str()).collect::<Vec<_>>(),vec![meta.id.as_str()]);
    let recovered=pureoffice_core::recovery::read(&temp.0,&meta.id).unwrap();assert_eq!(recovered,snapshot);
    let mut restored=Presentation::open(&recovered).unwrap();
    assert_eq!(restored.slides[0].animations.effects,effects);
    assert_eq!(restored.slides[duplicate].animations.effects,expected_duplicate);
    assert!(restored.slides[duplicate].animations.effects.iter().all(|animation|animation.shape!=deleted_target));
    assert_eq!(restored.slides[unsupported_index].animations.warnings,warnings);assert!(!restored.slides[unsupported_index].animations.editable());
    for shape in 2..=5 {for build in 0..=p.slides[0].animations.builds() {for time in [0,23,125,500,1500] {
        let expected=p.slides[0].animations.frame(shape,build,time);let actual=restored.slides[0].animations.frame(shape,build,time);
        assert_eq!((actual.visible,actual.opacity,actual.dx,actual.dy,actual.scale,actual.clip,actual.direction),(expected.visible,expected.opacity,expected.dx,expected.dy,expected.scale,expected.clip,expected.direction));
    }}}
    let saved=restored.save().unwrap();let saved_package=Package::read(&saved).unwrap();
    assert_eq!(timing_part(&saved_package,&unsupported_part),opaque_timing);
    let reopened=Presentation::open(&saved).unwrap();assert_eq!(reopened.slides[unsupported_index].animations.warnings,warnings);
}

#[test]
fn duplicate_remaps_targets_and_delete_prunes_with_recovery() {
    let mut p=open(&fixture());let old=p.slides[0].animations.effects.clone();let copy=p.duplicate_slide(0);
    assert_eq!(p.slides[copy].animations.effects.len(),old.len());for (a,b) in old.iter().zip(&p.slides[copy].animations.effects) {assert_ne!(a.shape,b.shape);assert!(p.slides[copy].shapes.iter().any(|s|s.id==b.shape));assert_eq!(a.effect,b.effect);}
    let mut q=Presentation::open(&p.save().unwrap()).unwrap();assert_eq!(q.slides[copy].animations.effects,p.slides[copy].animations.effects);let before=q.clone();let target=q.slides[copy].animations.effects[0].shape;q.slides[copy].shapes.retain(|s|s.id!=target);let reopened=Presentation::open(&q.save().unwrap()).unwrap();assert!(reopened.slides[copy].animations.effects.iter().all(|a|a.shape!=target));q=before;assert!(q.slides[copy].animations.effects.iter().any(|a|a.shape==target));assert_eq!(Presentation::open(&q.save().unwrap()).unwrap().slides[copy].animations.effects,q.slides[copy].animations.effects);
}

#[test]
fn unsupported_timing_features_are_readonly_and_itemized() {
    for replacement in [
        ("presetClass=\"entr\"","presetClass=\"emph\"","Unsupported preset class"),("presetID=\"10\"","presetID=\"999\"","Unsupported preset"),("filter=\"fade\"","filter=\"dissolve\"","Unsupported animation filter"),("dur=\"600\"","dur=\"600\" repeatCount=\"2\"","Repeat, reverse or easing"),("<p:spTgt spid=\"2\"/>","<p:spTgt spid=\"2\"><p:txEl><p:charRg st=\"0\" end=\"1\"/></p:txEl></p:spTgt>","Text-by-letter or paragraph animation"),("<p:cond delay=\"100\"/>","<p:cond evt=\"onClick\" delay=\"100\"><p:tgtEl><p:spTgt spid=\"3\"/></p:tgtEl></p:cond>","Shape triggers"),("filter=\"fade\"","filter=\"fade\" custom=\"unknown\"","Unsupported timing attribute"),
        ("<p:from><p:strVal val=\"-1\"/></p:from>","<p:from><p:strVal val=\"0.25\"/></p:from>","Unrepresentable Fly endpoints or axis"),("<p:attrName>ppt_x</p:attrName>","<p:attrName>ppt_y</p:attrName>","Unrepresentable Fly endpoints or axis"),("filter=\"wipe(right)\"","filter=\"wipe(left)\"","Wipe filter direction mismatch"),("<p:strVal val=\"visible\"/></p:to>","<p:strVal val=\"hidden\"/></p:to>","Visibility behavior mismatch"),("<p:cTn id=\"11\" dur=\"600\" fill=\"hold\"/>","<p:cTn id=\"11\" dur=\"600\" fill=\"hold\"><p:stCondLst><p:cond delay=\"5\"/></p:stCondLst></p:cTn>","Delayed child behavior"),("<p:cond delay=\"100\"/>","<p:cond delay=\"broken\"/>","Malformed timing value"),("<p:cTn id=\"10\" presetID=\"10\"","<p:cTn id=\"10\" dur=\"broken\" presetID=\"10\"","Malformed timing value: cTn@dur"),("<p:cond delay=\"300\"/>","<p:cond delay=\"300\"><p:tn val=\"999\"/></p:cond>","Nonadjacent timing dependency"),
    ] {
        let mut pkg=fixture();let part="ppt/slides/slide1.xml";let src=pkg.text(part).unwrap();assert!(src.contains(replacement.0),"{replacement:?}");pkg.put(part,src.replacen(replacement.0,replacement.1,1),None);let mut p=open(&pkg);let warnings=&p.slides[0].animations.warnings;assert!(!p.slides[0].animations.editable(),"{replacement:?} {warnings:?}");assert!(p.slides[0].animations.effects.is_empty());assert!(warnings.iter().any(|w|w.contains(replacement.2)),"{replacement:?} {warnings:?}");let no_op=Package::read(&p.save().unwrap()).unwrap();assert_eq!(timing_part(&pkg,part),timing_part(&no_op,part));p.slides[0].shapes[0].fill=Some(0x123456);p.slides[0].shapes[0].dirty=true;p.slides[0].dirty=true;let saved=Package::read(&p.save().unwrap()).unwrap();assert_eq!(timing_part(&pkg,part),timing_part(&saved,part));
    }
}

#[test]
fn empty_invalid_and_timeline_boundaries() {
    let mut set=Animations::default();let shapes=[Shape::new(2,"Target","rect",(0,0,10,10))];assert!(set.replace(vec![],&shapes).is_ok());assert_eq!(set.builds(),0);assert!(set.frame(2,0,0).visible);
    let mut a=Animation::new(999,Effect::Fade,false);assert!(set.replace(vec![a.clone()],&shapes).is_err());a.shape=2;a.duration_ms=60_001;assert!(set.replace(vec![a.clone()],&shapes).is_err());a.duration_ms=60_000;assert!(set.replace(vec![a.clone();513],&shapes).is_err());
    a.trigger=Trigger::WithPrevious;a.duration_ms=1000;set.replace(vec![a.clone()],&shapes).unwrap();assert_eq!(set.builds(),0);assert_eq!(set.frame(2,0,0).opacity,0.);assert_eq!(set.frame(2,0,500).opacity,0.5);assert_eq!(set.frame(2,0,1000).opacity,1.);
    a.exit=true;set.replace(vec![a],&shapes).unwrap();assert!(set.frame(2,0,0).visible);assert!(!set.frame(2,0,1000).visible);assert!(!set.final_visible(2));
}

#[test]
#[ignore]
fn write_native_animation_fixture() {
    let dir=std::path::PathBuf::from(std::env::var("PURE_OFFICE_ANIMATION_FIXTURE_DIR").expect("fixture directory"));assert!(dir.is_dir());let pkg=fixture();std::fs::write(dir.join("anim.pptx"),pkg.write()).unwrap();println!("WROTE {}",dir.join("anim.pptx").display());
}

#[test]
fn legacy_animation_warning_marker_is_exact_bounded_and_read_before_timing() {
    let unrelated=r#"<p:ext uri="urn:foreign"><x:payload xmlns:x="urn:foreign-payload"/></p:ext>"#;
    let xml=format!(r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree/></p:cSld><p:transition><p:fade/></p:transition><p:extLst>{unrelated}</p:extLst></p:sld>"#);
    let warnings=vec!["unsupported & <legacy> animation".into(),"unsupported & <legacy> animation".into()];
    let marked=animation::set_legacy_warnings(&xml,&warnings).unwrap();
    assert!(marked.contains("unsupported &amp; &lt;legacy&gt; animation"));assert_eq!(marked.matches("uri=\"urn:pureoffice:legacy-animation-warnings\"").count(),1);
    assert!(marked.contains(unrelated));assert!(marked.contains("<p:transition><p:fade/></p:transition>"));
    let marked=animation::set_legacy_warnings(&marked,&warnings).unwrap();assert_eq!(marked.matches("uri=\"urn:pureoffice:legacy-animation-warnings\"").count(),1);
    let marked=marked.replace("</p:extLst>",&format!("{}</p:extLst>",r#"<p:ext uri="urn:foreign-after"><x:payload xmlns:x="urn:foreign-payload"/></p:ext>"#));
    let marked=animation::set_legacy_warnings(&marked,&warnings).unwrap();assert!(marked.contains("urn:foreign-after"));
    let root=xml::parse(&marked).unwrap();let restored=animation::read(&root,&[]);
    assert_eq!(restored.warnings,["unsupported & <legacy> animation"]);assert!(restored.effects.is_empty());assert!(!restored.editable());
    let renamed=r#"<m:sld xmlns:m="http://schemas.openxmlformats.org/presentationml/2006/main"><m:cSld/><m:extLst><m:ext uri="urn:pureoffice:legacy-animation-warnings" marker="x"><z:legacyAnimationWarnings xmlns:z="urn:pureoffice:legacy-animation-warnings" version="1"><z:warning xml:space="preserve">renamed prefix</z:warning></z:legacyAnimationWarnings></m:ext></m:extLst></m:sld>"#;
    assert_eq!(animation::read(&xml::parse(renamed).unwrap(),&[]).warnings,["renamed prefix"]);
    let default_ns=r#"<sld xmlns="http://schemas.openxmlformats.org/presentationml/2006/main"><cSld/><extLst><ext uri="urn:pureoffice:legacy-animation-warnings"><legacyAnimationWarnings xmlns="urn:pureoffice:legacy-animation-warnings"><warning>default namespace</warning></legacyAnimationWarnings></ext></extLst></sld>"#;
    assert_eq!(animation::read(&xml::parse(default_ns).unwrap(),&[]).warnings,["default namespace"]);
    let unrelated_names=r#"<x:sld xmlns:x="urn:unrelated"><x:extLst><x:ext uri="urn:pureoffice:legacy-animation-warnings"><x:legacyAnimationWarnings><x:warning>ignore</x:warning></x:legacyAnimationWarnings></x:ext></x:extLst></x:sld>"#;
    assert!(animation::read(&xml::parse(unrelated_names).unwrap(),&[]).editable());
    let malformed=r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:extLst><p:ext uri="urn:pureoffice:legacy-animation-warnings"><x:legacyAnimationWarnings xmlns:x="urn:wrong"><x:warning>ignore</x:warning></x:legacyAnimationWarnings></p:ext></p:extLst></p:sld>"#;
    let malformed=animation::read(&xml::parse(malformed).unwrap(),&[]);assert!(!malformed.editable());assert!(malformed.warnings[0].contains("Malformed"));
    let multiple=r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:extLst><p:ext uri="urn:pureoffice:legacy-animation-warnings"><a:legacyAnimationWarnings xmlns:a="urn:pureoffice:legacy-animation-warnings"><a:warning>first</a:warning></a:legacyAnimationWarnings></p:ext><p:ext uri="urn:pureoffice:legacy-animation-warnings"><b:legacyAnimationWarnings xmlns:b="urn:pureoffice:legacy-animation-warnings"><b:warning>second</b:warning></b:legacyAnimationWarnings></p:ext></p:extLst></p:sld>"#;
    assert_eq!(animation::read(&xml::parse(multiple).unwrap(),&[]).warnings,["first","second"]);
    let wrong_namespace=r#"<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld/><p:extLst><p:ext uri="urn:pureoffice:legacy-animation-warnings"><x:legacyAnimationWarnings xmlns:x="urn:not-pureoffice"><x:warning>ignore</x:warning></x:legacyAnimationWarnings></p:ext></p:extLst></p:sld>"#;
    let readonly=animation::read(&xml::parse(wrong_namespace).unwrap(),&[]);assert!(!readonly.editable());assert!(readonly.warnings[0].contains("Malformed"));
    let with_timing=marked.replace("</p:sld>","<p:timing><p:tnLst/></p:timing></p:sld>");
    let readonly=animation::read(&xml::parse(&with_timing).unwrap(),&[]);
    assert!(readonly.effects.is_empty());assert_eq!(readonly.warnings,restored.warnings);
    let many=(0..40).map(|i|format!("warning {i} {}","x".repeat(600))).collect::<Vec<_>>();
    let bounded=animation::read(&xml::parse(&animation::set_legacy_warnings(&xml,&many).unwrap()).unwrap(),&[]);
    assert_eq!(bounded.warnings.len(),32);assert!(bounded.warnings.iter().all(|w|w.chars().count()<=512));
}

#[test]
fn legacy_animation_warning_marker_survives_save_duplicate_and_reopen() {
    let mut p=Presentation::new();p.add_slide(None,None);p.add_slide(None,None);let warning="legacy & <animation> remains static".to_string();
    let foreign=r#"<p:ext uri="urn:foreign"><x:payload xmlns:x="urn:foreign-payload"/></p:ext>"#;
    p.slides[0].src=p.slides[0].src.replace("</p:sld>",&format!("<p:extLst>{foreign}</p:extLst></p:sld>"));
    p.slides[0].src=animation::set_legacy_warnings(&p.slides[0].src,std::slice::from_ref(&warning)).unwrap();
    p.slides[0].animations=Animations {effects:Vec::new(),warnings:vec![warning.clone()],dirty:false};p.slides[0].shapes.push(Shape::new(20,"Edited static shape","rect",(0,0,100,100)));p.slides[0].dirty=true;
    p.duplicate_slide(0);p.move_slide(0,3);p.delete_slide(1);
    let bytes=p.clone().save().unwrap();let q=Presentation::open(&bytes).unwrap();
    assert_eq!(q.slides.len(),3);assert!(!q.slides[0].animations.editable());assert!(q.slides[1].animations.editable());assert!(!q.slides[2].animations.editable());
    assert_eq!(q.slides[0].animations.warnings.as_slice(),std::slice::from_ref(&warning));assert_eq!(q.slides[2].animations.warnings.as_slice(),std::slice::from_ref(&warning));
    let saved=Package::read(&bytes).unwrap();
    for slide in [&q.slides[0],&q.slides[2]] {let part=saved.text(&slide.part).unwrap();assert!(part.contains("urn:foreign"));assert!(part.contains("urn:pureoffice:legacy-animation-warnings"));}
}
