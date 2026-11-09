use super::*;

fn text(t: &str, size: f32) -> TextBody {
    TextBody { paras: vec![Para { runs: vec![Run { text: t.into(), size: Some(size), bold: true, ..Default::default() }], ..Default::default() }], scale: 1., ..Default::default() }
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
    assert_eq!(Presentation::open(&p.save()).unwrap().slides.len(), 3);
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
    let bytes = p.save();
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
    let q = Presentation::open(&p.save()).unwrap();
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
    let q = Presentation::open(&p.save()).unwrap();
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
    let q = Presentation::open(&p.save()).unwrap();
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
    let bytes = p.save();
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
    let r = Presentation::open(&q.save()).unwrap();
    assert_eq!(r.slides[0].notes, "改过的备注");
    assert_eq!(r.slides[d].notes, "改过的备注");
    let masters = r.pkg.parts.iter().filter(|(n, _)| n.starts_with("ppt/notesMasters/") && n.ends_with(".xml")).count();
    assert_eq!(masters, 1);
    let pages: Vec<_> = r.pkg.parts.iter().filter(|(n, _)| n.starts_with("ppt/notesSlides/") && n.ends_with(".xml")).collect();
    assert_eq!(pages.len(), 2, "the duplicate has its own notes page");
    // Deleting a slide removes its notes page as well.
    let mut r = r;
    r.delete_slide(0);
    let t = Presentation::open(&r.save()).unwrap();
    assert_eq!(t.pkg.parts.iter().filter(|(n, _)| n.starts_with("ppt/notesSlides/") && n.ends_with(".xml")).count(), 1);
}
