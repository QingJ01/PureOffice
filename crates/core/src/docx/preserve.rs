use super::{Document,Options,ExportDocx,export_inner};
use pureoffice_opc::{FileKind,Package,Rel,next_rel_id};
use std::collections::HashMap;

pub fn has_macros(source: &Package) -> bool {
    source.parts.iter().any(|(p,_)|source.content_types.of(p).is_some_and(|ct|ct.contains("vbaProject")))
        || source.main_part().is_some_and(|main|source.rels(&main).iter().any(|r|r.short_kind()=="vbaProject"))
}

/// Regenerate editable content without discarding the original package or VBA.
pub fn export_preserving(doc: &Document, opts: &Options, source: Option<&Package>, kind: FileKind) -> Result<ExportDocx,String> {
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
        let target=if part==&main { old_main.clone() }
        else if original.get(part).is_none_or(|old|old==bytes) { part.clone() }
        else { (1..).map(|n|format!("pureoffice{n}/{part}")).find(|p|out.get(p).is_none_or(|old|old==bytes)).ok_or("No free package part")? };
        out.put(&target,bytes.clone(),fresh.content_types.of(part)); names.insert(part.clone(),target);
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
