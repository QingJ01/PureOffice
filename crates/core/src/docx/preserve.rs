use super::{Document,Options,ExportDocx,export_inner};
use pureoffice_opc::{FileKind,Package,Rel,next_rel_id};
use std::collections::HashMap;

pub fn has_macros(source: &Package) -> bool {
    source.parts.iter().any(|(p,_)|source.content_types.of(p).is_some_and(|ct|ct.contains("vbaProject")))
        || source.main_part().is_some_and(|main|source.rels(&main).iter().any(|r|r.short_kind()=="vbaProject"))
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
