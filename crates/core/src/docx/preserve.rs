use super::{Document,Options,ExportDocx,export_inner};
use pureoffice_opc::{FileKind,Package,Rel,next_rel_id};
use std::collections::HashMap;

pub fn has_macros(source: &Package) -> bool {
    source.parts.iter().any(|(p,_)|source.content_types.of(p).is_some_and(|ct|ct.contains("vbaProject")))
        || source.main_part().is_some_and(|main|source.rels(&main).iter().any(|r|r.short_kind()=="vbaProject"))
}

/// Keep the document's own style definitions and append only generated
/// styles it does not have. Replacing them with the stock sheet changes
/// inherited spacing on reopen (notably built-in headings).
fn merge_styles(original: &[u8], fresh: &[u8]) -> Option<Vec<u8>> {
    let original = String::from_utf8(original.to_vec()).ok()?;
    let fresh = String::from_utf8(fresh.to_vec()).ok()?;
    if !original.contains("xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"") { return None; }
    let original_root = pureoffice_opc::xml::parse(&original)?;
    let fresh_root = pureoffice_opc::xml::parse(&fresh)?;
    if original_root.name != "styles" || fresh_root.name != "styles" { return None; }
    let existing: Vec<(String, String)> = original_root.children.iter().filter(|n| n.name == "style")
        .filter_map(|s| Some((s.attr("type").unwrap_or("paragraph").to_string(), s.attr("styleId")?.to_string()))).collect();
    let mut insert = String::new();
    for style in fresh_root.children.iter().filter(|n| n.name == "style") {
        let Some(id) = style.attr("styleId") else { continue };
        let key = (style.attr("type").unwrap_or("paragraph").to_string(), id.to_string());
        if !existing.contains(&key) {
            insert.push('\n');
            insert.push_str(&fresh[style.span.0..style.span.1]);
        }
    }
    if insert.is_empty() { return Some(original.into_bytes()); }
    let close = original[..original_root.span.1].rfind("</")?;
    let mut merged = original;
    merged.insert_str(close, &insert);
    Some(merged.into_bytes())
}

/// Regenerate editable content without discarding the original package or VBA.
pub fn export_preserving(doc: &Document, opts: &Options, source: Option<&Package>, kind: FileKind) -> Result<ExportDocx,String> {
    crate::column_revision::validate(doc).map_err(str::to_string)?;
    let ct=match kind {
        FileKind::Docx=>"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
        FileKind::Docm=>"application/vnd.ms-word.document.macroEnabled.main+xml",
        FileKind::Dotx=>"application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml",
        FileKind::Dotm=>"application/vnd.ms-word.template.macroEnabledTemplate.main+xml",
        _=>return Err("Unsupported Word output format".into()),
    };
    if source.is_some_and(has_macros) && !kind.macros() {
        return Err("此文档含宏；请保存为 .docm 或 .dotm，避免丢失宏。This document contains VBA; save as .docm or .dotm.".into());
    }
    let mut exported=export_inner(doc,opts,source);
    let fresh=Package::read(&exported.bytes).map_err(|e|e.to_string())?;
    let main=fresh.main_part().ok_or("Generated Word package has no main part")?;
    let Some(original)=source else {
        let mut out=fresh; out.content_types.overrides.insert(main,ct.into()); exported.bytes=out.write(); return Ok(exported);
    };
    let old_main=original.main_part().ok_or("Source Word package has no main part")?;
    let mut out=original.clone(); let mut names=HashMap::new();
    for (part,bytes) in &fresh.parts {
        if part.ends_with(".rels") { continue; }
        let merged_styles = (part == "word/styles.xml").then(|| original.get(part).and_then(|old| merge_styles(old, bytes))).flatten();
        let bytes = merged_styles.clone().unwrap_or_else(|| bytes.clone());
        let target=if part==&main { old_main.clone() }
        else if merged_styles.is_some() || original.get(part).is_none_or(|old|old==bytes.as_slice()) { part.clone() }
        else { (1..).map(|n|format!("pureoffice{n}/{part}")).find(|p|out.get(p).is_none_or(|old|old==bytes.as_slice())).ok_or("No free package part")? };
        out.put(&target,bytes,fresh.content_types.of(part)); names.insert(part.clone(),target);
    }
    // Original raw fragments still use their original relationship IDs. The
    // writer allocated new IDs, so both sets remain unambiguous.
    let owned=["styles","settings","numbering","fontTable","theme","comments","footnotes","endnotes"];
    let mut rels:Vec<Rel>=original.rels(&old_main).into_iter().filter(|r|!owned.contains(&r.short_kind())).collect();
    rels.extend(fresh.rels(&main).into_iter().map(|mut r| { if !r.external { r.target=names.get(&r.target).cloned().unwrap_or(r.target); } r }));
    out.set_rels(&old_main,&rels);
    let mut roots:Vec<Rel>=original.rels("").into_iter().filter(|r|!matches!(r.short_kind(),"officeDocument"|"core-properties"|"extended-properties")).collect();
    for mut r in fresh.rels("") {
        r.id=next_rel_id(&roots); if !r.external { r.target=names.get(&r.target).cloned().unwrap_or(r.target); } roots.push(r);
    }
    out.set_rels("",&roots);
    for (part,_) in &fresh.parts {
        if part==&main || part.ends_with(".rels") { continue; }
        let rels:Vec<_>=fresh.rels(part).into_iter().map(|mut r| { if !r.external { r.target=names.get(&r.target).cloned().unwrap_or(r.target); } r }).collect();
        if !rels.is_empty() { out.set_rels(&names[part],&rels); }
    }
    if let (Some(old),Some(mut xml))=(original.text(&old_main).and_then(|s|pureoffice_opc::xml::parse(&s)),out.text(&old_main))
        && let Some(root)=pureoffice_opc::xml::parse(&xml)
        && let Some(end)=xml[root.span.0..].find('>').map(|i|root.span.0+i)
    {
        let mut attrs=String::new();
        for (name,value) in old.attrs {
            if name.starts_with("xmlns:") && !root.attrs.iter().any(|(n,_)|n==&name) { attrs.push_str(&format!(" {name}=\"{}\"",pureoffice_opc::esc(&value))); }
        }
        xml.insert_str(end,&attrs); out.put(&old_main,xml,None);
    }
    out.content_types.overrides.insert(old_main,ct.into());
    if original.parts.iter().any(|(p,_)|p.starts_with("_xmlsignatures/")) { exported.warnings.push("文档内容已修改，原文档数字签名需重新验证或签署 / document signature requires re-signing".into()); }
    exported.bytes=out.write(); Ok(exported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Block;

    fn section_source(with_rich_header: bool) -> Package {
        let mut source=Package::read(&super::super::export(&Document::default(),&Options::default()).bytes).unwrap();
        let refs=if with_rich_header { r#"<w:headerReference w:type="default" r:id="rich"/><w:headerReference w:type="first" r:id="rich"/><w:footerReference w:type="default" r:id="footer"/>"# } else { "" };
        let xml=format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body><w:p><w:pPr><w:sectPr>{refs}<w:titlePg/></w:sectPr></w:pPr><w:r><w:t>Opening</w:t></w:r></w:p><w:p><w:pPr><w:sectPr><w:titlePg/></w:sectPr></w:pPr><w:r><w:t>Inherited</w:t></w:r></w:p><w:p><w:r><w:t>Final</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#);
        source.put("word/document.xml",xml,None);
        source.put("word/rich.xml",r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:v="urn:schemas-microsoft-com:vml"><w:p><w:r><w:rPr><w:b/><w:color w:val="FF0000"/></w:rPr><w:t>RICH HEADER</w:t></w:r><w:r><w:pict><v:shape id="headerPicture" style="width:1pt;height:1pt"><v:imagedata r:id="image"/></v:shape></w:pict></w:r></w:p></w:hdr>"#,Some("application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"));
        source.put("word/rich-footer.xml",r#"<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:rPr><w:i/></w:rPr><w:t>RICH FOOTER</w:t></w:r></w:p></w:ftr>"#,Some("application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"));
        let (_,image)=super::super::decode_inline_image("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==").unwrap();
        source.put("word/media/header.png",image,Some("image/png"));
        source.set_rels("word/rich.xml",&[Rel { id:"image".into(),kind:format!("{}/image",pureoffice_opc::REL),target:"word/media/header.png".into(),external:false }]);
        if with_rich_header {
            let mut rels=source.rels("word/document.xml");
            for (id,kind,target) in [("rich","header","word/rich.xml"),("footer","footer","word/rich-footer.xml")] {
                rels.push(Rel { id:id.into(),kind:format!("{}/{kind}",pureoffice_opc::REL),target:target.into(),external:false });
            }
            source.set_rels("word/document.xml",&rels);
        }
        source
    }

    fn first_slots_source(slots: &[Option<char>]) -> Package {
        let mut source=Package::read(&super::super::export(&Document::default(),&Options::default()).bytes).unwrap();
        let mut rels=source.rels("word/document.xml");
        let mut xml=String::from(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>"#);
        let mut created=std::collections::HashSet::new();
        for (index,slot) in slots.iter().enumerate() {
            let refs=if let Some(name)=slot {
                let header_id=format!("firstHeader{name}");
                let footer_id=format!("firstFooter{name}");
                if created.insert(*name) {
                    for (kind,id,part,tag,text) in [
                        ("header",header_id.as_str(),format!("word/first-header-{name}.xml"),"hdr",format!("{name} FIRST HEADER")),
                        ("footer",footer_id.as_str(),format!("word/first-footer-{name}.xml"),"ftr",format!("{name} FIRST FOOTER")),
                    ] {
                        source.put(&part,format!(r#"<w:{tag} xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:{tag}>"#),Some(if kind=="header" { "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml" } else { "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml" }));
                        rels.push(Rel { id:id.into(),kind:format!("{}/{kind}",pureoffice_opc::REL),target:part,external:false });
                    }
                }
                format!(r#"<w:headerReference w:type="first" r:id="{header_id}"/><w:footerReference w:type="first" r:id="{footer_id}"/>"#)
            } else { String::new() };
            xml.push_str(&format!(r#"<w:p><w:pPr><w:sectPr>{refs}<w:titlePg/></w:sectPr></w:pPr><w:r><w:t>Section {index}</w:t></w:r></w:p>"#));
        }
        xml.push_str("<w:sectPr/></w:body></w:document>");
        source.put("word/document.xml",xml,None);
        source.set_rels("word/document.xml",&rels);
        source
    }

    fn legacy_writer_snapshot(doc:&Document,page:&crate::page::PageSetup,source:&Package)->Vec<u8> {
        let bytes=crate::recovery::writer_snapshot(doc,page,Some(source)).unwrap();
        let mut pkg=Package::read(&bytes).unwrap();
        let mut meta:serde_json::Value=serde_json::from_slice(pkg.get("writer-recovery.json").unwrap()).unwrap();
        meta["version"]=serde_json::json!(1);
        pkg.put("writer-recovery.json",serde_json::to_vec(&meta).unwrap(),Some("application/json"));
        pkg.write()
    }

    #[test]
    fn untouched_sections_preserve_inherited_rich_and_first_headers() {
        let source=section_source(true);
        let mut imported=super::super::import(&source.write(),&Default::default()).unwrap();
        let inherited=imported.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None }).nth(1).unwrap();
        assert_eq!(inherited.header.text,"RICH HEADER");
        assert_eq!(inherited.footer.text,"RICH FOOTER");
        imported.doc.blocks[0]=Block::text("Edited body");
        let saved=export_preserving(&imported.doc,&Options { page:Some(&imported.page),..Default::default() },Some(&source),FileKind::Docx).unwrap();
        let package=Package::read(&saved.bytes).unwrap();
        let xml=package.text("word/document.xml").unwrap();
        let dom=pureoffice_opc::xml::parse(&xml).unwrap();
        let sections:Vec<_>=dom.child("body").unwrap().children.iter().filter_map(|n|n.find("sectPr")).collect();
        assert_eq!(sections.len(),3);
        assert!(!sections[1].children.iter().any(|c|matches!(c.name.as_str(),"headerReference"|"footerReference")),"untouched section must inherit: {}",&xml[sections[1].span.0..sections[1].span.1]);
        for path in ["word/rich.xml","word/rich-footer.xml","word/media/header.png","word/_rels/rich.xml.rels"] { assert_eq!(package.get(path),source.get(path),"{path}"); }
        for (kind,id) in [("headerReference","rich"),("footerReference","footer")] {
            assert!(sections[0].children.iter().any(|c|c.name==kind&&c.attr("id")==Some(id)));
        }
        assert!(sections[0].children.iter().any(|c|c.attr("type")==Some("first")&&c.attr("id")==Some("rich")));
        let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
        let inherited=reopened.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None }).nth(1).unwrap();
        assert_eq!(inherited.header.text,"RICH HEADER");
        assert_eq!(inherited.footer.text,"RICH FOOTER");
    }

    #[test]
    fn absent_first_stories_break_predecessor_inheritance_in_both_export_modes() {
        let mut source=section_source(true);
        let xml=source.text("word/document.xml").unwrap().replace(
            "<w:headerReference w:type=\"first\" r:id=\"rich\"/>",
            "<w:headerReference w:type=\"first\" r:id=\"rich\"/><w:footerReference w:type=\"first\" r:id=\"footer\"/>",
        );
        source.put("word/document.xml",xml,None);
        let mut imported=super::super::import(&source.write(),&Default::default()).unwrap();
        if let Some(setup)=imported.doc.blocks.iter_mut().filter_map(|block| match &mut block.kind {
            crate::model::BlockKind::Section { setup,.. } => Some(setup), _ => None,
        }).nth(1) { setup.header_first=None; setup.footer_first=None; }
        let sections:Vec<_>=imported.doc.blocks.iter().filter_map(|block| match &block.kind {
            crate::model::BlockKind::Section { setup,.. } => Some(setup), _ => None,
        }).collect();
        assert!(sections[0].header_first.as_ref().is_some_and(|story| story.text=="RICH HEADER"));
        assert!(sections[0].footer_first.as_ref().is_some_and(|story| story.text=="RICH FOOTER"));
        assert!(sections[1].title_page);
        assert!(sections[1].header_first.is_none());
        assert!(sections[1].footer_first.is_none());

        for preserving in [false,true] {
            let opts=Options { page:Some(&imported.page),..Default::default() };
            let saved=if preserving { export_preserving(&imported.doc,&opts,Some(&source),FileKind::Docx).unwrap() }
                else { super::super::export(&imported.doc,&opts) };
            let package=Package::read(&saved.bytes).unwrap();
            let refs=super::super::import::section_header_footer_refs(&package);
            for slot in [4,5] {
                let id=refs[1].1[slot].as_ref().expect("blank ref must break first-story inheritance");
                let part=&package.target("word/document.xml",id).unwrap().target;
                let xml=package.text(part).unwrap();
                assert!(!xml.contains("RICH"),"downstream first slot must be empty, not inherited: {xml}");
            }
            let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
            let downstream=reopened.doc.blocks.iter().filter_map(|block| match &block.kind {
                crate::model::BlockKind::Section { setup,.. } => Some(setup), _ => None,
            }).nth(1).unwrap();
            assert!(downstream.header_first.as_ref().is_some_and(crate::page::HeaderFooter::is_empty));
            assert!(downstream.footer_first.as_ref().is_some_and(crate::page::HeaderFooter::is_empty));
        }
    }

    #[test]
    fn opening_section_without_footer_references_stays_empty() {
        let source=section_source(false);
        let imported=super::super::import(&source.write(),&Default::default()).unwrap();
        let opening=imported.doc.blocks.iter().find_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None }).unwrap();
        assert!(!opening.footer.page_number,"an opening section with no footer must not acquire PAGE");
        assert!(opening.footer.text.is_empty());
        for source in [None,Some(&source)] {
            let saved=export_preserving(&imported.doc,&Options { page:Some(&imported.page),..Default::default() },source,FileKind::Docx).unwrap();
            let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
            for setup in reopened.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup.as_ref()),_=>None }).chain(std::iter::once(&reopened.page)) {
                assert!(setup.footer.text.is_empty());
                assert!(!setup.footer.page_number);
                assert!(!setup.footer_even.page_number);
            }
        }
    }

    #[test]
    fn inherited_slots_keep_original_parts_after_predecessor_edit() {
        for footer in [false,true] {
            let source=section_source(true);
            let imported=super::super::import(&source.write(),&Default::default()).unwrap();
            let mut core=crate::editor::core::Core::new(imported.doc);
            let sections:Vec<_>=core.doc.blocks.iter().filter(|b|matches!(b.kind,crate::model::BlockKind::Section { .. })).map(|b|b.id).collect();
            let mut setup=core.section_setup(sections[0]).unwrap();
            if footer { setup.footer.text="EDITED FOOTER".into(); } else { setup.header.text="EDITED HEADER".into(); }
            assert!(core.set_section_page(sections[0],setup));
            let expected=core.section_setup(sections[1]).unwrap();
            let saved=export_preserving(&core.doc,&Options { page:Some(&imported.page),..Default::default() },Some(&source),FileKind::Docx).unwrap();
            let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
            let actual=reopened.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None }).nth(1).unwrap();
            assert_eq!(actual.header,expected.header,"inherited header changed after upstream edit");
            assert_eq!(actual.footer,expected.footer,"inherited footer changed after upstream edit");
            let package=Package::read(&saved.bytes).unwrap();
            let xml=package.text("word/document.xml").unwrap();
            let dom=pureoffice_opc::xml::parse(&xml).unwrap();
            let sections:Vec<_>=dom.child("body").unwrap().children.iter().filter_map(|n|n.find("sectPr")).collect();
            let kind=if footer { "footerReference" } else { "headerReference" };
            assert!(sections[1].children.iter().any(|c|c.name==kind&&c.attr("type")==Some("default")&&c.attr("id")==Some(if footer { "footer" } else { "rich" })));
            assert!(sections[1].children.iter().any(|c|c.name=="headerReference"&&c.attr("type")==Some("first")&&c.attr("id")==Some("rich")));
            for path in ["word/rich.xml","word/rich-footer.xml","word/media/header.png","word/_rels/rich.xml.rels"] { assert_eq!(package.get(path),source.get(path),"{path}"); }
        }
    }

    #[test]
    fn inherited_default_slots_remain_visible_when_another_section_enables_even_odd() {
        for enable_first in [true,false] {
            let source=section_source(true);
            let mut imported=super::super::import(&source.write(),&Default::default()).unwrap();
            let mut core=crate::editor::core::Core::new(imported.doc);
            let first=core.doc.blocks.iter().find(|b|matches!(b.kind,crate::model::BlockKind::Section { .. })).unwrap().id;
            if enable_first {
                let mut setup=core.section_setup(first).unwrap();
                setup.even_odd=true;
                setup.header_even.text="NEW EVEN HEADER".into();
                setup.footer_even.text="NEW EVEN FOOTER".into();
                assert!(core.set_section_page(first,setup));
            } else {
                imported.page.even_odd=true;
            }
            let saved=export_preserving(&core.doc,&Options { page:Some(&imported.page),..Default::default() },Some(&source),FileKind::Docx).unwrap();
            let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
            let second=reopened.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None }).nth(1).unwrap();
            assert_eq!(second.effective_header_footer(2).header.text,"RICH HEADER");
            assert_eq!(second.effective_header_footer(2).footer.text,"RICH FOOTER");
            let package=Package::read(&saved.bytes).unwrap();
            let xml=package.text("word/document.xml").unwrap();
            let dom=pureoffice_opc::xml::parse(&xml).unwrap();
            let sections:Vec<_>=dom.child("body").unwrap().children.iter().filter_map(|n|n.find("sectPr")).collect();
            for (kind,id) in [("headerReference","rich"),("footerReference","footer")] {
                assert!(sections[1].children.iter().any(|c|c.name==kind&&c.attr("type")==Some("even")&&c.attr("id")==Some(id)));
            }
            for path in ["word/rich.xml","word/rich-footer.xml","word/media/header.png","word/_rels/rich.xml.rels"] { assert_eq!(package.get(path),source.get(path),"{path}"); }
        }
    }

    #[test]
    fn inherited_even_slots_keep_original_parts_after_predecessor_edit() {
        let mut source=section_source(true);
        let xml=source.text("word/document.xml").unwrap().replacen("<w:titlePg/>",r#"<w:headerReference w:type="even" r:id="rich"/><w:footerReference w:type="even" r:id="footer"/><w:titlePg/>"#,1);
        source.put("word/document.xml",xml,None);
        source.put("word/settings.xml",r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:evenAndOddHeaders/></w:settings>"#,None);
        let imported=super::super::import(&source.write(),&Default::default()).unwrap();
        let mut core=crate::editor::core::Core::new(imported.doc);
        let first=core.doc.blocks.iter().find(|b|matches!(b.kind,crate::model::BlockKind::Section { .. })).unwrap().id;
        let mut setup=core.section_setup(first).unwrap();
        assert!(setup.even_odd);
        setup.header_even.text="EDITED EVEN HEADER".into();
        setup.footer_even.text="EDITED EVEN FOOTER".into();
        assert!(core.set_section_page(first,setup));
        let saved=export_preserving(&core.doc,&Options { page:Some(&imported.page),..Default::default() },Some(&source),FileKind::Docx).unwrap();
        let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
        let second=reopened.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None }).nth(1).unwrap();
        assert_eq!(second.effective_header_footer(2).header.text,"RICH HEADER");
        assert_eq!(second.effective_header_footer(2).footer.text,"RICH FOOTER");
        let package=Package::read(&saved.bytes).unwrap();
        let refs=super::super::import::section_header_footer_refs(&package);
        assert_eq!(refs[1].1[2].as_deref(),Some("rich"));
        assert_eq!(refs[1].1[3].as_deref(),Some("footer"));
    }

    #[test]
    fn originally_empty_inherited_slots_do_not_acquire_edited_predecessor_content() {
        let source=section_source(false);
        let imported=super::super::import(&source.write(),&Default::default()).unwrap();
        let mut core=crate::editor::core::Core::new(imported.doc);
        let first=core.doc.blocks.iter().find(|b|matches!(b.kind,crate::model::BlockKind::Section { .. })).unwrap().id;
        let mut setup=core.section_setup(first).unwrap();
        setup.header.text="NEW HEADER".into();
        setup.footer.page_number=true;
        assert!(core.set_section_page(first,setup));
        let saved=export_preserving(&core.doc,&Options { page:Some(&imported.page),..Default::default() },Some(&source),FileKind::Docx).unwrap();
        let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
        let second=reopened.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None }).nth(1).unwrap();
        assert!(second.header.text.is_empty());
        assert!(second.footer.text.is_empty());
        assert!(!second.footer.page_number);
    }

    #[test]
    fn inherited_slots_resolve_after_multiple_predecessor_edits() {
        let mut source=section_source(true);
        let xml=source.text("word/document.xml").unwrap().replace("<w:sectPr/></w:body>",r#"<w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="other"/></w:sectPr></w:pPr><w:r><w:t>Other</w:t></w:r></w:p><w:p><w:pPr><w:sectPr><w:titlePg/></w:sectPr></w:pPr><w:r><w:t>Other inheritor</w:t></w:r></w:p><w:sectPr/></w:body>"#);
        source.put("word/document.xml",xml,None);
        source.put("word/other.xml",r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:r><w:t>OTHER HEADER</w:t></w:r></w:p></w:hdr>"#,Some("application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"));
        let mut rels=source.rels("word/document.xml");
        rels.push(Rel { id:"other".into(),kind:format!("{}/header",pureoffice_opc::REL),target:"word/other.xml".into(),external:false });
        source.set_rels("word/document.xml",&rels);
        let imported=super::super::import(&source.write(),&Default::default()).unwrap();
        let mut core=crate::editor::core::Core::new(imported.doc);
        let sections:Vec<_>=core.doc.blocks.iter().filter(|b|matches!(b.kind,crate::model::BlockKind::Section { .. })).map(|b|b.id).collect();
        for id in &sections[1..3] {
            let mut setup=core.section_setup(*id).unwrap();
            setup.header.text="EDITED".into();
            assert!(core.set_section_page(*id,setup));
        }
        let saved=export_preserving(&core.doc,&Options { page:Some(&imported.page),..Default::default() },Some(&source),FileKind::Docx).unwrap();
        let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
        let last=reopened.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None }).next_back().unwrap();
        assert_eq!(last.header.text,"OTHER HEADER");
    }

    #[test]
    fn inherited_slots_survive_repeated_saves_without_reimporting_editor_state() {
        let mut source=section_source(true);
        let imported=super::super::import(&source.write(),&Default::default()).unwrap();
        let mut core=crate::editor::core::Core::new(imported.doc);
        let first=core.doc.blocks.iter().find(|b|matches!(b.kind,crate::model::BlockKind::Section { .. })).unwrap().id;
        let mut setup=core.section_setup(first).unwrap();
        setup.header.text="EDITED HEADER".into();
        assert!(core.set_section_page(first,setup));
        for _ in 0..2 {
            let saved=export_preserving(&core.doc,&Options { page:Some(&imported.page),..Default::default() },Some(&source),FileKind::Docx).unwrap();
            let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
            let second=reopened.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None }).nth(1).unwrap();
            assert_eq!(second.header.text,"RICH HEADER");
            source=Package::read(&saved.bytes).unwrap();
        }
    }

    #[test]
    fn legacy_nonempty_raw_snapshots_hydrate_first_stories_by_refs_or_raw_consensus() {
        let mut source=section_source(true);
        let xml=source.text("word/document.xml").unwrap().replace(
            "<w:headerReference w:type=\"first\" r:id=\"rich\"/>",
            "<w:headerReference w:type=\"first\" r:id=\"rich\"/><w:footerReference w:type=\"first\" r:id=\"footer\"/>",
        );
        source.put("word/document.xml",xml,None);
        let source_refs=super::super::import::section_header_footer_refs(&source);
        for keep_refs in [true,false] {
            let imported=super::super::import(&source.write(),&Default::default()).unwrap();
            let mut doc=imported.doc.clone();
            for block in &mut doc.blocks {
                if let crate::model::BlockKind::Section { setup,source_hf_refs,.. }=&mut block.kind {
                    setup.header_first=None;
                    setup.footer_first=None;
                    if !keep_refs { *source_hf_refs=None; }
                }
            }
            let mut page=imported.page.clone();
            page.header_first=None;
            page.footer_first=None;
            let bytes=legacy_writer_snapshot(&doc,&page,&source);
            let snapshot=Package::read(&bytes).unwrap();
            assert_eq!(serde_json::from_slice::<serde_json::Value>(snapshot.get("writer-recovery.json").unwrap()).unwrap()["version"],1);
            assert!(!snapshot.text("document.xml").unwrap().contains("header-first="));
            assert!(!snapshot.text("document.xml").unwrap().contains("footer-first="));
            let recovered=crate::recovery::read_writer(&bytes).unwrap();
            let first=recovered.doc.blocks.iter().find_map(|block|match &block.kind {
                crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None,
            }).unwrap();
            assert_eq!(first.header_first.as_ref().unwrap().text,"RICH HEADER");
            assert_eq!(first.footer_first.as_ref().unwrap().text,"RICH FOOTER");
            let saved=export_preserving(&recovered.doc,&Options { page:Some(&recovered.page),..Default::default() },recovered.source.as_ref(),FileKind::Docx).unwrap();
            let output=Package::read(&saved.bytes).unwrap();
            let refs=super::super::import::section_header_footer_refs(&output);
            assert_eq!(refs[0].1[4],source_refs[0].1[4]);
            assert_eq!(refs[0].1[5],source_refs[0].1[5]);
            for slot in [4,5] {
                let part=output.target("word/document.xml",refs[0].1[slot].as_ref().unwrap()).unwrap().target;
                let source_part=source.target("word/document.xml",source_refs[0].1[slot].as_ref().unwrap()).unwrap().target;
                assert_eq!(output.get(&part),source.get(&source_part),"source first story must remain byte-identical");
            }
        }
    }

    #[test]
    fn legacy_empty_raw_a_b_a_first_slots_remain_unresolved_and_modern_none_stays_blank() {
        let source=first_slots_source(&[Some('A'),Some('B'),Some('A')]);
        let imported=super::super::import(&source.write(),&Default::default()).unwrap();
        let mut legacy=imported.doc.clone();
        for block in &mut legacy.blocks {
            if let crate::model::BlockKind::Section { setup,raw,source_hf_refs }=&mut block.kind {
                setup.header_first=None;
                setup.footer_first=None;
                raw.clear();
                *source_hf_refs=None;
            }
        }
        let mut old_page=imported.page.clone();
        old_page.header_first=None;
        old_page.footer_first=None;
        let old=legacy_writer_snapshot(&legacy,&old_page,&source);
        let recovered=crate::recovery::read_writer(&old).unwrap();
        assert!(recovered.doc.blocks.iter().filter_map(|block|match &block.kind {
            crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None,
        }).all(|setup|setup.header_first.is_none()&&setup.footer_first.is_none()),"ambiguous A/B/A source refs must not be selected positionally");
        assert!(recovered.page.header_first.is_none()&&recovered.page.footer_first.is_none());

        let mut modern=imported.doc.clone();
        for block in &mut modern.blocks {
            if let crate::model::BlockKind::Section { setup,.. }=&mut block.kind { setup.header_first=None; setup.footer_first=None; }
        }
        let mut modern_page=imported.page.clone();
        modern_page.header_first=None;
        modern_page.footer_first=None;
        let bytes=crate::recovery::writer_snapshot(&modern,&modern_page,Some(&source)).unwrap();
        let restored=crate::recovery::read_writer(&bytes).unwrap();
        assert!(restored.doc.blocks.iter().filter_map(|block|match &block.kind {
            crate::model::BlockKind::Section { setup,.. }=>Some(setup),_=>None,
        }).all(|setup|setup.header_first.is_none()&&setup.footer_first.is_none()),"versioned modern None must not be rehydrated");
        assert!(restored.page.header_first.is_none()&&restored.page.footer_first.is_none());
    }

    #[test]
    fn legacy_recovery_keeps_shared_first_slots_when_default_slots_differ() {
        for shared_parts in [true,false] {
            let mut source=section_source(true);
            for path in ["word/rich.xml","word/rich-footer.xml"] {
                let xml=source.text(path).unwrap().replacen("<w:p>","<w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr>",1);
                source.put(path,xml,None);
            }
            let mut rels=source.rels("word/document.xml");
            for (kind,tag) in [("header","hdr"),("footer","ftr")] {
                let target=format!("word/other-{kind}.xml");
                source.put(&target,format!(r#"<w:{tag} xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>OTHER {kind}</w:t></w:r></w:p></w:{tag}>"#),Some(&format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml")));
                rels.push(Rel { id:format!("other-{kind}"),kind:format!("{}/{kind}",pureoffice_opc::REL),target,external:false });
            }
            source.set_rels("word/document.xml",&rels);
            let mut xml=String::from(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>"#);
            for (index,(header,footer)) in [("rich","footer"),("other-header","other-footer"),("rich","footer")].into_iter().enumerate() {
                let first=if index==0&&shared_parts { r#"<w:headerReference w:type="first" r:id="rich"/><w:footerReference w:type="first" r:id="footer"/>"# } else { "" };
                xml.push_str(&format!(r#"<w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="{header}"/><w:footerReference w:type="default" r:id="{footer}"/>{first}<w:titlePg/></w:sectPr></w:pPr><w:r><w:t>Anchor</w:t></w:r></w:p><w:p><w:pPr><w:sectPr><w:titlePg/></w:sectPr></w:pPr><w:r><w:t>Inherited</w:t></w:r></w:p>"#));
            }
            xml.push_str("<w:sectPr/></w:body></w:document>");
            source.put("word/document.xml",xml,None);
            let originals=super::super::import::section_header_footer_refs(&source);
            assert_eq!(originals[1].0,originals[3].0);
            assert_eq!(originals[3].0,originals[5].0);
            let mut imported=super::super::import(&source.write(),&Default::default()).unwrap();
            for block in &mut imported.doc.blocks {
                if let crate::model::BlockKind::Section { source_hf_refs,.. }=&mut block.kind { *source_hf_refs=None; }
            }
            let snapshot=crate::recovery::writer_snapshot(&imported.doc,&imported.page,Some(&source)).unwrap();
            let recovered=crate::recovery::read_writer(&snapshot).unwrap();
            let saved=export_preserving(&recovered.doc,&Options { page:Some(&recovered.page),..Default::default() },recovered.source.as_ref(),FileKind::Docx).unwrap();
            let package=Package::read(&saved.bytes).unwrap();
            let refs=super::super::import::section_header_footer_refs(&package);
            for index in [1,3,5] {
                assert_eq!(refs[index].1[4].as_deref(),shared_parts.then_some("rich"),"shared first-page header must be retained");
                assert_eq!(refs[index].1[5].as_deref(),shared_parts.then_some("footer"),"shared first-page footer must be retained");
            }
            for path in ["word/rich.xml","word/rich-footer.xml","word/media/header.png","word/_rels/rich.xml.rels"] { assert_eq!(package.get(path),source.get(path),"{path}"); }
            let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
            let story = |hf: &crate::page::HeaderFooter| (hf.text.clone(), hf.page_number, hf.align.clone(), hf.images.iter().map(|image| {
                // The legacy VML source has no modeled extent; export/reimport uses its 24×24 fallback.
                (image.offset, image.src.clone(), image.width.unwrap_or(24.), image.height.unwrap_or(24.), image.crop)
            }).collect::<Vec<_>>());
            let before:Vec<_>=recovered.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some((story(&setup.header),story(&setup.footer))),_=>None }).collect();
            let after:Vec<_>=reopened.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some((story(&setup.header),story(&setup.footer))),_=>None }).collect();
            assert_eq!(after,before,"ambiguous defaults must still come from their own modeled content");
        }
    }

    #[test]
    fn authentic_format3_empty_raw_recovery_reuses_only_agreed_first_references() {
        let id = "bf1762a4-041b-484d-ad01-c93a4980496a";
        let dir = std::env::temp_dir().join(format!("pureoffice-format3-first-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{id}.recovery")), include_bytes!("../../tests/fixtures/qa3354134-format3-empty-raw.recovery")).unwrap();
        let snapshot = crate::recovery::read(&dir, id).unwrap();
        let mut recovered = crate::recovery::read_writer(&snapshot).unwrap();
        let source = recovered.source.as_ref().unwrap();
        for block in &mut recovered.doc.blocks {
            if let crate::model::BlockKind::Section { setup,.. }=&mut block.kind { setup.header.text="EDITED DEFAULT".into(); }
        }
        let recovered_first = recovered.doc.blocks.iter().find_map(|block| match &block.kind {
            crate::model::BlockKind::Section { setup, .. } => setup.header_first.as_ref(), _ => None,
        }).unwrap();
        assert!(recovered_first.text.contains("FIRST"), "recovery display must restore agreed first story content");
        assert!(recovered.page.header_first.as_ref().is_some_and(|story| story.text.contains("FIRST")));
        let source_refs = super::super::import::section_header_footer_refs(source);
        let agreed = [source_refs[0].1[4].clone(), source_refs[0].1[5].clone()];
        assert!(agreed.iter().all(Option::is_some));
        assert!(source_refs.iter().all(|(_, refs)| refs[4] == agreed[0] && refs[5] == agreed[1]));

        let saved = export_preserving(&recovered.doc, &Options { page: Some(&recovered.page), ..Default::default() }, Some(source), FileKind::Docx).unwrap();
        let output = Package::read(&saved.bytes).unwrap();
        let output_refs = super::super::import::section_header_footer_refs(&output);
        for (_, refs) in &output_refs {
            assert_eq!(refs[4], agreed[0], "unchanged recovered first header must retain its exact source reference");
            assert_eq!(refs[5], agreed[1], "unchanged recovered first footer must retain its exact source reference");
        }
        for (slot, id) in [(4, output_refs[0].1[4].as_ref().unwrap()), (5, output_refs[0].1[5].as_ref().unwrap())] {
            let source_part = &source.target("word/document.xml", id).unwrap().target;
            let part = &output.target("word/document.xml", id).unwrap().target;
            assert!(output.text(part).unwrap().contains("FIRST"), "referenced first story {slot} must remain nonempty: {part}");
            assert_eq!(output.get(part), source.get(source_part), "recovered unchanged story must preserve its source part bytes");
            let rels = pureoffice_opc::rels_name(source_part);
            assert_eq!(output.get(&rels), source.get(&rels), "first-story image relationships must be byte-preserved");
        }
        let _ = std::fs::remove_dir_all(dir);

        let original_header = agreed[0].as_ref().unwrap();
        let mut edited = recovered.doc.clone();
        let section = edited.blocks.iter_mut().find_map(|block| match &mut block.kind {
            crate::model::BlockKind::Section { setup,.. } => Some(setup), _ => None,
        }).unwrap();
        section.header_first.as_mut().unwrap().text.push_str(" EDITED FIRST");
        let edited_saved = export_preserving(&edited, &Options { page: Some(&recovered.page), ..Default::default() }, Some(source), FileKind::Docx).unwrap();
        let edited_pkg = Package::read(&edited_saved.bytes).unwrap();
        let edited_refs = super::super::import::section_header_footer_refs(&edited_pkg);
        assert_ne!(edited_refs[0].1[4].as_ref(), Some(original_header), "edited first story must not reuse its original reference");
        let edited_part = &edited_pkg.target("word/document.xml", edited_refs[0].1[4].as_ref().unwrap()).unwrap().target;
        assert!(edited_pkg.text(edited_part).unwrap().contains("EDITED FIRST"));
        let original_part = source.target("word/document.xml", original_header).unwrap().target;
        assert_eq!(source.get(&original_part), output.get(&original_part));

        let mut cleared = recovered.doc.clone();
        let section = cleared.blocks.iter_mut().find_map(|block| match &mut block.kind {
            crate::model::BlockKind::Section { setup,.. } => Some(setup), _ => None,
        }).unwrap();
        section.header_first = Some(crate::page::HeaderFooter::default());
        let cleared_saved = export_preserving(&cleared, &Options { page: Some(&recovered.page), ..Default::default() }, Some(source), FileKind::Docx).unwrap();
        let cleared_pkg = Package::read(&cleared_saved.bytes).unwrap();
        let cleared_refs = super::super::import::section_header_footer_refs(&cleared_pkg);
        assert_ne!(cleared_refs[0].1[4].as_ref(), Some(original_header), "explicitly cleared first story must not reuse its original reference");
        let cleared_part = &cleared_pkg.target("word/document.xml", cleared_refs[0].1[4].as_ref().unwrap()).unwrap().target;
        assert!(!cleared_pkg.text(cleared_part).unwrap().contains("FIRST"));
    }

    #[test]
    fn empty_raw_ambiguous_first_slots_follow_reordered_and_deleted_model_sections() {
        let source=first_slots_source(&[Some('A'),Some('B'),Some('A')]);
        let imported=super::super::import(&source.write(),&Default::default()).unwrap();
        let source_refs=super::super::import::section_header_footer_refs(&source);
        let source_a=source_refs[0].1[4].clone().unwrap();
        let source_b=source_refs[1].1[4].clone().unwrap();
        let mut legacy=imported.doc.clone();
        legacy.blocks.retain(|block| matches!(&block.kind,crate::model::BlockKind::Section { .. }));
        for block in &mut legacy.blocks {
            if let crate::model::BlockKind::Section { raw,source_hf_refs,.. }=&mut block.kind { raw.clear(); *source_hf_refs=None; }
        }
        let snapshot=crate::recovery::writer_snapshot(&legacy,&imported.page,Some(&source)).unwrap();
        let recovered=crate::recovery::read_writer(&snapshot).unwrap();
        let names:Vec<_>=recovered.doc.blocks.iter().filter_map(|block| match &block.kind {
            crate::model::BlockKind::Section { setup,.. } => Some(setup.header_first.as_ref().unwrap().text.clone()), _ => None,
        }).collect();
        assert_eq!(names,["A FIRST HEADER","B FIRST HEADER","A FIRST HEADER"]);
        let mut blocks=recovered.doc.blocks.clone();
        blocks.swap(0,1);
        blocks.pop();
        let mut reordered=recovered.doc.clone();
        reordered.blocks=blocks;
        let saved=export_preserving(&reordered,&Options { page:Some(&recovered.page),..Default::default() },recovered.source.as_ref(),FileKind::Docx).unwrap();
        let output=Package::read(&saved.bytes).unwrap();
        let output_refs=super::super::import::section_header_footer_refs(&output);
        assert_ne!(output_refs[0].1[4].as_ref(),Some(&source_b),"ambiguous recovery must not select source parts positionally");
        assert_ne!(output_refs[1].1[4].as_ref(),Some(&source_a),"ambiguous recovery must not reuse a deleted section's source part");
        let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
        let names:Vec<_>=reopened.doc.blocks.iter().filter_map(|block| match &block.kind {
            crate::model::BlockKind::Section { setup,.. } => Some(setup.header_first.as_ref().unwrap().text.clone()), _ => None,
        }).collect();
        assert_eq!(names,["B FIRST HEADER","A FIRST HEADER"]);
    }

    #[test]
    fn empty_raw_agreed_empty_first_slots_stay_unreferenced() {
        let source=first_slots_source(&[None,None]);
        let imported=super::super::import(&source.write(),&Default::default()).unwrap();
        let mut legacy=imported.doc.clone();
        legacy.blocks.retain(|block| matches!(&block.kind,crate::model::BlockKind::Section { .. }));
        for block in &mut legacy.blocks {
            if let crate::model::BlockKind::Section { raw,source_hf_refs,.. }=&mut block.kind { raw.clear(); *source_hf_refs=None; }
        }
        let snapshot=crate::recovery::writer_snapshot(&legacy,&imported.page,Some(&source)).unwrap();
        let recovered=crate::recovery::read_writer(&snapshot).unwrap();
        assert!(recovered.doc.blocks.iter().all(|block| matches!(&block.kind,crate::model::BlockKind::Section { setup,.. } if setup.header_first.is_none() && setup.footer_first.is_none())));
        let saved=export_preserving(&recovered.doc,&Options { page:Some(&recovered.page),..Default::default() },recovered.source.as_ref(),FileKind::Docx).unwrap();
        let output=Package::read(&saved.bytes).unwrap();
        assert!(super::super::import::section_header_footer_refs(&output).iter().all(|(_,refs)| refs[4].is_none() && refs[5].is_none()));
    }

    #[test]
    fn edited_header_footer_page_numbers_keep_part_local_images_and_single_text_copy() {
        let mut source = Package::read(include_bytes!("../../tests/fixtures/qa3354134-inherited-image-titlepg.docx")).unwrap();
        let source_refs = super::super::import::section_header_footer_refs(&source);
        let header_part = source.target("word/document.xml", source_refs[0].1[0].as_ref().unwrap()).unwrap().target;
        let header_xml = source.text(&header_part).unwrap().replace("<a:stretch>", "<a:srcRect l=\"12345\" t=\"25000\" r=\"5000\" b=\"1000\"/><a:stretch>");
        source.put(&header_part, header_xml, None);
        let source_header_image = source.get("word/media/qa-logo.png").unwrap().to_vec();
        let (_, source_footer_image) = super::super::decode_inline_image("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==").unwrap();
        assert_ne!(source_header_image, source_footer_image);
        source.put("word/media/footer-qa.png", source_footer_image.clone(), Some("image/png"));
        source.set_rels("word/footer1.xml", &[Rel { id: "rIdImage".into(), kind: format!("{}/image", pureoffice_opc::REL), target: "word/media/footer-qa.png".into(), external: false }]);

        let imported = super::super::import(&source.write(), &Default::default()).unwrap();
        let initial_setup = imported.doc.blocks.iter().find_map(|block| match &block.kind { crate::model::BlockKind::Section { setup, .. } => Some(setup), _ => None }).unwrap();
        assert_eq!(initial_setup.header.images.len(), 1);
        assert_eq!(initial_setup.footer.images.len(), 1);
        assert!(initial_setup.header.images[0].width.is_some() && initial_setup.header.images[0].height.is_some(), "source header provides explicit extents");
        assert_eq!(initial_setup.header.images[0].crop, Some([0.12345, 0.25, 0.05, 0.01]));
        assert_eq!(super::super::decode_inline_image(&initial_setup.header.images[0].src).unwrap().1, source_header_image);
        assert_eq!(super::super::decode_inline_image(&initial_setup.footer.images[0].src).unwrap().1, source_footer_image);
        let page = imported.page.clone();
        let mut core = crate::editor::core::Core::with_page_state(imported.doc, page.clone());
        let section_id = core.doc.blocks.iter().find_map(|block| matches!(&block.kind, crate::model::BlockKind::Section { .. }).then_some(block.id)).unwrap();
        use crate::editor::core::HeaderFooterSlot;
        assert!(core.set_header_footer_text_for(Some(section_id), HeaderFooterSlot::Header, "INHERITED DEFAULT HEADER EDITED HEADER"));
        assert!(core.set_header_footer_text_for(Some(section_id), HeaderFooterSlot::Footer, "INHERITED DEFAULT FOOTER EDITED FOOTER"));
        let mut setup = core.section_setup(section_id).unwrap();
        setup.header.page_number = true;
        setup.footer.page_number = true;
        assert!(core.set_section_page(section_id, setup));
        let saved = export_preserving(&core.doc, &Options { page: Some(&page), ..Default::default() }, Some(&source), FileKind::Docx).unwrap();
        assert_eq!(saved.missing, 0, "{:?}", saved.warnings);
        let output = Package::read(&saved.bytes).unwrap();
        let refs = super::super::import::section_header_footer_refs(&output);
        for (kind, slot, marker, original_text, image) in [
            ("header", 0, "EDITED HEADER", "INHERITED DEFAULT HEADER", source_header_image),
            ("footer", 1, "EDITED FOOTER", "INHERITED DEFAULT FOOTER", source_footer_image),
        ] {
            let id = refs[0].1[slot].as_ref().unwrap();
            let relation = output.target("word/document.xml", id).unwrap();
            let part = &relation.target;
            let xml = output.text(part).unwrap();
            assert_eq!(xml.matches(marker).count(), 1, "edited text must occur once in {part}");
            assert_eq!(xml.matches(original_text).count(), 1, "source text must not be duplicated in {part}");
            assert!(xml.contains("a:blip"), "the edited {kind} must retain its inline image: {xml}");
            let image_rel = output.rels(part).into_iter().find(|rel| rel.short_kind() == "image").expect("header/footer-local image relationship");
            assert_eq!(output.get(&image_rel.target).unwrap(), &image, "the {kind} must resolve its own image despite reused relationship IDs");
        }
        let reopened = super::super::import(&saved.bytes, &Default::default()).unwrap();
        let setup = reopened.doc.blocks.iter().find_map(|block| match &block.kind { crate::model::BlockKind::Section { setup, .. } => Some(setup), _ => None }).unwrap();
        assert!(setup.header.page_number && setup.footer.page_number);
    }

    #[test]
    fn legacy_unambiguous_inheritance_keeps_rich_source_parts() {
        let source=section_source(true);
        let mut imported=super::super::import(&source.write(),&Default::default()).unwrap();
        for block in &mut imported.doc.blocks {
            if let crate::model::BlockKind::Section { source_hf_refs,.. }=&mut block.kind { *source_hf_refs=None; }
        }
        let saved=export_preserving(&imported.doc,&Options { page:Some(&imported.page),..Default::default() },Some(&source),FileKind::Docx).unwrap();
        let package=Package::read(&saved.bytes).unwrap();
        let xml=package.text("word/document.xml").unwrap();
        let dom=pureoffice_opc::xml::parse(&xml).unwrap();
        let sections:Vec<_>=dom.child("body").unwrap().children.iter().filter_map(|n|n.find("sectPr")).collect();
        assert!(sections[1].children.iter().all(|c|!matches!(c.name.as_str(),"headerReference"|"footerReference")));
        for path in ["word/rich.xml","word/rich-footer.xml","word/media/header.png","word/_rels/rich.xml.rels"] { assert_eq!(package.get(path),source.get(path),"{path}"); }
    }

    #[test]
    fn duplicate_raw_sections_keep_own_parts_after_delete_and_paper_edit() {
        let mut source=section_source(true);
        let mut xml=String::from(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>"#);
        let mut rels=source.rels("word/document.xml");
        for group in ["A","B","C"] {
            for (kind,tag) in [("header","hdr"),("footer","ftr")] {
                let target=format!("word/{kind}-{group}.xml");
                source.put(&target,format!(r#"<w:{tag} xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>{group} {kind}</w:t></w:r></w:p></w:{tag}>"#),Some(&format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml")));
                rels.push(Rel { id:format!("{kind}{group}"),kind:format!("{}/{kind}",pureoffice_opc::REL),target,external:false });
            }
            xml.push_str(&format!(r#"<w:p><w:pPr><w:sectPr><w:headerReference w:type="default" r:id="header{group}"/><w:footerReference w:type="default" r:id="footer{group}"/></w:sectPr></w:pPr><w:r><w:t>{group} anchor</w:t></w:r></w:p><w:p><w:pPr><w:sectPr><w:titlePg/></w:sectPr></w:pPr><w:r><w:t>{group} inheritor</w:t></w:r></w:p>"#));
        }
        xml.push_str("<w:sectPr/></w:body></w:document>");
        source.put("word/document.xml",xml,None);
        source.set_rels("word/document.xml",&rels);
        let imported=super::super::import(&source.write(),&Default::default()).unwrap();
        for structural_edit in 0..3 {
            let mut core=crate::editor::core::Core::new(imported.doc.clone());
            let sections:Vec<_>=core.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { raw,.. }=>Some((b.id,raw.clone())),_=>None }).collect();
            assert_eq!(sections[1].1,sections[3].1);
            assert_eq!(sections[3].1,sections[5].1);
            for (index,group) in [(1,"A"),(3,"B"),(5,"C")] {
                assert_eq!(core.section_setup(sections[index].0).unwrap().header.text,format!("{group} header"));
            }
            match structural_edit {
                0 => core.delete_block(sections[3].0),
                1 => core.move_block(sections[5].0,sections[0].0,false),
                _ => {
                    let duplicate=core.block(sections[3].0).unwrap().fresh_ids();
                    core.insert_blocks_at(vec![duplicate],sections[1].0,crate::editor::core::DropPlace::Before);
                    let mut setup=crate::page::PageSetup::default();
                    setup.header.text="NEW header".into();
                    setup.footer.text="NEW footer".into();
                    setup.header.align="center".into();
                    setup.footer.align="center".into();
                    let new=Block::new(crate::model::BlockKind::Section { setup:Box::new(setup),raw:String::new(),source_hf_refs:None },Default::default());
                    core.insert_blocks_at(vec![new],sections[2].0,crate::editor::core::DropPlace::Before);
                }
            }
            let mut edited=core.section_setup(sections[4].0).unwrap();
            edited.custom_paper_mm=Some((180.,260.));
            assert!(core.set_section_page(sections[4].0,edited));
            let expected:Vec<_>=core.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some((**setup).clone()),_=>None }).collect();
            let xml=crate::docxml::serialize(&core.doc);
            let persisted=crate::docxml::parse(&xml).unwrap();
            let snapshot=crate::recovery::writer_snapshot(&core.doc,&imported.page,Some(&source)).unwrap();
            let recovered=crate::recovery::read_writer(&snapshot).unwrap();
            let mut legacy=core.doc.clone();
            for block in &mut legacy.blocks {
                if let crate::model::BlockKind::Section { source_hf_refs,.. }=&mut block.kind { *source_hf_refs=None; }
            }
            for doc in [&core.doc,&persisted,&recovered.doc,&legacy] {
                let saved=export_preserving(doc,&Options { page:Some(&imported.page),..Default::default() },Some(&source),FileKind::Docx).unwrap();
                let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
                let actual:Vec<_>=reopened.doc.blocks.iter().filter_map(|b|match &b.kind { crate::model::BlockKind::Section { setup,.. }=>Some(setup.as_ref()),_=>None }).collect();
                assert_eq!(actual.len(),expected.len());
                for (actual,expected) in actual.iter().zip(&expected) {
                    assert_eq!(actual.header,expected.header);
                    assert_eq!(actual.footer,expected.footer);
                    assert_eq!(actual.sect_pr(),expected.sect_pr());
                }
            }
        }
    }
    #[test]
    fn preserving_save_keeps_source_heading_style_spacing() {
        let mut source=Package::read(&super::super::export(&Document::default(),&Options::default()).bytes).unwrap();
        source.put("word/styles.xml",r#"<?xml version="1.0"?><w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="28"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#,None);
        source.put("word/document.xml",r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Imported heading</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#,None);
        let imported=super::super::import(&source.write(),&Default::default()).unwrap();
        assert_eq!(imported.doc.blocks[0].kind,crate::model::BlockKind::Heading { level:1,seq_auto:false });
        assert_eq!(imported.doc.blocks[0].para.line_spacing,0.);
        let saved=export_preserving(&imported.doc,&Options { page:Some(&imported.page),..Default::default() },Some(&source),FileKind::Docx).unwrap();
        let package=Package::read(&saved.bytes).unwrap();
        let styles=package.text("word/styles.xml").unwrap();
        assert!(styles.contains("<w:ind w:left=\"28\"/>"),"source Heading1 definition was replaced: {styles}");
        assert!(styles.contains("w:styleId=\"Heading2\""),"generated styles missing from source are not appended: {styles}");
        let reopened=super::super::import(&saved.bytes,&Default::default()).unwrap();
        assert_eq!(reopened.doc.blocks[0].kind,crate::model::BlockKind::Heading { level:1,seq_auto:false });
        assert_eq!(reopened.doc.blocks[0].para.line_spacing,0.);
    }

    #[test]
    fn macro_template_and_unknown_parts_survive_edit_save_and_reopen() {
        let doc=Document { blocks:vec![Block::text("Before")],..Default::default() };
        let mut source=Package::read(&super::super::export(&doc,&Options::default()).bytes).unwrap();
        source.content_types.overrides.insert("word/document.xml".into(),"application/vnd.ms-word.template.macroEnabledTemplate.main+xml".into());
        source.put("word/vbaProject.bin",b"opaque-vba-project".to_vec(),Some("application/vnd.ms-office.vbaProject"));
        source.put("customXml/item1.xml",b"<opaque/>".to_vec(),None);
        let mut rels=source.rels("word/document.xml"); rels.push(Rel { id:"rId97".into(),kind:"http://schemas.microsoft.com/office/2006/relationships/vbaProject".into(),target:"word/vbaProject.bin".into(),external:false });
        rels.push(Rel { id:"rId98".into(),kind:format!("{}/customXml",pureoffice_opc::REL),target:"customXml/item1.xml".into(),external:false }); source.set_rels("word/document.xml",&rels);
        let mut imported=super::super::import(&source.write(),&Default::default()).unwrap(); imported.doc.blocks[0]=Block::text("After edit");
        assert!(export_preserving(&imported.doc,&Options::default(),Some(&source),FileKind::Docx).is_err());
        for kind in [FileKind::Docm,FileKind::Dotm] {
            let saved=export_preserving(&imported.doc,&Options::default(),Some(&source),kind).unwrap();
            assert_eq!(pureoffice_opc::sniff(&saved.bytes,kind.ext()),kind);
            let pkg=Package::read(&saved.bytes).unwrap(); assert_eq!(pkg.get("word/vbaProject.bin"),source.get("word/vbaProject.bin")); assert_eq!(pkg.get("customXml/item1.xml"),source.get("customXml/item1.xml"));
            let rels=pkg.rels("word/document.xml"); let ids:std::collections::HashSet<_>=rels.iter().map(|r|&r.id).collect(); assert_eq!(ids.len(),rels.len());
            for r in rels { if !r.external { assert!(pkg.has(&r.target),"missing {}",r.target); } }
            assert_eq!(super::super::import(&saved.bytes,&Default::default()).unwrap().doc.blocks[0].text.text,"After edit");
        }
    }
}
