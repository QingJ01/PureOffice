//! The blank 16:9 deck 新建演示 starts from: one master, a 标题幻灯片 and a
//! 标题和内容 layout, a theme, and one title slide. Written as a complete
//! package so PowerPoint, WPS and Keynote open it without repair.

use pureoffice_opc::{Package, REL, REL_CORE_PROPS, REL_EXT_PROPS, REL_OFFICE_DOCUMENT, Rel};

const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const PML: &str = "application/vnd.openxmlformats-officedocument.presentationml";
const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

fn ns() -> String {
    format!(r#"xmlns:a="{A}" xmlns:r="{R}" xmlns:p="{P}""#)
}

fn ph_sp(id: u32, name: &str, ph: &str, (x, y, w, h): (i64, i64, i64, i64), body: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph{ph}/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody>{body}</p:txBody></p:sp>"#
    )
}

fn tree(shapes: &str) -> String {
    format!(r#"<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>{shapes}</p:spTree>"#)
}

fn lvl(n: u8, size: u32, bullet: bool) -> String {
    let mar = 228600 * n as u32 + if bullet { 228600 } else { 0 };
    let bu = if bullet { r#"<a:buFont typeface="Arial"/><a:buChar char="•"/>"# } else { "<a:buNone/>" };
    format!(r#"<a:lvl{}pPr marL="{mar}" indent="{}" algn="l" defTabSz="914400"><a:lnSpc><a:spcPct val="90000"/></a:lnSpc><a:spcBef><a:spcPts val="1000"/></a:spcBef>{bu}<a:defRPr sz="{size}" kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/><a:cs typeface="+mn-cs"/></a:defRPr></a:lvl{}pPr>"#, n + 1, if bullet { -228600 } else { 0 }, n + 1)
}

fn master() -> String {
    let body: String = [(0, 2800), (1, 2400), (2, 2000), (3, 1800), (4, 1800), (5, 1800), (6, 1800), (7, 1800), (8, 1800)].iter().map(|&(n, s)| lvl(n, s, true)).collect();
    let other: String = (0..9).map(|n| lvl(n, 1800, false)).collect();
    format!(
        r#"{HEAD}<p:sldMaster {}><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg>{}</p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/><p:sldLayoutId id="2147483650" r:id="rId2"/><p:sldLayoutId id="2147483651" r:id="rId4"/><p:sldLayoutId id="2147483652" r:id="rId5"/><p:sldLayoutId id="2147483653" r:id="rId6"/><p:sldLayoutId id="2147483654" r:id="rId7"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr algn="l" defTabSz="914400"><a:lnSpc><a:spcPct val="90000"/></a:lnSpc><a:spcBef><a:spcPct val="0"/></a:spcBef><a:buNone/><a:defRPr sz="4400" kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mj-lt"/><a:ea typeface="+mj-ea"/><a:cs typeface="+mj-cs"/></a:defRPr></a:lvl1pPr></p:titleStyle><p:bodyStyle>{body}</p:bodyStyle><p:otherStyle>{other}</p:otherStyle></p:txStyles></p:sldMaster>"#,
        ns(),
        tree(&format!(
            "{}{}",
            ph_sp(2, "Title Placeholder 1", r#" type="title""#, (838200, 365125, 10515600, 1325563), r#"<a:bodyPr anchor="ctr"><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:r><a:rPr lang="zh-CN"/><a:t>单击此处编辑母版标题样式</a:t></a:r></a:p>"#),
            ph_sp(3, "Text Placeholder 2", r#" type="body" idx="1""#, (838200, 1825625, 10515600, 4351338), r#"<a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr lvl="0"/><a:r><a:rPr lang="zh-CN"/><a:t>编辑母版文本样式</a:t></a:r></a:p>"#)
        ))
    )
}

fn layout(name: &str, ty: &str, shapes: &str) -> String {
    format!(r#"{HEAD}<p:sldLayout {} type="{ty}" preserve="1"><p:cSld name="{name}">{}</p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#, ns(), tree(shapes))
}

fn theme() -> String {
    let clr = |n: &str, v: &str| format!(r#"<a:{n}><a:srgbClr val="{v}"/></a:{n}>"#);
    let fills = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    format!(
        r#"{HEAD}<a:theme xmlns:a="{A}" name="PureOffice"><a:themeElements><a:clrScheme name="PureOffice"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>{}{}{}{}{}{}{}{}{}{}</a:clrScheme><a:fontScheme name="PureOffice"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface="等线 Light"/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface="等线"/><a:cs typeface=""/></a:minorFont></a:fontScheme><a:fmtScheme name="PureOffice"><a:fillStyleLst>{fills}{fills}{fills}</a:fillStyleLst><a:lnStyleLst><a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="12700"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln><a:ln w="19050"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln></a:lnStyleLst><a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst><a:bgFillStyleLst>{fills}{fills}{fills}</a:bgFillStyleLst></a:fmtScheme></a:themeElements><a:objectDefaults/><a:extraClrSchemeLst/></a:theme>"#,
        clr("dk2", "1F2A44"),
        clr("lt2", "E8E8E8"),
        clr("accent1", "2B6CD8"),
        clr("accent2", "D2552A"),
        clr("accent3", "8A8A8A"),
        clr("accent4", "E0A526"),
        clr("accent5", "3F8FD2"),
        clr("accent6", "1E8A4C"),
        clr("hlink", "2B6CD8"),
        clr("folHlink", "7B4FB0"),
    )
}

pub fn blank() -> Vec<u8> {
    let mut p = Package::new();
    let rel = |id: &str, kind: &str, target: &str| Rel { id: id.into(), kind: kind.into(), target: target.into(), external: false };
    p.put(
        "ppt/presentation.xml",
        format!(r#"{HEAD}<p:presentation {} saveSubsetFonts="1"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/><p:defaultTextStyle><a:defPPr><a:defRPr lang="zh-CN"/></a:defPPr></p:defaultTextStyle></p:presentation>"#, ns()),
        Some(&format!("{PML}.presentation.main+xml")),
    );
    p.set_rels("ppt/presentation.xml", &[
        rel("rId1", &format!("{REL}/slideMaster"), "ppt/slideMasters/slideMaster1.xml"),
        rel("rId2", &format!("{REL}/slide"), "ppt/slides/slide1.xml"),
        rel("rId3", &format!("{REL}/theme"), "ppt/theme/theme1.xml"),
        rel("rId4", &format!("{REL}/presProps"), "ppt/presProps.xml"),
        rel("rId5", &format!("{REL}/viewProps"), "ppt/viewProps.xml"),
        rel("rId6", &format!("{REL}/tableStyles"), "ppt/tableStyles.xml"),
    ]);
    p.put("ppt/slideMasters/slideMaster1.xml", master(), Some(&format!("{PML}.slideMaster+xml")));
    p.set_rels("ppt/slideMasters/slideMaster1.xml", &[
        rel("rId1", &format!("{REL}/slideLayout"), "ppt/slideLayouts/slideLayout1.xml"),
        rel("rId2", &format!("{REL}/slideLayout"), "ppt/slideLayouts/slideLayout2.xml"),
        rel("rId3", &format!("{REL}/theme"), "ppt/theme/theme1.xml"),
        rel("rId4", &format!("{REL}/slideLayout"), "ppt/slideLayouts/slideLayout3.xml"),
        rel("rId5", &format!("{REL}/slideLayout"), "ppt/slideLayouts/slideLayout4.xml"),
        rel("rId6", &format!("{REL}/slideLayout"), "ppt/slideLayouts/slideLayout5.xml"),
        rel("rId7", &format!("{REL}/slideLayout"), "ppt/slideLayouts/slideLayout6.xml"),
    ]);
    let title_body = r#"<a:bodyPr anchor="b"><a:normAutofit/></a:bodyPr><a:lstStyle><a:lvl1pPr algn="ctr"><a:defRPr sz="6000"/></a:lvl1pPr></a:lstStyle><a:p><a:r><a:rPr lang="zh-CN"/><a:t>单击此处编辑母版标题样式</a:t></a:r></a:p>"#;
    let sub_body = r#"<a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle><a:lvl1pPr marL="0" indent="0" algn="ctr"><a:buNone/><a:defRPr sz="2400"/></a:lvl1pPr></a:lstStyle><a:p><a:r><a:rPr lang="zh-CN"/><a:t>单击此处编辑母版副标题样式</a:t></a:r></a:p>"#;
    p.put(
        "ppt/slideLayouts/slideLayout1.xml",
        layout("标题幻灯片", "title", &format!("{}{}", ph_sp(2, "Title 1", r#" type="ctrTitle""#, (1524000, 1122363, 9144000, 2387600), title_body), ph_sp(3, "Subtitle 2", r#" type="subTitle" idx="1""#, (1524000, 3602038, 9144000, 1655762), sub_body))),
        Some(&format!("{PML}.slideLayout+xml")),
    );
    p.put(
        "ppt/slideLayouts/slideLayout2.xml",
        layout("标题和内容", "obj", &format!("{}{}", ph_sp(2, "Title 1", r#" type="title""#, (838200, 365125, 10515600, 1325563), "<a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"zh-CN\"/></a:p>"), ph_sp(3, "Content Placeholder 2", r#" idx="1""#, (838200, 1825625, 10515600, 4351338), "<a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"zh-CN\"/></a:p>"))),
        Some(&format!("{PML}.slideLayout+xml")),
    );
    let empty = "<a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"zh-CN\"/></a:p>";
    let title = ph_sp(2, "Title 1", r#" type="title""#, (838200, 365125, 10515600, 1325563), empty);
    let sec_title = r#"<a:bodyPr anchor="b"><a:normAutofit/></a:bodyPr><a:lstStyle><a:lvl1pPr><a:defRPr sz="6000"/></a:lvl1pPr></a:lstStyle><a:p><a:endParaRPr lang="zh-CN"/></a:p>"#;
    let sec_text = r#"<a:bodyPr/><a:lstStyle><a:lvl1pPr marL="0" indent="0"><a:buNone/><a:defRPr sz="2400"/></a:lvl1pPr></a:lstStyle><a:p><a:endParaRPr lang="zh-CN"/></a:p>"#;
    let extra = [
        ("节标题", "secHead", format!("{}{}", ph_sp(2, "Title 1", r#" type="title""#, (831850, 1709738, 10515600, 2852737), sec_title), ph_sp(3, "Text Placeholder 2", r#" type="body" idx="1""#, (831850, 4589463, 10515600, 1500187), sec_text))),
        ("两栏内容", "twoObj", format!("{title}{}{}", ph_sp(3, "Content Placeholder 2", r#" sz="half" idx="1""#, (838200, 1825625, 5181600, 4351338), empty), ph_sp(4, "Content Placeholder 3", r#" sz="half" idx="2""#, (6172200, 1825625, 5181600, 4351338), empty))),
        ("仅标题", "titleOnly", title.clone()),
        ("空白", "blank", String::new()),
    ];
    for (i, (name, ty, shapes)) in extra.iter().enumerate() {
        p.put(&format!("ppt/slideLayouts/slideLayout{}.xml", i + 3), layout(name, ty, shapes), Some(&format!("{PML}.slideLayout+xml")));
    }
    for i in 1..=6 {
        p.set_rels(&format!("ppt/slideLayouts/slideLayout{i}.xml"), &[rel("rId1", &format!("{REL}/slideMaster"), "ppt/slideMasters/slideMaster1.xml")]);
    }
    p.put("ppt/theme/theme1.xml", theme(), Some("application/vnd.openxmlformats-officedocument.theme+xml"));
    p.put("ppt/presProps.xml", format!(r#"{HEAD}<p:presentationPr {}/>"#, ns()), Some(&format!("{PML}.presProps+xml")));
    p.put("ppt/viewProps.xml", format!(r#"{HEAD}<p:viewPr {}><p:normalViewPr><p:restoredLeft sz="15620"/><p:restoredTop sz="94660"/></p:normalViewPr><p:gridSpacing cx="72008" cy="72008"/></p:viewPr>"#, ns()), Some(&format!("{PML}.viewProps+xml")));
    p.put("ppt/tableStyles.xml", format!(r#"{HEAD}<a:tblStyleLst xmlns:a="{A}" def="{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}"/>"#), Some(&format!("{PML}.tableStyles+xml")));
    p.put(
        "ppt/slides/slide1.xml",
        format!(
            r#"{HEAD}<p:sld {}><p:cSld>{}</p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#,
            ns(),
            tree(r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title 1"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="ctrTitle"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="zh-CN"/></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id="3" name="Subtitle 2"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="subTitle" idx="1"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="zh-CN"/></a:p></p:txBody></p:sp>"#)
        ),
        Some(&format!("{PML}.slide+xml")),
    );
    p.set_rels("ppt/slides/slide1.xml", &[rel("rId1", &format!("{REL}/slideLayout"), "ppt/slideLayouts/slideLayout1.xml")]);
    p.put("docProps/core.xml", format!(r#"{HEAD}<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title></dc:title><dc:creator>PureOffice</dc:creator></cp:coreProperties>"#), Some("application/vnd.openxmlformats-package.core-properties+xml"));
    p.put("docProps/app.xml", format!(r#"{HEAD}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>PureOffice</Application><Slides>1</Slides></Properties>"#), Some("application/vnd.openxmlformats-officedocument.extended-properties+xml"));
    p.set_rels("", &[rel("rId1", REL_OFFICE_DOCUMENT, "ppt/presentation.xml"), rel("rId2", REL_CORE_PROPS, "docProps/core.xml"), rel("rId3", REL_EXT_PROPS, "docProps/app.xml")]);
    p.write()
}
