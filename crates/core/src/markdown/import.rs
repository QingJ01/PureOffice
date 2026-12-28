use crate::model::*;
use comrak::{Arena, Options, nodes::{AstNode, NodeValue}};
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};

fn options(gfm:bool)->Options<'static> {
    let mut o=Options::default();
    o.extension.table=gfm;o.extension.strikethrough=gfm;o.extension.tasklist=gfm;
    o.extension.autolink=gfm;o.extension.footnotes=gfm;o.extension.tagfilter=gfm;
    // HTML is compared as inert data, never executed or loaded in a browser.
    o.render.unsafe_=true;o
}

pub fn source_block(source:&str)->Block {
    let xml=if source.is_empty() {"<markdown-source/>".into()} else {format!("<markdown-source>{}</markdown-source>",quick_xml::escape::partial_escape(source))};
    Block::new(BlockKind::Raw {tag:"markdown-source".into(),xml},RichText::default())
}

fn encoded_source(b:&Block)->Option<&str> {
    let BlockKind::Raw {tag,xml}=&b.kind else {return None};
    if tag!="markdown-source" {return None;}
    if xml=="<markdown-source/>" {return Some("");}
    xml.strip_prefix("<markdown-source>")?.strip_suffix("</markdown-source>")
}

pub fn raw_source(b:&Block)->Option<String> {
    Some(quick_xml::escape::unescape(encoded_source(b)?).ok()?.into_owned())
}

pub fn raw_preview(b:&Block)->Option<String> {
    let raw=encoded_source(b)?;
    let end=raw.char_indices().nth(800).map(|(i,_)|i).unwrap_or(raw.len());
    let mut prefix=&raw[..end];
    if let Some(i)=prefix.rfind('&') && !prefix[i..].contains(';') {prefix=&prefix[..i];}
    let text=quick_xml::escape::unescape(prefix).ok()?;
    let mut lines=text.lines().take(8).collect::<Vec<_>>().join("\n");
    if end<raw.len() || text.lines().count()>8 {lines.push_str("\n…");}Some(lines)
}

fn append_source(out:&mut Vec<Block>,gap:&str,raw:&str,blocks:Vec<Block>) {
    if blocks.len()==1&&raw_source(&blocks[0]).as_deref()==Some(raw)&&let Some(mut previous)=out.last().and_then(raw_source) {
        previous.push_str(gap);previous.push_str(raw);*out.last_mut().unwrap()=source_block(&previous);return;
    }
    if !gap.trim().is_empty() {out.push(source_block(gap));}
    out.extend(blocks);
}

fn normalized(html:&str)->String {
    fn visit(n:&Handle,pre:bool,inline:bool,out:&mut String) {
        match &n.data {
            NodeData::Text {contents}=>{
                let text=contents.borrow();
                if pre {out.push_str(&format!("{text:?}"));}
                else if inline || !text.trim().is_empty() {
                    let mut last=false;let mut clean=String::new();
                    for c in text.chars() {if c.is_ascii_whitespace() {if !last {clean.push(' ');}last=true;} else {clean.push(c);last=false;}}
                    out.push_str(&format!("{clean:?}"));
                }
            }
            NodeData::Element {name,attrs,..}=>{
                let tag=name.local.to_string();let mut attrs=attrs.borrow().iter().map(|a|(a.name.local.to_string(),a.value.to_string())).collect::<Vec<_>>();attrs.sort();
                out.push_str(&format!("<{tag}{attrs:?}>"));
                let inline=matches!(tag.as_str(),"p"|"h1"|"h2"|"h3"|"h4"|"h5"|"h6"|"a"|"em"|"strong"|"del"|"span"|"li"|"td"|"th");
                for c in n.children.borrow().iter() {visit(c,pre||matches!(tag.as_str(),"pre"|"code"|"script"|"style"),inline,out);}
                out.push_str(&format!("</{tag}>"));
            }
            NodeData::Comment {contents}=>out.push_str(&format!("<!--{contents}-->")),
            _=>for c in n.children.borrow().iter() {visit(c,pre,inline,out);},
        }
    }
    let Ok(dom)=html5ever::parse_document(RcDom::default(),Default::default()).from_utf8().read_from(&mut html.as_bytes()) else {return html.into();};
    let mut out=String::new();visit(&dom.document,false,false,&mut out);out
}

fn exported(blocks:Vec<Block>)->String {
    super::source_export(&Document {blocks,..Default::default()})
}

/// A paragraph that is one picture: its alternative text shows as the picture's description. A title,
/// or a relative address with a query, has no place in the block and stays source.
fn picture<'a>(node:&'a AstNode<'a>)->Option<Vec<Block>> {
    if !matches!(node.data.borrow().value,NodeValue::Paragraph) {return None;}
    let image=node.first_child().filter(|n|n.next_sibling().is_none())?;
    let src=match &image.data.borrow().value {NodeValue::Image(link) if link.title.is_empty()&&!link.url.is_empty()=>link.url.clone(),_=>return None};
    if src.contains(['?','#'])&&!src.contains(':') {return None;}
    let mut alt=String::new();
    for n in image.descendants() {match &n.data.borrow().value {
        NodeValue::Text(t)=>alt.push_str(t),
        NodeValue::Code(c)=>alt.push_str(&c.literal),
        NodeValue::SoftBreak|NodeValue::LineBreak=>alt.push(' '),
        _=>{}
    }}
    let mut b=Block::new(BlockKind::Image {src_kind:"src".into(),src,width:None,height:None,caption:Some(alt).filter(|a|!a.is_empty()),crop:None,wrap:None},RichText::default());
    b.align=Align::Center;Some(vec![b])
}

fn html<'a>(node:&'a AstNode<'a>,o:&Options)->String {
    let mut bytes=vec![];if comrak::format_html(node,o,&mut bytes).is_err() {return String::new();}String::from_utf8(bytes).unwrap_or_default()
}

pub fn from_markdown(source:&str)->Vec<Block> {import(source,true)}

fn import(source:&str,gfm:bool)->Vec<Block> {
    import_with_options(source,&options(gfm))
}

fn import_with_options(source:&str,o:&Options)->Vec<Block> {
    if source.len()>1<<20 || source.matches('<').count()>4096 {return vec![source_block(source)];}
    let source=source.trim_start_matches('\u{feff}').replace("\r\n","\n").replace('\r',"\n").replace('\0',"\u{fffd}");
    let arena=Arena::new();let root=comrak::parse_document(&arena,&source,o);
    let mut stack=vec![(root,0)];let mut count=0;
    while let Some((node,depth))=stack.pop() {
        count+=1;if depth>64 || count>100_000 {return vec![source_block(&source)];}
        stack.extend(node.children().map(|c|(c,depth+1)));
    }
    let mut starts=vec![0];for (i,b) in source.bytes().enumerate() {if b==b'\n' {starts.push(i+1);}}
    starts.push(source.len());
    let mut nodes=root.children().collect::<Vec<_>>();nodes.sort_by_key(|n|n.data.borrow().sourcepos.start.line);
    let mut out=vec![];let mut cursor=0;
    for (node_index,node) in nodes.iter().enumerate() {
        let pos=node.data.borrow().sourcepos;
        let mut start=*starts.get(pos.start.line.saturating_sub(1)).unwrap_or(&source.len());
        let mut end=*starts.get(pos.end.line).unwrap_or(&source.len());
        if start<cursor || end<start {return vec![source_block(&source)];}
        let html_literal={let data=node.data.borrow();match &data.value {comrak::nodes::NodeValue::HtmlBlock(html)=>Some(html.literal.clone()),_=>None}};
        let next_start=nodes.get(node_index+1).map(|next|{let line=next.data.borrow().sourcepos.start.line;*starts.get(line.saturating_sub(1)).unwrap_or(&source.len())}).unwrap_or(source.len());
        if let Some(literal)=html_literal.as_deref() {
            let bound=next_start.max(start).min(source.len());
            let matched=source.get(start..bound).and_then(|segment|segment.find(literal).map(|offset|(offset,literal.len())).or_else(||literal.strip_suffix('\n').and_then(|without_final_lf|segment.find(without_final_lf).map(|offset|(offset,without_final_lf.len())))));
            if let Some((offset,len))=matched {let literal_start=start+offset;let literal_end=literal_start+len;if literal_start>=cursor&&literal_end<=bound {start=literal_start;end=literal_end;}}
        }
        if start<cursor || end<start {return vec![source_block(&source)];}
        let gap=&source[cursor..start];let raw=&source[start..end];cursor=end;
        let expected=html(node,o);
        let protected=html_literal.is_some() || matches!(&node.data.borrow().value,comrak::nodes::NodeValue::HtmlInline(_)|comrak::nodes::NodeValue::FootnoteDefinition(_)|comrak::nodes::NodeValue::FootnoteReference(_)) || node.descendants().any(|n|matches!(&n.data.borrow().value,comrak::nodes::NodeValue::HtmlBlock(_)|comrak::nodes::NodeValue::HtmlInline(_)|comrak::nodes::NodeValue::FootnoteDefinition(_)|comrak::nodes::NodeValue::FootnoteReference(_))) || raw.lines().any(|s|s.trim_start().starts_with('[')&&s.contains("]:"));
        let mut candidate=None;
        let same=|blocks:&Vec<Block>|normalized(&comrak::markdown_to_html(&exported(blocks.clone()),o))==normalized(&expected);
        if !protected {candidate=picture(node).filter(same);}
        if !protected&&candidate.is_none() {
            let blocks=crate::paste::html_to_blocks(&format!("<div class=\"lark-doc\">{expected}</div>"));
            if same(&blocks) {candidate=Some(blocks);}
            if candidate.is_none() {
                let blocks=crate::paste::markdown_to_blocks(raw,crate::paste::Off {file:true,..Default::default()});
                if same(&blocks) {candidate=Some(blocks);}
            }
        }
        append_source(&mut out,gap,raw,candidate.unwrap_or_else(||vec![source_block(raw)]));
    }
    if !source[cursor..].trim().is_empty() {out.push(source_block(&source[cursor..]));}
    if normalized(&comrak::markdown_to_html(&exported(out.clone()),o))!=normalized(&html(root,o)) {return vec![source_block(&source)];}
    if out.is_empty() {out.push(Block::text(""));}out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct GfmSpecExample { id:usize, section:String, markdown:String, html:String, extensions:Vec<String>, disabled:bool }
    const GFM_MODERN_CASES:[(usize,usize);9]=[(398,389),(426,417),(434,425),(435,426),(436,427),(473,464),(474,465),(475,466),(477,468)];

    fn spec_fence(line:&str)->Option<(char,usize,&str)> {
        let line=line.trim_start();let marker=line.chars().next()?;
        if marker!='`'&&marker!='~' {return None;}
        let n=line.chars().take_while(|&c|c==marker).count();if n<3 {return None;}
        Some((marker,n,&line[n..]))
    }

    fn spec_fence_close(line:&str,marker:char,min:usize)->bool {
        let line=line.trim_start();let n=line.chars().take_while(|&c|c==marker).count();
        n>=min&&line[n..].trim().is_empty()
    }

    fn gfm_spec_examples(spec:&str)->(Vec<GfmSpecExample>,Vec<String>,usize,Vec<usize>) {
        let lines=spec.lines().collect::<Vec<_>>();let mut examples=vec![];let mut sections=vec![];let mut section=String::new();let mut total=0;let mut disabled=vec![];let mut i=0;
        while i<lines.len() {
            if let Some((marker,n,info))=spec_fence(lines[i]) {
                let info=info.trim();
                if info=="example"||info.starts_with("example ") {
                    total+=1;let id=total;let extensions=info.strip_prefix("example").unwrap().split_whitespace().map(str::to_owned).collect::<Vec<_>>();
                    let mut markdown=vec![];let mut html=vec![];let mut separator=false;let mut closed=false;i+=1;
                    while i<lines.len() {
                        if spec_fence_close(lines[i],marker,n) {closed=true;break;}
                        if !separator&&lines[i].trim()=="." {separator=true;i+=1;continue;}
                        if separator {html.push(lines[i]);} else {markdown.push(lines[i]);}
                        i+=1;
                    }
                    assert!(separator&&closed,"malformed GFM example in {section}");
                    let markdown=if markdown.is_empty(){String::new()} else {format!("{}\n",markdown.join("\n")).replace('→',"\t")};
                    let html=if html.is_empty(){String::new()} else {format!("{}\n",html.join("\n")).replace('→',"\t")};
                    let is_disabled=extensions.iter().any(|e|e=="disabled");if is_disabled {disabled.push(id);}examples.push(GfmSpecExample{id,section:section.clone(),markdown,html,extensions,disabled:is_disabled});
                } else {
                    i+=1;while i<lines.len()&&!spec_fence_close(lines[i],marker,n) {i+=1;}
                }
                i+=1;continue;
            }
            if let Some(name)=lines[i].strip_prefix("## ") {section=name.into();sections.push(section.clone());}
            i+=1;
        }
        (examples,sections,total,disabled)
    }

    fn gfm_spec_options(extensions:&[String])->Options<'static> {
        let mut o=Options::default();o.render.unsafe_=true;
        for extension in extensions {
            match extension.as_str() {
                "autolink"=>o.extension.autolink=true,
                "strikethrough"=>o.extension.strikethrough=true,
                "table"=>o.extension.table=true,
                "tagfilter"=>o.extension.tagfilter=true,
                "tasklist"=>o.extension.tasklist=true,
                other=>panic!("unknown pinned GFM spec extension: {other}"),
            }
        }
        o
    }

    fn gfm_excerpt(html:&str)->String {format!("{:?}",html.chars().take(180).collect::<String>())}

    #[test]
    fn markdown_commonmark_official_roundtrip() {
        let cases:serde_json::Value=serde_json::from_str(include_str!("../../tests/fixtures/commonmark-0.31.2.json")).unwrap();
        let o=options(false);
        for case in cases.as_array().unwrap() {
            let source=case["markdown"].as_str().unwrap();let expected=case["html"].as_str().unwrap();
            let result=exported(import(source,false));
            assert_eq!(normalized(&comrak::markdown_to_html(&result,&o)),normalized(expected),"example {} ({})\nsource={source:?}\nresult={result:?}",case["example"],case["section"]);
        }
    }

    #[::core::prelude::v1::test]
    fn markdown_gfm_official_compatibility_matrix() {
        let (examples,sections,total,disabled)=gfm_spec_examples(include_str!("../../tests/fixtures/gfm-0.29-spec.txt"));
        assert_eq!(total,672,"GFM 0.29 example fence count");
        assert_eq!(disabled.len(),2,"upstream-disabled GFM example ids: {disabled:?}");
        assert_eq!(examples.len(),total,"every GFM 0.29 source case must be tracked");
        let active=examples.iter().filter(|example|!example.disabled).collect::<Vec<_>>();
        assert_eq!(active.len(),670,"active GFM 0.29 example count");
        assert_eq!(sections.len(),40,"GFM 0.29 section count");
        assert_eq!(sections.iter().collect::<std::collections::HashSet<_>>().len(),40,"duplicate GFM sections");
        assert!(examples.iter().all(|example|sections.contains(&example.section)));
        let mut ids=std::collections::HashSet::new();
        assert!(examples.iter().all(|example|ids.insert(example.id)),"duplicate GFM example ids");
        assert!(disabled.iter().all(|id|examples.iter().any(|example|example.id==*id&&example.disabled)),"disabled ids must map to explicit disabled source cases");
        assert_eq!(ids.len(),total,"untracked GFM example ids");
        for (extension,count) in [("autolink",11),("strikethrough",2),("table",8),("tagfilter",1)] {
            assert_eq!(active.iter().filter(|example|example.extensions.iter().any(|e|e==extension)).count(),count,"{extension} case count");
        }
        assert_eq!(active.len()-GFM_MODERN_CASES.len(),661,"legacy GFM golden case count");
        let commonmark:serde_json::Value=serde_json::from_str(include_str!("../../tests/fixtures/commonmark-0.31.2.json")).unwrap();
        let mut commonmark_by_id=std::collections::HashMap::new();
        for case in commonmark.as_array().unwrap() {let id=case["example"].as_u64().unwrap() as usize;assert!(commonmark_by_id.insert(id,case).is_none(),"duplicate CommonMark example ID {id}");}
        let modern_by_gfm_id=GFM_MODERN_CASES.iter().copied().collect::<std::collections::HashMap<_,_>>();
        let expected_legacy_ids=GFM_MODERN_CASES.iter().map(|(gfm_id,_)|*gfm_id).collect::<Vec<_>>();
        let mut source_legacy_ids=vec![];let mut direct_legacy_ids=vec![];let mut docxml_legacy_ids=vec![];let mut mismatches=vec![];
        for example in active {
            let official=gfm_spec_options(&example.extensions);
            let legacy=normalized(&example.html);
            let modern=modern_by_gfm_id.get(&example.id).map(|&commonmark_id|{
                assert!(example.extensions.is_empty(),"GFM example {} modern CommonMark mapping must have no extensions",example.id);
                let common=commonmark_by_id.get(&commonmark_id).unwrap_or_else(||panic!("GFM example {} maps to missing CommonMark example {commonmark_id}",example.id));
                let markdown=common["markdown"].as_str().unwrap();let section=common["section"].as_str().unwrap();let html=common["html"].as_str().unwrap();
                assert_eq!(example.markdown,markdown,"GFM example {} / CommonMark example {commonmark_id} source mapping",example.id);
                assert_eq!(example.section,section,"GFM example {} / CommonMark example {commonmark_id} section mapping",example.id);
                assert_ne!(example.html,html,"GFM example {} / CommonMark example {commonmark_id} must retain distinct official goldens",example.id);
                let html=normalized(html);assert_ne!(legacy,html,"GFM example {} / CommonMark example {commonmark_id} must differ semantically",example.id);html
            });
            let expected=modern.as_deref().unwrap_or(&legacy);
            let source_html=normalized(&comrak::markdown_to_html(&example.markdown,&official));
            if source_html!=legacy {source_legacy_ids.push(example.id);}
            if source_html!=expected {mismatches.push(format!("GFM example {} ({}) original source: expected compatibility golden {}, got {}",example.id,example.section,gfm_excerpt(expected),gfm_excerpt(&source_html)));}
            let blocks=import_with_options(&example.markdown,&official);
            let direct=exported(blocks.clone());
            let direct_html=normalized(&comrak::markdown_to_html(&direct,&official));
            if direct_html!=legacy {direct_legacy_ids.push(example.id);}
            if direct_html!=expected {mismatches.push(format!("GFM example {} ({}) direct import/export: expected compatibility golden {}, got {}",example.id,example.section,gfm_excerpt(expected),gfm_excerpt(&direct_html)));}
            let xml=crate::docxml::serialize(&Document{blocks,..Default::default()});
            match crate::docxml::parse(&xml) {
                Ok(reopened)=>{let roundtrip=exported(reopened.blocks);let actual=normalized(&comrak::markdown_to_html(&roundtrip,&official));if actual!=legacy {docxml_legacy_ids.push(example.id);}
                    if actual!=expected {mismatches.push(format!("GFM example {} ({}) DocxXML roundtrip: expected compatibility golden {}, got {}",example.id,example.section,gfm_excerpt(expected),gfm_excerpt(&actual)));}},
                Err(error)=>mismatches.push(format!("GFM example {} ({}) DocxXML parse failed: {error}",example.id,example.section)),
            }
        }
        for ids in [&mut source_legacy_ids,&mut direct_legacy_ids,&mut docxml_legacy_ids] {ids.sort_unstable();}
        assert_eq!(source_legacy_ids,expected_legacy_ids,"original-source legacy GFM mismatch IDs");
        assert_eq!(direct_legacy_ids,expected_legacy_ids,"direct import/export legacy GFM mismatch IDs");
        assert_eq!(docxml_legacy_ids,expected_legacy_ids,"DocxXML legacy GFM mismatch IDs");
        assert!(mismatches.is_empty(),"GFM compatibility matrix mismatches:\n{}",mismatches.join("\n"));
        println!("GFM compatibility matrix: 661 legacy matches, 9 modern-version divergences vs CommonMark 0.31.2, 2 upstream-disabled goldens; all three paths match the selected goldens.");
    }

    #[::core::prelude::v1::test]
    fn markdown_product_all_gfm_extensions_spec_fidelity_matrix() {
        let (examples,_,total,disabled)=gfm_spec_examples(include_str!("../../tests/fixtures/gfm-0.29-spec.txt"));
        assert_eq!(total,672,"product GFM fidelity source count");assert_eq!(disabled.len(),2,"upstream-disabled GFM example ids: {disabled:?}");
        assert_eq!(examples.len(),total,"product fidelity must cover every upstream source");
        let product=options(true);let mut mismatches=vec![];
        for example in &examples {
            let expected=normalized(&comrak::markdown_to_html(&example.markdown,&product));
            let blocks=import_with_options(&example.markdown,&product);let direct=exported(blocks.clone());
            let actual=normalized(&comrak::markdown_to_html(&direct,&product));
            if actual!=expected {mismatches.push(format!("GFM example {} ({}) product-all-extensions source/export fidelity: original {}, got {}",example.id,example.section,gfm_excerpt(&expected),gfm_excerpt(&actual)));}
            let xml=crate::docxml::serialize(&Document{blocks,..Default::default()});
            match crate::docxml::parse(&xml) {
                Ok(reopened)=>{let roundtrip=exported(reopened.blocks);let actual=normalized(&comrak::markdown_to_html(&roundtrip,&product));if actual!=expected {mismatches.push(format!("GFM example {} ({}) product-all-extensions DocxXML fidelity: original {}, got {}",example.id,example.section,gfm_excerpt(&expected),gfm_excerpt(&actual)));}},
                Err(error)=>mismatches.push(format!("GFM example {} ({}) product-all-extensions DocxXML parse failed: {error}",example.id,example.section)),
            }
        }
        assert!(mismatches.is_empty(),"{} product-all-extensions GFM source fidelity mismatches (not a GFM conformance oracle):\n{}",mismatches.len(),mismatches.join("\n"));
        println!("Product all-options GFM fidelity: 672 source cases, including 2 upstream-disabled.");
    }
    #[test]
    fn markdown_product_gfm_extensions_and_protected_content_survive_neighbor_edits_and_docxml() {
        let source="# Editable\n\nNormal **bold** and *italic*.\n\n- [x] done\n- [ ] next\n\n| A | B |\n|---|---|\n| one | two |\n\n~~old~~ https://example.com\n\n<div data-private=\"keep\"><b>HTML</b><!--keep--></div>\n\nNote[^n].\n\n[^n]: **rich note**\n\n    second paragraph\n\n[unused]: https://example.com \"title\"\n";
        let mut blocks=from_markdown(source);
        assert!(matches!(blocks[0].kind,BlockKind::Heading {level:1,..}));
        assert!(blocks.iter().any(|b|b.text.text.contains("Normal")));
        assert!(blocks.iter().any(|b|raw_source(b).is_some_and(|s|s.contains("data-private"))));
        blocks[0].text=RichText::plain("Edited");
        let doc=Document {blocks,..Default::default()};let xml=crate::docxml::serialize(&doc);
        let reopened=crate::docxml::parse(&xml).unwrap();let saved=exported(reopened.blocks);
        assert_eq!(normalized(&comrak::markdown_to_html(&saved,&options(true))),normalized(&comrak::markdown_to_html(&source.replacen("Editable","Edited",1),&options(true))));
        for keep in ["data-private=\"keep\"","<!--keep-->","[^n]: **rich note**","[unused]:"] {assert!(saved.contains(keep),"{keep}: {saved}");}
    }
    /// A picture on a line of its own is a picture whatever its alternative text; the HTML after it stays source.
    #[test]
    fn a_described_picture_is_a_picture_and_html_after_it_stays_source() {
        for (line,src,alt) in [("![图](images/a.png)","images/a.png",Some("图")),("![](a.png)","a.png",None),("![a *b* `c_d`\ne](<a b.png>)","a b.png",Some("a b c_d e")),("![1 \\* 2 \\[x\\]](图片.png)","图片.png",Some("1 * 2 [x]")),("![web](https://example.com/x.png?a=1)","https://example.com/x.png?a=1",Some("web"))] {
            let source=format!("# 标题\n\n{line}\n\n<div align=\"center\"><b>HTML</b></div>\n\n正文\n");
            let blocks=from_markdown(&source);assert_eq!(blocks.len(),4,"{line}: {blocks:?}");
            let BlockKind::Image {src:s,caption,..}=&blocks[1].kind else {panic!("{line}: {blocks:?}")};
            assert_eq!((s.as_str(),caption.as_deref()),(src,alt),"{line}");
            assert_eq!(raw_source(&blocks[2]).unwrap().trim(),"<div align=\"center\"><b>HTML</b></div>");
            let back=crate::docxml::parse(&crate::docxml::serialize(&Document{blocks,..Default::default()})).unwrap();
            assert_eq!(normalized(&comrak::markdown_to_html(&exported(back.blocks),&options(true))),normalized(&comrak::markdown_to_html(&source,&options(true))),"{line}");
        }
        // What a picture block has no place for.
        for line in ["![图](a.png \"title\")","![图](a.png?raw=1)","text ![图](a.png)","[![图](a.png)](https://example.com)"] {
            let blocks=from_markdown(line);assert_eq!(blocks.iter().filter_map(raw_source).collect::<String>(),line);
        }
    }

    fn toggle_tasks(blocks:&mut [Block])->usize {
        let mut count=0;
        for block in blocks {
            if let BlockKind::Todo {done}=&mut block.kind {*done = !*done;count+=1;}
            count+=toggle_tasks(&mut block.children);
        }
        count
    }

    #[::core::prelude::v1::test]
    fn markdown_gfm_editable_subset_survives_neighbor_and_nested_task_edits() {
        let source="# Before\n\n| Escaped \\| pipe | Center | Code |\n| --- | :---: | ---: |\n| left\\|right | middle | `x|y` |\n\n- [x] parent\n  - [ ] child\n\n~~first~~ ~~second~~ and a~~b~~c.\n\nAutolinks: https://example.com/a_(b)., person@example.com, &amp; &#x1f600;.\n\n<script>alert('inert')</script>\n<b>safe</b>\n";
        let mut blocks=from_markdown(source);
        assert!(matches!(blocks[0].kind,BlockKind::Heading {level:1,..}));
        assert_eq!(toggle_tasks(&mut blocks),2,"nested task items should remain editable");
        blocks[0].text=RichText::plain("Edited");
        let xml=crate::docxml::serialize(&Document{blocks,..Default::default()});
        let reopened=crate::docxml::parse(&xml).unwrap();let saved=exported(reopened.blocks);
        let expected=source.replacen("# Before","# Edited",1).replacen("- [x] parent","- [ ] parent",1).replacen("- [ ] child","- [x] child",1);
        assert_eq!(normalized(&comrak::markdown_to_html(&saved,&options(true))),normalized(&comrak::markdown_to_html(&expected,&options(true))),"{saved}");
    }

    #[::core::prelude::v1::test]
    fn markdown_gfm_aligned_pipe_table_is_editable_and_roundtrips() {
        let table_source="| Left | Center | Right | Code |\n| :--- | :---: | ---: | :---: |\n| alpha\\|beta | **bold\\|cell** | middle | `x\\|y` |\n| Count | middle | 2 | `a\\|b` |\n";
        let source=format!("# Before\n\n{table_source}\n# After\n");let o=options(true);
        let arena=Arena::new();let root=comrak::parse_document(&arena,table_source,&o);let node=root.children().next().unwrap();let expected=normalized(&html(node,&o));
        let html_candidate=crate::paste::html_to_blocks(&format!("<div class=\"lark-doc\">{}</div>",html(node,&o)));
        let markdown_candidate=crate::paste::markdown_to_blocks(table_source,crate::paste::Off {file:true,..Default::default()});
        let html_actual=normalized(&comrak::markdown_to_html(&exported(html_candidate.clone()),&o));
        let markdown_actual=normalized(&comrak::markdown_to_html(&exported(markdown_candidate.clone()),&o));
        assert!(html_actual==expected&&markdown_actual==expected,"expected: {expected}\nHTML candidate: {html_actual}\nMarkdown candidate: {markdown_actual}");
        assert!(html_candidate.iter().any(|b|matches!(b.kind,BlockKind::Table(_))));
        assert!(markdown_candidate.iter().any(|b|matches!(b.kind,BlockKind::Table(_))));

        let mut blocks=from_markdown(&source);assert_eq!(blocks.len(),3,"headings around the table remain editable: {blocks:?}");
        assert!(matches!(blocks[1].kind,BlockKind::Table(_)),"aligned GFM table must be native");
        let BlockKind::Table(table)=&blocks[1].kind else {panic!("table expected")};
        assert_eq!(table.rows.len(),3);assert_eq!(table.rows[0].len(),4);
        assert_eq!(table.rows[1][0].blocks[0].text.text,"alpha|beta");
        let rich=&table.rows[1][1].blocks[0].text;assert!(rich.spans().any(|(range,marks)|rich.text.get(range).is_some_and(|text|text=="bold|cell")&&marks.bold));
        let code=&table.rows[1][3].blocks[0].text;assert!(code.spans().any(|(range,marks)|code.text.get(range).is_some_and(|text|text=="x|y")&&marks.code));
        assert_eq!(table.rows[2][2].blocks[0].text.text,"2");
        for row in &table.rows {for (cell,align) in row.iter().zip([Align::Left,Align::Center,Align::Right,Align::Center]) {assert_eq!(cell.blocks[0].align,align);}}

        blocks[0].text=RichText::plain("Edited before");
        let BlockKind::Table(table)=&mut blocks[1].kind else {panic!("table expected")};table.rows[2][2].blocks[0].text=RichText::plain("3");
        let expected_source=source.replace("# Before","# Edited before").replace("| Count | middle | 2 |","| Count | middle | 3 |");
        let direct=exported(blocks.clone());assert!(direct.contains("| :--- | :---: | ---: | :---: |"),"{direct}");
        assert_eq!(normalized(&comrak::markdown_to_html(&direct,&o)),normalized(&comrak::markdown_to_html(&expected_source,&o)),"{direct}");
        let xml=crate::docxml::serialize(&Document{blocks,..Default::default()});let reopened=crate::docxml::parse(&xml).unwrap();
        let BlockKind::Table(table)=&reopened.blocks[1].kind else {panic!("DocxXML table expected")};
        for row in &table.rows {for (cell,align) in row.iter().zip([Align::Left,Align::Center,Align::Right,Align::Center]) {assert_eq!(cell.blocks[0].align,align);}}
        let saved=exported(reopened.blocks);assert_eq!(normalized(&comrak::markdown_to_html(&saved,&o)),normalized(&comrak::markdown_to_html(&expected_source,&o)),"{saved}");
    }

    #[::core::prelude::v1::test]
    fn markdown_raw_script_and_style_keep_exact_source_around_neighbor_edits_and_docxml() {
        let script="<script>\nconst value =1;\n</script>";
        let style="<style>\n.keep::after { content: \"value\"; }\n</style>";
        let same_line="<script>same-line</script>";
        let adjacent_script="<script>script</script>";let adjacent_style="<style>style</style>";
        let comment="<!-- inert comment -->";
        let samples=vec![
            ("script at EOF",format!("# Before\n\n{script}"),vec![script]),
            ("same-line tag",format!("# Before\n\n{same_line}\n\n# After\n\nParagraph.\n"),vec![same_line]),
            ("adjacent script/style",format!("# Before\n\n{adjacent_script}\n{adjacent_style}\n\n# After\n\nParagraph.\n"),vec![adjacent_script,adjacent_style]),
            ("blank/comment gap",format!("# Before\n\n{script}\n\n{comment}\n\n{style}\n\n# After\n\nParagraph.\n"),vec![script,comment,style]),
        ];
        for (case,source,fragments) in samples {
            let mut blocks=from_markdown(&source);let mut edited=0;
            for block in &mut blocks {if matches!(block.kind,BlockKind::Heading {..})&&(block.text.text=="Before"||block.text.text=="After") {block.text=RichText::plain(format!("{} edited",block.text.text));edited+=1;}}
            assert!(edited>=1,"{case}: neighboring heading must be editable");
            let direct=exported(blocks.clone());let expected=source.replacen("# Before","# Before edited",1).replacen("# After","# After edited",1);
            for raw in &fragments {assert_eq!(direct.matches(raw).count(),1,"{case}: direct source changed: {raw:?}\nraw blocks={:?}\n{direct:?}",blocks.iter().filter_map(raw_source).collect::<Vec<_>>());}
            if case=="adjacent script/style" {assert!(direct.contains(&format!("{adjacent_script}\n{adjacent_style}")),"{case}: source gap changed\n{direct:?}");}
            assert_eq!(normalized(&comrak::markdown_to_html(&direct,&options(true))),normalized(&comrak::markdown_to_html(&expected,&options(true))),"{case}");
            let xml=crate::docxml::serialize(&Document{blocks,..Default::default()});let reopened=crate::docxml::parse(&xml).unwrap();let saved=exported(reopened.blocks);
            for raw in &fragments {assert_eq!(saved.matches(raw).count(),1,"{case}: DocxXML source changed: {raw:?}\n{saved:?}");}
            if case=="adjacent script/style" {assert!(saved.contains(&format!("{adjacent_script}\n{adjacent_style}")),"{case}: DocxXML source gap changed\n{saved:?}");}
            assert_eq!(normalized(&comrak::markdown_to_html(&saved,&options(true))),normalized(&comrak::markdown_to_html(&expected,&options(true))),"{case} DocxXML");
        }
    }

    #[::core::prelude::v1::test]
    fn markdown_product_footnote_extension_matrix_survives_neighbor_edits_and_history() {
        use crate::editor::core::{Core,EditKind};
        let source="# Before\n\nOne[^café], again[^café], and missing[^missing].\n\n- outer[^list]\n  - inner[^duplicate]\n\n[^café]: first paragraph\n\n    second paragraph\n\n[^café]: duplicate definition\n\n[^list]: list footnote\n\n[^duplicate]: nested footnote\n";
        let mut blocks=from_markdown(source);
        let preserved=blocks.iter().filter_map(raw_source).collect::<Vec<_>>().join("");
        for marker in ["[^café]","[^missing]","[^café]: duplicate definition","second paragraph","[^list]:","[^duplicate]:"] {assert!(preserved.contains(marker),"missing {marker}: {preserved}");}
        blocks[0].text=RichText::plain("Edited");
        let id=blocks.iter().find_map(|b|raw_source(b).filter(|s|s.contains("[^café]:")).map(|_|b.id)).expect("footnote source block");
        let old=raw_source(blocks.iter().find(|b|b.id==id).unwrap()).unwrap();
        let updated=old.replace("first paragraph","changed first paragraph");assert_ne!(old,updated);
        let mut core=Core::new(Document{blocks,..Default::default()});core.checkpoint(EditKind::Other);
        assert!(core.replace_markdown_source(id,&updated));
        assert!(core.undo());assert_eq!(raw_source(core.block(id).unwrap()).as_deref(),Some(old.as_str()));
        assert!(core.redo());assert_eq!(raw_source(core.block(id).unwrap()).as_deref(),Some(updated.as_str()));
        let saved=crate::docxml::serialize(&core.doc);let reopened=crate::docxml::parse(&saved).unwrap();
        let markdown=exported(reopened.blocks);let expected=source.replacen("# Before","# Edited",1).replace("first paragraph","changed first paragraph");
        assert_eq!(normalized(&comrak::markdown_to_html(&markdown,&options(true))),normalized(&comrak::markdown_to_html(&expected,&options(true))),"{markdown}");
    }

    #[::core::prelude::v1::test]
    fn markdown_resource_fallback_preserves_inert_source_without_fetching_or_execution() {
        let source=format!("<script>not executed</script>\n![remote](https://example.invalid/image)\n{}","x".repeat(1<<20));
        let blocks=from_markdown(&source);assert_eq!(blocks.len(),1);
        assert_eq!(raw_source(&blocks[0]).as_deref(),Some(source.as_str()));
        let xml=crate::docxml::serialize(&Document{blocks,..Default::default()});
        let reopened=crate::docxml::parse(&xml).unwrap();
        assert_eq!(raw_source(&reopened.blocks[0]).as_deref(),Some(source.as_str()));
    }

    #[test]
    fn markdown_source_blocks_keep_entities_and_unicode() {
        let text="<span title=\"&amp;\">中文 & < >\n</span>\n";let b=source_block(text);
        assert_eq!(raw_source(&b).as_deref(),Some(text));
        let doc=Document {blocks:vec![b],..Default::default()};
        let read=crate::docxml::parse(&crate::docxml::serialize(&doc)).unwrap();
        assert_eq!(raw_source(&read.blocks[0]).as_deref(),Some(text));
        assert!(raw_preview(&source_block(&"&中文".repeat(1000))).unwrap().ends_with('…'));
        let xml=crate::docxml::serialize(&Document {blocks:vec![source_block("")],..Default::default()});
        assert_eq!(xml,crate::docxml::serialize(&crate::docxml::parse(&xml).unwrap()));
    }

    #[test]
    fn markdown_source_edit_undo_redo_and_recovery() {
        use crate::editor::core::{Core,EditKind};
        let b=source_block("<div>before</div>");let id=b.id;
        let mut c=Core::new(Document {blocks:vec![b],..Default::default()});
        c.checkpoint(EditKind::Other);assert!(c.replace_markdown_source(id,"[^a]: **after**"));
        assert!(c.undo());assert_eq!(raw_source(c.block(id).unwrap()).as_deref(),Some("<div>before</div>"));
        assert!(c.redo());let restored=crate::docxml::parse(&crate::docxml::serialize(&c.doc)).unwrap();
        assert_eq!(raw_source(&restored.blocks[0]).as_deref(),Some("[^a]: **after**"));
    }

    #[test]
    fn markdown_source_stays_a_block_in_table_cells() {
        let doc=crate::docxml::parse("<table><thead><tr><th><markdown-source>[^a]: **note**</markdown-source></th></tr></thead></table>").unwrap();
        let BlockKind::Table(t)=&doc.blocks[0].kind else {panic!("table")};
        assert_eq!(raw_source(&t.rows[0][0].blocks[0]).as_deref(),Some("[^a]: **note**"));
        let saved=crate::docxml::serialize(&doc);
        assert_eq!(saved,crate::docxml::serialize(&crate::docxml::parse(&saved).unwrap()));
    }
}
